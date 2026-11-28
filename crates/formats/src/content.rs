use serde::Deserialize;
use std::collections::HashMap;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::map_chunk::{MAP_CHUNK_BYTES, MapChunkError, compose_chunk_window};
use crate::tile_assembler::{
    IndexedTileAtlas, TILE_BYTES, TileAssemblyError, TileSource, assemble_indexed_tiles,
};

const MANIFEST_FORMAT: &str = "buus-fury-rom-content-v1";

#[derive(Debug)]
pub enum ContentError {
    Io(std::io::Error),
    InvalidManifest(serde_json::Error),
    UnsupportedFormat(String),
    InvalidAssetPath(String),
    AssetSizeMismatch {
        address: u32,
        expected: usize,
        actual: usize,
    },
    DuplicateResource(u32),
    InvalidPaletteSize(usize),
}

#[derive(Debug)]
pub enum ComponentMapError {
    MissingComponent(usize),
    UnsupportedComponentKind {
        index: usize,
        kind: String,
    },
    MissingChunkResource(u32),
    InvalidGridDimensions {
        index: usize,
        width: usize,
        height: usize,
    },
    GridOffsetOutOfBounds {
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    },
    Chunk(MapChunkError),
}

impl Display for ComponentMapError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingComponent(index) => write!(formatter, "map component {index} is missing"),
            Self::UnsupportedComponentKind { index, kind } => write!(
                formatter,
                "map component {index} has unsupported kind or resource layout: {kind:?}"
            ),
            Self::MissingChunkResource(address) => {
                write!(
                    formatter,
                    "map chunk resource {address:#010x} is not loaded"
                )
            }
            Self::InvalidGridDimensions {
                index,
                width,
                height,
            } => write!(
                formatter,
                "resource grid component {index} has invalid dimensions {width}x{height}"
            ),
            Self::GridOffsetOutOfBounds {
                x,
                y,
                width,
                height,
            } => write!(
                formatter,
                "resource grid tile offset ({x}, {y}) is outside {width}x{height} chunks"
            ),
            Self::Chunk(error) => Display::fmt(error, formatter),
        }
    }
}

impl Error for ComponentMapError {}

impl From<MapChunkError> for ComponentMapError {
    fn from(error: MapChunkError) -> Self {
        Self::Chunk(error)
    }
}

impl Display for ContentError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "content bundle I/O error: {error}"),
            Self::InvalidManifest(error) => write!(formatter, "invalid content manifest: {error}"),
            Self::UnsupportedFormat(format) => {
                write!(formatter, "unsupported content manifest format {format:?}")
            }
            Self::InvalidAssetPath(path) => {
                write!(
                    formatter,
                    "resource asset path escapes the bundle: {path:?}"
                )
            }
            Self::AssetSizeMismatch {
                address,
                expected,
                actual,
            } => write!(
                formatter,
                "resource {address:#010x} has {actual} bytes, manifest declares {expected}"
            ),
            Self::DuplicateResource(address) => {
                write!(formatter, "resource {address:#010x} appears more than once")
            }
            Self::InvalidPaletteSize(size) => {
                write!(
                    formatter,
                    "global BGR555 palette has {size} bytes; expected 512"
                )
            }
        }
    }
}

impl Error for ContentError {}

impl From<std::io::Error> for ContentError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for ContentError {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidManifest(error)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ContentManifest {
    pub format: String,
    pub rom: RomIdentity,
    pub area_map_count: usize,
    #[serde(default)]
    pub global_assets: GlobalAssets,
    #[serde(default)]
    pub bg_control_table: Option<BgControlTable>,
    #[serde(default)]
    pub areas: Vec<AreaRecord>,
    pub maps: Vec<AreaMap>,
    pub resources: Vec<ResourceRecord>,
    /// Decoded frames of the animated tile sets, named by their ROM address (not resources: they
    /// have no 8-byte header). Written by `tools/extract_content.py`.
    #[serde(default)]
    pub shared_tile_frames: Vec<SharedTileFrameRecord>,
    /// Every list E entry of every area record (record +0x10). Written by
    /// `tools/extract_content.py --all --list-e-only`; parsed by `area_spawns::parse_list_e`.
    #[serde(default)]
    pub list_e: Option<ListEManifest>,
}

/// The list E entries of the area records (`list_e` key of the manifest).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ListEManifest {
    pub record_size: usize,
    pub areas: Vec<ListEAreaRecord>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ListEAreaRecord {
    pub group: u8,
    pub area_id: u8,
    pub entries: Vec<ListEEntryRecord>,
}

/// One list E entry: the activation word, the record address (`0x........`), and the 0x18 record
/// bytes as hex.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ListEEntryRecord {
    pub index: usize,
    pub activation: u32,
    pub record_address: String,
    pub raw_hex: String,
}

/// One decoded frame of a shared tile set, `tile count * 64` bytes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct SharedTileFrameRecord {
    pub address: u32,
    pub size: usize,
    pub file: Option<PathBuf>,
    pub decoded_size: Option<usize>,
    pub sha256: Option<String>,
    pub decode_error: Option<String>,
}

