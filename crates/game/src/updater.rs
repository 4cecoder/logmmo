//! Non-blocking GitHub Releases auto-updater for LogMMO.
//!
//! Checks `latest.json` from GitHub Releases on startup in a background thread,
//! compares SemVer against `CARGO_PKG_VERSION`, silently pre-downloads and SHA-256
//! verifies the platform archive into `<temp>/logmmo-updates/`, and displays a
//! non-intrusive banner on the Title / Menu screen when ready to restart & apply.
//! Set `LOGMMO_DISABLE_UPDATE_CHECK=1` to skip network checks (e.g. in CI).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use bevy::app::AppExit;
use bevy::asset::Assets;
use bevy::ecs::message::Messages;
use bevy::image::Image;
use bevy::prelude::{ButtonInput, KeyCode, Res, ResMut, Resource};
use serde::Deserialize;

use crate::game_text::{ALIGN_LEFT, GameText, draw_ascii_in, fill_rect_in};
use crate::gameplay::GameImage;
use crate::screen::Screen;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/4cecoder/logmmo/releases/latest/download/latest.json";
pub const RELEASES_PAGE_URL: &str = "https://github.com/4cecoder/logmmo/releases/latest";

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Compact streaming FIPS 180-4 SHA-256 hasher (zero external dependencies).
#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    len_bytes: u64,
    buf: [u8; 64],
    buf_len: usize,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            len_bytes: 0,
            buf: [0u8; 64],
            buf_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len_bytes = self.len_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = data.len().min(64 - self.buf_len);
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let total_bits = self.len_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&total_bits.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }
}

/// Computes the 32-byte SHA-256 digest of `data`.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

/// Computes the lowercase 64-character hex SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = sha256_bytes(data);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Streams a file from disk and returns its lowercase 64-character hex SHA-256 digest.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Optional binary delta patch entry inside `latest.json` (`LMD1` copy/insert patch format).
/// When `from_version` matches the currently running version, the updater downloads the tiny
/// patch instead of the full archive, verifies both patch SHA-256 and reconstructed target
/// SHA-256, and falls back transparently to the full archive if anything mismatches.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct PlatformPatch {
    pub from_version: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct PlatformArtifact {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub patches: Vec<PlatformPatch>,
}

