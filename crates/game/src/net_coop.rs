//! LAN / Tailnet co-op runtime for `buus-fury-pc` (Track G).
//!
//! Uses non-blocking TCP sockets (`std::net`) with JSON-lines framing over the pure-Rust
//! [`buus_formats::coop`] session state machine. Each player can roam anywhere in the world
//! independently, story flags stay synchronized across the party, and after the prologue
//! completes each player exclusively claims one of the five playable Z-fighters.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static DISCORD_LINKED: AtomicBool = AtomicBool::new(false);
static COOP_AUTH_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Updates whether the active client has completed Discord OAuth2 verification.
pub fn set_discord_linked(linked: bool) {
    DISCORD_LINKED.store(linked, Ordering::Relaxed);
}

/// Returns `true` if Discord OAuth2 is linked (or `LOGMMO_ALLOW_UNAUTH_LAN=1` is set for local dev).
pub fn is_discord_linked() -> bool {
    DISCORD_LINKED.load(Ordering::Relaxed)
        || std::env::var("LOGMMO_ALLOW_UNAUTH_LAN").is_ok_and(|v| v == "1")
}

/// Signals the platform shell (Android / Desktop) to open the Discord OAuth2 Co-Op gate.
pub fn request_coop_discord_auth() {
    COOP_AUTH_REQUESTED.store(true, Ordering::Relaxed);
}

/// Consumes any pending Discord OAuth2 gate request triggered by Multiplayer / Co-Op.
pub fn take_coop_auth_request() -> bool {
    COOP_AUTH_REQUESTED.swap(false, Ordering::Relaxed)
}

use bevy::prelude::*;
use buus_formats::coop::{
    CoopClientMsg, CoopServerMsg, CoopSession, CoopSnapshot, DEFAULT_COOP_PORT, FlagDelta,
    HOST_PEER_ID, MapLocation, PeerId, PeerPresence, PlayableCharacter, decode_line, encode_line,
};
use buus_formats::game_state::{FLAG_BYTES, FlagSet};
use serde::{Deserialize, Serialize};

use crate::field_screen::FieldScene;
use crate::game_text::{ALIGN_LEFT, GameText, draw_ascii_in, fill_rect_in};

/// Embedded canonical 11-saga co-op storymode manifest for *Dragon Ball Z: Buu's Fury*.
const COOP_STORY_SAGAS_JSON: &str = include_str!("../data/coop-story-sagas.json");

/// Supported schema version for [`CloudSaveEnvelope`].
pub const CLOUD_SAVE_SCHEMA_VERSION: u16 = 1;

/// Maximum cloud save slot index (`0..=2`).
pub const MAX_CLOUD_SAVE_SLOT_INDEX: u8 = 2;

/// One saga entry in the co-op storymode manifest (`crates/game/data/coop-story-sagas.json`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SagaCoopEntry {
    pub saga_id: u8,
    pub name: String,
    pub chapter: String,
    pub start_area: u8,
    pub start_map: u8,
    pub start_sub: u8,
    pub recommended_level: u16,
    pub prologue_locked: bool,
    pub key_bosses: Vec<String>,
    pub playable_fighters: Vec<PlayableCharacter>,
}

impl SagaCoopEntry {
    /// Returns the starting [`MapLocation`] for this saga.
    pub const fn start_location(&self) -> MapLocation {
        MapLocation::new(self.start_area, self.start_map, self.start_sub)
    }
}

/// Complete every-saga co-op storymode manifest loaded from `coop-story-sagas.json`.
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
}

/// Loads the embedded 11-saga co-op storymode manifest.
///
/// # Errors
/// Fails if the embedded JSON cannot be parsed.
pub fn load_coop_saga_manifest() -> Result<SagaCoopManifest, serde_json::Error> {
    serde_json::from_str(COOP_STORY_SAGAS_JSON)
}

/// Synchronized state of a shared boss encounter (compatible with both LAN co-op and SpacetimeDB).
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

/// Client-side Co-Op Storymode synchronization payload shared across LAN/WebSocket co-op and
/// SpacetimeDB `CoopRoom` / `SharedBossState` reducers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CoopStorySync {
    pub room_code: String,
    pub saga_id: u8,
    pub host_name: String,
    pub is_host: bool,
    pub map: MapLocation,
    pub shared_flags: Vec<u16>,
    pub active_bosses: Vec<SharedBossSnapshot>,
    pub updated_at_ms: u64,
}

impl CoopStorySync {
    /// Merges remote story flags into this sync payload in sorted unique order and applies them
    /// to a local [`FlagSet`].
    pub fn apply_remote_flags(&mut self, incoming_flags: &[u16], local_flags: &mut FlagSet) {
        let mut merged: BTreeSet<u16> = self.shared_flags.iter().copied().collect();
        for &bit in incoming_flags {
            merged.insert(bit);
            let _ = local_flags.set(bit);
        }
        self.shared_flags = merged.into_iter().collect();
    }

    /// Encodes this story sync packet as a single newline-delimited JSON line.
    ///
    /// # Errors
    /// Fails if serialization fails.
    pub fn encode_json_line(&self) -> Result<String, serde_json::Error> {
        let mut line = serde_json::to_string(self)?;
        line.push('\n');
        Ok(line)
    }

    /// Decodes a newline-delimited JSON line into a [`CoopStorySync`] packet.
    ///
    /// # Errors
    /// Fails if deserialization fails.
    pub fn decode_json_line(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line.trim())
    }
}

/// Client-side envelope for syncing a save slot (`0..=2`) to SpacetimeDB `CloudSaveSlot`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloudSaveEnvelope {
    pub schema_version: u16,
    pub discord_user_id: String,
    pub slot_index: u8,
    pub save_blob_hex: String,
    pub checksum_sha256: String,
    pub character_id: u8,
    pub level: u16,
    pub saga_id: u8,
    pub area_id: u8,
    pub map_id: u8,
    pub power_level: u32,
    pub device_name: String,
    pub updated_at_ms: u64,
}

impl CloudSaveEnvelope {
    /// Validates slot range, hex blob integrity, and 64-char SHA-256 checksum before upload.
    ///
    /// # Errors
    /// Returns a human-readable validation error if any invariant fails.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != CLOUD_SAVE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported cloud save schema version {}",
                self.schema_version
            ));
        }
        if self.discord_user_id.trim().is_empty() {
            return Err("discord_user_id must not be empty".to_string());
        }
        if self.slot_index > MAX_CLOUD_SAVE_SLOT_INDEX {
            return Err(format!(
                "slot_index {} out of range (0..={MAX_CLOUD_SAVE_SLOT_INDEX})",
                self.slot_index
            ));
        }
        if self.save_blob_hex.is_empty()
            || !self.save_blob_hex.len().is_multiple_of(2)
            || !self.save_blob_hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("save_blob_hex must be non-empty even-length hex".to_string());
        }
        if self.checksum_sha256.len() != 64
            || !self.checksum_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("checksum_sha256 must be 64 hex characters".to_string());
        }
        Ok(())
    }

    /// Serializes this envelope to JSON for SpacetimeDB or HTTP transport.
    ///
    /// # Errors
    /// Fails if serialization fails.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Deserializes an envelope from JSON.
    ///
    /// # Errors
    /// Fails if deserialization fails.
    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

/// Maximum buffered bytes per TCP connection before dropping a malformed peer.
const MAX_READ_BUFFER: usize = 64 * 1024;

/// Minimum interval between outbound presence packets on the network.
const PRESENCE_SEND_INTERVAL: Duration = Duration::from_millis(50);

/// Periodic host snapshot interval to keep late/idle peers fresh.
const HOST_BROADCAST_INTERVAL: Duration = Duration::from_millis(100);

/// Total addressable story flag bits in [`FlagSet`].
const TOTAL_FLAG_BITS: u16 = (FLAG_BYTES * 8) as u16;

