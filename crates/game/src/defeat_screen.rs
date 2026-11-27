//! The defeat box and the fade of the HP-zero sequence (`buus_formats::player_states::DefeatSequence`).
//!
//! From the original (emulator frames of the 2026-10 run, the box at frame 3000): the box is 160 x 64
//! at (40, 48), a border of orange, white and green bands over black with dark green scanlines, and
//! the text "You have died!" centred in white, in the large font. The fade is a straight line to
//! black, then the box appears. Not yet from the original: the border's exact tiles (the colours are
//! read off the frame) and the text's exact line position (within about 2 px).
//!
//! The box closes on A, and the game returns to the title (`MenuScreen::Title`). The record switch
//! and the restore on continue are not part of this screen.

use buus_formats::menus::MenuScreen;
use buus_formats::player_states::{DEFEAT_BOX_TEXT, DefeatPhase, DefeatSequence};

use crate::game_text::{ALIGN_CENTRE, GameText, draw_ascii, put_pixel};
use crate::menu_screen::{MenuFlow, RGBA_TEXT};
use crate::screen::Screen;

const BOX_X: i32 = 40;
const BOX_Y: i32 = 48;
const BOX_WIDTH: i32 = 160;
const BOX_HEIGHT: i32 = 64;
const BOX_CENTRE_X: i32 = BOX_X + BOX_WIDTH / 2;
/// `draw_ascii` places glyphs 10 px below its y; the line sits at the box's middle.
const TEXT_Y: i32 = BOX_Y + BOX_HEIGHT / 2 - 14;
/// Border bands from the outside in, for the left and right edges (distance from the edge).
const SIDE_BANDS: [[u8; 3]; 7] = [
    [208, 96, 0],
    [248, 168, 0],
    [208, 96, 0],
    [248, 248, 248],
    [248, 248, 144],
    [0, 72, 0],
    [0, 112, 0],
];
/// Border bands for the top and bottom edges (distance from the edge).
const TOP_BANDS: [[u8; 3]; 6] = [
    [168, 72, 0],
    [248, 248, 72],
    [248, 248, 248],
    [248, 208, 0],
    [0, 72, 0],
    [0, 112, 0],
];
const SCANLINE: [u8; 3] = [0, 72, 0];

/// Scales every pixel's colour by `brightness / 256` (256 leaves the frame as drawn).
pub fn dim(frame: &mut [u8], brightness: u16) {
    if brightness >= 256 {
        return;
    }
    let level = u32::from(brightness);
    for pixel in frame.as_chunks_mut::<4>().0.iter_mut() {
        for channel in &mut pixel[..3] {
            *channel = u8::try_from(u32::from(*channel) * level / 256).unwrap_or(0);
        }
    }
}

/// The colour of the box at (x, y), or `None` outside the box.
fn box_pixel(x: i32, y: i32) -> Option<[u8; 4]> {
    let dx = x - BOX_X;
    let dy = y - BOX_Y;
    if !(0..BOX_WIDTH).contains(&dx) || !(0..BOX_HEIGHT).contains(&dy) {
        return None;
    }
    let from_side = dx.min(BOX_WIDTH - 1 - dx);
    let from_top = dy.min(BOX_HEIGHT - 1 - dy);
    let band = if from_top < TOP_BANDS.len() as i32 && from_top <= from_side {
        TOP_BANDS.get(usize::try_from(from_top).ok()?).copied()
    } else if from_side < SIDE_BANDS.len() as i32 {
        SIDE_BANDS.get(usize::try_from(from_side).ok()?).copied()
    } else {
        None
    };
    let colour = match band {
        Some(colour) => colour,
        None if dy % 2 == 1 => SCANLINE,
        None => [0, 0, 0],
    };
    Some([colour[0], colour[1], colour[2], 255])
}

fn draw_box(frame: &mut [u8], text: &GameText) {
    for y in BOX_Y..BOX_Y + BOX_HEIGHT {
        for x in BOX_X..BOX_X + BOX_WIDTH {
            if let Some(colour) = box_pixel(x, y) {
                put_pixel(frame, x, y, colour);
            }
        }
    }
    draw_ascii(
        frame,
        &text.large,
        DEFEAT_BOX_TEXT,
        BOX_CENTRE_X,
        TEXT_Y,
        ALIGN_CENTRE,
        RGBA_TEXT,
    );
}

/// Draws the defeat sequence over a field frame: the fade, then the box when it is up.
pub fn draw(frame: &mut [u8], sequence: &DefeatSequence, text: &GameText) {
    dim(frame, sequence.brightness());
    if sequence.phase() == DefeatPhase::Box {
        draw_box(frame, text);
    }
}

