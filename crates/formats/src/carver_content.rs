//! Pure-Rust GBA ROM `content/` Asset & Map Carver for *Dragon Ball Z: Buu's Fury* (US).
//!
//! Carves the complete `content/` asset tree directly from raw 8 MiB GBA ROM bytes into
//! `Vec<crate::carver::VirtualFile>` with zero external crates beyond `crates/formats/Cargo.toml`
//! so `ContentBundle::load` and `FieldScene::load` succeed 100% from a raw `.gba` cartridge.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use crate::area::{
    AREA_ENTRY_SIZE, AREA_MAP_POINTERS_OFFSET, AREA_TABLE_ADDRESS, AREA_TABLE_COUNT,
    MAP_DESCRIPTOR_SIZE, MAP_LAYER_RECORD_SIZE,
};
use crate::area_music::SONG_COUNT;
use crate::area_spawns::{
    FIELD_OBJECT_FACTORY, LIST_E_RECORD_SIZE, PARAM_OBJECT_FACTORY, POSITIONED_SPRITE_FACTORY,
    SPAWN_ENTRY_SIZE, parse_list_e,
};
use crate::bytecode::BytecodeTable;
use crate::carver::VirtualFile;
use crate::combat::CombatTables;
use crate::defeat_packages::DefeatPackages;
use crate::dialogue_text::{LineRef, decode_pool, line_units};
use crate::game_state::GameState;
use crate::interaction::{OwnCommand, TalkTable, WalkerRecord, WalkersFile};
use crate::items::{ITEM_COUNT, ITEM_RECORD_SIZE, ITEM_TABLE_ADDRESS, ItemTable};
use crate::object_types::{
    COMPONENT_TABLE_ADDRESS, OBJECT_PROFILE_COUNT, OBJECT_PROFILE_RESOURCE_BASE,
    OBJECT_PROFILE_TABLE_ADDRESS, OBJECT_TYPE_COUNT, OBJECT_TYPE_RECORD_SIZE,
    OBJECT_TYPE_TABLE_ADDRESS, profile_index_for_resource,
};
use crate::resource::{decode_packed_stream, decode_resource};
use crate::sequence::SequenceSet;
use crate::story_plan;
use crate::supplies::SUPPLY_COUNT;
use crate::transitions::TriggerTable;
use crate::zone_triggers::ZoneTable;

const ROM_BASE: u32 = 0x0800_0000;

const BG_PALETTE_ADDRESS: u32 = 0x0805_632C;
const OBJ_PALETTE_ADDRESS: u32 = 0x0805_652C;
const PALETTE_BYTES: usize = 512;

const BG_CONTROL_TABLE_ADDRESS: u32 = 0x0807_16D8;
const BG_CONTROL_ENTRY_COUNT: usize = 2;

const DOOR_MASK_TABLE_ADDRESS: u32 = 0x0807_07BC;
const EDGE_MASK_TABLE_ADDRESS: u32 = 0x0807_07D8;

const STRING_TABLE_PTRS: u32 = 0x0806_BCE8;
const STRING_COUNT: usize = 1534;

const SCRIPT_TABLE_ADDRESS: u32 = 0x0879_B704;
const DIALOGUE_POOL_TABLE: u32 = 0x087B_5B64;
const DIALOGUE_POOL_COUNT: usize = 7;
const PACKAGE_COUNT: usize = (0x0879_BF2C - 0x0879_B704) / 4;

const SUPPLY_TABLE_ADDRESS: u32 = 0x083B_D2F8;
const SUPPLY_RECORD_SIZE: usize = 52;

const INSTANT_TRANSMISSION_TABLE_ADDRESS: u32 = 0x0871_E0A4;

const EXP_TABLE_ADDRESS: u32 = 0x086B_7084;
const EXP_FIRST_LEVEL: u8 = 50;
const EXP_COUNT: usize = 151;
const GROWTH_PROFILE_ADDRESS: u32 = 0x086B_72E0;
const CHARACTER_TABLE_ADDRESS: u32 = 0x086B_82EC;
const CHARACTER_TABLE_COUNT: usize = 54;
const CHARACTER_RECORD_SIZE: usize = 24;
const TEMPLATE_TABLE_ADDRESS: u32 = 0x086F_DA4C;
const TEMPLATE_COUNT: usize = 9;
const TEMPLATE_RECORD_SIZE: usize = 18;
const HIT_SCALE_POOL_ADDR: u32 = 0x0800_EB40;
const REGEN_ACTIVE_KI_POOL_ADDR: u32 = 0x0800_E3A8;
const REGEN_OTHER_POOL_ADDR: u32 = 0x0800_E3AC;

const COMPONENT_TABLE_COUNT: usize = 827;

const DEFEAT_CLOSURE_FN: u32 = 0x0800_424F;
const SAVE_CIRCLE_FACTORY: u32 = 0x0800_7499;
const SAVE_CIRCLE_PACKAGE: u16 = 11;

const LIST_E_EDGE_FACTORY: u32 = 0x0800_7675;
const DOOR_071F8_FACTORY: u32 = 0x0800_72CD;

const COMP_RESOURCE_GRID: u32 = 0x0800_8087;
const COMP_RESOURCE_GRID_ALT: u32 = 0x0800_7B63;
const COMP_TILEMAP_CONTROLLER: u32 = 0x0800_7A41;
const COMP_SINGLE_RESOURCE: u32 = 0x0800_897B;
const COMP_NINE_SLOT_GRID: u32 = 0x0800_88BD;

const MAX_BYTECODE_WINDOW: usize = 4096;

/// Carves the complete `content/` asset tree from a raw US *Buu's Fury* GBA ROM image.
///
/// Missing or zeroed ROM tables (such as synthetic header-only test ROMs) are skipped gracefully.
pub fn carve_content(
    rom_bytes: &[u8],
    out: &mut Vec<VirtualFile>,
    on_progress: &mut dyn FnMut(f32, &str),
) {
    on_progress(0.05, "Carving content palettes...");
    let bg_pal_sha = carve_palette(
        rom_bytes,
        BG_PALETTE_ADDRESS,
        "content/assets/bg_palette.bin",
        out,
    );
    let obj_pal_sha = carve_palette(
        rom_bytes,
        OBJ_PALETTE_ADDRESS,
        "content/assets/obj_palette.bin",
        out,
    );

    on_progress(0.10, "Carving areas, maps & compressed map resources...");
    let Some(area_table_bytes) = rom_slice(
        rom_bytes,
        AREA_TABLE_ADDRESS,
        AREA_TABLE_COUNT * AREA_ENTRY_SIZE,
    ) else {
        return;
    };
    if !area_table_bytes.iter().any(|&b| b != 0) {
        return;
    }

    let script_packages = read_script_package_map(rom_bytes);

    let mut carved = CarveState::new(rom_bytes, &script_packages);
    carved.parse_areas_and_maps(on_progress);
    carved.decode_resources_and_shared_tiles(out, on_progress);
    carved.parse_object_types_and_sprites(on_progress);
    carved.collect_bytecode_programs();

    on_progress(0.75, "Writing content/rom-content.json...");
    let manifest_bytes = carved.build_manifest_json(bg_pal_sha.as_deref(), obj_pal_sha.as_deref());
    push_unique(out, "content/rom-content.json", manifest_bytes.clone());

    on_progress(0.80, "Carving gameplay & dialogue JSON tables...");
    carve_area_music(rom_bytes, &carved.areas, out);
    let combat_bytes = carve_combat(rom_bytes, out);
    let items_bytes = carve_items(rom_bytes, out);
    carve_supplies(rom_bytes, out);
    carve_instant_transmission(rom_bytes, out);
    let defeat_bytes = carved.carve_defeat_packages(out);
    carved.carve_save_points(out);
    let talk_bytes = carved.carve_talk(out);
    carved.carve_technique_doors(out);
    carved.carve_object_roles(out);

    on_progress(0.92, "Deriving talk-walkers.json...");
    if let (Some(combat), Some(items), Some(defeat), Some(talk)) =
        (combat_bytes, items_bytes, defeat_bytes, talk_bytes)
    {
        carve_talk_walkers(
            rom_bytes,
            &manifest_bytes,
            &combat,
            &items,
            &defeat,
            &talk,
            out,
        );
    }

    on_progress(1.0, "Content & map carving complete.");
}

fn push_unique(out: &mut Vec<VirtualFile>, rel_path: impl Into<String>, bytes: Vec<u8>) {
    let rel_path = rel_path.into();
    if out.iter().any(|file| file.rel_path == rel_path) {
        return;
    }
    out.push(VirtualFile { rel_path, bytes });
}

fn carve_palette(
    rom_bytes: &[u8],
    address: u32,
    rel_path: &str,
    out: &mut Vec<VirtualFile>,
) -> Option<String> {
    let slice = rom_slice(rom_bytes, address, PALETTE_BYTES)?;
    if !slice.iter().any(|&b| b != 0) {
        return None;
    }
    let sha = sha256_hex(slice);
    push_unique(out, rel_path, slice.to_vec());
    Some(sha)
}

#[derive(Clone)]
struct ParsedResourceUse {
    group: u8,
    area_id: u8,
    selector: u8,
    role: String,
}

#[derive(Clone)]
struct ParsedArea {
    group: u8,
    area_id: u8,
    address: u32,
    list_e_count: u8,
    list_e_ptr: u32,
    lists: [ParsedObjectList; 4],
    technique_word: u8,
    music_word: u32,
    enter_script: u32,
    exit_script: u32,
    selectors: Vec<u8>,
}

#[derive(Clone)]
struct ParsedObjectList {
    index: usize,
    count: usize,
    pointer_array_address: u32,
    entry_addresses: Vec<u32>,
    entries: Vec<ParsedSpawnEntry>,
}

#[derive(Clone)]
struct ParsedSpawnEntry {
    address: u32,
    factory_raw: u32,
    activation_raw: u32,
    raw: [u8; SPAWN_ENTRY_SIZE],
}

#[derive(Clone)]
struct ParsedLayer {
    index: usize,
    address: u32,
    rect_words: [u32; 4],
    resource_ref_raw: u32,
    tile_offset: u16,
    field_0x16: u16,
    raw: [u8; MAP_LAYER_RECORD_SIZE],
}

#[derive(Clone)]
struct ParsedSharedTileSet {
    address: u32,
    frame_count: usize,
    tile_count: usize,
    dest_tile: u16,
    frames: Vec<ParsedSharedTileFrameRef>,
}

#[derive(Clone)]
struct ParsedSharedTileFrameRef {
    index: usize,
    address: u32,
    delay: u16,
}

struct ParsedMap {
    group: u8,
    area_id: u8,
    selector: u8,
    address: u32,
    dimensions_raw: [u16; 2],
    bg_control_offsets: [u8; 4],
    bg_control_table_index: Option<usize>,
    component_entries_raw: [u32; 4],
    components: Vec<Value>,
    tile_assembly: Option<Value>,
    layer_count: usize,
    layer_records_address: u32,
    layer_data_address: u32,
    auxiliary_data_raw: u32,
    render_mode_raw: u32,
    resource_a: u32,
    resource_b: u32,
    layers: Vec<ParsedLayer>,
    shared_tile_sets: Vec<ParsedSharedTileSet>,
    spawn_trigger_ptrs: Vec<u32>,
}

struct ParsedComponentEntry {
    index: u32,
    tree: Value,
}

struct CarveState<'a> {
    rom: &'a [u8],
    script_packages: &'a BTreeMap<u32, u16>,
    bg_control_entries: Vec<[u16; 4]>,
    areas: Vec<ParsedArea>,
    maps: Vec<ParsedMap>,
    resource_uses: BTreeMap<u32, Vec<ParsedResourceUse>>,
    decoded_resources: BTreeMap<u32, (u32, usize, Vec<u8>)>,
    resource_errors: BTreeMap<u32, (u32, usize, String)>,
    shared_frame_sizes: BTreeMap<u32, usize>,
    decoded_shared_frames: BTreeMap<u32, Vec<u8>>,
    shared_frame_errors: BTreeMap<u32, String>,
    object_types_raw: Vec<u8>,
    components: Vec<ParsedComponentEntry>,
    object_sprites_json: Value,
    type_roles_info: Vec<(u16, u32, u32, u32)>,
    bytecode_area_scripts: Vec<Value>,
    bytecode_programs: Vec<Value>,
}

impl<'a> CarveState<'a> {
    fn new(rom: &'a [u8], script_packages: &'a BTreeMap<u32, u16>) -> Self {
        let mut bg_control_entries = Vec::with_capacity(BG_CONTROL_ENTRY_COUNT);
        for idx in 0..BG_CONTROL_ENTRY_COUNT {
            let addr = BG_CONTROL_TABLE_ADDRESS + (idx as u32) * 8;
            if let (Some(b0), Some(b1), Some(b2), Some(b3)) = (
                read_rom_u16(rom, addr),
                read_rom_u16(rom, addr + 2),
                read_rom_u16(rom, addr + 4),
                read_rom_u16(rom, addr + 6),
            ) {
                bg_control_entries.push([b0, b1, b2, b3]);
            }
        }
        Self {
            rom,
            script_packages,
            bg_control_entries,
            areas: Vec::new(),
            maps: Vec::new(),
            resource_uses: BTreeMap::new(),
            decoded_resources: BTreeMap::new(),
            resource_errors: BTreeMap::new(),
            shared_frame_sizes: BTreeMap::new(),
            decoded_shared_frames: BTreeMap::new(),
            shared_frame_errors: BTreeMap::new(),
            object_types_raw: Vec::new(),
            components: Vec::new(),
            object_sprites_json: Value::Null,
            type_roles_info: Vec::new(),
            bytecode_area_scripts: Vec::new(),
            bytecode_programs: Vec::new(),
        }
    }

    fn record_resource_use(&mut self, addr: u32, group: u8, area_id: u8, selector: u8, role: &str) {
        if !is_rom_pointer(self.rom, addr) {
            return;
        }
        self.resource_uses
            .entry(addr)
            .or_default()
            .push(ParsedResourceUse {
                group,
                area_id,
                selector,
                role: role.to_string(),
            });
    }

    fn resource_meta_json(&self, addr: u32) -> Value {
        if addr == 0 {
            return json!({ "address": 0 });
        }
        let kind = read_rom_u32(self.rom, addr).unwrap_or(0);
        let out_size = read_rom_u32(self.rom, addr + 4).unwrap_or(0) as usize;
        json!({
            "address": addr,
            "type": kind,
            "output_size": out_size,
        })
    }

