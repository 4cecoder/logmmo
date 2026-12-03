//! The pause menu (`buus_formats::pause_menu`): START in the field opens it on the Status page;
//! L and R move between pages, B closes it.
//!
//! In 16:9 widescreen viewports (`426x240`), renders a native widescreen pause layout with
//! tappable top navigation pills, a left fighter card, and per-tab native right-hand content
//! panels plus shared touch hit-testing (`handle_pause_tap`). In legacy GBA `240x160` viewports,
//! preserves the original `compose` renderer.

use bevy::ecs::message::MessageWriter;
use bevy::ecs::system::SystemParam;
use bevy::prelude::{
    Assets, ButtonInput, Image, MouseButton, Query, Res, ResMut, Resource, Window, With,
};
use bevy::window::PrimaryWindow;
use buus_formats::pause_art::{Sprite, decode_icon};
use buus_formats::pause_menu::{
    Align, DrawLine, Font as PauseFont, Icon, InventoryTab, LineValue, PauseMenu, PauseOutcome,
    PauseTab, PauseView, TAB_ORDER,
};
use buus_formats::save::OptionsRecord;
use buus_formats::story::format_units;
use buus_formats::text::{Font, measure};
use std::error::Error;
use std::path::Path;

use crate::credits_screen::CreditsFlow;
use crate::field_screen::FieldScene;
use crate::game_text::{
    ALIGN_CENTRE, ALIGN_LEFT, GameText, draw_ascii_in, draw_text, fill_rect, fill_rect_in,
    put_pixel, put_pixel_in,
};
use crate::gameplay::GameImage;
use crate::menu_screen::{MenuFlow, RGBA_TEXT, apply_volumes, draw_menu_items};
use crate::player_input::PlayerInput;
use crate::save_screen::SaveStore;
use crate::screen::Screen;
use crate::sfx::{PlaySfx, SfxLevel};
use crate::sleep_screen::SleepFlow;
use crate::soundtrack::Soundtrack;
// Shared theme tokens (crate::ui_theme). Opaque variants of the translucent glass fills stay
// local because the pause menu composes onto its own opaque background, not over the field.
use crate::ui_theme::{
    BORDER_SLATE as RGBA_ROW_IDLE_EDGE, CYAN_BRIGHT as RGBA_PANEL_BEVEL,
    DIVIDER_LINE as RGBA_DIVIDER, GLASS_BG as RGBA_CARD_BG, GLASS_HEADER as RGBA_BAR_BG,
    GOLD_BRIGHT as RGBA_CURSOR_GOLD, GOLD_BRIGHT as RGBA_GOLD_TEXT, GOLD_CREAM as RGBA_CREAM,
    GOLD_PRIMARY as RGBA_PANEL_EDGE, TEXT_BODY as RGBA_BODY, TEXT_MUTED as RGBA_MUTED,
};

/// `text_draw` alignment flag for right-aligned text (bits 0-1 = 2).
const ALIGN_RIGHT: u8 = 2;

const RGBA_BACKGROUND: [u8; 4] = [10, 14, 26, 255];
const RGBA_PANEL: [u8; 4] = [16, 24, 52, 255];
const RGBA_ROW_IDLE_BG: [u8; 4] = [19, 29, 58, 255];
const RGBA_ROW_ACTIVE_BG: [u8; 4] = [30, 46, 92, 255];
const RGBA_CURSOR_ROW: [u8; 4] = [36, 54, 106, 255];

// Shared 426x240 widescreen layout geometry (used by both compose_widescreen and handle_pause_tap).
const TOP_BAR_H: i32 = 26;
const TOP_TAB_X0: i32 = 12;
const TOP_TAB_STRIDE: i32 = 81;
const TOP_TAB_W: i32 = 77;
const TOP_TAB_Y: i32 = 4;
const TOP_TAB_H: i32 = 18;

const LEFT_CARD_X: i32 = 10;
const LEFT_CARD_Y: i32 = 32;
const LEFT_CARD_W: i32 = 136;
const LEFT_CARD_H: i32 = 178;
const PORTRAIT_BOX_X: i32 = 48;
const PORTRAIT_BOX_Y: i32 = 40;
const PORTRAIT_BOX_SIZE: i32 = 60;

const RIGHT_CARD_X: i32 = 154;
const RIGHT_CARD_Y: i32 = 32;
const RIGHT_CARD_W: i32 = 262;
const RIGHT_CARD_H: i32 = 178;

const CONTENT_X: i32 = 164;
const CONTENT_W: i32 = 244;

const SUBTAB_Y: i32 = 57;
const SUBTAB_H: i32 = 18;
const SUBTAB_W: i32 = 118;
const SUBTAB_LEFT_X: i32 = 164;
const SUBTAB_RIGHT_X: i32 = 290;

const BACK_BTN_X: i32 = 164;
const BACK_BTN_Y: i32 = 57;
const BACK_BTN_W: i32 = 68;
const BACK_BTN_H: i32 = 18;

const LIST_Y0: i32 = 81;
const LIST_ROW_H: i32 = 22;
const LIST_ROW_PITCH: i32 = 24;
const LIST_VISIBLE_ROWS: usize = 5;

const STATUS_TECH_BTN_X: i32 = 164;
const STATUS_TECH_BTN_Y: i32 = 176;
const STATUS_TECH_BTN_W: i32 = 244;
const STATUS_TECH_BTN_H: i32 = 24;

const EQUIP_SLOT_Y0: i32 = 60;
const EQUIP_SLOT_H: i32 = 28;
const EQUIP_SLOT_PITCH: i32 = 34;

#[cfg(test)]
const OPT_ROW_Y0: i32 = 60;
#[cfg(test)]
const OPT_ROW_PITCH: i32 = 28;
const OPT_BAR_X: i32 = 254;
const OPT_BAR_W: i32 = 120;
const OPT_BAR_H: i32 = 10;

const FOOTER_Y: i32 = 216;
const RESUME_BTN_X: i32 = 348;
const RESUME_BTN_Y: i32 = 219;
const RESUME_BTN_W: i32 = 68;
const RESUME_BTN_H: i32 = 18;

/// The pause menu's icon sprites, cut from the extracted pages (`assets/ui/pause/icons`, written by
/// `tools/extract_pause_icons.py`). The equip arrow and the portrait are not cut yet.
#[derive(Resource)]
pub struct PauseArt {
    tab_left: Sprite,
    tab_right: Sprite,
    button_a: Sprite,
    button_b: Sprite,
    goal_star: Sprite,
}

impl PauseArt {
    /// Loads the icon files from `assets/ui/pause/icons`.
    pub fn load(assets: &Path) -> Result<Self, Box<dyn Error>> {
        let directory = assets.join("ui").join("pause").join("icons");
        let read = |name: &str| -> Result<Sprite, Box<dyn Error>> {
            let bytes = std::fs::read(directory.join(name))?;
            Ok(decode_icon(&bytes)?)
        };
        Ok(Self {
            tab_left: read("tab_left.png")?,
            tab_right: read("tab_right.png")?,
            button_a: read("button_a.png")?,
            button_b: read("button_b.png")?,
            goal_star: read("goal_star.png")?,
        })
    }

    /// Draws an icon at its line's origin. The origins are the page's glyph origins: the left tab's
    /// shape is 6 px left of its origin and both tabs are 3 px below it (measured on the page).
    fn draw(&self, frame: &mut [u8], icon: Icon, x: i32, y: i32) {
        let (sprite, dx, dy) = match icon {
            Icon::TabLeft => (&self.tab_left, -6, 3),
            Icon::TabRight => (&self.tab_right, 0, 3),
            Icon::ButtonA => (&self.button_a, 0, 0),
            Icon::ButtonB => (&self.button_b, 0, 0),
            Icon::GoalStar => (&self.goal_star, 0, 0),
            Icon::EquipCursor => {
                // Crisp golden selection triangle + subtle active-row highlight pill aligned to small-font baseline.
                let cy = y + 16;
                fill_rect(frame, x - 1, cy - 1, 96, 10, RGBA_CURSOR_ROW);
                for row in 0..7i32 {
                    let span = 4 - (row - 3).abs();
                    for col in 0..span {
                        put_pixel(frame, x + col, cy + row, RGBA_CURSOR_GOLD);
                    }
                }
                return;
            }
            Icon::Portrait { .. } => {
                // Stylized DBZ character portrait seated cleanly inside the Status portrait frame.
                let px = x + 6;
                let py = y + 16;
                fill_rect(frame, px, py, 36, 36, RGBA_PANEL_EDGE);
                fill_rect(frame, px + 1, py + 1, 34, 34, [24, 40, 84, 255]);
                fill_rect(frame, px + 11, py + 9, 14, 12, [248, 192, 136, 255]);
                fill_rect(frame, px + 8, py + 5, 20, 6, [18, 20, 28, 255]);
                fill_rect(frame, px + 9, py + 21, 18, 12, [236, 112, 24, 255]);
                return;
            }
        };
        blit(frame, sprite, x + dx, y + dy);
    }
}

/// Copies the sprite's opaque pixels onto the frame with its top-left at `(left, top)`.
fn blit(frame: &mut [u8], sprite: &Sprite, left: i32, top: i32) {
    for row in 0..sprite.height {
        for column in 0..sprite.width {
            let source = (row * sprite.width + column) * 4;
            let Some(pixel) = sprite.rgba.get(source..source + 4) else {
                continue;
            };
            if pixel[3] == 0 {
                continue;
            }
            let x = left + i32::try_from(column).unwrap_or(0);
            let y = top + i32::try_from(row).unwrap_or(0);
            put_pixel(frame, x, y, [pixel[0], pixel[1], pixel[2], 255]);
        }
    }
}

/// Copies a sprite into an arbitrary `vw x vh` RGBA frame with its top-left at `(left, top)`.
fn blit_in(frame: &mut [u8], vw: usize, vh: usize, sprite: &Sprite, left: i32, top: i32) {
    for row in 0..sprite.height {
        for column in 0..sprite.width {
            let source = (row * sprite.width + column) * 4;
            let Some(pixel) = sprite.rgba.get(source..source + 4) else {
                continue;
            };
            if pixel[3] == 0 {
                continue;
            }
            let x = left + i32::try_from(column).unwrap_or(0);
            let y = top + i32::try_from(row).unwrap_or(0);
            put_pixel_in(frame, vw, vh, x, y, [pixel[0], pixel[1], pixel[2], 255]);
        }
    }
}

#[derive(Default, Resource)]
pub struct PauseFlow {
    menu: Option<PauseMenu>,
}

impl PauseFlow {
    pub fn open(&mut self, menu: PauseMenu) {
        self.menu = Some(menu);
    }

    pub fn menu_mut(&mut self) -> Option<&mut PauseMenu> {
        self.menu.as_mut()
    }

    pub fn close(&mut self) {
        self.menu = None;
    }

    pub fn set_tab(&mut self, tab: PauseTab) {
        if let Some(menu) = self.menu.as_mut() {
            menu.select_tab(tab);
        }
    }
}

/// Shared remaster options consolidated into the real Pause -> Options multi-page menu
/// (`AUDIO` / `CONTROLS` / `SYSTEM`), read live by both desktop and Android (`nativeRemasterOptions`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemasterOptions {
    /// Active Options subsection: `0 = AUDIO`, `1 = CONTROLS`, `2 = SYSTEM`.
    pub page: u8,
    pub show_touch_controls: bool,
    pub floating_thumbstick: bool,
    /// Touch control opacity in 10% steps (`2..=10`, default `8` = 80%).
    pub touch_opacity_steps: u8,
    pub haptics_enabled: bool,
    pub show_fps: bool,
}

impl Default for RemasterOptions {
    fn default() -> Self {
        Self {
            page: 0,
            show_touch_controls: true,
            floating_thumbstick: true,
            touch_opacity_steps: 8,
            haptics_enabled: true,
            show_fps: false,
        }
    }
}

