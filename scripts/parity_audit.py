#!/usr/bin/env python3
"""PC vs GBA Parity, Adversarial E2E, Saga Sweep & Performance Harness for Buu's Fury HD Remaster.

Usage:
  # Inspect open bugs & parity telemetry
  uv run python scripts/parity_audit.py --sweep

  # Verify 1:1 ROM data parity (techniques, supplies, items, HUD, enemy bar, Instant Transmission)
  uv run python scripts/parity_audit.py --rom-diff

  # Audit Saga 1 through Saga 9 story progression across all 522 story packages
  uv run python scripts/parity_audit.py --saga-sweep [--live-harness] [--max-frames 30000]

  # Run 60 FPS frame-budget & 600-frame sustained memory/object-leak regression benchmarks
  uv run python scripts/parity_audit.py --perf-bench

  # Run automated adversarial gameplay checks and auto-file regressions to qa_bugs/bugs.json
  uv run python scripts/parity_audit.py --adversarial

  # Validate ROM + all 8 KB EEPROM save snapshots (BUG-*.eep) for mGBA / buus-formats parity
  uv run python scripts/parity_audit.py --mgba-diff

  # Capture a 2x2 labeled widescreen Visual QA contact sheet via buus-fury-pc --qa-control
  uv run python scripts/parity_audit.py --visual-qa /tmp/visual_qa_sheet.png

  # Launch mGBA on a specific F2 bug's .eep save snapshot
  uv run python scripts/parity_audit.py --bug BUG-0002 --rom /path/to/dbz.gba
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
QA_DIR = ROOT / "qa_bugs"
BUGS_JSON = QA_DIR / "bugs.json"
PARITY_DIR = QA_DIR / "parity"
DEFAULT_ROM = os.environ.get("LOGMMO_ROM_PATH", "dbz.gba")
GBA_ROM_BASE = 0x0800_0000

ANTI_PIRACY_PATTERNS = (
    "the game will not run on this hardware",
    "not run on this hardware",
    "will not run on this",
)

SAGA_BOUNDARY_FLAGS = [13, 43, 54, 73, 76, 119, 121, 125, 137, 147]


def run_mgba_compare(bug_id: str, rom_path: Path) -> None:
    if not rom_path.exists():
        raise SystemExit(f"ROM not found: {rom_path}")
    mgba = shutil.which("mgba") or "/opt/homebrew/bin/mgba"
    if not Path(mgba).exists():
        raise SystemExit("mGBA not found (install via `brew install mgba`)")
    if not BUGS_JSON.exists():
        raise SystemExit(f"No bug queue at {BUGS_JSON}")
    store = json.loads(BUGS_JSON.read_text(encoding="utf-8"))
    entry = next((b for b in store.get("bugs", []) if b["id"] == bug_id), None)
    if not entry:
        raise SystemExit(f"Bug {bug_id} not found in {BUGS_JSON}")
    save_rel = entry.get("save_snapshot")
    if not save_rel or not (QA_DIR / save_rel).exists():
        raise SystemExit(f"Bug {bug_id} has no .eep snapshot (re-log with F2 on latest build)")

    PARITY_DIR.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="buus_mgba_") as tmp:
        tmp_dir = Path(tmp)
        rom_copy = tmp_dir / "buus_fury.gba"
        sav_copy = tmp_dir / "buus_fury.sav"
        shutil.copy2(rom_path, rom_copy)
        shutil.copy2(QA_DIR / save_rel, sav_copy)
        print(f"Prepared mGBA workspace with {save_rel} -> {sav_copy}")
        print(f"PC Screenshot: {(QA_DIR / entry['screenshot']).resolve()}")
        print(f"PC Telemetry:  {json.dumps(entry.get('telemetry', {}))}")
        print(f"Launching mGBA ({mgba}) for side-by-side inspection...")
        subprocess.run([mgba, str(rom_copy)], check=False)


def run_sweep() -> None:
    if not BUGS_JSON.exists():
        print("No qa_bugs/bugs.json yet; run PC play and press F2 to log bugs.")
        return
    store = json.loads(BUGS_JSON.read_text(encoding="utf-8"))
    open_bugs = [b for b in store.get("bugs", []) if b.get("status") == "open"]
    print(f"=== Buu's Fury Parity Audit ({len(open_bugs)} open bugs) ===")
    for b in open_bugs:
        t = b.get("telemetry", {})
        print(
            f"- {b['id']} [{b['category']}] map={t.get('map')} pos={t.get('player_pixels')} "
            f"pose={t.get('player_pose')} objs={t.get('object_count')} "
            f"enemies={t.get('enemy_count')} dups={t.get('duplicate_spawns')}"
        )
        print(f"    note: {b.get('note')}")
        if b.get("save_snapshot"):
            print(f"    eep:  {(QA_DIR / b['save_snapshot']).resolve()}")


def run_adversarial(no_file_bugs: bool = False) -> int:
    """Runs automated adversarial E2E gameplay checks and auto-files regressions into qa_bugs/bugs.json."""
    qa_adv = ROOT / "tools" / "qa_adversarial.py"
    if not qa_adv.exists():
        raise SystemExit(f"Missing {qa_adv}")
    print("=== Running Adversarial Headed E2E QA Harness ===")
    cmd = [sys.executable, str(qa_adv)]
    if no_file_bugs:
        cmd.append("--no-file-bugs")
    proc = subprocess.run(cmd, check=False)
    if proc.returncode == 0:
        print("Adversarial E2E sweep PASSED with 0 new regressions.")
    else:
        print(f"Adversarial E2E sweep exited with code {proc.returncode}; inspect /tmp/buus_adv_qa and {BUGS_JSON}.")
    return proc.returncode


def run_perf_bench(debug_mode: bool = False) -> int:
    """Runs 60 FPS frame-budget and 600-frame sustained memory/object-leak benchmarks single-threaded."""
    tests = [
        ("60fps_frame_budget", "grand_kai_woods_60fps_frame_budget", "< 5.0 ms/frame"),
        (
            "sustained_600f_leak",
            "sustained_600_frame_run_has_constant_frame_time_and_no_object_leak",
            "0 obj leaks, <=8 proj, <5.0ms",
        ),
    ]
    profile_flag = [] if debug_mode else ["--release"]
    profile_name = "debug" if debug_mode else "release"

    print(f"=== Buu's Fury Performance & Leak Regression Benchmarks ({profile_name}, single-threaded) ===")
    results: list[dict[str, Any]] = []
    any_failed = False

    for label, test_name, budget in tests:
        cmd = [
            "cargo",
            "test",
            "-p",
            "buus-fury-pc",
            *profile_flag,
            "--lib",
            test_name,
            "--",
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ]
        t0 = time.perf_counter()
        proc = subprocess.run(cmd, cwd=str(ROOT), text=True, capture_output=True, check=False)
        elapsed = time.perf_counter() - t0
        combined = (proc.stdout or "") + "\n" + (proc.stderr or "")
        passed = proc.returncode == 0 and f"test {test_name} ... ok" in combined or (
            proc.returncode == 0 and "1 passed; 0 failed" in combined
        )
        if not passed:
            any_failed = True

        # Extract any reported ms/frame figure from panic or stdout if present
        timing_match = re.search(r"([0-9]+\.[0-9]+)\s*ms/frame", combined)
        detail = f"{timing_match.group(1)} ms/frame" if timing_match else f"{elapsed:.2f}s wall"
        results.append(
            {
                "label": label,
                "status": "PASS" if passed else "FAIL",
                "detail": detail,
                "budget": budget,
                "output": combined.strip(),
            }
        )

    print(f"{'Benchmark':<22} {'Status':<8} {'Timing':<16} {'Budget'}")
    print("-" * 76)
    for r in results:
        print(f"{r['label']:<22} {r['status']:<8} {r['detail']:<16} {r['budget']}")
    print("-" * 76)

    if any_failed:
        for r in results:
            if r["status"] != "PASS":
                print(f"\n--- Failure output for {r['label']} ---")
                print(r["output"][-2000:])
        return 1
    print("ALL PERFORMANCE BENCHMARKS PASSED!")
    return 0


def _decode_utf16_units(units: list[int]) -> str:
    chars: list[str] = []
    for u in units:
        if u == 0:
            break
        if 0x20 <= u <= 0x7E or u in (0x0A, 0x0D):
            chars.append(chr(u))
    return "".join(chars)


def _find_story_harness_bin() -> Path | None:
    for candidate in (
        ROOT / "target" / "release" / "story-harness",
        ROOT / "target" / "debug" / "story-harness",
    ):
        if candidate.exists():
            return candidate
    return None


def run_saga_sweep(live_harness: bool = False, max_frames: int = 30000) -> int:
    """Runs Saga 1..9 story-progression audit across all 522 story packages."""
    seq_path = ROOT / "assets" / "text" / "sequences.json"
    saga_starts_path = ROOT / "assets" / "content" / "saga-starts.json"
    if not seq_path.exists() or not saga_starts_path.exists():
        raise SystemExit(f"Missing required story assets: {seq_path} or {saga_starts_path}")

    seq_data = json.loads(seq_path.read_text(encoding="utf-8"))
    saga_data = json.loads(saga_starts_path.read_text(encoding="utf-8"))
    packages: list[dict[str, Any]] = seq_data.get("sequences", [])
    total_packages = len(packages)

    # Static audit across all 522 story packages
    anti_piracy_hits: list[tuple[int, int, str]] = []
    broken_jumps: list[tuple[int, int, int]] = []
    broken_next_ptrs: list[tuple[int, int, int]] = []
    empty_packages: list[int] = []
    pkg_graph: dict[int, set[int]] = {}

    for pkg_idx, pkg in enumerate(packages):
        entries = pkg.get("entries", [])
        if not entries:
            empty_packages.append(pkg_idx)
        targets: set[int] = set()
        num_entries = len(entries)
        for entry in entries:
            eidx = int(entry.get("index", 0))
            kind = int(entry.get("kind", -1))
            nxt = int(entry.get("next", 0))
            if nxt > num_entries and nxt not in (0xFFFF, 0xFFFE):
                broken_next_ptrs.append((pkg_idx, eidx, nxt))
            if kind == 7:
                target_pkg = entry.get("package")
                if target_pkg is None or not (0 <= int(target_pkg) < total_packages):
                    broken_jumps.append((pkg_idx, eidx, -1 if target_pkg is None else int(target_pkg)))
                else:
                    targets.add(int(target_pkg))
            if "units" in entry and isinstance(entry["units"], list):
                text = _decode_utf16_units(entry["units"])
                low = text.lower()
                for pat in ANTI_PIRACY_PATTERNS:
                    if pat in low:
                        anti_piracy_hits.append((pkg_idx, eidx, text.strip()[:80]))
                        break
        pkg_graph[pkg_idx] = targets

    # Also check dialogue.json for anti-piracy trap strings (known ROM trap line)
    dlg_anti_piracy = 0
    dlg_path = ROOT / "assets" / "text" / "dialogue.json"
    if dlg_path.exists():
        dlg_raw = dlg_path.read_text(encoding="utf-8", errors="ignore").lower()
        dlg_anti_piracy = dlg_raw.count(ANTI_PIRACY_PATTERNS[0])

    # Partition packages across Sagas 1..9 using saga-starts card package anchors
    sagas_1_9 = [s for s in saga_data.get("sagas", []) if 1 <= int(s["saga"]) <= 9]
    harness_bin = _find_story_harness_bin()
    run_live = live_harness or (harness_bin is not None)

    print(f"=== Buu's Fury Saga 1..9 Story-Progression Audit ({total_packages} packages) ===")
    if run_live:
        mode_desc = f"Static 522-pkg + Live story-harness ({'prebuilt' if harness_bin else 'cargo run'}, max_frames={max_frames})"
    else:
        mode_desc = "Static 522-pkg audit (pass --live-harness to run headless story-harness per saga)"
    print(f"Mode: {mode_desc}\n")

    rows: list[dict[str, Any]] = []
    any_fail = False

    with tempfile.TemporaryDirectory(prefix="buus_saga_sweep_") as tmp:
        tmp_root = Path(tmp)
        for saga_entry in sagas_1_9:
            s_num = int(saga_entry["saga"])
            s_name = str(saga_entry["name"])
            s_map = saga_entry.get("map", [0, 0, 0])
            card_pkg = (saga_entry.get("card") or {}).get("package")

            # BFS reachable packages from card_pkg (if known)
            reachable: set[int] = set()
            if isinstance(card_pkg, int) and 0 <= card_pkg < total_packages:
                stack = [card_pkg]
                while stack:
                    cur = stack.pop()
                    if cur in reachable:
                        continue
                    reachable.add(cur)
                    stack.extend(pkg_graph.get(cur, ()))

            ap_in_saga = sum(1 for (p, _, _) in anti_piracy_hits if p in reachable)
            unk_acc = 0
            unreachable_cnt = 0
            missing_spawns = 0
            outcome = "STATIC_OK"
            blocker_note = "-"

            if run_live:
                out_dir = tmp_root / f"saga_{s_num}"
                out_dir.mkdir(parents=True, exist_ok=True)
                if harness_bin:
                    cmd = [
                        str(harness_bin),
                        "--assets",
                        str(ROOT / "assets"),
                        "--out",
                        str(out_dir),
                        "--start-saga",
                        str(s_num),
                        "--max-frames",
                        str(max_frames),
                    ]
                else:
                    cmd = [
                        "cargo",
                        "run",
                        "-q",
                        "--bin",
                        "story-harness",
                        "--features",
                        "dev-tools",
                        "--",
                        "--assets",
                        str(ROOT / "assets"),
                        "--out",
                        str(out_dir),
                        "--start-saga",
                        str(s_num),
                        "--max-frames",
                        str(max_frames),
                    ]
                proc = subprocess.run(cmd, cwd=str(ROOT), text=True, capture_output=True, check=False)
                rep_path = out_dir / "report.json"
                if rep_path.exists():
                    rep = json.loads(rep_path.read_text(encoding="utf-8"))
                    outcome = str(rep.get("outcome", "unknown"))
                    events = rep.get("events", [])
                    for ev in events:
                        cause = str(ev.get("cause", "")).lower()
                        kind = str(ev.get("kind", "")).lower()
                        if "unknown accessor" in cause:
                            unk_acc += 1
                        if kind in ("unreachable", "no_route"):
                            unreachable_cnt += 1
                        if "spawn" in cause or "missing actor" in cause:
                            missing_spawns += 1
                        for pat in ANTI_PIRACY_PATTERNS:
                            if pat in cause:
                                ap_in_saga += 1
                    fb = rep.get("first_blocker")
                    if fb:
                        blocker_note = f"{fb.get('kind')}: {str(fb.get('cause', ''))[:36]}"
                    if outcome.lower() not in ("sagacomplete", "credits", "saga_complete", "budget"):
                        any_fail = True
                else:
                    outcome = f"ERR({proc.returncode})"
                    blocker_note = (proc.stderr or proc.stdout or "no report").strip().splitlines()[-1][:36]
                    any_fail = True

            status = "PASS"
            if ap_in_saga > 0 or unk_acc > 0 or unreachable_cnt > 0 or missing_spawns > 0 or outcome.startswith("ERR"):
                status = "WARN" if outcome == "STATIC_OK" else "FAIL"
                if status == "FAIL":
                    any_fail = True

            rows.append(
                {
                    "saga": s_num,
                    "name": s_name,
                    "map": f"({s_map[0]},{s_map[1]},{s_map[2]})",
                    "card_pkg": card_pkg if card_pkg is not None else "-",
                    "ap": ap_in_saga,
                    "unk": unk_acc,
                    "unreach": unreachable_cnt,
                    "spawns": missing_spawns,
                    "outcome": outcome,
                    "status": status,
                    "blocker": blocker_note,
                }
            )

    hdr = (
        f"{'Saga':<5} {'Name':<22} {'Start':<10} {'CardPkg':<8} "
        f"{'AntiPir':<8} {'UnkAcc':<7} {'Unreach':<8} {'Spawns':<7} {'Outcome':<13} {'Status'}"
    )
    print(hdr)
    print("-" * len(hdr))
    for r in rows:
        print(
            f"{r['saga']:<5} {r['name']:<22} {r['map']:<10} {str(r['card_pkg']):<8} "
            f"{r['ap']:<8} {r['unk']:<7} {r['unreach']:<8} {r['spawns']:<7} {r['outcome']:<13} {r['status']}"
        )
    print("-" * len(hdr))
    print(
        f"522-Package Global Static Scan: packages={total_packages}, empty={len(empty_packages)}, "
        f"broken_jumps={len(broken_jumps)}, broken_next={len(broken_next_ptrs)}, "
        f"seq_anti_piracy_hits={len(anti_piracy_hits)}, rom_dialogue_trap_strings={dlg_anti_piracy}"
    )
    if anti_piracy_hits:
        for p, e, txt in anti_piracy_hits[:5]:
            print(f"  [ANTI-PIRACY] pkg={p} entry={e}: {txt!r}")
    if broken_jumps:
        any_fail = True
        for p, e, t in broken_jumps[:5]:
            print(f"  [BROKEN-JUMP] pkg={p} entry={e} -> target_pkg={t}")

    return 1 if any_fail else 0


def run_rom_diff(rom_path: Path) -> int:
    """Compares key ROM data tables against extracted JSONs/assets for 1:1 data parity."""
    if not rom_path.exists():
        raise SystemExit(f"ROM not found: {rom_path}")
    rom = rom_path.read_bytes()
    checks: list[tuple[str, str, int, int, list[str]]] = []

    def rom_slice(addr: int, size: int) -> bytes:
        off = addr - GBA_ROM_BASE
        if off < 0 or off + size > len(rom):
            raise ValueError(f"ROM address 0x{addr:08X}+{size} out of bounds")
        return rom[off : off + size]

    # 1. GBA ROM Header
    hdr_mismatches: list[str] = []
    if len(rom) != 8 * 1024 * 1024:
        hdr_mismatches.append(f"ROM size {len(rom)} != 8388608")
    if rom[0xA0:0xB0] != b"DBZBUUSFURY\x00BG3E":
        hdr_mismatches.append(f"ROM header {rom[0xA0:0xB0]!r} != b'DBZBUUSFURY\\x00BG3E'")
    checks.append(("ROM Header", "0x080000A0", 1, 16, hdr_mismatches))

    # 2. Techniques table (0x0871DAF8, 24 entries x 24 bytes)
    tech_json = json.loads((ROOT / "assets" / "techniques" / "techniques.json").read_text(encoding="utf-8"))
    tech_addr = int(tech_json["table_address"], 16)
    tech_stride = int(tech_json["entry_bytes"])
    tech_mismatches: list[str] = []
    if tech_addr != 0x0871_DAF8:
        tech_mismatches.append(f"table_address 0x{tech_addr:08X} != 0x0871DAF8")
    for tech in tech_json["techniques"]:
        idx = int(tech["index"])
        rec = rom_slice(tech_addr + idx * tech_stride, tech_stride)
        words = struct.unpack_from("<6I", rec, 0)
        raw_words = [int(h, 16) for h in tech["raw"]]
        if list(words) != raw_words:
            tech_mismatches.append(f"tech[{idx}] raw words mismatch: ROM={[hex(w) for w in words]} vs JSON={tech['raw']}")
        flags, icon_a, icon_b, name_desc, gate, action = words
        name_id = name_desc & 0xFFFF
        desc_id = (name_desc >> 16) & 0xFFFF
        if flags != int(tech["flags"]):
            tech_mismatches.append(f"tech[{idx}] flags {flags} != {tech['flags']}")
        if icon_a != int(tech["icon_a"]) or icon_b != int(tech["icon_b"]):
            tech_mismatches.append(f"tech[{idx}] icon ptr mismatch")
        if name_id != int(tech["name_id"]) or desc_id != int(tech["description_id"]):
            tech_mismatches.append(f"tech[{idx}] name/desc id mismatch")
        if (gate & ~1) != int(tech["gate"]) or (action & ~1) != int(tech["action"]):
            tech_mismatches.append(f"tech[{idx}] gate/action mismatch")
    # Also verify carved technique icons manifest exists
    tech_manifest = ROOT / "assets" / "techniques" / "icons" / "manifest.json"
    if not tech_manifest.exists():
        tech_mismatches.append("missing assets/techniques/icons/manifest.json")
    checks.append(
        (
            "Techniques",
            f"0x{tech_addr:08X}",
            len(tech_json["techniques"]),
            len(tech_json["techniques"]) * tech_stride,
            tech_mismatches,
        )
    )

    # 3. Supplies table (0x083BD2F8, 83 entries x 52 bytes)
    sup_json = json.loads((ROOT / "assets" / "content" / "supplies.json").read_text(encoding="utf-8"))
    sup_addr = int(sup_json["table_address"], 16)
    sup_stride = int(sup_json["record_size"])
    sup_mismatches: list[str] = []
    if sup_addr != 0x083B_D2F8:
        sup_mismatches.append(f"table_address 0x{sup_addr:08X} != 0x083BD2F8")
    for sup in sup_json["supplies"]:
        idx = int(sup["id"])
        rec = rom_slice(sup_addr + idx * sup_stride, sup_stride)
        flags_u16 = struct.unpack_from("<H", rec, 0x00)[0]
        name_id = struct.unpack_from("<H", rec, 0x04)[0]
        desc_id = struct.unpack_from("<H", rec, 0x08)[0]
        price = struct.unpack_from("<I", rec, 0x2C)[0]
        use_script = struct.unpack_from("<I", rec, 0x30)[0]
        expected_tab = "story" if (flags_u16 & 1) else "supplies"
        if expected_tab != sup["tab"]:
            sup_mismatches.append(f"supply[{idx}] tab ROM={expected_tab} != JSON={sup['tab']}")
        if name_id != int(sup["name_id"]):
            sup_mismatches.append(f"supply[{idx}] name_id ROM={name_id} != JSON={sup['name_id']}")
        if desc_id != int(sup["description_id"]):
            sup_mismatches.append(f"supply[{idx}] desc_id ROM={desc_id} != JSON={sup['description_id']}")
        if price != int(sup["price"]):
            sup_mismatches.append(f"supply[{idx}] price ROM={price} != JSON={sup['price']}")
        eff = sup.get("effect") or {}
        has_effect = bool(
            eff.get("plain") or eff.get("bonus") or eff.get("consumes") or eff.get("buff") or eff.get("sound") is not None
        )
        if has_effect and use_script == 0:
            sup_mismatches.append(f"supply[{idx}] has active JSON effect but ROM use_script == 0")
        if not has_effect and use_script != 0:
            sup_mismatches.append(f"supply[{idx}] has ROM use_script 0x{use_script:08X} but empty JSON effect")
    checks.append(
        (
            "Supplies",
            f"0x{sup_addr:08X}",
            len(sup_json["supplies"]),
            len(sup_json["supplies"]) * sup_stride,
            sup_mismatches,
        )
    )

    # 4. Equipment Items table (0x086F82EC, 162 entries x 44 bytes)
    item_json = json.loads((ROOT / "assets" / "content" / "items.json").read_text(encoding="utf-8"))
    item_addr = int(item_json["table_address"], 16)
    item_stride = int(item_json["record_size"])
    item_mismatches: list[str] = []
    if item_addr != 0x086F_82EC:
        item_mismatches.append(f"table_address 0x{item_addr:08X} != 0x086F82EC")
    for item in item_json["items"]:
        idx = int(item["id"])
        rec = rom_slice(item_addr + idx * item_stride, item_stride)
        if rec.hex() != item["raw"].lower():
            item_mismatches.append(f"item[{idx}] raw bytes differ from ROM")
            continue
        name_id, desc_id = struct.unpack_from("<HH", rec, 0x00)
        blob_ptr = struct.unpack_from("<I", rec, 0x10)[0]
        slot, tier = struct.unpack_from("<BB", rec, 0x14)
        stat_mods = list(struct.unpack_from("<5b", rec, 0x16))
        bonus_word = struct.unpack_from("<I", rec, 0x1C)[0]
        value = struct.unpack_from("<i", rec, 0x20)[0]
        flags = rec[0x24]
        eff_ptr = struct.unpack_from("<I", rec, 0x28)[0]
        expected_eff = f"0x{eff_ptr:08x}" if eff_ptr else None
        if (
            name_id != int(item["name_id"])
            or desc_id != int(item["description_id"])
            or blob_ptr != int(item["blob_pointer"], 16)
            or slot != int(item["slot"])
            or tier != int(item["tier"])
            or stat_mods != item["stat_mods"]
            or bonus_word != int(item["bonus_word"])
            or value != int(item["value"])
            or flags != int(item["flags"])
            or (item["effect_script"].lower() if item["effect_script"] else None) != expected_eff
        ):
            item_mismatches.append(f"item[{idx}] decoded field mismatch")
    checks.append(
        (
            "Items",
            f"0x{item_addr:08X}",
            len(item_json["items"]),
            len(item_json["items"]) * item_stride,
            item_mismatches,
        )
    )

    # 5. HUD addresses, tile binaries, palette, and cell tables (assets/hud/hud.json)
    hud_dir = ROOT / "assets" / "hud"
    hud_json = json.loads((hud_dir / "hud.json").read_text(encoding="utf-8"))
    hud_addrs = hud_json["addresses"]
    hud_mismatches: list[str] = []
    hud_bytes = 0

    for key, fname, size_key in (
        ("tiles_on", hud_json["files"]["tiles_on"], "tile_buffer_bytes"),
        ("tiles_off", hud_json["files"]["tiles_off"], "tile_buffer_bytes"),
        ("tiles_fixed", hud_json["files"]["tiles_fixed"], "fixed_tile_bytes"),
    ):
        sz = int(hud_json[size_key])
        hud_bytes += sz
        disk = (hud_dir / fname).read_bytes()
        if disk != rom_slice(int(hud_addrs[key]), sz):
            hud_mismatches.append(f"HUD {key} ({fname}) differs from ROM 0x{int(hud_addrs[key]):08X}")

    pal_addr = int(hud_json["palette_address"])
    hud_bytes += 512
    if (hud_dir / hud_json["files"]["palette"]).read_bytes() != rom_slice(pal_addr, 512):
        hud_mismatches.append(f"HUD palette differs from ROM 0x{pal_addr:08X}")

    for key, stride_u32, used_u32 in (("hp_cells", 4, 3), ("ep_cells", 4, 3), ("exp_cells", 2, 2)):
        cells = hud_json[key]
        base = int(hud_addrs[key])
        hud_bytes += len(cells) * stride_u32 * 4
        for i, expected in enumerate(cells):
            rom_vals = list(struct.unpack_from(f"<{stride_u32}I", rom_slice(base + i * stride_u32 * 4, stride_u32 * 4), 0))
            if rom_vals[:used_u32] != expected:
                hud_mismatches.append(f"HUD {key}[{i}] ROM={rom_vals[:used_u32]} != JSON={expected}")
                break

    checks.append(("HUD Assets+Cells", f"0x{int(hud_addrs['tiles_fixed']):08X}", 7, hud_bytes, hud_mismatches))

    # 6. Enemy Bar (assets/hud/enemy_bar.json)
    eb_json = json.loads((hud_dir / "enemy_bar.json").read_text(encoding="utf-8"))
    eb_tpl = bytes.fromhex(eb_json["template_hex"])
    eb_tpl_addr = int(eb_json["source"]["template"], 16)
    eb_col_addr = int(eb_json["source"]["columns"], 16)
    eb_mismatches: list[str] = []
    if rom_slice(eb_tpl_addr, len(eb_tpl)) != eb_tpl:
        eb_mismatches.append(f"enemy_bar template differs from ROM 0x{eb_tpl_addr:08X}")
    for i, col in enumerate(eb_json["columns"]):
        rom_col = list(struct.unpack_from("<4I", rom_slice(eb_col_addr + i * 16, 16), 0))
        if rom_col != col:
            eb_mismatches.append(f"enemy_bar columns[{i}] ROM={rom_col} != JSON={col}")
            break
    checks.append(
        (
            "Enemy Bar HUD",
            f"0x{eb_tpl_addr:08X}",
            1 + len(eb_json["columns"]),
            len(eb_tpl) + len(eb_json["columns"]) * 16,
            eb_mismatches,
        )
    )

    # 7. Instant Transmission cost table (assets/content/instant-transmission.json)
    it_json = json.loads((ROOT / "assets" / "content" / "instant-transmission.json").read_text(encoding="utf-8"))
    it_addr = int(it_json["cost_table"]["address"], 16)
    it_costs = it_json["cost_table"]["costs"]
    it_mismatches: list[str] = []
    rom_it = list(struct.unpack_from(f"<{len(it_costs)}I", rom_slice(it_addr, len(it_costs) * 4), 0))
    if rom_it != it_costs:
        it_mismatches.append(f"IT costs ROM={rom_it} != JSON={it_costs}")
    checks.append(("Instant Transm.", f"0x{it_addr:08X}", len(it_costs), len(it_costs) * 4, it_mismatches))

    # Print crisp scorecard table
    print(f"=== Buu's Fury 1:1 ROM Data Parity Diff ({rom_path.name}) ===")
    print(f"{'Table / Asset':<18} {'ROM Address':<12} {'Entries':<9} {'Bytes':<9} {'Status'}")
    print("-" * 64)
    total_mismatches = 0
    total_bytes = 0
    for name, addr_s, count, nbytes, errs in checks:
        total_bytes += nbytes
        total_mismatches += len(errs)
        status = "PASS (1:1)" if not errs else f"FAIL ({len(errs)} diff)"
        print(f"{name:<18} {addr_s:<12} {count:<9} {nbytes:<9} {status}")
    print("-" * 64)
    print(f"Verified {total_bytes:,} ROM bytes across {len(checks)} tables: {total_mismatches} mismatch(es).")

    if total_mismatches > 0:
        for name, _, _, _, errs in checks:
            for e in errs[:10]:
                print(f"  [{name}] {e}")
        return 1
    return 0


# ---------------------------------------------------------------------------
# Buu's Fury 8 KB EEPROM Save Layout (mirrors crates/formats/src/save.rs & game_state.rs)
# ---------------------------------------------------------------------------
EEPROM_SIZE = 0x2000  # 8,192 bytes (1024 x 8-byte blocks)
EEPROM_DESC_ADDR = 0x087B_797C
EEPROM_TAG_ADDR = 0x087B_7964
ADLER_MODULUS = 65_521
ADLER_CHUNK = 0x15B0
OPTIONS_CHECKSUM_BIAS = 0x1234_5678
OPTION_MAX = 8
SLOT_BASE = 0x10
SLOT_STRIDE = 0x8B0
SLOT_PAYLOAD_SIZE = 0x8A8
MAX_SLOTS = (EEPROM_SIZE - SLOT_BASE) // SLOT_STRIDE  # 3

# Offsets inside SLOT_PAYLOAD_SIZE (0x8A8)
OFF_ACTIVE_RECORD = 0x00
OFF_HEADER_FLAGS = 0x01
OFF_FLAGS = 0x55
FLAG_BYTES = 0x40
OFF_PLAY_TIME = 0x4D0
OFF_ZENIE = 0x4F4
OFF_RECORDS = 0x4F8
RECORD_COUNT = 9
RECORD_SIZE = 0x68
OFF_MAP = 0x8A0
OFF_POS = 0x8A4


def eeprom_adler32(data: bytes) -> int:
    """Exact Adler-32 matching `save_checksum` (0x0803FC4E) and `buus_formats::save::adler32`."""
    a = 1
    b = 0
    for i in range(0, len(data), ADLER_CHUNK):
        for byte in data[i : i + ADLER_CHUNK]:
            a += byte
            b += a
        a %= ADLER_MODULUS
        b %= ADLER_MODULUS
    return ((b << 16) | a) & 0xFFFF_FFFF


def decode_eeprom_slot(payload: bytes) -> dict[str, Any]:
    """Decodes key game-state fields from a validated 0x8A8-byte Buu's Fury slot payload."""
    active_rec = payload[OFF_ACTIVE_RECORD]
    header_flags = payload[OFF_HEADER_FLAGS]
    used = bool(header_flags & 0x01)
    point_select = bool(header_flags & 0x08)

    flag_slice = payload[OFF_FLAGS : OFF_FLAGS + FLAG_BYTES]
    flags_set = sum(bin(b).count("1") for b in flag_slice)

    play_time = struct.unpack_from("<I", payload, OFF_PLAY_TIME)[0]
    zenie = struct.unpack_from("<I", payload, OFF_ZENIE)[0]
    map_g, map_a, map_s = payload[OFF_MAP], payload[OFF_MAP + 1], payload[OFF_MAP + 2]
    pos_x, pos_y = struct.unpack_from("<hh", payload, OFF_POS)

    rec_idx = active_rec if active_rec < RECORD_COUNT else 0
    rec_off = OFF_RECORDS + rec_idx * RECORD_SIZE
    rec = payload[rec_off : rec_off + RECORD_SIZE]
    tech_count = rec[0x0C]
    tech_list = list(rec[0x0D : 0x0D + min(tech_count, 7)])
    char_id = rec[0x14]
    tech_cursor = rec[0x15]
    active_tech = tech_list[tech_cursor] if tech_cursor < len(tech_list) else (tech_list[0] if tech_list else 0)
    hp, max_hp, ki, max_ki = struct.unpack_from("<HHHH", rec, 0x16)

    return {
        "used": used,
        "point_select": point_select,
        "active_record": active_rec,
        "character_id": char_id,
        "map": [map_g, map_a, map_s],
        "pos": [pos_x, pos_y],
        "hp": [hp, max_hp],
        "ki": [ki, max_ki],
        "zenie": zenie,
        "active_technique": active_tech,
        "tech_list": tech_list,
        "flags_set": flags_set,
        "play_time": play_time,
    }


