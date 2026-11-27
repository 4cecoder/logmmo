//! Text measuring, layout, and rasterizing for the game's UTF-16 strings, using the fonts extracted
//! into `assets/fonts/fonts.json`. Ported from `text_measure` (0x0804001A), `text_draw`
//! (0x0803DADA), and `text_state_init` (0x0803DA78); the rules and their uncertainties are in
//! `docs/re/text.md`. Nothing here depends on Bevy.

use serde::Deserialize;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};

const GLYPH_CODE_COUNT: usize = 255;
const TERMINATOR: u16 = 0x00;
const NEWLINE: u16 = 0x0A;
const COLOUR_CONTROL: u16 = 0x08;
const ALIGN_MASK: u8 = 0x03;
const SINGLE_LINE_FLAG: u8 = 0x04;
const PEN_Y_OFFSET: i32 = 12;

#[derive(Debug)]
pub enum TextError {
    Io(PathBuf, std::io::Error),
    Json(serde_json::Error),
    Format(String),
    BufferTooLarge { width: usize, height: usize },
}

impl Display for TextError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(path, error) => write!(formatter, "{}: {error}", path.display()),
            Self::Json(error) => write!(formatter, "invalid fonts JSON: {error}"),
            Self::Format(reason) => write!(formatter, "{reason}"),
            Self::BufferTooLarge { width, height } => {
                write!(formatter, "{width}x{height} text buffer is too large")
            }
        }
    }
}

impl Error for TextError {}

/// One glyph: `columns` has one `u16` per pixel column, left to right, with bit `n` set when pixel
/// row `n` is lit.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Glyph {
    pub code: u16,
    pub width: u16,
    pub columns: Vec<u16>,
}

/// A proportional font. `glyphs` holds codes 0..=254 in order; codes 255 and up use
/// `default_width` and have no glyph data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Font {
    name: String,
    default_width: u16,
    glyphs: Vec<Glyph>,
}

#[derive(Deserialize)]
struct FontsFile {
    fonts: Vec<FontRecord>,
}

#[derive(Deserialize)]
struct FontRecord {
    name: String,
    default_width: u16,
    glyphs: Vec<Glyph>,
}

