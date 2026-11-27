//! Saga start states: the map, position and story flags a saga begins with, as data.
//!
//! `assets/content/saga-starts.json` is written by `tools/saga_starts.py` from the chapter card packages,
//! the journal and the post-opening golden state (`docs/re/story-harness.md`, "Saga starts"). Saga 1 is
//! the New Game state at frame 9000 of the original (confirmed). Sagas 2 to 11 have inferred flags, and
//! sagas 1 to 9 and 11 have start maps. Sagas 3, 6, 7, 8 and 11 start at their first literal warp; sagas 2, 4
//! and 5 at the leader spawn that follows their card; saga 9 inside the field zone that runs its card (all
//! inferred from the card chains, `tools/saga_starts.py`). Saga 10 has none (open: its spawn is a stage).
//!
//! A saga entry with a `payload` (saga 1, from the golden fixture) is the whole state object of the
//! original at that point, byte for byte. Other entries build on the New Game records, so their party
//! is the New Game party: the original's levels, stats and items at those sagas are not decoded yet.

use std::error::Error;
use std::fmt::{self, Display, Formatter};

use serde::Deserialize;

use crate::combat::CombatTables;
use crate::game_state::{GameState, GameStateError, Position};
use crate::transitions::MapKey;

const SAGA_STARTS_JSON: &[u8] = include_bytes!("../data/saga-starts.json");
const FORMAT: &str = "saga-starts-1";

/// The number of sagas. Chapter 12 ("A New Beginning") is the epilogue and is not a saga.
pub const SAGA_COUNT: u8 = 11;

/// One saga's start: where play begins and the story flags that are set by then.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SagaStart {
    /// The saga number, 1 to `SAGA_COUNT`.
    pub saga: u8,
    /// The saga's name (string table ids 602 to 612).
    pub name: String,
    /// The start map, or `None` when no start map is derived yet.
    pub map: Option<MapKey>,
    /// The start position on the map, paired with `map`.
    pub position: Option<Position>,
    /// The story flags set at the start, in index order.
    pub flags: Vec<u16>,
    /// The play time word (`+0x4D0`).
    pub play_time: i32,
    /// The header flags byte (`+0x01`).
    pub header_flags: u8,
    /// The whole 0x8A8-byte state object, when the data has one (saga 1).
    pub payload: Option<Vec<u8>>,
}

/// Errors from reading the saga start data or building a saga's state.
#[derive(Debug)]
pub enum SagaStartError {
    /// The data file is not valid JSON of the expected shape.
    Json(serde_json::Error),
    /// The data file has an unknown format, or a saga is missing, repeated or out of order.
    Format(String),
    /// The saga number is not 1 to `SAGA_COUNT`.
    UnknownSaga(u8),
    /// The saga has no start map in the data (open: see `docs/re/story-harness.md`).
    NoStartMap(u8),
    /// The new-game state or a flag could not be built.
    State(GameStateError),
}

impl Display for SagaStartError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(formatter, "saga starts: {error}"),
            Self::Format(reason) => write!(formatter, "saga starts: {reason}"),
            Self::UnknownSaga(saga) => {
                write!(
                    formatter,
                    "saga {saga} is not one of the {SAGA_COUNT} sagas"
                )
            }
            Self::NoStartMap(saga) => {
                write!(formatter, "saga {saga} has no start map yet (open)")
            }
            Self::State(error) => write!(formatter, "saga starts: {error}"),
        }
    }
}

impl Error for SagaStartError {}

impl From<serde_json::Error> for SagaStartError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<GameStateError> for SagaStartError {
    fn from(error: GameStateError) -> Self {
        Self::State(error)
    }
}

#[derive(Deserialize)]
struct SagaFile {
    format: String,
    sagas: Vec<SagaEntry>,
}

#[derive(Deserialize)]
struct SagaEntry {
    saga: u8,
    name: String,
    map: Option<[u8; 3]>,
    position: Option<[i16; 2]>,
    flags: Vec<u16>,
    play_time: i32,
    header_flags: u8,
    payload: Option<String>,
}

/// Every saga start in the data, in saga order.
///
/// # Errors
/// Fails when the data is not valid JSON, has another format, or does not list sagas 1 to
/// `SAGA_COUNT` once each, in order.
pub fn saga_starts() -> Result<Vec<SagaStart>, SagaStartError> {
    parse_saga_starts(SAGA_STARTS_JSON)
}

