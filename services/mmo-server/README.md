# LogMMO SpacetimeDB MMO Server (`services/mmo-server`)

Server-authoritative Rust backend module for **LogMMO** supporting:
- **100s-of-Players Sharded World Hubs:** Auto-sharded channels (`max_players = 150` per shard) with spatial map subscriptions (`(group, area_id)`).
- **Host-Authoritative Anti-Grief Co-Op Story Rooms:** Helpers can join to fight bosses and share aura/voice, while ONLY the host can trigger story warps, consume key items, or advance story flags.
- **Server-Authoritative Anti-Cheat:** Speed/teleport bounds checks, HP/KI/Zenie sanity caps, and violation logging.
- **Spatial Proximity Voice & Muting State:** Distance falloff metadata, per-player mute matrix, and host room mute controls synced with LiveKit rooms.

## Quickstart (SpacetimeDB CLI)
```bash
spacetime publish logmmo-hub --project-path services/mmo-server
```