/// Applies a pure-Rust `LMD1` binary delta patch (`magic "LMD1"`, `u64 LE target_len`, followed by
/// `0x01 Copy { u32 LE offset, u32 LE len }` and `0x02 Insert { u32 LE len, bytes }`) to `base`.
pub fn apply_delta_patch(base: &[u8], patch: &[u8]) -> Result<Vec<u8>, String> {
    if patch.len() < 12 || &patch[..4] != b"LMD1" {
        return Err("invalid LMD1 patch header".to_string());
    }
    let target_len = u64::from_le_bytes(patch[4..12].try_into().unwrap()) as usize;
    if target_len > 256 * 1024 * 1024 {
        return Err("patch target size exceeds 256 MiB safety limit".to_string());
    }
    let mut out = Vec::with_capacity(target_len);
    let mut cursor = 12usize;
    while cursor < patch.len() {
        let op = patch[cursor];
        cursor += 1;
        match op {
            0x01 => {
                if cursor + 8 > patch.len() {
                    return Err("truncated LMD1 Copy op".to_string());
                }
                let offset = u32::from_le_bytes(patch[cursor..cursor + 4].try_into().unwrap()) as usize;
                let len = u32::from_le_bytes(patch[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
                cursor += 8;
                let end = offset.checked_add(len).ok_or("LMD1 Copy overflow")?;
                let slice = base.get(offset..end).ok_or("LMD1 Copy out of base bounds")?;
                out.extend_from_slice(slice);
            }
            0x02 => {
                if cursor + 4 > patch.len() {
                    return Err("truncated LMD1 Insert op".to_string());
                }
                let len = u32::from_le_bytes(patch[cursor..cursor + 4].try_into().unwrap()) as usize;
                cursor += 4;
                let end = cursor.checked_add(len).ok_or("LMD1 Insert overflow")?;
                let slice = patch.get(cursor..end).ok_or("LMD1 Insert truncated")?;
                out.extend_from_slice(slice);
                cursor = end;
            }
            other => return Err(format!("unknown LMD1 opcode 0x{other:02x}")),
        }
    }
    if out.len() != target_len {
        return Err(format!(
            "LMD1 output length mismatch: expected {target_len}, got {}",
            out.len()
        ));
    }
    Ok(out)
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
    ReadyToApply {
        version: String,
        staged_path: PathBuf,
    },
    Failed(String),
}

#[derive(Resource)]
pub struct UpdateChecker {
    pub status: UpdateStatus,
    rx: Option<Mutex<Receiver<UpdateStatus>>>,
    fallback_url: String,
    opened: bool,
    applying: bool,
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
                fallback_url: RELEASES_PAGE_URL.to_string(),
                opened: false,
                applying: false,
            };
        }
        let manifest_url = std::env::var("LOGMMO_UPDATE_MANIFEST_URL")
            .unwrap_or_else(|_| DEFAULT_MANIFEST_URL.to_string());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            loop {
                let result = fetch_and_stage_update(&manifest_url, CURRENT_VERSION);
                let found_update = matches!(
                    result,
                    UpdateStatus::ReadyToApply { .. } | UpdateStatus::Available { .. }
                );
                if tx.send(result).is_err() || found_update {
                    break;
                }
                thread::sleep(std::time::Duration::from_secs(300));
            }
        });
        Self {
            status: UpdateStatus::Checking,
            rx: Some(Mutex::new(rx)),
            fallback_url: RELEASES_PAGE_URL.to_string(),
            opened: false,
            applying: false,
        }
    }

    /// Returns true while F10 on the title/menu screen will trigger an update action.
    pub fn wants_f10(&self) -> bool {
        !self.opened
            && !self.applying
            && matches!(
                self.status,
                UpdateStatus::ReadyToApply { .. } | UpdateStatus::Available { .. }
            )
    }
}

/// Returns the OS temporary cache directory used for silently staged update archives.
pub fn update_cache_dir() -> PathBuf {
    std::env::temp_dir().join("logmmo-updates")
}

fn sanitize_token(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

/// Computes the deterministic staged archive path inside `cache_dir` for `version` and `url`.
pub fn staged_artifact_path(cache_dir: &Path, version: &str, download_url: &str) -> PathBuf {
    let no_frag = download_url.split(['?', '#']).next().unwrap_or(download_url);
    let base_name = no_frag.rsplit('/').next().unwrap_or("update.bin");
    let safe_ver = sanitize_token(version.trim_start_matches('v'));
    let safe_name = sanitize_token(base_name);
    cache_dir.join(format!("LogMMO-{safe_ver}-{safe_name}"))
}

/// Validates that `expected_hex` is a 64-hex-digit SHA-256 string matching `actual_hex`.
pub fn verify_sha256_match(actual_hex: &str, expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("manifest sha256 must be 64 hex characters".to_string());
    }
    if !actual_hex.trim().eq_ignore_ascii_case(expected) {
        return Err(format!(
            "SHA-256 mismatch: expected {}, got {}",
            &expected[..12],
            &actual_hex[..actual_hex.len().min(12)]
        ));
    }
    Ok(())
}

/// Verifies `part_path`'s SHA-256 digest against `expected_sha256`, deleting corrupted data
/// and atomically promoting verified downloads to `final_path`.
pub fn verify_and_commit_staged_file(
    part_path: &Path,
    final_path: &Path,
    expected_sha256: &str,
) -> Result<PathBuf, String> {
    let actual = sha256_file(part_path).map_err(|e| format!("failed to read download: {e}"))?;
    if let Err(err) = verify_sha256_match(&actual, expected_sha256) {
        let _ = fs::remove_file(part_path);
        let _ = fs::remove_file(final_path);
        return Err(err);
    }
    if final_path.exists() {
        let _ = fs::remove_file(final_path);
    }
    if let Err(err) = fs::rename(part_path, final_path) {
        let _ = fs::remove_file(part_path);
        return Err(format!("failed to finalize staged update: {err}"));
    }
    Ok(final_path.to_path_buf())
}

