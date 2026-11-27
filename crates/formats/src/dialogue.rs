//! The dialogue box as a pure state machine. The text comes from `dialogue_text::line_units`, and
//! the host draws `view()` each frame. Rules and their evidence are in `docs/re/dialogue.md`.
//!
//! Confirmed from the original's trace (`0x0800B32C`, `0x0800B156`, `0x0800AE74`, `0x0800AE64`, the
//! box object's update): the box opens for `OPEN_TICKS` ticks with no reveal and no advance; the text
//! reveals one character a tick; a press of A is read only on a full page (the page-done word), and
//! it turns to the next page of a `0x0B`-separated record or, on the last page, closes the box
//! `CLOSE_TICKS` ticks later; B closes the box at any time, counting from the open counter; and a
//! leading `^` after the prefixes is a layout marker that is not drawn.

use crate::input::{GameButton, GameInput};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Lines per page. Inferred from the emulator's full boxes: the "Goku's son, Gohan" entry shows four
/// wrapped rows at emulator frame 1432 and the box does not scroll. A `0x0B`-separated page with more
/// rows than this is split here as well (open: the original's rule for an overlong page).
pub const LINES_PER_PAGE: usize = 4;
/// Characters revealed per tick. Confirmed from the emulator: the "Previously in DRAGON BALL Z"
/// entry (48 characters) completes 49 frames after its first character (frames 1159 to 1208), and
/// the "Goku's son" entry reveals one character per frame from 1341 to 1430.
pub const REVEAL_PER_STEP: usize = 1;
/// The button that turns a full page and closes the box on the last page. Confirmed: a press during
/// the reveal does nothing (it is not kept), and the first press on a full page is read.
pub const ADVANCE_BUTTON: GameButton = GameButton::A;
/// The button that closes the box at any time. Confirmed from the original's trace: the B edge sets
/// the close state in the box's wrapper, before the page logic runs, so a B press during the open,
/// the reveal, or a full page closes it (`docs/re/dialogue.md`, B close).
pub const CANCEL_BUTTON: GameButton = GameButton::B;
/// Ticks from the close press to the box being gone. Confirmed from the trace: an A press at frame
/// P leaves the box up through P + 7 and gone at P + 8 (the close counter starts at 8 and runs to 0).
/// A B press counts from the open counter: see `DialogueBox::step`.
pub const CLOSE_TICKS: u16 = 8;
/// Ticks the box takes to open, and the open counter's full value. Confirmed from the trace: the
/// counter runs 1 to 8 over the first eight ticks, the reveal starts on tick 8, and the box is full
/// at tick 8. The box is scaled about its centre by `open_ticks / OPEN_TICKS`.
pub const OPEN_TICKS: u16 = 8;
/// Ticks a box waits, reading no input, before its open starts. Confirmed from the emulator's box
/// state functions on the Other World route (talk package 39, frames 9237 to 9974): the first box of a
/// talk opens 9 frames after the press that starts the talk, and the next box opens 9 frames after the
/// previous one is gone. The same frames show no button edge reaching the game while the box waits
/// (the B press at 9960 is not seen). `DialogueBox::with_lead` sets it; the sequence runner says when.
pub const LEAD_TICKS: u8 = 8;
/// Ticks after a page turn with no reveal. Confirmed from the trace (box two of the door guard: the
/// press at frame P is followed by no glyph at P + 1 and the new page's glyphs from P + 2).
pub const PAGE_PAUSE_TICKS: u8 = 1;

/// Box frame, left edge and top, in screen pixels. Confirmed from the OAM at frame 5910 of the
/// frame-6000 run: three 8bpp sprites (64x64, 64x64, 32x64) at x 8, 72, 136 and y 88.
pub const BOX_X: u16 = 8;
/// See `BOX_X`.
pub const BOX_Y: u16 = 88;
/// Text panel width (the 0xA0 surface of `FUN_0800B188`), confirmed from the sprite sizes.
pub const TEXT_PANEL_WIDTH: u16 = 160;
/// Panel height (the 0x40 surface), confirmed from the sprite sizes.
pub const TEXT_PANEL_HEIGHT: u16 = 64;
/// Portrait sprite left edge. Confirmed: one 64x64 8bpp sprite at x 168, y 88 (OAM slot 3).
pub const PORTRAIT_X: u16 = 168;
/// Portrait sprite size in pixels, square. Confirmed from the OAM and `assets/portraits`.
pub const PORTRAIT_SIZE: u16 = 64;
/// Whole frame width (panel plus portrait), 0xE0. Matches the `param_1[0x15] = 0xe0` branch of
/// `FUN_0800B188` used when a portrait is shown.
pub const FRAME_WIDTH: u16 = PORTRAIT_X + PORTRAIT_SIZE - BOX_X;

/// Offset of the expression bytes in a character-table entry. Expression `e` (1 to 6) is the byte at
/// `EXPRESSION_OFFSET + e`. Confirmed from `FUN_08011F20` (`DAT_08012190 + param + 0xF`).
pub const EXPRESSION_OFFSET: usize = 0x0F;
/// Number of expressions per character.
pub const EXPRESSION_COUNT: u8 = 6;
/// Size of one character-table entry in bytes.
pub const CHARACTER_ENTRY_SIZE: usize = 0x18;

/// The portrait index (into `assets/portraits`) for expression `expression` (1 to 6) of the
/// character whose table entry is `entry`. Returns `None` for an out-of-range expression or a short
/// entry. Confirmed from `FUN_08011F20`; the caller chooses the character and expression (open).
#[must_use]
pub fn portrait_index(entry: &[u8], expression: u8) -> Option<u8> {
    if expression == 0 || expression > EXPRESSION_COUNT {
        return None;
    }
    entry
        .get(EXPRESSION_OFFSET + usize::from(expression))
        .copied()
}

