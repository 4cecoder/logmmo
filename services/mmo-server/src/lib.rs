//! Pure-Rust domain model, SpacetimeDB table schema, reducers, and server-authoritative
//! anti-cheat / anti-grief rules for the LogMMO World Hub, Cloud Saves, Instanced Co-Op
//! Storymode Rooms, Shared Bosses, Zone Chat, and Spatial Proximity Voice.
//!
//! Designed to run both inside a SpacetimeDB WASM module (`crate-type = ["cdylib", "rlib"]`)
//! and directly under `cargo test` on any developer host without requiring a live SpacetimeDB
//! daemon.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// Maximum concurrent players assigned to a single open-world MMO shard.
pub const MAX_PLAYERS_PER_SHARD: usize = 150;

/// Reserved room code representing the open-world MMO shard rather than a private co-op room.
pub const GLOBAL_ROOM_CODE: &str = "GLOBAL";

/// Default maximum players in a co-op storymode room.
pub const DEFAULT_COOP_ROOM_MAX_PLAYERS: u8 = 4;

/// Hard upper bound for co-op storymode room capacity (one per playable Z-fighter).
pub const MAX_COOP_ROOM_PLAYERS: u8 = 5;

/// Cloud save slot indices allowed per Discord account (`0..=2`).
pub const MAX_CLOUD_SAVE_SLOTS: u8 = 3;

/// Maximum pixel delta per movement tick before triggering speed-hack rejection.
pub const MAX_STEP_PIXELS_PER_TICK: i32 = 24;

/// Maximum chat message length in characters.
pub const MAX_ZONE_CHAT_LEN: usize = 240;

/// Maximum retained zone chat messages in memory (ring buffer).
pub const MAX_RETAINED_CHAT_MESSAGES: usize = 512;

/// Distance in pixels beyond which proximity voice gain reaches `0.0`.
pub const VOICE_HEAR_RADIUS_PX: f32 = 260.0;

/// Distance in pixels within which proximity voice gain is `1.0`.
pub const VOICE_FULL_GAIN_PX: f32 = 48.0;

/// `format` tag required by the co-op storymode saga manifest.
pub const COOP_SAGA_MANIFEST_FORMAT: &str = "logmmo-coop-sagas-1";

/// Canonical number of co-op storymode sagas in *Buu's Fury* (`1..=11`).
pub const TOTAL_COOP_STORY_SAGAS: usize = 11;

/// Roster of playable Z-fighters allowed in the co-op saga manifest.
pub const VALID_COOP_FIGHTERS: [&str; 5] = ["Goku", "Gohan", "Vegeta", "Goten", "Trunks"];

/// Embedded copy of the canonical 11-saga co-op storymode manifest, vendored
/// byte-for-byte from `crates/game/data/coop-story-sagas.json` (which the game
/// client also embeds) so this crate stays self-contained for `spacetime publish`.
/// A unit test asserts the vendored copy never drifts from the canonical file.
const COOP_STORY_SAGAS_JSON: &str = include_str!("../data/coop-story-sagas.json");

/// One saga entry in the co-op storymode manifest (`coop-story-sagas.json`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SagaCoopEntry {
    /// 1-based saga ID (`1..=11`), aligned with `crates/formats/data/saga-starts.json`.
    pub saga_id: u8,
    pub name: String,
    pub chapter: String,
    pub start_area: u8,
    pub start_map: u8,
    pub start_sub: u8,
    pub recommended_level: u16,
    /// `true` only for saga 1, whose room start is gated behind the Other World prologue.
    pub prologue_locked: bool,
    pub key_bosses: Vec<String>,
    /// Playable Z-fighters during this saga (subset of [`VALID_COOP_FIGHTERS`]).
    pub playable_fighters: Vec<String>,
}

/// Complete every-saga co-op storymode manifest served by the MMO hub.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SagaCoopManifest {
    pub format: String,
    pub game: String,
    pub notes: String,
    pub sagas: Vec<SagaCoopEntry>,
}

impl SagaCoopManifest {
    /// Looks up a saga entry by its 1-based saga ID (`1..=11`).
    pub fn by_id(&self, saga_id: u8) -> Option<&SagaCoopEntry> {
        self.sagas.iter().find(|entry| entry.saga_id == saga_id)
    }

    /// Server-authoritative validation of the saga manifest invariants.
    ///
    /// # Errors
    /// Returns [`MmoError::InvalidManifest`] when the format tag, saga count/order,
    /// metadata, roster, or prologue gating deviate from the canonical contract.
    pub fn validate(&self) -> Result<(), MmoError> {
        if self.format != COOP_SAGA_MANIFEST_FORMAT {
            return Err(MmoError::InvalidManifest(format!(
                "format must be '{COOP_SAGA_MANIFEST_FORMAT}' (got '{}')",
                self.format
            )));
        }
        if self.sagas.len() != TOTAL_COOP_STORY_SAGAS {
            return Err(MmoError::InvalidManifest(format!(
                "expected exactly {TOTAL_COOP_STORY_SAGAS} sagas (got {})",
                self.sagas.len()
            )));
        }
        for (idx, saga) in self.sagas.iter().enumerate() {
            if usize::from(saga.saga_id) != idx + 1 {
                return Err(MmoError::InvalidManifest(format!(
                    "sagas[{idx}] must have saga_id {} (got {})",
                    idx + 1,
                    saga.saga_id
                )));
            }
            if saga.name.trim().is_empty() || saga.chapter.trim().is_empty() {
                return Err(MmoError::InvalidManifest(format!(
                    "saga {} needs non-empty name and chapter",
                    saga.saga_id
                )));
            }
            if saga.key_bosses.is_empty() {
                return Err(MmoError::InvalidManifest(format!(
                    "saga {} must list at least one key boss",
                    saga.saga_id
                )));
            }
            if saga.playable_fighters.is_empty() {
                return Err(MmoError::InvalidManifest(format!(
                    "saga {} must list at least one playable fighter",
                    saga.saga_id
                )));
            }
            for fighter in &saga.playable_fighters {
                if !VALID_COOP_FIGHTERS.contains(&fighter.as_str()) {
                    return Err(MmoError::InvalidManifest(format!(
                        "saga {} lists unknown fighter '{fighter}' (expected one of {VALID_COOP_FIGHTERS:?})",
                        saga.saga_id
                    )));
                }
            }
            if !(60..=250).contains(&saga.recommended_level) {
                return Err(MmoError::InvalidManifest(format!(
                    "saga {} recommended_level {} outside 60..=250",
                    saga.saga_id, saga.recommended_level
                )));
            }
            if saga.prologue_locked != (saga.saga_id == 1) {
                return Err(MmoError::InvalidManifest(format!(
                    "saga {} prologue_locked must be {} (only saga 1 is prologue-gated)",
                    saga.saga_id,
                    saga.saga_id == 1
                )));
            }
        }
        Ok(())
    }
}

/// Returns the canonical embedded saga manifest, validated once on first access.
///
/// # Panics
/// Only if the vendored `coop-story-sagas.json` fails to parse or validate, which
/// is a build-time packaging bug caught by the unit tests.
pub fn coop_saga_manifest() -> &'static SagaCoopManifest {
    static MANIFEST: OnceLock<SagaCoopManifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        let manifest: SagaCoopManifest = serde_json::from_str(COOP_STORY_SAGAS_JSON)
            .expect("vendored coop-story-sagas.json must parse");
        if let Err(err) = manifest.validate() {
            panic!("vendored coop-story-sagas.json must validate: {err}");
        }
        manifest
    })
}