/// Downloads an update artifact into `cache_dir` using `downloader`, verifies its SHA-256,
/// and returns the staged archive path (reusing an already-verified cached archive if present).
pub fn stage_verified_download_with<F>(
    cache_dir: &Path,
    version: &str,
    download_url: &str,
    expected_sha256: &str,
    downloader: F,
) -> Result<PathBuf, String>
where
    F: FnOnce(&str, &Path) -> Result<(), String>,
{
    verify_sha256_match(expected_sha256, expected_sha256)?;
    fs::create_dir_all(cache_dir).map_err(|e| format!("cannot create update cache dir: {e}"))?;

    let target = staged_artifact_path(cache_dir, version, download_url);
    if target.is_file() {
        if let Ok(cached_sha) = sha256_file(&target)
            && verify_sha256_match(&cached_sha, expected_sha256).is_ok()
        {
            return Ok(target);
        }
        let _ = fs::remove_file(&target);
    }

    let part_name = format!(
        "{}.part",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("update")
    );
    let part_path = cache_dir.join(part_name);
    if part_path.exists() {
        let _ = fs::remove_file(&part_path);
    }

    if let Err(err) = downloader(download_url, &part_path) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    verify_and_commit_staged_file(&part_path, &target, expected_sha256)
}

fn download_with_curl(url: &str, dest: &Path) -> Result<(), String> {
    let curl = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };
    let status = Command::new(curl)
        .args(["-fsSL", "--connect-timeout", "10", "--max-time", "180", "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .map_err(|err| format!("curl unavailable: {err}"))?;
    if !status.success() {
        return Err(format!("artifact download failed ({status})"));
    }
    Ok(())
}

fn try_stage_delta_patch(
    cache_dir: &Path,
    version: &str,
    download_url: &str,
    expected_target_sha256: &str,
    patch: &PlatformPatch,
) -> Result<PathBuf, String> {
    // Only apply binary delta patch when a cached previous archive exists (exact byte match).
    let base_path = staged_artifact_path(cache_dir, &patch.from_version, download_url);
    if !base_path.is_file() {
        return Err("no cached base archive for delta patch".to_string());
    }
    let patch_file = stage_verified_download_with(
        cache_dir,
        &format!("{version}-patch"),
        &patch.url,
        &patch.sha256,
        download_with_curl,
    )?;
    let base_bytes = fs::read(&base_path).map_err(|e| format!("read base archive: {e}"))?;
    let patch_bytes = fs::read(&patch_file).map_err(|e| format!("read delta patch: {e}"))?;
    let reconstructed = apply_delta_patch(&base_bytes, &patch_bytes)?;
    let target = staged_artifact_path(cache_dir, version, download_url);
    let part = cache_dir.join(format!(
        "{}.patched.part",
        target.file_name().and_then(|n| n.to_str()).unwrap_or("update")
    ));
    fs::write(&part, &reconstructed).map_err(|e| format!("write patched artifact: {e}"))?;
    let _ = fs::remove_file(&patch_file);
    verify_and_commit_staged_file(&part, &target, expected_target_sha256)
}

fn fetch_and_stage_update(url: &str, current_version: &str) -> UpdateStatus {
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
    let platform_key = current_platform_key();
    let matching_patch = manifest.platforms.get(platform_key).and_then(|p| {
        p.patches
            .iter()
            .find(|patch| patch.from_version.trim_start_matches('v') == current_version.trim_start_matches('v'))
            .cloned()
    });
    let status = evaluate_manifest(&manifest, current_version, platform_key);
    match status {
        UpdateStatus::Available {
            version,
            download_url,
            sha256,
        } => {
            if download_url == RELEASES_PAGE_URL || sha256.trim().len() != 64 {
                return UpdateStatus::Available {
                    version,
                    download_url,
                    sha256,
                };
            }
            let cache_dir = update_cache_dir();
            // Fast path: try tiny LMD1 binary delta patch first if advertised for current_version.
            if let Some(ref patch) = matching_patch
                && let Ok(staged_path) =
                    try_stage_delta_patch(&cache_dir, &version, &download_url, &sha256, patch)
            {
                return UpdateStatus::ReadyToApply {
                    version,
                    staged_path,
                };
            }
            match stage_verified_download_with(
                &cache_dir,
                &version,
                &download_url,
                &sha256,
                download_with_curl,
            ) {
                Ok(staged_path) => UpdateStatus::ReadyToApply {
                    version,
                    staged_path,
                },
                Err(err) => UpdateStatus::Failed(err),
            }
        }
        other => other,
    }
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

/// Checks whether `dir` is an existing directory where we have write permissions.
pub fn dir_is_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".logmmo-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Finds the enclosing `.app` bundle when `exe` resides under `*.app/Contents/MacOS/<bin>`.
pub fn find_macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

pub fn macos_apply_script() -> &'static str {
    r#"#!/usr/bin/env bash
set -euo pipefail
PID="$1"
DMG_PATH="$2"
TARGET_APP="$3"
FALLBACK_URL="$4"

for _ in $(seq 1 150); do
    if ! kill -0 "$PID" 2>/dev/null; then
        break
    fi
    sleep 0.1
done

MOUNT_POINT="$(mktemp -d "${TMPDIR:-/tmp}/logmmo-mnt.XXXXXX")"
cleanup() {
    hdiutil detach "$MOUNT_POINT" -quiet -force >/dev/null 2>&1 || true
    rmdir "$MOUNT_POINT" >/dev/null 2>&1 || true
}
trap cleanup EXIT

if ! hdiutil attach "$DMG_PATH" -nobrowse -readonly -quiet -mountpoint "$MOUNT_POINT"; then
    open "$FALLBACK_URL" >/dev/null 2>&1 || true
    exit 1
fi

SRC_APP="$(find "$MOUNT_POINT" -maxdepth 2 -name '*.app' -print -quit)"
if [ -z "$SRC_APP" ] || [ ! -d "$SRC_APP" ]; then
    open "$FALLBACK_URL" >/dev/null 2>&1 || true
    exit 1
fi

PARENT_DIR="$(dirname "$TARGET_APP")"
STAGE_APP="$PARENT_DIR/.LogMMO.app.staging.$$"
BACKUP_APP="$PARENT_DIR/.LogMMO.app.backup.$$"
rm -rf "$STAGE_APP" "$BACKUP_APP"

if ! ditto "$SRC_APP" "$STAGE_APP"; then
    rm -rf "$STAGE_APP"
    open "$FALLBACK_URL" >/dev/null 2>&1 || true
    exit 1
fi
xattr -dr com.apple.quarantine "$STAGE_APP" >/dev/null 2>&1 || true

if [ -e "$TARGET_APP" ]; then
    mv "$TARGET_APP" "$BACKUP_APP" || {
        rm -rf "$STAGE_APP"
        open "$FALLBACK_URL" >/dev/null 2>&1 || true
        exit 1
    }
fi
if mv "$STAGE_APP" "$TARGET_APP"; then
    rm -rf "$BACKUP_APP"
else
    if [ -e "$BACKUP_APP" ]; then
        mv "$BACKUP_APP" "$TARGET_APP" || true
    fi
    rm -rf "$STAGE_APP"
    open "$FALLBACK_URL" >/dev/null 2>&1 || true
    exit 1
fi

open -n "$TARGET_APP" >/dev/null 2>&1 || open "$TARGET_APP" >/dev/null 2>&1 || true
rm -f "$0"
"#
}

pub fn windows_apply_script() -> &'static str {
    r#"param(
    [int]$ParentPid,
    [string]$ZipPath,
    [string]$TargetExe,
    [string]$FallbackUrl
)
$ErrorActionPreference = "Stop"
for ($i = 0; $i -lt 150; $i++) {
    if (-not (Get-Process -Id $ParentPid -ErrorAction SilentlyContinue)) { break }
    Start-Sleep -Milliseconds 100
}
$TargetDir = Split-Path -Parent $TargetExe
$ExeName = Split-Path -Leaf $TargetExe
$StageDir = Join-Path $env:TEMP "logmmo-extract-$ParentPid"
try {
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    Expand-Archive -Path $ZipPath -DestinationPath $StageDir -Force
    $NewExe = Get-ChildItem -Path $StageDir -Filter "LogMMO.exe" -Recurse | Select-Object -First 1
    if (-not $NewExe) {
        $NewExe = Get-ChildItem -Path $StageDir -Filter "*.exe" -Recurse | Select-Object -First 1
    }
    if (-not $NewExe) { throw "No executable found in update archive" }
    $SourceRoot = $NewExe.Directory.FullName
    $BackupExe = "$TargetExe.old"
    if (Test-Path $BackupExe) { Remove-Item -Force $BackupExe -ErrorAction SilentlyContinue }
    if (Test-Path $TargetExe) { Move-Item -Path $TargetExe -Destination $BackupExe -Force }
    Copy-Item -Path (Join-Path $SourceRoot "*") -Destination $TargetDir -Recurse -Force
    if (-not (Test-Path (Join-Path $TargetDir $ExeName))) {
        Copy-Item -Path $NewExe.FullName -Destination $TargetExe -Force
    }
    Remove-Item -Force $BackupExe -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $StageDir -ErrorAction SilentlyContinue
    Start-Process -FilePath $TargetExe -WorkingDirectory $TargetDir
} catch {
    if ((Test-Path "$TargetExe.old") -and -not (Test-Path $TargetExe)) {
        Move-Item -Path "$TargetExe.old" -Destination $TargetExe -Force -ErrorAction SilentlyContinue
    }
    Start-Process $FallbackUrl
} finally {
    Remove-Item -Force $PSCommandPath -ErrorAction SilentlyContinue
}
"#
}

