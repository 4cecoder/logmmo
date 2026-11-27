//! The bytecode programs that the activation words of kind 4 or more run, and the programs of the
//! bytecode zones (list E factory `0x08007387`, record +0x10). The extractor
//! (`tools/extract_content.py --all --bytecode-only`) walks each program's reachable instructions
//! from its first byte and writes the bytes into the manifest's `bytecode` key. The address is the
//! ROM address of the first byte (`docs/re/script-vm.md`, `docs/re/area-spawns.md` section 1).

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::combat::CombatTables;
use crate::dialogue::{
    CONTEXT_WORD_COUNT, DialogueCommandKind, Face, KIND4_PACKED_OUTPUT_BYTES,
    LeaderMutationAccessor, PortraitTable, face_for_mode,
};
use crate::game_state::{FlagSet, GameState};
use crate::resource::{ResourceError, decode_packed_stream};
use crate::script_vm::{self, VmError};
use crate::sequence::{Progress, RecordKind, SequenceEvent, SequenceHost, SequenceSet};
use crate::story::{SequenceScripts, StoryEvent};
use crate::transitions::Activation;

/// The content manifest that holds the `bytecode` key.
const MANIFEST_NAME: &str = "rom-content.json";

/// One program: the bytes from its first byte to the furthest reachable byte.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Program {
    /// The ROM address of the first byte.
    pub address: u32,
    bytes: Vec<u8>,
    complete: bool,
}

impl Program {
    /// The program's bytes, as the VM runs them.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// False when the extractor found a reachable opcode the VM does not run, or a walk that leaves
    /// the ROM. An incomplete program is still runnable up to that point.
    pub fn is_complete(&self) -> bool {
        self.complete
    }
}

/// Every program in the manifest, by address.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BytecodeTable {
    programs: BTreeMap<u32, Program>,
    area_scripts: BTreeMap<(u8, u8), AreaScripts>,
}

/// An area record's enter (`+0x30`, run after the area loads) and exit (`+0x34`, run on the area
/// being left) program addresses. `None` when the record has no script of that kind.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AreaScripts {
    pub enter: Option<u32>,
    pub exit: Option<u32>,
}

#[derive(Debug)]
pub enum BytecodeError {
    Io(std::io::Error),
    Json(serde_json::Error),
    /// The manifest has no `bytecode` key (run `tools/extract_content.py --all --bytecode-only`).
    NoBytecode,
    BadAddress(String),
    BadHex(u32),
}

impl Display for BytecodeError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "cannot read the content manifest: {error}"),
            Self::Json(error) => write!(formatter, "the content manifest is not JSON: {error}"),
            Self::NoBytecode => write!(
                formatter,
                "the content manifest has no bytecode key; run tools/extract_content.py --all --bytecode-only"
            ),
            Self::BadAddress(text) => {
                write!(formatter, "program address {text:?} is not a ROM address")
            }
            Self::BadHex(address) => write!(
                formatter,
                "program at {address:#010x} has bytes that are not hex"
            ),
        }
    }
}

impl Error for BytecodeError {}

impl From<std::io::Error> for BytecodeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for BytecodeError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

#[derive(Deserialize)]
struct ManifestBytecode {
    bytecode: Option<RawBytecode>,
}

#[derive(Deserialize)]
struct RawBytecode {
    programs: Vec<RawProgram>,
    #[serde(default)]
    area_scripts: Vec<RawAreaScripts>,
}

#[derive(Deserialize)]
struct RawAreaScripts {
    group: u8,
    area_id: u8,
    enter: Option<String>,
    exit: Option<String>,
}

#[derive(Deserialize)]
struct RawProgram {
    address: String,
    hex: String,
    complete: bool,
}

impl BytecodeTable {
    /// Reads `rom-content.json` from the content directory.
    ///
    /// # Errors
    /// Fails when the manifest cannot be read or has no `bytecode` key.
    pub fn load(content_root: &Path) -> Result<Self, BytecodeError> {
        Self::from_manifest_bytes(&fs::read(content_root.join(MANIFEST_NAME))?)
    }

    /// Reads the `bytecode` key of a manifest. Other keys are ignored.
    ///
    /// # Errors
    /// Fails on bad JSON, a missing key, an address that is not a hex ROM address, or bad hex.
    pub fn from_manifest_bytes(bytes: &[u8]) -> Result<Self, BytecodeError> {
        let manifest: ManifestBytecode = serde_json::from_slice(bytes)?;
        let raw = manifest.bytecode.ok_or(BytecodeError::NoBytecode)?;
        let mut programs = BTreeMap::new();
        for entry in raw.programs {
            let address = parse_rom_address(&entry.address)
                .ok_or_else(|| BytecodeError::BadAddress(entry.address.clone()))?;
            let program_bytes = decode_hex(&entry.hex).ok_or(BytecodeError::BadHex(address))?;
            programs.insert(
                address,
                Program {
                    address,
                    bytes: program_bytes,
                    complete: entry.complete,
                },
            );
        }
        let mut area_scripts = BTreeMap::new();
        for entry in raw.area_scripts {
            let enter = entry
                .enter
                .as_deref()
                .map(|text| {
                    parse_rom_address(text)
                        .ok_or_else(|| BytecodeError::BadAddress(text.to_owned()))
                })
                .transpose()?;
            let exit = entry
                .exit
                .as_deref()
                .map(|text| {
                    parse_rom_address(text)
                        .ok_or_else(|| BytecodeError::BadAddress(text.to_owned()))
                })
                .transpose()?;
            area_scripts.insert((entry.group, entry.area_id), AreaScripts { enter, exit });
        }
        Ok(Self {
            programs,
            area_scripts,
        })
    }

