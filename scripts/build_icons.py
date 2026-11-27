#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow"]
# ///
"""Build and verify multi-platform icons and branding assets for Buu's Fury HD.

Generates:
  - macOS .icns (`assets/branding/BuusFuryHD.icns`) via `iconutil`
  - Android adaptive icons (`mipmap-{mdpi..xxxhdpi}/ic_launcher{,_round,_foreground}.png`)
    plus `mipmap-anydpi-v26/ic_launcher{,_round}.xml` and `values/ic_launcher_background.xml`
  - Windows multi-res .ico (`assets/branding/icon.ico`)
  - Linux / store 256px PNG (`assets/branding/icon_256.png`)
  - Discord 512px icon (`assets/branding/discord_icon_512.png`) and optional 960x540 banner
"""

from __future__ import annotations

import argparse
import shutil
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BRANDING_DIR = ROOT / "assets" / "branding"
ANDROID_RES_DIR = ROOT / "android" / "app" / "src" / "main" / "res"

DEFAULT_SOURCE = BRANDING_DIR / "app_icon_1024.png"
DEFAULT_BANNER = BRANDING_DIR / "discord_banner_960x540.png"
ICNS_PATH = BRANDING_DIR / "BuusFuryHD.icns"
ICO_PATH = BRANDING_DIR / "icon.ico"
ICON_256_PATH = BRANDING_DIR / "icon_256.png"
DISCORD_ICON_PATH = BRANDING_DIR / "discord_icon_512.png"

MACOS_ICONSET_SPECS: list[tuple[str, int]] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]

ANDROID_DENSITIES: dict[str, tuple[int, int]] = {
    # density: (legacy/round size px, adaptive foreground size px)
    "mdpi": (48, 108),
    "hdpi": (72, 162),
    "xhdpi": (96, 216),
    "xxhdpi": (144, 324),
    "xxxhdpi": (192, 432),
}

ICO_SIZES: list[int] = [16, 32, 48, 64, 128, 256]
BANNER_SIZE: tuple[int, int] = (960, 540)
ANDROID_BG_COLOR = "#0B1026"

ADAPTIVE_ICON_XML = """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
</adaptive-icon>
"""

BACKGROUND_COLOR_XML = f"""<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">{ANDROID_BG_COLOR}</color>
</resources>
"""


def _import_pillow():
    try:
        from PIL import Image, ImageDraw, ImageOps  # type: ignore
    except ImportError as exc:
        raise SystemExit(
            "Pillow is required to generate icons. Run with:\n"
            "  uv run --with pillow python scripts/build_icons.py"
        ) from exc
    return Image, ImageDraw, ImageOps


def _resize_square(img, size: int):
    Image, _, _ = _import_pillow()
    return img.resize((size, size), Image.Resampling.LANCZOS)


def _make_round_icon(img, size: int):
    Image, ImageDraw, _ = _import_pillow()
    # Render mask at 4x for crisp anti-aliased edges
    ss = size * 4
    mask = Image.new("L", (ss, ss), 0)
    draw = ImageDraw.Draw(mask)
    draw.ellipse((0, 0, ss - 1, ss - 1), fill=255)
    mask = mask.resize((size, size), Image.Resampling.LANCZOS)

    resized = _resize_square(img, size).convert("RGBA")
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.paste(resized, (0, 0), mask)
    return out


def _make_adaptive_foreground(img, canvas_size: int):
    Image, _, _ = _import_pillow()
    # Android adaptive icon safe zone is 66/108 (~61.1%), full viewport is 72/108 (66.7%).
    # Fit artwork cleanly into 72/108 of the 108dp canvas so circular/squircle masks never clip.
    inner = round(canvas_size * (72.0 / 108.0))
    art = _resize_square(img, inner).convert("RGBA")
    canvas = Image.new("RGBA", (canvas_size, canvas_size), (0, 0, 0, 0))
    offset = (canvas_size - inner) // 2
    canvas.paste(art, (offset, offset), art)
    return canvas