/// Supported identity providers for LogMMO accounts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AuthProvider {
    Discord,
    GitHub,
    Guest,
}

/// Registered player account linked to a unique Discord user ID.
///
/// SpacetimeDB table equivalent: `#[spacetimedb::table(name = player_account, public)]`
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlayerAccount {
    /// Primary key: SpacetimeDB caller identity (hex string or client token).
    pub identity: String,
    /// Unique Discord user ID (`snowflake` string).
    pub discord_user_id: String,
    pub username: String,
    pub avatar_url: String,
    pub total_playtime_secs: u64,
    pub created_at: u64,
    pub last_seen_at: u64,
}

/// Composite primary key for [`CloudSaveSlot`].
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct CloudSaveKey {
    pub discord_user_id: String,
    /// Slot index `0..=2`.
    pub slot_index: u8,
}

/// Encrypted or hex-encoded save blob synced across devices for a Discord account.
///
/// SpacetimeDB table equivalent: `#[spacetimedb::table(name = cloud_save_slot)]`
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloudSaveSlot {
    pub discord_user_id: String,
    /// Slot index `0..=2`.
    pub slot_index: u8,
    pub save_blob: Vec<u8>,
    /// 64-character lowercase hex SHA-256 checksum of `save_blob`.
    pub checksum_sha256: String,
    pub character_id: u8,
    pub level: u16,
    pub saga_id: u8,
    pub area_id: u8,
    pub map_id: u8,
    pub power_level: u32,
    pub device_name: String,
    pub updated_at: u64,
}

/// Host-authoritative co-op storymode room.
///
/// SpacetimeDB table equivalent: `#[spacetimedb::table(name = coop_room, public)]`
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CoopRoom {
    /// 6-character uppercase alphanumeric join code (e.g. `"Z9K4M2"`).
    pub room_code: String,
    pub host_identity: String,
    pub saga_id: u8,
    pub area_id: u8,
    pub map_id: u8,
    pub sub_id: u8,
    /// Maximum players allowed in this room (default `4`, max `5`).
    pub max_players: u8,
    pub is_public: bool,
    /// JSON-serialized sorted array of shared story flag IDs (e.g. `"[1,2,13]"`).
    pub shared_story_flags_json: String,
    /// Active member identities (always includes `host_identity` while open).
    pub members: BTreeSet<String>,
    /// Identities muted by the room host for proximity voice.
    pub muted_players: BTreeSet<String>,
    /// Whether non-host helpers may deal damage to shared bosses.
    pub allow_helper_boss_damage: bool,
    /// Anti-grief guard: defaults to `false` so only the host can advance story flags.
    pub allow_helper_story_advance: bool,
    pub created_at: u64,
}

/// Live world presence and combat vitals for an online player.
///
/// SpacetimeDB table equivalent: `#[spacetimedb::table(name = world_player_state, public)]`
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorldPlayerState {
    pub identity: String,
    /// `"GLOBAL"` for the open-world MMO shard, or a 6-char [`CoopRoom::room_code`].
    pub room_code: String,
    pub shard_id: u32,
    pub discord_username: String,
    pub character_id: u8,
    pub is_ssj: bool,
    pub level: u16,
    pub area_id: u8,
    pub map_id: u8,
    pub sub_id: u8,
    pub x: i32,
    pub y: i32,
    pub facing: u8,
    pub anim_state: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub ki: u16,
    pub max_ki: u16,
    pub voice_muted: bool,
    pub updated_at: u64,
}

/// Composite primary key for [`SharedBossState`].
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct SharedBossKey {
    pub room_code: String,
    pub area_id: u8,
    pub map_id: u8,
    pub boss_slot: u8,
}

/// Server-authoritative health and phase state for a shared co-op/MMO boss encounter.
///
/// SpacetimeDB table equivalent: `#[spacetimedb::table(name = shared_boss_state, public)]`
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SharedBossState {
    pub room_code: String,
    pub area_id: u8,
    pub map_id: u8,
    pub boss_slot: u8,
    pub boss_name: String,
    pub hp: u32,
    pub max_hp: u32,
    /// Encounter phase (`1` = >66% HP, `2` = 34..=66% HP, `3` = <=33% HP).
    pub phase: u8,
    pub defeated: bool,
}

impl SharedBossState {
    /// Projects the authoritative boss state into the client wire snapshot
    /// (drops the internal `room_code` scoping key).
    pub fn snapshot(&self) -> SharedBossSnapshot {
        SharedBossSnapshot {
            area_id: self.area_id,
            map_id: self.map_id,
            boss_slot: self.boss_slot,
            boss_name: self.boss_name.clone(),
            hp: self.hp,
            max_hp: self.max_hp,
            phase: self.phase,
            defeated: self.defeated,
        }
    }
}

/// Wire snapshot of a shared boss encounter, field-for-field compatible with the
/// game client's `net_coop::SharedBossSnapshot` (identical JSON field names), used
/// to populate `CoopStorySync::active_bosses` on the client.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SharedBossSnapshot {
    pub area_id: u8,
    pub map_id: u8,
    pub boss_slot: u8,
    pub boss_name: String,
    pub hp: u32,
    pub max_hp: u32,
    pub phase: u8,
    pub defeated: bool,
}

/// Zone-scoped chat message visible to players in the same room and area.
///
/// SpacetimeDB table equivalent: `#[spacetimedb::table(name = zone_chat_message, public)]`
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ZoneChatMessage {
    pub id: u64,
    pub room_code: String,
    pub area_id: u8,
    pub sender_name: String,
    pub message: String,
    pub sent_at: u64,
}

/// Verdict returned by server-authoritative anti-cheat and anti-grief checks.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AntiCheatVerdict {
    Ok,
    RejectedSpeedHack { delta_px: i32 },
    RejectedGriefAction { reason: String },
}

/// Reducer errors returned by [`MmoWorldState`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum MmoError {
    InvalidInput(String),
    InvalidManifest(String),
    DuplicateDiscordUserId(String),
    InvalidSaveSlot(u8),
    InvalidChecksum,
    RoomAlreadyExists(String),
    RoomNotFound(String),
    RoomFull { room_code: String, max_players: u8 },
    BossNotFound,
    Unauthorized(String),
    SpeedHack { delta_px: i32 },
}

impl Display for MmoError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            Self::InvalidManifest(msg) => write!(f, "invalid co-op saga manifest: {msg}"),
            Self::DuplicateDiscordUserId(id) => {
                write!(f, "discord_user_id '{id}' is already linked to another identity")
            }
            Self::InvalidSaveSlot(slot) => {
                write!(
                    f,
                    "cloud save slot {slot} out of range (expected 0..{})",
                    MAX_CLOUD_SAVE_SLOTS
                )
            }
            Self::InvalidChecksum => {
                f.write_str("checksum_sha256 must be a 64-character hex string")
            }
            Self::RoomAlreadyExists(code) => write!(f, "co-op room '{code}' already exists"),
            Self::RoomNotFound(code) => write!(f, "co-op room '{code}' not found"),
            Self::RoomFull {
                room_code,
                max_players,
            } => write!(f, "co-op room '{room_code}' is full ({max_players} players)"),
            Self::BossNotFound => f.write_str("shared boss not found for room/map/slot"),
            Self::Unauthorized(reason) => write!(f, "unauthorized: {reason}"),
            Self::SpeedHack { delta_px } => {
                write!(
                    f,
                    "movement delta {delta_px}px exceeds max {MAX_STEP_PIXELS_PER_TICK}px/tick"
                )
            }
        }
    }
}

