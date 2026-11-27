//! The timed "Watch This!" minigame of accessor 167: the fusion dance in Janemba's loop (package 451,
//! `docs/re/gameplay-scenes.md`). The scene is built by `0x08027DB0` and `0x08028144` and runs its
//! per-frame callbacks `0x0802812C` (intro), `0x08028034` (show), `0x08027FB8` (input),
//! `0x08027F74` (pause), `0x08027EEE` (flash) and `0x08027EB0` (judge).
//!
//! Rules, from the decompile (**confirmed** unless marked):
//! - Five values are drawn at construction with `GameRng::next_range(6)` (`FUN_0803FACC(6)`), each
//!   a button icon: 0 A, 1 B, 2 Right, 3 Left, 4 Up, 5 Down (the icon bitstreams at `0x086B78C4`,
//!   `0x086B7994`, `0x086B7CCC`, `0x086B7B1C`, `0x086B7E7C`, `0x086B7A50`, decoded and checked by eye).
//! - The intro takes 8 steps. Then the show puts icon `k` in cell `k` for ticks 1 to 5 and blanks cell
//!   `k - 5` on ticks 6 to 10, one tick every `(8 - v) * 3` steps (18 for the fusion's `v = 2`).
//!   Tick 11 shows "Your Turn!" (string 149) and starts the input.
//! - Input: a step with a new press (an edge, `FUN_0804023C`) among A, B, Right, Left, Up and Down
//!   records one answer. The value is the lowest pressed bit, with bit 2 (Select) and bit 3 (Start)
//!   mapped to 0 and 1 (`FUN_08040322`, then `value - 2` above 1). Five answers end the input. There
//!   is no time limit in these callbacks (**confirmed** absent; the emulator run is open).
//! - The pause is 16 steps (cells cleared, "Fusion-Ha!" string 150), the flash 32 steps (the flashing
//!   is not decoded and is drawn steady), then the judge waits 8 steps (`+0x14` counts from the intro's
//!   8).
//! - Result: the answer equals the fixed ROM bytes `[4, 1, 3, 5, 0]` at `0x0874EA60`, or equals the
//!   shown sequence, is a win (result 2); anything else is a loss (result 1). The scene returns the
//!   result, and accessor 167 pushes `result - 1` (`FUN_08002EB8`, **inferred** from the docs), so
//!   a win is selection 1 (package 501 takes it as the fused win) and a loss is selection 0 (retry).

use crate::rng::GameRng;

/// The number of values shown and answered.
pub const SEQUENCE_LENGTH: usize = 5;
/// The number of button icons (values 0 to 5).
pub const ICON_COUNT: u8 = 6;
/// The fixed answer in ROM at `0x0874EA60` (**confirmed** bytes; **inferred** to be a second
/// accepted answer, since the code compares with it before the shown sequence).
pub const FIXED_ANSWER: [u8; SEQUENCE_LENGTH] = [4, 1, 3, 5, 0];
/// The title strings: "Watch This!" (148), "Your Turn!" (149) and "Fusion-Ha!" (150).
pub const TITLE_WATCH: u16 = 148;
pub const TITLE_TURN: u16 = 149;
pub const TITLE_FUSION: u16 = 150;
/// The GBA key bits that count as an answer: A, B, Right, Left, Up and Down (`0xF3`).
pub const ANSWER_MASK: u16 = 0xF3;

const INTRO_STEPS: u32 = 8;
const SHOW_TICKS: usize = 10;
const SHOWN_ICONS: usize = 5;
const PAUSE_STEPS: usize = 16;
const FLASH_STEPS: usize = 32;
const BASE_TICK_DIVISOR: i32 = 8;
const TICK_STEPS: i32 = 3;

/// The result the scene returns: a win is 2 (selection 1), a loss is 1 (selection 0).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Win,
    Lose,
}

impl Outcome {
    /// The selection accessor 167 pushes for this result (`result - 1`).
    pub const fn selection(self) -> i32 {
        match self {
            Self::Win => 1,
            Self::Lose => 0,
        }
    }
}

/// What the screen draws: the title string (if any) and the icon in each of the five cells
/// (`None` is a blank cell).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MinigameView {
    pub title: Option<u16>,
    pub cells: [Option<u8>; SEQUENCE_LENGTH],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Intro,
    Show,
    Input,
    Pause,
    Flash,
    Judge,
    Done,
}

