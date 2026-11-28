//! Pure-Rust GBA ROM carver for tiny VFX sprite packs and 2.5D Earth World Map ground tiles.
//!
//! Carves:
//! - `sprites/beam/beam.json` + `sprites/beam/frames/*.png` (15 PNGs)
//! - `sprites/final_flash/final_flash.json` + `sprites/final_flash/frames/*.png` (12 PNGs)
//! - `sprites/flame/flame.json` + `sprites/flame/frames/*.png` (17 PNGs: 3 aura + 14 flame)
//! - `sprites/projectiles/projectiles.json` + `sprites/projectiles/frames/*.png` (8 PNGs)
//! - `sprites/script_effects/script_effects.json` + `sprites/script_effects/frames/*.png` (22 PNGs)
//! - `content/world_map_ground.bin` (143,360 bytes = 448x320)

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use crate::carver::VirtualFile;
use crate::png::{bgr555_palette, indexed_png};
use crate::resource::decode_resource;
use crate::sprite_extract::{OBJ_PALETTE, tiles_to_linear};

const ROM_BASE: u32 = 0x0800_0000;

const BEAM_PIECE_TABLE: u32 = 0x0871_D168;
const BEAM_FACING_STRIDE: u32 = 0xC0;
const BIG_BANG_OWNER_RECORD: u32 = 0x0877_10FC;
const BIG_BANG_PIECE_TABLE: u32 = 0x0877_103C;
const BEAM_ROLE_OFFSETS: [(u32, &str); 5] = [
    (0x3C, "body"),
    (0x54, "head_fly_0"),
    (0x60, "head_fly_1"),
    (0x78, "head_stop_0"),
    (0x84, "head_stop_1"),
];

const FINAL_FLASH_TABLE: u32 = 0x0876_174C;
const FINAL_FLASH_KINDS: usize = 3;

const FLAME_KIND_TABLE: u32 = 0x0875_6A04;
const FLAME_KINDS: usize = 3;
const FLAME_AURA_FRAMES: usize = 3;
const FLAME_FACINGS: usize = 4;
const FLAME_ANIMS: usize = 7;

const PROJECTILES_TABLE: u32 = 0x0871_370C;

const SCRIPT_EFFECTS_TABLE: u32 = 0x086B_8124;
const SCRIPT_EFFECT_COUNT: usize = 5;
const SCRIPT_EFFECT_TILE_BYTES: usize = 64;

/// `137_019_136` (`0x082A_BF00`), matching `crates/tools/src/bin/extract-world-map.rs`.
const WORLD_MAP_COMP2_ADDR: u32 = 137_019_136;
const WORLD_MAP_COLS: usize = 14;
const WORLD_MAP_ROWS: usize = 10;
const WORLD_MAP_CHUNK_SIDE: usize = 32;

/// Carves the 5 VFX sprite packs (`beam`, `final_flash`, `flame`, `projectiles`, `script_effects`)
/// and `content/world_map_ground.bin` from `rom_bytes` into `out`.
///
/// Missing or zeroed ROM tables (such as in synthetic header-only test ROMs) are skipped gracefully.
pub fn carve_vfx(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    if let Some(obj_pal) = rom_slice(rom_bytes, OBJ_PALETTE, 512)
        && obj_pal.iter().any(|&b| b != 0)
    {
        let palette = bgr555_palette(obj_pal);
        carve_beam(rom_bytes, &palette, out);
        carve_final_flash(rom_bytes, &palette, out);
        carve_flame(rom_bytes, &palette, out);
        carve_projectiles(rom_bytes, &palette, out);
        carve_script_effects(rom_bytes, &palette, out);
    }

    carve_world_map_ground(rom_bytes, out);
}

#[derive(Clone, Copy)]
struct SpritePiece {
    entry_address: u32,
    pixels_address: u32,
    width: u8,
    height: u8,
    attr0: u16,
    attr1: u16,
    hflip: bool,
    vflip: bool,
    box_bytes: [u8; 4],
    raw: [u8; 12],
}

impl SpritePiece {
    fn file(&self) -> String {
        format!("frames/{:08x}.png", self.pixels_address)
    }

