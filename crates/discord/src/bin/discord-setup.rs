//! Pure-Rust CLI provisioner for the official LogMMO Discord server.
//!
//! Usage:
//!   DISCORD_BOT_TOKEN="..." cargo run -p logmmo-discord --bin discord-setup -- [--register-commands]
//!   cargo run -p logmmo-discord --bin discord-setup -- --dry-run

use std::process::ExitCode;

use logmmo_discord::setup::{
    DiscordApiClient, OFFICIAL_LAYOUT, OFFICIAL_ROLES, provision_guild,
};
use logmmo_discord::{DISCORD_GUILD_ID, resolve_app_id};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let register_commands = args.iter().any(|a| a == "--register-commands");

    let app_id = resolve_app_id();
    let guild_id = std::env::var("DISCORD_GUILD_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DISCORD_GUILD_ID.to_string());

    if dry_run {
        println!("LogMMO Discord Provisioner (dry-run)");
        println!("  App ID:   {app_id}");
        println!("  Guild ID: {guild_id}");
        println!("  Roles ({}):", OFFICIAL_ROLES.len());
        for role in OFFICIAL_ROLES {
            println!("    - {} (color #{:06X}, hoist={})", role.name, role.color, role.hoist);
        }
        println!("  Categories & Channels:");
        for cat in OFFICIAL_LAYOUT {
            println!("    [{}]", cat.name);
            for ch in cat.channels {
                let kind = if ch.kind == 2 { "voice" } else { "text" };
                println!("      - #{} ({kind})", ch.name);
            }
        }
        return ExitCode::SUCCESS;
    }

    let token = match std::env::var("DISCORD_BOT_TOKEN") {
        Ok(val) if !val.trim().is_empty() => val.trim().to_string(),
        _ => {
            eprintln!(
                "Error: set DISCORD_BOT_TOKEN (or pass --dry-run to preview the server blueprint)."
            );
            return ExitCode::from(2);
        }
    };

    let client = DiscordApiClient::new(token);
    match provision_guild(&client, &app_id, &guild_id, register_commands) {
        Ok(report) => {
            println!("Provisioned guild {guild_id}:");
            println!("  Roles created:      {}", report.created_roles.len());
            println!("  Categories created: {}", report.created_categories.len());
            println!("  Channels created:   {}", report.created_channels.len());
            println!("  Webhooks ready:     {}", report.webhooks.len());
            if register_commands {
                println!("  Slash commands synced: {}", report.registered_commands);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Discord provisioning failed: {err}");
            ExitCode::FAILURE
        }
    }
}