def build_macos_icns(source_img, out_path: Path) -> None:
    if shutil.which("iconutil") is None:
        raise RuntimeError("macOS 'iconutil' not found in PATH; cannot build .icns")

    out_path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="buus_icns_") as tmpdir:
        iconset_dir = Path(tmpdir) / "BuusFuryHD.iconset"
        iconset_dir.mkdir(parents=True, exist_ok=True)
        for filename, px in MACOS_ICONSET_SPECS:
            _resize_square(source_img, px).save(iconset_dir / filename, format="PNG")
        subprocess.run(
            ["iconutil", "-c", "icns", str(iconset_dir), "-o", str(out_path)],
            check=True,
        )
    print(f"[ok] macOS .icns -> {out_path.relative_to(ROOT)}")


def build_android_icons(source_img) -> None:
    for density, (legacy_px, fg_px) in ANDROID_DENSITIES.items():
        mipmap_dir = ANDROID_RES_DIR / f"mipmap-{density}"
        mipmap_dir.mkdir(parents=True, exist_ok=True)

        _resize_square(source_img, legacy_px).save(
            mipmap_dir / "ic_launcher.png", format="PNG"
        )
        _make_round_icon(source_img, legacy_px).save(
            mipmap_dir / "ic_launcher_round.png", format="PNG"
        )
        _make_adaptive_foreground(source_img, fg_px).save(
            mipmap_dir / "ic_launcher_foreground.png", format="PNG"
        )

    anydpi_dir = ANDROID_RES_DIR / "mipmap-anydpi-v26"
    anydpi_dir.mkdir(parents=True, exist_ok=True)
    (anydpi_dir / "ic_launcher.xml").write_text(ADAPTIVE_ICON_XML, encoding="utf-8")
    (anydpi_dir / "ic_launcher_round.xml").write_text(
        ADAPTIVE_ICON_XML, encoding="utf-8"
    )

    values_dir = ANDROID_RES_DIR / "values"
    values_dir.mkdir(parents=True, exist_ok=True)
    (values_dir / "ic_launcher_background.xml").write_text(
        BACKGROUND_COLOR_XML, encoding="utf-8"
    )
    print(f"[ok] Android adaptive icons -> {ANDROID_RES_DIR.relative_to(ROOT)}")


def build_desktop_and_discord(source_img, banner_path: Path | None) -> None:
    Image, _, ImageOps = _import_pillow()
    BRANDING_DIR.mkdir(parents=True, exist_ok=True)

    # Multi-resolution Windows .ico (16/32/48/64/128/256)
    base_256 = _resize_square(source_img, 256).convert("RGBA")
    base_256.save(
        ICO_PATH,
        format="ICO",
        sizes=[(s, s) for s in ICO_SIZES],
    )
    print(f"[ok] Windows .ico -> {ICO_PATH.relative_to(ROOT)}")

    # Linux / general 256px PNG
    base_256.save(ICON_256_PATH, format="PNG")
    print(f"[ok] Linux/store 256px -> {ICON_256_PATH.relative_to(ROOT)}")

    # Discord 512px server/app icon
    _resize_square(source_img, 512).save(DISCORD_ICON_PATH, format="PNG")
    print(f"[ok] Discord 512px -> {DISCORD_ICON_PATH.relative_to(ROOT)}")

    # Optional Discord 960x540 banner
    if banner_path is not None and banner_path.is_file():
        with Image.open(banner_path) as raw_banner:
            banner = raw_banner.convert("RGBA")
            fitted = ImageOps.fit(
                banner,
                BANNER_SIZE,
                method=Image.Resampling.LANCZOS,
                centering=(0.5, 0.5),
            )
            fitted.save(DEFAULT_BANNER, format="PNG")
        print(f"[ok] Discord 960x540 banner -> {DEFAULT_BANNER.relative_to(ROOT)}")
    else:
        print("[skip] Discord banner not present (optional)")


def _read_png_dimensions(path: Path) -> tuple[int, int]:
    data = path.read_bytes()
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        raise ValueError("invalid PNG header")
    width, height = struct.unpack(">II", data[16:24])
    return width, height