    fn parse_areas_and_maps(&mut self, on_progress: &mut dyn FnMut(f32, &str)) {
        for idx in 0..AREA_TABLE_COUNT {
            let addr = AREA_TABLE_ADDRESS + (idx as u32) * (AREA_ENTRY_SIZE as u32);
            let Some(entry) = rom_slice(self.rom, addr, AREA_ENTRY_SIZE) else {
                break;
            };
            let group = entry[0];
            let area_id = entry[1];
            let map_count = entry[2];
            let list_e_count = entry[3];
            let list_counts = [entry[4], entry[5], entry[6], entry[7]];
            let technique_word = entry[8];
            let list_e_ptr = u32::from_le_bytes([entry[0x10], entry[0x11], entry[0x12], entry[0x13]]);
            let list_ptrs = [
                u32::from_le_bytes([entry[0x14], entry[0x15], entry[0x16], entry[0x17]]),
                u32::from_le_bytes([entry[0x18], entry[0x19], entry[0x1A], entry[0x1B]]),
                u32::from_le_bytes([entry[0x1C], entry[0x1D], entry[0x1E], entry[0x1F]]),
                u32::from_le_bytes([entry[0x20], entry[0x21], entry[0x22], entry[0x23]]),
            ];
            let music_word =
                u32::from_le_bytes([entry[0x24], entry[0x25], entry[0x26], entry[0x27]]);
            let map_ptrs_addr = u32::from_le_bytes([
                entry[AREA_MAP_POINTERS_OFFSET],
                entry[AREA_MAP_POINTERS_OFFSET + 1],
                entry[AREA_MAP_POINTERS_OFFSET + 2],
                entry[AREA_MAP_POINTERS_OFFSET + 3],
            ]);
            let enter_script =
                u32::from_le_bytes([entry[0x30], entry[0x31], entry[0x32], entry[0x33]]);
            let exit_script =
                u32::from_le_bytes([entry[0x34], entry[0x35], entry[0x36], entry[0x37]]);

            let lists = std::array::from_fn(|li| {
                let count = usize::from(list_counts[li]);
                let ptr_arr = list_ptrs[li];
                let mut entry_addresses = Vec::with_capacity(count);
                let mut entries = Vec::new();
                if count > 0 && is_rom_pointer(self.rom, ptr_arr) {
                    for ei in 0..count {
                        let e_addr = read_rom_u32(self.rom, ptr_arr + (ei as u32) * 4).unwrap_or(0);
                        entry_addresses.push(e_addr);
                        if li == 0
                            && let Some(raw_slice) = rom_slice(self.rom, e_addr, SPAWN_ENTRY_SIZE)
                            && let Ok(raw) = <[u8; SPAWN_ENTRY_SIZE]>::try_from(raw_slice)
                        {
                            let factory_raw =
                                u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                            let activation_raw =
                                u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                            entries.push(ParsedSpawnEntry {
                                address: e_addr,
                                factory_raw,
                                activation_raw,
                                raw,
                            });
                        }
                    }
                }
                ParsedObjectList {
                    index: li,
                    count,
                    pointer_array_address: ptr_arr,
                    entry_addresses,
                    entries,
                }
            });

            let mut selectors = Vec::with_capacity(usize::from(map_count));
            for sel in 1..=map_count {
                selectors.push(sel);
                if is_rom_pointer(self.rom, map_ptrs_addr)
                    && let Some(desc_addr) =
                        read_rom_u32(self.rom, map_ptrs_addr + (u32::from(sel) - 1) * 4)
                    && is_rom_pointer(self.rom, desc_addr)
                    && let Some(parsed_map) = self.parse_map(group, area_id, sel, desc_addr)
                {
                    self.maps.push(parsed_map);
                }
            }

            self.areas.push(ParsedArea {
                group,
                area_id,
                address: addr,
                list_e_count,
                list_e_ptr,
                lists,
                technique_word,
                music_word,
                enter_script,
                exit_script,
                selectors,
            });
        }
        on_progress(
            0.22,
            &format!(
                "Parsed {} areas & {} maps; decoding {} resources...",
                self.areas.len(),
                self.maps.len(),
                self.resource_uses.len()
            ),
        );
    }

    fn parse_map(
        &mut self,
        group: u8,
        area_id: u8,
        selector: u8,
        desc_addr: u32,
    ) -> Option<ParsedMap> {
        let desc = rom_slice(self.rom, desc_addr, MAP_DESCRIPTOR_SIZE)?;
        let bg_control_offsets = [desc[4], desc[5], desc[6], desc[7]];
        let dimensions_raw = [
            u16::from_le_bytes([desc[8], desc[9]]),
            u16::from_le_bytes([desc[10], desc[11]]),
        ];
        let shared_count = read_u32(desc, 0x0C) as usize;
        let shared_ptr = read_u32(desc, 0x10);
        let component_entries_raw = [
            read_u32(desc, 0x14),
            read_u32(desc, 0x18),
            read_u32(desc, 0x1C),
            read_u32(desc, 0x20),
        ];
        let layer_count = read_u32(desc, 0x24) as usize;
        let layer_records_address = read_u32(desc, 0x28);
        let layer_data_address = read_u32(desc, 0x2C);
        let auxiliary_data_raw = read_u32(desc, 0x30);
        let resource_a = read_u32(desc, 0x34);
        let resource_b = read_u32(desc, 0x38);
        let render_mode_raw = read_u32(desc, 0x3C);
        let spawn_count = read_u32(desc, 0x40) as usize;
        let spawn_ptr_array = read_u32(desc, 0x44);
        let index_stream_addr = read_u32(desc, 0x48);
        let source_table_addr = read_u32(desc, 0x4C);

        let bg_control_table_index =
            usize::try_from(render_mode_raw)
                .ok()
                .filter(|&idx| idx < self.bg_control_entries.len());

        // Components
        let mut components = Vec::with_capacity(4);
        for (comp_idx, &comp_addr) in component_entries_raw.iter().enumerate() {
            if !is_rom_pointer(self.rom, comp_addr) {
                continue;
            }
            if let Some(comp_json) =
                self.parse_component(group, area_id, selector, comp_idx, comp_addr)
            {
                components.push(comp_json);
            }
        }

        // Layer data, resource_a, resource_b
        self.record_resource_use(layer_data_address, group, area_id, selector, "layer_data");
        self.record_resource_use(resource_a, group, area_id, selector, "resource_a");
        self.record_resource_use(resource_b, group, area_id, selector, "resource_b");

        // Layers
        let mut layers = Vec::with_capacity(layer_count);
        if layer_count > 0 && is_rom_pointer(self.rom, layer_records_address) {
            for li in 0..layer_count {
                let l_addr = layer_records_address + (li as u32) * (MAP_LAYER_RECORD_SIZE as u32);
                let Some(raw_slice) = rom_slice(self.rom, l_addr, MAP_LAYER_RECORD_SIZE) else {
                    break;
                };
                let Ok(raw) = <[u8; MAP_LAYER_RECORD_SIZE]>::try_from(raw_slice) else {
                    break;
                };
                let rect_words = [
                    read_u32(&raw, 0),
                    read_u32(&raw, 4),
                    read_u32(&raw, 8),
                    read_u32(&raw, 12),
                ];
                let resource_ref_raw = read_u32(&raw, 16);
                let tile_offset = u16::from_le_bytes([raw[20], raw[21]]);
                let field_0x16 = u16::from_le_bytes([raw[22], raw[23]]);
                layers.push(ParsedLayer {
                    index: li,
                    address: l_addr,
                    rect_words,
                    resource_ref_raw,
                    tile_offset,
                    field_0x16,
                    raw,
                });
            }
        }

        // Shared tile sets
        let mut shared_tile_sets = Vec::with_capacity(shared_count);
        if shared_count > 0 && is_rom_pointer(self.rom, shared_ptr) {
            for si in 0..shared_count {
                let Some(set_addr) = read_rom_u32(self.rom, shared_ptr + (si as u32) * 4) else {
                    break;
                };
                let Some(hdr) = rom_slice(self.rom, set_addr, 4) else {
                    continue;
                };
                let frame_count = usize::from(hdr[0]);
                let tile_count = usize::from(hdr[1]);
                let dest_tile = u16::from_le_bytes([hdr[2], hdr[3]]);
                let byte_size = tile_count * 64;
                let mut frames = Vec::with_capacity(frame_count);
                for fi in 0..frame_count {
                    let Some(frame_addr) = read_rom_u32(self.rom, set_addr + 4 + (fi as u32) * 4)
                    else {
                        break;
                    };
                    let delay = read_rom_u16(self.rom, frame_addr).unwrap_or(0);
                    if byte_size > 0 && is_rom_pointer(self.rom, frame_addr) {
                        self.shared_frame_sizes.entry(frame_addr).or_insert(byte_size);
                    }
                    frames.push(ParsedSharedTileFrameRef {
                        index: fi,
                        address: frame_addr,
                        delay,
                    });
                }
                shared_tile_sets.push(ParsedSharedTileSet {
                    address: set_addr,
                    frame_count,
                    tile_count,
                    dest_tile,
                    frames,
                });
            }
        }

        // Tile assembly
        let tile_assembly = if is_rom_pointer(self.rom, index_stream_addr) {
            self.record_resource_use(
                index_stream_addr,
                group,
                area_id,
                selector,
                "tile_index_stream",
            );
            let selectors = self.extract_tile_selectors(index_stream_addr);
            let mut sources = Vec::with_capacity(selectors.len());
            if is_rom_pointer(self.rom, source_table_addr) {
                for &sel_byte in &selectors {
                    let src_addr =
                        read_rom_u32(self.rom, source_table_addr + u32::from(sel_byte) * 4)
                            .unwrap_or(0);
                    if is_rom_pointer(self.rom, src_addr) {
                        self.record_resource_use(
                            src_addr,
                            group,
                            area_id,
                            selector,
                            &format!("tile_source_{sel_byte}"),
                        );
                        let kind = read_rom_u32(self.rom, src_addr).unwrap_or(0);
                        let out_size = read_rom_u32(self.rom, src_addr + 4).unwrap_or(0) as usize;
                        sources.push(json!({
                            "selector": sel_byte,
                            "address": src_addr,
                            "type": kind,
                            "output_size": out_size,
                        }));
                    }
                }
            }
            Some(json!({
                "index_stream": self.resource_meta_json(index_stream_addr),
                "source_table_address": source_table_addr,
                "selectors": selectors,
                "sources": sources,
            }))
        } else {
            None
        };

        // Spawn triggers
        let mut spawn_trigger_ptrs = Vec::with_capacity(spawn_count);
        if spawn_count > 0 && is_rom_pointer(self.rom, spawn_ptr_array) {
            for si in 0..spawn_count {
                if let Some(rec_addr) = read_rom_u32(self.rom, spawn_ptr_array + (si as u32) * 4) {
                    spawn_trigger_ptrs.push(rec_addr);
                }
            }
        }

        Some(ParsedMap {
            group,
            area_id,
            selector,
            address: desc_addr,
            dimensions_raw,
            bg_control_offsets,
            bg_control_table_index,
            component_entries_raw,
            components,
            tile_assembly,
            layer_count,
            layer_records_address,
            layer_data_address,
            auxiliary_data_raw,
            render_mode_raw,
            resource_a,
            resource_b,
            layers,
            shared_tile_sets,
            spawn_trigger_ptrs,
        })
    }

    fn parse_component(
        &mut self,
        group: u8,
        area_id: u8,
        selector: u8,
        comp_idx: usize,
        comp_addr: u32,
    ) -> Option<Value> {
        let factory = read_rom_u32(self.rom, comp_addr)?;
        match factory {
            COMP_RESOURCE_GRID => {
                let parallax_x = read_rom_i32(self.rom, comp_addr + 4).unwrap_or(0x400);
                let parallax_y = read_rom_i32(self.rom, comp_addr + 8).unwrap_or(0x400);
                let offset_x = read_rom_i32(self.rom, comp_addr + 12).unwrap_or(0);
                let offset_y = read_rom_i32(self.rom, comp_addr + 16).unwrap_or(0);
                let gw = read_rom_u8(self.rom, comp_addr + 20).unwrap_or(0);
                let gh = read_rom_u8(self.rom, comp_addr + 21).unwrap_or(0);
                let count = usize::from(gw) * usize::from(gh);
                let mut resources = Vec::with_capacity(count);
                for ri in 0..count {
                    let r_addr = read_rom_u32(self.rom, comp_addr + 24 + (ri as u32) * 4).unwrap_or(0);
                    if r_addr != 0 {
                        self.record_resource_use(
                            r_addr,
                            group,
                            area_id,
                            selector,
                            &format!("component_{comp_idx}_resource_{ri}"),
                        );
                    }
                    let mut meta = self.resource_meta_json(r_addr);
                    if let Some(obj) = meta.as_object_mut() {
                        obj.insert("index".to_string(), json!(ri));
                    }
                    resources.push(meta);
                }
                Some(json!({
                    "index": comp_idx,
                    "address": comp_addr,
                    "factory_raw": factory,
                    "kind": "resource_grid",
                    "grid_dimensions": [gw, gh],
                    "resources": resources,
                    "parallax_x": parallax_x,
                    "parallax_y": parallax_y,
                    "offset_x": offset_x,
                    "offset_y": offset_y,
                }))
            }
            COMP_RESOURCE_GRID_ALT => {
                let r0 = read_rom_u32(self.rom, comp_addr + 4).unwrap_or(0);
                let r1 = read_rom_u32(self.rom, comp_addr + 8).unwrap_or(0);
                let offset_x = read_rom_i32(self.rom, comp_addr + 12).unwrap_or(0);
                let offset_y = read_rom_i32(self.rom, comp_addr + 16).unwrap_or(0);
                let mut resources = Vec::with_capacity(2);
                for (ri, r_addr) in [r0, r1].into_iter().enumerate() {
                    if r_addr != 0 {
                        self.record_resource_use(
                            r_addr,
                            group,
                            area_id,
                            selector,
                            &format!("component_{comp_idx}_resource_{ri}"),
                        );
                    }
                    let mut meta = self.resource_meta_json(r_addr);
                    if let Some(obj) = meta.as_object_mut() {
                        obj.insert("index".to_string(), json!(ri));
                    }
                    resources.push(meta);
                }
                Some(json!({
                    "index": comp_idx,
                    "address": comp_addr,
                    "factory_raw": factory,
                    "kind": "resource_grid",
                    "grid_dimensions": [2, 1],
                    "resources": resources,
                    "parallax_x": r0,
                    "parallax_y": r1,
                    "offset_x": offset_x,
                    "offset_y": offset_y,
                }))
            }
            COMP_SINGLE_RESOURCE => {
                let parallax_x = read_rom_i32(self.rom, comp_addr + 4).unwrap_or(0x400);
                let parallax_y = read_rom_i32(self.rom, comp_addr + 8).unwrap_or(0x400);
                let offset_x = read_rom_i32(self.rom, comp_addr + 12).unwrap_or(0);
                let offset_y = read_rom_i32(self.rom, comp_addr + 16).unwrap_or(0);
                let r_addr = read_rom_u32(self.rom, comp_addr + 0x1C).unwrap_or(0);
                let mut resources = Vec::new();
                if r_addr != 0 {
                    self.record_resource_use(
                        r_addr,
                        group,
                        area_id,
                        selector,
                        &format!("component_{comp_idx}_resource_0"),
                    );
                    let mut meta = self.resource_meta_json(r_addr);
                    if let Some(obj) = meta.as_object_mut() {
                        obj.insert("index".to_string(), json!(0));
                    }
                    resources.push(meta);
                }
                Some(json!({
                    "index": comp_idx,
                    "address": comp_addr,
                    "factory_raw": factory,
                    "kind": "single_resource",
                    "resources": resources,
                    "parallax_x": parallax_x,
                    "parallax_y": parallax_y,
                    "offset_x": offset_x,
                    "offset_y": offset_y,
                }))
            }
            COMP_TILEMAP_CONTROLLER => Some(json!({
                "index": comp_idx,
                "address": comp_addr,
                "factory_raw": factory,
                "kind": "tilemap_controller",
                "resources": [],
            })),
            COMP_NINE_SLOT_GRID => {
                let gw = read_rom_u8(self.rom, comp_addr + 4).unwrap_or(0);
                let gh = read_rom_u8(self.rom, comp_addr + 5).unwrap_or(0);
                Some(json!({
                    "index": comp_idx,
                    "address": comp_addr,
                    "factory_raw": factory,
                    "kind": "nine_slot_grid",
                    "grid_dimensions": [gw, gh],
                    "resources": [],
                }))
            }
            _ => Some(json!({
                "index": comp_idx,
                "address": comp_addr,
                "factory_raw": factory,
                "kind": "unknown",
                "resources": [],
            })),
        }
    }

