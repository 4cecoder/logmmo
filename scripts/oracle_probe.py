#!/usr/bin/env python3
"""1:1 Headless GBA Hardware Memory & OAM Prober for Buu's Fury (dbz.gba).

Drives our zero-GUI headless libmgba oracle (`./tools/gba_oracle`) at 3,000+ FPS
to boot `dbz.gba` with any `.eep` save file, automatically navigate past the GBA
title screen -> Single Player / Continue -> Slot 0, probe live IWRAM/IO/OAM
hardware state, and optionally capture a 240x160 PNG framebuffer for 1:1 visual
comparison against the Rust engine.

Usage:
  uv run python scripts/oracle_probe.py --save qa_bugs/saves/BUG-0009.eep --frames 600
  uv run python scripts/oracle_probe.py --save qa_bugs/saves/BUG-0009.eep --frames 1000 --out-png /tmp/gba_slot0.png
"""

from __future__ import annotations

import argparse
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_ORACLE = ROOT / "tools" / "gba_oracle"
DEFAULT_ROM = Path(os.environ.get("LOGMMO_ROM_PATH", "dbz.gba"))

# Key GBA hardware & Webfoot engine addresses probed on every run.
WEBFOOT_HW_CHECK_ADDR = 0x03001004  # Must be 0x00000000 on real GBA hardware
REG_DISPCNT_ADDR = 0x04000000       # GBA LCD Control register (16-bit)
REG_DISPSTAT_ADDR = 0x04000004      # GBA LCD Status register (16-bit)
REG_KEYINPUT_ADDR = 0x04000130      # GBA Keypad input register (16-bit, active-low)

# Verified frame timings for US DBZ: Buu's Fury (BG3E):
#   0..~700   : Unskippable FUNimation + Webfoot splash screens
#   ~750      : Title screen (START / OPTIONS)
#   760-765 A : Select START -> SINGLE PLAYER / MULTIPLAYER
#   820-825 A : Select SINGLE PLAYER -> Select Game (GAME 1 / GAME 2 / GAME 3)
#   880-885 A : Select Slot 0 (GAME 1) / Continue
#   940-945 A : Confirm / advance into gameplay
DEFAULT_NAV_EVENTS: list[tuple[int, int, str]] = [
    (760, 765, "A"),
    (820, 825, "A"),
    (880, 885, "A"),
    (940, 945, "A"),
]

READ_LINE_RE = re.compile(r"^(0x[0-9A-Fa-f]{8})\s*=\s*(0x[0-9A-Fa-f]+)$")
OAM_HEADER_RE = re.compile(
    r"^OAM active:\s*(\d+)\s*/\s*(\d+)\s*\(DISPCNT=(0x[0-9A-Fa-f]+),\s*OBJ=(ON|OFF)\)$"
)
OAM_ENTRY_RE = re.compile(
    r"^\s*OAM\[\s*(\d+)\]:\s*pos=\(\s*(-?\d+),\s*(-?\d+)\)\s*"
    r"size=\s*(\d+)x(\d+)\s*tile=(0x[0-9A-Fa-f]+)\s*"
    r"prio=(\d+)\s*pal=\s*(\d+)\s*mode=(\d+)\s*"
    r"\((0x[0-9A-Fa-f]+)\s+(0x[0-9A-Fa-f]+)\s+(0x[0-9A-Fa-f]+)\)$"
)
STEP_LINE_RE = re.compile(
    r"^Stepped\s+(\d+)\s+frames\s+in\s+([0-9.]+)\s+ms\s+\(([0-9.]+)\s+FPS\)$"
)


