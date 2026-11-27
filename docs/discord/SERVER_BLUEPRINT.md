# Buu's Fury Community Discord Server Blueprint

Copy-paste setup guide for the official **Buu's Fury Native Port** Discord community, Co-Op lobby, and automated Bug Hub integration.

---

## 1. Channel Hierarchy

Organize the server into 4 clean categories:

### Category: START HERE
- `#welcome-and-rules` (Read-only) - Server rules, quickstart links, and how to grab roles.
- `#announcements` (Announcement / Read-only) - Major milestones, playtest events, and release drops.
- `#downloads` (Read-only) - Latest PC (macOS / Windows / Linux) and Android builds + SHA256 checksums.

### Category: PLAY & CO-OP
- `#co-op-lobby` - Post Tailscale / LAN host addresses, organize 2P-4P co-op runs, and share `--name` tags.
- `#screenshots-and-clips` - Gameplay captures, boss fights, speedrun splits, and funny moments.

### Category: QA & LIVE BUG HUB
- `#bug-reports` - Automated live feed from `services/bug-hub/` (new tickets in orange/red, resolved tickets in green) plus community triage discussion.
- `#dev-changelog` (Read-only / Webhook) - Automated resolution announcements and commit highlights.

### Category: ENGINEERING & RE PARITY
- `#ida-and-re-parity` - GBA ROM disassembly notes, RAM address verification, map/script parity diffs, and animation timing research.

---

## 2. Role Matrix

| Role | Color | Permissions & Scope | How to Get It |
| --- | --- | --- | --- |
| `@Core Dev` | `#f59e0b` (SSJ Gold) | Admin / Manage Channels, Webhooks, Releases | Project maintainers |
| `@RE / IDA Contributor` | `#a855f7` (Majin Purple) | Pin messages in `#ida-and-re-parity`, create threads | Verified ROM parity PR or disassembly writeup |
| `@QA Playtester` | `#f97316` (Gi Orange) | Create threads in `#bug-reports`, attach saves/logs | Submit 1+ valid in-game `F2` bug report |
| `@Co-Op Host` | `#38bdf8` (Ki Cyan) | Priority speaker in voice, pin active session in `#co-op-lobby` | Self-assign or host a playtest session |
| `@Community` | `#94a3b8` (Slate) | Standard chat, media uploads, voice | Assigned on accepting rules |

---

## 3. Copy-Paste Welcome Message (`#welcome-and-rules`)

```markdown
# Welcome to the Buu's Fury Native Port Community!

This server is the home for testing, co-op play, reverse-engineering parity, and live bug triage for the native PC & Android engine.

### Quick Links
- Grab the latest build in #downloads
- Find a co-op partner in #co-op-lobby
- Press **F2** in-game (or tap the Bug icon on Android) to submit screenshots + telemetry straight to #bug-reports
- Watch live fixes land in #dev-changelog

### Server Rules
1. **No ROM sharing or piracy links.** Bring your own legally dumped GBA cartridge assets. Requests or links to copyrighted ROMs will be removed immediately.
2. **Keep bug reports actionable.** Use the in-game `F2` reporter whenever possible so map coordinates, HP/Ki, screenshot, and `.eep` save attach automatically.
3. **Be respectful and grounded.** Critique code and gameplay parity, never people.
4. **Stay on topic per channel.** Keep disassembly and IDA/Ghidra notes in #ida-and-re-parity and session invites in #co-op-lobby.
```

---

## 4. Tailscale / LAN Co-Op Host & Join Quickstart

The native client supports direct UDP/TCP co-op sessions over LAN or a zero-config Tailscale mesh VPN.

### Host a Session
```bash
# LAN or Tailscale (binds all interfaces on port 7777 by default)
./buus-fury-pc --host 0.0.0.0:7777 --name "Goku"

# Optional: unlock co-op immediately without waiting for the story gate
./buus-fury-pc --host 0.0.0.0:7777 --name "Goku" --coop-unlock-now
```

### Join a Session
Replace `<HOST_IP>` with the host's LAN IP (e.g. `192.168.1.10`) or Tailscale IP (e.g. `100.x.y.z`):
```bash
./buus-fury-pc --join <HOST_IP>:7777 --name "Vegeta"
```

### Posting in `#co-op-lobby`
```text
Host: Goku
Address: 100.64.12.34:7777 (Tailscale)
Build: v0.x.y
Goal: West City -> Babidi's Ship run (co-op unlocked)
```

---

## 5. Connecting `services/bug-hub/` + Discord Webhooks

### Step 1: Create Discord Webhooks
1. In Discord, open **Server Settings -> Integrations -> Webhooks**.
2. Create a webhook for `#bug-reports` and copy its URL (`BUUS_DISCORD_BUGS_WEBHOOK`).
3. Create a second webhook for `#dev-changelog` and copy its URL (`BUUS_DISCORD_CHANGELOG_WEBHOOK`).

### Step 2: Launch the Central Bug Hub (Bun + SQLite)
```bash
cd services/bug-hub

export PORT=8787
export BUUS_BUG_HUB_PUBLIC_URL="https://bugs.yourdomain.com"
export BUUS_DISCORD_BUGS_WEBHOOK="https://discord.com/api/webhooks/..."
export BUUS_DISCORD_CHANGELOG_WEBHOOK="https://discord.com/api/webhooks/..."

bun run start
```

Verify the server is healthy:
```bash
curl http://127.0.0.1:8787/api/health
# {"ok":true,"open":0,"fixed":0,"total":0}
```
Open `http://127.0.0.1:8787/` in a browser to view the live dark-mode DBZ Bug Board.

### Step 3: Pull & Resolve Bugs from the Dev CLI (`scripts/bugs.py`)
```bash
# Point CLI at your Bug Hub (or pass --hub per command)
export BUUS_BUG_HUB_URL="http://127.0.0.1:8787"

# Pull open community bugs (with screenshots + .eep saves) into qa_bugs/
uv run python scripts/bugs.py pull

# Inspect the prioritized queue
uv run python scripts/bugs.py list

# Mark a ticket fixed locally AND broadcast the green RESOLVED embed to Discord
uv run python scripts/bugs.py fix BUG-0001 "Fixed OneShot zone warp trigger" --fixer "fource"
```

### API Endpoints Reference
- `POST /api/bugs` - Ingests reports from PC/Android clients, auto-deduplicates open tickets by `(map, screen, category, keywords)`, increments votes, updates `severity * votes` priority, and posts orange/red Discord embeds for new tickets.
- `GET /api/bugs?status=open|fixed&since=<epoch>` - Returns priority-sorted tickets and delta updates.
- `POST /api/bugs/:id/fix` - Marks ticket `fixed`, records resolution, and posts green Discord embeds to `#bug-reports` and `#dev-changelog`.
- `GET /api/health` - Returns `{ ok, open, fixed, total }`.
- `GET /` - Live HTML Bug Board dashboard.
