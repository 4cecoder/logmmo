//! 6-Year-Old-Proof Plug-and-Play Desktop BYOR Cartridge Auto-Discovery & Setup UI.
//!
//! Automatically scans standard user folders (`~/Downloads`, `~/Desktop`, `~/Documents`,
//! `~/ROMs`, and the current working directory) up to max depth 2 for `.gba` cartridges
//! whose GBA header matches Dragon Ball Z: Buu's Fury (`DBZBUUSFURY` / `BG3E`, `BG3P`, `BG3J`).
//!
//! When a valid cartridge is found, surfaces a 1-click / press-Enter prompt immediately:
//! `"Found Cartridge: <filename> — Click to Insert & Play!"`
//! while keeping drag-and-drop and manual OS file picking available.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use bevy::asset::RenderAssetUsages;
use bevy::image::Image;
use bevy::input::ButtonInput;
use bevy::input::mouse::MouseButton;
use bevy::prelude::{
    Assets, Camera2d, Commands, KeyCode, MessageReader, Query, Res, ResMut, Resource, Sprite,
    Transform, Vec3, With,
};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::{FileDragAndDrop, PrimaryWindow, Window};
use buus_formats::byor_extract::{EXPECTED_GAME_TITLE, validate_rom_bytes};
use buus_formats::carver::carve_rom_bundle;

use crate::gameplay::GameImage;
use crate::launcher_config::LauncherConfig;

pub const MAX_SCAN_DEPTH: usize = 2;
const MAX_ENTRIES_PER_ROOT: usize = 2_000;
const HEADER_READ_LEN: usize = 0xC0;
const MAX_PLAUSIBLE_ROM_BYTES: u64 = 32 * 1024 * 1024;

pub const BYOR_VIEW_WIDTH: usize = 480;
pub const BYOR_VIEW_HEIGHT: usize = 270;

const PRIMARY_BTN_RECT: [i32; 4] = [36, 110, 444, 152];
const BROWSE_BTN_RECT: [i32; 4] = [36, 166, 232, 194];
const RESCAN_BTN_RECT: [i32; 4] = [248, 166, 444, 194];

/// Supported Buu's Fury cartridge regions recognized by header code.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RomRegion {
    /// US release (`BG3E`) - preferred.
    Us,
    /// European release (`BG3P`).
    Europe,
    /// Japanese release (`BG3J`).
    Japan,
}

impl RomRegion {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Us => "BG3E",
            Self::Europe => "BG3P",
            Self::Japan => "BG3J",
        }
    }

    pub const fn from_code(code: &[u8]) -> Option<Self> {
        match code {
            b"BG3E" => Some(Self::Us),
            b"BG3P" => Some(Self::Europe),
            b"BG3J" => Some(Self::Japan),
            _ => None,
        }
    }
}

/// A discovered `.gba` cartridge matching the Buu's Fury ROM header.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RomCandidate {
    pub path: PathBuf,
    pub file_name: String,
    pub game_title: String,
    pub game_code: String,
    pub region: RomRegion,
    pub size_bytes: u64,
}

/// Returns true if the core extracted assets required by the desktop game exist in `assets_dir`.
pub fn assets_are_ready(assets_dir: &Path) -> bool {
    assets_dir.join("fonts").join("fonts.json").is_file()
        && assets_dir.join("text").join("strings.json").is_file()
        && (assets_dir.join("content").join("rom-content.json").is_file()
            || assets_dir.join("content").join("manifest.json").is_file())
}

