//! Golden fixtures (docs/re/lockstep.md). Each directory under `tests/golden` holds the schedule and
//! provenance of a recorded emulator state trace (`meta.json`), the emulator's state lines for a
//! window (`expected.jsonl`) and, for a fixture that starts on the field, the start state
//! (`start.bin`). A test replays the schedule through `HeadlessGame` and compares the listed fields
//! frame by frame. A fixture that does not pass is an `#[ignore]`d test whose reason is the divergence.
//!
//! Run: `cargo test -p buus-fury-pc --features dev-tools --test golden -- --include-ignored`
//! Built by `tools/make_golden.py`. Compiled only with the `dev-tools` feature.
#![cfg(feature = "dev-tools")]

use buus_formats::game_state::GameState;
use buus_formats::input::GameButton;
use buus_fury_pc::headless::HeadlessGame;
use buus_fury_pc::state_trace::sample;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

/// Every fixture directory, and the test that replays it. A directory without a test fails
/// `every_fixture_has_a_test`.
const FIXTURES: [&str; 19] = [
    "snake-way-walk-right-short",
    "snake-way-walk-right-to-2109",
    "snake-way-walk-right-60",
    "new-game-opening-map",
    "volley-drain-hp-21-8-1",
    "new-game-post-opening-9000",
    "snake-way-road-end",
    "tier-hit-push-15-10",
    "energy-sword-charge-110",
    "energy-sword-exit-49",
    "zone-1-a-press-map-0-51",
    "walk-1-4-up-327-420",
    "walk-4-20-down-120-176",
    "hercule-street-east-120-88",
    "hercule-street-up-472-80",
    "hercule-street-east-200-80-472",
    "door-guard-15000",
    "door-guard-b-close-16700",
    "cave-fight-1-15",
];

#[derive(Deserialize)]
struct Input {
    start: u64,
    end: u64,
    buttons: Vec<String>,
}

#[derive(Deserialize)]
struct Meta {
    /// The emulator frame that is port tick 0 (port tick t is emulator frame t + offset).
    offset: u64,
    /// The last emulator frame replayed.
    frames: u64,
    /// `title` (New Game from the title) or `field` (the start state in `start.bin`).
    start: String,
    inputs: Vec<Input>,
    fields: Vec<String>,
    #[serde(default)]
    tolerance: BTreeMap<String, f64>,
    /// The play-time frame counter (`0x03000F94`) at the field start. The save does not carry it, so a
    /// fixture that depends on the drain gate's phase records it (the emulator's value at `offset`).
    #[serde(default)]
    frame_counter: Option<u32>,
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn button(name: &str) -> Result<GameButton, Box<dyn Error>> {
    Ok(match name {
        "A" => GameButton::A,
        "B" => GameButton::B,
        "SELECT" => GameButton::Select,
        "START" => GameButton::Start,
        "RIGHT" => GameButton::Right,
        "LEFT" => GameButton::Left,
        "UP" => GameButton::Up,
        "DOWN" => GameButton::Down,
        "R" => GameButton::R,
        "L" => GameButton::L,
        other => return Err(format!("unknown GBA button {other:?}").into()),
    })
}

/// The button bits held on each emulator frame.
fn schedule(inputs: &[Input]) -> Result<BTreeMap<u64, u16>, Box<dyn Error>> {
    let mut held = BTreeMap::new();
    for input in inputs {
        let mut mask = 0_u16;
        for name in &input.buttons {
            mask |= button(name)?.mask();
        }
        for frame in input.start..input.end {
            *held.entry(frame).or_insert(0_u16) |= mask;
        }
    }
    Ok(held)
}

/// The emulator's state lines, keyed by frame.
fn expected_lines(path: &Path) -> Result<BTreeMap<u64, Value>, Box<dyn Error>> {
    let mut lines = BTreeMap::new();
    for text in fs::read_to_string(path)?
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let line: Value = serde_json::from_str(text)?;
        let frame = line
            .get("frame")
            .and_then(Value::as_u64)
            .ok_or("an expected line has no frame")?;
        lines.insert(frame, line);
    }
    Ok(lines)
}

