//! Pure-Rust LAN co-op session state, exclusive Z-character claiming, and wire protocol.
//!
//! Designed for Track G (`docs/roadmap.md`): a host runs the authoritative co-op session while
//! friends join over LAN or tailnet. Each connected player can explore **anywhere in the world**
//! independently (on different maps or together on the same map), sharing campaign story flags.
//!
//! **Exclusive playable Z-character rule (after prologue):**
//! - During the prologue, the host leads as Goku and separate Z-character claiming is gated.
//! - Once the prologue finishes (`prologue_complete == true`, or story flag [`PROLOGUE_COMPLETE_FLAG`]
//!   is set), each connected player may claim at most one unlocked playable Z-fighter at a time
//!   ([`PlayableCharacter::Goku`], [`PlayableCharacter::Gohan`], [`PlayableCharacter::Vegeta`],
//!   [`PlayableCharacter::Goten`], [`PlayableCharacter::Trunks`]).
//! - Swapping to another unclaimed Z-fighter atomically releases the player's previous claim;
//!   disconnecting releases the claim immediately so another friend can pick them up.
//!
//! Pure logic only: no Bevy, no sockets, no `unwrap()`/`expect()`/`unsafe` in production code.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

use crate::game_state::FlagSet;

/// Maximum simultaneous players in a co-op LAN party (one per playable Z-fighter).
pub const MAX_COOP_PLAYERS: usize = 5;

/// Default TCP port for LAN / tailnet co-op sessions.
pub const DEFAULT_COOP_PORT: u16 = 7777;

/// Story flag marking completion of the Other World prologue (Saga 2: Great Saiyaman Saga).
pub const PROLOGUE_COMPLETE_FLAG: u16 = 13;

/// Identifier for a connected co-op peer.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct PeerId(pub u32);

/// Reserved peer ID for the session host.
pub const HOST_PEER_ID: PeerId = PeerId(1);

/// The five playable Z-fighters in Buu's Fury.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum PlayableCharacter {
    Goku,
    Gohan,
    Vegeta,
    Goten,
    Trunks,
}

impl PlayableCharacter {
    /// All five playable Z-fighters in canonical party order.
    pub const ALL: [Self; MAX_COOP_PLAYERS] = [
        Self::Goku,
        Self::Gohan,
        Self::Vegeta,
        Self::Goten,
        Self::Trunks,
    ];

    /// Zero-based index into the 5-character roster (`0..5`).
    pub const fn index(self) -> usize {
        match self {
            Self::Goku => 0,
            Self::Gohan => 1,
            Self::Vegeta => 2,
            Self::Goten => 3,
            Self::Trunks => 4,
        }
    }

    /// Party record index used by [`crate::party::PlayerView::with_record`].
    pub const fn record_index(self) -> u8 {
        self.index() as u8
    }

    /// Resolves a zero-based roster / record index back to a playable Z-fighter.
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Goku),
            1 => Some(Self::Gohan),
            2 => Some(Self::Vegeta),
            3 => Some(Self::Goten),
            4 => Some(Self::Trunks),
            _ => None,
        }
    }

    /// Human-readable display name for HUD / lobby UI.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Goku => "Goku",
            Self::Gohan => "Gohan",
            Self::Vegeta => "Vegeta",
            Self::Goten => "Goten",
            Self::Trunks => "Trunks",
        }
    }
}

impl Display for PlayableCharacter {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Identifies a specific map in the world so players can roam anywhere independently.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct MapLocation {
    pub group: u8,
    pub area_id: u8,
    pub selector: u8,
}

impl MapLocation {
    /// Creates a new map location key.
    pub const fn new(group: u8, area_id: u8, selector: u8) -> Self {
        Self {
            group,
            area_id,
            selector,
        }
    }
}

/// Live world state for one connected co-op player.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PeerPresence {
    pub peer_id: PeerId,
    pub name: String,
    pub character: Option<PlayableCharacter>,
    pub map: MapLocation,
    pub x: i32,
    pub y: i32,
    pub facing: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub level: u8,
    pub attacking: bool,
}