fn remaster_options_lock() -> &'static std::sync::Mutex<RemasterOptions> {
    static OPTS: std::sync::OnceLock<std::sync::Mutex<RemasterOptions>> =
        std::sync::OnceLock::new();
    OPTS.get_or_init(|| std::sync::Mutex::new(RemasterOptions::default()))
}

pub fn remaster_options_snapshot() -> RemasterOptions {
    remaster_options_lock()
        .lock()
        .map(|g| *g)
        .unwrap_or_default()
}

/// Packs remaster options into a compact bitmask for Android JNI (`nativeRemasterOptions`):
/// - bit 0: `show_touch_controls`
/// - bit 1: `floating_thumbstick`
/// - bit 2: `haptics_enabled`
/// - bit 3: `show_fps`
/// - bits 4..7: `touch_opacity_steps` (`2..=10`)
pub fn remaster_options_bitmask() -> i32 {
    let o = remaster_options_snapshot();
    i32::from(o.show_touch_controls)
        | (i32::from(o.floating_thumbstick) << 1)
        | (i32::from(o.haptics_enabled) << 2)
        | (i32::from(o.show_fps) << 3)
        | (i32::from(o.touch_opacity_steps.clamp(2, 10)) << 4)
}

const OPT_SUBTAB_Y: i32 = 46;
const OPT_SUBTAB_H: i32 = 16;
const OPT_PAGE_ROW_Y0: i32 = 68;
const OPT_PAGE_ROW_PITCH: i32 = 28;
const OPT_PAGE_ROW_H: i32 = 24;

/// What the Options tab changes outside the pause menu: the saved record and the volumes.
#[derive(SystemParam)]
pub struct OptionsOutputs<'w> {
    menus: ResMut<'w, MenuFlow>,
    store: ResMut<'w, SaveStore>,
    levels: ResMut<'w, SfxLevel>,
    soundtrack: ResMut<'w, Soundtrack>,
}

/// The screens the pause menu can hand over to: the Credits and the sleep message.
#[derive(SystemParam)]
pub struct PauseExits<'w> {
    credits: ResMut<'w, CreditsFlow>,
    sleep: ResMut<'w, SleepFlow>,
}

/// Maps a primary window cursor coordinate `(cx, cy)` into letterboxed game-buffer coordinates
/// `(gx, gy)` for direct PC mouse click hit-testing on the widescreen pause menu.
pub fn window_cursor_to_game_pixels(
    cx: f32,
    cy: f32,
    win_w: f32,
    win_h: f32,
    game_w: i32,
    game_h: i32,
) -> Option<(i32, i32)> {
    if win_w <= 0.0 || win_h <= 0.0 || game_w <= 0 || game_h <= 0 {
        return None;
    }
    let gw = game_w as f32;
    let gh = game_h as f32;
    let scale = (win_w / gw).min(win_h / gh);
    let dst_w = gw * scale;
    let dst_h = gh * scale;
    let off_x = (win_w - dst_w) * 0.5;
    let off_y = (win_h - dst_h) * 0.5;
    let gx = ((cx - off_x) / scale).floor() as i32;
    let gy = ((cy - off_y) / scale).floor() as i32;
    ((0..game_w).contains(&gx) && (0..game_h).contains(&gy)).then_some((gx, gy))
}

