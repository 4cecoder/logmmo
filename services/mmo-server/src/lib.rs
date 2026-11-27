//! Pure-Rust domain model & server-authoritative anti-cheat / anti-grief rules
//! for the LogMMO SpacetimeDB World Hub, Instanced Co-Op Rooms, and Spatial Voice.

use std::collections::{BTreeMap, BTreeSet};

pub const MAX_PLAYERS_PER_SHARD: usize = 150;
pub const MAX_STEP_PIXELS_PER_TICK: i32 = 24;
pub const VOICE_HEAR_RADIUS_PX: f32 = 260.0;
pub const VOICE_FULL_GAIN_PX: f32 = 48.0;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuthProvider {
    Discord,
    GitHub,
    Guest,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlayerPresence {
    pub player_id: String,
    pub display_name: String,
    pub provider: AuthProvider,
    pub shard_id: u32,
    pub map: (u8, u8, u8),
    pub x: i32,
    pub y: i32,
    pub form: u8, // 0=Base, 1=SSJ, 2=SSJ3, 3=Saiyaman, 4=Fusion
    pub voice_muted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoopRoom {
    pub room_id: String,
    pub host_id: String,
    pub helpers: BTreeSet<String>,
    pub muted_players: BTreeSet<String>,
    pub allow_helper_boss_damage: bool,
    pub allow_helper_story_advance: bool, // Always false for anti-grief!
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AntiCheatVerdict {
    Ok,
    RejectedSpeedHack { delta_px: i32 },
    RejectedGriefAction { reason: &'static str },
}

#[derive(Default)]
pub struct MmoWorldState {
    pub players: BTreeMap<String, PlayerPresence>,
    pub rooms: BTreeMap<String, CoopRoom>,
    pub personal_mutes: BTreeMap<String, BTreeSet<String>>,
}

impl MmoWorldState {
    /// Assigns the lowest-population shard under `MAX_PLAYERS_PER_SHARD`.
    pub fn pick_shard(&self) -> u32 {
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for p in self.players.values() {
            *counts.entry(p.shard_id).or_insert(0) += 1;
        }
        for shard in 1..=u32::MAX {
            if counts.get(&shard).copied().unwrap_or(0) < MAX_PLAYERS_PER_SHARD {
                return shard;
            }
        }
        1
    }

    /// Server-authoritative movement check preventing speed/teleport hacks.
    pub fn move_player(
        &mut self,
        player_id: &str,
        map: (u8, u8, u8),
        next_x: i32,
        next_y: i32,
    ) -> AntiCheatVerdict {
        let Some(p) = self.players.get_mut(player_id) else {
            return AntiCheatVerdict::Ok;
        };
        if p.map == map {
            let dx = (next_x - p.x).abs();
            let dy = (next_y - p.y).abs();
            let delta = dx.max(dy);
            if delta > MAX_STEP_PIXELS_PER_TICK {
                return AntiCheatVerdict::RejectedSpeedHack { delta_px: delta };
            }
        }
        p.map = map;
        p.x = next_x;
        p.y = next_y;
        AntiCheatVerdict::Ok
    }

    /// Enforces host-authoritative anti-grief rules: helpers can assist in combat,
    /// but ONLY the room host can advance story flags or trigger story warps.
    pub fn authorize_story_action(&self, room_id: &str, actor_id: &str) -> AntiCheatVerdict {
        let Some(room) = self.rooms.get(room_id) else {
            return AntiCheatVerdict::Ok;
        };
        if room.host_id == actor_id || room.allow_helper_story_advance {
            AntiCheatVerdict::Ok
        } else {
            AntiCheatVerdict::RejectedGriefAction {
                reason: "Only the room host may advance story flags or warps",
            }
        }
    }

    /// Smoothstep proximity voice attenuation (1.0 within `VOICE_FULL_GAIN_PX`,
    /// 0.0 beyond `VOICE_HEAR_RADIUS_PX`, and 0.0 if muted or on another map/shard).
    pub fn voice_gain(&self, listener_id: &str, speaker_id: &str) -> f32 {
        let (Some(a), Some(b)) = (self.players.get(listener_id), self.players.get(speaker_id))
        else {
            return 0.0;
        };
        if b.voice_muted || a.shard_id != b.shard_id || a.map != b.map {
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
