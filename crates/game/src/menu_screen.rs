//! The title flow (title, main menu, Start submenu, Options) driven by `buus_formats::menus` and
//! drawn with the extracted fonts and strings over the title image.
//!
//! Not yet from the original: the menus' own background frame, the header and the footer hints
//! are not extracted, so the title image is the backdrop; the selected label is drawn in green
//! (measured in the emulator). The original's cursor on a label is an arrow sprite (seen beside
//! Credits), which is not drawn here.
//!
//! The options record is loaded at boot and saved when the Options page is left with a change
//! (`0x080064E6`). The volumes apply to the sound effects and the soundtrack at once.

use bevy::ecs::message::MessageWriter;
use bevy::prelude::{Assets, Image, Res, ResMut, Resource};
use buus_formats::menus::{
    MenuOutcome, MenuScreen, MenuState, OPTIONS_HEADER_STRING, OPTIONS_HEADER_X, OPTIONS_HEADER_Y,
    TextItem, ValueRow,
};
use buus_formats::save::{OptionsRecord, write_options};

use crate::game_text::{ALIGN_CENTRE, ALIGN_LEFT, GameText, draw_text, fill_rect, fill_rect_in};
use crate::gameplay::GameImage;
use crate::player_input::PlayerInput;
use crate::save_screen::SaveStore;
use crate::screen::Screen;
use crate::sfx::{PlaySfx, SfxLevel};
use crate::soundtrack::Soundtrack;
use crate::ui_theme::{
    ALIGN_RIGHT, BORDER_SLATE, CYAN_BRIGHT, CYAN_SOFT, DIVIDER_LINE, EMERALD_BRIGHT, EMERALD_DEEP,
    GOLD_BRIGHT, GOLD_CREAM, GOLD_DEEP, GOLD_PRIMARY, TEXT_BODY, TEXT_MUTED, TEXT_PRIMARY,
    VERSION_BADGE, draw_at_top_shadow, draw_footer_bar, draw_glass_card, draw_idle_row,
    draw_in_box, draw_in_box_shadow, draw_segmented_pips, draw_selected_pill, draw_toggle_pill,
    init_widescreen_backdrop, safe_margin_x, units_to_clean_string,
};

pub const RGBA_TEXT: [u8; 4] = [248, 248, 248, 255];
pub const RGBA_SELECTED: [u8; 4] = [248, 216, 64, 255];
/// The selected small label on the title and Options pages (emulator capture, RGB 0,248,0).
const RGBA_MENU_SELECTED: [u8; 4] = [0, 248, 0, 255];
/// The Options header (emulator capture, RGB 248,248,0).
const RGBA_HEADER: [u8; 4] = [248, 248, 0, 255];
/// Where a label's glyph top sits relative to the label's y. The original puts the top at y - 6 for
/// the small font and y - 7 for the large font (capture: START at y 120 is capitals from row 114).
/// `draw_text` puts the pen at y + 12 with the glyph top a few rows below it, so the origin passed
/// to it is shifted by these amounts to land the glyph top where the capture has it.
const SMALL_TOP_SHIFT: i32 = -24;
const LARGE_TOP_SHIFT: i32 = -21;
const RGBA_BAR: [u8; 4] = [248, 0, 0, 255];
const RGBA_BAR_EDGE_TOP: [u8; 4] = [248, 128, 128, 255];
const RGBA_BAR_EDGE_BOTTOM: [u8; 4] = [168, 8, 16, 255];
const RGBA_BAR_BACK: [u8; 4] = [56, 56, 56, 255];
const RGBA_BAR_BACK_EDGE: [u8; 4] = [120, 120, 120, 255];

/// The title flow's state and the backdrop shared by the menu screens.
#[derive(Resource)]
pub struct MenuFlow {
    menu: MenuState,
    pub background: Vec<u8>,
    /// The options as they were loaded or last saved. Leaving Options saves only a change.
    saved: OptionsRecord,
    /// Frames left before the save select replaces the title after a New Game press.
    save_select_delay: Option<u8>,
    /// 60 FPS animation tick driving Main Menu Ki embers, aura bloom, and specular sweep FX.
    anim_tick: u32,
}

/// Ticks between the press that leaves the title for the save select and the frame the save
/// select is first drawn. The emulator's save select is first drawn 44 frames after the press
/// (`docs/re/fidelity-opening.md`); the screen switch lands one tick before its first draw.
pub const SAVE_SELECT_DELAY_TICKS: u8 = 43;

impl MenuFlow {
    pub fn new(background: Vec<u8>, options: OptionsRecord) -> Self {
        Self {
            menu: MenuState::new(MenuScreen::Title, options),
            background,
            saved: options,
            save_select_delay: None,
            anim_tick: 0,
        }
    }

    /// Starts the delay before the save select opens (`SAVE_SELECT_DELAY_TICKS`).
    pub fn start_save_select_delay(&mut self) {
        self.save_select_delay = Some(SAVE_SELECT_DELAY_TICKS);
    }

    /// Whether the title is waiting on the save select delay, which ignores the buttons.
    pub fn save_select_delay_running(&self) -> bool {
        self.save_select_delay.is_some()
    }

