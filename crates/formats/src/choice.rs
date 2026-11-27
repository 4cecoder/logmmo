//! The kind 3 choice menu of a sequence record: its prompt lines, its `-` items, the cursor, and the
//! item the player selects. Decoded in `docs/re/shops.md` from the record handler `0x08012464`, the
//! menu builder `0x08030C16` and the cursor position `0x08030FB8`.
//!
//! The selected item index is written to IWRAM `0x03002A60` (`script_vm` accessor 24): the builder
//! sets it to 0 when the menu opens (confirmed), the cursor position is computed from it
//! (confirmed), and the bytecode that follows the record reads it back with accessor 24 (confirmed
//! for package 28). `SequenceScripts` keeps that word in step with `ChoiceMenu::selected`.
//!
//! The button mapping is inferred: Up and Down move the cursor one item (clamped at the ends, open
//! whether the original wraps), A selects. B is not bound: the original's cancel is open.

use crate::input::{GameButton, GameInput};
use crate::menus::SoundEffect;

/// The newline unit that separates the lines of a record's text.
const NEWLINE: u16 = 0x0A;
/// The colour control unit (`0x08`) and its argument, which the builder skips before a line.
const COLOUR: u16 = 0x08;
/// A line that starts with this unit is an item (`-Buy`).
const ITEM_MARK: u16 = b'-' as u16;
const SPACE: u16 = b' ' as u16;

/// One line of the menu's text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChoiceLine {
    /// A prompt line, or a blank line (empty units).
    Text(Vec<u16>),
    /// An item the player can select, with the mark and the spaces after it removed.
    Item(Vec<u16>),
}

/// What one frame of input did to the menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoiceOutcome {
    /// The menu is still open.
    Stay,
    /// The player selected the item at this index (0 for the first item).
    Selected(usize),
}

/// The outcome of one frame and the sound it plays (`SoundEffect::Move` when the cursor moves,
/// `SoundEffect::Confirm` on a selection; the bank entries are the menu sounds in `menus.rs`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChoiceStep {
    pub outcome: ChoiceOutcome,
    pub sound: Option<SoundEffect>,
}

impl ChoiceStep {
    const fn stay() -> Self {
        Self {
            outcome: ChoiceOutcome::Stay,
            sound: None,
        }
    }
}

/// Value written to IWRAM `0x03002A60` (`script_vm` accessor 24) when a cancelable dialogue
/// choice box is dismissed with B (`FUN_0800AE74` at `0x0800B0A0`, `FUN_0800B32C` at `0x0800B520`).
pub const CHOICE_CANCELLED_WORD: i32 = -1;

/// Outcome of one frame of input on a cancelable choice prompt (matching `FUN_0800AE74`,
/// where A writes the selected item index to `0x03002A60` and B writes `-1`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoiceReply {
    /// The menu is still open.
    Stay,
    /// The player selected the item at this index (0 for the first item).
    Selected(usize),
    /// The player pressed B to cancel (`0x03002A60 = -1`).
    Cancelled,
}

impl ChoiceReply {
    /// Returns the `i32` written to IWRAM `0x03002A60` (`script_vm` accessor 24),
    /// or `None` while the choice menu remains open.
    #[must_use]
    pub const fn choice_word(self) -> Option<i32> {
        match self {
            Self::Stay => None,
            Self::Selected(index) => Some(index as i32),
            Self::Cancelled => Some(CHOICE_CANCELLED_WORD),
        }
    }
}

/// Outcome and sound for one frame of a cancelable choice prompt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChoiceReplyStep {
    pub reply: ChoiceReply,
    pub sound: Option<SoundEffect>,
}

impl ChoiceReplyStep {
    const fn stay() -> Self {
        Self {
            reply: ChoiceReply::Stay,
            sound: None,
        }
    }
}

/// An open choice menu. `new` takes the record's lines (the text split at its newline units).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceMenu {
    lines: Vec<ChoiceLine>,
    item_count: usize,
    selected: usize,
}

impl ChoiceMenu {
    /// Builds the menu from the record's lines. The cursor starts on the first item.
    #[must_use]
    pub fn new(lines: &[Vec<u16>]) -> Self {
        let lines: Vec<ChoiceLine> = lines.iter().map(|line| parse_line(line)).collect();
        let item_count = lines
            .iter()
            .filter(|line| matches!(line, ChoiceLine::Item(_)))
            .count();
        Self {
            lines,
            item_count,
            selected: 0,
        }
    }