    fn to_json_map(self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert(
            "entry_address".to_string(),
            json!(format!("{:#010x}", self.entry_address)),
        );
        map.insert(
            "pixels_address".to_string(),
            json!(format!("{:#010x}", self.pixels_address)),
        );
        map.insert("file".to_string(), json!(self.file()));
        map.insert("width".to_string(), json!(self.width));
        map.insert("height".to_string(), json!(self.height));
        map.insert("attr0".to_string(), json!(format!("{:#06x}", self.attr0)));
        map.insert("attr1".to_string(), json!(format!("{:#06x}", self.attr1)));
        map.insert("hflip".to_string(), json!(self.hflip));
        map.insert("vflip".to_string(), json!(self.vflip));
        map.insert("box".to_string(), json!(self.box_bytes));
        map
    }
}

fn read_sprite_piece(rom_bytes: &[u8], entry_address: u32) -> Option<SpritePiece> {
    let slice = rom_slice(rom_bytes, entry_address, 12)?;
    let raw: [u8; 12] = slice.try_into().ok()?;
    let width = raw[2];
    let height = raw[3];
    if width == 0 || height == 0 || !width.is_multiple_of(8) || !height.is_multiple_of(8) {
        return None;
    }
    let attr0 = u16::from_le_bytes([raw[4], raw[5]]);
    let attr1 = u16::from_le_bytes([raw[6], raw[7]]);
    let pixels_address = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
    let pixel_len = usize::from(width) * usize::from(height);
    rom_slice(rom_bytes, pixels_address, pixel_len)?;
    Some(SpritePiece {
        entry_address,
        pixels_address,
        width,
        height,
        attr0,
        attr1,
        hflip: (attr1 & 0x1000) != 0,
        vflip: (attr1 & 0x2000) != 0,
        box_bytes: [raw[0], raw[1], width, height],
        raw,
    })
}

fn emit_frame_pngs(
    rom_bytes: &[u8],
    palette: &[[u8; 3]],
    prefix: &str,
    frames: &BTreeMap<u32, (u8, u8)>,
    tiled: bool,
    out: &mut Vec<VirtualFile>,
) -> bool {
    for (&pixels_address, &(width, height)) in frames {
        let w = usize::from(width);
        let h = usize::from(height);
        let Some(raw) = rom_slice(rom_bytes, pixels_address, w * h) else {
            return false;
        };
        let encoded = if tiled {
            let Some(linear) = tiles_to_linear(raw, w, h) else {
                return false;
            };
            indexed_png(u32::from(width), u32::from(height), &linear, palette, true)
        } else {
            indexed_png(u32::from(width), u32::from(height), raw, palette, true)
        };
        let Ok(png_bytes) = encoded else {
            return false;
        };
        out.push(VirtualFile {
            rel_path: format!("{prefix}/frames/{pixels_address:08x}.png"),
            bytes: png_bytes,
        });
    }
    true
}

fn push_pretty_json(rel_path: &str, value: &Value, out: &mut Vec<VirtualFile>) {
    if let Ok(bytes) = serde_json::to_vec_pretty(value) {
        out.push(VirtualFile {
            rel_path: rel_path.to_string(),
            bytes,
        });
    }
}

fn carve_beam(rom_bytes: &[u8], palette: &[[u8; 3]], out: &mut Vec<VirtualFile>) {
    let Some(owner_slice) = rom_slice(rom_bytes, BIG_BANG_OWNER_RECORD, 4) else {
        return;
    };
    let descriptor_scale = u16::from_le_bytes([owner_slice[2], owner_slice[3]]);
    if descriptor_scale == 0 {
        return;
    }

    let mut frame_dims: BTreeMap<u32, (u8, u8)> = BTreeMap::new();
    let mut pieces = Vec::with_capacity(4 * BEAM_ROLE_OFFSETS.len());
    for facing in 0..4u32 {
        let facing_base = BEAM_PIECE_TABLE + facing * BEAM_FACING_STRIDE;
        for (offset, role) in BEAM_ROLE_OFFSETS {
            let Some(piece) = read_sprite_piece(rom_bytes, facing_base + offset) else {
                return;
            };
            frame_dims.insert(piece.pixels_address, (piece.width, piece.height));
            let mut map = Map::new();
            map.insert("facing".to_string(), json!(facing));
            map.insert("role".to_string(), json!(role));
            map.extend(piece.to_json_map());
            pieces.push(Value::Object(map));
        }
    }

    let mut big_bang_pieces = Vec::with_capacity(BEAM_ROLE_OFFSETS.len());
    for (offset, role) in BEAM_ROLE_OFFSETS {
        let Some(piece) = read_sprite_piece(rom_bytes, BIG_BANG_PIECE_TABLE + offset) else {
            return;
        };
        frame_dims.insert(piece.pixels_address, (piece.width, piece.height));
        let mut map = Map::new();
        map.insert("role".to_string(), json!(role));
        map.extend(piece.to_json_map());
        big_bang_pieces.push(Value::Object(map));
    }

    if !emit_frame_pngs(rom_bytes, palette, "sprites/beam", &frame_dims, false, out) {
        return;
    }

    let manifest = json!({
        "source": "targets/dragon_ball_z_buus_fury.gba",
        "notes": "docs/re/player-actions.md, \"Kamehameha\" and \"Big Bang Kamehameha\"",
        "palette": "assets/hud/palette.bgr555 (global OBJ palette; index 0 transparent)",
        "piece_table": format!("{BEAM_PIECE_TABLE:#010x}"),
        "pieces": pieces,
        "big_bang": {
            "owner_record": format!("{BIG_BANG_OWNER_RECORD:#010x}"),
            "descriptor_scale": descriptor_scale,
            "piece_table": format!("{BIG_BANG_PIECE_TABLE:#010x}"),
            "kind": 3,
            "pieces": big_bang_pieces,
        },
    });
    push_pretty_json("sprites/beam/beam.json", &manifest, out);
}

