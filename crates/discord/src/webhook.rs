//! Structured Discord Embed & Webhook JSON payload builders.
//!
//! Used for release announcements (`#downloads`), bug reports (`#bug-reports`),
//! boss-clear trophies, and co-op party invites.

use serde::{Deserialize, Serialize};

pub const COLOR_GOLD: u32 = 0xF59E0B;
pub const COLOR_SKY: u32 = 0x38BDF8;
pub const COLOR_EMERALD: u32 = 0x34D399;
pub const COLOR_CRIMSON: u32 = 0xEF4444;

/// A single inline or block field inside a [`DiscordEmbed`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EmbedField {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub inline: bool,
}

/// Footer metadata inside a [`DiscordEmbed`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EmbedFooter {
    pub text: String,
}

/// Structured Discord rich embed object.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DiscordEmbed {
    pub title: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub color: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<EmbedField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footer: Option<EmbedFooter>,
}

/// Top-level Discord Webhook JSON payload.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebhookPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<DiscordEmbed>,
}

impl WebhookPayload {
    /// Serializes this webhook payload to compact UTF-8 JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// Builds a release announcement webhook card for `#downloads` / `#announcements`.
pub fn release_announcement(
    version: &str,
    release_url: &str,
    highlights: &[&str],
    platforms: &[&str],
) -> WebhookPayload {
    let bullet_list = if highlights.is_empty() {
        "Performance, parity, and stability improvements.".to_string()
    } else {
        highlights
            .iter()
            .map(|h| format!("• {h}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let platform_list = if platforms.is_empty() {
        "macOS · Windows · Linux · Android · Web".to_string()
    } else {
        platforms.join(" · ")
    };

    WebhookPayload {
        username: Some("LogMMO Releases".to_string()),
        content: None,
        embeds: vec![DiscordEmbed {
            title: format!("LogMMO {version} Released!"),
            description: bullet_list,
            url: Some(release_url.to_string()),
            color: COLOR_GOLD,
            fields: vec![EmbedField {
                name: "Platforms".to_string(),
                value: platform_list,
                inline: false,
            }],
            footer: Some(EmbedFooter {
                text: "LogMMO · Bring Your Own ROM".to_string(),
            }),
        }],
    }
}

/// Builds a structured bug-report embed for `#bug-reports`.
pub fn bug_report_card(
    bug_id: &str,
    title: &str,
    area: &str,
    reporter: &str,
    summary: &str,
) -> WebhookPayload {
    WebhookPayload {
        username: Some("LogMMO Bug Hub".to_string()),
        content: None,
        embeds: vec![DiscordEmbed {
            title: format!("[{bug_id}] {title}"),
            description: summary.to_string(),
            url: None,
            color: COLOR_CRIMSON,
            fields: vec![
                EmbedField {
                    name: "Area".to_string(),
                    value: area.to_string(),
                    inline: true,
                },
                EmbedField {
                    name: "Reporter".to_string(),
                    value: reporter.to_string(),
                    inline: true,
                },
            ],
            footer: Some(EmbedFooter {
                text: "Submitted from LogMMO Desktop Bug Overlay".to_string(),
            }),
        }],
    }
}

/// Builds a boss-clear celebration card.
pub fn boss_clear_card(
    boss_name: &str,
    party_members: &[&str],
    area: &str,
    elapsed_secs: u64,
) -> WebhookPayload {
    let mins = elapsed_secs / 60;
    let secs = elapsed_secs % 60;
    let roster = if party_members.is_empty() {
        "Solo Z-Fighter".to_string()
    } else {
        party_members.join(", ")
    };

    WebhookPayload {
        username: Some("LogMMO World Feed".to_string()),
        content: None,
        embeds: vec![DiscordEmbed {
            title: format!("Boss Defeated: {boss_name}"),
            description: format!("Cleared in **{mins}m {secs:02}s** at **{area}**."),
            url: None,
            color: COLOR_EMERALD,
            fields: vec![EmbedField {
                name: "Party".to_string(),
                value: roster,
                inline: false,
            }],
            footer: Some(EmbedFooter {
                text: "LogMMO · Buu's Fury Remaster".to_string(),
            }),
        }],
    }
}

/// Builds a co-op party invite card for `#looking-for-group`.
pub fn coop_party_card(
    host_name: &str,
    world_name: &str,
    players: usize,
    max_players: usize,
    join_hint: &str,
) -> WebhookPayload {
    WebhookPayload {
        username: Some("LogMMO Co-Op Hub".to_string()),
        content: None,
        embeds: vec![DiscordEmbed {
            title: format!("Co-Op Party Open · {world_name}"),
            description: format!("Hosted by **{host_name}** ({players}/{max_players} Z-Fighters)."),
            url: None,
            color: COLOR_SKY,
            fields: vec![EmbedField {
                name: "How to Join".to_string(),
                value: join_hint.to_string(),
                inline: false,
            }],
            footer: Some(EmbedFooter {
                text: "LogMMO LAN / Tailnet Co-Op".to_string(),
            }),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_builders_serialize_valid_discord_embeds() {
        let release = release_announcement(
            "v0.1.0-alpha.4",
            "https://github.com/4cecoder/logmmo/releases/tag/v0.1.0-alpha.4",
            &["Discord Rich Presence IPC", "Auto Cartridge Discovery"],
            &["macOS", "Windows", "Linux", "Android"],
        );
        let json = release.to_json().expect("serializes");
        assert!(json.contains("LogMMO v0.1.0-alpha.4 Released!"));
        assert!(json.contains("Discord Rich Presence IPC"));

        let bug = bug_report_card("BUG-0042", "Pikkon ring exit", "Other World Tournament", "Goku", "Walked past rope");
        assert_eq!(bug.embeds[0].color, COLOR_CRIMSON);
        assert_eq!(bug.embeds[0].fields.len(), 2);

        let boss = boss_clear_card("Pikkon", &["Goku (SSJ)", "Vegeta"], "Other World Tournament", 135);
        assert!(boss.embeds[0].description.contains("2m 15s"));

        let party = coop_party_card("4ce", "World-1", 2, 5, "`buus-fury-pc --join 100.64.0.10:7777`");
        assert_eq!(party.embeds[0].color, COLOR_SKY);
        assert!(party.embeds[0].description.contains("2/5"));
    }
}
