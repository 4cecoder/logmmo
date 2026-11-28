//! Pure-Rust carver for GBA ROM UI, HUD, minigame, and portrait assets.
//!
//! Carves `ui/pause/`, `portraits/`, `hud/`, and `minigame/` directly from the
//! 8 MiB US *Dragon Ball Z: Buu's Fury* GBA ROM into [`crate::carver::VirtualFile`]
//! entries with zero external dependencies beyond `crates/formats/Cargo.toml`.

use std::fmt::Write as _;

use serde_json::json;

use crate::carver::VirtualFile;
use crate::dialogue::{
    CHARACTER_ENTRY_SIZE, EXPRESSION_COUNT, EXPRESSION_OFFSET, PORTRAIT_FIRST, PORTRAIT_LAST,
};
use crate::hud::{
    BAR_SEGMENTS, CHARACTER_TILE_BYTES, EXP_SEGMENTS, FIXED_TILE_BYTES, OBJ_PALETTE_BYTES,
    OPPONENT_BAR_COLUMNS, TILE_BLOCK_BYTES,
};
use crate::minigame::ICON_COUNT;
use crate::png::{bgr555_palette, indexed_png};
use crate::resource::{decode_packed_stream, decode_resource};
use crate::sprite_extract::OBJ_PALETTE;

const ROM_BASE: u32 = 0x0800_0000;

// HUD tables and tile banks (`docs/re/hud.md`, `crates/formats/src/hud.rs`).
const HUD_HP_CELLS_ADDR: u32 = 0x0807_1CB0;
const HUD_EP_CELLS_ADDR: u32 = 0x0807_1F40;
const HUD_EXP_CELLS_ADDR: u32 = 0x0807_21D0;
const HUD_TILES_FIXED_ADDR: u32 = 0x0871_37D8;
const HUD_TILES_OFF_ADDR: u32 = 0x0871_3AD8;
const HUD_TILES_ON_ADDR: u32 = 0x0871_3FD8;
const HUD_TILES_CHAR_ADDR: u32 = 0x0871_5ED8;
const ENEMY_BAR_TEMPLATE_ADDR: u32 = 0x0871_96E0;
const ENEMY_BAR_COLUMNS_ADDR: u32 = 0x0871_98E4;
const ENEMY_BAR_BYTES: usize = 0x200;

// Portrait character and pointer tables (`crates/formats/src/dialogue.rs`).
const PORTRAIT_CHAR_TABLE_ADDR: u32 = 0x086B_82EC;
const PORTRAIT_CHAR_COUNT: usize = 54;
const PORTRAIT_PTR_TABLE_ADDR: u32 = 0x086F_393C;
const PORTRAIT_SIDE: usize = 64;
const PORTRAIT_PIXELS: usize = PORTRAIT_SIDE * PORTRAIT_SIDE;

// "Watch This!" fusion minigame art (`crates/formats/src/minigame.rs`, `minigame_screen.rs`).
const MINIGAME_PANEL_ADDR: u32 = 0x0807_1758;
const MINIGAME_PANEL_BYTES: usize = 160 * 64;
const MINIGAME_ICON_SIZE: usize = 16;
const MINIGAME_ICON_BYTES: usize = MINIGAME_ICON_SIZE * MINIGAME_ICON_SIZE;
const MINIGAME_ICON_ADDRS: [u32; ICON_COUNT as usize] = [
    0x086B_78C4, // 0: A
    0x086B_7994, // 1: B
    0x086B_7CCC, // 2: Right
    0x086B_7B1C, // 3: Left
    0x086B_7E7C, // 4: Up
    0x086B_7A50, // 5: Down
];

// Pause menu icons (`0x086B_77A4` button/tab icon table + `0x086B_7FAC` goal star resource).
const BUTTON_ICON_TABLE_ADDR: u32 = 0x086B_77A4;
const BUTTON_ICON_RECORD_SIZE: usize = 12;
const GOAL_STAR_ADDR: u32 = 0x086B_7FAC;
const GOAL_STAR_SRC_SIDE: usize = 16;

