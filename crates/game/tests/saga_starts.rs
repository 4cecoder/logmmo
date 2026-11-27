//! Saga starts load in the headless game and the field responds to the d-pad (`docs/re/story-harness.md`,
//! "Saga starts"). Saga 10 has no start map yet; the others are inferred from their card chains.
//! Compiled only with the `dev-tools` feature.
#![cfg(feature = "dev-tools")]

use buus_formats::combat::CombatTables;
use buus_formats::field_path::walkable;
use buus_formats::game_state::GameState;
use buus_formats::input::GameButton;
use buus_formats::saga_start::{SAGA_COUNT, SagaStartError, saga_starts};
use buus_fury_pc::headless::HeadlessGame;
use buus_fury_pc::screen::Screen;
use std::error::Error;
use std::path::{Path, PathBuf};

const GOLDEN_START: &[u8] = include_bytes!("golden/new-game-post-opening-9000/start.bin");
const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");
const HITBOX: [i32; 2] = [16, 8];
const DIRECTIONS: [GameButton; 4] = [
    GameButton::Right,
    GameButton::Left,
    GameButton::Up,
    GameButton::Down,
];
const FRAMES_PER_DIRECTION: usize = 60;
/// Sagas with no start map: saga 10's card spawn is a stage (`docs/re/story-harness.md`, "Saga chains").
const NO_START_MAP: [u8; 1] = [10];
/// Sagas whose start is inside a package zone that runs the card (`tools/saga_starts.py`, `ZONE_STARTS`).
const ZONE_STARTS: [u8; 1] = [9];

fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn tables() -> Result<CombatTables, Box<dyn Error>> {
    Ok(CombatTables::from_json(COMBAT_JSON)?)
}

/// The start of `saga` on the field, or the error that says it has none.
fn start_game(saga: u8, name: &str) -> Result<HeadlessGame, Box<dyn Error>> {
    let save = std::env::temp_dir().join(format!("buus-saga-{saga}-{name}.eep"));
    let mut game = HeadlessGame::new(&assets(), save)?;
    let state = GameState::saga_start(&tables()?, saga)?;
    game.resume_field(state)?;
    Ok(game)
}

#[test]
fn saga_one_is_the_golden_state_at_frame_9000_byte_for_byte() -> Result<(), Box<dyn Error>> {
    let state = GameState::saga_start(&tables()?, 1)?;
    let payload = state.to_payload()?;
    assert!(
        payload.as_slice() == GOLDEN_START,
        "saga 1 differs from the golden payload at {:?}",
        payload
            .iter()
            .zip(GOLDEN_START)
            .enumerate()
            .filter(|(_, (ours, golden))| ours != golden)
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn every_saga_with_a_start_map_loads_and_responds_to_the_d_pad() -> Result<(), Box<dyn Error>> {
    let mut without_map = Vec::new();
    for start in saga_starts()? {
        if start.map.is_none() {
            without_map.push(start.saga);
            continue;
        }
        let mut game = start_game(start.saga, "walk")?;
        assert_eq!(game.screen(), Screen::Field, "saga {}", start.saga);
        let start_position = start.position.unwrap_or_default();
        let origin = (i32::from(start_position.x), i32::from(start_position.y));
        let walkable = walkable(game.field().collision_bitmap(), origin, HITBOX);
        assert!(
            walkable,
            "saga {} starts in a wall at {origin:?}",
            start.saga
        );
        if ZONE_STARTS.contains(&start.saga) {
            // The start is inside the card zone that runs the saga's card (inferred): the zone fires on the
            // first frame, so the d-pad does not move the leader. Only the walkable start is checked here.
            continue;
        }
        let mut trace = Vec::new();
        for button in DIRECTIONS {
            for _ in 0..FRAMES_PER_DIRECTION {
                game.tick(button.mask())?;
            }
            let position = game.field().live_state().position;
            trace.push((position.x, position.y));
        }
        assert!(
            trace
                .iter()
                .any(|&(x, y)| (x, y) != (start_position.x, start_position.y)),
            "saga {} does not move under the d-pad: start {:?}, after RIGHT/LEFT/UP/DOWN {:?}",
            start.saga,
            start_position,
            trace
        );
    }
    assert_eq!(without_map, NO_START_MAP, "sagas with no start map");
    Ok(())
}

#[test]
fn every_saga_builds_its_start_state() -> Result<(), Box<dyn Error>> {
    for saga in 1..=SAGA_COUNT {
        let built = GameState::saga_start(&tables()?, saga);
        if NO_START_MAP.contains(&saga) {
            assert!(matches!(built, Err(SagaStartError::NoStartMap(found)) if found == saga));
        } else {
            built?;
        }
    }
    Ok(())
}
