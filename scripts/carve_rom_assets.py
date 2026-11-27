#!/usr/bin/env python3
"""ROM Asset Carver for Buu's Fury HD Remaster.

Reads the verified 8 MB US GBA ROM (DBZBUUSFURY / BG3E) and carves:
  1. All 24 original GBA technique HUD icons (icon_a lit + icon_b dimmed, 32x16 8bpp)
     from ROM addresses in assets/techniques/techniques.json into assets/techniques/icons/
     along with manifest.json (plus the 2 HUD STAT level-up icons at 0x087144D8 / 0x087146D8).
  2. Original GBA pickup/drop sprites into assets/sprites/pickups/:
     - All 83 Supply icons (Food, Drinks, Capsules, Senzu Bean, Dragon Balls, Keys, Exhibits)
       from ROM supply table 0x083BD2F8 (decoded via the GBA LZ/gamma resource decompressor).
     - All 162 Equipment Item icons (Body/Clothes, Hands, Feet, Accessories)
       from ROM item table 0x086F82EC.
     - Canonical field orb/drop/effect sprites from ROM OBJ descriptors:
       Ki orbs (0x08720864..0x08720BE4), Energy/Gold orbs (0x08720CE4..0x08721064),
       Gold star (0x08055058), and pulsing HP Heart (script_effects v3 at 0x086B81E8).
     - Named aliases for common ground drops (hp_orb, ki_orb, zenie_orb, capsule,
       food_chicken, drink_soda, clothes_gi, clothes_armor, senzu_bean) + manifest.json.
  3. Door digit sprites (0..9) carved from the ROM font glyphs (assets/fonts/small_atlas.png
     and assets/fonts/title_atlas.png) into assets/sprites/doors/ + manifest.json.
  4. A visual QA contact sheet PNG for visual inspection.

Usage:
  uv run python scripts/carve_rom_assets.py
  uv run python scripts/carve_rom_assets.py --rom /path/to/dbz.gba --contact-sheet /path/to/out.png
"""

from __future__ import annotations

import argparse
import json
import os
import re
import struct
from pathlib import Path
from typing import Any

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_ROM = os.environ.get("LOGMMO_ROM_PATH", "dbz.gba")
GBA_ROM_BASE = 0x0800_0000

SUPPLY_TABLE_ADDR = 0x083B_D2F8
SUPPLY_RECORD_SIZE = 52
ITEM_TABLE_ADDR = 0x086F_82EC


def slugify(name: str) -> str:
    s = name.lower().strip()
    s = re.sub(r"[^a-z0-9]+", "_", s)
    return s.strip("_") or "unnamed"


def load_bgr555_palette(path: Path) -> list[tuple[int, int, int, int]]:
    data = path.read_bytes()
    if len(data) != 512:
        raise ValueError(f"Expected 512-byte BGR555 palette at {path}, got {len(data)}")
    colors: list[tuple[int, int, int, int]] = []
    for i in range(256):
        v = struct.unpack_from("<H", data, i * 2)[0]
        r = ((v >> 0) & 31) * 255 // 31
        g = ((v >> 5) & 31) * 255 // 31
        b = ((v >> 10) & 31) * 255 // 31
        colors.append((r, g, b, 0 if i == 0 else 255))
    return colors


class BitReader:
    def __init__(self, data: bytes, pos: int = 0) -> None:
        self.data = data
        self.pos = pos
        self.word = 0
        self.rem = 0

    def read_bit(self) -> int:
        if self.rem == 0:
            self.word = struct.unpack_from("<I", self.data, self.pos)[0]
            self.pos += 4
            self.rem = 32
        bit = (self.word >> 31) & 1
        self.word = (self.word << 1) & 0xFFFF_FFFF
        self.rem -= 1
        return bit

    def read_bits(self, count: int) -> int:
        val = 0
        for _ in range(count):
            val = (val << 1) | self.read_bit()
        return val


def read_gamma(br: BitReader) -> int:
    val = 1
    while True:
        val = (val << 1) | br.read_bit()
        if not br.read_bit():
            return val


