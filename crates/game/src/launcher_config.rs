//! Persistent multi-step LogMMO Launcher configuration schema.
//!
//! Covers all 5 configurable launcher flows:
//! 1. BYOR ROM & asset directory paths
//! 2. Display, aspect ratio, HUD skin, and GBA LCD scanline filter
//! 3. Controls & audio mix
//! 4. Online Co-Op / World Hub & Spatial Voice settings
//! 5. Auto-update channel & Bug Hub sync

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AspectPreset {
    Widescreen16x9,
    Classic4x3,
    NativeGba3x2,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HudSkin {
    RetinaHd,
    ClassicGba,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Alpha,
    Stable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LauncherConfig {
    pub onboarding_completed: bool,
    pub assets_dir: PathBuf,
    pub rom_path: Option<PathBuf>,
    pub aspect: AspectPreset,
    pub hud_skin: HudSkin,
    pub lcd_scanlines: bool,
    pub fullscreen: bool,
    pub music_volume: u8,
    pub sfx_volume: u8,
    pub player_name: String,
    pub coop_port: u16,
    pub spatial_voice_enabled: bool,
    pub noise_suppression: bool,
    pub update_channel: UpdateChannel,
    pub auto_check_updates: bool,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            assets_dir: PathBuf::from("assets"),
            rom_path: None,
            aspect: AspectPreset::Widescreen16x9,
            hud_skin: HudSkin::RetinaHd,
            lcd_scanlines: false,
            fullscreen: false,
            music_volume: 85,
            sfx_volume: 90,
            player_name: "ZFighter".to_string(),
            coop_port: 7777,
            spatial_voice_enabled: true,
            noise_suppression: true,
            update_channel: UpdateChannel::Alpha,
            auto_check_updates: true,
        }
    }
}

impl LauncherConfig {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string());
        fs::write(path, json)
    }
}
