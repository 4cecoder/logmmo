# LogMMO MMO & Co-Op Storymode Architecture Guide

This guide explains how LogMMO combines a **SpacetimeDB server-authoritative backend** (`services/mmo-server`), a **LAN/Tailnet & Cloud Co-Op client** (`crates/game/src/net_coop.rs`), and the **11-Saga Co-Op Storymode Manifest** (`crates/game/data/coop-story-sagas.json`) so players and contributors can run, test, and extend multiplayer immediately.

---

## 1. High-Level Architecture

```
+-------------------------------------------------------------+
|                 LogMMO Client (buus-fury-pc)                |
|  - FieldScene & FlagSet (story progression)                 |
|  - NetCoop (LAN/Tailnet TCP JSON-lines + HUD roster)        |
|  - CoopStorySync & CloudSaveEnvelope (wire contracts)       |
|  - coop-story-sagas.json (all 11 Buu's Fury sagas)          |
+------------------------------+------------------------------+
                               |
              +----------------+----------------+
              |                                 |
              v                                 v
+---------------------------+     +-----------------------------+
| LAN / Tailnet Host Mode   |     | SpacetimeDB MMO Hub         |
| (`--host` / `--join`)     |     | (`services/mmo-server`)     |
| - 1..5 exclusive Z-Roster |     | - Sharded Open World (150/s)|
| - Worldwide map roaming   |     | - Discord OAuth Accounts    |
| - Shared FlagSet sync     |     | - Cloud Save Slots (0..2)   |
|                           |     | - Co-Op Rooms (6-char code) |
|                           |     | - Shared Bosses & Zone Chat |
+---------------------------+     +-----------------------------+
```

---

## 2. SpacetimeDB Backend Schema (`services/mmo-server/src/lib.rs`)

### Tables
| Table Struct | Key | Purpose |
| :--- | :--- | :--- |
| `PlayerAccount` | `identity` (`discord_user_id` unique) | Links SpacetimeDB identity to Discord username, avatar, and playtime. |
| `CloudSaveSlot` | `(discord_user_id, slot_index 0..=2)` | Cross-device save blob + 64-hex SHA-256 checksum + saga/map metadata. |
| `CoopRoom` | `room_code` (6-char uppercase) | Host-authoritative storymode room (`max_players` default 4, max 5), shared story flags JSON, voice mute list. |
| `WorldPlayerState` | `identity` | Live map `(area_id, map_id, sub_id)`, `(x, y)`, facing, animation, SSJ flag, HP/KI, shard ID, room code (`"GLOBAL"` or 6-char room). |
| `SharedBossState` | `(room_code, area_id, map_id, boss_slot)` | Server-authoritative boss HP, 3-tier phase (`>66%`, `34..66%`, `<=33%`), and defeat status. |
| `ZoneChatMessage` | `id` (monotonic) | Room + area scoped zone chat (ring-buffered at 512 messages, 240 chars max). |

### Reducers
1. `link_discord_account`: Links or updates a Discord profile while enforcing unique `discord_user_id` across identities.
2. `sync_cloud_save`: Validates slot index (`0..=2`), non-empty save blob, and 64-hex SHA-256 digest before upserting.
3. `create_coop_room`: Creates a 6-character alphanumeric room (`default max_players = 4`, clamped `1..=5`) with `allow_helper_story_advance = false`.
4. `join_coop_room`: Enforces room capacity and moves the player into the room.
5. `leave_coop_room`: Removes the player, returns them to `"GLOBAL"`, promotes the next member if the host left, or closes the room when empty.
6. `update_player_state`: Applies server-authoritative speed-hack validation (`MAX_STEP_PIXELS_PER_TICK = 24`) on same-map movement and clamps HP/KI/level.
7. `sync_story_flag`: Host-authoritative anti-grief guard; updates `shared_story_flags_json` as a sorted, deduplicated JSON array.
8. `damage_shared_boss`: Enforces helper boss damage permissions, subtracts damage, advances boss phase (`1 -> 2 -> 3`), and marks `defeated = true` at `0` HP.
9. `send_zone_chat`: Appends a validated chat message scoped to `(room_code, area_id)`.

### Anti-Cheat & Anti-Grief Guarantees
- **Speed-Hack Guard**: Same-map pixel deltas above `24px/tick` are rejected with `MmoError::SpeedHack`.
- **Host-Authoritative Story Progression**: Non-host helpers can fight shared bosses and roam freely, but cannot advance story flags or trigger story warps unless `allow_helper_story_advance` is explicitly enabled.
- **Spatial Proximity Voice**: `voice_gain(listener, speaker)` computes smoothstep falloff (`1.0` within `48px`, `0.0` beyond `260px`) and returns `0.0` across different rooms, shards, maps, or muted peers.

