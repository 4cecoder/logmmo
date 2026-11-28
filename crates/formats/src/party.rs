//! The party: which character record leads, and what that record's character maps to in the field.
//!
//! The leader is the current record index (`GameState::leader`, state byte 0 at `0x03001068`). The
//! record's byte `+0x14` is the character index, which picks the character table entry (`0x086B82EC`,
//! 0x18 bytes): its profile key gives the sprite profile the field draws (`FUN_0801713C`, the actor
//! profile pointer at `0x086B6BB4 + key * 4`, which is the sprite manifest's profile `key - 10`). The
//! entry's expression bytes are the leader's faces in dialogue (`dialogue::PortraitTable`). Techniques
//! come from the record's own list (`+0x0C` count, `+0x0D` entries) and the selection from `+0x15`.
//!
//! The original has one leader for the whole game. A [`PlayerView`] is the port's handle on one
//! player's party view: single-player builds it for player 1 from the leader byte, and a co-op
//! session would hold one per player (`docs/roadmap.md`, track G).

use crate::actor_profile::PROFILE_ID_BASE;
use crate::combat::{CharacterEntry, CombatTables};
use crate::game_state::{GameState, PlayerRecord};
use crate::techniques::TransformKind;

/// The sprite profile (`assets/sprites` index) a character table entry draws: its profile key less
/// [`PROFILE_ID_BASE`]. None when the key is below the base (entries 45 to 53 have key 0, so their
/// profile is open).
pub fn character_sprite_profile(entry: &CharacterEntry) -> Option<usize> {
    entry
        .profile_key
        .checked_sub(PROFILE_ID_BASE)
        .map(usize::from)
}

/// Maps a base character's sprite profile index to its authentic GBA ROM transformed sprite profile
/// (`0x086B82EC` character table transform-up links at entry byte `+22`).
///
/// Confirmed from the US ROM character table:
/// - Goku (Halo): `105` -> SSJ `108` -> SSJ3 `110`
/// - Goku (Alive): `107` -> SSJ `109` -> SSJ3 `111`
/// - Gohan: `97` -> SSJ `103` (Great Saiyaman `101`); alt `102` -> SSJ `104`
/// - Goten: `113` -> SSJ `114`
/// - Trunks: `259` -> SSJ `260`
/// - Vegeta: `269` -> SSJ `272`; alt `270` -> SSJ `273`
/// - Gotenks: `116` -> SSJ `119` -> SSJ3 `120`
/// - Vegito: `274` -> SSJ `275`
#[must_use]
pub const fn transformed_sprite_profile(base_profile: usize, form: TransformKind) -> usize {
    match form {
        TransformKind::SuperSaiyan => match base_profile {
            105 => 108,
            107 => 109,
            97 => 103,
            102 => 104,
            113 => 114,
            259 => 260,
            269 => 272,
            270 => 273,
            116 => 119,
            274 => 275,
            other => other,
        },
        TransformKind::SuperSaiyan3 => match base_profile {
            105 | 108 => 110,
            107 | 109 => 111,
            116 | 119 => 120,
            other => transformed_sprite_profile(other, TransformKind::SuperSaiyan),
        },
        TransformKind::GreatSaiyaman => match base_profile {
            97 | 103 => 101,
            other => other,
        },
        TransformKind::FusionDance => match base_profile {
            113 | 114 | 259 | 260 => 116,
            other => other,
        },
    }
}

/// One player's view of the party: the character record that leads for them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlayerView {
    record: u8,
}

impl PlayerView {
    /// The view of player 1: the game state's leader.
    pub fn player_one(state: &GameState) -> Self {
        Self {
            record: state.leader(),
        }
    }

    /// A view led by record `record` (co-op: each player's own record).
    pub fn with_record(record: u8) -> Self {
        Self { record }
    }

    /// The index of the record this view leads.
    pub fn record_index(&self) -> u8 {
        self.record
    }

