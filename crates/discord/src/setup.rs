//! Pure-Rust Discord Server, Channel, Role, Webhook & Slash Command Provisioner (REST API v10).
//!
//! Zero Python and zero external HTTP/TLS crate bloat: uses the OS `curl` binary over HTTPS
//! (standard on macOS, Linux, and Windows 10/11) and pure-Rust diff planning.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::interactions::official_slash_commands;

pub const DISCORD_API_BASE: &str = "https://discord.com/api/v10";
pub const USER_AGENT: &str = "LogMMO-Provisioner/1.0 (https://github.com/4cecoder/logmmo)";

pub const CHANNEL_TYPE_TEXT: u8 = 0;
pub const CHANNEL_TYPE_VOICE: u8 = 2;
pub const CHANNEL_TYPE_CATEGORY: u8 = 4;

/// Role blueprint entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RoleSpec {
    pub name: &'static str,
    pub color: u32,
    pub hoist: bool,
}

/// Channel blueprint entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelSpec {
    pub name: &'static str,
    pub kind: u8,
    pub topic: Option<&'static str>,
    pub webhook_name: Option<&'static str>,
}

/// Category blueprint entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CategorySpec {
    pub name: &'static str,
    pub channels: &'static [ChannelSpec],
}

pub const OFFICIAL_ROLES: &[RoleSpec] = &[
    RoleSpec {
        name: "Core Dev",
        color: 0xF59E0B,
        hoist: true,
    },
    RoleSpec {
        name: "Alpha Playtester",
        color: 0x38BDF8,
        hoist: true,
    },
    RoleSpec {
        name: "Z-Fighter",
        color: 0x34D399,
        hoist: false,
    },
];

const WELCOME_CHANNELS: &[ChannelSpec] = &[
    ChannelSpec {
        name: "welcome",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Welcome to LogMMO! Download links, BYOR guide, and rules."),
        webhook_name: None,
    },
    ChannelSpec {
        name: "announcements",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Official LogMMO announcements and milestones."),
        webhook_name: None,
    },
    ChannelSpec {
        name: "downloads",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Automated GitHub Releases for macOS, Windows, Linux, and Android."),
        webhook_name: Some("LogMMO Releases"),
    },
    ChannelSpec {
        name: "patch-notes",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Release changelogs and parity milestones."),
        webhook_name: None,
    },
];

const PLAY_CHANNELS: &[ChannelSpec] = &[
    ChannelSpec {
        name: "general",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Hang out, share screenshots, and talk Legacy of Goku / Buu's Fury."),
        webhook_name: None,
    },
    ChannelSpec {
        name: "co-op-lfg",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Find co-op partners and post room codes."),
        webhook_name: None,
    },
    ChannelSpec {
        name: "screenshots",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Share 16:9 HD moments, boss fights, and Scouter scans."),
        webhook_name: None,
    },
    ChannelSpec {
        name: "Other World Lobby",
        kind: CHANNEL_TYPE_VOICE,
        topic: None,
        webhook_name: None,
    },
    ChannelSpec {
        name: "Tournament Ring Voice",
        kind: CHANNEL_TYPE_VOICE,
        topic: None,
        webhook_name: None,
    },
    ChannelSpec {
        name: "Co-Op Squad Voice",
        kind: CHANNEL_TYPE_VOICE,
        topic: None,
        webhook_name: None,
    },
];

const DEV_CHANNELS: &[ChannelSpec] = &[
    ChannelSpec {
        name: "bug-reports",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Synced with LogMMO in-game F2 Bug Hub & GitHub Issues."),
        webhook_name: Some("LogMMO Bug Hub"),
    },
    ChannelSpec {
        name: "feature-ideas",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Suggest MMO, HUD, voice chat, and crossplay features."),
        webhook_name: None,
    },
    ChannelSpec {
        name: "dev-logs",
        kind: CHANNEL_TYPE_TEXT,
        topic: Some("Reverse-engineering notes, parity proofs, and CI updates."),
        webhook_name: None,
    },
];

