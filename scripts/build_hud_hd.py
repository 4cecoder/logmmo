#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow>=10.0.0"]
# ///
"""Post-processes Nano Banana (image-generator) raw sheets into Retina HUD assets
under assets/hud/hd/ + assets/hud/hd/manifest.json matching nano_banana_hud_spec.md.

Usage:
  uv run --with pillow python scripts/build_hud_hd.py
  uv run --with pillow python scripts/build_hud_hd.py --contact-sheet /path/to/qa.png
"""

from __future__ import annotations

import argparse
import colorsys
import json
import math
from collections import deque
from pathlib import Path

from PIL import Image, ImageDraw, ImageEnhance

import os

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets_hd"
BRAIN = Path(os.environ.get("LOGMMO_ART_SRC_DIR", str(ROOT / "raw_art")))
BRAIN_4A = Path(os.environ.get("LOGMMO_ART_SRC_DIR_4A", str(BRAIN)))

RAW_SOURCES = {
    "hud_chassis": BRAIN / "hud_chassis_v3_1795803788493.jpg",
    "hud_widgets": BRAIN / "hud_widgets_v3_1795803770008.jpg",
    "bezel_normal": BRAIN / "octagonal_gold_bezel_normal_1795803711102.jpg",
    "bezel_ssj": BRAIN / "octagonal_gold_bezel_awakened_1795803727016.jpg",
    "tech_a": BRAIN / "dbz_technique_icons_grid_v3_1795803753536.jpg",
    "tech_b": BRAIN / "dbz_technique_icons_grid_1795803715478.jpg",
    "tech_c": BRAIN / "dbz_technique_icons_sheet_1795803716539.jpg",
    "scouter_card": BRAIN / "scouter_gold_info_card_frame_1795803734477.jpg",
    "scouter_reticles": BRAIN / "scouter_reticles_map_tiles_1795803738020.jpg",
    "gba_buttons": BRAIN / "gba_metallic_button_badges_1795803745686.jpg",
}

TECH_SLUGS = [
    (0, "none_0"),
    (1, "banshee_blast"),
    (2, "big_bang"),
    (3, "big_bang_kamehameha"),
    (4, "burning_attack"),
    (5, "dragon_fist_explosion"),
    (6, "electric_kamehameha"),
    (7, "energy_blast"),
    (8, "energy_punch"),
    (9, "energy_sword"),
    (10, "final_flash"),
    (11, "flame_kamehameha"),
    (12, "fusion_dance"),
    (13, "super_kamikaze_ghost_attack"),
    (14, "instant_transmission"),
    (15, "kamehameha"),
    (16, "kamekameha"),
    (17, "masenkoha"),
    (18, "saiyaman"),
    (19, "saiyaman"),
    (20, "super_saiyan"),
    (21, "super_saiyan"),
    (22, "super_saiyan_3"),
    (23, "ultra_volleyball_attack"),
]


def is_magenta(r: int, g: int, b: int, tol: int = 88) -> bool:
    """True when pixel is close to #FF00FF chroma key (high R & B, low G)."""
    return (r > 155 and b > 140 and g < 125 and (r - g) > 55 and (b - g) > 45) or (
        abs(r - 255) + g + abs(b - 255) < tol
    )