    /// The led record in `state`, None when the index is past the records.
    pub fn record<'a>(&self, state: &'a GameState) -> Option<&'a PlayerRecord> {
        state.records.get(usize::from(self.record))
    }

    /// The character index of the led record (its `+0x14` byte).
    pub fn character(&self, state: &GameState) -> Option<u8> {
        self.record(state).map(PlayerRecord::character)
    }

    /// The sprite profile the field draws for the led character. None when the character has no
    /// table entry or no profile key.
    pub fn sprite_profile(&self, state: &GameState, tables: &CombatTables) -> Option<usize> {
        let entry = tables.character(self.character(state)?)?;
        character_sprite_profile(entry)
    }

    /// The technique list of the led record (empty when the index is past the records).
    pub fn techniques<'a>(&self, state: &'a GameState) -> &'a [u8] {
        self.record(state).map_or(&[], PlayerRecord::techniques)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::CombatTables;

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn tables() -> CombatTables {
        CombatTables::from_json(COMBAT_JSON).expect("combat.json loads")
    }

    fn new_game() -> GameState {
        GameState::new_game(&tables()).expect("new game builds")
    }

    #[test]
    fn goku_is_character_two_on_profile_107() {
        let state = new_game();
        let view = PlayerView::player_one(&state);
        assert_eq!(view.record_index(), 0);
        assert_eq!(view.character(&state), Some(2));
        assert_eq!(view.sprite_profile(&state, &tables()), Some(107));
    }

    #[test]
    fn each_party_record_maps_to_its_own_profile() {
        let state = new_game();
        let tables = tables();
        let profiles: Vec<Option<usize>> = (0..9)
            .map(|record| PlayerView::with_record(record).sprite_profile(&state, &tables))
            .collect();
        // Characters 2, 10, 19, 21, 26, 31, 39, 41 and 45 (keys 117, 107, 123, 269, 279, 126, 284,
        // 102, 0) in templates 0 to 8.
        assert_eq!(
            profiles,
            [
                Some(107),
                Some(97),
                Some(113),
                Some(259),
                Some(269),
                Some(116),
                Some(274),
                Some(92),
                None,
            ]
        );
    }

    #[test]
    fn a_character_without_a_profile_key_has_none() {
        let entry = CharacterEntry {
            index: 45,
            flags: 0,
            growth_index: 8,
            profile_key: 0,
            name_id: 0,
            name_upper_id: 0,
        };
        assert_eq!(character_sprite_profile(&entry), None);
        let entry = CharacterEntry {
            profile_key: 10,
            ..entry
        };
        assert_eq!(character_sprite_profile(&entry), Some(0));
    }

    #[test]
    fn the_view_follows_the_leader_byte() {
        let mut state = new_game();
        state.set_leader(3).expect("record 3 exists");
        let view = PlayerView::player_one(&state);
        assert_eq!(view.record_index(), 3);
        assert_eq!(view.character(&state), Some(21));
        assert_eq!(view.techniques(&state), state.records[3].techniques());
    }

    #[test]
    fn a_view_past_the_records_has_no_character_or_techniques() {
        let state = new_game();
        let view = PlayerView::with_record(9);
        assert_eq!(view.character(&state), None);
        assert_eq!(view.sprite_profile(&state, &tables()), None);
        assert!(view.techniques(&state).is_empty());
    }

    #[test]
    fn transformed_sprite_profiles_match_rom_character_table() {
        assert_eq!(transformed_sprite_profile(107, TransformKind::SuperSaiyan), 109);
        assert_eq!(transformed_sprite_profile(107, TransformKind::SuperSaiyan3), 111);
        assert_eq!(transformed_sprite_profile(105, TransformKind::SuperSaiyan), 108);
        assert_eq!(transformed_sprite_profile(105, TransformKind::SuperSaiyan3), 110);
        assert_eq!(transformed_sprite_profile(97, TransformKind::SuperSaiyan), 103);
        assert_eq!(transformed_sprite_profile(97, TransformKind::GreatSaiyaman), 101);
        assert_eq!(transformed_sprite_profile(113, TransformKind::SuperSaiyan), 114);
        assert_eq!(transformed_sprite_profile(259, TransformKind::SuperSaiyan), 260);
        assert_eq!(transformed_sprite_profile(269, TransformKind::SuperSaiyan), 272);
        assert_eq!(transformed_sprite_profile(116, TransformKind::SuperSaiyan), 119);
        assert_eq!(transformed_sprite_profile(116, TransformKind::SuperSaiyan3), 120);
        assert_eq!(transformed_sprite_profile(274, TransformKind::SuperSaiyan), 275);
    }
}