pub fn linux_apply_script() -> &'static str {
    r#"#!/usr/bin/env bash
set -euo pipefail
PID="$1"
TAR_PATH="$2"
TARGET_EXE="$3"
FALLBACK_URL="$4"

for _ in $(seq 1 150); do
    if ! kill -0 "$PID" 2>/dev/null; then
        break
    fi
    sleep 0.1
done

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/logmmo-extract.XXXXXX")"
cleanup() {
    rm -rf "$STAGE_DIR" >/dev/null 2>&1 || true
}
trap cleanup EXIT

if ! tar -xzf "$TAR_PATH" -C "$STAGE_DIR"; then
    xdg-open "$FALLBACK_URL" >/dev/null 2>&1 || true
    exit 1
fi

NEW_BIN="$(find "$STAGE_DIR" -maxdepth 3 -type f \( -name 'logmmo' -o -name 'buus-fury-pc' \) | head -n 1)"
if [ -z "$NEW_BIN" ] || [ ! -f "$NEW_BIN" ]; then
    xdg-open "$FALLBACK_URL" >/dev/null 2>&1 || true
    exit 1
fi

TARGET_DIR="$(dirname "$TARGET_EXE")"
SRC_DIR="$(dirname "$NEW_BIN")"
STAGE_BIN="$TARGET_DIR/.logmmo.new.$$"
BACKUP_BIN="$TARGET_DIR/.logmmo.bak.$$"