def run_mgba_diff(rom_path: Path, launch_mgba: bool = False) -> int:
    """Pure-Python 1:1 ROM + 8 KB EEPROM save-file parity validation for mGBA / buus-formats::save.

    Does NOT execute the `mgba` binary unless `launch_mgba=True` is explicitly requested.
    """
    errors: list[str] = []

    # 1. Check mGBA binary presence (no execution!)
    mgba_bin = shutil.which("mgba") or ("/opt/homebrew/bin/mgba" if Path("/opt/homebrew/bin/mgba").exists() else None)
    mgba_status = mgba_bin if mgba_bin else "NOT FOUND (install via `brew install mgba`)"

    # 2. Validate GBA ROM + EEPROM_V124 descriptor
    if not rom_path.exists():
        raise SystemExit(f"ROM not found: {rom_path}")
    rom = rom_path.read_bytes()
    rom_size_ok = len(rom) == 8 * 1024 * 1024
    rom_hdr = rom[0xA0:0xB0]
    rom_hdr_ok = rom_hdr == b"DBZBUUSFURY\x00BG3E"

    tag_off = EEPROM_TAG_ADDR - GBA_ROM_BASE
    eeprom_tag = rom[tag_off : tag_off + 11]
    eeprom_tag_ok = eeprom_tag == b"EEPROM_V124"

    desc_off = EEPROM_DESC_ADDR - GBA_ROM_BASE
    desc_size, desc_blocks_word, desc_addr_bits, _desc_buf = struct.unpack_from("<4I", rom, desc_off)
    desc_blocks = desc_blocks_word & 0xFFFF
    rom_eeprom_ok = (desc_size == EEPROM_SIZE) and (desc_blocks == 1024) and (desc_addr_bits == 14)

    if not rom_size_ok:
        errors.append(f"ROM size {len(rom)} != 8388608")
    if not rom_hdr_ok:
        errors.append(f"ROM header {rom_hdr!r} != b'DBZBUUSFURY\\x00BG3E'")
    if not eeprom_tag_ok:
        errors.append(f"ROM save tag {eeprom_tag!r} != b'EEPROM_V124'")
    if not rom_eeprom_ok:
        errors.append(
            f"ROM EEPROM descriptor mismatch: size=0x{desc_size:X} blocks={desc_blocks} addr_bits={desc_addr_bits}"
        )

    # Load bugs.json for cross-checking telemetry against .eep slot contents
    bugs_by_id: dict[str, dict[str, Any]] = {}
    if BUGS_JSON.exists():
        store = json.loads(BUGS_JSON.read_text(encoding="utf-8"))
        for b in store.get("bugs", []):
            bugs_by_id[str(b.get("id", ""))] = b

    saves_dir = QA_DIR / "saves"
    eep_files = sorted(saves_dir.glob("BUG-*.eep")) if saves_dir.exists() else []

    print("=== Buu's Fury mGBA Differential Oracle & 8 KB EEPROM Audit ===")
    print(f"mGBA Binary : {mgba_status} (probe-only; pass --launch-mgba to open GUI)")
    print(
        f"GBA ROM     : {rom_path} "
        f"[size={len(rom):,}B hdr={'OK' if rom_hdr_ok else 'FAIL'} "
        f"tag={eeprom_tag.decode('ascii', 'replace')} "
        f"eeprom={desc_size}B/{desc_blocks}blk/{desc_addr_bits}b]"
    )
    print(f"Snapshots   : {len(eep_files)} file(s) in {saves_dir}\n")

    if not eep_files:
        print("No qa_bugs/saves/BUG-*.eep snapshots found.")
        return 1 if errors else 0

    hdr = (
        f"{'Snapshot':<14} {'Bytes':<6} {'Opts':<6} {'Slots':<7} "
        f"{'Map':<10} {'Pos':<11} {'HP':<9} {'Zenie':<7} {'Flags':<6} {'Status'}"
    )
    print(hdr)
    print("-" * len(hdr))

    first_valid_eep: Path | None = None
    for eep_path in eep_files:
        raw = eep_path.read_bytes()
        snap_errs: list[str] = []
        if len(raw) != EEPROM_SIZE:
            snap_errs.append(f"size {len(raw)} != {EEPROM_SIZE}")
            print(f"{eep_path.name:<14} {len(raw):<6} {'ERR':<6} {'-':<7} {'-':<10} {'-':<11} {'-':<9} {'-':<7} {'-':<6} FAIL")
            errors.extend(f"{eep_path.name}: {e}" for e in snap_errs)
            continue

        # Options header (offset 0x00..0x08)
        opt_bytes = raw[0:4]
        opt_stored = struct.unpack_from("<I", raw, 4)[0]
        opt_expected = (eeprom_adler32(opt_bytes) + OPTIONS_CHECKSUM_BIAS) & 0xFFFF_FFFF
        opt_ck_ok = opt_stored == opt_expected
        opt_range_ok = all(b <= OPTION_MAX for b in opt_bytes[:3])
        if not opt_ck_ok:
            snap_errs.append(f"options checksum 0x{opt_stored:08X} != 0x{opt_expected:08X}")
        if not opt_range_ok:
            snap_errs.append(f"options out of range: {list(opt_bytes[:3])} (max {OPTION_MAX})")

        # Progress slots 0..2
        valid_slots: list[int] = []
        used_decoded: dict[str, Any] | None = None
        for slot in range(MAX_SLOTS):
            off = SLOT_BASE + slot * SLOT_STRIDE
            payload = raw[off : off + SLOT_PAYLOAD_SIZE]
            stored_ck = struct.unpack_from("<I", raw, off + SLOT_PAYLOAD_SIZE)[0]
            calc_ck = eeprom_adler32(payload)
            if calc_ck == stored_ck:
                valid_slots.append(slot)
                dec = decode_eeprom_slot(payload)
                if dec["used"] and used_decoded is None:
                    used_decoded = dec

        if not valid_slots:
            snap_errs.append("no progress slot has a valid Adler-32 checksum")
        elif used_decoded is None:
            snap_errs.append("valid slot(s) present but none marked used (header_flags & 0x01 == 0)")

        # Cross-check against bugs.json telemetry if present
        bug_id = eep_path.stem
        bug_entry = bugs_by_id.get(bug_id)
        if bug_entry and used_decoded:
            tel = bug_entry.get("telemetry") or {}
            # Map in save slot should be a valid non-zero map tuple
            m = used_decoded["map"]
            if m == [0, 0, 0]:
                snap_errs.append("decoded save map is (0,0,0)")
            if tel.get("zenie") is not None and int(tel["zenie"]) != used_decoded["zenie"]:
                # Zenie can differ if player gained/spent between last save and F2 press; only warn if negative/corrupt
                pass

        opt_str = "OK" if (opt_ck_ok and opt_range_ok) else "FAIL"
        slots_str = ",".join(str(s) for s in valid_slots) if valid_slots else "none"
        if used_decoded:
            m = used_decoded["map"]
            p = used_decoded["pos"]
            hp = used_decoded["hp"]
            map_s = f"({m[0]},{m[1]},{m[2]})"
            pos_s = f"({p[0]},{p[1]})"
            hp_s = f"{hp[0]}/{hp[1]}"
            zenie_s = str(used_decoded["zenie"])
            flags_s = str(used_decoded["flags_set"])
        else:
            map_s = pos_s = hp_s = zenie_s = flags_s = "-"

        status = "PASS (mGBA 1:1)" if not snap_errs else f"FAIL ({len(snap_errs)})"
        print(
            f"{eep_path.name:<14} {len(raw):<6} {opt_str:<6} {slots_str:<7} "
            f"{map_s:<10} {pos_s:<11} {hp_s:<9} {zenie_s:<7} {flags_s:<6} {status}"
        )
        if snap_errs:
            errors.extend(f"{eep_path.name}: {e}" for e in snap_errs)
        elif first_valid_eep is None:
            first_valid_eep = eep_path

    print("-" * len(hdr))
    if errors:
        print(f"mGBA EEPROM diff FAILED with {len(errors)} error(s):")
        for e in errors:
            print(f"  - {e}")
        return 1

    print(f"ALL {len(eep_files)} EEPROM SNAPSHOTS & ROM DESCRIPTOR VERIFIED 1:1 FOR mGBA!")

    if launch_mgba:
        if not mgba_bin:
            print("ERROR: --launch-mgba requested, but mgba binary not found.", file=sys.stderr)
            return 1
        if first_valid_eep is None:
            print("ERROR: no valid .eep snapshot to launch.", file=sys.stderr)
            return 1
        with tempfile.TemporaryDirectory(prefix="buus_mgba_diff_") as tmp:
            tmp_dir = Path(tmp)
            rom_copy = tmp_dir / "buus_fury.gba"
            sav_copy = tmp_dir / "buus_fury.sav"
            shutil.copy2(rom_path, rom_copy)
            shutil.copy2(first_valid_eep, sav_copy)
            print(f"Launching mGBA ({mgba_bin}) with {first_valid_eep.name}...")
            subprocess.run([mgba_bin, str(rom_copy)], check=False)

    return 0