struct PauseButtonSpec {
    rel_path: &'static str,
    table_index: usize,
    src_w: usize,
    src_h: usize,
    crop_x: usize,
    crop_y: usize,
    crop_w: usize,
    crop_h: usize,
}

const PAUSE_BUTTON_SPECS: [PauseButtonSpec; 4] = [
    PauseButtonSpec {
        rel_path: "ui/pause/icons/tab_left.png",
        table_index: 6,
        src_w: 24,
        src_h: 16,
        crop_x: 0,
        crop_y: 2,
        crop_w: 22,
        crop_h: 11,
    },
    PauseButtonSpec {
        rel_path: "ui/pause/icons/tab_right.png",
        table_index: 7,
        src_w: 24,
        src_h: 16,
        crop_x: 0,
        crop_y: 2,
        crop_w: 22,
        crop_h: 11,
    },
    PauseButtonSpec {
        rel_path: "ui/pause/icons/button_a.png",
        table_index: 3,
        src_w: 16,
        src_h: 16,
        crop_x: 2,
        crop_y: 2,
        crop_w: 11,
        crop_h: 11,
    },
    PauseButtonSpec {
        rel_path: "ui/pause/icons/button_b.png",
        table_index: 1,
        src_w: 16,
        src_h: 16,
        crop_x: 2,
        crop_y: 2,
        crop_w: 11,
        crop_h: 11,
    },
];

/// Carves the `ui/pause/`, `portraits/`, `hud/`, and `minigame/` asset trees from `rom_bytes`
/// into `out`.
///
/// Missing or zeroed ROM tables (such as in synthetic header-only test ROMs) are skipped
/// gracefully without panicking.
pub fn carve_ui_and_portraits(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    let obj_pal = rom_slice(rom_bytes, OBJ_PALETTE, OBJ_PALETTE_BYTES)
        .filter(|pal| pal.iter().any(|&b| b != 0));

    carve_hud(rom_bytes, obj_pal, out);
    carve_minigame(rom_bytes, out);
    carve_portraits(rom_bytes, obj_pal, out);
    carve_pause_ui(rom_bytes, obj_pal, out);
}

