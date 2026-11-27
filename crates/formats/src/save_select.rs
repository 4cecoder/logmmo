//! Save select screen of Dragon Ball Z: Buu's Fury, "Select Game" (GBA scene class `0x0804947C`,
//! built by the Start submenu's code 0 at `0x0801E578` with `FUN_08005460(obj, 9, 10, 1)`).
//!
//! The screen lists the three progress slots, two rows at a time, with one cursor. Confirm starts a
//! new game in an empty slot and continues a used one. Select toggles delete mode, where confirm
//! asks first and then clears the slot. B goes back to the Start submenu.
//!
//! `SaveSelect::new` reads the slot summaries from the save image (`save_slot_read` 0x080048A0
//! through `save::read_slot`). `SaveSelect::step` advances one frame with a `GameInput` and returns
//! the outcome and the sound to play. `SaveSelect::view` describes what to draw; the caller owns the
//! font and the renderer. Nothing here depends on Bevy.
//!
//! Sources: enter `0x08005A5A`; event handler `0x08005ABE` (codes 0..3, 6, 7; codes 4 and 5 do
//! nothing); per-frame Left and Right `0x08005E3B`; redraw `0x08005632`; slot widget rows
//! `0x08005578`; slot summary loader `0x08004BC0` and its table builder `0x08004D38`; save point
//! neighbour search `0x08004C8C` (previous) and `0x08004CE0` (next); slot clear `0x08004DD8` and
//! `0x08004A3A`; delete confirm scene `0x08049CEC`; time formatting `0x080530CC`, `0x08053140`.
//!
//! Items marked "assumed" below were not decoded. They are also listed in `docs/re/gameplay-scenes.md`.

use crate::game_state::{Position, SavePoint as StateSavePoint};
use crate::input::{GameButton, GameInput};
use crate::save::{SLOT_PAYLOAD_SIZE, SaveError, read_slot, write_slot};

/// Progress slots on the screen. `FUN_08004D38` builds three records (`i < 3`), and the cursor
/// range is 0..=2 (`0x08005ABE` cases 2 and 3).
pub const SLOT_COUNT: usize = 3;
/// Rows drawn at once. `FUN_08005632` draws the records at `+0x128` and `+0x128 + 1`.
pub const VISIBLE_ROWS: usize = 2;
/// Save points per slot: the nine 0x68-byte entries of the game state (`0x4F8 + i * 0x68`).
pub const SAVE_POINT_COUNT: usize = 9;

/// Sound bank: `sfx_play` takes the entry address, and the index is `(address - base) / stride`.
const SFX_BANK_BASE: u32 = 0x0831_92A8;
const SFX_BANK_STRIDE: u32 = 12;

/// Title text ids. `0x08006718` draws `+0x114`, which is 9 normally and 11 in delete mode
/// (`0x08005ABE` cases 6 and 7 write 11 and 9).
const TITLE_SELECT: u16 = 9;
const TITLE_DELETE: u16 = 11;
/// Text drawn for an empty slot (`0x08005578` uses `+0x118`, set to 10 by the constructor).
const EMPTY_SLOT_LABEL: u16 = 10;
/// Save mode (accessor 140 calls `FUN_08005460(obj, 7, 0xD, 0)`): title text 7 (select mode uses 9)
/// and empty-slot label 13 (select mode uses 10). The strings are not decoded (`assets/text/strings.txt`).
const TITLE_SAVE: u16 = 7;
const EMPTY_SLOT_LABEL_SAVE: u16 = 13;

/// Result the save scene passes to `scene_return` (`FUN_0803D876`), which the script sees as
/// `result - 1` (accessor 140). Cancel passes 1: `0x08005948` case 1 has the literal 1 (confirmed).
/// A completed save is INFERRED to pass another value: the confirm choice callback `0x0803A5F4` was
/// not decoded. Block 11 and block 12 branch on nonzero, so any value other than 1 takes the save path.
pub const SAVE_MENU_CANCEL_RESULT: i32 = 1;
pub const SAVE_MENU_SAVED_RESULT: i32 = 2;