/// Returns the standard user folders scanned for `.gba` cartridges:
/// `~/Downloads`, `~/Desktop`, `~/Documents`, `~/ROMs`, and the current working directory.
pub fn standard_rom_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if let Some(home) = home {
        for sub in ["Downloads", "Desktop", "Documents", "ROMs"] {
            let candidate = home.join(sub);
            if candidate.is_dir() && !dirs.contains(&candidate) {
                dirs.push(candidate);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir()
        && cwd.is_dir()
        && !dirs.contains(&cwd)
    {
        dirs.push(cwd);
    }
    dirs
}

/// Safely inspects a `.gba` file's 192-byte header without loading the whole ROM into RAM.
pub fn inspect_rom_header(path: &Path) -> Option<RomCandidate> {
    let ext = path.extension()?.to_str()?;
    if !ext.eq_ignore_ascii_case("gba") {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let size_bytes = meta.len();
    if size_bytes < 0xB0 || size_bytes > MAX_PLAUSIBLE_ROM_BYTES {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut header = [0u8; HEADER_READ_LEN];
    let to_read = (size_bytes as usize).min(HEADER_READ_LEN);
    file.read_exact(&mut header[..to_read]).ok()?;

    let title_raw = &header[0xA0..0xAC];
    let code_raw = &header[0xAC..0xB0];
    if title_raw != EXPECTED_GAME_TITLE {
        return None;
    }
    let region = RomRegion::from_code(code_raw)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("buus_fury.gba")
        .to_string();

    Some(RomCandidate {
        path: path.to_path_buf(),
        file_name,
        game_title: "DBZBUUSFURY".to_string(),
        game_code: region.code().to_string(),
        region,
        size_bytes,
    })
}

/// Scans a single directory non-recursively up to `max_depth` levels deep for Buu's Fury `.gba` ROMs.
///
/// Depth `0` checks files directly inside `root`; depth `1` checks immediate subdirectories;
/// depth `2` checks grandchildren. Hidden directories and directory symlinks are skipped.
pub fn scan_dir_for_rom_candidates(root: &Path, max_depth: usize) -> Vec<RomCandidate> {
    let mut found = Vec::new();
    if !root.is_dir() {
        return found;
    }
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));
    let mut visited_entries: usize = 0;

    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited_entries += 1;
            if visited_entries > MAX_ENTRIES_PER_ROOT {
                return found;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                if depth < max_depth {
                    let is_hidden = entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with('.'));
                    if !is_hidden {
                        queue.push_back((path, depth + 1));
                    }
                }
            } else if file_type.is_file()
                && let Some(candidate) = inspect_rom_header(&path)
            {
                found.push(candidate);
            }
        }
    }

    found
}

/// Scans a list of root directories with [`MAX_SCAN_DEPTH`], deduplicates, and sorts US (`BG3E`) first.
pub fn scan_roots_for_rom_candidates(roots: &[PathBuf]) -> Vec<RomCandidate> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut all = Vec::new();
    for root in roots {
        for candidate in scan_dir_for_rom_candidates(root, MAX_SCAN_DEPTH) {
            let key = fs::canonicalize(&candidate.path).unwrap_or_else(|_| candidate.path.clone());
            if seen.insert(key) {
                all.push(candidate);
            }
        }
    }
    all.sort_by(|a, b| {
        a.region
            .cmp(&b.region)
            .then_with(|| a.file_name.cmp(&b.file_name))
            .then_with(|| a.path.cmp(&b.path))
    });
    all
}

/// Scans standard desktop user folders (`~/Downloads`, `~/Desktop`, `~/Documents`, `~/ROMs`, CWD)
/// up to depth 2 for valid Dragon Ball Z: Buu's Fury `.gba` cartridges.
pub fn scan_for_rom_candidates() -> Vec<RomCandidate> {
    scan_roots_for_rom_candidates(&standard_rom_search_dirs())
}

/// Outcome of validating and inserting a user-supplied cartridge.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InsertOutcome {
    pub rom_path: PathBuf,
    pub carved_files: usize,
}

/// Validates a `.gba` ROM, carves the pure-Rust BYOR bundle into `assets_dir`, and updates `LauncherConfig`.
pub fn insert_rom_cartridge(
    rom_path: &Path,
    assets_dir: &Path,
    config_path: &Path,
) -> Result<InsertOutcome, String> {
    let bytes = fs::read(rom_path).map_err(|e| format!("Could not read cartridge: {e}"))?;
    validate_rom_bytes(&bytes).map_err(|e| e.to_string())?;
    let carved = carve_rom_bundle(&bytes).map_err(|e| e.to_string())?;
    for file in &carved {
        let dest = assets_dir.join(&file.rel_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create asset dir {}: {e}", parent.display()))?;
        }
        fs::write(&dest, &file.bytes)
            .map_err(|e| format!("Could not write {}: {e}", dest.display()))?;
    }
    let mut config = LauncherConfig::load(config_path);
    config.onboarding_completed = true;
    config.assets_dir = assets_dir.to_path_buf();
    config.rom_path = Some(rom_path.to_path_buf());
    let _ = config.save(config_path);

    Ok(InsertOutcome {
        rom_path: rom_path.to_path_buf(),
        carved_files: carved.len(),
    })
}

