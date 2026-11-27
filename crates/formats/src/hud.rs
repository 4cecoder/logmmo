//! The field HUD bars: the segment counts, the per-segment tile choice, the 40-tile block the bars are
//! drawn from, and the HUD as RGBA pixels.
//!
//! Pure logic. `tools/extract_hud.py` writes `assets/hud/hud.json`, the tile files and
//! `palette.bgr555` from the ROM; [`HudLayout::from_json`] loads them and the Rust code never reads
//! the ROM. The routine is `0x0800B99C` (`FUN_0800b99c`, identity likely). What is confirmed, what is
//! inferred and what is open is in `docs/re/hud.md`.
//!
//! The three OBJ records ([`HUD_RECORDS`]) are the ones the emulator's OAM shows; their positions come
//! from the record template (inferred). The character tiles are the first 512 bytes of the block; the
//! source here is the ROM block at `0x08715ED8`, but the selector `FUN_080135A2` is not decoded, so
//! [`HudLayout::render_rgba`] takes them as an argument. Not ported: the extra exp-fraction clearing
//! tables at `0x08071CA8` and `0x08072410`.

use std::error::Error;
use std::fmt::{Display, Formatter};

use serde::Deserialize;

use crate::combat::PlayerStats;
use crate::gba::gba_color_to_rgba;

/// Segments in a HP or Ki bar (`0x29` in the routine; the bar value is `value * 41 / max`).
pub const BAR_SEGMENTS: u8 = 41;
/// Segments in the experience bar (`FUN_0801363E(rec, 0x48)`).
pub const EXP_SEGMENTS: u8 = 72;
/// Bytes in the tile block the bars are composed in (40 tiles of 32 bytes, 4bpp).
pub const TILE_BLOCK_BYTES: usize = 0x500;
/// Bytes of the block that come from the character (the first 16 tiles, `local_18`, inferred).
pub const CHARACTER_TILE_BYTES: usize = 0x200;
/// Bytes of the block that come from the fixed table at `0x087137D8` (the last 24 tiles, inferred).
pub const FIXED_TILE_BYTES: usize = TILE_BLOCK_BYTES - CHARACTER_TILE_BYTES;

/// Bytes of one OBJ palette (256 colours of BGR555).
pub const OBJ_PALETTE_BYTES: usize = 0x200;
/// The OBJ tile number of the block's first byte (attr2 of the first record, `object +0x0C`).
/// Confirmed from the emulator OAM at frame 9230 and 9100 (docs/re/hud.md).
pub const BLOCK_FIRST_TILE: u16 = 880;

/// One OBJ record the routine writes. The shape is 8bpp (the attr2 palette field is ignored), and
/// the bytes are the block's palette indices. `x` and `y` are the screen position from the
/// record's template (**inferred**: the template is OR-ed with the object's byte `+0x28`; the
/// emulator shows these values at frame 9230 and 9100).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudRecord {
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
    /// Tile number (attr2 bits 0..9) in 32-byte OBJ units.
    pub tile: u16,
}

impl HudRecord {
    /// Byte offset of this record's first tile in the 0x500-byte block. `None` when the tile is
    /// before the block.
    pub fn block_offset(&self) -> Option<usize> {
        let units = self.tile.checked_sub(BLOCK_FIRST_TILE)?;
        Some(usize::from(units) * OBJ_UNIT_BYTES)
    }
}

/// The three HUD records, in the routine's order (emulator OAM: `(8, 8)` 32x16 horizontal, `(40, 8)`
/// 16x16 square, `(56, 8)` 32x16 horizontal; all 8bpp, priority 1).
pub const HUD_RECORDS: [HudRecord; 3] = [
    HudRecord {
        x: 8,
        y: 8,
        width: 32,
        height: 16,
        tile: 880,
    },
    HudRecord {
        x: 40,
        y: 8,
        width: 16,
        height: 16,
        tile: 896,
    },
    HudRecord {
        x: 56,
        y: 8,
        width: 32,
        height: 16,
        tile: 904,
    },
];

/// One 32-byte OBJ VRAM unit (an 8bpp 8x8 tile is two units, 64 bytes).
const OBJ_UNIT_BYTES: usize = 32;
/// Bytes of one 8bpp 8x8 tile.
const TILE_8BPP_BYTES: usize = 64;

/// The HUD as RGBA pixels: `width` x `height` at screen position `x`, `y`. Index 0 of the OBJ
/// palette is transparent (alpha 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HudImage {
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
    /// Row-major RGBA, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Where one bar segment's pixels come from. The routine writes each of the segment's three tile
