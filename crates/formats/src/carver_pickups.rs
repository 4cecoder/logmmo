//! Pure-Rust GBA ROM carver for pickups, supplies, equipment items, orbs, door digits,
//! named technique HUD icons, HUD STAT badges, and `sprites/pickups/carved_pack.bin`.
//!
//! Ported from `scripts/carve_rom_assets.py` so desktop, Android JNI, and WebAssembly BYOR builds
//! can carve all runtime art natively from the US *Dragon Ball Z: Buu's Fury* ROM without Python.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::carver::VirtualFile;
use crate::dialogue::{
    CHARACTER_ENTRY_SIZE, EXPRESSION_OFFSET, PORTRAIT_FIRST, PORTRAIT_LAST,
};
use crate::items::{ITEM_COUNT, ITEM_RECORD_SIZE, ITEM_TABLE_ADDRESS};
use crate::resource::decode_resource;
use crate::sprite_extract::{OBJ_PALETTE, tiles_to_linear};
use crate::supplies::SUPPLY_COUNT;

const ROM_BASE: u32 = 0x0800_0000;
const STRING_TABLE_PTRS: u32 = 0x0806_BCE8;
const STRING_COUNT: usize = 1534;

const TECHNIQUE_TABLE_ADDRESS: u32 = 0x0871_DAF8;
const TECHNIQUE_RECORD_SIZE: usize = 24;
const TECHNIQUE_COUNT: usize = 24;
const TECHNIQUE_ICON_W: usize = 32;
const TECHNIQUE_ICON_H: usize = 16;
const TECHNIQUE_ICON_BYTES: usize = TECHNIQUE_ICON_W * TECHNIQUE_ICON_H;
const HUD_STAT_ADDRS: [u32; 2] = [0x0871_44D8, 0x0871_46D8];

const SUPPLY_TABLE_ADDRESS: u32 = 0x083B_D2F8;
const SUPPLY_RECORD_SIZE: usize = 52;
const ITEM_ICON_SIDE: usize = 16;
const SCRIPT_EFFECT_V3_ADDR: u32 = 0x086B_81E8;
const HP_HEART_FRAMES: usize = 4;
const HP_HEART_SIDE: usize = 8;

const SMALL_FONT_TABLE: u32 = 0x0806_D4E0;
const TITLE_FONT_TABLE: u32 = 0x0875_3A20;

const PORTRAIT_CHAR_TABLE_ADDR: u32 = 0x086B_82EC;
const PORTRAIT_CHAR_COUNT: usize = 54;
const PORTRAIT_PTR_TABLE_ADDR: u32 = 0x086F_393C;
const PORTRAIT_SRC_SIDE: usize = 64;
const PORTRAIT_BADGE_SIDE: usize = 24;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const MAX_STORED_BLOCK: usize = 0xFFFF;

struct OrbSpec {
    name: &'static str,
    addr: u32,
    width: usize,
    height: usize,
}

const ORB_SPECS: [OrbSpec; 14] = [
    OrbSpec { name: "ki_orb_blue_small", addr: 0x0872_0864, width: 8, height: 8 },
    OrbSpec { name: "ki_orb_blue_med", addr: 0x0872_08A4, width: 16, height: 16 },
    OrbSpec { name: "ki_orb_blue_large", addr: 0x0872_09A4, width: 16, height: 16 },
    OrbSpec { name: "ki_orb_cyan_small", addr: 0x0872_0AA4, width: 8, height: 8 },
    OrbSpec { name: "ki_orb_cyan_med", addr: 0x0872_0AE4, width: 16, height: 16 },
    OrbSpec { name: "ki_orb_cyan_large", addr: 0x0872_0BE4, width: 16, height: 16 },
    OrbSpec { name: "energy_orb_yellow_small", addr: 0x0872_0CE4, width: 8, height: 8 },
    OrbSpec { name: "energy_orb_yellow_med", addr: 0x0872_0D24, width: 16, height: 16 },
    OrbSpec { name: "energy_orb_yellow_large", addr: 0x0872_0E24, width: 16, height: 16 },
    OrbSpec { name: "energy_orb_orange_small", addr: 0x0872_0F24, width: 8, height: 8 },
    OrbSpec { name: "energy_orb_orange_med", addr: 0x0872_0F64, width: 16, height: 16 },
    OrbSpec { name: "energy_orb_orange_large", addr: 0x0872_1064, width: 16, height: 16 },
    OrbSpec { name: "gold_star", addr: 0x0805_5058, width: 8, height: 8 },
    OrbSpec { name: "target_cursor", addr: 0x0872_50C8, width: 16, height: 16 },
];