pub const OFFICIAL_LAYOUT: &[CategorySpec] = &[
    CategorySpec {
        name: "WELCOME & RELEASES",
        channels: WELCOME_CHANNELS,
    },
    CategorySpec {
        name: "PLAY & CO-OP",
        channels: PLAY_CHANNELS,
    },
    CategorySpec {
        name: "DEV & QA",
        channels: DEV_CHANNELS,
    },
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExistingRole {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExistingChannel {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: u8,
}

/// Deterministic diff plan of missing roles, categories, channels, and webhooks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupPlan {
    pub missing_roles: Vec<&'static str>,
    pub missing_categories: Vec<&'static str>,
    pub missing_channels: Vec<(&'static str, &'static str)>,
    pub webhook_channels: Vec<(&'static str, &'static str)>,
}

/// Computes which official roles, categories, and channels are missing from a guild.
pub fn compute_setup_plan(
    existing_roles: &[ExistingRole],
    existing_channels: &[ExistingChannel],
) -> SetupPlan {
    let role_names: HashSet<&str> = existing_roles.iter().map(|r| r.name.as_str()).collect();
    let cat_names: HashSet<String> = existing_channels
        .iter()
        .filter(|c| c.kind == CHANNEL_TYPE_CATEGORY)
        .map(|c| c.name.to_uppercase())
        .collect();
    let chan_names: HashSet<&str> = existing_channels
        .iter()
        .filter(|c| c.kind == CHANNEL_TYPE_TEXT || c.kind == CHANNEL_TYPE_VOICE)
        .map(|c| c.name.as_str())
        .collect();

    let missing_roles = OFFICIAL_ROLES
        .iter()
        .filter(|r| !role_names.contains(r.name))
        .map(|r| r.name)
        .collect();

    let mut missing_categories = Vec::new();
    let mut missing_channels = Vec::new();
    let mut webhook_channels = Vec::new();

    for cat in OFFICIAL_LAYOUT {
        if !cat_names.contains(&cat.name.to_uppercase()) {
            missing_categories.push(cat.name);
        }
        for ch in cat.channels {
            if !chan_names.contains(ch.name) {
                missing_channels.push((cat.name, ch.name));
            }
            if let Some(wh) = ch.webhook_name {
                webhook_channels.push((ch.name, wh));
            }
        }
    }

    SetupPlan {
        missing_roles,
        missing_categories,
        missing_channels,
        webhook_channels,
    }
}

pub fn build_role_payload(role: &RoleSpec) -> Value {
    json!({
        "name": role.name,
        "color": role.color,
        "hoist": role.hoist,
    })
}

pub fn build_category_payload(name: &str) -> Value {
    json!({
        "name": name,
        "type": CHANNEL_TYPE_CATEGORY,
    })
}

pub fn build_channel_payload(spec: &ChannelSpec, parent_id: &str) -> Value {
    let mut obj = json!({
        "name": spec.name,
        "type": spec.kind,
        "parent_id": parent_id,
    });
    if let Some(topic) = spec.topic
        && let Some(map) = obj.as_object_mut()
    {
        map.insert("topic".to_string(), Value::String(topic.to_string()));
    }
    obj
}

pub fn build_webhook_payload(name: &str) -> Value {
    json!({ "name": name })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetupError {
    SpawnFailed(String),
    HttpStatus { status: u16, body: String },
    InvalidJson(String),
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SpawnFailed(msg) => write!(f, "failed to invoke curl: {msg}"),
            Self::HttpStatus { status, body } => {
                write!(f, "Discord API returned HTTP {status}: {body}")
            }
            Self::InvalidJson(msg) => write!(f, "invalid JSON from Discord API: {msg}"),
        }
    }
}

impl std::error::Error for SetupError {}