/// bytes from one of these sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentSource {
    /// The lit tile bytes (`0x08713FD8`).
    On,
    /// The unlit tile bytes (`0x08713AD8`).
    Off,
    /// Left as the base block (the character tiles and the fixed tiles).
    Base,
    /// Set to the byte value 1, which blanks it.
    Blank,
}

/// The four segment counts the routine computes. `hp` and `ki` are the HP and Ki bars. `alt_1e`
/// and `alt_20` are the record's `+0x1E` and `+0x20` gauges divided by the Ki maximum, as the
/// routine does. They are drawn as the lit and unlit parts of the Ki bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HudBars {
    pub hp: u8,
    pub ki: u8,
    pub alt_1e: u8,
    pub alt_20: u8,
}

/// The raw gauge readings the bars are computed from (record offsets in the comments).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GaugeReadings {
    /// `+0x16` HP current.
    pub hp: u16,
    /// `+0x18` HP maximum.
    pub max_hp: u16,
    /// `+0x1A` Ki current.
    pub ki: u16,
    /// `+0x1C` Ki maximum (the divisor of all three Ki-coloured values).
    pub max_ki: u16,
    /// `+0x1E` alternate gauge (chosen by character flag bit 0, drawn as the lit part).
    pub alt_1e: u16,
    /// `+0x20` alternate gauge (character flag bit 1, drawn as the lit part, earlier in the bar).
    pub alt_20: u16,
}

impl GaugeReadings {
    /// Builds the readings from a record, with the two alternate gauges given separately (the port
    /// does not model the record's `+0x1E` and `+0x20` fields yet).
    pub fn from_stats(stats: &PlayerStats, alt_1e: u16, alt_20: u16) -> Self {
        Self {
            hp: stats.hp,
            max_hp: stats.max_hp,
            ki: stats.ki,
            max_ki: stats.max_ki,
            alt_1e,
            alt_20,
        }
    }

    /// The four segment counts, with the routine's two clamps applied.
    pub fn bars(&self) -> HudBars {
        let mut bars = HudBars {
            hp: bar_segments(self.hp, self.max_hp),
            ki: bar_segments(self.ki, self.max_ki),
            alt_1e: bar_segments(self.alt_1e, self.max_ki),
            alt_20: bar_segments(self.alt_20, self.max_ki),
        };
        if bars.alt_1e < bars.alt_20 {
            bars.alt_1e = bars.alt_20;
        }
        if bars.ki < bars.alt_1e {
            bars.ki = bars.alt_1e;
        }
        bars
    }
}

/// `value * 41 / max`, the segment count of a bar (`SWI 6` division in `0x0800B99C`). A zero
/// maximum gives zero segments. The result is clamped to [`BAR_SEGMENTS`]; the ROM stores the
/// quotient unclamped, which only differs when `value > max`.
pub fn bar_segments(value: u16, max: u16) -> u8 {
    if max == 0 {
        return 0;
    }
    let segments = u32::from(value) * u32::from(BAR_SEGMENTS) / u32::from(max);
    u8::try_from(segments.min(u32::from(BAR_SEGMENTS))).unwrap_or(BAR_SEGMENTS)
}

/// The source of HP segment `index` (`0..41`): lit (base) below the HP count, blank above it.
pub fn hp_segment_source(bars: &HudBars, index: u8) -> SegmentSource {
    if index < bars.hp {
        SegmentSource::Base
    } else {
        SegmentSource::Blank
    }
}

/// The source of Ki segment `index`: the `alt_20` run is On, the `alt_1e` run is Off, the Ki run
/// keeps the base, and the rest is blank.
pub fn ki_segment_source(bars: &HudBars, index: u8) -> SegmentSource {
    if index < bars.alt_20 {
        SegmentSource::On
    } else if index < bars.alt_1e {
        SegmentSource::Off
    } else if index < bars.ki {
        SegmentSource::Base
    } else {
        SegmentSource::Blank
    }
}

/// The source of experience segment `index`, given the lit count (`FUN_0801363E(rec, 0x48)`).
/// The extra clearing from the tables at `0x08071CA8` and `0x08072410` is not modelled.
pub fn exp_segment_source(lit: u8, index: u8) -> SegmentSource {
    if index < lit {
        SegmentSource::Base
    } else {
        SegmentSource::Blank
    }
}

/// Errors from loading `hud.json` and the tile files.
#[derive(Debug)]
pub enum HudError {
    Json(serde_json::Error),
    CellOutOfRange {
        table: &'static str,
        index: usize,
    },
    TileLength {
        name: &'static str,
        expected: usize,
        actual: usize,
    },
    CellCount {
        table: &'static str,
        expected: usize,
        actual: usize,
    },
    RecordOutsideBlock {
        tile: u16,
    },
    PixelOutsideBlock {
        offset: usize,
    },
}