/// Decodes a hex string of two digits per byte.
fn decode_hex(text: &str) -> Result<Vec<u8>, SagaStartError> {
    let not_hex = || SagaStartError::Format("payload is not hex".into());
    if !text.len().is_multiple_of(2) {
        return Err(not_hex());
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digits = std::str::from_utf8(pair).map_err(|_| not_hex())?;
            u8::from_str_radix(digits, 16).map_err(|_| not_hex())
        })
        .collect()
}

fn parse_saga_starts(json: &[u8]) -> Result<Vec<SagaStart>, SagaStartError> {
    let file: SagaFile = serde_json::from_slice(json)?;
    if file.format != FORMAT {
        return Err(SagaStartError::Format(format!(
            "format {} is not {FORMAT}",
            file.format
        )));
    }
    let starts = file
        .sagas
        .into_iter()
        .map(|entry| {
            Ok(SagaStart {
                saga: entry.saga,
                name: entry.name,
                map: entry.map.map(|[group, area_id, selector]| MapKey {
                    group,
                    area_id,
                    selector,
                }),
                position: entry.position.map(|[x, y]| Position { x, y }),
                flags: entry.flags,
                play_time: entry.play_time,
                header_flags: entry.header_flags,
                payload: entry.payload.as_deref().map(decode_hex).transpose()?,
            })
        })
        .collect::<Result<Vec<SagaStart>, SagaStartError>>()?;
    let in_order = starts
        .iter()
        .enumerate()
        .all(|(index, start)| usize::from(start.saga) == index + 1);
    if starts.len() != usize::from(SAGA_COUNT) || !in_order {
        return Err(SagaStartError::Format(format!(
            "expected sagas 1 to {SAGA_COUNT} once each, in order"
        )));
    }
    Ok(starts)
}

/// The start of `saga`, from the data.
///
/// # Errors
/// Fails when `saga` is not 1 to `SAGA_COUNT`, or when the data cannot be read.
pub fn saga_start_entry(saga: u8) -> Result<SagaStart, SagaStartError> {
    if !(1..=SAGA_COUNT).contains(&saga) {
        return Err(SagaStartError::UnknownSaga(saga));
    }
    saga_starts()?
        .into_iter()
        .find(|start| start.saga == saga)
        .ok_or(SagaStartError::UnknownSaga(saga))
}

impl GameState {
    /// The state a saga starts from: the New Game state, placed on the saga's start map and
    /// position, with the saga's story flags set, its play time and its header flags.
    ///
    /// # Errors
    /// Fails when `saga` is not 1 to `SAGA_COUNT`, when the data has no start map for it, or when a flag is
    /// past the store.
    pub fn saga_start(tables: &CombatTables, saga: u8) -> Result<Self, SagaStartError> {
        let start = saga_start_entry(saga)?;
        if let Some(payload) = &start.payload {
            return Ok(GameState::from_payload(payload)?);
        }
        let map = start.map.ok_or(SagaStartError::NoStartMap(saga))?;
        let mut state = GameState::new_game(tables)?;
        state.map = map;
        state.position = start.position.unwrap_or_default();
        for flag in start.flags {
            state.set_flag(flag)?;
        }
        state.play_time = start.play_time;
        state.header_flags = start.header_flags;
        Ok(state)
    }
}

/// Script package index run by `FUN_08005ABE` on an empty save slot (`0x0877CBF0`, 19 blocks
/// `0..18`, ending with kind-7 subsequence pointer to package 38).
pub const NEW_GAME_PACKAGE_INDEX: usize = 4;

/// Follow-up sequence package chained from New Game package 4 entry 18 (`0x0877CBE8`): Snake Way
/// opening cutscene.
pub const NEW_GAME_FOLLOWUP_PACKAGE_INDEX: usize = 38;

/// Starting character record index after `save_state_init` (`0x08004838` zeroes the `0x8A8`-byte
/// state buffer, leaving `state[0] = 0`, Goku).
pub const NEW_GAME_STARTING_CHARACTER_SLOT: u8 = 0;