#[allow(clippy::too_many_arguments)]
pub fn tick_pause(
    input: Res<PlayerInput>,
    keys: Option<Res<bevy::prelude::ButtonInput<bevy::prelude::KeyCode>>>,
    mut prev_hotkeys: bevy::prelude::Local<(bool, bool)>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    display: Option<Res<crate::display::DisplayViewport>>,
    mut flow: ResMut<PauseFlow>,
    mut screen: ResMut<Screen>,
    mut field: ResMut<FieldScene>,
    mut outputs: OptionsOutputs,
    mut exits: PauseExits,
    mut sfx: MessageWriter<PlaySfx>,
) {
    let i_down = keys
        .as_deref()
        .is_some_and(|k| k.pressed(bevy::prelude::KeyCode::KeyI));
    let c_down = keys
        .as_deref()
        .is_some_and(|k| k.pressed(bevy::prelude::KeyCode::KeyC));
    let i_edge = i_down && !prev_hotkeys.0;
    let c_edge = c_down && !prev_hotkeys.1;
    *prev_hotkeys = (i_down, c_down);
    let Some(menu) = flow.menu.as_mut() else {
        *screen = Screen::Field;
        return;
    };
    let on_options = menu.tab() == PauseTab::Options;
    let before = menu.options();
    // Modern PC hotkey: pressing I switches to Inventory (or closes Pause if already on Inventory).
    let hotkey_close =
        (i_edge && menu.tab() == PauseTab::Inventory) || (c_edge && menu.tab() == PauseTab::Status);
    if i_edge && menu.tab() != PauseTab::Inventory {
        menu.select_tab(PauseTab::Inventory);
        sfx.write(PlaySfx(
            buus_formats::menus::SoundEffect::Move.bank_index() as usize,
        ));
    } else if c_edge && menu.tab() != PauseTab::Status {
        menu.select_tab(PauseTab::Status);
        sfx.write(PlaySfx(
            buus_formats::menus::SoundEffect::Move.bank_index() as usize,
        ));
    }
    let click_tap = mouse
        .as_deref()
        .is_some_and(|m| m.just_pressed(MouseButton::Left))
        .then(|| {
            let win = windows.single().ok()?;
            let pos = win.cursor_position()?;
            let vp = display
                .as_deref()
                .map_or(buus_formats::field_camera::GBA_VIEWPORT, |d| d.viewport);
            window_cursor_to_game_pixels(
                pos.x,
                pos.y,
                win.width(),
                win.height(),
                i32::try_from(vp.width).unwrap_or(426),
                i32::try_from(vp.height).unwrap_or(240),
            )
        })
        .flatten();
    let outcome = if hotkey_close {
        PauseOutcome::Close
    } else if let Some((gx, gy)) = click_tap {
        handle_pause_tap(menu, gx, gy)
    } else {
        menu.step(&input)
    };
    for bank in menu.take_sounds() {
        sfx.write(PlaySfx(bank as usize));
    }
    if outcome == PauseOutcome::Credits {
        exits.credits.open();
        *screen = Screen::Credits;
    }
    if outcome == PauseOutcome::Sleep {
        exits.sleep.open();
        *screen = Screen::Sleep;
    }
    let options = menu.options();
    field.apply_equip(menu);
    field.apply_supply(menu);
    if options != before {
        apply_volumes(options, &mut outputs.levels, &mut outputs.soundtrack);
    }
    // The Options values are saved when the tab is left or the menu closes (`0x080064E6`).
    let leaving_options = on_options && menu.tab() != PauseTab::Options;
    let leaves_pause = matches!(outcome, PauseOutcome::Close | PauseOutcome::Sleep);
    if leaving_options || leaves_pause {
        outputs.menus.save_options(options, &mut outputs.store);
    }
    if leaves_pause {
        flow.menu = None;
    }
    if outcome == PauseOutcome::Close {
        *screen = Screen::Field;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_pause(
    flow: Res<PauseFlow>,
    field: Option<Res<FieldScene>>,
    cutscene: Option<Res<crate::cutscene_screen::CutsceneFlow>>,
    display: Option<Res<crate::display::DisplayViewport>>,
    text: Res<GameText>,
    art: Res<PauseArt>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(menu) = flow.menu.as_ref() else {
        return;
    };
    let viewport = display.map_or(buus_formats::field_camera::GBA_VIEWPORT, |d| d.viewport);
    if viewport == buus_formats::field_camera::GBA_VIEWPORT {
        let frame = compose(&menu.view(), &text, &art);
        if let Some(mut target) = images.get_mut(&image.0) {
            crate::display::write_game_image(
                &mut target,
                buus_formats::gba::FRAME_WIDTH as u32,
                buus_formats::gba::FRAME_HEIGHT as u32,
                frame,
            );
        }
        return;
    }
    let vw = usize::try_from(viewport.width).unwrap_or(426);
    let vh = usize::try_from(viewport.height).unwrap_or(240);
    let mut bg = field
        .as_deref()
        .and_then(|f| f.compose_viewport(viewport).ok())
        .map(|(rgba, _)| rgba)
        .unwrap_or_else(|| vec![0u8; vw * vh * 4]);
    // Dim the live field world behind the pause overlay for crisp readability.
    for px in bg.as_chunks_mut::<4>().0.iter_mut() {
        px[0] = (u16::from(px[0]) * 3 / 10) as u8;
        px[1] = (u16::from(px[1]) * 3 / 10) as u8;
        px[2] = (u16::from(px[2]) * 4 / 10) as u8;
        px[3] = 255;
    }
    let portrait_id = field.as_deref().map_or(57, FieldScene::leader_portrait_id);
    let portrait = cutscene.as_deref().and_then(|c| c.portrait(portrait_id));
    compose_widescreen(&mut bg, vw, vh, menu, field.as_deref(), portrait, &text, &art);
    if let Some(mut target) = images.get_mut(&image.0) {
        crate::display::write_game_image(&mut target, viewport.width, viewport.height, bg);
    }
}

fn hit_rect(gx: i32, gy: i32, x: i32, y: i32, w: i32, h: i32) -> bool {
    gx >= x && gx < x + w && gy >= y && gy < y + h
}

/// Dispatches a touch/click tap in `426x240` widescreen pause-menu coordinates using the exact
/// same layout constants as `compose_widescreen`.
pub fn handle_pause_tap(menu: &mut PauseMenu, gx: i32, gy: i32) -> PauseOutcome {
    // 1. Top navigation pills in TAB_ORDER.
    for (idx, &tab) in TAB_ORDER.iter().enumerate() {
        let tx = TOP_TAB_X0 + i32::try_from(idx).unwrap_or(0) * TOP_TAB_STRIDE;
        if hit_rect(gx, gy, tx, TOP_TAB_Y, TOP_TAB_W, TOP_TAB_H) {
            menu.select_tab(tab);
            return PauseOutcome::Stay;
        }
    }

    // 2. Footer RESUME button.
    if hit_rect(gx, gy, RESUME_BTN_X, RESUME_BTN_Y, RESUME_BTN_W, RESUME_BTN_H) {
        return PauseOutcome::Close;
    }

    // 3. Active tab content hit targets.
    match menu.tab() {
        PauseTab::Journal => {
            if hit_rect(gx, gy, SUBTAB_LEFT_X, SUBTAB_Y, SUBTAB_W, SUBTAB_H) {
                menu.set_journal_completed(false);
            } else if hit_rect(gx, gy, SUBTAB_RIGHT_X, SUBTAB_Y, SUBTAB_W, SUBTAB_H) {
                menu.set_journal_completed(true);
            }
        }
        PauseTab::Status if !menu.skills_open() => {
            if hit_rect(
                gx,
                gy,
                STATUS_TECH_BTN_X,
                STATUS_TECH_BTN_Y,
                STATUS_TECH_BTN_W,
                STATUS_TECH_BTN_H,
            ) {
                menu.set_skills_open(true);
            }
        }
        PauseTab::Status => {
            if hit_rect(gx, gy, BACK_BTN_X, BACK_BTN_Y, BACK_BTN_W, BACK_BTN_H) {
                menu.set_skills_open(false);
                return PauseOutcome::Stay;
            }
            let top = scroll_top(menu.skill_cursor(), LIST_VISIBLE_ROWS);
            let total = menu.techniques().len();
            for vis in 0..LIST_VISIBLE_ROWS {
                let idx = top + vis;
                if idx >= total {
                    break;
                }
                let ry = LIST_Y0 + i32::try_from(vis).unwrap_or(0) * LIST_ROW_PITCH;
                if hit_rect(gx, gy, CONTENT_X, ry, CONTENT_W, LIST_ROW_H) {
                    menu.set_skill_cursor(idx);
                    break;
                }
            }
        }
        PauseTab::Inventory => {
            if hit_rect(gx, gy, SUBTAB_LEFT_X, SUBTAB_Y, SUBTAB_W, SUBTAB_H) {
                menu.set_inventory_tab(InventoryTab::Supplies);
                return PauseOutcome::Stay;
            }
            if hit_rect(gx, gy, SUBTAB_RIGHT_X, SUBTAB_Y, SUBTAB_W, SUBTAB_H) {
                menu.set_inventory_tab(InventoryTab::StoryItems);
                return PauseOutcome::Stay;
            }
            let rows = menu.inventory_rows();
            let top = scroll_top(menu.inventory_cursor(), LIST_VISIBLE_ROWS);
            for vis in 0..LIST_VISIBLE_ROWS {
                let idx = top + vis;
                if idx >= rows.len() {
                    break;
                }
                let ry = LIST_Y0 + i32::try_from(vis).unwrap_or(0) * LIST_ROW_PITCH;
                if hit_rect(gx, gy, CONTENT_X, ry, CONTENT_W, LIST_ROW_H) {
                    menu.activate_inventory_row(idx);
                    break;
                }
            }
        }
        PauseTab::Equip if !menu.equip_list_open() => {
            for slot in 0..4usize {
                let ry = EQUIP_SLOT_Y0 + i32::try_from(slot).unwrap_or(0) * EQUIP_SLOT_PITCH;
                if hit_rect(gx, gy, CONTENT_X, ry, CONTENT_W, EQUIP_SLOT_H) {
                    menu.select_equip_row(slot);
                    break;
                }
            }
        }
        PauseTab::Equip => {
            if hit_rect(gx, gy, BACK_BTN_X, BACK_BTN_Y, BACK_BTN_W, BACK_BTN_H) {
                menu.set_equip_list_open(false);
                return PauseOutcome::Stay;
            }
            let total = menu.equip_list_entries().len();
            let top = scroll_top(menu.equip_list_cursor(), LIST_VISIBLE_ROWS);
            for vis in 0..LIST_VISIBLE_ROWS {
                let idx = top + vis;
                if idx >= total {
                    break;
                }
                let ry = LIST_Y0 + i32::try_from(vis).unwrap_or(0) * LIST_ROW_PITCH;
                if hit_rect(gx, gy, CONTENT_X, ry, CONTENT_W, LIST_ROW_H) {
                    menu.select_equip_row(idx);
                    break;
                }
            }
        }
        PauseTab::Options => {
            // Sub-page pill bar (`AUDIO` / `CONTROLS` / `SYSTEM` / `CO-OP`)
            let sub_w = (CONTENT_W - 12) / 4;
            for page in 0..4u8 {
                let sx = CONTENT_X + i32::from(page) * (sub_w + 4);
                if hit_rect(gx, gy, sx, OPT_SUBTAB_Y, sub_w, OPT_SUBTAB_H) {
                    if let Ok(mut o) = remaster_options_lock().lock() {
                        o.page = page;
                    }
                    if page == 3 {
                        crate::net_coop::ensure_lan_discovery_listener();
                    }
                    menu.set_options_cursor(0);
                    return PauseOutcome::Stay;
                }
            }
            let page = remaster_options_snapshot().page;
            for row in 0..4usize {
                let ry = OPT_PAGE_ROW_Y0 + i32::try_from(row).unwrap_or(0) * OPT_PAGE_ROW_PITCH;
                if !hit_rect(gx, gy, CONTENT_X, ry, CONTENT_W, OPT_PAGE_ROW_H) {
                    continue;
                }
                menu.set_options_cursor(row);
                match (page, row) {
                    (0, 0) => {
                        if gx >= OPT_BAR_X - 4 && gx <= OPT_BAR_X + OPT_BAR_W + 4 {
                            let clamped = (gx - OPT_BAR_X).clamp(0, OPT_BAR_W);
                            let vol = ((clamped * 10 + OPT_BAR_W / 2) / OPT_BAR_W).clamp(0, 10);
                            menu.set_sfx_volume(vol as u8);
                        }
                    }
                    (0, 1) => {
                        if gx >= OPT_BAR_X - 4 && gx <= OPT_BAR_X + OPT_BAR_W + 4 {
                            let clamped = (gx - OPT_BAR_X).clamp(0, OPT_BAR_W);
                            let vol = ((clamped * 10 + OPT_BAR_W / 2) / OPT_BAR_W).clamp(0, 10);
                            menu.set_music_volume(vol as u8);
                        }
                    }
                    (0, 2) => {
                        if gx >= OPT_BAR_X - 4 && gx <= OPT_BAR_X + OPT_BAR_W + 4 {
                            let clamped = (gx - OPT_BAR_X).clamp(0, OPT_BAR_W);
                            let speed = ((clamped * 8 + OPT_BAR_W / 2) / OPT_BAR_W).clamp(0, 8);
                            menu.set_text_speed(speed as u8);
                        }
                    }
                    (1, 0) => {
                        if let Ok(mut o) = remaster_options_lock().lock() {
                            o.show_touch_controls = !o.show_touch_controls;
                        }
                    }
                    (1, 1) => {
                        if let Ok(mut o) = remaster_options_lock().lock() {
                            o.floating_thumbstick = !o.floating_thumbstick;
                        }
                    }
                    (1, 2) => {
                        if gx >= OPT_BAR_X - 4 && gx <= OPT_BAR_X + OPT_BAR_W + 4 {
                            let clamped = (gx - OPT_BAR_X).clamp(0, OPT_BAR_W);
                            let steps = (2 + (clamped * 8 + OPT_BAR_W / 2) / OPT_BAR_W).clamp(2, 10);
                            if let Ok(mut o) = remaster_options_lock().lock() {
                                o.touch_opacity_steps = steps as u8;
                            }
                        }
                    }
                    (1, 3) => {
                        if let Ok(mut o) = remaster_options_lock().lock() {
                            o.haptics_enabled = !o.haptics_enabled;
                        }
                    }
                    (2, 0) => {
                        if let Ok(mut o) = remaster_options_lock().lock() {
                            o.show_fps = !o.show_fps;
                        }
                    }
                    (2, 1) => {
                        crate::updater::request_update_action();
                    }
                    (2, 2) => return PauseOutcome::Credits,
                    (2, 3) => return PauseOutcome::Sleep,
                    (3, 0) => {
                        crate::net_coop::enqueue_coop_command(crate::net_coop::CoopUiCommand::Host {
                            name: "Host".to_string(),
                        });
                    }
                    (3, 1) => {
                        let target = std::env::var("LOGMMO_COOP_HOST")
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(crate::net_coop::discovered_lan_host)
                            .unwrap_or_else(|| {
                                format!("127.0.0.1:{}", buus_formats::coop::DEFAULT_COOP_PORT)
                            });
                        crate::net_coop::enqueue_coop_command(crate::net_coop::CoopUiCommand::Join {
                            addr: target,
                            name: "Z-Fighter".to_string(),
                        });
                    }
                    (3, 2) => {
                        let room_code = std::env::var("LOGMMO_ROOM_CODE")
                            .ok()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                        if let Some(code) = room_code
                            && crate::net_coop::is_discord_linked()
                        {
                            crate::net_coop::enqueue_coop_command(
                                crate::net_coop::CoopUiCommand::JoinOnline {
                                    code: Some(code),
                                    name: "Z-Fighter".to_string(),
                                },
                            );
                        } else {
                            crate::net_coop::enqueue_coop_command(
                                crate::net_coop::CoopUiCommand::AutoOnline {
                                    name: "Co-Op World".to_string(),
                                },
                            );
                        }
                    }
                    (3, 3) => {
                        crate::net_coop::enqueue_coop_command(
                            crate::net_coop::CoopUiCommand::Disconnect,
                        );
                    }
                    _ => {}
                }
                break;
            }
        }
    }

    PauseOutcome::Stay
}

fn scroll_top(cursor: usize, visible: usize) -> usize {
    (cursor + 1).saturating_sub(visible)
}

/// Computes `(y_offset_to_cap_top, cap_height)` for a font when passed to `draw_ascii_in`.
/// `TextState::new` adds `PEN_Y_OFFSET = 12`, and each glyph's lit rows start at `min_row`.
fn font_ink_metrics(font: &Font) -> (i32, i32) {
    if let Some(glyph) = font.glyph(u16::from(b'A')) {
        let mut min_row = 16i32;
        let mut max_row = -1i32;
        for &col in &glyph.columns {
            if col == 0 {
                continue;
            }
            let lo = col.trailing_zeros() as i32;
            let hi = (15 - col.leading_zeros()) as i32;
            min_row = min_row.min(lo);
            max_row = max_row.max(hi);
        }
        if min_row <= max_row {
            return (12 + min_row, max_row - min_row + 1);
        }
    }
    (18, 7)
}

/// Draws ASCII text with its glyph cap top positioned at exact pixel row `top_y`.
#[allow(clippy::too_many_arguments)]
fn draw_at_top(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    label: &str,
    x: i32,
    top_y: i32,
    align: u8,
    rgba: [u8; 4],
) {
    let (top_offset, _) = font_ink_metrics(font);
    draw_ascii_in(frame, vw, vh, font, label, x, top_y - top_offset, align, rgba);
}

/// Draws ASCII text vertically centered inside `[box_y, box_y + box_h)`.
#[allow(clippy::too_many_arguments)]
fn draw_in_box(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    label: &str,
    x: i32,
    box_y: i32,
    box_h: i32,
    align: u8,
    rgba: [u8; 4],
) {
    let (top_offset, cap_h) = font_ink_metrics(font);
    let top_y = box_y + (box_h - cap_h) / 2;
    draw_ascii_in(frame, vw, vh, font, label, x, top_y - top_offset, align, rgba);
}

fn units_to_clean_string(units: &[u16]) -> String {
    let mut cleaned = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        if u == 0 {
            break;
        }
        if u == 0x08 {
            i += 2;
            continue;
        }
        if u == 0x0A {
            cleaned.push(u16::from(b' '));
        } else {
            cleaned.push(u);
        }
        i += 1;
    }
    String::from_utf16_lossy(&cleaned).trim().to_string()
}

fn measure_ascii(font: &Font, s: &str) -> i32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    i32::try_from(measure(font, &units)).unwrap_or(i32::MAX)
}

fn truncate_to_width(font: &Font, s: &str, max_px: i32) -> String {
    if measure_ascii(font, s) <= max_px {
        return s.to_string();
    }
    let ellipsis = "...";
    let mut out = String::new();
    for ch in s.chars() {
        let mut cand = out.clone();
        cand.push(ch);
        cand.push_str(ellipsis);
        if measure_ascii(font, &cand) > max_px {
            break;
        }
        out.push(ch);
    }
    out.push_str(ellipsis);
    out
}

fn wrap_text(font: &Font, s: &str, max_px: i32, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in s.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if measure_ascii(font, &candidate) <= max_px {
            current = candidate;
        } else if current.is_empty() {
            lines.push(truncate_to_width(font, word, max_px));
            if lines.len() >= max_lines {
                return lines;
            }
        } else {
            lines.push(current);
            if lines.len() >= max_lines {
                return lines;
            }
            current = word.to_string();
        }
    }
    if !current.is_empty() && lines.len() < max_lines {
        lines.push(truncate_to_width(font, &current, max_px));
    }
    lines
}

fn draw_bordered_box(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    border: [u8; 4],
    fill: [u8; 4],
) {
    fill_rect_in(frame, vw, vh, x, y, w, h, border);
    fill_rect_in(frame, vw, vh, x + 1, y + 1, (w - 2).max(0), (h - 2).max(0), fill);
}