impl Display for HudError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(error) => write!(f, "hud.json: {error}"),
            Self::CellOutOfRange { table, index } => {
                write!(
                    f,
                    "{table}: tile index {index} is outside the 0x500-byte block"
                )
            }
            Self::TileLength {
                name,
                expected,
                actual,
            } => write!(f, "{name}: expected {expected} bytes, found {actual}"),
            Self::CellCount {
                table,
                expected,
                actual,
            } => write!(f, "{table}: expected {expected} segments, found {actual}"),
            Self::RecordOutsideBlock { tile } => {
                write!(f, "OBJ tile {tile} is before the HUD block")
            }
            Self::PixelOutsideBlock { offset } => {
                write!(f, "block byte {offset} is outside the 0x500-byte block")
            }
        }
    }
}

impl Error for HudError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct HudJson {
    hp_cells: Vec<Vec<usize>>,
    ep_cells: Vec<Vec<usize>>,
    exp_cells: Vec<Vec<usize>>,
}

/// The bar tile tables and the three tile sources, ready to compose a block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HudLayout {
    hp_cells: Vec<Vec<usize>>,
    ep_cells: Vec<Vec<usize>>,
    exp_cells: Vec<Vec<usize>>,
    tiles_on: Vec<u8>,
    tiles_off: Vec<u8>,
    tiles_fixed: Vec<u8>,
}

impl HudLayout {
    /// Loads `hud.json` and the tile files written by `tools/extract_hud.py`.
    pub fn from_json(
        json: &str,
        tiles_on: &[u8],
        tiles_off: &[u8],
        tiles_fixed: &[u8],
    ) -> Result<Self, HudError> {
        let parsed: HudJson = serde_json::from_str(json).map_err(HudError::Json)?;
        let layout = Self {
            hp_cells: parsed.hp_cells,
            ep_cells: parsed.ep_cells,
            exp_cells: parsed.exp_cells,
            tiles_on: tiles_on.to_vec(),
            tiles_off: tiles_off.to_vec(),
            tiles_fixed: tiles_fixed.to_vec(),
        };
        layout.validate()?;
        Ok(layout)
    }

    fn validate(&self) -> Result<(), HudError> {
        for (name, actual) in [
            ("tiles_on", self.tiles_on.len()),
            ("tiles_off", self.tiles_off.len()),
        ] {
            if actual != TILE_BLOCK_BYTES {
                return Err(HudError::TileLength {
                    name,
                    expected: TILE_BLOCK_BYTES,
                    actual,
                });
            }
        }
        if self.tiles_fixed.len() != FIXED_TILE_BYTES {
            return Err(HudError::TileLength {
                name: "tiles_fixed",
                expected: FIXED_TILE_BYTES,
                actual: self.tiles_fixed.len(),
            });
        }
        for (table, cells, expected) in [
            ("hp_cells", &self.hp_cells, usize::from(BAR_SEGMENTS)),
            ("ep_cells", &self.ep_cells, usize::from(BAR_SEGMENTS)),
            ("exp_cells", &self.exp_cells, usize::from(EXP_SEGMENTS)),
        ] {
            if cells.len() != expected {
                return Err(HudError::CellCount {
                    table,
                    expected,
                    actual: cells.len(),
                });
            }
            for segment in cells {
                for &index in segment {
                    if index >= TILE_BLOCK_BYTES {
                        return Err(HudError::CellOutOfRange { table, index });
                    }
                }
            }
        }
        Ok(())
    }

    /// The base block for the bars: the character tiles, then the fixed tiles. `character` must be
    /// `CHARACTER_TILE_BYTES` long (the portrait tiles are not decoded yet, so callers pass zeros).
    pub fn base_block(&self, character: &[u8]) -> Result<Vec<u8>, HudError> {
        if character.len() != CHARACTER_TILE_BYTES {
            return Err(HudError::TileLength {
                name: "character",
                expected: CHARACTER_TILE_BYTES,
                actual: character.len(),
            });
        }
        let mut block = Vec::with_capacity(TILE_BLOCK_BYTES);
        block.extend_from_slice(character);
        block.extend_from_slice(&self.tiles_fixed);
        Ok(block)
    }