/// Returns the default persistent launcher config path (`launcher_config.json`).
pub fn default_launcher_config_path() -> PathBuf {
    PathBuf::from("launcher_config.json")
}

/// Live Bevy state for the plug-and-play BYOR Cartridge Setup screen.
#[derive(Resource)]
pub struct ByorLauncherState {
    pub candidates: Vec<RomCandidate>,
    pub selected_index: usize,
    pub assets_dir: PathBuf,
    pub config_path: PathBuf,
    pub status_message: String,
    pub error_message: Option<String>,
    pub inserted_rom: Option<PathBuf>,
    picker_rx: Option<Mutex<Receiver<Option<PathBuf>>>>,
}

impl ByorLauncherState {
    /// Initializes the BYOR setup state and runs automatic cartridge discovery immediately.
    pub fn discover(assets_dir: PathBuf, config_path: PathBuf) -> Self {
        let candidates = scan_for_rom_candidates();
        Self::with_candidates(assets_dir, config_path, candidates)
    }

    /// Initializes the BYOR setup state with a precomputed list of candidates (for tests).
    pub fn with_candidates(
        assets_dir: PathBuf,
        config_path: PathBuf,
        candidates: Vec<RomCandidate>,
    ) -> Self {
        let status_message = if candidates.is_empty() {
            "Drop your Buu's Fury (.gba) file here or press B to browse.".to_string()
        } else {
            "Cartridge auto-discovered! Click the gold banner or press Enter.".to_string()
        };
        Self {
            candidates,
            selected_index: 0,
            assets_dir,
            config_path,
            status_message,
            error_message: None,
            inserted_rom: None,
            picker_rx: None,
        }
    }

    /// Returns the currently highlighted cartridge candidate, if any.
    pub fn selected_candidate(&self) -> Option<&RomCandidate> {
        self.candidates.get(self.selected_index)
    }

    /// Formats the 1-click / press-Enter banner text for the discovered cartridge.
    pub fn found_cartridge_banner(&self) -> Option<String> {
        let candidate = self.selected_candidate()?;
        Some(format!(
            "Found Cartridge: {} — Click to Insert & Play!",
            candidate.file_name
        ))
    }

    /// Re-runs standard folder discovery.
    pub fn rescan(&mut self) {
        self.candidates = scan_for_rom_candidates();
        self.selected_index = 0;
        self.error_message = None;
        self.status_message = if self.candidates.is_empty() {
            "No Buu's Fury cartridge found in standard folders. Drop .gba or press B.".to_string()
        } else {
            format!("Found {} Buu's Fury cartridge(s)!", self.candidates.len())
        };
    }

    /// Attempts to validate and insert the given cartridge path.
    pub fn try_insert_path(&mut self, path: &Path) {
        self.error_message = None;
        match insert_rom_cartridge(path, &self.assets_dir, &self.config_path) {
            Ok(outcome) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("cartridge.gba");
                self.inserted_rom = Some(outcome.rom_path);
                self.status_message = format!(
                    "Inserted {name} ({} assets carved)! Relaunch to play.",
                    outcome.carved_files
                );
            }
            Err(err) => {
                self.error_message = Some(err);
            }
        }
    }

    /// Launches the native OS file picker in a background thread (if not already open).
    pub fn open_file_picker(&mut self) {
        if self.picker_rx.is_some() {
            return;
        }
        self.status_message = "Waiting for file picker selection...".to_string();
        self.picker_rx = Some(Mutex::new(spawn_native_rom_picker()));
    }
}

fn spawn_native_rom_picker() -> Receiver<Option<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("logmmo-rom-picker".to_string())
        .spawn(move || {
            let picked = pick_rom_file_blocking();
            let _ = tx.send(picked);
        });
    rx
}

