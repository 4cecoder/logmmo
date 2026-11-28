//! In-game PC Bug Reporter & Screenshot Queue (`F2` to report, `F3` to view list).
//!
//! Captures the exact live RGBA framebuffer into a crisp PNG under `qa_bugs/shots/BUG-XXXX.png`,
//! records live telemetry (screen, map, player pixel coords, HP/KI, active technique, Zenie),
//! persists to `qa_bugs/bugs.json` + `qa_bugs/BUGS.md`, and watches `bugs.json` for external
//! agent resolutions so fixed bugs automatically clear from the Open list with an in-game toast.

use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bevy::asset::Assets;
use bevy::image::Image;
use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::{ButtonInput, KeyCode, MessageReader, Res, ResMut, Resource};
use serde::{Deserialize, Serialize};

use crate::field_screen::FieldScene;
use crate::game_text::{ALIGN_LEFT, GameText, draw_ascii_in, fill_rect_in};
use crate::gameplay::GameImage;
use crate::save_screen::SaveStore;
use crate::screen::Screen;

const CATEGORIES: &[&str] = &["BUG", "SOFTLOCK", "AUDIO", "VISUAL", "UX"];
const MAX_NOTE_CHARS: usize = 180;
const TOAST_FRAMES: u16 = 240; // 4 seconds at 60 Hz
const WATCH_POLL_INTERVAL_FRAMES: u16 = 15; // ~0.25s real-time polling at 60 Hz
const HUB_URL_ENV: &str = "BUUS_BUG_HUB_URL";
const HUB_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct BugTelemetry {
    pub screen: String,
    pub map: [u8; 3],
    pub player_pixels: [i32; 2],
    pub hp: [u16; 2],
    pub ki: [u16; 2],
    pub active_technique: u8,
    pub zenie: u32,
    #[serde(default)]
    pub player_pose: [usize; 2],
    #[serde(default)]
    pub object_count: usize,
    #[serde(default)]
    pub enemy_count: usize,
    #[serde(default)]
    pub duplicate_spawns: usize,
    #[serde(default)]
    pub map_layers: Vec<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BugEntry {
    pub id: String,
    /// `"open"` or `"fixed"`.
    pub status: String,
    pub category: String,
    pub note: String,
    /// Relative path inside `qa_bugs/` (e.g. `"shots/BUG-0001.png"`).
    pub screenshot: String,
    /// Optional GBA-compatible 8KB EEPROM save snapshot (`"saves/BUG-0001.eep"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_snapshot: Option<String>,
    pub telemetry: BugTelemetry,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct BugStore {
    pub next_id: u32,
    pub bugs: Vec<BugEntry>,
}

impl BugStore {
    pub fn load(root: &Path) -> Self {
        let path = root.join("bugs.json");
        let Ok(bytes) = fs::read(&path) else {
            return Self {
                next_id: 1,
                bugs: Vec::new(),
            };
        };
        serde_json::from_slice(&bytes).unwrap_or(Self {
            next_id: 1,
            bugs: Vec::new(),
        })
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        fs::create_dir_all(root.join("shots"))?;
        let json = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string());
        fs::write(root.join("bugs.json"), json)?;
        fs::write(root.join("BUGS.md"), self.render_markdown(root))?;
        Ok(())
    }

    pub fn add_bug(
        &mut self,
        root: &Path,
        category: &str,
        note: &str,
        telemetry: BugTelemetry,
        screenshot_rgba: Option<(u32, u32, &[u8])>,
        save_eep: Option<&[u8]>,
    ) -> std::io::Result<BugEntry> {
        let num = self.next_id.max(1);
        self.next_id = num + 1;
        let id = format!("BUG-{num:04}");
        let rel_shot = format!("shots/{id}.png");
        if let Some((w, h, rgba)) = screenshot_rgba {
            fs::create_dir_all(root.join("shots"))?;
            let png_bytes = encode_rgba_png_2x(w, h, rgba);
            fs::write(root.join(&rel_shot), png_bytes)?;
        }
        let save_snapshot = if let Some(eep) = save_eep {
            fs::create_dir_all(root.join("saves"))?;
            let rel_save = format!("saves/{id}.eep");
            fs::write(root.join(&rel_save), eep)?;
            Some(rel_save)
        } else {
            None
        };
        let entry = BugEntry {
            id,
            status: "open".to_string(),
            category: category.to_string(),
            note: note.trim().to_string(),
            screenshot: rel_shot,
            save_snapshot,
            telemetry,
            created_at: unix_now(),
            fixed_at: None,
            resolution: None,
        };
        self.bugs.push(entry.clone());
        self.save(root)?;
        Ok(entry)
    }

    pub fn mark_fixed(&mut self, root: &Path, id: &str, resolution: &str) -> std::io::Result<bool> {
        let Some(entry) = self.bugs.iter_mut().find(|b| b.id == id) else {
            return Ok(false);
        };
        entry.status = "fixed".to_string();
        entry.fixed_at = Some(unix_now());
        entry.resolution = Some(resolution.to_string());
        self.save(root)?;
        Ok(true)
    }

    pub fn open_bugs(&self) -> Vec<&BugEntry> {
        self.bugs.iter().filter(|b| b.status == "open").collect()
    }

    pub fn fixed_bugs(&self) -> Vec<&BugEntry> {
        self.bugs.iter().filter(|b| b.status != "open").collect()
    }

    fn render_markdown(&self, root: &Path) -> String {
        let abs_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let open = self.open_bugs();
        let fixed = self.fixed_bugs();
        let mut out = String::new();
        out.push_str("# Buu's Fury QA Bug Queue\n\n");
        out.push_str("Generated automatically by the in-game `F2` Bug Reporter and `scripts/bugs.py`.\n");
        out.push_str("Agents: run `uv run python scripts/bugs.py fix <BUG-ID> \"<resolution>\"` to clear an item live in-game.\n\n");
        out.push_str(&format!("## Open Bugs ({})\n\n", open.len()));
        if open.is_empty() {
            out.push_str("_No open bugs._\n\n");
        } else {
            for b in open {
                let shot_path = abs_root.join(&b.screenshot);
                out.push_str(&format!(
                    "- [ ] **{}** `[{}]` Map `({},{},{})` @ `({},{})` Tech `{}` HP `{}/{}`\n  - Note: {}\n  - Screenshot: [{}](file://{})\n",
                    b.id,
                    b.category,
                    b.telemetry.map[0],
                    b.telemetry.map[1],
                    b.telemetry.map[2],
                    b.telemetry.player_pixels[0],
                    b.telemetry.player_pixels[1],
                    b.telemetry.active_technique,
                    b.telemetry.hp[0],
                    b.telemetry.hp[1],
                    b.note,
                    b.screenshot,
                    shot_path.display()
                ));
            }
            out.push('\n');
        }
        out.push_str(&format!("## Fixed / Cleared ({})\n\n", fixed.len()));
        if fixed.is_empty() {
            out.push_str("_No cleared bugs yet._\n");
        } else {
            for b in fixed {
                let res = b.resolution.as_deref().unwrap_or("Fixed");
                out.push_str(&format!(
                    "- [x] **{}** `[{}]` {} -> _{}_\n",
                    b.id, b.category, b.note, res
                ));
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverlayTab {
    Compose,
    ListOpen,
    ListFixed,
}

#[derive(Resource)]
pub struct BugOverlay {
    pub root: PathBuf,
    pub open: bool,
    pub tab: OverlayTab,
    pub store: BugStore,
    pub note: String,
    pub category_idx: usize,
    pub list_cursor: usize,
    pub captured_frame: Option<(u32, u32, Vec<u8>)>,
    pub captured_save: Option<Vec<u8>>,
    pub captured_telemetry: BugTelemetry,
    pub debug_hud: bool,
    pub live_telemetry: BugTelemetry,
    pub toast: Option<(String, u16)>,
    last_mtime: Option<SystemTime>,
    poll_ticks: u16,
    known_open_ids: BTreeSet<String>,
}

impl BugOverlay {
    pub fn new(root: PathBuf) -> Self {
        let store = BugStore::load(&root);
        let known_open_ids = store
            .open_bugs()
            .into_iter()
            .map(|b| b.id.clone())
            .collect();
        let last_mtime = file_mtime(&root.join("bugs.json"));
        Self {
            root,
            open: false,
            tab: OverlayTab::Compose,
            store,
            note: String::new(),
            category_idx: 0,
            list_cursor: 0,
            captured_frame: None,
            captured_save: None,
            captured_telemetry: BugTelemetry::default(),
            debug_hud: false,
            live_telemetry: BugTelemetry::default(),
            toast: None,
            last_mtime,
            poll_ticks: 0,
            known_open_ids,
        }
    }

    pub fn open_compose(
        &mut self,
        frame: Option<(u32, u32, Vec<u8>)>,
        telemetry: BugTelemetry,
        save_eep: Option<Vec<u8>>,
    ) {
        self.open = true;
        self.tab = OverlayTab::Compose;
        self.note.clear();
        self.captured_frame = frame;
        self.captured_save = save_eep;
        self.captured_telemetry = telemetry;
    }

    pub fn open_list(&mut self) {
        self.reload_from_disk(false);
        self.open = true;
        self.tab = OverlayTab::ListOpen;
        self.list_cursor = 0;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.note.clear();
    }

    pub fn submit_current(&mut self) -> bool {
        let text = self.note.trim();
        let note = if text.is_empty() {
            "Screenshot captured (no note)"
        } else {
            text
        };
        let cat = CATEGORIES[self.category_idx % CATEGORIES.len()];
        let shot = self
            .captured_frame
            .as_ref()
            .map(|(w, h, data)| (*w, *h, data.as_slice()));
        match self.store.add_bug(
            &self.root,
            cat,
            note,
            self.captured_telemetry.clone(),
            shot,
            self.captured_save.as_deref(),
        ) {
            Ok(entry) => {
                self.known_open_ids.insert(entry.id.clone());
                self.last_mtime = file_mtime(&self.root.join("bugs.json"));
                spawn_hub_sync_from_env(&entry);
                self.toast = Some((format!("SAVED {} + PNG + EEP", entry.id), TOAST_FRAMES));
                self.close();
                true
            }
            Err(_) => {
                self.toast = Some(("ERROR SAVING BUG".to_string(), TOAST_FRAMES));
                false
            }
        }
    }

    pub fn reload_from_disk(&mut self, notify_cleared: bool) {
        let path = self.root.join("bugs.json");
        let mtime = file_mtime(&path);
        if mtime == self.last_mtime && notify_cleared {
            return;
        }
        self.last_mtime = mtime;
        let fresh = BugStore::load(&self.root);
        let new_open: BTreeSet<String> = fresh
            .open_bugs()
            .into_iter()
            .map(|b| b.id.clone())
            .collect();
        if notify_cleared {
            let cleared: Vec<String> = self
                .known_open_ids
                .difference(&new_open)
                .cloned()
                .collect();
            if !cleared.is_empty() {
                let msg = if cleared.len() == 1 {
                    format!("FIXED BY AGENT: {}", cleared[0])
                } else {
                    format!("FIXED BY AGENT: {} BUGS CLEARED", cleared.len())
                };
                self.toast = Some((msg, TOAST_FRAMES));
            }
        }
        self.known_open_ids = new_open;
        self.store = fresh;
        // Clamp cursor cleanly in real time when an open bug moves into the Fixed tab.
        let count = match self.tab {
            OverlayTab::ListOpen => self.store.open_bugs().len(),
            OverlayTab::ListFixed => self.store.fixed_bugs().len(),
            OverlayTab::Compose => 0,
        };
        if count == 0 {
            self.list_cursor = 0;
        } else if self.list_cursor >= count {
            self.list_cursor = count - 1;
        }
    }

    pub fn tick_watch(&mut self) {
        if let Some((_, ticks)) = self.toast.as_mut() {
            *ticks = ticks.saturating_sub(1);
            if *ticks == 0 {
                self.toast = None;
            }
        }
        self.poll_ticks = self.poll_ticks.wrapping_add(1);
        if self.poll_ticks.is_multiple_of(WATCH_POLL_INTERVAL_FRAMES) {
            self.reload_from_disk(true);
        }
    }
}

/// Run condition that pauses gameplay updates while the Bug Reporter overlay is open.
pub fn bug_overlay_closed(overlay: Option<Res<BugOverlay>>) -> bool {
    overlay.is_none_or(|o| !o.open)
}

/// Captures `F2` / `` ` `` / `F3` and keyboard typing for the in-game Bug Reporter overlay.
#[allow(clippy::too_many_arguments)]
pub fn poll_bug_overlay_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut char_events: MessageReader<KeyboardInput>,
    screen: Res<Screen>,
    field: Res<FieldScene>,
    save: Option<Res<SaveStore>>,
    game_image: Res<GameImage>,
    images: Res<Assets<Image>>,
    mut overlay: ResMut<BugOverlay>,
) {
    overlay.tick_watch();
    if overlay.debug_hud {
        overlay.live_telemetry = collect_telemetry(&screen, &field);
    }

    if keys.just_pressed(KeyCode::F4) {
        overlay.debug_hud = !overlay.debug_hud;
        if overlay.debug_hud {
            overlay.live_telemetry = collect_telemetry(&screen, &field);
        }
    }

    let toggle_compose = keys.just_pressed(KeyCode::F2) || keys.just_pressed(KeyCode::Backquote);
    let toggle_list = keys.just_pressed(KeyCode::F3);

    if toggle_compose {
        if overlay.open && overlay.tab == OverlayTab::Compose {
            overlay.close();
        } else {
            let snap = snapshot_game_image(&game_image, &images);
            let telemetry = collect_telemetry(&screen, &field);
            let eep = save.as_deref().map(|s| s.image.to_vec());
            overlay.open_compose(snap, telemetry, eep);
        }
        char_events.clear();
        return;
    }
    if toggle_list {
        if overlay.open && overlay.tab != OverlayTab::Compose {
            overlay.close();
        } else {
            overlay.open_list();
        }
        char_events.clear();
        return;
    }

    if !overlay.open {
        char_events.clear();
        return;
    }

    if keys.just_pressed(KeyCode::Escape) {
        overlay.close();
        char_events.clear();
        return;
    }

    match overlay.tab {
        OverlayTab::Compose => {
            if keys.just_pressed(KeyCode::Tab) {
                overlay.category_idx = (overlay.category_idx + 1) % CATEGORIES.len();
            }
            if keys.just_pressed(KeyCode::Enter) {
                overlay.submit_current();
                char_events.clear();
                return;
            }
            if keys.just_pressed(KeyCode::Backspace) {
                overlay.note.pop();
            }
            for ev in char_events.read() {
                if ev.state != ButtonState::Pressed {
                    continue;
                }
                if let Key::Character(ref s) = ev.logical_key {
                    for ch in s.chars() {
                        if ch.is_ascii() && !ch.is_ascii_control() && ch != '`' && overlay.note.len() < MAX_NOTE_CHARS {
                            overlay.note.push(ch);
                        }
                    }
                } else if matches!(ev.logical_key, Key::Space) && overlay.note.len() < MAX_NOTE_CHARS {
                    overlay.note.push(' ');
                }
            }
        }
        OverlayTab::ListOpen | OverlayTab::ListFixed => {
            char_events.clear();
            if keys.just_pressed(KeyCode::Tab) {
                overlay.tab = if overlay.tab == OverlayTab::ListOpen {
                    OverlayTab::ListFixed
                } else {
                    OverlayTab::ListOpen
                };
                overlay.list_cursor = 0;
            }
            let count = match overlay.tab {
                OverlayTab::ListOpen => overlay.store.open_bugs().len(),
                OverlayTab::ListFixed => overlay.store.fixed_bugs().len(),
                OverlayTab::Compose => 0,
            };
            if keys.just_pressed(KeyCode::ArrowDown) && count > 0 {
                overlay.list_cursor = (overlay.list_cursor + 1) % count;
            }
            if keys.just_pressed(KeyCode::ArrowUp) && count > 0 {
                overlay.list_cursor = (overlay.list_cursor + count - 1) % count;
            }
            if (keys.just_pressed(KeyCode::Delete) || keys.just_pressed(KeyCode::Backspace))
                && overlay.tab == OverlayTab::ListOpen
                && let Some(id) = overlay
                    .store
                    .open_bugs()
                    .get(overlay.list_cursor)
                    .map(|b| b.id.clone())
            {
                let root = overlay.root.clone();
                let _ = overlay.store.mark_fixed(&root, &id, "Cleared manually in-game");
                overlay.known_open_ids.remove(&id);
                overlay.last_mtime = file_mtime(&overlay.root.join("bugs.json"));
                overlay.toast = Some((format!("CLEARED {id}"), TOAST_FRAMES));
                let rem = overlay.store.open_bugs().len();
                if rem == 0 {
                    overlay.list_cursor = 0;
                } else if overlay.list_cursor >= rem {
                    overlay.list_cursor = rem - 1;
                }
            }
        }
    }
}

/// Draws the Bug Reporter overlay (when open) or the subtle corner badge + agent-clear toast.
pub fn render_bug_overlay(
    overlay: Res<BugOverlay>,
    screen: Res<Screen>,
    text: Res<GameText>,
    game_image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(mut img) = images.get_mut(&game_image.0) else {
        return;
    };
    let vw = img.width() as usize;
    let vh = img.height() as usize;
    let Some(frame) = img.data.as_deref_mut() else {
        return;
    };
    if frame.len() < vw * vh * 4 {
        return;
    }
    draw_bug_overlay_into(frame, vw, vh, &overlay, &text, *screen == Screen::Pause);
}

/// Pure framebuffer renderer for the Bug Reporter overlay, tested directly in unit tests.
pub fn draw_bug_overlay_into(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    overlay: &BugOverlay,
    text: &GameText,
    on_pause: bool,
) {
    let vw_i = i32::try_from(vw).unwrap_or(426);
    let vh_i = i32::try_from(vh).unwrap_or(240);

    // Ultra-compact footer badge tucked neatly in the bottom-right corner
    if !overlay.open {
        let open_count = overlay.store.open_bugs().len();
        let label = format!("F2:BUG[{open_count}] F3:LIST");
        let bw = 96;
        let bx = if on_pause {
            (vw_i - bw - 82).max(5)
        } else {
            vw_i - bw - 4
        };
        let by = vh_i - 14;
        fill_rect_in(frame, vw, vh, bx, by, bw, 11, [10, 14, 28, 195]);
        fill_rect_in(
            frame,
            vw,
            vh,
            bx,
            by,
            bw,
            1,
            if open_count > 0 {
                [248, 176, 48, 225]
            } else {
                [88, 184, 136, 200]
            },
        );
        draw_ascii_in(
            frame,
            vw,
            vh,
            &text.small,
            &label,
            bx + 4,
            by - 16,
            ALIGN_LEFT,
            if open_count > 0 {
                [255, 224, 128, 255]
            } else {
                [176, 240, 200, 255]
            },
        );
        if overlay.debug_hud {
            let t = &overlay.live_telemetry;
            let dw = 186;
            let dx = vw_i - dw - 5;
            let dy = 26;
            fill_rect_in(frame, vw, vh, dx, dy, dw, 24, [10, 14, 28, 224]);
            fill_rect_in(frame, vw, vh, dx, dy, dw, 1, [64, 224, 208, 240]);
            let l1 = format!(
                "M({},{},{}) P({},{}) S{}:F{}",
                t.map[0], t.map[1], t.map[2], t.player_pixels[0], t.player_pixels[1],
                t.player_pose[0], t.player_pose[1]
            );
            let l2 = format!(
                "OBJ:{} EN:{} DUP:{} T:{}",
                t.object_count, t.enemy_count, t.duplicate_spawns, t.active_technique
            );
            draw_ascii_in(frame, vw, vh, &text.small, &l1, dx + 4, dy - 14, ALIGN_LEFT, [160, 248, 240, 255]);
            draw_ascii_in(frame, vw, vh, &text.small, &l2, dx + 4, dy - 3, ALIGN_LEFT, [255, 224, 128, 255]);
        }
        if let Some((msg, _)) = &overlay.toast {
            let tw = (msg.len() as i32 * 6 + 14).clamp(96, vw_i - 20);
            let tx = (vw_i - tw) / 2;
            fill_rect_in(frame, vw, vh, tx, 6, tw, 15, [24, 156, 84, 245]);
            fill_rect_in(frame, vw, vh, tx + 1, 7, tw - 2, 13, [12, 42, 26, 245]);
            draw_ascii_in(
                frame,
                vw,
                vh,
                &text.small,
                msg,
                tx + 7,
                -8,
                ALIGN_LEFT,
                [196, 255, 216, 255],
            );
        }
        return;
    }

    // Restore frozen snapshot behind overlay so UI never smears over itself
    if let Some((sw, sh, ref snap)) = overlay.captured_frame
        && sw as usize == vw
        && sh as usize == vh
        && snap.len() == frame.len()
    {
        frame.copy_from_slice(snap);
    }

    // Dim backdrop
    for px in frame.chunks_exact_mut(4) {
        px[0] = (u16::from(px[0]) * 90 / 255) as u8;
        px[1] = (u16::from(px[1]) * 95 / 255) as u8;
        px[2] = (u16::from(px[2]) * 115 / 255) as u8;
    }

    // Main modal card
    let mx = 14;
    let my = 12;
    let mw = (vw_i - 28).max(200);
    let mh = (vh_i - 24).max(140);
    fill_rect_in(frame, vw, vh, mx, my, mw, mh, [232, 176, 48, 255]);
    fill_rect_in(frame, vw, vh, mx + 1, my + 1, mw - 2, mh - 2, [12, 18, 36, 248]);
    fill_rect_in(frame, vw, vh, mx + 2, my + 2, mw - 4, 18, [22, 34, 66, 255]);

    // Header tabs
    let open_n = overlay.store.open_bugs().len();
    let fixed_n = overlay.store.fixed_bugs().len();
    let header = match overlay.tab {
        OverlayTab::Compose => format!("QA BUG REPORTER [F2:NEW]  F3:LIST({open_n})  ESC:CLOSE"),
        OverlayTab::ListOpen => format!("OPEN BUGS ({open_n})  TAB:FIXED({fixed_n})  F2:NEW  DEL:CLEAR"),
        OverlayTab::ListFixed => format!("FIXED/CLEARED ({fixed_n})  TAB:OPEN({open_n})  F2:NEW"),
    };
    draw_ascii_in(
        frame,
        vw,
        vh,
        &text.small,
        &header,
        mx + 6,
        my - 12,
        ALIGN_LEFT,
        [255, 224, 112, 255],
    );

    match overlay.tab {
        OverlayTab::Compose => {
            let cat = CATEGORIES[overlay.category_idx % CATEGORIES.len()];
            let t = &overlay.captured_telemetry;
            // Thumbnail preview (top-right inside modal)
            let thumb_w = 104usize;
            let thumb_h = 58usize;
            let tx = (mx + mw - thumb_w as i32 - 8).max(mx + 10);
            let ty = my + 26;
            fill_rect_in(
                frame,
                vw,
                vh,
                tx - 1,
                ty - 1,
                thumb_w as i32 + 2,
                thumb_h as i32 + 2,
                [88, 176, 248, 255],
            );
            if let Some((sw, sh, ref snap)) = overlay.captured_frame {
                blit_thumbnail(frame, vw, vh, tx, ty, thumb_w, thumb_h, snap, sw as usize, sh as usize);
            }
            draw_ascii_in(
                frame,
                vw,
                vh,
                &text.small,
                "SCREENSHOT ATTACHED",
                tx,
                ty + thumb_h as i32 - 14,
                ALIGN_LEFT,
                [144, 228, 255, 255],
            );

            // Category & Telemetry block (left of thumbnail)
            let lx = mx + 8;
            let cat_line = format!("TYPE: [{cat}]  (TAB TO CYCLE)");
            draw_ascii_in(frame, vw, vh, &text.small, &cat_line, lx, my + 12, ALIGN_LEFT, [255, 196, 96, 255]);
            let map_line = format!(
                "MAP ({},{},{})  POS ({},{})",
                t.map[0], t.map[1], t.map[2], t.player_pixels[0], t.player_pixels[1]
            );
            draw_ascii_in(frame, vw, vh, &text.small, &map_line, lx, my + 26, ALIGN_LEFT, [196, 220, 248, 255]);
            let stat_line = format!(
                "SCR:{}  HP:{}/{}  TECH:{}",
                t.screen.to_uppercase(),
                t.hp[0],
                t.hp[1],
                t.active_technique
            );
            draw_ascii_in(frame, vw, vh, &text.small, &stat_line, lx, my + 40, ALIGN_LEFT, [168, 204, 240, 255]);

            // Text input box
            let bx = mx + 8;
            let by = my + 100;
            let bw = mw - 16;
            let bh = 68;
            draw_ascii_in(
                frame,
                vw,
                vh,
                &text.small,
                "DESCRIBE BUG (TYPE NOTE, PRESS ENTER TO SAVE):",
                bx,
                by - 28,
                ALIGN_LEFT,
                [220, 236, 255, 255],
            );
            fill_rect_in(frame, vw, vh, bx, by, bw, bh, [88, 168, 248, 255]);
            fill_rect_in(frame, vw, vh, bx + 1, by + 1, bw - 2, bh - 2, [8, 12, 24, 255]);
            let display_note = format!("{}_", overlay.note);
            for (row, chunk) in wrap_ascii(&display_note, 58).into_iter().take(4).enumerate() {
                draw_ascii_in(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &chunk,
                    bx + 6,
                    by - 11 + (row as i32 * 14),
                    ALIGN_LEFT,
                    [248, 252, 255, 255],
                );
            }

            // Footer
            draw_ascii_in(
                frame,
                vw,
                vh,
                &text.small,
                "ENTER: SAVE + ATTACH PNG    TAB: CATEGORY    ESC: CANCEL",
                mx + 8,
                my + mh - 32,
                ALIGN_LEFT,
                [144, 240, 176, 255],
            );
        }
        OverlayTab::ListOpen | OverlayTab::ListFixed => {
            let list = if overlay.tab == OverlayTab::ListOpen {
                overlay.store.open_bugs()
            } else {
                overlay.store.fixed_bugs()
            };
            if list.is_empty() {
                let msg = if overlay.tab == OverlayTab::ListOpen {
                    "NO OPEN BUGS! PRESS F2 TO LOG ONE."
                } else {
                    "NO FIXED/CLEARED BUGS YET."
                };
                draw_ascii_in(frame, vw, vh, &text.small, msg, mx + 12, my + 32, ALIGN_LEFT, [176, 224, 196, 255]);
            } else {
                let visible = 5usize;
                let start = overlay.list_cursor.saturating_sub(visible - 1);
                for (row, entry) in list.iter().skip(start).take(visible).enumerate() {
                    let abs_idx = start + row;
                    let selected = abs_idx == overlay.list_cursor;
                    let ry = my + 26 + (row as i32 * 34);
                    fill_rect_in(
                        frame,
                        vw,
                        vh,
                        mx + 6,
                        ry,
                        mw - 12,
                        30,
                        if selected { [32, 54, 102, 255] } else { [16, 24, 46, 255] },
                    );
                    if selected {
                        fill_rect_in(frame, vw, vh, mx + 6, ry, 3, 30, [248, 196, 48, 255]);
                    }
                    let title = format!(
                        "{} [{}] MAP({},{}) {}",
                        entry.id,
                        entry.category,
                        entry.telemetry.map[0],
                        entry.telemetry.map[1],
                        entry.screenshot
                    );
                    draw_ascii_in(
                        frame,
                        vw,
                        vh,
                        &text.small,
                        &title,
                        mx + 12,
                        ry - 14,
                        ALIGN_LEFT,
                        if overlay.tab == OverlayTab::ListOpen {
                            [255, 212, 96, 255]
                        } else {
                            [136, 248, 176, 255]
                        },
                    );
                    let detail = if let Some(ref res) = entry.resolution {
                        format!("FIX: {res}")
                    } else {
                        entry.note.clone()
                    };
                    let clipped: String = detail.chars().take(60).collect();
                    draw_ascii_in(
                        frame,
                        vw,
                        vh,
                        &text.small,
                        &clipped,
                        mx + 12,
                        ry - 2,
                        ALIGN_LEFT,
                        [224, 236, 252, 255],
                    );
                }
            }
        }
    }
}

fn snapshot_game_image(
    game_image: &GameImage,
    images: &Assets<Image>,
) -> Option<(u32, u32, Vec<u8>)> {
    let img = images.get(&game_image.0)?;
    let data = img.data.as_ref()?;
    Some((img.width(), img.height(), data.clone()))
}

fn collect_telemetry(screen: &Screen, field: &FieldScene) -> BugTelemetry {
    let key = field.map_key();
    let (px, py) = field.player_pixels();
    let (hp, max_hp) = field.player_hp();
    let (ki, max_ki) = field.player_ki();
    let (pose_slot, pose_frame) = field.debug_player_pose();
    let (object_count, enemy_count, duplicate_spawns) = field.debug_object_counts();
    BugTelemetry {
        screen: format!("{screen:?}"),
        map: [key.group, key.area_id, key.selector],
        player_pixels: [px, py],
        hp: [hp, max_hp],
        ki: [ki, max_ki],
        active_technique: field.active_technique_id(),
        zenie: field.live_state().zenie(),
        player_pose: [pose_slot, pose_frame],
        object_count,
        enemy_count,
        duplicate_spawns,
        map_layers: field.debug_map_layers().to_vec(),
        details: Some(field.debug_rich_telemetry()),
    }
}

fn blit_thumbnail(
    dst: &mut [u8],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    tw: usize,
    th: usize,
    src: &[u8],
    sw: usize,
    sh: usize,
) {
    if sw == 0 || sh == 0 || src.len() < sw * sh * 4 {
        return;
    }
    for y in 0..th {
        let dy = oy + y as i32;
        if dy < 0 || dy >= dh as i32 {
            continue;
        }
        let sy = y * sh / th;
        for x in 0..tw {
            let dx = ox + x as i32;
            if dx < 0 || dx >= dw as i32 {
                continue;
            }
            let sx = x * sw / tw;
            let si = (sy * sw + sx) * 4;
            let di = (dy as usize * dw + dx as usize) * 4;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
}

fn wrap_ascii(text: &str, max_cols: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if cur.len() >= max_cols {
            lines.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

/// Encodes an RGBA buffer upscaled 2x nearest-neighbor into a standard lossless PNG (stored zlib blocks).
pub fn encode_rgba_png_2x(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let sw = width as usize;
    let sh = height as usize;
    let dw = sw * 2;
    let dh = sh * 2;
    let mut raw = Vec::with_capacity(dh * (1 + dw * 4));
    for y in 0..dh {
        raw.push(0); // filter type 0 (None)
        let sy = (y / 2).min(sh.saturating_sub(1));
        for x in 0..dw {
            let sx = (x / 2).min(sw.saturating_sub(1));
            let idx = (sy * sw + sx) * 4;
            if idx + 4 <= rgba.len() {
                raw.extend_from_slice(&rgba[idx..idx + 4]);
            } else {
                raw.extend_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
    encode_png_raw(dw as u32, dh as u32, &raw)
}

fn encode_png_raw(width: u32, height: u32, scanlines: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(scanlines.len() + 128);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_png_chunk(&mut out, b"IHDR", &ihdr);

    // Uncompressed zlib stream (CMF=0x78, FLG=0x01) + stored deflate blocks + Adler-32
    let mut zlib = Vec::with_capacity(scanlines.len() + (scanlines.len() / 65535 + 1) * 5 + 6);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut offset = 0usize;
    while offset < scanlines.len() {
        let end = (offset + 65535).min(scanlines.len());
        let is_last = u8::from(end == scanlines.len());
        let len = (end - offset) as u16;
        zlib.push(is_last);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&scanlines[offset..end]);
        offset = end;
    }
    zlib.extend_from_slice(&adler32(scanlines).to_be_bytes());
    push_png_chunk(&mut out, b"IDAT", &zlib);
    push_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + u32::from(b)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    (s2 << 16) | s1
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[derive(Clone, Debug, Serialize)]
struct HubBugPayload {
    id: String,
    category: String,
    note: String,
    reporter: String,
    platform: String,
    telemetry: BugTelemetry,
}

/// Parses an `http://host[:port][/base_path]` URL into `(host, port, normalized_base_path)`.
///
/// Only plain `http://` URLs are supported (raw `TcpStream`, zero external dependencies).
/// `normalized_base_path` is `""` for root URLs and has no trailing slash (e.g. `"/hub"`).
pub fn parse_http_host_port(url: &str) -> Option<(String, u16, String)> {
    let trimmed = url.trim();
    let rest = trimmed.strip_prefix("http://")?;
    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.chars().any(char::is_whitespace) {
        return None;
    }

    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let end = after_bracket.find(']')?;
        let host = &after_bracket[..end];
        let remainder = &after_bracket[end + 1..];
        let port = if remainder.is_empty() {
            80
        } else {
            let port_str = remainder.strip_prefix(':')?;
            let p: u16 = port_str.parse().ok()?;
            if p == 0 {
                return None;
            }
            p
        };
        (host, port)
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        let p: u16 = port_str.parse().ok()?;
        if p == 0 {
            return None;
        }
        (h, p)
    } else {
        (authority, 80)
    };

    if host.is_empty() || host.contains(['@', '?', '#']) {
        return None;
    }

    let clean_path = raw_path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');

    Some((host.to_string(), port, clean_path.to_string()))
}

/// Builds a raw HTTP/1.1 `POST` request with a JSON body and `Connection: close`.
pub fn build_hub_post_request(host: &str, path: &str, json_body: &str) -> String {
    let norm_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    format!(
        "POST {norm_path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
        json_body.len()
    )
}

fn detect_reporter() -> String {
    std::env::var("BUUS_PLAYER_NAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("USER")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

fn build_hub_payload(entry: &BugEntry) -> HubBugPayload {
    HubBugPayload {
        id: entry.id.clone(),
        category: entry.category.clone(),
        note: entry.note.clone(),
        reporter: detect_reporter(),
        platform: std::env::consts::OS.to_string(),
        telemetry: entry.telemetry.clone(),
    }
}

fn format_host_header(host: &str, port: u16) -> String {
    if host.contains(':') {
        if port == 80 {
            format!("[{host}]")
        } else {
            format!("[{host}]:{port}")
        }
    } else if port == 80 {
        host.to_string()
    } else {
        format!("{host}:{port}")
    }
}

fn post_bug_to_hub(hub_url: &str, payload: &HubBugPayload) -> std::io::Result<()> {
    let Some((host, port, base_path)) = parse_http_host_port(hub_url) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid BUUS_BUG_HUB_URL",
        ));
    };
    let json_body = serde_json::to_string(payload).map_err(std::io::Error::other)?;
    let path = format!("{base_path}/api/bugs");
    let host_header = format_host_header(&host, port);
    let request = build_hub_post_request(&host_header, &path, &json_body);

    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs()?.collect();
    let mut last_err = None;
    let mut stream_opt = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, HUB_TIMEOUT) {
            Ok(s) => {
                stream_opt = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = match stream_opt {
        Some(s) => s,
        None => {
            return Err(last_err.unwrap_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "no resolved addresses")
            }));
        }
    };
    stream.set_write_timeout(Some(HUB_TIMEOUT))?;
    stream.set_read_timeout(Some(HUB_TIMEOUT))?;
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let mut resp_buf = [0u8; 256];
    let _ = stream.read(&mut resp_buf);
    Ok(())
}

fn spawn_hub_sync_from_env(entry: &BugEntry) {
    let Ok(hub_url) = std::env::var(HUB_URL_ENV) else {
        return;
    };
    let hub_url = hub_url.trim().to_string();
    if hub_url.is_empty() || parse_http_host_port(&hub_url).is_none() {
        return;
    }
    let payload = build_hub_payload(entry);
    std::thread::spawn(move || {
        let _ = post_bug_to_hub(&hub_url, &payload);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn parse_http_host_port_handles_valid_and_invalid_urls() {
        assert_eq!(
            parse_http_host_port("http://127.0.0.1:8787"),
            Some(("127.0.0.1".to_string(), 8787, String::new()))
        );
        assert_eq!(
            parse_http_host_port("  http://127.0.0.1:8787/  "),
            Some(("127.0.0.1".to_string(), 8787, String::new()))
        );
        assert_eq!(
            parse_http_host_port("http://bugs.local:9000/v1/"),
            Some(("bugs.local".to_string(), 9000, "/v1".to_string()))
        );
        assert_eq!(
            parse_http_host_port("http://bugs.local/hub/sub?foo=bar"),
            Some(("bugs.local".to_string(), 80, "/hub/sub".to_string()))
        );
        assert_eq!(
            parse_http_host_port("http://[::1]:8787/api"),
            Some(("::1".to_string(), 8787, "/api".to_string()))
        );
        assert_eq!(
            parse_http_host_port("http://[::1]"),
            Some(("::1".to_string(), 80, String::new()))
        );

        assert_eq!(parse_http_host_port(""), None);
        assert_eq!(parse_http_host_port("127.0.0.1:8787"), None);
        assert_eq!(parse_http_host_port("https://127.0.0.1:8787"), None);
        assert_eq!(parse_http_host_port("http://"), None);
        assert_eq!(parse_http_host_port("http://:8787"), None);
        assert_eq!(parse_http_host_port("http://127.0.0.1:0"), None);
        assert_eq!(parse_http_host_port("http://127.0.0.1:notaport"), None);
        assert_eq!(parse_http_host_port("http://127.0.0.1:99999"), None);
        assert_eq!(parse_http_host_port("http://bad host:8787"), None);
    }

    #[test]
    fn build_hub_post_request_formats_valid_http11_json_post() {
        let body = r#"{"id":"BUG-0001","note":"hello"}"#;
        let req = build_hub_post_request("127.0.0.1:8787", "/api/bugs", body);
        let expected_len = format!("Content-Length: {}", body.len());
        assert!(req.starts_with("POST /api/bugs HTTP/1.1\r\n"));
        assert!(req.contains("\r\nHost: 127.0.0.1:8787\r\n"));
        assert!(req.contains("\r\nContent-Type: application/json\r\n"));
        assert!(req.contains(&format!("\r\n{expected_len}\r\n")));
        assert!(req.contains("\r\nConnection: close\r\n"));
        assert!(req.ends_with(&format!("\r\n\r\n{body}")));

        // Relative path without leading slash is normalized
        let req_rel = build_hub_post_request("hub.local", "api/bugs", "{}");
        assert!(req_rel.starts_with("POST /api/bugs HTTP/1.1\r\n"));
    }

    #[test]
    fn post_bug_to_hub_delivers_expected_json_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept client");
            let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).expect("read request");
            let _ = sock.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nOK");
            String::from_utf8_lossy(&buf[..n]).to_string()
        });

        let payload = HubBugPayload {
            id: "BUG-0042".to_string(),
            category: "SOFTLOCK".to_string(),
            note: "Door stuck after cutscene".to_string(),
            reporter: "tester".to_string(),
            platform: std::env::consts::OS.to_string(),
            telemetry: BugTelemetry {
                screen: "Field".to_string(),
                map: [1, 17, 1],
                player_pixels: [196, 360],
                hp: [135, 135],
                ki: [90, 90],
                active_technique: 14,
                zenie: 500,
                player_pose: [19, 0],
                object_count: 2,
                enemy_count: 1,
                duplicate_spawns: 0,
                map_layers: vec![true, false],
                details: None,
            },
        };

        let url = format!("http://127.0.0.1:{}", addr.port());
        post_bug_to_hub(&url, &payload).expect("post succeeds");

        let raw_req = server.join().expect("server thread");
        assert!(raw_req.starts_with("POST /api/bugs HTTP/1.1\r\n"));
        let (_, body) = raw_req.split_once("\r\n\r\n").expect("http header/body split");
        let parsed: serde_json::Value = serde_json::from_str(body).expect("valid json body");
        assert_eq!(parsed["id"], "BUG-0042");
        assert_eq!(parsed["category"], "SOFTLOCK");
        assert_eq!(parsed["note"], "Door stuck after cutscene");
        assert_eq!(parsed["reporter"], "tester");
        assert_eq!(parsed["platform"], std::env::consts::OS);
        assert_eq!(parsed["telemetry"]["map"], serde_json::json!([1, 17, 1]));
    }

    #[test]
    fn png_encoder_produces_valid_png_signature_and_dimensions() {
        let rgba = vec![255u8; 4 * 3 * 4];
        let png = encode_rgba_png_2x(4, 3, &rgba);
        assert_eq!(&png[0..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 8);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 6);
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn bug_store_creates_lists_and_auto_clears_when_agent_marks_fixed() {
        let tmp = std::env::temp_dir().join(format!("buus_bug_test_{}", unix_now()));
        let _ = fs::remove_dir_all(&tmp);
        let mut overlay = BugOverlay::new(tmp.clone());
        overlay.open_compose(
            Some((4, 4, vec![128u8; 4 * 4 * 4])),
            BugTelemetry {
                screen: "Field".to_string(),
                map: [1, 17, 1],
                player_pixels: [196, 360],
                hp: [135, 135],
                ki: [90, 90],
                active_technique: 14,
                zenie: 500,
                player_pose: [19, 0],
                object_count: 2,
                enemy_count: 1,
                duplicate_spawns: 0,
                map_layers: vec![true, false],
                details: None,
            },
            Some(vec![0u8; 8192]),
        );
        overlay.note = "Door repeats dialogue".to_string();
        assert!(overlay.submit_current());
        assert_eq!(overlay.store.open_bugs().len(), 1);
        assert!(tmp.join("shots/BUG-0001.png").exists());
        assert!(tmp.join("saves/BUG-0001.eep").exists());
        assert!(tmp.join("BUGS.md").exists());

        // Simulate coding agent fixing BUG-0001 externally
        let mut agent_store = BugStore::load(&tmp);
        assert!(agent_store.mark_fixed(&tmp, "BUG-0001", "Unlinked OneShot zone").unwrap());

        // Force reload and verify auto-clear + toast
        overlay.last_mtime = None;
        overlay.reload_from_disk(true);
        assert_eq!(overlay.store.open_bugs().len(), 0);
        assert_eq!(overlay.store.fixed_bugs().len(), 1);
        assert!(
            overlay
                .toast
                .as_ref()
                .is_some_and(|(m, _)| m.contains("BUG-0001")),
            "auto-clear toast should announce fixed bug"
        );
        let _ = fs::remove_dir_all(&tmp);
    }
}
