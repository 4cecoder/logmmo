//! The sequence (cutscene) runner. A sequence is one script package: a base table whose entry `i`
//! is the address of a record (or a control word), and whose records name the next entry. The
//! records are extracted to `assets/text/sequences.json` by `extract-sequences`; this module reads
//! that file and walks it one frame at a time. Text records drive `dialogue::DialogueBox`; the other
//! kinds are handed to a `SequenceHost`. The layouts, the call chain, and what is still open are in
//! `docs/re/dialogue.md` (Sequences).

use crate::dialogue::{DialogueBox, DialogueView, Face, PortraitTable, face_for_mode};
use crate::dialogue_text::NEWLINE;
use crate::input::GameInput;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;

/// How deep nested packages may go before `SequenceError::CallDepth`. The original has no limit
/// (it nests C frames); a real chain is a few packages deep.
const MAX_CALL_DEPTH: usize = 32;

/// Records one `step` may pass through without waiting. Real sequences use a few dozen; a jump
/// cycle that never waits is reported as `SequenceError::Stalled`.
const MAX_RECORDS_PER_STEP: usize = 10_000;

/// The record kinds the runner `0x080124F8` dispatches through its handler table at `0x080728A0`.
/// The codes are the record's byte at +2. Confirmed for the handler addresses and for the layout of
/// each kind's fields; the behaviour of the bytecode kinds is the host's to define (open).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordKind {
    /// Kind 0: bytecode at +3. It may set the next entry (a branch); see `Progress::Jump`.
    Bytecode,
    /// Kind 1: inline UTF-16 text at +4, drawn in a text box.
    Text,
    /// Kind 2: a 32-bit size at +4, bytecode at +8 that computes the arguments of the text.
    FormattedText,
    /// Kind 3: inline UTF-16 choice lines at +4, one per line.
    Choice,
    /// Kind 4: a packed bytecode stream at +4. The host unpacks it.
    Packed,
    /// Kind 5: a pool line at +4 (packed operand; see `dialogue_text::LineRef`), an 8-byte record.
    PoolText,
    /// Kind 6: a pool line at +4 and bytecode at +8 that computes the printf arguments.
    FormattedPoolText,
    /// Kind 7: a base table address at +4. The runner switches to that package from entry 0.
    Subsequence,
}

impl RecordKind {
    #[must_use]
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Bytecode,
            1 => Self::Text,
            2 => Self::FormattedText,
            3 => Self::Choice,
            4 => Self::Packed,
            5 => Self::PoolText,
            6 => Self::FormattedPoolText,
            7 => Self::Subsequence,
            _ => return None,
        })
    }

    /// The record's code byte at +2.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Bytecode => 0,
            Self::Text => 1,
            Self::FormattedText => 2,
            Self::Choice => 3,
            Self::Packed => 4,
            Self::PoolText => 5,
            Self::FormattedPoolText => 6,
            Self::Subsequence => 7,
        }
    }

    /// Whether the kind shows a text box (kinds 1 and 5; kind 3 is a menu, not a box).
    #[must_use]
    pub fn is_box_text(self) -> bool {
        matches!(self, Self::Text | Self::PoolText)
    }
}

/// One record of a sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Record {
    /// ROM address of the record.
    pub address: u32,
    /// The entry index this record was reached by.
    pub index: u16,
    pub kind: RecordKind,
    /// The entry the runner moves to after this record (the record's first u16).
    pub next: u16,
    /// The byte at +3. For text kinds it is the placement mode (`docs/re/dialogue.md`).
    pub mode: u8,
    /// Text units for the text kinds and choices, resolved from the dialogue pools or inline.
    /// Empty for the other kinds.
    pub units: Vec<u16>,
    /// Every byte of the record as extracted (see `extract-sequences` for how its end was found).
    pub bytes: Vec<u8>,
    /// For `Subsequence`, the package the record jumps to.
    pub package: Option<u16>,
}

impl Record {
    /// The bytes the host runs for this record: bytecode at +3 (kind 0), +8 (kinds 2 and 6), or the
    /// packed stream at +4 (kind 4). Empty for the text and subsequence kinds.
    #[must_use]
    pub fn program(&self) -> &[u8] {
        let start = match self.kind {
            RecordKind::Bytecode => 3,
            RecordKind::FormattedText | RecordKind::FormattedPoolText => 8,
            RecordKind::Packed => 4,
            RecordKind::Text
            | RecordKind::Choice
            | RecordKind::PoolText
            | RecordKind::Subsequence => {
                return &[];
            }
        };
        self.bytes.get(start..).unwrap_or(&[])
    }

    /// The choice lines of a `Choice` record: `units` split at the newline unit.
    #[must_use]
    pub fn choice_lines(&self) -> Vec<Vec<u16>> {
        self.units
            .split(|&unit| unit == NEWLINE)
            .map(<[u16]>::to_vec)
            .collect()
    }
}

/// One entry of a sequence's base table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Entry {
    Record(Record),
    /// A control word (high halfword zero). The runner ends the sequence here.
    Control(u32),
    /// A word that is neither a control word nor a ROM address. The runner refuses to run it.
    Invalid(u32),
}

/// One sequence: a package and its entries by index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sequence {
    package: u16,
    address: u32,
    entries: BTreeMap<u16, Entry>,
}

impl Sequence {
    #[must_use]
    pub fn package(&self) -> u16 {
        self.package
    }

    /// ROM address of the package's base table.
    #[must_use]
    pub fn address(&self) -> u32 {
        self.address
    }

    #[must_use]
    pub fn entry(&self, index: u16) -> Option<&Entry> {
        self.entries.get(&index)
    }

    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.entries.values().filter_map(|entry| match entry {
            Entry::Record(record) => Some(record),
            Entry::Control(_) | Entry::Invalid(_) => None,
        })
    }
}

/// Every extracted sequence, by package index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SequenceSet {
    sequences: BTreeMap<u16, Sequence>,
}