#[derive(Clone)]
struct RgbaImage {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

/// Carves technique HUD icons + manifest, pickup/supply/item/orb sprites + manifest,
/// gold GBA door digits + manifest, and `sprites/pickups/carved_pack.bin`.
///
/// Missing or zeroed ROM tables (such as in synthetic header-only test ROMs) are skipped
/// gracefully so test fixtures emit zero files without panicking.
pub fn carve_pickups_and_doors(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    let mut pack_entries: Vec<(u16, u16, RgbaImage)> = Vec::new();

    if let Some(obj_pal) = rom_slice(rom_bytes, OBJ_PALETTE, 512)
        && obj_pal.iter().any(|&b| b != 0)
    {
        let palette = obj_rgba_palette(obj_pal);
        carve_techniques(rom_bytes, &palette, out, &mut pack_entries);
        carve_pickups(rom_bytes, &palette, out, &mut pack_entries);
    }

    carve_door_digits(rom_bytes, out, &mut pack_entries);

    if let Some(obj_pal) = rom_slice(rom_bytes, OBJ_PALETTE, 512)
        && obj_pal.iter().any(|&b| b != 0)
    {
        let palette = obj_rgba_palette(obj_pal);
        collect_portrait_badges(rom_bytes, &palette, &mut pack_entries);
    }

    if !pack_entries.is_empty() {
        pack_entries.sort_by_key(|(tag, _, _)| *tag);
        out.push(VirtualFile {
            rel_path: "sprites/pickups/carved_pack.bin".to_string(),
            bytes: build_carved_pack_bytes(&pack_entries),
        });
    }
}

fn carve_techniques(
    rom_bytes: &[u8],
    palette: &[[u8; 4]; 256],
    out: &mut Vec<VirtualFile>,
    pack_entries: &mut Vec<(u16, u16, RgbaImage)>,
) {
    let Some(table) = rom_slice(
        rom_bytes,
        TECHNIQUE_TABLE_ADDRESS,
        TECHNIQUE_COUNT * TECHNIQUE_RECORD_SIZE,
    ) else {
        return;
    };
    if !table.iter().any(|&b| b != 0) {
        return;
    }
    let Some(str_tbl_off) = string_table_offset(rom_bytes) else {
        return;
    };

    let mut tech_entries = Vec::with_capacity(TECHNIQUE_COUNT);
    let mut pending_files: Vec<VirtualFile> = Vec::with_capacity(TECHNIQUE_COUNT * 2 + 2);
    let mut tech_pack: Vec<(u16, u16, RgbaImage)> = Vec::with_capacity(TECHNIQUE_COUNT + 2);

    for idx in 0..TECHNIQUE_COUNT {
        let base = idx * TECHNIQUE_RECORD_SIZE;
        let icon_a = read_le_u32(table, base + 4).unwrap_or(0);
        let icon_b = read_le_u32(table, base + 8).unwrap_or(0);
        let name_id = read_le_u16(table, base + 12).unwrap_or(0);
        let name = read_string_by_id(rom_bytes, str_tbl_off, name_id).unwrap_or_default();
        let slug_src = if name.is_empty() {
            format!("none_{idx}")
        } else {
            name.clone()
        };
        let slug = slugify(&slug_src);

        let Some(raw_a) = rom_slice(rom_bytes, icon_a, TECHNIQUE_ICON_BYTES) else {
            return;
        };
        let Some(raw_b) = rom_slice(rom_bytes, icon_b, TECHNIQUE_ICON_BYTES) else {
            return;
        };
        let Some(img_a) = decode_8bpp_tiles_rgba(raw_a, TECHNIQUE_ICON_W, TECHNIQUE_ICON_H, palette) else {
            return;
        };
        let Some(img_b) = decode_8bpp_tiles_rgba(raw_b, TECHNIQUE_ICON_W, TECHNIQUE_ICON_H, palette) else {
            return;
        };

        let file_a = format!("tech_{idx:02}_{slug}_a.png");
        let file_b = format!("tech_{idx:02}_{slug}_b.png");
        pending_files.push(VirtualFile {
            rel_path: format!("techniques/icons/{file_a}"),
            bytes: encode_rgba_png(&img_a),
        });
        pending_files.push(VirtualFile {
            rel_path: format!("techniques/icons/{file_b}"),
            bytes: encode_rgba_png(&img_b),
        });
        tech_pack.push((0, idx as u16, img_a));

        tech_entries.push(json!({
            "index": idx,
            "name": name,
            "slug": slug,
            "width": TECHNIQUE_ICON_W,
            "height": TECHNIQUE_ICON_H,
            "bpp": 8,
            "icon_a_address": format!("0x{icon_a:08x}"),
            "icon_b_address": format!("0x{icon_b:08x}"),
            "icon_a_file": file_a,
            "icon_b_file": file_b,
        }));
    }

    let mut stat_entries = Vec::with_capacity(HUD_STAT_ADDRS.len());
    for (i, &addr) in HUD_STAT_ADDRS.iter().enumerate() {
        let Some(raw) = rom_slice(rom_bytes, addr, TECHNIQUE_ICON_BYTES) else {
            return;
        };
        let Some(img) = decode_8bpp_tiles_rgba(raw, TECHNIQUE_ICON_W, TECHNIQUE_ICON_H, palette) else {
            return;
        };
        let fname = format!("hud_stat_{i}.png");
        pending_files.push(VirtualFile {
            rel_path: format!("techniques/icons/{fname}"),
            bytes: encode_rgba_png(&img),
        });
        tech_pack.push((4, i as u16, img));
        stat_entries.push(json!({
            "name": format!("hud_stat_{i}"),
            "address": format!("0x{addr:08x}"),
            "width": TECHNIQUE_ICON_W,
            "height": TECHNIQUE_ICON_H,
            "file": fname,
        }));
    }

    let manifest = json!({
        "source_rom": "DBZBUUSFURY (BG3E)",
        "palette": "assets/hud/palette.bgr555",
        "format": "32x16 8bpp GBA tiled -> RGBA PNG (index 0 transparent)",
        "count": tech_entries.len(),
        "techniques": tech_entries,
        "hud_stat_icons": stat_entries,
    });
    if let Ok(mut bytes) = serde_json::to_vec_pretty(&manifest) {
        bytes.push(b'\n');
        pending_files.push(VirtualFile {
            rel_path: "techniques/icons/manifest.json".to_string(),
            bytes,
        });
    }

    out.extend(pending_files);
    pack_entries.extend(tech_pack);
}

fn carve_pickups(
    rom_bytes: &[u8],
    palette: &[[u8; 4]; 256],
    out: &mut Vec<VirtualFile>,
    pack_entries: &mut Vec<(u16, u16, RgbaImage)>,
) {
    let Some(str_tbl_off) = string_table_offset(rom_bytes) else {
        return;
    };
    let Some(supply_table) = rom_slice(
        rom_bytes,
        SUPPLY_TABLE_ADDRESS,
        SUPPLY_COUNT * SUPPLY_RECORD_SIZE,
    ) else {
        return;
    };
    if !supply_table.iter().any(|&b| b != 0) {
        return;
    }
    let Some(item_table) = rom_slice(
        rom_bytes,
        ITEM_TABLE_ADDRESS,
        ITEM_COUNT * ITEM_RECORD_SIZE,
    ) else {
        return;
    };
    if !item_table.iter().any(|&b| b != 0) {
        return;
    }

    let mut supply_entries = Vec::with_capacity(SUPPLY_COUNT);
    let mut supply_images: BTreeMap<usize, RgbaImage> = BTreeMap::new();
    let mut pending_files: Vec<VirtualFile> = Vec::new();

    for sid in 0..SUPPLY_COUNT {
        let rec = &supply_table[sid * SUPPLY_RECORD_SIZE..(sid + 1) * SUPPLY_RECORD_SIZE];
        let tab = if rec[0] & 1 != 0 { "story" } else { "supplies" };
        let name_id = u16::from_le_bytes([rec[4], rec[5]]);
        let name = read_string_by_id(rom_bytes, str_tbl_off, name_id).unwrap_or_default();
        let slug = slugify(&name);
        let w1 = read_le_u32(rec, 12).unwrap_or(0) as usize;
        let h1 = read_le_u32(rec, 16).unwrap_or(0) as usize;
        let ptr1 = read_le_u32(rec, 24).unwrap_or(0);
        if w1 == 0 || h1 == 0 {
            return;
        }
        let Some(off) = rom_offset(rom_bytes, ptr1) else {
            return;
        };
        let Ok(raw) = decode_resource(&rom_bytes[off..]) else {
            return;
        };
        let Some(img) = decode_8bpp_linear_rgba(&raw, w1, h1, palette) else {
            return;
        };
        let rel = format!("supplies/supply_{sid:02}_{slug}.png");
        pending_files.push(VirtualFile {
            rel_path: format!("sprites/pickups/{rel}"),
            bytes: encode_rgba_png(&img),
        });
        supply_images.insert(sid, img);
        supply_entries.push(json!({
            "id": sid,
            "name": name,
            "tab": tab,
            "width": w1,
            "height": h1,
            "blob_address": format!("0x{ptr1:08x}"),
            "file": rel,
        }));
    }

    let mut item_entries = Vec::with_capacity(ITEM_COUNT);
    let mut item_images: BTreeMap<usize, RgbaImage> = BTreeMap::new();
    for iid in 0..ITEM_COUNT {
        let rec = &item_table[iid * ITEM_RECORD_SIZE..(iid + 1) * ITEM_RECORD_SIZE];
        let name_id = u16::from_le_bytes([rec[0], rec[1]]);
        let name = read_string_by_id(rom_bytes, str_tbl_off, name_id).unwrap_or_default();
        let slug = slugify(&name);
        let ptr = read_le_u32(rec, 16).unwrap_or(0);
        let slot = rec[20];
        let slot_label = match slot {
            0 => "body",
            1 => "hands",
            2 => "feet",
            3 => "accessory",
            _ => "gear",
        };
        let Some(off) = rom_offset(rom_bytes, ptr) else {
            return;
        };
        let Ok(raw) = decode_resource(&rom_bytes[off..]) else {
            return;
        };
        let Some(img) = decode_8bpp_linear_rgba(&raw, ITEM_ICON_SIDE, ITEM_ICON_SIDE, palette) else {
            return;
        };
        let rel = format!("items/item_{iid:03}_{slot_label}_{slug}.png");
        pending_files.push(VirtualFile {
            rel_path: format!("sprites/pickups/{rel}"),
            bytes: encode_rgba_png(&img),
        });
        item_images.insert(iid, img);
        item_entries.push(json!({
            "id": iid,
            "slot": slot,
            "slot_label": slot_label,
            "name": name,
            "width": ITEM_ICON_SIDE,
            "height": ITEM_ICON_SIDE,
            "blob_address": format!("0x{ptr:08x}"),
            "file": rel,
        }));
    }

    let mut orb_entries = Vec::with_capacity(ORB_SPECS.len() + HP_HEART_FRAMES);
    let mut orb_images: BTreeMap<String, RgbaImage> = BTreeMap::new();
    for spec in ORB_SPECS {
        let Some(raw) = rom_slice(rom_bytes, spec.addr, spec.width * spec.height) else {
            return;
        };
        let Some(img) = decode_8bpp_tiles_rgba(raw, spec.width, spec.height, palette) else {
            return;
        };
        let rel = format!("orbs/{}.png", spec.name);
        pending_files.push(VirtualFile {
            rel_path: format!("sprites/pickups/{rel}"),
            bytes: encode_rgba_png(&img),
        });
        orb_images.insert(spec.name.to_string(), img);
        orb_entries.push(json!({
            "name": spec.name,
            "address": format!("0x{:08x}", spec.addr),
            "width": spec.width,
            "height": spec.height,
            "file": rel,
        }));
    }

    if let Some(heart_off) = rom_offset(rom_bytes, SCRIPT_EFFECT_V3_ADDR)
        && let Ok(decoded) = decode_resource(&rom_bytes[heart_off..])
        && decoded.len() >= HP_HEART_FRAMES * HP_HEART_SIDE * HP_HEART_SIDE
    {
        let frame_bytes = HP_HEART_SIDE * HP_HEART_SIDE;
        for fi in 0..HP_HEART_FRAMES {
            let chunk = &decoded[fi * frame_bytes..(fi + 1) * frame_bytes];
            if let Some(img) = decode_8bpp_linear_rgba(chunk, HP_HEART_SIDE, HP_HEART_SIDE, palette) {
                let name = format!("hp_heart_{fi:02}");
                let rel = format!("orbs/{name}.png");
                pending_files.push(VirtualFile {
                    rel_path: format!("sprites/pickups/{rel}"),
                    bytes: encode_rgba_png(&img),
                });
                orb_images.insert(name.clone(), img);
                orb_entries.push(json!({
                    "name": name,
                    "source": format!("assets/sprites/script_effects/frames/v3_{fi:02}.png"),
                    "width": HP_HEART_SIDE,
                    "height": HP_HEART_SIDE,
                    "file": rel,
                }));
            }
        }
    }

    let alias_sources: [(&str, Option<&RgbaImage>); 17] = [
        ("capsule.png", supply_images.get(&22)),
        ("clothes_accessory.png", item_images.get(&113)),
        ("clothes_armor.png", item_images.get(&3)),
        ("clothes_boots.png", item_images.get(&78)),
        ("clothes_gi.png", item_images.get(&2)),
        ("clothes_gloves.png", item_images.get(&45)),
        ("clothes_shirt.png", item_images.get(&1)),
        ("drink_elixir.png", supply_images.get(&17)),
        ("drink_soda.png", supply_images.get(&12)),
        ("food_chicken.png", supply_images.get(&2)),
        ("food_hamburger.png", supply_images.get(&3)),
        ("food_miso_soup.png", supply_images.get(&0)),
        ("hp_orb.png", orb_images.get("hp_heart_00")),
        ("ki_orb.png", orb_images.get("ki_orb_cyan_med")),
        ("senzu_bean.png", supply_images.get(&21)),
        ("zenie_coin.png", orb_images.get("gold_star")),
        ("zenie_orb.png", orb_images.get("energy_orb_yellow_med")),
    ];

    let mut canonical_aliases = Vec::new();
    let mut alias_images: BTreeMap<&str, &RgbaImage> = BTreeMap::new();
    for (fname, img_opt) in alias_sources {
        if let Some(img) = img_opt {
            pending_files.push(VirtualFile {
                rel_path: format!("sprites/pickups/{fname}"),
                bytes: encode_rgba_png(img),
            });
            canonical_aliases.push(fname);
            alias_images.insert(fname, img);
        }
    }

    let manifest = json!({
        "source_rom": "DBZBUUSFURY (BG3E)",
        "palette": "assets/hud/palette.bgr555",
        "format": "8bpp linear (supplies/items) & 8bpp 8x8 tiled (orbs) -> RGBA PNG (index 0 transparent)",
        "supply_table": format!("0x{SUPPLY_TABLE_ADDRESS:08x}"),
        "item_table": format!("0x{ITEM_TABLE_ADDRESS:08x}"),
        "counts": {
            "supplies": supply_entries.len(),
            "items": item_entries.len(),
            "orbs": orb_entries.len(),
            "canonical_aliases": canonical_aliases.len(),
        },
        "canonical_aliases": canonical_aliases,
        "orbs": orb_entries,
        "supplies": supply_entries,
        "items": item_entries,
    });
    if let Ok(mut bytes) = serde_json::to_vec_pretty(&manifest) {
        bytes.push(b'\n');
        pending_files.push(VirtualFile {
            rel_path: "sprites/pickups/manifest.json".to_string(),
            bytes,
        });
    }

    for (oid, key) in [
        (0u16, "zenie_orb.png"),
        (1u16, "hp_orb.png"),
        (2u16, "ki_orb.png"),
        (3u16, "zenie_coin.png"),
    ] {
        if let Some(img) = alias_images.get(key) {
            pack_entries.push((3, oid, (*img).clone()));
        }
    }
    if let Some(img) = orb_images.get("target_cursor") {
        pack_entries.push((3, 4, img.clone()));
    }
    for (sid, img) in supply_images {
        pack_entries.push((1, sid as u16, img));
    }
    for (iid, img) in item_images {
        pack_entries.push((2, iid as u16, img));
    }

    out.extend(pending_files);
}

fn carve_door_digits(
    rom_bytes: &[u8],
    out: &mut Vec<VirtualFile>,
    pack_entries: &mut Vec<(u16, u16, RgbaImage)>,
) {
    let Some((small_entries, small_imgs)) =
        extract_font_digit_set(rom_bytes, SMALL_FONT_TABLE, "assets/fonts/small_atlas.png", "digit_small")
    else {
        return;
    };
    let Some((bold_entries, bold_imgs)) =
        extract_font_digit_set(rom_bytes, TITLE_FONT_TABLE, "assets/fonts/title_atlas.png", "digit_bold")
    else {
        return;
    };

    for (d, img) in &small_imgs {
        out.push(VirtualFile {
            rel_path: format!("sprites/doors/digit_small_{d}.png"),
            bytes: encode_rgba_png(img),
        });
    }
    for (d, img) in &bold_imgs {
        out.push(VirtualFile {
            rel_path: format!("sprites/doors/digit_bold_{d}.png"),
            bytes: encode_rgba_png(img),
        });
    }
    for (d, img) in &small_imgs {
        out.push(VirtualFile {
            rel_path: format!("sprites/doors/digit_{d}.png"),
            bytes: encode_rgba_png(img),
        });
        pack_entries.push((5, *d as u16, img.clone()));
    }

    let manifest = json!({
        "source": "Carved from GBA ROM font atlases (assets/fonts/small_atlas.png & title_atlas.png)",
        "style": "Gold/amber GBA level-door plaque tint with 1px dark outline",
        "small_digits": small_entries,
        "bold_digits": bold_entries,
    });
    if let Ok(mut bytes) = serde_json::to_vec_pretty(&manifest) {
        bytes.push(b'\n');
        out.push(VirtualFile {
            rel_path: "sprites/doors/manifest.json".to_string(),
            bytes,
        });
    }
}

fn extract_font_digit_set(
    rom_bytes: &[u8],
    font_table_addr: u32,
    source_atlas: &str,
    prefix: &str,
) -> Option<(Vec<Value>, Vec<(usize, RgbaImage)>)> {
    const GOLD_FILL: [u8; 4] = [255, 226, 96, 255];
    const GOLD_HI: [u8; 4] = [255, 250, 196, 255];
    const OUTLINE: [u8; 4] = [36, 20, 8, 255];

    let tbl_off = rom_offset(rom_bytes, font_table_addr)?;
    if tbl_off + 256 * 2 > rom_bytes.len() {
        return None;
    }
    if !rom_bytes[tbl_off..tbl_off + 256 * 2].iter().any(|&b| b != 0) {
        return None;
    }

    let mut entries = Vec::with_capacity(10);
    let mut imgs = Vec::with_capacity(10);

    for d in 0..10usize {
        let code = usize::from(b'0') + d;
        let entry_words = usize::from(read_le_u16(rom_bytes, tbl_off + code * 2)?);
        let glyph_off = tbl_off + entry_words * 2;
        let glyph_width = usize::from(read_le_u16(rom_bytes, glyph_off)?).min(32);
        let mut columns = Vec::with_capacity(glyph_width);
        for col in 0..glyph_width {
            columns.push(read_le_u16(rom_bytes, glyph_off + 2 + col * 2)?);
        }

        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        for (x, &bits) in columns.iter().enumerate() {
            for y in 0..16usize {
                if (bits >> y) & 1 != 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x + 1);
                    max_y = max_y.max(y + 1);
                }
            }
        }
        if min_x >= max_x || min_y >= max_y {
            continue;
        }