    /// The enter or exit script of area `(group, area_id)`, or `None` when the record has none.
    pub fn area_scripts(&self, group: u8, area_id: u8) -> AreaScripts {
        self.area_scripts
            .get(&(group, area_id))
            .copied()
            .unwrap_or_default()
    }

    /// The program at a ROM address, if the manifest has it.
    pub fn program(&self, address: u32) -> Option<&Program> {
        self.programs.get(&address)
    }

    /// Every program, in address order.
    pub fn iter(&self) -> impl Iterator<Item = &Program> {
        self.programs.values()
    }

    pub fn len(&self) -> usize {
        self.programs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.programs.is_empty()
    }
}

fn parse_rom_address(text: &str) -> Option<u32> {
    let digits = text.strip_prefix("0x")?;
    u32::from_str_radix(digits, 16).ok()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(text.get(index..index + 2)?, 16).ok())
        .collect()
}

/// Steps the VM may take on one activation program or zone run (`game_state` uses the same bound
/// for the flag-only evaluation).
const RUN_STEP_LIMIT: usize = 0x1000;
/// Value stack limit for a run (the original's context holds 0x17 words).
const RUN_STACK_LIMIT: usize = 0x18;
/// Polls of the story host for one inline zone run. A run that has not ended by then waits on
/// something the field does not show (a dialogue, a choice, a timed wait), so the cutscene screen runs
/// the program instead (`ProgramRun::is_inline`).
const RUN_POLL_LIMIT: usize = 0x100;
/// The package a zone program's host reports. A program belongs to no package, so the host has none;
/// 0 is only the placeholder the host's package field holds (`SequenceScripts::new`).
pub const ZONE_PROGRAM_PACKAGE: u16 = 0;

/// The result an activation program leaves: the bottom of its value stack, nonzero meaning active.
/// **confirmed** from the layout of the original context: `FUN_08004784` reads word 1 after
/// `bytecode_run`, and the first push stores at word 1 (`bc_op_00`). An empty stack is inactive
/// (**inferred**: the original reads a stale word).
pub fn stack_result(stack: &[i32]) -> bool {
    stack.first().is_some_and(|&value| value != 0)
}

/// Runs an activation program on the live state: the script VM with the story host, so the flag
/// accessors, the character record and the variables answer from the state (`docs/re/script-vm.md`).
/// The state is updated in place.
///
/// # Errors
/// Fails when the program uses an opcode or accessor the VM does not run, or passes the step limit.
pub fn evaluate_activation(
    set: &SequenceSet,
    state: &mut GameState,
    program: &[u8],
) -> Result<bool, VmError> {
    let mut host = SequenceScripts::new(set, state.clone(), 0);
    let execution =
        script_vm::execute_with_host(program, RUN_STEP_LIMIT, RUN_STACK_LIMIT, &mut host);
    *state = host.into_state();
    Ok(stack_result(&execution?.stack))
}

/// The activation gates of the current area, evaluated for the flags they were last taken on. A
/// program runs again when the flags change, or when the area asks for a program it has no result
/// for. Results are read with [`ScriptGates::passes`] (a pure lookup).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScriptGates {
    flags: Option<FlagSet>,
    results: BTreeMap<u32, bool>,
}

impl ScriptGates {
    /// Evaluates the programs at `addresses` that need it. A program that fails, or is not in the
    /// table, is inactive. Side effects (flag writes) are applied to `state`, and the flags they
    /// leave are the ones the results are kept for.
    pub fn refresh(
        &mut self,
        set: &SequenceSet,
        state: &mut GameState,
        table: &BytecodeTable,
        addresses: &[u32],
    ) {
        let flags_changed = self.flags.as_ref() != Some(&state.flags);
        let todo: Vec<u32> = addresses
            .iter()
            .copied()
            .filter(|address| flags_changed || !self.results.contains_key(address))
            .collect();
        if todo.is_empty() {
            return;
        }
        for address in todo {
            let result = match table.program(address) {
                Some(program) => evaluate_activation(set, state, program.bytes()).unwrap_or(false),
                None => false,
            };
            self.results.insert(address, result);
        }
        self.flags = Some(state.flags.clone());
    }

    /// Whether the gate passes. Bytecode gates read the last result (false when never evaluated);
    /// the flag gates read the state.
    pub fn passes(&self, activation: Activation, state: &GameState) -> bool {
        match activation {
            Activation::Script(address) => self.results.get(&address).copied().unwrap_or(false),
            other => other.is_active(state) == Some(true),
        }
    }

    /// The last result of the program at `address`, if it was evaluated.
    pub fn result(&self, address: u32) -> Option<bool> {
        self.results.get(&address).copied()
    }
}

/// What a bytecode zone's program did when run on the story host, outside the cutscene screen.
#[derive(Debug)]
pub struct ProgramRun {
    /// The state after the run.
    pub state: GameState,
    /// The host's effects in order (warps, songs, sound effects, flag changes, and the rest).
    pub events: Vec<StoryEvent>,
    /// The package the program started, if it called one. The run stops there: the caller's rest
    /// runs after the nested package ends, which only the cutscene screen does.
    pub package: Option<u16>,
    /// True when the program reached its end (or a jump, which a program's result names).
    pub finished: bool,
    /// True when the host reported a wait on any poll: a text box, a choice, a timed wait or a shop.
    pub waited: bool,
}