/// One running minigame. `new` draws the sequence; `step` advances one frame with the buttons
/// pressed this frame (the new presses, as `GBA` edges).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WatchThis {
    sequence: [u8; SEQUENCE_LENGTH],
    answer: [u8; SEQUENCE_LENGTH],
    phase: Phase,
    /// The intro's steps, then the judge's countdown.
    counter: u32,
    /// Steps until the next show tick.
    timer: u32,
    /// Steps between show ticks: `(8 - v) * 3`.
    interval: u32,
    /// The show tick, the answer being entered, or the pause and flash steps.
    index: usize,
    cells: [Option<u8>; SEQUENCE_LENGTH],
    title: Option<u16>,
    outcome: Option<Outcome>,
}

impl WatchThis {
    /// Starts the minigame with the accessor's `value` (2 for the fusion). The five shown values are
    /// drawn from `rng` in order.
    pub fn new(value: i32, rng: &mut GameRng) -> Self {
        let mut sequence = [0_u8; SEQUENCE_LENGTH];
        for slot in &mut sequence {
            *slot = u8::try_from(rng.next_range(u32::from(ICON_COUNT))).unwrap_or(0);
        }
        Self {
            sequence,
            answer: [0; SEQUENCE_LENGTH],
            phase: Phase::Intro,
            counter: 0,
            timer: 0,
            interval: interval_for(value),
            index: 0,
            cells: [None; SEQUENCE_LENGTH],
            title: Some(TITLE_WATCH),
            outcome: None,
        }
    }

    /// The values the screen shows, in order (**confirmed**: the decompiled draw order).
    pub const fn sequence(&self) -> [u8; SEQUENCE_LENGTH] {
        self.sequence
    }

    /// The result once the minigame has ended.
    pub const fn outcome(&self) -> Option<Outcome> {
        self.outcome
    }

    /// The title and cells to draw this frame.
    pub const fn view(&self) -> MinigameView {
        MinigameView {
            title: self.title,
            cells: self.cells,
        }
    }

    /// Advances one frame. `presses` is the set of buttons newly pressed this frame, as GBA key bits.
    pub fn step(&mut self, presses: u16) {
        match self.phase {
            Phase::Intro => {
                self.counter += 1;
                if self.counter >= INTRO_STEPS {
                    self.phase = Phase::Show;
                    self.index = 0;
                    self.timer = 1;
                }
            }
            Phase::Show => {
                self.timer = self.timer.saturating_sub(1);
                if self.timer == 0 {
                    self.show_tick();
                }
            }
            Phase::Input => {
                if presses & ANSWER_MASK != 0 {
                    self.answer_with(presses);
                }
            }
            Phase::Pause => {
                self.index += 1;
                if self.index >= PAUSE_STEPS {
                    self.cells = [None; SEQUENCE_LENGTH];
                    self.title = Some(TITLE_FUSION);
                    self.phase = Phase::Flash;
                    self.index = 0;
                }
            }
            Phase::Flash => {
                self.index += 1;
                if self.index >= FLASH_STEPS {
                    self.phase = Phase::Judge;
                }
            }
            Phase::Judge => {
                self.counter = self.counter.saturating_sub(1);
                if self.counter == 0 {
                    self.judge();
                }
            }
            Phase::Done => {}
        }
    }

    fn show_tick(&mut self) {
        if self.index < SHOW_TICKS {
            if self.index < SHOWN_ICONS {
                self.cells[self.index] = Some(self.sequence[self.index]);
            } else {
                self.cells[self.index - SHOWN_ICONS] = None;
            }
            self.index += 1;
            self.timer = self.interval;
        } else {
            self.cells = [None; SEQUENCE_LENGTH];
            self.title = Some(TITLE_TURN);
            self.phase = Phase::Input;
            self.index = 0;
        }
    }

    fn answer_with(&mut self, presses: u16) {
        let Some(value) = button_value(presses) else {
            return;
        };
        self.answer[self.index] = value;
        self.cells[self.index] = Some(value);
        self.index += 1;
        if self.index == SEQUENCE_LENGTH {
            self.phase = Phase::Pause;
            self.index = 0;
        }
    }

    fn judge(&mut self) {
        let win = self.answer == FIXED_ANSWER || self.answer == self.sequence;
        self.outcome = Some(if win { Outcome::Win } else { Outcome::Lose });
        self.phase = Phase::Done;
    }
}

/// The steps between show ticks for the accessor value: `(8 - v) * 3`. Values above 8 give 0.
pub fn interval_for(value: i32) -> u32 {
    let steps = (BASE_TICK_DIVISOR - value) * TICK_STEPS;
    u32::try_from(steps).unwrap_or(0)
}