    /// Counts one tick of the save select delay. Returns true on the tick it ends.
    pub fn count_save_select_delay(&mut self) -> bool {
        let Some(ticks) = self.save_select_delay else {
            return false;
        };
        let remaining = ticks.saturating_sub(1);
        if remaining == 0 {
            self.save_select_delay = None;
            return true;
        }
        self.save_select_delay = Some(remaining);
        false
    }

    pub fn screen(&self) -> MenuScreen {
        self.menu.screen()
    }

    pub fn selected(&self) -> usize {
        self.menu.selected()
    }

    pub fn options(&self) -> OptionsRecord {
        self.menu.options()
    }

    /// Returns to `screen` (for example the Start submenu after leaving save select).
    pub fn enter(&mut self, screen: MenuScreen) {
        let options = self.menu.options();
        self.menu = MenuState::new(screen, options);
    }

    fn compose(&self, text: &GameText) -> Vec<u8> {
        let mut frame =
            vec![0u8; buus_formats::gba::FRAME_WIDTH * buus_formats::gba::FRAME_HEIGHT * 4];
        // Clean deep-navy DBZ menu backdrop with warm gold accent bars (no legal splash text bleed).
        fill_rect(&mut frame, 0, 0, 240, 160, [10, 16, 36, 255]);
        fill_rect(&mut frame, 0, 0, 240, 3, [240, 168, 32, 255]);
        fill_rect(&mut frame, 0, 157, 240, 3, [240, 168, 32, 255]);
        fill_rect(&mut frame, 12, 12, 216, 136, [16, 26, 56, 255]);
        fill_rect(&mut frame, 12, 12, 216, 1, [96, 132, 200, 255]);
        fill_rect(&mut frame, 12, 147, 216, 1, [96, 132, 200, 255]);
        if self.menu.screen() != MenuScreen::Options {
            crate::game_text::draw_ascii(
                &mut frame,
                &text.large,
                "DRAGON BALL Z",
                120,
                22,
                ALIGN_CENTRE,
                [248, 196, 48, 255],
            );
            crate::game_text::draw_ascii(
                &mut frame,
                &text.small,
                "BUU'S FURY - PC REMASTER",
                120,
                40,
                ALIGN_CENTRE,
                [176, 212, 255, 255],
            );
        }
        draw_menu_items(&mut frame, text, &self.menu.text(), &self.menu.value_rows());
        if self.menu.screen() == MenuScreen::Options {
            draw_text(
                &mut frame,
                &text.large,
                text.string(OPTIONS_HEADER_STRING),
                OPTIONS_HEADER_X,
                OPTIONS_HEADER_Y + LARGE_TOP_SHIFT,
                ALIGN_CENTRE,
                RGBA_HEADER,
            );
        }
        frame
    }

    /// Writes `options` to the save when they changed since they were loaded or last saved, and
    /// keeps this flow's record in step. A failed write is reported and the change is kept for the
    /// next save. Used when the Options page is left, by the title flow and by the pause menu.
    pub fn save_options(&mut self, options: OptionsRecord, store: &mut SaveStore) {
        if options == self.saved {
            return;
        }
        if let Err(error) = write_options(&mut store.image, &options) {
            eprintln!("options: not saved: {error}");
            return;
        }
        if let Err(error) = store.write() {
            eprintln!("options: the save file could not be written: {error}");
            return;
        }
        self.saved = options;
        self.menu.set_options(options);
    }
}

/// Applies the option volumes to the sound effects and the soundtrack at once.
pub fn apply_volumes(options: OptionsRecord, levels: &mut SfxLevel, soundtrack: &mut Soundtrack) {
    *levels = SfxLevel::from_option(options.sfx_volume);
    soundtrack.set_master(options.music_volume);
}

/// Draws labels (with their font and alignment) and option value bars, as the Options and title
/// pages show them.
pub fn draw_menu_items(frame: &mut [u8], text: &GameText, items: &[TextItem], rows: &[ValueRow]) {
    for item in items {
        let (font, shift) = if item.large {
            (&text.large, LARGE_TOP_SHIFT)
        } else {
            (&text.small, SMALL_TOP_SHIFT)
        };
        let rgba = if item.selected {
            RGBA_MENU_SELECTED
        } else {
            RGBA_TEXT
        };
        draw_text(
            frame,
            font,
            text.string(item.string_id),
            item.x,
            item.y + shift,
            item.align,
            rgba,
        );
    }
    for row in rows {
        draw_value_bar(frame, *row);
    }
}

/// One option bar: a 5-pixel frame (edges above and below a 3-pixel fill) with the filled part
/// `value / 8` of the width. Measured from the capture: the red starts at x 110 and is 110 wide.
fn draw_value_bar(frame: &mut [u8], row: ValueRow) {
    let filled = row.frame_width * i32::from(row.value) / 8;
    let (x, y, width) = (row.frame_x, row.frame_y, row.frame_width);
    fill_rect(frame, x, y + 1, width, 3, RGBA_BAR_BACK);
    fill_rect(frame, x, y + 4, width, 1, RGBA_BAR_BACK_EDGE);
    fill_rect(frame, x, y, filled, 1, RGBA_BAR_EDGE_TOP);
    fill_rect(frame, x, y + 1, filled, 3, RGBA_BAR);
    fill_rect(frame, x, y + 4, filled, 1, RGBA_BAR_EDGE_BOTTOM);
}