struct TcpConn {
    stream: TcpStream,
    read_buf: Vec<u8>,
}

impl TcpConn {
    fn new(stream: TcpStream) -> Result<Self, Box<dyn Error>> {
        stream.set_nonblocking(true)?;
        let _ = stream.set_nodelay(true);
        Ok(Self {
            stream,
            read_buf: Vec::new(),
        })
    }

    /// Reads any available bytes and extracts complete `\n`-terminated lines.
    /// Returns `Err(())` when the peer disconnected or exceeded buffer limits.
    fn drain_lines(&mut self) -> Result<Vec<String>, ()> {
        let mut chunk = [0u8; 2048];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(()),
                Ok(n) => {
                    if self.read_buf.len().saturating_add(n) > MAX_READ_BUFFER {
                        return Err(());
                    }
                    self.read_buf.extend_from_slice(&chunk[..n]);
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err(()),
            }
        }
        let mut lines = Vec::new();
        while let Some(pos) = self.read_buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = self.read_buf.drain(..=pos).collect();
            if let Ok(line) = String::from_utf8(line_bytes) {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    lines.push(trimmed.to_string());
                }
            }
        }
        Ok(lines)
    }

    fn send_line(&mut self, line: &str) -> bool {
        match self.stream.write_all(line.as_bytes()) {
            Ok(()) => true,
            Err(err) if err.kind() == ErrorKind::WouldBlock => true,
            Err(_) => false,
        }
    }
}


/// Seconds without any message before a relay guest is considered gone.
const RELAY_PEER_TIMEOUT: Duration = Duration::from_secs(15);

/// In-memory mailbox between the game thread and a relay worker (or a test hub). Lines are
/// co-op JSON lines; slots are server peer slots (1 = host, 2..=4 guests, 0 = broadcast).
#[derive(Default)]
pub struct RelayPipe {
    inbox: Mutex<VecDeque<(u8, String)>>,
    outbox: Mutex<VecDeque<(u8, String)>>,
    closed: AtomicBool,
}

impl RelayPipe {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Queues inbound payload (one or more `\n`-separated lines) received from `from_slot`.
    pub fn push_inbound(&self, from_slot: u8, payload: &str) {
        if let Ok(mut q) = self.inbox.lock() {
            for line in payload.lines() {
                let line = line.trim();
                if !line.is_empty() {
                    q.push_back((from_slot, line.to_string()));
                }
            }
        }
    }

    /// Drains lines the game wants to send, as `(to_slot, line)`.
    pub fn take_outbound(&self) -> Vec<(u8, String)> {
        self.outbox
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }

    fn take_inbound(&self) -> Vec<(u8, String)> {
        self.inbox
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }

    fn push_outbound(&self, to_slot: u8, line: &str) -> bool {
        if self.is_closed() {
            return false;
        }
        if let Ok(mut q) = self.outbox.lock() {
            q.push_back((to_slot, line.trim().to_string()));
        }
        true
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
}

enum RelayRole {
    /// Client side: every inbound line comes from the host.
    Guest,
    /// Host side: a virtual connection for one guest slot, fed by [`pump_relay_inbound`].
    HostSlot {
        slot: u8,
        queue: VecDeque<String>,
        last_seen: Instant,
    },
}

struct RelayConn {
    pipe: Arc<RelayPipe>,
    role: RelayRole,
}

/// A line transport: direct TCP (LAN) or the server relay (internet, HTTP only).
enum Conn {
    Tcp(TcpConn),
    Relay(RelayConn),
}

impl Conn {
    fn drain_lines(&mut self) -> Result<Vec<String>, ()> {
        match self {
            Conn::Tcp(c) => c.drain_lines(),
            Conn::Relay(r) => {
                if r.pipe.is_closed() {
                    return Err(());
                }
                match &mut r.role {
                    RelayRole::Guest => Ok(r.pipe.take_inbound().into_iter().map(|(_, l)| l).collect()),
                    RelayRole::HostSlot { queue, last_seen, .. } => {
                        if queue.is_empty() {
                            if last_seen.elapsed() > RELAY_PEER_TIMEOUT {
                                return Err(());
                            }
                            return Ok(Vec::new());
                        }
                        Ok(queue.drain(..).collect())
                    }
                }
            }
        }
    }

    fn send_line(&mut self, line: &str) -> bool {
        match self {
            Conn::Tcp(c) => c.send_line(line),
            Conn::Relay(r) => match &r.role {
                RelayRole::Guest => r.pipe.push_outbound(1, line),
                RelayRole::HostSlot { slot, .. } => r.pipe.push_outbound(*slot, line),
            },
        }
    }

    fn relay_slot(&self) -> Option<u8> {
        match self {
            Conn::Relay(RelayConn {
                role: RelayRole::HostSlot { slot, .. },
                ..
            }) => Some(*slot),
            _ => None,
        }
    }

    fn relay_feed(&mut self, line: String) {
        if let Conn::Relay(RelayConn {
            role: RelayRole::HostSlot { queue, last_seen, .. },
            ..
        }) = self
        {
            *last_seen = Instant::now();
            queue.push_back(line);
        }
    }
}

/// Routes inbound relay lines to per-slot virtual connections (creating them on first contact).
fn pump_relay_inbound(host: &mut HostRuntime) {
    let Some(pipe) = host.relay.clone() else {
        return;
    };
    for (slot, line) in pipe.take_inbound() {
        // A fresh Hello from a slot we already seated means that guest rejoined.
        if matches!(decode_line::<CoopClientMsg>(&line), Ok(CoopClientMsg::Hello { .. })) {
            let seated: Vec<PeerId> = host
                .clients
                .iter()
                .filter(|(_, c)| c.relay_slot() == Some(slot))
                .map(|(id, _)| *id)
                .collect();
            for id in seated {
                host.clients.remove(&id);
                host.session.leave_peer(id);
                host.dirty = true;
            }
            host.pending.retain(|c| c.relay_slot() != Some(slot));
        }
        let existing = host
            .clients
            .values_mut()
            .chain(host.pending.iter_mut())
            .find(|c| c.relay_slot() == Some(slot));
        if let Some(conn) = existing {
            conn.relay_feed(line);
        } else {
            let mut conn = Conn::Relay(RelayConn {
                pipe: pipe.clone(),
                role: RelayRole::HostSlot {
                    slot,
                    queue: VecDeque::new(),
                    last_seen: Instant::now(),
                },
            });
            conn.relay_feed(line);
            host.pending.push(conn);
        }
    }
}

struct HostRuntime {
    listener: Option<TcpListener>,
    relay: Option<Arc<RelayPipe>>,
    local_addr: SocketAddr,
    session: CoopSession,
    pending: Vec<Conn>,
    clients: BTreeMap<PeerId, Conn>,
    dirty: bool,
    last_broadcast: Instant,
}

impl Drop for HostRuntime {
    fn drop(&mut self) {
        if let Some(ref pipe) = self.relay {
            pipe.close();
        }
    }
}

struct ClientRuntime {
    conn: Conn,
    local_peer_id: Option<PeerId>,
    snapshot: Option<CoopSnapshot>,
    connected: bool,
}

impl Drop for ClientRuntime {
    fn drop(&mut self) {
        if let Conn::Relay(ref r) = self.conn {
            r.pipe.close();
        }
    }
}

enum CoopMode {
    Offline,
    Host(HostRuntime),
    Client(ClientRuntime),
}

/// Live Bevy resource managing LAN / Tailnet co-op networking and roster synchronization.
#[derive(Resource)]
pub struct NetCoop {
    mode: CoopMode,
    last_presence_sent: Instant,
    last_synced_flags: BTreeSet<u16>,
    last_status: Option<String>,
}

impl Default for NetCoop {
    fn default() -> Self {
        Self::offline()
    }
}

impl NetCoop {
    /// Offline single-player mode (zero sockets opened).
    pub fn offline() -> Self {
        Self {
            mode: CoopMode::Offline,
            last_presence_sent: Instant::now(),
            last_synced_flags: BTreeSet::new(),
            last_status: None,
        }
    }