fn carve_hud(rom_bytes: &[u8], obj_pal: Option<&[u8]>, out: &mut Vec<VirtualFile>) {
    if let Some(hp_cells) = read_u32_table(
        rom_bytes,
        HUD_HP_CELLS_ADDR,
        usize::from(BAR_SEGMENTS),
        4,
        3,
        TILE_BLOCK_BYTES,
    ) && let Some(ep_cells) = read_u32_table(
        rom_bytes,
        HUD_EP_CELLS_ADDR,
        usize::from(BAR_SEGMENTS),
        4,
        3,
        TILE_BLOCK_BYTES,
    ) && let Some(exp_cells) = read_u32_table(
        rom_bytes,
        HUD_EXP_CELLS_ADDR,
        usize::from(EXP_SEGMENTS),
        2,
        2,
        TILE_BLOCK_BYTES,
    ) {
        let hud_json = json!({
            "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
            "tile_buffer_bytes": TILE_BLOCK_BYTES,
            "fixed_tile_bytes": FIXED_TILE_BYTES,
            "addresses": {
                "hp_cells": HUD_HP_CELLS_ADDR,
                "ep_cells": HUD_EP_CELLS_ADDR,
                "exp_cells": HUD_EXP_CELLS_ADDR,
                "tiles_on": HUD_TILES_ON_ADDR,
                "tiles_off": HUD_TILES_OFF_ADDR,
                "tiles_fixed": HUD_TILES_FIXED_ADDR,
            },
            "tile_character_bytes": CHARACTER_TILE_BYTES,
            "palette_address": OBJ_PALETTE,
            "hp_cells": hp_cells,
            "ep_cells": ep_cells,
            "exp_cells": exp_cells,
            "files": {
                "tiles_on": "tiles_on.bin",
                "tiles_off": "tiles_off.bin",
                "tiles_fixed": "tiles_fixed.bin",
                "tiles_character": "tiles_character.bin",
                "palette": "palette.bgr555",
            },
        });
        if let Ok(bytes) = serde_json::to_vec(&hud_json) {
            out.push(VirtualFile {
                rel_path: "hud/hud.json".to_string(),
                bytes,
            });
        }
    }

    for (rel_path, addr, len) in [
        ("hud/tiles_on.bin", HUD_TILES_ON_ADDR, TILE_BLOCK_BYTES),
        ("hud/tiles_off.bin", HUD_TILES_OFF_ADDR, TILE_BLOCK_BYTES),
        (
            "hud/tiles_fixed.bin",
            HUD_TILES_FIXED_ADDR,
            FIXED_TILE_BYTES,
        ),
        (
            "hud/tiles_character.bin",
            HUD_TILES_CHAR_ADDR,
            CHARACTER_TILE_BYTES,
        ),
    ] {
        if let Some(slice) = rom_slice(rom_bytes, addr, len)
            && slice.iter().any(|&b| b != 0)
        {
            out.push(VirtualFile {
                rel_path: rel_path.to_string(),
                bytes: slice.to_vec(),
            });
        }
    }

    if let Some(pal) = obj_pal
        && !out.iter().any(|f| f.rel_path == "hud/palette.bgr555")
    {
        out.push(VirtualFile {
            rel_path: "hud/palette.bgr555".to_string(),
            bytes: pal.to_vec(),
        });
    }

    if let Some(template) = rom_slice(rom_bytes, ENEMY_BAR_TEMPLATE_ADDR, ENEMY_BAR_BYTES)
        && template.iter().any(|&b| b != 0)
        && let Some(columns) = read_u32_table(
            rom_bytes,
            ENEMY_BAR_COLUMNS_ADDR,
            usize::from(OPPONENT_BAR_COLUMNS),
            4,
            4,
            ENEMY_BAR_BYTES,
        )
    {
        let mut template_hex = String::with_capacity(template.len() * 2);
        for &byte in template {
            let _ = write!(template_hex, "{byte:02x}");
        }
        let enemy_bar = json!({
            "format": "enemy-bar-1",
            "source": {
                "template": format!("{ENEMY_BAR_TEMPLATE_ADDR:#010x}"),
                "columns": format!("{ENEMY_BAR_COLUMNS_ADDR:#010x}"),
            },
            "template_hex": template_hex,
            "columns": columns,
        });
        if let Ok(bytes) = serde_json::to_vec(&enemy_bar) {
            out.push(VirtualFile {
                rel_path: "hud/enemy_bar.json".to_string(),
                bytes,
            });
        }
    }
}

fn carve_minigame(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    if let Some(panel_off) = rom_offset(rom_bytes, MINIGAME_PANEL_ADDR)
        && let Ok(panel) = decode_resource(&rom_bytes[panel_off..])
        && panel.len() == MINIGAME_PANEL_BYTES
    {
        out.push(VirtualFile {
            rel_path: "minigame/panel.bin".to_string(),
            bytes: panel,
        });
    }

    let mut icons = Vec::with_capacity(usize::from(ICON_COUNT) * MINIGAME_ICON_BYTES);
    for &table_addr in &MINIGAME_ICON_ADDRS {
        let Some(icon_pixels) = decode_packed_frame0(rom_bytes, table_addr, MINIGAME_ICON_BYTES)
        else {
            return;
        };
        icons.extend_from_slice(&icon_pixels);
    }
    if icons.len() == usize::from(ICON_COUNT) * MINIGAME_ICON_BYTES {
        out.push(VirtualFile {
            rel_path: "minigame/icons.bin".to_string(),
            bytes: icons,
        });
    }
}