#[derive(Debug)]
pub enum SequenceError {
    /// The JSON does not have the extracted layout.
    Json(serde_json::Error),
    /// A hex field is malformed.
    Hex(String),
    /// A record kind code is not 0 to 7.
    UnknownKind(u8),
    /// A record's kind needs a field the file did not give.
    MissingField {
        package: u16,
        index: u16,
        field: &'static str,
    },
    /// A package the runner was asked for is not in the set.
    UnknownPackage(u16),
    /// The runner reached an index the package does not have.
    MissingEntry { package: u16, index: u16 },
    /// The runner reached an entry that is neither a record nor a control word.
    InvalidEntry { package: u16, index: u16 },
    /// Records kept the runner from waiting for more than `MAX_RECORDS_PER_STEP` records.
    Stalled { package: u16, index: u16 },
    /// Nested packages went deeper than `MAX_CALL_DEPTH`.
    CallDepth { package: u16 },
}

impl fmt::Display for SequenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(f, "sequence file: {error}"),
            Self::Hex(text) => write!(f, "malformed hex field {text:?}"),
            Self::UnknownKind(code) => write!(f, "record kind {code} is not 0 to 7"),
            Self::MissingField {
                package,
                index,
                field,
            } => write!(f, "package {package} entry {index} has no {field}"),
            Self::UnknownPackage(package) => write!(f, "package {package} is not in the set"),
            Self::MissingEntry { package, index } => {
                write!(f, "package {package} has no entry {index}")
            }
            Self::InvalidEntry { package, index } => {
                write!(f, "package {package} entry {index} is not a record")
            }
            Self::Stalled { package, index } => {
                write!(
                    f,
                    "package {package} stalls at entry {index} without waiting"
                )
            }
            Self::CallDepth { package } => {
                write!(
                    f,
                    "package {package} is nested deeper than {MAX_CALL_DEPTH}"
                )
            }
        }
    }
}

impl std::error::Error for SequenceError {}

impl From<serde_json::Error> for SequenceError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

#[derive(Deserialize)]
struct FileRaw {
    sequences: Vec<SequenceRaw>,
}

#[derive(Deserialize)]
struct SequenceRaw {
    package: u16,
    address: String,
    entries: Vec<EntryRaw>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum EntryRaw {
    Control { index: u16, control: String },
    Invalid { index: u16, invalid: String },
    Record(RecordRaw),
}

#[derive(Deserialize)]
struct RecordRaw {
    index: u16,
    address: String,
    kind: u8,
    next: u16,
    mode: u8,
    bytes: String,
    #[serde(default)]
    units: Option<Vec<u16>>,
    #[serde(default)]
    package: Option<u16>,
}

impl SequenceSet {
    /// Parses the file written by `extract-sequences`.
    ///
    /// # Errors
    /// Fails on malformed JSON, hex, or record kinds, and on a record whose kind needs a field the
    /// file does not have.
    pub fn from_json(text: &str) -> Result<Self, SequenceError> {
        let file: FileRaw = serde_json::from_str(text)?;
        let mut sequences = BTreeMap::new();
        for raw in file.sequences {
            let sequence = parse_sequence(raw)?;
            sequences.insert(sequence.package, sequence);
        }
        Ok(Self { sequences })
    }

    #[must_use]
    pub fn sequence(&self, package: u16) -> Option<&Sequence> {
        self.sequences.get(&package)
    }

    /// The package and record at a ROM address, if any package holds one there.
    #[must_use]
    pub fn record_at(&self, address: u32) -> Option<(u16, &Record)> {
        self.sequences.values().find_map(|sequence| {
            sequence
                .records()
                .find(|record| record.address == address)
                .map(|record| (sequence.package, record))
        })
    }

    pub fn packages(&self) -> impl Iterator<Item = u16> + '_ {
        self.sequences.keys().copied()
    }
}

fn parse_sequence(raw: SequenceRaw) -> Result<Sequence, SequenceError> {
    let package = raw.package;
    let mut entries = BTreeMap::new();
    for entry in raw.entries {
        match entry {
            EntryRaw::Control { index, control } => {
                entries.insert(index, Entry::Control(parse_hex_word(&control)?));
            }
            EntryRaw::Invalid { index, invalid } => {
                entries.insert(index, Entry::Invalid(parse_hex_word(&invalid)?));
            }
            EntryRaw::Record(record) => {
                let index = record.index;
                let parsed = parse_record(package, record)?;
                entries.insert(index, Entry::Record(parsed));
            }
        }
    }
    Ok(Sequence {
        package,
        address: parse_hex_word(&raw.address)?,
        entries,
    })
}

fn parse_record(package: u16, raw: RecordRaw) -> Result<Record, SequenceError> {
    let kind = RecordKind::from_code(raw.kind).ok_or(SequenceError::UnknownKind(raw.kind))?;
    let units = match kind {
        RecordKind::Text
        | RecordKind::Choice
        | RecordKind::PoolText
        | RecordKind::FormattedPoolText => raw.units.ok_or(SequenceError::MissingField {
            package,
            index: raw.index,
            field: "units",
        })?,
        _ => Vec::new(),
    };
    let target = match kind {
        RecordKind::Subsequence => Some(raw.package.ok_or(SequenceError::MissingField {
            package,
            index: raw.index,
            field: "package",
        })?),
        _ => None,
    };
    Ok(Record {
        address: parse_hex_word(&raw.address)?,
        index: raw.index,
        kind,
        next: raw.next,
        mode: raw.mode,
        units,
        bytes: parse_hex(&raw.bytes)?,
        package: target,
    })
}

fn parse_hex_word(text: &str) -> Result<u32, SequenceError> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(digits, 16).map_err(|_| SequenceError::Hex(text.to_owned()))
}

fn parse_hex(text: &str) -> Result<Vec<u8>, SequenceError> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return Err(SequenceError::Hex(text.to_owned()));
    }
    (0..text.len())
        .step_by(2)
        .map(|at| {
            u8::from_str_radix(&text[at..at + 2], 16)
                .map_err(|_| SequenceError::Hex(text.to_owned()))
        })
        .collect()
}

/// What the host reports for a record it was given.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Progress {
    /// Still running; the runner stays on this record.
    Pending,
    /// Finished; the runner moves to the record's `next` entry (or entry 0 after a subsequence).
    Done,
    /// Finished, and the next entry is this index (a bytecode branch).
    Jump(u16),
    /// A kind 6 record's formatted line: the runner shows it in a text box (the face is picked by
    /// `mode`, as for a text record), and moves to the record's `next` entry when the box closes.
    Text { mode: u8, units: Vec<u16> },
    /// The record starts package `package` as a nested call (accessors 181-184, confirmed: the
    /// original's `scene_push` runs the pushed sequence to its end before the caller's bytecode
    /// resumes). The runner walks that package to its end, then polls the host again, and the
    /// host resumes the record that asked.
    Call(u16),
}