    /// The lines in order: prompt and blank lines, and the items.
    #[must_use]
    pub fn lines(&self) -> &[ChoiceLine] {
        &self.lines
    }

    /// The index of the item under the cursor (0 for the first item).
    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    /// How many items the menu has.
    #[must_use]
    pub const fn item_count(&self) -> usize {
        self.item_count
    }

    /// Reads one frame of input. Up and Down move the cursor and play the move sound; A selects
    /// the item under the cursor. A menu with no items cannot be answered and ignores input.
    pub fn step(&mut self, input: &GameInput) -> ChoiceStep {
        if self.item_count == 0 {
            return ChoiceStep::stay();
        }
        let last = self.item_count - 1;
        if (input.just_pressed(GameButton::Up) || input.just_pressed(GameButton::Left))
            && self.selected > 0
        {
            self.selected -= 1;
            return ChoiceStep {
                outcome: ChoiceOutcome::Stay,
                sound: Some(SoundEffect::Move),
            };
        }
        if (input.just_pressed(GameButton::Down) || input.just_pressed(GameButton::Right))
            && self.selected < last
        {
            self.selected += 1;
            return ChoiceStep {
                outcome: ChoiceOutcome::Stay,
                sound: Some(SoundEffect::Move),
            };
        }
        if input.just_pressed(GameButton::A) {
            return ChoiceStep {
                outcome: ChoiceOutcome::Selected(self.selected),
                sound: Some(SoundEffect::Confirm),
            };
        }
        ChoiceStep::stay()
    }

    /// Reads one frame of input for a cancelable dialogue choice prompt (`FUN_0800AE74`):
    /// Up and Down move the cursor, A selects the current item (`0x03002A60 = selected`),
    /// and B cancels (`0x03002A60 = -1`).
    pub fn step_cancelable(&mut self, input: &GameInput) -> ChoiceReplyStep {
        if self.item_count == 0 {
            return ChoiceReplyStep::stay();
        }
        if input.just_pressed(GameButton::B) {
            return ChoiceReplyStep {
                reply: ChoiceReply::Cancelled,
                sound: Some(SoundEffect::Confirm),
            };
        }
        let step = self.step(input);
        let reply = match step.outcome {
            ChoiceOutcome::Stay => ChoiceReply::Stay,
            ChoiceOutcome::Selected(index) => ChoiceReply::Selected(index),
        };
        ChoiceReplyStep {
            reply,
            sound: step.sound,
        }
    }
}

/// Classifies one line: after any colour pairs and leading spaces, a `-` starts an item (the mark
/// and the spaces after it are dropped), anything else is text.
fn parse_line(line: &[u16]) -> ChoiceLine {
    let mut rest = line;
    loop {
        if let [COLOUR, _, tail @ ..] = rest {
            rest = tail;
        } else if let [SPACE, tail @ ..] = rest {
            rest = tail;
        } else {
            break;
        }
    }
    match rest.split_first() {
        Some((&ITEM_MARK, tail)) => {
            let start = tail.iter().take_while(|&&unit| unit == SPACE).count();
            ChoiceLine::Item(tail[start..].to_vec())
        }
        _ => ChoiceLine::Text(line.to_vec()),
    }
}

