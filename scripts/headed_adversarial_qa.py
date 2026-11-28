#!/usr/bin/env python3
"""Headed Adversarial E2E QA Harness for Buu's Fury PC Widescreen Remaster.

Drives the live macOS `buus-fury-pc` window (or `buus-sim --headless`) via
`--qa-control 127.0.0.1:7891` against `/Users/fource/Games/buus-fury/assets`, exercising:
  1. Boot & Title -> Snake Way (1, 1, 1) transition (60 FPS, non-black frames)
  2. Yemma's Office (1, 3, 1) live frame capture
  3. Pikkon Tournament (1, 20, 1) stationary R Super Saiyan toggle + Phase 2 in-ring check
  4. 300-frame adversarial input chaos (rapid L/R/A/B/Start/Select/F9)
  5. Contact sheet stitching -> dist/qa_contact_sheet.png via `uv run --with pillow python`
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_ASSETS = Path("/Users/fource/Games/buus-fury/assets")
DEFAULT_TARGET_DIR = Path("/tmp/logmmo-qa-target")
DEFAULT_ADDR = "127.0.0.1:7891"
DEFAULT_OUT_DIR = Path("/tmp/buus_headed_adv_qa")
DEFAULT_SHEET = ROOT / "dist" / "qa_contact_sheet.png"

# Pikkon's tournament ring playable interior bounds on map (1, 20, 1) [449 x 577].
# Pre-fix Pikkon boss defaulted to (456, 544) outside the ring.
PIKKON_RING_X = (220, 425)
PIKKON_RING_Y = (260, 470)
OUTSIDE_RING_POS = (456, 544)


@dataclass
class CheckResult:
    name: str
    passed: bool
    detail: str
    screenshot: str | None = None


class QaClient:
    """Line-delimited JSON TCP client for `--qa-control`."""

    def __init__(self, addr: str, timeout: float = 20.0) -> None:
        host, port_str = addr.rsplit(":", 1)
        self.addr = addr
        self.host = host
        self.port = int(port_str)
        self.timeout = timeout

    def send(self, line: str, retries: int = 8) -> dict[str, Any]:
        last_err: Exception | None = None
        for _ in range(retries):
            try:
                with socket.create_connection((self.host, self.port), timeout=self.timeout) as sock:
                    sock.sendall((line.rstrip("\n") + "\n").encode("utf-8"))
                    buf = b""
                    while not buf.endswith(b"\n"):
                        chunk = sock.recv(65536)
                        if not chunk:
                            break
                        buf += chunk
                if not buf.strip():
                    raise RuntimeError(f"Empty reply from {self.addr} for '{line}'")
                return json.loads(buf.decode("utf-8"))
            except Exception as exc:
                last_err = exc
                time.sleep(0.15)
        raise RuntimeError(f"qa-control command '{line}' failed on {self.addr}: {last_err}")

    def state(self) -> dict[str, Any]:
        return self.send("state")

    def warp(self, group: int, area: int, selector: int, x: int, y: int) -> dict[str, Any]:
        return self.send(f"warp {group} {area} {selector} {x} {y}")

    def press(self, button: str, frames: int = 2) -> dict[str, Any]:
        return self.send(f"press {button} {frames}")

    def wait(self, frames: int = 4) -> dict[str, Any]:
        return self.send(f"wait {frames}")

    def run_pkg(self, pkg_id: int) -> dict[str, Any]:
        return self.send(f"run_pkg {pkg_id}")

    def set_enemy_hp(self, hp_units: int) -> dict[str, Any]:
        return self.send(f"set_enemy_hp {hp_units}")

    def screenshot(self, path: Path) -> dict[str, Any]:
        path.parent.mkdir(parents=True, exist_ok=True)
        return self.send(f"screenshot {path}")

    def quit(self) -> dict[str, Any]:
        return self.send("quit", retries=2)


def analyze_png(path: Path) -> tuple[int, int, float, float]:
    """Returns `(width, height, pure_black_ratio, mean_luma)` for an RGBA PNG."""
    raw = path.read_bytes()
    pos = 8
    w = h = 0
    idat = bytearray()
    while pos < len(raw):
        ln, kind = struct.unpack_from(">I4s", raw, pos)
        chunk = raw[pos + 8 : pos + 8 + ln]
        pos += 12 + ln
        if kind == b"IHDR":
            w, h = struct.unpack_from(">II", chunk, 0)
        elif kind == b"IDAT":
            idat.extend(chunk)
    decomp = zlib.decompress(bytes(idat))
    stride = 1 + w * 4
    black = 0
    luma_sum = 0.0
    total = max(w * h, 1)
    for y in range(h):
        row = decomp[y * stride + 1 : (y + 1) * stride]
        for x in range(0, w * 4, 4):
            r, g, b = row[x], row[x + 1], row[x + 2]
            if r <= 2 and g <= 2 and b <= 2:
                black += 1
            luma_sum += 0.2126 * r + 0.7152 * g + 0.0722 * b
    return (w, h, black / total, luma_sum / total)


def resolve_rustc_libdir() -> str:
    return subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip()


def resolve_binary(explicit_bin: Path | None, target_dir: Path, use_sim: bool) -> Path:
    bin_name = "buus-sim" if use_sim else "buus-fury-pc"
    if explicit_bin is not None:
        if not explicit_bin.is_file():
            raise FileNotFoundError(f"Explicit binary not found: {explicit_bin}")
        return explicit_bin

    for profile in ("debug", "release"):
        cand = target_dir / profile / bin_name
        if cand.is_file():
            return cand

    print(f"[build] Building {bin_name} in isolated CARGO_TARGET_DIR={target_dir} ...")
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target_dir)
    env["CARGO_PROFILE_DEV_DEBUG"] = "0"
    subprocess.run(
        [
            "cargo",
            "build",
            "-p",
            "buus-fury-pc",
            "--bin",
            bin_name,
            "--features",
            "dev-fast",
        ],
        cwd=str(ROOT),
        env=env,
        check=True,
    )
    built = target_dir / "debug" / bin_name
    if not built.is_file():
        raise FileNotFoundError(f"Expected built binary missing at {built}")
    return built


def wait_for_ready(qa: QaClient, proc: subprocess.Popen[str], timeout_s: float = 25.0) -> dict[str, Any]:
    deadline = time.monotonic() + timeout_s
    last_err: Exception | None = None
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"Target exited prematurely with code {proc.returncode}")
        try:
            st = qa.send("state", retries=1)
            if st.get("ok"):
                return st
        except Exception as exc:
            last_err = exc
        time.sleep(0.2)
    raise RuntimeError(f"Timed out waiting for --qa-control {qa.addr}: {last_err}")


def ensure_menu_top_selected(qa: QaClient) -> dict[str, Any]:
    """Ensures `Menus` is not stuck on Options/Multiplayer and has item 0 selected."""
    st = qa.state()
    for _ in range(10):
        if st.get("screen") != "Menus":
            return st
        ms = st.get("menu_screen")
        sel = st.get("menu_selected")
        if ms == "Options":
            qa.press("b", 2)
            qa.wait(3)
        elif sel not in (None, 0):
            qa.press("up", 2)
            qa.wait(3)
        else:
            return st
        st = qa.state()
    return st


def advance_cutscene_to_field(qa: QaClient, max_steps: int = 800) -> dict[str, Any]:
    """Pulses A through Title/Menus/SaveSelect/Cutscenes until `Screen::Field` resumes."""
    st = qa.state()
    for _ in range(max_steps):
        scr = st.get("screen")
        if scr == "Field":
            return st
        if scr == "Menus":
            st = ensure_menu_top_selected(qa)
            if st.get("screen") == "Field":
                return st
        qa.press("a", 2)
        qa.wait(4)
        st = qa.state()
    return st


def ensure_field_screen(qa: QaClient, max_attempts: int = 12) -> dict[str, Any]:
    st = qa.state()
    for _ in range(max_attempts):
        if st.get("screen") == "Field":
            return st
        for btn in ("start", "b", "a"):
            qa.press(btn, 2)
            qa.wait(4)
            st = qa.state()
            if st.get("screen") == "Field":
                return st
    return st


def find_pikkon(state: dict[str, Any]) -> dict[str, Any] | None:
    for enemy in state.get("enemies", []):
        if enemy.get("profile") == 214:
            return enemy
    return None


def in_pikkon_ring(pixels: list[int]) -> bool:
    if len(pixels) != 2:
        return False
    x, y = pixels
    return (
        tuple(pixels) != OUTSIDE_RING_POS
        and PIKKON_RING_X[0] <= x <= PIKKON_RING_X[1]
        and PIKKON_RING_Y[0] <= y <= PIKKON_RING_Y[1]
    )


def steer_and_attack_pikkon(qa: QaClient, target_px: list[int]) -> None:
    """Moves Goku adjacent to Pikkon and fires melee + Ki attacks."""
    st = qa.state()
    gx, gy = st.get("player_pixels", [0, 0])
    tx, ty = target_px
    dx = tx - gx
    dy = ty - gy

    # Move along dominant delta first so Goku closes in without overshooting (~1.375 px/frame).
    if abs(dy) > 10:
        btn_y = "down" if dy > 0 else "up"
        frames_y = max(2, min(40, int(abs(dy) / 1.35)))
        qa.press(btn_y, frames_y)
        qa.wait(2)
    if abs(dx) > 14:
        btn_x = "right" if dx > 0 else "left"
        frames_x = max(2, min(40, int((abs(dx) - 10) / 1.35)))
        qa.press(btn_x, frames_x)
        qa.wait(2)

    # Refresh relative offset and face Pikkon cleanly before punching/blasting.
    st = qa.state()
    gx, gy = st.get("player_pixels", [0, 0])
    pik = find_pikkon(st)
    if pik is not None:
        tx, ty = pik.get("pixels", [tx, ty])
    dx = tx - gx
    dy = ty - gy
    if abs(dx) >= abs(dy):
        face = "right" if dx >= 0 else "left"
    else:
        face = "down" if dy >= 0 else "up"
    qa.press(face, 2)
    qa.wait(1)
    qa.press("a", 3)
    qa.wait(4)
    qa.press("b", 3)
    qa.wait(8)


def stitch_contact_sheet(
    panels: list[tuple[str, Path, bool]],
    output_png: Path,
    fps_summary: str,
) -> None:
    """Stitches labeled screenshots into a 3x2 contact sheet via `uv run --with pillow python`."""
    output_png.parent.mkdir(parents=True, exist_ok=True)
    helper = r"""