fn draw_active_tab_pill(frame: &mut [u8], vw: usize, vh: usize, x: i32, y: i32, w: i32, h: i32) {
    fill_rect_in(frame, vw, vh, x, y, w, h, RGBA_CURSOR_GOLD);
    // Layered sapphire-to-gold vertical gradient inside the pill.
    let inner_h = (h - 2).max(1);
    for row in 0..inner_h {
        let t = row * 255 / inner_h.max(1);
        let r = (34 + (58 * t) / 255) as u8;
        let g = (62 + (46 * t) / 255) as u8;
        let b = (138 - (36 * t) / 255) as u8;
        fill_rect_in(frame, vw, vh, x + 1, y + 1 + row, (w - 2).max(0), 1, [r, g, b, 255]);
    }
    // Bright gold underline along the bottom edge.
    fill_rect_in(frame, vw, vh, x + 2, y + h - 3, (w - 4).max(0), 2, RGBA_CURSOR_GOLD);
}

fn draw_beveled_bar(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    fill_w: i32,
    track: [u8; 4],
    fill: [u8; 4],
    highlight: [u8; 4],
) {
    fill_rect_in(frame, vw, vh, x, y, w, h, track);
    let clamped = fill_w.clamp(0, w);
    if clamped > 0 {
        fill_rect_in(frame, vw, vh, x, y, clamped, h, fill);
        fill_rect_in(frame, vw, vh, x, y, clamped, 2.min(h), highlight);
    }
}

fn technique_fallback_name(index: u16) -> &'static str {
    match index {
        0 => "KI BLAST",
        1 => "KAMEHAMEHA",
        2 => "ENERGY PUNCH",
        3 => "INSTANT TRANS",
        4 => "DRAGON FIST",
        5 => "ENERGY SWORD",
        6 => "FINAL FLASH",
        _ => "SPECIAL KI",
    }
}

#[allow(clippy::too_many_arguments)]
fn compose_widescreen(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    field: Option<&FieldScene>,
    portrait: Option<&[[u8; 4]]>,
    text: &GameText,
    art: &PauseArt,
) {
    let w = i32::try_from(vw).unwrap_or(426);
    let h = i32::try_from(vh).unwrap_or(240);
    let active = menu.tab();

    // 1. Top Navigation Bar (y = 0..26), strictly ordered to TAB_ORDER.
    fill_rect_in(frame, vw, vh, 0, 0, w, TOP_BAR_H - 2, RGBA_BAR_BG);
    fill_rect_in(frame, vw, vh, 0, TOP_BAR_H - 2, w, 2, RGBA_PANEL_EDGE);
    for (idx, &tab) in TAB_ORDER.iter().enumerate() {
        let tx = TOP_TAB_X0 + i32::try_from(idx).unwrap_or(0) * TOP_TAB_STRIDE;
        let label = match tab {
            PauseTab::Journal => "JOURNAL",
            PauseTab::Status => "STATUS",
            PauseTab::Inventory => "INVENTORY",
            PauseTab::Equip => "EQUIP",
            PauseTab::Options => "OPTIONS",
        };
        let is_active = tab == active;
        if is_active {
            draw_active_tab_pill(frame, vw, vh, tx, TOP_TAB_Y, TOP_TAB_W, TOP_TAB_H);
            draw_in_box(
                frame,
                vw,
                vh,
                &text.small,
                label,
                tx + TOP_TAB_W / 2,
                TOP_TAB_Y,
                TOP_TAB_H - 2,
                ALIGN_CENTRE,
                RGBA_CREAM,
            );
        } else {
            draw_bordered_box(
                frame,
                vw,
                vh,
                tx,
                TOP_TAB_Y,
                TOP_TAB_W,
                TOP_TAB_H,
                RGBA_ROW_IDLE_EDGE,
                RGBA_ROW_IDLE_BG,
            );
            draw_in_box(
                frame,
                vw,
                vh,
                &text.small,
                label,
                tx + TOP_TAB_W / 2,
                TOP_TAB_Y,
                TOP_TAB_H,
                ALIGN_CENTRE,
                RGBA_MUTED,
            );
        }
    }

    // 2. Left Fighter Card (x = 10, y = 32, w = 136, h = 178).
    draw_left_fighter_card(frame, vw, vh, menu, field, portrait, text);

    // 3. Right Content Card (x = 154, y = 32, w = 262, h = 178).
    draw_bordered_box(
        frame,
        vw,
        vh,
        RIGHT_CARD_X,
        RIGHT_CARD_Y,
        RIGHT_CARD_W,
        RIGHT_CARD_H,
        RGBA_PANEL_EDGE,
        RGBA_CARD_BG,
    );
    fill_rect_in(
        frame,
        vw,
        vh,
        RIGHT_CARD_X + 2,
        RIGHT_CARD_Y + 2,
        RIGHT_CARD_W - 4,
        1,
        RGBA_PANEL_BEVEL,
    );

    let section_title = match active {
        PauseTab::Journal => "STORY JOURNAL",
        PauseTab::Status if menu.skills_open() => "UNLOCKED TECHNIQUES",
        PauseTab::Status => "FIGHTER STATUS",
        PauseTab::Inventory => "INVENTORY",
        PauseTab::Equip if menu.equip_list_open() => "SELECT EQUIPMENT",
        PauseTab::Equip => "EQUIPMENT SLOTS",
        PauseTab::Options => "AUDIO & SYSTEM OPTIONS",
    };
    draw_at_top(
        frame,
        vw,
        vh,
        &text.small,
        section_title,
        CONTENT_X,
        RIGHT_CARD_Y + 8,
        ALIGN_LEFT,
        RGBA_GOLD_TEXT,
    );
    fill_rect_in(
        frame,
        vw,
        vh,
        RIGHT_CARD_X + 10,
        RIGHT_CARD_Y + 20,
        RIGHT_CARD_W - 20,
        1,
        RGBA_DIVIDER,
    );

    match active {
        PauseTab::Journal => draw_journal_panel(frame, vw, vh, menu, text, art),
        PauseTab::Status if menu.skills_open() => draw_skills_panel(frame, vw, vh, menu, text),
        PauseTab::Status => draw_status_panel(frame, vw, vh, menu, text),
        PauseTab::Inventory => draw_inventory_panel(frame, vw, vh, menu, text),
        PauseTab::Equip => draw_equip_panel(frame, vw, vh, menu, text),
        PauseTab::Options => draw_options_panel(frame, vw, vh, menu, text),
    }

    // 4. Bottom Footer Bar (y = 216..240) with context hint + tappable RESUME button.
    fill_rect_in(frame, vw, vh, 0, FOOTER_Y, w, 2, RGBA_PANEL_EDGE);
    fill_rect_in(frame, vw, vh, 0, FOOTER_Y + 2, w, (h - FOOTER_Y - 2).max(0), RGBA_BAR_BG);

    let hint = match active {
        PauseTab::Journal => "TAP ACTIVE OR COMPLETED TO REVIEW QUESTS",
        PauseTab::Status if menu.skills_open() => "TAP A TECHNIQUE OR BACK TO RETURN",
        PauseTab::Status => "TAP TECHNIQUES TO VIEW SPECIAL MOVES",
        PauseTab::Inventory => "TAP AN ITEM TO USE  |  SWITCH TABS ABOVE",
        PauseTab::Equip if menu.equip_list_open() => "TAP GEAR TO EQUIP  |  BACK TO CANCEL",
        PauseTab::Equip => "TAP A GEAR SLOT TO CHANGE EQUIPMENT",
        PauseTab::Options => "TAP BARS TO ADJUST  |  TAP CREDITS / SLEEP",
    };
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        hint,
        12,
        FOOTER_Y + 2,
        h - FOOTER_Y - 2,
        ALIGN_LEFT,
        [204, 220, 246, 255],
    );

    draw_bordered_box(
        frame,
        vw,
        vh,
        RESUME_BTN_X,
        RESUME_BTN_Y,
        RESUME_BTN_W,
        RESUME_BTN_H,
        RGBA_CURSOR_GOLD,
        RGBA_ROW_ACTIVE_BG,
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        "RESUME",
        RESUME_BTN_X + RESUME_BTN_W / 2,
        RESUME_BTN_Y,
        RESUME_BTN_H,
        ALIGN_CENTRE,
        RGBA_CREAM,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_left_fighter_card(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    field: Option<&FieldScene>,
    portrait: Option<&[[u8; 4]]>,
    text: &GameText,
) {
    draw_bordered_box(
        frame,
        vw,
        vh,
        LEFT_CARD_X,
        LEFT_CARD_Y,
        LEFT_CARD_W,
        LEFT_CARD_H,
        RGBA_PANEL_EDGE,
        RGBA_CARD_BG,
    );
    fill_rect_in(
        frame,
        vw,
        vh,
        LEFT_CARD_X + 2,
        LEFT_CARD_Y + 2,
        LEFT_CARD_W - 4,
        1,
        RGBA_PANEL_BEVEL,
    );

    // Double-bezel 60x60 portrait frame at (48, 40).
    fill_rect_in(
        frame,
        vw,
        vh,
        PORTRAIT_BOX_X,
        PORTRAIT_BOX_Y,
        PORTRAIT_BOX_SIZE,
        PORTRAIT_BOX_SIZE,
        RGBA_PANEL_EDGE,
    );
    fill_rect_in(
        frame,
        vw,
        vh,
        PORTRAIT_BOX_X + 1,
        PORTRAIT_BOX_Y + 1,
        PORTRAIT_BOX_SIZE - 2,
        PORTRAIT_BOX_SIZE - 2,
        RGBA_PANEL_BEVEL,
    );
    fill_rect_in(
        frame,
        vw,
        vh,
        PORTRAIT_BOX_X + 2,
        PORTRAIT_BOX_Y + 2,
        PORTRAIT_BOX_SIZE - 4,
        PORTRAIT_BOX_SIZE - 4,
        [24, 38, 82, 255],
    );

    if let Some(pixels) = portrait {
        let stride = if pixels.len() >= 64 * 64 { 64usize } else { 56usize };
        let crop = stride.saturating_sub(56) / 2;
        for row in 0..56usize {
            for col in 0..56usize {
                if let Some(&rgba) = pixels.get((row + crop) * stride + (col + crop))
                    && rgba[3] != 0
                {
                    put_pixel_in(
                        frame,
                        vw,
                        vh,
                        PORTRAIT_BOX_X + 2 + i32::try_from(col).unwrap_or(0),
                        PORTRAIT_BOX_Y + 2 + i32::try_from(row).unwrap_or(0),
                        rgba,
                    );
                }
            }
        }
    } else {
        // Crisp stylized Goku fallback bust inside the 56x56 inner portrait frame.
        let bx = PORTRAIT_BOX_X + 2;
        let by = PORTRAIT_BOX_Y + 2;
        fill_rect_in(frame, vw, vh, bx + 14, by + 8, 28, 12, [18, 22, 34, 255]);
        fill_rect_in(frame, vw, vh, bx + 10, by + 13, 36, 8, [18, 22, 34, 255]);
        fill_rect_in(frame, vw, vh, bx + 17, by + 17, 22, 18, [248, 196, 144, 255]);
        fill_rect_in(frame, vw, vh, bx + 21, by + 23, 4, 3, [20, 24, 36, 255]);
        fill_rect_in(frame, vw, vh, bx + 31, by + 23, 4, 3, [20, 24, 36, 255]);
        fill_rect_in(frame, vw, vh, bx + 12, by + 35, 32, 21, [236, 112, 24, 255]);
        fill_rect_in(frame, vw, vh, bx + 20, by + 35, 16, 14, [32, 64, 152, 255]);
    }

    let stats = menu.stats();
    let (hp, max_hp) = field.map_or((stats.hp, stats.max_hp), |f| {
        // Prefer menu stats when updated (e.g. after supply use), else live field HP.
        let (fhp, fmax) = f.player_hp();
        if stats.max_hp > 0 {
            (stats.hp, stats.max_hp)
        } else {
            (fhp, fmax)
        }
    });
    let (ki, max_ki) = field.map_or((stats.ki, stats.max_ki), |f| {
        let (fki, fmax) = f.player_ki();
        if stats.max_ki > 0 {
            (stats.ki, stats.max_ki)
        } else {
            (fki, fmax)
        }
    });
    let level = menu.level();
    let (cur_xp, next_xp) = menu.xp();
    let zenie = menu.zenie();

    // Name + Level centered below portrait.
    let fighter_name = field
        .map(|f| f.leader_character_name().to_ascii_uppercase())
        .unwrap_or_else(|| "GOKU".to_string());
    let center_x = LEFT_CARD_X + LEFT_CARD_W / 2;
    draw_at_top(
        frame,
        vw,
        vh,
        &text.small,
        &format!("{fighter_name}  LVL {level}"),
        center_x,
        106,
        ALIGN_CENTRE,
        RGBA_GOLD_TEXT,
    );
    fill_rect_in(frame, vw, vh, LEFT_CARD_X + 10, 117, LEFT_CARD_W - 20, 1, RGBA_DIVIDER);

    let bar_x = LEFT_CARD_X + 10;
    let bar_w = LEFT_CARD_W - 20; // 116px
    let right_x = bar_x + bar_w;

    // HP row + beveled emerald bar.
    draw_at_top(frame, vw, vh, &text.small, "HP", bar_x, 122, ALIGN_LEFT, [144, 248, 168, 255]);
    draw_at_top(
        frame,
        vw,
        vh,
        &text.small,
        &format!("{hp}/{max_hp}"),
        right_x,
        122,
        ALIGN_RIGHT,
        RGBA_BODY,
    );
    let hp_w = if max_hp > 0 {
        i32::from(hp) * bar_w / i32::from(max_hp)
    } else {
        0
    };
    draw_beveled_bar(
        frame,
        vw,
        vh,
        bar_x,
        132,
        bar_w,
        7,
        hp_w,
        [48, 18, 24, 255],
        [48, 208, 88, 255],
        [136, 248, 156, 255],
    );

    // KI row + beveled cyan bar.
    draw_at_top(frame, vw, vh, &text.small, "KI", bar_x, 144, ALIGN_LEFT, [144, 224, 255, 255]);
    draw_at_top(
        frame,
        vw,
        vh,
        &text.small,
        &format!("{ki}/{max_ki}"),
        right_x,
        144,
        ALIGN_RIGHT,
        RGBA_BODY,
    );
    let ki_w = if max_ki > 0 {
        i32::from(ki) * bar_w / i32::from(max_ki)
    } else {
        0
    };
    draw_beveled_bar(
        frame,
        vw,
        vh,
        bar_x,
        154,
        bar_w,
        7,
        ki_w,
        [18, 32, 64, 255],
        [44, 164, 248, 255],
        [144, 224, 255, 255],
    );

    // XP row + beveled gold progress bar.
    draw_at_top(frame, vw, vh, &text.small, "XP", bar_x, 166, ALIGN_LEFT, RGBA_GOLD_TEXT);
    draw_at_top(
        frame,
        vw,
        vh,
        &text.small,
        &format!("{cur_xp}"),
        right_x,
        166,
        ALIGN_RIGHT,
        [244, 234, 196, 255],
    );
    let xp_w = if next_xp == 0 {
        bar_w
    } else {
        let total = u64::from(cur_xp).saturating_add(u64::from(next_xp)).max(1);
        ((u64::from(cur_xp) * bar_w as u64) / total) as i32
    };
    draw_beveled_bar(
        frame,
        vw,
        vh,
        bar_x,
        176,
        bar_w,
        6,
        xp_w,
        [38, 30, 18, 255],
        [236, 178, 40, 255],
        [255, 232, 128, 255],
    );

    // ZENIE badge at bottom of card.
    draw_bordered_box(
        frame,
        vw,
        vh,
        bar_x,
        188,
        bar_w,
        16,
        [176, 134, 42, 255],
        [22, 32, 66, 255],
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        "ZENIE",
        bar_x + 6,
        188,
        16,
        ALIGN_LEFT,
        RGBA_GOLD_TEXT,
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        &format!("{zenie}"),
        right_x - 6,
        188,
        16,
        ALIGN_RIGHT,
        RGBA_CREAM,
    );
}

fn draw_subtab_pill(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    text: &GameText,
    x: i32,
    label: &str,
    active: bool,
) {
    if active {
        draw_bordered_box(
            frame,
            vw,
            vh,
            x,
            SUBTAB_Y,
            SUBTAB_W,
            SUBTAB_H,
            RGBA_CURSOR_GOLD,
            RGBA_ROW_ACTIVE_BG,
        );
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            label,
            x + SUBTAB_W / 2,
            SUBTAB_Y,
            SUBTAB_H,
            ALIGN_CENTRE,
            RGBA_CREAM,
        );
    } else {
        draw_bordered_box(
            frame,
            vw,
            vh,
            x,
            SUBTAB_Y,
            SUBTAB_W,
            SUBTAB_H,
            RGBA_ROW_IDLE_EDGE,
            RGBA_ROW_IDLE_BG,
        );
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            label,
            x + SUBTAB_W / 2,
            SUBTAB_Y,
            SUBTAB_H,
            ALIGN_CENTRE,
            RGBA_MUTED,
        );
    }
}