/// The BG control words indexed by a map's render mode. Entry `n` holds BG0CNT to BG3CNT for
/// render mode `n`, before a map's per-layer offsets are added.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct BgControlTable {
    pub address: u32,
    pub entry_size: usize,
    pub entry_count: usize,
    pub entries: Vec<[u16; 4]>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct AreaRecord {
    pub group: u8,
    pub area_id: u8,
    pub address: u32,
    pub lists: Vec<AreaObjectList>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct AreaObjectList {
    pub index: usize,
    pub count: usize,
    pub pointer_array_address: u32,
    pub entry_addresses: Vec<u32>,
    #[serde(default)]
    pub entries: Vec<AreaObjectRecord>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct AreaObjectRecord {
    pub address: u32,
    pub factory_raw: Option<u32>,
    pub activation_raw: Option<u32>,
    pub raw_hex: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
pub struct GlobalAssets {
    pub bg_palette: Option<GlobalAssetRecord>,
    pub obj_palette: Option<GlobalAssetRecord>,
    pub bg_obj_palette: Option<GlobalAssetRecord>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct GlobalAssetRecord {
    pub address: u32,
    pub size: usize,
    pub format: String,
    pub file: PathBuf,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct RomIdentity {
    pub file_name: String,
    pub size: usize,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct AreaMap {
    pub group: u8,
    pub area_id: u8,
    pub selector: u8,
    pub descriptor: MapRecord,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct MapRecord {
    pub address: u32,
    pub dimensions_raw: [u16; 2],
    #[serde(default)]
    pub component_entries_raw: [u32; 4],
    #[serde(default)]
    pub components: Vec<MapComponentRecord>,
    #[serde(default)]
    pub tile_assembly: Option<TileAssemblyRecord>,
    pub layer_count: usize,
    pub layer_records_address: u32,
    pub layer_data_address: u32,
    pub auxiliary_data_raw: u32,
    #[serde(alias = "script_data_raw")]
    pub render_mode_raw: u32,
    /// Bytes +4 to +7 of the descriptor: one offset per BG layer, added to the table entry.
    #[serde(default)]
    pub bg_control_offsets: Option<[u8; 4]>,
    /// The `BgControlTable` entry for `render_mode_raw`, or `None` when the render mode has no
    /// entry in the table.
    #[serde(default)]
    pub bg_control_table_index: Option<usize>,
    pub layers: Vec<LayerRecord>,
    pub resources: HashMap<String, MapResourceRecord>,
    /// Animated tile sets the map uploads on entry, after its atlas (descriptor +0x0C and +0x10).
    #[serde(default)]
    pub shared_tile_sets: Vec<SharedTileSetRecord>,
}

/// A set of tiles written into character memory at `dest_tile` when the map is entered. Frame 0
/// is the initial contents; later frames are the animation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct SharedTileSetRecord {
    pub address: u32,
    pub frame_count: usize,
    pub tile_count: usize,
    pub dest_tile: u16,
    pub frames: Vec<SharedTileFrameRef>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct SharedTileFrameRef {
    pub index: usize,
    pub address: u32,
    pub delay: u16,
}

fn default_parallax() -> i32 {
    0x400
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct MapComponentRecord {
    pub index: usize,
    pub address: u32,
    pub factory_raw: Option<u32>,
    pub kind: String,
    #[serde(default)]
    pub grid_dimensions: Option<[u8; 2]>,
    #[serde(default = "default_parallax")]
    pub parallax_x: i32,
    #[serde(default = "default_parallax")]
    pub parallax_y: i32,
    #[serde(default)]
    pub offset_x: i32,
    #[serde(default)]
    pub offset_y: i32,
    pub resources: Vec<ComponentResourceRecord>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ComponentResourceRecord {
    pub index: usize,
    pub address: u32,
    #[serde(rename = "type", default)]
    pub resource_type: Option<u32>,
    pub output_size: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct TileAssemblyRecord {
    pub index_stream: MapResourceRecord,
    pub source_table_address: u32,
    #[serde(default)]
    pub selectors: Vec<u8>,
    #[serde(default)]
    pub sources: Vec<TileSourceRecord>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct TileSourceRecord {
    pub selector: u8,
    pub address: u32,
    #[serde(rename = "type", default)]
    pub resource_type: Option<u32>,
    pub output_size: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct LayerRecord {
    pub index: usize,
    pub address: u32,
    pub rect_words: [u32; 4],
    pub resource_ref_raw: u32,
    pub tile_offset: u16,
    pub field_0x16: u16,
    pub raw_hex: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct MapResourceRecord {
    pub address: u32,
    #[serde(rename = "type")]
    pub resource_type: Option<u32>,
    pub output_size: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ResourceRecord {
    pub address: u32,
    #[serde(rename = "type")]
    pub resource_type: u32,
    pub output_size: usize,
    pub uses: Vec<ResourceUse>,
    pub file: Option<PathBuf>,
    pub decoded_size: Option<usize>,
    pub sha256: Option<String>,
    pub decode_error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ResourceUse {
    pub group: u8,
    pub area_id: u8,
    pub selector: u8,
    pub role: String,
}

pub struct ContentBundle {
    pub manifest: ContentManifest,
    resources: HashMap<u32, Vec<u8>>,
    shared_tile_frames: HashMap<u32, Vec<u8>>,
    bg_palette: Option<Vec<u8>>,
    obj_palette: Option<Vec<u8>>,
    world_map_ground: Option<Vec<u8>>,
    tile_atlas_cache: std::sync::RwLock<HashMap<(u8, u8, u8), std::sync::Arc<IndexedTileAtlas>>>,
}

impl ContentBundle {
    pub fn load(root: &Path) -> Result<Self, ContentError> {
        let manifest_path = root.join("rom-content.json");
        let manifest: ContentManifest = serde_json::from_slice(&fs::read(manifest_path)?)?;
        if manifest.format != MANIFEST_FORMAT {
            return Err(ContentError::UnsupportedFormat(manifest.format));
        }

        let root = root.canonicalize()?;
        let legacy_palette = manifest.global_assets.bg_obj_palette.as_ref();
        let bg_palette = load_palette(
            &root,
            manifest
                .global_assets
                .bg_palette
                .as_ref()
                .or(legacy_palette),
        )?;
        let obj_palette = load_palette(
            &root,
            manifest
                .global_assets
                .obj_palette
                .as_ref()
                .or(legacy_palette),
        )?;
        let mut resources = HashMap::new();
        for record in &manifest.resources {
            let Some(relative_path) = record.file.as_deref() else {
                continue;
            };
            validate_relative_path(relative_path)?;
            let path = root.join(relative_path).canonicalize()?;
            if !path.starts_with(&root) {
                return Err(ContentError::InvalidAssetPath(
                    relative_path.display().to_string(),
                ));
            }
            let bytes = fs::read(path)?;
            let expected = record.decoded_size.unwrap_or(record.output_size);
            if bytes.len() != expected {
                return Err(ContentError::AssetSizeMismatch {
                    address: record.address,
                    expected,
                    actual: bytes.len(),
                });
            }
            if resources.insert(record.address, bytes).is_some() {
                return Err(ContentError::DuplicateResource(record.address));
            }
        }

        let mut shared_tile_frames = HashMap::new();
        for record in &manifest.shared_tile_frames {
            let Some(relative_path) = record.file.as_deref() else {
                continue;
            };
            validate_relative_path(relative_path)?;
            let path = root.join(relative_path).canonicalize()?;
            if !path.starts_with(&root) {
                return Err(ContentError::InvalidAssetPath(
                    relative_path.display().to_string(),
                ));
            }
            let bytes = fs::read(path)?;
            let expected = record.decoded_size.unwrap_or(record.size);
            if bytes.len() != expected {
                return Err(ContentError::AssetSizeMismatch {
                    address: record.address,
                    expected,
                    actual: bytes.len(),
                });
            }
            shared_tile_frames.insert(record.address, bytes);
        }

        let world_map_ground_path = root.join("world_map_ground.bin");
        let world_map_ground = fs::read(&world_map_ground_path)
            .ok()
            .filter(|bytes| bytes.len() == 448 * 320);

        Ok(Self {
            manifest,
            resources,
            shared_tile_frames,
            bg_palette,
            obj_palette,
            world_map_ground,
            tile_atlas_cache: std::sync::RwLock::new(HashMap::new()),
        })
    }

    pub fn map(&self, group: u8, area_id: u8, selector: u8) -> Option<&AreaMap> {
        self.manifest
            .maps
            .iter()
            .find(|map| map.group == group && map.area_id == area_id && map.selector == selector)
    }

    pub fn map_by_descriptor(&self, address: u32) -> Option<&AreaMap> {
        self.manifest
            .maps
            .iter()
            .find(|map| map.descriptor.address == address)
    }

    pub fn area_record(&self, group: u8, area_id: u8) -> Option<&AreaRecord> {
        self.manifest
            .areas
            .iter()
            .find(|area| area.group == group && area.area_id == area_id)
    }

    pub fn resource(&self, address: u32) -> Option<&[u8]> {
        self.resources.get(&address).map(Vec::as_slice)
    }

    /// The decoded bytes of one frame of a shared tile set, by the frame's ROM address.
    pub fn shared_tile_frame(&self, address: u32) -> Option<&[u8]> {
        self.shared_tile_frames.get(&address).map(Vec::as_slice)
    }

    pub fn collision_bitmap(&self, map: &AreaMap) -> Option<&[u8]> {
        let resource = map.descriptor.resources.get("resource_a")?;
        let bytes = self.resource(resource.address)?;
        (bytes.len() == 0x2000).then_some(bytes)
    }

    pub fn loaded_resource_count(&self) -> usize {
        self.resources.len()
    }

    pub fn bg_palette(&self) -> Option<&[u8]> {
        self.bg_palette.as_deref()
    }

    pub fn obj_palette(&self) -> Option<&[u8]> {
        self.obj_palette.as_deref()
    }

    pub fn bg_obj_palette(&self) -> Option<&[u8]> {
        self.obj_palette()
    }

    /// Extracted 448x320 (14x10 chunks of 32x32 8-bit affine tile indices) World Map `(0, 50, 1)`
    /// Earth ground surface from `comp 2` (`nine_slot_grid` `0x082AC500`).
    pub fn world_map_ground(&self) -> Option<&[u8]> {
        self.world_map_ground.as_deref()
    }

    pub fn assemble_map_tiles_cached(
        &self,
        map: &AreaMap,
    ) -> Result<std::sync::Arc<IndexedTileAtlas>, TileAssemblyError> {
        let key = (map.group, map.area_id, map.selector);
        if let Ok(guard) = self.tile_atlas_cache.read()
            && let Some(cached) = guard.get(&key)
        {
            return Ok(std::sync::Arc::clone(cached));
        }
        let assembled = std::sync::Arc::new(self.assemble_map_tiles(map)?);
        if let Ok(mut guard) = self.tile_atlas_cache.write() {
            guard.insert(key, std::sync::Arc::clone(&assembled));
        }
        Ok(assembled)
    }

    pub fn assemble_map_tiles(&self, map: &AreaMap) -> Result<IndexedTileAtlas, TileAssemblyError> {
        let Some(tile_assembly) = map.descriptor.tile_assembly.as_ref() else {
            return Err(TileAssemblyError::MissingIndexStream(0));
        };
        let index_address = tile_assembly.index_stream.address;
        let Some(index_stream) = self.resource(index_address) else {
            return Err(TileAssemblyError::MissingIndexStream(index_address));
        };
        let sources = tile_assembly
            .sources
            .iter()
            .filter_map(|source| {
                self.resource(source.address)
                    .map(|decoded_bytes| TileSource {
                        selector: source.selector,
                        decoded_bytes,
                    })
            })
            .collect::<Vec<_>>();
        let mut atlas = assemble_indexed_tiles(index_stream, &sources)?;
        for tile_set in &map.descriptor.shared_tile_sets {
            self.place_shared_tile_set(&mut atlas, tile_set)?;
        }
        Ok(atlas)
    }

    /// Writes frame 0 of a shared tile set into the atlas at its destination tile, the way the
    /// original uploads it after the map's own tiles (`FUN_08009bd4` at 0x08009BD4).
    fn place_shared_tile_set(
        &self,
        atlas: &mut IndexedTileAtlas,
        tile_set: &SharedTileSetRecord,
    ) -> Result<(), TileAssemblyError> {
        let Some(first_frame) = tile_set.frames.first() else {
            return Err(TileAssemblyError::MissingSharedTiles(tile_set.address));
        };
        let Some(bytes) = self.shared_tile_frame(first_frame.address) else {
            return Err(TileAssemblyError::MissingSharedTiles(first_frame.address));
        };
        let expected = tile_set.tile_count * TILE_BYTES;
        if bytes.len() != expected {
            return Err(TileAssemblyError::SharedTileSize {
                address: first_frame.address,
                expected,
                actual: bytes.len(),
            });
        }
        atlas.place_tiles(usize::from(tile_set.dest_tile), bytes)
    }

    pub fn compose_component_window(
        &self,
        map: &AreaMap,
        component_index: usize,
        offset_x_tiles: u8,
        offset_y_tiles: u8,
    ) -> Result<Vec<u8>, ComponentMapError> {
        let component = map
            .descriptor
            .components
            .iter()
            .find(|component| component.index == component_index)
            .ok_or(ComponentMapError::MissingComponent(component_index))?;
        let is_single_resource = component.kind == "single_resource";
        let is_resource_grid = component.kind == "resource_grid";
        if (!is_single_resource && !is_resource_grid)
            || component.resources.is_empty()
            || component.resources.len() > if is_single_resource { 1 } else { 4 }
            || (is_single_resource && component.resources[0].index != 0)
        {
            return Err(ComponentMapError::UnsupportedComponentKind {
                index: component_index,
                kind: component.kind.clone(),
            });
        }
        let mut chunks = [None; 4];
        for resource in &component.resources {
            if resource.index >= chunks.len() {
                return Err(ComponentMapError::UnsupportedComponentKind {
                    index: component_index,
                    kind: component.kind.clone(),
                });
            }
            chunks[resource.index] = Some(
                self.resource(resource.address)
                    .ok_or(ComponentMapError::MissingChunkResource(resource.address))?,
            );
        }
        let empty_chunk = [0; MAP_CHUNK_BYTES];
        let [chunk_0, chunk_1, chunk_2, chunk_3] =
            chunks.map(|chunk| chunk.unwrap_or(&empty_chunk));
        compose_chunk_window(
            [chunk_0, chunk_1, chunk_2, chunk_3],
            offset_x_tiles,
            offset_y_tiles,
        )
        .map_err(ComponentMapError::from)
    }

    /// The grid of 32x32 screenblock chunks a layer component covers. A `resource_grid` has the
    /// dimensions recorded by the extractor; a `single_resource` is one chunk, a 1x1 grid, since
    /// its factory stores one resource pointer (`0800897a`, one 2048-byte screenblock).
    pub fn resource_grid_dimensions(
        &self,
        map: &AreaMap,
        component_index: usize,
    ) -> Result<[u8; 2], ComponentMapError> {
        let component = map
            .descriptor
            .components
            .iter()
            .find(|component| component.index == component_index)
            .ok_or(ComponentMapError::MissingComponent(component_index))?;
        if component.kind == "single_resource" && component.resources.len() == 1 {
            return Ok([1, 1]);
        }
        let Some(dimensions) = component.grid_dimensions else {
            return Err(ComponentMapError::InvalidGridDimensions {
                index: component_index,
                width: 0,
                height: 0,
            });
        };
        let width = usize::from(dimensions[0]);
        let height = usize::from(dimensions[1]);
        if component.kind != "resource_grid" || width == 0 || height == 0 || width * height > 256 {
            return Err(ComponentMapError::InvalidGridDimensions {
                index: component_index,
                width,
                height,
            });
        }
        Ok(dimensions)
    }

    pub fn compose_resource_grid_window(
        &self,
        map: &AreaMap,
        component_index: usize,
        global_offset_x_tiles: usize,
        global_offset_y_tiles: usize,
    ) -> Result<Vec<u8>, ComponentMapError> {
        let dimensions = self.resource_grid_dimensions(map, component_index)?;
        let component = map
            .descriptor
            .components
            .iter()
            .find(|component| component.index == component_index)
            .ok_or(ComponentMapError::MissingComponent(component_index))?;
        let [grid_width, grid_height] = dimensions;
        let width = usize::from(grid_width);
        let height = usize::from(grid_height);
        let Some(resource_count) = width.checked_mul(height) else {
            return Err(ComponentMapError::InvalidGridDimensions {
                index: component_index,
                width,
                height,
            });
        };
        debug_assert_eq!(resource_count, width * height);
        if global_offset_x_tiles >= width * 32 || global_offset_y_tiles >= height * 32 {
            return Err(ComponentMapError::GridOffsetOutOfBounds {
                x: global_offset_x_tiles,
                y: global_offset_y_tiles,
                width,
                height,
            });
        }

        let grid_x = global_offset_x_tiles / 32;
        let grid_y = global_offset_y_tiles / 32;
        let offset_x = (global_offset_x_tiles % 32) as u8;
        let offset_y = (global_offset_y_tiles % 32) as u8;
        let mut chunks = [None; 4];
        for (window_y, window_x) in [(0usize, 0usize), (0, 1), (1, 0), (1, 1)] {
            let x = grid_x + window_x;
            let y = grid_y + window_y;
            if x >= width || y >= height {
                continue;
            }
            let resource_index = y * width + x;
            let resource = component
                .resources
                .iter()
                .find(|resource| resource.index == resource_index)
                .ok_or(ComponentMapError::UnsupportedComponentKind {
                    index: component_index,
                    kind: component.kind.clone(),
                })?;
            // A null pointer is a blank chunk, not a missing one: the original's streaming routine
            // (FUN_08007c12) points such a slot at the 2048-byte zero block at 0x08070808.
            chunks[window_y * 2 + window_x] = if resource.address == 0 {
                None
            } else {
                Some(
                    self.resource(resource.address)
                        .ok_or(ComponentMapError::MissingChunkResource(resource.address))?,
                )
            };
        }
        let empty_chunk = [0; MAP_CHUNK_BYTES];
        let [chunk_0, chunk_1, chunk_2, chunk_3] =
            chunks.map(|chunk| chunk.unwrap_or(&empty_chunk));
        compose_chunk_window([chunk_0, chunk_1, chunk_2, chunk_3], offset_x, offset_y)
            .map_err(ComponentMapError::from)
    }
}

fn load_palette(
    root: &Path,
    record: Option<&GlobalAssetRecord>,
) -> Result<Option<Vec<u8>>, ContentError> {
    let Some(record) = record else {
        return Ok(None);
    };
    validate_relative_path(&record.file)?;
    let path = root.join(&record.file).canonicalize()?;
    if !path.starts_with(root) {
        return Err(ContentError::InvalidAssetPath(
            record.file.display().to_string(),
        ));
    }
    let bytes = fs::read(path)?;
    if bytes.len() != 512 {
        return Err(ContentError::InvalidPaletteSize(bytes.len()));
    }
    Ok(Some(bytes))
}

fn validate_relative_path(path: &Path) -> Result<(), ContentError> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(ContentError::InvalidAssetPath(path.display().to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        AreaMap, ComponentMapError, ComponentResourceRecord, ContentBundle, ContentManifest,
        MAP_CHUNK_BYTES, MapComponentRecord, MapRecord, MapResourceRecord, RomIdentity,
        SharedTileFrameRef, SharedTileSetRecord, TileAssemblyRecord, TileSourceRecord,
    };
    use crate::tile_assembler::TileAssemblyError;
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn loads_distinct_bg_and_obj_palettes_from_the_content_bundle() {
        let directory = unique_temp_dir();
        fs::create_dir_all(directory.join("assets")).unwrap();
        fs::write(directory.join("assets/bg_palette.bin"), [1; 512]).unwrap();
        fs::write(directory.join("assets/obj_palette.bin"), [2; 512]).unwrap();
        let manifest = serde_json::json!({
            "format": "buus-fury-rom-content-v1",
            "rom": {"file_name": "test.gba", "size": 0, "sha256": "test"},
            "area_map_count": 0,
            "global_assets": {
                "bg_palette": {
                    "address": 0x0805632c_u32,
                    "size": 512,
                    "format": "bgr555",
                    "file": "assets/bg_palette.bin",
                    "sha256": "bg"
                },
                "obj_palette": {
                    "address": 0x0805652c_u32,
                    "size": 512,
                    "format": "bgr555",
                    "file": "assets/obj_palette.bin",
                    "sha256": "obj"
                }
            },
            "maps": [],
            "resources": []
        });
        fs::write(
            directory.join("rom-content.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        let bundle = ContentBundle::load(&directory).unwrap();

        assert_eq!(bundle.bg_palette(), Some(&[1; 512][..]));
        assert_eq!(bundle.obj_palette(), Some(&[2; 512][..]));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn composes_single_resource_components_as_one_chunk() {
        let address = 0x0800_1234;
        let mut resource = vec![0; 0x800];
        for (index, pair) in resource.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            pair.copy_from_slice(&(index as u16).to_le_bytes());
        }
        let bundle = bundle_with_component("single_resource", address, resource.clone());
        let map = bundle.map(0, 1, 1).unwrap();

        let screenblock = bundle.compose_component_window(map, 0, 0, 0).unwrap();

        assert_eq!(&screenblock[..0x800], &resource);
        assert!(screenblock[0x800..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn single_resource_components_are_a_one_chunk_grid() {
        let address = 0x0800_1234;
        let resource = vec![0x5a; 0x800];
        let bundle = bundle_with_component("single_resource", address, resource.clone());
        let map = bundle.map(0, 1, 1).unwrap();

        assert_eq!(bundle.resource_grid_dimensions(map, 0).unwrap(), [1, 1]);
        let window = bundle.compose_resource_grid_window(map, 0, 0, 0).unwrap();
        assert_eq!(window, resource);
        assert!(matches!(
            bundle.compose_resource_grid_window(map, 0, 32, 0),
            Err(ComponentMapError::GridOffsetOutOfBounds { .. })
        ));
    }

    #[test]
    fn rejects_single_resource_components_with_unresolved_resource_slots() {
        let address = 0x0800_1234;
        let bundle = bundle_with_component("single_resource", address, vec![0; 0x800]);
        let mut map = bundle.manifest.maps[0].clone();
        map.descriptor.components[0].resources[0].index = 1;

        assert!(bundle.compose_component_window(&map, 0, 0, 0).is_err());
    }

    #[test]
    fn exposes_grid_dimensions_and_composes_global_offset_across_a_large_grid() {
        let (bundle, map) = bundle_with_grid(3, 2);

        assert_eq!(bundle.resource_grid_dimensions(&map, 0).unwrap(), [3, 2]);
        let first_window = bundle.compose_resource_grid_window(&map, 0, 0, 0).unwrap();
        assert_eq!(entry(&first_window, 0, 0), 1);
        assert_eq!(entry(&first_window, 31, 0), 1);
        assert_eq!(entry(&first_window, 0, 31), 1);
        assert_eq!(entry(&first_window, 31, 31), 1);

        let middle_window = bundle
            .compose_resource_grid_window(&map, 0, 33, 33)
            .unwrap();
        assert_eq!(entry(&middle_window, 0, 1), 6);
        assert_eq!(entry(&middle_window, 1, 1), 5);
        assert_eq!(entry(&middle_window, 0, 0), 0);
        assert_eq!(entry(&middle_window, 1, 0), 0);
    }

    #[test]
    fn resource_grid_window_selects_row_major_chunks_and_zero_fills_grid_edges() {
        let (bundle, map) = bundle_with_grid(3, 2);
        let window = bundle
            .compose_resource_grid_window(&map, 0, 65, 33)
            .unwrap();

        assert_eq!(entry(&window, 0, 0), 0);
        assert_eq!(entry(&window, 0, 1), 0);
        assert_eq!(entry(&window, 1, 0), 0);
        assert_eq!(entry(&window, 1, 1), 6);
    }

    #[test]
    fn null_grid_entries_compose_as_blank_chunks() {
        let (mut bundle, mut map) = bundle_with_grid(3, 2);
        map.descriptor.components[0].resources[0].address = 0;
        bundle.manifest.maps = vec![map.clone()];

        let null_chunk = bundle.compose_resource_grid_window(&map, 0, 0, 0).unwrap();
        assert!(null_chunk.iter().all(|&byte| byte == 0));
        let next_chunk = bundle.compose_resource_grid_window(&map, 0, 32, 0).unwrap();
        assert_eq!(entry(&next_chunk, 0, 0), 2);
    }

    #[test]
    fn rejects_global_offsets_outside_grid_chunk_extent() {
        let (bundle, map) = bundle_with_grid(3, 2);

        assert!(bundle.compose_resource_grid_window(&map, 0, 96, 0).is_err());
        assert!(bundle.compose_resource_grid_window(&map, 0, 0, 64).is_err());
    }

    fn bundle_with_grid(width: u8, height: u8) -> (ContentBundle, AreaMap) {
        let component_address = 0x0800_2000;
        let resources = (0..usize::from(width) * usize::from(height))
            .map(|index| ComponentResourceRecord {
                index,
                address: component_address + (index as u32 + 1) * 0x1000,
                resource_type: Some(1),
                output_size: Some(MAP_CHUNK_BYTES),
            })
            .collect::<Vec<_>>();
        let component = MapComponentRecord {
            index: 0,
            address: component_address,
            factory_raw: Some(0x0800_8087),
            kind: "resource_grid".to_owned(),
            grid_dimensions: Some([width, height]),
            parallax_x: 0x400,
            parallax_y: 0x400,
            offset_x: 0,
            offset_y: 0,
            resources: resources.clone(),
        };
        let map = AreaMap {
            group: 0,
            area_id: 1,
            selector: 1,
            descriptor: MapRecord {
                address: component_address + 0x100,
                dimensions_raw: [1, 1],
                component_entries_raw: [0; 4],
                components: vec![component],
                tile_assembly: None,
                layer_count: 0,
                layer_records_address: 0,
                layer_data_address: 0,
                auxiliary_data_raw: 0,
                render_mode_raw: 0,
                bg_control_offsets: None,
                bg_control_table_index: None,
                layers: Vec::new(),
                resources: HashMap::new(),
                shared_tile_sets: Vec::new(),
            },
        };
        let data = resources
            .into_iter()
            .map(|resource| {
                let value = (resource.index + 1) as u16;
                let bytes = value
                    .to_le_bytes()
                    .into_iter()
                    .cycle()
                    .take(MAP_CHUNK_BYTES)
                    .collect();
                (resource.address, bytes)
            })
            .collect();
        let bundle = ContentBundle {
            manifest: ContentManifest {
                format: "buus-fury-rom-content-v1".to_owned(),
                rom: RomIdentity {
                    file_name: "test.gba".to_owned(),
                    size: 0,
                    sha256: String::new(),
                },
                area_map_count: 1,
                global_assets: Default::default(),
                bg_control_table: None,
                areas: Vec::new(),
                maps: vec![map.clone()],
                resources: Vec::new(),
                shared_tile_frames: Vec::new(),
                list_e: None,
            },
            resources: data,
            shared_tile_frames: HashMap::new(),
            bg_palette: None,
            obj_palette: None,
            world_map_ground: None,
            tile_atlas_cache: std::sync::RwLock::new(HashMap::new()),
        };
        (bundle, map)
    }

    fn entry(screenblock: &[u8], x: usize, y: usize) -> u16 {
        let offset = (y * 32 + x) * 2;
        u16::from_le_bytes([screenblock[offset], screenblock[offset + 1]])
    }

    fn bundle_with_component(kind: &str, address: u32, bytes: Vec<u8>) -> ContentBundle {
        let component = MapComponentRecord {
            index: 0,
            address: address + 0x100,
            factory_raw: None,
            kind: kind.to_owned(),
            grid_dimensions: None,
            parallax_x: 0x400,
            parallax_y: 0x400,
            offset_x: 0,
            offset_y: 0,
            resources: vec![ComponentResourceRecord {
                index: 0,
                address,
                resource_type: Some(1),
                output_size: Some(bytes.len()),
            }],
        };
        let map = AreaMap {
            group: 0,
            area_id: 1,
            selector: 1,
            descriptor: MapRecord {
                address: address + 0x200,
                dimensions_raw: [1, 1],
                component_entries_raw: [0; 4],
                components: vec![component],
                tile_assembly: None,
                layer_count: 0,
                layer_records_address: 0,
                layer_data_address: 0,
                auxiliary_data_raw: 0,
                render_mode_raw: 0,
                bg_control_offsets: None,
                bg_control_table_index: None,
                layers: Vec::new(),
                resources: HashMap::new(),
                shared_tile_sets: Vec::new(),
            },
        };
        let mut resources = HashMap::new();
        resources.insert(address, bytes);
        ContentBundle {
            manifest: ContentManifest {
                format: "buus-fury-rom-content-v1".to_owned(),
                rom: RomIdentity {
                    file_name: "test.gba".to_owned(),
                    size: 0,
                    sha256: String::new(),
                },
                area_map_count: 1,
                global_assets: Default::default(),
                bg_control_table: None,
                areas: Vec::new(),
                maps: vec![map],
                resources: Vec::new(),
                shared_tile_frames: Vec::new(),
                list_e: None,
            },
            resources,
            shared_tile_frames: HashMap::new(),
            bg_palette: None,
            obj_palette: None,
            world_map_ground: None,
            tile_atlas_cache: std::sync::RwLock::new(HashMap::new()),
        }
    }

    /// A map whose index stream names one tile from one source, with one shared tile set of
    /// `tile_count` tiles at tile 4. `frame` is the frame's decoded bytes, or `None` for a frame
    /// that is not in the bundle.
    fn bundle_with_shared_tiles(
        tile_count: usize,
        frame: Option<Vec<u8>>,
    ) -> (ContentBundle, AreaMap) {
        let base = 0x0800_4000;
        let index_address = base;
        let source_address = base + 0x100;
        let frame_address = base + 0x200;
        let mut resources = HashMap::new();
        resources.insert(index_address, vec![0, 0]);
        resources.insert(source_address, vec![0x11; 64]);
        let mut shared_tile_frames = HashMap::new();
        if let Some(bytes) = frame {
            shared_tile_frames.insert(frame_address, bytes);
        }
        let map = AreaMap {
            group: 0,
            area_id: 1,
            selector: 1,
            descriptor: MapRecord {
                address: base + 0x300,
                dimensions_raw: [1, 1],
                component_entries_raw: [0; 4],
                components: Vec::new(),
                tile_assembly: Some(TileAssemblyRecord {
                    index_stream: MapResourceRecord {
                        address: index_address,
                        resource_type: None,
                        output_size: None,
                    },
                    source_table_address: 0,
                    selectors: vec![0],
                    sources: vec![TileSourceRecord {
                        selector: 0,
                        address: source_address,
                        resource_type: None,
                        output_size: None,
                    }],
                }),
                layer_count: 0,
                layer_records_address: 0,
                layer_data_address: 0,
                auxiliary_data_raw: 0,
                render_mode_raw: 0,
                bg_control_offsets: None,
                bg_control_table_index: None,
                layers: Vec::new(),
                resources: HashMap::new(),
                shared_tile_sets: vec![SharedTileSetRecord {
                    address: base + 0x280,
                    frame_count: 1,
                    tile_count,
                    dest_tile: 4,
                    frames: vec![SharedTileFrameRef {
                        index: 0,
                        address: frame_address,
                        delay: 10,
                    }],
                }],
            },
        };
        let bundle = ContentBundle {
            manifest: ContentManifest {
                format: "buus-fury-rom-content-v1".to_owned(),
                rom: RomIdentity {
                    file_name: "test.gba".to_owned(),
                    size: 0,
                    sha256: String::new(),
                },
                area_map_count: 1,
                global_assets: Default::default(),
                bg_control_table: None,
                areas: Vec::new(),
                maps: vec![map.clone()],
                resources: Vec::new(),
                shared_tile_frames: Vec::new(),
                list_e: None,
            },
            resources,
            shared_tile_frames,
            bg_palette: None,
            obj_palette: None,
            world_map_ground: None,
            tile_atlas_cache: std::sync::RwLock::new(HashMap::new()),
        };
        (bundle, map)
    }

    #[test]
    fn places_shared_tile_frames_at_their_destination_after_the_index_stream() {
        let (bundle, map) = bundle_with_shared_tiles(2, Some(vec![0x22; 128]));
        let atlas = bundle.assemble_map_tiles(&map).unwrap();
        assert_eq!(atlas.bytes.len(), 6 * 64);
        assert_eq!(&atlas.bytes[..64], &[0x11; 64][..]);
        assert_eq!(&atlas.bytes[64..256], &[0; 192][..]);
        assert_eq!(&atlas.bytes[256..], &[0x22; 128][..]);
    }

    #[test]
    fn reports_a_shared_tile_frame_missing_from_the_bundle() {
        let (bundle, map) = bundle_with_shared_tiles(1, None);
        assert_eq!(
            bundle.assemble_map_tiles(&map).unwrap_err(),
            TileAssemblyError::MissingSharedTiles(0x0800_4200)
        );
    }

    #[test]
    fn reports_a_shared_tile_frame_whose_size_does_not_match_its_tile_count() {
        let (bundle, map) = bundle_with_shared_tiles(2, Some(vec![0x22; 64]));
        assert_eq!(
            bundle.assemble_map_tiles(&map).unwrap_err(),
            TileAssemblyError::SharedTileSize {
                address: 0x0800_4200,
                expected: 128,
                actual: 64,
            }
        );
    }

    #[test]
    fn real_map_with_shared_tiles_fills_the_atlas_to_screenblock_28() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let bundle = ContentBundle::load(&root).unwrap();
        let map = bundle.map(0, 12, 1).unwrap();
        let atlas = bundle.assemble_map_tiles(map).unwrap();
        assert_eq!(atlas.bytes.len(), 896 * 64);
        let sets = &map.descriptor.shared_tile_sets;
        assert_eq!(
            sets.iter()
                .map(|set| (set.dest_tile, set.tile_count))
                .collect::<Vec<_>>(),
            [(892, 4), (890, 2), (886, 4), (870, 16), (863, 7)]
        );
        for set in sets {
            let frame = bundle.shared_tile_frame(set.frames[0].address).unwrap();
            let start = usize::from(set.dest_tile) * 64;
            assert_eq!(&atlas.bytes[start..start + frame.len()], frame);
        }
    }

    #[test]
    fn real_field_entry_map_has_no_shared_tiles() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let bundle = ContentBundle::load(&root).unwrap();
        let map = bundle.map(1, 1, 1).unwrap();
        assert!(map.descriptor.shared_tile_sets.is_empty());
        let atlas = bundle.assemble_map_tiles(map).unwrap();
        assert_eq!(atlas.bytes.len(), atlas.origins.len() * 64);
    }

    fn unique_temp_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("buus-fury-content-{}-{nonce}", std::process::id()))
    }
}