import json, sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

spec = json.loads(sys.argv[1])
out_path = Path(sys.argv[2])
summary = sys.argv[3]

imgs = []
for item in spec:
    label, path_str, passed = item["label"], item["path"], item["passed"]
    im = Image.open(path_str).convert("RGBA")
    imgs.append((label, im, passed))

pw = max(im.width for _, im, _ in imgs)
ph = max(im.height for _, im, _ in imgs)
cols = 3
rows = (len(imgs) + cols - 1) // cols
pad, hdr_h, lbl_h = 18, 64, 34
cw = pad * (cols + 1) + pw * cols
ch = hdr_h + pad * (rows + 1) + (ph + lbl_h) * rows

canvas = Image.new("RGBA", (cw, ch), (12, 16, 26, 255))
draw = ImageDraw.Draw(canvas)
try:
    font_hdr = ImageFont.truetype("/System/Library/Fonts/Menlo.ttc", 20)
    font_sub = ImageFont.truetype("/System/Library/Fonts/Menlo.ttc", 13)
    font_lbl = ImageFont.truetype("/System/Library/Fonts/Menlo.ttc", 13)
except Exception:
    font_hdr = ImageFont.load_default()
    font_sub = ImageFont.load_default()
    font_lbl = ImageFont.load_default()

draw.rectangle([0, 0, cw, hdr_h], fill=(20, 29, 48, 255))
draw.line([(0, hdr_h - 1), (cw, hdr_h - 1)], fill=(96, 165, 250, 255), width=2)
draw.text((pad, 10), "BUU'S FURY HD REMASTER  |  HEADED ADVERSARIAL QA CONTACT SHEET", fill=(241, 245, 249, 255), font=font_hdr)
draw.text((pad, 38), summary, fill=(148, 197, 255, 255), font=font_sub)