/// Draws the defeat sequence over an arbitrary viewport (e.g. 16:9 `426x240`),
/// dimming the entire frame and centering the defeat box cleanly.
pub fn draw_in_viewport(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    sequence: &DefeatSequence,
    text: &GameText,
) {
    dim(frame, sequence.brightness());
    if sequence.phase() != DefeatPhase::Box {
        return;
    }
    let mut overlay = vec![0u8; crate::gba::FRAME_WIDTH * crate::gba::FRAME_HEIGHT * 4];
    draw_box(&mut overlay, text);
    let ox = vw.saturating_sub(crate::gba::FRAME_WIDTH) / 2;
    let oy = vh.saturating_sub(crate::gba::FRAME_HEIGHT) / 2;
    for y in 0..crate::gba::FRAME_HEIGHT {
        let dy = oy + y;
        if dy >= vh {
            continue;
        }
        for x in 0..crate::gba::FRAME_WIDTH {
            let dx = ox + x;
            if dx >= vw {
                continue;
            }
            let si = (y * crate::gba::FRAME_WIDTH + x) * 4;
            if overlay[si + 3] == 0 {
                continue;
            }
            let di = (dy * vw + dx) * 4;
            frame[di..di + 4].copy_from_slice(&overlay[si..si + 4]);
        }
    }
}

/// Leaves the field for the title after the box is dismissed.
pub fn return_to_title(menus: &mut MenuFlow, screen: &mut Screen) {
    menus.enter(MenuScreen::Title);
    *screen = Screen::Menus;
}

#[cfg(test)]
mod tests {
    use super::{box_pixel, dim, draw, return_to_title};
    use crate::game_text::GameText;
    use crate::menu_screen::MenuFlow;
    use crate::screen::Screen;
    use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
    use buus_formats::menus::MenuScreen;
    use buus_formats::player_states::{DefeatPhase, DefeatSequence, defeat_response};
    use buus_formats::save::OptionsRecord;
    use std::path::Path;

    fn assets() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    }

    #[test]
    fn the_box_border_follows_the_measured_bands() {
        assert_eq!(box_pixel(40, 80), Some([208, 96, 0, 255]));
        assert_eq!(box_pixel(41, 80), Some([248, 168, 0, 255]));
        assert_eq!(box_pixel(45, 80), Some([0, 72, 0, 255]));
        assert_eq!(box_pixel(120, 48), Some([168, 72, 0, 255]));
        assert_eq!(box_pixel(120, 111), Some([168, 72, 0, 255]));
        assert_eq!(box_pixel(120, 80), Some([0, 0, 0, 255]));
        assert_eq!(box_pixel(120, 81), Some([0, 72, 0, 255]));
        assert_eq!(box_pixel(39, 80), None);
        assert_eq!(box_pixel(120, 112), None);
    }

    #[test]
    fn dimming_scales_each_colour_and_keeps_alpha() {
        let mut frame = vec![200, 100, 50, 255, 0, 0, 0, 255];
        dim(&mut frame, 128);
        assert_eq!(frame, vec![100, 50, 25, 255, 0, 0, 0, 255]);
        dim(&mut frame, 0);
        assert_eq!(frame, vec![0, 0, 0, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn the_defeat_frame_draws_a_black_screen_with_the_box() {
        let text = GameText::load(&assets()).expect("assets/fonts and assets/text are extracted");
        let mut sequence = DefeatSequence::start(defeat_response(0));
        while sequence.phase() != DefeatPhase::Box {
            sequence.tick(false);
        }
        let mut frame = vec![255; FRAME_WIDTH * FRAME_HEIGHT * 4];
        draw(&mut frame, &sequence, &text);
        let pixels = frame.as_chunks::<4>().0;
        let at = |x: usize, y: usize| pixels[y * FRAME_WIDTH + x];
        assert_eq!(at(41, 80), [248, 168, 0, 255]);
        assert_eq!(at(0, 0), [0, 0, 0, 255]);
        let text_pixels = pixels
            .iter()
            .filter(|pixel| **pixel == [248, 248, 248, 255])
            .count();
        assert!(text_pixels > 20, "the box text is drawn: {text_pixels}");
        if let Some(path) = std::env::var_os("DEFEAT_FRAME_PPM") {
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
    fn dismissing_the_box_returns_to_the_title() {
        let mut menus = MenuFlow::new(
            vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
            OptionsRecord::default(),
        );
        let mut screen = Screen::Field;
        menus.enter(MenuScreen::StartMenu);
        return_to_title(&mut menus, &mut screen);
        assert_eq!(screen, Screen::Menus);
        assert_eq!(menus.screen(), MenuScreen::Title);
    }
}
