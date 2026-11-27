//! The per-frame state line of the lockstep traces (`dev-tools` only). The fields and units match
//! `gba-oracle --state-trace` (`tools/analysis-emulator`), so `tools/trace_diff.py` compares the two.
//! Read by the `state-trace` bin and by the golden fixture tests.

use crate::headless::HeadlessGame;
use crate::screen::Screen;
use serde::Serialize;
use std::error::Error;

/// One line of a state trace. `frame` is the count of completed frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StateLine {
    pub frame: u64,
    /// `[group, area, selector]` of the live map.
    pub map: [u8; 3],
    /// Whole pixels.
    pub pos: [i32; 2],
    /// The leader record's HP.
    pub hp: u16,
    /// The leader record's Ki.
    pub ki: u16,
    /// The 64-byte flag store as hex.
    pub flags: String,
    /// `"field"` on the field screen, `"other"` elsewhere.
    pub screen_hint: &'static str,
    /// Always empty: object decoding is open on both sides.
    pub objects: Vec<String>,
}

/// The state line of `game` after `frame` completed frames.
///
/// # Errors
/// Fails when the state has no leader record.
pub fn sample(game: &HeadlessGame, frame: u64) -> Result<StateLine, Box<dyn Error>> {
    let state = game.field().live_state();
    let leader = state
        .leader_record()
        .ok_or("the leader record is missing")?
        .stats();
    Ok(StateLine {
        frame,
        map: [state.map.group, state.map.area_id, state.map.selector],
        pos: [i32::from(state.position.x), i32::from(state.position.y)],
        hp: leader.hp,
        ki: leader.ki,
        flags: state
            .flags
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        screen_hint: if matches!(game.screen(), Screen::Field) {
            "field"
        } else {
            "other"
        },
        objects: Vec::new(),
    })
}