    /// Composes the 40-tile block for one frame: the HP cells are blanked above the HP count, the
    /// Ki cells take the On, Off, base and blank sources of [`ki_segment_source`], and the experience
    /// cells are blanked above `exp_lit`. `base` is the output of [`HudLayout::base_block`]. The
    /// order (HP, Ki, experience) matches the routine.
    pub fn compose(&self, base: &[u8], bars: &HudBars, exp_lit: u8) -> Vec<u8> {
        let mut block = base.to_vec();
        block.resize(TILE_BLOCK_BYTES, 0);
        for (index, cells) in self.hp_cells.iter().enumerate() {
            let source = hp_segment_source(bars, segment_index(index));
            apply_source(&mut block, cells, source, &self.tiles_on, &self.tiles_off);
        }
        for (index, cells) in self.ep_cells.iter().enumerate() {
            let source = ki_segment_source(bars, segment_index(index));
            apply_source(&mut block, cells, source, &self.tiles_on, &self.tiles_off);
        }
        for (index, cells) in self.exp_cells.iter().enumerate() {
            let source = exp_segment_source(exp_lit, segment_index(index));
            apply_source(&mut block, cells, source, &self.tiles_on, &self.tiles_off);
        }
        block
    }
}

impl HudLayout {
    /// Renders the HUD as RGBA: composes the block ([`HudLayout::base_block`] then
    /// [`HudLayout::compose`]) and draws each [`HUD_RECORDS`] entry as 8bpp row-major 8x8 tiles
    /// coloured by `palette` (the 512-byte global OBJ palette, `assets/hud/palette.bgr555`).
    /// `character` is the 512 character bytes (`assets/hud/tiles_character.bin`).
    ///
    /// # Errors
    /// Fails when `palette` is shorter than [`OBJ_PALETTE_BYTES`], `character` has the wrong length,
    /// or a record's tile is not in the block.
    pub fn render_rgba(
        &self,
        character: &[u8],
        palette: &[u8],
        bars: &HudBars,
        exp_lit: u8,
    ) -> Result<HudImage, HudError> {
        if palette.len() < OBJ_PALETTE_BYTES {
            return Err(HudError::TileLength {
                name: "palette",
                expected: OBJ_PALETTE_BYTES,
                actual: palette.len(),
            });
        }
        let base = self.base_block(character)?;
        let block = self.compose(&base, bars, exp_lit);
        let left = HUD_RECORDS.iter().map(|record| record.x).min().unwrap_or(0);
        let top = HUD_RECORDS.iter().map(|record| record.y).min().unwrap_or(0);
        let right = HUD_RECORDS
            .iter()
            .map(|record| record.x + i32::try_from(record.width).unwrap_or(0))
            .max()
            .unwrap_or(left);
        let bottom = HUD_RECORDS
            .iter()
            .map(|record| record.y + i32::try_from(record.height).unwrap_or(0))
            .max()
            .unwrap_or(top);
        let width = usize::try_from(right - left).unwrap_or(0);
        let height = usize::try_from(bottom - top).unwrap_or(0);
        let mut rgba = vec![0_u8; width * height * 4];
        for record in HUD_RECORDS {
            let start = record
                .block_offset()
                .ok_or(HudError::RecordOutsideBlock { tile: record.tile })?;
            for row in 0..record.height {
                for column in 0..record.width {
                    let tile = (row / 8) * (record.width / 8) + column / 8;
                    let offset = start + tile * TILE_8BPP_BYTES + (row % 8) * 8 + column % 8;
                    let index = *block
                        .get(offset)
                        .ok_or(HudError::PixelOutsideBlock { offset })?;
                    if index == 0 {
                        continue;
                    }
                    let word = palette_word(palette, usize::from(index));
                    let color = gba_color_to_rgba(word);
                    let x = usize::try_from(record.x - left).unwrap_or(0) + column;
                    let y = usize::try_from(record.y - top).unwrap_or(0) + row;
                    let destination = (y * width + x) * 4;
                    if let Some(pixel) = rgba.get_mut(destination..destination + 4) {
                        pixel.copy_from_slice(&color);
                    }
                }
            }
        }
        Ok(HudImage {
            x: left,
            y: top,
            width,
            height,
            rgba,
        })
    }
}

/// The opponent's HP bar (accessor 143; the bar object `0x080195A8`, update `0x08019628`, draw
/// `0x08019658`, `docs/re/hud.md`). Two 32 by 8 8bpp sprites at x 160 and 192, priority 1. The
/// template at `0x087196E0` has every column from the length up to [`OPPONENT_BAR_COLUMNS`] blanked
/// to colour 1 (the four cells of each column, `0x087198E4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpponentBarLayout {
    template: Vec<u8>,
    columns: Vec<[usize; 4]>,
}