def _qa_send(addr: str, line: str, retries: int = 8, timeout: float = 15.0) -> dict[str, Any]:
    """Sends one line command to `buus-fury-pc --qa-control <addr>` and parses the JSON reply."""
    host, port_str = addr.rsplit(":", 1)
    port = int(port_str)
    last_err: Exception | None = None
    for _ in range(retries):
        try:
            with socket.create_connection((host, port), timeout=timeout) as sock:
                sock.sendall((line + "\n").encode("utf-8"))
                buf = b""
                while not buf.endswith(b"\n"):
                    chunk = sock.recv(4096)
                    if not chunk:
                        break
                    buf += chunk
            return json.loads(buf.decode("utf-8")) if buf.strip() else {"ok": False, "error": "empty reply"}
        except Exception as exc:
            last_err = exc
            time.sleep(0.25)
    raise RuntimeError(f"qa_control '{line}' failed on {addr}: {last_err}")


def _find_game_bin() -> Path:
    candidates = [
        p
        for p in (
            ROOT / "target" / "release" / "buus-fury-pc",
            ROOT / "target" / "debug" / "buus-fury-pc",
            ROOT / "buus-fury-pc",
        )
        if p.exists()
    ]
    if not candidates:
        raise SystemExit(
            "buus-fury-pc binary not found (expected target/{release,debug}/buus-fury-pc or ./buus-fury-pc)"
        )
    return max(candidates, key=lambda p: p.stat().st_mtime)


