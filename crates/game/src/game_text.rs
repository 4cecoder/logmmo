//! Shared text resources (the extracted fonts and string table) and frame drawing helpers.

use std::error::Error;
use std::path::Path;

use bevy::prelude::Resource;
use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use buus_formats::text::{Font, PositionedGlyph, TextState, load_fonts, load_string_table};

/// Text alignment flags for `TextState::flags` (`text_draw` 0x0803DADA, bits 0-1).
pub const ALIGN_LEFT: u8 = 0;
pub const ALIGN_CENTRE: u8 = 1;

#[derive(Resource)]
pub struct GameText {
    pub small: Font,
    pub large: Font,
    /// The font of the script's title cards (accessor 178's text objects).
    pub title: Font,
    pub strings: Vec<Vec<u16>>,
}

impl GameText {
    /// Loads `fonts/fonts.json` and `text/strings.json` from `assets`.
    ///
    /// # Errors
    /// Fails when either file is missing or malformed, or a font is missing.
    pub fn load(assets: &Path) -> Result<Self, Box<dyn Error>> {
        let mut fonts = load_fonts(&assets.join("fonts").join("fonts.json"))?;
        let mut take = |name: &str| -> Result<Font, Box<dyn Error>> {
            let index = fonts
                .iter()
                .position(|font| font.name() == name)
                .ok_or_else(|| format!("fonts.json has no {name} font"))?;
            Ok(fonts.swap_remove(index))
        };
        let large = take("large")?;
        let small = take("small")?;
        let title = take("title")?;
        let strings = load_string_table(&assets.join("text").join("strings.json"))?;
        Ok(Self {
            small,
            large,
            title,
            strings,
        })
    }

    /// The UTF-16 units of string `id`, or nothing for an unknown id.
    pub fn string(&self, id: u16) -> &[u16] {
        self.strings.get(usize::from(id)).map_or(&[], Vec::as_slice)
    }
}

/// Blits positioned glyphs directly into an RGBA buffer (zero full-frame allocation, zero blank-pixel scan).
fn blit_glyphs_in(
    frame: &mut [u8],
    width: usize,
    height: usize,
    font: &Font,
    glyphs: &[PositionedGlyph],
    rgba: [u8; 4],
) {
    let pixels = frame.as_chunks_mut::<4>().0;
    let w_i32 = i32::try_from(width).unwrap_or(0);
    let h_i32 = i32::try_from(height).unwrap_or(0);
    for placed in glyphs {
        let Some(glyph) = font.glyph(placed.code) else {
            continue;
        };
        for (column_index, &column) in glyph.columns.iter().enumerate() {
            if column == 0 {
                continue;
            }
            let px = placed.x + i32::try_from(column_index).unwrap_or(0);
            if px < 0 || px >= w_i32 {
                continue;
            }
            let x_usize = px as usize;
            let mut bits = column;
            while bits != 0 {
                let row = bits.trailing_zeros();
                bits &= bits - 1;
                let py = placed.y + row as i32;
                if py >= 0 && py < h_i32 {
                    let idx = (py as usize) * width + x_usize;
                    if let Some(slot) = pixels.get_mut(idx) {
                        *slot = rgba;
                    }
                }
            }
        }
    }
}

/// Draws `units` into an RGBA frame with `font`, laid out like the original `text_draw`.
pub fn draw_text(
    frame: &mut [u8],
    font: &Font,
    units: &[u16],
    x: i32,
    y: i32,
    flags: u8,
    rgba: [u8; 4],
) {
    let mut state = TextState::new(font, [0, 0, FRAME_WIDTH as i32, FRAME_HEIGHT as i32], x, y);
    state.flags = flags;
    state.colour = 1;
    let glyphs = state.layout(units);
    blit_glyphs_in(frame, FRAME_WIDTH, FRAME_HEIGHT, font, &glyphs, rgba);
}

/// Draws an ASCII string (digits, punctuation) with `font`.
pub fn draw_ascii(
    frame: &mut [u8],
    font: &Font,
    text: &str,
    x: i32,
    y: i32,
    flags: u8,
    rgba: [u8; 4],
) {
    let units: Vec<u16> = text.encode_utf16().collect();
    draw_text(frame, font, &units, x, y, flags, rgba);
}

pub fn put_pixel(frame: &mut [u8], x: i32, y: i32, rgba: [u8; 4]) {
    let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
        return;
    };
    if x >= FRAME_WIDTH || y >= FRAME_HEIGHT {
        return;
    }
    if let Some(pixel) = frame.as_chunks_mut::<4>().0.get_mut(y * FRAME_WIDTH + x) {
        *pixel = rgba;
    }
}

pub fn fill_rect(frame: &mut [u8], x: i32, y: i32, width: i32, height: i32, rgba: [u8; 4]) {
    fill_rect_in(frame, FRAME_WIDTH, FRAME_HEIGHT, x, y, width, height, rgba);
}

/// A full frame filled from `background`, or black if it is the wrong size.
pub fn frame_from(background: &[u8]) -> Vec<u8> {
    let mut frame = background.to_vec();
    frame.resize(FRAME_WIDTH * FRAME_HEIGHT * 4, 0);
    frame
}

/// Draws a single pixel into an RGBA buffer of arbitrary `width x height`.
pub fn put_pixel_in(frame: &mut [u8], width: usize, height: usize, x: i32, y: i32, rgba: [u8; 4]) {
    let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
        return;
    };
    if x >= width || y >= height {
        return;
    }
    if let Some(pixel) = frame.as_chunks_mut::<4>().0.get_mut(y * width + x) {
        *pixel = rgba;
    }
}

/// Fills a rectangle in an RGBA buffer of arbitrary `width x height` using fast clamped row fills.
#[allow(clippy::too_many_arguments)]
pub fn fill_rect_in(
    frame: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    rect_w: i32,
    rect_h: i32,
    rgba: [u8; 4],
) {
    if rect_w <= 0 || rect_h <= 0 || width == 0 || height == 0 {
        return;
    }
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = (x.saturating_add(rect_w)).max(0).min(width as i32) as usize;
    let y1 = (y.saturating_add(rect_h)).max(0).min(height as i32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let pixels = frame.as_chunks_mut::<4>().0;
    for row in y0..y1 {
        let start = row * width + x0;
        let end = row * width + x1;
        if let Some(slice) = pixels.get_mut(start..end) {
            slice.fill(rgba);
        }
    }
}

/// Draws an ASCII string into an RGBA buffer of arbitrary `width x height`.
#[allow(clippy::too_many_arguments)]
pub fn draw_ascii_in(
    frame: &mut [u8],
    width: usize,
    height: usize,
    font: &Font,
    text: &str,
    x: i32,
    y: i32,
    flags: u8,
    rgba: [u8; 4],
) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut state = TextState::new(
        font,
        [
            0,
            0,
            i32::try_from(width).unwrap_or(0),
            i32::try_from(height).unwrap_or(0),
        ],
        x,
        y,
    );
    state.flags = flags;
    state.colour = 1;
    let glyphs = state.layout(&units);
    blit_glyphs_in(frame, width, height, font, &glyphs, rgba);
}