/// First pointer-table slot that holds a portrait. Slots 0 to 7 are zero. Confirmed from
/// `pointer_table` in `assets/portraits/portraits.json` (ROM `0x086F393C`).
pub const PORTRAIT_FIRST: u8 = 8;
/// Last pointer-table slot that holds a portrait. Confirmed, as `PORTRAIT_FIRST`.
pub const PORTRAIT_LAST: u8 = 162;

/// Character-id to expression table, loaded from `assets/portraits/portraits.json`. Built by the
/// extraction of the ROM table `0x086B82EC`; the game reads the same bytes (`FUN_08011F20`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PortraitTable {
    characters: BTreeMap<u8, [u8; EXPRESSION_COUNT as usize]>,
}

#[derive(Deserialize)]
struct PortraitFile {
    characters: Vec<CharacterRaw>,
}

#[derive(Deserialize)]
struct CharacterRaw {
    character: u8,
    expressions: [u8; EXPRESSION_COUNT as usize],
}

impl PortraitTable {
    /// Parses the file written by `tools/extract_portraits.py`.
    ///
    /// # Errors
    /// Fails on malformed JSON, or if an entry does not have six expressions.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        let file: PortraitFile = serde_json::from_str(text)?;
        let characters = file
            .characters
            .into_iter()
            .map(|raw| (raw.character, raw.expressions))
            .collect();
        Ok(Self { characters })
    }

    /// The portrait index for expression `expression` (1 to 6) of `character`. `None` when the
    /// character is not in the table, the expression is out of range, or the index is 0.
    #[must_use]
    pub fn expression(&self, character: u8, expression: u8) -> Option<u8> {
        if expression == 0 || expression > EXPRESSION_COUNT {
            return None;
        }
        let index = self.characters.get(&character)?[usize::from(expression) - 1];
        (index != 0).then_some(index)
    }
}

/// The face a text box shows: the portrait index, and the character it belongs to when the rule
/// names one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Face {
    /// The character whose expression was used. `None` for a direct portrait index.
    pub speaker: Option<u8>,
    /// Index into `assets/portraits`.
    pub portrait: u8,
}

/// The face for a text record's mode byte (the byte at +3; ROM `FUN_08012012` reads it as its
/// `param_3`). Confirmed from the disassembly of `0x08012012`:
/// - mode 0 and mode 7: no portrait;
/// - mode 1 to 6: the expression `mode` of the leader's character (`leader` is the character id
///   the game keeps at `struct + 0x50C + leader_slot * 0x68`; its value is the host's, see
///   `docs/re/dialogue.md`). `None` when `leader` is `None` or the table has no such expression;
/// - mode 8 to 162: the mode byte is the portrait index itself. Confirmed by the 0x08012012 path
///   that loads pointer-table entry `mode` without the expression lookup. The frame-6250 screen
///   shows portrait 87 (King Kai) for mode 87.
///
/// Other modes are not used by the text records and give `None`.
#[must_use]
pub fn face_for_mode(mode: u8, leader: Option<u8>, table: &PortraitTable) -> Option<Face> {
    match mode {
        1..=EXPRESSION_COUNT => {
            let character = leader?;
            let portrait = table.expression(character, mode)?;
            Some(Face {
                speaker: Some(character),
                portrait,
            })
        }
        PORTRAIT_FIRST..=PORTRAIT_LAST => Some(Face {
            speaker: None,
            portrait: mode,
        }),
        _ => None,
    }
}

/// Text origin y for each leading prefix, in the order the box code checks them.
const PREFIXES: [(u16, u16); 3] = [
    (0x21, ORIGIN_Y_TOP),
    (0x40, ORIGIN_Y_MIDDLE),
    (0x23, ORIGIN_Y_BOTTOM),
];

/// Top text origin y (`0x0807289C`, `0x28`, or leading `!` in `0x08012012`).
pub const ORIGIN_Y_TOP: u16 = 0x28;
/// Middle text origin y (leading `@` in `0x08012012`).
pub const ORIGIN_Y_MIDDLE: u16 = 0x50;
/// Bottom text origin y (`0x08072898`, `0x78`, or leading `#` in `0x08012012`).
pub const ORIGIN_Y_BOTTOM: u16 = 0x78;
/// Unpacked output buffer size for kind-4 packed bytecode records (`DAT_0801219C = 0x808` minus
/// the 8-byte object header in `FUN_08011FD6`).
pub const KIND4_PACKED_OUTPUT_BYTES: usize = 0x800;
/// Formatted UTF-16LE output buffer size in bytes for kind-2 and kind-6 records
/// (`DAT_080123C4 = 0x1008` minus the 8-byte object header in `FUN_080121D8` / `FUN_08012334`).
pub const FORMATTED_TEXT_BUFFER_BYTES: usize = 0x1000;
/// Number of persistent 32-bit sequence context words stored at `seq + 0x18..0x28`
/// (`FUN_0801246E` and `FUN_08011F5A`).
pub const CONTEXT_WORD_COUNT: usize = 4;

/// Resolves the text box origin y and strips leading `!`, `@`, `#` placement prefixes exactly as
/// `FUN_08012012` does (confirmed from `0x08012012` and `0x08072890..0x080728A8`).
///
/// `caller_y_hint` is `*(int*)(param_4 + 4)`, i.e. `*(int*)(seq + 0x10)` (initialized to `-1` by
/// `0x08012588` from `0x080728A8`).
#[must_use]
pub fn resolve_origin_y(mode: u8, caller_y_hint: i32, units: &[u16]) -> (u16, &[u16]) {
    let mut y = ORIGIN_Y_TOP;
    if mode == 0 || (mode == 1 && caller_y_hint >= 0) || (mode >= 2 && caller_y_hint < 0) {
        y = ORIGIN_Y_BOTTOM;
    }
    let (prefix_y, rest) = strip_prefixes(units);
    if let Some(override_y) = prefix_y {
        y = override_y;
    }
    (y, rest)
}

