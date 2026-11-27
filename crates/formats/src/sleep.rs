//! The Sleep row of the pause Options (`0x08014AC8` code 4, confirmed). The row closes the pause
//! menu and the field shows the sleep message in its text box. The field is frozen under the
//! message (confirmed by the frames: the same image from frame 3240 to 3450 of the emulator run).
//!
//! The first message is the dialogue `[0:001]` page after the intro text: `To awaken from Sleep
//! Mode, hold down the L Button, the R Button, and SELECT at the same time.` (**confirmed** text,
//! `assets/text/dialogue.json`). The message after waking is `Sleep Mode ended.`, the next page of
//! the same entry (**confirmed** text). The wake (holding L, R and SELECT together) and the
//! dismissal (A or B) are **inferred** from the text: the emulator held the three buttons from
//! frame 3350 to 3400 and the frame did not change, so the wake is **open** on the emulator.

use crate::dialogue::{DialogueView, OPEN_TICKS};
use crate::input::{GameButton, GameInput};

/// The message while asleep (dialogue `[0:001]`, page 2).
pub const ENTER_TEXT: &str =
    "To awaken from Sleep Mode, hold down the L Button, the R Button, and SELECT at the same time.";
/// The message after waking (dialogue `[0:001]`, page 3).
pub const WAKE_TEXT: &str = "Sleep Mode ended.";
/// The buttons that wake the game when they are held together.
pub const WAKE_BUTTONS: [GameButton; 3] = [GameButton::L, GameButton::R, GameButton::Select];

/// Whether the sleep message is still open after one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SleepOutcome {
    Stay,
    /// The message is dismissed and the field continues.
    Finished,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SleepState {
    awake: bool,
}

impl SleepState {
    /// The state when the Sleep row is confirmed: asleep, with the first message.
    pub const fn new() -> Self {
        Self { awake: false }
    }

    pub const fn is_awake(&self) -> bool {
        self.awake
    }

    /// Advances one frame. While asleep only the wake buttons change anything. After waking, A or
    /// B dismisses the message.
    pub fn step(&mut self, input: &GameInput) -> SleepOutcome {
        if !self.awake {
            if WAKE_BUTTONS.iter().all(|button| input.held(*button)) {
                self.awake = true;
            }
            return SleepOutcome::Stay;
        }
        if input.just_pressed(GameButton::A) || input.just_pressed(GameButton::B) {
            return SleepOutcome::Finished;
        }
        SleepOutcome::Stay
    }

    /// The message box: the current message in full (the box wraps it).
    pub fn view(&self) -> DialogueView {
        let text = if self.awake { WAKE_TEXT } else { ENTER_TEXT };
        DialogueView {
            lines: vec![text.to_owned()],
            revealed: text.chars().count(),
            page: 0,
            page_count: 1,
            closing: None,
            open_ticks: OPEN_TICKS,
            speaker: None,
            portrait: None,
            centred: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ENTER_TEXT, SleepOutcome, SleepState, WAKE_TEXT};
    use crate::input::{GameButton, GameInput};

    fn held(buttons: &[GameButton]) -> GameInput {
        let mask = buttons
            .iter()
            .fold(0_u16, |mask, button| mask | button.mask());
        GameInput::from_current_bits(mask)
    }

    fn pressed(button: GameButton) -> GameInput {
        let mut input = GameInput::from_current_bits(0);
        input.advance(button.mask());
        input
    }

    #[test]
    fn the_sleep_message_is_the_enter_text_until_the_wake_buttons_are_held() {
        let mut state = SleepState::new();
        assert!(!state.is_awake());
        assert_eq!(state.view().lines, vec![ENTER_TEXT.to_owned()]);
        let outcome = state.step(&pressed(GameButton::A));
        assert_eq!(outcome, SleepOutcome::Stay, "A does nothing while asleep");
        assert!(!state.is_awake());
    }

    #[test]
    fn a_partial_combination_does_not_wake() {
        let mut state = SleepState::new();
        state.step(&held(&[GameButton::L, GameButton::R]));
        assert!(!state.is_awake());
        state.step(&held(&[GameButton::Select]));
        assert!(!state.is_awake());
    }

    #[test]
    fn holding_l_r_and_select_wakes_and_shows_the_wake_text() {
        let mut state = SleepState::new();
        state.step(&held(&[GameButton::L, GameButton::R, GameButton::Select]));
        assert!(state.is_awake());
        assert_eq!(state.view().lines, vec![WAKE_TEXT.to_owned()]);
    }

    #[test]
    fn a_press_after_waking_dismisses_the_message() {
        let mut state = SleepState::new();
        state.step(&held(&[GameButton::L, GameButton::R, GameButton::Select]));
        assert_eq!(state.step(&held(&[])), SleepOutcome::Stay);
        assert_eq!(state.step(&pressed(GameButton::B)), SleepOutcome::Finished);
    }
}