impl PeerPresence {
    /// Builds an initial presence record for a newly joined peer.
    pub fn new(peer_id: PeerId, name: String, character: Option<PlayableCharacter>) -> Self {
        Self {
            peer_id,
            name,
            character,
            map: MapLocation::default(),
            x: 0,
            y: 0,
            facing: 0,
            hp: 100,
            max_hp: 100,
            level: 1,
            attacking: false,
        }
    }
}

/// Errors returned when joining or claiming a playable Z-character.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ClaimError {
    /// Separate Z-character selection is locked until the prologue finishes.
    PrologueNotComplete,
    /// Another connected player currently controls this Z-character.
    CharacterAlreadyClaimed {
        character: PlayableCharacter,
        owner: PeerId,
    },
    /// This Z-character is not yet unlocked in the session.
    CharacterLocked { character: PlayableCharacter },
    /// The peer ID is not registered in this session.
    UnknownPeer { peer_id: PeerId },
    /// All [`MAX_COOP_PLAYERS`] slots are occupied.
    PartyFull,
    /// No other unclaimed unlocked Z-character is available to cycle to.
    NoUnclaimedCharacterAvailable,
}

impl Display for ClaimError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::PrologueNotComplete => {
                f.write_str("Z-character selection unlocks after the prologue")
            }
            Self::CharacterAlreadyClaimed { character, owner } => {
                write!(f, "{character} is already claimed by peer {}", owner.0)
            }
            Self::CharacterLocked { character } => {
                write!(f, "{character} is not unlocked yet")
            }
            Self::UnknownPeer { peer_id } => write!(f, "unknown peer {}", peer_id.0),
            Self::PartyFull => write!(f, "co-op party is full (max {MAX_COOP_PLAYERS} players)"),
            Self::NoUnclaimedCharacterAvailable => {
                f.write_str("no unclaimed playable Z-character is available")
            }
        }
    }
}

/// One shared campaign flag mutation broadcast across the LAN party.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FlagDelta {
    pub flag: u16,
    pub value: bool,
}

/// Full authoritative snapshot sent to newly joined peers and on major state changes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CoopSnapshot {
    /// World simulation / channel name (PokeMMO-style shard label, e.g. `"World-1"`).
    pub world_id: String,
    /// Configured slot cap for this world simulation (`1..=MAX_COOP_PLAYERS`).
    pub max_slots: usize,
    pub prologue_complete: bool,
    pub unlocked: [bool; MAX_COOP_PLAYERS],
    pub peers: Vec<PeerPresence>,
    pub shared_flags: Vec<u16>,
}

/// Messages sent from a co-op client to the host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CoopClientMsg {
    /// Initial handshake with the player's display name and optional preferred Z-character.
    Hello {
        name: String,
        preferred_character: Option<PlayableCharacter>,
    },
    /// Request to claim a specific playable Z-character (only succeeds after prologue if unclaimed).
    ClaimCharacter { character: PlayableCharacter },
    /// Request to cycle to the next unclaimed unlocked playable Z-character.
    CycleCharacter,
    /// Periodic or change-driven world presence update (player can be on any map).
    PresenceUpdate {
        map: MapLocation,
        x: i32,
        y: i32,
        facing: u8,
        hp: u16,
        max_hp: u16,
        level: u8,
        attacking: bool,
    },
    /// Broadcast a campaign story flag mutation to the host and all friends.
    FlagChanged(FlagDelta),
    /// Clean disconnect notification.
    Goodbye,
}

/// Messages sent from the co-op host to clients.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CoopServerMsg {
    /// Handshake response assigning `your_peer_id` and delivering the current session snapshot.
    Welcome {
        your_peer_id: PeerId,
        snapshot: CoopSnapshot,
    },
    /// Full session snapshot refresh (on join, leave, prologue unlock, or character claim).
    Snapshot(CoopSnapshot),
    /// Incremental world presence update for one peer.
    PeerMoved(PeerPresence),
    /// Shared story flag update from another player.
    FlagSynced(FlagDelta),
    /// Notification that a character claim or cycle request was rejected.
    ClaimRejected(ClaimError),
    /// Notification that a peer disconnected and released any claimed character.
    PeerLeft { peer_id: PeerId },
}