fn draw_back_pill(frame: &mut [u8], vw: usize, vh: usize, text: &GameText) {
    draw_bordered_box(
        frame,
        vw,
        vh,
        BACK_BTN_X,
        BACK_BTN_Y,
        BACK_BTN_W,
        BACK_BTN_H,
        RGBA_CURSOR_GOLD,
        RGBA_ROW_ACTIVE_BG,
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        "< BACK",
        BACK_BTN_X + BACK_BTN_W / 2,
        BACK_BTN_Y,
        BACK_BTN_H,
        ALIGN_CENTRE,
        RGBA_CREAM,
    );
}

fn draw_journal_panel(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    text: &GameText,
    art: &PauseArt,
) {
    let done = menu.journal_tab_completed();
    draw_subtab_pill(frame, vw, vh, text, SUBTAB_LEFT_X, "ACTIVE", !done);
    draw_subtab_pill(frame, vw, vh, text, SUBTAB_RIGHT_X, "COMPLETED", done);

    let goals = if done {
        menu.journal_completed_goals()
    } else {
        menu.journal_active_goals()
    };

    if goals.is_empty() {
        let msg = if done {
            "NO COMPLETED OBJECTIVES"
        } else {
            "NO ACTIVE OBJECTIVES"
        };
        draw_at_top(
            frame,
            vw,
            vh,
            &text.small,
            msg,
            CONTENT_X + CONTENT_W / 2,
            132,
            ALIGN_CENTRE,
            RGBA_MUTED,
        );
        return;
    }

    let mut cur_y = 83;
    let max_y = 200;
    for &goal_id in goals {
        let raw = units_to_clean_string(text.string(goal_id));
        if raw.is_empty() {
            continue;
        }
        let wrapped = wrap_text(&text.small, &raw, 218, 3);
        let block_h = i32::try_from(wrapped.len()).unwrap_or(1) * 11 + 8;
        if cur_y + block_h > max_y {
            break;
        }
        draw_bordered_box(
            frame,
            vw,
            vh,
            CONTENT_X,
            cur_y,
            CONTENT_W,
            block_h,
            RGBA_ROW_IDLE_EDGE,
            RGBA_ROW_IDLE_BG,
        );
        blit_in(frame, vw, vh, &art.goal_star, CONTENT_X + 5, cur_y + 3);
        for (line_idx, line) in wrapped.iter().enumerate() {
            let ly = cur_y + 5 + i32::try_from(line_idx).unwrap_or(0) * 11;
            draw_at_top(frame, vw, vh, &text.small, line, CONTENT_X + 22, ly, ALIGN_LEFT, RGBA_BODY);
        }
        cur_y += block_h + 5;
    }
}

fn draw_status_panel(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    text: &GameText,
) {
    let stats = menu.stats();
    let tiles: [(&str, u8, [u8; 4], [u8; 4]); 4] = [
        ("STR", stats.strength, [236, 100, 64, 255], [255, 168, 132, 255]),
        ("POW", stats.endurance, [156, 108, 244, 255], [204, 176, 255, 255]),
        ("END", stats.power, [52, 200, 156, 255], [140, 244, 212, 255]),
        ("SPD", stats.speed, [72, 196, 248, 255], [164, 232, 255, 255]),
    ];
    let max_stat = tiles
        .iter()
        .map(|t| i32::from(t.1))
        .max()
        .unwrap_or(100)
        .max(100);

    let tile_w = 118;
    let tile_h = 34;
    for (idx, (label, val, fill, hi)) in tiles.iter().enumerate() {
        let col = i32::try_from(idx % 2).unwrap_or(0);
        let row = i32::try_from(idx / 2).unwrap_or(0);
        let tx = CONTENT_X + col * (tile_w + 8);
        let ty = 58 + row * (tile_h + 8);
        draw_bordered_box(frame, vw, vh, tx, ty, tile_w, tile_h, RGBA_DIVIDER, RGBA_PANEL);
        fill_rect_in(frame, vw, vh, tx + 2, ty + 2, tile_w - 4, 1, RGBA_PANEL_BEVEL);
        draw_at_top(frame, vw, vh, &text.small, label, tx + 8, ty + 6, ALIGN_LEFT, RGBA_GOLD_TEXT);
        draw_at_top(
            frame,
            vw,
            vh,
            &text.small,
            &format!("{val}"),
            tx + tile_w - 8,
            ty + 6,
            ALIGN_RIGHT,
            RGBA_CREAM,
        );
        let bar_w = tile_w - 16;
        let fill_w = (i32::from(*val) * bar_w / max_stat).clamp(4, bar_w);
        draw_beveled_bar(
            frame,
            vw,
            vh,
            tx + 8,
            ty + 20,
            bar_w,
            7,
            fill_w,
            [14, 22, 46, 255],
            *fill,
            *hi,
        );
    }

    // XP / NEXT and TIME strip (y = 142..166).
    draw_bordered_box(
        frame,
        vw,
        vh,
        CONTENT_X,
        142,
        CONTENT_W,
        24,
        RGBA_DIVIDER,
        RGBA_ROW_IDLE_BG,
    );
    let (_, next_xp) = menu.xp();
    let (mins, secs) = menu.play_time();
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        &format!("NEXT LVL: {next_xp} XP"),
        CONTENT_X + 8,
        142,
        24,
        ALIGN_LEFT,
        RGBA_BODY,
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        &format!("TIME {mins}:{secs:02}"),
        CONTENT_X + CONTENT_W - 8,
        142,
        24,
        ALIGN_RIGHT,
        RGBA_GOLD_TEXT,
    );

    // Tappable golden TECHNIQUES > button (y = 176..200).
    draw_active_tab_pill(
        frame,
        vw,
        vh,
        STATUS_TECH_BTN_X,
        STATUS_TECH_BTN_Y,
        STATUS_TECH_BTN_W,
        STATUS_TECH_BTN_H,
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        "TECHNIQUES  >",
        STATUS_TECH_BTN_X + STATUS_TECH_BTN_W / 2,
        STATUS_TECH_BTN_Y,
        STATUS_TECH_BTN_H - 2,
        ALIGN_CENTRE,
        RGBA_CREAM,
    );
}