### Server-Side Saga Manifest Validation
The hub is standalone (its own `Cargo.toml`/`Cargo.lock`, no workspace dependencies), so it
vendors `services/mmo-server/data/coop-story-sagas.json` byte-for-byte from the canonical
client copy and embeds it via `include_str!`. `coop_saga_manifest()` parses and validates it
once at first access (`SagaCoopManifest::validate`: format tag `logmmo-coop-sagas-1`, exactly
11 sagas with ordered IDs `1..=11`, non-empty metadata/bosses/rosters, `recommended_level`
in `60..=250`, and `prologue_locked` only on saga 1). `create_coop_room` rejects any
`saga_id` the manifest does not know. Unit tests assert the vendored copy never drifts from
`crates/game/data/coop-story-sagas.json` and stays aligned with
`crates/formats/data/saga-starts.json` (saga 10 is exempt until its ROM stage spawn is decoded).

### Client <-> Hub Wire Contracts
- `net_coop::SharedBossSnapshot` on the client mirrors the hub's `SharedBossSnapshot`
  (`SharedBossState::snapshot()`); `MmoWorldState::room_active_bosses(room_code)` and
  `MmoWorldState::room_story_flags(room_code)` feed `CoopStorySync.active_bosses` and
  `CoopStorySync.shared_flags`.
- `net_coop::CloudSaveEnvelope` on the client mirrors the hub's `CloudSaveEnvelope`:
  uploads decode through `CloudSaveEnvelope::into_sync_input()` into the
  `sync_cloud_save` reducer payload; downloads rebuild the envelope from the stored
  `CloudSaveSlot` via `CloudSaveEnvelope::from_cloud_slot`, and
  `MmoWorldState::latest_cloud_save` selects the newest slot for cross-device restore.

---

## 3. Running & Testing Locally

Always keep cargo build artifacts outside the repo when working in worktrees or CI:

### A. Test the SpacetimeDB MMO Server (No Daemon Needed)
```bash
CARGO_TARGET_DIR=/tmp/logmmo-mmo-target \
  cargo test --manifest-path services/mmo-server/Cargo.toml
```

### B. Publish to a Local SpacetimeDB Instance
```bash
spacetime start
spacetime publish logmmo-hub --project-path services/mmo-server
```

### C. Test the Game Client Co-Op & Saga Manifest
```bash
CARGO_TARGET_DIR=/tmp/logmmo-mmo-target cargo test -p buus-fury-pc --lib net_coop
CARGO_TARGET_DIR=/tmp/logmmo-mmo-target cargo clippy -p buus-fury-pc -- -D warnings
```

### D. Test 2-Player Co-Op Storymode on One Machine
1. Start the **Host** (Player 1, leads as Goku until prologue flag `13` completes):
   ```bash
   CARGO_TARGET_DIR=/tmp/logmmo-mmo-target \
     cargo run -p buus-fury-pc -- --host 127.0.0.1:7777 --player-name GokuHost
   ```
2. Start **Client 2** (Player 2, requests Vegeta once prologue completes):
   ```bash
   CARGO_TARGET_DIR=/tmp/logmmo-mmo-target \
     cargo run -p buus-fury-pc -- --join 127.0.0.1:7777 --player-name VegetaP2
   ```
3. Press **F6** after the Other World prologue finishes (story flag `13`) to cycle to any unclaimed Z-Fighter (`Goku`, `Gohan`, `Vegeta`, `Goten`, `Trunks`). Both players can roam different maps independently while sharing campaign flags.

---

## 4. Contributing New Saga Bosses & Story Events

All 11 sagas of *Dragon Ball Z: Buu's Fury* are registered in [`crates/game/data/coop-story-sagas.json`](../crates/game/data/coop-story-sagas.json) and aligned with the ROM-derived start states in [`crates/formats/data/saga-starts.json`](../crates/formats/data/saga-starts.json).

To add a new shared boss encounter or story event:
1. **Register Boss Metadata**: Add or refine boss names and recommended levels in `crates/game/data/coop-story-sagas.json`, then mirror the change into `services/mmo-server/data/coop-story-sagas.json` (a server unit test fails if the vendored copy drifts).
2. **Spawn Boss in Server State**: Call `MmoWorldState::spawn_shared_boss(room_code, area_id, map_id, boss_slot, boss_name, max_hp)` when a party enters the boss arena map.
3. **Sync Client State**: Populate `CoopStorySync.active_bosses` with `SharedBossSnapshot` entries (the hub serves them via `MmoWorldState::room_active_bosses`) and merge incoming story flags via `CoopStorySync::apply_remote_flags`.
4. **Verify**: Run both test suites and `clippy -D warnings`, and never commit any `.gba` ROM or ROM-extracted `assets/` directory (LogMMO is strictly BYOR-clean).