def build_auto_nav_keys(frames: int, slot: int = 0) -> str:
    """Build a timed `--keys` string to navigate Title -> Continue -> Slot N."""
    events: list[tuple[int, int, str]] = [
        (760, 765, "A"),  # Title -> START
        (820, 825, "A"),  # Mode -> SINGLE PLAYER
    ]
    cursor_frame = 855
    for _ in range(max(0, slot)):
        events.append((cursor_frame, cursor_frame + 4, "DOWN"))
        cursor_frame += 18
    select_frame = max(880, cursor_frame + 10)
    events.append((select_frame, select_frame + 5, "A"))        # Select Slot N
    events.append((select_frame + 60, select_frame + 65, "A"))  # Confirm / Continue

    active = [f"{s}-{e}:{k}" for (s, e, k) in events if s < frames]
    return ",".join(active)


def decode_dispcnt(dispcnt: int) -> dict[str, Any]:
    """Decode GBA DISPCNT (0x04000000) register bits."""
    bg_mode = dispcnt & 0x7
    bgs = [f"BG{i}" for i in range(4) if dispcnt & (1 << (8 + i))]
    obj_on = bool(dispcnt & 0x1000)
    obj_1d = bool(dispcnt & 0x0040)
    forced_blank = bool(dispcnt & 0x0080)
    return {
        "raw": f"0x{dispcnt:04X}",
        "bg_mode": bg_mode,
        "enabled_bgs": bgs,
        "obj_enabled": obj_on,
        "obj_mapping": "1D" if obj_1d else "2D",
        "forced_blank": forced_blank,
    }


def _write_png_pure_python(width: int, height: int, rgb: bytes, out_path: Path) -> None:
    """Zero-dependency 8-bit RGB PNG encoder fallback when PIL is unavailable."""
    stride = width * 3
    raw = bytearray()
    for y in range(height):
        raw.append(0)  # Filter type 0 (None)
        raw.extend(rgb[y * stride : (y + 1) * stride])

    def png_chunk(tag: bytes, payload: bytes) -> bytes:
        crc = zlib.crc32(tag + payload) & 0xFFFFFFFF
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    png_bytes = (
        b"\x89PNG\r\n\x1a\n"
        + png_chunk(b"IHDR", ihdr)
        + png_chunk(b"IDAT", zlib.compress(bytes(raw), level=6))
        + png_chunk(b"IEND", b"")
    )
    out_path.write_bytes(png_bytes)


def convert_ppm_to_png(ppm_path: Path, png_path: Path) -> tuple[int, int, str]:
    """Convert a 240x160 P6 PPM framebuffer to PNG using PIL (or pure-Python fallback)."""
    png_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        from PIL import Image  # type: ignore

        with Image.open(ppm_path) as img:
            w, h = img.size
            img.save(png_path, format="PNG")
        return w, h, "PIL"
    except ImportError:
        data = ppm_path.read_bytes()
        if not data.startswith(b"P6"):
            raise ValueError(f"Unsupported PPM format in {ppm_path}")
        idx = 2
        tokens: list[bytes] = []
        n = len(data)
        while len(tokens) < 3 and idx < n:
            while idx < n and data[idx] in b" \t\r\n":
                idx += 1
            if idx < n and data[idx] == ord("#"):
                while idx < n and data[idx] != ord("\n"):
                    idx += 1
                continue
            start = idx
            while idx < n and data[idx] not in b" \t\r\n":
                idx += 1
            tokens.append(data[start:idx])
        idx += 1  # single whitespace byte after maxval
        w, h = int(tokens[0]), int(tokens[1])
        rgb = data[idx : idx + w * h * 3]
        _write_png_pure_python(w, h, rgb, png_path)
        return w, h, "stdlib-zlib"