/// Columns of the opponent bar: the length is `0..=53`.
pub const OPPONENT_BAR_COLUMNS: u8 = 53;
/// The bar's left edge (OBJ x of the first sprite).
pub const OPPONENT_BAR_X: i32 = 160;
/// The bar's resting y; it slides in from -8 one pixel a frame (`+0x18` += `+0x17`).
pub const OPPONENT_BAR_REST_Y: i8 = 8;
/// The y below which a sliding-out bar is removed.
pub const OPPONENT_BAR_GONE_Y: i8 = -8;
const OPPONENT_BAR_BYTES: usize = 0x200;
const OPPONENT_BAR_WIDTH: usize = 64;
const OPPONENT_BAR_HEIGHT: usize = 8;

#[derive(Deserialize)]
struct OpponentBarJson {
    format: String,
    template_hex: String,
    columns: Vec<[usize; 4]>,
}

impl OpponentBarLayout {
    /// Loads `assets/hud/enemy_bar.json` (written by `tools/extract_enemy_bar.py`).
    ///
    /// # Errors
    /// Fails when the JSON is malformed, has another format, or a cell is outside the template.
    pub fn from_json(json: &str) -> Result<Self, HudError> {
        let parsed: OpponentBarJson = serde_json::from_str(json).map_err(HudError::Json)?;
        if parsed.format != "enemy-bar-1" {
            return Err(HudError::TileLength {
                name: "enemy_bar format",
                expected: 1,
                actual: 0,
            });
        }
        let template = decode_hex(&parsed.template_hex).ok_or(HudError::TileLength {
            name: "enemy_bar template_hex",
            expected: OPPONENT_BAR_BYTES,
            actual: 0,
        })?;
        if template.len() != OPPONENT_BAR_BYTES {
            return Err(HudError::TileLength {
                name: "enemy_bar template",
                expected: OPPONENT_BAR_BYTES,
                actual: template.len(),
            });
        }
        if parsed.columns.len() != usize::from(OPPONENT_BAR_COLUMNS) {
            return Err(HudError::CellCount {
                table: "enemy_bar columns",
                expected: usize::from(OPPONENT_BAR_COLUMNS),
                actual: parsed.columns.len(),
            });
        }
        for &index in parsed.columns.iter().flatten() {
            if index >= OPPONENT_BAR_BYTES {
                return Err(HudError::CellOutOfRange {
                    table: "enemy_bar columns",
                    index,
                });
            }
        }
        Ok(Self {
            template,
            columns: parsed.columns,
        })
    }

    /// The 8bpp tile bytes for a bar of `length` columns (`0x08019658`): the template with every
    /// column from `length` on set to colour 1.
    #[must_use]
    pub fn tiles(&self, length: u8) -> Vec<u8> {
        let mut tiles = self.template.clone();
        for cells in self.columns.iter().skip(usize::from(length)) {
            for &index in cells {
                if let Some(byte) = tiles.get_mut(index) {
                    *byte = 1;
                }
            }
        }
        tiles
    }

    /// The bar as RGBA at its screen position (`y` is the sliding OBJ y). Index 0 is transparent.
    ///
    /// # Errors
    /// Fails when `palette` is shorter than [`OBJ_PALETTE_BYTES`].
    pub fn render_rgba(&self, length: u8, y: i8, palette: &[u8]) -> Result<HudImage, HudError> {
        if palette.len() < OBJ_PALETTE_BYTES {
            return Err(HudError::TileLength {
                name: "palette",
                expected: OBJ_PALETTE_BYTES,
                actual: palette.len(),
            });
        }
        let tiles = self.tiles(length);
        let mut rgba = vec![0_u8; OPPONENT_BAR_WIDTH * OPPONENT_BAR_HEIGHT * 4];
        for row in 0..OPPONENT_BAR_HEIGHT {
            for column in 0..OPPONENT_BAR_WIDTH {
                // Two 32 by 8 sprites of four 8bpp tiles each, one after the other.
                let sprite = column / 32;
                let tile = (column % 32) / 8;
                let offset =
                    sprite * 4 * TILE_8BPP_BYTES + tile * TILE_8BPP_BYTES + row * 8 + column % 8;
                let index = tiles.get(offset).copied().unwrap_or(0);
                if index == 0 {
                    continue;
                }
                let color = gba_color_to_rgba(palette_word(palette, usize::from(index)));
                let destination = (row * OPPONENT_BAR_WIDTH + column) * 4;
                if let Some(pixel) = rgba.get_mut(destination..destination + 4) {
                    pixel.copy_from_slice(&color);
                }
            }
        }
        Ok(HudImage {
            x: OPPONENT_BAR_X,
            y: i32::from(y),
            width: OPPONENT_BAR_WIDTH,
            height: OPPONENT_BAR_HEIGHT,
            rgba,
        })
    }
}