/// Something the runner reports a non-text record to. The host runs the bytecode, shows the choice,
/// and answers `poll` until the record is finished. The default answers `Done` at once, so a host
/// that ignores a record simply lets the sequence move on.
pub trait SequenceHost {
    fn start(&mut self, event: SequenceEvent);

    fn poll(&mut self) -> Progress {
        Progress::Done
    }

    /// Called once when a package started by `Progress::Call` has ended, before the host is polled
    /// again for the record that asked for it. The default does nothing.
    fn call_finished(&mut self) {}
}

/// A non-text record the runner has reached.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SequenceEvent {
    /// Kind 0, 2, 4, or 6: bytecode (or a packed stream) for the host to run.
    Script {
        index: u16,
        kind: RecordKind,
        program: Vec<u8>,
    },
    /// Kind 3: choice lines (text units, one vector per line).
    Choice { index: u16, lines: Vec<Vec<u16>> },
    /// Kind 7: the runner now runs `package` from entry 0.
    Subsequence { index: u16, package: u16 },
}

/// Whether the sequence has ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequenceStatus {
    Running,
    /// The runner reached a control word (inferred: the end of the sequence).
    Finished,
}

#[derive(Debug)]
enum Active {
    Text {
        dialogue: DialogueBox,
        next: u16,
        pending_choice: Option<(u16, Vec<Vec<u16>>)>,
    },
    Host { next: u16 },
}

/// Splits a `Text`/`PoolText` record into `(pre_choice_units, choice_lines)` when its final page
/// (after the last `0x0B` page break, if any) contains an interactive `-` choice menu (>= 2 items).
fn split_pool_choice(units: &[u16]) -> Option<(Vec<u16>, Vec<Vec<u16>>)> {
    const PAGE_BREAK: u16 = 0x0B;
    let (pre, tail) = match units.iter().rposition(|&u| u == PAGE_BREAK) {
        Some(pos) => (&units[..pos], &units[pos + 1..]),
        None => (&[][..], units),
    };
    let lines = crate::choice::split_lines(tail);
    if crate::choice::ChoiceMenu::new(&lines).item_count() >= 2 {
        Some((pre.to_vec(), lines))
    } else {
        None
    }
}

/// Walks one sequence, one frame per `step`.
#[derive(Debug)]
pub struct SequenceRunner<'a> {
    set: &'a SequenceSet,
    package: u16,
    cursor: u16,
    active: Option<Active>,
    finished: bool,
    speaker: Option<u8>,
    leader: Option<u8>,
    portraits: PortraitTable,
    /// The package a `Progress::Call` started, while it runs. Only the innermost one steps.
    child: Option<Box<SequenceRunner<'a>>>,
    /// 0 for the package the caller started; one more for each nested call above it.
    depth: usize,
    /// A raw bytecode program (a zone's), not a package: it has no entries to walk. See `for_program`.
    program: bool,
    /// The next box this runner makes waits `LEAD_TICKS` first: set by `lead_next_box` and by each box
    /// that closes (`DialogueBox::with_lead`).
    lead: bool,
}

impl<'a> SequenceRunner<'a> {
    /// # Errors
    /// Fails if `package` is not in `set`.
    pub fn new(set: &'a SequenceSet, package: u16) -> Result<Self, SequenceError> {
        if set.sequence(package).is_none() {
            return Err(SequenceError::UnknownPackage(package));
        }
        Ok(Self {
            set,
            package,
            cursor: 0,
            active: None,
            finished: false,
            speaker: None,
            leader: None,
            portraits: PortraitTable::default(),
            child: None,
            depth: 0,
            program: false,
            lead: false,
        })
    }

    /// A runner for a raw bytecode program that belongs to no package (a bytecode zone's program,
    /// `docs/re/area-spawns.md` section 7). The host must be started with the program
    /// (`SequenceHost::start`, a `Script` event of kind 0) before the first step. The runner then
    /// waits on that record like any other, walks a package the program calls and resumes it, and
    /// finishes when the program ends. A jump the program's result would name is not followed: a
    /// program has no entries. `package()` reads 0 for this runner.
    #[must_use]
    pub fn for_program(set: &'a SequenceSet) -> Self {
        Self {
            set,
            package: 0,
            cursor: 0,
            active: Some(Active::Host { next: 0 }),
            finished: false,
            speaker: None,
            leader: None,
            portraits: PortraitTable::default(),
            child: None,
            depth: 0,
            program: true,
            lead: false,
        }
    }

    /// Sets the speaker (character id) for text boxes that start after this call. Open: no record
    /// names a speaker, so the host decides; a text box already on screen keeps its speaker.
    pub fn set_speaker(&mut self, speaker: Option<u8>) {
        self.speaker = speaker;
    }

    /// The speaker that the next text box will show, unless its record names a face (see
    /// `set_leader`).
    #[must_use]
    pub fn speaker(&self) -> Option<u8> {
        self.speaker
    }

    /// Sets the leader's character id. Text records with mode 1 to 6 show that character's
    /// expression (`dialogue::face_for_mode`, confirmed rule); the id itself is the host's. Without a
    /// leader those records show no portrait.
    pub fn set_leader(&mut self, leader: Option<u8>) {
        self.leader = leader;
    }

    /// The leader's character id used for mode 1 to 6 faces.
    #[must_use]
    pub fn leader(&self) -> Option<u8> {
        self.leader
    }

    /// Sets the character table used for mode 1 to 6 faces (`assets/portraits/portraits.json`).
    /// Modes 8 to 162 are direct portrait indexes and need no table.
    pub fn set_portraits(&mut self, portraits: PortraitTable) {
        self.portraits = portraits;
    }

    /// The face a text record with this mode byte shows, with the runner's leader and table.
    #[must_use]
    pub fn face_for(&self, mode: u8) -> Option<Face> {
        face_for_mode(mode, self.leader, &self.portraits)
    }

    /// The package the runner is in. It changes at a subsequence record.
    #[must_use]
    pub fn package(&self) -> u16 {
        self.package
    }