fn carve_final_flash(rom_bytes: &[u8], palette: &[[u8; 3]], out: &mut Vec<VirtualFile>) {
    let mut frame_dims: BTreeMap<u32, (u8, u8)> = BTreeMap::new();
    let mut kinds = Vec::with_capacity(FINAL_FLASH_KINDS);

    for kind in 0..FINAL_FLASH_KINDS {
        let table_entry = FINAL_FLASH_TABLE + u32::try_from(kind * 12).unwrap_or(0);
        let Some(base) = read_le_u32_at(rom_bytes, table_entry) else {
            return;
        };
        if base < ROM_BASE {
            return;
        }
        let mut facings = Vec::with_capacity(4);
        for facing in 0..4u32 {
            let record_addr = base + facing * 24;
            let Some(piece_a) = read_sprite_piece(rom_bytes, record_addr) else {
                return;
            };
            let Some(piece_b) = read_sprite_piece(rom_bytes, record_addr + 12) else {
                return;
            };
            frame_dims.insert(piece_a.pixels_address, (piece_a.width, piece_a.height));
            frame_dims.insert(piece_b.pixels_address, (piece_b.width, piece_b.height));
            facings.push(json!({
                "facing": facing,
                "record_address": format!("{record_addr:#010x}"),
                "piece_a": Value::Object(piece_a.to_json_map()),
                "piece_b": Value::Object(piece_b.to_json_map()),
            }));
        }
        kinds.push(json!({
            "kind": kind,
            "table_entry": format!("{table_entry:#010x}"),
            "base": format!("{base:#010x}"),
            "facings": facings,
        }));
    }

    if !emit_frame_pngs(
        rom_bytes,
        palette,
        "sprites/final_flash",
        &frame_dims,
        false,
        out,
    ) {
        return;
    }

    let manifest = json!({
        "source": "targets/dragon_ball_z_buus_fury.gba",
        "notes": "docs/re/player-actions.md, \"Final Flash (technique 10)\"",
        "palette": "assets/hud/palette.bgr555 (global OBJ palette; index 0 transparent)",
        "table": format!("{FINAL_FLASH_TABLE:#010x}"),
        "kinds": kinds,
    });
    push_pretty_json("sprites/final_flash/final_flash.json", &manifest, out);
}