/// Wire encoding/decoding errors for newline-delimited JSON messages.
#[derive(Debug)]
pub enum WireError {
    Serialize(serde_json::Error),
    Deserialize(serde_json::Error),
}

impl Display for WireError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Serialize(err) => write!(f, "coop wire serialize error: {err}"),
            Self::Deserialize(err) => write!(f, "coop wire deserialize error: {err}"),
        }
    }
}

/// Encodes any serializable co-op message as a single newline-terminated JSON line.
pub fn encode_line<T: Serialize>(msg: &T) -> Result<String, WireError> {
    let mut json = serde_json::to_string(msg).map_err(WireError::Serialize)?;
    json.push('\n');
    Ok(json)
}

/// Decodes a single JSON line into a co-op message.
pub fn decode_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, WireError> {
    serde_json::from_str(line.trim()).map_err(WireError::Deserialize)
}

/// Authoritative LAN co-op session state owned by the host.
#[derive(Clone, Debug)]
pub struct CoopSession {
    world_id: String,
    max_slots: usize,
    next_peer_id: u32,
    prologue_complete: bool,
    unlocked: [bool; MAX_COOP_PLAYERS],
    claims: [Option<PeerId>; MAX_COOP_PLAYERS],
    peers: BTreeMap<PeerId, PeerPresence>,
    shared_flags: Vec<u16>,
}

impl CoopSession {
    /// Creates a new co-op session hosted by `host_name`.
    ///
    /// Starts with the host leading as Goku. While `prologue_complete` is `false`, other players
    /// cannot claim separate Z-characters until the prologue finishes.
    pub fn new(host_name: String) -> Self {
        Self::with_world_config("World-1".to_string(), MAX_COOP_PLAYERS, host_name)
    }

    /// Creates a PokeMMO-style slot-capped world simulation (`max_slots` clamped to `1..=5`).
    pub fn with_world_config(world_id: String, max_slots: usize, host_name: String) -> Self {
        let max_slots = max_slots.clamp(1, MAX_COOP_PLAYERS);
        let mut peers = BTreeMap::new();
        peers.insert(
            HOST_PEER_ID,
            PeerPresence::new(HOST_PEER_ID, host_name, Some(PlayableCharacter::Goku)),
        );
        let mut claims = [None; MAX_COOP_PLAYERS];
        claims[PlayableCharacter::Goku.index()] = Some(HOST_PEER_ID);
        Self {
            world_id,
            max_slots,
            next_peer_id: HOST_PEER_ID.0 + 1,
            prologue_complete: false,
            unlocked: [true; MAX_COOP_PLAYERS],
            claims,
            peers,
            shared_flags: Vec::new(),
        }
    }

    /// Returns the slot cap for this world simulation (`1..=MAX_COOP_PLAYERS`).
    pub const fn max_slots(&self) -> usize {
        self.max_slots
    }

    /// Returns the world simulation / shard name.
    pub fn world_id(&self) -> &str {
        &self.world_id
    }

    /// Whether the prologue is complete and friends can freely claim distinct Z-fighters.
    pub const fn is_prologue_complete(&self) -> bool {
        self.prologue_complete
    }

    /// Explicitly marks the prologue complete (or incomplete).
    pub fn set_prologue_complete(&mut self, complete: bool) {
        self.prologue_complete = complete;
    }

    /// Checks `flags` for [`PROLOGUE_COMPLETE_FLAG`] and unlocks post-prologue claiming if set.
    /// Returns `true` if this call transitioned `prologue_complete` from `false` to `true`.
    pub fn sync_prologue_from_flags(&mut self, flags: &FlagSet) -> bool {
        if !self.prologue_complete && flags.get(PROLOGUE_COMPLETE_FLAG) == Some(true) {
            self.prologue_complete = true;
            return true;
        }
        false
    }

