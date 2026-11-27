//! Title cards: the centred text objects that accessor 178 constructs (`ScriptEvent::ConstructObject`).
//!
//! From the original (`docs/re/script-commands.md`, row 178): `0x0802BFBC` takes the string for the
//! kind, measures it with the title font (`0x087548DC`), and makes a text object whose surface is the
//! width rounded up to 32 pixels. The object is placed at `(x - width / 2, y - 16)` and the string is
//! centred on the surface, so the string is centred on `x`. The glyph rows start 10 rows into the
//! surface, which puts the top of the glyphs at `y - 6` (**confirmed** by fitting the glyph columns to
//! an emulator frame: "Chapter 1" at `(120, 65)` and "The Other World" at `(120, 85)` fit exactly).
//! The text is drawn in palette white, `(248, 248, 248)` on the frame.
//!
//! Only single-line strings are laid out: a line break (unit 10) is not split into a second line.
//! Colour controls (unit 8 with its argument) are skipped and keep the white colour.

use crate::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use crate::text::Font;

/// The top of the glyph rows is this many pixels above the card's y.
pub const GLYPH_TOP: i32 = 6;
/// Glyph rows are 16 bits high (one bit per row).
const GLYPH_ROWS: i32 = 16;
/// The colour control: unit 8 takes the next unit as its argument.
const CONTROL_COLOUR: u16 = 8;

/// The advance of one unit: its glyph width plus one, or the default width plus one for codes
/// that have no glyph (`text_measure`).
pub fn advance(font: &Font, code: u16) -> i32 {
    let width = font
        .glyph(code)
        .map_or(font.default_width(), |glyph| glyph.width);
    i32::from(width) + 1
}

/// The width of `units` in pixels, counting the colour controls' arguments as nothing.
pub fn text_width(font: &Font, units: &[u16]) -> i32 {
    let mut total = 0;
    let mut rest = units.iter().copied();
    while let Some(unit) = rest.next() {
        if unit == CONTROL_COLOUR {
            rest.next();
            continue;
        }
        total += advance(font, unit);
    }
    total
}

/// The frame pixels lit by a card of `units` centred on `(x, y)`. The string's left edge is
/// `x - (width + 1) / 2`, and its glyph rows start at `y - GLYPH_TOP`. Pixels outside the frame are
/// dropped.
pub fn card_pixels(font: &Font, units: &[u16], x: i32, y: i32) -> Vec<(i32, i32)> {
    let left = x - (text_width(font, units) + 1) / 2;
    let top = y - GLYPH_TOP;
    let mut pixels = Vec::new();
    let mut pen = left;
    let mut rest = units.iter().copied();
    while let Some(unit) = rest.next() {
        if unit == CONTROL_COLOUR {
            rest.next();
            continue;
        }
        if let Some(glyph) = font.glyph(unit) {
            for (column, &bits) in glyph.columns.iter().enumerate() {
                for row in 0..GLYPH_ROWS {
                    if bits & (1 << row) == 0 {
                        continue;
                    }
                    let (px, py) = (pen + column as i32, top + row);
                    if (0..FRAME_WIDTH as i32).contains(&px)
                        && (0..FRAME_HEIGHT as i32).contains(&py)
                    {
                        pixels.push((px, py));
                    }
                }
            }
        }
        pen += advance(font, unit);
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::{advance, card_pixels, text_width};
    use crate::text::{Font, parse_fonts};

    /// The extracted fonts (`assets/fonts/fonts.json`, `tools/extract_fonts.py`). The tests never
    /// read the ROM.
    const FONTS: &str = include_str!("../../../assets/fonts/fonts.json");

    fn title_font() -> Font {
        parse_fonts(FONTS)
            .expect("fonts.json loads")
            .into_iter()
            .find(|font| font.name() == "title")
            .expect("the title font is extracted")
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn widths_match_the_centred_lines_in_the_emulator_frame() {
        let font = title_font();
        assert_eq!(text_width(&font, &units("Chapter 1")), 93);
        assert_eq!(text_width(&font, &units("The Other World")), 173);
    }

    #[test]
    fn a_card_is_centred_on_x_with_its_glyph_rows_at_y_minus_six() {
        let font = title_font();
        let pixels = card_pixels(&font, &units("Chapter 1"), 120, 65);
        let min_x = pixels.iter().map(|&(x, _)| x).min().expect("pixels");
        let max_y = pixels.iter().map(|&(_, y)| y).max().expect("pixels");
        let min_y = pixels.iter().map(|&(_, y)| y).min().expect("pixels");
        assert_eq!(min_x, 73, "the left edge is 120 - (93 + 1) / 2");
        assert!(min_y >= 59, "the glyph rows start at y - 6: {min_y}");
        assert!(max_y <= 59 + 15, "the glyph rows are 16 high: {max_y}");
        let second = card_pixels(&font, &units("The Other World"), 120, 85);
        assert_eq!(
            second.iter().map(|&(x, _)| x).min(),
            Some(33),
            "the second line's left edge is 120 - (173 + 1) / 2"
        );
    }

    #[test]
    fn a_card_draws_one_pixel_per_lit_glyph_bit() {
        let font = title_font();
        let text = units("Match 1 Fight!");
        let expected: usize = text
            .iter()
            .filter_map(|&code| font.glyph(code))
            .flat_map(|glyph| glyph.columns.iter())
            .map(|bits| bits.count_ones() as usize)
            .sum();
        assert_eq!(card_pixels(&font, &text, 120, 40).len(), expected);
    }

    #[test]
    fn colour_controls_take_no_space() {
        let font = title_font();
        let plain = units("ab");
        let controlled = [plain[0], 8, 3, plain[1]];
        assert_eq!(text_width(&font, &controlled), text_width(&font, &plain));
        assert_eq!(advance(&font, 300), i32::from(font.default_width()) + 1);
    }

    #[test]
    fn pixels_outside_the_frame_are_dropped() {
        let font = title_font();
        let pixels = card_pixels(&font, &units("The Other World"), 0, 0);
        assert!(pixels.iter().all(|&(x, y)| x >= 0 && y >= 0));
        assert!(card_pixels(&font, &[], 120, 65).is_empty());
    }
}