impl Font {
    /// Builds a font, checking that there are 255 glyphs in code order and that every glyph has one
    /// column per unit of width.
    ///
    /// # Errors
    /// Fails when the glyph table is the wrong length, out of order, or inconsistent with its widths.
    pub fn new(name: String, default_width: u16, glyphs: Vec<Glyph>) -> Result<Self, TextError> {
        if glyphs.len() != GLYPH_CODE_COUNT {
            return Err(TextError::Format(format!(
                "font {name}: expected {GLYPH_CODE_COUNT} glyphs, found {}",
                glyphs.len()
            )));
        }
        for (index, glyph) in glyphs.iter().enumerate() {
            if usize::from(glyph.code) != index {
                return Err(TextError::Format(format!(
                    "font {name}: glyph {index} has code {}",
                    glyph.code
                )));
            }
            if glyph.columns.len() != usize::from(glyph.width) {
                return Err(TextError::Format(format!(
                    "font {name}: glyph {index} has {} columns for width {}",
                    glyph.columns.len(),
                    glyph.width
                )));
            }
        }
        Ok(Self {
            name,
            default_width,
            glyphs,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn default_width(&self) -> u16 {
        self.default_width
    }

    /// Returns the glyph for `code`, or `None` for codes 255 and up.
    pub fn glyph(&self, code: u16) -> Option<&Glyph> {
        self.glyphs.get(usize::from(code))
    }

    /// Advance of one unit: glyph width + 1, or the default width + 1 for codes 255 and up.
    fn advance(&self, code: u16) -> u32 {
        let width = match self.glyph(code) {
            Some(glyph) => glyph.width,
            None => self.default_width,
        };
        u32::from(width) + 1
    }
}

/// Parses the `fonts` list of `fonts.json`.
///
/// # Errors
/// Fails on malformed JSON or an inconsistent glyph table.
pub fn parse_fonts(json: &str) -> Result<Vec<Font>, TextError> {
    let file: FontsFile = serde_json::from_str(json).map_err(TextError::Json)?;
    file.fonts
        .into_iter()
        .map(|record| Font::new(record.name, record.default_width, record.glyphs))
        .collect()
}

/// Reads and parses `fonts.json`.
///
/// # Errors
/// Fails when the file cannot be read or does not parse as a valid font list.
pub fn load_fonts(path: &Path) -> Result<Vec<Font>, TextError> {
    let text =
        fs::read_to_string(path).map_err(|error| TextError::Io(path.to_path_buf(), error))?;
    parse_fonts(&text)
}

#[derive(Deserialize)]
struct StringEntry {
    units: Vec<u16>,
}

#[derive(Deserialize)]
struct StringsFile {
    string_table: Vec<StringEntry>,
}

/// Parses `assets/text/strings.json` into the game's string table: entry `id` is the UTF-16 text
/// the game indexes by that id (`0x0806BCE8`).
///
/// # Errors
/// Fails on malformed JSON.
pub fn parse_string_table(json: &str) -> Result<Vec<Vec<u16>>, TextError> {
    let file: StringsFile = serde_json::from_str(json).map_err(TextError::Json)?;
    Ok(file
        .string_table
        .into_iter()
        .map(|entry| entry.units)
        .collect())
}

/// Reads and parses `strings.json`.
///
/// # Errors
/// Fails when the file cannot be read or does not parse.
pub fn load_string_table(path: &Path) -> Result<Vec<Vec<u16>>, TextError> {
    let text =
        fs::read_to_string(path).map_err(|error| TextError::Io(path.to_path_buf(), error))?;
    parse_string_table(&text)
}

/// Width of `units` in pixels, as `text_measure` computes it. Every unit in the slice counts,
/// including colour-control units and their argument.
pub fn measure(font: &Font, units: &[u16]) -> u32 {
    units.iter().map(|&code| font.advance(code)).sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Centre,
    Right,
}

/// One glyph placed by the layout: its top-left pixel, code, and colour index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionedGlyph {
    pub x: i32,
    pub y: i32,
    pub code: u16,
    pub colour: u8,
}

/// The text state, as `text_state_init` builds it. `flags` bits 0-1 choose alignment, and bit 2
/// limits output to one line. `line_height` is added to the pen y after each newline.
#[derive(Debug, Clone)]
pub struct TextState<'a> {
    font: &'a Font,
    clip: [i32; 4],
    pub flags: u8,
    pub line_height: u8,
    pub colour: u8,
    pen_x: i32,
    pen_y: i32,
}

impl<'a> TextState<'a> {
    /// Starts a text state with the pen at `(x, y + 12)`, flags and line height zero, and colour
    /// zero. The original leaves the colour unset; zero is a choice here.
    pub fn new(font: &'a Font, clip: [i32; 4], x: i32, y: i32) -> Self {
        Self {
            font,
            clip,
            flags: 0,
            line_height: 0,
            colour: 0,
            pen_x: x,
            pen_y: y + PEN_Y_OFFSET,
        }
    }

    pub fn clip(&self) -> [i32; 4] {
        self.clip
    }

    /// Current pen position `(x, y)`.
    pub fn pen(&self) -> (i32, i32) {
        (self.pen_x, self.pen_y)
    }

    /// Lays out UTF-16 `units` as `text_draw` does and advances the pen. Stops at a 0 unit or the
    /// end of the slice. Newlines (0x0A) start a new line, unless the single-line flag is set.
    pub fn layout(&mut self, units: &[u16]) -> Vec<PositionedGlyph> {
        let mut glyphs = Vec::new();
        let mut line_start = 0;
        loop {
            let line_end = units[line_start..]
                .iter()
                .position(|&unit| unit == TERMINATOR || unit == NEWLINE)
                .map_or(units.len(), |offset| line_start + offset);
            if line_end > line_start {
                self.layout_line(units, line_start, line_end, &mut glyphs);
            }
            if units.get(line_end).copied() != Some(NEWLINE) || self.flags & SINGLE_LINE_FLAG != 0 {
                break;
            }
            line_start = line_end + 1;
            self.pen_y += i32::from(self.line_height);
        }
        glyphs
    }

    fn align(&self) -> Align {
        match self.flags & ALIGN_MASK {
            1 => Align::Centre,
            2 => Align::Right,
            // 3 reads an uninitialised local in text_draw; treated as left.
            _ => Align::Left,
        }
    }