fn carve_flame(rom_bytes: &[u8], palette: &[[u8; 3]], out: &mut Vec<VirtualFile>) {
    let mut kinds = Vec::with_capacity(FLAME_KINDS);
    let mut aura_table = 0u32;
    let mut flame_table = 0u32;

    for kind in 0..FLAME_KINDS {
        let entry_addr = FLAME_KIND_TABLE + u32::try_from(kind * 12).unwrap_or(0);
        let Some(aura_ptr) = read_le_u32_at(rom_bytes, entry_addr) else {
            return;
        };
        let Some(flame_ptr) = read_le_u32_at(rom_bytes, entry_addr + 4) else {
            return;
        };
        let Some(scale) = read_le_u32_at(rom_bytes, entry_addr + 8) else {
            return;
        };
        if aura_ptr < ROM_BASE || flame_ptr < ROM_BASE {
            return;
        }
        if kind == 0 {
            aura_table = aura_ptr;
            flame_table = flame_ptr;
        }
        kinds.push(json!({
            "kind": kind,
            "aura_table": format!("{aura_ptr:#010x}"),
            "flame_table": format!("{flame_ptr:#010x}"),
            "scale": scale,
        }));
    }

    let mut frame_dims: BTreeMap<u32, (u8, u8)> = BTreeMap::new();
    let mut aura = Vec::with_capacity(FLAME_AURA_FRAMES);
    for idx in 0..FLAME_AURA_FRAMES {
        let entry_addr = aura_table + u32::try_from(idx * 12).unwrap_or(0);
        let Some(piece) = read_sprite_piece(rom_bytes, entry_addr) else {
            return;
        };
        frame_dims.insert(piece.pixels_address, (piece.width, piece.height));
        aura.push(Value::Object(piece.to_json_map()));
    }

    let mut flame = Vec::with_capacity(FLAME_FACINGS);
    for facing in 0..FLAME_FACINGS {
        let mut row = Vec::with_capacity(FLAME_ANIMS);
        for anim in 0..FLAME_ANIMS {
            let idx = facing * FLAME_ANIMS + anim;
            let entry_addr = flame_table + u32::try_from(idx * 12).unwrap_or(0);
            let Some(piece) = read_sprite_piece(rom_bytes, entry_addr) else {
                return;
            };
            frame_dims.insert(piece.pixels_address, (piece.width, piece.height));
            let mut map = piece.to_json_map();
            map.insert("facing".to_string(), json!(facing));
            map.insert("anim".to_string(), json!(anim));
            row.push(Value::Object(map));
        }
        flame.push(Value::Array(row));
    }

    if !emit_frame_pngs(rom_bytes, palette, "sprites/flame", &frame_dims, false, out) {
        return;
    }

    let manifest = json!({
        "source": "targets/dragon_ball_z_buus_fury.gba",
        "notes": "docs/re/player-actions.md, \"Flame Kamehameha (technique 11)\"",
        "palette": "assets/hud/palette.bgr555 (global OBJ palette; index 0 transparent)",
        "kind_table": format!("{FLAME_KIND_TABLE:#010x}"),
        "kinds": kinds,
        "aura": aura,
        "flame": flame,
    });
    push_pretty_json("sprites/flame/flame.json", &manifest, out);
}

fn carve_projectiles(rom_bytes: &[u8], palette: &[[u8; 3]], out: &mut Vec<VirtualFile>) {
    let mut frame_dims: BTreeMap<u32, (u8, u8)> = BTreeMap::new();
    let mut frames = Vec::with_capacity(16);

    for facing in 0..4usize {
        for animation in 0..4usize {
            let entry_addr = PROJECTILES_TABLE + u32::try_from((facing * 4 + animation) * 12).unwrap_or(0);
            let Some(piece) = read_sprite_piece(rom_bytes, entry_addr) else {
                return;
            };
            frame_dims.insert(piece.pixels_address, (piece.width, piece.height));
            let mut entry_bytes = String::with_capacity(24);
            for b in piece.raw {
                let _ = write!(entry_bytes, "{b:02x}");
            }
            let mut map = Map::new();
            map.insert("facing".to_string(), json!(facing));
            map.insert("animation".to_string(), json!(animation));
            map.extend(piece.to_json_map());
            map.insert("entry_bytes".to_string(), json!(entry_bytes));
            frames.push(Value::Object(map));
        }
    }

    if !emit_frame_pngs(
        rom_bytes,
        palette,
        "sprites/projectiles",
        &frame_dims,
        true,
        out,
    ) {
        return;
    }

    let manifest = json!({
        "source": "targets/dragon_ball_z_buus_fury.gba",
        "notes": "docs/re/player-actions.md",
        "palette": "assets/hud/palette.bgr555 (global OBJ palette at 0x0805652C; index 0 transparent)",
        "pixel_format": "8-bit indexed PNG, one byte per pixel, row-major; index 0 transparent",
        "animation_table": format!("{PROJECTILES_TABLE:#010x}"),
        "frames": frames,
    });
    push_pretty_json("sprites/projectiles/projectiles.json", &manifest, out);
}

