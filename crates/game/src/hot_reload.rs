//! Live asset hot-reloader for sprites, projectiles, map content, and UI art.
//!
//! Polls key asset modification times every 30 ticks (~0.5s) or immediately on `F5`,
//! reloading `FieldScene` assets in-place without restarting the window or losing game state.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use bevy::prelude::*;

use crate::field_screen::FieldScene;

const POLL_INTERVAL_TICKS: u32 = 30;

#[derive(Resource)]
pub struct AssetHotReloader {
    assets_dir: PathBuf,
    tick: u32,
    last_stamp: Option<SystemTime>,
}

impl AssetHotReloader {
    #[must_use]
    pub fn new(assets_dir: PathBuf) -> Self {
        let last_stamp = latest_asset_mtime(&assets_dir);
        Self {
            assets_dir,
            tick: 0,
            last_stamp,
        }
    }
}

fn watched_paths(assets_dir: &Path) -> [PathBuf; 4] {
    [
        assets_dir.join("sprites/sprites.json"),
        assets_dir.join("sprites/projectiles/frames"),
        assets_dir.join("content/rom-content.json"),
        assets_dir.join("ui"),
    ]
}

fn dir_or_file_mtime(path: &Path) -> Option<SystemTime> {
    let meta = fs::metadata(path).ok()?;
    let mut best = meta.modified().ok();
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            if let Ok(m) = entry.metadata().and_then(|md| md.modified()) {
                best = Some(best.map_or(m, |cur| cur.max(m)));
            }
        }
    }
    best
}

fn latest_asset_mtime(assets_dir: &Path) -> Option<SystemTime> {
    let mut best: Option<SystemTime> = None;
    for path in watched_paths(assets_dir) {
        if let Some(t) = dir_or_file_mtime(&path) {
            best = Some(best.map_or(t, |cur| cur.max(t)));
        }
    }
    best
}

pub fn tick_hot_reload(
    keys: Res<ButtonInput<KeyCode>>,
    mut reloader: ResMut<AssetHotReloader>,
    mut field: ResMut<FieldScene>,
) {
    let forced = keys.just_pressed(KeyCode::F5);
    reloader.tick = reloader.tick.wrapping_add(1);
    if !forced && !reloader.tick.is_multiple_of(POLL_INTERVAL_TICKS) {
        return;
    }
    let current = latest_asset_mtime(&reloader.assets_dir);
    if !forced && current == reloader.last_stamp {
        return;
    }
    reloader.last_stamp = current;
    let started = Instant::now();
    match field.reload_assets(&reloader.assets_dir) {
        Ok(()) => {
            eprintln!(
                "[hot-reload] Reloaded sprites, projectiles, and map content in {}ms",
                started.elapsed().as_millis()
            );
        }
        Err(error) => {
            eprintln!("[hot-reload] Asset reload failed (keeping previous state): {error}");
        }
    }
}