def decode_resource(rom: bytes, rom_addr: int) -> bytes:
    """Exact Python port of crates/formats/src/resource.rs::decode_resource."""
    offset = rom_addr - GBA_ROM_BASE
    kind, output_size = struct.unpack_from("<II", rom, offset)
    if kind == 0:
        return rom[offset + 8 : offset + 8 + output_size]
    if kind not in (1, 2):
        raise ValueError(f"Unsupported resource kind {kind} at 0x{rom_addr:08x}")

    br = BitReader(rom, offset + 8)
    out = bytearray()
    dist_bits = 8
    prev_dist = 1
    lit_bits = kind
    lit_base = 0

    while len(out) < output_size:
        if br.read_bit():
            val = br.read_bits(lit_bits)
            out.append((val + lit_base) & 0xFF)
            continue

        if br.read_bit():
            code = read_gamma(br)
            if code == 2:
                run_len = read_gamma(br)
                for _ in range(min(run_len, output_size - len(out))):
                    out.append(out[-prev_dist])
                continue
            code -= 3
            off = br.read_bits(dist_bits)
            prev_dist = off + (code << dist_bits)
            run_len = read_gamma(br)
            if prev_dist >= 0x1_0000:
                run_len += 3
            elif prev_dist >= 0x37FF:
                run_len += 2
            elif prev_dist >= 0x27F:
                run_len += 1
            elif prev_dist <= 127:
                run_len += 4
            for _ in range(min(run_len, output_size - len(out))):
                out.append(out[-prev_dist])
            continue

        if br.read_bit():
            code = br.read_bits(4)
            if code == 1:
                out.append(0)
            elif code > 1:
                out.append(out[-(code - 1)])
            else:
                if br.read_bit():
                    while True:
                        blk = min(256, output_size - len(out))
                        for _ in range(blk):
                            out.append(br.read_bits(8))
                        if len(out) == output_size or not br.read_bit():
                            break
                else:
                    lit_base = 0
                    if br.read_bit():
                        lit_bits = 8
                    else:
                        lit_bits = 7
                        lit_base = br.read_bits(8)
            continue

        dist = br.read_bits(7)
        if dist != 0:
            length = br.read_bits(2) + 2
            prev_dist = dist
            for _ in range(min(length, output_size - len(out))):
                out.append(out[-dist])
            continue

        sel = br.read_bits(2)
        if sel == 0:
            break
        dist_bits = br.read_bits(sel + 3)

    if len(out) != output_size:
        raise ValueError(
            f"Resource 0x{rom_addr:08x} decoded {len(out)} bytes, expected {output_size}"
        )
    return bytes(out)


def decode_8bpp_linear(
    raw: bytes, width: int, height: int, palette: list[tuple[int, int, int, int]]
) -> Image.Image:
    """Decode row-major linear 8bpp pixels (used by compressed supply & item icons)."""
    if len(raw) < width * height:
        raise ValueError(f"Expected {width * height} linear bytes, got {len(raw)}")
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    px = img.load()
    for y in range(height):
        row_off = y * width
        for x in range(width):
            px[x, y] = palette[raw[row_off + x]]
    return img


def decode_8bpp_tiles(
    raw: bytes, width: int, height: int, palette: list[tuple[int, int, int, int]]
) -> Image.Image:
    """Decode row-major GBA 8bpp 8x8 tiles into an RGBA PIL Image."""
    if len(raw) < width * height:
        raise ValueError(f"Expected {width * height} tile bytes, got {len(raw)}")
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    px = img.load()
    tx_count = width // 8
    ty_count = height // 8
    for ty in range(ty_count):
        for tx in range(tx_count):
            base = (ty * tx_count + tx) * 64
            for y in range(8):
                row_off = base + y * 8
                for x in range(8):
                    px[tx * 8 + x, ty * 8 + y] = palette[raw[row_off + x]]
    return img