fn carve_script_effects(rom_bytes: &[u8], palette: &[[u8; 3]], out: &mut Vec<VirtualFile>) {
    let mut entries = Vec::with_capacity(SCRIPT_EFFECT_COUNT);
    let mut pending_pngs: Vec<(String, Vec<u8>)> = Vec::new();

    for value in 0..SCRIPT_EFFECT_COUNT {
        let ptr_addr = SCRIPT_EFFECTS_TABLE + u32::try_from(4 + value * 4).unwrap_or(0);
        let Some(entry_addr) = read_le_u32_at(rom_bytes, ptr_addr) else {
            return;
        };
        let Some(entry_off) = rom_offset(rom_bytes, entry_addr) else {
            return;
        };
        let Some(kind) = read_le_u32_at(rom_bytes, entry_addr) else {
            return;
        };
        let Some(size) = read_le_u32_at(rom_bytes, entry_addr + 4) else {
            return;
        };
        let Ok(decoded) = decode_resource(&rom_bytes[entry_off..]) else {
            return;
        };
        if decoded.is_empty() || !decoded.len().is_multiple_of(SCRIPT_EFFECT_TILE_BYTES) {
            return;
        }
        let tile_count = decoded.len() / SCRIPT_EFFECT_TILE_BYTES;
        let mut frame_paths = Vec::with_capacity(tile_count);
        for tile in 0..tile_count {
            let start = tile * SCRIPT_EFFECT_TILE_BYTES;
            let Ok(png_bytes) = indexed_png(
                8,
                8,
                &decoded[start..start + SCRIPT_EFFECT_TILE_BYTES],
                palette,
                true,
            ) else {
                return;
            };
            let rel_in_pack = format!("frames/v{value}_{tile:02}.png");
            pending_pngs.push((format!("sprites/script_effects/{rel_in_pack}"), png_bytes));
            frame_paths.push(rel_in_pack);
        }
        entries.push(json!({
            "value": value,
            "entry_address": format!("{entry_addr:#010x}"),
            "kind": kind,
            "size": size,
            "frames": frame_paths,
        }));
    }

    for (rel_path, bytes) in pending_pngs {
        out.push(VirtualFile { rel_path, bytes });
    }

    let manifest = json!({
        "source": "dragon_ball_z_buus_fury.gba",
        "notes": "docs/re/script-commands.md, accessor 90; palette assets/sprites/obj_palette.bgr555",
        "table": format!("{SCRIPT_EFFECTS_TABLE:#010x}"),
        "entries": entries,
    });
    push_pretty_json("sprites/script_effects/script_effects.json", &manifest, out);
}

fn carve_world_map_ground(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(hdr_off) = rom_offset(rom_bytes, WORLD_MAP_COMP2_ADDR) else {
        return;
    };
    let count = WORLD_MAP_COLS * WORLD_MAP_ROWS;
    if hdr_off + 8 + count * 4 > rom_bytes.len() {
        return;
    }
    let w = usize::from(rom_bytes[hdr_off + 4]);
    let h = usize::from(rom_bytes[hdr_off + 5]);
    if (w, h) != (WORLD_MAP_COLS, WORLD_MAP_ROWS) {
        return;
    }

    let full_w = w * WORLD_MAP_CHUNK_SIDE;
    let full_h = h * WORLD_MAP_CHUNK_SIDE;
    let mut grid = vec![0u8; full_w * full_h];
    let mut decoded_chunks = 0usize;

    for idx in 0..count {
        let Some(ptr) = read_le_u32(rom_bytes, hdr_off + 8 + idx * 4) else {
            continue;
        };
        if ptr < ROM_BASE {
            continue;
        }
        let Some(off) = rom_offset(rom_bytes, ptr) else {
            continue;
        };
        let Ok(decoded) = decode_resource(&rom_bytes[off..]) else {
            continue;
        };
        decoded_chunks += 1;
        let cx = idx % w;
        let cy = idx / w;
        for ty in 0..WORLD_MAP_CHUNK_SIDE {
            for tx in 0..WORLD_MAP_CHUNK_SIDE {
                let tile = decoded.get(ty * WORLD_MAP_CHUNK_SIDE + tx).copied().unwrap_or(0);
                let gx = cx * WORLD_MAP_CHUNK_SIDE + tx;
                let gy = cy * WORLD_MAP_CHUNK_SIDE + ty;
                grid[gy * full_w + gx] = tile;
            }
        }
    }

    if decoded_chunks == 0 {
        return;
    }

    out.push(VirtualFile {
        rel_path: "content/world_map_ground.bin".to_string(),
        bytes: grid,
    });
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let chunk = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
}

fn read_le_u32_at(rom_bytes: &[u8], address: u32) -> Option<u32> {
    let offset = rom_offset(rom_bytes, address)?;
    read_le_u32(rom_bytes, offset)
}

