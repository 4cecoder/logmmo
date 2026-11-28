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

use crate::game_text::{ALIGN_CENTRE, GameText, draw_text, fill_rect};
use crate::gameplay::GameImage;
use crate::player_input::PlayerInput;
use crate::save_screen::SaveStore;
use crate::screen::Screen;
use crate::sfx::{PlaySfx, SfxLevel};
use crate::soundtrack::Soundtrack;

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
        // Multiplayer needs the link cable and is not part of the port.
        MenuOutcome::Multiplayer => {}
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

/// Draws a smooth vertical linear gradient rectangle into `frame`.
#[allow(clippy::too_many_arguments)]
fn fill_vgrad_in(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    top: [u8; 3],
    bot: [u8; 3],
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let denom = (h - 1).max(1);
    for row in 0..h {
        let r = top[0] as i32 + (bot[0] as i32 - top[0] as i32) * row / denom;
        let g = top[1] as i32 + (bot[1] as i32 - top[1] as i32) * row / denom;
        let b = top[2] as i32 + (bot[2] as i32 - top[2] as i32) * row / denom;
        crate::game_text::fill_rect_in(
            frame,
            vw,
            vh,
            x,
            y + row,
            w,
            1,
            [r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8, 255],
        );
    }
}

/// Composes the 16:9 widescreen remastered Title / Main / Options screen.
pub fn compose_widescreen_menu(flow: &MenuFlow, text: &GameText, vw: usize, vh: usize) -> Vec<u8> {
    let mut frame = if vw == 426
        && vh == 240
        && let Some(bg) = custom_title_backdrop()
    {
        bg.to_vec()
    } else {
        vec![12u8; vw * vh * 4]
    };
    let w = i32::try_from(vw).unwrap_or(426);
    let h = i32::try_from(vh).unwrap_or(240);

    // Top & bottom metallic DBZ gold gradient trim
    crate::game_text::fill_rect_in(&mut frame, vw, vh, 0, 0, w, 2, [252, 192, 48, 255]);
    crate::game_text::fill_rect_in(&mut frame, vw, vh, 0, 2, w, 1, [168, 88, 16, 255]);
    crate::game_text::fill_rect_in(&mut frame, vw, vh, 0, h - 3, w, 1, [168, 88, 16, 255]);
    crate::game_text::fill_rect_in(&mut frame, vw, vh, 0, h - 2, w, 2, [252, 192, 48, 255]);

    if flow.menu.screen() != MenuScreen::Options {
        // Rich twilight-to-indigo gradient Title Crest with warm gold energy bars
        let (tx, ty, tw, th) = ((w - 252) / 2, 10, 252, 42);
        crate::game_text::fill_rect_in(&mut frame, vw, vh, tx - 1, ty - 1, tw + 2, th + 2, [244, 176, 40, 255]);
        fill_vgrad_in(&mut frame, vw, vh, tx, ty, tw, th, [26, 36, 82], [10, 14, 34]);
        crate::game_text::fill_rect_in(&mut frame, vw, vh, tx + 2, ty + 1, tw - 4, 1, [112, 152, 232, 255]);
        // Drop shadow + crisp gold title
        crate::game_text::draw_ascii_in(&mut frame, vw, vh, &text.large, "DRAGON BALL Z", w / 2 + 1, 2, ALIGN_CENTRE, [64, 24, 8, 255]);
        crate::game_text::draw_ascii_in(&mut frame, vw, vh, &text.large, "DRAGON BALL Z", w / 2, 1, ALIGN_CENTRE, [255, 212, 56, 255]);
        crate::game_text::draw_ascii_in(
            &mut frame,
            vw,
            vh,
            &text.small,
            "BUU'S FURY  -  HD WIDESCREEN REMASTER",
            w / 2,
            21,
            ALIGN_CENTRE,
            [184, 224, 255, 255],
        );
    }

    // Sleek gradient lower menu card with glowing energy border
    let (bx, by, bw, bh) = ((w - 216) / 2, h - 104, 216, 88);
    crate::game_text::fill_rect_in(&mut frame, vw, vh, bx - 1, by - 1, bw + 2, bh + 2, [240, 176, 40, 255]);
    fill_vgrad_in(&mut frame, vw, vh, bx, by, bw, bh, [22, 34, 76], [10, 15, 36]);
    crate::game_text::fill_rect_in(&mut frame, vw, vh, bx + 2, by + 1, bw - 4, 1, [96, 136, 216, 255]);

    // Highlighted gradient selection pill behind the active menu item!
    let ox = (w - 240) / 2;
    let oy = if flow.menu.screen() == MenuScreen::Options {
        (h - 160) / 2
    } else {
        h - 178
    };
    let items = flow.menu.text();
    for item in &items {
        if item.selected {
            let py = oy + item.y - 7;
            let pill_x = bx + 16;
            let pill_w = bw - 32;
            crate::game_text::fill_rect_in(&mut frame, vw, vh, pill_x - 1, py - 1, pill_w + 2, 15, [252, 200, 56, 255]);
            fill_vgrad_in(&mut frame, vw, vh, pill_x, py, pill_w, 13, [216, 112, 20], [148, 56, 12]);
            // Crisp golden pointer arrow
            for row in 0..7i32 {
                let span = 4 - (row - 3).abs();
                for col in 0..span {
                    crate::game_text::put_pixel_in(&mut frame, vw, vh, pill_x + 6 + col, py + 3 + row, [255, 244, 160, 255]);
                }
            }
        }
    }

    // Render menu items/bars onto a transparent 240x160 overlay and blit cleanly
    let mut overlay = vec![0u8; buus_formats::gba::FRAME_WIDTH * buus_formats::gba::FRAME_HEIGHT * 4];
    draw_menu_items(&mut overlay, text, &items, &flow.menu.value_rows());
    if flow.menu.screen() == MenuScreen::Options {
        draw_text(
            &mut overlay,
            &text.large,
            text.string(OPTIONS_HEADER_STRING),
            OPTIONS_HEADER_X,
            OPTIONS_HEADER_Y + LARGE_TOP_SHIFT,
            ALIGN_CENTRE,
            RGBA_HEADER,
        );
    }
    for row in 0..160usize {
        let dy = oy + i32::try_from(row).unwrap_or(0);
        if dy < 0 || dy >= h {
            continue;
        }
        let src_row = row * 240 * 4;
        for col in 0..240usize {
            let si = src_row + col * 4;
            if overlay[si + 3] == 0 {
                continue;
            }
            let dx = ox + i32::try_from(col).unwrap_or(0);
            if dx < 0 || dx >= w {
                continue;
            }
            let di = (dy as usize * vw + dx as usize) * 4;
            frame[di..di + 4].copy_from_slice(&[overlay[si], overlay[si + 1], overlay[si + 2], 255]);
        }
    }
    frame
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
