//! The Credits screen of Dragon Ball Z: Buu's Fury. The pause Options row `Credits` pushes it
//! (`0x08014AC8` code 0, confirmed): the scene object is made by `0x080335BC`, and its update is
//! `0x0803377C`. The scene is pages. Each page shows two string-table entries: the name (the
//! even id, large font) and the role lines (the odd id, small font, `\n` is a line break).
//!
//! The pages run from string 1355 `Webfoot Technologies, Inc.` in steps of two. String 1449 `***`
//! is the end of the list. A page is shown for 128 frames between a 16-frame fade in and a 16-frame
//! fade out, so one page takes 161 frames: the timer wraps from 0xA0 to zero in a frame of its own
//! (confirmed on the emulator from the timer's watch: the page changes 161 frames apart). The background is palette entry 0
//! (black). The fade is the BLDALPHA blend of the text layer over black, so the text is scaled by
//! `fade / 16`.
//!
//! A newly pressed A or B sets the leave flag. The flag makes the page change at the next page
//! boundary the last one, and the scene returns to the pause Options page after its fade out. A
//! held Down (`inferred`: the scene reads the held bit 0x80 of the key word) ends the hold at once.
//! The end of the list does the same as the leave flag. No music is started by the scene (the song
//! playing when the screen opens continues).

use crate::input::{GameButton, GameInput};

/// The first page's name (`Webfoot Technologies, Inc.`).
pub const FIRST_TEXT: u16 = 1355;
/// The string that ends the list (`***`).
pub const END_TEXT: u16 = 1449;
/// Timer value at the scene's start: the first page fades in from it.
pub const START_TIMER: u16 = 0x90;
/// Timer value where the page is held over (the page changes when the timer reaches it).
pub const HOLD_END: u16 = 0x80;
/// Timer value where the new page is drawn and the leave flag is read.
pub const DRAW_TIMER: u16 = 0x90;
/// Timer value where a page's fade in ends and the timer wraps to zero.
pub const CYCLE_END: u16 = 0xA0;
/// Timer value a held Down (or the leave flag) sets while the page is held.
pub const FAST_FORWARD_TIMER: u16 = 0x7F;
/// Sound effect played when the screen is left by A or B (bank entry 38, inferred from the
/// `sfx_play` argument `0x08319470` of the scene).
pub const LEAVE_SOUND: u32 = 38;
/// Full brightness of the text layer (`BLDALPHA` EVA).
pub const FADE_FULL: u8 = 16;

/// Whether the scene is still running after one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreditsOutcome {
    Continue,
    /// The scene returns to the pause Options page.
    Finished,
}

/// One frame's result: the outcome and the sound effect the frame played (a bank entry), if any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreditsStep {
    pub outcome: CreditsOutcome,
    pub sound: Option<u32>,
}

/// What the page shows: two string ids and the text layer's fade.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreditsView {
    /// The name (large font), a string id.
    pub name: u16,
    /// The role lines (small font), a string id. Empty entries draw nothing.
    pub role: u16,
    /// The `BLDALPHA` EVA of the text layer, 0 (black) to `FADE_FULL` (full brightness).
    pub fade: u8,
}

/// The scene's state, as the scene object keeps it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreditsState {
    timer: u16,
    /// The name of the next page to draw.
    index: u16,
    /// The name of the page on screen.
    shown: u16,
    leaving: bool,
    fade: u8,
}

impl Default for CreditsState {
    fn default() -> Self {
        Self::new()
    }
}

impl CreditsState {
    /// The state when the scene is pushed: the first page, with the timer at its start value.
    pub const fn new() -> Self {
        Self {
            timer: START_TIMER,
            index: FIRST_TEXT,
            shown: FIRST_TEXT,
            leaving: false,
            fade: 0,
        }
    }

    /// The page on screen: the name is the page's string and the role is the entry after it.
    pub const fn view(&self) -> CreditsView {
        CreditsView {
            name: self.shown,
            role: self.shown + 1,
            fade: self.fade,
        }
    }

    /// Whether the scene is leaving (A or B was pressed, or the list ended).
    pub const fn is_leaving(&self) -> bool {
        self.leaving
    }