/// Minimal zero-dependency Discord REST v10 client backed by system `curl`.
pub struct DiscordApiClient {
    bot_token: String,
}

impl DiscordApiClient {
    pub fn new(bot_token: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
        }
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
    ) -> Result<Value, SetupError> {
        let url = format!("{DISCORD_API_BASE}{path}");
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "-X",
            method,
            "-H",
            &format!("Authorization: Bot {}", self.bot_token),
            "-H",
            "Content-Type: application/json",
            "-H",
            &format!("User-Agent: {USER_AGENT}"),
            "-w",
            "\n%{http_code}",
        ]);
        if let Some(body) = payload {
            cmd.arg("-d").arg(body.to_string());
        }
        cmd.arg(&url);

        let output = cmd
            .output()
            .map_err(|e| SetupError::SpawnFailed(e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let (body, status_str) = stdout.rsplit_once('\n').unwrap_or((stdout.as_ref(), "0"));
        let status: u16 = status_str.trim().parse().unwrap_or(0);
        if !(200..300).contains(&status) {
            return Err(SetupError::HttpStatus {
                status,
                body: body.to_string(),
            });
        }
        if body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(body).map_err(|e| SetupError::InvalidJson(e.to_string()))
    }
}

/// Summary returned after provisioning a Discord guild.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProvisionReport {
    pub created_roles: Vec<String>,
    pub created_categories: Vec<String>,
    pub created_channels: Vec<String>,
    pub webhooks: HashMap<String, String>,
    pub registered_commands: usize,
}