    /// Updates which of the 5 playable Z-characters are unlocked for claiming.
    pub fn set_unlocked_characters(&mut self, unlocked: [bool; MAX_COOP_PLAYERS]) {
        self.unlocked = unlocked;
    }

    /// Returns the peer currently owning `character`, if any.
    pub fn owner_of(&self, character: PlayableCharacter) -> Option<PeerId> {
        self.claims[character.index()]
    }

    /// Lists all unlocked Z-characters that are not currently claimed by any peer.
    pub fn unclaimed_characters(&self) -> Vec<PlayableCharacter> {
        PlayableCharacter::ALL
            .into_iter()
            .filter(|character| {
                let idx = character.index();
                self.unlocked[idx] && self.claims[idx].is_none()
            })
            .collect()
    }

    /// Registers a new friend joining the LAN party.
    ///
    /// If the prologue is already complete, automatically assigns `preferred` (if unlocked and
    /// unclaimed) or the first unclaimed unlocked Z-character. During the prologue, the peer joins
    /// without a separate character claim until the prologue finishes.
    pub fn join_peer(
        &mut self,
        name: String,
        preferred: Option<PlayableCharacter>,
    ) -> Result<PeerId, ClaimError> {
        if self.peers.len() >= self.max_slots {
            return Err(ClaimError::PartyFull);
        }
        let peer_id = PeerId(self.next_peer_id);
        self.next_peer_id = self.next_peer_id.saturating_add(1);
        self.peers
            .insert(peer_id, PeerPresence::new(peer_id, name, None));

        if self.prologue_complete {
            let chosen = preferred
                .filter(|c| self.unlocked[c.index()] && self.claims[c.index()].is_none())
                .or_else(|| self.unclaimed_characters().into_iter().next());
            if let Some(character) = chosen {
                let _ = self.claim_character(peer_id, character);
            }
        }
        Ok(peer_id)
    }

    /// Removes a peer from the session and releases any Z-character they had claimed.
    pub fn leave_peer(&mut self, peer_id: PeerId) -> Option<PlayableCharacter> {
        let removed = self.peers.remove(&peer_id)?;
        if let Some(character) = removed.character
            && self.claims[character.index()] == Some(peer_id)
        {
            self.claims[character.index()] = None;
            return Some(character);
        }
        None
    }

    /// Exclusively claims `character` for `peer_id` after the prologue.
    ///
    /// Atomically releases any previous Z-character held by `peer_id`.
    pub fn claim_character(
        &mut self,
        peer_id: PeerId,
        character: PlayableCharacter,
    ) -> Result<(), ClaimError> {
        if !self.peers.contains_key(&peer_id) {
            return Err(ClaimError::UnknownPeer { peer_id });
        }
        if !self.prologue_complete {
            return Err(ClaimError::PrologueNotComplete);
        }
        let target_idx = character.index();
        if !self.unlocked[target_idx] {
            return Err(ClaimError::CharacterLocked { character });
        }
        if let Some(owner) = self.claims[target_idx]
            && owner != peer_id
        {
            return Err(ClaimError::CharacterAlreadyClaimed { character, owner });
        }
        if let Some(presence) = self.peers.get_mut(&peer_id) {
            if let Some(prev) = presence.character
                && self.claims[prev.index()] == Some(peer_id)
            {
                self.claims[prev.index()] = None;
            }
            presence.character = Some(character);
            self.claims[target_idx] = Some(peer_id);
        }
        Ok(())
    }

    /// Swaps `peer_id` to the next unclaimed unlocked Z-character in roster order.
    pub fn cycle_next_unclaimed_character(
        &mut self,
        peer_id: PeerId,
    ) -> Result<PlayableCharacter, ClaimError> {
        let Some(current) = self.peers.get(&peer_id).map(|p| p.character) else {
            return Err(ClaimError::UnknownPeer { peer_id });
        };
        if !self.prologue_complete {
            return Err(ClaimError::PrologueNotComplete);
        }
        let start = current.map_or(0, |c| (c.index() + 1) % MAX_COOP_PLAYERS);
        for offset in 0..MAX_COOP_PLAYERS {
            let idx = (start + offset) % MAX_COOP_PLAYERS;
            if let Some(candidate) = PlayableCharacter::from_index(idx)
                && self.unlocked[idx]
                && self.claims[idx].is_none()
            {
                self.claim_character(peer_id, candidate)?;
                return Ok(candidate);
            }
        }
        Err(ClaimError::NoUnclaimedCharacterAvailable)
    }