pub fn tick_menus(
    input: Res<PlayerInput>,
    mut flow: ResMut<MenuFlow>,
    mut screen: ResMut<Screen>,
    mut store: ResMut<SaveStore>,
    mut levels: ResMut<SfxLevel>,
    mut soundtrack: ResMut<Soundtrack>,
    mut sfx: MessageWriter<PlaySfx>,
) {
    flow.anim_tick = flow.anim_tick.wrapping_add(1);
    if flow.save_select_delay_running() {
        if flow.count_save_select_delay() {
            *screen = Screen::SaveSelect;
        }
        return;
    }
    let before = flow.options();
    let step = flow.menu.step(&input);
    if let Some(sound) = step.sound {
        sfx.write(PlaySfx(sound.bank_index() as usize));
    }
    let options = flow.options();
    if options != before {
        apply_volumes(options, &mut levels, &mut soundtrack);
    }
    match step.outcome {
        MenuOutcome::Stay => {}
        MenuOutcome::Enter(target) => {
            if flow.screen() == MenuScreen::Options && target != MenuScreen::Options {
                flow.save_options(options, &mut store);
            }
            flow.enter(target);
        }
        // Multiplayer: start or join a live LAN/Tailnet Co-Op session (`net_coop`) and enter Save Select!
        // If a LAN host is already broadcasting on UDP 19478 (or `LOGMMO_COOP_HOST` is set), join it;
        // otherwise host a new Co-Op world on port 7777 so friends on LAN/Android can join with 1 tap.
        MenuOutcome::Multiplayer => {
            if !crate::net_coop::is_discord_linked() {
                crate::net_coop::request_coop_discord_auth();
                return;
            }
            if let Some(addr) = std::env::var("LOGMMO_COOP_HOST")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(crate::net_coop::discovered_lan_host)
            {
                crate::net_coop::enqueue_coop_command(crate::net_coop::CoopUiCommand::Join {
                    addr,
                    name: "Z-Fighter".to_string(),
                });
            } else {
                crate::net_coop::enqueue_coop_command(crate::net_coop::CoopUiCommand::Host {
                    name: "Host".to_string(),
                });
            }
            flow.start_save_select_delay();
        }
        MenuOutcome::SaveGameSelect => flow.start_save_select_delay(),
        // Only the pause Options page makes these (`pause_screen`).
        MenuOutcome::Credits | MenuOutcome::Sleep | MenuOutcome::Leave => {}
    }
}

/// Pre-baked 426x240 RGBA Title Screen backdrop with smooth vertical twilight vignette applied ONCE.
fn custom_title_backdrop() -> Option<&'static [u8]> {
    static BACKDROP: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    BACKDROP
        .get_or_init(|| {
            let candidates = [
                std::path::PathBuf::from("assets/ui/title_bg_426x240.rgba"),
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assets/ui/title_bg_426x240.rgba"),
            ];
            for path in candidates {
                if let Ok(mut bytes) = std::fs::read(&path)
                    && bytes.len() == 426 * 240 * 4
                {
                    // Pre-bake smooth gradient vignette once at startup (zero per-frame cost!).
                    for y in 0..240usize {
                        let top_fade = if y < 60 { (60 - y) as f32 / 60.0 } else { 0.0 };
                        let bot_fade = if y > 120 {
                            ((y - 120) as f32 / 120.0).min(1.0)
                        } else {
                            0.0
                        };
                        let dim = 1.0 - (top_fade * 0.42).max(bot_fade * 0.52);
                        let row_start = y * 426 * 4;
                        for px in bytes[row_start..row_start + 426 * 4]
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                        {
                            px[0] = (f32::from(px[0]) * dim) as u8;
                            px[1] = (f32::from(px[1]) * dim) as u8;
                            px[2] = (f32::from(px[2]) * (dim + 0.06).min(1.0)) as u8;
                            px[3] = 255;
                        }
                    }
                    return Some(bytes);
                }
            }
            None
        })
        .as_deref()
}

/// Fallback label when a string table entry is empty (e.g. headless/unit tests).
fn menu_item_label(text: &GameText, string_id: u16) -> String {
    let raw = units_to_clean_string(text.string(string_id));
    if !raw.is_empty() {
        return raw.to_uppercase();
    }
    match string_id {
        1 => "START".to_string(),
        2 => "OPTIONS".to_string(),
        3 => "SINGLE PLAYER".to_string(),
        4 => "MULTIPLAYER".to_string(),
        16 => "SFX VOLUME".to_string(),
        17 => "MUSIC VOLUME".to_string(),
        18 => "TEXT SPEED".to_string(),
        20 => "CREDITS".to_string(),
        _ => "SELECT".to_string(),
    }
}