fn pick_rom_file_blocking() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let script = r#"POSIX path of (choose file of type {"gba"} with prompt "Select Dragon Ball Z: Buu's Fury (.gba) Cartridge")"#;
        let out = Command::new("osascript").args(["-e", script]).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!raw.is_empty()).then(|| PathBuf::from(raw))
    }

    #[cfg(target_os = "windows")]
    {
        let script = concat!(
            "Add-Type -AssemblyName System.Windows.Forms; ",
            "$d = New-Object System.Windows.Forms.OpenFileDialog; ",
            "$d.Filter = 'GBA Cartridges (*.gba)|*.gba|All Files (*.*)|*.*'; ",
            "$d.Title = 'Select Dragon Ball Z: Buu''s Fury Cartridge'; ",
            "if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }"
        );
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!raw.is_empty()).then(|| PathBuf::from(raw))
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = Command::new("zenity")
            .args([
                "--file-selection",
                "--title=Select Dragon Ball Z: Buu's Fury (.gba) Cartridge",
                "--file-filter=GBA Cartridges | *.gba *.GBA",
            ])
            .output()
            && out.status.success()
        {
            let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !raw.is_empty() {
                return Some(PathBuf::from(raw));
            }
        }
        let out = Command::new("kdialog")
            .args(["--getopenfilename", ".", "*.gba *.GBA | GBA Cartridges"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!raw.is_empty()).then(|| PathBuf::from(raw))
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// Startup system that initializes the 480x270 BYOR Cartridge Setup framebuffer.
pub fn setup_byor_screen(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let image = Image::new(
        Extent3d {
            width: BYOR_VIEW_WIDTH as u32,
            height: BYOR_VIEW_HEIGHT as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        vec![0; BYOR_VIEW_WIDTH * BYOR_VIEW_HEIGHT * 4],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    let texture = images.add(image);
    commands.insert_resource(GameImage(texture.clone()));
    commands.spawn(Camera2d);
    commands.spawn((
        Sprite::from_image(texture),
        Transform::from_scale(Vec3::splat(2.5)),
    ));
}

/// Update system handling 1-click/Enter insertion, drag-and-drop, and manual file picking.
pub fn tick_byor_launcher(
    mut state: ResMut<ByorLauncherState>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut dnd_events: MessageReader<FileDragAndDrop>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    // 1. Poll background file picker result.
    let picked = state
        .picker_rx
        .as_ref()
        .and_then(|rx| rx.lock().ok())
        .and_then(|guard| guard.try_recv().ok());
    if let Some(choice) = picked {
        state.picker_rx = None;
        if let Some(path) = choice {
            state.try_insert_path(&path);
        } else {
            state.status_message =
                "File picker cancelled. Drop a .gba file or press Enter/B.".to_string();
        }
    }

    // 2. Handle OS drag-and-drop onto the window.
    for event in dnd_events.read() {
        if let FileDragAndDrop::DroppedFile { path_buf, .. } = event {
            state.try_insert_path(path_buf);
        }
    }

    // 3. Cycle multiple auto-discovered cartridges with Up/Down arrows.
    if state.candidates.len() > 1 {
        if keys.just_pressed(KeyCode::ArrowDown) {
            state.selected_index = (state.selected_index + 1) % state.candidates.len();
        } else if keys.just_pressed(KeyCode::ArrowUp) {
            state.selected_index =
                (state.selected_index + state.candidates.len() - 1) % state.candidates.len();
        }
    }

    // 4. Keyboard shortcuts: Enter/Space = Insert auto-discovered, B = Browse, R = Rescan.
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::Space) {
        if let Some(path) = state.selected_candidate().map(|c| c.path.clone()) {
            state.try_insert_path(&path);
        } else {
            state.open_file_picker();
        }
    } else if keys.just_pressed(KeyCode::KeyB) {
        state.open_file_picker();
    } else if keys.just_pressed(KeyCode::KeyR) {
        state.rescan();
    }

    // 5. Mouse click hit-testing against the 480x270 virtual UI canvas.
    if mouse.just_pressed(MouseButton::Left)
        && let Ok(window) = windows.single()
        && let Some(cursor) = window.cursor_position()
    {
        let w = window.width().max(1.0);
        let h = window.height().max(1.0);
        let vx = ((cursor.x / w) * BYOR_VIEW_WIDTH as f32) as i32;
        let vy = ((cursor.y / h) * BYOR_VIEW_HEIGHT as f32) as i32;
        if rect_contains(PRIMARY_BTN_RECT, vx, vy) {
            if let Some(path) = state.selected_candidate().map(|c| c.path.clone()) {
                state.try_insert_path(&path);
            } else {
                state.open_file_picker();
            }
        } else if rect_contains(BROWSE_BTN_RECT, vx, vy) {
            state.open_file_picker();
        } else if rect_contains(RESCAN_BTN_RECT, vx, vy) {
            state.rescan();
        }
    }
}

fn rect_contains(rect: [i32; 4], x: i32, y: i32) -> bool {
    x >= rect[0] && x < rect[2] && y >= rect[1] && y < rect[3]
}

/// Renders the self-contained BYOR Cartridge Setup screen (works with zero extracted ROM assets).
pub fn render_byor_launcher(
    state: Res<ByorLauncherState>,
    game_image: Option<Res<GameImage>>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(game_image) = game_image else {
        return;
    };
    let Some(mut image) = images.get_mut(&game_image.0) else {
        return;
    };
    let w = image.width() as usize;
    let h = image.height() as usize;
    if w != BYOR_VIEW_WIDTH || h != BYOR_VIEW_HEIGHT {
        return;
    }
    let Some(data) = image.data.as_mut() else {
        return;
    };

    // Deep-navy DBZ backdrop + warm gold top/bottom accent bars.
    fill_rect(data, w, h, 0, 0, w as i32, h as i32, [10, 16, 36, 255]);
    fill_rect(data, w, h, 0, 0, w as i32, 4, [244, 178, 36, 255]);
    fill_rect(data, w, h, 0, h as i32 - 4, w as i32, 4, [244, 178, 36, 255]);
    fill_rect(data, w, h, 20, 18, w as i32 - 40, h as i32 - 36, [18, 28, 60, 255]);

    draw_text_5x7(
        data,
        w,
        h,
        "LOGMMO - CARTRIDGE SETUP (BYOR)",
        36,
        32,
        2,
        [255, 224, 96, 255],
    );
    draw_text_5x7(
        data,
        w,
        h,
        "BRING YOUR OWN BUU'S FURY (.GBA) CARTRIDGE",
        36,
        56,
        1,
        [188, 212, 248, 255],
    );
    draw_text_5x7(
        data,
        w,
        h,
        "DRAG & DROP A .GBA FILE ANYWHERE ON THIS WINDOW",
        36,
        74,
        1,
        [156, 184, 224, 255],
    );

    // Primary 1-Click / Press Enter Auto-Discovered Cartridge Banner
    if let Some(banner) = state.found_cartridge_banner() {
        fill_rect(
            data,
            w,
            h,
            PRIMARY_BTN_RECT[0],
            PRIMARY_BTN_RECT[1],
            PRIMARY_BTN_RECT[2] - PRIMARY_BTN_RECT[0],
            PRIMARY_BTN_RECT[3] - PRIMARY_BTN_RECT[1],
            [236, 168, 28, 255],
        );
        fill_rect(
            data,
            w,
            h,
            PRIMARY_BTN_RECT[0] + 2,
            PRIMARY_BTN_RECT[1] + 2,
            PRIMARY_BTN_RECT[2] - PRIMARY_BTN_RECT[0] - 4,
            PRIMARY_BTN_RECT[3] - PRIMARY_BTN_RECT[1] - 4,
            [36, 54, 102, 255],
        );
        let ascii_banner = banner.replace('—', "-");
        let clipped = clip_text(&ascii_banner, 62);
        draw_text_5x7(
            data,
            w,
            h,
            &clipped,
            PRIMARY_BTN_RECT[0] + 10,
            PRIMARY_BTN_RECT[1] + 12,
            1,
            [255, 232, 112, 255],
        );
        draw_text_5x7(
            data,
            w,
            h,
            "PRESS ENTER OR CLICK HERE TO INSERT & PLAY",
            PRIMARY_BTN_RECT[0] + 10,
            PRIMARY_BTN_RECT[1] + 26,
            1,
            [230, 242, 255, 255],
        );
    } else {
        fill_rect(
            data,
            w,
            h,
            PRIMARY_BTN_RECT[0],
            PRIMARY_BTN_RECT[1],
            PRIMARY_BTN_RECT[2] - PRIMARY_BTN_RECT[0],
            PRIMARY_BTN_RECT[3] - PRIMARY_BTN_RECT[1],
            [32, 46, 84, 255],
        );
        draw_text_5x7(
            data,
            w,
            h,
            "NO CARTRIDGE AUTO-DETECTED IN DOWNLOADS/DESKTOP/ROMS",
            PRIMARY_BTN_RECT[0] + 10,
            PRIMARY_BTN_RECT[1] + 16,
            1,
            [200, 214, 240, 255],
        );
    }

    // Secondary buttons: Browse (B) & Rescan (R)
    fill_rect(
        data,
        w,
        h,
        BROWSE_BTN_RECT[0],
        BROWSE_BTN_RECT[1],
        BROWSE_BTN_RECT[2] - BROWSE_BTN_RECT[0],
        BROWSE_BTN_RECT[3] - BROWSE_BTN_RECT[1],
        [44, 72, 132, 255],
    );
    draw_text_5x7(
        data,
        w,
        h,
        "[B] BROWSE FOR .GBA ROM",
        BROWSE_BTN_RECT[0] + 12,
        BROWSE_BTN_RECT[1] + 10,
        1,
        [244, 248, 255, 255],
    );

    fill_rect(
        data,
        w,
        h,
        RESCAN_BTN_RECT[0],
        RESCAN_BTN_RECT[1],
        RESCAN_BTN_RECT[2] - RESCAN_BTN_RECT[0],
        RESCAN_BTN_RECT[3] - RESCAN_BTN_RECT[1],
        [44, 72, 132, 255],
    );
    draw_text_5x7(
        data,
        w,
        h,
        "[R] RESCAN FOLDERS",
        RESCAN_BTN_RECT[0] + 24,
        RESCAN_BTN_RECT[1] + 10,
        1,
        [244, 248, 255, 255],
    );

    // Status or error message footer
    if let Some(err) = &state.error_message {
        let clipped = clip_text(err, 66);
        draw_text_5x7(data, w, h, &clipped, 36, 214, 1, [255, 112, 112, 255]);
    } else {
        let clipped = clip_text(&state.status_message, 66);
        draw_text_5x7(data, w, h, &clipped, 36, 214, 1, [144, 244, 176, 255]);
    }
}

fn clip_text(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

fn fill_rect(
    frame: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    rect_w: i32,
    rect_h: i32,
    rgba: [u8; 4],
) {
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = (x + rect_w).clamp(0, width as i32) as usize;
    let y1 = (y + rect_h).clamp(0, height as i32) as usize;
    for py in y0..y1 {
        for px in x0..x1 {
            let idx = (py * width + px) * 4;
            if idx + 4 <= frame.len() {
                frame[idx..idx + 4].copy_from_slice(&rgba);
            }
        }
    }
}

fn draw_text_5x7(
    frame: &mut [u8],
    width: usize,
    height: usize,
    text: &str,
    x: i32,
    y: i32,
    scale: i32,
    rgba: [u8; 4],
) {
    let mut pen_x = x;
    for ch in text.chars() {
        let rows = glyph_5x7(ch.to_ascii_uppercase());
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits & (1 << (4 - rx))) != 0 {
                    fill_rect(
                        frame,
                        width,
                        height,
                        pen_x + rx * scale,
                        y + ry as i32 * scale,
                        scale,
                        scale,
                        rgba,
                    );
                }
            }
        }
        pen_x += 6 * scale;
    }
}

