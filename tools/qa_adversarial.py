#!/usr/bin/env python3
"""Adversarial Headed E2E Visual QA Runner for Buu's Fury PC Widescreen Remaster.

Drives the live Metal-rendered buus-fury-pc window via --qa-control, asserts runtime
invariants across 6 adversarial test suites:
  1. Real New Game -> Opening Cutscene -> Snake Way Field (bg_visible_mask, void ratio)
  2. Rapid Menu / Pause / Scouter Toggling (no softlock or stuck screen)
  3. Combat Spam (melee + Ki blast + movement + technique cycling)
  4. Repeated Map Transitions & Visual Void Audit (8 maps + ping-pong stress)
  5. Instant Transmission Edge Cases (mid-cast pause, rapid directional/tech spam)
  6. Chest / Drop Spam (rapid pickup interaction + pause/resume recovery)

Any newly discovered failure is automatically filed into qa_bugs/bugs.json (and
qa_bugs/BUGS.md) with reproducible telemetry and screenshot capture.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_GAME_BIN = ROOT / "buus-fury-pc"
QA_CTL = ROOT / "tools" / "qa_ctl.py"
QA_DIR = ROOT / "qa_bugs"
BUGS_JSON = QA_DIR / "bugs.json"
BUGS_MD = QA_DIR / "BUGS.md"
SHOTS_DIR = QA_DIR / "shots"
DEFAULT_ADDR = "127.0.0.1:7891"
DEFAULT_OUT_DIR = Path("/tmp/buus_adv_qa")


def qa(addr: str, *args: str, retries: int = 6) -> dict[str, Any]:
    last_err: Exception | None = None
    for _ in range(retries):
        try:
            time.sleep(0.05)
            out = subprocess.check_output(
                [sys.executable, str(QA_CTL), addr, *args],
                text=True,
                stderr=subprocess.STDOUT,
            ).strip()
            return json.loads(out)
        except Exception as exc:
            last_err = exc
            time.sleep(0.25)
    raise RuntimeError(f"qa {args} failed: {last_err}")


def png_black_ratio(path: Path | str) -> tuple[int, int, float]:
    """Computes fraction of pure-black (0,0,0) pixels in an RGBA PNG."""
    raw = Path(path).read_bytes()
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
    total = w * h
    for y in range(h):
        row = decomp[y * stride + 1 : (y + 1) * stride]
        for x in range(0, w * 4, 4):
            if row[x] == 0 and row[x + 1] == 0 and row[x + 2] == 0:
                black += 1
    return (w, h, black / max(total, 1))


def load_bug_store() -> dict[str, Any]:
    if not BUGS_JSON.exists():
        return {"next_id": 1, "bugs": []}
    return json.loads(BUGS_JSON.read_text(encoding="utf-8"))


def save_bug_store(store: dict[str, Any]) -> None:
    QA_DIR.mkdir(parents=True, exist_ok=True)
    BUGS_JSON.write_text(json.dumps(store, indent=2) + "\n", encoding="utf-8")
    abs_root = QA_DIR.resolve()
    open_bugs = [b for b in store["bugs"] if b.get("status") == "open"]
    fixed_bugs = [b for b in store["bugs"] if b.get("status") != "open"]
    lines = [
        "# Buu's Fury QA Bug Queue",
        "",
        "Generated automatically by the in-game `F2` Bug Reporter, `scripts/bugs.py`, and `tools/qa_adversarial.py`.",
        'Agents: run `uv run python scripts/bugs.py fix <BUG-ID> "<resolution>"` to clear an item live in-game.',
        "",
        f"## Open Bugs ({len(open_bugs)})",
        "",
    ]
    if not open_bugs:
        lines.append("_No open bugs._")
        lines.append("")
    else:
        for b in open_bugs:
            t = b.get("telemetry", {})
            m = t.get("map", [0, 0, 0])
            p = t.get("player_pixels", [0, 0])
            hp = t.get("hp", [0, 0])
            shot = abs_root / b.get("screenshot", "")
            lines.append(
                f"- [ ] **{b['id']}** `[{b['category']}]` Map `({m[0]},{m[1]},{m[2]})` @ `({p[0]},{p[1]})` "
                f"Tech `{t.get('active_technique', 0)}` HP `{hp[0]}/{hp[1]}`"
            )
            lines.append(f"  - Note: {b.get('note', '')}")
            if b.get("screenshot"):
                lines.append(f"  - Screenshot: [{b.get('screenshot', '')}](file://{shot})")
        lines.append("")
    lines.append(f"## Fixed / Cleared ({len(fixed_bugs)})")
    lines.append("")
    if not fixed_bugs:
        lines.append("_No cleared bugs yet._")
    else:
        for b in fixed_bugs:
            res = b.get("resolution") or "Fixed"
            lines.append(f"- [x] **{b['id']}** `[{b['category']}]` {b.get('note', '')} -> _{res}_")
    BUGS_MD.write_text("\n".join(lines) + "\n", encoding="utf-8")


def file_bug_to_store(
    note: str,
    state: dict[str, Any] | None,
    screenshot_src: Path | None,
    category: str = "ADVERSARIAL_QA",
) -> str | None:
    """Files a new open bug into qa_bugs/bugs.json unless an identical open bug already exists."""
    store = load_bug_store()
    for existing in store.get("bugs", []):
        if existing.get("status") == "open" and existing.get("note") == note:
            return None

    bug_num = int(store.get("next_id", len(store.get("bugs", [])) + 1))
    bug_id = f"BUG-{bug_num:04d}"
    store["next_id"] = bug_num + 1

    shot_rel = ""
    if screenshot_src and screenshot_src.exists():
        SHOTS_DIR.mkdir(parents=True, exist_ok=True)
        dest = SHOTS_DIR / f"{bug_id}.png"
        shutil.copy2(screenshot_src, dest)
        shot_rel = f"shots/{bug_id}.png"

    st = state or {}
    telemetry = {
        "screen": st.get("screen", "Unknown"),
        "map": st.get("map", [0, 0, 0]),
        "player_pixels": st.get("player_pixels", [0, 0]),
        "hp": st.get("hp", [0, 0]),
        "ki": st.get("ki", [0, 0]),
        "active_technique": st.get("active_technique", 0),
        "zenie": st.get("zenie", 0),
        "player_pose": st.get("player_pose", [0, 0]),
        "object_count": st.get("object_count", 0),
        "enemy_count": st.get("enemy_count", 0),
        "duplicate_spawns": st.get("duplicate_spawns", 0),
        "bg_visible_mask": st.get("bg_visible_mask", 0),
        "viewport": st.get("viewport", [0, 0]),
        "map_layers": st.get("map_layers", []),
    }

    store.setdefault("bugs", []).append(
        {
            "id": bug_id,
            "status": "open",
            "category": category,
            "note": note,
            "screenshot": shot_rel,
            "telemetry": telemetry,
            "created_at": int(time.time()),
        }
    )
    save_bug_store(store)
    return bug_id


def record_failure(
    failures: list[dict[str, Any]],
    suite: str,
    message: str,
    state: dict[str, Any] | None = None,
    screenshot: Path | None = None,
) -> None:
    failures.append(
        {
            "suite": suite,
            "note": f"[{suite}] {message}",
            "state": state,
            "screenshot": screenshot,
        }
    )


def ensure_field_screen(addr: str, max_attempts: int = 8) -> dict[str, Any]:
    """Dismisses Pause/Menu/Scouter overlays if open and returns live state."""
    st = qa(addr, "state")
    for _ in range(max_attempts):
        if st.get("screen") == "Field":
            return st
        qa(addr, "press", "b", "2")
        qa(addr, "wait", "4")
        st = qa(addr, "state")
        if st.get("screen") == "Field":
            return st
        qa(addr, "press", "start", "2")
        qa(addr, "wait", "4")
        st = qa(addr, "state")
    return st


def run_adversarial_suite(
    game_bin: Path,
    addr: str,
    out_dir: Path,
    file_bugs: bool = True,
) -> int:
    if not game_bin.exists():
        print(f"ERROR: Game binary not found at {game_bin}", file=sys.stderr)
        return 2

    out_dir.mkdir(parents=True, exist_ok=True)
    subprocess.run(["pkill", "-f", f"buus-fury-pc --qa-control {addr}"], check=False)

    log_path = out_dir / "game.log"
    with log_path.open("w", encoding="utf-8") as log_file:
        proc = subprocess.Popen(
            [str(game_bin), "--qa-control", addr],
            cwd=str(game_bin.parent),
            stdout=log_file,
            stderr=subprocess.STDOUT,
        )

    failures: list[dict[str, Any]] = []
    try:
        time.sleep(3.5)
        st = qa(addr, "state")
        print("[1] Boot state:", st)

        # ------------------------------------------------------------------
        # Suite 1: Real New Game -> Opening Cutscene -> Snake Way Field
        # ------------------------------------------------------------------
        for _ in range(80):
            st = qa(addr, "state")
            if st.get("screen") == "Field":
                break
            qa(addr, "press", "a", "2")
            qa(addr, "wait", "5")
        st = qa(addr, "state")
        print("[2] Post-Opening Field:", st)
        p1 = out_dir / "01_newgame_snakeway.png"
        qa(addr, "screenshot", str(p1))
        w, h, blk = png_black_ratio(p1)
        print(f"    01_newgame_snakeway: {w}x{h}, black={blk:.1%}, bg_mask={st.get('bg_visible_mask')}")
        if st.get("screen") != "Field" or st.get("map") != [1, 1, 1]:
            record_failure(failures, "new_game", f"New Game did not reach Snake Way Field: {st}", st, p1)
        if st.get("bg_visible_mask") != 15:
            record_failure(
                failures,
                "new_game",
                f"Snake Way bg_visible_mask={st.get('bg_visible_mask')} (expected 15)",
                st,
                p1,
            )
        if blk > 0.15:
            record_failure(failures, "new_game", f"Snake Way black void too high: {blk:.1%}", st, p1)

        # ------------------------------------------------------------------
        # Suite 2: Rapid Menu / Pause / Scouter Toggling
        # ------------------------------------------------------------------
        print("[3] Adversarial Suite: Rapid Menu / Pause / Scouter Toggling...")
        for cycle in range(5):
            qa(addr, "press", "start", "2")
            qa(addr, "wait", "3")
            qa(addr, "press", "r", "2")
            qa(addr, "wait", "2")
            qa(addr, "press", "l", "2")
            qa(addr, "wait", "2")
            qa(addr, "press", "select", "2")
            qa(addr, "wait", "2")
            qa(addr, "press", "start", "2")
            qa(addr, "wait", "3")
        st_menu = ensure_field_screen(addr)
        p_menu = out_dir / "02_after_menu_toggle.png"
        qa(addr, "screenshot", str(p_menu))
        _, _, blk_menu = png_black_ratio(p_menu)
        print(f"    After rapid menu/scouter toggle: screen={st_menu.get('screen')}, black={blk_menu:.1%}")
        if st_menu.get("screen") != "Field":
            record_failure(
                failures,
                "menu_toggle",
                f"Softlock after rapid menu/pause/scouter toggling: screen={st_menu.get('screen')}",
                st_menu,
                p_menu,
            )
        if blk_menu > 0.25:
            record_failure(
                failures,
                "menu_toggle",
                f"Excessive black screen after menu toggle ({blk_menu:.1%})",
                st_menu,
                p_menu,
            )

        # ------------------------------------------------------------------
        # Suite 3: Combat Spam (Walk + Melee + Ki Blast + Technique Cycle)
        # ------------------------------------------------------------------
        print("[4] Adversarial Suite: Combat Spam (Melee + Ki Blast + Tech Cycle)...")
        x0 = st_menu["player_pixels"][0]
        ki0 = st_menu["ki"][0]
        qa(addr, "press", "right", "18")
        st_walk = qa(addr, "state")
        dx = st_walk["player_pixels"][0] - x0
        print(f"    Walk right 18f: dx={dx}px")
        if dx <= 5:
            p_walk = out_dir / "03_walk_fail.png"
            qa(addr, "screenshot", str(p_walk))
            record_failure(failures, "combat_spam", f"Goku failed to walk right on Snake Way (dx={dx})", st_walk, p_walk)

        qa(addr, "press", "b", "2")
        qa(addr, "wait", "4")
        st_ki = qa(addr, "state")
        p2 = out_dir / "03_snakeway_ki.png"
        qa(addr, "screenshot", str(p2))
        print(f"    Ki blast: ki {ki0} -> {st_ki['ki'][0]}")
        if st_ki["ki"][0] >= ki0:
            record_failure(
                failures,
                "combat_spam",
                f"Ki blast did not consume Ki ({ki0} -> {st_ki['ki'][0]})",
                st_ki,
                p2,
            )

        # Rapid melee/blast/tech spam
        for btn in ("a", "a", "b", "l", "a", "b", "r", "a", "b"):
            qa(addr, "press", btn, "2")
            qa(addr, "wait", "2")
        st_combat = ensure_field_screen(addr)
        hp_cur, hp_max = st_combat.get("hp", [0, 0])
        ki_cur, ki_max = st_combat.get("ki", [0, 0])
        if hp_cur < 0 or hp_cur > hp_max or ki_cur < 0 or ki_cur > ki_max:
            p_cb = out_dir / "03_combat_corrupt.png"
            qa(addr, "screenshot", str(p_cb))
            record_failure(
                failures,
                "combat_spam",
                f"Invalid HP/Ki bounds after combat spam: hp={hp_cur}/{hp_max}, ki={ki_cur}/{ki_max}",
                st_combat,
                p_cb,
            )

        # ------------------------------------------------------------------
        # Suite 4: Repeated Map Transitions & Visual Void Audit
        # ------------------------------------------------------------------
        print("[5] Adversarial Suite: Repeated Map Transitions & Visual Void Audit...")
        stops = [
            ("04_snakehead", 1, 2, 1, 200, 156, 0.10),
            ("05_yemma_office", 1, 3, 1, 200, 340, 0.45),
            ("06_yemma_outside", 1, 4, 1, 200, 280, 0.10),
            ("07_grandkai_car", 1, 10, 1, 360, 180, 0.10),
            ("08_woods", 1, 11, 1, 200, 200, 0.10),
            ("09_cave_mouth", 1, 12, 1, 160, 200, 0.45),
            ("10_west_city", 3, 1, 1, 200, 160, 0.20),
        ]
        for name, g, a, s, x, y, max_blk in stops:
            qa(addr, "warp", str(g), str(a), str(s), str(x), str(y))
            qa(addr, "wait", "4")
            stm = qa(addr, "state")
            out_png = out_dir / f"{name}.png"
            qa(addr, "screenshot", str(out_png))
            mw, mh, mblk = png_black_ratio(out_png)
            print(f"    {name} ({g},{a},{s}): {mw}x{mh}, black={mblk:.1%}, bg_mask={stm.get('bg_visible_mask')}")
            if stm.get("map") != [g, a, s]:
                record_failure(
                    failures,
                    "map_transition",
                    f"{name} warp mismatch: got {stm.get('map')}, expected [{g},{a},{s}]",
                    stm,
                    out_png,
                )
            if mblk > max_blk:
                record_failure(
                    failures,
                    "map_transition",
                    f"{name} black ratio {mblk:.1%} > {max_blk:.1%}",
                    stm,
                    out_png,
                )

        # Ping-pong repeated transition stress (Grand Kai's Woods <-> Cave Mouth)
        for i in range(3):
            qa(addr, "warp", "1", "11", "1", "200", "200")
            qa(addr, "wait", "3")
            qa(addr, "warp", "1", "12", "1", "160", "200")
            qa(addr, "wait", "3")
        st_pp = qa(addr, "state")
        if st_pp.get("screen") != "Field" or st_pp.get("map") != [1, 12, 1]:
            p_pp = out_dir / "11_pingpong_fail.png"
            qa(addr, "screenshot", str(p_pp))
            record_failure(
                failures,
                "map_transition",
                f"Ping-pong transition failed: screen={st_pp.get('screen')} map={st_pp.get('map')}",
                st_pp,
                p_pp,
            )

        # ------------------------------------------------------------------
        # Suite 5: Instant Transmission Edge Cases
        # ------------------------------------------------------------------
        print("[6] Adversarial Suite: Instant Transmission Edge Cases...")
        qa(addr, "warp", "3", "1", "1", "200", "160")
        qa(addr, "wait", "4")
        # Cycle through techniques, attempt B cast + immediate pause + resume
        for _ in range(4):
            qa(addr, "press", "r", "2")
            qa(addr, "wait", "2")
            qa(addr, "press", "b", "3")
            qa(addr, "press", "start", "2")
            qa(addr, "wait", "3")
            qa(addr, "press", "start", "2")
            qa(addr, "wait", "3")
        st_it = ensure_field_screen(addr)
        px, py = st_it.get("player_pixels", [0, 0])
        p_it = out_dir / "12_instant_transmission_edge.png"
        qa(addr, "screenshot", str(p_it))
        print(f"    Post-IT edge spam: screen={st_it.get('screen')}, pos=({px},{py})")
        if st_it.get("screen") != "Field":
            record_failure(
                failures,
                "instant_transmission",
                f"Softlock after Instant Transmission / pause edge case: screen={st_it.get('screen')}",
                st_it,
                p_it,
            )
        if px < -64 or py < -64 or px > 8192 or py > 8192:
            record_failure(
                failures,
                "instant_transmission",
                f"Out-of-bounds player coordinates after IT edge spam: ({px},{py})",
                st_it,
                p_it,
            )

        # ------------------------------------------------------------------
        # Suite 6: Chest / Drop Spam
        # ------------------------------------------------------------------
        print("[7] Adversarial Suite: Chest / Drop Spam...")
        qa(addr, "warp", "1", "11", "1", "424", "262")
        qa(addr, "wait", "4")
        for _ in range(6):
            qa(addr, "press", "a", "2")
            qa(addr, "wait", "3")
            qa(addr, "press", "up", "4")
            qa(addr, "press", "a", "2")
            qa(addr, "wait", "2")
        qa(addr, "press", "start", "2")
        qa(addr, "wait", "3")
        qa(addr, "press", "start", "2")
        qa(addr, "wait", "3")
        st_chest = ensure_field_screen(addr)
        p_chest = out_dir / "13_chest_drop_spam.png"
        qa(addr, "screenshot", str(p_chest))
        _, _, blk_chest = png_black_ratio(p_chest)
        print(f"    Post-chest/drop spam: screen={st_chest.get('screen')}, black={blk_chest:.1%}")
        if st_chest.get("screen") != "Field":
            record_failure(
                failures,
                "chest_drop_spam",
                f"Softlock after chest/drop interaction spam: screen={st_chest.get('screen')}",
                st_chest,
                p_chest,
            )
        if blk_chest > 0.20:
            record_failure(
                failures,
                "chest_drop_spam",
                f"High black void after chest/drop spam ({blk_chest:.1%})",
                st_chest,
                p_chest,
            )

        qa(addr, "quit")
    except Exception as exc:
        record_failure(failures, "runner_crash", f"Adversarial harness exception: {exc}", None, None)
    finally:
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()

    print("\n=== ADVERSARIAL QA SUMMARY ===")
    if failures:
        filed_ids: list[str] = []
        for f in failures:
            print("  FAIL:", f["note"])
            if file_bugs:
                bug_id = file_bug_to_store(f["note"], f.get("state"), f.get("screenshot"))
                if bug_id:
                    filed_ids.append(bug_id)
        if filed_ids:
            print(f"  Auto-filed {len(filed_ids)} new bug(s) into {BUGS_JSON}: {', '.join(filed_ids)}")
        elif file_bugs:
            print(f"  All failures already tracked as open bugs in {BUGS_JSON}.")
        return 1

    print("  ALL 6 ADVERSARIAL SUITES PASSED!")
    return 0


def main() -> None:
    parser = argparse.ArgumentParser(description="Adversarial Headed E2E QA Runner for Buu's Fury")
    parser.add_argument("--bin", type=Path, default=DEFAULT_GAME_BIN, help="Path to buus-fury-pc binary")
    parser.add_argument("--addr", default=DEFAULT_ADDR, help="TCP address for --qa-control")
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT_DIR, help="Output directory for screenshots/logs")
    parser.add_argument(
        "--no-file-bugs",
        action="store_true",
        help="Do not auto-file newly discovered failures into qa_bugs/bugs.json",
    )
    args = parser.parse_args()
    rc = run_adversarial_suite(
        game_bin=args.bin,
        addr=args.addr,
        out_dir=args.out_dir,
        file_bugs=not args.no_file_bugs,
    )
    sys.exit(rc)


if __name__ == "__main__":
    main()