    /// Advances one frame. The order follows `0x0803377C`: the leave check first, then the timer.
    pub fn step(&mut self, input: &GameInput) -> CreditsStep {
        let mut sound = None;
        if !self.leaving && (input.just_pressed(GameButton::A) || input.just_pressed(GameButton::B))
        {
            self.leaving = true;
            sound = Some(LEAVE_SOUND);
        }
        if self.timer == CYCLE_END {
            self.timer = 0;
            return CreditsStep {
                outcome: CreditsOutcome::Continue,
                sound,
            };
        }
        self.timer += 1;
        if self.timer < HOLD_END {
            if self.leaving || input.held(GameButton::Down) {
                self.timer = FAST_FORWARD_TIMER;
            }
            return CreditsStep {
                outcome: CreditsOutcome::Continue,
                sound,
            };
        }
        if self.timer == HOLD_END {
            self.index += 2;
            if self.index >= END_TEXT {
                self.leaving = true;
                self.index = FIRST_TEXT;
            }
        } else if self.timer <= DRAW_TIMER {
            self.fade = (DRAW_TIMER - self.timer) as u8;
            if self.timer == DRAW_TIMER {
                if self.leaving {
                    return CreditsStep {
                        outcome: CreditsOutcome::Finished,
                        sound,
                    };
                }
                self.shown = self.index;
            }
        } else if self.timer <= CYCLE_END {
            self.fade = (self.timer - DRAW_TIMER) as u8;
        }
        CreditsStep {
            outcome: CreditsOutcome::Continue,
            sound,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CreditsOutcome, CreditsState, FADE_FULL, FAST_FORWARD_TIMER, FIRST_TEXT, LEAVE_SOUND,
    };
    use crate::input::{GameButton, GameInput};

    fn idle() -> GameInput {
        GameInput::from_current_bits(0)
    }

    fn press(button: GameButton) -> GameInput {
        let mut input = GameInput::from_current_bits(0);
        input.advance(button.mask());
        input
    }

    /// Steps `frames` frames with the same input and returns the view after each frame.
    fn run(state: &mut CreditsState, input: &GameInput, frames: u32) -> Vec<(u16, u8)> {
        (0..frames)
            .map(|_| {
                state.step(input);
                let view = state.view();
                (view.name, view.fade)
            })
            .collect()
    }

    #[test]
    fn the_first_page_is_webfoot_and_the_role_is_empty() {
        let view = CreditsState::new().view();
        assert_eq!(view.name, FIRST_TEXT);
        assert_eq!(view.role, FIRST_TEXT + 1);
        assert_eq!(view.fade, 0);
    }

    #[test]
    fn the_first_page_fades_in_over_sixteen_frames_then_holds() {
        let mut state = CreditsState::new();
        let trace = run(&mut state, &idle(), 16);
        assert_eq!(trace.first(), Some(&(FIRST_TEXT, 1)));
        assert_eq!(trace.last(), Some(&(FIRST_TEXT, FADE_FULL)));
    }

    #[test]
    fn a_page_changes_after_a_hundred_and_sixty_one_frames() {
        let mut state = CreditsState::new();
        let trace = run(&mut state, &idle(), 170);
        let first_change = trace.iter().position(|(name, _)| *name != FIRST_TEXT);
        assert_eq!(
            first_change,
            Some(160),
            "the 161st frame draws the next page"
        );
        assert_eq!(trace[159], (FIRST_TEXT, 1));
        assert_eq!(trace[160], (FIRST_TEXT + 2, 0));
    }

    #[test]
    fn the_page_fades_out_for_fifteen_frames_before_it_changes() {
        let mut state = CreditsState::new();
        let trace = run(&mut state, &idle(), 170);
        let fade_out: Vec<u8> = trace[145..160].iter().map(|(_, fade)| *fade).collect();
        assert_eq!(
            fade_out,
            vec![15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1]
        );
        assert!(trace[145..160].iter().all(|(name, _)| *name == FIRST_TEXT));
    }

    #[test]
    fn a_press_leaves_at_the_next_page_boundary() {
        let mut state = CreditsState::new();
        run(&mut state, &idle(), 20);
        let step = state.step(&press(GameButton::A));
        assert_eq!(step.sound, Some(LEAVE_SOUND));
        assert_eq!(step.outcome, CreditsOutcome::Continue);
        let mut finished_at = None;
        for frame in 0..200 {
            if state.step(&idle()).outcome == CreditsOutcome::Finished {
                finished_at = Some(frame);
                break;
            }
        }
        let finished_at = finished_at.expect("the scene finishes");
        assert!(
            finished_at < 40,
            "the scene leaves within one fade: {finished_at}"
        );
    }

    #[test]
    fn b_leaves_the_same_way_as_a() {
        let mut state = CreditsState::new();
        let step = state.step(&press(GameButton::B));
        assert_eq!(step.sound, Some(LEAVE_SOUND));
        assert!(state.is_leaving());
    }

    #[test]
    fn a_leave_press_plays_once() {
        let mut state = CreditsState::new();
        assert!(state.step(&press(GameButton::A)).sound.is_some());
        assert_eq!(state.step(&press(GameButton::A)).sound, None);
    }

    #[test]
    fn a_held_down_ends_the_hold_on_the_next_frame() {
        let mut state = CreditsState::new();
        run(&mut state, &idle(), 20);
        let down = GameInput::from_current_bits(GameButton::Down.mask());
        state.step(&down);
        assert_eq!(state.timer, FAST_FORWARD_TIMER);
    }

    #[test]
    fn the_list_ends_after_the_last_page_and_returns() {
        let mut state = CreditsState::new();
        let mut finished = false;
        for _ in 0..(160 * 60) {
            if state.step(&idle()).outcome == CreditsOutcome::Finished {
                finished = true;
                break;
            }
        }
        assert!(finished, "the list runs out and the scene finishes");
    }

    #[test]
    fn the_last_page_shows_the_last_names() {
        let mut state = CreditsState::new();
        let mut names = Vec::new();
        for _ in 0..(160 * 60) {
            let step = state.step(&idle());
            let view = state.view();
            if names.last() != Some(&view.name) {
                names.push(view.name);
            }
            if step.outcome == CreditsOutcome::Finished {
                break;
            }
        }
        assert_eq!(names.first(), Some(&FIRST_TEXT));
        assert_eq!(names.last(), Some(&1447));
        assert_eq!(names.len(), 47);
        assert!(names.windows(2).all(|pair| pair[1] == pair[0] + 2));
    }
}