fn carve_portraits(rom_bytes: &[u8], obj_pal: Option<&[u8]>, out: &mut Vec<VirtualFile>) {
    let Some(pal_bytes) = obj_pal else {
        return;
    };
    let palette = bgr555_palette(pal_bytes);

    out.push(VirtualFile {
        rel_path: "portraits/palette.bgr555".to_string(),
        bytes: pal_bytes.to_vec(),
    });

    if let Some(char_table) = rom_slice(
        rom_bytes,
        PORTRAIT_CHAR_TABLE_ADDR,
        PORTRAIT_CHAR_COUNT * CHARACTER_ENTRY_SIZE,
    ) && char_table.iter().any(|&b| b != 0)
    {
        let expr_start = EXPRESSION_OFFSET + 1;
        let expr_end = expr_start + usize::from(EXPRESSION_COUNT);
        let mut characters = Vec::with_capacity(PORTRAIT_CHAR_COUNT);
        for cid in 0..PORTRAIT_CHAR_COUNT {
            let entry = &char_table[cid * CHARACTER_ENTRY_SIZE..(cid + 1) * CHARACTER_ENTRY_SIZE];
            let expressions: Vec<u8> = entry[expr_start..expr_end].to_vec();
            characters.push(json!({
                "character": cid,
                "expressions": expressions,
            }));
        }
        let manifest = json!({
            "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
            "size": [PORTRAIT_SIDE, PORTRAIT_SIDE],
            "format": "indexed 8bpp, index 0 transparent; palette.bgr555 is the 256-colour OBJ palette",
            "palette": {
                "file": "palette.bgr555",
                "rom_address": format!("{OBJ_PALETTE:#010x}"),
            },
            "character_table": {
                "rom_address": format!("{PORTRAIT_CHAR_TABLE_ADDR:#010x}"),
                "stride": CHARACTER_ENTRY_SIZE,
                "count": PORTRAIT_CHAR_COUNT,
            },
            "expression_offset": EXPRESSION_OFFSET,
            "pointer_table": {
                "rom_address": format!("{PORTRAIT_PTR_TABLE_ADDR:#010x}"),
                "first_index": PORTRAIT_FIRST,
                "last_index": PORTRAIT_LAST,
            },
            "characters": characters,
        });
        if let Ok(bytes) = serde_json::to_vec(&manifest) {
            out.push(VirtualFile {
                rel_path: "portraits/portraits.json".to_string(),
                bytes,
            });
        }
    }

    let slot_count = usize::from(PORTRAIT_LAST) + 1;
    let Some(ptr_table) = rom_slice(rom_bytes, PORTRAIT_PTR_TABLE_ADDR, slot_count * 4) else {
        return;
    };
    if !ptr_table.iter().any(|&b| b != 0) {
        return;
    }

    for idx in PORTRAIT_FIRST..=PORTRAIT_LAST {
        let Some(ptr) = read_le_u32(ptr_table, usize::from(idx) * 4) else {
            continue;
        };
        let Some(off) = rom_offset(rom_bytes, ptr) else {
            continue;
        };
        if let Ok(pixels) = decode_resource(&rom_bytes[off..])
            && pixels.len() == PORTRAIT_PIXELS
            && let Ok(png_bytes) = indexed_png(
                u32::try_from(PORTRAIT_SIDE).unwrap_or(64),
                u32::try_from(PORTRAIT_SIDE).unwrap_or(64),
                &pixels,
                &palette,
                true,
            )
        {
            out.push(VirtualFile {
                rel_path: format!("portraits/{idx:03}.png"),
                bytes: png_bytes,
            });
        }
    }
}