impl ProgramRun {
    /// Whether the field can apply this run as it stands. That needs the program to have ended with
    /// no call, no wait, and no effect the field does not show (flags, warps, spawns, sound effects,
    /// songs, and the area refresh of accessor 139, which the port does not model). Any other run is replayed by the cutscene screen from the zone's entry
    /// state (`docs/re/area-spawns.md` section 7).
    #[must_use]
    pub fn is_inline(&self) -> bool {
        self.finished
            && self.package.is_none()
            && !self.waited
            && self.events.iter().all(|event| {
                matches!(
                    event,
                    StoryEvent::Flag { .. }
                        | StoryEvent::Warp(_)
                        | StoryEvent::Spawn(_)
                        | StoryEvent::Sfx(_)
                        | StoryEvent::Song(_)
                        | StoryEvent::RefreshArea
                        | StoryEvent::ShowBgLayer { .. }
                        | StoryEvent::HideBgLayer { .. }
                        | StoryEvent::ObjectCommand {
                            accessor: 99 | 100,
                            ..
                        }
                )
            })
    }
}

/// Runs a bytecode zone's program on the story host, for at most [`RUN_POLL_LIMIT`] polls. The state
/// passed in is the host's own copy; the caller keeps the entry state if the run is not inline.
pub fn run_program(set: &SequenceSet, state: GameState, program: &[u8]) -> ProgramRun {
    let mut host = SequenceScripts::new(set, state, ZONE_PROGRAM_PACKAGE);
    host.start(SequenceEvent::Script {
        index: 0,
        kind: RecordKind::Bytecode,
        program: program.to_vec(),
    });
    let mut package = None;
    let mut finished = false;
    let mut waited = false;
    for _ in 0..RUN_POLL_LIMIT {
        match host.poll() {
            // A jump is a branch to another record of a sequence, which a lone program does not have.
            // A lone program has no sequence to jump in, and no text box: a formatted line is a finish.
            Progress::Done | Progress::Jump(_) | Progress::Text { .. } => {
                finished = true;
                break;
            }
            Progress::Pending => waited = true,
            Progress::Call(called) => {
                package = Some(called);
                break;
            }
        }
    }
    let events = host.take_events();
    ProgramRun {
        state: host.into_state(),
        events,
        package,
        finished,
        waited,
    }
}

/// Persistent 4-word sequence context block (`seq + 0x18..0x28`) initialized to zero in
/// `FUN_0801246E` and copied back from `bytecode_run`'s local context in `FUN_08011F5A` when
/// `seq + 0x14` was initially null.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SequenceContextWords {
    /// Four 32-bit context words exposed to bytecode as accessors 4..=7.
    pub words: [i32; CONTEXT_WORD_COUNT],
}

impl SequenceContextWords {
    /// Copies `updated` into `self` when the VM context pointer diverged from the caller's pointer
    /// (`FUN_08011F5A`, lines 19-25).
    pub fn writeback(&mut self, updated: [i32; CONTEXT_WORD_COUNT]) {
        self.words = updated;
    }
}

/// Returns the branch target index for kind-0 and kind-4 sequence records (`FUN_08011F5A`):
/// when `bytecode_run` leaves exactly one value on the stack (`local_80 == 1`), its low 16 bits
/// replace the sequence cursor (`seq + 8`); any other stack depth leaves the cursor at `next`.
#[must_use]
pub fn branch_target(stack: &[i32]) -> Option<u16> {
    match stack {
        [only] => Some(*only as u16),
        _ => None,
    }
}

/// Decoded sequence record payload for the four bytecode-bearing dialogue kinds (`0`, `2`, `4`,
/// `6`), matching the exact ROM layouts read by `0x080123E8`, `0x0801241C`, `0x080123FA`, and
/// `0x0801243A`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DecodedDialogueRecord {
    /// Kind 0 (`0x080123E8` -> `0x08011F5A`): `+0..2` next index, `+2` = 0, `+3..` bytecode.
    Bytecode { next: u16, code: Vec<u8> },
    /// Kind 2 (`0x0801241C` -> `0x080121D8`): `+0..2` next index, `+2` = 2, `+3` mode byte,
    /// `+4..8` UTF-16 format string pointer, `+8..` printf-argument bytecode.
    FormattedText {
        next: u16,
        mode: u8,
        format_ptr: u32,
        code: Vec<u8>,
    },
    /// Kind 4 (`0x080123FA` -> `0x08011FD6`): `+0..2` next index, `+2` = 4, `+4..` packed LZ
    /// stream that decodes into `0x800` bytes (`DAT_0801219C = 0x808`) and runs via `0x08011F5A`.
    PackedBytecode { next: u16, packed: Vec<u8> },
    /// Kind 6 (`0x0801243A` -> `0x08012334` -> `0x080122B4`): `+0..2` next index, `+2` = 6,
    /// `+3` mode byte, `+4..8` packed `LineRef` pool word, `+8..` printf-argument bytecode.
    FormattedPoolText {
        next: u16,
        mode: u8,
        line_word: u32,
        code: Vec<u8>,
    },
}

impl DecodedDialogueRecord {
    /// Returns the `DialogueCommandKind` of this decoded record.
    #[must_use]
    pub const fn kind(&self) -> DialogueCommandKind {
        match self {
            Self::Bytecode { .. } => DialogueCommandKind::Bytecode,
            Self::FormattedText { .. } => DialogueCommandKind::FormattedText,
            Self::PackedBytecode { .. } => DialogueCommandKind::PackedBytecode,
            Self::FormattedPoolText { .. } => DialogueCommandKind::FormattedPoolText,
        }
    }