cp "$NEW_BIN" "$STAGE_BIN"
chmod +x "$STAGE_BIN"
if [ -d "$SRC_DIR/assets_hd" ]; then
    mkdir -p "$TARGET_DIR/assets_hd"
    cp -r "$SRC_DIR/assets_hd/." "$TARGET_DIR/assets_hd/" || true
fi

if [ -e "$TARGET_EXE" ]; then
    mv "$TARGET_EXE" "$BACKUP_BIN" || {
        rm -f "$STAGE_BIN"
        xdg-open "$FALLBACK_URL" >/dev/null 2>&1 || true
        exit 1
    }
fi
if mv "$STAGE_BIN" "$TARGET_EXE"; then
    rm -f "$BACKUP_BIN"
else
    if [ -e "$BACKUP_BIN" ]; then
        mv "$BACKUP_BIN" "$TARGET_EXE" || true
    fi
    rm -f "$STAGE_BIN"
    xdg-open "$FALLBACK_URL" >/dev/null 2>&1 || true
    exit 1
fi

nohup "$TARGET_EXE" >/dev/null 2>&1 &
rm -f "$0"
"#
}

enum ApplyOutcome {
    Restarting,
    OpenedFallback,
}

#[cfg(unix)]
fn spawn_detached_bash(script_path: &Path, args: &[&Path], fallback_url: &str) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new("bash");
    cmd.arg(script_path);
    for a in args {
        cmd.arg(a);
    }
    cmd.arg(fallback_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    cmd.spawn().map(|_| ())
}