/// Minimal 5x7 uppercase ASCII bitmap font so the BYOR setup screen works with zero ROM assets.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buus_formats::byor_extract::EXPECTED_ROM_LEN;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "logmmo_byor_{label}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn write_synthetic_header_rom(path: &Path, title: &[u8; 12], code: &[u8; 4], len: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        let mut data = vec![0u8; len];
        data[0xA0..0xAC].copy_from_slice(title);
        data[0xAC..0xB0].copy_from_slice(code);
        fs::write(path, data).expect("write synthetic rom");
    }

    #[test]
    fn scan_finds_buus_fury_roms_up_to_depth_2_and_filters_invalid_files() {
        let root = unique_temp_dir("scan");

        // Depth 0: valid EU ROM (`BG3P`)
        let eu_rom = root.join("buus_eu.gba");
        write_synthetic_header_rom(&eu_rom, EXPECTED_GAME_TITLE, b"BG3P", 256);

        // Depth 1: valid US ROM (`BG3E`) - should sort first!
        let us_rom = root.join("gba").join("DBZ_Buus_Fury_US.GBA");
        write_synthetic_header_rom(&us_rom, EXPECTED_GAME_TITLE, b"BG3E", 256);

        // Depth 2: valid JP ROM (`BG3J`)
        let jp_rom = root.join("roms").join("gba").join("buus_jp.gba");
        write_synthetic_header_rom(&jp_rom, EXPECTED_GAME_TITLE, b"BG3J", 256);

        // Depth 3: valid header, but beyond MAX_SCAN_DEPTH (2) -> must NOT be scanned.
        let too_deep = root.join("a").join("b").join("c").join("too_deep.gba");
        write_synthetic_header_rom(&too_deep, EXPECTED_GAME_TITLE, b"BG3E", 256);

        // Invalid header `.gba` -> must be ignored.
        let other_gba = root.join("other_game.gba");
        write_synthetic_header_rom(&other_gba, b"OTHERGAME\0\0\0", b"XXXX", 256);

        // Wrong extension with valid header -> must be ignored.
        let wrong_ext = root.join("buus_fury.bin");
        write_synthetic_header_rom(&wrong_ext, EXPECTED_GAME_TITLE, b"BG3E", 256);

        // Hidden directory -> must be skipped.
        let hidden = root.join(".hidden").join("secret.gba");
        write_synthetic_header_rom(&hidden, EXPECTED_GAME_TITLE, b"BG3E", 256);

        let found = scan_roots_for_rom_candidates(&[root.clone()]);
        assert_eq!(found.len(), 3, "expected US, EU, and JP ROMs within depth 2");
        assert_eq!(found[0].region, RomRegion::Us);
        assert_eq!(found[0].game_code, "BG3E");
        assert_eq!(found[0].file_name, "DBZ_Buus_Fury_US.GBA");
        assert_eq!(found[1].region, RomRegion::Europe);
        assert_eq!(found[1].game_code, "BG3P");
        assert_eq!(found[2].region, RomRegion::Japan);
        assert_eq!(found[2].game_code, "BG3J");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn found_cartridge_banner_formats_kid_friendly_prompt() {
        let candidate = RomCandidate {
            path: PathBuf::from("/tmp/BuusFury.gba"),
            file_name: "BuusFury.gba".to_string(),
            game_title: "DBZBUUSFURY".to_string(),
            game_code: "BG3E".to_string(),
            region: RomRegion::Us,
            size_bytes: EXPECTED_ROM_LEN as u64,
        };
        let state = ByorLauncherState::with_candidates(
            PathBuf::from("assets"),
            PathBuf::from("launcher_config.json"),
            vec![candidate],
        );
        assert_eq!(
            state.found_cartridge_banner().as_deref(),
            Some("Found Cartridge: BuusFury.gba — Click to Insert & Play!")
        );

        let empty = ByorLauncherState::with_candidates(
            PathBuf::from("assets"),
            PathBuf::from("launcher_config.json"),
            Vec::new(),
        );
        assert_eq!(empty.found_cartridge_banner(), None);
    }

    #[test]
    fn insert_rom_cartridge_validates_carves_and_saves_launcher_config() {
        let root = unique_temp_dir("insert");
        let rom_path = root.join("DBZ_Buus_Fury.gba");
        write_synthetic_header_rom(&rom_path, EXPECTED_GAME_TITLE, b"BG3E", EXPECTED_ROM_LEN);

        let assets_dir = root.join("assets");
        let config_path = root.join("launcher_config.json");
        let outcome =
            insert_rom_cartridge(&rom_path, &assets_dir, &config_path).expect("insert succeeds");
        assert_eq!(outcome.rom_path, rom_path);
        assert!(outcome.carved_files >= 1);
        assert!(assets_dir.join("byor_manifest.json").is_file());

        let saved = LauncherConfig::load(&config_path);
        assert!(saved.onboarding_completed);
        assert_eq!(saved.rom_path.as_deref(), Some(rom_path.as_path()));

        let _ = fs::remove_dir_all(&root);
    }
}