    /// Returns the default next-entry index stored at record `+0..2`.
    #[must_use]
    pub const fn next_index(&self) -> u16 {
        match self {
            Self::Bytecode { next, .. }
            | Self::FormattedText { next, .. }
            | Self::PackedBytecode { next, .. }
            | Self::FormattedPoolText { next, .. } => *next,
        }
    }
}

/// Decodes raw ROM bytes of a sequence record for kinds `0`, `2`, `4`, or `6`.
/// Returns `None` for other kinds or truncated headers.
#[must_use]
pub fn decode_dialogue_command_record(bytes: &[u8]) -> Option<DecodedDialogueRecord> {
    if bytes.len() < 3 {
        return None;
    }
    let next = u16::from_le_bytes([bytes[0], bytes[1]]);
    let kind = DialogueCommandKind::from_kind_byte(bytes[2])?;
    match kind {
        DialogueCommandKind::Bytecode => Some(DecodedDialogueRecord::Bytecode {
            next,
            code: bytes[3..].to_vec(),
        }),
        DialogueCommandKind::PackedBytecode => {
            if bytes.len() < 4 {
                return None;
            }
            Some(DecodedDialogueRecord::PackedBytecode {
                next,
                packed: bytes[4..].to_vec(),
            })
        }
        DialogueCommandKind::FormattedText => {
            if bytes.len() < 8 {
                return None;
            }
            let mode = bytes[3];
            let format_ptr = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            Some(DecodedDialogueRecord::FormattedText {
                next,
                mode,
                format_ptr,
                code: bytes[8..].to_vec(),
            })
        }
        DialogueCommandKind::FormattedPoolText => {
            if bytes.len() < 8 {
                return None;
            }
            let mode = bytes[3];
            let line_word = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            Some(DecodedDialogueRecord::FormattedPoolText {
                next,
                mode,
                line_word,
                code: bytes[8..].to_vec(),
            })
        }
    }
}

/// Scans a decoded bytecode stream for any accessor opcode (`0x02`, `0x03`, `0x15..=0x1A`) that
/// invokes a leader/character-mutating accessor (`141`, `149`, `157`, `208`).
#[must_use]
pub fn scan_leader_mutations(program: &[u8]) -> Vec<LeaderMutationAccessor> {
    let mut found = Vec::new();
    let mut pc = 0usize;
    while pc < program.len() {
        let op = program[pc];
        pc += 1;
        match op {
            // push_byte
            0x00 => pc = pc.saturating_add(1),
            // push_varint (7-bit continuation while bit 7 is set)
            0x01 => {
                while pc < program.len() {
                    let b = program[pc];
                    pc += 1;
                    if b & 0x80 == 0 {
                        break;
                    }
                }
            }
            // read/write/inc/dec accessor (1-byte accessor id)
            0x02 | 0x03 | 0x15..=0x1A => {
                if let Some(&accessor) = program.get(pc) {
                    if let Some(mutation) = LeaderMutationAccessor::from_accessor(accessor) {
                        found.push(mutation);
                    }
                    pc += 1;
                }
            }
            // jump / jump_if_zero (2-byte big-endian offset)
            0x12 | 0x13 => pc = pc.saturating_add(2),
            // push_varints (count byte followed by `count` varints)
            0x1D => {
                if let Some(&count) = program.get(pc) {
                    pc += 1;
                    for _ in 0..count {
                        while pc < program.len() {
                            let b = program[pc];
                            pc += 1;
                            if b & 0x80 == 0 {
                                break;
                            }
                        }
                    }
                }
            }
            // end
            0x11 => {}
            // 0-operand ALU/stack ops or unknown byte
            _ => {}
        }
    }
    found
}

/// Error returned while executing a decoded dialogue command record.
#[derive(Debug)]
pub enum DialogueCommandError {
    /// Kind-4 LZ stream failed to unpack within `KIND4_PACKED_OUTPUT_BYTES` (`0x800`).
    Unpack(ResourceError),
    /// Bytecode VM faulted while running the record.
    Vm(VmError),
}

impl Display for DialogueCommandError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unpack(error) => {
                write!(formatter, "kind-4 packed bytecode unpack failed: {error}")
            }
            Self::Vm(error) => write!(formatter, "dialogue record VM error: {error:?}"),
        }
    }
}

impl Error for DialogueCommandError {}

/// Outcome of executing a decoded kind `0`, `2`, `4`, or `6` sequence record against live state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DialogueCommandOutcome {
    /// Kind 0 or kind 4 completed immediately: `next_index` is either the single-value stack
    /// branch (`branch_target`) or the record's default `next`, and `leader_character` is the
    /// post-execution leader character ID (`state.leader_character()`) that subsequent mode `1..=6`
    /// dialogue boxes will read.
    Branch {
        next_index: u16,
        branched: bool,
        leader_character: Option<u8>,
    },
    /// Kind 2 formatted text box ready to open (`FUN_080121D8` -> `FUN_08012012`).
    FormattedText {
        next_index: u16,
        mode: u8,
        format_ptr: u32,
        face: Option<Face>,
        args: Vec<i32>,
    },
    /// Kind 6 formatted pool text box ready to open (`FUN_08012334` -> `FUN_080122B4` -> `FUN_08012012`).
    FormattedPoolText {
        next_index: u16,
        mode: u8,
        line_word: u32,
        face: Option<Face>,
        args: Vec<i32>,
    },
}