        let w = max_x - min_x;
        let h = max_y - min_y;
        let out_w = w + 2;
        let out_h = h + 2;
        let mut rgba = vec![0u8; out_w * out_h * 4];

        for y in 0..h {
            for x in 0..w {
                let bits = columns[min_x + x];
                if (bits >> (min_y + y)) & 1 != 0 {
                    for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                        let px = (x as isize + 1 + dx) as usize;
                        let py = (y as isize + 1 + dy) as usize;
                        let di = (py * out_w + px) * 4;
                        rgba[di..di + 4].copy_from_slice(&OUTLINE);
                    }
                }
            }
        }

        for y in 0..h {
            let color = if y < 2 { GOLD_HI } else { GOLD_FILL };
            for x in 0..w {
                let bits = columns[min_x + x];
                if (bits >> (min_y + y)) & 1 != 0 {
                    let di = ((y + 1) * out_w + (x + 1)) * 4;
                    rgba[di..di + 4].copy_from_slice(&color);
                }
            }
        }

        let fname = format!("{prefix}_{d}.png");
        entries.push(json!({
            "digit": d,
            "char": d.to_string(),
            "source_atlas": source_atlas,
            "width": out_w,
            "height": out_h,
            "glyph_width": glyph_width,
            "file": fname,
        }));
        imgs.push((
            d,
            RgbaImage {
                width: out_w,
                height: out_h,
                rgba,
            },
        ));
    }

    if imgs.is_empty() {
        return None;
    }
    Some((entries, imgs))
}