fn carve_pause_ui(rom_bytes: &[u8], obj_pal: Option<&[u8]>, out: &mut Vec<VirtualFile>) {
    let Some(pal_bytes) = obj_pal else {
        return;
    };
    let palette = bgr555_palette(pal_bytes);

    if let Some(table) = rom_slice(
        rom_bytes,
        BUTTON_ICON_TABLE_ADDR,
        8 * BUTTON_ICON_RECORD_SIZE,
    ) && table.iter().any(|&b| b != 0)
    {
        for spec in PAUSE_BUTTON_SPECS {
            let Some(frame_table_addr) =
                read_le_u32(table, spec.table_index * BUTTON_ICON_RECORD_SIZE + 8)
            else {
                continue;
            };
            let Some(raw) =
                decode_packed_frame0(rom_bytes, frame_table_addr, spec.src_w * spec.src_h)
            else {
                continue;
            };
            if let Some(cropped) = crop_indexed_icon(
                &raw,
                spec.src_w,
                spec.src_h,
                spec.crop_x,
                spec.crop_y,
                spec.crop_w,
                spec.crop_h,
            ) && let Ok(png_bytes) = indexed_png(
                u32::try_from(spec.crop_w).unwrap_or(0),
                u32::try_from(spec.crop_h).unwrap_or(0),
                &cropped,
                &palette,
                true,
            ) {
                out.push(VirtualFile {
                    rel_path: spec.rel_path.to_string(),
                    bytes: png_bytes,
                });
            }
        }
    }

    if let Some(star_off) = rom_offset(rom_bytes, GOAL_STAR_ADDR)
        && let Ok(raw) = decode_resource(&rom_bytes[star_off..])
        && raw.len() == GOAL_STAR_SRC_SIDE * GOAL_STAR_SRC_SIDE
        && let Some(cropped) =
            crop_indexed_icon(&raw, GOAL_STAR_SRC_SIDE, GOAL_STAR_SRC_SIDE, 1, 0, 14, 15)
        && let Ok(png_bytes) = indexed_png(14, 15, &cropped, &palette, true)
    {
        out.push(VirtualFile {
            rel_path: "ui/pause/icons/goal_star.png".to_string(),
            bytes: png_bytes,
        });
    }
}

/// Crops `(x0, y0, dst_w, dst_h)` from an 8bpp `src_w x src_h` buffer and normalizes black
/// background-matching shadow index `0x01` to transparent index `0x00`.
fn crop_indexed_icon(
    pixels: &[u8],
    src_w: usize,
    src_h: usize,
    x0: usize,
    y0: usize,
    dst_w: usize,
    dst_h: usize,
) -> Option<Vec<u8>> {
    if x0 + dst_w > src_w || y0 + dst_h > src_h || pixels.len() < src_w * src_h {
        return None;
    }
    let mut cropped = Vec::with_capacity(dst_w * dst_h);
    for row in y0..y0 + dst_h {
        for col in x0..x0 + dst_w {
            let idx = pixels[row * src_w + col];
            cropped.push(if idx == 1 { 0 } else { idx });
        }
    }
    Some(cropped)
}

/// Decodes frame 0 of a frame-pointer table (`u32 count`, `u32 frame0_ptr`, ...) whose pixels are
/// stored as a headerless packed bitstream (`decode_packed_stream`).
fn decode_packed_frame0(
    rom_bytes: &[u8],
    frame_table_addr: u32,
    expected_len: usize,
) -> Option<Vec<u8>> {
    let table_off = rom_offset(rom_bytes, frame_table_addr)?;
    let count = read_le_u32(rom_bytes, table_off)?;
    if count == 0 {
        return None;
    }
    let frame0_ptr = read_le_u32(rom_bytes, table_off + 4)?;
    let stream_off = rom_offset(rom_bytes, frame0_ptr)?;
    let decoded = decode_packed_stream(&rom_bytes[stream_off..], expected_len).ok()?;
    (decoded.len() == expected_len).then_some(decoded)
}

