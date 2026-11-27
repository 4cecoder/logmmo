//! GBA-style button state with a short press history. Platform input (keyboard, gamepad) is mapped
//! to these bits by the game crate.

const PRESS_HISTORY_CAPACITY: usize = 64;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct PressEvent {
    mask: u16,
    frame: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum GameButton {
    A = 0,
    B = 1,
    Select = 2,
    Start = 3,
    Right = 4,
    Left = 5,
    Up = 6,
    Down = 7,
    R = 8,
    L = 9,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GameInput {
    current: u16,
    previous: u16,
    frame: u32,
    history: [PressEvent; PRESS_HISTORY_CAPACITY],
    history_cursor: usize,
    history_len: usize,
}

impl GameInput {
    pub fn from_current_bits(current: u16) -> Self {
        Self {
            current,
            ..Self::default()
        }
    }

    pub fn held(&self, button: GameButton) -> bool {
        self.current & button.mask() != 0
    }

    pub fn just_pressed(&self, button: GameButton) -> bool {
        let mask = button.mask();
        self.current & mask != 0 && self.previous & mask == 0
    }

    pub fn just_released(&self, button: GameButton) -> bool {
        let mask = button.mask();
        self.current & mask == 0 && self.previous & mask != 0
    }

    pub fn gba_current_bits(&self) -> u16 {
        self.current
    }

    pub fn gba_previous_bits(&self) -> u16 {
        self.previous
    }

    /// Advances one frame with the buttons now held, recording newly pressed buttons in the
    /// press history.
    pub fn advance(&mut self, current: u16) {
        self.frame = self.frame.wrapping_add(1);
        self.previous = self.current;
        self.current = current;

        let pressed = self.current & !self.previous;
        if pressed != 0 {
            let cursor = self.history_cursor;
            self.history[cursor] = PressEvent {
                mask: pressed,
                frame: self.frame,
            };
            self.history_cursor = (cursor + 1) % PRESS_HISTORY_CAPACITY;
            self.history_len = (self.history_len + 1).min(PRESS_HISTORY_CAPACITY);
        }
    }

    pub fn matches_recent_presses(
        &self,
        button_mask: u16,
        required_count: usize,
        within_frames: u32,
    ) -> bool {
        if self.current & !self.previous == 0 {
            return false;
        }
        if required_count == 0 {
            return true;
        }

        let mut remaining = required_count;
        let mut cursor = self.history_cursor;
        for _ in 0..self.history_len {
            cursor = (cursor + PRESS_HISTORY_CAPACITY - 1) % PRESS_HISTORY_CAPACITY;
            let event = self.history[cursor];
            if event.mask & button_mask != 0 {
                if self.frame.wrapping_sub(event.frame) > within_frames {
                    return false;
                }
                remaining -= 1;
                if remaining == 0 {
                    return true;
                }
            }
        }
        false
    }
}

impl Default for GameInput {
    fn default() -> Self {
        Self {
            current: 0,
            previous: 0,
            frame: 0,
            history: [PressEvent::default(); PRESS_HISTORY_CAPACITY],
            history_cursor: 0,
            history_len: 0,
        }
    }
}

impl GameButton {
    pub const fn mask(self) -> u16 {
        1 << self as u8
    }
}

#[cfg(test)]
mod tests {
    use super::{GameButton, GameInput};

    #[test]
    fn advance_tracks_presses_releases_and_history() {
        let mut input = GameInput::default();
        input.advance(GameButton::A.mask());
        assert!(input.just_pressed(GameButton::A));
        input.advance(GameButton::A.mask());
        assert!(input.held(GameButton::A) && !input.just_pressed(GameButton::A));
        input.advance(0);
        assert!(input.just_released(GameButton::A));
        input.advance(GameButton::A.mask());
        assert!(input.matches_recent_presses(GameButton::A.mask(), 2, 10));
        assert!(!input.matches_recent_presses(GameButton::A.mask(), 3, 10));
    }
}