/// The four bytecode-bearing sequence record kinds (`0`, `2`, `4`, `6`) dispatched through table
/// `0x080728AC` (`docs/re/dialogue.md`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum DialogueCommandKind {
    /// Kind 0 (`0x080123E8` -> `0x08011F5A`, vtable `0x08049E84`): runs inline bytecode at `+3`,
    /// branches to `stack[0]` iff `stack.len() == 1`, and completes immediately (`start = 0x0804F9D0`).
    Bytecode = 0,
    /// Kind 2 (`0x0801241C` -> `0x080121D8`, vtable `0x0804D0BC`): runs bytecode at `+8` for
    /// `FUN_0803DB7C` printf arguments, formats the UTF-16 string pointer at `+4`, and opens the
    /// standard text box (`FUN_08012012`, `start = 0x0804F9CC`, `update = 0x08012166`) with mode `+3`.
    FormattedText = 2,
    /// Kind 4 (`0x080123FA` -> `0x08011FD6`, vtable `0x0804CD74`): decodes the packed LZ stream at
    /// `+4` into `0x800` bytes (`DAT_0801219C = 0x808`), then runs `0x08011F5A` with the same branch
    /// and immediate-completion semantics as kind 0.
    PackedBytecode = 4,
    /// Kind 6 (`0x0801243A` -> `0x08012334` -> `0x080122B4`, vtable `0x0804E27C`): decodes the pool
    /// line at `+4`, runs bytecode at `+8` for printf arguments, formats via `FUN_0803DB7C`, and opens
    /// the standard text box (`FUN_08012012`, `start = 0x0804F9CC`, `update = 0x08012166`) with mode `+3`.
    FormattedPoolText = 6,
}

impl DialogueCommandKind {
    /// Converts a raw record kind byte (`record + 2`) into a `DialogueCommandKind`.
    #[must_use]
    pub const fn from_kind_byte(kind: u8) -> Option<Self> {
        match kind {
            0 => Some(Self::Bytecode),
            2 => Some(Self::FormattedText),
            4 => Some(Self::PackedBytecode),
            6 => Some(Self::FormattedPoolText),
            _ => None,
        }
    }

    /// Returns the raw record kind byte (`record + 2`).
    #[must_use]
    pub const fn kind_byte(self) -> u8 {
        match self {
            Self::Bytecode => 0,
            Self::FormattedText => 2,
            Self::PackedBytecode => 4,
            Self::FormattedPoolText => 6,
        }
    }

    /// Byte offset inside the sequence record where the bytecode or packed stream begins.
    #[must_use]
    pub const fn payload_offset(self) -> usize {
        match self {
            Self::Bytecode => 3,
            Self::PackedBytecode => 4,
            Self::FormattedText | Self::FormattedPoolText => 8,
        }
    }

    /// Whether the record's vtable `start` returns `1` (`0x0804F9CC`) and waits on a text box
    /// (`update = 0x08012166`), versus returning `0` (`0x0804F9D0`) immediately.
    #[must_use]
    pub const fn waits_for_box(self) -> bool {
        match self {
            Self::Bytecode | Self::PackedBytecode => false,
            Self::FormattedText | Self::FormattedPoolText => true,
        }
    }

    /// Whether the record carries a portrait/placement mode byte at `+3`.
    #[must_use]
    pub const fn has_mode_byte(self) -> bool {
        match self {
            Self::Bytecode | Self::PackedBytecode => false,
            Self::FormattedText | Self::FormattedPoolText => true,
        }
    }

    /// Whether leaving exactly one value on the VM stack updates the sequence cursor (`seq + 8`).
    #[must_use]
    pub const fn branches_on_single_stack_value(self) -> bool {
        match self {
            Self::Bytecode | Self::PackedBytecode => true,
            Self::FormattedText | Self::FormattedPoolText => false,
        }
    }
}

/// Script VM accessors confirmed to mutate the runtime leader slot or leader character ID read by
/// `FUN_08011F20` (`*0x03001068` and `record[leader].+0x14` at `+0x50C + leader * 0x68`), thereby
/// changing the speaker/portrait resolved for dialogue mode bytes `1..=6`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum LeaderMutationAccessor {
    /// Accessor 141 (`0x8D`, `0x080027DE` `cmd_open_char_select`): opens the character-select modal
    /// (`FUN_0802E83C`) and refreshes the player actor when confirmed.
    OpenCharacterSelect,
    /// Accessor 149 (`0x95`, `0x08002A44` `cmd_set_active_char`): pops a party slot and writes
    /// `state[0]` (active leader slot), changing which record `FUN_08011F20` reads.
    SetActiveLeaderSlot,
    /// Accessor 157 (`0x9D`, `0x08002CA2` `cmd_char_key_set` -> `0x08013DD6`): pops `(key, slot)`
    /// and writes the resolved character ID into `record[slot].+0x14` (updates leader portrait when
    /// `slot == state[0]`).
    SetRecordCharacterByKey,
    /// Accessor 208 (`0xD0`, `0x080036A4` `cmd_set_active_slot`): pops a character ID and writes
    /// `record[state[0]].+0x14` directly without changing `state[0]`.
    SetLeaderCharacterId,
}