/// Initial script spawn on Snake Way `(1, 1, 1)` inside package 38, in whole world pixels
/// (`FUN_08008D44` -> `FUN_080109AA` -> `FUN_0800FD74` stores `x << 8`, `y << 8`).
pub const NEW_GAME_SCRIPT_SPAWN_SNAKE_WAY: Position = Position { x: 8, y: 167 };

/// Post-opening player position on Snake Way `(1, 1, 1)` at frame 9000 after package 38 walks
/// Goku east from `(8, 167)` in the same 1:1 world pixel units.
pub const NEW_GAME_POST_OPENING_SNAKE_WAY: Position = Position { x: 144, y: 152 };

/// Camera offset `(0x70, 0x4C)` subtracted from the spawn pixel coordinates by `FUN_08008D44`
/// before calling `FUN_08008B30`; the spawned actor itself receives the unshifted pixel position.
pub const SPAWN_CAMERA_OFFSET: (i32, i32) = (0x70, 0x4C);

/// Computes the initial camera origin `(x - 0x70, y - 0x4C)` passed by `FUN_08008D44` to
/// `FUN_08008B30` for a world-pixel spawn position.
#[must_use]
pub const fn spawn_camera_origin(spawn: Position) -> (i32, i32) {
    (
        spawn.x as i32 - SPAWN_CAMERA_OFFSET.0,
        spawn.y as i32 - SPAWN_CAMERA_OFFSET.1,
    )
}

/// Computes the 8.8 fixed-point actor position `(x << 8, y << 8)` written to `actor + 0x1A0` and
/// `actor + 0x1A4` by `FUN_0800FD74` (`FUN_08008D44` -> `FUN_080109AA` -> `FUN_0800E6B8` ->
/// `FUN_0800E7F6` -> `FUN_0800FD74`).
#[must_use]
pub const fn spawn_actor_fixed_8_8(spawn: Position) -> (i32, i32) {
    ((spawn.x as i32) << 8, (spawn.y as i32) << 8)
}

/// Resolves New Game package 4 block 14's out-of-range selector warp `(0, 2, 4)` to its actual
/// ROM map descriptor owner `(0, 5, 1)`: `FUN_080089CC` indexes `0x080728D4 + (4 - 1) * 4 =
/// 0x080728E0`, reading descriptor `0x082B5B2C` (the `(0, 5, 1)` descriptor in the contiguous
/// backdrop descriptor table).
#[must_use]
pub const fn resolve_opening_warp_alias(map: MapKey) -> MapKey {
    if map.group == 0 && map.area_id == 2 && map.selector == 4 {
        MapKey {
            group: 0,
            area_id: 5,
            selector: 1,
        }
    } else {
        map
    }
}

#[cfg(test)]
mod tests {
    use super::{SAGA_COUNT, SagaStartError, parse_saga_starts, saga_start_entry, saga_starts};
    use crate::combat::CombatTables;
    use crate::game_state::{FlagSet, GameState};

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn tables() -> CombatTables {
        CombatTables::from_json(COMBAT_JSON).expect("combat tables load")
    }