/// Executes a decoded kind `0`, `2`, `4`, or `6` dialogue command record on `state` and resolves
/// any resulting branch target, printf argument stack, or `face_for_mode` portrait/speaker.
///
/// Pass `tables` when the record bytecode reads character-table accessors such as `22`/`23`
/// (leader name string IDs used by kind-6 formatted pool text records).
///
/// # Errors
/// Fails when a kind-4 stream cannot be unpacked or when the VM encounters an error.
pub fn execute_dialogue_command_record(
    record: &DecodedDialogueRecord,
    set: &SequenceSet,
    state: &mut GameState,
    portraits: &PortraitTable,
    tables: Option<CombatTables>,
) -> Result<DialogueCommandOutcome, DialogueCommandError> {
    let mut host = SequenceScripts::new(set, state.clone(), ZONE_PROGRAM_PACKAGE);
    if let Some(combat_tables) = tables {
        host.set_combat_tables(combat_tables);
    }
    match record {
        DecodedDialogueRecord::Bytecode { next, code } => {
            let execution =
                script_vm::execute_with_host(code, RUN_STEP_LIMIT, RUN_STACK_LIMIT, &mut host)
                    .map_err(DialogueCommandError::Vm)?;
            *state = host.into_state();
            let target = branch_target(&execution.stack);
            Ok(DialogueCommandOutcome::Branch {
                next_index: target.unwrap_or(*next),
                branched: target.is_some(),
                leader_character: state.leader_character(),
            })
        }
        DecodedDialogueRecord::PackedBytecode { next, packed } => {
            let unpacked = decode_packed_stream(packed, KIND4_PACKED_OUTPUT_BYTES)
                .map_err(DialogueCommandError::Unpack)?;
            let execution =
                script_vm::execute_with_host(&unpacked, RUN_STEP_LIMIT, RUN_STACK_LIMIT, &mut host)
                    .map_err(DialogueCommandError::Vm)?;
            *state = host.into_state();
            let target = branch_target(&execution.stack);
            Ok(DialogueCommandOutcome::Branch {
                next_index: target.unwrap_or(*next),
                branched: target.is_some(),
                leader_character: state.leader_character(),
            })
        }
        DecodedDialogueRecord::FormattedText {
            next,
            mode,
            format_ptr,
            code,
        } => {
            let execution =
                script_vm::execute_with_host(code, RUN_STEP_LIMIT, RUN_STACK_LIMIT, &mut host)
                    .map_err(DialogueCommandError::Vm)?;
            *state = host.into_state();
            let face = face_for_mode(*mode, state.leader_character(), portraits);
            Ok(DialogueCommandOutcome::FormattedText {
                next_index: *next,
                mode: *mode,
                format_ptr: *format_ptr,
                face,
                args: execution.stack,
            })
        }
        DecodedDialogueRecord::FormattedPoolText {
            next,
            mode,
            line_word,
            code,
        } => {
            let execution =
                script_vm::execute_with_host(code, RUN_STEP_LIMIT, RUN_STACK_LIMIT, &mut host)
                    .map_err(DialogueCommandError::Vm)?;
            *state = host.into_state();
            let face = face_for_mode(*mode, state.leader_character(), portraits);
            Ok(DialogueCommandOutcome::FormattedPoolText {
                next_index: *next,
                mode: *mode,
                line_word: *line_word,
                face,
                args: execution.stack,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{GameButton, GameInput};
    use crate::sequence::{SequenceRunner, SequenceStatus};

    const MANIFEST: &[u8] = include_bytes!("../../../assets/content/rom-content.json");

    fn checked_in() -> BytecodeTable {
        BytecodeTable::from_manifest_bytes(MANIFEST)
            .unwrap_or_else(|error| panic!("bytecode manifest: {error}"))
    }

    #[test]
    fn a_manifest_without_the_key_is_an_error() {
        assert!(matches!(
            BytecodeTable::from_manifest_bytes(b"{\"format\": \"x\"}"),
            Err(BytecodeError::NoBytecode)
        ));
    }

    #[test]
    fn area_enter_and_exit_scripts_are_read_per_area() {
        let manifest = br#"{"bytecode": {"programs": [], "area_scripts": [
            {"group": 21, "area_id": 8, "enter": "0x0808d98c", "exit": null},
            {"group": 4, "area_id": 31, "enter": null, "exit": "0x08078c9c"}
        ]}}"#;
        let table = BytecodeTable::from_manifest_bytes(manifest).expect("a valid manifest");
        assert_eq!(
            table.area_scripts(21, 8),
            AreaScripts {
                enter: Some(0x0808_d98c),
                exit: None
            }
        );
        assert_eq!(
            table.area_scripts(4, 31),
            AreaScripts {
                enter: None,
                exit: Some(0x0807_8c9c)
            }
        );
        assert_eq!(table.area_scripts(1, 1), AreaScripts::default());
    }

    #[test]
    fn checked_in_area_21_8_has_its_enter_script() {
        assert_eq!(
            checked_in().area_scripts(21, 8).enter,
            Some(0x0808_d98c),
            "the volley blocks of (21, 8, 1) come from this script"
        );
        assert!(checked_in().program(0x0808_d98c).is_some());
    }

    #[test]
    fn a_bad_address_or_hex_is_an_error() {
        let bad_address = br#"{"bytecode": {"programs": [{"address": "08000000", "hex": "11", "complete": true}]}}"#;
        assert!(matches!(
            BytecodeTable::from_manifest_bytes(bad_address),
            Err(BytecodeError::BadAddress(_))
        ));
        let bad_hex = br#"{"bytecode": {"programs": [{"address": "0x08000000", "hex": "1", "complete": true}]}}"#;
        assert!(matches!(
            BytecodeTable::from_manifest_bytes(bad_hex),
            Err(BytecodeError::BadHex(0x0800_0000))
        ));
    }

    #[test]
    fn the_checked_in_manifest_has_every_program_the_extractor_found() {
        let table = checked_in();
        assert_eq!(table.len(), 488);
        assert!(table.iter().all(Program::is_complete));
        assert!(
            table
                .iter()
                .all(|program| program.bytes().last() == Some(&0x11))
        );
    }

    #[test]
    fn a_flag_activation_program_has_its_checked_bytes() {
        // The program at 0x08072CA0: push 0x4C, flag bit read, push 0x74, clear-bit read, AND, then
        // the same pair at 0x95 and 0x97, AND-OR, end (docs/re/script-vm.md, accessors 27 and 28).
        let table = checked_in();
        let program = table
            .program(0x0807_2CA0)
            .unwrap_or_else(|| panic!("no program"));
        assert_eq!(
            &program.bytes()[..8],
            &[0x00, 0x4C, 0x02, 0x1B, 0x00, 0x74, 0x02, 0x1C]
        );
        assert_eq!(program.bytes().last(), Some(&0x11));
    }

    #[test]
    fn a_bytecode_zone_program_is_present_and_short() {
        let table = checked_in();
        let program = table
            .program(0x0807_5B54)
            .unwrap_or_else(|| panic!("no program"));
        assert_eq!(program.bytes(), &[0x00, 0x00, 0x11]);
    }

    #[test]
    fn every_program_runs_to_an_end_or_a_fault_without_panicking() {
        let table = checked_in();
        let sequences = sequences();
        let start = new_game();
        let addresses: Vec<u32> = table.iter().map(|program| program.address).collect();
        let mut gates = ScriptGates::default();
        let mut state = start.clone();
        gates.refresh(&sequences, &mut state, &table, &addresses);
        assert_eq!(addresses.len(), 488);
        for program in table.iter() {
            let run = run_program(&sequences, start.clone(), program.bytes());
            assert!(run.package.is_none() || !run.finished);
        }
    }

    #[test]
    fn hex_must_have_even_length_and_hex_digits() {
        assert_eq!(decode_hex("0a0B"), Some(vec![0x0A, 0x0B]));
        assert_eq!(decode_hex("0"), None);
        assert_eq!(decode_hex("zz"), None);
    }

    const SEQUENCES: &str = include_str!("../../../assets/text/sequences.json");
    const COMBAT: &[u8] = include_bytes!("../../../assets/content/combat.json");
    /// The program at 0x08072CA0: (flag 76 set and flag 116 clear) or (flag 149 set and flag 151
    /// clear), read through accessors 27 and 28 (`docs/re/script-vm.md`).
    const FLAG_PROGRAM: u32 = 0x0807_2CA0;

    fn sequences() -> SequenceSet {
        SequenceSet::from_json(SEQUENCES).unwrap_or_else(|error| panic!("sequences: {error}"))
    }

    fn new_game() -> GameState {
        let tables = crate::combat::CombatTables::from_json(COMBAT)
            .unwrap_or_else(|error| panic!("combat tables: {error}"));
        GameState::new_game(&tables).unwrap_or_else(|error| panic!("new game: {error}"))
    }

    fn set(state: &mut GameState, flag: u16) {
        state
            .set_flag(flag)
            .unwrap_or_else(|error| panic!("flag {flag}: {error}"));
    }

    #[test]
    fn the_stack_bottom_is_the_result() {
        assert!(stack_result(&[1]));
        assert!(
            stack_result(&[1, 0]),
            "the bottom is 1 even with a 0 on top"
        );
        assert!(!stack_result(&[0, 1]));
        assert!(!stack_result(&[]), "an empty stack is inactive");
    }

    #[test]
    fn an_activation_program_reads_the_live_flags() {
        let table = checked_in();
        let program = table
            .program(FLAG_PROGRAM)
            .unwrap_or_else(|| panic!("no program"));
        let sequences = sequences();
        let mut state = new_game();
        assert_eq!(
            evaluate_activation(&sequences, &mut state, program.bytes()).ok(),
            Some(false),
            "all flags clear"
        );
        set(&mut state, 76);
        assert_eq!(
            evaluate_activation(&sequences, &mut state, program.bytes()).ok(),
            Some(true),
            "76 set, 116 clear"
        );
        set(&mut state, 116);
        assert_eq!(
            evaluate_activation(&sequences, &mut state, program.bytes()).ok(),
            Some(false),
            "116 set cancels the first term"
        );
        set(&mut state, 149);
        assert_eq!(
            evaluate_activation(&sequences, &mut state, program.bytes()).ok(),
            Some(true),
            "149 set and 151 clear"
        );
    }

    #[test]
    fn the_gates_evaluate_when_the_flags_change_and_read_back_without_side_effects() {
        let table = checked_in();
        let sequences = sequences();
        let mut state = new_game();
        let mut gates = ScriptGates::default();
        let gate = Activation::Script(FLAG_PROGRAM);
        assert!(!gates.passes(gate, &state), "never evaluated is inactive");
        gates.refresh(&sequences, &mut state, &table, &[FLAG_PROGRAM]);
        assert_eq!(gates.result(FLAG_PROGRAM), Some(false));
        set(&mut state, 76);
        assert!(
            !gates.passes(gate, &state),
            "the result waits for a refresh"
        );
        gates.refresh(&sequences, &mut state, &table, &[FLAG_PROGRAM]);
        assert!(gates.passes(gate, &state));
        // A program the table does not hold is inactive, and flag gates do not need a result.
        gates.refresh(&sequences, &mut state, &table, &[0x0800_0000]);
        assert_eq!(gates.result(0x0800_0000), Some(false));
        assert!(gates.passes(Activation::FlagSet(76), &state));
    }

    #[test]
    fn a_bytecode_zone_run_sets_the_flag_its_program_names() {
        // Map (12, 7) zone 1 runs 0x08084 46C: push 268, accessor 29 (set flag 268), end.
        let table = checked_in();
        let program = table
            .program(0x0808_446C)
            .unwrap_or_else(|| panic!("no program"));
        let run = run_program(&sequences(), new_game(), program.bytes());
        assert!(run.finished);
        assert_eq!(run.package, None);
        assert!(run.is_inline(), "a flag write is applied on the field");
        assert!(run.state.flag(268));
    }

    /// Drives a zone program as the cutscene screen does: a `SequenceRunner` over the story host, one
    /// step per frame, with A held on every other frame so each text box is advanced. Returns the
    /// final state, the events, and the frames on which a text box was on screen.
    fn drive_program(
        set: &SequenceSet,
        state: GameState,
        program: &[u8],
    ) -> (GameState, Vec<StoryEvent>, u32) {
        let mut runner = SequenceRunner::for_program(set);
        let mut host = SequenceScripts::new(set, state, ZONE_PROGRAM_PACKAGE);
        host.start(SequenceEvent::Script {
            index: 0,
            kind: RecordKind::Bytecode,
            program: program.to_vec(),
        });
        let mut events = Vec::new();
        let mut boxes = 0;
        let mut input = GameInput::default();
        for frame in 0..100_000_u32 {
            let held = if frame % 2 == 0 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            let status = runner
                .step(&input, &mut host)
                .unwrap_or_else(|error| panic!("the program runs: {error}"));
            if runner.dialogue().is_some() {
                boxes += 1;
            }
            events.extend(host.take_events());
            if status == SequenceStatus::Finished {
                return (host.into_state(), events, boxes);
            }
        }
        panic!("the program did not end");
    }

    /// Map (0, 52, 1) zone 1 (`0x08073E18`, always active) starts package 510 (a packed script with no
    /// text), and after the call it sets flag 189 with its last instruction. Run inline, it stops at
    /// the call and the flag is not set. Driven as the cutscene screen drives it, the program resumes
    /// after the package and the flag is set.
    #[test]
    fn a_zone_program_resumes_after_the_package_it_calls() {
        let table = checked_in();
        let program = table
            .program(0x0807_3E18)
            .unwrap_or_else(|| panic!("no program"));
        let inline = run_program(&sequences(), new_game(), program.bytes());
        assert_eq!(inline.package, Some(510), "the program calls package 510");
        assert!(!inline.is_inline(), "a call is not inline");
        assert!(!inline.state.flag(189), "the run stopped at the call");

        let (after, events, _) = drive_program(&sequences(), new_game(), program.bytes());
        let call = events
            .iter()
            .position(|event| matches!(event, StoryEvent::RunPackage { package: 510 }))
            .unwrap_or_else(|| panic!("the call is an event"));
        let set = events
            .iter()
            .position(|event| {
                matches!(
                    event,
                    StoryEvent::Flag {
                        flag: 189,
                        set: true
                    }
                )
            })
            .unwrap_or_else(|| panic!("flag 189 is set after the call"));
        assert!(call < set, "the flag is set after the package starts");
        assert!(after.flag(189));
    }

    #[test]
    fn accessor_127_reads_the_supply_count_into_a_zone_program() {
        // Push supply id 70, read accessor 127 (the count replaces it), then accessor 29 sets the flag
        // the count names: with three supplies of id 70, flag 3 is set.
        let program = [0x00, 0x46, 0x02, 0x7F, 0x02, 0x1D, 0x11];
        let mut state = new_game();
        state.add_supplies(70, 3);
        let run = run_program(&sequences(), state, &program);
        assert!(run.finished);
        assert!(run.state.flag(3));
        assert!(!run.waited);
    }

    #[test]
    fn accessor_127_gates_an_activation_on_the_supply_count() {
        // Supply id 70 == 0 (`00 46 02 7F 00 00 0B 11`, the shape of the activations that read it).
        let program = [0x00, 0x46, 0x02, 0x7F, 0x00, 0x00, 0x0B, 0x11];
        let mut state = new_game();
        assert_eq!(
            evaluate_activation(&sequences(), &mut state, &program).ok(),
            Some(true),
            "no supply of id 70"
        );
        state.add_supplies(70, 1);
        assert_eq!(
            evaluate_activation(&sequences(), &mut state, &program).ok(),
            Some(false),
            "one supply of id 70"
        );
    }

    #[test]
    fn accessor_246_pushes_the_boot_word_at_iwram_1004() {
        // Webfoot's 2004 GBA anti-piracy trap in PKG 101 tests this word for zero; 0 passes the check.
        let set = sequences();
        let mut host = SequenceScripts::new(&set, new_game(), ZONE_PROGRAM_PACKAGE);
        let program = [0x02, 0xF6, 0x11];
        let execution = script_vm::execute_with_host(&program, 16, 8, &mut host)
            .unwrap_or_else(|error| panic!("accessor 246 runs: {error:?}"));
        assert_eq!(execution.stack, vec![0]);
    }

    #[test]
    fn a_bytecode_zone_that_starts_a_package_reports_it() {
        // push 29 (a sequence package, `talk.json`'s package 29); accessor 181 starts it.
        let program = [0x00, 29, 0x02, 0xB5, 0x11];
        let run = run_program(&sequences(), new_game(), &program);
        assert_eq!(run.package, Some(29));
        assert!(!run.finished, "the caller waits for the nested package");
    }

    #[test]
    fn a_zone_program_that_names_no_package_does_not_start_one() {
        // Push 9000 (a signed varint, `81 8C 50`), which is not a package in the set, then accessor 181:
        // a fault, not a call.
        let program = [0x01, 0x81, 0x8C, 0x50, 0x02, 0xB5, 0x11];
        let run = run_program(&sequences(), new_game(), &program);
        assert_eq!(run.package, None);
    }

    #[test]
    fn branch_target_only_branches_when_exactly_one_value_is_on_the_stack() {
        assert_eq!(branch_target(&[]), None);
        assert_eq!(branch_target(&[7]), Some(7));
        assert_eq!(branch_target(&[7, 8]), None);
    }

    #[test]
    fn decode_and_execute_kind_0_kind_2_and_kind_6_dialogue_records() {
        const PORTRAITS: &str = include_str!("../../../assets/portraits/portraits.json");
        let portraits = PortraitTable::from_json(PORTRAITS)
            .unwrap_or_else(|error| panic!("portraits.json: {error}"));
        let set = sequences();

        // Kind 0: next = 4, bytecode pushes 9 -> branches to 9.
        let kind0_bytes = [0x04, 0x00, 0x00, 0x00, 0x09, 0x11];
        let Some(kind0) = decode_dialogue_command_record(&kind0_bytes) else {
            panic!("kind 0 decodes");
        };
        assert_eq!(kind0.kind(), DialogueCommandKind::Bytecode);
        assert_eq!(kind0.next_index(), 4);
        let mut state = new_game();
        let outcome = execute_dialogue_command_record(&kind0, &set, &mut state, &portraits, None)
            .unwrap_or_else(|error| panic!("kind 0 runs: {error}"));
        assert_eq!(
            outcome,
            DialogueCommandOutcome::Branch {
                next_index: 9,
                branched: true,
                leader_character: state.leader_character(),
            }
        );

        // Kind 6 (real ROM bytes from package 69, entry 0): next=1, kind=6, mode=87 (King Kai),
        // line_word=0x00793140, bytecode `02 16 11` (read accessor 22 = leader name string id).
        let kind6_bytes = [
            0x01, 0x00, 0x06, 0x57, 0x40, 0x31, 0x79, 0x00, 0x02, 0x16, 0x11,
        ];
        let Some(kind6) = decode_dialogue_command_record(&kind6_bytes) else {
            panic!("kind 6 decodes");
        };
        let mut state6 = new_game();
        let tables6 = CombatTables::from_json(COMBAT)
            .unwrap_or_else(|error| panic!("combat tables: {error}"));
        let outcome6 =
            execute_dialogue_command_record(&kind6, &set, &mut state6, &portraits, Some(tables6))
                .unwrap_or_else(|error| panic!("kind 6 runs: {error}"));
        assert_eq!(
            outcome6,
            DialogueCommandOutcome::FormattedPoolText {
                next_index: 1,
                mode: 87,
                line_word: 0x0079_3140,
                face: Some(Face {
                    speaker: None,
                    portrait: 87,
                }),
                args: vec![158],
            }
        );

        // Kind 2: next=3, kind=2, mode=2 (leader expression 2 -> Goku 0x39), format_ptr=0x08060000,
        // bytecode pushes 42.
        let kind2_bytes = [
            0x03, 0x00, 0x02, 0x02, 0x00, 0x00, 0x06, 0x08, 0x00, 42, 0x11,
        ];
        let Some(kind2) = decode_dialogue_command_record(&kind2_bytes) else {
            panic!("kind 2 decodes");
        };
        let mut state2 = new_game();
        let outcome2 = execute_dialogue_command_record(&kind2, &set, &mut state2, &portraits, None)
            .unwrap_or_else(|error| panic!("kind 2 runs: {error}"));
        assert_eq!(
            outcome2,
            DialogueCommandOutcome::FormattedText {
                next_index: 3,
                mode: 2,
                format_ptr: 0x0806_0000,
                face: Some(Face {
                    speaker: Some(2),
                    portrait: 0x39,
                }),
                args: vec![42],
            }
        );
    }

    #[test]
    fn scan_leader_mutations_finds_accessors_141_149_157_and_208() {
        // push 1; read[149]; push 26; read[208]; push_varints(2: 0, 2); read[157]; read[141]; end
        let program = [
            0x00, 0x01, 0x02, 149, 0x00, 26, 0x02, 208, 0x1D, 0x02, 0x00, 0x04, 0x02, 157, 0x02,
            141, 0x11,
        ];
        assert_eq!(
            scan_leader_mutations(&program),
            vec![
                LeaderMutationAccessor::SetActiveLeaderSlot,
                LeaderMutationAccessor::SetLeaderCharacterId,
                LeaderMutationAccessor::SetRecordCharacterByKey,
                LeaderMutationAccessor::OpenCharacterSelect,
            ]
        );
    }
}
