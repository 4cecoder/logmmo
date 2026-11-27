//! Non-blocking GitHub Releases auto-update checker for LogMMO.
//!
//! Checks `latest.json` from GitHub Releases on startup in a background thread,
//! compares SemVer against `CARGO_PKG_VERSION`, and renders a non-intrusive
//! update banner on the Title / Menu screen when a newer release is available.
//! Set `LOGMMO_DISABLE_UPDATE_CHECK=1` to skip network checks (e.g. in CI).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use bevy::asset::Assets;
use bevy::image::Image;
use bevy::prelude::{ButtonInput, KeyCode, Res, ResMut, Resource};
use serde::Deserialize;

use crate::game_text::{ALIGN_LEFT, GameText, draw_ascii_in, fill_rect_in};
use crate::gameplay::GameImage;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/4cecoder/logmmo/releases/latest/download/latest.json";
pub const RELEASES_PAGE_URL: &str = "https://github.com/4cecoder/logmmo/releases/latest";

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct PlatformArtifact {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct ReleaseManifest {
    pub version: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub platforms: BTreeMap<String, PlatformArtifact>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let (core, pre) = match trimmed.split_once('-') {
            Some((c, p)) => (c, Some(p.to_string())),
            None => (trimmed, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    for (pa, pb) in a.split('.').zip(b.split('.')) {
        let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            _ => pa.cmp(pb),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.split('.').count().cmp(&b.split('.').count())
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn current_platform_key() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "macos_arm64"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows_x86_64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "linux_x86_64"
    }
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        "android_arm64"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "android", target_arch = "aarch64"),
    )))]
    {
        "unknown"
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        download_url: String,
        sha256: String,
    },
    Failed(String),
}

#[derive(Resource)]
pub struct UpdateChecker {
    pub status: UpdateStatus,
    rx: Option<Mutex<Receiver<UpdateStatus>>>,
    opened: bool,
}

impl Default for UpdateChecker {
    fn default() -> Self {
        Self::spawn_default()
    }
}

impl UpdateChecker {
    pub fn spawn_default() -> Self {
        if std::env::var("LOGMMO_DISABLE_UPDATE_CHECK")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
        {
            return Self {
                status: UpdateStatus::Idle,
                rx: None,
                opened: false,
            };
        }
        let manifest_url = std::env::var("LOGMMO_UPDATE_MANIFEST_URL")
            .unwrap_or_else(|_| DEFAULT_MANIFEST_URL.to_string());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = fetch_update_status(&manifest_url, CURRENT_VERSION);
            let _ = tx.send(result);
        });
        Self {
            status: UpdateStatus::Checking,
            rx: Some(Mutex::new(rx)),
            opened: false,
        }
    }
}

fn fetch_update_status(url: &str, current_version: &str) -> UpdateStatus {
    let curl = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };
    let output = match Command::new(curl)
        .args(["-fsSL", "--max-time", "5", url])
        .output()
    {
        Ok(out) => out,
        Err(err) => return UpdateStatus::Failed(format!("curl unavailable: {err}")),
    };
    if !output.status.success() {
        return UpdateStatus::Failed(format!("HTTP check failed ({})", output.status));
    }
    let manifest: ReleaseManifest = match serde_json::from_slice(&output.stdout) {
        Ok(m) => m,
        Err(err) => return UpdateStatus::Failed(format!("invalid latest.json: {err}")),
    };
    evaluate_manifest(&manifest, current_version, current_platform_key())
}

pub fn evaluate_manifest(
    manifest: &ReleaseManifest,
    current_version: &str,
    platform_key: &str,
) -> UpdateStatus {
    if !is_newer_version(current_version, &manifest.version) {
        return UpdateStatus::UpToDate;
    }
    let (download_url, sha256) = manifest
        .platforms
        .get(platform_key)
        .map(|p| (p.url.clone(), p.sha256.clone()))
        .unwrap_or_else(|| (RELEASES_PAGE_URL.to_string(), String::new()));
    UpdateStatus::Available {
        version: manifest.version.clone(),
        download_url,
        sha256,
    }
}

pub fn tick_update_checker(
    mut checker: ResMut<UpdateChecker>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    let received = checker
        .rx
        .as_ref()
        .and_then(|rx| rx.lock().ok())
        .and_then(|guard| guard.try_recv().ok());
    if let Some(next_status) = received {
        checker.status = next_status;
        checker.rx = None;
    }
    if keys.just_pressed(KeyCode::F10) && !checker.opened {
        if let UpdateStatus::Available { download_url, .. } = &checker.status {
            open_url_in_browser(download_url);
            checker.opened = true;
        }
    }
}

fn open_url_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(target_os = "linux")]
    let _ = Command::new("xdg-open").arg(url).spawn();
}

pub fn render_update_banner(
    checker: Res<UpdateChecker>,
    text: Res<GameText>,
    game_image: Option<Res<GameImage>>,
    mut images: ResMut<Assets<Image>>,
) {
    let UpdateStatus::Available { version, .. } = &checker.status else {
        return;
    };
    let Some(game_image) = game_image else {
        return;
    };
    let Some(mut image) = images.get_mut(&game_image.0) else {
        return;
    };
    let width = image.width() as usize;
    let height = image.height() as usize;
    let Some(data) = image.data.as_mut() else {
        return;
    };
    if width < 160 || height < 24 {
        return;
    }
    let bar_h = 13i32;
    let y0 = (height as i32).saturating_sub(bar_h);
    fill_rect_in(
        data,
        width,
        height,
        0,
        y0,
        width as i32,
        bar_h,
        [12, 24, 48, 224],
    );
    let msg = if checker.opened {
        format!("LOGMMO v{version} OPENED IN BROWSER")
    } else {
        format!("LOGMMO v{version} AVAILABLE - PRESS F10 TO UPDATE")
    };
    draw_ascii_in(
        data,
        width,
        height,
        &text.small,
        &msg,
        4,
        y0 + 3,
        ALIGN_LEFT,
        [255, 224, 96, 255],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_prereleases_and_releases() {
        assert!(is_newer_version("0.1.0-alpha.1", "0.1.0-alpha.2"));
        assert!(is_newer_version("0.1.0-alpha.2", "0.1.0-alpha.10"));
        assert!(is_newer_version("0.1.0-alpha.9", "0.1.0"));
        assert!(is_newer_version("0.1.0", "0.2.0-alpha.1"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0", "0.1.0-alpha.9"));
    }

    #[test]
    fn evaluate_manifest_picks_platform_artifact_when_newer() {
        let json = r#"{
            "version": "0.1.0-alpha.2",
            "tag": "v0.1.0-alpha.2",
            "platforms": {
                "macos_arm64": {
                    "url": "https://example.com/LogMMO-macOS-arm64.dmg",
                    "sha256": "deadbeef",
                    "size_bytes": 1234
                }
            }
        }"#;
        let manifest: ReleaseManifest = serde_json::from_str(json).expect("valid manifest");
        let status = evaluate_manifest(&manifest, "0.1.0-alpha.1", "macos_arm64");
        assert_eq!(
            status,
            UpdateStatus::Available {
                version: "0.1.0-alpha.2".to_string(),
                download_url: "https://example.com/LogMMO-macOS-arm64.dmg".to_string(),
                sha256: "deadbeef".to_string(),
            }
        );
        assert_eq!(
            evaluate_manifest(&manifest, "0.1.0-alpha.2", "macos_arm64"),
            UpdateStatus::UpToDate
        );
    }
}