/// Equal values, with numbers (and numbers inside arrays) within `tolerance`.
fn values_match(expected: Option<&Value>, actual: Option<&Value>, tolerance: f64) -> bool {
    match (expected, actual) {
        (Some(Value::Number(e)), Some(Value::Number(a))) => match (e.as_f64(), a.as_f64()) {
            (Some(e), Some(a)) => (e - a).abs() <= tolerance,
            _ => false,
        },
        (Some(Value::Array(e)), Some(Value::Array(a))) => {
            e.len() == a.len()
                && e.iter()
                    .zip(a)
                    .all(|(e, a)| values_match(Some(e), Some(a), tolerance))
        }
        (expected, actual) => expected == actual,
    }
}

/// Replays one fixture. Returns the number of frames compared and the mismatches, in frame order.
fn replay(name: &str) -> Result<(usize, Vec<String>), Box<dyn Error>> {
    let dir = golden_dir().join(name);
    let meta: Meta = serde_json::from_str(&fs::read_to_string(dir.join("meta.json"))?)?;
    let expected = expected_lines(&dir.join("expected.jsonl"))?;
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let save = std::env::temp_dir().join(format!("buus-golden-{name}.eep"));
    let mut game = HeadlessGame::new(&assets, save)?;
    match meta.start.as_str() {
        "title" => {}
        "field" => {
            let payload = fs::read(dir.join("start.bin"))?;
            game.resume_field(GameState::from_payload(&payload)?)?;
            if let Some(counter) = meta.frame_counter {
                game.field_mut().set_frame_counter(counter);
            }
        }
        other => return Err(format!("{name}: unknown start {other:?}").into()),
    }
    let held = schedule(&meta.inputs)?;
    let ticks = meta
        .frames
        .checked_sub(meta.offset)
        .ok_or_else(|| format!("{name}: frames precede the offset"))?;
    let mut compared = 0_usize;
    let mut mismatches = Vec::new();
    for tick in 0..ticks {
        game.tick(held.get(&(tick + meta.offset)).copied().unwrap_or(0))?;
        let completed = tick + 1;
        let emulator_frame = completed + meta.offset;
        let Some(line) = expected.get(&emulator_frame) else {
            continue;
        };
        let actual = serde_json::to_value(sample(&game, completed)?)?;
        compared += 1;
        for field in &meta.fields {
            let tolerance = meta.tolerance.get(field).copied().unwrap_or(0.0);
            let (want, got) = (line.get(field), actual.get(field));
            if !values_match(want, got, tolerance) {
                mismatches.push(format!(
                    "frame {emulator_frame} {field}: emulator {want:?}, port {got:?}"
                ));
            }
        }
    }
    if compared == 0 {
        return Err(format!("{name}: no expected frame was reached").into());
    }
    Ok((compared, mismatches))
}

fn assert_passes(name: &str) -> Result<(), Box<dyn Error>> {
    let (compared, mismatches) = replay(name)?;
    if mismatches.is_empty() {
        return Ok(());
    }
    let shown: Vec<&String> = mismatches.iter().take(5).collect();
    Err(format!(
        "{name}: {} of {compared} frames differ; first: {shown:?}",
        mismatches.len()
    )
    .into())
}

#[test]
fn snake_way_walk_right_short_window_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("snake-way-walk-right-short")
}

#[test]
fn snake_way_walk_right_to_2109_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("snake-way-walk-right-to-2109")
}

#[test]
#[ignore = "frame 2110 only: the walker loses one tick after the first volley spawn (emulator 2109); the port spawns one tick late and has no stall; docs/re/lockstep.md"]
fn snake_way_walk_right_60_frames() -> Result<(), Box<dyn Error>> {
    assert_passes("snake-way-walk-right-60")
}

#[test]
#[ignore = "map change is 28 frames late in the port (emulator 1131, port 1159); docs/re/lockstep.md"]
fn new_game_opening_map_timing() -> Result<(), Box<dyn Error>> {
    assert_passes("new-game-opening-map")
}

#[test]
#[ignore = "the port drains HP 37 frames late (first drop at 2245, emulator 2208), and its 2-to-0 step is two 1-HP steps; docs/re/lockstep.md"]
fn volley_drain_hp_21_8_1() -> Result<(), Box<dyn Error>> {
    assert_passes("volley-drain-hp-21-8-1")
}

#[test]
fn new_game_post_opening_state_at_frame_9000_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("new-game-post-opening-9000")
}

#[test]
#[ignore = "the emulator walks the road at about 0.8 px a frame here and the port at 1.375, so the port reaches x 985 about 60 frames early; docs/re/story-harness.md"]
fn snake_way_road_end_leaves_for_area_two_at_frame_10100() -> Result<(), Box<dyn Error>> {
    assert_passes("snake-way-road-end")
}