fn collect_portrait_badges(
    rom_bytes: &[u8],
    palette: &[[u8; 4]; 256],
    pack_entries: &mut Vec<(u16, u16, RgbaImage)>,
) {
    let Some(char_table) = rom_slice(
        rom_bytes,
        PORTRAIT_CHAR_TABLE_ADDR,
        PORTRAIT_CHAR_COUNT * CHARACTER_ENTRY_SIZE,
    ) else {
        return;
    };
    if !char_table.iter().any(|&b| b != 0) {
        return;
    }

    let slot_count = usize::from(PORTRAIT_LAST) + 1;
    let Some(ptr_table) = rom_slice(rom_bytes, PORTRAIT_PTR_TABLE_ADDR, slot_count * 4) else {
        return;
    };
    if !ptr_table.iter().any(|&b| b != 0) {
        return;
    }

    let expr0_offset = EXPRESSION_OFFSET + 1;
    let mut seen_pids = BTreeSet::new();
    for cid in 0..PORTRAIT_CHAR_COUNT {
        let entry = &char_table[cid * CHARACTER_ENTRY_SIZE..(cid + 1) * CHARACTER_ENTRY_SIZE];
        let pid = entry[expr0_offset];
        if pid < PORTRAIT_FIRST || pid > PORTRAIT_LAST || !seen_pids.insert(pid) {
            continue;
        }
        let Some(ptr) = read_le_u32(ptr_table, usize::from(pid) * 4) else {
            continue;
        };
        let Some(off) = rom_offset(rom_bytes, ptr) else {
            continue;
        };
        let Ok(pixels) = decode_resource(&rom_bytes[off..]) else {
            continue;
        };
        let Some(src_rgba) =
            decode_8bpp_linear_rgba(&pixels, PORTRAIT_SRC_SIDE, PORTRAIT_SRC_SIDE, palette)
        else {
            continue;
        };
        let badge = box_downsample_rgba(&src_rgba, PORTRAIT_BADGE_SIDE, PORTRAIT_BADGE_SIDE);
        pack_entries.push((6, u16::from(pid), badge));
    }
}