fn rom_offset(rom_bytes: &[u8], address: u32) -> Option<usize> {
    let offset = usize::try_from(address.checked_sub(ROM_BASE)?).ok()?;
    (offset < rom_bytes.len()).then_some(offset)
}

fn rom_slice(rom_bytes: &[u8], address: u32, size: usize) -> Option<&[u8]> {
    let start = rom_offset(rom_bytes, address)?;
    let end = start.checked_add(size)?;
    rom_bytes.get(start..end)
}

#[cfg(test)]
mod tests {
    use super::carve_vfx;
    use crate::carver::VirtualFile;
    use crate::png::decode_indexed_png;
    use serde_json::Value;
    use std::collections::BTreeMap;
    use std::path::Path;

    #[test]
    fn synthetic_zeroed_rom_is_skipped_gracefully() {
        let short = vec![0_u8; 0x200];
        let mut out = Vec::new();
        carve_vfx(&short, &mut out);
        assert!(out.is_empty());

        let full_zero = vec![0_u8; 8 * 1024 * 1024];
        carve_vfx(&full_zero, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn carves_and_matches_all_vfx_packs_and_world_map_ground() {
        let rom_path = Path::new("/Users/fource/bytecats/_zig-rust/gb/dbz.gba");
        let assets_dir = Path::new("/Users/fource/Games/logmmo/assets");
        if !rom_path.is_file() || !assets_dir.is_dir() {
            return;
        }

        let rom = std::fs::read(rom_path).expect("ROM reads");
        let mut out: Vec<VirtualFile> = Vec::new();
        carve_vfx(&rom, &mut out);

        let by_path: BTreeMap<&str, &[u8]> = out
            .iter()
            .map(|f| (f.rel_path.as_str(), f.bytes.as_slice()))
            .collect();
        assert_eq!(by_path.len(), out.len(), "no duplicate paths");

        let json_packs = [
            ("sprites/beam/beam.json", "sprites/beam", 15usize),
            (
                "sprites/final_flash/final_flash.json",
                "sprites/final_flash",
                12usize,
            ),
            ("sprites/flame/flame.json", "sprites/flame", 17usize),
            (
                "sprites/projectiles/projectiles.json",
                "sprites/projectiles",
                8usize,
            ),
            (
                "sprites/script_effects/script_effects.json",
                "sprites/script_effects",
                22usize,
            ),
        ];

        for (json_rel, pack_dir, expected_pngs) in json_packs {
            let carved_json: Value =
                serde_json::from_slice(by_path.get(json_rel).expect("carved JSON present"))
                    .expect("carved JSON parses");
            let ref_json_bytes =
                std::fs::read(assets_dir.join(json_rel)).expect("reference JSON reads");
            let ref_json: Value =
                serde_json::from_slice(&ref_json_bytes).expect("reference JSON parses");
            assert_eq!(carved_json, ref_json, "JSON mismatch for {json_rel}");

            let frame_prefix = format!("{pack_dir}/frames/");
            let carved_frames: Vec<(&str, &[u8])> = by_path
                .iter()
                .filter(|(p, _)| p.starts_with(&frame_prefix))
                .map(|(p, b)| (*p, *b))
                .collect();
            assert_eq!(
                carved_frames.len(),
                expected_pngs,
                "unexpected PNG count for {pack_dir}"
            );

            for (rel_path, carved_png) in carved_frames {
                let ref_png =
                    std::fs::read(assets_dir.join(rel_path)).expect("reference PNG reads");
                let dec_carved = decode_indexed_png(carved_png).expect("carved PNG decodes");
                let dec_ref = decode_indexed_png(&ref_png).expect("reference PNG decodes");
                assert_eq!(
                    dec_carved, dec_ref,
                    "decoded PNG pixels mismatch for {rel_path}"
                );
            }
        }

        let carved_wmg = by_path
            .get("content/world_map_ground.bin")
            .expect("world_map_ground.bin carved");
        assert_eq!(carved_wmg.len(), 143_360);
        let ref_wmg = std::fs::read(assets_dir.join("content/world_map_ground.bin"))
            .expect("reference world_map_ground.bin reads");
        assert_eq!(
            *carved_wmg,
            ref_wmg.as_slice(),
            "world_map_ground.bin byte mismatch"
        );

        // 5 JSONs + (15 + 12 + 17 + 8 + 22 = 74 PNGs) + 1 world_map_ground.bin = 80 files
        assert_eq!(out.len(), 80);
    }
}
