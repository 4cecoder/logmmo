# LogMMO Discord Integration

All Discord 3rd-party interoperability for LogMMO is implemented in **pure Rust** inside `crates/discord/` (`logmmo-discord`) with zero Python and zero external HTTP/TLS crate bloat:

1. **`crates/discord/` (`logmmo-discord`)**: Pure-Rust workspace crate (`std` + `serde` / `serde_json`).
2. **`integrations/discord/`**: Official `manifest.json` and integration docs.

## Official Identifiers

- **Application ID**: `1576004929368367124` (overridable at runtime via `LOGMMO_DISCORD_APP_ID`)
- **Interactions Public Key**: `09feefc6a96c55eb1ae328e28516638a9188350eb1dea8b5888eb4a26d133a28`
- **Official Guild ID**: `1576004503369416734`

See [`manifest.json`](./manifest.json) for the full machine-readable schema (OAuth2 redirect URIs, slash commands, roles, and channel layout).

## Architecture (`crates/discord`)

| Module / Binary | Responsibility |
| --- | --- |
| `src/lib.rs` | Official Discord IDs (`DISCORD_APP_ID`, `DISCORD_PUBLIC_KEY`, `DISCORD_GUILD_ID`) and `LOGMMO_DISCORD_APP_ID` runtime override. |
| `src/rpc.rs` | Zero-dependency native Discord Rich Presence local IPC client (`UnixStream` on macOS/Linux, `\\?\pipe\discord-ipc-*` on Windows). Runs on a detached background thread, retries every 15s, throttles duplicate sends (4s minimum), and never blocks the 60 FPS game loop. |
| `src/oauth.rs` | Pure-Rust OAuth2 PKCE (RFC 7636 S256) verifier/challenge generator, authorize URL builder, and loopback/custom-scheme callback parser for web (`https://4cecoder.github.io/logmmo/auth/callback/`), desktop (`http://127.0.0.1:42817/callback`), and URI scheme (`logmmo://auth/callback`). |
| `src/webhook.rs` | Structured Discord Embed & Webhook JSON payload builders for `#downloads` release announcements, `#bug-reports` cards, boss-clear trophies, and co-op party invites. |
| `src/interactions.rs` | Official slash command definitions (`/status`, `/download`, `/scouter`, `/party`) and pure-Rust Interactions request/response router. |
| `src/setup.rs` + `src/bin/discord-setup.rs` | Pure-Rust Discord REST API v10 guild, role, channel, webhook, and slash-command provisioner (replaces the legacy Python script). |

## Server & Webhook Provisioning (Pure Rust)

Preview the server blueprint without touching the network:

```bash
cargo run -p logmmo-discord --bin discord-setup -- --dry-run
```

Provision the official guild (and register slash commands):

```bash
DISCORD_BOT_TOKEN="..." cargo run -p logmmo-discord --bin discord-setup -- --register-commands
```

## Local Testing

```bash
cargo test -p logmmo-discord --lib
```

Set `LOGMMO_DISABLE_DISCORD_RPC=1` in headless CI or automated tests to skip spawning the background IPC thread.
