#!/usr/bin/env python3
"""Official LogMMO Discord Server & Webhook Provisioner (Discord REST API v10).

Creates all LogMMO categories, text/voice channels, roles, and webhooks (#downloads,
#bug-reports), and optionally syncs DISCORD_RELEASE_WEBHOOK_URL to GitHub Secrets.

Usage:
    DISCORD_BOT_TOKEN="..." DISCORD_GUILD_ID="..." uv run python scripts/setup_discord_server.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import urllib.error
import urllib.request
from typing import Any

API_BASE = "https://discord.com/api/v10"

ROLES = [
    {"name": "Core Dev", "color": 0xF59E0B, "hoist": True},
    {"name": "Alpha Playtester", "color": 0x38BDF8, "hoist": True},
    {"name": "Z-Fighter", "color": 0x34D399, "hoist": False},
]

LAYOUT = [
    (
        "WELCOME & RELEASES",
        [
            ("welcome", 0, "Welcome to LogMMO! Download links, BYOR guide, and rules."),
            ("announcements", 0, "Official LogMMO announcements and milestones."),
            ("downloads", 0, "Automated GitHub Releases for macOS, Windows, Linux, and Android."),
            ("patch-notes", 0, "Release changelogs and parity milestones."),
        ],
    ),
    (
        "PLAY & CO-OP",
        [
            ("general", 0, "Hang out, share screenshots, and talk Legacy of Goku / Buu's Fury."),
            ("co-op-lfg", 0, "Find co-op partners and post room codes."),
            ("screenshots", 0, "Share 16:9 HD moments, boss fights, and Scouter scans."),
            ("Other World Lobby", 2, None),
            ("Tournament Ring Voice", 2, None),
            ("Co-Op Squad Voice", 2, None),
        ],
    ),
    (
        "DEV & QA",
        [
            ("bug-reports", 0, "Synced with LogMMO in-game F2 Bug Hub & GitHub Issues."),
            ("feature-ideas", 0, "Suggest MMO, HUD, voice chat, and crossplay features."),
            ("dev-logs", 0, "Reverse-engineering notes, parity proofs, and CI updates."),
        ],
    ),
]


def api_request(token: str, method: str, path: str, payload: dict[str, Any] | None = None) -> Any:
    url = f"{API_BASE}{path}"
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    req = urllib.request.Request(
        url,
        data=data,
        method=method,
        headers={
            "Authorization": f"Bot {token}",
            "Content-Type": "application/json",
            "User-Agent": "LogMMO-Provisioner/1.0",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            raw = resp.read().decode("utf-8")
            return json.loads(raw) if raw else None
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"Discord API {method} {path} failed ({exc.code}): {body}") from exc


def main() -> int:
    token = os.environ.get("DISCORD_BOT_TOKEN", "").strip()
    guild_id = os.environ.get("DISCORD_GUILD_ID", "").strip()
    if not token or not guild_id:
        print(
            "Error: set DISCORD_BOT_TOKEN and DISCORD_GUILD_ID environment variables.",
            file=sys.stderr,
        )
        return 2

    existing_roles = {r["name"]: r["id"] for r in api_request(token, "GET", f"/guilds/{guild_id}/roles")}
    for role in ROLES:
        if role["name"] not in existing_roles:
            api_request(token, "POST", f"/guilds/{guild_id}/roles", role)
            print(f"[role] created {role['name']}")

    existing_channels = api_request(token, "GET", f"/guilds/{guild_id}/channels")
    cat_by_name = {c["name"].upper(): c["id"] for c in existing_channels if c["type"] == 4}
    chan_by_name = {c["name"]: c["id"] for c in existing_channels if c["type"] in (0, 2)}

    for cat_name, channels in LAYOUT:
        cat_id = cat_by_name.get(cat_name.upper())
        if not cat_id:
            created = api_request(
                token, "POST", f"/guilds/{guild_id}/channels", {"name": cat_name, "type": 4}
            )
            cat_id = created["id"]
            print(f"[category] created {cat_name}")
        for name, ctype, topic in channels:
            if name not in chan_by_name:
                body: dict[str, Any] = {"name": name, "type": ctype, "parent_id": cat_id}
                if topic:
                    body["topic"] = topic
                created = api_request(token, "POST", f"/guilds/{guild_id}/channels", body)
                chan_by_name[name] = created["id"]
                print(f"  [channel] created #{name}")

    webhooks: dict[str, str] = {}
    for ch_name, wh_name in [("downloads", "LogMMO Releases"), ("bug-reports", "LogMMO Bug Hub")]:
        ch_id = chan_by_name.get(ch_name)
        if not ch_id:
            continue
        existing_wh = api_request(token, "GET", f"/channels/{ch_id}/webhooks")
        match = next((w for w in existing_wh if w.get("name") == wh_name), None)
        if not match:
            match = api_request(token, "POST", f"/channels/{ch_id}/webhooks", {"name": wh_name})
            print(f"[webhook] created {wh_name} on #{ch_name}")
        if match and match.get("url"):
            webhooks[ch_name] = match["url"]

    if "downloads" in webhooks:
        res = subprocess.run(
            ["gh", "secret", "set", "DISCORD_RELEASE_WEBHOOK_URL", "--repo", "4cecoder/logmmo"],
            input=webhooks["downloads"],
            text=True,
            check=False,
        )
        if res.returncode == 0:
            print("[github] synced DISCORD_RELEASE_WEBHOOK_URL to 4cecoder/logmmo secrets!")

    print("Done! Discord server provisioned cleanly.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
