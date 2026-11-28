//! Discord Interactions & Slash Command definitions for LogMMO.
//!
//! Defines the official slash commands (`/status`, `/download`, `/scouter`, `/party`)
//! and pure-Rust request/response types for Discord HTTP Interactions endpoints.

use serde::{Deserialize, Serialize};

use crate::rpc::{DOWNLOAD_LOGMMO_URL, PLAY_IN_BROWSER_URL};
use crate::webhook::{COLOR_GOLD, COLOR_SKY, DiscordEmbed, EmbedField};

pub const INTERACTION_TYPE_PING: u8 = 1;
pub const INTERACTION_TYPE_APPLICATION_COMMAND: u8 = 2;

pub const CALLBACK_TYPE_PONG: u8 = 1;
pub const CALLBACK_TYPE_CHANNEL_MESSAGE_WITH_SOURCE: u8 = 4;

pub const OPTION_TYPE_STRING: u8 = 3;
pub const OPTION_TYPE_INTEGER: u8 = 4;

/// Slash command option schema registered with Discord's Application Commands API.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SlashCommandOption {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: u8,
    pub required: bool,
}

/// Top-level Discord Application Command definition.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SlashCommandDefinition {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SlashCommandOption>,
}

/// Incoming Discord HTTP Interaction request payload (subset needed for routing).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InteractionRequest {
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub data: Option<InteractionCommandData>,
}

/// Application command data on an incoming [`InteractionRequest`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InteractionCommandData {
    pub name: String,
    #[serde(default)]
    pub options: Vec<InteractionOptionValue>,
}

/// Supplied option value on an incoming slash command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InteractionOptionValue {
    pub name: String,
    pub value: serde_json::Value,
}

/// Response body returned to Discord's Interactions webhook.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InteractionResponse {
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<InteractionCallbackData>,
}

/// Message body inside an [`InteractionResponse`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InteractionCallbackData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<DiscordEmbed>,
}

/// Returns the canonical list of LogMMO Discord slash commands.
pub fn official_slash_commands() -> Vec<SlashCommandDefinition> {
    vec![
        SlashCommandDefinition {
            name: "status".to_string(),
            description: "Check LogMMO release version, web play status, and co-op realm health."
                .to_string(),
            options: Vec::new(),
        },
        SlashCommandDefinition {
            name: "download".to_string(),
            description: "Get official LogMMO download links for macOS, Windows, Linux, Android & Web."
                .to_string(),
            options: Vec::new(),
        },
        SlashCommandDefinition {
            name: "scouter".to_string(),
            description: "Read a Z-Fighter's estimated power level by character and level."
                .to_string(),
            options: vec![
                SlashCommandOption {
                    name: "character".to_string(),
                    description: "Z-Fighter name (Goku, Gohan, Vegeta, Goten, Trunks)".to_string(),
                    kind: OPTION_TYPE_STRING,
                    required: true,
                },
                SlashCommandOption {
                    name: "level".to_string(),
                    description: "Character level (1-200)".to_string(),
                    kind: OPTION_TYPE_INTEGER,
                    required: false,
                },
            ],
        },
        SlashCommandDefinition {
            name: "party".to_string(),
            description: "Show how to host or join a 5-player LogMMO co-op party.".to_string(),
            options: vec![SlashCommandOption {
                name: "world".to_string(),
                description: "Optional world/channel name (e.g. World-1)".to_string(),
                kind: OPTION_TYPE_STRING,
                required: false,
            }],
        },
    ]
}