/// Title position and colour (`0x08006718`: x 0x78, y 0x10, colour 5).
const TITLE_X: i32 = 0x78;
const TITLE_Y: i32 = 0x10;
const TITLE_COLOR: u8 = 5;
/// Top of each visible row on the page surface (`0x08005578` arguments 0x20 and 0x54).
const ROW_Y: [i32; VISIBLE_ROWS] = [0x20, 0x54];
/// Slot number: x 16, y row + 8 (`0x08005578`).
const NUMBER_X: i32 = 0x10;
const NUMBER_DY: i32 = 0x08;
/// Detail column: x 100. The label (empty) is at row + 14 and the play time at row + 40.
const DETAIL_X: i32 = 0x64;
const LABEL_DY: i32 = 0x0E;
const TIME_DY: i32 = 0x28;
/// Text colours. Unselected rows use 2. The selected row uses 6, or 3 in delete mode (the byte at
/// scene `+0x124`, written by `0x08005ABE` cases 6 and 7 and the constructor).
const COLOR_IDLE: u8 = 2;
const COLOR_SELECTED: u8 = 6;
const COLOR_SELECTED_DELETE: u8 = 3;

/// Slot payload offsets (`docs/re/save.md`, progress slot layout).
const STATE_KEY_OFFSET: usize = 0;
const STATE_FLAGS_OFFSET: usize = 1;
/// Bit 0 of state byte 1: the slot holds a game (`0x08004BC0`).
const FLAG_USED: u8 = 0x01;
/// Bit 3 of state byte 1: save points other than the current one can be selected (`0x08004BC0`).
const FLAG_POINT_SELECT: u8 = 0x08;
/// State word `+0x4D0`, shown as minutes and seconds (see `play_time`).
const PLAY_TIME_OFFSET: usize = 0x4D0;
/// `0x080530CC` reduces the value modulo 3600 (verified against the multiply constants).
const PLAY_TIME_MODULUS: i32 = 3600;
/// Save point entries: byte 0 bit 0 means unlocked, bit 1 means selectable with bit 3 set.
const POINTS_OFFSET: usize = 0x4F8;
const POINT_STRIDE: usize = 0x68;
const POINT_UNLOCKED: u8 = 0x01;
const POINT_SELECTABLE: u8 = 0x02;

/// Widget positions from the enter (`0x08005740`): the up arrow at (212, 30), the down arrow at
/// (212, 116). The sprites themselves were not decoded.
const UP_ARROW_VISIBLE_FROM_CURSOR: usize = 1;
const DOWN_ARROW_HIDDEN_AT_CURSOR: usize = SLOT_COUNT - 1;

/// Blank slot image written by delete. ASSUMED: the original writes `save_state_init`'s state
/// (entries set up from a table at `0x08013610`, not decoded). Here every byte is zero, so the slot
/// has byte 1 bit 0 clear, which is what the screen reads as empty.
const BLANK_PAYLOAD: [u8; SLOT_PAYLOAD_SIZE] = [0; SLOT_PAYLOAD_SIZE];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveSelectSound {
    /// Select on any slot (`0x08005ABE` case 0): bank entry 41.
    Select,
    /// Cursor moved (`0x08005ABE` cases 2 and 3): bank entry 39. Only when the cursor moves.
    Move,
    /// Back (case 1) and delete mode on or off (cases 6 and 7): bank entry 40.
    Confirm,
}

impl SaveSelectSound {
    pub const fn bank_address(self) -> u32 {
        match self {
            Self::Select => 0x0831_9494,
            Self::Move => 0x0831_947C,
            Self::Confirm => 0x0831_9488,
        }
    }

    pub const fn bank_index(self) -> u32 {
        (self.bank_address() - SFX_BANK_BASE) / SFX_BANK_STRIDE
    }
}

/// What a save writes, as the save scene captured it when accessor 140 ran. `position` is the
/// player's position (`obj+0x118`, `obj+0x11C`), read by accessor 140 from the object at
/// `0x03001C34` (`+0x1A0`, `+0x1A4`, shifted right by 8; source confirmed, meaning inferred).
/// `point_select` is `v != 0` for the argument `v` that accessor 140 pops (confirmed).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveRequest {
    pub position: Position,
    pub point_select: bool,
}

impl SaveRequest {
    /// The save point `FUN_08004962` would write for `slot`.
    pub fn save_point(&self, slot: usize) -> StateSavePoint {
        StateSavePoint {
            slot,
            position: self.position,
            point_select: self.point_select,
        }
    }
}