fn draw_skills_panel(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    text: &GameText,
) {
    draw_back_pill(frame, vw, vh, text);
    let techs = menu.techniques();
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        &format!("{} UNLOCKED", techs.len()),
        CONTENT_X + CONTENT_W - 2,
        BACK_BTN_Y,
        BACK_BTN_H,
        ALIGN_RIGHT,
        RGBA_MUTED,
    );

    if techs.is_empty() {
        draw_at_top(
            frame,
            vw,
            vh,
            &text.small,
            "NO TECHNIQUES UNLOCKED",
            CONTENT_X + CONTENT_W / 2,
            132,
            ALIGN_CENTRE,
            RGBA_MUTED,
        );
        return;
    }

    let cursor = menu.skill_cursor();
    let top = scroll_top(cursor, LIST_VISIBLE_ROWS);
    for (vis, &tech_id) in techs.iter().enumerate().skip(top).take(LIST_VISIBLE_ROWS) {
        let row_idx = vis - top;
        let ry = LIST_Y0 + i32::try_from(row_idx).unwrap_or(0) * LIST_ROW_PITCH;
        let selected = vis == cursor;
        if selected {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                LIST_ROW_H,
                RGBA_CURSOR_GOLD,
                RGBA_ROW_ACTIVE_BG,
            );
            fill_rect_in(frame, vw, vh, CONTENT_X + 2, ry + 3, 3, LIST_ROW_H - 6, RGBA_CURSOR_GOLD);
        } else {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                LIST_ROW_H,
                RGBA_ROW_IDLE_EDGE,
                RGBA_ROW_IDLE_BG,
            );
        }

        let name = menu
            .technique_name_id(vis)
            .map(|id| units_to_clean_string(text.string(id)))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| technique_fallback_name(tech_id).to_string());
        let label = truncate_to_width(&text.small, &name, CONTENT_W - 44);
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            &label,
            CONTENT_X + 12,
            ry,
            LIST_ROW_H,
            ALIGN_LEFT,
            if selected { RGBA_CREAM } else { RGBA_BODY },
        );
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            "KI",
            CONTENT_X + CONTENT_W - 10,
            ry,
            LIST_ROW_H,
            ALIGN_RIGHT,
            if selected { RGBA_GOLD_TEXT } else { RGBA_MUTED },
        );
    }
}

fn draw_inventory_panel(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    text: &GameText,
) {
    let inv_tab = menu.inventory_tab();
    draw_subtab_pill(
        frame,
        vw,
        vh,
        text,
        SUBTAB_LEFT_X,
        "SUPPLIES",
        inv_tab == InventoryTab::Supplies,
    );
    draw_subtab_pill(
        frame,
        vw,
        vh,
        text,
        SUBTAB_RIGHT_X,
        "STORY ITEMS",
        inv_tab == InventoryTab::StoryItems,
    );

    let rows = menu.inventory_rows();
    if rows.is_empty() {
        let msg = if inv_tab == InventoryTab::Supplies {
            "NO SUPPLIES IN PACK"
        } else {
            "NO STORY ITEMS HELD"
        };
        draw_at_top(
            frame,
            vw,
            vh,
            &text.small,
            msg,
            CONTENT_X + CONTENT_W / 2,
            132,
            ALIGN_CENTRE,
            RGBA_MUTED,
        );
        return;
    }

    let cursor = menu.inventory_cursor();
    let top = scroll_top(cursor, LIST_VISIBLE_ROWS);
    for (idx, row) in rows.iter().enumerate().skip(top).take(LIST_VISIBLE_ROWS) {
        let vis = idx - top;
        let ry = LIST_Y0 + i32::try_from(vis).unwrap_or(0) * LIST_ROW_PITCH;
        let selected = idx == cursor;
        if selected {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                LIST_ROW_H,
                RGBA_CURSOR_GOLD,
                RGBA_ROW_ACTIVE_BG,
            );
            fill_rect_in(frame, vw, vh, CONTENT_X + 2, ry + 3, 3, LIST_ROW_H - 6, RGBA_CURSOR_GOLD);
        } else {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                LIST_ROW_H,
                RGBA_ROW_IDLE_EDGE,
                RGBA_ROW_IDLE_BG,
            );
        }

        let name = units_to_clean_string(text.string(row.name_text));
        let display = truncate_to_width(&text.small, &name, 180);
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            &display,
            CONTENT_X + 12,
            ry,
            LIST_ROW_H,
            ALIGN_LEFT,
            if selected { RGBA_CREAM } else { RGBA_BODY },
        );

        let qty_x = CONTENT_X + CONTENT_W - 42;
        draw_bordered_box(
            frame,
            vw,
            vh,
            qty_x,
            ry + 3,
            36,
            LIST_ROW_H - 6,
            if selected {
                RGBA_CURSOR_GOLD
            } else {
                RGBA_DIVIDER
            },
            [14, 22, 48, 255],
        );
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            &format!("x{}", row.count),
            qty_x + 18,
            ry + 3,
            LIST_ROW_H - 6,
            ALIGN_CENTRE,
            RGBA_GOLD_TEXT,
        );
    }
}

fn draw_equip_panel(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    text: &GameText,
) {
    const SLOT_LABELS: [&str; 4] = ["BODY", "HANDS", "FEET", "ACCESSORY"];

    if menu.equip_list_open() {
        draw_back_pill(frame, vw, vh, text);
        let slot_name = SLOT_LABELS.get(menu.equip_cursor()).copied().unwrap_or("GEAR");
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            &format!("SLOT: {slot_name}"),
            CONTENT_X + CONTENT_W - 2,
            BACK_BTN_Y,
            BACK_BTN_H,
            ALIGN_RIGHT,
            RGBA_GOLD_TEXT,
        );

        let entries = menu.equip_list_entries();
        if entries.is_empty() {
            draw_at_top(
                frame,
                vw,
                vh,
                &text.small,
                "NO EQUIPMENT AVAILABLE",
                CONTENT_X + CONTENT_W / 2,
                132,
                ALIGN_CENTRE,
                RGBA_MUTED,
            );
            return;
        }

        let cursor = menu.equip_list_cursor();
        let top = scroll_top(cursor, LIST_VISIBLE_ROWS);
        for (idx, &name_id) in entries.iter().enumerate().skip(top).take(LIST_VISIBLE_ROWS) {
            let vis = idx - top;
            let ry = LIST_Y0 + i32::try_from(vis).unwrap_or(0) * LIST_ROW_PITCH;
            let selected = idx == cursor;
            if selected {
                draw_bordered_box(
                    frame,
                    vw,
                    vh,
                    CONTENT_X,
                    ry,
                    CONTENT_W,
                    LIST_ROW_H,
                    RGBA_CURSOR_GOLD,
                    RGBA_ROW_ACTIVE_BG,
                );
                fill_rect_in(
                    frame,
                    vw,
                    vh,
                    CONTENT_X + 2,
                    ry + 3,
                    3,
                    LIST_ROW_H - 6,
                    RGBA_CURSOR_GOLD,
                );
            } else {
                draw_bordered_box(
                    frame,
                    vw,
                    vh,
                    CONTENT_X,
                    ry,
                    CONTENT_W,
                    LIST_ROW_H,
                    RGBA_ROW_IDLE_EDGE,
                    RGBA_ROW_IDLE_BG,
                );
            }
            let name = units_to_clean_string(text.string(name_id));
            let display = truncate_to_width(&text.small, &name, CONTENT_W - 24);
            draw_in_box(
                frame,
                vw,
                vh,
                &text.small,
                &display,
                CONTENT_X + 12,
                ry,
                LIST_ROW_H,
                ALIGN_LEFT,
                if selected { RGBA_CREAM } else { RGBA_BODY },
            );
        }
        return;
    }

    let slot_names = menu.equip_slot_names();
    let cursor = menu.equip_cursor();
    for (slot, (&label, &name_id)) in SLOT_LABELS.iter().zip(slot_names.iter()).enumerate() {
        let ry = EQUIP_SLOT_Y0 + i32::try_from(slot).unwrap_or(0) * EQUIP_SLOT_PITCH;
        let selected = slot == cursor;
        if selected {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                EQUIP_SLOT_H,
                RGBA_CURSOR_GOLD,
                RGBA_ROW_ACTIVE_BG,
            );
        } else {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                EQUIP_SLOT_H,
                RGBA_ROW_IDLE_EDGE,
                RGBA_ROW_IDLE_BG,
            );
        }

        // Slot label tag on left.
        let tag_w = 72;
        draw_bordered_box(
            frame,
            vw,
            vh,
            CONTENT_X + 5,
            ry + 5,
            tag_w,
            EQUIP_SLOT_H - 10,
            if selected {
                RGBA_CURSOR_GOLD
            } else {
                RGBA_DIVIDER
            },
            [14, 22, 48, 255],
        );
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            label,
            CONTENT_X + 5 + tag_w / 2,
            ry + 5,
            EQUIP_SLOT_H - 10,
            ALIGN_CENTRE,
            RGBA_GOLD_TEXT,
        );

        let item_name = units_to_clean_string(text.string(name_id));
        let display = truncate_to_width(&text.small, &item_name, CONTENT_W - tag_w - 28);
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            &display,
            CONTENT_X + tag_w + 13,
            ry,
            EQUIP_SLOT_H,
            ALIGN_LEFT,
            if selected { RGBA_CREAM } else { RGBA_BODY },
        );

        if selected {
            draw_in_box(
                frame,
                vw,
                vh,
                &text.small,
                ">",
                CONTENT_X + CONTENT_W - 8,
                ry,
                EQUIP_SLOT_H,
                ALIGN_RIGHT,
                RGBA_CURSOR_GOLD,
            );
        }
    }
}

fn draw_segmented_bar(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    segments: u8,
    filled: u8,
    active_col: [u8; 4],
    highlight_col: [u8; 4],
) {
    let seg_count = i32::from(segments.max(1));
    let gap = 2;
    let seg_w = ((w - gap * (seg_count - 1)) / seg_count).max(2);
    for idx in 0..seg_count {
        let sx = x + idx * (seg_w + gap);
        let lit = idx < i32::from(filled);
        if lit {
            fill_rect_in(frame, vw, vh, sx, y, seg_w, h, active_col);
            fill_rect_in(frame, vw, vh, sx, y, seg_w, 2, highlight_col);
        } else {
            fill_rect_in(frame, vw, vh, sx, y, seg_w, h, [22, 32, 62, 255]);
            fill_rect_in(frame, vw, vh, sx, y + h - 1, seg_w, 1, [38, 56, 98, 255]);
        }
    }
}

