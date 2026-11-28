//! Pure-Rust field renderer: builds a 240x160 RGBA frame for an extracted map from the content
//! bundle and the sprite library, with no emulator capture.
//!
//! What it does
//! - Assembles the map's tile atlas (`ContentBundle::assemble_map_tiles`) into a synthetic VRAM
//!   at character base 0. The atlas holds the index stream's tiles, then frame 0 of each shared
//!   tile set at its destination tile (`docs/re/map-layers.md` section 8). Cells that lie off the
//!   map use a zero tile.
//! - Treats components 0 to 3 as the four background layers. A resource-grid layer is placed by the
//!   camera. A tilemap-controller layer is cleared once by the original and never written, so it
//!   is drawn as tile 0 everywhere and does not move with the camera. Each layer's BG control
//!   word comes from the `FieldSetup`; it supplies the priority, the 8bpp flag, and the screenblock.
//! - Places each layer in grid space from the camera: `anchor + layer_scroll(camera) -
//!   layer_scroll(reference camera)`, with the measured parallax factors from `field_camera`.
//!   Every frame the layer's 32x32 screenblock is refilled from the grid through
//!   `compose_resource_grid_window`, as a ring of grid tiles around that position. The BG scroll
//!   register is the position modulo 256, which is the wrap of a 32x32 map.
//! - Composes the layers with `gba_render::compose_gba_frame`, so priority order, the BG palette
//!   backdrop (entry 0), and transparency all follow the GBA rules. OBJ is disabled in DISPCNT.
//! - Draws one sprite frame on top, using the OBJ palette with index 0 transparent. The anchor
//!   point is shifted by the frame's descriptor offset (bytes +4 and +5, signed).
//!
//! What is approximate or missing
//! - The control words come from `FieldSetup::from_bundle`: ROM table `dword_80716D8` (extracted
//!   as `bg_control_table`), indexed by the descriptor's `+0x3c` word, plus the descriptor's bytes
//!   +4 to +7 (`docs/re/map-layers.md`). For map (1,1,1), that gives the control words measured on
//!   a captured frame (`0x1c82`, `0x1d83`, `0x1e83`, `0x1f83`).
//! - Only map (1,1,1) has measured grid anchors and a reference camera (32,72)
//!   (`FieldSetup::measured`, from `docs/notes/HANDOFF.md`, `IDA_ACTOR_TRACE.md`,
//!   `ACTOR_MAP_LINK_TRACE.md`). `from_bundle` anchors every layer at grid (0,0) with the reference
//!   camera at (0,0). That is not recovered from the data.
//! - The anchors are `8 * window tile + scroll` from the captured screenblocks, using the first
//!   exact window match. BG1 and BG3 match repeated windows (`HANDOFF.md`), so their anchors may
//!   be off by a repeat. BG0 and BG2 were not checked for uniqueness.
//! - Shared tile sets are drawn at frame 0 only: the animation (`FUN_08009cc2`) is not run.
//! - The renderer does not reproduce the original's window streaming state, its repeated-window
//!   handling, or its map-edge rules. Cells beyond the grid edge draw as transparent.
//! - The sprite pass ignores OAM priority, flips, affine transforms, and the second offset pair
//!   (bytes +8 and +9). It draws above all background layers.
//! - Camera positions are whole pixels. Callers convert with `FieldCamera::pixels`.

use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::content::{AreaMap, ComponentMapError, ContentBundle};
use crate::field_camera::layer_scroll;
use crate::gba::{FRAME_HEIGHT, FRAME_WIDTH, gba_color_to_rgba};
use crate::gba_render::{
    TextBackgroundRegisters, TextComposeError, TextDisplayRegisters, compose_gba_frame,
};
use crate::png::{PngDecodeError, decode_indexed_png};
use crate::tile_assembler::{TILE_BYTES, TileAssemblyError};

const VRAM_BYTES: usize = 0x18000;
const SCREENBLOCK_BYTES: usize = 0x800;
const SCREENBLOCK_SIDE: i32 = 32;
const OAM_BYTES: usize = 0x400;
const PALETTE_BYTES: usize = 0x200;
const TILE_LIMIT: usize = 1024;
const MAP_WRAP_PIXELS: i32 = 256;
/// BG0 to BG3 enabled, text mode 0, OBJ disabled.
const DISPLAY_CONTROL_BACKGROUNDS_ONLY: u16 = 0x0f00;
const BG_8BPP_BIT: u16 = 0x0080;
const DESCRIPTOR_BYTES: usize = 20;

/// A map's identity in the content bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapKey {
    pub group: u8,
    pub area_id: u8,
    pub selector: u8,
}

/// The area the game enters first; the only one with a measured `FieldSetup`.
pub const FIELD_ENTRY_MAP: MapKey = MapKey {
    group: 1,
    area_id: 1,
    selector: 1,
};

/// One background layer: its BG control word and where its grid starts on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerSetup {
    /// BG control word: priority in bits 0-1, 8bpp in bit 7, screenblock in bits 8-12.
    pub control: u16,
    /// Grid pixel `(x, y)` that sits at the screen origin when the camera is at
    /// `FieldSetup::reference_camera`.
    pub anchor: (i32, i32),
}

/// How a map's four background layers are set up, independent of the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldSetup {
    pub reference_camera: (i32, i32),
    pub layers: [LayerSetup; 4],
}

impl FieldSetup {
    /// The setup for `key` from the content bundle. Each layer's control word is the BG control
    /// table entry for the map's render mode, plus that layer's descriptor offset (16-bit wrapping,
    /// as the original's `ldrh`/`strh` pair does). The anchors and the reference camera are not in
    /// the data, so every layer is anchored at grid (0, 0) with the reference camera at (0, 0).
    ///
    /// # Errors
    /// Fails if the bundle has no such map, no BG control table, or no table entry for the map's
    /// render mode (or no offsets recorded for it).
    pub fn from_bundle(bundle: &ContentBundle, key: MapKey) -> Result<Self, FieldViewError> {
        let map = bundle
            .map(key.group, key.area_id, key.selector)
            .ok_or(FieldViewError::MissingMap(key))?;
        let table = bundle
            .manifest
            .bg_control_table
            .as_ref()
            .ok_or(FieldViewError::MissingBgControl(key))?;
        let descriptor = &map.descriptor;
        let index = descriptor
            .bg_control_table_index
            .ok_or(FieldViewError::MissingBgControl(key))?;
        let entry = table
            .entries
            .get(index)
            .ok_or(FieldViewError::MissingBgControl(key))?;
        let offsets = descriptor
            .bg_control_offsets
            .ok_or(FieldViewError::MissingBgControl(key))?;
        Ok(Self {
            reference_camera: (0, 0),
            layers: std::array::from_fn(|layer| LayerSetup {
                control: entry[layer].wrapping_add(u16::from(offsets[layer])),
                anchor: (0, 0),
            }),
        })
    }

    /// The measured setup for `key`, or `None` for maps whose setup has not been recovered.
    #[must_use]
    pub fn measured(key: MapKey) -> Option<Self> {
        (key == FIELD_ENTRY_MAP).then_some(Self {
            reference_camera: (32, 72),
            layers: [
                LayerSetup {
                    control: 0x1c82,
                    anchor: (56, 96),
                },
                LayerSetup {
                    control: 0x1d83,
                    anchor: (184, 72),
                },
                LayerSetup {
                    control: 0x1e83,
                    anchor: (268, 256),
                },
                LayerSetup {
                    control: 0x1f83,
                    anchor: (382, 152),
                },
            ],
        })
    }
}

/// An animation frame decoded from `assets/sprites`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpriteFrame {
    pub width: usize,
    pub height: usize,
    /// OBJ palette indexes, row-major. Index 0 is transparent.
    pub pixels: Vec<u8>,
    /// Descriptor drawing offset (bytes +4 and +5), added to the anchor.
    pub offset: (i32, i32),
}

/// A sprite frame placed on screen. `x` and `y` are the anchor, before the frame's offset.
#[derive(Clone, Copy, Debug)]
pub struct SpritePlacement<'a> {
    pub frame: &'a SpriteFrame,
    pub x: i32,
    pub y: i32,
}

type SpriteFrameCache = std::sync::RwLock<
    std::collections::HashMap<(usize, usize, usize, usize), Option<SpriteFrame>>,
>;

/// The sprite manifest under `assets/sprites`, with frame pixels decoded on first use and cached in RAM.
pub struct SpriteLibrary {
    root: PathBuf,
    profiles: Vec<ProfileRecord>,
    cache: SpriteFrameCache,
}

#[derive(Deserialize)]
struct SpriteManifest {
    profiles: Vec<ProfileRecord>,
}

#[derive(Deserialize)]
struct ProfileRecord {
    animations: Vec<AnimationRecord>,
    #[serde(default)]
    palette_remap: Option<Vec<u8>>,
}

#[derive(Deserialize)]
struct AnimationRecord {
    slot: usize,
    directions: Vec<[Option<FrameRecord>; 4]>,
}

#[derive(Deserialize)]
struct FrameRecord {
    descriptor_bytes: String,
    file: PathBuf,
    width: usize,
    height: usize,
}

/// Why a field frame or sprite could not be built.
#[derive(Debug)]
pub enum FieldViewError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Png(PngDecodeError),
    Component(ComponentMapError),
    Tiles(TileAssemblyError),
    Compose(TextComposeError),
    MissingMap(MapKey),
    MissingBgControl(MapKey),
    MissingPalette(&'static str),
    UnsupportedLayer {
        layer: usize,
        reason: &'static str,
    },
    TileOutOfRange {
        layer: usize,
        tile: u16,
        count: usize,
    },
    TooManyTiles(usize),
    UnknownProfile(usize),
    SpriteSize {
        expected: (usize, usize),
        actual: (u32, u32),
    },
    MalformedSprite(&'static str),
    FrameSize(usize),
}

impl Display for FieldViewError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "field view I/O error: {error}"),
            Self::Json(error) => write!(formatter, "invalid sprite manifest: {error}"),
            Self::Png(error) => write!(formatter, "sprite frame: {error}"),
            Self::Component(error) => write!(formatter, "map component: {error}"),
            Self::Tiles(error) => write!(formatter, "map tiles: {error}"),
            Self::Compose(error) => write!(formatter, "frame composition: {error}"),
            Self::MissingMap(key) => write!(
                formatter,
                "content bundle has no map ({}, {}, {})",
                key.group, key.area_id, key.selector
            ),
            Self::MissingBgControl(key) => write!(
                formatter,
                "map ({}, {}, {}) has no BG control table entry",
                key.group, key.area_id, key.selector
            ),
            Self::MissingPalette(which) => {
                write!(formatter, "content bundle has no {which} palette")
            }
            Self::UnsupportedLayer { layer, reason } => {
                write!(formatter, "BG{layer} setup is not supported: {reason}")
            }
            Self::TileOutOfRange { layer, tile, count } => write!(
                formatter,
                "BG{layer} references tile {tile}, but the atlas has {count}"
            ),
            Self::TooManyTiles(count) => {
                write!(
                    formatter,
                    "{count} atlas tiles leave no room for a blank tile"
                )
            }
            Self::UnknownProfile(profile) => {
                write!(formatter, "sprite profile {profile} is missing")
            }
            Self::SpriteSize { expected, actual } => write!(
                formatter,
                "sprite frame is {}x{}; the manifest says {}x{}",
                actual.0, actual.1, expected.0, expected.1
            ),
            Self::MalformedSprite(reason) => write!(formatter, "malformed sprite data: {reason}"),
            Self::FrameSize(size) => write!(
                formatter,
                "RGBA frame has {size} bytes; {} required",
                FRAME_WIDTH * FRAME_HEIGHT * 4
            ),
        }
    }
}