    fn extract_tile_selectors(&self, index_stream_addr: u32) -> Vec<u8> {
        let Some(off) = rom_offset(self.rom, index_stream_addr) else {
            return Vec::new();
        };
        let Ok(stream) = decode_resource(&self.rom[off..]) else {
            return Vec::new();
        };
        let mut indices: Vec<u16> = stream
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        for pos in 1..indices.len() {
            indices[pos] = indices[pos].wrapping_add(indices[pos - 1]).wrapping_add(1);
        }
        let mut selectors = BTreeSet::new();
        for index in indices {
            selectors.insert((index >> 8) as u8);
        }
        selectors.into_iter().collect()
    }

    fn decode_resources_and_shared_tiles(
        &mut self,
        out: &mut Vec<VirtualFile>,
        on_progress: &mut dyn FnMut(f32, &str),
    ) {
        let total = self.resource_uses.len().max(1);
        let addrs: Vec<u32> = self.resource_uses.keys().copied().collect();
        for (i, addr) in addrs.into_iter().enumerate() {
            if i % 500 == 0 {
                let frac = 0.25 + 0.35 * (i as f32 / total as f32);
                on_progress(frac, &format!("Decoding map resources ({}/{total})...", i + 1));
            }
            let kind = read_rom_u32(self.rom, addr).unwrap_or(0);
            let output_size = read_rom_u32(self.rom, addr + 4).unwrap_or(0) as usize;
            let Some(off) = rom_offset(self.rom, addr) else {
                self.resource_errors
                    .insert(addr, (kind, output_size, "address outside ROM".to_string()));
                continue;
            };
            match decode_resource(&self.rom[off..]) {
                Ok(bytes) => {
                    push_unique(out, format!("content/resources/{addr:08x}.bin"), bytes.clone());
                    self.decoded_resources.insert(addr, (kind, output_size, bytes));
                }
                Err(err) => {
                    self.resource_errors
                        .insert(addr, (kind, output_size, err.to_string()));
                }
            }
        }

        on_progress(0.62, "Decoding shared animated tile frames...");
        let shared_addrs: Vec<(u32, usize)> =
            self.shared_frame_sizes.iter().map(|(&a, &s)| (a, s)).collect();
        for (addr, byte_size) in shared_addrs {
            let Some(off) = rom_offset(self.rom, addr + 4) else {
                self.shared_frame_errors
                    .insert(addr, "address outside ROM".to_string());
                continue;
            };
            match decode_packed_stream(&self.rom[off..], byte_size) {
                Ok(bytes) if bytes.len() == byte_size => {
                    push_unique(
                        out,
                        format!("content/shared_tiles/{addr:08x}.bin"),
                        bytes.clone(),
                    );
                    self.decoded_shared_frames.insert(addr, bytes);
                }
                Ok(bytes) => {
                    self.shared_frame_errors.insert(
                        addr,
                        format!("decoded {} bytes, expected {byte_size}", bytes.len()),
                    );
                }
                Err(err) => {
                    self.shared_frame_errors.insert(addr, err.to_string());
                }
            }
        }
    }

    fn parse_object_types_and_sprites(&mut self, on_progress: &mut dyn FnMut(f32, &str)) {
        on_progress(0.66, "Parsing object types & behaviour trees...");
        let Some(types_slice) = rom_slice(
            self.rom,
            OBJECT_TYPE_TABLE_ADDRESS,
            OBJECT_TYPE_COUNT * OBJECT_TYPE_RECORD_SIZE,
        ) else {
            return;
        };
        if !types_slice.iter().any(|&b| b != 0) {
            return;
        }
        self.object_types_raw = types_slice.to_vec();

        // Count placements per type and resource_id, plus positioned sprites
        let mut type_placements: BTreeMap<u16, u32> = BTreeMap::new();
        let mut type_sprite_counts: BTreeMap<u16, BTreeMap<u32, u32>> = BTreeMap::new();
        let mut positioned_json = Vec::new();

        for area in &self.areas {
            for entry in &area.lists[0].entries {
                if entry.factory_raw == FIELD_OBJECT_FACTORY {
                    let type_idx = u16::from_le_bytes([entry.raw[8], entry.raw[9]]);
                    let res_id = u32::from_le_bytes([
                        entry.raw[0x10],
                        entry.raw[0x11],
                        entry.raw[0x12],
                        entry.raw[0x13],
                    ]);
                    *type_placements.entry(type_idx).or_insert(0) += 1;
                    *type_sprite_counts
                        .entry(type_idx)
                        .or_default()
                        .entry(res_id)
                        .or_insert(0) += 1;
                } else if entry.factory_raw == POSITIONED_SPRITE_FACTORY {
                    let x = u16::from_le_bytes([entry.raw[8], entry.raw[9]]);
                    let y = u16::from_le_bytes([entry.raw[10], entry.raw[11]]);
                    let res_id = u32::from_le_bytes([
                        entry.raw[0x0C],
                        entry.raw[0x0D],
                        entry.raw[0x0E],
                        entry.raw[0x0F],
                    ]);
                    positioned_json.push(json!({
                        "group": area.group,
                        "area_id": area.area_id,
                        "entry_address": format!("{:#010x}", entry.address),
                        "resource_id": res_id,
                        "profile_index": profile_index_for_resource(res_id),
                        "x": x,
                        "y": y,
                    }));
                }
            }
        }

        // Parse 150 object type records
        let mut types_json = Vec::with_capacity(OBJECT_TYPE_COUNT);
        self.type_roles_info.clear();
        for ti in 0..OBJECT_TYPE_COUNT {
            let rec = &self.object_types_raw[ti * OBJECT_TYPE_RECORD_SIZE..(ti + 1) * OBJECT_TYPE_RECORD_SIZE];
            let counter_max = read_u32(rec, 0x04);
            let component = read_u32(rec, 0x08);
            let descriptor = read_u32(rec, 0x14);
            let placements = type_placements.get(&(ti as u16)).copied().unwrap_or(0);
            self.type_roles_info
                .push((ti as u16, component, counter_max, placements));

            let mut sprite_vec: Vec<(u32, u32)> = type_sprite_counts
                .get(&(ti as u16))
                .map(|m| m.iter().map(|(&rid, &cnt)| (rid, cnt)).collect())
                .unwrap_or_default();
            sprite_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

            let top_rid = sprite_vec.first().map(|(rid, _)| *rid);
            let top_profile = top_rid.and_then(profile_index_for_resource);
            let sprites_arr: Vec<Value> = sprite_vec
                .into_iter()
                .map(|(rid, cnt)| {
                    json!({
                        "resource_id": rid,
                        "profile_index": profile_index_for_resource(rid),
                        "placements": cnt,
                    })
                })
                .collect();

            let (desc_str, cb_str) = if is_rom_pointer(self.rom, descriptor) {
                let cb = read_rom_u32(self.rom, descriptor + 8)
                    .filter(|&w| is_rom_pointer(self.rom, w))
                    .map(|w| format!("{:#010x}", w & !1));
                (Some(format!("{descriptor:#010x}")), cb)
            } else {
                (None, None)
            };

            types_json.push(json!({
                "type_index": ti,
                "placements": placements,
                "resource_id": top_rid,
                "profile_index": top_profile,
                "sprites": sprites_arr,
                "component": component,
                "descriptor": desc_str,
                "descriptor_callback": cb_str,
            }));
        }

        // Profile table metadata (297 profiles)
        let mut tier_words = Vec::with_capacity(OBJECT_PROFILE_COUNT);
        let mut sprite_boxes = Vec::with_capacity(OBJECT_PROFILE_COUNT);
        let mut attack_keyframes = Vec::with_capacity(OBJECT_PROFILE_COUNT);
        for pi in 0..OBJECT_PROFILE_COUNT {
            let p_ptr = read_rom_u32(
                self.rom,
                OBJECT_PROFILE_TABLE_ADDRESS + (pi as u32) * 4,
            )
            .unwrap_or(0);
            if !is_rom_pointer(self.rom, p_ptr) {
                tier_words.push(Value::Null);
                sprite_boxes.push(Value::Null);
                attack_keyframes.push(Value::Null);
                continue;
            }
            let b0 = u32::from(read_rom_u8(self.rom, p_ptr).unwrap_or(0));
            let w64 = read_rom_u32(self.rom, p_ptr + 0x64).unwrap_or(0);
            let w68 = read_rom_u32(self.rom, p_ptr + 0x68).unwrap_or(0);
            let w6c = read_rom_u32(self.rom, p_ptr + 0x6C).unwrap_or(0);
            tier_words.push(json!([b0, w64, w68, w6c]));

            let mut boxes = [[0i32; 4]; 4];
            for (fi, row) in boxes.iter_mut().enumerate() {
                let base = p_ptr + 0x10 + (fi as u32) * 16;
                for (ci, cell) in row.iter_mut().enumerate() {
                    *cell = read_rom_i32(self.rom, base + (ci as u32) * 4).unwrap_or(0);
                }
            }
            sprite_boxes.push(json!(boxes));

            let mut kf = [Value::Null, Value::Null, Value::Null];
            for (ki, slot) in (4..7u32).enumerate() {
                let slot_tbl = read_rom_u32(self.rom, p_ptr + 0x54 + slot * 4).unwrap_or(0);
                if is_rom_pointer(self.rom, slot_tbl)
                    && let Some(count) = read_rom_u32(self.rom, slot_tbl)
                {
                    kf[ki] = json!(count);
                }
            }
            attack_keyframes.push(Value::Array(kf.to_vec()));
        }

        // Components table (827 entries at 0x0870_F514)
        let mut components_json = Vec::with_capacity(COMPONENT_TABLE_COUNT);
        self.components.clear();
        for ci in 0..COMPONENT_TABLE_COUNT {
            let c_addr = COMPONENT_TABLE_ADDRESS + (ci as u32) * 8;
            let Some(root) = read_rom_u32(self.rom, c_addr) else {
                break;
            };
            let Some(handler) = read_rom_u32(self.rom, c_addr + 4) else {
                break;
            };
            if !is_rom_pointer(self.rom, root) || !is_rom_pointer(self.rom, handler) {
                break;
            }
            let mut visited = BTreeSet::new();
            let tree = parse_component_node(self.rom, root, &mut visited);
            components_json.push(json!({
                "index": ci,
                "address": format!("{c_addr:#010x}"),
                "root": format!("{root:#010x}"),
                "handler": format!("{handler:#010x}"),
                "tree": tree,
            }));
            self.components.push(ParsedComponentEntry {
                index: ci as u32,
                tree,
            });
        }

        self.object_sprites_json = json!({
            "profile_table": {
                "address": format!("{OBJECT_PROFILE_TABLE_ADDRESS:#010x}"),
                "count": OBJECT_PROFILE_COUNT,
                "resource_id_base": OBJECT_PROFILE_RESOURCE_BASE,
                "tier_words": tier_words,
                "sprite_boxes": sprite_boxes,
                "attack_keyframes": attack_keyframes,
            },
            "types": types_json,
            "positioned": positioned_json,
            "components": components_json,
        });
    }