def verify_all(banner_path: Path | None) -> int:
    errors: list[str] = []

    def check_png(path: Path, expected: tuple[int, int]) -> None:
        if not path.is_file():
            errors.append(f"missing PNG: {path.relative_to(ROOT)}")
            return
        try:
            dims = _read_png_dimensions(path)
        except ValueError as exc:
            errors.append(f"{path.relative_to(ROOT)}: {exc}")
            return
        if dims != expected:
            errors.append(
                f"{path.relative_to(ROOT)}: expected {expected[0]}x{expected[1]}, got {dims[0]}x{dims[1]}"
            )

    # 1. macOS .icns
    if not ICNS_PATH.is_file():
        errors.append(f"missing .icns: {ICNS_PATH.relative_to(ROOT)}")
    else:
        hdr = ICNS_PATH.read_bytes()[:8]
        if len(hdr) < 8 or hdr[:4] != b"icns":
            errors.append(f"{ICNS_PATH.relative_to(ROOT)}: invalid icns magic header")

    # 2. Windows .ico
    if not ICO_PATH.is_file():
        errors.append(f"missing .ico: {ICO_PATH.relative_to(ROOT)}")
    else:
        raw = ICO_PATH.read_bytes()
        if len(raw) < 6 or raw[:4] != b"\x00\x00\x01\x00":
            errors.append(f"{ICO_PATH.relative_to(ROOT)}: invalid ICO header")
        else:
            count = struct.unpack("<H", raw[4:6])[0]
            if count < len(ICO_SIZES):
                errors.append(
                    f"{ICO_PATH.relative_to(ROOT)}: expected >= {len(ICO_SIZES)} icon entries, got {count}"
                )

    # 3. Desktop & Discord PNGs
    check_png(ICON_256_PATH, (256, 256))
    check_png(DISCORD_ICON_PATH, (512, 512))
    if banner_path is not None and banner_path.is_file():
        check_png(DEFAULT_BANNER, BANNER_SIZE)

    # 4. Android mipmap PNGs
    for density, (legacy_px, fg_px) in ANDROID_DENSITIES.items():
        mipmap_dir = ANDROID_RES_DIR / f"mipmap-{density}"
        check_png(mipmap_dir / "ic_launcher.png", (legacy_px, legacy_px))
        check_png(mipmap_dir / "ic_launcher_round.png", (legacy_px, legacy_px))
        check_png(mipmap_dir / "ic_launcher_foreground.png", (fg_px, fg_px))

    # 5. Android adaptive XMLs
    for xml_path in (
        ANDROID_RES_DIR / "mipmap-anydpi-v26" / "ic_launcher.xml",
        ANDROID_RES_DIR / "mipmap-anydpi-v26" / "ic_launcher_round.xml",
        ANDROID_RES_DIR / "values" / "ic_launcher_background.xml",
    ):
        if not xml_path.is_file():
            errors.append(f"missing XML: {xml_path.relative_to(ROOT)}")
        else:
            try:
                ET.parse(xml_path)
            except ET.ParseError as exc:
                errors.append(f"{xml_path.relative_to(ROOT)}: invalid XML ({exc})")

    if errors:
        print("Icon verification FAILED:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print("Icon verification PASSED: all macOS, Android, Windows, Linux, and Discord assets are valid.")
    return 0


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Generate and verify macOS, Android, Windows, Linux, and Discord icons for Buu's Fury HD."
    )
    parser.add_argument(
        "--source",
        type=Path,
        default=DEFAULT_SOURCE,
        help="Path to 1024x1024 master app icon PNG (default: assets/branding/app_icon_1024.png).",
    )
    parser.add_argument(
        "--banner",
        type=Path,
        default=DEFAULT_BANNER,
        help="Optional path to Discord banner PNG (resized cleanly to 960x540).",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Validate all generated icon files exist with valid headers and dimensions (no regeneration).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)

    if args.verify:
        return verify_all(args.banner)

    if not args.source.is_file():
        print(f"Error: source icon not found: {args.source}", file=sys.stderr)
        return 1

    Image, _, _ = _import_pillow()
    with Image.open(args.source) as raw:
        source_img = raw.convert("RGBA")
        build_macos_icns(source_img, ICNS_PATH)
        build_android_icons(source_img)
        build_desktop_and_discord(source_img, args.banner)

    return verify_all(args.banner)


if __name__ == "__main__":
    raise SystemExit(main())