/// The scene result code for an outcome (see `SAVE_MENU_CANCEL_RESULT`). `None` while the
/// screen is still open.
pub fn save_menu_result_code(outcome: SaveSelectOutcome) -> Option<i32> {
    match outcome {
        SaveSelectOutcome::Stay
        | SaveSelectOutcome::NewGame { .. }
        | SaveSelectOutcome::Continue { .. }
        | SaveSelectOutcome::Back => None,
        SaveSelectOutcome::Save { .. } => Some(SAVE_MENU_SAVED_RESULT),
        SaveSelectOutcome::Cancel => Some(SAVE_MENU_CANCEL_RESULT),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveSelectOutcome {
    /// Stay on this screen.
    Stay,
    /// Save mode: the player confirmed a slot. The caller writes `SaveRequest::save_point(slot)`
    /// through `GameState::commit_save_menu`.
    Save { slot: usize },
    /// Save mode: B, the scene returns 1 (`0x08005948` case 1).
    Cancel,
    /// Start a new game in an empty slot (`0x08005ABE` case 0 when the slot is empty).
    NewGame { slot: usize },
    /// Continue the game in a used slot (case 0 when the slot is used). The caller reads the
    /// spawn key from `SaveSelect::spawn_key`.
    Continue { slot: usize },
    /// Back to the Start submenu `0x08049B00` (case 1).
    Back,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveSelectStep {
    pub outcome: SaveSelectOutcome,
    pub sound: Option<SaveSelectSound>,
    /// Slot cleared this frame by a confirmed delete. The caller must write the save image to
    /// storage. The image passed to `step` already holds the cleared slot.
    pub deleted: Option<usize>,
}

impl SaveSelectStep {
    const fn stay() -> Self {
        Self {
            outcome: SaveSelectOutcome::Stay,
            sound: None,
            deleted: None,
        }
    }
}

/// One save point of a slot (`FUN_08004BC0` builds the list). `index` is the entry number, which
/// is the value Left and Right move between.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SavePoint {
    pub index: u8,
    pub selectable: bool,
}

/// Summary of one slot, read once when the screen is made (`FUN_08004BC0`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SlotRecord {
    used: bool,
    key: u8,
    play_time: i32,
    points: Vec<SavePoint>,
}

impl SlotRecord {
    fn from_payload(payload: &[u8; SLOT_PAYLOAD_SIZE]) -> Self {
        let used = payload[STATE_FLAGS_OFFSET] & FLAG_USED != 0;
        if !used {
            return Self::default();
        }
        let key = payload[STATE_KEY_OFFSET];
        let gate = payload[STATE_FLAGS_OFFSET] & FLAG_POINT_SELECT != 0;
        let points = (0..SAVE_POINT_COUNT)
            .filter_map(|index| {
                let flags = payload[POINTS_OFFSET + index * POINT_STRIDE];
                let index = u8::try_from(index).ok()?;
                let current = index == key;
                if !current && flags & POINT_UNLOCKED == 0 {
                    return None;
                }
                let selectable = current || (gate && flags & POINT_SELECTABLE != 0);
                Some(SavePoint { index, selectable })
            })
            .collect();
        Self {
            used,
            key,
            play_time: play_time_from(payload),
            points,
        }
    }

    pub fn used(&self) -> bool {
        self.used
    }

    /// Current save point of the slot. Starts at the stored key and changes with Left and Right.
    /// Continue copies it into the state's byte 0 (`0x08005ABE` case 0).
    pub fn key(&self) -> u8 {
        self.key
    }

    /// State word `+0x4D0` reduced modulo 3600, as the screen shows it (`0x080530CC`). Its meaning
    /// is not confirmed.
    pub fn play_time(&self) -> i32 {
        self.play_time
    }

    pub fn points(&self) -> &[SavePoint] {
        &self.points
    }

    /// Moves the key to the nearest selectable point before or after it (`0x08004C8C` for
    /// previous, `0x08004CE0` for next). Returns false when there is none, or when the slot is
    /// empty (the original's vt[10] checks the used flag first).
    fn move_key(&mut self, forward: bool) -> bool {
        if !self.used {
            return false;
        }
        let Some(position) = self.points.iter().position(|point| point.index == self.key) else {
            return false;
        };
        let target = if forward {
            self.points[position + 1..]
                .iter()
                .find(|point| point.selectable)
        } else {
            self.points[..position]
                .iter()
                .rev()
                .find(|point| point.selectable)
        };
        match target {
            Some(point) => {
                self.key = point.index;
                true
            }
            None => false,
        }
    }
}

fn play_time_from(payload: &[u8; SLOT_PAYLOAD_SIZE]) -> i32 {
    let bytes = [
        payload[PLAY_TIME_OFFSET],
        payload[PLAY_TIME_OFFSET + 1],
        payload[PLAY_TIME_OFFSET + 2],
        payload[PLAY_TIME_OFFSET + 3],
    ];
    // Signed modulo, as the original's signed multiply sequence computes it.
    i32::from_le_bytes(bytes) % PLAY_TIME_MODULUS
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineContent {
    /// A number (the slot number, 1..=3).
    Number(usize),
    /// A text id (`0x080056FC` table, the same ids as `assets/text/strings.txt`).
    Text(u16),
    /// `FUN_0803DC96` with format `%d:%02d`: minutes and seconds of `SlotRecord::play_time`.
    PlayTime { minutes: i32, seconds: i32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DrawLine {
    pub content: LineContent,
    pub x: i32,
    pub y: i32,
    pub color: u8,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlotRow {
    pub slot: usize,
    pub selected: bool,
    pub lines: Vec<DrawLine>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaveSelectView {
    pub title: DrawLine,
    pub rows: Vec<SlotRow>,
    pub up_arrow: bool,
    pub down_arrow: bool,
    /// Slot whose delete confirmation is open, if any. The confirm text was not identified.
    pub confirm_delete: Option<usize>,
    /// Slot whose save confirmation is open (save mode only).
    pub confirm_save: Option<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Select,
    Back,
    Up,
    Down,
    ToggleDelete,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaveSelect {
    slots: [SlotRecord; SLOT_COUNT],
    cursor: usize,
    /// First visible slot (`+0x128`). The window is kept so the cursor is always visible.
    top: usize,
    delete_mode: bool,
    confirming: Option<usize>,
    /// Save mode when set (accessor 140). `None` is the Select Game screen.
    save_request: Option<SaveRequest>,
    confirm_save: Option<usize>,
}

impl SaveSelect {
    /// Builds the screen from a save image. Each slot is read with `read_slot`. A slot whose
    /// checksum fails reads as empty, as `FUN_080048A0` falls back to a fresh state.
    pub fn new(save: &[u8]) -> Result<Self, SaveError> {
        let mut slots: [SlotRecord; SLOT_COUNT] = Default::default();
        for (slot, record) in slots.iter_mut().enumerate() {
            *record = match read_slot(save, slot)? {
                Some(payload) => SlotRecord::from_payload(&payload),
                None => SlotRecord::default(),
            };
        }
        Ok(Self {
            slots,
            cursor: 0,
            top: 0,
            delete_mode: false,
            confirming: None,
            save_request: None,
            confirm_save: None,
        })
    }

    /// Builds the save mode screen (accessor 140, `FUN_08005460(obj, 7, 0xD, 0)` plus the
    /// handler `0x08005948`). The cursor starts at `current_slot`, the word at IWRAM `0x03001910`
    /// that accessor 140 copies to `+0x10C` (source confirmed). Values above 2 are clamped
    /// (INFERRED guard; the original does not check them here).
    pub fn new_save_mode(
        save: &[u8],
        current_slot: usize,
        request: SaveRequest,
    ) -> Result<Self, SaveError> {
        let mut screen = Self::new(save)?;
        screen.cursor = current_slot.min(SLOT_COUNT - 1);
        screen.save_request = Some(request);
        screen.scroll();
        Ok(screen)
    }

    pub fn save_request(&self) -> Option<SaveRequest> {
        self.save_request
    }

    pub fn confirming_save(&self) -> Option<usize> {
        self.confirm_save
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn top(&self) -> usize {
        self.top
    }

    pub fn delete_mode(&self) -> bool {
        self.delete_mode
    }

    pub fn confirming_delete(&self) -> Option<usize> {
        self.confirming
    }

    pub fn slot(&self, slot: usize) -> Option<&SlotRecord> {
        self.slots.get(slot)
    }

    /// Spawn key for a slot: the value Continue writes into the state (`record + 0x7C`).
    pub fn spawn_key(&self, slot: usize) -> Option<u8> {
        self.slots
            .get(slot)
            .filter(|record| record.used)
            .map(SlotRecord::key)
    }

    /// Advances one frame. Left and Right move the save point of the cursor slot (no sound, as in
    /// the original's vt[10]). Then at most one event is taken, checked in the order A, B, Up, Down,
    /// Select.
    ///
    /// ASSUMED: the button-to-event-code mapping. The original's parent passes event codes 0 to 3,
    /// 6 and 7, and the mapping from buttons was not decoded. Here A is code 0, B is code 1, Up is 2,
    /// Down is 3 and Select is 6. Code 7 has no button, though it does the same as code 6.
    ///
    /// While a delete confirmation is open, only A (yes) and B (no) are read. A is result 2 of the
    /// confirm scene `0x08049CEC`, which is the only result the original's handler tests.
    pub fn step(
        &mut self,
        input: &GameInput,
        save: &mut [u8],
    ) -> Result<SaveSelectStep, SaveError> {
        if self.save_request.is_some() {
            return Ok(self.step_save(input));
        }
        if let Some(slot) = self.confirming {
            return self.step_confirm(input, save, slot);
        }

        if input.just_pressed(GameButton::Left) {
            self.move_point(false);
        } else if input.just_pressed(GameButton::Right) {
            self.move_point(true);
        }

        let event = if input.just_pressed(GameButton::A) {
            Some(Event::Select)
        } else if input.just_pressed(GameButton::B) {
            Some(Event::Back)
        } else if input.just_pressed(GameButton::Up) {
            Some(Event::Up)
        } else if input.just_pressed(GameButton::Down) {
            Some(Event::Down)
        } else if input.just_pressed(GameButton::Select) {
            Some(Event::ToggleDelete)
        } else {
            None
        };

        let mut step = SaveSelectStep::stay();
        match event {
            None => {}
            Some(Event::Select) => {
                step.sound = Some(SaveSelectSound::Select);
                let slot = self.cursor;
                let used = self.slots.get(slot).is_some_and(|record| record.used);
                if !self.delete_mode {
                    step.outcome = if used {
                        SaveSelectOutcome::Continue { slot }
                    } else {
                        SaveSelectOutcome::NewGame { slot }
                    };
                } else if used {
                    self.confirming = Some(slot);
                }
            }
            Some(Event::Back) => {
                step.sound = Some(SaveSelectSound::Confirm);
                step.outcome = SaveSelectOutcome::Back;
            }
            Some(Event::Up) => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    step.sound = Some(SaveSelectSound::Move);
                }
            }
            Some(Event::Down) => {
                if self.cursor < SLOT_COUNT - 1 {
                    self.cursor += 1;
                    step.sound = Some(SaveSelectSound::Move);
                }
            }
            Some(Event::ToggleDelete) => {
                self.delete_mode = !self.delete_mode;
                step.sound = Some(SaveSelectSound::Confirm);
            }
        }
        self.scroll();
        Ok(step)
    }

    /// Save mode (`0x08005948`). Events: A (code 0) opens the confirm prompt for the cursor slot
    /// (`0x080058C6`); B (code 1) cancels; Up and Down (codes 2, 3) move the cursor between 0 and 2.
    /// No sound and no Left/Right are handled by this handler (confirmed from the decompile).
    /// The prompt's A (yes) and B (no) mapping is INFERRED from the delete confirm.
    fn step_save(&mut self, input: &GameInput) -> SaveSelectStep {
        let mut step = SaveSelectStep::stay();
        if let Some(slot) = self.confirm_save {
            if input.just_pressed(GameButton::A) {
                self.confirm_save = None;
                step.outcome = SaveSelectOutcome::Save { slot };
            } else if input.just_pressed(GameButton::B) {
                self.confirm_save = None;
            }
            return step;
        }
        if input.just_pressed(GameButton::A) {
            self.confirm_save = Some(self.cursor);
        } else if input.just_pressed(GameButton::B) {
            step.outcome = SaveSelectOutcome::Cancel;
        } else if input.just_pressed(GameButton::Up) {
            self.cursor = self.cursor.saturating_sub(1);
        } else if input.just_pressed(GameButton::Down) && self.cursor < SLOT_COUNT - 1 {
            self.cursor += 1;
        }
        self.scroll();
        step
    }

    fn step_confirm(
        &mut self,
        input: &GameInput,
        save: &mut [u8],
        slot: usize,
    ) -> Result<SaveSelectStep, SaveError> {
        let mut step = SaveSelectStep::stay();
        if input.just_pressed(GameButton::A) {
            write_slot(save, slot, &BLANK_PAYLOAD)?;
            if let Some(record) = self.slots.get_mut(slot) {
                *record = SlotRecord::default();
            }
            self.confirming = None;
            step.deleted = Some(slot);
        } else if input.just_pressed(GameButton::B) {
            self.confirming = None;
        }
        Ok(step)
    }

    fn move_point(&mut self, forward: bool) {
        if let Some(record) = self.slots.get_mut(self.cursor) {
            record.move_key(forward);
        }
    }

    /// Keeps the cursor inside the two-row window (`0x08005632`: the window moves by at most one
    /// row per frame, so one press moves it at most once).
    fn scroll(&mut self) {
        if self.cursor < self.top {
            self.top = self.cursor;
        }
        if self.top + 1 < self.cursor {
            self.top = self.cursor - 1;
        }
    }

    /// Describes what to draw. Each used row shows the slot number and the play time. The two name
    /// lines of a used row (drawn from script results in the original) are not produced here.
    pub fn view(&self) -> SaveSelectView {
        let (title_id, highlight, empty_label) = if self.save_request.is_some() {
            (TITLE_SAVE, COLOR_SELECTED, EMPTY_SLOT_LABEL_SAVE)
        } else if self.delete_mode {
            (TITLE_DELETE, COLOR_SELECTED_DELETE, EMPTY_SLOT_LABEL)
        } else {
            (TITLE_SELECT, COLOR_SELECTED, EMPTY_SLOT_LABEL)
        };
        let rows = ROW_Y
            .iter()
            .enumerate()
            .filter_map(|(row, &row_y)| {
                let slot = self.top + row;
                let record = self.slots.get(slot)?;
                let selected = slot == self.cursor;
                let color = if selected { highlight } else { COLOR_IDLE };
                let mut lines = vec![DrawLine {
                    content: LineContent::Number(slot + 1),
                    x: NUMBER_X,
                    y: row_y + NUMBER_DY,
                    color,
                }];
                if record.used {
                    lines.push(DrawLine {
                        content: LineContent::PlayTime {
                            minutes: record.play_time / 60,
                            seconds: record.play_time % 60,
                        },
                        x: DETAIL_X,
                        y: row_y + TIME_DY,
                        color,
                    });
                } else {
                    lines.push(DrawLine {
                        content: LineContent::Text(empty_label),
                        x: DETAIL_X,
                        y: row_y + LABEL_DY,
                        color,
                    });
                }
                Some(SlotRow {
                    slot,
                    selected,
                    lines,
                })
            })
            .collect();
        SaveSelectView {
            title: DrawLine {
                content: LineContent::Text(title_id),
                x: TITLE_X,
                y: TITLE_Y,
                color: TITLE_COLOR,
            },
            rows,
            up_arrow: self.cursor >= UP_ARROW_VISIBLE_FROM_CURSOR,
            down_arrow: self.cursor < DOWN_ARROW_HIDDEN_AT_CURSOR,
            confirm_delete: self.confirming,
            confirm_save: self.confirm_save,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LineContent, SaveSelect, SaveSelectOutcome, SaveSelectSound, SaveSelectStep};
    use crate::input::{GameButton, GameInput};
    use crate::save::{SAVE_SIZE, SLOT_PAYLOAD_SIZE, read_slot, slot_offset, write_slot};

    fn press(screen: &mut SaveSelect, save: &mut [u8], button: GameButton) -> SaveSelectStep {
        screen
            .step(&GameInput::from_current_bits(button.mask()), save)
            .unwrap_or_else(|error| panic!("step failed: {error}"))
    }

    fn payload(
        key: u8,
        flags: u8,
        play_time: i32,
        unlocked: &[(usize, u8)],
    ) -> [u8; SLOT_PAYLOAD_SIZE] {
        let mut data = [0u8; SLOT_PAYLOAD_SIZE];
        data[0] = key;
        data[1] = flags;
        data[0x4D0..0x4D4].copy_from_slice(&play_time.to_le_bytes());
        for &(index, bits) in unlocked {
            data[0x4F8 + index * 0x68] = bits;
        }
        data
    }

    fn used_payload(key: u8, play_time: i32) -> [u8; SLOT_PAYLOAD_SIZE] {
        payload(key, 0x01, play_time, &[(usize::from(key), 0x01)])
    }

    fn save_with(slots: &[(usize, [u8; SLOT_PAYLOAD_SIZE])]) -> Vec<u8> {
        let mut save = vec![0u8; SAVE_SIZE];
        for (slot, data) in slots {
            write_slot(&mut save, *slot, data).unwrap_or_else(|error| panic!("{error}"));
        }
        save
    }

    #[test]
    fn empty_and_used_slots_are_read_from_the_save_image() {
        let save = save_with(&[(0, used_payload(2, 125))]);
        let screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        let first = screen.slot(0).expect("slot in range");
        assert!(first.used());
        assert_eq!(first.key(), 2);
        assert_eq!(first.play_time(), 125);
        assert!(!screen.slot(1).expect("slot in range").used());
        assert!(!screen.slot(2).expect("slot in range").used());
        assert_eq!(screen.spawn_key(0), Some(2));
        assert_eq!(screen.spawn_key(1), None);
    }

    #[test]
    fn bad_checksum_reads_as_empty() {
        let mut save = save_with(&[(1, used_payload(0, 10))]);
        let offset = slot_offset(1).unwrap_or_else(|error| panic!("{error}"));
        save[offset + 1] ^= 0x40;
        let screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        assert!(!screen.slot(1).expect("slot in range").used());
        assert_eq!(read_slot(&save, 1), Ok(None));
    }

    #[test]
    fn cursor_moves_once_per_press_and_stops_at_the_ends() {
        let mut save = vec![0u8; SAVE_SIZE];
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));

        let step = press(&mut screen, &mut save, GameButton::Up);
        assert_eq!(screen.cursor(), 0);
        assert_eq!(step.sound, None);

        let step = press(&mut screen, &mut save, GameButton::Down);
        assert_eq!(screen.cursor(), 1);
        assert_eq!(step.sound, Some(SaveSelectSound::Move));
        press(&mut screen, &mut save, GameButton::Down);
        assert_eq!(screen.cursor(), 2);
        let step = press(&mut screen, &mut save, GameButton::Down);
        assert_eq!(screen.cursor(), 2);
        assert_eq!(step.sound, None);

        // Holding a button does not repeat: the frame where the press starts moves the cursor once,
        // and the following frames with the same button down do nothing.
        let mut held = GameInput::default();
        held.advance(GameButton::Up.mask());
        let step = screen
            .step(&held, &mut save)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(screen.cursor(), 1);
        assert_eq!(step.sound, Some(SaveSelectSound::Move));
        held.advance(GameButton::Up.mask());
        let step = screen
            .step(&held, &mut save)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(screen.cursor(), 1);
        assert_eq!(step.sound, None);
    }

    #[test]
    fn scroll_window_keeps_the_cursor_visible() {
        let mut save = vec![0u8; SAVE_SIZE];
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(screen.top(), 0);
        press(&mut screen, &mut save, GameButton::Down);
        assert_eq!(screen.top(), 0);
        press(&mut screen, &mut save, GameButton::Down);
        assert_eq!(screen.top(), 1);
        let view = screen.view();
        let slots: Vec<usize> = view.rows.iter().map(|row| row.slot).collect();
        assert_eq!(slots, vec![1, 2]);
        assert!(view.up_arrow);
        assert!(!view.down_arrow);
        press(&mut screen, &mut save, GameButton::Up);
        assert_eq!(screen.top(), 1);
        press(&mut screen, &mut save, GameButton::Up);
        assert_eq!(screen.top(), 0);
    }

    #[test]
    fn confirm_on_an_empty_slot_starts_a_new_game() {
        let mut save = save_with(&[(0, used_payload(0, 0))]);
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        press(&mut screen, &mut save, GameButton::Down);
        let step = press(&mut screen, &mut save, GameButton::A);
        assert_eq!(step.outcome, SaveSelectOutcome::NewGame { slot: 1 });
        assert_eq!(step.sound, Some(SaveSelectSound::Select));
        assert_eq!(step.deleted, None);
    }

    #[test]
    fn confirm_on_a_used_slot_continues_with_the_selected_point() {
        let mut save = save_with(&[(0, payload(2, 0x09, 0, &[(0, 0x01), (2, 0x03), (5, 0x01)]))]);
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        let step = press(&mut screen, &mut save, GameButton::A);
        assert_eq!(step.outcome, SaveSelectOutcome::Continue { slot: 0 });
        assert_eq!(screen.spawn_key(0), Some(2));
    }

    #[test]
    fn left_and_right_pick_selectable_save_points_only() {
        // Entries 0, 2 and 5 are unlocked. Entry 2 is the key. Bit 3 of byte 1 makes entry 0 and
        // entry 5 selectable through bit 1 of their byte 0; entry 2 is always selectable.
        let flags = 0x01 | 0x08;
        let mut save = save_with(&[(0, payload(2, flags, 0, &[(0, 0x03), (2, 0x01), (5, 0x03)]))]);
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(screen.slot(0).expect("slot in range").points().len(), 3);

        press(&mut screen, &mut save, GameButton::Right);
        assert_eq!(screen.spawn_key(0), Some(5));
        press(&mut screen, &mut save, GameButton::Right);
        assert_eq!(screen.spawn_key(0), Some(5));
        press(&mut screen, &mut save, GameButton::Left);
        assert_eq!(screen.spawn_key(0), Some(2));
        press(&mut screen, &mut save, GameButton::Left);
        assert_eq!(screen.spawn_key(0), Some(0));

        // Without bit 3 only the key itself is selectable, so nothing moves.
        let mut save = save_with(&[(0, payload(2, 0x01, 0, &[(0, 0x03), (2, 0x01), (5, 0x03)]))]);
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        press(&mut screen, &mut save, GameButton::Right);
        assert_eq!(screen.spawn_key(0), Some(2));
    }

    #[test]
    fn select_toggles_delete_mode_and_changes_title_and_highlight() {
        let mut save = save_with(&[(0, used_payload(0, 0))]);
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        let step = press(&mut screen, &mut save, GameButton::Select);
        assert!(screen.delete_mode());
        assert_eq!(step.sound, Some(SaveSelectSound::Confirm));
        let view = screen.view();
        assert_eq!(view.title.content, LineContent::Text(11));
        assert_eq!(view.rows[0].lines[0].color, 3);
        press(&mut screen, &mut save, GameButton::Select);
        assert!(!screen.delete_mode());
        assert_eq!(screen.view().title.content, LineContent::Text(9));
        assert_eq!(screen.view().rows[0].lines[0].color, 6);
    }

    #[test]
    fn delete_on_an_empty_slot_does_nothing() {
        let mut save = save_with(&[(0, used_payload(0, 0))]);
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        press(&mut screen, &mut save, GameButton::Select);
        press(&mut screen, &mut save, GameButton::Down);
        let step = press(&mut screen, &mut save, GameButton::A);
        assert_eq!(step.outcome, SaveSelectOutcome::Stay);
        assert_eq!(screen.confirming_delete(), None);
        assert_eq!(step.sound, Some(SaveSelectSound::Select));
    }

    #[test]
    fn delete_confirm_yes_clears_the_slot_in_the_save_image() {
        let mut save = save_with(&[(0, used_payload(0, 0))]);
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        press(&mut screen, &mut save, GameButton::Select);
        let step = press(&mut screen, &mut save, GameButton::A);
        assert_eq!(step.outcome, SaveSelectOutcome::Stay);
        assert_eq!(screen.confirming_delete(), Some(0));
        assert_eq!(step.deleted, None);

        let step = press(&mut screen, &mut save, GameButton::A);
        assert_eq!(step.deleted, Some(0));
        assert_eq!(screen.confirming_delete(), None);
        assert!(!screen.slot(0).expect("slot in range").used());
        assert_eq!(read_slot(&save, 0), Ok(Some([0u8; SLOT_PAYLOAD_SIZE])));
        assert!(screen.delete_mode());
    }

    #[test]
    fn delete_confirm_no_keeps_the_slot() {
        let mut save = save_with(&[(0, used_payload(0, 0))]);
        let before = save.clone();
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        press(&mut screen, &mut save, GameButton::Select);
        press(&mut screen, &mut save, GameButton::A);
        let step = press(&mut screen, &mut save, GameButton::B);
        assert_eq!(step.deleted, None);
        assert_eq!(screen.confirming_delete(), None);
        assert!(screen.slot(0).expect("slot in range").used());
        assert_eq!(save, before);
    }

    #[test]
    fn back_returns_to_the_start_menu_from_either_mode() {
        let mut save = vec![0u8; SAVE_SIZE];
        let mut screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        let step = press(&mut screen, &mut save, GameButton::B);
        assert_eq!(step.outcome, SaveSelectOutcome::Back);
        assert_eq!(step.sound, Some(SaveSelectSound::Confirm));

        press(&mut screen, &mut save, GameButton::Select);
        let step = press(&mut screen, &mut save, GameButton::B);
        assert_eq!(step.outcome, SaveSelectOutcome::Back);
    }

    #[test]
    fn sound_bank_indices_match_the_original_addresses() {
        assert_eq!(SaveSelectSound::Select.bank_index(), 41);
        assert_eq!(SaveSelectSound::Move.bank_index(), 39);
        assert_eq!(SaveSelectSound::Confirm.bank_index(), 40);
    }

    #[test]
    fn view_shows_play_time_as_minutes_and_seconds_with_wrap() {
        let save = save_with(&[(0, used_payload(0, 125)), (1, used_payload(0, 3600 + 61))]);
        let screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        let view = screen.view();
        assert_eq!(view.rows.len(), 2);
        assert_eq!(view.rows[0].lines[0].content, LineContent::Number(1));
        assert_eq!(
            view.rows[0].lines[1].content,
            LineContent::PlayTime {
                minutes: 2,
                seconds: 5
            }
        );
        assert_eq!(view.rows[0].lines[1].y, 0x20 + 0x28);
        assert_eq!(
            view.rows[1].lines[1].content,
            LineContent::PlayTime {
                minutes: 1,
                seconds: 1
            }
        );
        assert_eq!(view.title.y, 0x10);
        assert!(view.rows[0].selected);
        assert!(!view.rows[1].selected);
        assert!(!view.up_arrow);
        assert!(view.down_arrow);
    }

    #[test]
    fn empty_slots_show_the_new_game_label() {
        let save = vec![0u8; SAVE_SIZE];
        let screen = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        let view = screen.view();
        assert_eq!(view.rows[0].lines[1].content, LineContent::Text(10));
        assert_eq!(view.rows[0].lines[1].y, 0x20 + 0x0E);
    }
}