    fn collect_bytecode_programs(&mut self) {
        let mut program_refs: BTreeMap<u32, (BTreeSet<&'static str>, Vec<Value>)> = BTreeMap::new();
        let mut area_scripts = Vec::new();

        for area in &self.areas {
            let enter = is_rom_pointer(self.rom, area.enter_script).then_some(area.enter_script);
            let exit = is_rom_pointer(self.rom, area.exit_script).then_some(area.exit_script);
            if enter.is_some() || exit.is_some() {
                area_scripts.push(json!({
                    "group": area.group,
                    "area_id": area.area_id,
                    "enter": enter.map(|a| format!("{a:#010x}")),
                    "exit": exit.map(|a| format!("{a:#010x}")),
                }));
            }
            if let Some(addr) = enter {
                let entry = program_refs.entry(addr).or_default();
                entry.0.insert("area_enter");
                entry
                    .1
                    .push(json!({"source": "area_enter", "group": area.group, "area_id": area.area_id}));
            }
            if let Some(addr) = exit {
                let entry = program_refs.entry(addr).or_default();
                entry.0.insert("area_exit");
                entry
                    .1
                    .push(json!({"source": "area_exit", "group": area.group, "area_id": area.area_id}));
            }

            // List 0 activation words
            for (ei, sp) in area.lists[0].entries.iter().enumerate() {
                if is_rom_pointer(self.rom, sp.activation_raw) {
                    let entry = program_refs.entry(sp.activation_raw).or_default();
                    entry.0.insert("list0");
                    entry.1.push(json!({
                        "source": "list0",
                        "group": area.group,
                        "area_id": area.area_id,
                        "index": ei,
                    }));
                }
            }

            // List 1 and List 2 activation words (record word 0)
            for (li, role_name) in [(1usize, "list1"), (2usize, "list2")] {
                for (ei, &rec_addr) in area.lists[li].entry_addresses.iter().enumerate() {
                    if is_rom_pointer(self.rom, rec_addr)
                        && let Some(act) = read_rom_u32(self.rom, rec_addr)
                        && is_rom_pointer(self.rom, act)
                    {
                        let entry = program_refs.entry(act).or_default();
                        entry.0.insert(role_name);
                        entry.1.push(json!({
                            "source": role_name,
                            "group": area.group,
                            "area_id": area.area_id,
                            "index": ei,
                        }));
                    }
                }
            }

            // List E activation words and bytecode zones (factory 0x08007387)
            let count = usize::from(area.list_e_count);
            if count > 0 && is_rom_pointer(self.rom, area.list_e_ptr) {
                for ei in 0..count {
                    let slot_addr = area.list_e_ptr + (ei as u32) * 8;
                    let act = read_rom_u32(self.rom, slot_addr).unwrap_or(0);
                    let rec_addr = read_rom_u32(self.rom, slot_addr + 4).unwrap_or(0);
                    if is_rom_pointer(self.rom, act) {
                        let entry = program_refs.entry(act).or_default();
                        entry.0.insert("list_e_activation");
                        entry.1.push(json!({
                            "source": "list_e_activation",
                            "group": area.group,
                            "area_id": area.area_id,
                            "index": ei,
                        }));
                    }
                    if is_rom_pointer(self.rom, rec_addr)
                        && let Some(rec) = rom_slice(self.rom, rec_addr, LIST_E_RECORD_SIZE)
                    {
                        let factory = read_u32(rec, 0);
                        if factory == 0x0800_7387 {
                            let script_addr = read_u32(rec, 0x10);
                            if is_rom_pointer(self.rom, script_addr) {
                                let entry = program_refs.entry(script_addr).or_default();
                                entry.0.insert("list_e_bytecode_zone");
                                entry.1.push(json!({
                                    "source": "list_e_bytecode_zone",
                                    "group": area.group,
                                    "area_id": area.area_id,
                                    "index": ei,
                                }));
                            }
                        }
                    }
                }
            }
        }

        let mut programs = Vec::with_capacity(program_refs.len());
        for (addr, (roles, refs)) in program_refs {
            let (bytes, complete, accessors) = walk_bytecode(self.rom, addr);
            let roles_vec: Vec<&str> = roles.into_iter().collect();
            programs.push(json!({
                "address": format!("{addr:#010x}"),
                "length": bytes.len(),
                "hex": to_hex(&bytes),
                "complete": complete,
                "issues": [],
                "accessors": accessors,
                "roles": roles_vec,
                "references": refs,
            }));
        }

        self.bytecode_area_scripts = area_scripts;
        self.bytecode_programs = programs;
    }

    fn build_manifest_json(
        &self,
        bg_pal_sha: Option<&str>,
        obj_pal_sha: Option<&str>,
    ) -> Vec<u8> {
        let mut global_assets = Map::new();
        if let Some(sha) = bg_pal_sha {
            global_assets.insert(
                "bg_palette".to_string(),
                json!({
                    "address": BG_PALETTE_ADDRESS,
                    "size": PALETTE_BYTES,
                    "format": "bgr555",
                    "file": "assets/bg_palette.bin",
                    "sha256": sha,
                }),
            );
        }
        if let Some(sha) = obj_pal_sha {
            global_assets.insert(
                "obj_palette".to_string(),
                json!({
                    "address": OBJ_PALETTE_ADDRESS,
                    "size": PALETTE_BYTES,
                    "format": "bgr555",
                    "file": "assets/obj_palette.bin",
                    "sha256": sha,
                }),
            );
        }

        let maps_json: Vec<Value> = self
            .maps
            .iter()
            .map(|m| {
                let layers_json: Vec<Value> = m
                    .layers
                    .iter()
                    .map(|l| {
                        json!({
                            "index": l.index,
                            "address": l.address,
                            "rect_words": l.rect_words,
                            "resource_ref_raw": l.resource_ref_raw,
                            "tile_offset": l.tile_offset,
                            "field_0x16": l.field_0x16,
                            "raw_hex": to_hex(&l.raw),
                        })
                    })
                    .collect();

                let shared_sets_json: Vec<Value> = m
                    .shared_tile_sets
                    .iter()
                    .map(|s| {
                        let frames_json: Vec<Value> = s
                            .frames
                            .iter()
                            .map(|f| {
                                json!({
                                    "index": f.index,
                                    "address": f.address,
                                    "delay": f.delay,
                                })
                            })
                            .collect();
                        json!({
                            "address": s.address,
                            "frame_count": s.frame_count,
                            "tile_count": s.tile_count,
                            "dest_tile": s.dest_tile,
                            "frames": frames_json,
                        })
                    })
                    .collect();

                json!({
                    "group": m.group,
                    "area_id": m.area_id,
                    "selector": m.selector,
                    "descriptor": {
                        "address": m.address,
                        "dimensions_raw": m.dimensions_raw,
                        "component_entries_raw": m.component_entries_raw,
                        "components": m.components,
                        "tile_assembly": m.tile_assembly,
                        "layer_count": m.layer_count,
                        "layer_records_address": m.layer_records_address,
                        "layer_data_address": m.layer_data_address,
                        "auxiliary_data_raw": m.auxiliary_data_raw,
                        "render_mode_raw": m.render_mode_raw,
                        "bg_control_offsets": m.bg_control_offsets,
                        "bg_control_table_index": m.bg_control_table_index,
                        "layers": layers_json,
                        "resources": {
                            "layer_data": self.resource_meta_json(m.layer_data_address),
                            "resource_a": self.resource_meta_json(m.resource_a),
                            "resource_b": self.resource_meta_json(m.resource_b),
                        },
                        "shared_tile_sets": shared_sets_json,
                    }
                })
            })
            .collect();

        let areas_json: Vec<Value> = self
            .areas
            .iter()
            .map(|a| {
                let lists_json: Vec<Value> = a
                    .lists
                    .iter()
                    .map(|l| {
                        let entries_json: Vec<Value> = l
                            .entries
                            .iter()
                            .map(|e| {
                                json!({
                                    "address": e.address,
                                    "factory_raw": e.factory_raw,
                                    "activation_raw": e.activation_raw,
                                    "raw_hex": to_hex(&e.raw),
                                })
                            })
                            .collect();
                        json!({
                            "index": l.index,
                            "count": l.count,
                            "pointer_array_address": l.pointer_array_address,
                            "entry_addresses": l.entry_addresses,
                            "entries": entries_json,
                        })
                    })
                    .collect();
                json!({
                    "group": a.group,
                    "area_id": a.area_id,
                    "address": a.address,
                    "lists": lists_json,
                })
            })
            .collect();

        let resources_json: Vec<Value> = self
            .resource_uses
            .iter()
            .map(|(&addr, uses)| {
                let uses_json: Vec<Value> = uses
                    .iter()
                    .map(|u| {
                        json!({
                            "group": u.group,
                            "area_id": u.area_id,
                            "selector": u.selector,
                            "role": u.role,
                        })
                    })
                    .collect();
                if let Some((kind, out_size, bytes)) = self.decoded_resources.get(&addr) {
                    json!({
                        "address": addr,
                        "type": kind,
                        "output_size": out_size,
                        "uses": uses_json,
                        "file": format!("resources/{addr:08x}.bin"),
                        "decoded_size": bytes.len(),
                        "sha256": sha256_hex(bytes),
                        "decode_error": Value::Null,
                    })
                } else {
                    let (kind, out_size, err) = self
                        .resource_errors
                        .get(&addr)
                        .cloned()
                        .unwrap_or((0, 0, "not decoded".to_string()));
                    json!({
                        "address": addr,
                        "type": kind,
                        "output_size": out_size,
                        "uses": uses_json,
                        "file": Value::Null,
                        "decoded_size": Value::Null,
                        "sha256": Value::Null,
                        "decode_error": err,
                    })
                }
            })
            .collect();

        let shared_frames_json: Vec<Value> = self
            .shared_frame_sizes
            .iter()
            .map(|(&addr, &size)| {
                if let Some(bytes) = self.decoded_shared_frames.get(&addr) {
                    json!({
                        "address": addr,
                        "size": size,
                        "file": format!("shared_tiles/{addr:08x}.bin"),
                        "decoded_size": bytes.len(),
                        "sha256": sha256_hex(bytes),
                        "decode_error": Value::Null,
                    })
                } else {
                    let err = self
                        .shared_frame_errors
                        .get(&addr)
                        .cloned()
                        .unwrap_or_else(|| "not decoded".to_string());
                    json!({
                        "address": addr,
                        "size": size,
                        "file": Value::Null,
                        "decoded_size": Value::Null,
                        "sha256": Value::Null,
                        "decode_error": err,
                    })
                }
            })
            .collect();

        let (map_triggers_json, list_e_json) = self.build_list_e_and_map_triggers_json();
        let spawn_triggers_json = self.build_spawn_triggers_json();

        let object_types_json = if self.object_types_raw.is_empty() {
            Value::Null
        } else {
            json!({
                "address": format!("{OBJECT_TYPE_TABLE_ADDRESS:#010x}"),
                "record_size": OBJECT_TYPE_RECORD_SIZE,
                "count": OBJECT_TYPE_COUNT,
                "raw_hex": to_hex(&self.object_types_raw),
            })
        };

        let manifest = json!({
            "format": "buus-fury-rom-content-v1",
            "rom": {
                "file_name": "dragon_ball_z_buus_fury.gba",
                "size": self.rom.len(),
                "sha256": sha256_hex(self.rom),
            },
            "area_map_count": self.maps.len(),
            "global_assets": global_assets,
            "bg_control_table": {
                "address": BG_CONTROL_TABLE_ADDRESS,
                "entry_size": 8,
                "entry_count": self.bg_control_entries.len(),
                "layers": ["BG0CNT", "BG1CNT", "BG2CNT", "BG3CNT"],
                "entries": self.bg_control_entries,
            },
            "maps": maps_json,
            "areas": areas_json,
            "resources": resources_json,
            "object_types": object_types_json,
            "object_sprites": self.object_sprites_json,
            "shared_tile_frames": shared_frames_json,
            "map_triggers": map_triggers_json,
            "list_e": list_e_json,
            "bytecode": {
                "format": "bytecode-programs-1",
                "end_opcode": 17,
                "area_scripts": self.bytecode_area_scripts.len(),
                "programs": self.bytecode_programs,
                "area_script_entries": self.bytecode_area_scripts,
            },
            "spawn_triggers": spawn_triggers_json,
        });

        // Note: `BytecodeTable` expects `bytecode.area_scripts` to be the Vec, not `area_script_entries`.
        // Let's construct `bytecode` with the exact field names `BytecodeTable::from_manifest_bytes` expects.
        let mut manifest_obj = match manifest {
            Value::Object(obj) => obj,
            _ => unreachable!(),
        };
        manifest_obj.insert(
            "bytecode".to_string(),
            json!({
                "format": "bytecode-programs-1",
                "end_opcode": 17,
                "area_scripts": self.bytecode_area_scripts,
                "count": self.bytecode_programs.len(),
                "incomplete": 0,
                "programs": self.bytecode_programs,
            }),
        );
        serde_json::to_vec(&Value::Object(manifest_obj)).unwrap_or_else(|_| b"{}".to_vec())
    }

    fn build_list_e_and_map_triggers_json(&self) -> (Value, Value) {
        let door_mask = rom_slice(self.rom, DOOR_MASK_TABLE_ADDRESS, 4)
            .map(<[u8]>::to_vec)
            .unwrap_or_else(|| vec![128, 64, 32, 16]);
        let edge_mask = rom_slice(self.rom, EDGE_MASK_TABLE_ADDRESS, 4)
            .map(<[u8]>::to_vec)
            .unwrap_or_else(|| vec![128, 64, 32, 16]);

        let mut mt_areas = Vec::new();
        let mut le_areas = Vec::new();

        for (row_idx, area) in self.areas.iter().enumerate() {
            let count = usize::from(area.list_e_count);
            if count == 0 || !is_rom_pointer(self.rom, area.list_e_ptr) {
                continue;
            }
            let mut mt_entries = Vec::with_capacity(count);
            let mut le_entries = Vec::with_capacity(count);

            for ei in 0..count {
                let slot_addr = area.list_e_ptr + (ei as u32) * 8;
                let activation = read_rom_u32(self.rom, slot_addr).unwrap_or(0);
                let rec_addr = read_rom_u32(self.rom, slot_addr + 4).unwrap_or(0);
                let Some(rec) = rom_slice(self.rom, rec_addr, LIST_E_RECORD_SIZE) else {
                    continue;
                };
                let factory = read_u32(rec, 0);
                let pointer = read_u32(rec, 4);
                let word_08 = read_u32(rec, 8);
                let word_0c = read_u32(rec, 12);
                let byte_10 = rec[16];
                let raw_hex = to_hex(rec);

                let kind = trigger_kind_name(factory);
                let mut mt_entry = json!({
                    "index": ei,
                    "activation": activation,
                    "record_address": rec_addr,
                    "factory": factory,
                    "kind": kind,
                });
                if kind != "other"
                    && let Some(obj) = mt_entry.as_object_mut()
                {
                    obj.insert("raw_hex".to_string(), json!(raw_hex.clone()));
                }
                mt_entries.push(mt_entry);

                le_entries.push(json!({
                    "index": ei,
                    "activation": activation,
                    "record_address": format!("{rec_addr:#010x}"),
                    "factory": format!("{factory:#010x}"),
                    "pointer": format!("{pointer:#010x}"),
                    "word_08": word_08,
                    "word_0c": word_0c,
                    "byte_10": byte_10,
                    "raw_hex": raw_hex,
                }));
            }

            mt_areas.push(json!({
                "group": area.group,
                "area_id": area.area_id,
                "list_address": area.list_e_ptr,
                "entries": mt_entries,
            }));
            le_areas.push(json!({
                "group": area.group,
                "area_id": area.area_id,
                "row": row_idx,
                "list_address": format!("{:#010x}", area.list_e_ptr),
                "entries": le_entries,
            }));
        }

        let map_triggers = json!({
            "list_offset": 16,
            "entry_size": 8,
            "record_size": LIST_E_RECORD_SIZE,
            "mask_tables": {
                "door_071f8": {
                    "address": DOOR_MASK_TABLE_ADDRESS,
                    "entries": door_mask,
                },
                "edge_075ac": {
                    "address": EDGE_MASK_TABLE_ADDRESS,
                    "entries": edge_mask,
                },
            },
            "areas": mt_areas,
        });

        let list_e = json!({
            "list_offset": 16,
            "count_offset": 3,
            "entry_size": 8,
            "record_size": LIST_E_RECORD_SIZE,
            "areas": le_areas,
        });

        (map_triggers, list_e)
    }

    fn build_spawn_triggers_json(&self) -> Value {
        let mut areas_json = Vec::new();
        for (row_idx, map) in self.maps.iter().enumerate() {
            if map.spawn_trigger_ptrs.is_empty() {
                continue;
            }
            let mut entries = Vec::with_capacity(map.spawn_trigger_ptrs.len());
            for (ei, &rec_addr) in map.spawn_trigger_ptrs.iter().enumerate() {
                let Some(rec) = rom_slice(self.rom, rec_addr, LIST_E_RECORD_SIZE) else {
                    continue;
                };
                let factory = read_u32(rec, 0);
                let kind = trigger_kind_name(factory);
                let mut entry = json!({
                    "index": ei,
                    "activation": 0,
                    "record_address": rec_addr,
                    "factory": factory,
                    "kind": kind,
                });
                if kind != "other"
                    && let Some(obj) = entry.as_object_mut()
                {
                    obj.insert("raw_hex".to_string(), json!(to_hex(rec)));
                }
                entries.push(entry);
            }
            areas_json.push(json!({
                "row": row_idx,
                "group": map.group,
                "area_id": map.area_id,
                "selector": map.selector,
                "block_address": format!("{:#010x}", map.address),
                "entries": entries,
            }));
        }

        json!({
            "selector_table_offset": 44,
            "count_offset": 64,
            "array_offset": 68,
            "activation_always": 0,
            "areas": areas_json,
        })
    }

    fn carve_defeat_packages(&self, out: &mut Vec<VirtualFile>) -> Option<Vec<u8>> {
        let mut fighters = Vec::new();
        for area in &self.areas {
            for (list_index, entry) in area.lists[0].entries.iter().enumerate() {
                if entry.factory_raw != FIELD_OBJECT_FACTORY {
                    continue;
                }
                let type_idx = u16::from_le_bytes([entry.raw[8], entry.raw[9]]);
                let closure_addr = u32::from_le_bytes([
                    entry.raw[0x14],
                    entry.raw[0x15],
                    entry.raw[0x16],
                    entry.raw[0x17],
                ]);
                if !is_rom_pointer(self.rom, closure_addr) {
                    continue;
                }
                let Some(fn_word) = read_rom_u32(self.rom, closure_addr) else {
                    continue;
                };
                if fn_word != DEFEAT_CLOSURE_FN {
                    continue;
                }
                let Some(pkg_addr) = read_rom_u32(self.rom, closure_addr + 4) else {
                    continue;
                };
                let Some(&package) = self.script_packages.get(&pkg_addr) else {
                    continue;
                };
                fighters.push(json!({
                    "group": area.group,
                    "area_id": area.area_id,
                    "list_index": list_index,
                    "entry_address": entry.address,
                    "type": type_idx,
                    "closure_address": closure_addr,
                    "package": package,
                }));
            }
        }
        let doc = json!({
            "format": "defeat-packages-1",
            "source": {
                "entries": "rom-content.json, area lists[0] (raw_hex), entry word +0x14",
                "factory": "0x0800fd55",
                "closure": "0x0800424f",
            },
            "fighters": fighters,
        });
        let mut bytes = serde_json::to_vec_pretty(&doc).ok()?;
        bytes.push(b'\n');
        push_unique(out, "content/defeat-packages.json", bytes.clone());
        Some(bytes)
    }

    fn carve_save_points(&self, out: &mut Vec<VirtualFile>) {
        let mut save_points = Vec::new();
        for area in &self.areas {
            let count = usize::from(area.list_e_count);
            if count == 0 || !is_rom_pointer(self.rom, area.list_e_ptr) {
                continue;
            }
            for ei in 0..count {
                let slot_addr = area.list_e_ptr + (ei as u32) * 8;
                let activation = read_rom_u32(self.rom, slot_addr).unwrap_or(0);
                let rec_addr = read_rom_u32(self.rom, slot_addr + 4).unwrap_or(0);
                let Some(rec) = rom_slice(self.rom, rec_addr, LIST_E_RECORD_SIZE) else {
                    continue;
                };
                if read_u32(rec, 0) != SAVE_CIRCLE_FACTORY {
                    continue;
                }
                let x0 = i32::from(i16::from_le_bytes([rec[8], rec[9]]));
                let y0 = i32::from(i16::from_le_bytes([rec[10], rec[11]]));
                let x1 = i32::from(i16::from_le_bytes([rec[12], rec[13]]));
                let y1 = i32::from(i16::from_le_bytes([rec[14], rec[15]]));
                save_points.push(json!({
                    "group": area.group,
                    "area_id": area.area_id,
                    "list_index": ei,
                    "activation": activation,
                    "record_address": format!("{rec_addr:#010x}"),
                    "box": [x0, y0, x1, y1],
                    "package": SAVE_CIRCLE_PACKAGE,
                }));
            }
        }
        let doc = json!({
            "source": "carved natively from list_e factory 0x08007499",
            "accessor": { "index": 140, "name": "save_menu" },
            "save_points": save_points,
        });
        if let Ok(mut bytes) = serde_json::to_vec_pretty(&doc) {
            bytes.push(b'\n');
            push_unique(out, "content/save_points.json", bytes);
        }
    }

    fn carve_talk(&self, out: &mut Vec<VirtualFile>) -> Option<Vec<u8>> {
        let mut triggers = Vec::new();
        for area in &self.areas {
            for (list_index, entry) in area.lists[0].entries.iter().enumerate() {
                if entry.factory_raw != PARAM_OBJECT_FACTORY {
                    continue;
                }
                let x = i32::from(i16::from_le_bytes([entry.raw[8], entry.raw[9]]));
                let y = i32::from(i16::from_le_bytes([entry.raw[10], entry.raw[11]]));
                let script_addr = u32::from_le_bytes([
                    entry.raw[0x0C],
                    entry.raw[0x0D],
                    entry.raw[0x0E],
                    entry.raw[0x0F],
                ]);
                let resource_id = u32::from_le_bytes([
                    entry.raw[0x10],
                    entry.raw[0x11],
                    entry.raw[0x12],
                    entry.raw[0x13],
                ]);
                let Some(&package) = self.script_packages.get(&script_addr) else {
                    continue;
                };
                let (profile_address, footprint) =
                    if let Some(pi) = profile_index_for_resource(resource_id) {
                        let p_addr = read_rom_u32(
                            self.rom,
                            OBJECT_PROFILE_TABLE_ADDRESS + pi * 4,
                        )
                        .unwrap_or(0);
                        if is_rom_pointer(self.rom, p_addr) {
                            let fw = i32::from(read_rom_u8(self.rom, p_addr + 8).unwrap_or(0));
                            let fh = i32::from(read_rom_u8(self.rom, p_addr + 9).unwrap_or(0));
                            (Some(p_addr), Some([fw, fh]))
                        } else {
                            (None, None)
                        }
                    } else {
                        (None, None)
                    };

                let act_kind = match entry.activation_raw {
                    0 => "always",
                    1 => "never",
                    w if w < ROM_BASE => "flag",
                    _ => "script",
                };

                triggers.push(json!({
                    "group": area.group,
                    "area_id": area.area_id,
                    "list_index": list_index,
                    "entry_address": entry.address,
                    "activation": {
                        "kind": act_kind,
                        "raw": entry.activation_raw,
                    },
                    "position": [x, y],
                    "footprint": footprint,
                    "package": package,
                    "resource_id": resource_id,
                    "profile_address": profile_address,
                    "script_address": script_addr,
                }));
            }
        }
        let doc = json!({
            "format": "talk-triggers-1",
            "source": {
                "entries": "rom-content.json, area lists[0]",
                "factory": "0x08017da3",
            },
            "box_units": "pixels; box = [x, y, x + footprint[0], y + footprint[1]]; footprint null when resource_id < 10 (slot lookup, not read)",
            "triggers": triggers,
        });
        let mut bytes = serde_json::to_vec_pretty(&doc).ok()?;
        bytes.push(b'\n');
        push_unique(out, "content/talk.json", bytes.clone());
        Some(bytes)
    }

    fn carve_technique_doors(&self, out: &mut Vec<VirtualFile>) {
        let mut map_by_area: BTreeMap<(u8, u8), &ParsedMap> = BTreeMap::new();
        for map in &self.maps {
            map_by_area.entry((map.group, map.area_id)).or_insert(map);
        }

        let mut doors = Vec::new();
        let mut boxes = Vec::new();
        let mut counts_by_kind = [0usize; 3]; // [bytecode, none, package]
        let mut solid_count = 0usize;

        for area in &self.areas {
            let map = map_by_area.get(&(area.group, area.area_id)).copied();
            for (pos, &rec_addr) in area.lists[1].entry_addresses.iter().enumerate() {
                let Some(rec) = rom_slice(self.rom, rec_addr, 16) else {
                    continue;
                };
                let activation = read_u32(rec, 0);
                let index = rec[4];
                let door_type = rec[5];
                let mask = u16::from_le_bytes([rec[6], rec[7]]);
                let handler = read_u32(rec, 8);
                let arg = read_u32(rec, 12);

                let (handler_kind, program_json) = match handler {
                    0x0800_421F => {
                        counts_by_kind[0] += 1;
                        let (bytes, complete, accessors) = walk_bytecode(self.rom, arg);
                        (
                            "bytecode",
                            Some(json!({
                                "address": format!("{arg:#010x}"),
                                "length": bytes.len(),
                                "hex": to_hex(&bytes),
                                "complete": complete,
                                "accessors": accessors,
                            })),
                        )
                    }
                    0x0800_421D => {
                        counts_by_kind[1] += 1;
                        ("none", None)
                    }
                    0x0800_424F => {
                        counts_by_kind[2] += 1;
                        ("package", None)
                    }
                    _ => {
                        counts_by_kind[1] += 1;
                        ("none", None)
                    }
                };

                let layer = map.and_then(|m| m.layers.get(usize::from(index)));
                let solid = layer.is_some_and(|l| (l.field_0x16 & 0x100) != 0);
                if solid {
                    solid_count += 1;
                }
                let type_word4 = layer
                    .filter(|_| handler_kind == "package")
                    .map(|l| l.rect_words[3]);
                let footprint = map.and_then(|m| {
                    let l = m.layers.get(usize::from(index))?;
                    let (_, _, layer_bytes) = self.decoded_resources.get(&m.layer_data_address)?;
                    compute_layer_door_footprint(l, layer_bytes)
                });

                doors.push(json!({
                    "group": area.group,
                    "area_id": area.area_id,
                    "position": pos,
                    "address": format!("{rec_addr:#010x}"),
                    "index": index,
                    "type": door_type,
                    "mask": mask,
                    "activation": format!("{activation:#010x}"),
                    "handler": format!("{handler:#010x}"),
                    "handler_kind": handler_kind,
                    "program": program_json,
                    "type_word4": type_word4,
                    "footprint": footprint,
                    "solid": solid,
                }));

                if let (Some(fp), Some(l)) = (footprint, layer) {
                    boxes.push(json!({
                        "group": area.group,
                        "area_id": area.area_id,
                        "address": format!("{rec_addr:#010x}"),
                        "box": fp,
                        "rect": l.rect_words.map(|w| w as i32),
                        "tile_index": (l.resource_ref_raw >> 16) & 0xFFFF,
                        "type_flag": 1,
                        "solid": solid,
                        "type_word4": l.rect_words[3],
                    }));
                }
            }
        }

        let doors_doc = json!({
            "format": "technique-doors-1",
            "rule": "opened when mask & ((1 << route) | (1 << class)) != 0; route = descriptor byte 0, class = byte 1",
            "count": doors.len(),
            "handlers": {
                "bytecode": counts_by_kind[0],
                "none": counts_by_kind[1],
                "package": counts_by_kind[2],
            },
            "doors": doors,
        });
        if let Ok(mut bytes) = serde_json::to_vec_pretty(&doors_doc) {
            bytes.push(b'\n');
            push_unique(out, "content/technique-doors.json", bytes);
        }

        let boxes_doc = json!({
            "format": "technique-door-boxes-1",
            "rule": "docs/re/story-harness.md, \"Technique doors: the solid box\"",
            "count": boxes.len(),
            "solid": solid_count,
            "doors": boxes,
        });
        if let Ok(mut bytes) = serde_json::to_vec_pretty(&boxes_doc) {
            bytes.push(b'\n');
            push_unique(out, "content/technique-door-boxes.json", bytes);
        }
    }

    fn carve_object_roles(&self, out: &mut Vec<VirtualFile>) {
        if self.type_roles_info.len() != OBJECT_TYPE_COUNT {
            return;
        }
        let comp_map: BTreeMap<u32, &Value> = self
            .components
            .iter()
            .map(|c| (c.index, &c.tree))
            .collect();

        let mut types_json = Vec::with_capacity(OBJECT_TYPE_COUNT);
        for &(index, component, counter_max, placements) in &self.type_roles_info {
            let evidence = collect_component_evidence(component, &comp_map);
            let evidence_vec: Vec<&str> = evidence.iter().copied().collect();

            let (role, rule) = match index {
                8 => (
                    "enemy",
                    "census: slot-10 update 0x0801C80A ran in areas 2/10, 2/15 and 2/18",
                ),
                10 => (
                    "npc",
                    "emulator: an A press beside it opened a dialogue box; reverted from enemy",
                ),
                89 => (
                    "enemy",
                    "census: slot-10 update 0x0802D940 ran in area 2/43 and sends contact hits",
                ),
                _ if evidence.contains("volley") => ("enemy", "volley leaf reached"),
                _ if evidence.contains("tier_attack") => {
                    ("enemy", "tier node reached (attack leaf 0x0802A288, kind-0 contact to the player)")
                }
                _ if evidence.contains("enemy_contact") => {
                    ("enemy", "enemy contact gate reached (kind-0 contact to the player)")
                }
                _ if evidence.contains("drain") => ("effect", "drain leaf reached (projectile)"),
                _ if evidence.contains("talk_pose") => ("npc", "talk-pose gate reached"),
                _ if counter_max == 0 => ("prop", "no tree evidence and no counter"),
                _ => ("unknown", "no role evidence"),
            };

            types_json.push(json!({
                "index": index,
                "role": role,
                "rule": rule,
                "component": component,
                "counter_max": counter_max,
                "evidence": evidence_vec,
                "placements": placements,
            }));
        }

        let doc = json!({
            "format": "object-roles-1",
            "generator": "buus_formats::carver_content",
            "source": ["assets/content/rom-content.json"],
            "roles": ["npc", "enemy", "prop", "pickup", "trigger", "effect", "unknown"],
            "placement_rules": {
                "positioned_sprite": "prop",
                "script_trigger_drawn": "npc",
                "script_trigger_undrawn": "trigger",
                "drawn_min_resource_id": 10,
            },
            "types": types_json,
        });
        if let Ok(mut bytes) = serde_json::to_vec_pretty(&doc) {
            bytes.push(b'\n');
            push_unique(out, "content/object-roles.json", bytes);
        }
    }
}

fn trigger_kind_name(factory: u32) -> &'static str {
    match factory {
        LIST_E_EDGE_FACTORY => "edge_075ac",
        DOOR_071F8_FACTORY => "door_071f8",
        _ => "other",
    }
}