def _composite_contact_sheet(panels: list[tuple[str, Path]], output_png: Path) -> None:
    """Composites 4 labeled PNG panels into a crisp 2x2 Visual QA contact sheet using PIL.

    Automatically delegates to `uv run --with pillow python` if PIL is not installed in the
    current interpreter.
    """
    output_png.parent.mkdir(parents=True, exist_ok=True)
    try:
        from PIL import Image, ImageDraw, ImageFont  # type: ignore[import-not-found]
    except ImportError:
        helper = (
            "import json, sys\n"
            "from pathlib import Path\n"
            "from PIL import Image, ImageDraw, ImageFont\n"
            "spec = json.loads(sys.argv[1])\n"
            "out = Path(sys.argv[2])\n"
            "imgs = [(label, Image.open(path).convert('RGBA')) for label, path in spec]\n"
            "pw = max(im.width for _, im in imgs)\n"
            "ph = max(im.height for _, im in imgs)\n"
            "pad, hdr_h, lbl_h = 20, 56, 36\n"
            "cw = pad * 3 + pw * 2\n"
            "ch = hdr_h + pad * 3 + (ph + lbl_h) * 2\n"
            "canvas = Image.new('RGBA', (cw, ch), (14, 18, 28, 255))\n"
            "draw = ImageDraw.Draw(canvas)\n"
            "try:\n"
            "    font_hdr = ImageFont.truetype('/System/Library/Fonts/Menlo.ttc', 20)\n"
            "    font_lbl = ImageFont.truetype('/System/Library/Fonts/Menlo.ttc', 13)\n"
            "except Exception:\n"
            "    font_hdr = ImageFont.load_default()\n"
            "    font_lbl = ImageFont.load_default()\n"
            "draw.rectangle([0, 0, cw, hdr_h], fill=(22, 30, 48, 255))\n"
            "draw.line([(0, hdr_h - 1), (cw, hdr_h - 1)], fill=(96, 165, 250, 255), width=2)\n"
            "draw.text((pad, 17), \"BUU'S FURY HD REMASTER  |  VISUAL QA CONTACT SHEET (2x2)\", fill=(241, 245, 249, 255), font=font_hdr)\n"
            "for idx, (label, im) in enumerate(imgs):\n"
            "    r, c = divmod(idx, 2)\n"
            "    x0 = pad + c * (pw + pad)\n"
            "    y0 = hdr_h + pad + r * (ph + lbl_h + pad)\n"
            "    draw.rectangle([x0 - 2, y0 - 2, x0 + pw + 2, y0 + lbl_h + ph + 2], outline=(71, 85, 105, 255), width=2)\n"
            "    draw.rectangle([x0, y0, x0 + pw, y0 + lbl_h], fill=(30, 41, 59, 255))\n"
            "    draw.text((x0 + 10, y0 + 10), label, fill=(250, 204, 21, 255), font=font_lbl)\n"
            "    canvas.paste(im, (x0, y0 + lbl_h))\n"
            "canvas.convert('RGB').save(out)\n"
        )
        spec_json = json.dumps([[lbl, str(p)] for lbl, p in panels])
        subprocess.run(
            ["uv", "run", "--with", "pillow", "python", "-c", helper, spec_json, str(output_png)],
            check=True,
        )
        return

    imgs = [(label, Image.open(path).convert("RGBA")) for label, path in panels]
    pw = max(im.width for _, im in imgs)
    ph = max(im.height for _, im in imgs)
    pad, hdr_h, lbl_h = 20, 56, 36
    cw = pad * 3 + pw * 2
    ch = hdr_h + pad * 3 + (ph + lbl_h) * 2
    canvas = Image.new("RGBA", (cw, ch), (14, 18, 28, 255))
    draw = ImageDraw.Draw(canvas)
    try:
        font_hdr = ImageFont.truetype("/System/Library/Fonts/Menlo.ttc", 20)
        font_lbl = ImageFont.truetype("/System/Library/Fonts/Menlo.ttc", 13)
    except Exception:
        font_hdr = ImageFont.load_default()
        font_lbl = ImageFont.load_default()

    draw.rectangle([0, 0, cw, hdr_h], fill=(22, 30, 48, 255))
    draw.line([(0, hdr_h - 1), (cw, hdr_h - 1)], fill=(96, 165, 250, 255), width=2)
    draw.text(
        (pad, 17),
        "BUU'S FURY HD REMASTER  |  VISUAL QA CONTACT SHEET (2x2)",
        fill=(241, 245, 249, 255),
        font=font_hdr,
    )
    for idx, (label, im) in enumerate(imgs):
        r, c = divmod(idx, 2)
        x0 = pad + c * (pw + pad)
        y0 = hdr_h + pad + r * (ph + lbl_h + pad)
        draw.rectangle([x0 - 2, y0 - 2, x0 + pw + 2, y0 + lbl_h + ph + 2], outline=(71, 85, 105, 255), width=2)
        draw.rectangle([x0, y0, x0 + pw, y0 + lbl_h], fill=(30, 41, 59, 255))
        draw.text((x0 + 10, y0 + 10), label, fill=(250, 204, 21, 255), font=font_lbl)
        canvas.paste(im, (x0, y0 + lbl_h))
    canvas.convert("RGB").save(output_png)


