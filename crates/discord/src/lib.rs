//! Pure-Rust Discord integration crate for LogMMO (`logmmo-discord`).
//!
//! Organizes all Discord 3rd-party interoperability in one zero-bloat workspace crate:
//! - [`rpc`]: Native local IPC Rich Presence client (Unix domain socket + Windows named pipe)
//! - [`oauth`]: OAuth2 PKCE (S256) authorization URL builder & loopback callback parser
//! - [`webhook`]: Structured Embed & Webhook JSON builders (releases, bug reports, boss clears, co-op)
//! - [`interactions`]: Slash command schemas (`/status`, `/download`, `/scouter`, `/party`) & router
//! - [`setup`]: Pure-Rust Discord server/channel/role/webhook provisioner (REST API v10)

pub mod interactions;
pub mod oauth;
pub mod rpc;
pub mod setup;
pub mod webhook;

/// Official LogMMO Discord Application ID (overridable at runtime via `LOGMMO_DISCORD_APP_ID`).
pub const DISCORD_APP_ID: &str = "1576004929368367124";

/// Official LogMMO Discord Interactions Ed25519 Public Key (hex).
pub const DISCORD_PUBLIC_KEY: &str =
    "09feefc6a96c55eb1ae328e28516638a9188350eb1dea8b5888eb4a26d133a28";

/// Official LogMMO Discord Guild ID.
pub const DISCORD_GUILD_ID: &str = "1576004503369416734";

/// Environment variable to override [`DISCORD_APP_ID`] at runtime.
pub const DISCORD_APP_ID_ENV: &str = "LOGMMO_DISCORD_APP_ID";

/// Environment variable to disable the background Discord IPC thread (e.g. in headless CI).
pub const DISABLE_DISCORD_RPC_ENV: &str = "LOGMMO_DISABLE_DISCORD_RPC";

/// Resolves the Discord Application ID from an optional environment override.
pub fn resolve_app_id_from(env_override: Option<&str>) -> String {
    match env_override.map(str::trim) {
        Some(custom) if !custom.is_empty() => custom.to_string(),
        _ => DISCORD_APP_ID.to_string(),
    }
}

/// Resolves the active Discord Application ID using `LOGMMO_DISCORD_APP_ID` or [`DISCORD_APP_ID`].
pub fn resolve_app_id() -> String {
    let env_val = std::env::var(DISCORD_APP_ID_ENV).ok();
    resolve_app_id_from(env_val.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_constants_and_app_id_override() {
        assert_eq!(DISCORD_APP_ID, "1576004929368367124");
        assert_eq!(DISCORD_GUILD_ID, "1576004503369416734");
        assert_eq!(DISCORD_PUBLIC_KEY.len(), 64);
        assert_eq!(resolve_app_id_from(None), DISCORD_APP_ID);
        assert_eq!(resolve_app_id_from(Some("  ")), DISCORD_APP_ID);
        assert_eq!(
            resolve_app_id_from(Some(" 999888777666555444 ")),
            "999888777666555444"
        );
    }
}