fn compute_layer_door_footprint(layer: &ParsedLayer, layer_data: &[u8]) -> Option<[i32; 4]> {
    let x0 = layer.rect_words[0] as i32;
    let y0 = layer.rect_words[1] as i32;
    let x1 = layer.rect_words[2] as i32;
    let y1 = layer.rect_words[3] as i32;
    let w = usize::try_from(x1 - x0).ok()?;
    let h = usize::try_from(y1 - y0).ok()?;
    if w == 0 || h == 0 || !w.is_multiple_of(8) || !h.is_multiple_of(8) {
        return None;
    }
    let off = usize::from(layer.tile_offset) * 32;
    let raw = layer_data.get(off..off + w * h)?;
    let tx_count = w / 8;
    let ty_count = h / 8;

    let mut min_x = w;
    let mut max_x = 0usize;
    let mut min_y = h;
    let mut max_y = 0usize;
    let mut any = false;

    for ty in 0..ty_count {
        for tx in 0..tx_count {
            let t_idx = ty * tx_count + tx;
            let tile = &raw[t_idx * 64..(t_idx + 1) * 64];
            for py in 0..8 {
                for px in 0..8 {
                    if tile[py * 8 + px] != 0 {
                        let gx = tx * 8 + px;
                        let gy = ty * 8 + py;
                        min_x = min_x.min(gx);
                        max_x = max_x.max(gx);
                        min_y = min_y.min(gy);
                        max_y = max_y.max(gy);
                        any = true;
                    }
                }
            }
        }
    }
    if !any {
        return None;
    }
    let ax0 = x0 + min_x as i32;
    let ay0 = y0 + min_y as i32;
    let ax1 = x0 + max_x as i32 + 1;
    let ay1 = y0 + max_y as i32 + 1;
    Some([ax0, (ay0 + ay1) / 2, ax1, ay1])
}