/// Pure-Rust router for incoming Discord Interaction payloads.
pub fn handle_interaction(req: &InteractionRequest) -> InteractionResponse {
    if req.kind == INTERACTION_TYPE_PING {
        return InteractionResponse {
            kind: CALLBACK_TYPE_PONG,
            data: None,
        };
    }

    let Some(cmd) = req.data.as_ref() else {
        return text_response("Unsupported interaction payload.");
    };

    match cmd.name.as_str() {
        "status" => embed_response(DiscordEmbed {
            title: "LogMMO System Status".to_string(),
            description: "All LogMMO services are online (BYOR Desktop, Android & WebAssembly)."
                .to_string(),
            url: Some(PLAY_IN_BROWSER_URL.to_string()),
            color: COLOR_SKY,
            fields: vec![
                EmbedField {
                    name: "Web Client".to_string(),
                    value: format!("[Play in Browser]({PLAY_IN_BROWSER_URL})"),
                    inline: true,
                },
                EmbedField {
                    name: "Co-Op Max Party".to_string(),
                    value: "5 Z-Fighters".to_string(),
                    inline: true,
                },
            ],
            footer: None,
        }),
        "download" => embed_response(DiscordEmbed {
            title: "Download LogMMO".to_string(),
            description: "Bring Your Own US *Dragon Ball Z: Buu's Fury* (.gba) cartridge!"
                .to_string(),
            url: Some(DOWNLOAD_LOGMMO_URL.to_string()),
            color: COLOR_GOLD,
            fields: vec![
                EmbedField {
                    name: "Desktop & Android".to_string(),
                    value: DOWNLOAD_LOGMMO_URL.to_string(),
                    inline: false,
                },
                EmbedField {
                    name: "Instant Web Play".to_string(),
                    value: PLAY_IN_BROWSER_URL.to_string(),
                    inline: false,
                },
            ],
            footer: None,
        }),
        "scouter" => {
            let character = cmd
                .options
                .iter()
                .find(|o| o.name == "character")
                .and_then(|o| o.value.as_str())
                .unwrap_or("Goku");
            let level = cmd
                .options
                .iter()
                .find(|o| o.name == "level")
                .and_then(|o| o.value.as_u64())
                .unwrap_or(50)
                .clamp(1, 200);
            let power = level * level * 120 + 9_001;
            text_response(format!(
                "Scouter Reading for **{character}** (Lv. {level}): **{power}**!"
            ))
        }
        "party" => {
            let world = cmd
                .options
                .iter()
                .find(|o| o.name == "world")
                .and_then(|o| o.value.as_str())
                .unwrap_or("World-1");
            text_response(format!(
                "Host a co-op session in **{world}**: `buus-fury-pc --host 0.0.0.0:7777 --world {world}`"
            ))
        }
        other => text_response(format!("Unknown command `/{other}`.")),
    }
}

fn text_response(content: impl Into<String>) -> InteractionResponse {
    InteractionResponse {
        kind: CALLBACK_TYPE_CHANNEL_MESSAGE_WITH_SOURCE,
        data: Some(InteractionCallbackData {
            content: Some(content.into()),
            embeds: Vec::new(),
        }),
    }
}

fn embed_response(embed: DiscordEmbed) -> InteractionResponse {
    InteractionResponse {
        kind: CALLBACK_TYPE_CHANNEL_MESSAGE_WITH_SOURCE,
        data: Some(InteractionCallbackData {
            content: None,
            embeds: vec![embed],
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_commands_include_all_four_slash_commands() {
        let cmds = official_slash_commands();
        let names: Vec<&str> = cmds.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["status", "download", "scouter", "party"]);
    }

    #[test]
    fn interaction_router_handles_ping_and_slash_commands() {
        let ping = handle_interaction(&InteractionRequest {
            kind: INTERACTION_TYPE_PING,
            data: None,
        });
        assert_eq!(ping.kind, CALLBACK_TYPE_PONG);

        let dl = handle_interaction(&InteractionRequest {
            kind: INTERACTION_TYPE_APPLICATION_COMMAND,
            data: Some(InteractionCommandData {
                name: "download".to_string(),
                options: Vec::new(),
            }),
        });
        assert_eq!(dl.kind, CALLBACK_TYPE_CHANNEL_MESSAGE_WITH_SOURCE);
        assert_eq!(
            dl.data.as_ref().unwrap().embeds[0].url.as_deref(),
            Some(DOWNLOAD_LOGMMO_URL)
        );

        let scouter = handle_interaction(&InteractionRequest {
            kind: INTERACTION_TYPE_APPLICATION_COMMAND,
            data: Some(InteractionCommandData {
                name: "scouter".to_string(),
                options: vec![
                    InteractionOptionValue {
                        name: "character".to_string(),
                        value: serde_json::json!("Vegeta"),
                    },
                    InteractionOptionValue {
                        name: "level".to_string(),
                        value: serde_json::json!(80),
                    },
                ],
            }),
        });
        let text = scouter.data.unwrap().content.unwrap();
        assert!(text.contains("Vegeta"));
        assert!(text.contains("Lv. 80"));
    }
}