    fn layout_line(
        &mut self,
        units: &[u16],
        start: usize,
        end: usize,
        glyphs: &mut Vec<PositionedGlyph>,
    ) {
        let width = to_i32(measure(self.font, &units[start..end]));
        let is_final = units.get(end).copied() != Some(NEWLINE);
        let mut cursor = match self.align() {
            Align::Left => {
                let left = self.pen_x;
                if is_final {
                    self.pen_x += width;
                }
                left
            }
            Align::Centre => self.pen_x - width.saturating_add(1) / 2,
            Align::Right => self.pen_x - width,
        };
        let mut index = start;
        while index < end {
            let unit = units[index];
            if unit == COLOUR_CONTROL {
                // The argument may be the line's terminator, as in the original.
                if let Some(&argument) = units.get(index + 1) {
                    self.colour = (argument & 0x00FF) as u8;
                }
                index += 2;
            } else {
                glyphs.push(PositionedGlyph {
                    x: cursor,
                    y: self.pen_y,
                    code: unit,
                    colour: self.colour,
                });
                cursor += to_i32(self.font.advance(unit));
                index += 1;
            }
        }
    }
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Draws laid-out glyphs into a `width` x `height` buffer of colour indices, row by row. Set
/// pixels get the glyph's colour and everything else stays 0, so colour 0 cannot be told apart
/// from background. Pixels outside the buffer are dropped. Codes 255 and up have no glyph data
/// and draw nothing.
///
/// # Errors
/// Fails when `width * height` overflows `usize`.
pub fn rasterize(
    font: &Font,
    glyphs: &[PositionedGlyph],
    width: usize,
    height: usize,
) -> Result<Vec<u8>, TextError> {
    let length = width
        .checked_mul(height)
        .ok_or(TextError::BufferTooLarge { width, height })?;
    let mut pixels = vec![0u8; length];
    for placed in glyphs {
        let Some(glyph) = font.glyph(placed.code) else {
            continue;
        };
        for (column_index, &column) in glyph.columns.iter().enumerate() {
            let px = i64::from(placed.x) + column_index as i64;
            for row in 0..u16::BITS {
                if (column >> row) & 1 == 0 {
                    continue;
                }
                let py = i64::from(placed.y) + i64::from(row);
                if let Some(index) = pixel_index(px, py, width, height) {
                    pixels[index] = placed.colour;
                }
            }
        }
    }
    Ok(pixels)
}

fn pixel_index(px: i64, py: i64, width: usize, height: usize) -> Option<usize> {
    let x = usize::try_from(px).ok()?;
    let y = usize::try_from(py).ok()?;
    if x >= width || y >= height {
        return None;
    }
    y.checked_mul(width)?.checked_add(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_WIDTH: u16 = 5;

    /// Accessor 178's kind is an index into this table (`ScriptEvent::ConstructObject`): the kind
    /// table at `0x0806BCE8` holds 1534 string pointers, and each one matches `strings.json`.
    #[test]
    fn construct_object_kinds_index_the_string_table() {
        let table = parse_string_table(include_str!("../../../assets/text/strings.json"))
            .expect("strings.json parses");
        assert_eq!(table.len(), 1534);
        let text = |id: usize| String::from_utf16(&table[id]).expect("valid UTF-16");
        assert_eq!(text(1450), "Chapter 1");
        assert_eq!(text(1451), "The Other World");
        assert_eq!(text(1524), "Match 1 Fight!");
        assert_eq!(text(1533), "Match 10 Fight!");
        assert!(table[0].is_empty());
    }

    fn plain_glyph(code: u16, width: u16) -> Glyph {
        Glyph {
            code,
            width,
            columns: vec![0b11; usize::from(width)],
        }
    }

    /// Every code is 2 wide except: 'A' (65) is 3 wide with a diagonal, and 'B' (66) and the
    /// colour control (8) and its argument (2) are 2 wide. Space (32) is 1 wide and empty.
    fn test_font() -> Font {
        let mut glyphs: Vec<Glyph> = (0..GLYPH_CODE_COUNT)
            .map(|code| plain_glyph(code as u16, 2))
            .collect();
        glyphs[65] = Glyph {
            code: 65,
            width: 3,
            columns: vec![0b001, 0b010, 0b100],
        };
        glyphs[32] = Glyph {
            code: 32,
            width: 1,
            columns: vec![0],
        };
        Font::new("test".to_string(), DEFAULT_WIDTH, glyphs).expect("test font is valid")
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn xs_and_codes(glyphs: &[PositionedGlyph]) -> Vec<(i32, u16)> {
        glyphs.iter().map(|glyph| (glyph.x, glyph.code)).collect()
    }

    #[test]
    fn measure_sums_width_plus_one() {
        let font = test_font();
        assert_eq!(measure(&font, &units("AB")), 4 + 3);
        assert_eq!(measure(&font, &units("")), 0);
        assert_eq!(measure(&font, &units(" ")), 2);
    }

    #[test]
    fn measure_uses_default_width_from_255_up() {
        let font = test_font();
        assert_eq!(measure(&font, &[0x00FF]), u32::from(DEFAULT_WIDTH) + 1);
        assert_eq!(measure(&font, &[0x0100]), u32::from(DEFAULT_WIDTH) + 1);
        assert_eq!(measure(&font, &[0x00FE]), 3);
    }

    #[test]
    fn measure_counts_colour_control_units() {
        let font = test_font();
        assert_eq!(measure(&font, &[0x08, 0x02]), 3 + 3);
    }

    #[test]
    fn state_starts_pen_twelve_below_y() {
        let font = test_font();
        let state = TextState::new(&font, [1, 2, 3, 4], 10, 20);
        assert_eq!(state.pen(), (10, 32));
        assert_eq!(state.clip(), [1, 2, 3, 4]);
        assert_eq!((state.flags, state.line_height), (0, 0));
    }

    #[test]
    fn left_align_places_glyphs_and_advances_final_pen() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 10, 0);
        let glyphs = state.layout(&units("AB"));
        assert_eq!(xs_and_codes(&glyphs), vec![(10, 65), (14, 66)]);
        assert!(glyphs.iter().all(|glyph| glyph.y == 12));
        assert_eq!(state.pen(), (17, 12));
    }

    #[test]
    fn left_align_on_newline_line_keeps_pen_x() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 10, 0);
        state.line_height = 9;
        let glyphs = state.layout(&units("A\nB"));
        assert_eq!(xs_and_codes(&glyphs), vec![(10, 65), (10, 66)]);
        assert_eq!(glyphs[1].y, 12 + 9);
        assert_eq!(state.pen(), (13, 21));
    }