impl Error for FieldViewError {}

impl From<std::io::Error> for FieldViewError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for FieldViewError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<PngDecodeError> for FieldViewError {
    fn from(error: PngDecodeError) -> Self {
        Self::Png(error)
    }
}

impl From<ComponentMapError> for FieldViewError {
    fn from(error: ComponentMapError) -> Self {
        Self::Component(error)
    }
}

impl From<TileAssemblyError> for FieldViewError {
    fn from(error: TileAssemblyError) -> Self {
        Self::Tiles(error)
    }
}

impl From<TextComposeError> for FieldViewError {
    fn from(error: TextComposeError) -> Self {
        Self::Compose(error)
    }
}

impl SpriteLibrary {
    /// Reads `sprites.json` from an asset directory. Frame PNGs are read by [`Self::frame`].
    ///
    /// # Errors
    /// Fails if the manifest cannot be read or parsed.
    pub fn load(root: &Path) -> Result<Self, FieldViewError> {
        let manifest: SpriteManifest =
            serde_json::from_slice(&fs::read(root.join("sprites.json"))?)?;
        Ok(Self {
            root: root.to_path_buf(),
            profiles: manifest.profiles,
            cache: std::sync::RwLock::new(std::collections::HashMap::new()),
        })
    }

    #[must_use]
    pub fn profile_count(&self) -> usize {
        self.profiles.len()
    }

    /// Returns the first animation slot that has at least one frame for `profile` (used as a
    /// fallback when an actor such as King Yemma has no slot-0 idle animation).
    #[must_use]
    pub fn first_slot(&self, profile: usize) -> Option<usize> {
        let record = self.profiles.get(profile)?;
        record
            .animations
            .iter()
            .find(|anim| {
                anim.directions
                    .iter()
                    .any(|dirs| dirs.iter().any(Option::is_some))
            })
            .map(|anim| anim.slot)
    }

    /// Decodes one animation frame. Slot 0 is idle and slot 1 is walk. Profile indexes are
    /// positions in `sprites.json`; the player's profile is 107.
    ///
    /// # Errors
    /// Fails for an unknown profile, a frame file that cannot be read or decoded, or a frame whose
    /// size disagrees with the manifest. A slot, direction, or frame that the original does not
    /// have returns `Ok(None)`.
    pub fn frame(
        &self,
        profile: usize,
        slot: usize,
        direction: usize,
        frame: usize,
    ) -> Result<Option<SpriteFrame>, FieldViewError> {
        let cache_key = (profile, slot, direction, frame);
        if let Ok(guard) = self.cache.read()
            && let Some(cached) = guard.get(&cache_key)
        {
            return Ok(cached.clone());
        }
        let record = self
            .profiles
            .get(profile)
            .ok_or(FieldViewError::UnknownProfile(profile))?;
        let Some(animation) = record
            .animations
            .iter()
            .find(|animation| animation.slot == slot)
        else {
            if let Ok(mut guard) = self.cache.write() {
                guard.insert(cache_key, None);
            }
            return Ok(None);
        };
        // In `sprites.json`, the outer vec holds animation keyframes (e.g. 2 idle / 4 walk)
        // and each inner vec holds the 4 facing directions (0=Down, 1=Up, 2=Left, 3=Right).
        let Some(entry) = animation
            .directions
            .get(frame)
            .and_then(|dirs| dirs.get(direction))
            .and_then(Option::as_ref)
        else {
            if let Ok(mut guard) = self.cache.write() {
                guard.insert(cache_key, None);
            }
            return Ok(None);
        };
        let descriptor = parse_hex(&entry.descriptor_bytes)?;
        let [_, _, _, _, offset_x, offset_y, ..] = descriptor.as_slice() else {
            return Err(FieldViewError::MalformedSprite("descriptor is too short"));
        };
        let png = decode_indexed_png(&fs::read(self.root.join(&entry.file))?)?;
        let actual = (png.width, png.height);
        if actual != (entry.width as u32, entry.height as u32) {
            return Err(FieldViewError::SpriteSize {
                expected: (entry.width, entry.height),
                actual,
            });
        }
        let h_flip = descriptor.get(15).is_some_and(|&b| (b & 0x10) != 0);
        let mut pixels = png.pixels;
        if let Some(remap) = record.palette_remap.as_deref()
            && remap.len() >= 256
        {
            for pixel in &mut pixels {
                if *pixel != 0 {
                    *pixel = remap[usize::from(*pixel)];
                }
            }
        }
        if h_flip && entry.width > 0 {
            for row in pixels.chunks_exact_mut(entry.width) {
                row.reverse();
            }
        }
        let sprite = SpriteFrame {
            width: entry.width,
            height: entry.height,
            pixels,
            offset: (i32::from(*offset_x as i8), i32::from(*offset_y as i8)),
        };
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(cache_key, Some(sprite.clone()));
        }
        Ok(Some(sprite))
    }
}

fn parse_hex(text: &str) -> Result<Vec<u8>, FieldViewError> {
    if text.len() != DESCRIPTOR_BYTES * 2 {
        return Err(FieldViewError::MalformedSprite(
            "descriptor hex has the wrong length",
        ));
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok())
                .ok_or(FieldViewError::MalformedSprite("descriptor hex"))
        })
        .collect()
}

/// Draws `placement` onto an RGBA frame using the OBJ palette. Pixels off the frame are clipped,
/// and index 0 leaves the background untouched.
///
/// # Errors
/// Fails if the frame is not 240x160 RGBA, the palette is shorter than 512 bytes, or the sprite's
/// pixel count does not match its size.
/// Draws one sprite frame into an arbitrary `width x height` RGBA buffer (for PC widescreen
/// or native GBA framing).
///
/// # Errors
/// Fails when `rgba` does not match `width * height * 4`, `obj_palette` is too short, or the
/// sprite pixel count is malformed.
pub fn draw_sprite_in_viewport(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    obj_palette: &[u8],
    placement: SpritePlacement<'_>,
) -> Result<(), FieldViewError> {
    if rgba.len() != width * height * 4 {
        return Err(FieldViewError::FrameSize(rgba.len()));
    }
    if obj_palette.len() < PALETTE_BYTES {
        return Err(FieldViewError::MissingPalette("OBJ"));
    }
    let frame = placement.frame;
    if frame.pixels.len() != frame.width * frame.height {
        return Err(FieldViewError::MalformedSprite("pixel count"));
    }
    let left = placement.x + frame.offset.0;
    let top = placement.y + frame.offset.1;
    for row in 0..frame.height {
        let y = top + row as i32;
        if !(0..height as i32).contains(&y) {
            continue;
        }
        for column in 0..frame.width {
            let x = left + column as i32;
            if !(0..width as i32).contains(&x) {
                continue;
            }
            let index = frame.pixels[row * frame.width + column];
            if index == 0 {
                continue;
            }
            let offset = usize::from(index) * 2;
            let Some(word) = obj_palette.get(offset..offset + 2) else {
                continue;
            };
            let color = gba_color_to_rgba(u16::from_le_bytes([word[0], word[1]]));
            let destination = (y as usize * width + x as usize) * 4;
            rgba[destination..destination + 4].copy_from_slice(&color);
        }
    }
    Ok(())
}

/// Renders visible dynamic map layer overlays (`map.descriptor.layers` + `resources["layer_data"]`,
/// such as closed/open treasure chests, dynamic doors, switches, and props) into an arbitrary
/// `viewport`-sized RGBA buffer using `obj_palette`.
pub fn draw_map_layer_overlays_in_viewport(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    bundle: &ContentBundle,
    key: MapKey,
    camera: (i32, i32),
    obj_palette: &[u8],
    visible_layers: &[bool],
) {
    draw_map_layer_overlays_in_viewport_positioned(
        rgba,
        width,
        height,
        bundle,
        key,
        camera,
        obj_palette,
        visible_layers,
        &[],
    );
}