impl std::error::Error for MmoError {}

/// Input payload for [`MmoWorldState::sync_cloud_save`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloudSaveSyncInput {
    pub discord_user_id: String,
    pub slot_index: u8,
    pub save_blob: Vec<u8>,
    pub checksum_sha256: String,
    pub character_id: u8,
    pub level: u16,
    pub saga_id: u8,
    pub area_id: u8,
    pub map_id: u8,
    pub power_level: u32,
    pub device_name: String,
    pub updated_at: u64,
}

/// Schema version of [`CloudSaveEnvelope`].
pub const CLOUD_SAVE_SCHEMA_VERSION: u16 = 1;

/// Wire envelope for a cross-device cloud save, field-for-field compatible with the
/// game client's `net_coop::CloudSaveEnvelope` (identical JSON field names).
///
/// The client hex-encodes the save blob and validates locally before upload; the hub
/// decodes it via [`CloudSaveEnvelope::into_sync_input`] and stores the raw bytes in
/// [`CloudSaveSlot`]. Downloads round-trip through [`CloudSaveEnvelope::from_cloud_slot`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloudSaveEnvelope {
    pub schema_version: u16,
    pub discord_user_id: String,
    /// Slot index `0..=2`.
    pub slot_index: u8,
    /// Hex-encoded save blob (non-empty, even length).
    pub save_blob_hex: String,
    /// 64-character hex SHA-256 digest of the decoded `save_blob`.
    pub checksum_sha256: String,
    pub character_id: u8,
    pub level: u16,
    pub saga_id: u8,
    pub area_id: u8,
    pub map_id: u8,
    pub power_level: u32,
    pub device_name: String,
    /// Client epoch-milliseconds timestamp; treated as an opaque ordering key.
    pub updated_at_ms: u64,
}

impl CloudSaveEnvelope {
    /// Validates schema version, slot range, hex blob integrity, and checksum shape.
    ///
    /// # Errors
    /// Returns [`MmoError`] describing the first violated invariant.
    pub fn validate(&self) -> Result<(), MmoError> {
        if self.schema_version != CLOUD_SAVE_SCHEMA_VERSION {
            return Err(MmoError::InvalidInput(format!(
                "unsupported cloud save schema version {}",
                self.schema_version
            )));
        }
        if self.discord_user_id.trim().is_empty() {
            return Err(MmoError::InvalidInput(
                "discord_user_id must not be empty".to_string(),
            ));
        }
        if self.slot_index >= MAX_CLOUD_SAVE_SLOTS {
            return Err(MmoError::InvalidSaveSlot(self.slot_index));
        }
        if self.save_blob_hex.is_empty()
            || !self.save_blob_hex.len().is_multiple_of(2)
            || !self.save_blob_hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(MmoError::InvalidInput(
                "save_blob_hex must be non-empty even-length hex".to_string(),
            ));
        }
        if !is_valid_sha256_hex(&self.checksum_sha256) {
            return Err(MmoError::InvalidChecksum);
        }
        Ok(())
    }

    /// Validates this envelope and converts it into a [`CloudSaveSyncInput`] reducer payload.
    ///
    /// # Errors
    /// Fails validation or hex-decoding of `save_blob_hex`.
    pub fn into_sync_input(self) -> Result<CloudSaveSyncInput, MmoError> {
        self.validate()?;
        Ok(CloudSaveSyncInput {
            discord_user_id: self.discord_user_id,
            slot_index: self.slot_index,
            save_blob: decode_hex_blob(&self.save_blob_hex)?,
            checksum_sha256: self.checksum_sha256,
            character_id: self.character_id,
            level: self.level,
            saga_id: self.saga_id,
            area_id: self.area_id,
            map_id: self.map_id,
            power_level: self.power_level,
            device_name: self.device_name,
            updated_at: self.updated_at_ms,
        })
    }

    /// Builds the downloadable client envelope from a stored cloud save slot.
    pub fn from_cloud_slot(slot: &CloudSaveSlot) -> Self {
        Self {
            schema_version: CLOUD_SAVE_SCHEMA_VERSION,
            discord_user_id: slot.discord_user_id.clone(),
            slot_index: slot.slot_index,
            save_blob_hex: encode_hex_blob(&slot.save_blob),
            checksum_sha256: slot.checksum_sha256.clone(),
            character_id: slot.character_id,
            level: slot.level,
            saga_id: slot.saga_id,
            area_id: slot.area_id,
            map_id: slot.map_id,
            power_level: slot.power_level,
            device_name: slot.device_name.clone(),
            updated_at_ms: slot.updated_at,
        }
    }
}

/// Decodes an even-length lowercase/uppercase hex string into raw bytes.
fn decode_hex_blob(hex: &str) -> Result<Vec<u8>, MmoError> {
    if !hex.len().is_multiple_of(2) {
        return Err(MmoError::InvalidInput(
            "save_blob_hex must have an even number of hex digits".to_string(),
        ));
    }
    (0..hex.len() / 2)
        .map(|i| {
            u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
                .map_err(|_| MmoError::InvalidInput("save_blob_hex must be valid hex".to_string()))
        })
        .collect()
}