def parse_oracle_output(stdout: str) -> dict[str, Any]:
    """Parse structured stdout emitted by `./tools/gba_oracle`."""
    reads: dict[str, str] = {}
    oam_active = 0
    oam_total = 128
    dispcnt_hex = "0x0000"
    obj_state = "OFF"
    oam_entries: list[dict[str, Any]] = []
    stepped_frames = 0
    step_ms = 0.0
    step_fps = 0.0

    for line in stdout.splitlines():
        line_s = line.strip()
        if not line_s:
            continue
        m = READ_LINE_RE.match(line_s)
        if m:
            reads[m.group(1).upper().replace("0X", "0x")] = m.group(2)
            continue
        m = OAM_HEADER_RE.match(line_s)
        if m:
            oam_active = int(m.group(1))
            oam_total = int(m.group(2))
            dispcnt_hex = m.group(3)
            obj_state = m.group(4)
            continue
        m = OAM_ENTRY_RE.match(line)
        if m:
            oam_entries.append(
                {
                    "index": int(m.group(1)),
                    "x": int(m.group(2)),
                    "y": int(m.group(3)),
                    "w": int(m.group(4)),
                    "h": int(m.group(5)),
                    "tile": m.group(6),
                    "prio": int(m.group(7)),
                    "pal": int(m.group(8)),
                    "mode": int(m.group(9)),
                    "attrs": [m.group(10), m.group(11), m.group(12)],
                }
            )
            continue
        m = STEP_LINE_RE.match(line_s)
        if m:
            stepped_frames = int(m.group(1))
            step_ms = float(m.group(2))
            step_fps = float(m.group(3))

    return {
        "reads": reads,
        "oam": {
            "active": oam_active,
            "total": oam_total,
            "dispcnt": dispcnt_hex,
            "obj": obj_state,
            "entries": oam_entries,
        },
        "perf": {
            "frames": stepped_frames,
            "oracle_ms": step_ms,
            "oracle_fps": step_fps,
        },
    }


def run_probe(
    *,
    oracle_bin: Path,
    rom_path: Path,
    save_path: Path | None,
    frames: int,
    keys: str,
    read32: list[str],
    read16: list[str],
    read8: list[str],
    out_png: Path | None,
) -> dict[str, Any]:
    """Invoke `./tools/gba_oracle` headlessly and collect parsed hardware state."""
    if not oracle_bin.exists():
        raise FileNotFoundError(
            f"Headless GBA oracle not found at {oracle_bin}. Build it with ./tools/build_gba_oracle.sh"
        )
    if not rom_path.exists():
        raise FileNotFoundError(f"GBA ROM not found at {rom_path}")
    if save_path is not None and not save_path.exists():
        raise FileNotFoundError(f"Save file not found at {save_path}")

    cmd: list[str] = [
        str(oracle_bin),
        "--rom",
        str(rom_path),
        "--frames",
        str(frames),
    ]
    if save_path is not None:
        cmd.extend(["--save", str(save_path)])
    if keys:
        cmd.extend(["--keys", keys])

    # Default hardware probes + any user-specified addresses
    all_r32 = [f"0x{WEBFOOT_HW_CHECK_ADDR:08X}"] + [a for a in read32 if int(a, 0) != WEBFOOT_HW_CHECK_ADDR]
    all_r16 = [
        f"0x{REG_DISPCNT_ADDR:08X}",
        f"0x{REG_DISPSTAT_ADDR:08X}",
        f"0x{REG_KEYINPUT_ADDR:08X}",
    ] + [
        a
        for a in read16
        if int(a, 0) not in (REG_DISPCNT_ADDR, REG_DISPSTAT_ADDR, REG_KEYINPUT_ADDR)
    ]

    for addr in all_r32:
        cmd.extend(["--read32", addr])
    for addr in all_r16:
        cmd.extend(["--read16", addr])
    for addr in read8:
        cmd.extend(["--read8", addr])

    cmd.append("--dump-oam")

    tmp_ppm: Path | None = None
    if out_png is not None:
        fd, tmp_name = tempfile.mkstemp(prefix="gba_oracle_", suffix=".ppm")
        os.close(fd)
        tmp_ppm = Path(tmp_name)
        cmd.extend(["--dump-ppm", str(tmp_ppm)])

    t0 = time.perf_counter()
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        wall_ms = (time.perf_counter() - t0) * 1000.0
        if proc.returncode != 0:
            raise RuntimeError(
                f"gba_oracle exited with code {proc.returncode}:\n{proc.stderr.strip()}"
            )

        parsed = parse_oracle_output(proc.stdout)
        parsed["perf"]["wall_ms"] = round(wall_ms, 2)
        parsed["rom"] = str(rom_path)
        parsed["save"] = str(save_path) if save_path else None
        parsed["keys"] = keys or "(none)"

        hw_word_hex = parsed["reads"].get(f"0x{WEBFOOT_HW_CHECK_ADDR:08X}", "0x????????")
        hw_word_val = int(hw_word_hex, 16) if hw_word_hex != "0x????????" else -1
        parsed["webfoot_hw_check"] = {
            "addr": f"0x{WEBFOOT_HW_CHECK_ADDR:08X}",
            "value": hw_word_hex,
            "pass": hw_word_val == 0,
        }

        dispcnt_hex = parsed["reads"].get(f"0x{REG_DISPCNT_ADDR:08X}", parsed["oam"]["dispcnt"])
        parsed["dispcnt"] = decode_dispcnt(int(dispcnt_hex, 16))

        if out_png is not None and tmp_ppm is not None:
            w, h, encoder = convert_ppm_to_png(tmp_ppm, out_png)
            parsed["png"] = {
                "path": str(out_png),
                "width": w,
                "height": h,
                "encoder": encoder,
            }
        return parsed
    finally:
        if tmp_ppm is not None and tmp_ppm.exists():
            tmp_ppm.unlink(missing_ok=True)