    /// Starts an authoritative co-op host listening on `bind_addr` (e.g. `0.0.0.0:7777`).
    ///
    /// # Errors
    /// Fails if binding the TCP listener fails.
    pub fn host(
        bind_addr: &str,
        host_name: String,
        unlock_now: bool,
    ) -> Result<Self, Box<dyn Error>> {
        Self::host_with_config(
            bind_addr,
            "World-1".to_string(),
            buus_formats::coop::MAX_COOP_PLAYERS,
            host_name,
            unlock_now,
        )
    }

    /// Starts an authoritative PokeMMO-style slot-capped world simulation on `bind_addr`.
    ///
    /// # Errors
    /// Fails if binding the TCP listener fails.
    pub fn host_with_config(
        bind_addr: &str,
        world_id: String,
        max_slots: usize,
        host_name: String,
        unlock_now: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind(bind_addr)?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;
        let mut session = CoopSession::with_world_config(world_id, max_slots, host_name);
        if unlock_now {
            session.set_prologue_complete(true);
        }
        Ok(Self {
            mode: CoopMode::Host(HostRuntime {
                listener: Some(listener),
                relay: None,
                local_addr,
                session,
                pending: Vec::new(),
                clients: BTreeMap::new(),
                dirty: false,
                last_broadcast: Instant::now(),
            }),
            last_presence_sent: Instant::now(),
            last_synced_flags: BTreeSet::new(),
            last_status: Some(format!("Hosting co-op on {local_addr}")),
        })
    }

    /// Connects to a co-op host at `server_addr` (e.g. `100.x.y.z:7777` or `192.168.1.10:7777`).
    ///
    /// # Errors
    /// Fails if the initial TCP connection cannot be established.
    pub fn join(
        server_addr: &str,
        player_name: String,
        preferred: Option<PlayableCharacter>,
    ) -> Result<Self, Box<dyn Error>> {
        let stream = TcpStream::connect(server_addr)?;
        let mut conn = Conn::Tcp(TcpConn::new(stream)?);
        let hello = CoopClientMsg::Hello {
            name: player_name,
            preferred_character: preferred,
        };
        if let Ok(line) = encode_line(&hello) {
            let _ = conn.send_line(&line);
        }
        Ok(Self {
            mode: CoopMode::Client(ClientRuntime {
                conn,
                local_peer_id: None,
                snapshot: None,
                connected: true,
            }),
            last_presence_sent: Instant::now(),
            last_synced_flags: BTreeSet::new(),
            last_status: Some(format!("Connected to {server_addr}")),
        })
    }


    /// Hosts a co-op world whose guests arrive through the server relay (no ports to open).
    pub fn host_relay(pipe: Arc<RelayPipe>, host_name: String, unlock_now: bool) -> Self {
        let mut session = CoopSession::with_world_config(
            "World-1".to_string(),
            buus_formats::coop::MAX_COOP_PLAYERS,
            host_name,
        );
        if unlock_now {
            session.set_prologue_complete(true);
        }
        Self {
            mode: CoopMode::Host(HostRuntime {
                listener: None,
                relay: Some(pipe),
                local_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
                session,
                pending: Vec::new(),
                clients: BTreeMap::new(),
                dirty: false,
                last_broadcast: Instant::now(),
            }),
            last_presence_sent: Instant::now(),
            last_synced_flags: BTreeSet::new(),
            last_status: Some("Hosting online co-op".to_string()),
        }
    }

    /// Joins an online co-op room through the server relay.
    pub fn join_relay(
        pipe: Arc<RelayPipe>,
        player_name: String,
        preferred: Option<PlayableCharacter>,
    ) -> Self {
        let mut conn = Conn::Relay(RelayConn {
            pipe,
            role: RelayRole::Guest,
        });
        let hello = CoopClientMsg::Hello {
            name: player_name,
            preferred_character: preferred,
        };
        if let Ok(line) = encode_line(&hello) {
            let _ = conn.send_line(&line);
        }
        Self {
            mode: CoopMode::Client(ClientRuntime {
                conn,
                local_peer_id: None,
                snapshot: None,
                connected: true,
            }),
            last_presence_sent: Instant::now(),
            last_synced_flags: BTreeSet::new(),
            last_status: Some("Joined online co-op".to_string()),
        }
    }

    /// Returns `true` when hosting or connected to a co-op session.
    pub fn is_active(&self) -> bool {
        !matches!(self.mode, CoopMode::Offline)
    }