/// Draws active dynamic map-layer overlays using live `layer_positions` (for moving props such as
/// Flying Nimbus in `(2, 8, 1)` driven by `ObjectCommand` accessor 102), falling back to static
/// `layer.rect_words[0..2]`.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_layer_overlays_in_viewport_positioned(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    bundle: &ContentBundle,
    key: MapKey,
    camera: (i32, i32),
    obj_palette: &[u8],
    visible_layers: &[bool],
    layer_positions: &[Option<(i32, i32)>],
) {
    if rgba.len() != width * height * 4 || obj_palette.len() < PALETTE_BYTES {
        return;
    }
    let Some(map) = bundle.map(key.group, key.area_id, key.selector) else {
        return;
    };
    if map.descriptor.layers.is_empty() {
        return;
    }
    let Some(layer_res) = map.descriptor.resources.get("layer_data") else {
        return;
    };
    let Some(layer_data) = bundle.resource(layer_res.address) else {
        return;
    };
    let vw = i32::try_from(width).unwrap_or(0);
    let vh = i32::try_from(height).unwrap_or(0);
    for (idx, layer) in map.descriptor.layers.iter().enumerate() {
        if !visible_layers.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let x0 = layer.rect_words[0] as i32;
        let y0 = layer.rect_words[1] as i32;
        let x1 = layer.rect_words[2] as i32;
        let y1 = layer.rect_words[3] as i32;
        let lw = (x1 - x0).max(0) as usize;
        let lh = (y1 - y0).max(0) as usize;
        if lw < 8 || lh < 8 || !lw.is_multiple_of(8) || !lh.is_multiple_of(8) {
            continue;
        }
        let (draw_x, draw_y) = layer_positions
            .get(idx)
            .copied()
            .flatten()
            .unwrap_or((x0, y0));
        let sx0 = draw_x - camera.0;
        let sy0 = draw_y - camera.1;
        if sx0 + lw as i32 <= 0 || sy0 + lh as i32 <= 0 || sx0 >= vw || sy0 >= vh {
            continue;
        }
        let tw = lw / 8;
        let th = lh / 8;
        let base_byte = usize::from(layer.tile_offset) * 32;
        let needed = tw * th * TILE_BYTES;
        if base_byte + needed > layer_data.len() {
            continue;
        }
        let mut cursor = base_byte;
        for ty in 0..th {
            for tx in 0..tw {
                for py in 0..8usize {
                    let sy = sy0 + (ty * 8 + py) as i32;
                    if !(0..vh).contains(&sy) {
                        cursor += 8;
                        continue;
                    }
                    for px in 0..8usize {
                        let color_idx = layer_data[cursor];
                        cursor += 1;
                        if color_idx == 0 {
                            continue;
                        }
                        let sx = sx0 + (tx * 8 + px) as i32;
                        if !(0..vw).contains(&sx) {
                            continue;
                        }
                        let pal_off = usize::from(color_idx) * 2;
                        let Some(word) = obj_palette.get(pal_off..pal_off + 2) else {
                            continue;
                        };
                        let color = gba_color_to_rgba(u16::from_le_bytes([word[0], word[1]]));
                        let dst = (sy as usize * width + sx as usize) * 4;
                        rgba[dst..dst + 4].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

pub fn draw_sprite(
    rgba: &mut [u8],
    obj_palette: &[u8],
    placement: SpritePlacement<'_>,
) -> Result<(), FieldViewError> {
    draw_sprite_in_viewport(rgba, FRAME_WIDTH, FRAME_HEIGHT, obj_palette, placement)
}

/// Renders one field frame of `key` at `camera` directly into a full PC widescreen (or custom)
/// [`crate::field_camera::FieldViewport`] RGBA buffer without clipping to the 240x160 GBA screen.
///
/// # Errors
/// Fails when the map, palettes, tile atlas, or layer grids cannot be loaded.
pub fn render_field_frame_viewport(
    bundle: &ContentBundle,
    key: MapKey,
    setup: &FieldSetup,
    camera: (i32, i32),
    viewport: crate::field_camera::FieldViewport,
) -> Result<Vec<u8>, FieldViewError> {
    render_field_frame_viewport_masked(bundle, key, setup, camera, viewport, 0b1111)
}

/// Renders one field frame into `viewport` honoring GBA DISPCNT BG layer visibility (`visible_mask`
/// bits `0..4`, controlled by script accessors `37` ShowBgLayer and `38` HideBgLayer).
///
/// # Errors
/// Fails when the map, palettes, tile atlas, or layer grids cannot be loaded.
/// Projects a World Map `(0, 50, 1)` ground point `(wx, wy)` onto the 2.5D perspective viewport
/// centered on `(focus_x, focus_y)`. Returns `Some((sx, sy, inv_depth))` when visible below the
/// sky horizon (`sy >= horizon_y`), where `inv_depth` is `1.0` at the player's ground anchor.
pub fn world_map_project_25d(
    wx: i32,
    wy: i32,
    focus_x: i32,
    focus_y: i32,
    vw: usize,
    vh: usize,
) -> Option<(i32, i32, f32)> {
    let horizon_f = (vh as f32) * 0.30;
    let anchor_sy = (vh as f32) * 0.64;
    let k = (anchor_sy - horizon_f + 22.0) * 1.15;
    let dy_world = (focus_y - wy) as f32;
    // Invert: dy_world = (anchor_sy - sy) * ((anchor_sy - horizon_f + 22) / (sy - horizon_f + 22)) * 1.15
    // Let u = sy - horizon_f + 22, u_a = anchor_sy - horizon_f + 22:
    //   dy_world = (u_a - u) * (u_a / u) * 1.15  =>  u * (dy_world + 1.15 * u_a) = 1.15 * u_a^2
    let u_a = anchor_sy - horizon_f + 22.0;
    let denom = dy_world + k;
    if denom <= 8.0 {
        return None;
    }
    let u = (k * u_a) / denom;
    let sy_f = horizon_f - 22.0 + u;
    if sy_f < horizon_f - 2.0 || sy_f > (vh as f32) + 24.0 {
        return None;
    }
    let depth = u_a / u.max(1.0);
    let sx_f = (vw as f32) * 0.5 + ((wx - focus_x) as f32) / depth;
    Some((sx_f.round() as i32, sy_f.round() as i32, 1.0 / depth))
}

/// Renders (and caches once in memory) a downsampled RGBA terrain thumbnail of Earth `(0, 50, 1)`
/// from `world_map_ground.bin` for the World Map Capsule Corp radar minimap (zero per-frame alloc).
pub fn render_world_map_minimap_rgba(
    bundle: &ContentBundle,
    key: MapKey,
    width: usize,
    height: usize,
) -> Option<&'static [u8]> {
    static CACHED: std::sync::OnceLock<Option<(usize, usize, Vec<u8>)>> =
        std::sync::OnceLock::new();
    let entry = CACHED.get_or_init(|| {
        let grid = bundle.world_map_ground()?;
        let map = bundle.map(key.group, key.area_id, key.selector)?;
        let bg_palette = bundle.bg_palette()?;
        let atlas = bundle.assemble_map_tiles_cached(map).ok()?;
        let mut out = vec![0u8; width * height * 4];
        for ry in 0..height {
            let wy = (ry * 2560 / height.max(1)).min(2559);
            let ty = wy >> 3;
            let py = wy & 7;
            for rx in 0..width {
                let wx = (rx * 3584 / width.max(1)).min(3583);
                let tx = wx >> 3;
                let px = wx & 7;
                let tile_idx = usize::from(grid[ty * 448 + tx]);
                let pal_idx = usize::from(
                    atlas
                        .bytes
                        .get((tile_idx << 6) + (py << 3) + px)
                        .copied()
                        .unwrap_or(0),
                );
                let off = pal_idx * 2;
                let c = if off + 2 <= bg_palette.len() {
                    gba_color_to_rgba(u16::from_le_bytes([bg_palette[off], bg_palette[off + 1]]))
                } else {
                    [24, 68, 128, 255]
                };
                let dst = (ry * width + rx) * 4;
                out[dst] = ((u16::from(c[0]) * 204 + 10 * 52) >> 8) as u8;
                out[dst + 1] = ((u16::from(c[1]) * 204 + 22 * 52) >> 8) as u8;
                out[dst + 2] = ((u16::from(c[2]) * 204 + 44 * 52) >> 8) as u8;
                out[dst + 3] = 255;
            }
        }
        Some((width, height, out))
    });
    entry
        .as_ref()
        .filter(|(w, h, _)| *w == width && *h == height)
        .map(|(_, _, bytes)| bytes.as_slice())
}

pub fn render_field_frame_viewport_masked(
    bundle: &ContentBundle,
    key: MapKey,
    setup: &FieldSetup,
    camera: (i32, i32),
    viewport: crate::field_camera::FieldViewport,
    visible_mask: u8,
) -> Result<Vec<u8>, FieldViewError> {
    let map = bundle
        .map(key.group, key.area_id, key.selector)
        .ok_or(FieldViewError::MissingMap(key))?;
    let bg_palette = bundle
        .bg_palette()
        .ok_or(FieldViewError::MissingPalette("BG"))?;
    let atlas = bundle.assemble_map_tiles_cached(map)?;
    let atlas_tiles = atlas.bytes.len() / TILE_BYTES;

    let vw = usize::try_from(viewport.width)
        .unwrap_or(FRAME_WIDTH)
        .max(1);
    let vh = usize::try_from(viewport.height)
        .unwrap_or(FRAME_HEIGHT)
        .max(1);
    // GBA palette[0] is often magenta transparency key; use deep black for void outside map bounds.
    let backdrop = [0, 0, 0, 255];
    let mut rgba = vec![0u8; vw * vh * 4];
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&backdrop);
    }

    // World Map (0, 50, 1): TRUE 2.5D Perspective Horizon & DBZ Daylight Sky (`BUG-0040`).
    // Top 30% renders a serene cerulean DBZ sky gradient + soft horizon cloud bank; bottom 70%
    // projects the 448x320 (3584x2560 px) Earth surface from `comp 2` (`0x082AC500`) in smooth
    // 2.5D perspective with bilinear sampling and atmospheric horizon fog (zero 1990s pixel shimmer).
    if key.group == crate::world_map::WORLD_MAP_GROUP
        && key.area_id == crate::world_map::WORLD_MAP_AREA_ID
        && let Some(grid) = bundle.world_map_ground()
    {
        const GRID_W: usize = 448;
        const GRID_H: usize = 320;
        const WORLD_W: i32 = (GRID_W * 8) as i32;
        const WORLD_H: i32 = (GRID_H * 8) as i32;
        const OCEAN_OUTSIDE: [u8; 4] = [32, 88, 156, 255];

        let mut pal_rgba = [OCEAN_OUTSIDE; 256];
        for (i, slot) in pal_rgba.iter_mut().enumerate() {
            let off = i * 2;
            if off + 2 <= bg_palette.len() {
                *slot = gba_color_to_rgba(u16::from_le_bytes([
                    bg_palette[off],
                    bg_palette[off + 1],
                ]));
            }
        }

        let atlas_bytes = atlas.bytes.as_slice();
        let horizon_y = (vh * 30 / 100).max(16);
        let horizon_f = horizon_y as f32;
        let anchor_sy = (vh as f32) * 0.64;
        let u_a = anchor_sy - horizon_f + 22.0;
        let focus_x = (camera.0 + (vw as i32) / 2) as f32;
        let focus_y = (camera.1 + (vh as i32) / 2) as f32;
        let half_w = (vw as f32) * 0.5;

        // 1. Sky dome (`0..horizon_y`): rich DBZ cerulean zenith fading into sunlit horizon cyan
        //    plus a soft distant horizon cloud band right along the rim.
        let sky_h = horizon_y.max(1) as f32;
        for sy in 0..horizon_y {
            let t = (sy as f32) / sky_h; // 0.0 at zenith -> 1.0 at horizon
            let sky_r = (36.0 + t * 136.0) as u8;
            let sky_g = (112.0 + t * 116.0) as u8;
            let sky_b = (212.0 + t * 42.0) as u8;
            let out_row = &mut rgba[sy * vw * 4..(sy + 1) * vw * 4];
            let cloud_band = if sy + 14 >= horizon_y {
                (14 - (horizon_y - sy)) as i32 // 0..14 near horizon
            } else {
                0
            };
            for sx in 0..vw {
                let mut r = sky_r;
                let mut g = sky_g;
                let mut b = sky_b;
                if cloud_band > 0 {
                    // Gentle parallax distant cloud bank silhouette along the horizon
                    let wx_sky = (sx as i32 + (camera.0 >> 3)).rem_euclid(160);
                    let ridge = 5 + ((wx_sky * 3 / 16) % 5) + (((wx_sky + 37) / 24) % 4);
                    if cloud_band >= 14 - ridge {
                        let mix = ((cloud_band - (14 - ridge)).min(6) * 28) as u16;
                        r = ((u16::from(r) * (256 - mix) + 244 * mix) >> 8) as u8;
                        g = ((u16::from(g) * (256 - mix) + 250 * mix) >> 8) as u8;
                        b = ((u16::from(b) * (256 - mix) + 255 * mix) >> 8) as u8;
                    }
                }
                let dst = sx * 4;
                out_row[dst] = r;
                out_row[dst + 1] = g;
                out_row[dst + 2] = b;
                out_row[dst + 3] = 255;
            }
        }

        // 2. 2.5D Perspective Earth Plane (`horizon_y..vh`) with fixed-point horizontal stepping,
        //    gentle 2-tap horizontal anti-shimmer, and smooth atmospheric horizon fog.
        for sy in horizon_y..vh {
            let u = (sy as f32) - horizon_f + 22.0;
            let depth = u_a / u;
            let wy_f = focus_y - (anchor_sy - (sy as f32)) * depth * 1.15;
            let wy = wy_f.floor() as i32;
            let step_x_fp = (depth * 256.0) as i32;
            let mut wx_fp = ((focus_x - half_w * depth) * 256.0) as i32;

            // Smooth atmospheric horizon fog: 88% sky mist right at horizon -> 8% crisp daylight haze
            // in the foreground so distant tiles blend smoothly into the sky without eye strain.
            let dist_from_horizon = ((sy - horizon_y) as f32 / (vh - horizon_y).max(1) as f32).clamp(0.0, 1.0);
            let fog_f = (1.0 - dist_from_horizon).powf(2.4) * 0.82 + 0.08;
            let fog_w = (fog_f * 256.0) as u32;
            let inv_fog = 256 - fog_w;

            let out_row = &mut rgba[sy * vw * 4..(sy + 1) * vw * 4];
            if !(0..WORLD_H).contains(&wy) {
                let r = ((u32::from(OCEAN_OUTSIDE[0]) * inv_fog + 168 * fog_w) >> 8) as u8;
                let g = ((u32::from(OCEAN_OUTSIDE[1]) * inv_fog + 222 * fog_w) >> 8) as u8;
                let b = ((u32::from(OCEAN_OUTSIDE[2]) * inv_fog + 252 * fog_w) >> 8) as u8;
                for px in out_row.as_chunks_mut::<4>().0 {
                    *px = [r, g, b, 255];
                }
                continue;
            }

            let ty = (wy as usize) >> 3;
            let py = ((wy as usize) & 7) << 3;
            let row_base = ty * GRID_W;
            for sx in 0..vw {
                let wx0 = wx_fp >> 8;
                let frac = (wx_fp & 0xFF) as u32;
                wx_fp += step_x_fp;

                let c0 = if (0..WORLD_W).contains(&wx0) {
                    let tx = (wx0 as usize) >> 3;
                    let px = (wx0 as usize) & 7;
                    let tile_idx = usize::from(grid[row_base + tx]);
                    pal_rgba[usize::from(
                        atlas_bytes.get((tile_idx << 6) + py + px).copied().unwrap_or(0),
                    )]
                } else {
                    OCEAN_OUTSIDE
                };
                let wx1 = wx0 + 1;
                let c1 = if (0..WORLD_W).contains(&wx1) {
                    let tx = (wx1 as usize) >> 3;
                    let px = (wx1 as usize) & 7;
                    let tile_idx = usize::from(grid[row_base + tx]);
                    pal_rgba[usize::from(
                        atlas_bytes.get((tile_idx << 6) + py + px).copied().unwrap_or(0),
                    )]
                } else {
                    OCEAN_OUTSIDE
                };
                let inv_f = 256 - frac;
                let br = (u32::from(c0[0]) * inv_f + u32::from(c1[0]) * frac) >> 8;
                let bg = (u32::from(c0[1]) * inv_f + u32::from(c1[1]) * frac) >> 8;
                let bb = (u32::from(c0[2]) * inv_f + u32::from(c1[2]) * frac) >> 8;

                let dst = sx * 4;
                out_row[dst] = ((br * inv_fog + 168 * fog_w) >> 8) as u8;
                out_row[dst + 1] = ((bg * inv_fog + 222 * fog_w) >> 8) as u8;
                out_row[dst + 2] = ((bb * inv_fog + 252 * fog_w) >> 8) as u8;
                out_row[dst + 3] = 255;
            }
        }
        return Ok(rgba);
    }

    // Draw GBA BG layers back-to-front: higher priority first, then higher layer index first.
    let mut layer_order: Vec<(u16, usize)> = setup
        .layers
        .iter()
        .enumerate()
        .map(|(layer, s)| (s.control & 3, layer))
        .collect();
    layer_order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (_, layer) in layer_order {
        if (visible_mask & (1u8 << layer)) == 0 {
            continue;
        }
        if is_blank_layer(map, layer) {
            continue;
        }
        let Ok([gw, gh]) = bundle.resource_grid_dimensions(map, layer) else {
            continue;
        };
        let grid_width = i32::from(gw) * SCREENBLOCK_SIDE;
        let grid_height = i32::from(gh) * SCREENBLOCK_SIDE;
        if grid_width <= 0 || grid_height <= 0 {
            continue;
        }
        // Exact GBA layer transform from sub_8007E84 / sub_8007F2E:
        //   grid_x = (parallax_x * camera_x + offset_x) >> 10
        //   grid_y = (parallax_y * camera_y + offset_y) >> 10
        // Every resource_grid component header in the ROM supplies its own 22.10 parallax & offset.
        let (px, py, ox, oy) = map
            .descriptor
            .components
            .get(layer)
            .map_or((0x400, 0x400, 0, 0), |c| {
                (c.parallax_x, c.parallax_y, c.offset_x, c.offset_y)
            });
        let grid_x = ((i64::from(px) * i64::from(camera.0) + i64::from(ox)) >> 10) as i32;
        let grid_y = ((i64::from(py) * i64::from(camera.1) + i64::from(oy)) >> 10) as i32;
        let left_tile = grid_x.div_euclid(8);
        let top_tile = grid_y.div_euclid(8);
        let right_tile = (grid_x + vw as i32 - 1).div_euclid(8);
        let bottom_tile = (grid_y + vh as i32 - 1).div_euclid(8);

        let chunk_left = left_tile.max(0).div_euclid(SCREENBLOCK_SIDE) * SCREENBLOCK_SIDE;
        let chunk_top = top_tile.max(0).div_euclid(SCREENBLOCK_SIDE) * SCREENBLOCK_SIDE;
        let mut wy = chunk_top;
        while wy <= bottom_tile.min(grid_height - 1) {
            let clamped_wy = wy.clamp(0, (grid_height - SCREENBLOCK_SIDE).max(0));
            let mut wx = chunk_left;
            while wx <= right_tile.min(grid_width - 1) {
                let clamped_wx = wx.clamp(0, (grid_width - SCREENBLOCK_SIDE).max(0));
                let window = bundle.compose_resource_grid_window(
                    map,
                    layer,
                    clamped_wx as usize,
                    clamped_wy as usize,
                )?;
                let tile_y_start = top_tile.max(clamped_wy);
                let tile_y_end = bottom_tile
                    .min(clamped_wy + SCREENBLOCK_SIDE - 1)
                    .min(grid_height - 1);
                let tile_x_start = left_tile.max(clamped_wx);
                let tile_x_end = right_tile
                    .min(clamped_wx + SCREENBLOCK_SIDE - 1)
                    .min(grid_width - 1);

                for ty in tile_y_start..=tile_y_end {
                    let row_in_win = (ty - clamped_wy) as usize;
                    for tx in tile_x_start..=tile_x_end {
                        let col_in_win = (tx - clamped_wx) as usize;
                        let off = (row_in_win * SCREENBLOCK_SIDE as usize + col_in_win) * 2;
                        let Some(bytes) = window.get(off..off + 2) else {
                            continue;
                        };
                        let entry = u16::from_le_bytes([bytes[0], bytes[1]]);
                        let tile_idx = usize::from(entry & 0x03FF);
                        if tile_idx >= atlas_tiles {
                            continue;
                        }
                        let h_flip = entry & 0x0400 != 0;
                        let v_flip = entry & 0x0800 != 0;
                        let tile_base = tile_idx * TILE_BYTES;
                        let screen_tx = tx * 8 - grid_x;
                        let screen_ty = ty * 8 - grid_y;

                        for py in 0..8usize {
                            let sy = screen_ty + py as i32;
                            if !(0..vh as i32).contains(&sy) {
                                continue;
                            }
                            let src_y = if v_flip { 7 - py } else { py };
                            for px in 0..8usize {
                                let sx = screen_tx + px as i32;
                                if !(0..vw as i32).contains(&sx) {
                                    continue;
                                }
                                let src_x = if h_flip { 7 - px } else { px };
                                let color_idx = atlas.bytes[tile_base + src_y * 8 + src_x];
                                if color_idx == 0 {
                                    continue;
                                }
                                let p_off = usize::from(color_idx) * 2;
                                let Some(pw) = bg_palette.get(p_off..p_off + 2) else {
                                    continue;
                                };
                                let color = gba_color_to_rgba(u16::from_le_bytes([pw[0], pw[1]]));
                                let dst = (sy as usize * vw + sx as usize) * 4;
                                rgba[dst..dst + 4].copy_from_slice(&color);
                            }
                        }
                    }
                }
                if wx + SCREENBLOCK_SIDE <= clamped_wx + SCREENBLOCK_SIDE {
                    wx = clamped_wx + SCREENBLOCK_SIDE;
                } else {
                    wx += SCREENBLOCK_SIDE;
                }
            }
            if wy + SCREENBLOCK_SIDE <= clamped_wy + SCREENBLOCK_SIDE {
                wy = clamped_wy + SCREENBLOCK_SIDE;
            } else {
                wy += SCREENBLOCK_SIDE;
            }
        }
    }

    Ok(rgba)
}

/// Overlays GBA foreground BG layers (`priority < 3`, i.e. priority 1-2 above field OBJ priority 3
/// such as reception desks, tree canopies, doorways, and archways) onto an existing `viewport`
/// RGBA buffer after sprites are drawn.
///
/// # Errors
/// Fails when the map, palettes, tile atlas, or layer grids cannot be loaded.
pub fn render_field_foreground_viewport_masked(
    rgba: &mut [u8],
    bundle: &ContentBundle,
    key: MapKey,
    setup: &FieldSetup,
    camera: (i32, i32),
    viewport: crate::field_camera::FieldViewport,
    visible_mask: u8,
) -> Result<(), FieldViewError> {
    let fg_layers: Vec<(u16, usize)> = setup
        .layers
        .iter()
        .enumerate()
        .filter(|(layer, s)| (s.control & 3) < 3 && (visible_mask & (1u8 << layer)) != 0)
        .map(|(layer, s)| (s.control & 3, layer))
        .collect();
    if fg_layers.is_empty() {
        return Ok(());
    }
    let map = bundle
        .map(key.group, key.area_id, key.selector)
        .ok_or(FieldViewError::MissingMap(key))?;
    let bg_palette = bundle
        .bg_palette()
        .ok_or(FieldViewError::MissingPalette("BG"))?;
    let atlas = bundle.assemble_map_tiles_cached(map)?;
    let atlas_tiles = atlas.bytes.len() / TILE_BYTES;
    let vw = usize::try_from(viewport.width)
        .unwrap_or(FRAME_WIDTH)
        .max(1);
    let vh = usize::try_from(viewport.height)
        .unwrap_or(FRAME_HEIGHT)
        .max(1);
    if rgba.len() != vw * vh * 4 {
        return Err(FieldViewError::FrameSize(rgba.len()));
    }
    let mut layer_order = fg_layers;
    layer_order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (_, layer) in layer_order {
        if is_blank_layer(map, layer) {
            continue;
        }
        let Ok([gw, gh]) = bundle.resource_grid_dimensions(map, layer) else {
            continue;
        };
        let grid_width = i32::from(gw) * SCREENBLOCK_SIDE;
        let grid_height = i32::from(gh) * SCREENBLOCK_SIDE;
        if grid_width <= 0 || grid_height <= 0 {
            continue;
        }
        let (px, py, ox, oy) = map
            .descriptor
            .components
            .get(layer)
            .map_or((0x400, 0x400, 0, 0), |c| {
                (c.parallax_x, c.parallax_y, c.offset_x, c.offset_y)
            });
        let grid_x = ((i64::from(px) * i64::from(camera.0) + i64::from(ox)) >> 10) as i32;
        let grid_y = ((i64::from(py) * i64::from(camera.1) + i64::from(oy)) >> 10) as i32;
        let left_tile = grid_x.div_euclid(8);
        let top_tile = grid_y.div_euclid(8);
        let right_tile = (grid_x + vw as i32 - 1).div_euclid(8);
        let bottom_tile = (grid_y + vh as i32 - 1).div_euclid(8);
        let chunk_left = left_tile.max(0).div_euclid(SCREENBLOCK_SIDE) * SCREENBLOCK_SIDE;
        let chunk_top = top_tile.max(0).div_euclid(SCREENBLOCK_SIDE) * SCREENBLOCK_SIDE;
        let mut wy = chunk_top;
        while wy <= bottom_tile.min(grid_height - 1) {
            let clamped_wy = wy.clamp(0, (grid_height - SCREENBLOCK_SIDE).max(0));
            let mut wx = chunk_left;
            while wx <= right_tile.min(grid_width - 1) {
                let clamped_wx = wx.clamp(0, (grid_width - SCREENBLOCK_SIDE).max(0));
                let window = bundle.compose_resource_grid_window(
                    map,
                    layer,
                    clamped_wx as usize,
                    clamped_wy as usize,
                )?;
                let tile_y_start = top_tile.max(clamped_wy);
                let tile_y_end = bottom_tile
                    .min(clamped_wy + SCREENBLOCK_SIDE - 1)
                    .min(grid_height - 1);
                let tile_x_start = left_tile.max(clamped_wx);
                let tile_x_end = right_tile
                    .min(clamped_wx + SCREENBLOCK_SIDE - 1)
                    .min(grid_width - 1);
                for ty in tile_y_start..=tile_y_end {
                    let row_in_win = (ty - clamped_wy) as usize;
                    for tx in tile_x_start..=tile_x_end {
                        let col_in_win = (tx - clamped_wx) as usize;
                        let off = (row_in_win * SCREENBLOCK_SIDE as usize + col_in_win) * 2;
                        let Some(bytes) = window.get(off..off + 2) else {
                            continue;
                        };
                        let entry = u16::from_le_bytes([bytes[0], bytes[1]]);
                        let tile_idx = usize::from(entry & 0x03FF);
                        if tile_idx >= atlas_tiles {
                            continue;
                        }
                        let h_flip = entry & 0x0400 != 0;
                        let v_flip = entry & 0x0800 != 0;
                        let tile_base = tile_idx * TILE_BYTES;
                        let screen_tx = tx * 8 - grid_x;
                        let screen_ty = ty * 8 - grid_y;
                        for py in 0..8usize {
                            let sy = screen_ty + py as i32;
                            if !(0..vh as i32).contains(&sy) {
                                continue;
                            }
                            let src_y = if v_flip { 7 - py } else { py };
                            for px in 0..8usize {
                                let sx = screen_tx + px as i32;
                                if !(0..vw as i32).contains(&sx) {
                                    continue;
                                }
                                let src_x = if h_flip { 7 - px } else { px };
                                let color_idx = atlas.bytes[tile_base + src_y * 8 + src_x];
                                if color_idx == 0 {
                                    continue;
                                }
                                let p_off = usize::from(color_idx) * 2;
                                let Some(pw) = bg_palette.get(p_off..p_off + 2) else {
                                    continue;
                                };
                                let color = gba_color_to_rgba(u16::from_le_bytes([pw[0], pw[1]]));
                                let dst = (sy as usize * vw + sx as usize) * 4;
                                rgba[dst..dst + 4].copy_from_slice(&color);
                            }
                        }
                    }
                }
                if wx + SCREENBLOCK_SIDE <= clamped_wx + SCREENBLOCK_SIDE {
                    wx = clamped_wx + SCREENBLOCK_SIDE;
                } else {
                    wx += SCREENBLOCK_SIDE;
                }
            }
            if wy + SCREENBLOCK_SIDE <= clamped_wy + SCREENBLOCK_SIDE {
                wy = clamped_wy + SCREENBLOCK_SIDE;
            } else {
                wy += SCREENBLOCK_SIDE;
            }
        }
    }
    Ok(())
}

/// Renders one 240x160 RGBA frame of `key` at `camera` (whole pixels), with an optional sprite.
///
/// # Errors
/// Fails if the map, palettes, or layer data are missing or unsupported, if a layer's control word
/// cannot be drawn by this renderer, or if the grid references a tile outside the atlas.
pub fn render_field_frame(
    bundle: &ContentBundle,
    key: MapKey,
    setup: &FieldSetup,
    camera: (i32, i32),
    sprite: Option<SpritePlacement<'_>>,
) -> Result<Vec<u8>, FieldViewError> {
    let map = bundle
        .map(key.group, key.area_id, key.selector)
        .ok_or(FieldViewError::MissingMap(key))?;
    let bg_palette = bundle
        .bg_palette()
        .ok_or(FieldViewError::MissingPalette("BG"))?;
    let obj_palette = bundle
        .obj_palette()
        .ok_or(FieldViewError::MissingPalette("OBJ"))?;
    let atlas = bundle.assemble_map_tiles_cached(map)?;
    let atlas_tiles = atlas.bytes.len() / TILE_BYTES;
    // Cells off the map use an all-zero tile, which is transparent in 8bpp. The atlas's own zero
    // tile serves when it has one, so the atlas can fill character memory up to screenblock 28;
    // otherwise a zero tile is appended after the atlas.
    let (blank_tile, atlas_end) = match atlas
        .bytes
        .as_chunks::<TILE_BYTES>()
        .0
        .iter()
        .position(|tile| tile.iter().all(|&byte| byte == 0))
    {
        Some(tile) => (tile, atlas_tiles * TILE_BYTES),
        None => (atlas_tiles, (atlas_tiles + 1) * TILE_BYTES),
    };
    if blank_tile >= TILE_LIMIT {
        return Err(FieldViewError::TooManyTiles(atlas_tiles));
    }
    let mut vram = vec![0; VRAM_BYTES];
    vram[..atlas.bytes.len()].copy_from_slice(&atlas.bytes);

    let mut backgrounds = [TextBackgroundRegisters::default(); 4];
    for (layer, setup_layer) in setup.layers.iter().enumerate() {
        let control = setup_layer.control;
        let unsupported = |reason| FieldViewError::UnsupportedLayer { layer, reason };
        if control & BG_8BPP_BIT == 0 {
            return Err(unsupported("4bpp tiles"));
        }
        if (control >> 2) & 3 != 0 {
            return Err(unsupported("character base other than 0"));
        }
        let screenblock_start = usize::from((control >> 8) & 31) * SCREENBLOCK_BYTES;
        if screenblock_start < atlas_end {
            return Err(unsupported("screenblock overlaps the tile atlas"));
        }
        if is_blank_layer(map, layer) {
            // The original's tilemap_controller objects clear the screenblock once, at setup, and
            // never write it again; the scroll registers are left alone. Every cell is tile 0. A
            // nine-slot grid whose constructor loads no cells is treated the same way. Its BG may
            // be 32x64 (two screenblocks, or four for 64x64), so every screenblock it covers is
            // cleared.
            let span = screenblock_count(control) * SCREENBLOCK_BYTES;
            let end = screenblock_start + span;
            if end > vram.len() {
                return Err(unsupported("screenblocks past VRAM"));
            }
            vram[screenblock_start..end].fill(0);
            backgrounds[layer] = TextBackgroundRegisters {
                control,
                horizontal_offset: 0,
                vertical_offset: 0,
            };
            continue;
        }
        if control >> 14 != 0 {
            return Err(unsupported("map size other than 32x32"));
        }

        let [grid_width, grid_height] = bundle.resource_grid_dimensions(map, layer)?;
        let grid_width = i32::from(grid_width) * SCREENBLOCK_SIDE;
        let grid_height = i32::from(grid_height) * SCREENBLOCK_SIDE;
        let (grid_x, grid_y) =
            layer_grid_origin(layer, *setup_layer, setup.reference_camera, camera);
        let left = grid_x.div_euclid(8);
        let top = grid_y.div_euclid(8);
        let window_x = left.clamp(0, grid_width - SCREENBLOCK_SIDE);
        let window_y = top.clamp(0, grid_height - SCREENBLOCK_SIDE);
        let window = bundle.compose_resource_grid_window(
            map,
            layer,
            window_x as usize,
            window_y as usize,
        )?;

        let mut screenblock = vec![0; SCREENBLOCK_BYTES];
        for row in 0..SCREENBLOCK_SIDE {
            let grid_row = top + (row - top).rem_euclid(SCREENBLOCK_SIDE);
            for column in 0..SCREENBLOCK_SIDE {
                let grid_column = left + (column - left).rem_euclid(SCREENBLOCK_SIDE);
                let entry = if (0..grid_width).contains(&grid_column)
                    && (0..grid_height).contains(&grid_row)
                {
                    let window_column = grid_column - window_x;
                    let window_row = grid_row - window_y;
                    let offset = (window_row * SCREENBLOCK_SIDE + window_column) as usize * 2;
                    let entry = window
                        .get(offset..offset + 2)
                        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
                        .ok_or(FieldViewError::UnsupportedLayer {
                            layer,
                            reason: "grid window does not cover the view",
                        })?;
                    let tile = entry & 0x03ff;
                    if usize::from(tile) >= atlas_tiles {
                        return Err(FieldViewError::TileOutOfRange {
                            layer,
                            tile,
                            count: atlas_tiles,
                        });
                    }
                    entry
                } else {
                    blank_tile as u16
                };
                let cell = (row * SCREENBLOCK_SIDE + column) as usize * 2;
                screenblock[cell..cell + 2].copy_from_slice(&entry.to_le_bytes());
            }
        }
        vram[screenblock_start..screenblock_start + SCREENBLOCK_BYTES]
            .copy_from_slice(&screenblock);
        backgrounds[layer] = TextBackgroundRegisters {
            control,
            horizontal_offset: grid_x.rem_euclid(MAP_WRAP_PIXELS) as u16,
            vertical_offset: grid_y.rem_euclid(MAP_WRAP_PIXELS) as u16,
        };
    }

    let mut palette = Vec::with_capacity(PALETTE_BYTES * 4);
    palette.extend_from_slice(bg_palette);
    palette.extend_from_slice(obj_palette);
    let registers = TextDisplayRegisters {
        display_control: DISPLAY_CONTROL_BACKGROUNDS_ONLY,
        backgrounds,
    };
    let oam = [0; OAM_BYTES];
    let mut rgba = compose_gba_frame(&vram, &palette, &oam, registers)?;
    if let Some(placement) = sprite {
        draw_sprite(&mut rgba, obj_palette, placement)?;
    }
    Ok(rgba)
}

/// Whether layer `layer` draws nothing: its component is a `tilemap_controller` (factory
/// 0x08007A41) or a `nine_slot_grid` (factory 0x080088BD) whose constructor loads no cells
/// (`docs/re/map-layers.md` section 11.5).
fn is_blank_layer(map: &AreaMap, layer: usize) -> bool {
    map.descriptor.components.iter().any(|component| {
        component.index == layer
            && matches!(
                component.kind.as_str(),
                "tilemap_controller" | "nine_slot_grid"
            )
    })
}

/// Screenblocks a BG covers for its size bits 14 and 15: 32x32 is one, 64x32 and 32x64 are two,
/// and 64x64 is four.
fn screenblock_count(control: u16) -> usize {
    match (control >> 14) & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => 4,
    }
}

/// Grid pixel at the screen origin for one layer: the anchor, moved by the layer's parallax
/// share of the camera's motion since the reference camera.
fn layer_grid_origin(
    layer: usize,
    setup: LayerSetup,
    reference: (i32, i32),
    camera: (i32, i32),
) -> (i32, i32) {
    let (reference_x, reference_y) = layer_scroll(layer, reference);
    let (camera_x, camera_y) = layer_scroll(layer, camera);
    (
        setup.anchor.0 + camera_x - reference_x,
        setup.anchor.1 + camera_y - reference_y,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        FIELD_ENTRY_MAP, FieldSetup, FieldViewError, LayerSetup, MapKey, SpriteFrame,
        SpriteLibrary, SpritePlacement, draw_sprite, layer_grid_origin, render_field_frame,
        screenblock_count,
    };
    use crate::content::{ComponentMapError, ContentBundle};
    use crate::gba::{FRAME_HEIGHT, FRAME_WIDTH, gba_color_to_rgba};
    use crate::png::indexed_png;
    use crate::tile_assembler::TileAssemblyError;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    const ATLAS_TILES: usize = 8;
    const INDEX_ADDRESS: u32 = 0x0800_1000;
    const SOURCE_ADDRESS: u32 = 0x0800_2000;
    const CHUNK_ADDRESS: u32 = 0x0800_3000;
    const COMPONENT_ADDRESS: u32 = 0x0800_9000;
    const SYNTHETIC_MAP: MapKey = MapKey {
        group: 0,
        area_id: 0,
        selector: 0,
    };
    const FRAME_BYTES: usize = FRAME_WIDTH * FRAME_HEIGHT * 4;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "buus-field-view-{name}-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// BGR555 word for BG palette entry `index`; distinct for the first 9 entries.
    fn bg_word(index: u16) -> u16 {
        ((0x0421 * u32::from(index) + 0x0100) & 0x7fff) as u16
    }

    fn bg_color(index: u16) -> [u8; 4] {
        gba_color_to_rgba(bg_word(index))
    }

    fn bg_palette_bytes() -> Vec<u8> {
        (0..256)
            .flat_map(|index| bg_word(index).to_le_bytes())
            .collect()
    }

    fn obj_palette_bytes() -> Vec<u8> {
        (0..256u16)
            .flat_map(|index| (0x4000 | index).to_le_bytes())
            .collect()
    }

    /// Writes a one-map content bundle: an 8-tile atlas (tile `t` is solid palette index `t + 1`),
    /// and four 1x1-chunk resource-grid layers whose entries come from `grids`.
    fn write_synthetic_bundle(directory: &Path, grids: &[Vec<u16>; 4]) -> ContentBundle {
        fs::create_dir_all(directory.join("assets")).unwrap();
        fs::create_dir_all(directory.join("resources")).unwrap();
        fs::write(directory.join("assets/bg_palette.bin"), bg_palette_bytes()).unwrap();
        fs::write(
            directory.join("assets/obj_palette.bin"),
            obj_palette_bytes(),
        )
        .unwrap();

        let index_stream = vec![0u8; ATLAS_TILES * 2];
        let mut source = vec![0u8; 0x4000];
        for tile in 0..ATLAS_TILES {
            source[tile * 64..(tile + 1) * 64].fill(tile as u8 + 1);
        }
        let mut resources = vec![(INDEX_ADDRESS, index_stream), (SOURCE_ADDRESS, source)];
        let mut components = Vec::new();
        for (layer, grid) in grids.iter().enumerate() {
            let chunk_address = CHUNK_ADDRESS + layer as u32 * 0x1000;
            let chunk: Vec<u8> = grid.iter().flat_map(|entry| entry.to_le_bytes()).collect();
            resources.push((chunk_address, chunk));
            components.push(serde_json::json!({
                "index": layer,
                "address": COMPONENT_ADDRESS + layer as u32 * 0x100,
                "kind": "resource_grid",
                "grid_dimensions": [1, 1],
                "resources": [{
                    "index": 0,
                    "address": chunk_address,
                    "type": 1,
                    "output_size": 2048
                }],
            }));
        }

        let resource_records: Vec<serde_json::Value> = resources
            .iter()
            .map(|(address, bytes)| {
                let file = format!("resources/{address:08x}.bin");
                fs::write(directory.join(&file), bytes).unwrap();
                serde_json::json!({
                    "address": address,
                    "type": 1,
                    "output_size": bytes.len(),
                    "uses": [],
                    "file": file,
                })
            })
            .collect();
        let manifest = serde_json::json!({
            "format": "buus-fury-rom-content-v1",
            "rom": {"file_name": "test.gba", "size": 0, "sha256": "test"},
            "area_map_count": 1,
            "global_assets": {
                "bg_palette": {"address": 1, "size": 512, "format": "bgr555",
                    "file": "assets/bg_palette.bin", "sha256": "bg"},
                "obj_palette": {"address": 2, "size": 512, "format": "bgr555",
                    "file": "assets/obj_palette.bin", "sha256": "obj"}
            },
            "maps": [{
                "group": SYNTHETIC_MAP.group,
                "area_id": SYNTHETIC_MAP.area_id,
                "selector": SYNTHETIC_MAP.selector,
                "descriptor": {
                    "address": 0x0800_8000u32,
                    "dimensions_raw": [1, 1],
                    "components": components,
                    "tile_assembly": {
                        "index_stream": {"address": INDEX_ADDRESS, "type": 1,
                            "output_size": ATLAS_TILES * 2},
                        "source_table_address": 0,
                        "selectors": [0],
                        "sources": [{"selector": 0, "address": SOURCE_ADDRESS, "type": 1,
                            "output_size": 0x4000}]
                    },
                    "layer_count": 0,
                    "layer_records_address": 0,
                    "layer_data_address": 0,
                    "auxiliary_data_raw": 0,
                    "render_mode_raw": 0,
                    "layers": [],
                    "resources": {}
                }
            }],
            "resources": resource_records,
        });
        fs::write(
            directory.join("rom-content.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        ContentBundle::load(directory).unwrap()
    }

    /// A setup whose four layers use screenblocks 28 to 31 with the given priorities.
    fn setup_with_priorities(priorities: [u16; 4], anchor: (i32, i32)) -> FieldSetup {
        FieldSetup {
            reference_camera: (0, 0),
            layers: std::array::from_fn(|layer| LayerSetup {
                control: 0x0080 | ((28 + layer as u16) << 8) | priorities[layer],
                anchor,
            }),
        }
    }

    fn uniform_grid(tile: u16) -> Vec<u16> {
        vec![tile; 1024]
    }

    fn pixel(frame: &[u8], x: usize, y: usize) -> &[u8] {
        let offset = (y * FRAME_WIDTH + x) * 4;
        &frame[offset..offset + 4]
    }

    #[test]
    fn measured_setup_exists_only_for_the_field_entry_area() {
        assert!(FieldSetup::measured(FIELD_ENTRY_MAP).is_some());
        assert_eq!(
            FieldSetup::measured(MapKey {
                group: 1,
                area_id: 1,
                selector: 2
            }),
            None
        );
    }

    #[test]
    fn a_camera_that_views_off_the_grid_shows_only_the_backdrop() {
        let directory = TempDir::new("off-grid");
        let grids = std::array::from_fn(|_| uniform_grid(1));
        let bundle = write_synthetic_bundle(&directory.0, &grids);
        let setup = setup_with_priorities([0, 1, 2, 3], (0, 0));

        let frame =
            render_field_frame(&bundle, SYNTHETIC_MAP, &setup, (-1000, -1000), None).unwrap();

        assert_eq!(frame.len(), FRAME_BYTES);
        assert!(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == bg_color(0))
        );
    }

    #[test]
    fn the_layer_with_the_lowest_priority_number_is_drawn_on_top() {
        let directory = TempDir::new("priority");
        let grids = [
            uniform_grid(2),
            uniform_grid(5),
            uniform_grid(7),
            uniform_grid(7),
        ];
        let bundle = write_synthetic_bundle(&directory.0, &grids);

        let layer_one_on_top = setup_with_priorities([2, 0, 3, 3], (0, 0));
        let frame =
            render_field_frame(&bundle, SYNTHETIC_MAP, &layer_one_on_top, (0, 0), None).unwrap();
        assert!(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == bg_color(6))
        );

        let equal_priorities = setup_with_priorities([1, 1, 3, 3], (0, 0));
        let frame =
            render_field_frame(&bundle, SYNTHETIC_MAP, &equal_priorities, (0, 0), None).unwrap();
        assert!(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == bg_color(3))
        );
    }

    #[test]
    fn scrolling_the_camera_moves_the_grid_by_the_layer_parallax() {
        let directory = TempDir::new("scroll");
        let column_pattern: Vec<u16> = (0..1024).map(|index| (index % 32) as u16 % 8).collect();
        let grids = [
            column_pattern,
            uniform_grid(7),
            uniform_grid(7),
            uniform_grid(7),
        ];
        let bundle = write_synthetic_bundle(&directory.0, &grids);
        let setup = setup_with_priorities([0, 1, 2, 3], (0, 0));

        let still = render_field_frame(&bundle, SYNTHETIC_MAP, &setup, (0, 0), None).unwrap();
        let shifted = render_field_frame(&bundle, SYNTHETIC_MAP, &setup, (8, 0), None).unwrap();

        for x in 0..FRAME_WIDTH - 8 {
            assert_eq!(
                pixel(&shifted, x, 40),
                pixel(&still, x + 8, 40),
                "column {x}"
            );
        }
        assert_eq!(pixel(&still, 0, 40), bg_color(1));
        assert_eq!(pixel(&shifted, 0, 40), bg_color(2));
    }

    #[test]
    fn parallax_scales_each_layer_motion_from_its_anchor() {
        let setup = FieldSetup {
            reference_camera: (32, 72),
            layers: [LayerSetup {
                control: 0,
                anchor: (100, 50),
            }; 4],
        };
        let camera = (132, 172);
        let (origin_x, origin_y) =
            layer_grid_origin(2, setup.layers[2], setup.reference_camera, camera);
        assert_eq!(
            origin_x,
            100 + ((132 * 0x6666) >> 16) - ((32 * 0x6666) >> 16)
        );
        assert_eq!(
            origin_y,
            50 + ((172 * 0x6666) >> 16) - ((72 * 0x6666) >> 16)
        );
        let (background_x, _) =
            layer_grid_origin(0, setup.layers[0], setup.reference_camera, camera);
        assert_eq!(background_x, 200);
    }

    #[test]
    fn rejects_layer_settings_the_renderer_cannot_draw() {
        let directory = TempDir::new("layers");
        let grids = std::array::from_fn(|_| uniform_grid(1));
        let bundle = write_synthetic_bundle(&directory.0, &grids);

        let mut four_bit = setup_with_priorities([0; 4], (0, 0));
        four_bit.layers[1].control &= !0x0080;
        assert!(matches!(
            render_field_frame(&bundle, SYNTHETIC_MAP, &four_bit, (0, 0), None),
            Err(FieldViewError::UnsupportedLayer { layer: 1, .. })
        ));

        let mut overlapping = setup_with_priorities([0; 4], (0, 0));
        overlapping.layers[0].control = 0x0080;
        assert!(matches!(
            render_field_frame(&bundle, SYNTHETIC_MAP, &overlapping, (0, 0), None),
            Err(FieldViewError::UnsupportedLayer { layer: 0, .. })
        ));

        let unknown = MapKey {
            group: 9,
            area_id: 9,
            selector: 9,
        };
        assert!(matches!(
            render_field_frame(
                &bundle,
                unknown,
                &setup_with_priorities([0; 4], (0, 0)),
                (0, 0),
                None
            ),
            Err(FieldViewError::MissingMap(_))
        ));
    }

    #[test]
    fn rejects_grid_entries_that_reference_missing_tiles() {
        let directory = TempDir::new("tiles");
        let mut grids = std::array::from_fn(|_| uniform_grid(1));
        grids[3][0] = 9;
        let bundle = write_synthetic_bundle(&directory.0, &grids);
        let setup = setup_with_priorities([0; 4], (0, 0));

        assert!(matches!(
            render_field_frame(&bundle, SYNTHETIC_MAP, &setup, (0, 0), None),
            Err(FieldViewError::TileOutOfRange {
                layer: 3,
                tile: 9,
                count: ATLAS_TILES
            })
        ));
    }

    #[test]
    fn draws_opaque_sprite_pixels_at_the_descriptor_offset() {
        let mut rgba = vec![0; FRAME_BYTES];
        let obj_palette = obj_palette_bytes();
        let sprite = SpriteFrame {
            width: 2,
            height: 2,
            pixels: vec![0, 1, 2, 0],
            offset: (-1, -1),
        };
        draw_sprite(
            &mut rgba,
            &obj_palette,
            SpritePlacement {
                frame: &sprite,
                x: 10,
                y: 10,
            },
        )
        .unwrap();

        assert_eq!(pixel(&rgba, 9, 9), [0, 0, 0, 0]);
        assert_eq!(pixel(&rgba, 10, 9), gba_color_to_rgba(0x4001));
        assert_eq!(pixel(&rgba, 9, 10), gba_color_to_rgba(0x4002));
        assert_eq!(pixel(&rgba, 10, 10), [0, 0, 0, 0]);
    }

    #[test]
    fn clips_sprites_that_leave_the_frame() {
        let mut rgba = vec![0; FRAME_BYTES];
        let obj_palette = obj_palette_bytes();
        let sprite = SpriteFrame {
            width: 4,
            height: 4,
            pixels: vec![3; 16],
            offset: (0, 0),
        };
        draw_sprite(
            &mut rgba,
            &obj_palette,
            SpritePlacement {
                frame: &sprite,
                x: -2,
                y: 158,
            },
        )
        .unwrap();

        assert_eq!(pixel(&rgba, 0, 159), gba_color_to_rgba(0x4003));
        assert_eq!(pixel(&rgba, 1, 159), gba_color_to_rgba(0x4003));
        assert_eq!(pixel(&rgba, 2, 159), [0, 0, 0, 0]);
    }

    #[test]
    fn sprite_library_reads_frames_and_descriptor_offsets() {
        let directory = TempDir::new("sprites");
        let pixels: Vec<u8> = (0..16).map(|index| (index % 4) as u8).collect();
        let palette = vec![[0u8, 0, 0]; 4];
        let png = indexed_png(4, 4, &pixels, &palette, true).unwrap();
        fs::create_dir_all(directory.0.join("frames")).unwrap();
        fs::write(directory.0.join("frames/0001.png"), png).unwrap();
        let descriptor = "01000000f8e82020f8e8202000200080d0343c08";
        let manifest = serde_json::json!({
            "profiles": [{
                "index": 0,
                "animations": [{
                    "slot": 1,
                    "table": 0,
                    "directions": [[
                        {"descriptor": "0x1", "descriptor_bytes": descriptor,
                            "file": "frames/0001.png", "width": 4, "height": 4},
                        null,
                        null,
                        null
                    ]]
                }]
            }]
        });
        fs::write(
            directory.0.join("sprites.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        let library = SpriteLibrary::load(&directory.0).unwrap();
        let frame = library.frame(0, 1, 0, 0).unwrap().unwrap();

        assert_eq!((frame.width, frame.height), (4, 4));
        assert_eq!(frame.pixels, pixels);
        assert_eq!(frame.offset, (-8, -24));
        assert_eq!(library.frame(0, 1, 0, 1).unwrap(), None);
        assert_eq!(library.frame(0, 0, 0, 0).unwrap(), None);
        assert!(matches!(
            library.frame(5, 1, 0, 0),
            Err(FieldViewError::UnknownProfile(5))
        ));
    }

    fn write_ppm(path: &Path, rgba: &[u8]) {
        let mut bytes = format!("P6\n{FRAME_WIDTH} {FRAME_HEIGHT}\n255\n").into_bytes();
        for pixel in rgba.as_chunks::<4>().0 {
            bytes.extend_from_slice(&pixel[..3]);
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn renders_the_field_entry_area_with_the_player_from_the_real_assets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let bundle = ContentBundle::load(&root.join("content")).unwrap();
        let library = SpriteLibrary::load(&root.join("sprites")).unwrap();
        let setup = FieldSetup::measured(FIELD_ENTRY_MAP).unwrap();
        let player = library.frame(107, 0, 0, 0).unwrap().unwrap();

        let rgba = render_field_frame(
            &bundle,
            FIELD_ENTRY_MAP,
            &setup,
            setup.reference_camera,
            Some(SpritePlacement {
                frame: &player,
                x: 112,
                y: 80,
            }),
        )
        .unwrap();

        assert_eq!(rgba.len(), FRAME_BYTES);
        let backdrop = bundle_backdrop(&bundle);
        let drawn = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel != backdrop)
            .count();
        assert!(
            drawn > FRAME_WIDTH * FRAME_HEIGHT / 2,
            "only {drawn} pixels drawn"
        );
        if let Ok(path) = std::env::var("FIELD_FRAME_PPM") {
            write_ppm(Path::new(&path), &rgba);
        }
    }

    /// The New Game start map: group 0, area 4, selector 1 (`docs/re/field-flow.md`).
    const FIELD_START_MAP: MapKey = MapKey {
        group: 0,
        area_id: 4,
        selector: 1,
    };

    fn real_content_bundle() -> ContentBundle {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        ContentBundle::load(&root.join("content")).unwrap()
    }

    fn drawn_pixels(rgba: &[u8], backdrop: [u8; 4]) -> usize {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel != backdrop)
            .count()
    }

    #[test]
    fn bundle_setup_for_the_entry_map_matches_the_measured_control_words() {
        let bundle = real_content_bundle();
        let derived = FieldSetup::from_bundle(&bundle, FIELD_ENTRY_MAP).unwrap();
        let measured = FieldSetup::measured(FIELD_ENTRY_MAP).unwrap();

        let derived_controls: Vec<u16> = derived.layers.iter().map(|layer| layer.control).collect();
        let measured_controls: Vec<u16> =
            measured.layers.iter().map(|layer| layer.control).collect();
        assert_eq!(derived_controls, [0x1c82, 0x1d83, 0x1e83, 0x1f83]);
        assert_eq!(derived_controls, measured_controls);

        // Not derived from the data: the reference camera (32,72) and the anchors differ.
        assert_eq!(derived.reference_camera, (0, 0));
        assert_eq!(measured.reference_camera, (32, 72));
        assert!(derived.layers.iter().all(|layer| layer.anchor == (0, 0)));
    }

    #[test]
    fn bundle_setup_rejects_maps_without_a_bg_control_entry() {
        let mut bundle = real_content_bundle();
        let key = FIELD_START_MAP;
        let map = bundle
            .manifest
            .maps
            .iter_mut()
            .find(|map| {
                (map.group, map.area_id, map.selector) == (key.group, key.area_id, key.selector)
            })
            .unwrap();
        map.descriptor.bg_control_table_index = None;
        assert!(matches!(
            FieldSetup::from_bundle(&bundle, key),
            Err(FieldViewError::MissingBgControl(found)) if found == key
        ));
    }

    #[test]
    fn renders_tilemap_controller_layers_at_any_camera_position() {
        let bundle = real_content_bundle();
        let key = MapKey {
            group: 0,
            area_id: 1,
            selector: 2,
        };
        let map = bundle.map(key.group, key.area_id, key.selector).unwrap();
        assert!(
            map.descriptor
                .components
                .iter()
                .any(|component| component.kind == "tilemap_controller")
        );
        let setup = FieldSetup::from_bundle(&bundle, key).unwrap();
        for camera in [(0, 0), (300, 150), (-40, 20), (1000, 1000)] {
            let rgba = render_field_frame(&bundle, key, &setup, camera, None).unwrap();
            assert_eq!(rgba.len(), FRAME_BYTES);
        }
    }

    #[test]
    fn renders_other_maps_from_the_real_assets() {
        let bundle = real_content_bundle();
        let backdrop = bundle_backdrop(&bundle);
        let maps = [
            MapKey {
                group: 1,
                area_id: 16,
                selector: 1,
            },
            MapKey {
                group: 2,
                area_id: 5,
                selector: 1,
            },
            MapKey {
                group: 6,
                area_id: 2,
                selector: 1,
            },
        ];
        for key in maps {
            let setup = FieldSetup::from_bundle(&bundle, key).unwrap();
            let rgba =
                render_field_frame(&bundle, key, &setup, setup.reference_camera, None).unwrap();
            assert_eq!(rgba.len(), FRAME_BYTES);
            let drawn = drawn_pixels(&rgba, backdrop);
            assert!(
                drawn > FRAME_WIDTH * FRAME_HEIGHT / 10,
                "map ({}, {}, {}) drew only {drawn} pixels",
                key.group,
                key.area_id,
                key.selector
            );
            if let Ok(directory) = std::env::var("FIELD_FRAME_PPM_DIR") {
                let name = format!("map_{}_{}_{}.ppm", key.group, key.area_id, key.selector);
                write_ppm(&Path::new(&directory).join(name), &rgba);
            }
        }
    }

    #[test]
    fn renders_the_new_game_start_map_from_the_real_assets() {
        let bundle = real_content_bundle();
        let key = FIELD_START_MAP;
        let setup = FieldSetup::from_bundle(&bundle, key).unwrap();
        let rgba = render_field_frame(&bundle, key, &setup, setup.reference_camera, None).unwrap();
        assert_eq!(rgba.len(), FRAME_BYTES);
        let drawn = drawn_pixels(&rgba, bundle_backdrop(&bundle));
        assert!(
            drawn > FRAME_WIDTH * FRAME_HEIGHT / 10,
            "start map drew only {drawn} pixels"
        );
        if let Ok(directory) = std::env::var("FIELD_FRAME_PPM_DIR") {
            write_ppm(&Path::new(&directory).join("map_0_4_1.ppm"), &rgba);
        }
    }

    /// Renders every catalog map from `FieldSetup::from_bundle` at camera (0, 0) and tallies the
    /// first failure per map. The count is pinned: 457 maps render, and only `(0, 50, 1)` fails
    /// (its layer 1 and 2 components are factories that are not decoded; `docs/re/map-layers.md`
    /// section 11). `FIELD_MAP_TALLY=1` also prints the tally.
    #[test]
    fn tallies_every_map_render_failure() {
        let bundle = real_content_bundle();
        let mut tally: std::collections::BTreeMap<String, Vec<(u8, u8, u8)>> =
            std::collections::BTreeMap::new();
        for map in &bundle.manifest.maps {
            let key = MapKey {
                group: map.group,
                area_id: map.area_id,
                selector: map.selector,
            };
            let cause = match FieldSetup::from_bundle(&bundle, key) {
                Err(error) => format!("setup: {error}"),
                Ok(setup) => match render_field_frame(&bundle, key, &setup, (0, 0), None) {
                    Ok(_) => "renders".to_owned(),
                    Err(FieldViewError::Component(
                        ComponentMapError::UnsupportedComponentKind { kind, .. },
                    )) => format!("component kind {kind}"),
                    Err(FieldViewError::Component(ComponentMapError::InvalidGridDimensions {
                        ..
                    })) => "layer component is not a resource_grid or single_resource".to_owned(),
                    Err(FieldViewError::Component(ComponentMapError::MissingChunkResource(_))) => {
                        "grid resource not decoded".to_owned()
                    }
                    Err(FieldViewError::Tiles(TileAssemblyError::MissingIndexStream(_))) => {
                        "index stream not decoded".to_owned()
                    }
                    Err(FieldViewError::TileOutOfRange { .. }) => {
                        "tile index past atlas".to_owned()
                    }
                    Err(error) => format!("other: {error}"),
                },
            };
            tally
                .entry(cause)
                .or_default()
                .push((map.group, map.area_id, map.selector));
        }
        if std::env::var_os("FIELD_MAP_TALLY").is_some() {
            for (cause, maps) in &tally {
                eprintln!("FIELD_MAP_TALLY {:4} {cause}: {maps:?}", maps.len());
            }
        }
        let renders = tally.get("renders").map_or(0, Vec::len);
        assert_eq!(renders, 458, "tally: {tally:?}");
        let failures: Vec<&(u8, u8, u8)> = tally
            .iter()
            .filter(|(cause, _)| cause.as_str() != "renders")
            .flat_map(|(_, maps)| maps)
            .collect();
        assert!(failures.is_empty(), "tally: {tally:?}");
    }

    /// Map (0, 50, 1), the last map that did not render. Its layer 1 is a two-chunk strip (factory
    /// 0x08007B63) and its layer 2 a nine-slot grid (factory 0x080088BD) that loads no cells, on a
    /// 32x64 BG (`docs/re/map-layers.md` section 11.4).
    #[test]
    fn composes_map_0_50_1_with_its_strip_and_blank_nine_slot_layer() {
        let bundle = real_content_bundle();
        let key = MapKey {
            group: 0,
            area_id: 50,
            selector: 1,
        };
        let map = bundle.map(key.group, key.area_id, key.selector).unwrap();
        let kinds: Vec<(usize, &str)> = map
            .descriptor
            .components
            .iter()
            .map(|component| (component.index, component.kind.as_str()))
            .collect();
        assert!(
            kinds.contains(&(1, "resource_grid")),
            "components: {kinds:?}"
        );
        assert!(
            kinds.contains(&(2, "nine_slot_grid")),
            "components: {kinds:?}"
        );
        let setup = FieldSetup::from_bundle(&bundle, key).unwrap();
        assert_eq!(setup.layers[2].control >> 14, 2);
        let backdrop = bundle_backdrop(&bundle);
        for camera in [setup.reference_camera, (0, 0)] {
            let rgba = render_field_frame(&bundle, key, &setup, camera, None).unwrap();
            assert_eq!(rgba.len(), FRAME_BYTES);
            assert!(drawn_pixels(&rgba, backdrop) > 0);
        }
    }

    #[test]
    fn blank_layers_clear_every_screenblock_of_their_bg() {
        assert_eq!(screenblock_count(0x1C80), 1);
        assert_eq!(screenblock_count(0x5C80), 2);
        assert_eq!(screenblock_count(0x9C80), 2);
        assert_eq!(screenblock_count(0xDC80), 4);
    }

    /// Maps whose resource grids hold null entries (blank chunks, `docs/re/map-layers.md`
    /// section 11). Writes PPMs under `FIELD_FRAME_PPM_DIR` when it is set.
    #[test]
    fn renders_maps_with_null_grid_entries_from_the_real_assets() {
        let bundle = real_content_bundle();
        let backdrop = bundle_backdrop(&bundle);
        for (group, area_id, selector) in [(0, 1, 1), (1, 2, 1), (14, 1, 1)] {
            let key = MapKey {
                group,
                area_id,
                selector,
            };
            let setup = FieldSetup::from_bundle(&bundle, key).unwrap();
            let rgba =
                render_field_frame(&bundle, key, &setup, setup.reference_camera, None).unwrap();
            assert_eq!(rgba.len(), FRAME_BYTES);
            assert!(drawn_pixels(&rgba, backdrop) > FRAME_WIDTH * FRAME_HEIGHT / 10);
            if let Ok(directory) = std::env::var("FIELD_FRAME_PPM_DIR") {
                let name = format!("null_grid_{group}_{area_id}_{selector}.ppm");
                write_ppm(&Path::new(&directory).join(name), &rgba);
            }
        }
    }

    fn bundle_backdrop(bundle: &ContentBundle) -> [u8; 4] {
        let palette = bundle.bg_palette().unwrap();
        gba_color_to_rgba(u16::from_le_bytes([palette[0], palette[1]]))
    }

    #[test]
    fn render_field_frame_viewport_renders_full_16_9_widescreen_map() {
        let bundle = ContentBundle::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("content bundle loads");
        let key = MapKey {
            group: 1,
            area_id: 1,
            selector: 1,
        };
        let setup = FieldSetup::from_bundle(&bundle, key).expect("snake way setup");
        let vp = crate::field_camera::WIDESCREEN_16_9_VIEWPORT;
        let rgba = super::render_field_frame_viewport(&bundle, key, &setup, (0, 0), vp)
            .expect("widescreen frame renders");
        assert_eq!(rgba.len(), vp.width as usize * vp.height as usize * 4);
        // Verify pixels past x=240 (beyond the old GBA width) are actively rendered.
        let mut right_half_non_black = 0usize;
        for y in 0..vp.height as usize {
            for x in 260..vp.width as usize {
                let off = (y * vp.width as usize + x) * 4;
                if rgba[off] != 0 || rgba[off + 1] != 0 || rgba[off + 2] != 0 {
                    right_half_non_black += 1;
                }
            }
        }
        assert!(
            right_half_non_black > 500,
            "widescreen right half has real map pixels"
        );
    }

    /// BUG-0029: Hercule Museum `(3, 20, 1)` places its reception desk on `BG1` with priority `2`
    /// (`bg_control_offsets = [3, 2, 3, 3]`), which must composite over priority-3 field sprites
    /// so the museum curator at `(152, 208)` stands behind the desk instead of on top of it.
    #[test]
    fn hercule_museum_foreground_desk_occludes_curator_feet() {
        let bundle = ContentBundle::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("content bundle loads");
        let key = MapKey {
            group: 3,
            area_id: 20,
            selector: 1,
        };
        let setup = FieldSetup::from_bundle(&bundle, key).expect("hercule museum setup");
        assert_eq!(setup.layers[1].control & 3, 2, "BG1 is priority 2 foreground");
        let vp = crate::field_camera::WIDESCREEN_16_9_VIEWPORT;
        let camera = (9, 128);
        let mut rgba = vec![0u8; vp.width as usize * vp.height as usize * 4];
        super::render_field_foreground_viewport_masked(
            &mut rgba,
            &bundle,
            key,
            &setup,
            camera,
            vp,
            0b1111,
        )
        .expect("foreground overlay renders");
        // Curator stands at world (152, 208) -> screen (143, 80); desk spans around screen (130..158, 74..102).
        let mut desk_pixels = 0usize;
        for sy in 76usize..96 {
            for sx in 135usize..155 {
                let off = (sy * vp.width as usize + sx) * 4;
                if rgba[off + 3] > 0 {
                    desk_pixels += 1;
                }
            }
        }
        assert!(
            desk_pixels > 50,
            "BG1 foreground desk must draw opaque pixels over the curator's lower body (got {desk_pixels})"
        );
    }
}