def print_report(result: dict[str, Any], show_all_oam: bool = False) -> None:
    """Print a crisp, human-readable live GBA hardware probe report."""
    perf = result["perf"]
    hw = result["webfoot_hw_check"]
    disp = result["dispcnt"]
    oam = result["oam"]
    reads = result["reads"]

    hw_status = "PASS (real GBA hardware = 0x00000000)" if hw["pass"] else "FAIL (non-zero!)"
    bgs_str = ",".join(disp["enabled_bgs"]) if disp["enabled_bgs"] else "none"

    print("=== Headless GBA Hardware Oracle Report (libmgba / zero-GUI) ===")
    print(f"ROM        : {result['rom']}")
    print(f"Save       : {result['save'] or '(none)'}")
    print(f"Keys       : {result['keys']}")
    print(
        f"Perf       : {perf['frames']} frames in {perf['oracle_ms']:.2f} ms "
        f"({perf['oracle_fps']:.1f} FPS) | total wall {perf['wall_ms']:.2f} ms"
    )
    print("")
    print("--- Live IWRAM / Hardware Registers ---")
    print(f"Webfoot HW : {hw['addr']} = {hw['value']}  [{hw_status}]")
    print(
        f"DISPCNT    : {disp['raw']}  "
        f"(Mode {disp['bg_mode']} | BGs: {bgs_str} | "
        f"OBJ: {'ON' if disp['obj_enabled'] else 'OFF'} {disp['obj_mapping']}"
        f"{' | FORCED_BLANK' if disp['forced_blank'] else ''})"
    )
    if f"0x{REG_DISPSTAT_ADDR:08X}" in reads:
        print(f"DISPSTAT   : 0x{REG_DISPSTAT_ADDR:08X} = {reads[f'0x{REG_DISPSTAT_ADDR:08X}']}")
    if f"0x{REG_KEYINPUT_ADDR:08X}" in reads:
        print(f"KEYINPUT   : 0x{REG_KEYINPUT_ADDR:08X} = {reads[f'0x{REG_KEYINPUT_ADDR:08X}']}")

    builtin = {
        f"0x{WEBFOOT_HW_CHECK_ADDR:08X}",
        f"0x{REG_DISPCNT_ADDR:08X}",
        f"0x{REG_DISPSTAT_ADDR:08X}",
        f"0x{REG_KEYINPUT_ADDR:08X}",
    }
    extra_reads = [(k, v) for k, v in reads.items() if k not in builtin]
    if extra_reads:
        print("--- Extra Memory Probes ---")
        for addr, val in extra_reads:
            print(f"  {addr} = {val}")

    print("")
    print("--- Live OAM Sprites (0x07000000) ---")
    print(f"Active OAM : {oam['active']} / {oam['total']} (OBJ={oam['obj']})")
    entries = oam["entries"]
    limit = len(entries) if show_all_oam else min(len(entries), 8)
    for e in entries[:limit]:
        print(
            f"  OAM[{e['index']:3d}] pos=({e['x']:4d},{e['y']:4d}) "
            f"size={e['w']:2d}x{e['h']:<2d} tile={e['tile']} "
            f"prio={e['prio']} pal={e['pal']:2d} mode={e['mode']}"
        )
    if len(entries) > limit:
        print(f"  ... ({len(entries) - limit} more sprites; pass --show-oam to list all)")

    if "png" in result:
        png = result["png"]
        print("")
        print(
            f"Framebuffer: {png['path']} ({png['width']}x{png['height']} PNG via {png['encoder']})"
        )


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="1:1 Headless GBA hardware memory & OAM prober via ./tools/gba_oracle."
    )
    parser.add_argument(
        "--rom",
        type=Path,
        default=DEFAULT_ROM,
        help=f"GBA ROM path (default: {DEFAULT_ROM})",
    )
    parser.add_argument(
        "--save",
        type=Path,
        default=None,
        help="Optional .eep save file (e.g. qa_bugs/saves/BUG-0009.eep)",
    )
    parser.add_argument(
        "--frames",
        type=int,
        default=1000,
        help="Number of frames to step headlessly (default: 1000; title->Slot 0 completes by ~950)",
    )
    parser.add_argument(
        "--slot",
        type=int,
        default=0,
        choices=[0, 1, 2],
        help="Save slot index for auto-navigation (default: 0)",
    )
    parser.add_argument(
        "--keys",
        type=str,
        default="",
        help="Additional or override frame-range key spec (e.g. 960-980:RIGHT)",
    )
    parser.add_argument(
        "--no-auto-nav",
        action="store_true",
        help="Disable automatic Title -> Single Player -> Slot N key navigation",
    )
    parser.add_argument(
        "--read32",
        action="append",
        default=[],
        help="Extra 32-bit hex address to read after stepping (repeatable)",
    )
    parser.add_argument(
        "--read16",
        action="append",
        default=[],
        help="Extra 16-bit hex address to read after stepping (repeatable)",
    )
    parser.add_argument(
        "--read8",
        action="append",
        default=[],
        help="Extra 8-bit hex address to read after stepping (repeatable)",
    )
    parser.add_argument(
        "--out-png",
        type=Path,
        default=None,
        help="Optional output path for 240x160 PNG framebuffer dump",
    )
    parser.add_argument(
        "--show-oam",
        action="store_true",
        help="Print every active on-screen OAM entry instead of truncating to 8",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit machine-readable JSON instead of the formatted report",
    )
    parser.add_argument(
        "--oracle",
        type=Path,
        default=DEFAULT_ORACLE,
        help=f"Path to headless gba_oracle binary (default: {DEFAULT_ORACLE})",
    )
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)

    key_parts: list[str] = []
    if not args.no_auto_nav:
        auto_keys = build_auto_nav_keys(args.frames, slot=args.slot)
        if auto_keys:
            key_parts.append(auto_keys)
    if args.keys:
        key_parts.append(args.keys.strip())
    combined_keys = ",".join(part for part in key_parts if part)

    try:
        result = run_probe(
            oracle_bin=args.oracle,
            rom_path=args.rom,
            save_path=args.save,
            frames=args.frames,
            keys=combined_keys,
            read32=args.read32,
            read16=args.read16,
            read8=args.read8,
            out_png=args.out_png,
        )
    except Exception as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1

    if args.json:
        print(json.dumps(result, indent=2))
    else:
        print_report(result, show_all_oam=args.show_oam)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
