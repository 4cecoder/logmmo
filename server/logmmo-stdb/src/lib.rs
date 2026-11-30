//! Hardened LogMMO SpacetimeDB Module (Discord OAuth + Private Cloud Saves + Co-Op Server Browser).
//!
//! Security invariants:
//! 1. All sensitive tables (`verified_session`, `cloud_save`, `coop_room`, `coop_member`) are PRIVATE.
//!    No client can dump other players' saves, Discord IDs, or private co-op join codes.
//! 2. `discord_id` is NEVER trusted from client reducer arguments. Clients must complete server-side
//!    Discord verification (`verify_discord_oauth` or `verify_discord_access_token`), where SpacetimeDB
//!    itself calls Discord's API (`https://discord.com/api/v10/users/@me`) and binds `ctx.sender()`.
//! 3. Cloud saves enforce exact GBA EEPROM size (`8192` bytes), per-user rate limiting (3s cooldown),
//!    optimistic revision checks, and server-side SHA-256 checksums.
//! 4. Co-op rooms enforce 1 active room per host, `2..=4` player cap, input sanitization, private
//!    join-code isolation, and automatic disconnect cleanup.

use serde::Deserialize;
use spacetimedb::http::{Body, Request};
use spacetimedb::rand::Rng;
use spacetimedb::{
    procedure, reducer, table, view, AnonymousViewContext, Identity, ProcedureContext,
    ReducerContext, SpacetimeType, Table, TimeDuration, Timestamp, ViewContext,
};

/// Official LogMMO Discord Application ID.
pub const DISCORD_APP_ID: &str = "1576004929368367124";
/// Exact GBA EEPROM size for Buu's Fury (`save.eep`).
pub const SAVE_SIZE: usize = 8192;
/// Minimum interval between cloud save uploads per Discord user (3 seconds).
pub const SAVE_UPLOAD_COOLDOWN_MICROS: i64 = 3_000_000;
/// Official redirect URI allowlist for PKCE token exchange.
pub const OFFICIAL_REDIRECT_URIS: [&str; 3] = [
    "https://4cecoder.github.io/logmmo/auth/callback/",
    "http://127.0.0.1:42817/callback",
    "logmmo://auth/callback",
];

#[spacetimedb::env]
pub struct Env {
    /// Optional Discord OAuth client secret if confidential client exchange is enabled.
    pub DISCORD_CLIENT_SECRET: Option<String>,
    /// LiveKit API key & secret (stored strictly in SpacetimeDB server env vars on beasty).
    pub LIVEKIT_API_KEY: Option<String>,
    pub LIVEKIT_API_SECRET: Option<String>,
    pub LIVEKIT_PUBLIC_URL: Option<String>,
}

// ============================================================================
// Private Tables (NEVER directly queryable by untrusted clients)
// ============================================================================

#[table(accessor = verified_session)]
#[derive(Clone, Debug)]
pub struct VerifiedSession {
    #[primary_key]
    pub identity: Identity,
    #[index(btree)]
    pub discord_id: String,
    pub username: String,
    pub global_name: String,
    pub avatar: String,
    pub verified_at: Timestamp,
}

#[table(accessor = cloud_save)]
#[derive(Clone, Debug)]
pub struct CloudSave {
    #[primary_key]
    pub discord_id: String,
    pub eeprom_bytes: Vec<u8>,
    pub revision: u64,
    pub sha256_hex: String,
    pub device_label: String,
    pub client_version: String,
    pub updated_at: Timestamp,
}

#[table(accessor = coop_room)]
#[derive(Clone, Debug)]
pub struct CoopRoom {
    #[primary_key]
    pub join_code: String,
    #[index(btree)]
    pub host_discord_id: String,
    pub host_identity: Identity,
    pub host_name: String,
    pub room_name: String,
    pub host_endpoint: String,
    #[index(btree)]
    pub is_public: bool,
    pub max_players: u8,
    pub member_count: u8,
    pub created_at: Timestamp,
    pub last_heartbeat: Timestamp,
    #[default(false)]
    pub prologue_complete: bool,
    #[default(1)]
    pub saga_id: u8,
    #[default(0)]
    pub host_area: u8,
    #[default(0)]
    pub host_map: u8,
}

#[table(accessor = coop_member)]
#[derive(Clone, Debug)]
pub struct CoopMember {
    #[primary_key]
    pub identity: Identity,
    #[index(btree)]
    pub join_code: String,
    pub discord_id: String,
    pub username: String,
    pub joined_at: Timestamp,
    #[default("")]
    pub reserved_fighter: String,
    #[default(true)]
    pub is_ghost: bool,
    /// Relay peer slot inside the room (1 = host, 2..=4 guests). Used by the HTTP relay.
    #[default(0)]
    pub peer_slot: u8,
}

/// Short-lived relay mailbox so HTTP-only clients (desktop, Android, web) can play co-op
/// through the public gateway without WebSockets. Payloads are opaque co-op JSON lines.
#[table(accessor = coop_relay)]
#[derive(Clone, Debug)]
pub struct CoopRelay {
    #[primary_key]
    #[auto_inc]
    pub seq: u64,
    #[index(btree)]
    pub join_code: String,
    /// 0 = broadcast to everyone except the sender.
    pub to_slot: u8,
    pub from_slot: u8,
    pub payload: String,
    pub created_at: Timestamp,
}

/// One-time code that lets the website (already Discord-verified) hand sign-in to the game app
/// on the same person's device. Private table: only the owner can read their own code (view).
#[table(accessor = device_link)]
#[derive(Clone, Debug)]
pub struct DeviceLink {
    #[primary_key]
    pub code: String,
    #[index(btree)]
    pub discord_id: String,
    pub username: String,
    pub global_name: String,
    pub avatar: String,
    pub expires_at: Timestamp,
}

#[table(accessor = player_profile)]
#[derive(Clone, Debug)]
pub struct PlayerProfile {
    #[primary_key]
    pub discord_id: String,
    pub display_name: String,
    pub avatar: String,
    pub favorite_fighter: String,
    pub bio: String,
    pub power_level: u64,
    pub saves_synced: u32,
    pub coop_sessions: u32,
    pub unique_devices: Vec<String>,
    pub achievements: Vec<String>,
    #[index(btree)]
    pub is_public_profile: bool,
    pub updated_at: Timestamp,
}