impl LeaderMutationAccessor {
    /// Classifies a raw script accessor index if it can mutate the runtime leader or leader
    /// character ID used by `FUN_08011F20`.
    #[must_use]
    pub const fn from_accessor(accessor: u8) -> Option<Self> {
        match accessor {
            141 => Some(Self::OpenCharacterSelect),
            149 => Some(Self::SetActiveLeaderSlot),
            157 => Some(Self::SetRecordCharacterByKey),
            208 => Some(Self::SetLeaderCharacterId),
            _ => None,
        }
    }

    /// Returns the numeric script accessor index.
    #[must_use]
    pub const fn accessor_id(self) -> u8 {
        match self {
            Self::OpenCharacterSelect => 141,
            Self::SetActiveLeaderSlot => 149,
            Self::SetRecordCharacterByKey => 157,
            Self::SetLeaderCharacterId => 208,
        }
    }
}

/// Consumes the leading prefixes. Each of `!`, `@`, `#` is checked once, in that order, and the
/// last one consumed sets the origin. Returns the origin, if a prefix was present, and the rest.
#[must_use]
pub fn strip_prefixes(units: &[u16]) -> (Option<u16>, &[u16]) {
    let mut origin = None;
    let mut rest = units;
    for (prefix, y) in PREFIXES {
        if rest.first() == Some(&prefix) {
            origin = Some(y);
            rest = &rest[1..];
        }
    }
    (origin, rest)
}

/// What the host draws for the current frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DialogueView {
    /// The lines of the current page, in full. The host shows only the first `revealed` characters.
    pub lines: Vec<String>,
    /// Characters of the page revealed so far (line breaks not counted).
    pub revealed: usize,
    /// Zero-based index of the current page.
    pub page: usize,
    /// Number of pages.
    pub page_count: usize,
    /// Ticks since the close began, while it is closing (0 on the A press that closed it; see
    /// `CLOSE_TICKS`). A B close starts later in its count (see `DialogueBox::step`).
    pub closing: Option<u16>,
    /// Ticks since the box was made, capped at `OPEN_TICKS` (the box is full at `OPEN_TICKS`).
    pub open_ticks: u16,
    /// Speaker's character id, if the host set one.
    pub speaker: Option<u8>,
    /// Portrait index into `assets/portraits`, if set.
    pub portrait: Option<u8>,
    /// True when a leading `^` asked for the centred layout (`docs/re/dialogue.md`). Parsed, not drawn.
    pub centred: bool,
}