#[test]
fn tier_hit_push_15_10_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("tier-hit-push-15-10")
}

#[test]
fn energy_sword_charge_110_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("energy-sword-charge-110")
}

#[test]
fn energy_sword_exit_49_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("energy-sword-exit-49")
}

/// (1, 5) zone 1 is a bytecode zone: an A press inside its box runs its program, which calls package
/// 511 (a spawn to map (0, 51)). The map word changes at emulator frame 2172.
#[test]
fn zone_1_a_press_map_0_51() -> Result<(), Box<dyn Error>> {
    assert_passes("zone-1-a-press-map-0-51")
}

/// (1, 4) from the corridor under (327, 420): UP walks the corridor, and x snaps to 328 (the walkable
/// cells above the strip are 41 to 46, so x 327 touches cell 40).
#[test]
fn walk_1_4_up_327_420_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("walk-1-4-up-327-420")
}

/// Saga 7's start on (4, 20, 1): DOWN from (120, 176) stops at (120, 320), where the box at (120, 324) is blocked
/// in the layer bitmap (the composed bitmap equals the original's, `tools/collision_diff.py`).
#[test]
fn walk_4_20_down_120_176_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("walk-4-20-down-120-176")
}

#[test]
fn hercule_street_east_120_88_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("hercule-street-east-120-88")
}

/// The original walks east on y 80 through package zone 125's box (x 257 to 280) during the field's
/// 64-frame fade-in, when the zone walker is not yet running, so the zone does not fire.
#[test]
fn hercule_street_east_200_80_472_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("hercule-street-east-200-80-472")
}

#[test]
#[ignore = "the walk and the zone match; the north door fires at (472, 16) in the port and at frame 2294 in the original too, but the original's door scene walks on at 0.5 px a frame for 32 frames (controller 0x03002B54) before the map changes at 2327; not ported. docs/re/story-harness.md, Hercule street"]
fn hercule_street_up_472_80_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("hercule-street-up-472-80")
}

/// The (1, 3) door guard from the route's frame 15000 (`tools/replay_route.sh`, the original's trace):
/// the talk, the guard's walk, and the player's walk UP through the doorway from frame 16900.
#[test]
#[ignore = "the B closes the box as the original's does (the text box input, docs/re/dialogue.md), and the walk matches to frame 16900 except one tick early at its start; the original's doorway exit then walks the player 0.5 px a frame for 32 frames before the map changes (not ported), and its arrival is (0, 0) until about 17010; docs/re/story-harness.md, the door guard"]
fn door_guard_15000_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("door-guard-15000")
}

/// The door guard's box closed by B (`docs/re/dialogue.md`, Text box input): the press at 16701 is read on
/// its edge, and the box is gone 7 ticks after it. The RIGHT held from 16701 moves the player from the
/// tick after the box is gone, 3 ticks later in the original (the field resumes after the package ends).
#[test]
#[ignore = "the box closes on the same tick in both, but the original resumes the field 2 ticks later: the talk package's entries 5 and 6 take a tick each there (docs/re/dialogue.md, Text box input)"]
fn door_guard_b_close_16700_matches() -> Result<(), Box<dyn Error>> {
    assert_passes("door-guard-b-close-16700")
}

/// The cave-mouth fighter (type 85, area (1, 15)) hit at point blank: 9 HP a hit, one attack every 37 frames
/// while the player stays in reach (`docs/re/player-damage.md`, section 14).
#[test]
#[ignore = "the port walks one pixel off at frame 2069 (LEFT) and its first hit lands at frame 2515 against 2511; the push now follows the attacker's facing (down here, as the original; docs/re/player-damage.md section 15), but the walk and the hit timing still differ; docs/re/lockstep.md"]
fn cave_fight_1_15_hp_sequence() -> Result<(), Box<dyn Error>> {
    assert_passes("cave-fight-1-15")
}

#[test]
fn every_fixture_has_a_test() -> Result<(), Box<dyn Error>> {
    let mut on_disk = Vec::new();
    for entry in fs::read_dir(golden_dir())? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            on_disk.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    on_disk.sort();
    let mut listed: Vec<String> = FIXTURES.iter().map(|name| (*name).to_string()).collect();
    listed.sort();
    assert_eq!(on_disk, listed, "fixture directories and FIXTURES differ");
    Ok(())
}