/// The opponent bar's length for a counter (`0x0804F874` with the scale 53 the constructor sets:
/// `53 * (counter >> 10) / counter_max`), clamped to the columns.
#[must_use]
pub fn opponent_bar_length(counter: u32, counter_max: u32) -> u8 {
    if counter_max == 0 {
        return 0;
    }
    let length =
        u64::from(OPPONENT_BAR_COLUMNS) * u64::from(counter >> 10) / u64::from(counter_max);
    u8::try_from(length.min(u64::from(OPPONENT_BAR_COLUMNS))).unwrap_or(OPPONENT_BAR_COLUMNS)
}

/// The bar's slide (`0x08019628`): `y` moves by `speed` each frame; a bar sliding in stops at
/// [`OPPONENT_BAR_REST_Y`], and one sliding out is gone below [`OPPONENT_BAR_GONE_Y`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpponentBarSlide {
    pub y: i8,
    pub speed: i8,
}

impl OpponentBarSlide {
    /// A new bar: above the screen, sliding in (`y` -8, speed 1).
    #[must_use]
    pub const fn sliding_in() -> Self {
        Self { y: -8, speed: 1 }
    }

    /// One frame. Returns false once the bar is gone.
    pub fn step(&mut self) -> bool {
        self.y = self.y.saturating_add(self.speed);
        if self.y < OPPONENT_BAR_GONE_Y {
            return false;
        }
        if self.y > OPPONENT_BAR_REST_Y {
            self.y = OPPONENT_BAR_REST_Y;
            self.speed = 0;
        }
        true
    }

    /// Message 0x13: slide out (speed -1).
    pub fn slide_out(&mut self) {
        self.speed = -1;
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(text.get(index..index + 2)?, 16).ok())
        .collect()
}

fn palette_word(palette: &[u8], index: usize) -> u16 {
    let low = palette.get(index * 2).copied().unwrap_or(0);
    let high = palette.get(index * 2 + 1).copied().unwrap_or(0);
    u16::from_le_bytes([low, high])
}

fn segment_index(index: usize) -> u8 {
    u8::try_from(index).unwrap_or(u8::MAX)
}