/// Splits a record's units at its newline units. Each newline ends one line, so the lines are the
/// pieces between them (a blank line is an empty piece).
#[must_use]
pub fn split_lines(units: &[u16]) -> Vec<Vec<u16>> {
    units
        .split(|&unit| unit == NEWLINE)
        .map(<[u16]>::to_vec)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn menu(text: &str) -> ChoiceMenu {
        ChoiceMenu::new(&split_lines(&units(text)))
    }

    fn press(button: GameButton) -> [GameInput; 2] {
        let mut first = GameInput::from_current_bits(0);
        first.advance(button.mask());
        let mut release = first;
        release.advance(0);
        [first, release]
    }

    /// Runs one press of `button` and returns the step it produced on the press frame.
    fn tap(menu: &mut ChoiceMenu, button: GameButton) -> ChoiceStep {
        let [pressed, released] = press(button);
        let step = menu.step(&pressed);
        assert_eq!(menu.step(&released).outcome, ChoiceOutcome::Stay);
        step
    }

    #[test]
    fn items_are_the_dashed_lines_and_the_rest_is_prompt() {
        let menu = menu("Welcome to the shop?\n\n-Buy\n-Sell\n\n-End");
        assert_eq!(menu.item_count(), 3);
        assert_eq!(
            menu.lines(),
            &[
                ChoiceLine::Text(units("Welcome to the shop?")),
                ChoiceLine::Text(Vec::new()),
                ChoiceLine::Item(units("Buy")),
                ChoiceLine::Item(units("Sell")),
                ChoiceLine::Text(Vec::new()),
                ChoiceLine::Item(units("End")),
            ]
        );
    }

    #[test]
    fn a_colour_pair_and_spaces_before_the_mark_are_skipped() {
        let mut line = vec![COLOUR, 3];
        line.extend(units("- Items"));
        assert_eq!(parse_line(&line), ChoiceLine::Item(units("Items")));
    }

    #[test]
    fn the_cursor_moves_one_item_and_clamps_at_both_ends() {
        let mut menu = menu("Pick\n-A\n-B\n-C");
        assert_eq!(menu.selected(), 0);
        assert_eq!(
            tap(&mut menu, GameButton::Up).sound,
            None,
            "already at the top"
        );
        assert_eq!(menu.selected(), 0);
        assert_eq!(
            tap(&mut menu, GameButton::Down).sound,
            Some(SoundEffect::Move)
        );
        tap(&mut menu, GameButton::Down);
        tap(&mut menu, GameButton::Down);
        assert_eq!(menu.selected(), 2, "clamped at the last item");
        tap(&mut menu, GameButton::Up);
        assert_eq!(menu.selected(), 1);
    }

    #[test]
    fn a_selects_the_item_under_the_cursor() {
        let mut menu = menu("Pick\n-A\n-B\n-C");
        tap(&mut menu, GameButton::Down);
        let step = tap(&mut menu, GameButton::A);
        assert_eq!(step.outcome, ChoiceOutcome::Selected(1));
        assert_eq!(step.sound, Some(SoundEffect::Confirm));
    }

    #[test]
    fn b_is_not_bound_so_the_menu_stays_open() {
        let mut menu = menu("Pick\n-A\n-B");
        let step = tap(&mut menu, GameButton::B);
        assert_eq!(step, ChoiceStep::stay());
    }

    #[test]
    fn a_menu_without_items_ignores_input() {
        let mut menu = menu("Nothing to choose");
        assert_eq!(menu.item_count(), 0);
        assert_eq!(tap(&mut menu, GameButton::A), ChoiceStep::stay());
    }

    #[test]
    fn step_cancelable_maps_b_to_cancelled_word_minus_one() {
        let mut menu = menu("Save Circle\n-Save\n-Switch Characters");
        let [b_pressed, released] = press(GameButton::B);
        assert_eq!(menu.step_cancelable(&released), ChoiceReplyStep::stay());

        let cancel = menu.step_cancelable(&b_pressed);
        assert_eq!(cancel.reply, ChoiceReply::Cancelled);
        assert_eq!(cancel.reply.choice_word(), Some(CHOICE_CANCELLED_WORD));
        assert_eq!(cancel.sound, Some(SoundEffect::Confirm));
    }

    #[test]
    fn step_cancelable_selects_item_and_writes_index_word() {
        let mut menu = menu("Save Circle\n-Save\n-Switch Characters");
        let [down, _] = press(GameButton::Down);
        let moved = menu.step_cancelable(&down);
        assert_eq!(moved.reply, ChoiceReply::Stay);
        assert_eq!(moved.reply.choice_word(), None);
        assert_eq!(moved.sound, Some(SoundEffect::Move));

        let [a, _] = press(GameButton::A);
        let selected = menu.step_cancelable(&a);
        assert_eq!(selected.reply, ChoiceReply::Selected(1));
        assert_eq!(selected.reply.choice_word(), Some(1));
        assert_eq!(selected.sound, Some(SoundEffect::Confirm));
    }
}