/// Composes the 16:9 / 20:9 widescreen remastered Main Menu, Start Submenu, and Options Screen
/// using the shared Capsule Corp / Saiyan Gold obsidian-navy glass visual language.
pub fn compose_widescreen_menu(flow: &MenuFlow, text: &GameText, vw: usize, vh: usize) -> Vec<u8> {
    let mut frame = init_widescreen_backdrop(vw, vh, custom_title_backdrop());
    let w = i32::try_from(vw).unwrap_or(426);

    // Top metallic Saiyan-gold + Capsule-cyan accent rail
    fill_rect_in(&mut frame, vw, vh, 0, 0, w, 2, GOLD_PRIMARY);
    fill_rect_in(&mut frame, vw, vh, 0, 2, w, 1, GOLD_DEEP);
    let accent_span = (w / 4).max(48);
    fill_rect_in(
        &mut frame,
        vw,
        vh,
        (w - accent_span) / 2,
        0,
        accent_span,
        2,
        GOLD_BRIGHT,
    );

    if flow.menu.screen() == MenuScreen::Options {
        compose_widescreen_options(&mut frame, flow, text, vw, vh);
    } else {
        compose_widescreen_main(&mut frame, flow, text, vw, vh);
    }
    frame
}

fn compose_widescreen_main(
    frame: &mut [u8],
    flow: &MenuFlow,
    text: &GameText,
    vw: usize,
    vh: usize,
) {
    let w = i32::try_from(vw).unwrap_or(426);
    let h = i32::try_from(vh).unwrap_or(240);
    let margin = safe_margin_x(w);
    let usable_w = (w - margin * 2).max(200);
    let tick = flow.anim_tick as i32;

    // 0. 60 FPS Anime Ki-Aura Backdrop FX: rising golden/cyan Ki embers, soft ground horizon glow,
    //    and pulsing radial energy bloom behind the title emblem.
    let pulse = ((tick / 4) % 16) as i32;
    let breath = if pulse < 8 { pulse } else { 15 - pulse }; // 0..7 smooth triangle wave
    // Warm golden horizon aura along the lower screen edge
    crate::ui_theme::blend_rect_in(frame, vw, vh, 0, h - 54, w, 34, [255, 168, 32, (10 + breath) as u8]);
    crate::ui_theme::blend_rect_in(frame, vw, vh, 0, h - 28, w, 12, [255, 208, 72, (16 + breath * 2) as u8]);
    // 22 rising Ki embers (deterministic seeds, staggered speed & horizontal sway)
    for i in 0..22i32 {
        let speed = 1 + (i % 3);
        let base_x = ((i * 53 + 17) % w.max(1)).max(0);
        let sway = (((tick / 6 + i * 3) % 8) - 4).abs() - 2;
        let sx = (base_x + sway).clamp(2, w - 4);
        let sy = h - 18 - ((tick * speed / 2 + i * 29) % (h - 16).max(1));
        let is_cyan = i % 4 == 0;
        let halo = if is_cyan {
            [80, 224, 255, 52]
        } else {
            [255, 196, 48, 58]
        };
        let core = if is_cyan {
            [210, 248, 255, 220]
        } else {
            [255, 244, 176, 230]
        };
        crate::ui_theme::blend_rect_in(frame, vw, vh, sx - 2, sy - 2, 5, 5, halo);
        crate::ui_theme::blend_rect_in(frame, vw, vh, sx, sy, 2, 2, core);
        // Subtle rising tail streak
        crate::ui_theme::blend_rect_in(frame, vw, vh, sx, sy + 2, 1, 4 + (i % 3), halo);
    }

    // 1. Top Hero Title Emblem Glass Card with Super Saiyan Aura Bloom & Specular Sweep
    let ew = usable_w.min(284);
    let eh = 52;
    let ex = (w - ew) / 2;
    let ey = 12;
    // Soft multi-layer golden Saiyan aura bloom radiating behind the title card
    crate::ui_theme::blend_rect_in(
        frame,
        vw,
        vh,
        ex - 8 - breath / 2,
        ey - 4,
        ew + 16 + breath,
        eh + 8,
        [255, 184, 36, (22 + breath * 2) as u8],
    );
    crate::ui_theme::blend_rect_in(
        frame,
        vw,
        vh,
        ex - 3,
        ey - 2,
        ew + 6,
        eh + 4,
        [255, 224, 96, (34 + breath * 3) as u8],
    );
    draw_glass_card(frame, vw, vh, ex, ey, ew, eh, GOLD_PRIMARY, GOLD_BRIGHT);
    // Sweeping metallic gold specular light sheen gliding across the title card every ~2.5s
    let sweep_x = ex - 24 + ((tick * 3) % (ew + 96));
    if sweep_x > ex && sweep_x < ex + ew - 8 {
        crate::ui_theme::blend_rect_in(frame, vw, vh, sweep_x, ey + 2, 14, eh - 4, [255, 244, 188, 28]);
        crate::ui_theme::blend_rect_in(frame, vw, vh, sweep_x + 4, ey + 2, 5, eh - 4, [255, 252, 224, 48]);
    }
    // Subtle SSJ2 cyan electric spark flickers near top emblem corners
    if (tick / 5) % 7 == 0 {
        crate::ui_theme::blend_rect_in(frame, vw, vh, ex - 6, ey + 6, 8, 1, [160, 244, 255, 210]);
        crate::ui_theme::blend_rect_in(frame, vw, vh, ex - 4, ey + 7, 1, 7, [224, 252, 255, 220]);
    }
    if (tick / 5) % 9 == 3 {
        crate::ui_theme::blend_rect_in(frame, vw, vh, ex + ew - 2, ey + eh - 12, 9, 1, [160, 244, 255, 210]);
        crate::ui_theme::blend_rect_in(frame, vw, vh, ex + ew + 3, ey + eh - 18, 1, 8, [224, 252, 255, 220]);
    }
    // Subtle cyan specular accent strip beneath top edge
    fill_rect_in(frame, vw, vh, ex + 14, ey + 3, ew - 28, 1, CYAN_BRIGHT);
    draw_at_top_shadow(
        frame,
        vw,
        vh,
        &text.large,
        "DRAGON BALL Z",
        w / 2,
        ey + 11,
        ALIGN_CENTRE,
        GOLD_BRIGHT,
        [36, 14, 4, 255],
    );
    fill_rect_in(frame, vw, vh, ex + 24, ey + 30, ew - 48, 1, DIVIDER_LINE);
    fill_rect_in(frame, vw, vh, w / 2 - 26, ey + 30, 52, 1, GOLD_PRIMARY);
    draw_at_top_shadow(
        frame,
        vw,
        vh,
        &text.small,
        "BUU'S FURY  |  HD REMASTER",
        w / 2,
        ey + 36,
        ALIGN_CENTRE,
        CYAN_SOFT,
        [4, 8, 18, 255],
    );

    // 2. Primary Menu Glass Card
    let items = flow.menu.text();
    let row_h = 26;
    let row_pitch = 33;
    let header_h = 24;
    let cw = usable_w.min(246);
    let ch = (header_h + i32::try_from(items.len()).unwrap_or(2) * row_pitch + 14).min(h - 102);
    let cx = (w - cw) / 2;
    let cy = ey + eh + ((h - 20 - (ey + eh) - ch) / 2).max(12);

    draw_glass_card(frame, vw, vh, cx, cy, cw, ch, BORDER_SLATE, CYAN_BRIGHT);

    let (section_title, section_tag) = match flow.menu.screen() {
        MenuScreen::StartMenu => ("SELECT MODE", "CAPSULE CORP"),
        _ => ("MAIN MENU", "CAPSULE CORP"),
    };
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        section_title,
        cx + 12,
        cy + 4,
        16,
        ALIGN_LEFT,
        CYAN_BRIGHT,
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        section_tag,
        cx + cw - 12,
        cy + 4,
        16,
        ALIGN_RIGHT,
        TEXT_MUTED,
    );
    fill_rect_in(frame, vw, vh, cx + 10, cy + 22, cw - 20, 1, DIVIDER_LINE);
    fill_rect_in(frame, vw, vh, cx + 10, cy + 22, 34, 1, CYAN_BRIGHT);

    // Menu option pills
    let pill_x = cx + 12;
    let pill_w = cw - 24;
    let list_y0 = cy + 30;
    for (idx, item) in items.iter().enumerate() {
        let py = list_y0 + i32::try_from(idx).unwrap_or(0) * row_pitch;
        let label = menu_item_label(text, item.string_id);
        if item.selected {
            // Breathing golden Ki aura glow around the selected button + glowing 4-Star Dragon Ball
            crate::ui_theme::blend_rect_in(
                frame,
                vw,
                vh,
                pill_x - 2,
                py - 2,
                pill_w + 4,
                row_h + 4,
                [255, 196, 48, (28 + breath * 3) as u8],
            );
            draw_selected_pill(frame, vw, vh, pill_x, py, pill_w, row_h, true);
            // Glowing 4-Star Dragon Ball orb indicator on the left of the active pill
            let db_x = pill_x + 7;
            let db_y = py + (row_h - 8) / 2;
            crate::ui_theme::blend_rect_in(frame, vw, vh, db_x - 2, db_y - 2, 12, 12, [255, 180, 32, (64 + breath * 6) as u8]);
            fill_rect_in(frame, vw, vh, db_x + 1, db_y, 6, 8, [248, 136, 16, 255]);
            fill_rect_in(frame, vw, vh, db_x, db_y + 1, 8, 6, [252, 168, 24, 255]);
            fill_rect_in(frame, vw, vh, db_x + 1, db_y + 1, 4, 3, [255, 224, 96, 255]);
            fill_rect_in(frame, vw, vh, db_x + 2, db_y + 3, 1, 1, [220, 28, 24, 255]);
            fill_rect_in(frame, vw, vh, db_x + 5, db_y + 3, 1, 1, [220, 28, 24, 255]);
            fill_rect_in(frame, vw, vh, db_x + 3, db_y + 5, 1, 1, [220, 28, 24, 255]);
            fill_rect_in(frame, vw, vh, db_x + 5, db_y + 5, 1, 1, [220, 28, 24, 255]);
            draw_in_box_shadow(
                frame,
                vw,
                vh,
                &text.small,
                &label,
                pill_x + 20,
                py,
                row_h,
                ALIGN_LEFT,
                GOLD_CREAM,
            );
            draw_in_box(
                frame,
                vw,
                vh,
                &text.small,
                "ENTER",
                pill_x + pill_w - 10,
                py,
                row_h,
                ALIGN_RIGHT,
                GOLD_BRIGHT,
            );
        } else {
            draw_idle_row(frame, vw, vh, pill_x, py, pill_w, row_h);
            draw_in_box(
                frame,
                vw,
                vh,
                &text.small,
                &label,
                pill_x + 20,
                py,
                row_h,
                ALIGN_LEFT,
                TEXT_BODY,
            );
        }
    }

    // 3. Bottom Control Hint & Version Footer Bar
    let hint = if flow.menu.screen() == MenuScreen::StartMenu {
        "[UP/DN] NAV  [A/ENT] PLAY  [B/ESC] BACK"
    } else {
        "[UP/DN] NAV  [A/ENT] SELECT  [F10] ASPECT"
    };
    draw_footer_bar(frame, vw, vh, &text.small, hint, VERSION_BADGE);
}