/// The icon value for a frame's new presses: the lowest pressed bit, with bits 2 and 3 folded onto
/// 0 and 1 (`FUN_08040322` then `value - 2` above 1). `None` when no key is pressed.
pub fn button_value(presses: u16) -> Option<u8> {
    if presses == 0 {
        return None;
    }
    let bit = presses.trailing_zeros();
    let value = if bit > 1 { bit - 2 } else { bit };
    u8::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::{
        FIXED_ANSWER, MinigameView, Outcome, SEQUENCE_LENGTH, TITLE_FUSION, TITLE_TURN,
        TITLE_WATCH, WatchThis, button_value, interval_for,
    };
    use crate::rng::GameRng;

    const A: u16 = 1 << 0;
    const B: u16 = 1 << 1;
    const SELECT: u16 = 1 << 2;
    const START: u16 = 1 << 3;
    const RIGHT: u16 = 1 << 4;
    const LEFT: u16 = 1 << 5;
    const UP: u16 = 1 << 6;
    const DOWN: u16 = 1 << 7;
    const R: u16 = 1 << 8;

    /// The button that answers icon `value` (the inverse of `button_value`).
    const BUTTONS: [u16; 6] = [A, B, RIGHT, LEFT, UP, DOWN];

    fn started(seed: (u32, u32)) -> WatchThis {
        let mut rng = GameRng::from_state(seed.0, seed.1);
        WatchThis::new(2, &mut rng)
    }

    /// Steps `count` frames with no presses.
    fn idle(game: &mut WatchThis, count: u32) {
        for _ in 0..count {
            game.step(0);
        }
    }

    /// The answer that matches the shown sequence.
    fn answer_of(game: &WatchThis) -> Vec<u16> {
        game.sequence()
            .iter()
            .map(|value| BUTTONS[usize::from(*value)])
            .collect()
    }

    /// Runs the intro and the show to the input phase (a show of 10 ticks at `interval` steps).
    fn run_to_input(game: &mut WatchThis) {
        idle(game, 8 + 1 + 18 * 10);
    }

    fn enter(game: &mut WatchThis, presses: &[u16]) {
        for press in presses {
            game.step(*press);
        }
    }

    #[test]
    fn the_interval_is_eight_minus_the_value_times_three() {
        assert_eq!(interval_for(2), 18);
        assert_eq!(interval_for(0), 24);
        assert_eq!(interval_for(8), 0);
        assert_eq!(interval_for(9), 0, "a value above 8 gives no interval");
    }

    #[test]
    fn button_values_follow_the_lowest_pressed_bit_with_select_and_start_folded() {
        let cases = [
            (A, Some(0)),
            (B, Some(1)),
            (SELECT, Some(0)),
            (START, Some(1)),
            (RIGHT, Some(2)),
            (LEFT, Some(3)),
            (UP, Some(4)),
            (DOWN, Some(5)),
            (SELECT | RIGHT, Some(0)),
            (RIGHT | DOWN, Some(2)),
            (R | DOWN, Some(5)),
            (0, None),
        ];
        for (presses, expected) in cases {
            assert_eq!(button_value(presses), expected, "presses {presses:#x}");
        }
    }

    #[test]
    fn the_five_values_are_drawn_from_the_rng_in_order() {
        let mut rng = GameRng::from_state(0x1234, 0x5678);
        let game = WatchThis::new(2, &mut rng);
        let mut expected_rng = GameRng::from_state(0x1234, 0x5678);
        let expected: Vec<u8> = (0..SEQUENCE_LENGTH)
            .map(|_| u8::try_from(expected_rng.next_range(6)).unwrap_or(0))
            .collect();
        assert_eq!(game.sequence().to_vec(), expected);
        assert!(game.sequence().iter().all(|value| *value < 6));
        assert_eq!(rng, expected_rng, "the game draws exactly five values");
    }

    #[test]
    fn the_intro_shows_the_watch_title_and_no_icons_for_eight_steps() {
        let mut game = started((1, 2));
        assert_eq!(
            game.view(),
            MinigameView {
                title: Some(TITLE_WATCH),
                cells: [None; SEQUENCE_LENGTH],
            }
        );
        idle(&mut game, 7);
        assert_eq!(game.view().cells, [None; SEQUENCE_LENGTH]);
        idle(&mut game, 1);
        // The eighth step ends the intro; the show's first tick is the next step.
        assert_eq!(game.view().cells, [None; SEQUENCE_LENGTH]);
        game.step(0);
        assert_eq!(game.view().cells[0], Some(game.sequence()[0]));
    }

    #[test]
    fn icons_appear_one_per_interval_then_blank_out_then_the_input_begins() {
        let mut game = started((3, 4));
        idle(&mut game, 8);
        let sequence = game.sequence();
        // Tick k (from 0) runs on show step 9 + 18 k: icons for ticks 0 to 4, blanks for 5 to 9.
        for tick in 0..10 {
            if tick > 0 {
                idle(&mut game, 17);
            }
            game.step(0);
            let cells = game.view().cells;
            if tick < 5 {
                assert_eq!(
                    cells[tick],
                    Some(sequence[tick]),
                    "tick {tick} shows its icon"
                );
            } else {
                assert_eq!(cells[tick - 5], None, "tick {tick} blanks its cell");
            }
            assert_eq!(
                game.view().title,
                Some(TITLE_WATCH),
                "the title stays through the show"
            );
        }
        idle(&mut game, 17);
        game.step(0);
        assert_eq!(game.view().title, Some(TITLE_TURN));
        assert_eq!(game.view().cells, [None; SEQUENCE_LENGTH]);
    }

    #[test]
    fn the_input_has_no_time_limit() {
        let mut game = started((5, 6));
        run_to_input(&mut game);
        idle(&mut game, 100_000);
        assert_eq!(game.outcome(), None, "the input waits for the player");
        assert_eq!(game.view().title, Some(TITLE_TURN));
    }

    #[test]
    fn select_and_start_alone_are_not_answers_and_a_press_is_one_answer() {
        let mut game = started((7, 8));
        run_to_input(&mut game);
        // Select and Start alone are not answers; Right is recorded once for one press.
        enter(&mut game, &[SELECT, START, 0, RIGHT, 0, 0]);
        assert_eq!(game.view().cells[0], Some(2));
        assert_eq!(game.view().cells[1], None);
    }

    #[test]
    fn the_correct_sequence_wins() {
        let mut game = started((9, 10));
        run_to_input(&mut game);
        let answer = answer_of(&game);
        for press in &answer {
            game.step(*press);
            idle(&mut game, 1);
        }
        finish(&mut game);
        assert_eq!(game.outcome(), Some(Outcome::Win));
        assert_eq!(Outcome::Win.selection(), 1);
    }

    #[test]
    fn the_fixed_rom_answer_also_wins() {
        let mut game = started((11, 12));
        run_to_input(&mut game);
        let buttons: Vec<u16> = FIXED_ANSWER
            .iter()
            .map(|value| BUTTONS[usize::from(*value)])
            .collect();
        for press in &buttons {
            game.step(*press);
        }
        finish(&mut game);
        assert_eq!(game.outcome(), Some(Outcome::Win));
    }

    #[test]
    fn a_wrong_answer_loses_and_asks_for_a_retry() {
        let mut game = started((13, 14));
        run_to_input(&mut game);
        let wrong = wrong_answer(&game);
        for press in &wrong {
            game.step(*press);
        }
        finish(&mut game);
        assert_eq!(game.outcome(), Some(Outcome::Lose));
        assert_eq!(Outcome::Lose.selection(), 0);
    }

    #[test]
    fn the_pause_flash_and_judge_take_their_steps_and_show_the_fusion_title() {
        let mut game = started((15, 16));
        run_to_input(&mut game);
        let answer = answer_of(&game);
        enter(&mut game, &answer);
        // The fifth answer starts the pause, which keeps the cells for 16 steps.
        for _ in 0..15 {
            game.step(0);
        }
        assert_eq!(game.view().title, Some(TITLE_TURN));
        game.step(0);
        assert_eq!(game.view().title, Some(TITLE_FUSION));
        assert_eq!(game.view().cells, [None; SEQUENCE_LENGTH]);
        assert_eq!(game.outcome(), None);
        for _ in 0..32 {
            game.step(0);
        }
        assert_eq!(game.outcome(), None, "the judge waits eight steps");
        for _ in 0..7 {
            game.step(0);
        }
        assert_eq!(game.outcome(), None);
        game.step(0);
        assert_eq!(game.outcome(), Some(Outcome::Win));
    }

    fn finish(game: &mut WatchThis) {
        for _ in 0..(16 + 32 + 8) {
            game.step(0);
        }
    }

    /// Answers that match neither the shown sequence nor the fixed answer: every value moved on by
    /// one (or by two when that would hit the fixed answer).
    fn wrong_answer(game: &WatchThis) -> Vec<u16> {
        let sequence = game.sequence();
        let fixed: Vec<u8> = FIXED_ANSWER.to_vec();
        for shift in [1_usize, 2] {
            let values: Vec<u8> = sequence
                .iter()
                .map(|value| {
                    u8::try_from((usize::from(*value) + shift) % BUTTONS.len()).unwrap_or(0)
                })
                .collect();
            if values != fixed {
                return values
                    .iter()
                    .map(|value| BUTTONS[usize::from(*value)])
                    .collect();
            }
        }
        Vec::new()
    }
}