fn draw_options_panel(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    menu: &PauseMenu,
    text: &GameText,
) {
    let opts = menu.options();
    let rem = remaster_options_snapshot();
    let cursor = menu.options_cursor();

    // 1. Multi-page Options sub-tabs (`AUDIO` | `CONTROLS` | `SYSTEM` | `CO-OP`)
    let sub_labels = ["AUDIO", "CTRL", "SYSTEM", "CO-OP"];
    let sub_w = (CONTENT_W - 12) / 4;
    for (idx, &label) in sub_labels.iter().enumerate() {
        let sx = CONTENT_X + i32::try_from(idx).unwrap_or(0) * (sub_w + 4);
        let active = rem.page as usize == idx;
        draw_bordered_box(
            frame,
            vw,
            vh,
            sx,
            OPT_SUBTAB_Y,
            sub_w,
            OPT_SUBTAB_H,
            if active { RGBA_CURSOR_GOLD } else { RGBA_ROW_IDLE_EDGE },
            if active { RGBA_ROW_ACTIVE_BG } else { RGBA_ROW_IDLE_BG },
        );
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            label,
            sx + sub_w / 2,
            OPT_SUBTAB_Y,
            OPT_SUBTAB_H,
            ALIGN_CENTRE,
            if active { RGBA_GOLD_TEXT } else { RGBA_BODY },
        );
    }

    let labels: &[&str] = match rem.page {
        1 => &["TOUCH HUD", "FLOAT STICK", "OPACITY", "HAPTICS"],
        2 => &["SHOW FPS", "AUTO UPDATE", "CREDITS", "SLEEP MODE"],
        3 => &["HOST LAN", "JOIN LAN", "ONLINE CO-OP", "DISCONNECT"],
        _ => &["SFX VOL", "MUSIC VOL", "TEXT SPD"],
    };

    for (row, &label) in labels.iter().enumerate() {
        let ry = OPT_PAGE_ROW_Y0 + i32::try_from(row).unwrap_or(0) * OPT_PAGE_ROW_PITCH;
        let selected = row == cursor;
        if selected {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                OPT_PAGE_ROW_H,
                RGBA_CURSOR_GOLD,
                RGBA_ROW_ACTIVE_BG,
            );
            fill_rect_in(
                frame,
                vw,
                vh,
                CONTENT_X + 2,
                ry + 3,
                3,
                OPT_PAGE_ROW_H - 6,
                RGBA_CURSOR_GOLD,
            );
        } else {
            draw_bordered_box(
                frame,
                vw,
                vh,
                CONTENT_X,
                ry,
                CONTENT_W,
                OPT_PAGE_ROW_H,
                RGBA_ROW_IDLE_EDGE,
                RGBA_ROW_IDLE_BG,
            );
        }

        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            label,
            CONTENT_X + 12,
            ry,
            OPT_PAGE_ROW_H,
            ALIGN_LEFT,
            if selected { RGBA_CREAM } else { RGBA_BODY },
        );

        let bar_y = ry + (OPT_PAGE_ROW_H - OPT_BAR_H) / 2;
        match (rem.page, row) {
            (0, 0) => {
                draw_segmented_bar(
                    frame,
                    vw,
                    vh,
                    OPT_BAR_X,
                    bar_y,
                    OPT_BAR_W,
                    OPT_BAR_H,
                    10,
                    opts.sfx_volume.min(10),
                    [48, 204, 108, 255],
                    [144, 248, 176, 255],
                );
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &format!("{}", opts.sfx_volume),
                    CONTENT_X + CONTENT_W - 8,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    RGBA_GOLD_TEXT,
                );
            }
            (0, 1) => {
                draw_segmented_bar(
                    frame,
                    vw,
                    vh,
                    OPT_BAR_X,
                    bar_y,
                    OPT_BAR_W,
                    OPT_BAR_H,
                    10,
                    opts.music_volume.min(10),
                    [56, 168, 248, 255],
                    [156, 228, 255, 255],
                );
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &format!("{}", opts.music_volume),
                    CONTENT_X + CONTENT_W - 8,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    RGBA_GOLD_TEXT,
                );
            }
            (0, 2) => {
                draw_segmented_bar(
                    frame,
                    vw,
                    vh,
                    OPT_BAR_X,
                    bar_y,
                    OPT_BAR_W,
                    OPT_BAR_H,
                    8,
                    opts.option0.min(8),
                    [240, 184, 52, 255],
                    [255, 232, 132, 255],
                );
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &format!("{}", opts.option0),
                    CONTENT_X + CONTENT_W - 8,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    RGBA_GOLD_TEXT,
                );
            }
            (1, 0) | (1, 1) | (1, 3) | (2, 0) => {
                let on = match (rem.page, row) {
                    (1, 0) => rem.show_touch_controls,
                    (1, 1) => rem.floating_thumbstick,
                    (1, 3) => rem.haptics_enabled,
                    _ => rem.show_fps,
                };
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    if on { "ON" } else { "OFF" },
                    CONTENT_X + CONTENT_W - 10,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    if on { [110, 255, 190, 255] } else { [164, 176, 198, 255] },
                );
            }
            (1, 2) => {
                draw_segmented_bar(
                    frame,
                    vw,
                    vh,
                    OPT_BAR_X,
                    bar_y,
                    OPT_BAR_W,
                    OPT_BAR_H,
                    10,
                    rem.touch_opacity_steps.min(10),
                    [96, 180, 255, 255],
                    [188, 236, 255, 255],
                );
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &format!("{}%", u16::from(rem.touch_opacity_steps) * 10),
                    CONTENT_X + CONTENT_W - 8,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    RGBA_GOLD_TEXT,
                );
            }
            (2, 1) => {
                let status = crate::updater::update_status_label();
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &status,
                    CONTENT_X + CONTENT_W - 10,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    [110, 240, 255, 255],
                );
            }
            (2, 2) | (2, 3) => {
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    "OPEN >",
                    CONTENT_X + CONTENT_W - 10,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    RGBA_GOLD_TEXT,
                );
            }
            (3, 0) => {
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    "START :7777 >",
                    CONTENT_X + CONTENT_W - 10,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    [110, 255, 190, 255],
                );
            }
            (3, 1) => {
                let target = crate::net_coop::discovered_lan_host()
                    .unwrap_or_else(|| "AUTO SCAN >".to_string());
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &target,
                    CONTENT_X + CONTENT_W - 10,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    [110, 240, 255, 255],
                );
            }
            (3, 2) => {
                let label = if crate::net_coop::is_discord_linked() {
                    "AUTO JOIN/HOST >"
                } else {
                    "LINK DISCORD >"
                };
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    label,
                    CONTENT_X + CONTENT_W - 10,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    [110, 240, 255, 255],
                );
            }
            (3, 3) => {
                let status = crate::net_coop::coop_status_summary();
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    &status,
                    CONTENT_X + CONTENT_W - 10,
                    ry,
                    OPT_PAGE_ROW_H,
                    ALIGN_RIGHT,
                    RGBA_GOLD_TEXT,
                );
            }
            _ => {}
        }
    }
}

fn compose(view: &PauseView, text: &GameText, art: &PauseArt) -> Vec<u8> {
    let mut frame = vec![0; buus_formats::gba::FRAME_WIDTH * buus_formats::gba::FRAME_HEIGHT * 4];
    let (width, height) = (
        buus_formats::gba::FRAME_WIDTH as i32,
        buus_formats::gba::FRAME_HEIGHT as i32,
    );
    fill_rect(&mut frame, 0, 0, width, height, RGBA_BACKGROUND);
    fill_rect(&mut frame, 0, 0, width, 2, RGBA_PANEL_EDGE);
    fill_rect(&mut frame, 0, height - 2, width, 2, RGBA_PANEL_EDGE);
    for rect in &view.rects {
        fill_rect(
            &mut frame,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            RGBA_PANEL_EDGE,
        );
        fill_rect(
            &mut frame,
            rect.x + 1,
            rect.y + 1,
            rect.width - 2,
            rect.height - 2,
            RGBA_PANEL,
        );
        fill_rect(
            &mut frame,
            rect.x + 2,
            rect.y + 2,
            (rect.width - 4).max(0),
            1,
            RGBA_PANEL_BEVEL,
        );
    }
    // Draw cursor highlight behind text first so labels stay crisp on top.
    for line in &view.lines {
        if let LineValue::Icon(Icon::EquipCursor) = line.value {
            art.draw(&mut frame, Icon::EquipCursor, line.x, line.y);
        }
    }
    for line in &view.lines {
        if let Some(units) = line_units(line, text) {
            let font = match line.font {
                PauseFont::Small => &text.small,
                PauseFont::Large => &text.large,
            };
            draw_line(&mut frame, font, &units, line);
        }
    }
    for line in &view.lines {
        if let LineValue::Icon(icon) = line.value
            && icon != Icon::EquipCursor
        {
            art.draw(&mut frame, icon, line.x, line.y);
        }
    }
    draw_menu_items(&mut frame, text, &view.options_text, &view.options_rows);
    frame
}

fn draw_line(frame: &mut [u8], font: &Font, units: &[u16], line: &DrawLine) {
    let flags = match line.align {
        Align::Left => ALIGN_LEFT,
        Align::Centre => ALIGN_CENTRE,
        Align::Right => ALIGN_RIGHT,
    };
    let y = if line.y >= 134 { line.y - 4 } else { line.y };
    draw_text(frame, font, units, line.x, y, flags, RGBA_TEXT);
}

/// The UTF-16 text of a line: its string formatted with the line's value, or the value alone.
/// `None` for icons, which are not drawn yet.
fn line_units(line: &DrawLine, text: &GameText) -> Option<Vec<u16>> {
    let label = line.text_id.map(|id| text.string(id));
    let formatted = |args: &[i32], fallback: String| match label {
        Some(format) => format_units(format, args, &[])
            .map(|formatted| formatted.units)
            .unwrap_or_else(|_| fallback.encode_utf16().collect()),
        None => fallback.encode_utf16().collect(),
    };
    match &line.value {
        LineValue::Blank => label.map(<[u16]>::to_vec),
        LineValue::Literal(literal) => Some(literal.encode_utf16().collect()),
        LineValue::Number(number) => Some(formatted(&[*number], number.to_string())),
        LineValue::Ratio { current, max } => {
            Some(formatted(&[*current, *max], format!("{current}/{max}")))
        }
        LineValue::Clock { minutes, seconds } => Some(formatted(
            &[*minutes, *seconds],
            format!("{minutes}:{seconds:02}"),
        )),
        LineValue::NameLevel { name_text, level } => {
            let mut units = text.string(*name_text).to_vec();
            units.extend(format!(" LVL {level}").encode_utf16());
            Some(units)
        }
        LineValue::Technique(index) => {
            Some(technique_fallback_name(u16::from(*index)).encode_utf16().collect())
        }
        LineValue::Icon(_) => None,
    }
}