fn compose_widescreen_options(
    frame: &mut [u8],
    flow: &MenuFlow,
    text: &GameText,
    vw: usize,
    vh: usize,
) {
    let w = i32::try_from(vw).unwrap_or(426);
    let h = i32::try_from(vh).unwrap_or(240);
    let margin = safe_margin_x(w);
    let total_w = (w - margin * 2).min(396).max(320);
    let x0 = (w - total_w) / 2;

    // 1. Top Glass Header Card
    let hdr_y = 10;
    let hdr_h = 28;
    draw_glass_card(frame, vw, vh, x0, hdr_y, total_w, hdr_h, GOLD_PRIMARY, CYAN_BRIGHT);
    fill_rect_in(frame, vw, vh, x0 + 6, hdr_y + 6, 3, hdr_h - 12, GOLD_BRIGHT);
    draw_in_box_shadow(
        frame,
        vw,
        vh,
        &text.large,
        "OPTIONS",
        x0 + 16,
        hdr_y,
        hdr_h,
        ALIGN_LEFT,
        GOLD_BRIGHT,
    );
    draw_toggle_pill(
        frame,
        vw,
        vh,
        &text.small,
        x0 + total_w - 78,
        hdr_y + 6,
        70,
        16,
        true,
        "AUTO-SAVE",
        "AUTO-SAVE",
    );

    // 2. Structured 2-Column Settings Layout
    let body_y = hdr_y + hdr_h + 8;
    let body_h = (h - 24 - body_y).max(140);
    let col_gap = 8;
    let left_w = (total_w * 63) / 100;
    let right_x = x0 + left_w + col_gap;
    let right_w = total_w - left_w - col_gap;

    // Left Card: Interactive Audio & Gameplay Controls
    draw_glass_card(frame, vw, vh, x0, body_y, left_w, body_h, BORDER_SLATE, GOLD_BRIGHT);
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        "AUDIO & GAMEPLAY",
        x0 + 10,
        body_y + 4,
        16,
        ALIGN_LEFT,
        CYAN_BRIGHT,
    );
    fill_rect_in(frame, vw, vh, x0 + 10, body_y + 21, left_w - 20, 1, DIVIDER_LINE);
    fill_rect_in(frame, vw, vh, x0 + 10, body_y + 21, 40, 1, GOLD_PRIMARY);

    let items = flow.menu.text();
    let opts = flow.options();
    let row_x = x0 + 8;
    let row_w = left_w - 16;
    let row_h = 26;
    let row_pitch = 32;
    let row_y0 = body_y + 28;
    let pip_w = (row_w - 118).clamp(52, 92);
    let pip_x = row_x + row_w - pip_w - 42;
    let badge_x = row_x + row_w - 36;

    for (idx, item) in items.iter().enumerate() {
        let ry = row_y0 + i32::try_from(idx).unwrap_or(0) * row_pitch;
        if ry + row_h > body_y + body_h - 4 {
            break;
        }
        let selected = item.selected;
        if selected {
            draw_selected_pill(frame, vw, vh, row_x, ry, row_w, row_h, true);
        } else {
            draw_idle_row(frame, vw, vh, row_x, ry, row_w, row_h);
        }
        let label = match idx {
            0 => "SFX VOL",
            1 => "MUSIC",
            2 => "TEXT SPD",
            3 => "CREDITS",
            _ => "OPTION",
        };
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            label,
            row_x + 17,
            ry,
            row_h,
            ALIGN_LEFT,
            if selected { GOLD_CREAM } else { TEXT_PRIMARY },
        );

        let pip_y = ry + (row_h - 8) / 2;
        match idx {
            0 => {
                let v = opts.sfx_volume.min(8);
                draw_segmented_pips(
                    frame,
                    vw,
                    vh,
                    pip_x,
                    pip_y,
                    pip_w,
                    8,
                    8,
                    v,
                    EMERALD_DEEP,
                    EMERALD_BRIGHT,
                    selected,
                );
                let val_str = format!("{v}/8");
                draw_toggle_pill(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    badge_x,
                    ry + 5,
                    30,
                    16,
                    v > 0,
                    &val_str,
                    "OFF",
                );
            }
            1 => {
                let v = opts.music_volume.min(8);
                draw_segmented_pips(
                    frame,
                    vw,
                    vh,
                    pip_x,
                    pip_y,
                    pip_w,
                    8,
                    8,
                    v,
                    CYAN_BRIGHT,
                    CYAN_SOFT,
                    selected,
                );
                let val_str = format!("{v}/8");
                draw_toggle_pill(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    badge_x,
                    ry + 5,
                    30,
                    16,
                    v > 0,
                    &val_str,
                    "OFF",
                );
            }
            2 => {
                let v = opts.option0.min(8);
                draw_segmented_pips(
                    frame,
                    vw,
                    vh,
                    pip_x,
                    pip_y,
                    pip_w,
                    8,
                    8,
                    v,
                    GOLD_PRIMARY,
                    GOLD_BRIGHT,
                    selected,
                );
                let spd = match v {
                    0..=2 => "SLOW",
                    3..=5 => "MED",
                    6..=7 => "FAST",
                    _ => "MAX",
                };
                draw_toggle_pill(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    badge_x,
                    ry + 5,
                    30,
                    16,
                    true,
                    spd,
                    spd,
                );
            }
            _ => {
                draw_in_box(
                    frame,
                    vw,
                    vh,
                    &text.small,
                    "VIEW >",
                    row_x + row_w - 10,
                    ry,
                    row_h,
                    ALIGN_RIGHT,
                    if selected { GOLD_BRIGHT } else { TEXT_MUTED },
                );
            }
        }
    }

    // Right Card: Display & System Status Summary (with Capsule Corp ON/OFF toggle pills)
    draw_glass_card(
        frame,
        vw,
        vh,
        right_x,
        body_y,
        right_w,
        body_h,
        BORDER_SLATE,
        CYAN_BRIGHT,
    );
    draw_in_box(
        frame,
        vw,
        vh,
        &text.small,
        "DISPLAY & SYS",
        right_x + 10,
        body_y + 4,
        16,
        ALIGN_LEFT,
        GOLD_BRIGHT,
    );
    fill_rect_in(
        frame,
        vw,
        vh,
        right_x + 10,
        body_y + 21,
        right_w - 20,
        1,
        DIVIDER_LINE,
    );
    fill_rect_in(frame, vw, vh, right_x + 10, body_y + 21, 32, 1, CYAN_BRIGHT);

    let aspect_label = if w * 10 > h * 19 { "20:9" } else { "16:9" };
    let audio_active = opts.sfx_volume > 0 || opts.music_volume > 0;
    let sys_rows: [(&str, bool, &str, &str); 4] = [
        ("ASPECT", true, aspect_label, "3:2"),
        ("HUD HD", true, "ON", "OFF"),
        ("CRT", false, "ON", "OFF"),
        ("AUDIO", audio_active, "ON", "MUTE"),
    ];
    let s_x = right_x + 8;
    let s_w = right_w - 16;
    let pill_w_sys = 40;
    for (idx, &(label, is_on, on_lbl, off_lbl)) in sys_rows.iter().enumerate() {
        let ry = row_y0 + i32::try_from(idx).unwrap_or(0) * row_pitch;
        if ry + row_h > body_y + body_h - 4 {
            break;
        }
        draw_idle_row(frame, vw, vh, s_x, ry, s_w, row_h);
        draw_in_box(
            frame,
            vw,
            vh,
            &text.small,
            label,
            s_x + 8,
            ry,
            row_h,
            ALIGN_LEFT,
            TEXT_BODY,
        );
        draw_toggle_pill(
            frame,
            vw,
            vh,
            &text.small,
            s_x + s_w - pill_w_sys - 6,
            ry + 5,
            pill_w_sys,
            16,
            is_on,
            on_lbl,
            off_lbl,
        );
    }

    // 3. Bottom Control Hint & Version Footer Bar
    draw_footer_bar(
        frame,
        vw,
        vh,
        &text.small,
        "[UP/DN] ROW  [L/R] ADJUST  [B/ESC] BACK",
        VERSION_BADGE,
    );
}