def carve_techniques(
    rom: bytes, palette: list[tuple[int, int, int, int]]
) -> tuple[dict[str, Any], list[tuple[str, Image.Image, Image.Image]]]:
    tech_json_path = ROOT / "assets" / "techniques" / "techniques.json"
    out_dir = ROOT / "assets" / "techniques" / "icons"
    out_dir.mkdir(parents=True, exist_ok=True)

    data = json.loads(tech_json_path.read_text(encoding="utf-8"))
    entries: list[dict[str, Any]] = []
    preview_pairs: list[tuple[str, Image.Image, Image.Image]] = []

    for tech in data["techniques"]:
        idx = int(tech["index"])
        name = tech.get("name", "") or f"none_{idx}"
        slug = slugify(name)
        addr_a = int(tech["icon_a"])
        addr_b = int(tech["icon_b"])

        raw_a = rom[addr_a - GBA_ROM_BASE : addr_a - GBA_ROM_BASE + 512]
        raw_b = rom[addr_b - GBA_ROM_BASE : addr_b - GBA_ROM_BASE + 512]
        img_a = decode_8bpp_tiles(raw_a, 32, 16, palette)
        img_b = decode_8bpp_tiles(raw_b, 32, 16, palette)

        file_a = f"tech_{idx:02d}_{slug}_a.png"
        file_b = f"tech_{idx:02d}_{slug}_b.png"
        img_a.save(out_dir / file_a)
        img_b.save(out_dir / file_b)

        entries.append(
            {
                "index": idx,
                "name": tech.get("name", ""),
                "slug": slug,
                "width": 32,
                "height": 16,
                "bpp": 8,
                "icon_a_address": f"0x{addr_a:08x}",
                "icon_b_address": f"0x{addr_b:08x}",
                "icon_a_file": file_a,
                "icon_b_file": file_b,
            }
        )
        preview_pairs.append((f"{idx:02d} {name[:14]}", img_a, img_b))

    # Also carve the two HUD STAT level-up indicator icons adjacent to the technique icon bank
    stat_icons = []
    for i, addr in enumerate((0x0871_44D8, 0x0871_46D8)):
        raw = rom[addr - GBA_ROM_BASE : addr - GBA_ROM_BASE + 512]
        img = decode_8bpp_tiles(raw, 32, 16, palette)
        fname = f"hud_stat_{i}.png"
        img.save(out_dir / fname)
        stat_icons.append(
            {
                "name": f"hud_stat_{i}",
                "address": f"0x{addr:08x}",
                "width": 32,
                "height": 16,
                "file": fname,
            }
        )

    manifest = {
        "source_rom": "DBZBUUSFURY (BG3E)",
        "palette": "assets/hud/palette.bgr555",
        "format": "32x16 8bpp GBA tiled -> RGBA PNG (index 0 transparent)",
        "count": len(entries),
        "techniques": entries,
        "hud_stat_icons": stat_icons,
    }
    (out_dir / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    return manifest, preview_pairs


def carve_pickups(
    rom: bytes, palette: list[tuple[int, int, int, int]]
) -> tuple[dict[str, Any], dict[str, Image.Image]]:
    out_dir = ROOT / "assets" / "sprites" / "pickups"
    supplies_dir = out_dir / "supplies"
    items_dir = out_dir / "items"
    orbs_dir = out_dir / "orbs"
    for d in (out_dir, supplies_dir, items_dir, orbs_dir):
        d.mkdir(parents=True, exist_ok=True)

    # 1. All 83 supplies from 0x083BD2F8
    supplies_meta = json.loads(
        (ROOT / "assets" / "content" / "supplies.json").read_text(encoding="utf-8")
    )["supplies"]
    supply_entries: list[dict[str, Any]] = []
    supply_images: dict[int, Image.Image] = {}
    base = SUPPLY_TABLE_ADDR - GBA_ROM_BASE
    for s in supplies_meta:
        sid = int(s["id"])
        name = s["name"]
        slug = slugify(name)
        w1, h1, _a0, _a1, ptr1 = struct.unpack_from(
            "<IIHHI", rom, base + sid * SUPPLY_RECORD_SIZE + 12
        )
        raw = decode_resource(rom, ptr1)
        img = decode_8bpp_linear(raw, w1, h1, palette)
        rel = f"supplies/supply_{sid:02d}_{slug}.png"
        img.save(out_dir / rel)
        supply_images[sid] = img
        supply_entries.append(
            {
                "id": sid,
                "name": name,
                "tab": s.get("tab", "supplies"),
                "width": w1,
                "height": h1,
                "blob_address": f"0x{ptr1:08x}",
                "file": rel,
            }
        )

    # 2. All 162 equipment items (Body/Clothes, Hands, Feet, Accessories) from 0x086F82EC
    items_meta = json.loads(
        (ROOT / "assets" / "content" / "items.json").read_text(encoding="utf-8")
    )["items"]
    slot_names = {0: "body", 1: "hands", 2: "feet", 3: "accessory"}
    item_entries: list[dict[str, Any]] = []
    item_images: dict[int, Image.Image] = {}
    for it in items_meta:
        iid = int(it["id"])
        slot = int(it["slot"])
        name = it["name"]
        slug = slugify(name)
        ptr = int(it["blob_pointer"], 16)
        raw = decode_resource(rom, ptr)
        img = decode_8bpp_linear(raw, 16, 16, palette)
        rel = f"items/item_{iid:03d}_{slot_names.get(slot, 'gear')}_{slug}.png"
        img.save(out_dir / rel)
        item_images[iid] = img
        item_entries.append(
            {
                "id": iid,
                "slot": slot,
                "slot_label": slot_names.get(slot, "gear"),
                "name": name,
                "width": 16,
                "height": 16,
                "blob_address": f"0x{ptr:08x}",
                "file": rel,
            }
        )

    # 3. Canonical field orb/effect sprites directly from ROM OBJ descriptors
    orb_specs = [
        ("ki_orb_blue_small", 0x0872_0864, 8, 8),
        ("ki_orb_blue_med", 0x0872_08A4, 16, 16),
        ("ki_orb_blue_large", 0x0872_09A4, 16, 16),
        ("ki_orb_cyan_small", 0x0872_0AA4, 8, 8),
        ("ki_orb_cyan_med", 0x0872_0AE4, 16, 16),
        ("ki_orb_cyan_large", 0x0872_0BE4, 16, 16),
        ("energy_orb_yellow_small", 0x0872_0CE4, 8, 8),
        ("energy_orb_yellow_med", 0x0872_0D24, 16, 16),
        ("energy_orb_yellow_large", 0x0872_0E24, 16, 16),
        ("energy_orb_orange_small", 0x0872_0F24, 8, 8),
        ("energy_orb_orange_med", 0x0872_0F64, 16, 16),
        ("energy_orb_orange_large", 0x0872_1064, 16, 16),
        ("gold_star", 0x0805_5058, 8, 8),
        ("target_cursor", 0x0872_50C8, 16, 16),
    ]
    orb_entries: list[dict[str, Any]] = []
    orb_images: dict[str, Image.Image] = {}
    for name, addr, w, h in orb_specs:
        raw = rom[addr - GBA_ROM_BASE : addr - GBA_ROM_BASE + w * h]
        img = decode_8bpp_tiles(raw, w, h, palette)
        rel = f"orbs/{name}.png"
        img.save(out_dir / rel)
        orb_images[name] = img
        orb_entries.append(
            {
                "name": name,
                "address": f"0x{addr:08x}",
                "width": w,
                "height": h,
                "file": rel,
            }
        )

    # Also decode HP heart frames from script_effects v3 (0x086B81E8, 4 frames of 8x8)
    se_dir = ROOT / "assets" / "sprites" / "script_effects" / "frames"
    for fi in range(4):
        src_p = se_dir / f"v3_{fi:02d}.png"
        if src_p.exists():
            im_idx = Image.open(src_p)
            rgba = Image.new("RGBA", im_idx.size, (0, 0, 0, 0))
            pi, po = im_idx.load(), rgba.load()
            for yy in range(im_idx.height):
                for xx in range(im_idx.width):
                    po[xx, yy] = palette[pi[xx, yy]]
            name = f"hp_heart_{fi:02d}"
            rel = f"orbs/{name}.png"
            rgba.save(out_dir / rel)
            orb_images[name] = rgba
            orb_entries.append(
                {
                    "name": name,
                    "source": f"assets/sprites/script_effects/frames/v3_{fi:02d}.png",
                    "width": im_idx.width,
                    "height": im_idx.height,
                    "file": rel,
                }
            )

    # 4. Top-level canonical pickup aliases for direct runtime loading
    canonical_aliases: dict[str, Image.Image] = {
        "zenie_coin.png": orb_images["gold_star"],
        "zenie_orb.png": orb_images["energy_orb_yellow_med"],
        "hp_orb.png": orb_images["hp_heart_00"],
        "ki_orb.png": orb_images["ki_orb_cyan_med"],
        "capsule.png": supply_images[22],
        "senzu_bean.png": supply_images[21],
        "food_chicken.png": supply_images[2],
        "food_hamburger.png": supply_images[3],
        "food_miso_soup.png": supply_images[0],
        "drink_soda.png": supply_images[12],
        "drink_elixir.png": supply_images[17],
        "clothes_shirt.png": item_images[1],
        "clothes_gi.png": item_images[2],
        "clothes_armor.png": item_images[3],
        "clothes_gloves.png": item_images[45],
        "clothes_boots.png": item_images[78],
        "clothes_accessory.png": item_images[113],
    }
    for fname, img in canonical_aliases.items():
        img.save(out_dir / fname)

    manifest = {
        "source_rom": "DBZBUUSFURY (BG3E)",
        "palette": "assets/hud/palette.bgr555",
        "format": "8bpp linear (supplies/items) & 8bpp 8x8 tiled (orbs) -> RGBA PNG (index 0 transparent)",
        "supply_table": f"0x{SUPPLY_TABLE_ADDR:08x}",
        "item_table": f"0x{ITEM_TABLE_ADDR:08x}",
        "counts": {
            "supplies": len(supply_entries),
            "items": len(item_entries),
            "orbs": len(orb_entries),
            "canonical_aliases": len(canonical_aliases),
        },
        "canonical_aliases": sorted(canonical_aliases.keys()),
        "orbs": orb_entries,
        "supplies": supply_entries,
        "items": item_entries,
    }
    (out_dir / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    return manifest, canonical_aliases


def carve_door_digits() -> tuple[dict[str, Any], dict[str, Image.Image]]:
    """Carve crisp 0..9 door digit sprites from ROM font atlases into assets/sprites/doors/."""
    out_dir = ROOT / "assets" / "sprites" / "doors"
    out_dir.mkdir(parents=True, exist_ok=True)
    fonts_dir = ROOT / "assets" / "fonts"
    fonts_meta = json.loads((fonts_dir / "fonts.json").read_text(encoding="utf-8"))

    gold_fill = (255, 226, 96, 255)
    gold_hi = (255, 250, 196, 255)
    outline = (36, 20, 8, 255)

    def extract_glyph_set(
        atlas_name: str, font_key: str, prefix: str
    ) -> tuple[list[dict[str, Any]], dict[str, Image.Image]]:
        atlas = Image.open(fonts_dir / atlas_name).convert("RGBA")
        cell_w = atlas.width // 16
        cell_h = atlas.height // 16
        fmeta = fonts_meta.get(font_key, {})
        glyphs_map = fmeta.get("glyphs", {})
        entries = []
        imgs: dict[str, Image.Image] = {}

        for d in range(10):
            code = ord("0") + d
            row = code // 16
            col = code % 16
            cell = atlas.crop(
                (col * cell_w, row * cell_h, (col + 1) * cell_w, (row + 1) * cell_h)
            )
            # Find tight non-empty bounding box (using non-black visible pixels)
            mask = cell.convert("L").point(lambda v: 255 if v > 0 else 0)
            bbox = mask.getbbox()
            if bbox is None:
                continue
            cropped = cell.crop(bbox)
            w, h = cropped.size
            # Add 1px border for crisp dark outline
            out_img = Image.new("RGBA", (w + 2, h + 2), (0, 0, 0, 0))
            cp = cropped.load()
            op = out_img.load()
            # Draw 4-connected outline first
            for y in range(h):
                for x in range(w):
                    if cp[x, y][3] > 0 and max(cp[x, y][:3]) > 0:
                        for dx, dy in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                            op[x + 1 + dx, y + 1 + dy] = outline
            # Draw gold glyph body (top 2 rows highlighted)
            for y in range(h):
                for x in range(w):
                    if cp[x, y][3] > 0 and max(cp[x, y][:3]) > 0:
                        op[x + 1, y + 1] = gold_hi if y < 2 else gold_fill

            fname = f"{prefix}_{d}.png"
            out_img.save(out_dir / fname)
            imgs[fname] = out_img
            ginfo = glyphs_map.get(str(code), {})
            entries.append(
                {
                    "digit": d,
                    "char": str(d),
                    "source_atlas": f"assets/fonts/{atlas_name}",
                    "width": out_img.width,
                    "height": out_img.height,
                    "glyph_width": ginfo.get("width", w),
                    "file": fname,
                }
            )
        return entries, imgs

    small_entries, small_imgs = extract_glyph_set("small_atlas.png", "small", "digit_small")
    title_entries, title_imgs = extract_glyph_set("title_atlas.png", "title", "digit_bold")

    # Also save top-level digit_0.png .. digit_9.png aliases from small GBA font
    for d in range(10):
        key = f"digit_small_{d}.png"
        if key in small_imgs:
            small_imgs[key].save(out_dir / f"digit_{d}.png")

    manifest = {
        "source": "Carved from GBA ROM font atlases (assets/fonts/small_atlas.png & title_atlas.png)",
        "style": "Gold/amber GBA level-door plaque tint with 1px dark outline",
        "small_digits": small_entries,
        "bold_digits": title_entries,
    }
    (out_dir / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    combined = {}
    combined.update(small_imgs)
    combined.update(title_imgs)
    return manifest, combined


def render_contact_sheet(
    out_path: Path,
    tech_pairs: list[tuple[str, Image.Image, Image.Image]],
    pickup_aliases: dict[str, Image.Image],
    door_imgs: dict[str, Image.Image],
) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    W, H = 1120, 900
    canvas = Image.new("RGBA", (W, H), (22, 24, 34, 255))
    draw = ImageDraw.Draw(canvas)

    # Header
    draw.rectangle((0, 0, W, 34), fill=(36, 42, 64, 255))
    draw.text(
        (12, 10),
        "BUU'S FURY HD REMASTER - ROM CARVED ASSETS VISUAL QA CONTACT SHEET (32x16 8bpp Tech Icons, 16x16 Pickups, Door Digits)",
        fill=(255, 236, 140, 255),
    )

    # Section 1: All 24 Technique Icons (icon_a lit + icon_b dimmed) @ 2x scale (64x32 each)
    draw.text(
        (12, 42),
        "1. ALL 24 GBA TECHNIQUE HUD ICONS (0x087148D8..0x087194D8, 32x16 8bpp, top=icon_a lit, bottom=icon_b dim, @2x)",
        fill=(150, 220, 255, 255),
    )
    cols = 8
    cell_w, cell_h = 136, 92
    for idx, (label, ia, ib) in enumerate(tech_pairs):
        r, c = divmod(idx, cols)
        x0 = 12 + c * cell_w
        y0 = 60 + r * cell_h
        draw.rectangle((x0 - 2, y0 - 2, x0 + 128, y0 + 84), outline=(55, 62, 85, 255))
        draw.text((x0 + 2, y0), label, fill=(220, 224, 236, 255))
        canvas.alpha_composite(ia.resize((64, 32), Image.NEAREST), (x0 + 2, y0 + 14))
        canvas.alpha_composite(ib.resize((64, 32), Image.NEAREST), (x0 + 2, y0 + 50))
        draw.text((x0 + 70, y0 + 24), "A (lit)", fill=(160, 240, 180, 255))
        draw.text((x0 + 70, y0 + 60), "B (dim)", fill=(180, 180, 200, 255))

    # Section 2: Canonical Pickup / Drop Sprites @ 3x scale
    y_pick = 348
    draw.text(
        (12, y_pick),
        "2. CANONICAL GBA PICKUP / DROP SPRITES (Supplies 0x083BD2F8, Equipment 0x086F82EC, Orbs 0x08720864+, @3x)",
        fill=(150, 220, 255, 255),
    )
    p_cols = 9
    p_cw, p_ch = 120, 76
    for idx, (fname, img) in enumerate(pickup_aliases.items()):
        r, c = divmod(idx, p_cols)
        x0 = 12 + c * p_cw
        y0 = y_pick + 18 + r * p_ch
        draw.rectangle((x0 - 2, y0 - 2, x0 + 112, y0 + 68), outline=(55, 62, 85, 255))
        label = fname.replace(".png", "")[:16]
        draw.text((x0 + 2, y0), label, fill=(220, 224, 236, 255))
        sc = 4 if max(img.width, img.height) <= 8 else 3
        scaled = img.resize((img.width * sc, img.height * sc), Image.NEAREST)
        canvas.alpha_composite(scaled, (x0 + 6, y0 + 16))

    # Section 3: Sample Gallery of Supplies (Dragon Balls, Food, Drinks, Keys) + Equipment (Body, Hands, Feet, Acc) @ 2x
    y_gal = 528
    draw.text(
        (12, y_gal),
        "3. EXTRA SUPPLIES & EQUIPMENT SAMPLE (Dragon Balls 1-7, Foods, Drinks, Gear @2x)",
        fill=(150, 220, 255, 255),
    )
    pdir = ROOT / "assets" / "sprites" / "pickups"
    sample_paths = (
        sorted((pdir / "supplies").glob("supply_2[6-9]_*.png"))
        + sorted((pdir / "supplies").glob("supply_3[0-2]_*.png"))
        + sorted((pdir / "supplies").glob("supply_0[1456789]_*.png"))
        + sorted((pdir / "supplies").glob("supply_1[01345689]_*.png"))
        + sorted((pdir / "items").glob("item_00[45678]_*.png"))
        + sorted((pdir / "items").glob("item_04[6789]_*.png"))
        + sorted((pdir / "items").glob("item_079_*.png"))
        + sorted((pdir / "items").glob("item_08[012]_*.png"))
        + sorted((pdir / "items").glob("item_11[45678]_*.png"))
    )
    gx, gy = 12, y_gal + 20
    for sp in sample_paths[:44]:
        im = Image.open(sp)
        im2 = im.resize((im.width * 2, im.height * 2), Image.NEAREST)
        if gx + im2.width + 8 > W - 12:
            gx = 12
            gy += 40
        canvas.alpha_composite(im2, (gx, gy))
        gx += im2.width + 10

    # Section 4: Door Digit Sprites (Small + Bold @ 3x)
    y_door = 676
    draw.text(
        (12, y_door),
        "4. GBA DOOR DIGIT SPRITES (Small & Bold ROM Font Glyphs, Gold Plaque Tint + 1px Outline @3x)",
        fill=(150, 220, 255, 255),
    )
    dx = 16
    for d in range(10):
        k = f"digit_small_{d}.png"
        if k in door_imgs:
            im = door_imgs[k]
            im3 = im.resize((im.width * 3, im.height * 3), Image.NEAREST)
            canvas.alpha_composite(im3, (dx, y_door + 22))
            dx += im3.width + 14
    dx = 16
    for d in range(10):
        k = f"digit_bold_{d}.png"
        if k in door_imgs:
            im = door_imgs[k]
            im3 = im.resize((im.width * 3, im.height * 3), Image.NEAREST)
            canvas.alpha_composite(im3, (dx, y_door + 72))
            dx += im3.width + 14

    # Mock Level 65 Door Plaque preview at 3x
    draw.text((520, y_door + 22), "Level 65 Door Plaque Mockup (@3x):", fill=(220, 224, 236, 255))
    plaque = Image.new("RGBA", (22, 14), (44, 28, 12, 255))
    pd = ImageDraw.Draw(plaque)
    pd.rectangle((1, 1, 20, 12), fill=(224, 168, 48, 255))
    pd.rectangle((2, 2, 19, 11), fill=(34, 22, 16, 255))
    d6 = door_imgs["digit_small_6.png"]
    d5 = door_imgs["digit_small_5.png"]
    plaque.alpha_composite(d6, (3, 2))
    plaque.alpha_composite(d5, (3 + d6.width - 1, 2))
    canvas.alpha_composite(plaque.resize((66, 42), Image.NEAREST), (520, y_door + 44))

    # Footer
    draw.text(
        (12, H - 24),
        "Palette: assets/hud/palette.bgr555 (identical to assets/sprites/obj_palette.bgr555) | ROM: DBZBUUSFURY (BG3E)",
        fill=(150, 160, 185, 255),
    )
    canvas.save(out_path)


def build_carved_pack() -> Path:
    """Pack all carved runtime sprites into assets/sprites/pickups/carved_pack.bin.

    Binary format (little-endian):
      u32 count
      repeat count:
        u16 tag, u16 id, u16 width, u16 height, [width * height * 4] RGBA bytes

    Tag layout:
      0: 0..23    32x16 technique HUD icons (icon_a lit)
      1: 0..82    16x16 supply icons
      2: 0..161   16x16 equipment item icons
      3: 0..4     canonical field orbs & cursors:
                    0 = zenie_orb (16x16)
                    1 = hp_orb (8x8)
                    2 = ki_orb (16x16)
                    3 = zenie_coin (8x8 gold star)
                    4 = target_cursor (16x16 cyan 4-corner bracket, 0x087250C8)
      4: 0..1     32x16 HUD STAT level-up flashing badges (hud_stat_0, hud_stat_1)
      5: 0..9     gold GBA level-door digits (digit_0 .. digit_9)
      6: pid      24x24 RGBA leader portraits keyed by portrait ID from assets/portraits/
    """
    entries: list[tuple[int, int, Image.Image]] = []

    # Tag 0: 24 technique icons (icon_a)
    tech_dir = ROOT / "assets" / "techniques" / "icons"
    tech_manifest = json.loads((tech_dir / "manifest.json").read_text(encoding="utf-8"))
    for t in tech_manifest.get("techniques", []):
        idx = int(t["index"])
        p = tech_dir / t["icon_a_file"]
        if p.exists():
            entries.append((0, idx, Image.open(p).convert("RGBA")))

    # Tag 1: 83 supplies & Tag 2: 162 equipment items
    pick_dir = ROOT / "assets" / "sprites" / "pickups"
    pick_manifest = json.loads((pick_dir / "manifest.json").read_text(encoding="utf-8"))
    for s in pick_manifest.get("supplies", []):
        sid = int(s["id"])
        p = pick_dir / s["file"]
        if p.exists():
            entries.append((1, sid, Image.open(p).convert("RGBA")))
    for it in pick_manifest.get("items", []):
        iid = int(it["id"])
        p = pick_dir / it["file"]
        if p.exists():
            entries.append((2, iid, Image.open(p).convert("RGBA")))

    # Tag 3: Canonical field orbs & target_cursor
    orb_files = [
        (0, pick_dir / "zenie_orb.png"),
        (1, pick_dir / "hp_orb.png"),
        (2, pick_dir / "ki_orb.png"),
        (3, pick_dir / "zenie_coin.png"),
        (4, pick_dir / "orbs" / "target_cursor.png"),
    ]
    for oid, p in orb_files:
        if p.exists():
            entries.append((3, oid, Image.open(p).convert("RGBA")))

    # Tag 4: HUD STAT flashing badges
    for i in range(2):
        p = tech_dir / f"hud_stat_{i}.png"
        if p.exists():
            entries.append((4, i, Image.open(p).convert("RGBA")))

    # Tag 5: Carved gold GBA door digits 0..9
    door_dir = ROOT / "assets" / "sprites" / "doors"
    for d in range(10):
        p = door_dir / f"digit_{d}.png"
        if p.exists():
            entries.append((5, d, Image.open(p).convert("RGBA")))

    # Tag 6: 24x24 leader portraits from assets/portraits/
    port_dir = ROOT / "assets" / "portraits"
    port_json = port_dir / "portraits.json"
    port_pal_path = port_dir / "palette.bgr555"
    if port_json.exists() and port_pal_path.exists():
        port_palette = load_bgr555_palette(port_pal_path)
        port_meta = json.loads(port_json.read_text(encoding="utf-8"))
        seen_pids: set[int] = set()
        for ch in port_meta.get("characters", []):
            exprs = ch.get("expressions", [])
            if not exprs:
                continue
            pid = int(exprs[0])
            if pid < 8 or pid in seen_pids:
                continue
            p = port_dir / f"{pid:03d}.png"
            if not p.exists():
                continue
            seen_pids.add(pid)
            im_idx = Image.open(p)
            rgba = Image.new("RGBA", im_idx.size, (0, 0, 0, 0))
            pi, po = im_idx.load(), rgba.load()
            for yy in range(im_idx.height):
                for xx in range(im_idx.width):
                    po[xx, yy] = port_palette[pi[xx, yy]]
            # Resize 64x64 GBA bust portrait cleanly to 24x24 for the field HUD badge
            scaled = rgba.resize((24, 24), Image.BOX)
            entries.append((6, pid, scaled))

    out_path = pick_dir / "carved_pack.bin"
    buf = bytearray(struct.pack("<I", len(entries)))
    for tag, idx, img in entries:
        rgba = img.convert("RGBA")
        w, h = rgba.size
        buf.extend(struct.pack("<HHHH", tag, idx, w, h))
        buf.extend(rgba.tobytes())
    out_path.write_bytes(buf)
    return out_path


def main() -> None:
    parser = argparse.ArgumentParser(description="Carve GBA ROM assets for Buu's Fury HD Remaster")
    parser.add_argument(
        "--rom",
        default=os.environ.get("BUUS_GBA_ROM", DEFAULT_ROM),
        help=f"Path to US Buu's Fury GBA ROM (default: {DEFAULT_ROM})",
    )
    parser.add_argument(
        "--contact-sheet",
        default="",
        help="Optional path to write a visual QA contact sheet PNG",
    )
    parser.add_argument(
        "--pack-only",
        action="store_true",
        help="Only rebuild assets/sprites/pickups/carved_pack.bin from already carved PNGs",
    )
    args = parser.parse_args()

    if args.pack_only:
        pack_path = build_carved_pack()
        print(f"Rebuilt {pack_path} ({pack_path.stat().st_size} bytes)")
        return

    rom_path = Path(args.rom)
    if not rom_path.exists():
        raise SystemExit(f"ROM not found: {rom_path}")
    rom = rom_path.read_bytes()
    header = rom[0xA0:0xB0]
    if not header.startswith(b"DBZBUUSFURY\x00BG3E"):
        raise SystemExit(f"Unexpected ROM header: {header!r} (expected DBZBUUSFURY\\x00BG3E)")

    palette = load_bgr555_palette(ROOT / "assets" / "hud" / "palette.bgr555")

    tech_manifest, tech_pairs = carve_techniques(rom, palette)
    pickup_manifest, pickup_aliases = carve_pickups(rom, palette)
    door_manifest, door_imgs = carve_door_digits()
    pack_path = build_carved_pack()

    print(
        f"Carved {tech_manifest['count']} technique icon pairs (+2 HUD STAT icons) -> assets/techniques/icons/"
    )
    print(
        f"Carved {pickup_manifest['counts']['supplies']} supplies, "
        f"{pickup_manifest['counts']['items']} equipment items, "
        f"{pickup_manifest['counts']['orbs']} orbs, "
        f"{pickup_manifest['counts']['canonical_aliases']} canonical aliases -> assets/sprites/pickups/"
    )
    print(
        f"Carved {len(door_manifest['small_digits'])} small + "
        f"{len(door_manifest['bold_digits'])} bold door digits -> assets/sprites/doors/"
    )
    print(f"Built runtime pack -> {pack_path} ({pack_path.stat().st_size} bytes)")

    if args.contact_sheet:
        cs_path = Path(args.contact_sheet)
        render_contact_sheet(cs_path, tech_pairs, pickup_aliases, door_imgs)
        print(f"Wrote visual QA contact sheet -> {cs_path}")


if __name__ == "__main__":
    main()