/// Opens the pause menu from the field's state. Returns false when the menu cannot be built.
pub fn open_from_field(field: &FieldScene, flow: &mut PauseFlow, options: OptionsRecord) -> bool {
    match field.pause_menu() {
        Ok(mut menu) => {
            menu.set_options(options);
            flow.open(menu);
            true
        }
        Err(error) => {
            eprintln!("pause: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BACK_BTN_X, BACK_BTN_Y, CONTENT_X, LIST_Y0, OPT_BAR_W, OPT_BAR_X, OPT_ROW_PITCH,
        OPT_ROW_Y0, PauseArt, RESUME_BTN_X, RESUME_BTN_Y, STATUS_TECH_BTN_X, STATUS_TECH_BTN_Y,
        SUBTAB_LEFT_X, SUBTAB_RIGHT_X, SUBTAB_Y, TOP_TAB_STRIDE, TOP_TAB_X0, TOP_TAB_Y, compose,
        compose_widescreen, handle_pause_tap,
    };
    use crate::field_screen::FieldScene;
    use crate::game_text::GameText;
    use crate::menu_screen::RGBA_TEXT;
    use buus_formats::input::{GameButton, GameInput};
    use buus_formats::pause_menu::{
        InventoryTab, PauseOutcome, PauseTab, PauseView, TAB_ORDER,
    };
    use std::path::Path;
    use std::time::Instant;

    const MISO_SOUP: u16 = 655;
    const TEXT_INVENTORY_TAB: u16 = 33;

    fn inventory_view(field: &FieldScene) -> PauseView {
        let mut menu = field.pause_menu().expect("the pause menu opens");
        menu.step(&GameInput::from_current_bits(GameButton::R.mask()));
        menu.view()
    }

    #[test]
    fn the_inventory_page_draws_the_names_of_the_supplies_held() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("fonts and strings are extracted");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        field.state.add_supplies(0, 3);
        let view = inventory_view(&field);
        assert!(
            view.lines
                .iter()
                .any(|line| line.text_id == Some(TEXT_INVENTORY_TAB)
                    || line.text_id == Some(MISO_SOUP)),
            "the Inventory page names its tab and the supply"
        );
        let art = PauseArt::load(&assets).expect("the icons load");
        let frame = compose(&view, &text, &art);
        let ink = frame
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == RGBA_TEXT)
            .count();
        assert!(ink > 200, "the Inventory page has text: {ink} pixels");
    }

    #[test]
    fn the_status_page_draws_text_from_the_new_game_state() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("fonts and strings are extracted");
        let field = FieldScene::load(&assets).expect("the field loads");
        let menu = field.pause_menu().expect("the pause menu opens");
        let art = PauseArt::load(&assets).expect("the icons load");
        let frame = compose(&menu.view(), &text, &art);
        let ink = frame
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == RGBA_TEXT)
            .count();
        assert!(ink > 200, "the Status page has text: {ink} pixels");
        if let Some(path) = std::env::var_os("PAUSE_PPM") {
            let mut ppm = b"P6 240 160 255\n".to_vec();
            ppm.extend(
                frame
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]]),
            );
            std::fs::write(path, ppm).expect("write the frame");
        }
    }

    fn populated_field(assets: &Path) -> FieldScene {
        let mut field = FieldScene::load(assets).expect("the field loads");
        // Add Miso Soup (id 0) and another supply so Inventory is populated.
        field.state.add_supplies(0, 3);
        field.state.add_supplies(1, 2);
        // Set two main-story flags so Journal has both Completed and Active goals.
        let _ = field.state.set_flag(3);
        let _ = field.state.set_flag(12);
        field
    }

    #[test]
    fn e2e_pause_menu_full_lifecycle_all_tabs_and_actions() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = populated_field(&assets);
        let mut menu = field.pause_menu().expect("pause menu opens");

        // Starts on Status.
        assert_eq!(menu.tab(), PauseTab::Status);
        assert!(!menu.journal_active_goals().is_empty());
        assert!(!menu.journal_completed_goals().is_empty());

        // Cycle all 5 tabs in TAB_ORDER using R starting from Journal.
        menu.select_tab(TAB_ORDER[0]);
        for expected in TAB_ORDER {
            assert_eq!(menu.tab(), expected);
            let outcome = menu.step(&GameInput::from_current_bits(GameButton::R.mask()));
            assert_eq!(outcome, PauseOutcome::Stay);
        }
        assert_eq!(menu.tab(), TAB_ORDER[0]);

        // Open and close Skills on Status.
        menu.select_tab(PauseTab::Status);
        assert_eq!(
            menu.step(&GameInput::from_current_bits(GameButton::A.mask())),
            PauseOutcome::Stay
        );
        assert!(menu.skills_open());
        assert_eq!(
            menu.step(&GameInput::from_current_bits(GameButton::B.mask())),
            PauseOutcome::Stay
        );
        assert!(!menu.skills_open());

        // Consume Miso Soup on Inventory -> verifies HP heals and quantity decrements.
        menu.select_tab(PauseTab::Inventory);
        let rows_before = menu.inventory_rows();
        assert!(!rows_before.is_empty(), "supplies must be populated");
        let count_before = rows_before[0].count;
        let hp_before = menu.stats().hp;
        assert_eq!(
            menu.step(&GameInput::from_current_bits(GameButton::A.mask())),
            PauseOutcome::Stay
        );
        assert!(menu.pending_supply().is_some());
        field.apply_supply(&mut menu);
        let rows_after = menu.inventory_rows();
        assert_eq!(rows_after[0].count, count_before - 1);
        assert!(
            menu.stats().hp >= hp_before,
            "HP should not decrease after consuming supply"
        );

        // Update Options volume.
        menu.select_tab(PauseTab::Options);
        let sfx_before = menu.options().sfx_volume;
        let target_sfx = if sfx_before == 8 { 7 } else { sfx_before + 1 };
        menu.set_sfx_volume(target_sfx);
        assert_eq!(menu.options().sfx_volume, target_sfx);

        // Exit cleanly with B.
        assert_eq!(
            menu.step(&GameInput::from_current_bits(GameButton::B.mask())),
            PauseOutcome::Close
        );
    }

    #[test]
    fn e2e_pause_menu_touch_tap_hit_testing() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = populated_field(&assets);
        let mut menu = field.pause_menu().expect("pause menu opens");

        // Tap all 5 top tabs in TAB_ORDER.
        for (idx, expected) in TAB_ORDER.iter().enumerate() {
            let tx = TOP_TAB_X0 + i32::try_from(idx).unwrap_or(0) * TOP_TAB_STRIDE + 20;
            let outcome = handle_pause_tap(&mut menu, tx, TOP_TAB_Y + 8);
            assert_eq!(outcome, PauseOutcome::Stay);
            assert_eq!(menu.tab(), *expected);
        }

        // Status -> tap TECHNIQUES -> tap < BACK.
        menu.select_tab(PauseTab::Status);
        assert_eq!(
            handle_pause_tap(&mut menu, STATUS_TECH_BTN_X + 40, STATUS_TECH_BTN_Y + 10),
            PauseOutcome::Stay
        );
        assert!(menu.skills_open());
        assert_eq!(
            handle_pause_tap(&mut menu, BACK_BTN_X + 20, BACK_BTN_Y + 8),
            PauseOutcome::Stay
        );
        assert!(!menu.skills_open());

        // Inventory -> tap STORY ITEMS -> tap SUPPLIES -> tap first supply row.
        menu.select_tab(PauseTab::Inventory);
        handle_pause_tap(&mut menu, SUBTAB_RIGHT_X + 30, SUBTAB_Y + 8);
        assert_eq!(menu.inventory_tab(), InventoryTab::StoryItems);
        handle_pause_tap(&mut menu, SUBTAB_LEFT_X + 30, SUBTAB_Y + 8);
        assert_eq!(menu.inventory_tab(), InventoryTab::Supplies);
        handle_pause_tap(&mut menu, CONTENT_X + 30, LIST_Y0 + 10);
        assert!(menu.pending_supply().is_some());
        field.apply_supply(&mut menu);

        // Options -> tap SFX and MUSIC volume bars.
        menu.select_tab(PauseTab::Options);
        let sfx_y = OPT_ROW_Y0 + 10;
        let music_y = OPT_ROW_Y0 + OPT_ROW_PITCH + 10;
        handle_pause_tap(&mut menu, OPT_BAR_X + OPT_BAR_W * 8 / 10, sfx_y);
        assert_eq!(menu.options().sfx_volume, 8);
        handle_pause_tap(&mut menu, OPT_BAR_X + OPT_BAR_W * 3 / 10, music_y);
        assert_eq!(menu.options().music_volume, 3);

        // Tap RESUME -> PauseOutcome::Close.
        assert_eq!(
            handle_pause_tap(&mut menu, RESUME_BTN_X + 20, RESUME_BTN_Y + 8),
            PauseOutcome::Close
        );
    }

    #[test]
    fn widescreen_pause_renders_all_five_tabs_plus_skills_within_bounds_and_under_2ms() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("fonts and strings are extracted");
        let art = PauseArt::load(&assets).expect("pause art icons load");
        let field = populated_field(&assets);
        let mut menu = field.pause_menu().expect("pause menu opens");

        let vw = 426usize;
        let vh = 240usize;
        let views: [(PauseTab, bool, &str); 6] = [
            (PauseTab::Journal, false, "journal"),
            (PauseTab::Status, false, "status"),
            (PauseTab::Status, true, "skills"),
            (PauseTab::Inventory, false, "inventory"),
            (PauseTab::Equip, false, "equip"),
            (PauseTab::Options, false, "options"),
        ];

        let mut frames: Vec<Vec<u8>> = Vec::with_capacity(6);
        let mut total_elapsed_us = 0u128;

        for (tab, skills, name) in views {
            menu.select_tab(tab);
            if skills {
                menu.set_skills_open(true);
            }
            let mut buf = vec![0u8; vw * vh * 4];
            for px in buf.as_chunks_mut::<4>().0.iter_mut() {
                *px = [14, 18, 32, 255];
            }
            let t0 = Instant::now();
            compose_widescreen(&mut buf, vw, vh, &menu, Some(&field), None, &text, &art);
            let elapsed = t0.elapsed().as_micros();
            total_elapsed_us += elapsed;

            // Verify rich visual content (not blank / uniform).
            let bright_pixels = buf
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] > 180 || p[1] > 180 || p[2] > 180)
                .count();
            assert!(
                bright_pixels > 1500,
                "view {name} should render rich UI ink, got {bright_pixels} bright pixels"
            );
            frames.push(buf);
        }

        // Verify all 6 frames are mutually distinct.
        for i in 0..frames.len() {
            for j in (i + 1)..frames.len() {
                assert_ne!(
                    frames[i], frames[j],
                    "views {} and {} must render distinct frames",
                    views[i].2, views[j].2
                );
            }
        }

        let avg_ms = (total_elapsed_us as f64) / 6000.0;
        assert!(
            avg_ms < 2.0,
            "widescreen pause render must stay under 2.0 ms/frame, got {avg_ms:.3} ms"
        );

        // Optional 3x2 contact sheet PNG output for visual inspection.
        if let Some(path) = std::env::var_os("PAUSE_CONTACT_SHEET_PNG") {
            let cols = 3usize;
            let rows = 2usize;
            let gap = 8usize;
            let sheet_w = cols * vw + (cols + 1) * gap;
            let sheet_h = rows * vh + (rows + 1) * gap;
            let mut sheet = vec![0u8; sheet_w * sheet_h * 4];
            for px in sheet.as_chunks_mut::<4>().0.iter_mut() {
                *px = [6, 8, 16, 255];
            }
            for (idx, frame) in frames.iter().enumerate() {
                let c = idx % cols;
                let r = idx / cols;
                let ox = gap + c * (vw + gap);
                let oy = gap + r * (vh + gap);
                for y in 0..vh {
                    let src = (y * vw) * 4;
                    let dst = ((oy + y) * sheet_w + ox) * 4;
                    sheet[dst..dst + vw * 4].copy_from_slice(&frame[src..src + vw * 4]);
                }
            }
            let png = encode_rgba_png(sheet_w as u32, sheet_h as u32, &sheet);
            std::fs::write(&path, png).expect("write pause contact sheet PNG");
        }
    }

    fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let row_bytes = (width as usize) * 4;
        let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
        for row in rgba.chunks_exact(row_bytes) {
            raw.push(0);
            raw.extend_from_slice(row);
        }

        let mut zlib = Vec::new();
        zlib.extend_from_slice(&[0x78, 0x01]);
        let chunks: Vec<&[u8]> = raw.chunks(0xFFFF).collect();
        for (idx, block) in chunks.iter().enumerate() {
            let is_last = idx + 1 == chunks.len();
            zlib.push(u8::from(is_last));
            let len = block.len() as u16;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&(!len).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &b in &raw {
            s1 = (s1 + u32::from(b)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

        let mut png = Vec::new();
        png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        write_png_chunk(&mut png, *b"IHDR", &ihdr);
        write_png_chunk(&mut png, *b"IDAT", &zlib);
        write_png_chunk(&mut png, *b"IEND", &[]);
        png
    }

    fn write_png_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&kind);
        out.extend_from_slice(data);
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in kind.iter().chain(data.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }

    #[test]
    fn window_cursor_maps_to_widescreen_pause_tab_coordinates() {
        // 1280x720 window displaying 426x240 widescreen (scale = 3.0, off_x = 1.0, off_y = 0.0)
        // Inventory tab sits at x = 12 + 2*81 = 174..251, y = 4..22 in 426x240 space.
        let (gx, gy) = super::window_cursor_to_game_pixels(640.0, 36.0, 1280.0, 720.0, 426, 240)
            .expect("center-top click lands inside game viewport");
        assert!((174..251).contains(&gx), "gx={gx} should hit Inventory tab");
        assert!((4..22).contains(&gy), "gy={gy} should hit top tab bar");
    }
}