fn collect_component_evidence(
    root_idx: u32,
    comp_map: &BTreeMap<u32, &Value>,
) -> BTreeSet<&'static str> {
    let mut evidence = BTreeSet::new();
    let mut seen_comps = BTreeSet::new();
    let mut stack = vec![root_idx];
    while let Some(ci) = stack.pop() {
        if !seen_comps.insert(ci) {
            continue;
        }
        let Some(&tree) = comp_map.get(&ci) else {
            continue;
        };
        let mut nodes = vec![tree];
        while let Some(node) = nodes.pop() {
            let ctor = node.get("ctor").and_then(Value::as_str).unwrap_or("");
            let kind = node.get("kind").and_then(Value::as_str).unwrap_or("");
            let pred = node.get("predicate").and_then(Value::as_str).unwrap_or("");
            match ctor {
                "0x0802f5c4" => {
                    evidence.insert("volley");
                }
                "0x0802a288" => {
                    evidence.insert("tier_attack");
                }
                "0x0802995e" => {
                    evidence.insert("drain");
                }
                _ => {}
            }
            if pred == "trigger_0x0803909c" {
                evidence.insert("enemy_contact");
            } else if pred == "player_state_box_0x08029b58" {
                evidence.insert("talk_pose");
            }
            if (kind == "push_state" || kind == "component_dispatch")
                && let Some(next_ci) = node.get("state").and_then(Value::as_u64)
            {
                stack.push(next_ci as u32);
            }
            if let Some(children) = node.get("children").and_then(Value::as_array) {
                nodes.extend(children.iter());
            }
            if let Some(child) = node.get("child").filter(|v| !v.is_null()) {
                nodes.push(child);
            }
        }
    }
    evidence
}

fn parse_component_node(rom: &[u8], addr: u32, visited: &mut BTreeSet<u32>) -> Value {
    if !is_rom_pointer(rom, addr) || !visited.insert(addr) {
        return json!({
            "address": format!("{addr:#010x}"),
            "ctor": "0x00000000",
            "kind": "unknown",
            "params": {},
        });
    }
    let raw_ctor = read_rom_u32(rom, addr).unwrap_or(0);
    let ctor = raw_ctor & !1;
    let ctor_hex = format!("{ctor:#010x}");
    let addr_hex = format!("{addr:#010x}");

    let w0c = read_rom_u32(rom, addr + 0x0C).unwrap_or(0);
    let w10 = read_rom_u32(rom, addr + 0x10).unwrap_or(0);
    let w14 = read_rom_u32(rom, addr + 0x14).unwrap_or(0);

    // Multi-child containers
    let container_kind = match ctor {
        0x0801_920E => Some("composite"),
        0x0801_8F90 => Some("sequence"),
        0x0801_91C6 => Some("composite_any"),
        0x0801_91E8 => Some("composite_or"),
        _ => None,
    };
    if let Some(kind) = container_kind {
        let count = (w0c as usize).min(64);
        let mut children = Vec::with_capacity(count);
        for i in 0..count {
            let child_addr = read_rom_u32(rom, addr + 0x10 + (i as u32) * 4).unwrap_or(0);
            children.push(parse_component_node(rom, child_addr, visited));
        }
        return json!({
            "address": addr_hex,
            "ctor": ctor_hex,
            "kind": kind,
            "children": children,
        });
    }

    // PushState / ComponentDispatch
    if ctor == 0x0801_890A || ctor == 0x0801_9284 {
        let kind = if ctor == 0x0801_890A {
            "push_state"
        } else {
            "component_dispatch"
        };
        return json!({
            "address": addr_hex,
            "ctor": ctor_hex,
            "kind": kind,
            "state": w0c,
        });
    }

    // Static getters
    if let Some(ret) = static_getter_return(ctor) {
        return json!({
            "address": addr_hex,
            "ctor": ctor_hex,
            "kind": "static_getter",
            "returns": format!("{ret:#010x}"),
        });
    }

    // Gate predicates
    if let Some((predicate, child_off, has_threshold)) = gate_spec(ctor) {
        let child_addr = read_rom_u32(rom, addr + child_off).unwrap_or(0);
        let child = parse_component_node(rom, child_addr, visited);
        let mut obj = Map::new();
        obj.insert("address".to_string(), json!(addr_hex));
        obj.insert("ctor".to_string(), json!(ctor_hex));
        obj.insert("kind".to_string(), json!("gate"));
        obj.insert("predicate".to_string(), json!(predicate));
        obj.insert(
            "child_offset".to_string(),
            json!(format!("0x{child_off:02x}")),
        );
        if has_threshold {
            obj.insert("threshold".to_string(), json!(w0c));
        }
        obj.insert("child".to_string(), child);
        return Value::Object(obj);
    }

    // Named leaves
    let leaf_kind = match ctor {
        0x0801_89E8 => "list_hazard",
        0x0801_8C08 => "wait_frames",
        0x0802_968C => "write_owner_word",
        0x0802_A09E => "counter_50",
        0x0802_B590 => "spawn_sub_object",
        0x0802_B7C6 => "steer",
        0x0802_CCFE => "wait_one",
        0x0802_D62C => "timer_wander",
        0x0802_D76C => "timed_hold",
        0x0802_E104 => "walk_point",
        0x0802_F5C4 => "volley",
        0x0803_5050 => "positional_step",
        0x0803_53D0 => "face_step",
        0x0803_93BE | 0x0803_942A => "delegate",
        0x0803_BD64 => "walk_random",
        0x0803_C07A => "drift",
        _ => "unknown",
    };

    json!({
        "address": addr_hex,
        "ctor": ctor_hex,
        "kind": leaf_kind,
        "params": {
            "0x0c": w0c,
            "0x10": w10,
            "0x14": w14,
        },
    })
}

fn static_getter_return(ctor: u32) -> Option<u32> {
    Some(match ctor {
        0x0800_A9B0 => 0x0300_1AF4,
        0x0801_9268 => 0x0300_2BA8,
        0x0801_D046 => 0x0300_2BCC,
        0x0801_D09C => 0x0300_2BD0,
        0x0802_99A2 => 0x0300_2FEC,
        0x0802_9EC0 => 0x0300_2FF8,
        0x0802_AA1A => 0x0300_2FFC,
        0x0802_B700 => 0x0300_3064,
        0x0802_C1D0 => 0x0300_307C,
        0x0802_E036 => 0x0300_30D8,
        0x0802_F21C => 0x0300_30FC,
        0x0803_084C => 0x0300_3154,
        0x0803_3EE8 => 0x0300_3220,
        0x0803_5F80 => 0x0300_3274,
        0x0803_935C => 0x0300_32A8,
        0x0803_943C => 0x0300_32AC,
        0x0803_9D7A => 0x0300_32C4,
        0x0803_BF0E => 0x0300_32E8,
        0x0803_D0FA => 0x0300_32FC,
        _ => return None,
    })
}

fn gate_spec(ctor: u32) -> Option<(&'static str, u32, bool)> {
    Some(match ctor {
        0x0801_88A8 => ("random", 0x10, true),
        0x0802_9660 => ("far", 0x10, true),
        0x0802_99DC => ("unread_0x0804edd8", 0x10, true),
        0x0802_9BB6 => ("player_state_box_0x08029b58", 0x0C, false),
        0x0802_9C64 => ("proximity_0x08029be0", 0x10, true),
        0x0802_9D14 => ("proximity_0x08029c90", 0x10, true),
        0x0802_9E7C => ("unread_0x0804ee5c", 0x10, true),
        0x0802_9FE6 => ("object_proximity_0x08029ed8", 0x0C, false),
        0x0802_AA3C => ("timer_0x0804ed98", 0x10, true),
        0x0802_AA80 => ("timer_0x0804edb8", 0x10, true),
        0x0803_63FA => ("shot_end_0x080363c4", 0x14, false),
        0x0803_6F44 => ("guard_0x08036ea4", 0x0C, false),
        0x0803_7B96 => ("player_aabb_0x08037b48", 0x0C, false),
        0x0803_9102 => ("trigger_0x0803909c", 0x0C, false),
        0x0803_9854 => ("timer_0x0804ed78", 0x10, true),
        _ => return None,
    })
}

fn carve_area_music(rom: &[u8], areas: &[ParsedArea], out: &mut Vec<VirtualFile>) {
    if areas.is_empty() {
        return;
    }
    let areas_json: Vec<Value> = areas
        .iter()
        .map(|a| {
            let (action, song, script) = if a.music_word == 0xFF {
                ("stop", Value::Null, Value::Null)
            } else if is_rom_pointer(rom, a.music_word) {
                (
                    "script",
                    Value::Null,
                    Value::String(format!("{:#010x}", a.music_word)),
                )
            } else {
                ("play", json!(a.music_word), Value::Null)
            };
            json!({
                "group": a.group,
                "area_id": a.area_id,
                "address": format!("{:#010x}", a.address),
                "selectors": a.selectors,
                "technique_word": a.technique_word,
                "action": action,
                "song": song,
                "script": script,
            })
        })
        .collect();

    let doc = json!({
        "source": "area record word at +0x24 (FUN_08008B30 via FUN_080089D8); technique_word from the byte at +0x08",
        "area_table": {
            "address": format!("{AREA_TABLE_ADDRESS:#010x}"),
            "entry_size": AREA_ENTRY_SIZE,
            "count": areas.len(),
            "song_offset": "0x24",
        },
        "technique_word_offset": "0x08",
        "song_table": {
            "address": "0x083BB78C",
            "entry_size": 20,
            "count": SONG_COUNT,
        },
        "no_song": 255,
        "areas": areas_json,
    });
    if let Ok(mut bytes) = serde_json::to_vec_pretty(&doc) {
        bytes.push(b'\n');
        push_unique(out, "content/area_music.json", bytes);
    }
}