    #[test]
    fn centre_align_uses_half_width_rounded_up() {
        let font = test_font();
        // "AB" is 7 wide; (7 + 1) / 2 = 4, so the line starts at 20 - 4.
        let mut state = TextState::new(&font, [0; 4], 20, 0);
        state.flags = 1;
        let glyphs = state.layout(&units("AB"));
        assert_eq!(xs_and_codes(&glyphs), vec![(16, 65), (20, 66)]);
        assert_eq!(state.pen(), (20, 12));
    }

    #[test]
    fn right_align_starts_at_pen_minus_width() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 20, 0);
        state.flags = 2;
        let glyphs = state.layout(&units("AB"));
        assert_eq!(xs_and_codes(&glyphs), vec![(13, 65), (17, 66)]);
        assert_eq!(state.pen(), (20, 12));
    }

    #[test]
    fn align_flag_three_is_treated_as_left() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 20, 0);
        state.flags = 3;
        let glyphs = state.layout(&units("A"));
        assert_eq!(xs_and_codes(&glyphs), vec![(20, 65)]);
    }

    #[test]
    fn each_line_aligns_on_its_own_width() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 20, 0);
        state.flags = 2;
        state.line_height = 10;
        let glyphs = state.layout(&units("A\nAB"));
        assert_eq!(xs_and_codes(&glyphs), vec![(16, 65), (13, 65), (17, 66)]);
        assert_eq!(glyphs[0].y, 12);
        assert_eq!(glyphs[1].y, 22);
    }

    #[test]
    fn empty_line_still_advances_pen_y() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 0, 0);
        state.line_height = 8;
        let glyphs = state.layout(&units("\nA"));
        assert_eq!(xs_and_codes(&glyphs), vec![(0, 65)]);
        assert_eq!(glyphs[0].y, 12 + 8);
    }

    #[test]
    fn trailing_newline_does_not_advance_pen_y() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 0, 0);
        state.line_height = 8;
        let glyphs = state.layout(&units("A\n"));
        assert_eq!(xs_and_codes(&glyphs), vec![(0, 65)]);
        assert_eq!(state.pen(), (0, 12 + 8));
    }

    #[test]
    fn colour_control_sets_colour_and_draws_nothing() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 0, 0);
        let glyphs = state.layout(&[0x08, 0x0102, 0x41, 0x08, 0x05, 0x42]);
        assert_eq!(state.colour, 5);
        assert_eq!(
            glyphs
                .iter()
                .map(|glyph| (glyph.code, glyph.colour))
                .collect::<Vec<_>>(),
            vec![(65, 2), (66, 5)]
        );
    }

    #[test]
    fn colour_control_width_shifts_aligned_text() {
        let font = test_font();
        // The control unit and its argument are 3 + 3 wide and count for right alignment.
        let mut state = TextState::new(&font, [0; 4], 20, 0);
        state.flags = 2;
        let glyphs = state.layout(&[0x08, 0x02, 0x41]);
        assert_eq!(xs_and_codes(&glyphs), vec![(10, 65)]);
    }

    #[test]
    fn single_line_flag_stops_after_first_line() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 0, 0);
        state.flags = 4;
        state.line_height = 9;
        let glyphs = state.layout(&units("A\nB"));
        assert_eq!(xs_and_codes(&glyphs), vec![(0, 65)]);
        assert_eq!(state.pen(), (0, 12));
    }

    #[test]
    fn zero_unit_ends_the_text() {
        let font = test_font();
        let mut state = TextState::new(&font, [0; 4], 0, 0);
        let glyphs = state.layout(&[0x41, 0x00, 0x42]);
        assert_eq!(xs_and_codes(&glyphs), vec![(0, 65)]);
    }

    #[test]
    fn rasterizes_one_glyph_into_buffer() {
        let font = test_font();
        let glyphs = [PositionedGlyph {
            x: 1,
            y: 0,
            code: 65,
            colour: 7,
        }];
        let pixels = match rasterize(&font, &glyphs, 5, 4) {
            Ok(pixels) => pixels,
            Err(error) => panic!("rasterize failed: {error}"),
        };
        assert_eq!(pixels.len(), 20);
        let set: Vec<(usize, usize)> = (0..20)
            .filter(|&index| pixels[index] == 7)
            .map(|index| (index % 5, index / 5))
            .collect();
        assert_eq!(set, vec![(1, 0), (2, 1), (3, 2)]);
        assert_eq!(pixels.iter().filter(|&&value| value != 0).count(), 3);
    }

    #[test]
    fn rasterize_clips_at_buffer_edges_and_skips_large_codes() {
        let font = test_font();
        let glyphs = [
            PositionedGlyph {
                x: -1,
                y: -1,
                code: 65,
                colour: 3,
            },
            PositionedGlyph {
                x: 0,
                y: 0,
                code: 0x0100,
                colour: 9,
            },
        ];
        let pixels = match rasterize(&font, &glyphs, 2, 2) {
            Ok(pixels) => pixels,
            Err(error) => panic!("rasterize failed: {error}"),
        };
        assert_eq!(pixels, vec![3, 0, 0, 3]);
    }

    #[test]
    fn rasterize_rejects_overflowing_buffer() {
        let font = test_font();
        let result = rasterize(&font, &[], usize::MAX, 2);
        assert!(matches!(result, Err(TextError::BufferTooLarge { .. })));
    }

    fn fonts_json(glyph_count: usize, columns_for_a: &str) -> String {
        let glyphs: Vec<String> = (0..glyph_count)
            .map(|code| {
                if code == 65 {
                    format!(r#"{{"code":65,"width":2,"columns":{columns_for_a}}}"#)
                } else {
                    format!(r#"{{"code":{code},"width":1,"columns":[1]}}"#)
                }
            })
            .collect();
        format!(
            r#"{{"source":"test","fonts":[{{"name":"small","default_width":7,"glyphs":[{}]}}]}}"#,
            glyphs.join(",")
        )
    }

    #[test]
    fn parses_fonts_json() {
        let fonts = match parse_fonts(&fonts_json(GLYPH_CODE_COUNT, "[1,2]")) {
            Ok(fonts) => fonts,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(fonts.len(), 1);
        assert_eq!(fonts[0].name(), "small");
        assert_eq!(fonts[0].default_width(), 7);
        assert_eq!(fonts[0].glyph(65).map(|glyph| glyph.width), Some(2));
        assert!(fonts[0].glyph(255).is_none());
    }

    #[test]
    fn rejects_short_glyph_table() {
        let result = parse_fonts(&fonts_json(254, "[1,2]"));
        assert!(matches!(result, Err(TextError::Format(_))));
    }

    #[test]
    fn rejects_column_count_mismatch() {
        let result = parse_fonts(&fonts_json(GLYPH_CODE_COUNT, "[1]"));
        assert!(matches!(result, Err(TextError::Format(_))));
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(matches!(parse_fonts("{"), Err(TextError::Json(_))));
    }

    #[test]
    fn parses_the_string_table_by_id() {
        let json = r#"{"string_table": [
            {"id": 0, "text": "", "units": []},
            {"id": 1, "text": "Start", "units": [83, 116, 97, 114, 116]}
        ], "shop_text": []}"#;
        let table = parse_string_table(json).expect("valid table");
        assert_eq!(table.len(), 2);
        assert_eq!(String::from_utf16_lossy(&table[1]), "Start");
    }
}