fn apply_source(
    block: &mut [u8],
    cells: &[usize],
    source: SegmentSource,
    tiles_on: &[u8],
    tiles_off: &[u8],
) {
    for &index in cells {
        let value = match source {
            SegmentSource::Base => continue,
            SegmentSource::Blank => 1,
            SegmentSource::On => match tiles_on.get(index) {
                Some(&byte) => byte,
                None => continue,
            },
            SegmentSource::Off => match tiles_off.get(index) {
                Some(&byte) => byte,
                None => continue,
            },
        };
        if let Some(slot) = block.get_mut(index) {
            *slot = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BAR_SEGMENTS, CHARACTER_TILE_BYTES, FIXED_TILE_BYTES, GaugeReadings, HudBars, HudLayout,
        OPPONENT_BAR_COLUMNS, OpponentBarLayout, OpponentBarSlide, SegmentSource, TILE_BLOCK_BYTES,
        bar_segments, exp_segment_source, hp_segment_source, ki_segment_source,
        opponent_bar_length,
    };

    #[test]
    fn the_opponent_bar_length_is_53_columns_of_the_counter() {
        assert_eq!(opponent_bar_length(565 << 10, 565), 53);
        assert_eq!(opponent_bar_length(529 << 10, 565), 49);
        assert_eq!(opponent_bar_length(422 << 10, 565), 39);
        assert_eq!(opponent_bar_length(16 << 10, 565), 1);
        assert_eq!(opponent_bar_length(0, 565), 0);
        assert_eq!(opponent_bar_length(10, 0), 0);
    }

    #[test]
    fn the_opponent_bar_slides_in_to_8_and_out_below_minus_8() {
        let mut slide = OpponentBarSlide::sliding_in();
        for _ in 0..16 {
            assert!(slide.step());
        }
        assert_eq!(slide.y, 8, "at rest after 16 frames");
        assert!(slide.step());
        assert_eq!(
            slide,
            OpponentBarSlide { y: 8, speed: 0 },
            "the 17th frame passes 8 and clamps"
        );
        slide.slide_out();
        let frames = (0..40).take_while(|_| slide.step()).count();
        assert_eq!(frames, 16, "8 down to -8, gone on the 17th frame");
    }

    #[test]
    fn the_extracted_opponent_bar_blanks_the_columns_past_its_length() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hud/enemy_bar.json");
        let json = std::fs::read_to_string(path).expect("enemy_bar.json is extracted");
        let layout = OpponentBarLayout::from_json(&json).expect("the bar loads");
        let full = layout.tiles(OPPONENT_BAR_COLUMNS);
        let empty = layout.tiles(0);
        let changed = full.iter().zip(&empty).filter(|(a, b)| a != b).count();
        assert!(changed > 0 && changed <= usize::from(OPPONENT_BAR_COLUMNS) * 4);
        assert_eq!(layout.tiles(10)[..], layout.tiles(10)[..]);
    }

    const SHIPPED_JSON: &str = include_str!("../../../assets/hud/hud.json");
    const SHIPPED_ON: &[u8] = include_bytes!("../../../assets/hud/tiles_on.bin");
    const SHIPPED_OFF: &[u8] = include_bytes!("../../../assets/hud/tiles_off.bin");
    const SHIPPED_FIXED: &[u8] = include_bytes!("../../../assets/hud/tiles_fixed.bin");

    fn readings(hp: u16, max_hp: u16, ki: u16, max_ki: u16) -> GaugeReadings {
        GaugeReadings {
            hp,
            max_hp,
            ki,
            max_ki,
            alt_1e: 0,
            alt_20: 0,
        }
    }

    #[test]
    fn full_and_half_hp_give_41_and_20_segments() {
        assert_eq!(bar_segments(135, 135), BAR_SEGMENTS);
        assert_eq!(bar_segments(67, 135), 20);
        assert_eq!(bar_segments(0, 135), 0);
        assert_eq!(readings(135, 135, 90, 90).bars().hp, 41);
        assert_eq!(readings(67, 135, 90, 90).bars().hp, 20);
    }

    #[test]
    fn zero_maximum_and_overflow_are_clamped() {
        assert_eq!(bar_segments(5, 0), 0);
        assert_eq!(bar_segments(200, 100), BAR_SEGMENTS);
    }

    #[test]
    fn ki_bar_uses_ki_over_ki_maximum() {
        let bars = readings(135, 135, 45, 90).bars();
        assert_eq!(bars.ki, 20);
        assert_eq!(bars.hp, 41);
    }

    #[test]
    fn alternate_gauges_are_clamped_into_the_ki_bar() {
        let bars = GaugeReadings {
            hp: 0,
            max_hp: 100,
            ki: 10,
            max_ki: 100,
            alt_1e: 50,
            alt_20: 80,
        }
        .bars();
        assert_eq!(
            bars,
            HudBars {
                hp: 0,
                ki: 32,
                alt_1e: 32,
                alt_20: 32,
            }
        );
    }

    #[test]
    fn segment_sources_follow_the_runs() {
        let bars = HudBars {
            hp: 20,
            ki: 10,
            alt_1e: 6,
            alt_20: 3,
        };
        assert_eq!(hp_segment_source(&bars, 19), SegmentSource::Base);
        assert_eq!(hp_segment_source(&bars, 20), SegmentSource::Blank);
        assert_eq!(ki_segment_source(&bars, 2), SegmentSource::On);
        assert_eq!(ki_segment_source(&bars, 3), SegmentSource::Off);
        assert_eq!(ki_segment_source(&bars, 6), SegmentSource::Base);
        assert_eq!(ki_segment_source(&bars, 10), SegmentSource::Blank);
        assert_eq!(exp_segment_source(5, 4), SegmentSource::Base);
        assert_eq!(exp_segment_source(5, 5), SegmentSource::Blank);
    }

    #[test]
    fn shipped_layout_loads_and_composes_a_half_hp_block() -> Result<(), super::HudError> {
        let layout = HudLayout::from_json(SHIPPED_JSON, SHIPPED_ON, SHIPPED_OFF, SHIPPED_FIXED)?;
        let base = layout.base_block(&[0; CHARACTER_TILE_BYTES])?;
        assert_eq!(base.len(), TILE_BLOCK_BYTES);
        assert_eq!(base.len() - CHARACTER_TILE_BYTES, FIXED_TILE_BYTES);

        let bars = readings(67, 135, 90, 90).bars();
        let block = layout.compose(&base, &bars, 0);
        let first_blank = layout.hp_cells.get(20).and_then(|cells| cells.first());
        if let Some(&index) = first_blank {
            assert_eq!(block.get(index), Some(&1));
        }
        let first_lit = layout.hp_cells.first().and_then(|cells| cells.first());
        if let Some(&index) = first_lit {
            assert_eq!(block.get(index), base.get(index));
        }
        Ok(())
    }

    #[test]
    fn shipped_cells_stay_inside_the_block() {
        assert!(HudLayout::from_json(SHIPPED_JSON, SHIPPED_ON, SHIPPED_OFF, SHIPPED_FIXED).is_ok());
    }
}