fn carve_combat(rom: &[u8], out: &mut Vec<VirtualFile>) -> Option<Vec<u8>> {
    let exp_slice = rom_slice(rom, EXP_TABLE_ADDRESS, EXP_COUNT * 4)?;
    let gp_slice = rom_slice(rom, GROWTH_PROFILE_ADDRESS, 32)?;
    let ct_slice = rom_slice(rom, CHARACTER_TABLE_ADDRESS, CHARACTER_TABLE_COUNT * CHARACTER_RECORD_SIZE)?;
    let tpl_slice = rom_slice(rom, TEMPLATE_TABLE_ADDRESS, TEMPLATE_COUNT * TEMPLATE_RECORD_SIZE)?;
    if !exp_slice.iter().any(|&b| b != 0) || !ct_slice.iter().any(|&b| b != 0) {
        return None;
    }

    let thresholds: Vec<u32> = exp_slice
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let profile0: Vec<u32> = gp_slice
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();

    let char_entries: Vec<Value> = ct_slice
        .chunks_exact(CHARACTER_RECORD_SIZE)
        .enumerate()
        .map(|(idx, rec)| {
            json!({
                "index": idx,
                "flags": rec[0],
                "growth_index": rec[12],
                "profile_key": u16::from_le_bytes([rec[14], rec[15]]),
                "name_id": u16::from_le_bytes([rec[2], rec[3]]),
                "name_upper_id": u16::from_le_bytes([rec[4], rec[5]]),
            })
        })
        .collect();

    let tpl_entries: Vec<Value> = tpl_slice
        .chunks_exact(TEMPLATE_RECORD_SIZE)
        .enumerate()
        .map(|(idx, rec)| {
            let tech_count = usize::from(rec[11]).min(6);
            let technique_list: Vec<u8> = rec[12..12 + tech_count].to_vec();
            json!({
                "index": idx,
                "level": rec[0],
                "hp": u16::from_le_bytes([rec[2], rec[3]]),
                "ki": u16::from_le_bytes([rec[4], rec[5]]),
                "base_stats": [rec[6], rec[7], rec[8], rec[9]],
                "character": rec[10],
                "technique_list": technique_list,
            })
        })
        .collect();

    let hit_scale = read_rom_u32(rom, HIT_SCALE_POOL_ADDR).unwrap_or(0xCCD);
    let regen_active_ki = read_rom_u32(rom, REGEN_ACTIVE_KI_POOL_ADDR).unwrap_or(0x7AE);
    let regen_other = read_rom_u32(rom, REGEN_OTHER_POOL_ADDR).unwrap_or(0xCCD);

    let doc = json!({
        "source": "dragon_ball_z_buus_fury.gba",
        "generator": "buus_formats::carver_content",
        "experience": {
            "first_level": EXP_FIRST_LEVEL,
            "address": format!("{EXP_TABLE_ADDRESS:#010x}"),
            "thresholds": thresholds,
        },
        "growth_profiles": {
            "address": format!("{GROWTH_PROFILE_ADDRESS:#010x}"),
            "stride": 32,
            "note": "only index 0 decoded; the words are p0..p7 of docs/re/combat.md",
            "profiles": [profile0],
        },
        "character_table": {
            "address": format!("{CHARACTER_TABLE_ADDRESS:#010x}"),
            "stride": CHARACTER_RECORD_SIZE,
            "entries": char_entries,
        },
        "templates": {
            "address": format!("{TEMPLATE_TABLE_ADDRESS:#010x}"),
            "stride": TEMPLATE_RECORD_SIZE,
            "note": "new-game records; level byte 0 is the level, exp = thresholds[level - first_level]",
            "entries": tpl_entries,
        },
        "constants": {
            "hit_scale_pool_0800eb40": hit_scale,
            "regen_active_ki_pool_0800e3a8": regen_active_ki,
            "regen_other_pool_0800e3ac": regen_other,
        },
    });
    let mut bytes = serde_json::to_vec_pretty(&doc).ok()?;
    bytes.push(b'\n');
    push_unique(out, "content/combat.json", bytes.clone());
    Some(bytes)
}

fn carve_items(rom: &[u8], out: &mut Vec<VirtualFile>) -> Option<Vec<u8>> {
    let table = rom_slice(rom, ITEM_TABLE_ADDRESS, ITEM_COUNT * ITEM_RECORD_SIZE)?;
    if !table.iter().any(|&b| b != 0) {
        return None;
    }

    let items: Vec<Value> = table
        .chunks_exact(ITEM_RECORD_SIZE)
        .enumerate()
        .map(|(id, rec)| {
            let name_id = u16::from_le_bytes([rec[0], rec[1]]);
            let description_id = u16::from_le_bytes([rec[2], rec[3]]);
            let blob_pointer = read_u32(rec, 16);
            let slot = rec[20];
            let tier = rec[21];
            let stat_mods: [i8; 5] = [
                rec[22] as i8,
                rec[23] as i8,
                rec[24] as i8,
                rec[25] as i8,
                rec[26] as i8,
            ];
            let bonus_word = read_u32(rec, 28);
            let value = read_u32(rec, 32) as i32;
            let flags = rec[36];
            let effect_raw = read_u32(rec, 40);
            let effect_script = (effect_raw != 0).then(|| format!("0x{effect_raw:08x}"));

            json!({
                "id": id,
                "slot": slot,
                "name_id": name_id,
                "name": read_string_by_id(rom, name_id),
                "description_id": description_id,
                "description": read_string_by_id(rom, description_id),
                "tier": tier,
                "blob_pointer": format!("0x{blob_pointer:08x}"),
                "stat_mods": stat_mods,
                "bonus_word": bonus_word,
                "value": value,
                "flags": flags,
                "effect_script": effect_script,
                "raw": to_hex(rec),
            })
        })
        .collect();

    let doc = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
        "table_address": format!("0x{ITEM_TABLE_ADDRESS:08x}"),
        "record_size": ITEM_RECORD_SIZE,
        "count": ITEM_COUNT,
        "slots": [
            { "slot": 0, "label": "Body", "none_item": 0, "first_item": 0, "count": 44 },
            { "slot": 1, "label": "Hands", "none_item": 44, "first_item": 44, "count": 33 },
            { "slot": 2, "label": "Feet", "none_item": 77, "first_item": 77, "count": 35 },
            { "slot": 3, "label": "Accessories", "none_item": 112, "first_item": 112, "count": 50 },
        ],
        "items": items,
    });
    let mut bytes = serde_json::to_vec_pretty(&doc).ok()?;
    bytes.push(b'\n');
    push_unique(out, "content/items.json", bytes.clone());
    Some(bytes)
}

fn carve_supplies(rom: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(table) = rom_slice(rom, SUPPLY_TABLE_ADDRESS, SUPPLY_COUNT * SUPPLY_RECORD_SIZE) else {
        return;
    };
    if !table.iter().any(|&b| b != 0) {
        return;
    }

    let supplies: Vec<Value> = table
        .chunks_exact(SUPPLY_RECORD_SIZE)
        .enumerate()
        .map(|(id, rec)| {
            let tab = if rec[0] & 1 != 0 { "story" } else { "supplies" };
            let name_id = u16::from_le_bytes([rec[4], rec[5]]);
            let description_id = u16::from_le_bytes([rec[8], rec[9]]);
            let price = read_u32(rec, 44);
            let script_ptr = read_u32(rec, 48);
            let effect = decode_supply_effect(rom, script_ptr);

            json!({
                "id": id,
                "name_id": name_id,
                "name": read_string_by_id(rom, name_id),
                "description_id": description_id,
                "description": read_string_by_id(rom, description_id),
                "tab": tab,
                "price": price,
                "effect": effect,
            })
        })
        .collect();

    let doc = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
        "table_address": format!("0x{SUPPLY_TABLE_ADDRESS:08x}"),
        "record_size": SUPPLY_RECORD_SIZE,
        "count": SUPPLY_COUNT,
        "supplies": supplies,
    });
    if let Ok(mut bytes) = serde_json::to_vec_pretty(&doc) {
        bytes.push(b'\n');
        push_unique(out, "content/supplies.json", bytes);
    }
}

fn decode_supply_effect(rom: &[u8], script_ptr: u32) -> Value {
    if !is_rom_pointer(rom, script_ptr) {
        return json!({
            "plain": [],
            "bonus": [],
            "bonus_item": Value::Null,
            "sound": Value::Null,
            "consumes": false,
            "buff": Value::Null,
        });
    }
    let Some(off) = rom_offset(rom, script_ptr) else {
        return json!({
            "plain": [],
            "bonus": [],
            "bonus_item": Value::Null,
            "sound": Value::Null,
            "consumes": false,
            "buff": Value::Null,
        });
    };
    let code = &rom[off..rom.len().min(off + 256)];

    let mut plain: Vec<Value> = Vec::new();
    let mut bonus: Vec<Value> = Vec::new();
    let mut bonus_item: Option<u16> = None;
    let mut sound: Option<u16> = None;
    let mut consumes = false;
    let mut buff: Option<Value> = None;

    let mut pc = 0usize;
    let mut stack: Vec<i32> = Vec::new();
    // Tracks symbolic stat writes: `(target, source, amount, to_max)`
    let mut pending_expr: Option<(u8, Option<i32>)> = None;

    // Detect branch split: bonus branch runs before JMP, plain branch after JMP
    let mut in_bonus = false;
    let mut branch_end_pc: Option<usize> = None;
    let mut jmp_target_pc: Option<usize> = None;

    while pc < code.len() {
        if let Some(target) = jmp_target_pc
            && pc >= target
        {
            in_bonus = false;
            jmp_target_pc = None;
        }
        let op = code[pc];
        pc += 1;
        match op {
            0x00 => {
                let Some(&v) = code.get(pc) else { break };
                pc += 1;
                stack.push(i32::from(v));
            }
            0x01 => {
                let Some(v) = read_varint(code, &mut pc) else {
                    break;
                };
                stack.push(v);
            }
            0x02 => {
                let Some(&acc) = code.get(pc) else { break };
                pc += 1;
                match acc {
                    12..=15 => {
                        stack.push(i32::from(acc));
                        pending_expr = Some((acc, None));
                    }
                    31 => {
                        if let Some(snd) = stack.pop() {
                            sound = u16::try_from(snd).ok();
                        }
                    }
                    130 => {
                        let _ = stack.pop();
                        consumes = true;
                    }
                    213 => {
                        if let Some(item_id) = stack.pop() {
                            bonus_item = u16::try_from(item_id).ok();
                        }
                        stack.push(1);
                    }
                    242 => {
                        if stack.len() >= 5 {
                            let s3 = stack.pop().unwrap_or(0);
                            let s2 = stack.pop().unwrap_or(0);
                            let s1 = stack.pop().unwrap_or(0);
                            let s0 = stack.pop().unwrap_or(0);
                            let secs = stack.pop().unwrap_or(0);
                            buff = Some(json!({
                                "seconds": secs,
                                "stats": [s0, s1, s2, s3],
                            }));
                        }
                    }
                    _ => {}
                }
            }
            0x03 => {
                let Some(&acc) = code.get(pc) else { break };
                pc += 1;
                let _ = stack.pop();
                let target_name = if acc == 12 { "hp" } else { "ki" };
                let write_obj = match pending_expr.take() {
                    Some((13, None)) if acc == 12 => json!({ "target": "hp", "to_max": true }),
                    Some((15, None)) if acc == 14 => json!({ "target": "ki", "to_max": true }),
                    Some((src, Some(amt))) => {
                        let src_name = if src == 12 { "hp" } else { "ki" };
                        json!({
                            "target": target_name,
                            "source": src_name,
                            "amount": amt,
                        })
                    }
                    _ => json!({ "target": target_name, "to_max": true }),
                };
                if in_bonus {
                    bonus.push(write_obj);
                } else {
                    plain.push(write_obj);
                }
            }
            0x07 => {
                let amt = stack.pop().unwrap_or(0);
                let _src = stack.pop();
                if let Some((_, ref mut maybe_amt)) = pending_expr {
                    *maybe_amt = Some(amt);
                }
                stack.push(amt);
            }
            0x11 => {
                if let Some(end) = branch_end_pc.take()
                    && pc < end
                {
                    pc = end;
                    in_bonus = false;
                    continue;
                }
                break;
            }
            0x12 => {
                let Some(rel) = read_be_u16(code, &mut pc) else {
                    break;
                };
                let target = (pc - 2) + usize::from(rel);
                jmp_target_pc = Some(target);
                in_bonus = false;
            }
            0x13 => {
                let _ = stack.pop();
                let Some(rel) = read_be_u16(code, &mut pc) else {
                    break;
                };
                let target = (pc - 2) + usize::from(rel);
                if bonus_item.is_some() && !in_bonus {
                    in_bonus = true;
                    branch_end_pc = Some(target);
                }
            }
            0x1D => {
                let Some(&count) = code.get(pc) else { break };
                pc += 1;
                for _ in 0..count {
                    let Some(v) = read_varint(code, &mut pc) else {
                        break;
                    };
                    stack.push(v);
                }
            }
            _ => break,
        }
    }

    // For Senzu Bean (no bonus_item, identical plain/bonus), mirror plain into bonus
    if bonus_item.is_none() && !plain.is_empty() && bonus.is_empty() {
        bonus = plain.clone();
    }

    json!({
        "plain": plain,
        "bonus": bonus,
        "bonus_item": bonus_item,
        "sound": sound,
        "consumes": consumes,
        "buff": buff,
    })
}

fn carve_instant_transmission(rom: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(slice) = rom_slice(rom, INSTANT_TRANSMISSION_TABLE_ADDRESS, 12) else {
        return;
    };
    if !slice.iter().any(|&b| b != 0) {
        return;
    }
    let costs = [
        read_u32(slice, 0),
        read_u32(slice, 4),
        read_u32(slice, 8),
    ];
    let doc = json!({
        "format": "instant-transmission-1",
        "rule": "docs/re/player-actions.md, \"Instant Transmission\"; costs[index] is paid for the index-th matched target",
        "cost_table": {
            "address": format!("{INSTANT_TRANSMISSION_TABLE_ADDRESS:#010x}"),
            "costs": costs,
        },
    });
    if let Ok(mut bytes) = serde_json::to_vec_pretty(&doc) {
        bytes.push(b'\n');
        push_unique(out, "content/instant-transmission.json", bytes);
    }
}

fn carve_talk_walkers(
    rom: &[u8],
    manifest_bytes: &[u8],
    combat_bytes: &[u8],
    items_bytes: &[u8],
    defeat_bytes: &[u8],
    talk_bytes: &[u8],
    out: &mut Vec<VirtualFile>,
) {
    let Ok(sequences) = build_sequence_set(rom) else {
        return;
    };
    let Ok(combat) = CombatTables::from_json(combat_bytes) else {
        return;
    };
    let Ok(items_text) = std::str::from_utf8(items_bytes) else {
        return;
    };
    let Ok(items) = ItemTable::parse(items_text) else {
        return;
    };
    let Ok(defeat_text) = std::str::from_utf8(defeat_bytes) else {
        return;
    };
    let Ok(defeat_packages) = DefeatPackages::parse(defeat_text) else {
        return;
    };
    let Ok(talk_text) = std::str::from_utf8(talk_bytes) else {
        return;
    };
    let Ok(talk) = TalkTable::from_json(talk_text) else {
        return;
    };
    let Ok(triggers) = TriggerTable::from_manifest_bytes(manifest_bytes) else {
        return;
    };
    let Ok(bytecode) = BytecodeTable::from_manifest_bytes(manifest_bytes) else {
        return;
    };
    let Ok(manifest_struct) = serde_json::from_slice::<crate::content::ContentManifest>(manifest_bytes)
    else {
        return;
    };
    let list_e = manifest_struct
        .list_e
        .as_ref()
        .and_then(|le| parse_list_e(le).ok())
        .unwrap_or_default();
    let zones = ZoneTable::from_list_e(&list_e);
    let Ok(state) = GameState::new_game(&combat) else {
        return;
    };
    let zone_packages: BTreeMap<u32, u16> = read_script_package_map(rom);

    let context = story_plan::Context {
        sequences: &sequences,
        items: &items,
        combat: &combat,
        talk: &talk,
        zones: &zones,
        zone_packages: &zone_packages,
        triggers: &triggers,
        bytecode: &bytecode,
        defeat_packages: &defeat_packages,
    };

    const NPC_SLOT_MIN: u16 = 10;
    let mut records = Vec::new();
    for ((group, area_id), trigger) in talk.all_boxes() {
        let Some(resource_id) = trigger.resource_id.filter(|&id| id >= NPC_SLOT_MIN) else {
            continue;
        };
        let search = story_plan::package_branches(&context, &state, trigger.package);
        let own: Vec<OwnCommand> = search
            .actor_calls
            .iter()
            .filter(|call| call.slot == i32::from(resource_id))
            .map(|call| OwnCommand {
                accessor: call.accessor,
                values: call.values.clone(),
            })
            .collect();
        if own.is_empty() {
            continue;
        }
        records.push(WalkerRecord {
            group,
            area_id,
            list_index: trigger.list_index,
            package: trigger.package,
            resource_id,
            commands: own,
        });
    }

    let file = WalkersFile {
        format: "talk-walkers-1".to_string(),
        source: "story_plan::package_branches from New Game (each branch of the flag tests); actor commands whose slot is the trigger's resource id".to_string(),
        triggers: records,
    };
    if let Ok(mut bytes) = serde_json::to_vec_pretty(&file) {
        bytes.push(b'\n');
        push_unique(out, "content/talk-walkers.json", bytes);
    }
}