    /// The entry index the runner is on.
    #[must_use]
    pub fn cursor(&self) -> u16 {
        self.cursor
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// How many packages this runner is nested in: 0 for the package the caller started.
    #[must_use]
    pub fn call_depth(&self) -> usize {
        self.depth
    }

    /// The text box on screen, if a text record is active. A nested package's box is shown while it
    /// runs.
    #[must_use]
    pub fn dialogue(&self) -> Option<DialogueView> {
        if let Some(child) = self.child.as_ref() {
            return child.dialogue();
        }
        match &self.active {
            Some(Active::Text { dialogue, .. }) => Some(dialogue.view()),
            Some(Active::Host { .. }) | None => None,
        }
    }

    /// Advances the sequence one frame with the given input.
    ///
    /// # Errors
    /// Fails if the entry the runner reaches is missing or invalid, or if records keep the runner
    /// from waiting (see `SequenceError`).
    pub fn step<H: SequenceHost + ?Sized>(
        &mut self,
        input: &GameInput,
        host: &mut H,
    ) -> Result<SequenceStatus, SequenceError> {
        if self.finished {
            return Ok(SequenceStatus::Finished);
        }
        match self.active.take() {
            Some(Active::Text {
                mut dialogue,
                next,
                pending_choice,
            }) => {
                if dialogue.step(input) {
                    self.lead = true;
                    if let Some((index, lines)) = pending_choice {
                        host.start(SequenceEvent::Choice { index, lines });
                        match self.poll_host(input, host, next)? {
                            Some(cursor) => self.cursor = cursor,
                            None => {
                                self.wait_on_host(next);
                                return Ok(SequenceStatus::Running);
                            }
                        }
                    } else {
                        // A text record whose next entry is 0 ends the package when its box closes. Package
                        // 37 (a self-loop on entry 0) is the case: the emulator leaves the scene after A
                        // closes its box (`docs/re/story-harness.md`, blocker 8).
                        if next == 0 {
                            self.finished = true;
                            return Ok(SequenceStatus::Finished);
                        }
                        self.cursor = next;
                    }
                } else {
                    self.active = Some(Active::Text {
                        dialogue,
                        next,
                        pending_choice,
                    });
                    return Ok(SequenceStatus::Running);
                }
            }
            Some(Active::Host { next }) => match self.poll_host(input, host, next)? {
                Some(_) if self.program => {
                    self.finished = true;
                    return Ok(SequenceStatus::Finished);
                }
                Some(cursor) => self.cursor = cursor,
                None => {
                    self.wait_on_host(next);
                    return Ok(SequenceStatus::Running);
                }
            },
            None => {}
        }

        for _ in 0..MAX_RECORDS_PER_STEP {
            let set = self.set;
            let sequence = set
                .sequence(self.package)
                .ok_or(SequenceError::UnknownPackage(self.package))?;
            let record = match sequence.entry(self.cursor) {
                None => {
                    return Err(SequenceError::MissingEntry {
                        package: self.package,
                        index: self.cursor,
                    });
                }
                Some(Entry::Control(_)) => {
                    self.finished = true;
                    return Ok(SequenceStatus::Finished);
                }
                Some(Entry::Invalid(_)) => {
                    return Err(SequenceError::InvalidEntry {
                        package: self.package,
                        index: self.cursor,
                    });
                }
                Some(Entry::Record(record)) => record,
            };
            if record.kind.is_box_text() {
                if let Some((pre_units, choice_lines)) = split_pool_choice(&record.units) {
                    if pre_units.is_empty() {
                        host.start(SequenceEvent::Choice {
                            index: record.index,
                            lines: choice_lines,
                        });
                        match self.poll_host(input, host, record.next)? {
                            Some(cursor) => {
                                self.cursor = cursor;
                                continue;
                            }
                            None => {
                                self.wait_on_host(record.next);
                                return Ok(SequenceStatus::Running);
                            }
                        }
                    }
                    let dialogue = self.text_box(record.mode, &pre_units);
                    if !dialogue.is_finished() {
                        self.active = Some(Active::Text {
                            dialogue,
                            next: record.next,
                            pending_choice: Some((record.index, choice_lines)),
                        });
                        return Ok(SequenceStatus::Running);
                    }
                    host.start(SequenceEvent::Choice {
                        index: record.index,
                        lines: choice_lines,
                    });
                    match self.poll_host(input, host, record.next)? {
                        Some(cursor) => {
                            self.cursor = cursor;
                            continue;
                        }
                        None => {
                            self.wait_on_host(record.next);
                            return Ok(SequenceStatus::Running);
                        }
                    }
                }
                // The box is made this frame and first steps on the next one (the original's constructor
                // runs before its first update, `docs/re/dialogue.md`).
                let dialogue = self.text_box(record.mode, &record.units);
                if dialogue.is_finished() {
                    if record.next == 0 {
                        self.finished = true;
                        return Ok(SequenceStatus::Finished);
                    }
                    self.cursor = record.next;
                    continue;
                }
                self.active = Some(Active::Text {
                    dialogue,
                    next: record.next,
                    pending_choice: None,
                });
                return Ok(SequenceStatus::Running);
            }

            let next = record.next;
            let event = match record.kind {
                RecordKind::Subsequence => {
                    let package = record.package.ok_or(SequenceError::MissingField {
                        package: self.package,
                        index: record.index,
                        field: "package",
                    })?;
                    if set.sequence(package).is_none() {
                        return Err(SequenceError::UnknownPackage(package));
                    }
                    let event = SequenceEvent::Subsequence {
                        index: record.index,
                        package,
                    };
                    self.package = package;
                    self.cursor = 0;
                    event
                }
                RecordKind::Choice => SequenceEvent::Choice {
                    index: record.index,
                    lines: record.choice_lines(),
                },
                RecordKind::Bytecode
                | RecordKind::FormattedText
                | RecordKind::Packed
                | RecordKind::FormattedPoolText => SequenceEvent::Script {
                    index: record.index,
                    kind: record.kind,
                    program: record.program().to_vec(),
                },
                RecordKind::Text | RecordKind::PoolText => {
                    return Err(SequenceError::UnknownKind(record.kind.code()));
                }
            };
            let resume_at = if record.kind == RecordKind::Subsequence {
                0
            } else {
                next
            };
            host.start(event);
            match self.poll_host(input, host, resume_at)? {
                Some(cursor) => self.cursor = cursor,
                None => {
                    self.wait_on_host(resume_at);
                    return Ok(SequenceStatus::Running);
                }
            }
        }
        Err(SequenceError::Stalled {
            package: self.package,
            index: self.cursor,
        })
    }

    /// The next box this runner makes waits `LEAD_TICKS` (the first box of a talk, `docs/re/dialogue.md`).
    pub fn lead_next_box(&mut self) {
        self.lead = true;
    }

    /// The box for a text line: the speaker and face follow the record's mode (`face_for`).
    fn text_box(&mut self, mode: u8, units: &[u16]) -> DialogueBox {
        let face = self.face_for(mode);
        let speaker = face.and_then(|face| face.speaker).or(self.speaker);
        let mut dialogue = DialogueBox::new(units, speaker);
        dialogue.set_portrait(face.map(|face| face.portrait));
        if std::mem::take(&mut self.lead) {
            dialogue = dialogue.with_lead();
        }
        dialogue
    }

    /// Keeps the runner on its host record, unless `poll_host` has just put a text box in its place.
    fn wait_on_host(&mut self, next: u16) {
        if self.active.is_none() {
            self.active = Some(Active::Host { next });
        }
    }

    /// Waits on a record the host is running. A nested package (`Progress::Call`) is walked first,
    /// one step per frame with the same input, and the host is polled again when it ends. Returns
    /// the cursor to move to, or `None` while the record still runs.
    fn poll_host<H: SequenceHost + ?Sized>(
        &mut self,
        input: &GameInput,
        host: &mut H,
        next: u16,
    ) -> Result<Option<u16>, SequenceError> {
        for _ in 0..MAX_RECORDS_PER_STEP {
            if let Some(child) = self.child.as_mut() {
                if child.step(input, host)? == SequenceStatus::Running {
                    return Ok(None);
                }
                self.child = None;
                host.call_finished();
            }
            match host.poll() {
                Progress::Pending => return Ok(None),
                Progress::Done => return Ok(Some(next)),
                Progress::Jump(index) => return Ok(Some(index)),
                Progress::Text { mode, units } => {
                    // The box holds the record. `wait_on_host` must not replace it with a host wait.
                    let dialogue = self.text_box(mode, &units);
                    self.active = Some(Active::Text {
                        dialogue,
                        next,
                        pending_choice: None,
                    });
                    return Ok(None);
                }
                Progress::Call(package) => {
                    self.child = Some(Box::new(self.nested(package)?));
                }
            }
        }
        Err(SequenceError::Stalled {
            package: self.package,
            index: self.cursor,
        })
    }

    /// A runner for a nested package, with this runner's speaker, leader and portrait table.
    fn nested(&self, package: u16) -> Result<SequenceRunner<'a>, SequenceError> {
        if self.depth >= MAX_CALL_DEPTH {
            return Err(SequenceError::CallDepth {
                package: self.package,
            });
        }
        let mut child = SequenceRunner::new(self.set, package)?;
        child.depth = self.depth + 1;
        child.speaker = self.speaker;
        child.leader = self.leader;
        child.portraits = self.portraits.clone();
        Ok(child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogue::{ADVANCE_BUTTON, CLOSE_TICKS, LEAD_TICKS, OPEN_TICKS};

    /// The extracted sequences (`assets/text/sequences.json`). The tests never read the ROM.
    const SEQUENCES: &str = include_str!("../../../assets/text/sequences.json");
    /// Package 38: "Listen, King Kai" is its entry 5 (ROM 0x087804C0).
    const LISTEN_PACKAGE: u16 = 38;
    const LISTEN_ADDRESS: u32 = 0x0878_04C0;
    const LISTEN_TEXT: &str =
        "Listen, King Kai, can't you run any faster? We're not making very good time!";
    /// Package 4 is the fixed start; its entry 18 is a subsequence record that jumps to package 38.
    const START_PACKAGE: u16 = 4;

    /// Records what the runner reports and answers every poll with `Done`.
    #[derive(Default)]
    struct LogHost {
        events: Vec<SequenceEvent>,
    }

    impl SequenceHost for LogHost {
        fn start(&mut self, event: SequenceEvent) {
            self.events.push(event);
        }
    }

    /// Holds each non-text record for a number of polls, then reports `Done`.
    struct SlowHost {
        polls_left: u32,
        events: Vec<SequenceEvent>,
    }

    impl SequenceHost for SlowHost {
        fn start(&mut self, event: SequenceEvent) {
            self.events.push(event);
            self.polls_left = 3;
        }

        fn poll(&mut self) -> Progress {
            if self.polls_left > 0 {
                self.polls_left -= 1;
                Progress::Pending
            } else {
                Progress::Done
            }
        }
    }

    fn set() -> SequenceSet {
        SequenceSet::from_json(SEQUENCES).expect("sequences.json parses")
    }

    /// A scripted player: A is pressed on every other frame, so a box both reveals and advances.
    fn scripted_input(frame: u32) -> GameInput {
        if frame.is_multiple_of(2) {
            GameInput::from_current_bits(ADVANCE_BUTTON.mask())
        } else {
            GameInput::from_current_bits(0)
        }
    }

    /// Steps until the runner finishes or `limit` frames pass. Returns the entry index of each text
    /// box the runner showed, in order, and the frame count.
    fn run_to_end(
        runner: &mut SequenceRunner<'_>,
        host: &mut impl SequenceHost,
        limit: u32,
    ) -> (Vec<u16>, u32) {
        let mut boxes = Vec::new();
        for frame in 0..limit {
            let status = runner
                .step(&scripted_input(frame), host)
                .expect("sequence steps");
            if runner.dialogue().is_some() && boxes.last() != Some(&runner.cursor()) {
                boxes.push(runner.cursor());
            }
            if status == SequenceStatus::Finished {
                return (boxes, frame + 1);
            }
        }
        panic!("sequence did not finish within {limit} frames");
    }

    fn text_units(text: &str) -> Vec<u16> {
        text.bytes().map(u16::from).collect()
    }

    #[test]
    fn a_branch_target_past_a_control_word_is_in_the_table() {
        // Package 9: entry 2 is a control word, but a bytecode branch from entry 0 names entry 3
        // (`docs/re/dialogue.md`, Sequences). The table holds entries 3 and 4 after the control.
        let set = set();
        let sequence = set.sequence(9).expect("package 9 present");
        assert!(matches!(sequence.entry(2), Some(Entry::Control(_))));
        let Some(Entry::Record(record)) = sequence.entry(3) else {
            panic!("entry 3 is a record: {:?}", sequence.entry(3));
        };
        assert_eq!(record.kind, RecordKind::Bytecode);
        assert_eq!(record.next, 4);
        assert!(matches!(sequence.entry(4), Some(Entry::Record(_))));
    }

    #[test]
    fn a_bytecode_branch_past_the_first_end_is_part_of_the_record() {
        // Package 32, entry 0: `push 82; read 27; jump_if_zero` lands on `push 2; end` after the
        // first `end` (program offset 9). The program runs to the second `end` at offset 13.
        let set = set();
        let Some(Entry::Record(record)) = set.sequence(32).and_then(|s| s.entry(0)) else {
            panic!("package 32 entry 0 is a record");
        };
        assert_eq!(record.kind, RecordKind::Bytecode);
        assert_eq!(record.program().len(), 14);
        assert_eq!(&record.program()[11..], &[0x00, 0x02, 0x11]);
    }

    #[test]
    fn the_listen_record_is_entry_five_of_package_38() {
        let set = set();
        let (package, record) = set.record_at(LISTEN_ADDRESS).expect("record present");
        assert_eq!(package, LISTEN_PACKAGE);
        assert_eq!(record.index, 5);
        assert_eq!(record.kind, RecordKind::PoolText);
        assert_eq!(record.mode, 2);
        assert_eq!(record.next, 6);
        assert_eq!(record.bytes.len(), 8);
        assert_eq!(record.units, text_units(LISTEN_TEXT));
    }

    #[test]
    fn the_fixed_start_reaches_the_listen_line_through_a_subsequence() {
        let set = set();
        let mut runner = SequenceRunner::new(&set, START_PACKAGE).expect("package 4 exists");
        let mut host = LogHost::default();
        let mut listen_shown = false;
        for frame in 0..200_000 {
            let input = scripted_input(frame);
            let status = runner.step(&input, &mut host).expect("sequence steps");
            if let Some(view) = runner.dialogue().filter(|view| view.lines == [LISTEN_TEXT]) {
                listen_shown = true;
                assert_eq!(runner.package(), LISTEN_PACKAGE);
                assert_eq!(view.page_count, 1);
                break;
            }
            if status == SequenceStatus::Finished {
                break;
            }
        }
        assert!(listen_shown, "the Listen line was not shown");
        assert!(host.events.contains(&SequenceEvent::Subsequence {
            index: 18,
            package: LISTEN_PACKAGE,
        }));
    }

    #[test]
    fn package_38_runs_to_its_control_word_with_a_scripted_player() {
        let set = set();
        let mut runner = SequenceRunner::new(&set, LISTEN_PACKAGE).expect("package 38 exists");
        let mut host = LogHost::default();
        let (boxes, frames) = run_to_end(&mut runner, &mut host, 50_000);
        assert!(runner.is_finished());
        assert_eq!(runner.cursor(), 17);
        assert!(frames > 0);
        assert_eq!(boxes, [1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 15]);
        let sequence = set.sequence(LISTEN_PACKAGE).expect("package 38");
        let text = sequence.entry(5).and_then(|entry| match entry {
            Entry::Record(record) => Some(record.units.clone()),
            Entry::Control(_) | Entry::Invalid(_) => None,
        });
        assert_eq!(text, Some(text_units(LISTEN_TEXT)));
        let scripted: Vec<(u16, RecordKind)> = host
            .events
            .iter()
            .filter_map(|event| match event {
                SequenceEvent::Script { index, kind, .. } => Some((*index, *kind)),
                _ => None,
            })
            .collect();
        assert_eq!(
            scripted,
            vec![
                (0, RecordKind::Bytecode),
                (2, RecordKind::Packed),
                (4, RecordKind::Bytecode),
                (6, RecordKind::Bytecode),
                (14, RecordKind::Bytecode),
                (16, RecordKind::Bytecode),
            ]
        );
    }

    #[test]
    fn a_slow_host_holds_the_runner_until_it_reports_done() {
        let set = set();
        let mut runner = SequenceRunner::new(&set, LISTEN_PACKAGE).expect("package 38 exists");
        let mut host = SlowHost {
            polls_left: 0,
            events: Vec::new(),
        };
        let (boxes, frames) = run_to_end(&mut runner, &mut host, 50_000);
        assert!(runner.is_finished());
        assert_eq!(boxes.len(), 11);
        assert_eq!(host.events.len(), 6);
        assert!(frames > 0);
    }

    #[test]
    fn a_text_box_is_made_one_frame_before_its_first_tick_and_closes_eight_ticks_after_the_press() {
        let line = SequenceSet::from_json(
            r#"{"sequences":[{"package":1,"address":"0x08000000","entries":[
                {"index":0,"address":"0x08000100","kind":1,"next":1,"mode":0,"extent":"unit-terminator","bytes":"0100","units":[72,105]},
                {"index":1,"control":"0x0000"}]}]}"#,
        )
        .expect("inline fixture parses");
        let mut runner = SequenceRunner::new(&line, 1).expect("package 1");
        let mut host = LogHost::default();
        let idle = GameInput::from_current_bits(0);
        let press = GameInput::from_current_bits(ADVANCE_BUTTON.mask());
        let made = runner.step(&idle, &mut host);
        assert!(matches!(made, Ok(SequenceStatus::Running)));
        assert_eq!(runner.dialogue().map(|view| view.revealed), Some(0));
        for _ in 1..OPEN_TICKS {
            assert!(matches!(
                runner.step(&idle, &mut host),
                Ok(SequenceStatus::Running)
            ));
        }
        assert_eq!(runner.dialogue().map(|view| view.revealed), Some(0));
        assert!(matches!(
            runner.step(&idle, &mut host),
            Ok(SequenceStatus::Running)
        ));
        assert_eq!(runner.dialogue().map(|view| view.revealed), Some(1));
        assert!(matches!(
            runner.step(&press, &mut host),
            Ok(SequenceStatus::Running)
        ));
        assert_eq!(runner.dialogue().map(|view| view.revealed), Some(2));
        assert!(matches!(
            runner.step(&idle, &mut host),
            Ok(SequenceStatus::Running)
        ));
        assert!(matches!(
            runner.step(&press, &mut host),
            Ok(SequenceStatus::Running)
        ));
        assert!(
            runner
                .dialogue()
                .is_some_and(|view| view.closing == Some(0))
        );
        for _ in 1..CLOSE_TICKS {
            let status = runner.step(&idle, &mut host);
            assert!(matches!(status, Ok(SequenceStatus::Running)));
        }
        let closed = runner.step(&idle, &mut host);
        assert!(matches!(closed, Ok(SequenceStatus::Finished)));
        assert!(runner.is_finished());
        assert!(host.events.is_empty());
    }

    #[test]
    fn a_talks_first_box_waits_the_lead_ticks_before_it_opens() {
        let line = SequenceSet::from_json(
            r#"{"sequences":[{"package":1,"address":"0x08000000","entries":[
                {"index":0,"address":"0x08000100","kind":1,"next":1,"mode":0,"extent":"unit-terminator","bytes":"0100","units":[72,105]},
                {"index":1,"control":"0x0000"}]}]}"#,
        )
        .expect("inline fixture parses");
        let mut runner = SequenceRunner::new(&line, 1).expect("package 1");
        runner.lead_next_box();
        let mut host = LogHost::default();
        let idle = GameInput::from_current_bits(0);
        let press = GameInput::from_current_bits(ADVANCE_BUTTON.mask());
        let _ = runner.step(&idle, &mut host);
        for _ in 0..LEAD_TICKS {
            let _ = runner.step(&press, &mut host);
        }
        assert_eq!(runner.dialogue().map(|view| view.open_ticks), Some(0));
        for _ in 0..OPEN_TICKS {
            let _ = runner.step(&idle, &mut host);
        }
        assert_eq!(runner.dialogue().map(|view| view.revealed), Some(1));
    }

    #[test]
    fn a_speaker_set_on_the_runner_reaches_the_text_box() {
        let line = SequenceSet::from_json(
            r#"{"sequences":[{"package":1,"address":"0x08000000","entries":[
                {"index":0,"address":"0x08000100","kind":5,"next":1,"mode":2,"extent":"unit-terminator","bytes":"0100","units":[72,105]},
                {"index":1,"control":"0x0000"}]}]}"#,
        )
        .expect("inline fixture parses");
        let mut runner = SequenceRunner::new(&line, 1).expect("package 1");
        runner.set_speaker(Some(0));
        let mut host = LogHost::default();
        let _ = runner.step(&GameInput::from_current_bits(0), &mut host);
        assert_eq!(runner.dialogue().and_then(|view| view.speaker), Some(0));
    }

    #[test]
    fn a_bytecode_jump_moves_to_the_named_entry() {
        struct JumpHost;
        impl SequenceHost for JumpHost {
            fn start(&mut self, _event: SequenceEvent) {}
            fn poll(&mut self) -> Progress {
                Progress::Jump(2)
            }
        }
        let fixture = SequenceSet::from_json(
            r#"{"sequences":[{"package":7,"address":"0x08000000","entries":[
                {"index":0,"address":"0x08000100","kind":0,"next":1,"mode":0,"extent":"end-opcode","bytes":"0000000011"},
                {"index":1,"control":"0x0000"},
                {"index":2,"control":"0x0003"}]}]}"#,
        )
        .expect("inline fixture parses");
        let mut runner = SequenceRunner::new(&fixture, 7).expect("package 7");
        let status = runner.step(&GameInput::from_current_bits(0), &mut JumpHost);
        assert!(matches!(status, Ok(SequenceStatus::Finished)));
        assert_eq!(runner.cursor(), 2);
    }

    #[test]
    fn an_unknown_kind_or_a_missing_field_is_an_error() {
        let bad_kind = SequenceSet::from_json(
            r#"{"sequences":[{"package":1,"address":"0x08000000","entries":[
                {"index":0,"address":"0x08000100","kind":9,"next":0,"mode":0,"extent":"fixed-8","bytes":"0000000000000000"}]}]}"#,
        );
        assert!(matches!(bad_kind, Err(SequenceError::UnknownKind(9))));
        let missing = SequenceSet::from_json(
            r#"{"sequences":[{"package":1,"address":"0x08000000","entries":[
                {"index":0,"address":"0x08000100","kind":5,"next":0,"mode":0,"extent":"fixed-8","bytes":"0000000000000000"}]}]}"#,
        );
        assert!(matches!(
            missing,
            Err(SequenceError::MissingField {
                package: 1,
                index: 0,
                field: "units"
            })
        ));
        let known = set();
        let unknown = SequenceRunner::new(&known, 9999);
        assert!(matches!(unknown, Err(SequenceError::UnknownPackage(9999))));
    }

    /// The portrait table (`assets/portraits/portraits.json`). The tests never read the ROM.
    const PORTRAITS: &str = include_str!("../../../assets/portraits/portraits.json");
    /// Portrait 57 is Goku's expression 1 and 2 (table entry 0); portrait 87 is King Kai, who is in
    /// no character entry and is named by his text mode (87) directly.
    const GOKU_PORTRAIT: u8 = 57;
    const KING_KAI_PORTRAIT: u8 = 87;

    /// Steps the runner to its end and records each text box once: (package, entry, portrait).
    fn boxes_with_faces(runner: &mut SequenceRunner<'_>) -> Vec<(u16, u16, Option<u8>)> {
        let mut host = LogHost::default();
        let mut shown: Vec<(u16, u16, Option<u8>)> = Vec::new();
        for frame in 0..20_000 {
            let status = runner
                .step(&scripted_input(frame), &mut host)
                .expect("sequence steps");
            if let Some(view) = runner.dialogue() {
                let key = (runner.package(), runner.cursor());
                if shown.last().map(|&(p, c, _)| (p, c)) != Some(key) {
                    shown.push((key.0, key.1, view.portrait));
                }
            }
            if status == SequenceStatus::Finished {
                return shown;
            }
        }
        panic!("sequence did not finish");
    }

    #[test]
    fn the_opening_boxes_get_a_portrait_or_an_explicit_none() {
        let set = set();
        let table = PortraitTable::from_json(PORTRAITS).expect("portraits.json parses");
        let mut runner = SequenceRunner::new(&set, START_PACKAGE).expect("package 4");
        runner.set_leader(Some(0));
        runner.set_portraits(table);
        let boxes = boxes_with_faces(&mut runner);
        let g = Some(GOKU_PORTRAIT);
        let k = Some(KING_KAI_PORTRAIT);
        let expected = vec![
            (4, 1, None),
            (4, 3, None),
            (4, 5, None),
            (4, 6, None),
            (4, 8, None),
            (4, 10, None),
            (4, 11, None),
            (4, 13, None),
            (4, 15, None),
            (4, 16, None),
            (38, 1, None),
            (38, 3, g),
            (38, 5, g),
            (38, 7, k),
            (38, 8, g),
            (38, 9, k),
            (38, 10, k),
            (38, 11, g),
            (38, 12, k),
            (38, 13, g),
            (38, 15, None),
        ];
        assert_eq!(boxes, expected);
    }

    #[test]
    fn without_a_leader_the_listen_line_has_no_face() {
        let set = set();
        let table = PortraitTable::from_json(PORTRAITS).expect("portraits.json parses");
        let mut runner = SequenceRunner::new(&set, LISTEN_PACKAGE).expect("package 38");
        runner.set_portraits(table);
        let boxes = boxes_with_faces(&mut runner);
        assert!(boxes.contains(&(38, 5, None)));
        assert!(boxes.contains(&(38, 7, Some(KING_KAI_PORTRAIT))));
    }

    #[test]
    fn the_leader_and_direct_faces_follow_the_rule() {
        let set = set();
        let table = PortraitTable::from_json(PORTRAITS).expect("portraits.json parses");
        let mut runner = SequenceRunner::new(&set, LISTEN_PACKAGE).expect("package 38");
        runner.set_portraits(table);
        runner.set_leader(Some(0));
        assert_eq!(runner.leader(), Some(0));
        assert_eq!(
            runner.face_for(2).map(|face| face.portrait),
            Some(GOKU_PORTRAIT)
        );
        assert_eq!(runner.face_for(0), None);
        assert_eq!(runner.face_for(7), None);
        assert_eq!(
            runner.face_for(KING_KAI_PORTRAIT),
            Some(Face {
                speaker: None,
                portrait: KING_KAI_PORTRAIT,
            })
        );
    }

    #[test]
    fn the_listen_record_has_mode_two_and_the_king_kai_record_mode_87() {
        let set = set();
        let listen = set
            .sequence(LISTEN_PACKAGE)
            .and_then(|sequence| sequence.entry(5))
            .and_then(|entry| match entry {
                Entry::Record(record) => Some(record),
                Entry::Control(_) | Entry::Invalid(_) => None,
            })
            .expect("entry 5 is a record");
        assert_eq!(listen.mode, 2);
        assert_eq!(listen.address, LISTEN_ADDRESS);
    }

    /// Snake Way's talk triggers (talk.json, packages 41 to 47) are each one text line, the
    /// record at entry 0, followed by the control word at entry 1. They set no flag and warp
    /// nothing. The block-type label `type 5` in `scripts.json` is the LZ decoder's label for these
    /// records (confirmed from the ROM bytes at 0x08780684 and up), not a stream.
    #[test]
    fn snake_way_talk_packages_are_one_text_line_each() {
        let set = set();
        for package in 41..=47 {
            let sequence = set.sequence(package).expect("talk package is extracted");
            let record = match sequence.entry(0) {
                Some(Entry::Record(record)) => record,
                other => panic!("package {package} entry 0 is not a record: {other:?}"),
            };
            assert_eq!(record.kind, RecordKind::PoolText, "package {package}");
            assert_eq!(record.next, 1, "package {package}");
            assert!(!record.units.is_empty(), "package {package} has no text");
            assert!(
                record.program().is_empty(),
                "package {package} has bytecode"
            );
            assert_eq!(
                sequence.entry(1),
                Some(&Entry::Control(0)),
                "package {package}"
            );
            assert_eq!(
                sequence.entry(2),
                None,
                "package {package} has more entries"
            );
        }
    }

    /// Package 39 is the Snake Way zone (list E, factory 0x0800742D): a text line that tells the
    /// player to run, then a bytecode entry that pushes 42, reads accessor 31, pushes 1, reads
    /// accessor 29, and ends. Its flag is the one the opening already sets.
    #[test]
    fn snake_way_zone_package_39_is_a_line_then_flag_bytecode() {
        let set = set();
        let sequence = set.sequence(39).expect("zone package 39 is extracted");
        let line = match sequence.entry(0) {
            Some(Entry::Record(record)) => record,
            other => panic!("package 39 entry 0 is not a record: {other:?}"),
        };
        assert_eq!(line.kind, RecordKind::PoolText);
        assert_eq!(line.next, 1);
        let program = match sequence.entry(1) {
            Some(Entry::Record(record)) => record,
            other => panic!("package 39 entry 1 is not a record: {other:?}"),
        };
        assert_eq!(program.kind, RecordKind::Bytecode);
        assert_eq!(
            program.program(),
            [0x00, 0x2a, 0x02, 0x1f, 0x00, 0x01, 0x02, 0x1d, 0x11]
        );
        assert_eq!(
            sequence.entry(2).and_then(record_kind),
            Some(RecordKind::PoolText)
        );
        assert_eq!(sequence.entry(3), Some(&Entry::Control(0)));
    }

    #[test]
    fn pool_text_yes_no_prompt_opens_interactive_choice_after_intro_page() {
        let units: Vec<u16> = "Hey! You're new around here?\x0bWant some fighting tips?\n- Yes\n- No"
            .encode_utf16()
            .collect();
        let (pre, choice_lines) =
            super::split_pool_choice(&units).expect("PoolText with - Yes / - No must split as Choice");
        assert_eq!(
            String::from_utf16_lossy(&pre),
            "Hey! You're new around here?"
        );
        let mut menu = crate::choice::ChoiceMenu::new(&choice_lines);
        assert_eq!(menu.item_count(), 2);
        assert_eq!(menu.selected(), 0);
        let mut down = GameInput::default();
        down.advance(crate::input::GameButton::Down.mask());
        menu.step(&down);
        assert_eq!(menu.selected(), 1, "Down must move selector from Yes to No");
    }

    fn record_kind(entry: &Entry) -> Option<RecordKind> {
        match entry {
            Entry::Record(record) => Some(record.kind),
            Entry::Control(_) | Entry::Invalid(_) => None,
        }
    }
}