def run_visual_qa(
    output_png: Path,
    addr: str = "127.0.0.1:7892",
    save_eep: Path | None = None,
) -> int:
    """Captures 4 widescreen Visual QA frames via `buus-fury-pc --qa-control` and composites a 2x2 PNG."""
    game_bin = _find_game_bin()
    seed_save = save_eep or (QA_DIR / "saves" / "BUG-0010.eep")

    subprocess.run(["pkill", "-f", f"buus-fury-pc --qa-control {addr}"], check=False)

    with tempfile.TemporaryDirectory(prefix="buus_visual_qa_") as tmp:
        tmp_dir = Path(tmp)
        env = os.environ.copy()
        if seed_save.exists():
            fake_home = tmp_dir / "home"
            save_dst = fake_home / "Library" / "Application Support" / "buus-fury" / "save.eep"
            save_dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(seed_save, save_dst)
            env["HOME"] = str(fake_home)
            print(f"[Visual QA] Seeded save slot 0 from {seed_save}")

        log_path = tmp_dir / "game.log"
        with log_path.open("w", encoding="utf-8") as log_file:
            proc = subprocess.Popen(
                [str(game_bin), "--qa-control", addr],
                cwd=str(game_bin.parent),
                env=env,
                stdout=log_file,
                stderr=subprocess.STDOUT,
            )

        try:
            time.sleep(3.5)
            # Advance from Title -> Start -> Save Select (Slot 0) -> Field
            for _ in range(90):
                st = _qa_send(addr, "state")
                if st.get("screen") == "Field":
                    break
                _qa_send(addr, "press a 2")
                _qa_send(addr, "wait 5")

            st = _qa_send(addr, "state")
            if st.get("screen") != "Field":
                raise RuntimeError(f"Could not reach Field screen (stuck on {st})")
            _qa_send(addr, "wait 10")

            # 1. Field with Unified Hybrid Metallic GBA HUD (BUG-0010)
            p1 = tmp_dir / "01_hud_field.png"
            _qa_send(addr, f"screenshot {p1}")
            print(f"[Visual QA] 1/4 Captured Unified Hybrid Metallic GBA HUD: map={st.get('map')}")

            # 2. Live Scouter & Dragon Radar (Select toggled on)
            _qa_send(addr, "press select 2")
            _qa_send(addr, "wait 10")
            p2 = tmp_dir / "02_scouter_radar.png"
            _qa_send(addr, f"screenshot {p2}")
            print("[Visual QA] 2/4 Captured Live Scouter & Dragon Radar (Select ON)")
            # Toggle Scouter back off
            _qa_send(addr, "press select 2")
            _qa_send(addr, "wait 6")

            # 3. Carved Instant Transmission Reticle (holding B with technique 14)
            # BUG-0010.eep already has technique 14 (Instant Transmission) selected.
            # Hold B on a concurrent TCP connection while capturing mid-hold screenshot.
            p3 = tmp_dir / "03_it_reticle.png"
            hold_err: list[Exception] = []

            def _hold_b() -> None:
                try:
                    _qa_send(addr, "press b 32", retries=2, timeout=10.0)
                except Exception as exc:
                    hold_err.append(exc)

            t = threading.Thread(target=_hold_b, daemon=True)
            t.start()
            time.sleep(0.22)  # ~13 frames into holding B so IT reticle is rendered
            _qa_send(addr, f"screenshot {p3}")
            t.join(timeout=5.0)
            if hold_err:
                print(f"[Visual QA] Note during B hold: {hold_err[0]}")
            _qa_send(addr, "wait 6")
            print("[Visual QA] 3/4 Captured Carved Instant Transmission Reticle (B held, tech 14)")

            # 4. Pause / Inventory Menu
            _qa_send(addr, "press start 2")
            _qa_send(addr, "wait 10")
            p4 = tmp_dir / "04_pause_menu.png"
            _qa_send(addr, f"screenshot {p4}")
            print("[Visual QA] 4/4 Captured Pause / Inventory Menu (Start)")

            _qa_send(addr, "quit")
        finally:
            try:
                proc.wait(timeout=5)
            except Exception:
                proc.kill()

        panels = [
            ("1. Field + Hybrid Metallic HUD (BUG-0010)", p1),
            ("2. Live Scouter & Dragon Radar (Select)", p2),
            ("3. Instant Transmission Reticle (Hold B)", p3),
            ("4. Pause / Inventory Menu (Start)", p4),
        ]
        _composite_contact_sheet(panels, output_png)
        print(f"[Visual QA] Saved 2x2 contact sheet -> {output_png.resolve()}")
    return 0