#[cfg(test)]
mod render_tests {
    use super::{BLOCK_FIRST_TILE, GaugeReadings, HUD_RECORDS, HudError, HudLayout, HudRecord};

    const SHIPPED_JSON: &str = include_str!("../../../assets/hud/hud.json");
    const SHIPPED_ON: &[u8] = include_bytes!("../../../assets/hud/tiles_on.bin");
    const SHIPPED_OFF: &[u8] = include_bytes!("../../../assets/hud/tiles_off.bin");
    const SHIPPED_FIXED: &[u8] = include_bytes!("../../../assets/hud/tiles_fixed.bin");
    const SHIPPED_CHARACTER: &[u8] = include_bytes!("../../../assets/hud/tiles_character.bin");
    const SHIPPED_PALETTE: &[u8] = include_bytes!("../../../assets/hud/palette.bgr555");
    /// The emulator's HUD region (x 8..88, y 8..24) at frame 9100: HP 135/135, Ki 90/90.
    const REFERENCE_FULL: &[u8] = include_bytes!("../../../assets/hud/reference_full_hp_ki.rgb");
    /// The same region at frame 9230: HP 135/135, Ki 85/90 (after technique 7's 5 Ki).
    const REFERENCE_KI_85: &[u8] =
        include_bytes!("../../../assets/hud/reference_ki85_frame9230.rgb");

    fn layout() -> Result<HudLayout, HudError> {
        HudLayout::from_json(SHIPPED_JSON, SHIPPED_ON, SHIPPED_OFF, SHIPPED_FIXED)
    }

    /// Compares the rendered opaque pixels with a reference RGB region. Returns the number of
    /// opaque pixels that were compared.
    fn assert_matches_reference(
        image: &super::HudImage,
        reference: &[u8],
    ) -> Result<usize, Box<dyn std::error::Error>> {
        assert_eq!((image.x, image.y), (8, 8));
        assert_eq!((image.width, image.height), (80, 16));
        assert_eq!(reference.len(), 80 * 16 * 3);
        let mut compared = 0;
        for (index, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            assert_eq!(pixel[3], 0xff, "pixel {index} is partly transparent");
            let expected = reference
                .get(index * 3..index * 3 + 3)
                .ok_or("reference is too short")?;
            assert_eq!(
                &pixel[..3],
                expected,
                "pixel {index} differs from the emulator"
            );
            compared += 1;
        }
        Ok(compared)
    }

    #[test]
    fn full_hp_and_ki_match_the_emulator_hud_region() -> Result<(), Box<dyn std::error::Error>> {
        let readings = GaugeReadings {
            hp: 135,
            max_hp: 135,
            ki: 90,
            max_ki: 90,
            alt_1e: 0,
            alt_20: 0,
        };
        let image =
            layout()?.render_rgba(SHIPPED_CHARACTER, SHIPPED_PALETTE, &readings.bars(), 0)?;
        assert_eq!(assert_matches_reference(&image, REFERENCE_FULL)?, 1247);
        Ok(())
    }

    #[test]
    fn ki_85_matches_the_emulator_frame_9230() -> Result<(), Box<dyn std::error::Error>> {
        let readings = GaugeReadings {
            hp: 135,
            max_hp: 135,
            ki: 85,
            max_ki: 90,
            alt_1e: 0,
            alt_20: 0,
        };
        let image =
            layout()?.render_rgba(SHIPPED_CHARACTER, SHIPPED_PALETTE, &readings.bars(), 0)?;
        assert!(assert_matches_reference(&image, REFERENCE_KI_85)? > 1000);
        Ok(())
    }

    #[test]
    fn records_sit_on_the_block_in_order() {
        let offsets: Vec<Option<usize>> = HUD_RECORDS.iter().map(HudRecord::block_offset).collect();
        assert_eq!(offsets, vec![Some(0), Some(512), Some(768)]);
        let before = HudRecord {
            x: 0,
            y: 0,
            width: 8,
            height: 8,
            tile: BLOCK_FIRST_TILE - 1,
        };
        assert_eq!(before.block_offset(), None);
    }

    #[test]
    fn short_palette_is_rejected() -> Result<(), HudError> {
        let readings = GaugeReadings::default();
        let result = layout()?.render_rgba(
            SHIPPED_CHARACTER,
            &SHIPPED_PALETTE[..16],
            &readings.bars(),
            0,
        );
        assert!(matches!(
            result,
            Err(HudError::TileLength {
                name: "palette",
                ..
            })
        ));
        Ok(())
    }
}