    #[test]
    fn data_lists_eleven_sagas_in_order_with_their_names() {
        let starts = saga_starts().expect("saga starts load");
        let names: Vec<&str> = starts.iter().map(|start| start.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Other World Saga",
                "Great Saiyaman Saga",
                "World Tournament Saga",
                "Babidi Saga",
                "Majin Vegeta Saga",
                "Dragon Ball Saga",
                "Majin Buu Saga",
                "Janemba Saga",
                "Super Buu Saga",
                "Fusion Saga",
                "Kid Buu Saga",
            ]
        );
    }

    #[test]
    fn each_saga_sets_at_least_the_flags_of_the_one_before() {
        let starts = saga_starts().expect("saga starts load");
        for pair in starts.windows(2) {
            let (earlier, later) = (&pair[0], &pair[1]);
            assert!(
                earlier.flags.iter().all(|flag| later.flags.contains(flag)),
                "saga {} drops a flag of saga {}",
                later.saga,
                earlier.saga
            );
        }
    }

    #[test]
    fn saga_one_is_the_new_game_state_at_the_post_opening_golden_frame() {
        let state = GameState::saga_start(&tables(), 1).expect("saga 1 builds");
        assert_eq!(
            (state.map.group, state.map.area_id, state.map.selector),
            (1, 1, 1)
        );
        assert_eq!((state.position.x, state.position.y), (144, 152));
        assert!((0..FlagSet::capacity()).all(|index| !state.flag(index as u16)));
        assert_eq!(state.header_flags, 2);
    }

    #[test]
    fn saga_two_starts_on_its_observed_map_with_flags_one_to_thirteen() {
        let state = GameState::saga_start(&tables(), 2).expect("saga 2 builds");
        assert_eq!(
            (state.map.group, state.map.area_id, state.map.selector),
            (2, 1, 1)
        );
        assert_eq!((state.position.x, state.position.y), (136, 112));
        let set: Vec<usize> = (0..FlagSet::capacity())
            .filter(|&index| state.flag(index as u16))
            .collect();
        assert_eq!(set, (1..=13).collect::<Vec<usize>>());
    }

    #[test]
    fn every_saga_but_ten_has_a_start_map_and_builds_its_state() {
        for saga in 1..=SAGA_COUNT {
            let start = saga_start_entry(saga).expect("entry loads");
            if saga == 10 {
                assert!(start.map.is_none());
                assert!(matches!(
                    GameState::saga_start(&tables(), saga),
                    Err(SagaStartError::NoStartMap(10))
                ));
                continue;
            }
            assert!(start.map.is_some(), "saga {saga} has no start map");
            assert!(
                GameState::saga_start(&tables(), saga).is_ok(),
                "saga {saga}"
            );
        }
    }

    #[test]
    fn saga_numbers_outside_one_to_eleven_are_rejected() {
        for saga in [0, 12, 255] {
            assert!(matches!(
                saga_start_entry(saga),
                Err(SagaStartError::UnknownSaga(found)) if found == saga
            ));
        }
    }

    #[test]
    fn a_file_with_another_format_or_a_missing_saga_is_rejected() {
        assert!(parse_saga_starts(br#"{"format":"other","sagas":[]}"#).is_err());
        let short = br#"{"format":"saga-starts-1","sagas":[{"saga":1,"name":"x","map":null,"position":null,"flags":[],"play_time":0,"header_flags":0}]}"#;
        assert!(matches!(
            parse_saga_starts(short),
            Err(SagaStartError::Format(_))
        ));
    }

    #[test]
    fn spawn_units_reconcile_actor_pixels_and_camera_offset() {
        use super::{
            NEW_GAME_POST_OPENING_SNAKE_WAY, NEW_GAME_SCRIPT_SPAWN_SNAKE_WAY,
            NEW_GAME_STARTING_CHARACTER_SLOT, resolve_opening_warp_alias, spawn_actor_fixed_8_8,
            spawn_camera_origin,
        };
        use crate::transitions::MapKey;

        assert_eq!(NEW_GAME_STARTING_CHARACTER_SLOT, 0);
        // Script spawn (8, 167) and golden placement (144, 152) are both 1:1 world pixels.
        assert_eq!(
            spawn_actor_fixed_8_8(NEW_GAME_SCRIPT_SPAWN_SNAKE_WAY),
            (8 << 8, 167 << 8)
        );
        assert_eq!(
            spawn_actor_fixed_8_8(NEW_GAME_POST_OPENING_SNAKE_WAY),
            (144 << 8, 152 << 8)
        );
        assert_eq!(
            spawn_camera_origin(NEW_GAME_SCRIPT_SPAWN_SNAKE_WAY),
            (8 - 0x70, 167 - 0x4C)
        );
        assert_eq!(
            spawn_camera_origin(NEW_GAME_POST_OPENING_SNAKE_WAY),
            (144 - 0x70, 152 - 0x4C)
        );

        // Block 14's (0, 2, 4) indexes the contiguous descriptor table to (0, 5, 1).
        assert_eq!(
            resolve_opening_warp_alias(MapKey {
                group: 0,
                area_id: 2,
                selector: 4,
            }),
            MapKey {
                group: 0,
                area_id: 5,
                selector: 1,
            }
        );
        let unchanged = MapKey {
            group: 1,
            area_id: 1,
            selector: 1,
        };
        assert_eq!(resolve_opening_warp_alias(unchanged), unchanged);
    }
}