/// Separable box-filter downsampler matching `PIL.Image.resize((dst_w, dst_h), Image.BOX)`.
fn box_downsample_rgba(src: &RgbaImage, dst_w: usize, dst_h: usize) -> RgbaImage {
    let h_pass = box_resample_axis(
        &src.rgba,
        src.width,
        src.height,
        dst_w,
        true,
    );
    let final_rgba = box_resample_axis(&h_pass, dst_w, src.height, dst_h, false);
    RgbaImage {
        width: dst_w,
        height: dst_h,
        rgba: final_rgba,
    }
}

fn box_resample_axis(
    src: &[u8],
    width: usize,
    height: usize,
    dst_len: usize,
    horizontal: bool,
) -> Vec<u8> {
    let src_len = if horizontal { width } else { height };
    let scale = src_len as f64 / dst_len as f64;
    let support = 0.5 * scale;
    let bounds: Vec<(usize, usize)> = (0..dst_len)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale;
            let xmin = ((center - support + 0.5).floor() as isize).max(0) as usize;
            let xmax = ((center + support + 0.5).floor() as isize).min(src_len as isize) as usize;
            (xmin, xmax.max(xmin + 1).min(src_len))
        })
        .collect();

    let (out_w, out_h) = if horizontal {
        (dst_len, height)
    } else {
        (width, dst_len)
    };
    let mut out = vec![0u8; out_w * out_h * 4];

    if horizontal {
        for y in 0..height {
            for (dx, &(x0, x1)) in bounds.iter().enumerate() {
                let avg = average_premultiplied(
                    (x0..x1).map(|x| {
                        let si = (y * width + x) * 4;
                        [src[si], src[si + 1], src[si + 2], src[si + 3]]
                    }),
                    x1 - x0,
                );
                let di = (y * out_w + dx) * 4;
                out[di..di + 4].copy_from_slice(&avg);
            }
        }
    } else {
        for (dy, &(y0, y1)) in bounds.iter().enumerate() {
            for x in 0..width {
                let avg = average_premultiplied(
                    (y0..y1).map(|y| {
                        let si = (y * width + x) * 4;
                        [src[si], src[si + 1], src[si + 2], src[si + 3]]
                    }),
                    y1 - y0,
                );
                let di = (dy * out_w + x) * 4;
                out[di..di + 4].copy_from_slice(&avg);
            }
        }
    }

    out
}