    /// Bound TCP address when running in host mode.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        match &self.mode {
            CoopMode::Host(host) => Some(host.local_addr),
            _ => None,
        }
    }

    /// Local peer id assigned by the session.
    pub fn local_peer_id(&self) -> Option<PeerId> {
        match &self.mode {
            CoopMode::Offline => None,
            CoopMode::Host(_) => Some(HOST_PEER_ID),
            CoopMode::Client(client) => client.local_peer_id,
        }
    }

    /// Latest status or error message for HUD/logging.
    pub fn last_status(&self) -> Option<&str> {
        self.last_status.as_deref()
    }

    /// Current authoritative or replicated snapshot of the co-op session.
    pub fn snapshot(&self) -> Option<CoopSnapshot> {
        match &self.mode {
            CoopMode::Offline => None,
            CoopMode::Host(host) => Some(host.session.snapshot()),
            CoopMode::Client(client) => client.snapshot.clone(),
        }
    }

    /// The playable Z-character currently claimed by the local player, if any.
    pub fn local_character(&self) -> Option<PlayableCharacter> {
        match &self.mode {
            CoopMode::Offline => None,
            CoopMode::Host(host) => host.session.peer(HOST_PEER_ID).and_then(|p| p.character),
            CoopMode::Client(client) => {
                let id = client.local_peer_id?;
                client
                    .snapshot
                    .as_ref()?
                    .peers
                    .iter()
                    .find(|p| p.peer_id == id)
                    .and_then(|p| p.character)
            }
        }
    }

    /// Returns every remote peer currently roaming on `map`.
    pub fn remote_peers_on_map(&self, map: MapLocation) -> Vec<PeerPresence> {
        let local_id = self.local_peer_id();
        match &self.mode {
            CoopMode::Offline => Vec::new(),
            CoopMode::Host(host) => host
                .session
                .peers_on_map(map, local_id)
                .into_iter()
                .cloned()
                .collect(),
            CoopMode::Client(client) => client
                .snapshot
                .as_ref()
                .map(|snap| {
                    snap.peers
                        .iter()
                        .filter(|p| p.map == map && Some(p.peer_id) != local_id)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Attempts to claim a specific playable Z-fighter (post-prologue).
    pub fn request_claim_character(&mut self, character: PlayableCharacter) -> Result<(), String> {
        match &mut self.mode {
            CoopMode::Offline => Err("co-op is offline".to_string()),
            CoopMode::Host(host) => {
                host.session
                    .claim_character(HOST_PEER_ID, character)
                    .map_err(|err| err.to_string())?;
                host.dirty = true;
                self.last_status = Some(format!("Switched to {character}"));
                Ok(())
            }
            CoopMode::Client(client) => {
                let msg = CoopClientMsg::ClaimCharacter { character };
                if let Ok(line) = encode_line(&msg)
                    && !client.conn.send_line(&line)
                {
                    client.connected = false;
                    return Err("disconnected from host".to_string());
                }
                Ok(())
            }
        }
    }

    /// Cycles the local player to the next unclaimed playable Z-fighter (F6).
    pub fn request_cycle_character(&mut self) -> Result<Option<PlayableCharacter>, String> {
        match &mut self.mode {
            CoopMode::Offline => Ok(None),
            CoopMode::Host(host) => {
                match host.session.cycle_next_unclaimed_character(HOST_PEER_ID) {
                    Ok(next) => {
                        host.dirty = true;
                        self.last_status = Some(format!("Switched to {next}"));
                        Ok(Some(next))
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        self.last_status = Some(msg.clone());
                        Err(msg)
                    }
                }
            }
            CoopMode::Client(client) => {
                let Some(snap) = client.snapshot.as_ref() else {
                    return Ok(None);
                };
                if !snap.prologue_complete {
                    let msg = "finish the prologue before switching characters".to_string();
                    self.last_status = Some(msg.clone());
                    return Err(msg);
                }
                let local_id = client.local_peer_id;
                let current_idx = snap
                    .peers
                    .iter()
                    .find(|p| Some(p.peer_id) == local_id)
                    .and_then(|p| p.character)
                    .map(PlayableCharacter::index);
                let start = current_idx.map_or(0, |i| (i + 1) % PlayableCharacter::ALL.len());
                for offset in 0..PlayableCharacter::ALL.len() {
                    let candidate =
                        PlayableCharacter::ALL[(start + offset) % PlayableCharacter::ALL.len()];
                    let taken_by_other = snap
                        .peers
                        .iter()
                        .any(|p| p.character == Some(candidate) && Some(p.peer_id) != local_id);
                    if !taken_by_other {
                        let msg = CoopClientMsg::ClaimCharacter {
                            character: candidate,
                        };
                        if let Ok(line) = encode_line(&msg) {
                            let _ = client.conn.send_line(&line);
                        }
                        return Ok(Some(candidate));
                    }
                }
                Err("all Z-fighters are currently claimed".to_string())
            }
        }
    }

    /// Publishes the local player's map, coordinates, facing, and vitals to the session.
    #[allow(clippy::too_many_arguments)]
    pub fn push_local_presence(
        &mut self,
        map: MapLocation,
        x: i32,
        y: i32,
        facing: u8,
        hp: u16,
        max_hp: u16,
        level: u8,
        attacking: bool,
    ) {
        match &mut self.mode {
            CoopMode::Offline => {}
            CoopMode::Host(host) => {
                host.session.update_presence(
                    HOST_PEER_ID,
                    map,
                    x,
                    y,
                    facing,
                    hp,
                    max_hp,
                    level,
                    attacking,
                );
            }
            CoopMode::Client(client) => {
                if !client.connected {
                    return;
                }
                if self.last_presence_sent.elapsed() < PRESENCE_SEND_INTERVAL {
                    return;
                }
                self.last_presence_sent = Instant::now();
                let msg = CoopClientMsg::PresenceUpdate {
                    map,
                    x,
                    y,
                    facing,
                    hp,
                    max_hp,
                    level,
                    attacking,
                };
                if let Ok(line) = encode_line(&msg)
                    && !client.conn.send_line(&line)
                {
                    client.connected = false;
                }
            }
        }
    }

    /// Synchronizes story flags bidirectionally between the local [`FlagSet`] and the co-op
    /// session, automatically unlocking character claiming once the prologue flag is set.
    pub fn sync_flags_with_field(&mut self, flags: &mut FlagSet) {
        if !self.is_active() {
            return;
        }
        let mut newly_set = Vec::new();
        for bit in 0..TOTAL_FLAG_BITS {
            let is_set = flags.get(bit) == Some(true);
            let was_set = self.last_synced_flags.contains(&bit);
            if is_set && !was_set {
                newly_set.push(bit);
            }
        }

        match &mut self.mode {
            CoopMode::Offline => {}
            CoopMode::Host(host) => {
                if host.session.sync_prologue_from_flags(flags) {
                    host.dirty = true;
                    self.last_status =
                        Some("Prologue complete: press F6 to pick your Z-fighter!".to_string());
                }
                for bit in newly_set {
                    host.session.record_flag_change(FlagDelta {
                        flag: bit,
                        value: true,
                    });
                    host.dirty = true;
                }
                host.session.apply_shared_flags(flags);
            }
            CoopMode::Client(client) => {
                if client.connected {
                    for bit in newly_set {
                        let msg = CoopClientMsg::FlagChanged(FlagDelta {
                            flag: bit,
                            value: true,
                        });
                        if let Ok(line) = encode_line(&msg) {
                            let _ = client.conn.send_line(&line);
                        }
                    }
                }
                if let Some(snap) = client.snapshot.as_ref() {
                    for &bit in &snap.shared_flags {
                        let _ = flags.set(bit);
                    }
                }
            }
        }

        self.last_synced_flags.clear();
        for bit in 0..TOTAL_FLAG_BITS {
            if flags.get(bit) == Some(true) {
                self.last_synced_flags.insert(bit);
            }
        }
    }

    /// Polls sockets non-blockingly, processing joins, messages, disconnects, and broadcasts.
    pub fn poll(&mut self) {
        match &mut self.mode {
            CoopMode::Offline => {}
            CoopMode::Host(host) => poll_host(host, &mut self.last_status),
            CoopMode::Client(client) => poll_client(client, &mut self.last_status),
        }
    }
}

fn poll_host(host: &mut HostRuntime, last_status: &mut Option<String>) {
    pump_relay_inbound(host);
    if let Some(listener) = &host.listener {
        loop {
            match listener.accept() {
                Ok((stream, _addr)) => {
                    if let Ok(conn) = TcpConn::new(stream) {
                        host.pending.push(Conn::Tcp(conn));
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }

    let mut still_pending = Vec::new();
    for mut conn in host.pending.drain(..) {
        let Ok(lines) = conn.drain_lines() else {
            continue;
        };
        let hello = lines
            .into_iter()
            .find_map(|line| match decode_line::<CoopClientMsg>(&line) {
                Ok(CoopClientMsg::Hello {
                    name,
                    preferred_character,
                }) => Some((name, preferred_character)),
                _ => None,
            });
        match hello {
            Some((name, preferred)) => match host.session.join_peer(name.clone(), preferred) {
                Ok(peer_id) => {
                    let welcome = CoopServerMsg::Welcome {
                        your_peer_id: peer_id,
                        snapshot: host.session.snapshot(),
                    };
                    if let Ok(encoded) = encode_line(&welcome) {
                        let _ = conn.send_line(&encoded);
                    }
                    host.clients.insert(peer_id, conn);
                    host.dirty = true;
                    *last_status = Some(format!("{name} joined the party"));
                }
                Err(err) => {
                    let reject = CoopServerMsg::ClaimRejected(err);
                    if let Ok(encoded) = encode_line(&reject) {
                        let _ = conn.send_line(&encoded);
                    }
                }
            },
            None => still_pending.push(conn),
        }
    }
    host.pending = still_pending;

    let peer_ids: Vec<PeerId> = host.clients.keys().copied().collect();
    let mut disconnected = Vec::new();
    for peer_id in peer_ids {
        let Some(conn) = host.clients.get_mut(&peer_id) else {
            continue;
        };
        match conn.drain_lines() {
            Ok(lines) => {
                for line in lines {
                    let Ok(msg) = decode_line::<CoopClientMsg>(&line) else {
                        continue;
                    };
                    match msg {
                        CoopClientMsg::Hello { .. } => {}
                        CoopClientMsg::CycleCharacter => {
                            match host.session.cycle_next_unclaimed_character(peer_id) {
                                Ok(_) => {
                                    host.dirty = true;
                                }
                                Err(reason) => {
                                    let reject = CoopServerMsg::ClaimRejected(reason);
                                    if let Ok(encoded) = encode_line(&reject) {
                                        let _ = conn.send_line(&encoded);
                                    }
                                }
                            }
                        }
                        CoopClientMsg::ClaimCharacter { character } => {
                            match host.session.claim_character(peer_id, character) {
                                Ok(()) => {
                                    host.dirty = true;
                                }
                                Err(reason) => {
                                    let reject = CoopServerMsg::ClaimRejected(reason);
                                    if let Ok(encoded) = encode_line(&reject) {
                                        let _ = conn.send_line(&encoded);
                                    }
                                }
                            }
                        }
                        CoopClientMsg::PresenceUpdate {
                            map,
                            x,
                            y,
                            facing,
                            hp,
                            max_hp,
                            level,
                            attacking,
                        } => {
                            host.session.update_presence(
                                peer_id, map, x, y, facing, hp, max_hp, level, attacking,
                            );
                        }
                        CoopClientMsg::FlagChanged(delta) => {
                            host.session.record_flag_change(delta);
                            host.dirty = true;
                        }
                        CoopClientMsg::Goodbye => {
                            disconnected.push(peer_id);
                            break;
                        }
                    }
                }
            }
            Err(()) => {
                disconnected.push(peer_id);
            }
        }
    }

    for peer_id in disconnected {
        host.clients.remove(&peer_id);
        host.session.leave_peer(peer_id);
        host.dirty = true;
    }

    if !host.clients.is_empty()
        && (host.dirty || host.last_broadcast.elapsed() >= HOST_BROADCAST_INTERVAL)
    {
        host.dirty = false;
        host.last_broadcast = Instant::now();
        let msg = CoopServerMsg::Snapshot(host.session.snapshot());
        if let Ok(encoded) = encode_line(&msg) {
            let mut failed = Vec::new();
            for (&peer_id, conn) in &mut host.clients {
                if !conn.send_line(&encoded) {
                    failed.push(peer_id);
                }
            }
            for peer_id in failed {
                host.clients.remove(&peer_id);
                host.session.leave_peer(peer_id);
            }
        }
    }
}

fn poll_client(client: &mut ClientRuntime, last_status: &mut Option<String>) {
    if !client.connected {
        return;
    }
    match client.conn.drain_lines() {
        Ok(lines) => {
            for line in lines {
                let Ok(msg) = decode_line::<CoopServerMsg>(&line) else {
                    continue;
                };
                match msg {
                    CoopServerMsg::Welcome {
                        your_peer_id: peer_id,
                        snapshot,
                    } => {
                        client.local_peer_id = Some(peer_id);
                        client.snapshot = Some(snapshot);
                    }
                    CoopServerMsg::Snapshot(snapshot) => {
                        client.snapshot = Some(snapshot);
                    }
                    CoopServerMsg::PeerMoved(peer) => {
                        if let Some(snap) = client.snapshot.as_mut() {
                            if let Some(existing) =
                                snap.peers.iter_mut().find(|p| p.peer_id == peer.peer_id)
                            {
                                *existing = peer;
                            } else {
                                snap.peers.push(peer);
                            }
                        }
                    }
                    CoopServerMsg::FlagSynced(delta) => {
                        if let Some(snap) = client.snapshot.as_mut() {
                            if delta.value {
                                if !snap.shared_flags.contains(&delta.flag) {
                                    snap.shared_flags.push(delta.flag);
                                }
                            } else {
                                snap.shared_flags.retain(|&f| f != delta.flag);
                            }
                        }
                    }
                    CoopServerMsg::PeerLeft { peer_id } => {
                        if let Some(snap) = client.snapshot.as_mut() {
                            snap.peers.retain(|p| p.peer_id != peer_id);
                        }
                    }
                    CoopServerMsg::ClaimRejected(reason) => {
                        *last_status = Some(reason.to_string());
                    }
                }
            }
        }
        Err(()) => {
            client.connected = false;
            *last_status = Some("Disconnected from co-op host".to_string());
        }
    }
}

/// UDP LAN auto-discovery beacon port so Android & desktop clients find a local host with 1 tap.
pub const COOP_DISCOVERY_PORT: u16 = 19478;

/// Thread-safe UI command channel so Main Menu (`MULTIPLAYER`) and Pause -> Options -> `CO-OP`
/// can start hosting, join a discovered LAN host, or disconnect seamlessly on desktop & Android.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CoopUiCommand {
    Host { name: String },
    Join { addr: String, name: String },
    HostOnline { name: String },
    JoinOnline { code: Option<String>, name: String },
    AutoOnline { name: String },
    Disconnect,
}

static COOP_CMD_QUEUE: std::sync::OnceLock<std::sync::Mutex<Vec<CoopUiCommand>>> =
    std::sync::OnceLock::new();
static COOP_STATUS_TEXT: std::sync::OnceLock<std::sync::Mutex<String>> =
    std::sync::OnceLock::new();
static DISCOVERED_LAN_HOST: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();
static DISCOVERY_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_coop_status_text(text: impl Into<String>) {
    if let Ok(mut guard) = COOP_STATUS_TEXT
        .get_or_init(|| std::sync::Mutex::new("OFFLINE".to_string()))
        .lock()
    {
        *guard = text.into();
    }
}

/// Returns a short UI-friendly status string (`OFFLINE`, `HOST :7777 (2P)`, `CO-OP (2P)`, etc.).
pub fn coop_status_summary() -> String {
    COOP_STATUS_TEXT
        .get_or_init(|| std::sync::Mutex::new("OFFLINE".to_string()))
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| "OFFLINE".to_string())
}

/// Returns the most recently heard LAN host `ip:port` via UDP auto-discovery, if any.
pub fn discovered_lan_host() -> Option<String> {
    ensure_lan_discovery_listener();
    DISCOVERED_LAN_HOST
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .ok()
        .and_then(|g| g.clone())
}

/// Queues a co-op action (`Host`, `Join`, `Disconnect`) from Main Menu or Pause -> Options -> CO-OP.
pub fn enqueue_coop_command(cmd: CoopUiCommand) {
    ensure_lan_discovery_listener();
    if let Ok(mut q) = COOP_CMD_QUEUE
        .get_or_init(|| std::sync::Mutex::new(Vec::new()))
        .lock()
    {
        q.push(cmd);
    }
}

fn drain_coop_commands() -> Vec<CoopUiCommand> {
    COOP_CMD_QUEUE
        .get_or_init(|| std::sync::Mutex::new(Vec::new()))
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

/// Starts a lightweight background UDP listener on `COOP_DISCOVERY_PORT` to discover LAN hosts.
pub fn ensure_lan_discovery_listener() {
    if DISCOVERY_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let Ok(sock) = std::net::UdpSocket::bind(("0.0.0.0", COOP_DISCOVERY_PORT)) else {
            return;
        };
        let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0u8; 128];
        loop {
            if let Ok((n, src)) = sock.recv_from(&mut buf)
                && let Ok(msg) = std::str::from_utf8(&buf[..n])
                && let Some(rest) = msg.strip_prefix("LOGMMO_HOST:")
            {
                let port: u16 = rest
                    .split(':')
                    .next()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(DEFAULT_COOP_PORT);
                let host_addr = format!("{}:{port}", src.ip());
                if let Ok(mut slot) = DISCOVERED_LAN_HOST
                    .get_or_init(|| std::sync::Mutex::new(None))
                    .lock()
                {
                    *slot = Some(host_addr);
                }
            }
        }
    });
}

fn broadcast_lan_host_beacon(port: u16, host_name: &str) {
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        let _ = sock.set_broadcast(true);
        let payload = format!("LOGMMO_HOST:{port}:{host_name}");
        let _ = sock.send_to(payload.as_bytes(), ("255.255.255.255", COOP_DISCOVERY_PORT));
    }
}

/// Fixed-update Bevy system that pumps the LAN co-op session, handles F6 Z-fighter cycling,
/// synchronizes shared story flags, and publishes local presence.
pub fn tick_net_coop(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut coop: ResMut<NetCoop>,
    mut field: ResMut<FieldScene>,
) {
    for cmd in drain_coop_commands() {
        match cmd {
            CoopUiCommand::Host { name } => {
                let bind = format!("0.0.0.0:{DEFAULT_COOP_PORT}");
                match NetCoop::host(&bind, name, true) {
                    Ok(hosted) => {
                        *coop = hosted;
                        set_coop_status_text(format!("HOST :{DEFAULT_COOP_PORT}"));
                    }
                    Err(err) => {
                        set_coop_status_text(format!("ERR: {err}"));
                    }
                }
            }
            CoopUiCommand::Join { addr, name } => match NetCoop::join(&addr, name, None) {
                Ok(joined) => {
                    *coop = joined;
                    set_coop_status_text("CONNECTED".to_string());
                }
                Err(_) => {
                    set_coop_status_text("NO HOST FOUND".to_string());
                }
            },
            CoopUiCommand::HostOnline { name } => {
                let pipe = RelayPipe::new();
                crate::online_coop::spawn_relay_host(Arc::clone(&pipe), name.clone());
                *coop = NetCoop::host_relay(pipe, name, true);
            }
            CoopUiCommand::JoinOnline { code, name } => {
                let pipe = RelayPipe::new();
                crate::online_coop::spawn_relay_join(Arc::clone(&pipe), code);
                *coop = NetCoop::join_relay(pipe, name, None);
            }
            CoopUiCommand::AutoOnline { name } => {
                crate::online_coop::request_auto_online(name);
            }
            CoopUiCommand::Disconnect => {
                *coop = NetCoop::offline();
                set_coop_status_text("OFFLINE");
            }
        }
    }
    if !coop.is_active() {
        return;
    }
    if let CoopMode::Host(ref host) = coop.mode {
        let count = host.clients.len() + 1;
        if host.listener.is_some() {
            if host.last_broadcast.elapsed() >= Duration::from_millis(900) {
                broadcast_lan_host_beacon(host.local_addr.port(), "Host");
            }
            set_coop_status_text(format!("HOST :{} ({count}P)", host.local_addr.port()));
        } else {
            let label = crate::online_coop::online_room_code()
                .unwrap_or_else(|| "ONLINE".to_string());
            set_coop_status_text(format!("ROOM {label} ({count}P)"));
        }
    } else if let CoopMode::Client(ref client) = coop.mode {
        let count = client
            .snapshot
            .as_ref()
            .map_or(1, |s| s.peers.len().max(1));
        if matches!(client.conn, Conn::Relay(_)) {
            let label = crate::online_coop::online_room_code()
                .unwrap_or_else(|| "ONLINE".to_string());
            set_coop_status_text(format!("ONLINE {label} ({count}P)"));
        } else {
            set_coop_status_text(format!("CO-OP ({count}P)"));
        }
    }
    coop.poll();
    if keys.is_some_and(|k| k.just_pressed(KeyCode::F6)) {
        let _ = coop.request_cycle_character();
    }
    if let Some(character) = coop.local_character() {
        field.set_coop_character(character);
    }
    coop.sync_flags_with_field(&mut field.state.flags);
    let key = field.map_key();
    let (x, y) = field.player_pixels();
    let (hp, max_hp) = field.player_hp();
    let facing = u8::try_from(field.player_facing()).unwrap_or(0);
    let level = field.player_level();
    coop.push_local_presence(
        MapLocation::new(key.group, key.area_id, key.selector),
        x,
        y,
        facing,
        hp,
        max_hp,
        level,
        false,
    );
}

/// Distinct accent color per Z-fighter for fallback markers and nameplates.
fn character_color(character: Option<PlayableCharacter>) -> [u8; 4] {
    match character {
        Some(PlayableCharacter::Goku) => [248, 128, 32, 255],
        Some(PlayableCharacter::Gohan) => [168, 88, 232, 255],
        Some(PlayableCharacter::Vegeta) => [56, 128, 248, 255],
        Some(PlayableCharacter::Goten) => [240, 88, 88, 255],
        Some(PlayableCharacter::Trunks) => [144, 192, 248, 255],
        None => [180, 180, 180, 255],
    }
}

/// Draws remote co-op players currently on the same map plus a compact party roster HUD.
pub fn draw_coop_overlay(
    frame: &mut [u8],
    width: usize,
    height: usize,
    camera: (i32, i32),
    field: &FieldScene,
    coop: &NetCoop,
    text: &GameText,
) {
    if !coop.is_active() {
        return;
    }
    let key = field.map_key();
    let here = MapLocation::new(key.group, key.area_id, key.selector);
    let prologue_ghost_mode = coop.snapshot().is_some_and(|s| !s.prologue_complete);

    for peer in coop.remote_peers_on_map(here) {
        let sx = peer.x - camera.0;
        let sy = peer.y - camera.1;
        // During Prologue (Saga 1), render co-op guests as translucent cyan spirit ghosts
        // tethered to the host's room so they can watch/follow without breaking prologue triggers.
        let ghost_patch = if prologue_ghost_mode {
            let x0 = (sx - 20).clamp(0, width as i32) as usize;
            let y0 = (sy - 32).clamp(0, height as i32) as usize;
            let x1 = (sx + 20).clamp(0, width as i32) as usize;
            let y1 = (sy + 12).clamp(0, height as i32) as usize;
            let mut bg = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
            for py in y0..y1 {
                let start = (py * width + x0) * 4;
                let end = (py * width + x1) * 4;
                bg.extend_from_slice(&frame[start..end]);
            }
            Some((x0, y0, x1, y1, bg))
        } else {
            None
        };

        let drew_sprite = field.draw_remote_peer_sprite_in(
            frame,
            width,
            height,
            camera,
            peer.character,
            peer.facing,
            peer.x,
            peer.y,
        );
        let accent = if prologue_ghost_mode {
            [110, 225, 255, 160]
        } else {
            character_color(peer.character)
        };
        if !drew_sprite {
            fill_rect_in(
                frame,
                width,
                height,
                sx - 6,
                sy - 14,
                12,
                14,
                [16, 16, 24, if prologue_ghost_mode { 110 } else { 220 }],
            );
            fill_rect_in(frame, width, height, sx - 5, sy - 13, 10, 12, accent);
        }
        if let Some((x0, y0, x1, y1, bg)) = ghost_patch {
            let row_w = x1 - x0;
            for (dy, py) in (y0..y1).enumerate() {
                for (dx, px) in (x0..x1).enumerate() {
                    let f_idx = (py * width + px) * 4;
                    let b_idx = (dy * row_w + dx) * 4;
                    if frame[f_idx..f_idx + 3] != bg[b_idx..b_idx + 3] {
                        // 50% translucent spirit ghost blend with subtle cyan aura tint
                        let sr = u16::from(frame[f_idx]);
                        let sg = u16::from(frame[f_idx + 1]);
                        let sb = u16::from(frame[f_idx + 2]);
                        let tr = (sr * 3 + 110) / 4;
                        let tg = (sg * 3 + 225) / 4;
                        let tb = (sb * 3 + 255) / 4;
                        frame[f_idx] = ((u16::from(bg[b_idx]) + tr) / 2) as u8;
                        frame[f_idx + 1] = ((u16::from(bg[b_idx + 1]) + tg) / 2) as u8;
                        frame[f_idx + 2] = ((u16::from(bg[b_idx + 2]) + tb) / 2) as u8;
                    }
                }
            }
        }
        let bar_w = 18;
        let filled = if peer.max_hp > 0 {
            (i32::from(peer.hp) * bar_w) / i32::from(peer.max_hp)
        } else {
            0
        }
        .clamp(0, bar_w);
        if !prologue_ghost_mode {
            fill_rect_in(
                frame,
                width,
                height,
                sx - 9,
                sy - 24,
                bar_w + 2,
                4,
                [12, 12, 18, 220],
            );
            fill_rect_in(
                frame,
                width,
                height,
                sx - 8,
                sy - 23,
                filled,
                2,
                [64, 224, 96, 255],
            );
        }

        let label = if prologue_ghost_mode {
            format!("{} [GHOST]", peer.name)
        } else {
            match peer.character {
                Some(ch) => format!("{} ({})", peer.name, ch.display_name()),
                None => peer.name.clone(),
            }
        };
        let label_rgba = if prologue_ghost_mode {
            [140, 235, 255, 255]
        } else {
            [255, 255, 255, 255]
        };
        draw_ascii_in(
            frame,
            width,
            height,
            &text.small,
            &label,
            sx - 12,
            sy - 33,
            ALIGN_LEFT,
            label_rgba,
        );
    }

    let Some(snap) = coop.snapshot() else {
        return;
    };
    let rows = snap.peers.len().min(5);
    if rows == 0 {
        return;
    }
    let panel_w = 104;
    let panel_h = (rows as i32) * 9 + 12;
    let panel_x = (width as i32) - panel_w - 4;
    let panel_y = 4;
    fill_rect_in(
        frame,
        width,
        height,
        panel_x,
        panel_y,
        panel_w,
        panel_h,
        [10, 14, 24, 192],
    );
    let header = if snap.prologue_complete {
        format!(
            "{} {}/{} [F6]",
            snap.world_id,
            snap.peers.len(),
            snap.max_slots
        )
    } else {
        format!(
            "{} {}/{} PROL",
            snap.world_id,
            snap.peers.len(),
            snap.max_slots
        )
    };
    draw_ascii_in(
        frame,
        width,
        height,
        &text.small,
        &header,
        panel_x + 3,
        panel_y + 2,
        ALIGN_LEFT,
        [255, 220, 96, 255],
    );
    for (idx, peer) in snap.peers.iter().take(5).enumerate() {
        let role = peer
            .character
            .map_or("...", PlayableCharacter::display_name);
        let line = format!("{} {},{}", role, peer.map.group, peer.map.area_id);
        draw_ascii_in(
            frame,
            width,
            height,
            &text.small,
            &line,
            panel_x + 3,
            panel_y + 11 + (idx as i32) * 9,
            ALIGN_LEFT,
            character_color(peer.character),
        );
    }
}

/// Default bind address used when `--host` is passed without an explicit address.
pub fn default_host_bind_addr() -> String {
    format!("0.0.0.0:{DEFAULT_COOP_PORT}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use buus_formats::coop::PROLOGUE_COMPLETE_FLAG;
    use std::thread;

    fn pump(nodes: &mut [&mut NetCoop], rounds: usize) {
        for _ in 0..rounds {
            for node in nodes.iter_mut() {
                node.poll();
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn loopback_lan_coop_enforces_prologue_exclusive_claims_and_worldwide_roaming() {
        let mut host =
            NetCoop::host("127.0.0.1:0", "Host".to_string(), false).expect("host binds loopback");
        let addr = host.local_addr().expect("host addr").to_string();

        let mut c1 = NetCoop::join(
            &addr,
            "FriendA".to_string(),
            Some(PlayableCharacter::Vegeta),
        )
        .expect("client 1 connects");
        let mut c2 = NetCoop::join(&addr, "FriendB".to_string(), Some(PlayableCharacter::Gohan))
            .expect("client 2 connects");

        pump(&mut [&mut host, &mut c1, &mut c2], 15);
        assert!(c1.local_peer_id().is_some());
        assert!(c2.local_peer_id().is_some());

        // Prologue not complete yet: clients have no character and cannot claim.
        assert_eq!(c1.local_character(), None);
        assert!(
            c1.request_claim_character(PlayableCharacter::Vegeta)
                .is_ok()
        );
        pump(&mut [&mut host, &mut c1, &mut c2], 10);
        assert_eq!(c1.local_character(), None);

        // Host finishes prologue via story flag -> synced to all clients.
        let mut host_flags = FlagSet::default();
        host_flags
            .set(PROLOGUE_COMPLETE_FLAG)
            .expect("set prologue flag");
        host.sync_flags_with_field(&mut host_flags);
        pump(&mut [&mut host, &mut c1, &mut c2], 15);

        let mut c1_flags = FlagSet::default();
        c1.sync_flags_with_field(&mut c1_flags);
        assert_eq!(c1_flags.get(PROLOGUE_COMPLETE_FLAG), Some(true));

        // Client 1 claims Vegeta; Client 2 tries to steal Vegeta (rejected) then claims Gohan.
        c1.request_claim_character(PlayableCharacter::Vegeta)
            .expect("send claim");
        pump(&mut [&mut host, &mut c1, &mut c2], 12);
        assert_eq!(c1.local_character(), Some(PlayableCharacter::Vegeta));

        c2.request_claim_character(PlayableCharacter::Vegeta)
            .expect("send duplicate claim");
        pump(&mut [&mut host, &mut c1, &mut c2], 12);
        assert_eq!(c2.local_character(), None);

        c2.request_claim_character(PlayableCharacter::Gohan)
            .expect("send gohan claim");
        pump(&mut [&mut host, &mut c1, &mut c2], 12);
        assert_eq!(c2.local_character(), Some(PlayableCharacter::Gohan));

        // Worldwide roaming: Host and C1 on West City (4, 1, 0), C2 on Kami's Lookout (6, 1, 0).
        let west_city = MapLocation::new(4, 1, 0);
        let lookout = MapLocation::new(6, 1, 0);
        host.push_local_presence(west_city, 100, 120, 1, 90, 100, 10, false);
        c1.last_presence_sent = Instant::now() - PRESENCE_SEND_INTERVAL;
        c1.push_local_presence(west_city, 140, 130, 2, 85, 100, 11, false);
        c2.last_presence_sent = Instant::now() - PRESENCE_SEND_INTERVAL;
        c2.push_local_presence(lookout, 50, 60, 3, 100, 100, 12, false);

        pump(&mut [&mut host, &mut c1, &mut c2], 25);
        assert_eq!(host.remote_peers_on_map(west_city).len(), 1);
        assert_eq!(host.remote_peers_on_map(lookout).len(), 1);
        assert_eq!(c2.remote_peers_on_map(lookout).len(), 0);

        // Disconnect client 1 -> Vegeta is automatically released.
        drop(c1);
        pump(&mut [&mut host, &mut c2], 15);
        c2.request_claim_character(PlayableCharacter::Vegeta)
            .expect("claim released vegeta");
        pump(&mut [&mut host, &mut c2], 12);
        assert_eq!(c2.local_character(), Some(PlayableCharacter::Vegeta));
    }


    /// Test hub standing in for the server relay: moves lines between pipes by slot.
    fn hub_pump(host: &Arc<RelayPipe>, guests: &[(u8, &Arc<RelayPipe>)]) {
        for (to_slot, line) in host.take_outbound() {
            for (slot, pipe) in guests {
                if to_slot == 0 || to_slot == *slot {
                    pipe.push_inbound(1, &line);
                }
            }
        }
        for (slot, pipe) in guests {
            for (to_slot, line) in pipe.take_outbound() {
                assert_eq!(to_slot, 1, "guests only talk to the host");
                host.push_inbound(*slot, &line);
            }
        }
    }

    fn relay_pump(
        host_pipe: &Arc<RelayPipe>,
        guests: &[(u8, &Arc<RelayPipe>)],
        nodes: &mut [&mut NetCoop],
        rounds: usize,
    ) {
        for _ in 0..rounds {
            hub_pump(host_pipe, guests);
            for node in nodes.iter_mut() {
                node.poll();
            }
        }
    }

    #[test]
    fn relay_coop_matches_lan_rules_claims_flags_presence_and_rejoin() {
        let hp = RelayPipe::new();
        let g1 = RelayPipe::new();
        let g2 = RelayPipe::new();
        let mut host = NetCoop::host_relay(hp.clone(), "Host".to_string(), false);
        let mut c1 = NetCoop::join_relay(g1.clone(), "FriendA".to_string(), Some(PlayableCharacter::Vegeta));
        let mut c2 = NetCoop::join_relay(g2.clone(), "FriendB".to_string(), Some(PlayableCharacter::Gohan));
        let guests = [(2u8, &g1), (3u8, &g2)];

        relay_pump(&hp, &guests, &mut [&mut host, &mut c1, &mut c2], 6);
        assert!(c1.local_peer_id().is_some(), "guest 1 welcomed over relay");
        assert!(c2.local_peer_id().is_some(), "guest 2 welcomed over relay");
        assert_ne!(c1.local_peer_id(), c2.local_peer_id());

        // Prologue gating, exactly like LAN.
        c1.request_claim_character(PlayableCharacter::Vegeta).expect("send claim");
        relay_pump(&hp, &guests, &mut [&mut host, &mut c1, &mut c2], 6);
        assert_eq!(c1.local_character(), None);

        let mut host_flags = FlagSet::default();
        host_flags.set(buus_formats::coop::PROLOGUE_COMPLETE_FLAG).expect("flag");
        host.sync_flags_with_field(&mut host_flags);
        relay_pump(&hp, &guests, &mut [&mut host, &mut c1, &mut c2], 8);
        let mut c1_flags = FlagSet::default();
        c1.sync_flags_with_field(&mut c1_flags);
        assert_eq!(c1_flags.get(buus_formats::coop::PROLOGUE_COMPLETE_FLAG), Some(true));

        c1.request_claim_character(PlayableCharacter::Vegeta).unwrap();
        relay_pump(&hp, &guests, &mut [&mut host, &mut c1, &mut c2], 8);
        assert_eq!(c1.local_character(), Some(PlayableCharacter::Vegeta));
        c2.request_claim_character(PlayableCharacter::Vegeta).unwrap();
        relay_pump(&hp, &guests, &mut [&mut host, &mut c1, &mut c2], 8);
        assert_eq!(c2.local_character(), None, "duplicate claim rejected");

        // Presence reaches the host over the relay.
        let west_city = MapLocation::new(4, 1, 0);
        c1.last_presence_sent = Instant::now() - PRESENCE_SEND_INTERVAL;
        c1.push_local_presence(west_city, 140, 130, 2, 85, 100, 11, false);
        host.push_local_presence(west_city, 100, 120, 1, 90, 100, 10, false);
        relay_pump(&hp, &guests, &mut [&mut host, &mut c1, &mut c2], 8);
        assert_eq!(host.remote_peers_on_map(west_city).len(), 1);

        // Guest 1 rejoins on the same slot with a new connection: old seat is replaced.
        drop(c1);
        let g1b = RelayPipe::new();
        let mut c1b = NetCoop::join_relay(g1b.clone(), "FriendA".to_string(), Some(PlayableCharacter::Vegeta));
        let guests = [(2u8, &g1b), (3u8, &g2)];
        relay_pump(&hp, &guests, &mut [&mut host, &mut c1b, &mut c2], 8);
        assert!(c1b.local_peer_id().is_some(), "rejoin welcomed");
    }

    #[test]
    fn relay_guest_goes_silent_and_is_dropped_after_timeout() {
        let hp = RelayPipe::new();
        let g1 = RelayPipe::new();
        let mut host = NetCoop::host_relay(hp.clone(), "Host".to_string(), true);
        let mut c1 = NetCoop::join_relay(g1.clone(), "A".to_string(), Some(PlayableCharacter::Vegeta));
        let guests = [(2u8, &g1)];
        relay_pump(&hp, &guests, &mut [&mut host, &mut c1], 6);
        assert!(c1.local_peer_id().is_some());
        // Age the virtual connection past the timeout and poll: seat is released.
        if let CoopMode::Host(h) = &mut host.mode {
            for c in h.clients.values_mut() {
                if let Conn::Relay(RelayConn { role: RelayRole::HostSlot { last_seen, .. }, .. }) = c {
                    *last_seen = Instant::now() - RELAY_PEER_TIMEOUT - Duration::from_secs(1);
                }
            }
        }
        host.poll();
        if let CoopMode::Host(h) = &host.mode {
            assert!(h.clients.is_empty(), "silent guest dropped");
        }
    }

    #[test]
    fn coop_saga_manifest_covers_all_eleven_buus_fury_sagas() {
        let manifest = load_coop_saga_manifest().expect("manifest parses");
        assert_eq!(manifest.format, "logmmo-coop-sagas-1");
        assert_eq!(manifest.sagas.len(), 11);
        for (idx, saga) in manifest.sagas.iter().enumerate() {
            assert_eq!(usize::from(saga.saga_id), idx + 1);
            assert!(!saga.name.is_empty());
            assert!(!saga.key_bosses.is_empty());
            assert!(!saga.playable_fighters.is_empty());
            assert!(saga.recommended_level >= 60);
        }
        let prologue = manifest.by_id(1).expect("saga 1 exists");
        assert!(prologue.prologue_locked);
        assert_eq!(prologue.start_location(), MapLocation::new(1, 1, 1));

        let kid_buu = manifest.by_id(11).expect("saga 11 exists");
        assert!(!kid_buu.prologue_locked);
        assert_eq!(kid_buu.start_location(), MapLocation::new(20, 8, 1));
    }

    #[test]
    fn coop_story_sync_round_trips_and_merges_flags() {
        let mut sync = CoopStorySync {
            room_code: "Z9K4M2".to_string(),
            saga_id: 4,
            host_name: "GokuHost".to_string(),
            is_host: true,
            map: MapLocation::new(8, 1, 1),
            shared_flags: vec![1, 13],
            active_bosses: vec![SharedBossSnapshot {
                area_id: 8,
                map_id: 1,
                boss_slot: 0,
                boss_name: "Dabura".to_string(),
                hp: 1200,
                max_hp: 2000,
                phase: 2,
                defeated: false,
            }],
            updated_at_ms: 1_700_000_000_000,
        };

        let mut flags = FlagSet::default();
        sync.apply_remote_flags(&[54, 13, 21], &mut flags);
        assert_eq!(sync.shared_flags, vec![1, 13, 21, 54]);
        assert_eq!(flags.get(54), Some(true));
        assert_eq!(flags.get(21), Some(true));

        let line = sync.encode_json_line().expect("encode sync");
        assert!(line.ends_with('\n'));
        let decoded = CoopStorySync::decode_json_line(&line).expect("decode sync");
        assert_eq!(decoded, sync);
    }

    #[test]
    fn cloud_save_envelope_validates_and_round_trips() {
        let env = CloudSaveEnvelope {
            schema_version: CLOUD_SAVE_SCHEMA_VERSION,
            discord_user_id: "9876543210".to_string(),
            slot_index: 0,
            save_blob_hex: "deadbeef".to_string(),
            checksum_sha256: "b".repeat(64),
            character_id: 0,
            level: 112,
            saga_id: 8,
            area_id: 3,
            map_id: 4,
            power_level: 320_000,
            device_name: "MacBook-Pro".to_string(),
            updated_at_ms: 1_700_000_123_456,
        };
        assert_eq!(env.validate(), Ok(()));
        let json = env.to_json().expect("serialize envelope");
        let parsed = CloudSaveEnvelope::from_json(&json).expect("deserialize envelope");
        assert_eq!(parsed, env);

        let mut bad_slot = env.clone();
        bad_slot.slot_index = 3;
        assert!(bad_slot.validate().is_err());

        let mut bad_hash = env;
        bad_hash.checksum_sha256 = "short".to_string();
        assert!(bad_hash.validate().is_err());
    }
}