/// Encodes raw bytes as lowercase hex.
fn encode_hex_blob(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Input payload for [`MmoWorldState::update_player_state`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlayerStateUpdate {
    pub identity: String,
    pub room_code: String,
    pub discord_username: String,
    pub character_id: u8,
    pub is_ssj: bool,
    pub level: u16,
    pub area_id: u8,
    pub map_id: u8,
    pub sub_id: u8,
    pub x: i32,
    pub y: i32,
    pub facing: u8,
    pub anim_state: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub ki: u16,
    pub max_ki: u16,
    pub updated_at: u64,
}

/// Authoritative in-memory state mirroring the SpacetimeDB tables for LogMMO.
#[derive(Clone, Debug, Default)]
pub struct MmoWorldState {
    pub accounts: BTreeMap<String, PlayerAccount>,
    pub discord_to_identity: BTreeMap<String, String>,
    pub cloud_saves: BTreeMap<CloudSaveKey, CloudSaveSlot>,
    pub rooms: BTreeMap<String, CoopRoom>,
    pub players: BTreeMap<String, WorldPlayerState>,
    pub shared_bosses: BTreeMap<SharedBossKey, SharedBossState>,
    pub zone_chat: Vec<ZoneChatMessage>,
    pub personal_mutes: BTreeMap<String, BTreeSet<String>>,
    next_chat_id: u64,
}

impl MmoWorldState {
    /// Creates an empty MMO world state.
    pub fn new() -> Self {
        Self {
            next_chat_id: 1,
            ..Self::default()
        }
    }

    /// Assigns the lowest-population open-world shard under [`MAX_PLAYERS_PER_SHARD`].
    pub fn pick_shard(&self) -> u32 {
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for p in self.players.values() {
            if p.room_code == GLOBAL_ROOM_CODE {
                *counts.entry(p.shard_id).or_insert(0) += 1;
            }
        }
        for shard in 1..=u32::MAX {
            if counts.get(&shard).copied().unwrap_or(0) < MAX_PLAYERS_PER_SHARD {
                return shard;
            }
        }
        1
    }

    /// Reducer: links or updates a player's Discord account (`discord_user_id` is unique).
    pub fn link_discord_account(
        &mut self,
        identity: impl Into<String>,
        discord_user_id: impl Into<String>,
        username: impl Into<String>,
        avatar_url: impl Into<String>,
        now_secs: u64,
    ) -> Result<PlayerAccount, MmoError> {
        let identity = identity.into();
        let discord_user_id = discord_user_id.into();
        let username = username.into();
        let avatar_url = avatar_url.into();

        if identity.trim().is_empty() || discord_user_id.trim().is_empty() {
            return Err(MmoError::InvalidInput(
                "identity and discord_user_id must not be empty".to_string(),
            ));
        }
        if username.trim().is_empty() {
            return Err(MmoError::InvalidInput(
                "username must not be empty".to_string(),
            ));
        }

        if let Some(existing_owner) = self.discord_to_identity.get(&discord_user_id)
            && existing_owner != &identity
        {
            return Err(MmoError::DuplicateDiscordUserId(discord_user_id));
        }

        // If this identity previously owned a different Discord ID, release the old index entry.
        if let Some(prev) = self.accounts.get(&identity)
            && prev.discord_user_id != discord_user_id
        {
            self.discord_to_identity.remove(&prev.discord_user_id);
        }

        let created_at = self
            .accounts
            .get(&identity)
            .map_or(now_secs, |acc| acc.created_at);
        let total_playtime_secs = self
            .accounts
            .get(&identity)
            .map_or(0, |acc| acc.total_playtime_secs);

        let account = PlayerAccount {
            identity: identity.clone(),
            discord_user_id: discord_user_id.clone(),
            username,
            avatar_url,
            total_playtime_secs,
            created_at,
            last_seen_at: now_secs,
        };

        self.discord_to_identity
            .insert(discord_user_id, identity.clone());
        self.accounts.insert(identity, account.clone());
        Ok(account)
    }

    /// Reducer: validates and upserts a cloud save slot (`0..=2`) for a Discord account.
    pub fn sync_cloud_save(&mut self, input: CloudSaveSyncInput) -> Result<CloudSaveSlot, MmoError> {
        if input.discord_user_id.trim().is_empty() {
            return Err(MmoError::InvalidInput(
                "discord_user_id must not be empty".to_string(),
            ));
        }
        if input.slot_index >= MAX_CLOUD_SAVE_SLOTS {
            return Err(MmoError::InvalidSaveSlot(input.slot_index));
        }
        if input.save_blob.is_empty() {
            return Err(MmoError::InvalidInput(
                "save_blob must not be empty".to_string(),
            ));
        }
        if !is_valid_sha256_hex(&input.checksum_sha256) {
            return Err(MmoError::InvalidChecksum);
        }

        let key = CloudSaveKey {
            discord_user_id: input.discord_user_id.clone(),
            slot_index: input.slot_index,
        };
        let slot = CloudSaveSlot {
            discord_user_id: input.discord_user_id,
            slot_index: input.slot_index,
            save_blob: input.save_blob,
            checksum_sha256: input.checksum_sha256.to_ascii_lowercase(),
            character_id: input.character_id,
            level: input.level,
            saga_id: input.saga_id,
            area_id: input.area_id,
            map_id: input.map_id,
            power_level: input.power_level,
            device_name: input.device_name,
            updated_at: input.updated_at,
        };
        self.cloud_saves.insert(key, slot.clone());
        Ok(slot)
    }

    /// Lists all cloud save slots (`0..=2`) belonging to `discord_user_id`.
    pub fn list_cloud_saves(&self, discord_user_id: &str) -> Vec<&CloudSaveSlot> {
        self.cloud_saves
            .values()
            .filter(|slot| slot.discord_user_id == discord_user_id)
            .collect()
    }

    /// Returns the most recently updated cloud save slot for `discord_user_id`
    /// (cross-device restore path), breaking ties by lowest slot index.
    pub fn latest_cloud_save(&self, discord_user_id: &str) -> Option<&CloudSaveSlot> {
        self.list_cloud_saves(discord_user_id)
            .into_iter()
            .max_by_key(|slot| (slot.updated_at, u8::MAX - slot.slot_index))
    }

    /// Decoded shared story flags for a co-op room (sorted, deduplicated), ready to
    /// populate the client's `CoopStorySync::shared_flags`.
    ///
    /// # Errors
    /// [`MmoError::RoomNotFound`] when the room code is unknown or open-world (`GLOBAL`):
    /// shared story flags are a private-room concept.
    pub fn room_story_flags(&self, room_code: &str) -> Result<Vec<u16>, MmoError> {
        let code = normalize_room_code(room_code)?;
        let Some(room) = self.rooms.get(&code) else {
            return Err(MmoError::RoomNotFound(code));
        };
        Ok(serde_json::from_str::<BTreeSet<u16>>(&room.shared_story_flags_json)
            .map(|flags| flags.into_iter().collect())
            .unwrap_or_default())
    }

    /// All shared boss snapshots for a room ordered by `(area_id, map_id, boss_slot)`,
    /// ready to populate the client's `CoopStorySync::active_bosses` (defeated bosses
    /// are included so clients can render the outcome).
    ///
    /// # Errors
    /// [`MmoError::RoomNotFound`] when a non-`GLOBAL` room code is unknown.
    pub fn room_active_bosses(&self, room_code: &str) -> Result<Vec<SharedBossSnapshot>, MmoError> {
        let raw = room_code.trim();
        if raw.is_empty() || raw.eq_ignore_ascii_case(GLOBAL_ROOM_CODE) {
            return Ok(self.global_boss_snapshots());
        }
        let code = normalize_room_code(raw)?;
        if !self.rooms.contains_key(&code) {
            return Err(MmoError::RoomNotFound(code));
        }
        Ok(self.boss_snapshots_in_room(&code))
    }

    /// Shared boss snapshots for the open-world shard, ordered by map position.
    fn global_boss_snapshots(&self) -> Vec<SharedBossSnapshot> {
        self.shared_bosses
            .values()
            .filter(|boss| boss.room_code == GLOBAL_ROOM_CODE)
            .map(SharedBossState::snapshot)
            .collect()
    }

    /// Shared boss snapshots for one specific room code, ordered by map position.
    fn boss_snapshots_in_room(&self, code: &str) -> Vec<SharedBossSnapshot> {
        self.shared_bosses
            .values()
            .filter(|boss| boss.room_code == code)
            .map(SharedBossState::snapshot)
            .collect()
    }

    /// Reducer: creates a host-authoritative co-op storymode room with a 6-character join code.
    #[allow(clippy::too_many_arguments)]
    pub fn create_coop_room(
        &mut self,
        room_code: impl Into<String>,
        host_identity: impl Into<String>,
        saga_id: u8,
        area_id: u8,
        map_id: u8,
        sub_id: u8,
        max_players: Option<u8>,
        is_public: bool,
        created_at: u64,
    ) -> Result<CoopRoom, MmoError> {
        let code = normalize_room_code(&room_code.into())?;
        let host_identity = host_identity.into();
        if host_identity.trim().is_empty() {
            return Err(MmoError::InvalidInput(
                "host_identity must not be empty".to_string(),
            ));
        }
        if coop_saga_manifest().by_id(saga_id).is_none() {
            return Err(MmoError::InvalidInput(format!(
                "saga_id {saga_id} is not a known co-op story saga (1..={TOTAL_COOP_STORY_SAGAS})"
            )));
        }
        if self.rooms.contains_key(&code) {
            return Err(MmoError::RoomAlreadyExists(code));
        }

        let capped_max = max_players
            .unwrap_or(DEFAULT_COOP_ROOM_MAX_PLAYERS)
            .clamp(1, MAX_COOP_ROOM_PLAYERS);
        let mut members = BTreeSet::new();
        members.insert(host_identity.clone());

        let room = CoopRoom {
            room_code: code.clone(),
            host_identity: host_identity.clone(),
            saga_id,
            area_id,
            map_id,
            sub_id,
            max_players: capped_max,
            is_public,
            shared_story_flags_json: "[]".to_string(),
            members,
            muted_players: BTreeSet::new(),
            allow_helper_boss_damage: true,
            allow_helper_story_advance: false,
            created_at,
        };
        self.rooms.insert(code.clone(), room.clone());

        if let Some(player) = self.players.get_mut(&host_identity) {
            player.room_code = code;
        }
        Ok(room)
    }

    /// Reducer: joins an existing co-op room if capacity permits.
    pub fn join_coop_room(
        &mut self,
        room_code: &str,
        identity: impl Into<String>,
    ) -> Result<CoopRoom, MmoError> {
        let code = normalize_room_code(room_code)?;
        let identity = identity.into();
        let Some(room) = self.rooms.get_mut(&code) else {
            return Err(MmoError::RoomNotFound(code));
        };
        if !room.members.contains(&identity) && room.members.len() >= usize::from(room.max_players)
        {
            return Err(MmoError::RoomFull {
                room_code: code,
                max_players: room.max_players,
            });
        }
        room.members.insert(identity.clone());
        let updated = room.clone();
        if let Some(player) = self.players.get_mut(&identity) {
            player.room_code = code;
        }
        Ok(updated)
    }

    /// Reducer: removes a player from a co-op room, transferring host or closing the room if empty.
    pub fn leave_coop_room(
        &mut self,
        room_code: &str,
        identity: &str,
    ) -> Result<Option<CoopRoom>, MmoError> {
        let code = normalize_room_code(room_code)?;
        let Some(room) = self.rooms.get_mut(&code) else {
            return Err(MmoError::RoomNotFound(code));
        };
        room.members.remove(identity);
        room.muted_players.remove(identity);

        if let Some(player) = self.players.get_mut(identity) {
            player.room_code = GLOBAL_ROOM_CODE.to_string();
        }

        if room.members.is_empty() {
            self.rooms.remove(&code);
            return Ok(None);
        }

        if room.host_identity == identity
            && let Some(next_host) = room.members.iter().next().cloned()
        {
            room.host_identity = next_host;
        }
        Ok(Some(room.clone()))
    }

    /// Reducer: server-authoritative player presence & vitals update with speed-hack protection.
    pub fn update_player_state(
        &mut self,
        update: PlayerStateUpdate,
    ) -> Result<WorldPlayerState, MmoError> {
        if update.identity.trim().is_empty() {
            return Err(MmoError::InvalidInput(
                "identity must not be empty".to_string(),
            ));
        }

        let room_code = if update.room_code.trim().is_empty()
            || update.room_code.eq_ignore_ascii_case(GLOBAL_ROOM_CODE)
        {
            GLOBAL_ROOM_CODE.to_string()
        } else {
            normalize_room_code(&update.room_code)?
        };

        let existing_shard = self
            .players
            .get(&update.identity)
            .map(|p| (p.shard_id, p.voice_muted));

        if let Some(prev) = self.players.get(&update.identity)
            && prev.room_code == room_code
            && prev.area_id == update.area_id
            && prev.map_id == update.map_id
            && prev.sub_id == update.sub_id
        {
            let delta = (update.x - prev.x).abs().max((update.y - prev.y).abs());
            if delta > MAX_STEP_PIXELS_PER_TICK {
                return Err(MmoError::SpeedHack { delta_px: delta });
            }
        }

        let (shard_id, voice_muted) = existing_shard.unwrap_or_else(|| (self.pick_shard(), false));
        let max_hp = update.max_hp.max(1);
        let max_ki = update.max_ki.max(1);

        let state = WorldPlayerState {
            identity: update.identity.clone(),
            room_code,
            shard_id,
            discord_username: update.discord_username,
            character_id: update.character_id,
            is_ssj: update.is_ssj,
            level: update.level.clamp(1, 250),
            area_id: update.area_id,
            map_id: update.map_id,
            sub_id: update.sub_id,
            x: update.x,
            y: update.y,
            facing: update.facing,
            anim_state: update.anim_state,
            hp: update.hp.min(max_hp),
            max_hp,
            ki: update.ki.min(max_ki),
            max_ki,
            voice_muted,
            updated_at: update.updated_at,
        };
        self.players.insert(update.identity, state.clone());
        Ok(state)
    }

    /// Enforces host-authoritative anti-grief rules for story progression.
    pub fn authorize_story_action(&self, room_code: &str, actor_identity: &str) -> AntiCheatVerdict {
        let Ok(code) = normalize_room_code(room_code) else {
            return AntiCheatVerdict::Ok;
        };
        let Some(room) = self.rooms.get(&code) else {
            return AntiCheatVerdict::Ok;
        };
        if room.host_identity == actor_identity || room.allow_helper_story_advance {
            AntiCheatVerdict::Ok
        } else {
            AntiCheatVerdict::RejectedGriefAction {
                reason: "Only the room host may advance story flags or warps".to_string(),
            }
        }
    }

    /// Reducer: records a story flag bit on a co-op room (host-authoritative unless helper
    /// story advancement is explicitly enabled).
    pub fn sync_story_flag(
        &mut self,
        room_code: &str,
        actor_identity: &str,
        flag_id: u16,
        value: bool,
    ) -> Result<String, MmoError> {
        let code = normalize_room_code(room_code)?;
        if let AntiCheatVerdict::RejectedGriefAction { reason } =
            self.authorize_story_action(&code, actor_identity)
        {
            return Err(MmoError::Unauthorized(reason));
        }
        let Some(room) = self.rooms.get_mut(&code) else {
            return Err(MmoError::RoomNotFound(code));
        };
        let mut flags: BTreeSet<u16> =
            serde_json::from_str(&room.shared_story_flags_json).unwrap_or_default();
        if value {
            flags.insert(flag_id);
        } else {
            flags.remove(&flag_id);
        }
        let encoded = serde_json::to_string(&flags).unwrap_or_else(|_| "[]".to_string());
        room.shared_story_flags_json = encoded.clone();
        Ok(encoded)
    }

    /// Spawns or resets a shared boss encounter for a room/map/slot.
    pub fn spawn_shared_boss(
        &mut self,
        room_code: impl Into<String>,
        area_id: u8,
        map_id: u8,
        boss_slot: u8,
        boss_name: impl Into<String>,
        max_hp: u32,
    ) -> Result<SharedBossState, MmoError> {
        let raw_code = room_code.into();
        let code = if raw_code.eq_ignore_ascii_case(GLOBAL_ROOM_CODE) {
            GLOBAL_ROOM_CODE.to_string()
        } else {
            normalize_room_code(&raw_code)?
        };
        let max_hp = max_hp.max(1);
        let boss = SharedBossState {
            room_code: code.clone(),
            area_id,
            map_id,
            boss_slot,
            boss_name: boss_name.into(),
            hp: max_hp,
            max_hp,
            phase: 1,
            defeated: false,
        };
        self.shared_bosses.insert(
            SharedBossKey {
                room_code: code,
                area_id,
                map_id,
                boss_slot,
            },
            boss.clone(),
        );
        Ok(boss)
    }

    /// Reducer: applies server-authoritative damage to a shared boss encounter and updates phase.
    #[allow(clippy::too_many_arguments)]
    pub fn damage_shared_boss(
        &mut self,
        room_code: &str,
        actor_identity: &str,
        area_id: u8,
        map_id: u8,
        boss_slot: u8,
        damage: u32,
    ) -> Result<SharedBossState, MmoError> {
        let code = if room_code.eq_ignore_ascii_case(GLOBAL_ROOM_CODE) {
            GLOBAL_ROOM_CODE.to_string()
        } else {
            normalize_room_code(room_code)?
        };

        if let Some(room) = self.rooms.get(&code)
            && room.host_identity != actor_identity
            && !room.allow_helper_boss_damage
        {
            return Err(MmoError::Unauthorized(
                "Helper boss damage is disabled in this room".to_string(),
            ));
        }

        let key = SharedBossKey {
            room_code: code,
            area_id,
            map_id,
            boss_slot,
        };
        let Some(boss) = self.shared_bosses.get_mut(&key) else {
            return Err(MmoError::BossNotFound);
        };
        if !boss.defeated {
            boss.hp = boss.hp.saturating_sub(damage);
            if boss.hp == 0 {
                boss.defeated = true;
                boss.phase = 3;
            } else {
                let ratio_pct = (u64::from(boss.hp) * 100) / u64::from(boss.max_hp.max(1));
                boss.phase = if ratio_pct > 66 {
                    1
                } else if ratio_pct > 33 {
                    2
                } else {
                    3
                };
            }
        }
        Ok(boss.clone())
    }

    /// Reducer: appends a zone chat message scoped to `(room_code, area_id)`.
    pub fn send_zone_chat(
        &mut self,
        room_code: &str,
        area_id: u8,
        sender_name: impl Into<String>,
        message: impl Into<String>,
        sent_at: u64,
    ) -> Result<ZoneChatMessage, MmoError> {
        let code = if room_code.trim().is_empty()
            || room_code.eq_ignore_ascii_case(GLOBAL_ROOM_CODE)
        {
            GLOBAL_ROOM_CODE.to_string()
        } else {
            normalize_room_code(room_code)?
        };
        let sender_name = sender_name.into().trim().to_string();
        let message = message.into().trim().to_string();
        if sender_name.is_empty() || message.is_empty() {
            return Err(MmoError::InvalidInput(
                "sender_name and message must not be empty".to_string(),
            ));
        }
        if message.chars().count() > MAX_ZONE_CHAT_LEN {
            return Err(MmoError::InvalidInput(format!(
                "chat message exceeds {MAX_ZONE_CHAT_LEN} characters"
            )));
        }

        if self.next_chat_id == 0 {
            self.next_chat_id = 1;
        }
        let msg = ZoneChatMessage {
            id: self.next_chat_id,
            room_code: code,
            area_id,
            sender_name,
            message,
            sent_at,
        };
        self.next_chat_id = self.next_chat_id.saturating_add(1);
        self.zone_chat.push(msg.clone());
        if self.zone_chat.len() > MAX_RETAINED_CHAT_MESSAGES {
            let overflow = self.zone_chat.len() - MAX_RETAINED_CHAT_MESSAGES;
            self.zone_chat.drain(0..overflow);
        }
        Ok(msg)
    }

    /// Smoothstep proximity voice attenuation (`1.0` within [`VOICE_FULL_GAIN_PX`],
    /// `0.0` beyond [`VOICE_HEAR_RADIUS_PX`], and `0.0` if muted or in another room/map/shard).
    pub fn voice_gain(&self, listener_id: &str, speaker_id: &str) -> f32 {
        let (Some(a), Some(b)) = (self.players.get(listener_id), self.players.get(speaker_id))
        else {
            return 0.0;
        };
        if b.voice_muted
            || a.room_code != b.room_code
            || a.shard_id != b.shard_id
            || (a.area_id, a.map_id, a.sub_id) != (b.area_id, b.map_id, b.sub_id)
        {
            return 0.0;
        }
        if self
            .rooms
            .get(&a.room_code)
            .is_some_and(|room| room.muted_players.contains(speaker_id))
        {
            return 0.0;
        }
        if self
            .personal_mutes
            .get(listener_id)
            .is_some_and(|set| set.contains(speaker_id))
        {
            return 0.0;
        }
        let dist = (((a.x - b.x) as f32).powi(2) + ((a.y - b.y) as f32).powi(2)).sqrt();
        if dist <= VOICE_FULL_GAIN_PX {
            return 1.0;
        }
        if dist >= VOICE_HEAR_RADIUS_PX {
            return 0.0;
        }
        let t = (dist - VOICE_FULL_GAIN_PX) / (VOICE_HEAR_RADIUS_PX - VOICE_FULL_GAIN_PX);
        let smooth = t * t * (3.0 - 2.0 * t);
        (1.0 - smooth).clamp(0.0, 1.0)
    }
}

/// Validates and uppercases a 6-character alphanumeric co-op room code.
pub fn normalize_room_code(raw: &str) -> Result<String, MmoError> {
    let trimmed = raw.trim().to_ascii_uppercase();
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(MmoError::InvalidInput(
            "room_code must be exactly 6 ASCII alphanumeric characters".to_string(),
        ));
    }
    Ok(trimmed)
}

/// Returns `true` when `text` is a valid 64-character hex SHA-256 digest.
pub fn is_valid_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_sha256() -> String {
        "a".repeat(64)
    }

    #[test]
    fn discord_account_link_enforces_unique_discord_id() {
        let mut world = MmoWorldState::new();
        let acc = world
            .link_discord_account("id_goku", "123456789", "Goku", "https://cdn/g.png", 1000)
            .expect("initial link succeeds");
        assert_eq!(acc.created_at, 1000);
        assert_eq!(acc.last_seen_at, 1000);

        // Same identity updating username/last_seen preserves created_at.
        let updated = world
            .link_discord_account(
                "id_goku",
                "123456789",
                "SSJ3Goku",
                "https://cdn/g3.png",
                2000,
            )
            .expect("re-link succeeds");
        assert_eq!(updated.created_at, 1000);
        assert_eq!(updated.last_seen_at, 2000);
        assert_eq!(updated.username, "SSJ3Goku");

        // Different identity cannot steal the same discord_user_id.
        let err = world
            .link_discord_account("id_vegeta", "123456789", "Vegeta", "", 2005)
            .expect_err("duplicate discord id must fail");
        assert_eq!(err, MmoError::DuplicateDiscordUserId("123456789".to_string()));
    }

    #[test]
    fn cloud_save_validates_slot_and_checksum_and_upserts() {
        let mut world = MmoWorldState::new();
        let bad_slot = world.sync_cloud_save(CloudSaveSyncInput {
            discord_user_id: "123".to_string(),
            slot_index: 3,
            save_blob: vec![1, 2, 3],
            checksum_sha256: valid_sha256(),
            character_id: 0,
            level: 60,
            saga_id: 1,
            area_id: 1,
            map_id: 1,
            power_level: 9001,
            device_name: "SteamDeck".to_string(),
            updated_at: 500,
        });
        assert_eq!(bad_slot, Err(MmoError::InvalidSaveSlot(3)));

        let bad_hash = world.sync_cloud_save(CloudSaveSyncInput {
            discord_user_id: "123".to_string(),
            slot_index: 0,
            save_blob: vec![1, 2, 3],
            checksum_sha256: "not-a-sha256".to_string(),
            character_id: 0,
            level: 60,
            saga_id: 1,
            area_id: 1,
            map_id: 1,
            power_level: 9001,
            device_name: "SteamDeck".to_string(),
            updated_at: 500,
        });
        assert_eq!(bad_hash, Err(MmoError::InvalidChecksum));

        let saved = world
            .sync_cloud_save(CloudSaveSyncInput {
                discord_user_id: "123".to_string(),
                slot_index: 1,
                save_blob: vec![0xDE, 0xAD, 0xBE, 0xEF],
                checksum_sha256: valid_sha256(),
                character_id: 2,
                level: 112,
                saga_id: 8,
                area_id: 3,
                map_id: 4,
                power_level: 250_000,
                device_name: "MacBook".to_string(),
                updated_at: 999,
            })
            .expect("valid save succeeds");
        assert_eq!(saved.saga_id, 8);
        assert_eq!(world.list_cloud_saves("123").len(), 1);
    }

    #[test]
    fn coop_room_lifecycle_and_host_authoritative_story_flags() {
        let mut world = MmoWorldState::new();
        let room = world
            .create_coop_room("z9k4m2", "host_1", 4, 8, 1, 1, Some(2), true, 100)
            .expect("create room");
        assert_eq!(room.room_code, "Z9K4M2");
        assert_eq!(room.max_players, 2);

        world
            .join_coop_room("Z9K4M2", "helper_1")
            .expect("helper joins");
        let full = world.join_coop_room("Z9K4M2", "helper_2");
        assert_eq!(
            full,
            Err(MmoError::RoomFull {
                room_code: "Z9K4M2".to_string(),
                max_players: 2
            })
        );

        // Anti-grief: helper cannot advance story flags.
        assert!(matches!(
            world.sync_story_flag("Z9K4M2", "helper_1", 54, true),
            Err(MmoError::Unauthorized(_))
        ));

        // Host can advance story flags and they stay sorted & deduplicated.
        let flags_json = world
            .sync_story_flag("Z9K4M2", "host_1", 54, true)
            .expect("host sets flag 54");
        assert_eq!(flags_json, "[54]");
        let flags_json = world
            .sync_story_flag("Z9K4M2", "host_1", 13, true)
            .expect("host sets flag 13");
        assert_eq!(flags_json, "[13,54]");

        // Host leaves -> helper_1 is promoted to host.
        let remaining = world
            .leave_coop_room("Z9K4M2", "host_1")
            .expect("host leaves")
            .expect("room stays open");
        assert_eq!(remaining.host_identity, "helper_1");

        // Last member leaves -> room closes.
        assert_eq!(
            world.leave_coop_room("Z9K4M2", "helper_1").expect("last leaves"),
            None
        );
        assert!(!world.rooms.contains_key("Z9K4M2"));
    }

    #[test]
    fn player_movement_enforces_speed_hack_clamp_and_proximity_voice() {
        let mut world = MmoWorldState::new();
        let base = PlayerStateUpdate {
            identity: "p1".to_string(),
            room_code: GLOBAL_ROOM_CODE.to_string(),
            discord_username: "Goku".to_string(),
            character_id: 0,
            is_ssj: true,
            level: 90,
            area_id: 4,
            map_id: 1,
            sub_id: 1,
            x: 100,
            y: 100,
            facing: 2,
            anim_state: 1,
            hp: 500,
            max_hp: 500,
            ki: 300,
            max_ki: 300,
            updated_at: 10,
        };
        world.update_player_state(base.clone()).expect("spawn p1");

        // Small step succeeds.
        let mut step = base.clone();
        step.x = 112;
        step.y = 108;
        step.updated_at = 11;
        world.update_player_state(step).expect("normal step ok");

        // Teleport on same map is rejected.
        let mut cheat = base.clone();
        cheat.x = 300;
        cheat.updated_at = 12;
        assert_eq!(
            world.update_player_state(cheat),
            Err(MmoError::SpeedHack { delta_px: 188 })
        );

        // Spawn p2 nearby and verify proximity voice gain.
        let mut p2 = base;
        p2.identity = "p2".to_string();
        p2.discord_username = "Vegeta".to_string();
        p2.x = 120;
        p2.y = 108;
        world.update_player_state(p2).expect("spawn p2");
        assert_eq!(world.voice_gain("p1", "p2"), 1.0);
    }

    #[test]
    fn shared_boss_tracks_phases_and_defeat_and_zone_chat_works() {
        let mut world = MmoWorldState::new();
        world
            .create_coop_room("BUU999", "host_1", 11, 20, 8, 1, None, true, 10)
            .expect("create room");
        world
            .join_coop_room("BUU999", "helper_1")
            .expect("helper joins");

        let boss = world
            .spawn_shared_boss("BUU999", 20, 8, 0, "Kid Buu", 1000)
            .expect("spawn boss");
        assert_eq!(boss.phase, 1);

        let b2 = world
            .damage_shared_boss("BUU999", "helper_1", 20, 8, 0, 400)
            .expect("helper damages boss");
        assert_eq!(b2.hp, 600);
        assert_eq!(b2.phase, 2);
        assert!(!b2.defeated);

        let b3 = world
            .damage_shared_boss("BUU999", "host_1", 20, 8, 0, 700)
            .expect("host finishes boss");
        assert_eq!(b3.hp, 0);
        assert_eq!(b3.phase, 3);
        assert!(b3.defeated);

        let msg = world
            .send_zone_chat("BUU999", 20, "Goku", "Spirit Bomb ready!", 42)
            .expect("chat succeeds");
        assert_eq!(msg.id, 1);
        assert_eq!(msg.room_code, "BUU999");
        assert_eq!(msg.area_id, 20);
    }

    #[test]
    fn coop_saga_manifest_loads_and_validates_all_eleven_sagas() {
        let manifest = coop_saga_manifest();
        assert_eq!(manifest.format, COOP_SAGA_MANIFEST_FORMAT);
        assert_eq!(manifest.game, "Dragon Ball Z: Buu's Fury");
        assert!(manifest.validate().is_ok());
        assert_eq!(manifest.sagas.len(), TOTAL_COOP_STORY_SAGAS);
        for (idx, saga) in manifest.sagas.iter().enumerate() {
            assert_eq!(usize::from(saga.saga_id), idx + 1);
            assert!(!saga.name.is_empty());
            assert!(!saga.chapter.is_empty());
            assert!(!saga.key_bosses.is_empty());
            assert!(saga
                .playable_fighters
                .iter()
                .all(|f| VALID_COOP_FIGHTERS.contains(&f.as_str())));
            assert!((60..=250).contains(&saga.recommended_level));
        }
        let prologue = manifest.by_id(1).expect("saga 1 exists");
        assert!(prologue.prologue_locked);
        assert_eq!(
            (prologue.start_area, prologue.start_map, prologue.start_sub),
            (1, 1, 1)
        );

        let kid_buu = manifest.by_id(11).expect("saga 11 exists");
        assert!(!kid_buu.prologue_locked);
        assert_eq!(
            (kid_buu.start_area, kid_buu.start_map, kid_buu.start_sub),
            (20, 8, 1)
        );
        assert!(manifest.by_id(0).is_none());
        assert!(manifest.by_id(12).is_none());
    }

    /// The vendored manifest must stay byte-identical to the canonical client copy
    /// (`crates/game/data/coop-story-sagas.json`, also embedded by `net_coop.rs`)
    /// and its saga start states must stay aligned with the ROM-derived
    /// `crates/formats/data/saga-starts.json` (saga 10 has no ROM-derived map yet).
    #[test]
    fn vendored_saga_manifest_matches_client_copy_and_rom_saga_starts() {
        let canonical = include_str!("../../../crates/game/data/coop-story-sagas.json");
        assert_eq!(COOP_STORY_SAGAS_JSON, canonical, "vendored manifest drifted");

        let saga_starts: serde_json::Value =
            serde_json::from_str(include_str!("../../../crates/formats/data/saga-starts.json"))
                .expect("saga-starts.json parses");
        let manifest = coop_saga_manifest();
        for entry in saga_starts["sagas"].as_array().expect("sagas array") {
            let Some(map) = entry["map"].as_array() else {
                continue; // saga 10: co-op staging map pending ROM decode
            };
            let saga_id = entry["saga"].as_u64().expect("saga id") as u8;
            let coop = manifest
                .by_id(saga_id)
                .unwrap_or_else(|| panic!("coop manifest missing saga {saga_id}"));
            assert_eq!(
                (
                    u64::from(coop.start_area),
                    u64::from(coop.start_map),
                    u64::from(coop.start_sub)
                ),
                (
                    map[0].as_u64().expect("area"),
                    map[1].as_u64().expect("map"),
                    map[2].as_u64().expect("sub")
                ),
                "saga {saga_id} start state diverged from saga-starts.json"
            );
        }
    }

    #[test]
    fn create_coop_room_rejects_unknown_saga_ids() {
        let mut world = MmoWorldState::new();
        for bad in [0u8, 12] {
            let err = world
                .create_coop_room("SAGA0X", "host_1", bad, 1, 1, 1, None, true, 10)
                .expect_err("unknown saga must fail");
            assert!(
                matches!(err, MmoError::InvalidInput(_)),
                "saga {bad} should be InvalidInput, got {err:?}"
            );
        }
        world
            .create_coop_room("SAGA11", "host_1", 11, 20, 8, 1, None, true, 10)
            .expect("saga 11 room creates");
    }

    #[test]
    fn room_story_flags_and_active_bosses_feed_the_client_story_sync() {
        let mut world = MmoWorldState::new();
        world
            .create_coop_room("SYNC11", "host_1", 4, 8, 1, 1, None, true, 10)
            .expect("create room");
        world
            .spawn_shared_boss("SYNC11", 8, 1, 0, "Pui Pui", 800)
            .expect("spawn boss 1");
        world
            .spawn_shared_boss("SYNC11", 8, 1, 1, "Yakon", 1200)
            .expect("spawn boss 2");
        world
            .damage_shared_boss("SYNC11", "host_1", 8, 1, 1, 900)
            .expect("push boss 2 to phase 3");

        let flags = world.room_story_flags("SYNC11").expect("flags read");
        assert!(flags.is_empty());
        world
            .sync_story_flag("SYNC11", "host_1", 54, true)
            .expect("host sets flag");
        world
            .sync_story_flag("SYNC11", "host_1", 13, true)
            .expect("host sets second flag");
        assert_eq!(world.room_story_flags("SYNC11").expect("flags"), vec![13, 54]);

        let bosses = world.room_active_bosses("SYNC11").expect("bosses");
        assert_eq!(bosses.len(), 2);
        assert_eq!(bosses[0].boss_name, "Pui Pui");
        assert_eq!(bosses[0].phase, 1);
        assert_eq!(bosses[1].boss_name, "Yakon");
        assert_eq!(bosses[1].phase, 3);
        assert!(!bosses[1].defeated);
        assert_eq!(bosses[1].hp, 300);

        // Unknown rooms are rejected; the open-world shard reports its own bosses.
        assert_eq!(
            world.room_story_flags("NOPE00"),
            Err(MmoError::RoomNotFound("NOPE00".to_string()))
        );
        assert_eq!(
            world.room_active_bosses("NOPE00"),
            Err(MmoError::RoomNotFound("NOPE00".to_string()))
        );
        assert!(world.room_active_bosses(GLOBAL_ROOM_CODE).expect("global").is_empty());
        world
            .spawn_shared_boss(GLOBAL_ROOM_CODE, 4, 20, 0, "Majin Buu", 5000)
            .expect("global boss");
        let global = world.room_active_bosses(GLOBAL_ROOM_CODE).expect("global");
        assert_eq!(global.len(), 1);
        assert_eq!(global[0].boss_name, "Majin Buu");
    }

    #[test]
    fn shared_boss_snapshot_matches_client_wire_shape() {
        let mut world = MmoWorldState::new();
        world
            .spawn_shared_boss("WIRE11", 20, 8, 0, "Kid Buu", 1000)
            .expect("spawn boss");
        let boss = world.shared_bosses.values().next().expect("boss");
        let snap = boss.snapshot();

        // Exact client-side `net_coop::SharedBossSnapshot` JSON shape.
        let client_json = r#"{
            "area_id": 20, "map_id": 8, "boss_slot": 0, "boss_name": "Kid Buu",
            "hp": 1000, "max_hp": 1000, "phase": 1, "defeated": false
        }"#;
        let from_client: SharedBossSnapshot =
            serde_json::from_str(client_json).expect("client JSON decodes");
        assert_eq!(from_client, snap);

        let ours = serde_json::to_value(&snap).expect("serialize snapshot");
        let theirs = serde_json::to_value(from_client).expect("serialize client shape");
        assert_eq!(ours, theirs, "wire field names must match the client exactly");
    }

    #[test]
    fn cloud_save_envelope_round_trips_through_sync_input_and_restore() {
        let client_json = r#"{
            "schema_version": 1,
            "discord_user_id": "9876543210",
            "slot_index": 1,
            "save_blob_hex": "deadbeef",
            "checksum_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "character_id": 2,
            "level": 112,
            "saga_id": 8,
            "area_id": 3,
            "map_id": 4,
            "power_level": 320000,
            "device_name": "MacBook-Pro",
            "updated_at_ms": 1700000123456
        }"#;
        let envelope: CloudSaveEnvelope =
            serde_json::from_str(client_json).expect("client envelope decodes");
        envelope.validate().expect("envelope validates");

        // Upload path: envelope -> reducer input -> stored slot.
        let mut world = MmoWorldState::new();
        let slot = world
            .sync_cloud_save(envelope.clone().into_sync_input().expect("sync input"))
            .expect("upsert save");
        assert_eq!(slot.save_blob, vec![0xDE, 0xAD, 0xBE, 0xEF]);

        // Download path: stored slot -> client envelope with identical fields.
        let restored = CloudSaveEnvelope::from_cloud_slot(&slot);
        assert_eq!(restored, envelope);
        restored.validate().expect("restored envelope validates");

        // latest_cloud_save picks the newest updated_at for cross-device restore.
        let mut older = envelope.clone().into_sync_input().expect("older input");
        older.slot_index = 0;
        older.updated_at = 1_000;
        world.sync_cloud_save(older).expect("upsert older save");
        assert_eq!(world.latest_cloud_save("9876543210").expect("latest").slot_index, 1);
        assert!(world.latest_cloud_save("nobody").is_none());

        // Validation failures mirror the client-side invariants.
        let mut bad_schema = envelope.clone();
        bad_schema.schema_version = 99;
        assert!(matches!(bad_schema.validate(), Err(MmoError::InvalidInput(_))));
        let mut bad_slot = envelope.clone();
        bad_slot.slot_index = 3;
        assert_eq!(bad_slot.validate(), Err(MmoError::InvalidSaveSlot(3)));
        let mut bad_hash = envelope.clone();
        bad_hash.checksum_sha256 = "short".to_string();
        assert_eq!(bad_hash.validate(), Err(MmoError::InvalidChecksum));
        let mut bad_hex = envelope;
        bad_hex.save_blob_hex = "abc".to_string();
        assert!(matches!(
            bad_hex.into_sync_input(),
            Err(MmoError::InvalidInput(_))
        ));
    }
}