    /// Updates a peer's world map and position (each peer may be on any map independently).
    #[allow(clippy::too_many_arguments)]
    pub fn update_presence(
        &mut self,
        peer_id: PeerId,
        map: MapLocation,
        x: i32,
        y: i32,
        facing: u8,
        hp: u16,
        max_hp: u16,
        level: u8,
        attacking: bool,
    ) -> Option<PeerPresence> {
        let presence = self.peers.get_mut(&peer_id)?;
        presence.map = map;
        presence.x = x;
        presence.y = y;
        presence.facing = facing;
        presence.hp = hp;
        presence.max_hp = max_hp;
        presence.level = level;
        presence.attacking = attacking;
        Some(presence.clone())
    }

    /// Returns all peers currently on `map` (optionally excluding the local peer).
    pub fn peers_on_map(&self, map: MapLocation, exclude: Option<PeerId>) -> Vec<&PeerPresence> {
        self.peers
            .values()
            .filter(|peer| peer.map == map && Some(peer.peer_id) != exclude)
            .collect()
    }

    /// Returns a specific peer's presence record.
    pub fn peer(&self, peer_id: PeerId) -> Option<&PeerPresence> {
        self.peers.get(&peer_id)
    }

    /// Records a shared campaign flag mutation (and unlocks prologue if [`PROLOGUE_COMPLETE_FLAG`]
    /// was set).
    pub fn record_flag_change(&mut self, delta: FlagDelta) {
        if delta.value {
            if !self.shared_flags.contains(&delta.flag) {
                self.shared_flags.push(delta.flag);
                self.shared_flags.sort_unstable();
            }
            if delta.flag == PROLOGUE_COMPLETE_FLAG {
                self.prologue_complete = true;
            }
        } else {
            self.shared_flags.retain(|&flag| flag != delta.flag);
        }
    }

    /// Applies all shared session story flags onto a local [`FlagSet`].
    pub fn apply_shared_flags(&self, flags: &mut FlagSet) {
        for &flag in &self.shared_flags {
            let _ = flags.set(flag);
        }
    }