fn average_premultiplied<I: Iterator<Item = [u8; 4]>>(pixels: I, count: usize) -> [u8; 4] {
    let mut sr = 0u32;
    let mut sg = 0u32;
    let mut sb = 0u32;
    let mut sa = 0u32;
    for [r, g, b, a] in pixels {
        let a32 = u32::from(a);
        sr += u32::from(r) * a32;
        sg += u32::from(g) * a32;
        sb += u32::from(b) * a32;
        sa += a32;
    }
    if sa == 0 {
        return [0, 0, 0, 0];
    }
    let out_a = ((sa + (count as u32) / 2) / count as u32).min(255) as u8;
    let r = ((sr + sa / 2) / sa).min(255) as u8;
    let g = ((sg + sa / 2) / sa).min(255) as u8;
    let b = ((sb + sa / 2) / sa).min(255) as u8;
    [r, g, b, out_a]
}

fn build_carved_pack_bytes(entries: &[(u16, u16, RgbaImage)]) -> Vec<u8> {
    let payload_bytes: usize = entries.iter().map(|(_, _, img)| 8 + img.rgba.len()).sum();
    let mut buf = Vec::with_capacity(4 + payload_bytes);
    buf.extend_from_slice(&u32::try_from(entries.len()).unwrap_or(u32::MAX).to_le_bytes());
    for (tag, id, img) in entries {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&id.to_le_bytes());
        buf.extend_from_slice(&u16::try_from(img.width).unwrap_or(0).to_le_bytes());
        buf.extend_from_slice(&u16::try_from(img.height).unwrap_or(0).to_le_bytes());
        buf.extend_from_slice(&img.rgba);
    }
    buf
}