/// Idempotently provisions all official LogMMO roles, categories, channels, webhooks,
/// and optionally guild slash commands.
pub fn provision_guild(
    client: &DiscordApiClient,
    app_id: &str,
    guild_id: &str,
    register_commands: bool,
) -> Result<ProvisionReport, SetupError> {
    let mut report = ProvisionReport::default();

    let roles_val = client.request("GET", &format!("/guilds/{guild_id}/roles"), None)?;
    let existing_roles: Vec<ExistingRole> =
        serde_json::from_value(roles_val).map_err(|e| SetupError::InvalidJson(e.to_string()))?;
    let role_names: HashSet<String> = existing_roles.into_iter().map(|r| r.name).collect();

    for role in OFFICIAL_ROLES {
        if !role_names.contains(role.name) {
            let body = build_role_payload(role);
            client.request("POST", &format!("/guilds/{guild_id}/roles"), Some(&body))?;
            report.created_roles.push(role.name.to_string());
        }
    }

    let chans_val = client.request("GET", &format!("/guilds/{guild_id}/channels"), None)?;
    let existing_channels: Vec<ExistingChannel> =
        serde_json::from_value(chans_val).map_err(|e| SetupError::InvalidJson(e.to_string()))?;
    let mut cat_by_name: HashMap<String, String> = existing_channels
        .iter()
        .filter(|c| c.kind == CHANNEL_TYPE_CATEGORY)
        .map(|c| (c.name.to_uppercase(), c.id.clone()))
        .collect();
    let mut chan_by_name: HashMap<String, String> = existing_channels
        .iter()
        .filter(|c| c.kind == CHANNEL_TYPE_TEXT || c.kind == CHANNEL_TYPE_VOICE)
        .map(|c| (c.name.clone(), c.id.clone()))
        .collect();

    for cat in OFFICIAL_LAYOUT {
        let cat_id = if let Some(id) = cat_by_name.get(&cat.name.to_uppercase()) {
            id.clone()
        } else {
            let body = build_category_payload(cat.name);
            let created =
                client.request("POST", &format!("/guilds/{guild_id}/channels"), Some(&body))?;
            let id = created["id"]
                .as_str()
                .ok_or_else(|| SetupError::InvalidJson("missing category id".to_string()))?
                .to_string();
            cat_by_name.insert(cat.name.to_uppercase(), id.clone());
            report.created_categories.push(cat.name.to_string());
            id
        };

        for spec in cat.channels {
            let chan_id = if let Some(id) = chan_by_name.get(spec.name) {
                id.clone()
            } else {
                let body = build_channel_payload(spec, &cat_id);
                let created =
                    client.request("POST", &format!("/guilds/{guild_id}/channels"), Some(&body))?;
                let id = created["id"]
                    .as_str()
                    .ok_or_else(|| SetupError::InvalidJson("missing channel id".to_string()))?
                    .to_string();
                chan_by_name.insert(spec.name.to_string(), id.clone());
                report.created_channels.push(spec.name.to_string());
                id
            };

            if let Some(wh_name) = spec.webhook_name {
                let existing_wh =
                    client.request("GET", &format!("/channels/{chan_id}/webhooks"), None)?;
                let found_url = existing_wh
                    .as_array()
                    .and_then(|arr| {
                        arr.iter()
                            .find(|w| w["name"].as_str() == Some(wh_name))
                            .and_then(|w| w["url"].as_str())
                    })
                    .map(ToString::to_string);
                let url = match found_url {
                    Some(url) => url,
                    None => {
                        let body = build_webhook_payload(wh_name);
                        let created = client.request(
                            "POST",
                            &format!("/channels/{chan_id}/webhooks"),
                            Some(&body),
                        )?;
                        created["url"].as_str().unwrap_or_default().to_string()
                    }
                };
                if !url.is_empty() {
                    report.webhooks.insert(spec.name.to_string(), url);
                }
            }
        }
    }

    if register_commands {
        let cmds = official_slash_commands();
        let body = serde_json::to_value(&cmds)
            .map_err(|e| SetupError::InvalidJson(e.to_string()))?;
        client.request(
            "PUT",
            &format!("/applications/{app_id}/guilds/{guild_id}/commands"),
            Some(&body),
        )?;
        report.registered_commands = cmds.len();
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_setup_plan_detects_missing_roles_categories_channels_and_webhooks() {
        let empty = compute_setup_plan(&[], &[]);
        assert_eq!(empty.missing_roles.len(), OFFICIAL_ROLES.len());
        assert_eq!(empty.missing_categories.len(), OFFICIAL_LAYOUT.len());
        assert_eq!(empty.missing_channels.len(), 13);
        assert_eq!(
            empty.webhook_channels,
            vec![
                ("downloads", "LogMMO Releases"),
                ("bug-reports", "LogMMO Bug Hub"),
            ]
        );

        let partial = compute_setup_plan(
            &[ExistingRole {
                id: "1".to_string(),
                name: "Core Dev".to_string(),
            }],
            &[
                ExistingChannel {
                    id: "10".to_string(),
                    name: "WELCOME & RELEASES".to_string(),
                    kind: CHANNEL_TYPE_CATEGORY,
                },
                ExistingChannel {
                    id: "11".to_string(),
                    name: "downloads".to_string(),
                    kind: CHANNEL_TYPE_TEXT,
                },
            ],
        );
        assert_eq!(partial.missing_roles, vec!["Alpha Playtester", "Z-Fighter"]);
        assert_eq!(partial.missing_categories, vec!["PLAY & CO-OP", "DEV & QA"]);
        assert_eq!(partial.missing_channels.len(), 12);
    }

    #[test]
    fn payload_builders_produce_valid_discord_api_objects() {
        let role = build_role_payload(&OFFICIAL_ROLES[0]);
        assert_eq!(role["name"], "Core Dev");
        assert_eq!(role["color"], 0xF59E0B);

        let chan = build_channel_payload(&WELCOME_CHANNELS[2], "cat-123");
        assert_eq!(chan["name"], "downloads");
        assert_eq!(chan["type"], CHANNEL_TYPE_TEXT);
        assert_eq!(chan["parent_id"], "cat-123");
        assert!(chan["topic"].as_str().unwrap().contains("GitHub Releases"));
    }
}