def key_magenta(img: Image.Image, key_interior: bool = False) -> Image.Image:
    """Flood-fill magenta background from borders (and optionally interior magenta cutouts)."""
    rgba = img.convert("RGBA")
    w, h = rgba.size
    px = rgba.load()
    visited = [[False] * w for _ in range(h)]
    q: deque[tuple[int, int]] = deque()

    def seed(x: int, y: int) -> None:
        if 0 <= x < w and 0 <= y < h and not visited[y][x]:
            r, g, b, _ = px[x, y]
            if is_magenta(r, g, b):
                visited[y][x] = True
                q.append((x, y))

    for x in range(w):
        seed(x, 0)
        seed(x, h - 1)
    for y in range(h):
        seed(0, y)
        seed(w - 1, y)

    if key_interior:
        # Also key pure interior magenta cutout regions (e.g. chassis/bezel cutouts)
        for y in range(h):
            for x in range(w):
                if not visited[y][x]:
                    r, g, b, _ = px[x, y]
                    if r > 185 and b > 170 and g < 95 and (r - g) > 95 and (b - g) > 85:
                        visited[y][x] = True
                        q.append((x, y))

    while q:
        cx, cy = q.popleft()
        px[cx, cy] = (0, 0, 0, 0)
        for nx, ny in ((cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)):
            if 0 <= nx < w and 0 <= ny < h and not visited[ny][nx]:
                r, g, b, _ = px[nx, ny]
                if is_magenta(r, g, b):
                    visited[ny][nx] = True
                    q.append((nx, ny))

    # 1px magenta fringe despill on semi-adjacent border pixels
    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a == 0:
                continue
            adj_clear = False
            for nx, ny in ((x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)):
                if 0 <= nx < w and 0 <= ny < h and px[nx, ny][3] == 0:
                    adj_clear = True
                    break
            if adj_clear and r > 130 and b > 120 and g < min(r, b) - 35:
                px[x, y] = (0, 0, 0, 0)

    return rgba