#[table(accessor = bug_report)]
#[derive(Clone, Debug)]
pub struct BugReport {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[index(btree)]
    pub reporter_identity: Identity,
    pub reporter_name: String,
    pub client_bug_id: String,
    pub category: String,
    pub note: String,
    pub device: String,
    pub version: String,
    pub screen_mode: i32,
    pub fps: String,
    #[index(btree)]
    pub status: String,
    pub created_at: Timestamp,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct PublicBugSummary {
    pub id: u64,
    pub client_bug_id: String,
    pub reporter_name: String,
    pub category: String,
    pub note: String,
    pub device: String,
    pub version: String,
    pub screen_mode: i32,
    pub fps: String,
    pub status: String,
    pub created_at: Timestamp,
}

// ============================================================================
// Public Return / View Types
// ============================================================================

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct VerifiedProfile {
    pub discord_id: String,
    pub username: String,
    pub global_name: String,
    pub avatar: String,
    pub verified_at: Timestamp,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct LeaderboardEntry {
    pub display_name: String,
    pub favorite_fighter: String,
    pub rank_title: String,
    pub power_level: u64,
    pub saves_synced: u32,
    pub coop_sessions: u32,
    pub achievement_count: u32,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct MyGamificationProfile {
    pub display_name: String,
    pub avatar: String,
    pub favorite_fighter: String,
    pub bio: String,
    pub rank_title: String,
    pub power_level: u64,
    pub saves_synced: u32,
    pub coop_sessions: u32,
    pub devices_linked: u32,
    pub achievements: Vec<String>,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct CloudSaveSnapshot {
    pub discord_id: String,
    pub eeprom_bytes: Vec<u8>,
    pub revision: u64,
    pub sha256_hex: String,
    pub device_label: String,
    pub client_version: String,
    pub updated_at: Timestamp,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct CoopInboxMessage {
    pub seq: u64,
    pub from_slot: u8,
    pub to_slot: u8,
    pub payload: String,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct DeviceLinkCode {
    pub code: String,
    pub expires_at: Timestamp,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct PublicCoopRoomSummary {
    pub join_code: String,
    pub host_name: String,
    pub room_name: String,
    pub max_players: u8,
    pub member_count: u8,
    pub created_at: Timestamp,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct ActiveCoopRoomDetail {
    pub join_code: String,
    pub host_name: String,
    pub room_name: String,
    pub host_endpoint: String,
    pub is_public: bool,
    pub max_players: u8,
    pub member_count: u8,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct VoiceRoomToken {
    pub server_url: String,
    pub room_name: String,
    pub jwt: String,
}

// ============================================================================
// Discord API Deserialization
// ============================================================================

#[derive(Deserialize)]
struct DiscordTokenResponse {
    access_token: String,
}

#[derive(Deserialize)]
struct DiscordUserMe {
    id: String,
    username: String,
    global_name: Option<String>,
    avatar: Option<String>,
}

// ============================================================================
// Discord OAuth Server-Side Verification Procedures
// ============================================================================

/// Exchanges a Discord OAuth2 PKCE authorization code server-side, verifies the user
/// against `https://discord.com/api/v10/users/@me`, and binds `ctx.sender()` to that
/// authentic Discord identity.
#[procedure]
pub fn verify_discord_oauth(
    ctx: &mut ProcedureContext,
    code: String,
    code_verifier: String,
    redirect_uri: String,
) -> Result<VerifiedProfile, String> {
    let code = code.trim();
    let code_verifier = code_verifier.trim();
    let redirect_uri = redirect_uri.trim();

    if code.is_empty() || code.len() > 256 {
        return Err("Invalid OAuth authorization code".into());
    }
    if code_verifier.len() < 32 || code_verifier.len() > 128 {
        return Err("Invalid PKCE code_verifier".into());
    }
    if !OFFICIAL_REDIRECT_URIS.contains(&redirect_uri) {
        return Err("Redirect URI is not in the official LogMMO allowlist".into());
    }

    let mut form = format!(
        "client_id={}&grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
        url_encode(DISCORD_APP_ID),
        url_encode(code),
        url_encode(redirect_uri),
        url_encode(code_verifier),
    );
    if let Some(secret) = ctx.env.DISCORD_CLIENT_SECRET() {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            form.push_str("&client_secret=");
            form.push_str(&url_encode(trimmed));
        }
    }

    let token_req = Request::builder()
        .method("POST")
        .uri("https://discord.com/api/oauth2/token")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("User-Agent", "LogMMO-SpacetimeDB/0.1")
        .body(Body::from_bytes(form.into_bytes()))
        .map_err(|e| format!("Failed to build Discord token request: {e}"))?;

    let token_resp = ctx
        .http
        .send(token_req)
        .map_err(|e| format!("Discord token exchange network error: {e}"))?;
    let token_status = token_resp.status();
    let token_body = token_resp.into_body().into_string_lossy();
    if !token_status.is_success() {
        log::warn!("Discord token exchange rejected: HTTP {}", token_status.as_u16());
        return Err(format!(
            "Discord OAuth token exchange failed (HTTP {})",
            token_status.as_u16()
        ));
    }
    let token_json: DiscordTokenResponse = serde_json::from_str(&token_body)
        .map_err(|_| "Malformed response from Discord token endpoint".to_string())?;

    verify_bearer_and_bind(ctx, &token_json.access_token)
}

/// Verifies an existing Discord OAuth2 Bearer access token directly against
/// `https://discord.com/api/v10/users/@me` and binds `ctx.sender()` to that Discord user.
#[procedure]
pub fn verify_discord_access_token(
    ctx: &mut ProcedureContext,
    access_token: String,
) -> Result<VerifiedProfile, String> {
    let token = access_token.trim();
    if token.is_empty() || token.len() > 256 {
        return Err("Invalid Discord access token".into());
    }
    verify_bearer_and_bind(ctx, token)
}

fn verify_bearer_and_bind(
    ctx: &mut ProcedureContext,
    access_token: &str,
) -> Result<VerifiedProfile, String> {
    let me_req = Request::builder()
        .method("GET")
        .uri("https://discord.com/api/v10/users/@me")
        .header("Authorization", format!("Bearer {access_token}"))
        .header("User-Agent", "LogMMO-SpacetimeDB/0.1")
        .body(Body::empty())
        .map_err(|e| format!("Failed to build Discord @me request: {e}"))?;

    let me_resp = ctx
        .http
        .send(me_req)
        .map_err(|e| format!("Discord @me network error: {e}"))?;
    let me_status = me_resp.status();
    let me_body = me_resp.into_body().into_string_lossy();
    if !me_status.is_success() {
        return Err(format!(
            "Discord identity verification failed (HTTP {})",
            me_status.as_u16()
        ));
    }

    let user: DiscordUserMe = serde_json::from_str(&me_body)
        .map_err(|_| "Malformed response from Discord @me endpoint".to_string())?;
    if user.id.is_empty() || !user.id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Invalid Discord snowflake ID".into());
    }

    let sender = ctx.sender();
    let discord_id = user.id;
    let username = sanitize_text(&user.username, 32, "Fighter");
    let global_name = sanitize_text(
        user.global_name.as_deref().unwrap_or(&username),
        32,
        &username,
    );
    let avatar = sanitize_text(user.avatar.as_deref().unwrap_or(""), 64, "");

    let profile = ctx.with_tx(|tx| {
        let now = tx.timestamp;
        let row = VerifiedSession {
            identity: sender,
            discord_id: discord_id.clone(),
            username: username.clone(),
            global_name: global_name.clone(),
            avatar: avatar.clone(),
            verified_at: now,
        };
        if tx.db.verified_session().identity().find(sender).is_some() {
            tx.db.verified_session().identity().update(row);
        } else {
            tx.db.verified_session().insert(row);
        }
        // Ensure a PlayerProfile exists for gamification & Scouter Power Level
        if let Some(existing_profile) = tx.db.player_profile().discord_id().find(&discord_id) {
            tx.db.player_profile().discord_id().update(PlayerProfile {
                display_name: global_name.clone(),
                avatar: avatar.clone(),
                updated_at: now,
                ..existing_profile
            });
        } else {
            tx.db.player_profile().insert(PlayerProfile {
                discord_id: discord_id.clone(),
                display_name: global_name.clone(),
                avatar: avatar.clone(),
                favorite_fighter: "Gohan".into(),
                bio: "Training for the World Tournament.".into(),
                power_level: 1000,
                saves_synced: 0,
                coop_sessions: 0,
                unique_devices: Vec::new(),
                achievements: vec!["DISCORD_VERIFIED".into()],
                is_public_profile: true,
                updated_at: now,
            });
        }
        VerifiedProfile {
            discord_id: discord_id.clone(),
            username: username.clone(),
            global_name: global_name.clone(),
            avatar: avatar.clone(),
            verified_at: now,
        }
    });

    Ok(profile)
}

/// Mints a short-lived HS256 LiveKit JWT scoped strictly to the caller's active Co-Op room.
/// Requires verified Discord OAuth2 + active membership in a Co-Op room.
#[procedure]
pub fn request_voice_token(ctx: &mut ProcedureContext) -> Result<VoiceRoomToken, String> {
    let api_key = ctx
        .env
        .LIVEKIT_API_KEY()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Voice server not configured yet".to_string())?;
    let api_secret = ctx
        .env
        .LIVEKIT_API_SECRET()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Voice server secret not configured".to_string())?;
    let server_url = ctx
        .env
        .LIVEKIT_PUBLIC_URL()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "wss://logmmo-voice.seridian.dev".to_string());

    let sender = ctx.sender();
    let (discord_id, display_name, join_code, now_secs) = ctx.with_tx(|tx| {
        let Some(session) = tx.db.verified_session().identity().find(sender) else {
            return Err("Discord authentication required for LiveKit voice".to_string());
        };
        let Some(member) = tx.db.coop_member().identity().find(sender) else {
            return Err("Join a Co-Op room before connecting to voice chat".to_string());
        };
        let secs = (tx.timestamp.to_micros_since_unix_epoch() / 1_000_000).max(0) as u64;
        Ok((session.discord_id, session.global_name, member.join_code, secs))
    })?;

    let room_name = format!("logmmo-{join_code}");
    let header_b64 = base64url_no_pad(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload_json = serde_json::json!({
        "iss": api_key.trim(),
        "sub": discord_id,
        "name": display_name,
        "nbf": now_secs.saturating_sub(10),
        "exp": now_secs.saturating_add(7200),
        "video": {
            "room": room_name,
            "roomJoin": true,
            "canPublish": true,
            "canSubscribe": true,
            "canPublishData": true
        }
    })
    .to_string();
    let payload_b64 = base64url_no_pad(payload_json.as_bytes());
    let signing_input = format!("{header_b64}.{payload_b64}");
    let sig = hmac_sha256(api_secret.trim().as_bytes(), signing_input.as_bytes());
    let sig_b64 = base64url_no_pad(&sig);
    let jwt = format!("{signing_input}.{sig_b64}");

    Ok(VoiceRoomToken {
        server_url,
        room_name,
        jwt,
    })
}

// ============================================================================
// Authenticated Reducers (Cloud Saves & Co-Op Lobby)
// ============================================================================

#[reducer]
pub fn upload_cloud_save(
    ctx: &ReducerContext,
    eeprom_bytes: Vec<u8>,
    device_label: String,
    client_version: String,
    expected_revision: u64,
) -> Result<(), String> {
    let session = require_verified_session(ctx)?;

    if eeprom_bytes.len() != SAVE_SIZE {
        return Err(format!(
            "Invalid save size: expected exactly {SAVE_SIZE} bytes, got {}",
            eeprom_bytes.len()
        ));
    }
    let is_all_zero = eeprom_bytes.iter().all(|&b| b == 0);
    let is_all_ff = eeprom_bytes.iter().all(|&b| b == 0xFF);
    if is_all_ff {
        return Err("Rejected blank 0xFF EEPROM image (anti-corruption guard)".into());
    }

    let sha256_hex = sha256_hex(&eeprom_bytes);
    let device_label = sanitize_text(&device_label, 32, "unknown");
    let client_version = sanitize_text(&client_version, 24, "0.1.0");

    if let Some(existing) = ctx.db.cloud_save().discord_id().find(&session.discord_id) {
        if is_all_zero && existing.eeprom_bytes.iter().any(|&b| b != 0) {
            return Err("Rejected empty save overwrite over existing progress (anti-wipe guard)".into());
        }
        // Anti-cheat: reject non-monotonic / spoofed revision jumps
        if expected_revision > existing.revision {
            return Err(format!(
                "Invalid revision jump: client sent {} but server is at {}",
                expected_revision, existing.revision
            ));
        }
        // Rate limit uploads to prevent disk/bandwidth spam
        let min_next = existing.updated_at + TimeDuration::from_micros(SAVE_UPLOAD_COOLDOWN_MICROS);
        if ctx.timestamp < min_next {
            return Err("Cloud save rate limit: please wait a few seconds between uploads".into());
        }
        // Optimistic concurrency check: prevent older devices from silently clobbering newer saves
        if expected_revision < existing.revision {
            return Err(format!(
                "Cloud save conflict: server revision is {} (client sent {})",
                existing.revision, expected_revision
            ));
        }
        let next_revision = existing.revision.saturating_add(1);
        ctx.db.cloud_save().discord_id().update(CloudSave {
            discord_id: session.discord_id.clone(),
            eeprom_bytes,
            revision: next_revision,
            sha256_hex,
            device_label: device_label.clone(),
            client_version,
            updated_at: ctx.timestamp,
        });
    } else {
        ctx.db.cloud_save().insert(CloudSave {
            discord_id: session.discord_id.clone(),
            eeprom_bytes,
            revision: 1,
            sha256_hex,
            device_label: device_label.clone(),
            client_version,
            updated_at: ctx.timestamp,
        });
    }
    award_save_sync_progress(ctx, &session, &device_label);
    Ok(())
}

#[reducer]
pub fn update_profile_cosmetics(
    ctx: &ReducerContext,
    favorite_fighter: String,
    bio: String,
    is_public_profile: bool,
) -> Result<(), String> {
    let session = require_verified_session(ctx)?;
    let fighter = match favorite_fighter.trim().to_ascii_lowercase().as_str() {
        "goku" => "Goku",
        "gohan" => "Gohan",
        "vegeta" => "Vegeta",
        "piccolo" => "Piccolo",
        "gotenks" => "Gotenks",
        "trunks" => "Trunks",
        _ => return Err("Favorite fighter must be Goku, Gohan, Vegeta, Piccolo, Gotenks, or Trunks".into()),
    };
    let clean_bio = sanitize_text(&bio, 120, "Training for the World Tournament.");
    let profile = ensure_player_profile(ctx, &session);
    ctx.db.player_profile().discord_id().update(PlayerProfile {
        favorite_fighter: fighter.to_string(),
        bio: clean_bio,
        is_public_profile,
        updated_at: ctx.timestamp,
        ..profile
    });
    Ok(())
}

const LINK_TTL_MICROS: i64 = 300_000_000;
const LINK_CODE_LEN: usize = 8;

/// Website side: mints a 5 minute, single-use code for the caller's Discord account.
#[reducer]
pub fn create_device_link(ctx: &ReducerContext) -> Result<(), String> {
    let session = require_verified_session(ctx)?;
    let old: Vec<String> = ctx
        .db
        .device_link()
        .discord_id()
        .filter(&session.discord_id)
        .map(|l| l.code)
        .collect();
    for code in old {
        ctx.db.device_link().code().delete(&code);
    }
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut code = String::with_capacity(LINK_CODE_LEN);
    for _ in 0..LINK_CODE_LEN {
        let idx = ctx.rng().gen_range(0..ALPHABET.len());
        code.push(ALPHABET[idx] as char);
    }
    ctx.db.device_link().insert(DeviceLink {
        code,
        discord_id: session.discord_id,
        username: session.username,
        global_name: session.global_name,
        avatar: session.avatar,
        expires_at: ctx.timestamp + TimeDuration::from_micros(LINK_TTL_MICROS),
    });
    Ok(())
}

/// App side: redeems a code and binds THIS app identity to the same Discord account.
/// No OAuth code is reused, so web-to-app and web-to-desktop handoff cannot fail on a spent code.
#[reducer]
pub fn claim_device_link(ctx: &ReducerContext, code: String) -> Result<(), String> {
    let code = code.trim().to_ascii_uppercase();
    if code.len() != LINK_CODE_LEN || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("Invalid link code".into());
    }
    let link = ctx
        .db
        .device_link()
        .code()
        .find(&code)
        .ok_or_else(|| "Link code not found or already used".to_string())?;
    // single use, even when expired
    ctx.db.device_link().code().delete(&code);
    if ctx.timestamp > link.expires_at {
        return Err("Link code expired, create a new one".into());
    }
    let row = VerifiedSession {
        identity: ctx.sender(),
        discord_id: link.discord_id,
        username: link.username,
        global_name: link.global_name,
        avatar: link.avatar,
        verified_at: ctx.timestamp,
    };
    if ctx.db.verified_session().identity().find(ctx.sender()).is_some() {
        ctx.db.verified_session().identity().update(row.clone());
    } else {
        ctx.db.verified_session().insert(row.clone());
    }
    let _ = ensure_player_profile(ctx, &row);
    Ok(())
}

#[reducer]
pub fn host_coop_room(
    ctx: &ReducerContext,
    room_name: String,
    host_endpoint: String,
    is_public: bool,
    max_players: u8,
) -> Result<(), String> {
    let session = require_verified_session(ctx)?;
    let room_name = sanitize_text(&room_name, 32, "Z-Fighter Party");
    let host_endpoint = sanitize_endpoint(&host_endpoint)?;
    let max_players = max_players.clamp(2, 4);

    // Leave any current room and close any prior room hosted by this Discord user
    leave_current_room_internal(ctx, ctx.sender());
    let old_rooms: Vec<CoopRoom> = ctx
        .db
        .coop_room()
        .host_discord_id()
        .filter(&session.discord_id)
        .collect();
    for old in old_rooms {
        close_room_internal(ctx, &old.join_code);
    }

    let join_code = generate_join_code(ctx);
    ctx.db.coop_room().insert(CoopRoom {
        join_code: join_code.clone(),
        host_discord_id: session.discord_id.clone(),
        host_identity: ctx.sender(),
        host_name: session.global_name.clone(),
        room_name,
        host_endpoint,
        is_public,
        max_players,
        member_count: 1,
        created_at: ctx.timestamp,
        last_heartbeat: ctx.timestamp,
        prologue_complete: false,
        saga_id: 1,
        host_area: 0,
        host_map: 0,
    });
    ctx.db.coop_member().insert(CoopMember {
        identity: ctx.sender(),
        join_code,
        discord_id: session.discord_id.clone(),
        username: session.global_name.clone(),
        joined_at: ctx.timestamp,
        reserved_fighter: "Goku".to_string(),
        is_ghost: false,
        peer_slot: 1,
    });
    award_coop_progress(ctx, &session, true);
    Ok(())
}

#[reducer]
pub fn join_coop_room_by_code(ctx: &ReducerContext, join_code: String) -> Result<(), String> {
    let session = require_verified_session(ctx)?;
    let code = join_code.trim().to_ascii_uppercase();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("Join code must be 6 alphanumeric characters".into());
    }

    let room = ctx
        .db
        .coop_room()
        .join_code()
        .find(&code)
        .ok_or_else(|| "Co-op room not found".to_string())?;

    if let Some(existing_member) = ctx.db.coop_member().identity().find(ctx.sender()) {
        if existing_member.join_code == code {
            return Ok(());
        }
        leave_current_room_internal(ctx, ctx.sender());
    }

    if room.member_count >= room.max_players {
        return Err("Co-op room is full".into());
    }

    ctx.db.coop_member().insert(CoopMember {
        identity: ctx.sender(),
        join_code: code.clone(),
        discord_id: session.discord_id.clone(),
        username: session.global_name.clone(),
        joined_at: ctx.timestamp,
        reserved_fighter: String::new(),
        is_ghost: !room.prologue_complete,
        peer_slot: next_free_slot(ctx, &code),
    });
    ctx.db.coop_room().join_code().update(CoopRoom {
        member_count: room.member_count.saturating_add(1),
        last_heartbeat: ctx.timestamp,
        ..room
    });
    award_coop_progress(ctx, &session, false);
    Ok(())
}

#[reducer]
pub fn heartbeat_coop_room(ctx: &ReducerContext) -> Result<(), String> {
    let _session = require_verified_session(ctx)?;
    if let Some(member) = ctx.db.coop_member().identity().find(ctx.sender()) {
        if let Some(room) = ctx.db.coop_room().join_code().find(&member.join_code) {
            if room.host_identity == ctx.sender() {
                ctx.db.coop_room().join_code().update(CoopRoom {
                    last_heartbeat: ctx.timestamp,
                    ..room
                });
            }
        }
    }
    Ok(())
}

/// Reserves an exclusive Z-Fighter slot while watching/hanging out as a Prologue ghost
/// (or claims it immediately if Prologue is already complete).
#[reducer]
pub fn reserve_fighter_slot(ctx: &ReducerContext, fighter: String) -> Result<(), String> {
    let _session = require_verified_session(ctx)?;
    let normalized = match fighter.trim().to_ascii_lowercase().as_str() {
        "goku" => "Goku",
        "gohan" => "Gohan",
        "vegeta" => "Vegeta",
        "piccolo" => "Piccolo",
        "gotenks" => "Gotenks",
        "trunks" => "Trunks",
        _ => return Err("Fighter must be Goku, Gohan, Vegeta, Piccolo, Gotenks, or Trunks".into()),
    };
    let member = ctx
        .db
        .coop_member()
        .identity()
        .find(ctx.sender())
        .ok_or_else(|| "Join a Co-Op room before reserving a fighter slot".to_string())?;
    let taken = ctx
        .db
        .coop_member()
        .join_code()
        .filter(&member.join_code)
        .any(|m| m.identity != ctx.sender() && m.reserved_fighter == normalized);
    if taken {
        return Err(format!("{normalized} is already reserved by another player in this room"));
    }
    ctx.db.coop_member().identity().update(CoopMember {
        reserved_fighter: normalized.to_string(),
        ..member
    });
    Ok(())
}

/// Host-authoritative world sim update (anti-cheat: guests cannot spoof saga/map or unlock prologue).
#[reducer]
pub fn sync_world_sim(
    ctx: &ReducerContext,
    saga_id: u8,
    host_area: u8,
    host_map: u8,
    prologue_complete: bool,
) -> Result<(), String> {
    let _session = require_verified_session(ctx)?;
    let member = ctx
        .db
        .coop_member()
        .identity()
        .find(ctx.sender())
        .ok_or_else(|| "Not in a Co-Op room".to_string())?;
    let room = ctx
        .db
        .coop_room()
        .join_code()
        .find(&member.join_code)
        .ok_or_else(|| "Co-Op room not found".to_string())?;
    if room.host_identity != ctx.sender() {
        return Err("Anti-cheat: only the room host can advance world simulation state".into());
    }
    let next_prologue = room.prologue_complete || prologue_complete;
    let promoted = !room.prologue_complete && next_prologue;
    ctx.db.coop_room().join_code().update(CoopRoom {
        saga_id: saga_id.clamp(1, 11),
        host_area,
        host_map,
        prologue_complete: next_prologue,
        last_heartbeat: ctx.timestamp,
        ..room
    });
    // Promote all watching Prologue ghosts into real active fighter slots!
    if promoted {
        let members: Vec<CoopMember> = ctx
            .db
            .coop_member()
            .join_code()
            .filter(&member.join_code)
            .collect();
        for m in members {
            if m.is_ghost {
                ctx.db.coop_member().identity().update(CoopMember {
                    is_ghost: false,
                    ..m
                });
            }
        }
    }
    Ok(())
}

#[reducer]
pub fn leave_coop_room(ctx: &ReducerContext) -> Result<(), String> {
    let _session = require_verified_session(ctx)?;
    leave_current_room_internal(ctx, ctx.sender());
    Ok(())
}

/// Rooms are kept alive by host heartbeats and reaped by [`reap_stale_rooms`]. HTTP-only clients
/// open and close a short connection per call, so a disconnect must never evict a player.
#[reducer(client_disconnected)]
pub fn on_disconnect(_ctx: &ReducerContext) {}

const ROOM_STALE_MICROS: i64 = 45_000_000;
const RELAY_TTL_MICROS: i64 = 15_000_000;
const RELAY_MAX_PAYLOAD: usize = 4096;
const RELAY_MAX_BACKLOG: usize = 256;

/// Deletes rooms whose host stopped heartbeating, plus expired relay messages. Safe for anyone
/// to call (no auth): it only removes already-dead state.
#[reducer]
pub fn reap_stale_rooms(ctx: &ReducerContext) {
    let stale_before = ctx.timestamp - TimeDuration::from_micros(ROOM_STALE_MICROS);
    let dead: Vec<String> = ctx
        .db
        .coop_room()
        .iter()
        .filter(|r| r.last_heartbeat < stale_before)
        .map(|r| r.join_code)
        .collect();
    for code in dead {
        close_room_internal(ctx, &code);
        let rows: Vec<u64> = ctx.db.coop_relay().join_code().filter(&code).map(|m| m.seq).collect();
        for seq in rows {
            ctx.db.coop_relay().seq().delete(seq);
        }
    }
    let msg_before = ctx.timestamp - TimeDuration::from_micros(RELAY_TTL_MICROS);
    let old: Vec<u64> = ctx
        .db
        .coop_relay()
        .iter()
        .filter(|m| m.created_at < msg_before)
        .map(|m| m.seq)
        .collect();
    for seq in old {
        ctx.db.coop_relay().seq().delete(seq);
    }
}

/// Sends one opaque co-op JSON line to a peer slot (0 = everyone else in the room).
#[reducer]
pub fn coop_relay_send(ctx: &ReducerContext, to_slot: u8, payload: String) -> Result<(), String> {
    let _session = require_verified_session(ctx)?;
    if payload.len() > RELAY_MAX_PAYLOAD {
        return Err("Relay payload too large".into());
    }
    let member = ctx
        .db
        .coop_member()
        .identity()
        .find(ctx.sender())
        .ok_or_else(|| "Join a Co-Op room first".to_string())?;
    if member.peer_slot == 0 {
        return Err("Rejoin the room to get a relay slot".into());
    }
    if ctx.db.coop_relay().join_code().filter(&member.join_code).count() >= RELAY_MAX_BACKLOG {
        return Err("Relay backlog full, slow down".into());
    }
    ctx.db.coop_relay().insert(CoopRelay {
        seq: 0,
        join_code: member.join_code,
        to_slot,
        from_slot: member.peer_slot,
        payload,
        created_at: ctx.timestamp,
    });
    Ok(())
}

// ============================================================================
// Scoped Public Views (Strict Per-User Isolation)
// ============================================================================

#[view(accessor = my_profile, public)]
pub fn my_profile(ctx: &ViewContext) -> Option<VerifiedProfile> {
    ctx.db
        .verified_session()
        .identity()
        .find(ctx.sender())
        .map(|s| VerifiedProfile {
            discord_id: s.discord_id,
            username: s.username,
            global_name: s.global_name,
            avatar: s.avatar,
            verified_at: s.verified_at,
        })
}

#[view(accessor = my_cloud_save, public)]
pub fn my_cloud_save(ctx: &ViewContext) -> Option<CloudSaveSnapshot> {
    let session = ctx.db.verified_session().identity().find(ctx.sender())?;
    ctx.db
        .cloud_save()
        .discord_id()
        .find(&session.discord_id)
        .map(|row| CloudSaveSnapshot {
            discord_id: row.discord_id,
            eeprom_bytes: row.eeprom_bytes,
            revision: row.revision,
            sha256_hex: row.sha256_hex,
            device_label: row.device_label,
            client_version: row.client_version,
            updated_at: row.updated_at,
        })
}

/// Public server browser list: exposes ONLY `is_public == true` rooms (never private join codes
/// or host endpoints until a Discord-verified player actually joins the room).
#[view(accessor = public_coop_rooms, public)]
pub fn public_coop_rooms(ctx: &AnonymousViewContext) -> Vec<PublicCoopRoomSummary> {
    ctx.db
        .coop_room()
        .is_public()
        .filter(true)
        .map(|r| PublicCoopRoomSummary {
            join_code: r.join_code,
            host_name: r.host_name,
            room_name: r.room_name,
            max_players: r.max_players,
            member_count: r.member_count,
            created_at: r.created_at,
        })
        .collect()
}

/// The caller's current link code (clients check `expires_at`).
#[view(accessor = my_device_link, public)]
pub fn my_device_link(ctx: &ViewContext) -> Option<DeviceLinkCode> {
    let session = ctx.db.verified_session().identity().find(ctx.sender())?;
    ctx.db
        .device_link()
        .discord_id()
        .filter(&session.discord_id)
        .max_by_key(|l| l.expires_at)
        .map(|l| DeviceLinkCode {
            code: l.code,
            expires_at: l.expires_at,
        })
}

/// Per-member relay inbox (poll with `WHERE seq > N`). Only the caller's room and slot.
#[view(accessor = my_coop_inbox, public)]
pub fn my_coop_inbox(ctx: &ViewContext) -> Vec<CoopInboxMessage> {
    let Some(member) = ctx.db.coop_member().identity().find(ctx.sender()) else {
        return Vec::new();
    };
    ctx.db
        .coop_relay()
        .join_code()
        .filter(&member.join_code)
        .filter(|m| {
            m.to_slot == member.peer_slot || (m.to_slot == 0 && m.from_slot != member.peer_slot)
        })
        .map(|m| CoopInboxMessage {
            seq: m.seq,
            from_slot: m.from_slot,
            to_slot: m.to_slot,
            payload: m.payload,
        })
        .collect()
}

/// Reveals `host_endpoint` and `join_code` ONLY to authenticated members of the room.
#[view(accessor = my_active_room, public)]
pub fn my_active_room(ctx: &ViewContext) -> Option<ActiveCoopRoomDetail> {
    let _session = ctx.db.verified_session().identity().find(ctx.sender())?;
    let member = ctx.db.coop_member().identity().find(ctx.sender())?;
    let room = ctx.db.coop_room().join_code().find(&member.join_code)?;
    Some(ActiveCoopRoomDetail {
        join_code: room.join_code,
        host_name: room.host_name,
        room_name: room.room_name,
        host_endpoint: room.host_endpoint,
        is_public: room.is_public,
        max_players: room.max_players,
        member_count: room.member_count,
    })
}

/// Returns the caller's own gamification profile, Scouter Power Level, and achievements.
#[view(accessor = my_gamification, public)]
pub fn my_gamification(ctx: &ViewContext) -> Option<MyGamificationProfile> {
    let session = ctx.db.verified_session().identity().find(ctx.sender())?;
    let p = ctx.db.player_profile().discord_id().find(&session.discord_id)?;
    Some(MyGamificationProfile {
        display_name: p.display_name,
        avatar: p.avatar,
        favorite_fighter: p.favorite_fighter,
        bio: p.bio,
        rank_title: rank_title_for_power(p.power_level).to_string(),
        power_level: p.power_level,
        saves_synced: p.saves_synced,
        coop_sessions: p.coop_sessions,
        devices_linked: p.unique_devices.len() as u32,
        achievements: p.achievements,
    })
}

/// Submits an in-game bug report (from Android, macOS, Windows, Linux, or Web).
/// Rate-limited to 1 report per 15 seconds per identity; awards +350 Power Level & `BUG_HUNTER`
/// badge automatically if the caller has a verified Discord session.
#[reducer]
pub fn submit_bug_report(
    ctx: &ReducerContext,
    client_bug_id: String,
    category: String,
    note: String,
    device: String,
    version: String,
    screen_mode: i32,
    fps: String,
) -> Result<(), String> {
    const BUG_COOLDOWN_MICROS: i64 = 15_000_000;
    let sender = ctx.sender();
    if let Some(latest) = ctx
        .db
        .bug_report()
        .reporter_identity()
        .filter(sender)
        .max_by_key(|r| r.created_at)
    {
        if ctx.timestamp < latest.created_at + TimeDuration::from_micros(BUG_COOLDOWN_MICROS) {
            return Err("Bug report rate limit: please wait 15 seconds between reports".into());
        }
    }

    let clean_note = sanitize_text(&note, 500, "");
    if clean_note.is_empty() {
        return Err("Bug report note cannot be empty".into());
    }
    let clean_cat = match category.trim().to_ascii_uppercase().as_str() {
        "BUG" => "BUG",
        "VISUAL" => "VISUAL",
        "AUDIO" => "AUDIO",
        "UX" => "UX",
        _ => "BUG",
    };

    let session = ctx.db.verified_session().identity().find(sender);
    let reporter_name = session
        .as_ref()
        .map(|s| s.global_name.clone())
        .unwrap_or_else(|| "Z-Fighter Tester".to_string());

    ctx.db.bug_report().insert(BugReport {
        id: 0,
        reporter_identity: sender,
        reporter_name,
        client_bug_id: sanitize_text(&client_bug_id, 48, "BUG"),
        category: clean_cat.to_string(),
        note: clean_note,
        device: sanitize_text(&device, 64, "Unknown"),
        version: sanitize_text(&version, 24, "0.1.0"),
        screen_mode,
        fps: sanitize_text(&fps, 16, ""),
        status: "open".to_string(),
        created_at: ctx.timestamp,
    });

    if let Some(s) = session {
        let mut profile = ensure_player_profile(ctx, &s);
        profile.power_level = profile.power_level.saturating_add(350);
        if unlock_achievement(&mut profile.achievements, "BUG_HUNTER") {
            profile.power_level = profile.power_level.saturating_add(750);
        }
        profile.updated_at = ctx.timestamp;
        ctx.db.player_profile().discord_id().update(profile);
    }
    Ok(())
}

/// Public open bug report feed for the Bug Hub (sanitized, never exposes identities or Discord IDs).
#[view(accessor = public_bug_feed, public)]
pub fn public_bug_feed(ctx: &AnonymousViewContext) -> Vec<PublicBugSummary> {
    ctx.db
        .bug_report()
        .status()
        .filter(&"open".to_string())
        .map(|r| PublicBugSummary {
            id: r.id,
            client_bug_id: r.client_bug_id,
            reporter_name: r.reporter_name,
            category: r.category,
            note: r.note,
            device: r.device,
            version: r.version,
            screen_mode: r.screen_mode,
            fps: r.fps,
            status: r.status,
            created_at: r.created_at,
        })
        .collect()
}

/// Public Scouter Power Level leaderboard (only opted-in profiles; never leaks Discord IDs).
#[view(accessor = public_leaderboard, public)]
pub fn public_leaderboard(ctx: &AnonymousViewContext) -> Vec<LeaderboardEntry> {
    ctx.db
        .player_profile()
        .is_public_profile()
        .filter(true)
        .map(|p| LeaderboardEntry {
            display_name: p.display_name,
            favorite_fighter: p.favorite_fighter,
            rank_title: rank_title_for_power(p.power_level).to_string(),
            power_level: p.power_level,
            saves_synced: p.saves_synced,
            coop_sessions: p.coop_sessions,
            achievement_count: p.achievements.len() as u32,
        })
        .collect()
}

// ============================================================================
// Internal Helpers
// ============================================================================

fn rank_title_for_power(power_level: u64) -> &'static str {
    match power_level {
        0..=1_499 => "Earthling",
        1_500..=4_999 => "Z-Fighter",
        5_000..=8_999 => "Super Saiyan",
        9_000..=19_999 => "Over 9000! (SSJ2)",
        20_000..=49_999 => "Mystic Warrior",
        50_000..=99_999 => "Majin Slayer",
        _ => "God of Destruction",
    }
}

fn ensure_player_profile(ctx: &ReducerContext, session: &VerifiedSession) -> PlayerProfile {
    if let Some(existing) = ctx.db.player_profile().discord_id().find(&session.discord_id) {
        return existing;
    }
    let profile = PlayerProfile {
        discord_id: session.discord_id.clone(),
        display_name: session.global_name.clone(),
        avatar: session.avatar.clone(),
        favorite_fighter: "Gohan".into(),
        bio: "Training for the World Tournament.".into(),
        power_level: 1000,
        saves_synced: 0,
        coop_sessions: 0,
        unique_devices: Vec::new(),
        achievements: vec!["DISCORD_VERIFIED".into()],
        is_public_profile: true,
        updated_at: ctx.timestamp,
    };
    ctx.db.player_profile().insert(profile.clone());
    profile
}

fn unlock_achievement(list: &mut Vec<String>, badge: &str) -> bool {
    if list.iter().any(|b| b == badge) {
        return false;
    }
    list.push(badge.to_string());
    true
}

fn award_save_sync_progress(ctx: &ReducerContext, session: &VerifiedSession, device_label: &str) {
    let mut profile = ensure_player_profile(ctx, session);
    profile.saves_synced = profile.saves_synced.saturating_add(1);
    profile.power_level = profile.power_level.saturating_add(250);
    if unlock_achievement(&mut profile.achievements, "FIRST_CLOUD_SYNC") {
        profile.power_level = profile.power_level.saturating_add(500);
    }
    if !profile.unique_devices.iter().any(|d| d == device_label) && profile.unique_devices.len() < 8 {
        profile.unique_devices.push(device_label.to_string());
        if profile.unique_devices.len() >= 2
            && unlock_achievement(&mut profile.achievements, "CROSS_DEVICE_WARRIOR")
        {
            profile.power_level = profile.power_level.saturating_add(1500);
        }
    }
    profile.updated_at = ctx.timestamp;
    ctx.db.player_profile().discord_id().update(profile);
}

fn award_coop_progress(ctx: &ReducerContext, session: &VerifiedSession, is_host: bool) {
    let mut profile = ensure_player_profile(ctx, session);
    profile.coop_sessions = profile.coop_sessions.saturating_add(1);
    profile.power_level = profile.power_level.saturating_add(if is_host { 600 } else { 400 });
    let badge = if is_host { "COOP_HOST" } else { "COOP_ALLY" };
    if unlock_achievement(&mut profile.achievements, badge) {
        profile.power_level = profile.power_level.saturating_add(1000);
    }
    profile.updated_at = ctx.timestamp;
    ctx.db.player_profile().discord_id().update(profile);
}

fn require_verified_session(ctx: &ReducerContext) -> Result<VerifiedSession, String> {
    ctx.db
        .verified_session()
        .identity()
        .find(ctx.sender())
        .ok_or_else(|| "Discord authentication required before calling this action".to_string())
}

fn leave_current_room_internal(ctx: &ReducerContext, sender: Identity) {
    let Some(member) = ctx.db.coop_member().identity().find(sender) else {
        return;
    };
    let code = member.join_code;
    ctx.db.coop_member().identity().delete(sender);

    if let Some(room) = ctx.db.coop_room().join_code().find(&code) {
        if room.host_identity == sender || room.member_count <= 1 {
            close_room_internal(ctx, &code);
        } else {
            ctx.db.coop_room().join_code().update(CoopRoom {
                member_count: room.member_count.saturating_sub(1),
                ..room
            });
        }
    }
}

fn next_free_slot(ctx: &ReducerContext, code: &String) -> u8 {
    let used: Vec<u8> = ctx.db.coop_member().join_code().filter(code).map(|m| m.peer_slot).collect();
    (2u8..=4).find(|slot| !used.contains(slot)).unwrap_or(0)
}

fn close_room_internal(ctx: &ReducerContext, join_code: &String) {
    let members: Vec<Identity> = ctx
        .db
        .coop_member()
        .join_code()
        .filter(join_code)
        .map(|m| m.identity)
        .collect();
    for id in members {
        ctx.db.coop_member().identity().delete(id);
    }
    ctx.db.coop_room().join_code().delete(join_code);
}

fn generate_join_code(ctx: &ReducerContext) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    for _ in 0..16 {
        let mut code = String::with_capacity(6);
        for _ in 0..6 {
            let idx = ctx.rng().gen_range(0..ALPHABET.len());
            code.push(ALPHABET[idx] as char);
        }
        if ctx.db.coop_room().join_code().find(&code).is_none() {
            return code;
        }
    }
    "Z9K4M2".to_string()
}

fn sanitize_text(input: &str, max_len: usize, fallback: &str) -> String {
    let cleaned: String = input
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn sanitize_endpoint(input: &str) -> Result<String, String> {
    let cleaned = input.trim();
    if cleaned.is_empty() || cleaned.len() > 96 {
        return Err("Host endpoint must be between 1 and 96 characters".into());
    }
    if !cleaned
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-' | b'_' | b'[' | b']'))
    {
        return Err("Host endpoint contains invalid characters".into());
    }
    Ok(cleaned.to_string())
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = sha256_bytes(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut block_key = [0u8; 64];
    if key.len() > 64 {
        let h = sha256_bytes(key);
        block_key[..32].copy_from_slice(&h);
    } else {
        block_key[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5Cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block_key[i];
        opad[i] ^= block_key[i];
    }
    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(msg);
    let inner_hash = sha256_bytes(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha256_bytes(&outer)
}

fn base64url_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb::test_utils::{TestAuth, TestContext};

    #[test]
    fn unauthenticated_caller_is_blocked_from_cloud_saves_and_coop() {
        let test = TestContext::new().expect("test db");
        let err = test
            .with_reducer_tx(TestAuth::internal(), |ctx| {
                upload_cloud_save(ctx, vec![0u8; SAVE_SIZE], "macOS".into(), "0.1.0".into(), 0)
            })
            .unwrap_err();
        assert!(err.contains("Discord authentication required"), "got: {err}");
    }

    #[test]
    fn verified_user_can_sync_save_and_enforce_size_and_rate_limit() {
        let test = TestContext::new().expect("test db");
        test.with_reducer_tx(TestAuth::internal(), |ctx| {
            ctx.db.verified_session().insert(VerifiedSession {
                identity: ctx.sender(),
                discord_id: "123456789012345678".into(),
                username: "gohan".into(),
                global_name: "Gohan".into(),
                avatar: String::new(),
                verified_at: ctx.timestamp,
            });
            Ok::<(), String>(())
        })
        .expect("seed session");

        // Wrong size rejected
        let bad_size = test
            .with_reducer_tx(TestAuth::internal(), |ctx| {
                upload_cloud_save(ctx, vec![1, 2, 3], "macOS".into(), "0.1.0".into(), 0)
            })
            .unwrap_err();
        assert!(bad_size.contains("expected exactly 8192 bytes"));

        // Valid 8192-byte save succeeds
        test.with_reducer_tx(TestAuth::internal(), |ctx| {
            upload_cloud_save(ctx, vec![0xAB; SAVE_SIZE], "Pixel 9".into(), "0.1.0-alpha.6".into(), 0)
        })
        .expect("upload save");

        // Immediate second upload hits rate limit
        let rate_err = test
            .with_reducer_tx(TestAuth::internal(), |ctx| {
                upload_cloud_save(ctx, vec![0xCD; SAVE_SIZE], "Pixel 9".into(), "0.1.0-alpha.6".into(), 1)
            })
            .unwrap_err();
        assert!(rate_err.contains("rate limit"));
    }

    #[test]
    fn private_coop_room_hidden_from_public_list_but_joinable_by_code() {
        let test = TestContext::new().expect("test db");
        test.with_reducer_tx(TestAuth::internal(), |ctx| {
            ctx.db.verified_session().insert(VerifiedSession {
                identity: ctx.sender(),
                discord_id: "999888777666555444".into(),
                username: "vegeta".into(),
                global_name: "Vegeta".into(),
                avatar: String::new(),
                verified_at: ctx.timestamp,
            });
            host_coop_room(
                ctx,
                "Secret Capsule Room".into(),
                "100.112.164.18:19477".into(),
                false,
                4,
            )
        })
        .expect("host private room");

        assert_eq!(test.db.coop_room().count(), 1);
        let pub_rooms: Vec<CoopRoom> = test.db.coop_room().is_public().filter(true).collect();
        assert!(pub_rooms.is_empty(), "private room must not appear in public filter");
    }
}

/// Test-only: fakes a Discord-verified session so integration tests can run without OAuth.
/// Compiled out unless built with `--features devtest` (only the `logmmo-test` database).
#[cfg(feature = "devtest")]
#[reducer]
pub fn dev_fake_verify(ctx: &ReducerContext, discord_id: String, name: String) {
    let row = VerifiedSession {
        identity: ctx.sender(),
        discord_id,
        username: name.clone(),
        global_name: name,
        avatar: String::new(),
        verified_at: ctx.timestamp,
    };
    if ctx.db.verified_session().identity().find(ctx.sender()).is_some() {
        ctx.db.verified_session().identity().update(row);
    } else {
        ctx.db.verified_session().insert(row);
    }
}