fn spawn_apply_script(staged_path: &Path, fallback_url: &str) -> Result<(), String> {
    if !staged_path.is_file() {
        return Err("staged archive missing".to_string());
    }
    let current_exe =
        std::env::current_exe().map_err(|e| format!("cannot locate current_exe: {e}"))?;
    let pid = std::process::id();
    let pid_str = pid.to_string();
    let cache_dir = staged_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(update_cache_dir);
    fs::create_dir_all(&cache_dir).map_err(|e| format!("cannot access cache dir: {e}"))?;

    #[cfg(target_os = "macos")]
    {
        let app_bundle = find_macos_app_bundle(&current_exe)
            .ok_or_else(|| "not running inside a .app bundle".to_string())?;
        let parent = app_bundle
            .parent()
            .ok_or_else(|| "app bundle has no parent directory".to_string())?;
        if !dir_is_writable(parent) {
            return Err(format!("directory not writable: {}", parent.display()));
        }
        let script_path = cache_dir.join(format!("apply-update-{pid}.sh"));
        fs::write(&script_path, macos_apply_script())
            .map_err(|e| format!("failed to write apply script: {e}"))?;
        let pid_path = PathBuf::from(&pid_str);
        spawn_detached_bash(&script_path, &[&pid_path, staged_path, &app_bundle], fallback_url)
            .map_err(|e| format!("failed to launch updater helper: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_FLAGS: u32 = 0x0800_0000 | 0x0000_0008;
        let exe_dir = current_exe
            .parent()
            .ok_or_else(|| "executable has no parent directory".to_string())?;
        if !dir_is_writable(exe_dir) {
            return Err(format!("directory not writable: {}", exe_dir.display()));
        }
        let script_path = cache_dir.join(format!("apply-update-{pid}.ps1"));
        fs::write(&script_path, windows_apply_script())
            .map_err(|e| format!("failed to write apply script: {e}"))?;
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&script_path)
            .arg(&pid_str)
            .arg(staged_path)
            .arg(&current_exe)
            .arg(fallback_url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_FLAGS)
            .spawn()
            .map_err(|e| format!("failed to launch powershell updater: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        let exe_dir = current_exe
            .parent()
            .ok_or_else(|| "executable has no parent directory".to_string())?;
        if !dir_is_writable(exe_dir) {
            return Err(format!("directory not writable: {}", exe_dir.display()));
        }
        let script_path = cache_dir.join(format!("apply-update-{pid}.sh"));
        fs::write(&script_path, linux_apply_script())
            .map_err(|e| format!("failed to write apply script: {e}"))?;
        let pid_path = PathBuf::from(&pid_str);
        spawn_detached_bash(&script_path, &[&pid_path, staged_path, &current_exe], fallback_url)
            .map_err(|e| format!("failed to launch updater helper: {e}"))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (staged_path, fallback_url, current_exe, pid_str);
        Err("self-replace unsupported on this platform".to_string())
    }
}

fn apply_staged_update_or_fallback(staged_path: &Path, fallback_url: &str) -> ApplyOutcome {
    match spawn_apply_script(staged_path, fallback_url) {
        Ok(()) => ApplyOutcome::Restarting,
        Err(_) => {
            open_url_in_browser(fallback_url);
            ApplyOutcome::OpenedFallback
        }
    }
}

/// Shared UI-readable update status string + one-shot manual trigger for Pause -> Options -> SYSTEM.
static SHARED_UPDATE_LABEL: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();
static MANUAL_UPDATE_REQUEST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn set_shared_update_label(label: impl Into<String>) {
    if let Ok(mut guard) = SHARED_UPDATE_LABEL
        .get_or_init(|| Mutex::new("AUTO: READY".to_string()))
        .lock()
    {
        *guard = label.into();
    }
}

/// Returns the short status label shown on the `UPDATE` row of Pause -> Options -> `3. SYSTEM`.
pub fn update_status_label() -> String {
    SHARED_UPDATE_LABEL
        .get_or_init(|| Mutex::new("CHECK >".to_string()))
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| "CHECK >".to_string())
}

/// Signals an immediate update check (or apply if already staged) from Pause -> Options -> `3. SYSTEM`.
pub fn request_update_action() {
    MANUAL_UPDATE_REQUEST.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Consumes any pending manual update request (used by both desktop `tick_update_checker` and Android JNI).
pub fn take_update_request() -> bool {
    MANUAL_UPDATE_REQUEST.swap(false, std::sync::atomic::Ordering::SeqCst)
}

pub fn tick_update_checker(
    mut checker: ResMut<UpdateChecker>,
    keys: Res<ButtonInput<KeyCode>>,
    screen: Option<Res<Screen>>,
    mut exit: Option<ResMut<Messages<AppExit>>>,
) {
    let received = checker
        .rx
        .as_ref()
        .and_then(|rx| rx.lock().ok())
        .and_then(|guard| guard.try_recv().ok());
    if let Some(next_status) = received {
        if let UpdateStatus::Available { download_url, .. } = &next_status {
            checker.fallback_url = download_url.clone();
        }
        match &next_status {
            UpdateStatus::UpToDate => set_shared_update_label("UP TO DATE"),
            UpdateStatus::Available { version, .. } => {
                set_shared_update_label(format!("GET v{version} >"))
            }
            UpdateStatus::ReadyToApply { version, .. } => {
                set_shared_update_label(format!("APPLY v{version} >"))
            }
            UpdateStatus::Failed(_) => set_shared_update_label("RETRY >"),
            UpdateStatus::Checking => set_shared_update_label("CHECKING..."),
            UpdateStatus::Idle => set_shared_update_label("CHECK >"),
        }
        checker.status = next_status;
        checker.rx = None;
    }

    let manual_trigger = take_update_request();
    if manual_trigger {
        match &checker.status {
            UpdateStatus::ReadyToApply { staged_path, .. } => {
                let fallback_url = checker.fallback_url.clone();
                match apply_staged_update_or_fallback(staged_path, &fallback_url) {
                    ApplyOutcome::Restarting => {
                        checker.applying = true;
                        set_shared_update_label("APPLYING...");
                        if let Some(ref mut exit_msgs) = exit {
                            exit_msgs.write(AppExit::Success);
                        }
                    }
                    ApplyOutcome::OpenedFallback => {
                        checker.opened = true;
                    }
                }
                return;
            }
            UpdateStatus::Checking => return,
            _ => {
                let (tx, rx) = mpsc::channel();
                checker.status = UpdateStatus::Checking;
                checker.rx = Some(Mutex::new(rx));
                set_shared_update_label("CHECKING...");
                thread::spawn(move || {
                    let _ = tx.send(fetch_and_stage_update(DEFAULT_MANIFEST_URL, CURRENT_VERSION));
                });
                return;
            }
        }
    }

    let on_menu_screen = screen.as_deref().is_none_or(|s| *s == Screen::Menus);
    if on_menu_screen && keys.just_pressed(KeyCode::F10) && checker.wants_f10() {
        let fallback_url = checker.fallback_url.clone();
        match &checker.status {
            UpdateStatus::ReadyToApply { staged_path, .. } => {
                match apply_staged_update_or_fallback(staged_path, &fallback_url) {
                    ApplyOutcome::Restarting => {
                        checker.applying = true;
                        if let Some(ref mut exit_msgs) = exit {
                            exit_msgs.write(AppExit::Success);
                        }
                    }
                    ApplyOutcome::OpenedFallback => {
                        checker.opened = true;
                    }
                }
            }
            UpdateStatus::Available { download_url, .. } => {
                open_url_in_browser(download_url);
                checker.opened = true;
            }
            _ => {}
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
    let msg = match &checker.status {
        UpdateStatus::ReadyToApply { version, .. } => {
            if checker.opened {
                format!("LOGMMO v{version} OPENED IN BROWSER")
            } else if checker.applying {
                format!("APPLYING LOGMMO v{version} - RESTARTING...")
            } else {
                format!("LOGMMO v{version} READY - PRESS F10 TO RESTART & APPLY")
            }
        }
        UpdateStatus::Available { version, .. } => {
            if checker.opened {
                format!("LOGMMO v{version} OPENED IN BROWSER")
            } else {
                format!("LOGMMO v{version} AVAILABLE - PRESS F10 TO UPDATE")
            }
        }
        _ => return,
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
        [12, 24, 48, 232],
    );
    fill_rect_in(
        data,
        width,
        height,
        0,
        y0,
        width as i32,
        1,
        [255, 210, 80, 220],
    );
    draw_ascii_in(
        data,
        width,
        height,
        &text.small,
        &msg,
        4,
        y0 + 3 - 16,
        ALIGN_LEFT,
        [255, 224, 96, 255],
    );
}

impl Drop for UpdateChecker {
    fn drop(&mut self) {
        // Silent apply-on-exit: if a verified update is already staged and the user did not
        // disable auto-apply (`LOGMMO_NO_AUTO_APPLY=1`), atomically swap the app on exit so
        // the next launch is silently on the newest release.
        if self.applying || std::env::var_os("LOGMMO_NO_AUTO_APPLY").is_some() {
            return;
        }
        if let UpdateStatus::ReadyToApply { staged_path, .. } = &self.status {
            let _ = spawn_apply_script(staged_path, &self.fallback_url);
        }
    }
}

#[cfg(test)]
mod delta_patch_tests {
    use super::*;

    #[test]
    fn lmd1_delta_patch_reconstructs_target_and_verifies_sha256() {
        let base = b"LogMMO-v0.1.0-alpha.5-payload-bytes";
        let expected = b"LogMMO-v0.1.0-alpha.6-payload-bytes!";
        let mut patch = Vec::new();
        patch.extend_from_slice(b"LMD1");
        patch.extend_from_slice(&(expected.len() as u64).to_le_bytes());
        // Copy "LogMMO-v0.1.0-alpha." (20 bytes at offset 0)
        patch.push(0x01);
        patch.extend_from_slice(&0u32.to_le_bytes());
        patch.extend_from_slice(&20u32.to_le_bytes());
        // Insert "6"
        patch.push(0x02);
        patch.extend_from_slice(&1u32.to_le_bytes());
        patch.extend_from_slice(b"6");
        // Copy "-payload-bytes" (14 bytes at offset 21)
        patch.push(0x01);
        patch.extend_from_slice(&21u32.to_le_bytes());
        patch.extend_from_slice(&14u32.to_le_bytes());
        // Insert "!"
        patch.push(0x02);
        patch.extend_from_slice(&1u32.to_le_bytes());
        patch.extend_from_slice(b"!");

        let patched = apply_delta_patch(base, &patch).expect("patch applies");
        assert_eq!(patched.as_slice(), expected);
        assert_eq!(sha256_hex(&patched), sha256_hex(expected));
    }
}