impl DialogueView {
    /// True once every character of the page is revealed. The box reads the advance button only then.
    #[must_use]
    pub fn page_full(&self) -> bool {
        self.revealed
            >= self
                .lines
                .iter()
                .map(|line| line.chars().count())
                .sum::<usize>()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DialogueBox {
    pages: Vec<Vec<String>>,
    page: usize,
    revealed: usize,
    finished: bool,
    /// Ticks since the close began, once it is closing (see `DialogueView::closing`).
    closing: Option<u16>,
    /// Ticks since the box was made (saturating). Tick 1 is the first `step` after the box is made.
    age: u16,
    /// Ticks left with no reveal after a page turn (`PAGE_PAUSE_TICKS`).
    pause: u8,
    /// Ticks left before the open starts; no input is read while it runs (`LEAD_TICKS`).
    lead: u8,
    origin_y: Option<u16>,
    speaker: Option<u8>,
    portrait: Option<u8>,
    centred: bool,
}

impl DialogueBox {
    /// Builds a box from the line's UTF-16 units. `0x0A` breaks a line, `0x0B` ends a page (the next
    /// page waits for the advance button), `0x08` and its argument are dropped (colour is not drawn
    /// yet), and other units are dropped unless printable ASCII. A leading `^` after the prefixes
    /// sets the centred layout and is not drawn. `speaker` is stored for the host; its source is open.
    #[must_use]
    pub fn new(text: &[u16], speaker: Option<u8>) -> Self {
        let (origin_y, rest) = strip_prefixes(text);
        let (centred, rest) = match rest.first() {
            Some(&0x5E) => (true, &rest[1..]),
            _ => (false, rest),
        };
        let mut pages: Vec<Vec<String>> = Vec::new();
        let mut lines = vec![String::new()];
        let mut units = rest.iter().copied();
        while let Some(unit) = units.next() {
            match unit {
                0x0B => {
                    pages.push(std::mem::replace(&mut lines, vec![String::new()]));
                }
                0x08 => {
                    units.next();
                }
                0x0A => lines.push(String::new()),
                0x20..=0x7E => {
                    if let Some(last) = lines.last_mut() {
                        last.push(char::from(unit as u8));
                    }
                }
                _ => {}
            }
        }
        pages.push(lines);
        let pages: Vec<Vec<String>> = pages
            .into_iter()
            .filter(|lines| !(lines.len() == 1 && lines[0].is_empty()))
            .flat_map(|lines| {
                lines
                    .chunks(LINES_PER_PAGE)
                    .map(<[String]>::to_vec)
                    .collect::<Vec<_>>()
            })
            .collect();
        Self {
            finished: pages.is_empty(),
            pages,
            page: 0,
            revealed: 0,
            closing: None,
            age: 0,
            pause: 0,
            lead: 0,
            origin_y,
            speaker,
            portrait: None,
            centred,
        }
    }

    /// Builds a box applying the confirmed `FUN_08012012` / `FUN_08011F20` mode-byte portrait and
    /// speaker rule (`face_for_mode`) shared by sequence record kinds 1, 2, 5, and 6.
    #[must_use]
    pub fn from_mode(
        text: &[u16],
        mode: u8,
        leader: Option<u8>,
        portraits: &PortraitTable,
    ) -> Self {
        let face = face_for_mode(mode, leader, portraits);
        let mut dialogue = Self::new(text, face.and_then(|f| f.speaker));
        dialogue.set_portrait(face.map(|f| f.portrait));
        dialogue
    }

    /// The box waits `LEAD_TICKS` ticks, reading no input, before it opens. The runner asks for this
    /// on the first box of a talk and on each box after another box.
    #[must_use]
    pub fn with_lead(mut self) -> Self {
        self.lead = LEAD_TICKS;
        self
    }

    /// Sets the portrait index shown beside the text (see `portrait_index`). Open: the rule that
    /// picks the speaker for a line is not identified; the host sets this.
    pub fn set_portrait(&mut self, portrait: Option<u8>) {
        self.portrait = portrait;
    }

    /// The portrait index shown beside the text, if any.
    #[must_use]
    pub fn portrait(&self) -> Option<u8> {
        self.portrait
    }

    /// Text origin y from a leading prefix, if the text had one (confirmed values, see module docs).
    #[must_use]
    pub fn origin_y(&self) -> Option<u16> {
        self.origin_y
    }

    /// The speaker's character id, if the host set one.
    #[must_use]
    pub fn speaker(&self) -> Option<u8> {
        self.speaker
    }

    /// Replaces the speaker's character id. The host calls this; the source is open.
    pub fn set_speaker(&mut self, speaker: Option<u8>) {
        self.speaker = speaker;
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    fn page_chars(&self) -> usize {
        self.pages.get(self.page).map_or(0, |lines| {
            lines.iter().map(|line| line.chars().count()).sum()
        })
    }

    /// Advances the box one tick.
    ///
    /// The box opens for `OPEN_TICKS` ticks with no reveal, and a press in that time does not turn a
    /// page. A B press closes the box at any time: its close counter is the open counter (the tick
    /// count, capped at `OPEN_TICKS`), so the box is gone `min(age, OPEN_TICKS) - 1` ticks after the
    /// press, and 7 ticks after it in the reveal. An A press on a full page turns to the next page
    /// (the reveal starts a tick later, after `PAGE_PAUSE_TICKS`), or on the last page closes the box
    /// `CLOSE_TICKS` ticks after the press. A press during the reveal is not kept. Returns true once
    /// the box is gone.
    pub fn step(&mut self, input: &GameInput) -> bool {
        if self.finished {
            return true;
        }
        if self.lead > 0 {
            self.lead -= 1;
            return false;
        }
        self.age = self.age.saturating_add(1);
        if self.closing.is_none() && input.just_pressed(CANCEL_BUTTON) {
            let counter = self.age.min(OPEN_TICKS);
            self.closing = Some((CLOSE_TICKS + 1).saturating_sub(counter));
        } else if let Some(elapsed) = self.closing {
            self.closing = Some(elapsed.saturating_add(1));
        } else if self.age >= OPEN_TICKS && self.pause > 0 {
            self.pause -= 1;
        } else if self.age >= OPEN_TICKS {
            self.run_page(input);
        }
        if let Some(elapsed) = self.closing
            && elapsed >= CLOSE_TICKS
        {
            self.finished = true;
        }
        self.finished
    }

    /// One tick of the open page: reveal, or read the advance button on a full page.
    fn run_page(&mut self, input: &GameInput) {
        let total = self.page_chars();
        if self.revealed < total {
            self.revealed = (self.revealed + REVEAL_PER_STEP).min(total);
        } else if input.just_pressed(ADVANCE_BUTTON) {
            if self.page + 1 < self.pages.len() {
                self.page += 1;
                self.revealed = 0;
                self.pause = PAGE_PAUSE_TICKS;
            } else {
                self.closing = Some(0);
            }
        }
    }

    #[must_use]
    pub fn view(&self) -> DialogueView {
        DialogueView {
            lines: self.pages.get(self.page).cloned().unwrap_or_default(),
            revealed: self.revealed,
            page: self.page,
            page_count: self.pages.len(),
            closing: self.closing,
            open_ticks: self.age.min(OPEN_TICKS),
            speaker: self.speaker,
            portrait: self.portrait,
            centred: self.centred,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Character-table entry 0 (Goku) from ROM 0x086B82EC, copied as a fixture.
    const GOKU_ENTRY: [u8; 0x18] = [
        0x10, 0x00, 0x9e, 0x00, 0xae, 0x00, 0x00, 0x00, 0x70, 0x1b, 0x00, 0x03, 0x00, 0x00, 0x73,
        0x00, 0x39, 0x39, 0x38, 0x3a, 0x3a, 0x38, 0x03, 0xff,
    ];

    fn press() -> GameInput {
        GameInput::from_current_bits(ADVANCE_BUTTON.mask())
    }

    fn cancel() -> GameInput {
        GameInput::from_current_bits(CANCEL_BUTTON.mask())
    }

    fn idle() -> GameInput {
        GameInput::from_current_bits(0)
    }

    fn units(text: &str) -> Vec<u16> {
        text.bytes().map(u16::from).collect()
    }

    const PORTRAITS: &str = include_str!("../../../assets/portraits/portraits.json");

    fn tick(dialogue: &mut DialogueBox, input: &GameInput, ticks: usize) {
        for _ in 0..ticks {
            dialogue.step(input);
        }
    }

    /// Ticks the box with no input until it is `open` ticks old, then returns.
    fn open_box(dialogue: &mut DialogueBox) {
        tick(dialogue, &idle(), usize::from(OPEN_TICKS));
    }

    #[test]
    fn a_leading_box_reads_no_input_for_its_lead_ticks_and_then_opens() {
        let mut dialogue = DialogueBox::new(&units("Hi"), None).with_lead();
        tick(&mut dialogue, &cancel(), usize::from(LEAD_TICKS));
        assert!(!dialogue.is_finished());
        assert_eq!(dialogue.view().open_ticks, 0);
        assert_eq!(
            dialogue.view().closing,
            None,
            "a B press in the lead is not seen"
        );
        tick(&mut dialogue, &idle(), usize::from(OPEN_TICKS) - 1);
        assert_eq!(dialogue.view().open_ticks, OPEN_TICKS - 1);
        assert_eq!(dialogue.view().revealed, 0);
        tick(&mut dialogue, &idle(), 1);
        assert_eq!(
            dialogue.view().revealed,
            1,
            "the reveal starts on the eighth open tick"
        );
    }

    #[test]
    fn the_box_opens_for_eight_ticks_before_any_text_is_revealed() {
        let mut dialogue = DialogueBox::new(&units("Hi"), None);
        tick(&mut dialogue, &idle(), 7);
        assert_eq!(dialogue.view().revealed, 0);
        assert_eq!(dialogue.view().open_ticks, 7);
        assert!(!dialogue.step(&idle()));
        assert_eq!(dialogue.view().revealed, REVEAL_PER_STEP);
    }

    #[test]
    fn the_text_reveals_one_character_per_tick_and_a_press_does_not_skip_it() {
        let mut dialogue = DialogueBox::new(&units("Listen, King Kai"), None);
        open_box(&mut dialogue);
        assert!(!dialogue.step(&idle()));
        assert_eq!(dialogue.view().revealed, 2);
        tick(&mut dialogue, &idle(), 12);
        assert_eq!(dialogue.view().revealed, 14);
        assert!(!dialogue.step(&press()));
        assert_eq!(dialogue.view().revealed, 15);
        assert_eq!(dialogue.view().closing, None);
    }

    #[test]
    fn a_press_during_the_open_is_not_read() {
        let mut dialogue = DialogueBox::new(&units("Hi"), None);
        tick(&mut dialogue, &press(), 3);
        open_box(&mut dialogue);
        assert_eq!(dialogue.view().closing, None);
        assert_eq!(dialogue.view().page, 0);
    }

    #[test]
    fn the_frame_6000_line_fits_one_page_and_reveals_all_its_characters() {
        let text =
            units("Listen, King Kai, can't you run any faster? We're not making very good time!");
        let mut dialogue = DialogueBox::new(&text, None);
        let view = dialogue.view();
        assert_eq!(view.page_count, 1);
        assert_eq!(view.lines.len(), 1);
        open_box(&mut dialogue);
        tick(&mut dialogue, &idle(), 76);
        assert_eq!(dialogue.view().revealed, 76);
        assert!(!dialogue.is_finished());
    }

    #[test]
    fn a_press_on_the_last_full_page_closes_the_box_eight_ticks_later() {
        let mut dialogue = DialogueBox::new(&units("Hi"), None);
        open_box(&mut dialogue);
        tick(&mut dialogue, &idle(), 2);
        assert!(!dialogue.step(&press()));
        assert_eq!(dialogue.view().closing, Some(0));
        for expected in 1..CLOSE_TICKS {
            assert!(!dialogue.step(&idle()), "still closing at +{expected}");
            assert_eq!(dialogue.view().closing, Some(expected));
        }
        assert!(dialogue.step(&idle()));
        assert!(dialogue.is_finished());
    }

    #[test]
    fn a_press_during_the_reveal_is_lost_and_does_not_close_the_box_when_the_page_fills() {
        let mut dialogue = DialogueBox::new(&units("Hi"), None);
        open_box(&mut dialogue);
        assert!(!dialogue.step(&press()));
        assert_eq!(dialogue.view().revealed, 2);
        assert!(!dialogue.step(&idle()));
        assert_eq!(dialogue.view().closing, None);
        assert!(!dialogue.is_finished());
    }

    #[test]
    fn a_held_advance_button_is_read_only_on_its_edge() {
        let mut dialogue = DialogueBox::new(&units("A\nB\nC\nD\nE"), None);
        open_box(&mut dialogue);
        tick(&mut dialogue, &idle(), 3);
        let mut held = GameInput::default();
        for _ in 0..30 {
            held.advance(ADVANCE_BUTTON.mask());
            dialogue.step(&held);
        }
        assert_eq!(
            dialogue.view().page,
            1,
            "a held A turns the page once, on its edge"
        );
        assert_eq!(
            dialogue.view().revealed,
            1,
            "the second page is revealed, not closed"
        );
        assert_eq!(dialogue.view().closing, None);
    }

    #[test]
    fn line_breaks_page_the_text_by_lines_per_page() {
        let text = units("A\nB\nC\nD\nE");
        let mut dialogue = DialogueBox::new(&text, None);
        let view = dialogue.view();
        assert_eq!(view.page_count, 2);
        assert_eq!(view.lines, ["A", "B", "C", "D"]);
        open_box(&mut dialogue);
        tick(&mut dialogue, &idle(), 4);
        assert!(!dialogue.step(&press()));
        let second = dialogue.view();
        assert_eq!(second.page, 1);
        assert_eq!(second.lines, ["E"]);
        assert_eq!(second.revealed, 0);
        tick(&mut dialogue, &idle(), 1);
        assert_eq!(dialogue.view().revealed, 0, "the page turn pauses one tick");
        tick(&mut dialogue, &idle(), 1);
        assert_eq!(dialogue.view().revealed, 1);
        assert!(!dialogue.step(&press()));
        assert_eq!(dialogue.view().closing, Some(0));
    }

    #[test]
    fn a_0x0b_unit_splits_the_record_into_pages_the_advance_button_turns() {
        let text = units("Wait a second!\u{b}You still have your body!\u{b}Please, go ahead!");
        let mut dialogue = DialogueBox::new(&text, None);
        let view = dialogue.view();
        assert_eq!(view.page_count, 3, "0x0B separates three pages");
        assert_eq!(view.lines, ["Wait a second!"]);
        open_box(&mut dialogue);
        tick(&mut dialogue, &idle(), 14);
        assert!(!dialogue.step(&press()));
        assert_eq!(
            dialogue.view().page,
            1,
            "the first press turns to the second page"
        );
        tick(&mut dialogue, &idle(), 1 + 25);
        assert!(!dialogue.step(&press()));
        assert_eq!(dialogue.view().page, 2);
        tick(&mut dialogue, &idle(), 1 + 17);
        assert!(!dialogue.step(&press()));
        assert_eq!(
            dialogue.view().closing,
            Some(0),
            "the last page's press closes the box"
        );
    }

    #[test]
    fn a_b_press_during_the_reveal_closes_the_box_seven_ticks_after_it() {
        let mut dialogue = DialogueBox::new(&units("Hi there, a long line"), None);
        open_box(&mut dialogue);
        tick(&mut dialogue, &idle(), 3);
        assert!(!dialogue.step(&cancel()));
        assert_eq!(dialogue.view().closing, Some(1));
        for _ in 0..6 {
            assert!(!dialogue.step(&idle()));
        }
        assert!(dialogue.step(&idle()), "gone seven ticks after the B press");
    }

    #[test]
    fn a_b_press_during_the_open_closes_it_on_the_open_counter() {
        let mut dialogue = DialogueBox::new(&units("Hi"), None);
        tick(&mut dialogue, &idle(), 2);
        assert!(
            !dialogue.step(&cancel()),
            "the counter is 3, so the box is up two more ticks"
        );
        assert!(!dialogue.step(&idle()));
        assert!(dialogue.step(&idle()));
    }

    #[test]
    fn a_b_press_on_a_full_page_ignores_the_advance_and_ends_the_box() {
        let mut dialogue = DialogueBox::new(&units("Hi\u{b}Second"), None);
        open_box(&mut dialogue);
        tick(&mut dialogue, &idle(), 2);
        assert!(!dialogue.step(&cancel()));
        assert_eq!(dialogue.view().page, 0, "B does not turn the page");
        assert_eq!(dialogue.view().closing, Some(1));
        tick(&mut dialogue, &idle(), 7);
        assert!(dialogue.is_finished());
    }

    #[test]
    fn a_caret_after_the_prefixes_is_not_drawn_and_sets_the_centred_layout() {
        let text = units("@^You have died!");
        let dialogue = DialogueBox::new(&text, None);
        let view = dialogue.view();
        assert_eq!(dialogue.origin_y(), Some(0x50));
        assert!(view.centred);
        assert_eq!(view.lines, ["You have died!"]);
    }

    #[test]
    fn a_leading_prefix_sets_the_origin_and_is_not_drawn() {
        let mut text = vec![0x23];
        text.extend(units("Hi"));
        let dialogue = DialogueBox::new(&text, Some(3));
        assert_eq!(dialogue.origin_y(), Some(0x78));
        assert_eq!(dialogue.speaker(), Some(3));
        assert_eq!(dialogue.view().lines, ["Hi"]);
    }

    #[test]
    fn prefixes_are_consumed_in_box_code_order() {
        let (origin, rest) = strip_prefixes(&[0x40, 0x21, 0x41]);
        assert_eq!(origin, Some(0x50));
        assert_eq!(rest, &[0x21, 0x41]);
        assert_eq!(strip_prefixes(&[0x41]).0, None);
    }

    #[test]
    fn colour_units_and_the_entry_end_are_not_drawn() {
        let text = [0x08, 0x07, 0x41, 0x08, 0x02, 0x0B, 0x42];
        let dialogue = DialogueBox::new(&text, None);
        assert_eq!(dialogue.view().lines, ["A"]);
    }

    #[test]
    fn empty_text_is_finished_at_once() {
        let mut dialogue = DialogueBox::new(&[], None);
        assert!(dialogue.is_finished());
        assert!(dialogue.step(&idle()));
    }

    #[test]
    fn goku_expressions_select_the_portrait_indexes_from_the_table() {
        assert_eq!(portrait_index(&GOKU_ENTRY, 1), Some(0x39));
        assert_eq!(portrait_index(&GOKU_ENTRY, 3), Some(0x38));
        assert_eq!(portrait_index(&GOKU_ENTRY, 0), None);
        assert_eq!(portrait_index(&GOKU_ENTRY, 7), None);
        assert_eq!(portrait_index(&GOKU_ENTRY[..10], 2), None);
    }

    #[test]
    fn the_frame_geometry_matches_the_measured_sprites() {
        assert_eq!(BOX_X + TEXT_PANEL_WIDTH, PORTRAIT_X);
        assert_eq!(FRAME_WIDTH, 224);
        assert_eq!(BOX_Y + TEXT_PANEL_HEIGHT, 152);
    }

    #[test]
    fn a_host_can_set_the_speaker_and_portrait() {
        let text = units("Hi");
        let mut dialogue = DialogueBox::new(&text, None);
        assert_eq!(dialogue.portrait(), None);
        dialogue.set_speaker(Some(0));
        dialogue.set_portrait(portrait_index(&GOKU_ENTRY, 1));
        assert_eq!(dialogue.speaker(), Some(0));
        assert_eq!(dialogue.portrait(), Some(0x39));
        assert_eq!(dialogue.view().portrait, Some(0x39));
    }

    #[test]
    fn the_listen_line_shows_goku_when_the_host_sets_him() {
        let text = units("Listen, King Kai");
        let mut dialogue = DialogueBox::new(&text, None);
        dialogue.set_speaker(Some(0));
        dialogue.set_portrait(portrait_index(&GOKU_ENTRY, 1));
        let view = dialogue.view();
        assert_eq!(view.speaker, Some(0));
        assert_eq!(view.portrait, Some(0x39));
    }

    #[test]
    fn the_portrait_table_reads_the_extracted_expressions() {
        let table = PortraitTable::from_json(PORTRAITS).expect("portraits.json parses");
        assert_eq!(table.expression(0, 1), Some(0x39));
        assert_eq!(table.expression(0, 3), Some(0x38));
        assert_eq!(table.expression(0, 0), None);
        assert_eq!(table.expression(0, 7), None);
        assert_eq!(table.expression(200, 1), None);
    }

    #[test]
    fn the_mode_byte_selects_a_leader_expression_or_a_direct_portrait() {
        let table = PortraitTable::from_json(PORTRAITS).expect("portraits.json parses");
        assert_eq!(face_for_mode(0, Some(0), &table), None);
        assert_eq!(face_for_mode(7, Some(0), &table), None);
        assert_eq!(
            face_for_mode(2, Some(0), &table),
            Some(Face {
                speaker: Some(0),
                portrait: 0x39,
            })
        );
        assert_eq!(face_for_mode(2, None, &table), None);
        assert_eq!(
            face_for_mode(87, None, &table),
            Some(Face {
                speaker: None,
                portrait: 87,
            })
        );
        assert_eq!(
            face_for_mode(PORTRAIT_FIRST, None, &table).map(|f| f.portrait),
            Some(8)
        );
        assert_eq!(face_for_mode(163, None, &table), None);
    }

    #[test]
    fn resolve_origin_y_matches_0x08012012_mode_and_prefix_rules() {
        let hi = units("Hi");
        assert_eq!(resolve_origin_y(0, -1, &hi).0, ORIGIN_Y_BOTTOM);
        assert_eq!(resolve_origin_y(0, 10, &hi).0, ORIGIN_Y_BOTTOM);
        assert_eq!(resolve_origin_y(1, -1, &hi).0, ORIGIN_Y_TOP);
        assert_eq!(resolve_origin_y(1, 0, &hi).0, ORIGIN_Y_BOTTOM);
        assert_eq!(resolve_origin_y(2, -1, &hi).0, ORIGIN_Y_BOTTOM);
        assert_eq!(resolve_origin_y(87, -1, &hi).0, ORIGIN_Y_BOTTOM);
        assert_eq!(resolve_origin_y(2, 0, &hi).0, ORIGIN_Y_TOP);

        let top_override = units("!Hi");
        let (y, rest) = resolve_origin_y(2, -1, &top_override);
        assert_eq!(y, ORIGIN_Y_TOP);
        assert_eq!(rest, hi.as_slice());

        let mid_override = units("@Hi");
        assert_eq!(resolve_origin_y(0, -1, &mid_override).0, ORIGIN_Y_MIDDLE);
    }

    #[test]
    fn dialogue_command_kinds_and_leader_mutation_accessors_match_decomp() {
        assert_eq!(
            DialogueCommandKind::from_kind_byte(0),
            Some(DialogueCommandKind::Bytecode)
        );
        assert_eq!(
            DialogueCommandKind::from_kind_byte(2),
            Some(DialogueCommandKind::FormattedText)
        );
        assert_eq!(
            DialogueCommandKind::from_kind_byte(4),
            Some(DialogueCommandKind::PackedBytecode)
        );
        assert_eq!(
            DialogueCommandKind::from_kind_byte(6),
            Some(DialogueCommandKind::FormattedPoolText)
        );
        assert_eq!(DialogueCommandKind::from_kind_byte(5), None);

        assert!(!DialogueCommandKind::Bytecode.waits_for_box());
        assert!(!DialogueCommandKind::PackedBytecode.waits_for_box());
        assert!(DialogueCommandKind::FormattedText.waits_for_box());
        assert!(DialogueCommandKind::FormattedPoolText.waits_for_box());
        assert_eq!(DialogueCommandKind::Bytecode.payload_offset(), 3);
        assert_eq!(DialogueCommandKind::PackedBytecode.payload_offset(), 4);
        assert_eq!(DialogueCommandKind::FormattedText.payload_offset(), 8);
        assert_eq!(DialogueCommandKind::FormattedPoolText.payload_offset(), 8);

        assert_eq!(
            LeaderMutationAccessor::from_accessor(149),
            Some(LeaderMutationAccessor::SetActiveLeaderSlot)
        );
        assert_eq!(
            LeaderMutationAccessor::from_accessor(208),
            Some(LeaderMutationAccessor::SetLeaderCharacterId)
        );
        assert_eq!(
            LeaderMutationAccessor::from_accessor(157),
            Some(LeaderMutationAccessor::SetRecordCharacterByKey)
        );
        assert_eq!(
            LeaderMutationAccessor::from_accessor(141),
            Some(LeaderMutationAccessor::OpenCharacterSelect)
        );
        assert_eq!(LeaderMutationAccessor::from_accessor(22), None);
    }

    #[test]
    fn dialogue_box_from_mode_applies_leader_and_direct_portraits() {
        let table = PortraitTable::from_json(PORTRAITS).expect("portraits.json parses");
        let goku_box = DialogueBox::from_mode(&units("Hi"), 2, Some(2), &table);
        assert_eq!(goku_box.speaker(), Some(2));
        assert_eq!(goku_box.portrait(), Some(0x39));

        let kai_box = DialogueBox::from_mode(&units("Hi"), 87, Some(2), &table);
        assert_eq!(kai_box.speaker(), None);
        assert_eq!(kai_box.portrait(), Some(87));

        let narration_box = DialogueBox::from_mode(&units("Hi"), 0, Some(2), &table);
        assert_eq!(narration_box.speaker(), None);
        assert_eq!(narration_box.portrait(), None);
    }
}