pub fn render_menus(
    flow: Res<MenuFlow>,
    display: Option<Res<crate::display::DisplayViewport>>,
    text: Res<GameText>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let viewport = display.map_or(buus_formats::field_camera::GBA_VIEWPORT, |d| d.viewport);
    if viewport == buus_formats::field_camera::GBA_VIEWPORT {
        if let Some(mut target) = images.get_mut(&image.0) {
            crate::display::write_game_image(
                &mut target,
                buus_formats::gba::FRAME_WIDTH as u32,
                buus_formats::gba::FRAME_HEIGHT as u32,
                flow.compose(&text),
            );
        }
        return;
    }
    let vw = usize::try_from(viewport.width).unwrap_or(426);
    let vh = usize::try_from(viewport.height).unwrap_or(240);
    let frame = compose_widescreen_menu(&flow, &text, vw, vh);
    if let Some(mut target) = images.get_mut(&image.0) {
        crate::display::write_game_image(&mut target, viewport.width, viewport.height, frame);
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuFlow, RGBA_BAR, RGBA_BAR_BACK, RGBA_MENU_SELECTED, RGBA_TEXT};
    use crate::game_text::GameText;
    use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
    use buus_formats::menus::MenuScreen;
    use buus_formats::save::OptionsRecord;
    use std::path::Path;

    #[test]
    fn save_select_delay_ends_on_the_tick_before_the_save_select_is_drawn() {
        let mut flow = MenuFlow::new(Vec::new(), OptionsRecord::default());
        flow.start_save_select_delay();

        let ticks_before_the_switch = (1..super::SAVE_SELECT_DELAY_TICKS)
            .filter(|_| flow.count_save_select_delay())
            .count();

        assert_eq!(ticks_before_the_switch, 0);
        assert!(flow.save_select_delay_running());
        assert!(flow.count_save_select_delay());
        assert!(!flow.save_select_delay_running());
        assert!(!flow.count_save_select_delay());
    }

    #[test]
    fn save_select_delay_is_43_ticks_after_the_press_tick() {
        let mut flow = MenuFlow::new(Vec::new(), OptionsRecord::default());
        flow.start_save_select_delay();
        let mut ticks = 0;
        while flow.save_select_delay_running() {
            ticks += 1;
            flow.count_save_select_delay();
        }

        assert_eq!(ticks, usize::from(super::SAVE_SELECT_DELAY_TICKS));
        assert_eq!(super::SAVE_SELECT_DELAY_TICKS, 43);
    }

    #[test]
    fn widescreen_title_menu_renders_under_2ms() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("assets/fonts and assets/text are extracted");
        let flow = MenuFlow::new(Vec::new(), OptionsRecord::default());
        // Warm up pre-baked backdrop
        let _ = super::compose_widescreen_menu(&flow, &text, 426, 240);
        let start = std::time::Instant::now();
        let frames = 60u32;
        for _ in 0..frames {
            let _ = super::compose_widescreen_menu(&flow, &text, 426, 240);
        }
        let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
        assert!(
            avg_ms < 2.0,
            "widescreen title menu render ({avg_ms:.2} ms/frame) exceeded 2.0 ms snappy budget"
        );
    }

    #[test]
    fn title_screen_draws_start_and_options_from_the_extracted_assets() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("assets/fonts and assets/text are extracted");
        let flow = MenuFlow::new(
            vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
            OptionsRecord::default(),
        );
        let frame = flow.compose(&text);
        let pixels = frame.as_chunks::<4>().0;
        let selected = pixels
            .iter()
            .filter(|pixel| **pixel == RGBA_MENU_SELECTED)
            .count();
        let plain = pixels.iter().filter(|pixel| **pixel == RGBA_TEXT).count();
        assert!(
            selected > 20,
            "the selected item (Start) is drawn: {selected} pixels"
        );
        assert!(
            plain > 20,
            "the other item (Options) is drawn: {plain} pixels"
        );
        if let Some(path) = std::env::var_os("MENU_FRAME_PPM") {
            let mut ppm = format!("P6 {FRAME_WIDTH} {FRAME_HEIGHT} 255\n").into_bytes();
            ppm.extend(
                pixels
                    .iter()
                    .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]),
            );
            std::fs::write(path, ppm).expect("write the debug frame");
        }
    }

    #[test]
    fn options_page_draws_three_bars_at_the_measured_widths() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("assets/fonts and assets/text are extracted");
        let mut flow = MenuFlow::new(
            vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
            OptionsRecord::default(),
        );
        flow.enter(MenuScreen::Options);
        let frame = flow.compose(&text);
        let pixels = frame.as_chunks::<4>().0;
        if let Some(path) = std::env::var_os("OPTIONS_FRAME_PPM") {
            let mut ppm = format!("P6 {FRAME_WIDTH} {FRAME_HEIGHT} 255\n").into_bytes();
            ppm.extend(
                pixels
                    .iter()
                    .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]),
            );
            std::fs::write(path, ppm).expect("write the debug frame");
        }
        let red = pixels.iter().filter(|pixel| **pixel == RGBA_BAR).count();
        // Defaults 6, 4 and 4 of 8 over 110 pixels: 82, 55 and 55 columns, three fill rows each.
        assert_eq!(red, (82 + 55 + 55) * 3);
        let at = |x: usize, y: usize| pixels[y * FRAME_WIDTH + x];
        assert_eq!(at(110, 34), RGBA_BAR);
        assert_eq!(at(191, 35), RGBA_BAR);
        assert_eq!(at(192, 35), RGBA_BAR_BACK);
    }
}
