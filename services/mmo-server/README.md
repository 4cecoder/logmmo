# LogMMO SpacetimeDB MMO Server (`services/mmo-server`)

Server-authoritative Rust backend module for **LogMMO** supporting:
- **Player Accounts (`PlayerAccount`)**: Discord OAuth identity linking with unique `discord_user_id` enforcement.
- **Cross-Device Cloud Saves (`CloudSaveSlot`)**: 3 save slots (`0..=2`) per Discord user with SHA-256 checksum validation and saga/map metadata, synced through the `CloudSaveEnvelope` wire format shared with the game client.
- **Co-Op Saga Manifest (`SagaCoopManifest`)**: the server vendors and validates `coop-story-sagas.json` (11 sagas, IDs `1..=11`, prologue gating, Z-fighter roster) and rejects story rooms created with unknown `saga_id`s.
- **Host-Authoritative Co-Op Storymode Rooms (`CoopRoom`)**: 6-character join codes, shared story flags, anti-grief host-only flag advancement, and automatic host promotion on disconnect.
- **Sharded Open-World Presence (`WorldPlayerState`)**: Auto-sharded channels (`MAX_PLAYERS_PER_SHARD = 150`), speed-hack movement clamping, and vitals sync.
- **Shared Boss Encounters (`SharedBossState`)**: Synchronized boss HP, 3-tier phase transitions, and defeat state across co-op rooms and world shards, exposed to clients as `SharedBossSnapshot` wire snapshots.
- **Zone Chat & Spatial Proximity Voice (`ZoneChatMessage`, `voice_gain`)**: Room+area scoped chat ring buffer and smoothstep proximity voice attenuation.

## Local Tests (No SpacetimeDB Daemon Required)
```bash
CARGO_TARGET_DIR=/tmp/logmmo-mmo-target cargo test --manifest-path services/mmo-server/Cargo.toml
```
The suite also asserts the vendored `services/mmo-server/data/coop-story-sagas.json`
never drifts from the canonical `crates/game/data/coop-story-sagas.json` embedded by
the game client, and that its saga start states stay aligned with the ROM-derived
`crates/formats/data/saga-starts.json`.

## Quickstart (SpacetimeDB CLI)
```bash
spacetime publish logmmo-hub --project-path services/mmo-server
```

See [docs/mmo-coop-architecture.md](../../docs/mmo-coop-architecture.md) for the full contributor guide.