for idx, (label, im, passed) in enumerate(imgs):
    r, c = divmod(idx, cols)
    x0 = pad + c * (pw + pad)
    y0 = hdr_h + pad + r * (ph + lbl_h + pad)
    border = (34, 197, 94, 255) if passed else (239, 68, 68, 255)
    badge = "PASS" if passed else "FAIL"
    draw.rectangle([x0 - 2, y0 - 2, x0 + pw + 2, y0 + lbl_h + ph + 2], outline=border, width=2)
    draw.rectangle([x0, y0, x0 + pw, y0 + lbl_h], fill=(30, 41, 59, 255))
    draw.text((x0 + 8, y0 + 9), f"[{badge}] {label}", fill=(250, 204, 21, 255) if passed else (254, 202, 202, 255), font=font_lbl)
    ox = x0 + (pw - im.width) // 2
    oy = y0 + lbl_h + (ph - im.height) // 2
    canvas.paste(im, (ox, oy))

canvas.convert("RGB").save(out_path)
"""
    spec = [{"label": lbl, "path": str(p), "passed": ok} for lbl, p, ok in panels]
    subprocess.run(
        [
            "uv",
            "run",
            "--no-project",
            "--with",
            "pillow",
            "python",
            "-c",
            helper,
            json.dumps(spec),
            str(output_png),
            fps_summary,
        ],
        check=True,
    )


def run_qa(args: argparse.Namespace) -> int:
    if not args.assets.is_dir():
        raise FileNotFoundError(f"Assets directory not found: {args.assets}")

    bin_path = resolve_binary(args.bin, args.target_dir, args.sim)
    out_dir: Path = args.out_dir
    out_dir.mkdir(parents=True, exist_ok=True)
    log_path = out_dir / "game.log"

    subprocess.run(["pkill", "-f", "--", f"--qa-control {args.addr}"], check=False)

    temp_home = Path(tempfile.mkdtemp(prefix="buus_headed_qa_home_"))
    env = os.environ.copy()
    env["HOME"] = str(temp_home)
    deps_dir = bin_path.parent / "deps"
    rustc_lib = resolve_rustc_libdir()
    dyld_parts = [str(deps_dir), rustc_lib]
    if env.get("DYLD_LIBRARY_PATH"):
        dyld_parts.append(env["DYLD_LIBRARY_PATH"])
    env["DYLD_LIBRARY_PATH"] = ":".join(dyld_parts)

    cmd = [str(bin_path), "--assets", str(args.assets), "--qa-control", args.addr]
    if args.sim:
        cmd.append("--headless")
    if args.no_music:
        cmd.append("--no-music")

    print(f"[launch] {' '.join(cmd)} (isolated HOME={temp_home})")
    with log_path.open("w", encoding="utf-8") as log_file:
        proc = subprocess.Popen(
            cmd,
            cwd=str(ROOT),
            env=env,
            stdout=log_file,
            stderr=subprocess.STDOUT,
            text=True,
        )

    qa = QaClient(args.addr)
    checks: list[CheckResult] = []
    panels: list[tuple[str, Path, bool]] = []
    measured_fps = 0.0

    try:
        boot_st = wait_for_ready(qa, proc)
        qa.wait(6)
        boot_st = ensure_menu_top_selected(qa)
        p_title = out_dir / "01_title_boot.png"
        qa.screenshot(p_title)
        tw, th, tblk, tluma = analyze_png(p_title)
        title_ok = (
            boot_st.get("screen") in ("Menus", "SaveSelect")
            and boot_st.get("menu_screen") != "Options"
            and tblk < 0.80
            and tluma > 10.0
        )
        checks.append(
            CheckResult(
                "boot_title",
                title_ok,
                f"screen={boot_st.get('screen')} {tw}x{th} black={tblk:.1%} luma={tluma:.1f}",
                str(p_title),
            )
        )
        panels.append(("1. Boot Title", p_title, title_ok))

        # 1. Boot & Title -> Snake Way (1, 1, 1) + 60 FPS check
        st_field = advance_cutscene_to_field(qa, max_steps=800)
        qa.wait(10)
        st_field = qa.state()

        t_start = time.monotonic()
        ticks_before = int(st_field.get("sim_ticks", 0))
        qa.wait(120)
        st_after_wait = qa.state()
        dt = max(time.monotonic() - t_start, 1e-4)
        ticks_after = int(st_after_wait.get("sim_ticks", 0))
        delta_ticks = ticks_after - ticks_before
        measured_fps = delta_ticks / dt

        p_snake = out_dir / "02_snake_way.png"
        qa.screenshot(p_snake)
        sw, sh, sblk, sluma = analyze_png(p_snake)
        snake_ok = (
            st_after_wait.get("screen") == "Field"
            and st_after_wait.get("map") == [1, 1, 1]
            and st_after_wait.get("bg_visible_mask") == 15
            and sblk < 0.15
            and sluma > 25.0
            and delta_ticks >= 120
            and 45.0 <= measured_fps <= 75.0
        )
        checks.append(
            CheckResult(
                "snake_way_60fps",
                snake_ok,
                (
                    f"screen={st_after_wait.get('screen')} map={st_after_wait.get('map')} "
                    f"bg_mask={st_after_wait.get('bg_visible_mask')} {sw}x{sh} "
                    f"black={sblk:.1%} luma={sluma:.1f} fps={measured_fps:.1f} ({delta_ticks}t/{dt:.2f}s)"
                ),
                str(p_snake),
            )
        )
        panels.append((f"2. Snake Way (1,1,1) {measured_fps:.0f}fps", p_snake, snake_ok))

        # 2. Yemma's Office (1, 3, 1) live frame capture
        qa.warp(1, 3, 1, 200, 350)
        qa.wait(10)
        st_yemma = qa.state()
        p_yemma = out_dir / "03_yemma_office.png"
        qa.screenshot(p_yemma)
        yw, yh, yblk, yluma = analyze_png(p_yemma)
        yemma_ok = (
            st_yemma.get("screen") == "Field"
            and st_yemma.get("map") == [1, 3, 1]
            and st_yemma.get("bg_visible_mask", 0) != 0
            and yblk < 0.65
            and yluma > 15.0
        )
        checks.append(
            CheckResult(
                "yemma_office_live",
                yemma_ok,
                (
                    f"screen={st_yemma.get('screen')} map={st_yemma.get('map')} "
                    f"pos={st_yemma.get('player_pixels')} bg_mask={st_yemma.get('bg_visible_mask')} "
                    f"{yw}x{yh} black={yblk:.1%} luma={yluma:.1f}"
                ),
                str(p_yemma),
            )
        )
        panels.append(("3. Yemma's Office (1,3,1)", p_yemma, yemma_ok))

        # 3. Pikkon Tournament (1, 20, 1): PKG 101 (Phase 1) -> defeat -> PKG 102 (unlocks SSJ + Phase 2 in-ring)
        qa.run_pkg(101)
        st_tourney = advance_cutscene_to_field(qa, max_steps=500)
        qa.wait(10)
        st_tourney = qa.state()

        pik_p1 = find_pikkon(st_tourney)
        p1_in_ring = pik_p1 is not None and in_pikkon_ring(pik_p1.get("pixels", []))
        p1_hp_before = pik_p1.get("hp", 0) if pik_p1 else 0
        p1_hp_after = p1_hp_before

        # Fight Pikkon Phase 1 live so real damage registers before transitioning to Phase 2.
        if pik_p1 is not None:
            for _ in range(5):
                st_cur = qa.state()
                if st_cur.get("screen") != "Field":
                    break
                cur_pik = find_pikkon(st_cur)
                if cur_pik is None or cur_pik.get("placement") == 8:
                    break
                steer_and_attack_pikkon(qa, cur_pik["pixels"])
                st_post = qa.state()
                post_pik = find_pikkon(st_post)
                if post_pik is not None and post_pik.get("placement") == 7:
                    p1_hp_after = post_pik.get("hp", p1_hp_after)
                    if p1_hp_after < p1_hp_before:
                        break

        # Deliver finishing hit on Phase 1 -> triggers defeat package PKG 102 (unlocks SSJ 20 + spawns Phase 2 [8]).
        st_pre_finish = qa.state()
        if st_pre_finish.get("screen") == "Field":
            cur_pik = find_pikkon(st_pre_finish)
            if cur_pik is not None and cur_pik.get("placement") == 7:
                qa.set_enemy_hp(1)
                for _ in range(8):
                    st_try = qa.state()
                    if st_try.get("screen") != "Field":
                        break
                    cur_pik = find_pikkon(st_try)
                    if cur_pik is None or cur_pik.get("placement") == 8:
                        break
                    steer_and_attack_pikkon(qa, cur_pik["pixels"])

        st_phase2 = advance_cutscene_to_field(qa, max_steps=300)
        qa.wait(10)
        st_phase2 = qa.state()
        pik_p2 = find_pikkon(st_phase2)
        p_phase2 = out_dir / "04_pikkon_phase2_in_ring.png"
        qa.screenshot(p_phase2)
        _, _, p2_blk, p2_luma = analyze_png(p_phase2)

        phase2_in_ring_ok = (
            st_phase2.get("screen") == "Field"
            and st_phase2.get("map") == [1, 20, 1]
            and p1_in_ring
            and p1_hp_after < p1_hp_before
            and pik_p2 is not None
            and pik_p2.get("placement") == 8
            and pik_p2.get("hp", 0) > 0
            and in_pikkon_ring(pik_p2.get("pixels", []))
            and p2_blk < 0.20
            and p2_luma > 25.0
        )
        checks.append(
            CheckResult(
                "pikkon_phase2_in_ring",
                phase2_in_ring_ok,
                (
                    f"p1_in_ring={p1_in_ring} p1_hp={p1_hp_before}->{p1_hp_after} "
                    f"p2={pik_p2} in_ring={in_pikkon_ring(pik_p2.get('pixels', [])) if pik_p2 else False} "
                    f"techs={st_phase2.get('techniques')} black={p2_blk:.1%} luma={p2_luma:.1f}"
                ),
                str(p_phase2),
            )
        )
        panels.append(("4. Pikkon Phase 2 In-Ring", p_phase2, phase2_in_ring_ok))

        # Stationary R Super Saiyan toggle check (now unlocked by PKG 102 with Pikkon Phase 2 active!)
        pos_before_r = st_phase2.get("player_pixels")
        form_before = st_phase2.get("transformation")
        ki_before = st_phase2.get("ki", [0, 0])[0]
        qa.press("r", 2)
        qa.wait(6)
        st_ssj_on = qa.state()
        p_ssj = out_dir / "05_pikkon_ssj_toggle.png"
        qa.screenshot(p_ssj)
        _, _, ssj_blk, ssj_luma = analyze_png(p_ssj)

        # Wait so SSJ Ki drain ticks (>= 20 frames), then revert with stationary R, then re-activate.
        qa.wait(22)
        st_ssj_drain = qa.state()
        qa.press("r", 2)
        qa.wait(6)
        st_ssj_off = qa.state()
        qa.press("r", 2)
        qa.wait(6)
        st_ssj_re = qa.state()

        ssj_toggle_ok = (
            st_phase2.get("screen") == "Field"
            and st_phase2.get("map") == [1, 20, 1]
            and 20 in st_phase2.get("techniques", [])
            and form_before is None
            and ki_before >= 10
            and st_ssj_on.get("player_pixels") == pos_before_r
            and st_ssj_on.get("transformation") == "SuperSaiyan"
            and st_ssj_drain.get("ki", [0, 0])[0] < ki_before
            and st_ssj_off.get("transformation") is None
            and st_ssj_re.get("transformation") == "SuperSaiyan"
            and ssj_blk < 0.20
            and ssj_luma > 25.0
        )
        checks.append(
            CheckResult(
                "pikkon_stationary_r_ssj",
                ssj_toggle_ok,
                (
                    f"screen={st_phase2.get('screen')} map={st_phase2.get('map')} "
                    f"techs={st_phase2.get('techniques')} pos={pos_before_r}->{st_ssj_on.get('player_pixels')} "
                    f"form={form_before}->{st_ssj_on.get('transformation')}->{st_ssj_off.get('transformation')}->{st_ssj_re.get('transformation')} "
                    f"ki={ki_before}->{st_ssj_drain.get('ki', [0, 0])[0]}"
                ),
                str(p_ssj),
            )
        )
        panels.append(("5. Pikkon (1,20,1) R SSJ", p_ssj, ssj_toggle_ok))

        # 4. 300-frame adversarial input chaos (rapid L/R/A/B/Start/Select/F9)
        chaos_seq = ["l", "r", "a", "b", "start", "select", "f9"]
        st_chaos_start = qa.state()
        chaos_ticks_start = int(st_chaos_start.get("sim_ticks", 0))
        chaos_t0 = time.monotonic()
        chaos_alive = True
        step_idx = 0
        while True:
            btn = chaos_seq[step_idx % len(chaos_seq)]
            qa.press(btn, 2)
            qa.wait(2)
            step_idx += 1
            if step_idx % 12 == 0:
                st_mid = qa.state()
                if not st_mid.get("ok"):
                    chaos_alive = False
                    break
                if int(st_mid.get("sim_ticks", 0)) - chaos_ticks_start >= 300:
                    break
            if proc.poll() is not None or step_idx > 250:
                break

        st_chaos_end = ensure_field_screen(qa, max_attempts=14)
        chaos_dt = max(time.monotonic() - chaos_t0, 1e-4)
        chaos_ticks = int(st_chaos_end.get("sim_ticks", 0)) - chaos_ticks_start
        p_chaos = out_dir / "06_post_chaos_recovery.png"
        qa.screenshot(p_chaos)
        cw, ch, cblk, cluma = analyze_png(p_chaos)
        px, py = st_chaos_end.get("player_pixels", [-999, -999])
        hp_cur, hp_max = st_chaos_end.get("hp", [0, 0])
        ki_cur, ki_max = st_chaos_end.get("ki", [0, 0])
        chaos_ok = (
            chaos_alive
            and proc.poll() is None
            and chaos_ticks >= 300
            and st_chaos_end.get("screen") == "Field"
            and -32 <= px <= 4096
            and -32 <= py <= 4096
            and 0 <= hp_cur <= hp_max
            and 0 <= ki_cur <= ki_max
            and st_chaos_end.get("bg_visible_mask", 0) != 0
            and cblk < 0.25
            and cluma > 20.0
        )
        checks.append(
            CheckResult(
                "chaos_300f_recovery",
                chaos_ok,
                (
                    f"ticks={chaos_ticks} dt={chaos_dt:.2f}s cmds={step_idx} "
                    f"screen={st_chaos_end.get('screen')} map={st_chaos_end.get('map')} "
                    f"pos=({px},{py}) hp={hp_cur}/{hp_max} ki={ki_cur}/{ki_max} "
                    f"{cw}x{ch} black={cblk:.1%} luma={cluma:.1f}"
                ),
                str(p_chaos),
            )
        )
        panels.append(("6. Post-300f Chaos Recovery", p_chaos, chaos_ok))

        qa.quit()
    finally:
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()
        shutil.rmtree(temp_home, ignore_errors=True)

    passed_n = sum(1 for c in checks if c.passed)
    total_n = len(checks)
    summary_line = f"{passed_n}/{total_n} CHECKS PASSED  |  Snake Way FPS: {measured_fps:.1f}  |  Bin: {bin_path.name}"
    if panels:
        stitch_contact_sheet(panels, args.contact_sheet, summary_line)

    report = {
        "binary": str(bin_path),
        "assets": str(args.assets),
        "contact_sheet": str(args.contact_sheet),
        "measured_fps": round(measured_fps, 2),
        "passed": passed_n,
        "total": total_n,
        "checks": [asdict(c) for c in checks],
    }
    report_path = out_dir / "qa_report.json"
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    print("\n=== HEADED ADVERSARIAL QA SUMMARY ===")
    for c in checks:
        tag = "PASS" if c.passed else "FAIL"
        print(f"  [{tag}] {c.name}: {c.detail}")
    print(f"  Contact sheet: {args.contact_sheet}")
    print(f"  JSON report:   {report_path}")

    return 0 if passed_n == total_n else 1


def main() -> None:
    parser = argparse.ArgumentParser(description="Headed Adversarial E2E QA Harness for Buu's Fury")
    parser.add_argument("--bin", type=Path, default=None, help="Path to buus-fury-pc or buus-sim binary")
    parser.add_argument("--sim", action="store_true", help="Drive buus-sim --headless instead of buus-fury-pc")
    parser.add_argument("--assets", type=Path, default=DEFAULT_ASSETS, help="Path to extracted game assets")
    parser.add_argument("--target-dir", type=Path, default=DEFAULT_TARGET_DIR, help="Isolated CARGO_TARGET_DIR")
    parser.add_argument("--addr", default=DEFAULT_ADDR, help="TCP address for --qa-control")
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT_DIR, help="Screenshot/log output directory")
    parser.add_argument("--contact-sheet", type=Path, default=DEFAULT_SHEET, help="Output contact sheet PNG")
    parser.add_argument("--no-music", action="store_true", help="Pass --no-music to buus-fury-pc")
    args = parser.parse_args()
    sys.exit(run_qa(args))


if __name__ == "__main__":
    main()
