#!/usr/bin/env python3
"""CLI for coding agents & humans to inspect, sync, and clear Buu's Fury QA bug reports.

Usage:
  uv run python scripts/bugs.py list [--all]
  uv run python scripts/bugs.py fix BUG-0001 "Unlinked OneShot zone 0" [--hub http://localhost:8787]
  uv run python scripts/bugs.py reopen BUG-0001
  uv run python scripts/bugs.py clear-fixed
  uv run python scripts/bugs.py md
  uv run python scripts/bugs.py pull [--hub http://localhost:8787]
"""

from __future__ import annotations

import argparse
import json
import os
import re
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "qa_bugs"
JSON_PATH = ROOT / "bugs.json"
MD_PATH = ROOT / "BUGS.md"


def load_store() -> dict:
    if not JSON_PATH.exists():
        return {"next_id": 1, "bugs": []}
    return json.loads(JSON_PATH.read_text(encoding="utf-8"))


def _compute_next_id(bugs: list[dict], current_next: int = 1) -> int:
    max_num = max(0, current_next - 1)
    for b in bugs:
        m = re.match(r"^BUG-(\d+)$", str(b.get("id", "")), re.IGNORECASE)
        if m:
            max_num = max(max_num, int(m.group(1)))
    return max_num + 1


def save_store(store: dict) -> None:
    ROOT.mkdir(parents=True, exist_ok=True)
    store["next_id"] = _compute_next_id(store.get("bugs", []), int(store.get("next_id", 1)))
    JSON_PATH.write_text(json.dumps(store, indent=2) + "\n", encoding="utf-8")
    abs_root = ROOT.resolve()
    open_bugs = [b for b in store["bugs"] if b.get("status") == "open"]
    fixed_bugs = [b for b in store["bugs"] if b.get("status") != "open"]
    lines = [
        "# Buu's Fury QA Bug Queue",
        "",
        "Generated automatically by the in-game `F2` Bug Reporter and `scripts/bugs.py`.",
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
            t = b.get("telemetry", {}) or {}
            m = t.get("map", [0, 0, 0])
            p = t.get("player_pixels", [0, 0])
            hp = t.get("hp", [0, 0])
            shot_rel = b.get("screenshot") or ""
            shot = abs_root / shot_rel if shot_rel else abs_root
            votes = b.get("votes")
            prio = b.get("priority_score")
            meta_suffix = ""
            if votes is not None and prio is not None:
                meta_suffix = f" P{prio} ({votes}x)"
            lines.append(
                f"- [ ] **{b['id']}** `[{b['category']}]`{meta_suffix} Map `({m[0]},{m[1]},{m[2]})` @ `({p[0]},{p[1]})` "
                f"Tech `{t.get('active_technique', 0)}` HP `{hp[0]}/{hp[1]}`"
            )
            lines.append(f"  - Note: {b.get('note', '')}")
            if shot_rel:
                lines.append(f"  - Screenshot: [{shot_rel}](file://{shot})")
            if b.get("reporters"):
                lines.append(f"  - Reporters: {', '.join(b['reporters'])}")
        lines.append("")
    lines.append(f"## Fixed / Cleared ({len(fixed_bugs)})")
    lines.append("")
    if not fixed_bugs:
        lines.append("_No cleared bugs yet._")
    else:
        for b in fixed_bugs:
            res = b.get("resolution") or "Fixed"
            lines.append(f"- [x] **{b['id']}** `[{b['category']}]` {b.get('note', '')} -> _{res}_")
    MD_PATH.write_text("\n".join(lines) + "\n", encoding="utf-8")


def resolve_hub_url(cli_hub: str | None) -> str | None:
    raw = (cli_hub or os.environ.get("BUUS_BUG_HUB_URL") or "").strip()
    return raw.rstrip("/") if raw else None


def http_json(url: str, method: str = "GET", payload: dict | None = None, timeout: float = 10.0) -> dict:
    data = None
    headers = {"Accept": "application/json"}
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def download_artifact(hub_url: str, rel_path: str) -> bool:
    if not rel_path:
        return False
    target = ROOT / rel_path
    target.parent.mkdir(parents=True, exist_ok=True)
    url = f"{hub_url}/data/{urllib.parse.quote(rel_path, safe='/')}"
    try:
        with urllib.request.urlopen(url, timeout=10.0) as resp:
            target.write_bytes(resp.read())
        return True
    except (urllib.error.URLError, OSError):
        return False


def pull_from_hub(store: dict, hub_url: str, status: str = "open") -> tuple[int, int]:
    query = f"?status={urllib.parse.quote(status)}" if status else ""
    data = http_json(f"{hub_url}/api/bugs{query}")
    remote_bugs = data.get("bugs", [])

    by_id: dict[str, dict] = {b["id"]: b for b in store["bugs"]}
    added = 0
    updated = 0

    for rb in remote_bugs:
        bug_id = rb["id"]
        shot_rel = rb.get("screenshot_path") or ""
        save_rel = rb.get("save_path") or ""

        if shot_rel and not (ROOT / shot_rel).exists():
            download_artifact(hub_url, shot_rel)
        if save_rel:
            download_artifact(hub_url, save_rel)

        merged_entry = {
            "id": bug_id,
            "status": rb.get("status", "open"),
            "category": rb.get("category", "BUG"),
            "note": rb.get("note", ""),
            "screenshot": shot_rel,
            "telemetry": rb.get("telemetry") or {},
            "created_at": rb.get("created_at", int(time.time())),
            "updated_at": rb.get("updated_at", int(time.time())),
            "votes": rb.get("votes", 1),
            "priority_score": rb.get("priority_score", 3),
            "reporters": rb.get("reporters") or [],
            "platforms": rb.get("platforms") or [],
            "hub_signature": rb.get("signature"),
        }
        if save_rel:
            merged_entry["save"] = save_rel
        if rb.get("fixed_at"):
            merged_entry["fixed_at"] = rb["fixed_at"]
        if rb.get("resolution"):
            merged_entry["resolution"] = rb["resolution"]

        if bug_id in by_id:
            existing = by_id[bug_id]
            existing.update(merged_entry)
            updated += 1
        else:
            store["bugs"].append(merged_entry)
            by_id[bug_id] = merged_entry
            added += 1

    store["bugs"].sort(
        key=lambda b: (
            0 if b.get("status") == "open" else 1,
            -int(b.get("priority_score", 0)),
            str(b.get("id", "")),
        )
    )
    save_store(store)
    return added, updated


def sync_fix_to_hub(hub_url: str, bug_id: str, resolution: str, fixer: str | None = None) -> dict:
    payload: dict[str, str] = {"resolution": resolution}
    if fixer:
        payload["fixer"] = fixer
    url = f"{hub_url}/api/bugs/{urllib.parse.quote(bug_id)}/fix"
    return http_json(url, method="POST", payload=payload)


def main() -> None:
    parser = argparse.ArgumentParser(description="Manage Buu's Fury in-game QA bug queue.")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_list = sub.add_parser("list", help="List open (or all) bug reports")
    p_list.add_argument("--all", action="store_true", help="Include fixed/cleared bugs")

    p_fix = sub.add_parser("fix", help="Mark a bug fixed and auto-clear it in-game (and sync to Bug Hub)")
    p_fix.add_argument("id", help="Bug ID (e.g. BUG-0001)")
    p_fix.add_argument("resolution", help="Short summary of the fix")
    p_fix.add_argument("--hub", default=None, help="Bug Hub URL (or set BUUS_BUG_HUB_URL)")
    p_fix.add_argument("--fixer", default=None, help="Optional fixer name for Discord resolution embed")

    p_reopen = sub.add_parser("reopen", help="Reopen a previously fixed bug")
    p_reopen.add_argument("id", help="Bug ID (e.g. BUG-0001)")

    sub.add_parser("clear-fixed", help="Remove all fixed bugs from bugs.json")
    sub.add_parser("md", help="Regenerate qa_bugs/BUGS.md from qa_bugs/bugs.json")

    p_pull = sub.add_parser("pull", help="Pull open community bugs from the Central Bug Hub")
    p_pull.add_argument("--hub", default=None, help="Bug Hub URL (or set BUUS_BUG_HUB_URL)")
    p_pull.add_argument("--all", action="store_true", help="Pull both open and fixed bugs from the hub")

    args = parser.parse_args()
    store = load_store()

    if args.cmd == "list":
        bugs = store["bugs"] if args.all else [b for b in store["bugs"] if b.get("status") == "open"]
        if not bugs:
            print("No bugs in queue.")
            return
        for b in bugs:
            t = b.get("telemetry", {}) or {}
            m = t.get("map", [0, 0, 0])
            p = t.get("player_pixels", [0, 0])
            prio_str = f" P{b['priority_score']} ({b.get('votes', 1)}x)" if "priority_score" in b else ""
            print(
                f"{b['id']} [{b['status'].upper()}] [{b['category']}]{prio_str} "
                f"map=({m[0]},{m[1]},{m[2]}) pos=({p[0]},{p[1]}) tech={t.get('active_technique', 0)}"
            )
            print(f"  note: {b.get('note', '')}")
            if b.get("screenshot"):
                print(f"  shot: {(ROOT / b.get('screenshot', '')).resolve()}")
            if b.get("resolution"):
                print(f"  fix:  {b['resolution']}")
    elif args.cmd == "fix":
        found_local = False
        for b in store["bugs"]:
            if b["id"] == args.id:
                b["status"] = "fixed"
                b["fixed_at"] = int(time.time())
                b["resolution"] = args.resolution
                save_store(store)
                found_local = True
                print(f"Cleared {args.id}: {args.resolution}")
                break

        hub_url = resolve_hub_url(args.hub)
        if hub_url:
            try:
                sync_fix_to_hub(hub_url, args.id, args.resolution, args.fixer)
                print(f"Synced fix for {args.id} to Bug Hub ({hub_url})")
            except urllib.error.HTTPError as exc:
                raise SystemExit(f"Hub sync failed ({exc.code}): {exc.read().decode('utf-8', 'ignore')}")
            except urllib.error.URLError as exc:
                raise SystemExit(f"Hub sync failed: {exc.reason}")
        elif not found_local:
            raise SystemExit(f"Bug {args.id} not found")
    elif args.cmd == "reopen":
        for b in store["bugs"]:
            if b["id"] == args.id:
                b["status"] = "open"
                b.pop("fixed_at", None)
                b.pop("resolution", None)
                save_store(store)
                print(f"Reopened {args.id}")
                return
        raise SystemExit(f"Bug {args.id} not found")
    elif args.cmd == "clear-fixed":
        before = len(store["bugs"])
        store["bugs"] = [b for b in store["bugs"] if b.get("status") == "open"]
        save_store(store)
        print(f"Removed {before - len(store['bugs'])} fixed bug(s).")
    elif args.cmd == "md":
        save_store(store)
        print(f"Regenerated {MD_PATH}")
    elif args.cmd == "pull":
        hub_url = resolve_hub_url(args.hub)
        if not hub_url:
            raise SystemExit("Provide --hub <url> or set BUUS_BUG_HUB_URL")
        try:
            added, updated = pull_from_hub(store, hub_url, status="" if args.all else "open")
        except urllib.error.HTTPError as exc:
            raise SystemExit(f"Hub pull failed ({exc.code}): {exc.read().decode('utf-8', 'ignore')}")
        except urllib.error.URLError as exc:
            raise SystemExit(f"Hub pull failed: {exc.reason}")
        print(f"Pulled from {hub_url}: {added} added, {updated} updated -> {MD_PATH}")


if __name__ == "__main__":
    main()