fn obj_rgba_palette(pal_bytes: &[u8]) -> [[u8; 4]; 256] {
    let mut pal = [[0u8; 4]; 256];
    for (i, chunk) in pal_bytes.chunks_exact(2).take(256).enumerate() {
        let v = u16::from_le_bytes([chunk[0], chunk[1]]);
        let r = ((u32::from(v & 31) * 255) / 31) as u8;
        let g = ((u32::from((v >> 5) & 31) * 255) / 31) as u8;
        let b = ((u32::from((v >> 10) & 31) * 255) / 31) as u8;
        let a = if i == 0 { 0 } else { 255 };
        pal[i] = [r, g, b, a];
    }
    pal
}

fn decode_8bpp_linear_rgba(
    raw: &[u8],
    width: usize,
    height: usize,
    palette: &[[u8; 4]; 256],
) -> Option<RgbaImage> {
    let count = width.checked_mul(height)?;
    if raw.len() < count {
        return None;
    }
    let mut rgba = Vec::with_capacity(count * 4);
    for &idx in &raw[..count] {
        rgba.extend_from_slice(&palette[usize::from(idx)]);
    }
    Some(RgbaImage {
        width,
        height,
        rgba,
    })
}

fn decode_8bpp_tiles_rgba(
    raw: &[u8],
    width: usize,
    height: usize,
    palette: &[[u8; 4]; 256],
) -> Option<RgbaImage> {
    let count = width.checked_mul(height)?;
    if raw.len() < count {
        return None;
    }
    let linear = tiles_to_linear(&raw[..count], width, height)?;
    decode_8bpp_linear_rgba(&linear, width, height, palette)
}

fn encode_rgba_png(img: &RgbaImage) -> Vec<u8> {
    let width = u32::try_from(img.width).unwrap_or(0);
    let height = u32::try_from(img.height).unwrap_or(0);
    let row_bytes = img.width * 4;

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA

    let mut raw = Vec::with_capacity((row_bytes + 1) * img.height);
    for row in img.rgba.chunks_exact(row_bytes) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }

    let mut png = Vec::new();
    png.extend_from_slice(&PNG_SIGNATURE);
    write_png_chunk(&mut png, *b"IHDR", &header);
    write_png_chunk(&mut png, *b"IDAT", &zlib_stored(&raw));
    write_png_chunk(&mut png, *b"IEND", &[]);
    png
}

fn write_png_chunk(png: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
    png.extend_from_slice(&length.to_be_bytes());
    let start = png.len();
    png.extend_from_slice(&kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = if data.is_empty() {
        vec![&[]]
    } else {
        data.chunks(MAX_STORED_BLOCK).collect()
    };
    let last = blocks.len() - 1;
    for (index, block) in blocks.iter().enumerate() {
        out.push(u8::from(index == last));
        let length = u16::try_from(block.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % MODULUS;
        b = (b + a) % MODULUS;
    }
    (b << 16) | a
}

fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_underscore = false;
    for ch in name.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "unnamed".to_string()
    } else {
        out
    }
}

fn string_table_offset(rom_bytes: &[u8]) -> Option<usize> {
    let off = rom_offset(rom_bytes, STRING_TABLE_PTRS)?;
    if off + STRING_COUNT * 4 > rom_bytes.len() {
        return None;
    }
    let first_ptr = read_le_u32(rom_bytes, off)?;
    (first_ptr >= ROM_BASE).then_some(off)
}