fn build_sequence_set(rom: &[u8]) -> Result<SequenceSet, ()> {
    let mut pools = Vec::with_capacity(DIALOGUE_POOL_COUNT);
    for pool_index in 0..DIALOGUE_POOL_COUNT {
        let addr = read_rom_u32(rom, DIALOGUE_POOL_TABLE + (pool_index as u32) * 4).ok_or(())?;
        let off = rom_offset(rom, addr).ok_or(())?;
        let pool = decode_pool(&rom[off..]).map_err(|_| ())?;
        pools.push(pool);
    }

    let mut bases = Vec::with_capacity(PACKAGE_COUNT);
    for index in 0..PACKAGE_COUNT {
        let word = read_rom_u32(rom, SCRIPT_TABLE_ADDRESS + (index as u32) * 4).ok_or(())?;
        if !is_rom_pointer(rom, word) {
            return Err(());
        }
        bases.push(word);
    }
    let package_of: BTreeMap<u32, usize> = bases.iter().enumerate().map(|(i, &a)| (a, i)).collect();
    let sorted_bases: BTreeSet<u32> = bases.iter().copied().collect();
    let far_end = bases
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_add(4 * 4096);

    let mut sequences_json = Vec::with_capacity(PACKAGE_COUNT);
    for (pkg_idx, &base) in bases.iter().enumerate() {
        let table_end = sorted_bases
            .range(base + 1..)
            .next()
            .copied()
            .unwrap_or(far_end);
        let mut controls: BTreeMap<u16, Value> = BTreeMap::new();
        let mut raw_records: BTreeMap<u16, (u32, u8, u16)> = BTreeMap::new();

        let mut todo: Vec<u16> = vec![0];
        while let Some(index) = todo.pop() {
            if raw_records.contains_key(&index) || controls.contains_key(&index) || index > 4095 {
                continue;
            }
            let Some(word) = read_rom_u32(rom, base + u32::from(index) * 4) else {
                continue;
            };
            if let Some(next) = classify_seq_entry(rom, index, word, &mut controls, &mut raw_records)
            {
                todo.push(next);
            }
        }

        let mut index: u16 = 0;
        while index <= 4095 {
            let addr = base + 4 * u32::from(index);
            if addr >= table_end {
                break;
            }
            let Some(word) = read_rom_u32(rom, addr) else {
                break;
            };
            if word >> 16 != 0 && !is_rom_pointer(rom, word) {
                break;
            }
            if !raw_records.contains_key(&index) && !controls.contains_key(&index) {
                classify_seq_entry(rom, index, word, &mut controls, &mut raw_records);
            }
            index += 1;
        }

        let rec_addrs: BTreeSet<u32> = raw_records.values().map(|r| r.0).collect();
        let mut entries: Vec<Value> = controls.into_values().collect();
        for (&rec_idx, &(rec_addr, kind, next)) in &raw_records {
            let following = rec_addrs.range(rec_addr + 1..).next().copied();
            let bytes = seq_record_bytes(rom, rec_addr, kind, following);
            let mode = bytes.get(3).copied().unwrap_or(0);
            let mut val = json!({
                "index": rec_idx,
                "address": format!("{rec_addr:#010x}"),
                "kind": kind,
                "next": next,
                "mode": mode,
                "bytes": to_hex(&bytes),
            });
            if let Some(obj) = val.as_object_mut() {
                match kind {
                    1 | 3 => {
                        obj.insert("units".to_string(), json!(read_utf16_units(rom, rec_addr + 4)));
                    }
                    5 | 6 => {
                        let line_word = read_rom_u32(rom, rec_addr + 4).unwrap_or(0);
                        let line = LineRef::from_word(line_word);
                        obj.insert("units".to_string(), json!(line_units(&pools, line)));
                    }
                    7 => {
                        let target = read_rom_u32(rom, rec_addr + 4).unwrap_or(0);
                        obj.insert("package".to_string(), json!(package_of.get(&target)));
                    }
                    _ => {}
                }
            }
            entries.push(val);
        }
        entries.sort_by_key(|e| e["index"].as_u64().unwrap_or(0));
        sequences_json.push(json!({
            "package": pkg_idx,
            "address": format!("{base:#010x}"),
            "entries": entries,
        }));
    }

    let text = serde_json::to_string(&json!({ "sequences": sequences_json })).map_err(|_| ())?;
    SequenceSet::from_json(&text).map_err(|_| ())
}

fn classify_seq_entry(
    rom: &[u8],
    index: u16,
    word: u32,
    controls: &mut BTreeMap<u16, Value>,
    raw_records: &mut BTreeMap<u16, (u32, u8, u16)>,
) -> Option<u16> {
    if word >> 16 == 0 {
        controls.insert(index, json!({ "index": index, "control": format!("{word:#06x}") }));
        return None;
    }
    if !is_rom_pointer(rom, word) {
        controls.insert(index, json!({ "index": index, "invalid": format!("{word:#010x}") }));
        return None;
    }
    let next = read_rom_u16(rom, word)?;
    let kind = read_rom_u8(rom, word + 2)?;
    if kind > 7 {
        controls.insert(index, json!({ "index": index, "invalid": format!("{word:#010x}") }));
        return None;
    }
    raw_records.insert(index, (word, kind, next));
    Some(next)
}

fn seq_record_bytes(rom: &[u8], addr: u32, kind: u8, following: Option<u32>) -> Vec<u8> {
    let own = match kind {
        5 | 7 => 8,
        1 | 3 => (read_utf16_units(rom, addr + 4).len() + 1) * 2 + 4,
        0 => 3 + walk_bytecode(rom, addr + 3).0.len(),
        2 | 6 => 8 + walk_bytecode(rom, addr + 8).0.len(),
        4 => {
            let room = following
                .map(|n| (n - addr) as usize)
                .unwrap_or(MAX_BYTECODE_WINDOW);
            return rom_slice(rom, addr, room.min(MAX_BYTECODE_WINDOW))
                .map(<[u8]>::to_vec)
                .unwrap_or_default();
        }
        _ => return Vec::new(),
    };
    let len = following
        .map(|n| own.min((n - addr) as usize))
        .unwrap_or(own);
    rom_slice(rom, addr, len)
        .map(<[u8]>::to_vec)
        .unwrap_or_default()
}

fn read_script_package_map(rom: &[u8]) -> BTreeMap<u32, u16> {
    let mut map = BTreeMap::new();
    for idx in 0..PACKAGE_COUNT {
        let Some(ptr) = read_rom_u32(rom, SCRIPT_TABLE_ADDRESS + (idx as u32) * 4) else {
            break;
        };
        if !is_rom_pointer(rom, ptr) {
            break;
        }
        map.entry(ptr).or_insert(idx as u16);
    }
    map
}

fn walk_bytecode(rom: &[u8], start: u32) -> (Vec<u8>, bool, Vec<u8>) {
    let Some(off) = rom_offset(rom, start) else {
        return (Vec::new(), false, Vec::new());
    };
    let code = &rom[off..rom.len().min(off + MAX_BYTECODE_WINDOW)];
    let mut extent = 0usize;
    let mut seen = BTreeSet::new();
    let mut todo = vec![0usize];
    let mut accessors = BTreeSet::new();
    let mut complete = true;

    while let Some(mut at) = todo.pop() {
        loop {
            if !seen.insert(at) {
                break;
            }
            let Some(&op) = code.get(at) else {
                complete = false;
                break;
            };
            let Some(len) = bytecode_instruction_len(code, at) else {
                complete = false;
                break;
            };
            extent = extent.max(at + len);
            let operand = at + 1;
            match op {
                0x02 | 0x03 | 0x15..=0x1A => {
                    if let Some(&acc) = code.get(operand) {
                        accessors.insert(acc);
                    }
                    at += len;
                }
                0x11 => break,
                0x12 => {
                    if let Some(rel) = read_be_u16(code, &mut { operand }) {
                        todo.push(operand + usize::from(rel));
                    }
                    break;
                }
                0x13 => {
                    if let Some(rel) = read_be_u16(code, &mut { operand }) {
                        todo.push(operand + usize::from(rel));
                    }
                    at += len;
                }
                0x1C => {
                    if let Some(rel) = read_be_u16(code, &mut { operand })
                        && let Some(target) = operand.checked_sub(usize::from(rel))
                    {
                        todo.push(target);
                    }
                    at += len;
                }
                _ => at += len,
            }
        }
    }

    let bytes = code.get(..extent).unwrap_or(code).to_vec();
    (bytes, complete, accessors.into_iter().collect())
}

fn bytecode_instruction_len(code: &[u8], at: usize) -> Option<usize> {
    let op = *code.get(at)?;
    let mut pc = at + 1;
    match op {
        0x00 | 0x02 | 0x03 | 0x15..=0x1A => {
            code.get(pc)?;
            Some(2)
        }
        0x01 => {
            read_varint(code, &mut pc)?;
            Some(pc - at)
        }
        0x12 | 0x13 | 0x1C => {
            code.get(pc + 1)?;
            Some(3)
        }
        0x1D => {
            let count = *code.get(pc)?;
            pc += 1;
            for _ in 0..count {
                read_varint(code, &mut pc)?;
            }
            Some(pc - at)
        }
        0x04..=0x11 | 0x14 | 0x1B | 0x1E => Some(1),
        _ => None,
    }
}

fn read_varint(code: &[u8], pc: &mut usize) -> Option<i32> {
    let mut encoded = 0u32;
    loop {
        let &byte = code.get(*pc)?;
        *pc += 1;
        encoded = encoded.wrapping_shl(7) | u32::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            let magnitude = (encoded as i32) >> 1;
            return Some(if encoded & 1 == 0 {
                magnitude
            } else {
                magnitude.wrapping_neg()
            });
        }
    }
}

fn read_be_u16(code: &[u8], pc: &mut usize) -> Option<u16> {
    let hi = *code.get(*pc)?;
    let lo = *code.get(*pc + 1)?;
    *pc += 2;
    Some(u16::from_be_bytes([hi, lo]))
}

fn read_utf16_units(rom: &[u8], addr: u32) -> Vec<u16> {
    let Some(mut off) = rom_offset(rom, addr) else {
        return Vec::new();
    };
    let mut units = Vec::new();
    while off + 2 <= rom.len() && units.len() < 4096 {
        let u = u16::from_le_bytes([rom[off], rom[off + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        off += 2;
    }
    units
}

fn read_string_by_id(rom: &[u8], id: u16) -> String {
    if usize::from(id) >= STRING_COUNT {
        return String::new();
    }
    let Some(ptr) = read_rom_u32(rom, STRING_TABLE_PTRS + u32::from(id) * 4) else {
        return String::new();
    };
    let units = read_utf16_units(rom, ptr);
    let mut text = String::new();
    for u in units {
        if u == 0x0A {
            text.push('\n');
        } else if u < 0x20 {
            let _ = write!(text, "{{0x{u:02x}}}");
        } else if let Some(ch) = char::from_u32(u32::from(u)) {
            text.push(ch);
        }
    }
    text
}

fn is_rom_pointer(rom: &[u8], addr: u32) -> bool {
    let Some(off) = addr.checked_sub(ROM_BASE) else {
        return false;
    };
    (off as usize) < rom.len()
}

fn rom_offset(rom: &[u8], addr: u32) -> Option<usize> {
    let offset = usize::try_from(addr.checked_sub(ROM_BASE)?).ok()?;
    (offset < rom.len()).then_some(offset)
}

fn rom_slice(rom: &[u8], addr: u32, size: usize) -> Option<&[u8]> {
    let start = rom_offset(rom, addr)?;
    let end = start.checked_add(size)?;
    rom.get(start..end)
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0)
}

fn read_rom_u8(rom: &[u8], addr: u32) -> Option<u8> {
    let off = rom_offset(rom, addr)?;
    rom.get(off).copied()
}

fn read_rom_u16(rom: &[u8], addr: u32) -> Option<u16> {
    let slice = rom_slice(rom, addr, 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_rom_u32(rom: &[u8], addr: u32) -> Option<u32> {
    let slice = rom_slice(rom, addr, 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_rom_i32(rom: &[u8], addr: u32) -> Option<i32> {
    read_rom_u32(rom, addr).map(|v| v as i32)
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Computes lowercase SHA-256 hex digest in pure Rust (FIPS 180-4).
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        let next = [a, b, c, d, e, f, g, hh];
        for (slot, delta) in h.iter_mut().zip(next) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = String::with_capacity(64);
    for word in h {
        let _ = write!(out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_zeroed_synthetic_rom_gracefully() {
        let mut rom = vec![0u8; 0x10_0000];
        rom[0xA0..0xAC].copy_from_slice(b"DBZBUUSFURY\0");
        rom[0xAC..0xB0].copy_from_slice(b"BG3E");
        let mut out = Vec::new();
        carve_content(&rom, &mut out, &mut |_, _| {});
        assert!(out.is_empty());
    }

    #[test]
    fn sha256_matches_standard_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