/// Reads a `rows x cols` table of little-endian `u32` indices with `stride_words * 4` row stride.
/// Returns `None` when out of bounds, all zeros, or any index is `>= max_val`.
fn read_u32_table(
    rom_bytes: &[u8],
    address: u32,
    rows: usize,
    stride_words: usize,
    cols: usize,
    max_val: usize,
) -> Option<Vec<Vec<usize>>> {
    let stride_bytes = stride_words.checked_mul(4)?;
    let total_bytes = rows.checked_mul(stride_bytes)?;
    let slice = rom_slice(rom_bytes, address, total_bytes)?;
    if !slice.iter().any(|&b| b != 0) {
        return None;
    }
    let mut table = Vec::with_capacity(rows);
    for row_idx in 0..rows {
        let mut row = Vec::with_capacity(cols);
        for col_idx in 0..cols {
            let val = usize::try_from(read_le_u32(
                slice,
                row_idx * stride_bytes + col_idx * 4,
            )?)
            .ok()?;
            if val >= max_val {
                return None;
            }
            row.push(val);
        }
        table.push(row);
    }
    Some(table)
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let chunk = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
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
    use super::carve_ui_and_portraits;
    use crate::carver::VirtualFile;
    use crate::dialogue::PortraitTable;
    use crate::hud::{HudLayout, OpponentBarLayout};
    use crate::pause_art::decode_icon;
    use crate::png::decode_indexed_png;
    use std::collections::BTreeMap;
    use std::path::Path;

    #[test]
    fn synthetic_zeroed_rom_is_skipped_gracefully() {
        let short = vec![0_u8; 0x200];
        let mut out = Vec::new();
        carve_ui_and_portraits(&short, &mut out);
        assert!(out.is_empty());

        let full_zero = vec![0_u8; 8 * 1024 * 1024];
        carve_ui_and_portraits(&full_zero, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn carves_and_validates_all_ui_trees_when_rom_is_available() {
        let rom_path = Path::new("/Users/fource/bytecats/_zig-rust/gb/dbz.gba");
        if !rom_path.is_file() {
            return;
        }
        let rom = std::fs::read(rom_path).expect("ROM reads");
        let mut out: Vec<VirtualFile> = Vec::new();
        carve_ui_and_portraits(&rom, &mut out);

        let by_path: BTreeMap<&str, &[u8]> = out
            .iter()
            .map(|f| (f.rel_path.as_str(), f.bytes.as_slice()))
            .collect();

        // 1. Pause icons (5 files)
        for name in [
            "ui/pause/icons/tab_left.png",
            "ui/pause/icons/tab_right.png",
            "ui/pause/icons/button_a.png",
            "ui/pause/icons/button_b.png",
            "ui/pause/icons/goal_star.png",
        ] {
            let png = by_path.get(name).expect("pause icon carved");
            assert!(decode_icon(png).is_ok(), "{name} decodes as PauseArt icon");
        }

        // 2. HUD (7 files)
        let hud_json = std::str::from_utf8(by_path["hud/hud.json"]).expect("utf8");
        let layout = HudLayout::from_json(
            hud_json,
            by_path["hud/tiles_on.bin"],
            by_path["hud/tiles_off.bin"],
            by_path["hud/tiles_fixed.bin"],
        )
        .expect("HudLayout loads");
        assert_eq!(by_path["hud/tiles_character.bin"].len(), 512);
        assert_eq!(by_path["hud/palette.bgr555"].len(), 512);
        assert!(layout
            .render_rgba(
                by_path["hud/tiles_character.bin"],
                by_path["hud/palette.bgr555"],
                &Default::default(),
                0,
            )
            .is_ok());
        let enemy_json = std::str::from_utf8(by_path["hud/enemy_bar.json"]).expect("utf8");
        assert!(OpponentBarLayout::from_json(enemy_json).is_ok());

        // 3. Minigame (2 files)
        assert_eq!(by_path["minigame/panel.bin"].len(), 160 * 64);
        assert_eq!(by_path["minigame/icons.bin"].len(), 6 * 16 * 16);

        // 4. Portraits (palette + portraits.json + 155 PNGs = 157 files)
        assert_eq!(by_path["portraits/palette.bgr555"].len(), 512);
        let portraits_json =
            std::str::from_utf8(by_path["portraits/portraits.json"]).expect("utf8");
        assert!(PortraitTable::from_json(portraits_json).is_ok());
        for idx in 8..=162 {
            let key = format!("portraits/{idx:03}.png");
            let png = by_path.get(key.as_str()).expect("portrait carved");
            let decoded = decode_indexed_png(png).expect("portrait decodes");
            assert_eq!((decoded.width, decoded.height), (64, 64));
        }

        assert_eq!(out.len(), 5 + 7 + 2 + 157);
    }
}