fn read_string_by_id(rom_bytes: &[u8], tbl_off: usize, id: u16) -> Option<String> {
    if usize::from(id) >= STRING_COUNT {
        return None;
    }
    let ptr = read_le_u32(rom_bytes, tbl_off + usize::from(id) * 4)?;
    let mut off = rom_offset(rom_bytes, ptr)?;
    let mut units = Vec::new();
    while off + 2 <= rom_bytes.len() && units.len() < 4096 {
        let u = u16::from_le_bytes([rom_bytes[off], rom_bytes[off + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        off += 2;
    }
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
    Some(text)
}

fn read_le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let chunk = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([chunk[0], chunk[1]]))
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
    use super::carve_pickups_and_doors;
    use crate::carver::VirtualFile;
    use serde_json::Value;
    use std::collections::BTreeMap;
    use std::path::Path;

    #[test]
    fn synthetic_zeroed_rom_is_skipped_gracefully() {
        let short = vec![0_u8; 0x200];
        let mut out = Vec::new();
        carve_pickups_and_doors(&short, &mut out);
        assert!(out.is_empty());

        let full_zero = vec![0_u8; 8 * 1024 * 1024];
        carve_pickups_and_doors(&full_zero, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn carves_and_matches_reference_assets_and_carved_pack_when_rom_is_available() {
        let rom_path = Path::new("/Users/fource/bytecats/_zig-rust/gb/dbz.gba");
        let assets_dir = Path::new("/Users/fource/Games/logmmo/assets");
        if !rom_path.is_file() || !assets_dir.is_dir() {
            return;
        }

        let rom = std::fs::read(rom_path).expect("ROM reads");
        let mut out: Vec<VirtualFile> = Vec::new();
        carve_pickups_and_doors(&rom, &mut out);

        let by_path: BTreeMap<&str, &[u8]> = out
            .iter()
            .map(|f| (f.rel_path.as_str(), f.bytes.as_slice()))
            .collect();
        assert_eq!(by_path.len(), out.len(), "no duplicate paths");

        // 1. Verify exact JSON manifests match reference assets
        for manifest_rel in [
            "techniques/icons/manifest.json",
            "sprites/pickups/manifest.json",
            "sprites/doors/manifest.json",
        ] {
            let carved: Value =
                serde_json::from_slice(by_path.get(manifest_rel).expect("manifest carved"))
                    .expect("carved JSON parses");
            let reference: Value =
                serde_json::from_slice(&std::fs::read(assets_dir.join(manifest_rel)).expect("ref reads"))
                    .expect("ref JSON parses");
            assert_eq!(carved, reference, "manifest mismatch for {manifest_rel}");
        }

        // 2. Verify all carved PNG files exist, have valid PNG signatures, and match reference file list
        let tech_pngs = out
            .iter()
            .filter(|f| f.rel_path.starts_with("techniques/icons/") && f.rel_path.ends_with(".png"))
            .count();
        let pickup_pngs = out
            .iter()
            .filter(|f| f.rel_path.starts_with("sprites/pickups/") && f.rel_path.ends_with(".png"))
            .count();
        let door_pngs = out
            .iter()
            .filter(|f| f.rel_path.starts_with("sprites/doors/") && f.rel_path.ends_with(".png"))
            .count();
        assert_eq!(tech_pngs, 50); // 24*2 + 2 hud_stat
        assert_eq!(pickup_pngs, 280); // 83 supplies + 162 items + 18 orbs + 17 aliases
        assert_eq!(door_pngs, 30); // 10 small + 10 bold + 10 aliases
        assert_eq!(out.len(), 364); // 50+1 + 280+2 + 30+1

        for f in &out {
            if f.rel_path.ends_with(".png") {
                assert!(
                    f.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                    "{} invalid PNG header",
                    f.rel_path
                );
                assert!(
                    assets_dir.join(&f.rel_path).is_file(),
                    "missing reference file for {}",
                    f.rel_path
                );
            }
        }

        // 3. Verify carved_pack.bin binary format & exact entry/tag layout matching CarvedRomArt::load
        let pack = by_path
            .get("sprites/pickups/carved_pack.bin")
            .expect("carved_pack.bin present");
        let ref_pack =
            std::fs::read(assets_dir.join("sprites/pickups/carved_pack.bin")).expect("ref pack reads");
        assert_eq!(pack.len(), ref_pack.len());

        let count = u32::from_le_bytes([pack[0], pack[1], pack[2], pack[3]]) as usize;
        assert_eq!(count, 320);

        let mut entries: BTreeMap<(u16, u16), (usize, usize, &[u8])> = BTreeMap::new();
        let mut off = 4usize;
        for _ in 0..count {
            let tag = u16::from_le_bytes([pack[off], pack[off + 1]]);
            let id = u16::from_le_bytes([pack[off + 2], pack[off + 3]]);
            let w = u16::from_le_bytes([pack[off + 4], pack[off + 5]]) as usize;
            let h = u16::from_le_bytes([pack[off + 6], pack[off + 7]]) as usize;
            off += 8;
            let len = w * h * 4;
            entries.insert((tag, id), (w, h, &pack[off..off + len]));
            off += len;
        }
        assert_eq!(off, pack.len());

        // Check all required runtime lookups used by CarvedRomArt::load / FieldScene
        for tid in 0..24u16 {
            assert_eq!(entries[&(0, tid)].0, 32);
            assert_eq!(entries[&(0, tid)].1, 16);
        }
        for sid in 0..83u16 {
            assert!(entries.contains_key(&(1, sid)));
        }
        for iid in 0..162u16 {
            assert_eq!((entries[&(2, iid)].0, entries[&(2, iid)].1), (16, 16));
        }
        assert_eq!((entries[&(3, 0)].0, entries[&(3, 0)].1), (16, 16)); // zenie_orb
        assert_eq!((entries[&(3, 1)].0, entries[&(3, 1)].1), (8, 8)); // hp_orb
        assert_eq!((entries[&(3, 2)].0, entries[&(3, 2)].1), (16, 16)); // ki_orb
        assert_eq!((entries[&(3, 3)].0, entries[&(3, 3)].1), (8, 8)); // zenie_coin
        assert_eq!((entries[&(3, 4)].0, entries[&(3, 4)].1), (16, 16)); // target_cursor
        assert_eq!((entries[&(4, 0)].0, entries[&(4, 0)].1), (32, 16)); // hud_stat_0
        assert_eq!((entries[&(4, 1)].0, entries[&(4, 1)].1), (32, 16)); // hud_stat_1
        for d in 0..10u16 {
            assert!(entries.contains_key(&(5, d)));
        }
        assert_eq!((entries[&(6, 57)].0, entries[&(6, 57)].1), (24, 24)); // Goku badge
    }
}