def fit_centered(
    img: Image.Image, target_w: int, target_h: int, margin: int = 8
) -> Image.Image:
    bbox = img.getbbox()
    if bbox is None:
        return Image.new("RGBA", (target_w, target_h), (0, 0, 0, 0))
    cropped = img.crop(bbox)
    cw, ch = cropped.size
    avail_w = max(1, target_w - margin * 2)
    avail_h = max(1, target_h - margin * 2)
    scale = min(avail_w / cw, avail_h / ch)
    nw = max(1, int(round(cw * scale)))
    nh = max(1, int(round(ch * scale)))
    resized = cropped.resize((nw, nh), Image.Resampling.LANCZOS)
    canvas = Image.new("RGBA", (target_w, target_h), (0, 0, 0, 0))
    canvas.alpha_composite(resized, ((target_w - nw) // 2, (target_h - nh) // 2))
    return canvas


def stretch_crop(img: Image.Image, target_w: int, target_h: int) -> Image.Image:
    bbox = img.getbbox()
    cropped = img.crop(bbox) if bbox else img
    return cropped.resize((target_w, target_h), Image.Resampling.LANCZOS)


def derive_dimmed_icon(img_a: Image.Image) -> Image.Image:
    """Deterministic icon_b: 35% saturation, 48% luminance, cool steel-slate shadow shift."""
    out = Image.new("RGBA", img_a.size, (0, 0, 0, 0))
    src = img_a.load()
    dst = out.load()
    w, h = img_a.size
    for y in range(h):
        for x in range(w):
            r, g, b, a = src[x, y]
            if a == 0:
                continue
            hh, ll, ss = colorsys.rgb_to_hls(r / 255.0, g / 255.0, b / 255.0)
            ss2 = ss * 0.35
            ll2 = ll * 0.48
            rr, gg, bb = colorsys.hls_to_rgb(hh, ll2, ss2)
            # Subtle cool steel-slate shift (#38485A)
            r2 = int(min(255, rr * 255 * 0.85 + 56 * 0.15))
            g2 = int(min(255, gg * 255 * 0.85 + 72 * 0.15))
            b2 = int(min(255, bb * 255 * 0.85 + 90 * 0.15))
            dst[x, y] = (r2, g2, b2, a)
    return out


def make_skewed_bar(
    width: int, height: int, stops: list[tuple[int, int, int]], segments: int
) -> Image.Image:
    """Clean -45 deg skewed parallelogram cel-shaded energy bar with micro-ticks."""
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    px = img.load()
    skew = height
    for y in range(height):
        t = y / max(1, height - 1)
        # 4-tier cel-shaded vertical ramp (bright specular top -> mid -> rich base -> shadow)
        if t < 0.22:
            c = stops[2]
        elif t < 0.58:
            c = stops[1]
        elif t < 0.84:
            c = stops[0]
        else:
            c = (max(0, stops[0][0] - 28), max(0, stops[0][1] - 28), max(0, stops[0][2] - 28))
        x_start = height - 1 - y
        x_end = width - y
        for x in range(max(0, x_start), min(width, x_end)):
            # Subtle 41-segment micro-ticks along the skewed axis
            rel = x - x_start
            span = max(1, x_end - x_start)
            seg_step = span / max(1, segments)
            if seg_step >= 4 and (rel % seg_step) < 1.0 and y > 2:
                px[x, y] = (max(0, c[0] - 26), max(0, c[1] - 26), max(0, c[2] - 26), 255)
            else:
                px[x, y] = (c[0], c[1], c[2], 255)
    return img


def make_capsule_bar(
    width: int, height: int, stops: list[tuple[int, int, int]], segments: int
) -> Image.Image:
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    px = img.load()
    r_cap = height // 2
    for y in range(height):
        t = y / max(1, height - 1)
        c = stops[2] if t < 0.28 else (stops[1] if t < 0.72 else stops[0])
        for x in range(width):
            if x < r_cap:
                dx = r_cap - x
                dy = y - r_cap + 0.5
                if dx * dx + dy * dy > r_cap * r_cap:
                    continue
            elif x >= width - r_cap:
                dx = x - (width - r_cap - 1)
                dy = y - r_cap + 0.5
                if dx * dx + dy * dy > r_cap * r_cap:
                    continue
            seg_step = width / max(1, segments)
            if (x % seg_step) < 1.0 and y > 2:
                px[x, y] = (max(0, c[0] - 20), max(0, c[1] - 20), max(0, c[2] - 20), 255)
            else:
                px[x, y] = (c[0], c[1], c[2], 255)
    return img


def make_metallic_frame(
    width: int, height: int, inner_rect: tuple[int, int, int, int]
) -> Image.Image:
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle((0, 0, width - 1, height - 1), radius=8, fill=(0, 0, 0, 255))
    d.rounded_rectangle((3, 3, width - 4, height - 4), radius=6, fill=(148, 148, 148, 255))
    d.rounded_rectangle((3, 3, width - 4, height // 2), radius=5, fill=(222, 222, 222, 255))
    d.rounded_rectangle((5, height - 9, width - 6, height - 4), radius=3, fill=(96, 96, 96, 255))
    ix0, iy0, ix1, iy1 = inner_rect
    d.rectangle((ix0 - 2, iy0 - 2, ix1 + 2, iy1 + 2), fill=(0, 0, 0, 255))
    d.rectangle((ix0, iy0, ix1, iy1), fill=(0, 0, 0, 0))
    return img


def make_pill_9slice(
    width: int,
    height: int,
    fill_top: tuple[int, int, int, int],
    fill_bot: tuple[int, int, int, int],
    rim_top: tuple[int, int, int, int],
    rim_bot: tuple[int, int, int, int],
) -> Image.Image:
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle((0, 0, width - 1, height - 1), radius=14, fill=(0, 0, 0, 255))
    d.rounded_rectangle((2, 2, width - 3, height - 3), radius=12, fill=rim_bot)
    d.rounded_rectangle((2, 2, width - 3, height // 2), radius=12, fill=rim_top)
    d.rounded_rectangle((5, 5, width - 6, height - 6), radius=9, fill=fill_bot)
    d.rounded_rectangle((5, 5, width - 6, height // 2), radius=9, fill=fill_top)
    return img


def make_scanline_tile(size: int = 64, alpha: int = 255) -> Image.Image:
    img = Image.new("RGBA", (size, size), (0, 0, 0, alpha))
    px = img.load()
    for y in range(size):
        col = (0, 115, 0, alpha) if (y // 2) % 2 == 1 else (0, 0, 0, alpha)
        for x in range(size):
            px[x, y] = col
    return img


def make_speedlines(size: int = 256) -> Image.Image:
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    m = 24
    c = 44
    poly = [
        (m + c, m),
        (size - m - c, m),
        (size - m, m + c),
        (size - m, size - m - c),
        (size - m - c, size - m),
        (m + c, size - m),
        (m, size - m - c),
        (m, m + c),
    ]
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).polygon(poly, fill=255)
    bg = Image.new("RGBA", (size, size), (0, 156, 180, 255))
    bd = ImageDraw.Draw(bg)
    for i in range(-size, size * 2, 14):
        col = (0, 205, 213, 255) if (i // 14) % 2 == 0 else (0, 106, 131, 255)
        bd.line([(i, 0), (i - size, size)], fill=col, width=5)
    img.paste(bg, (0, 0), mask)
    return img


def make_visor_corners(size: int = 512) -> Image.Image:
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    green = (0, 248, 0, 210)
    glow = (115, 255, 115, 160)
    gold = (255, 214, 0, 200)
    arm = 96
    thick = 6
    # 4 corner L-brackets + subtle degree ticks
    corners = [
        (12, 12, 1, 1),
        (size - 12, 12, -1, 1),
        (12, size - 12, 1, -1),
        (size - 12, size - 12, -1, -1),
    ]
    for cx, cy, sx, sy in corners:
        d.line([(cx, cy), (cx + sx * arm, cy)], fill=green, width=thick)
        d.line([(cx, cy), (cx, cy + sy * arm)], fill=green, width=thick)
        d.line([(cx + sx * 10, cy + sy * 10), (cx + sx * (arm - 24), cy + sy * 10)], fill=glow, width=2)
        d.line([(cx + sx * 10, cy + sy * 10), (cx + sx * 10, cy + sy * (arm - 24))], fill=glow, width=2)
        d.rectangle((cx + sx * 24 - 2, cy + sy * 24 - 2, cx + sx * 24 + 2, cy + sy * 24 + 2), fill=gold)
    return img


def make_dragon_radar_blips() -> Image.Image:
    atlas = Image.new("RGBA", (256, 64), (0, 0, 0, 0))
    d = ImageDraw.Draw(atlas)
    # (0,0) Gold Dragon Ball dot
    d.ellipse((14, 14, 50, 50), fill=(255, 172, 0, 255), outline=(0, 0, 0, 255), width=3)
    d.ellipse((20, 20, 44, 44), fill=(255, 255, 74, 255))
    # (1,0) Red alert dot
    d.ellipse((78, 14, 114, 50), fill=(255, 49, 49, 255), outline=(0, 0, 0, 255), width=3)
    d.ellipse((86, 22, 106, 42), fill=(255, 160, 160, 255))
    # (2,0) Player center arrow
    d.polygon([(160, 12), (180, 50), (160, 42), (140, 50)], fill=(98, 255, 255, 255), outline=(0, 0, 0, 255))
    # (3,0) Save/Objective diamond
    d.polygon([(224, 12), (246, 32), (224, 52), (202, 32)], fill=(255, 214, 0, 255), outline=(0, 0, 0, 255))
    return atlas


def slice_grid(
    src_path: Path, cols: int, rows: int, key_interior: bool = False
) -> list[Image.Image]:
    raw = Image.open(src_path).convert("RGBA")
    w, h = raw.size
    cw, ch = w / cols, h / rows
    cells = []
    for r in range(rows):
        for c in range(cols):
            box = (int(c * cw), int(r * ch), int((c + 1) * cw), int((r + 1) * ch))
            cell = key_magenta(raw.crop(box), key_interior=key_interior)
            cells.append(cell)
    return cells


def build_all(radar_path: Path | None, contact_sheet: Path | None) -> None:
    for sub in ("chassis", "bars", "widgets", "portraits", "techniques", "scouter", "radar"):
        (OUT / sub).mkdir(parents=True, exist_ok=True)

    # 1. HUD Chassis + Backing
    chassis_raw = key_magenta(Image.open(RAW_SOURCES["hud_chassis"]), key_interior=True)
    hud_chassis = stretch_crop(chassis_raw, 640, 128)
    hud_chassis.save(OUT / "chassis" / "hud_chassis.png")

    backing = Image.new("RGBA", (640, 128), (0, 0, 0, 0))
    bd = ImageDraw.Draw(backing)
    for rx, ry, rw, rh in (
        (16, 16, 136, 64),
        (264, 24, 352, 24),
        (240, 56, 352, 24),
        (24, 104, 568, 10),
    ):
        bd.rectangle((rx, ry, rx + rw, ry + rh), fill=(6, 9, 18, 255))
    backing.save(OUT / "chassis" / "hud_chassis_backing.png")

    # 2. Angled Bars & Enemy Bar
    make_skewed_bar(360, 32, [(148, 0, 0), (255, 0, 0), (255, 106, 106)], 41).save(
        OUT / "bars" / "bar_hp_fill.png"
    )
    make_skewed_bar(360, 32, [(0, 115, 0), (0, 213, 0), (115, 255, 115)], 41).save(
        OUT / "bars" / "bar_ki_fill_emerald.png"
    )
    make_skewed_bar(360, 32, [(0, 106, 131), (56, 182, 255), (205, 255, 255)], 41).save(
        OUT / "bars" / "bar_ki_fill_cyan.png"
    )
    make_skewed_bar(360, 32, [(255, 65, 0), (255, 172, 0), (255, 213, 0)], 41).save(
        OUT / "bars" / "bar_ki_fill_ssj_gold.png"
    )
    make_capsule_bar(576, 16, [(24, 82, 246), (32, 230, 222), (98, 255, 255)], 72).save(
        OUT / "bars" / "bar_exp_fill.png"
    )
    make_capsule_bar(576, 16, [(173, 74, 0), (255, 214, 0), (255, 255, 148)], 72).save(
        OUT / "bars" / "bar_exp_fill_gold.png"
    )
    make_metallic_frame(512, 64, (32, 16, 488, 48)).save(OUT / "bars" / "enemy_bar_frame.png")
    make_capsule_bar(456, 32, [(148, 0, 0), (255, 49, 49), (255, 106, 106)], 53).save(
        OUT / "bars" / "enemy_bar_fill.png"
    )

    # 3. Widgets (STAT badge 0/1, Zenie coin, Name pill 9-slice)
    widgets_cells = slice_grid(RAW_SOURCES["hud_widgets"], 2, 1)
    stat0 = fit_centered(widgets_cells[0], 256, 128, margin=8)
    stat0.save(OUT / "widgets" / "hud_stat_badge_0.png")
    stat1 = ImageEnhance.Brightness(stat0).enhance(1.38)
    stat1.save(OUT / "widgets" / "hud_stat_badge_1.png")
    zenie = fit_centered(widgets_cells[1], 128, 128, margin=8)
    zenie.save(OUT / "widgets" / "hud_zenie_coin.png")
    make_pill_9slice(
        256,
        96,
        (16, 26, 52, 215),
        (10, 16, 32, 220),
        (255, 214, 0, 255),
        (92, 116, 164, 255),
    ).save(OUT / "widgets" / "hud_name_pill_9slice.png")

    # 4. Portrait Bezels + Speedlines
    bezel_n = fit_centered(
        key_magenta(Image.open(RAW_SOURCES["bezel_normal"]), key_interior=True),
        256,
        256,
        margin=4,
    )
    bezel_n.save(OUT / "portraits" / "portrait_bezel_normal.png")
    bezel_s = fit_centered(
        key_magenta(Image.open(RAW_SOURCES["bezel_ssj"]), key_interior=True),
        256,
        256,
        margin=2,
    )
    bezel_s.save(OUT / "portraits" / "portrait_bezel_ssj_glow.png")
    make_speedlines(256).save(OUT / "portraits" / "portrait_bg_speedlines.png")

    # 5. Technique Slot Frame, Android Orb Ring & All 24 Icons (a + b)
    make_metallic_frame(160, 160, (14, 14, 146, 146)).save(
        OUT / "techniques" / "tech_slot_frame.png"
    )
    orb_ring = Image.new("RGBA", (192, 192), (0, 0, 0, 0))
    od = ImageDraw.Draw(orb_ring)
    od.ellipse((4, 4, 187, 187), outline=(0, 0, 0, 255), width=8)
    od.ellipse((8, 8, 183, 183), outline=(255, 214, 0, 255), width=6)
    od.ellipse((14, 14, 177, 177), outline=(56, 182, 255, 240), width=4)
    orb_ring.save(OUT / "techniques" / "tech_orb_ring_android.png")

    all_tech_cells = (
        slice_grid(RAW_SOURCES["tech_a"], 4, 2, key_interior=True)
        + slice_grid(RAW_SOURCES["tech_b"], 4, 2, key_interior=True)
        + slice_grid(RAW_SOURCES["tech_c"], 4, 2, key_interior=True)
    )
    tech_manifest_entries = []
    tech_preview: list[tuple[str, Image.Image]] = []
    for (tid, slug), cell in zip(TECH_SLUGS, all_tech_cells):
        icon_a = fit_centered(cell, 128, 128, margin=8)
        icon_b = derive_dimmed_icon(icon_a)
        fa = f"techniques/tech_{tid:02d}_{slug}_a.png"
        fb = f"techniques/tech_{tid:02d}_{slug}_b.png"
        icon_a.save(OUT / fa)
        icon_b.save(OUT / fb)
        tech_manifest_entries.append({"id": tid, "slug": slug, "a": fa, "b": fb})
        tech_preview.append((f"{tid:02d} {slug[:10]}", icon_a))

    # 6. Scouter Assets & GBA Controller Buttons
    scouter_card = stretch_crop(
        key_magenta(Image.open(RAW_SOURCES["scouter_card"]), key_interior=True), 960, 640
    )
    scouter_card.save(OUT / "scouter" / "scouter_info_card_frame.png")

    make_pill_9slice(
        256,
        256,
        (0, 88, 0, 235),
        (0, 48, 0, 240),
        (255, 255, 148, 255),
        (173, 74, 0, 255),
    ).save(OUT / "scouter" / "scouter_bezel_9slice.png")
    make_scanline_tile(64, 255).save(OUT / "scouter" / "scouter_scanline_tile.png")
    make_visor_corners(512).save(OUT / "scouter" / "scouter_visor_corners.png")

    ret_cells = slice_grid(RAW_SOURCES["scouter_reticles"], 3, 2, key_interior=True)
    fit_centered(ret_cells[0], 128, 128, margin=8).save(
        OUT / "scouter" / "scouter_reticle_idle.png"
    )
    fit_centered(ret_cells[1], 128, 128, margin=8).save(
        OUT / "scouter" / "scouter_reticle_locked.png"
    )
    room_atlas = Image.new("RGBA", (256, 128), (0, 0, 0, 0))
    for i, idx in enumerate((2, 3, 4, 5)):
        room_atlas.alpha_composite(fit_centered(ret_cells[idx], 64, 64, margin=4), (i * 64, 0))
    room_atlas.save(OUT / "scouter" / "scouter_room_tiles.png")

    btn_cells = slice_grid(RAW_SOURCES["gba_buttons"], 5, 1)
    fit_centered(btn_cells[0], 128, 64, margin=4).save(OUT / "scouter" / "btn_shoulder_l.png")
    fit_centered(btn_cells[1], 128, 64, margin=4).save(OUT / "scouter" / "btn_shoulder_r.png")
    fit_centered(btn_cells[2], 64, 64, margin=4).save(OUT / "scouter" / "btn_gba_a.png")
    fit_centered(btn_cells[3], 64, 64, margin=4).save(OUT / "scouter" / "btn_gba_b.png")
    fit_centered(btn_cells[4], 64, 64, margin=4).save(OUT / "scouter" / "btn_gba_dpad_down.png")

    make_pill_9slice(
        256,
        64,
        (115, 255, 115, 255),
        (0, 224, 0, 255),
        (255, 255, 148, 255),
        (0, 115, 0, 255),
    ).save(OUT / "scouter" / "btn_pill_active.png")
    make_pill_9slice(
        256,
        64,
        (255, 96, 96, 255),
        (213, 0, 0, 255),
        (255, 180, 180, 255),
        (120, 0, 0, 255),
    ).save(OUT / "scouter" / "btn_pill_inactive.png")

    # 7. Dragon Radar
    if radar_path and radar_path.exists():
        radar_img = fit_centered(key_magenta(Image.open(radar_path)), 256, 256, margin=6)
    else:
        radar_img = Image.new("RGBA", (256, 256), (0, 0, 0, 0))
        rd = ImageDraw.Draw(radar_img)
        rd.rectangle((108, 4, 148, 32), fill=(232, 236, 244, 255), outline=(0, 0, 0, 255), width=3)
        rd.ellipse((16, 26, 240, 250), fill=(232, 236, 244, 255), outline=(0, 0, 0, 255), width=4)
        rd.ellipse((32, 42, 224, 234), fill=(6, 30, 14, 235), outline=(255, 214, 0, 255), width=4)
        for g in range(56, 216, 20):
            rd.line([(g, 46), (g, 230)], fill=(0, 140, 0, 180), width=1)
            rd.line([(36, g - 10), (220, g - 10)], fill=(0, 140, 0, 180), width=1)
    radar_img.save(OUT / "radar" / "dragon_radar_bezel.png")
    make_dragon_radar_blips().save(OUT / "radar" / "dragon_radar_blips.png")

    # 8. Emit assets/hud/hd/manifest.json (exact Section 3 schema)
    manifest = {
        "version": 1,
        "scale_factor": 8,
        "gba_base_size": [80, 16],
        "chassis": {
            "frame": "chassis/hud_chassis.png",
            "backing": "chassis/hud_chassis_backing.png",
            "size": [640, 128],
            "technique_slot_rect": [16, 16, 136, 64],
            "hp_bar_rect": [264, 24, 352, 24],
            "ki_bar_rect": [240, 56, 352, 24],
            "exp_bar_rect": [24, 104, 568, 10],
        },
        "bars": {
            "hp_fill": "bars/bar_hp_fill.png",
            "ki_fill_emerald": "bars/bar_ki_fill_emerald.png",
            "ki_fill_cyan": "bars/bar_ki_fill_cyan.png",
            "ki_fill_ssj_gold": "bars/bar_ki_fill_ssj_gold.png",
            "exp_fill": "bars/bar_exp_fill.png",
            "exp_fill_gold": "bars/bar_exp_fill_gold.png",
            "skew_deg": -45.0,
            "enemy_frame": "bars/enemy_bar_frame.png",
            "enemy_fill": "bars/enemy_bar_fill.png",
            "enemy_columns": 53,
        },
        "widgets": {
            "stat_badge_frames": [
                "widgets/hud_stat_badge_0.png",
                "widgets/hud_stat_badge_1.png",
            ],
            "zenie_coin": "widgets/hud_zenie_coin.png",
            "name_pill_9slice": "widgets/hud_name_pill_9slice.png",
        },
        "portraits": {
            "bezel_normal": "portraits/portrait_bezel_normal.png",
            "bezel_ssj_glow": "portraits/portrait_bezel_ssj_glow.png",
            "bg_speedlines": "portraits/portrait_bg_speedlines.png",
            "inner_octagon_rect": [24, 24, 208, 208],
            "hd_dir": "../portraits/hd",
        },
        "techniques": {
            "slot_frame": "techniques/tech_slot_frame.png",
            "android_orb_ring": "techniques/tech_orb_ring_android.png",
            "icon_size": [128, 128],
            "icons": tech_manifest_entries,
        },
        "scouter": {
            "bezel_9slice": "scouter/scouter_bezel_9slice.png",
            "scanline_tile": "scouter/scouter_scanline_tile.png",
            "visor_corners": "scouter/scouter_visor_corners.png",
            "reticle_idle": "scouter/scouter_reticle_idle.png",
            "reticle_locked": "scouter/scouter_reticle_locked.png",
            "info_card_frame": "scouter/scouter_info_card_frame.png",
            "room_tiles": "scouter/scouter_room_tiles.png",
            "shoulder_l": "scouter/btn_shoulder_l.png",
            "shoulder_r": "scouter/btn_shoulder_r.png",
            "btn_a": "scouter/btn_gba_a.png",
            "btn_b": "scouter/btn_gba_b.png",
            "btn_dpad_down": "scouter/btn_gba_dpad_down.png",
            "pill_active": "scouter/btn_pill_active.png",
            "pill_inactive": "scouter/btn_pill_inactive.png",
        },
        "radar": {
            "bezel": "radar/dragon_radar_bezel.png",
            "blips": "radar/dragon_radar_blips.png",
        },
    }
    (OUT / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote {OUT / 'manifest.json'} ({len(tech_manifest_entries)} technique icon pairs + all HUD/Scouter/Radar HD assets)")

    if contact_sheet:
        W, H = 1280, 920
        sheet = Image.new("RGBA", (W, H), (18, 22, 34, 255))
        sd = ImageDraw.Draw(sheet)
        sd.rectangle((0, 0, W, 36), fill=(30, 38, 62, 255))
        sd.text((14, 12), "NANO BANANA RETINA HUD ASSET PACK (assets/hud/hd/manifest.json)", fill=(255, 232, 128, 255))
        # Row 1: Chassis, Portrait Bezels, Dragon Radar, Widgets
        sheet.alpha_composite(hud_chassis.resize((480, 96), Image.Resampling.LANCZOS), (16, 48))
        sheet.alpha_composite(bezel_n.resize((96, 96), Image.Resampling.LANCZOS), (516, 48))
        sheet.alpha_composite(bezel_s.resize((96, 96), Image.Resampling.LANCZOS), (626, 48))
        sheet.alpha_composite(radar_img.resize((96, 96), Image.Resampling.LANCZOS), (736, 48))
        sheet.alpha_composite(stat0.resize((128, 64), Image.Resampling.LANCZOS), (850, 64))
        sheet.alpha_composite(zenie.resize((64, 64), Image.Resampling.LANCZOS), (996, 64))
        sheet.alpha_composite(scouter_card.resize((180, 120), Image.Resampling.LANCZOS), (1080, 42))
        # Row 2: Bars & Scouter reticles / buttons
        sheet.alpha_composite(Image.open(OUT / "bars" / "bar_hp_fill.png").resize((220, 20)), (16, 168))
        sheet.alpha_composite(Image.open(OUT / "bars" / "bar_ki_fill_emerald.png").resize((220, 20)), (250, 168))
        sheet.alpha_composite(Image.open(OUT / "bars" / "bar_ki_fill_ssj_gold.png").resize((220, 20)), (484, 168))
        sheet.alpha_composite(Image.open(OUT / "scouter" / "scouter_reticle_idle.png").resize((64, 64)), (736, 156))
        sheet.alpha_composite(Image.open(OUT / "scouter" / "scouter_reticle_locked.png").resize((64, 64)), (812, 156))
        sheet.alpha_composite(Image.open(OUT / "scouter" / "btn_shoulder_l.png").resize((80, 40)), (892, 168))
        sheet.alpha_composite(Image.open(OUT / "scouter" / "btn_shoulder_r.png").resize((80, 40)), (982, 168))
        # Row 3+: All 24 Technique Icons (8x3)
        for i, (lbl, im) in enumerate(tech_preview):
            r, c = divmod(i, 8)
            tx = 18 + c * 156
            ty = 240 + r * 144
            sd.rectangle((tx - 2, ty - 2, tx + 132, ty + 132), outline=(48, 58, 86, 255))
            sheet.alpha_composite(im.resize((112, 112), Image.Resampling.LANCZOS), (tx + 8, ty + 2))
            sd.text((tx + 6, ty + 116), lbl, fill=(216, 224, 240, 255))
        contact_sheet.parent.mkdir(parents=True, exist_ok=True)
        sheet.save(contact_sheet)
        print(f"Wrote Visual QA sheet -> {contact_sheet}")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--radar", default="", help="Optional raw Nano Banana Dragon Radar image path")
    parser.add_argument("--contact-sheet", default="", help="Optional QA contact sheet output PNG")
    args = parser.parse_args()
    radar_p = Path(args.radar) if args.radar else None
    cs_p = Path(args.contact_sheet) if args.contact_sheet else None
    build_all(radar_p, cs_p)


if __name__ == "__main__":
    main()