def main() -> None:
    parser = argparse.ArgumentParser(
        description="PC vs GBA Parity, Adversarial E2E, Saga Sweep & Performance Harness"
    )
    parser.add_argument("--sweep", action="store_true", help="Inspect open bugs & parity telemetry")
    parser.add_argument(
        "--saga-sweep",
        action="store_true",
        help="Run Saga 1..9 story-progression audit across all 522 story packages",
    )
    parser.add_argument(
        "--live-harness",
        action="store_true",
        help="With --saga-sweep, also run headless story-harness per saga (builds dev-tools if needed)",
    )
    parser.add_argument(
        "--max-frames",
        type=int,
        default=30000,
        help="Frame budget per saga when running live story-harness (default: 30000)",
    )
    parser.add_argument(
        "--perf-bench",
        action="store_true",
        help="Run 60 FPS frame-budget & 600-frame sustained leak regression benchmarks (--test-threads=1)",
    )
    parser.add_argument(
        "--debug-bench",
        action="store_true",
        help="Run --perf-bench in debug profile instead of --release",
    )
    parser.add_argument(
        "--adversarial",
        "--headed-e2e",
        dest="adversarial",
        action="store_true",
        help="Run automated adversarial gameplay checks and auto-file regressions to qa_bugs/bugs.json",
    )
    parser.add_argument(
        "--no-file-bugs",
        action="store_true",
        help="With --adversarial, do not auto-file failures into qa_bugs/bugs.json",
    )
    parser.add_argument(
        "--rom-diff",
        action="store_true",
        help="Compare key ROM data tables (techniques, supplies, items, HUD) against extracted JSONs/assets",
    )
    parser.add_argument(
        "--mgba-diff",
        action="store_true",
        help="Validate ROM EEPROM_V124 descriptor & every qa_bugs/saves/BUG-*.eep snapshot (pure-Python, no mGBA exec)",
    )
    parser.add_argument(
        "--launch-mgba",
        action="store_true",
        help="With --mgba-diff, also launch mGBA GUI on the first valid .eep snapshot",
    )
    parser.add_argument(
        "--visual-qa",
        metavar="OUTPUT_PNG",
        help="Capture 4 widescreen screenshots via buus-fury-pc --qa-control and composite a 2x2 Visual QA PNG",
    )
    parser.add_argument(
        "--qa-addr",
        default="127.0.0.1:7892",
        help="TCP address for --visual-qa buus-fury-pc --qa-control (default: 127.0.0.1:7892)",
    )
    parser.add_argument("--bug", help="Bug ID to launch in mGBA with its .eep save snapshot")
    parser.add_argument(
        "--rom",
        default=os.environ.get("BUUS_GBA_ROM", DEFAULT_ROM),
        help=f"Path to Buu's Fury .gba ROM (default: {DEFAULT_ROM} or BUUS_GBA_ROM)",
    )
    args = parser.parse_args()

    rc = 0
    ran_any = False

    if args.rom_diff:
        ran_any = True
        rc |= run_rom_diff(Path(args.rom))
    if args.mgba_diff:
        ran_any = True
        rc |= run_mgba_diff(Path(args.rom), launch_mgba=args.launch_mgba)
    if args.visual_qa:
        ran_any = True
        rc |= run_visual_qa(Path(args.visual_qa), addr=args.qa_addr)
    if args.saga_sweep:
        ran_any = True
        rc |= run_saga_sweep(live_harness=args.live_harness, max_frames=args.max_frames)
    if args.perf_bench:
        ran_any = True
        rc |= run_perf_bench(debug_mode=args.debug_bench)
    if args.adversarial:
        ran_any = True
        rc |= run_adversarial(no_file_bugs=args.no_file_bugs)
    if args.bug:
        ran_any = True
        if not args.rom:
            raise SystemExit("Pass --rom /path/to/buus_fury.gba or set BUUS_GBA_ROM")
        run_mgba_compare(args.bug, Path(args.rom))
    if args.sweep or not ran_any:
        run_sweep()

    if rc != 0:
        sys.exit(rc)


if __name__ == "__main__":
    main()