    /// Builds a serializable snapshot of the entire session.
    pub fn snapshot(&self) -> CoopSnapshot {
        CoopSnapshot {
            world_id: self.world_id.clone(),
            max_slots: self.max_slots,
            prologue_complete: self.prologue_complete,
            unlocked: self.unlocked,
            peers: self.peers.values().cloned().collect(),
            shared_flags: self.shared_flags.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claiming_is_blocked_during_prologue_and_exclusive_after() {
        let mut session = CoopSession::new("Host".to_string());
        let p2 = session
            .join_peer("Friend".to_string(), Some(PlayableCharacter::Vegeta))
            .expect("join succeeds");

        // During prologue, peer 2 has no separate claim and cannot claim yet.
        assert_eq!(session.peer(p2).and_then(|p| p.character), None);
        assert_eq!(
            session.claim_character(p2, PlayableCharacter::Vegeta),
            Err(ClaimError::PrologueNotComplete)
        );

        // Completing prologue via story flag unlocks exclusive Z-character claiming.
        let mut flags = FlagSet::default();
        flags.set(PROLOGUE_COMPLETE_FLAG).expect("set flag");
        assert!(session.sync_prologue_from_flags(&flags));
        assert!(session.is_prologue_complete());

        // Host still holds Goku; peer 2 cannot steal Goku, but can claim Vegeta.
        assert_eq!(
            session.claim_character(p2, PlayableCharacter::Goku),
            Err(ClaimError::CharacterAlreadyClaimed {
                character: PlayableCharacter::Goku,
                owner: HOST_PEER_ID,
            })
        );
        assert_eq!(
            session.claim_character(p2, PlayableCharacter::Vegeta),
            Ok(())
        );
        assert_eq!(session.owner_of(PlayableCharacter::Vegeta), Some(p2));

        // Host swaps Goku -> Gohan; Goku is immediately released for peer 2.
        assert_eq!(
            session.claim_character(HOST_PEER_ID, PlayableCharacter::Gohan),
            Ok(())
        );
        assert_eq!(session.owner_of(PlayableCharacter::Goku), None);
        assert_eq!(session.claim_character(p2, PlayableCharacter::Goku), Ok(()));
        assert_eq!(session.owner_of(PlayableCharacter::Vegeta), None);
    }

    #[test]
    fn peers_can_roam_different_maps_or_share_the_same_map() {
        let mut session = CoopSession::new("Host".to_string());
        session.set_prologue_complete(true);
        let p2 = session
            .join_peer("VegetaFan".to_string(), Some(PlayableCharacter::Vegeta))
            .expect("join");
        let p3 = session
            .join_peer("TrunksFan".to_string(), Some(PlayableCharacter::Trunks))
            .expect("join");

        let west_city = MapLocation::new(4, 1, 0);
        let kamis_lookout = MapLocation::new(6, 1, 0);

        session.update_presence(HOST_PEER_ID, west_city, 120, 200, 1, 90, 100, 10, false);
        session.update_presence(p2, kamis_lookout, 40, 80, 2, 100, 100, 12, false);
        session.update_presence(p3, west_city, 140, 205, 3, 80, 80, 8, true);

        let same_as_host = session.peers_on_map(west_city, Some(HOST_PEER_ID));
        assert_eq!(same_as_host.len(), 1);
        assert_eq!(same_as_host[0].peer_id, p3);
        assert_eq!(same_as_host[0].character, Some(PlayableCharacter::Trunks));

        let on_lookout = session.peers_on_map(kamis_lookout, None);
        assert_eq!(on_lookout.len(), 1);
        assert_eq!(on_lookout[0].peer_id, p2);
    }

    #[test]
    fn cycle_and_disconnect_release_characters_cleanly() {
        let mut session = CoopSession::new("Host".to_string());
        session.set_prologue_complete(true);
        let p2 = session
            .join_peer("P2".to_string(), Some(PlayableCharacter::Gohan))
            .expect("join");

        // Host cycles from Goku -> skips Gohan (claimed by P2) -> claims Vegeta.
        let next = session
            .cycle_next_unclaimed_character(HOST_PEER_ID)
            .expect("cycle succeeds");
        assert_eq!(next, PlayableCharacter::Vegeta);
        assert_eq!(session.owner_of(PlayableCharacter::Goku), None);

        // P2 leaves -> Gohan is released.
        assert_eq!(session.leave_peer(p2), Some(PlayableCharacter::Gohan));
        assert_eq!(session.owner_of(PlayableCharacter::Gohan), None);
    }

    #[test]
    fn wire_messages_round_trip_as_json_lines() {
        let msg = CoopClientMsg::PresenceUpdate {
            map: MapLocation::new(4, 1, 0),
            x: 320,
            y: 180,
            facing: 2,
            hp: 150,
            max_hp: 200,
            level: 25,
            attacking: true,
        };
        let line = encode_line(&msg).expect("encode");
        assert!(line.ends_with('\n'));
        let decoded: CoopClientMsg = decode_line(&line).expect("decode");
        assert_eq!(decoded, msg);
    }

    #[test]
    fn world_simulation_enforces_configured_slot_cap() {
        let mut session =
            CoopSession::with_world_config("Channel-A".to_string(), 2, "Host".to_string());
        assert_eq!(session.world_id(), "Channel-A");
        assert_eq!(session.max_slots(), 2);
        let p2 = session
            .join_peer("P2".to_string(), None)
            .expect("slot 2 succeeds");
        assert_eq!(
            session.join_peer("P3".to_string(), None),
            Err(ClaimError::PartyFull)
        );
        session.leave_peer(p2);
        assert!(session.join_peer("P3".to_string(), None).is_ok());
    }
}
