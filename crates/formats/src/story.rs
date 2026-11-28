//! The story host: runs the bytecode of sequence records against a `GameState`. A sequence record
//! of kind 0 (bytecode), 4 (packed bytecode) or 6 (formatted pool text) is run by `SequenceScripts`
//! through `script_runner::ScriptRunner`. Flags go to the game state's flag store, character
//! flags to its records, and the effects (warps, songs, sound, spawns, flag changes, text) are
//! collected as `StoryEvent`s for the game to act on. The record semantics are in
//! `docs/re/dialogue.md` (Script records); the branch rule and the printf subset are from
//! `0x08011F5A` and `0x0803DB7C`.

use crate::collision_bitmap::find_rect_near_actor;
use crate::combat::{CharacterEntry, CombatTables};
use crate::dialogue::{DialogueBox, PortraitTable};
use crate::game_state::{FlagSet, GameState, PlayerRecord};
use crate::input::GameInput;
use crate::items::ItemTable;
use crate::object_registry::{Census, count_matching};
use crate::resource::{ResourceError, decode_packed_stream};
use crate::script_runner::{
    IWRAM_WORD_246, RunStatus, RunnerError, RunnerState, ScriptEvent, ScriptHost, ScriptRunner,
    Sfx, Spawn, Warp,
};
use crate::script_vm::{self, GameScriptHost};
use crate::sequence::{Entry, Progress, RecordKind, SequenceEvent, SequenceHost, SequenceSet};
use crate::shop::{ShopEntry, ShopMenu, ShopStep};
use std::collections::{BTreeMap, BTreeSet};

/// Output size of a kind-4 packed stream: the 0x800-byte buffer `script_run` unpacks into, which
/// the extractor also uses (`docs/re/dialogue.md`, Script records).
pub const PACKED_OUTPUT_BYTES: usize = 0x800;

/// Something the story host reports to the game, in the order it happened.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoryEvent {
    Warp(Warp),
    Spawn(Spawn),
    Sfx(Sfx),
    Song(i32),
    /// A story flag changed to `set`.
    Flag {
        flag: u16,
        set: bool,
    },
    /// Accessors 181-184 started `package` as a nested call. Its events follow, in order, and the
    /// caller's bytecode resumes after its last one (confirmed: `scene_push` runs it to its end).
    /// An id that is not a package is reported and skipped (a fault).
    RunPackage {
        package: i32,
    },
    /// Accessors 60, 68, 71, 77, 83 and 85 appended a command object to actor `slot`'s list
    /// (`ScriptEvent::ActorCommand`); `crate::cutscene_actors` runs the lists.
    ActorCommand {
        accessor: u8,
        slot: i32,
        values: Vec<i32>,
    },
    /// Accessor 118: a spawn with a fade (`ScriptEvent::SpawnFade`).
    SpawnFade(Spawn),
    /// Accessor 48: the pending message is started (`ScriptEvent::StartPendingMessage`).
    StartPendingMessage,
    /// Accessor 58: the queue is run, and the script waits while the game reports it busy
    /// (`ScriptEvent::QueueRun`, `set_busy`).
    QueueRun,
    /// Accessor 50: a modal camera pan to `(x, y)` (pixels) over `count`. The script waits while the
    /// game reports the pan busy (`ScriptEvent::CameraPan`, `set_busy`).
    CameraPan {
        x: i32,
        y: i32,
        count: i32,
    },
    /// Accessor 49 (`0x31`): a modal camera pan to actor `slot`'s centre over `count` frames,
    /// emitted when the host does not have a pre-populated position for `slot`
    /// (`ScriptEvent::CameraPanToActor`, `set_busy`).
    CameraPanToActor {
        slot: i32,
        count: i32,
    },
    /// Accessors 52 (`0x34`) and 69 (`0x45`): actor facing / pose / visibility control
    /// (`ScriptEvent::ActorState`).
    ActorState {
        accessor: u8,
        slot: Option<i32>,
        values: Vec<i32>,
    },
    /// Accessor 144 (`0x90`): scripted arena/event trigger on `slot` with `(min, max)`
    /// (`ScriptEvent::ArenaTrigger`).
    ArenaTrigger {
        slot: i32,
        min: i32,
        max: i32,
    },
    /// Accessor 54: method `value` of the object is called (`ScriptEvent::ObjectMethod`).
    ObjectMethod {
        value: i32,
    },
    /// Accessor 120: the screen fades to black over `frames` (`ScriptEvent::FadeOut`).
    FadeOut {
        frames: i32,
    },
    /// Accessor 121: the screen fades in from black over `frames` (`ScriptEvent::FadeIn`).
    FadeIn {
        frames: i32,
    },
    /// Accessor 37: background layer `layer` is shown (`ScriptEvent::ShowBgLayer`).
    ShowBgLayer {
        layer: i32,
    },
    /// Accessor 38: background layer `layer` is hidden (`ScriptEvent::HideBgLayer`).
    HideBgLayer {
        layer: i32,
    },
    /// Accessor 138 (`0x8A`): activates list-E zone `index` on the current map (`ScriptEvent::ActivateZone`).
    ActivateZone {
        index: i32,
    },
    /// Accessor 139: the area's trigger list is rebuilt (`ScriptEvent::RefreshArea`); no port effect.
    RefreshArea,
    /// Accessor 39: BG control register `layer` is set to `value` (`ScriptEvent::BgControl`); no port effect.
    BgControl {
        layer: i32,
        value: i32,
    },
    /// Accessor 47: a flag bit is set and a new object is inserted (`ScriptEvent::InsertObject`).
    InsertObject,
    /// Accessor 107: an object of `kind` is created at `(x, y)` (`ScriptEvent::SpawnObject`).
    SpawnObject {
        x: i32,
        y: i32,
        kind: i32,
    },
    /// Accessor 178: an object of `kind` is constructed at `(x, y)` (`ScriptEvent::ConstructObject`).
    ConstructObject {
        kind: i32,
        x: i32,
        y: i32,
    },
    /// Accessors 98, 99, 100, 102, 104, 105: a command is queued on the object `object`
    /// (`ScriptEvent::ObjectCommand`). What the object does with it is open.
    ObjectCommand {
        accessor: u8,
        object: i32,
        values: Vec<i32>,
    },
    /// Accessors 61, 64, 65, 66, 67, 73, 78, 79, 81: an object with fixed fields is appended to the
    /// slot list of `slot` (`ScriptEvent::SlotObject`).
    SlotObject {
        accessor: u8,
        slot: i32,
        values: Vec<i32>,
    },
    /// Accessor 53: an object of `kind` is created at `(x, y)` (`ScriptEvent::SpawnAt`).
    SpawnAt {
        kind: i32,
        x: i32,
        y: i32,
    },
    /// Accessor 51: the actor for `slot` is spawned (`ScriptEvent::SpawnActor`).
    SpawnActor {
        slot: i32,
    },
    /// Accessors 43 and 44: the layer rectangle is set to `values` and shown or hidden
    /// (`ScriptEvent::LayerRect`).
    LayerRect {
        shown: bool,
        values: Vec<i32>,
    },
    /// Accessors 45 and 46: the second layer object's rectangle (`+0xAC`) is set and shown or hidden
    /// (`ScriptEvent::AuxLayerRect`). The walk test does not read that layer.
    AuxLayerRect {
        shown: bool,
        values: Vec<i32>,
    },
    /// Accessor 143: the opponent's HP bar follows the object of `slot` (`ScriptEvent::OpponentBar`).
    OpponentBar {
        slot: i32,
    },
    /// Accessor 145: `message` is broadcast to the object list (`ScriptEvent::Broadcast`).
    Broadcast {
        message: i32,
    },
    /// Accessor 57: `value` is appended to the queue that accessor 58 runs (`ScriptEvent::QueueValue`).
    QueueValue {
        value: i32,
    },
    /// Accessor 113: the area flag is set (`ScriptEvent::SetAreaFlag`).
    SetAreaFlag,
    /// Accessor 40 (`0x0800097A` -> `FUN_080096EA`): GBA `BLDCNT` target bits for `layer`.
    BgBlendTarget {
        layer: i32,
        mask: i32,
    },
    /// Accessor 41 (`0x08003096`): vtable slot 3 call on `table[index]` with `&(x, y)`.
    TableMethodCall {
        index: i32,
        x: i32,
        y: i32,
    },
    /// Accessor 42 (`0x08000958` -> `FUN_08009728`): GBA `BLDALPHA` coefficients (`0..=16`).
    BgBlendAlpha {
        eva: i32,
        evb: i32,
    },
    /// Accessor 132 (`0x0800253C` -> `FUN_08018346`): spawns template-table object `id`.
    SpawnTemplateObject {
        id: i32,
    },
    /// Accessor 142 (`0x08002862`): resets scene and switches to reset/title scene.
    ResetScene,
    /// Accessor 168 (`0x08002EE2` -> `FUN_0801375E`): fuses two character records into `target`.
    FuseCharacters {
        target: i32,
        mode: i32,
        first: i32,
        second: i32,
        duration_frames: i32,
    },
    /// Accessors 174/175 (`0x08002FE4`/`0x0800300C`): enables or disables the HUD countdown timer.
    CountdownTimer {
        frames: Option<i32>,
    },
    /// Accessor 176 (`0x0800301A` -> `FUN_0802FCA0`): constructs the default 0x4C-byte object.
    SpawnDefaultObject,
    /// Accessors 191/192 (`0x10`) and 196/197 (`0x20`): sets or clears a bit in `state[1]`.
    GameStateFlag {
        mask: u8,
        set: bool,
    },
    /// Accessor 244 (`0x08003B94` -> `FUN_0803A84A`): 4-arg effect object spawn.
    SpawnEffect4 {
        x: i32,
        y: i32,
        a: i32,
        b: i32,
    },
    /// A kind 6 record's line with its printf arguments filled in, as UTF-16 units.
    /// `unresolved_strings` counts `%s` conversions whose pointer the port cannot read.
    Text {
        index: u16,
        mode: u8,
        units: Vec<u16>,
        unresolved_strings: usize,
    },
    /// A kind 3 record (choice lines). The host reports it and waits until `answer_choice` (the
    /// original's menu waits for the player). The cutscene screen draws it as a `choice::ChoiceMenu`
    /// and reports the cursor with `set_choice_selection`.
    Choice {
        index: u16,
        lines: Vec<Vec<u16>>,
    },
    /// A kind 7 record: the sequence continues in `package` from entry 0.
    Subsequence {
        index: u16,
        package: u16,
    },
    /// A record kind the host does not run (kind 2 needs a string pointer the port cannot read).
    Unsupported {
        index: u16,
        kind: u8,
    },
    /// Accessor 140 opened the save menu. The story host answers it as cancelled at once (the
    /// field opens the save menu for save circles itself); the event lets a game show it.
    OpenSaveMenu {
        v: i32,
    },
    /// Accessor 167 opened the modal menu with `value`. The story host holds the script until the
    /// game answers it (`SequenceScripts::answer_menu`); the game shows the menu and answers with the
    /// player's selection.
    OpenMenu {
        value: i32,
    },
    /// A command the host does not implement. It returned zeros for its pushes (a placeholder).
    Unknown {
        accessor: u8,
        args: Vec<i32>,
    },
}

/// Why a record did not run to its end.
#[derive(Debug)]
pub enum StoryError {
    Runner(RunnerError),
    Unpack(ResourceError),
    Format(FormatError),
    /// The record the host was asked to format is not in the set.
    MissingRecord,
    /// Accessors 181-184 named a package that is not in the set.
    UnknownPackage(i32),
}

/// A record that failed. The sequence moves on to the record's `next` entry.
#[derive(Debug)]
pub struct StoryFault {
    pub package: u16,
    pub index: u16,
    pub error: StoryError,
}

/// The printf subset in `0x0803DB7C` ran out of arguments.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatError {
    MissingArgument { at: usize },
}

/// A formatted line and the number of `%s` conversions left out of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Formatted {
    pub units: Vec<u16>,
    pub unresolved_strings: usize,
}

/// Formats a kind 6 line the way `0x0803DB7C` does: `%`, an optional `0` flag, a decimal width,
/// then `s` or `d`. The arguments are the values the bytecode pushed, first pushed first. A `%s`
/// argument is the string id of the string table `strings` (the original pushes the ROM pointer of
/// that string, from table `0x0806BCE8`, so the port pushes its id); its units are copied up to a
/// zero unit. An id outside the table adds nothing and is counted. Any other conversion adds nothing
/// and takes no argument. A `%d` pads on the left before its sign, as the original's loop orders it.
/// The line ends at a zero unit.
///
/// # Errors
/// Fails when a conversion needs an argument the bytecode did not push.
pub fn format_units(
    format: &[u16],
    args: &[i32],
    strings: &[Vec<u16>],
) -> Result<Formatted, FormatError> {
    const PERCENT: u16 = b'%' as u16;
    let mut units = Vec::new();
    let mut unresolved_strings = 0;
    let mut next_arg = args.iter();
    let mut at = 0_usize;
    while let Some(&unit) = format.get(at) {
        if unit == 0 {
            break;
        }
        if unit != PERCENT {
            units.push(unit);
            at += 1;
            continue;
        }
        at += 1;
        let mut pad = u16::from(b' ');
        if format.get(at) == Some(&u16::from(b'0')) {
            pad = u16::from(b'0');
            at += 1;
        }
        let mut width = 0_usize;
        while let Some(digit) = format.get(at).and_then(|&unit| digit_value(unit)) {
            width = width.saturating_mul(10).saturating_add(digit);
            at += 1;
        }
        let Some(&conversion) = format.get(at) else {
            break;
        };
        let conversion_at = at;
        at += 1;
        match conversion {
            0x73 => {
                let id = *next_arg
                    .next()
                    .ok_or(FormatError::MissingArgument { at: conversion_at })?;
                match usize::try_from(id).ok().and_then(|id| strings.get(id)) {
                    Some(text) => units.extend(text.iter().copied().take_while(|&unit| unit != 0)),
                    None => unresolved_strings += 1,
                }
            }
            0x64 => {
                let value = *next_arg
                    .next()
                    .ok_or(FormatError::MissingArgument { at: conversion_at })?;
                let negative = value < 0;
                let digits: Vec<u16> = i64::from(value)
                    .unsigned_abs()
                    .to_string()
                    .bytes()
                    .map(u16::from)
                    .collect();
                let sign = usize::from(negative);
                for _ in 0..width.saturating_sub(digits.len() + sign) {
                    units.push(pad);
                }
                if negative {
                    units.push(u16::from(b'-'));
                }
                units.extend(digits);
            }
            _ => {}
        }
    }
    Ok(Formatted {
        units,
        unresolved_strings,
    })
}

fn digit_value(unit: u16) -> Option<usize> {
    let digit = u8::try_from(unit).ok()?;
    digit.is_ascii_digit().then(|| usize::from(digit - b'0'))
}

/// A record whose bytecode is running. The program is owned here; the runner borrows it per frame.
#[derive(Debug)]
struct Job {
    index: u16,
    kind: RecordKind,
    program: Vec<u8>,
    mode: u8,
    units: Vec<u16>,
    state: RunnerState,
}

/// A package waiting for a nested one, with the record it was running.
#[derive(Debug)]
struct Caller {
    package: u16,
    job: Option<Job>,
}

/// The sequence host that runs record bytecode. Give it the extracted set, a game state, and the
/// package the sequence starts in. Drive it through `SequenceRunner::step` (it implements
/// `SequenceHost`), then take the events with `take_events`.
#[derive(Debug)]
pub struct SequenceScripts<'a> {
    set: &'a SequenceSet,
    state: GameState,
    variables: GameScriptHost,
    /// The package the record now running belongs to: the innermost nested package, or `package`.
    current: u16,
    /// The packages that called the current one, innermost last, each with the record it was
    /// running (its bytecode waits in the call).
    callers: Vec<Caller>,
    /// The package accessors 181-184 asked for, until the runner takes it in `poll`.
    requested: Option<i32>,
    job: Option<Job>,
    events: Vec<StoryEvent>,
    flags_seen: FlagSet,
    /// The flags the run tested (accessors 27 and 28, and the mask read 186), for the planner's
    /// branch search (`story_plan::package_branches`).
    flags_tested: BTreeSet<u16>,
    unknown: BTreeMap<u8, usize>,
    /// The operands of the first call to each unknown accessor (for the diagnostics).
    unknown_first_args: BTreeMap<u8, Vec<i32>>,
    faults: Vec<StoryFault>,
    /// The item table accessor 213 reads (`ItemTable`); without it the command stays unknown.
    items: Option<ItemTable>,
    /// Whether the game still runs a modal scene the script waits on (a camera pan, or the actor
    /// lists the queue runs). Set by the game before each step (`set_busy`).
    busy: bool,
    /// A kind 3 choice menu is on screen and has not been answered (`answer_choice`).
    choice_open: bool,
    /// The shop list the script has filled (accessor 205), taken when the list screen opens.
    shop_list: Vec<ShopEntry>,
    /// The shop's list screen, open while the script waits on accessor 206 (`shop_step`).
    shop: Option<ShopMenu>,
    /// The buttons pressed this frame (bit n is `GameButton` n), set by the game before each step
    /// (`set_press_edges`). Accessor 210 reads bit 0.
    press_edges: u16,
    /// The placed actors' whole-pixel positions by slot, set by the game before each step
    /// (`set_actor_positions`). Accessors 161 and 162 read them.
    actor_positions: BTreeMap<i32, (i32, i32)>,
    /// The field's objects as the game last set them (`set_object_census`). Accessor 55 counts them.
    census: Option<Vec<Census>>,
    /// The field's collision bitmap (`resource_a`, 8 px cells), set by the game before each step
    /// (`set_collision`). Accessors 203 and 204 search it. Without it they stay unknown.
    collision: Option<Vec<u8>>,
    /// The character table (`0x086B82EC`), which accessors 155 and 156 read. Without it they stay
    /// unknown (`set_combat_tables`).
    combat: Option<CombatTables>,
    /// The string table (`assets/text/strings.json`): the `%s` arguments of kind 6 lines name its ids.
    strings: Vec<Vec<u16>>,
    /// A menu from accessor 167 is open and has not been answered (`answer_menu`).
    menu_open: bool,
    /// The selection the player gave the open menu, taken by the script's wait.
    menu_answer: Option<i32>,
    /// Whether the active leader is currently visually transformed (e.g. Super Saiyan / Great
    /// Saiyaman) in the live field scene, synced before each step so accessor 155 matches GBA.
    transformed: bool,
}

/// The word accessor 246 reads at IWRAM `0x03001004` (`script_runner::IWRAM_WORD_246`).
/// Webfoot's 2004 GBA ROM hardware check in package 101 (`02 f6 13 00 06`) branches past the
/// anti-piracy trap (package 37: `"The game will not run on this hardware."`) when this word is 0.
const BOOT_WORD_1004: i32 = 0;

/// The character table flags that accessor 155 tests: bit 0 and bit 1 (`0x08002C2A`, a `0x03` mask).
const CHARACTER_FLAG_BITS: u8 = 0x03;
/// Character record offsets read by the script accessors 12, 13 and 15.
const STAT_HP: usize = 0x16;
const STAT_MAX_HP: usize = 0x18;
const STAT_MAX_KI: usize = 0x1C;
const STAT_KI: usize = 0x1A;
/// The footprint `[width, height]` the cutscene actors use for accessors 203 and 204 (the player's
/// 16 x 8; **inferred**, see `free_rect_near_actor`).
const ACTOR_FOOTPRINT: [i32; 2] = [16, 8];

fn iwram_word_at(address: u32) -> Option<i32> {
    (address == IWRAM_WORD_246).then_some(BOOT_WORD_1004)
}

impl<'a> SequenceScripts<'a> {
    /// Accessor 127 for supply `item`: the count the supply byte holds (`GameState::supply_count`).
    fn supply_count_of(&self, item: i32) -> Option<i32> {
        let id = u16::try_from(item).ok()?;
        self.state.supply_count(id).map(i32::from)
    }

    pub fn new(set: &'a SequenceSet, state: GameState, package: u16) -> Self {
        let flags_seen = state.flags.clone();
        Self {
            set,
            state,
            variables: GameScriptHost::default(),
            current: package,
            callers: Vec::new(),
            requested: None,
            job: None,
            events: Vec::new(),
            flags_seen,
            flags_tested: BTreeSet::new(),
            unknown: BTreeMap::new(),
            unknown_first_args: BTreeMap::new(),
            faults: Vec::new(),
            items: None,
            busy: false,
            choice_open: false,
            shop_list: Vec::new(),
            shop: None,
            press_edges: 0,
            actor_positions: BTreeMap::new(),
            census: None,
            collision: None,
            combat: None,
            strings: Vec::new(),
            menu_open: false,
            menu_answer: None,
            transformed: false,
        }
    }

    /// Syncs the field leader's live transformation state so accessor 155 (`active_character_flags`)
    /// reports `true` while transformed (Super Saiyan, SSJ3, Great Saiyaman, Fusion).
    pub fn set_transformed(&mut self, transformed: bool) {
        self.transformed = transformed;
    }

    /// Gives the host the character table, which accessors 155 and 156 read.
    pub fn set_combat_tables(&mut self, tables: CombatTables) {
        self.combat = Some(tables);
    }

    /// Gives the host the string table the `%s` conversions of kind 6 lines read.
    pub fn set_strings(&mut self, strings: Vec<Vec<u16>>) {
        self.strings = strings;
    }

    /// The current record (the index at `0x03001068`), if the state has it.
    fn current_record(&self) -> Option<&PlayerRecord> {
        self.state
            .record(usize::from(self.variables.variables.global_3001068))
    }

    /// The table entry of the current record's character (its `+0x14` byte).
    fn current_character_entry(&self) -> Option<CharacterEntry> {
        let character = self.current_record()?.character();
        self.combat.as_ref()?.character(character).copied()
    }

    /// Whether a modal menu from accessor 167 is open and waits for `answer_menu`.
    pub fn menu_open(&self) -> bool {
        self.menu_open
    }

    /// Gives the open menu the player's selection index. The script resumes on its next step with
    /// that index pushed.
    pub fn answer_menu(&mut self, selection: i32) {
        self.menu_open = false;
        self.menu_answer = Some(selection);
    }

    /// The package the sequence is in. It changes at a kind 7 record, and while a nested package
    /// (accessors 181-184) runs it is that package.
    /// Gives the host the item table, so accessor 213 (item equipped) answers from the state.
    pub fn set_items(&mut self, items: ItemTable) {
        self.items = Some(items);
    }

    /// The shop's list screen while it is open (accessor 206 until B closes it).
    pub fn shop(&self) -> Option<&ShopMenu> {
        self.shop.as_ref()
    }

    /// Runs one frame of the open shop list against the host's state. Returns None when no list is
    /// open. When B closes the list, the script resumes on the next step and the list's entries are
    /// dropped (the original's destructor clears the shared list).
    pub fn shop_step(&mut self, input: &GameInput) -> Option<ShopStep> {
        let shop = self.shop.as_mut()?;
        let step = shop.step(&mut self.state, input);
        if step.closed {
            self.shop = None;
        }
        Some(step)
    }

    /// Whether a kind 3 choice menu is open and waits for the player (`answer_choice`).
    pub fn choice_open(&self) -> bool {
        self.choice_open
    }

    /// The player has closed the choice menu of a kind 3 record, so the record finishes. The
    /// selection stays in accessor 24 (set by `set_choice_selection`) for the bytecode that follows.
    pub fn answer_choice(&mut self) {
        self.choice_open = false;
    }

    /// Writes the cursor's item index to the word accessor 24 reads (`0x03002A60`). The menu calls
    /// it on every cursor move and when the player selects, so the bytecode after the record sees
    /// the choice (confirmed for package 28: accessor 24 selects between Buy, Sell and End).
    pub fn set_choice_selection(&mut self, index: usize) {
        if let Ok(index) = i32::try_from(index) {
            self.variables.variables.global_3002a60 = index;
        }
    }

    /// Writes a signed choice word (e.g. `CHOICE_CANCELLED_WORD = -1` when B/Escape cancels a
    /// choice prompt, matching GBA `FUN_0800AE74`) to IWRAM `0x03002A60` (accessor 24).
    pub fn set_choice_word(&mut self, value: i32) {
        self.variables.variables.global_3002a60 = value;
    }

    /// The item index accessor 24 reads, which is the selection of the last choice menu.
    pub fn choice_selection(&self) -> i32 {
        self.variables.variables.global_3002a60
    }

    /// Gives the host this frame's press edges (the buttons that went down this frame), which
    /// accessor 210 reads. Call it before the step that runs the script.
    pub fn set_press_edges(&mut self, edges: u16) {
        self.press_edges = edges;
    }

    /// Gives the host the placed actors' whole-pixel positions by slot, which accessors 161 and 162
    /// read. Call it before the step that runs the script.
    pub fn set_actor_positions(&mut self, positions: BTreeMap<i32, (i32, i32)>) {
        self.actor_positions = positions;
    }

    /// Gives the host the field's objects (`object_registry::census`), which accessor 55 counts.
    /// Call it before the step that runs the script.
    pub fn set_object_census(&mut self, census: Vec<Census>) {
        self.census = Some(census);
    }

    /// Gives the host the field's collision bitmap, which accessors 203 and 204 search. Call it
    /// before the step that runs the script; the copy is the field's bitmap as it is then.
    pub fn set_collision(&mut self, bitmap: Vec<u8>) {
        self.collision = Some(bitmap);
    }

    /// Tells the host whether the game still runs a modal scene the script waits on (accessors 50
    /// and 58). The script resumes on the first step after this reports false.
    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn package(&self) -> u16 {
        self.current
    }

    /// How many packages are waiting for the running one to end (0 outside nested calls).
    pub fn call_depth(&self) -> usize {
        self.callers.len()
    }

    pub fn state(&self) -> &GameState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut GameState {
        &mut self.state
    }

    pub fn into_state(self) -> GameState {
        self.state
    }

    /// The events so far, in order. Taking them clears the list.
    pub fn take_events(&mut self) -> Vec<StoryEvent> {
        std::mem::take(&mut self.events)
    }

    /// How many times each unknown accessor was called.
    pub fn unknown_accessors(&self) -> &BTreeMap<u8, usize> {
        &self.unknown
    }

    /// The operands (bottom to top) of the first call to each unknown accessor.
    pub fn unknown_first_args(&self) -> &BTreeMap<u8, Vec<i32>> {
        &self.unknown_first_args
    }

    pub fn faults(&self) -> &[StoryFault] {
        &self.faults
    }

    /// Whether a record's bytecode is still running.
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    fn push(&mut self, event: StoryEvent) {
        self.sync_flags();
        self.events.push(event);
    }

    /// Reports the flags that changed since the last check, so each change lands in the event list
    /// before the next command's event.
    fn sync_flags(&mut self) {
        for index in 0..FlagSet::capacity() {
            let Ok(flag) = u16::try_from(index) else {
                break;
            };
            let now = self.state.flags.get(flag).unwrap_or(false);
            let before = self.flags_seen.get(flag).unwrap_or(false);
            if now != before {
                self.events.push(StoryEvent::Flag { flag, set: now });
            }
        }
        self.flags_seen = self.state.flags.clone();
    }

    fn fault(&mut self, index: u16, error: StoryError) {
        self.faults.push(StoryFault {
            package: self.current,
            index,
            error,
        });
    }

    fn start_script(&mut self, index: u16, kind: RecordKind, program: Vec<u8>) {
        let (program, mode, units) = match kind {
            RecordKind::Bytecode => (program, 0, Vec::new()),
            RecordKind::Packed => match decode_packed_stream(&program, PACKED_OUTPUT_BYTES) {
                Ok(unpacked) => (unpacked, 0, Vec::new()),
                Err(error) => return self.fault(index, StoryError::Unpack(error)),
            },
            RecordKind::FormattedPoolText => match self.record_line(index) {
                Some((mode, units)) => (program, mode, units),
                None => return self.fault(index, StoryError::MissingRecord),
            },
            RecordKind::FormattedText
            | RecordKind::Text
            | RecordKind::Choice
            | RecordKind::PoolText
            | RecordKind::Subsequence => {
                return self.push(StoryEvent::Unsupported {
                    index,
                    kind: kind.code(),
                });
            }
        };
        self.job = Some(Job {
            index,
            kind,
            program,
            mode,
            units,
            state: RunnerState::default(),
        });
    }

    /// The mode and pool line of a record in the current package.
    fn record_line(&self, index: u16) -> Option<(u8, Vec<u16>)> {
        let set = self.set;
        match set.sequence(self.current)?.entry(index)? {
            Entry::Record(record) => Some((record.mode, record.units.clone())),
            Entry::Control(_) | Entry::Invalid(_) => None,
        }
    }

    /// Runs the job's bytecode one frame. Returns the progress once the record has finished.
    fn run_job(&mut self, job: &mut Job) -> Option<Progress> {
        let mut runner = ScriptRunner::resume(&job.program, std::mem::take(&mut job.state));
        match runner.run_frame(self) {
            Ok(RunStatus::Suspended(_)) => {
                job.state = runner.into_state();
                None
            }
            Ok(RunStatus::Finished) => Some(self.finish(job, &runner)),
            Err(error) => {
                self.fault(job.index, StoryError::Runner(error));
                Some(Progress::Done)
            }
        }
    }

    fn finish(&mut self, job: &Job, runner: &ScriptRunner<'_>) -> Progress {
        let stack = &runner.execution().stack;
        match job.kind {
            RecordKind::Bytecode | RecordKind::Packed => match stack.as_slice() {
                // The original stores the low halfword of the single value left on the stack.
                [next] => Progress::Jump(*next as u16),
                _ => Progress::Done,
            },
            RecordKind::FormattedPoolText => match format_units(&job.units, stack, &self.strings) {
                Ok(Formatted {
                    units,
                    unresolved_strings,
                }) => {
                    self.push(StoryEvent::Text {
                        index: job.index,
                        mode: job.mode,
                        units: units.clone(),
                        unresolved_strings,
                    });
                    Progress::Text {
                        mode: job.mode,
                        units,
                    }
                }
                Err(error) => {
                    self.fault(job.index, StoryError::Format(error));
                    Progress::Done
                }
            },
            RecordKind::FormattedText
            | RecordKind::Text
            | RecordKind::Choice
            | RecordKind::PoolText
            | RecordKind::Subsequence => Progress::Done,
        }
    }

    /// Accessors 181-184 asked for package `id` while record `index` waits. A package in the set
    /// becomes the current one, and the runner walks it (`Progress::Call`). Any other id is a fault:
    /// the record resumes at once.
    fn begin_call(&mut self, index: u16, id: i32) -> Progress {
        let target = u16::try_from(id)
            .ok()
            .filter(|package| self.set.sequence(*package).is_some());
        let Some(package) = target else {
            self.fault(index, StoryError::UnknownPackage(id));
            return Progress::Pending;
        };
        self.callers.push(Caller {
            package: self.current,
            job: self.job.take(),
        });
        self.current = package;
        Progress::Call(package)
    }
}

impl SequenceScripts<'_> {
    /// Updates the current leader's character ID (`record[leader].+0x14`, accessor 208 /
    /// `0x080036A4` `cmd_set_active_slot`) without changing the active party slot `state[0]`.
    pub fn set_leader_character_id(&mut self, character_id: i32) -> bool {
        let Ok(cid) = u8::try_from(character_id) else {
            return false;
        };
        let Some(record) = self.state.leader_record_mut() else {
            return false;
        };
        let mut bytes = *record.as_bytes();
        bytes[0x14] = cid;
        *record = PlayerRecord::from_bytes(bytes);
        true
    }

    /// Builds a [`DialogueBox`] for a kind-6 formatted pool text line (`StoryEvent::Text`) using
    /// the current leader character ID and confirmed `FUN_08012012` / `FUN_08011F20` mode rule.
    #[must_use]
    pub fn kind6_dialogue_box(
        &self,
        mode: u8,
        units: &[u16],
        portraits: &PortraitTable,
    ) -> DialogueBox {
        DialogueBox::from_mode(units, mode, self.state.leader_character(), portraits)
    }

    /// The flags the run has tested so far (accessors 27 and 28, and the mask read 186).
    #[must_use]
    pub fn flags_tested(&self) -> &BTreeSet<u16> {
        &self.flags_tested
    }
}

impl SequenceHost for SequenceScripts<'_> {
    fn call_finished(&mut self) {
        // The nested package has ended: its caller's package and record are current again.
        if let Some(caller) = self.callers.pop() {
            self.current = caller.package;
            self.job = caller.job;
        }
    }

    fn start(&mut self, event: SequenceEvent) {
        match event {
            SequenceEvent::Script {
                index,
                kind,
                program,
            } => self.start_script(index, kind, program),
            SequenceEvent::Choice { index, lines } => {
                // The builder clears the selection when the menu opens (`*0x08030F04 = 0`).
                self.variables.variables.global_3002a60 = 0;
                self.choice_open = true;
                self.push(StoryEvent::Choice { index, lines })
            }
            SequenceEvent::Subsequence { index, package } => {
                self.current = package;
                self.push(StoryEvent::Subsequence { index, package });
            }
        }
    }

    fn poll(&mut self) -> Progress {
        if self.choice_open {
            return Progress::Pending;
        }
        let Some(mut job) = self.job.take() else {
            return Progress::Done;
        };
        let index = job.index;
        match self.run_job(&mut job) {
            None => {
                self.job = Some(job);
                match self.requested.take() {
                    Some(id) => self.begin_call(index, id),
                    None => Progress::Pending,
                }
            }
            Some(progress) => {
                self.requested = None;
                progress
            }
        }
    }
}

impl ScriptHost for SequenceScripts<'_> {
    fn emit(&mut self, event: ScriptEvent) {
        let mapped = match event {
            ScriptEvent::Warp(warp) => StoryEvent::Warp(warp),
            ScriptEvent::Spawn(spawn) => StoryEvent::Spawn(spawn),
            ScriptEvent::Sfx(sfx) => StoryEvent::Sfx(sfx),
            ScriptEvent::Song(song) => StoryEvent::Song(song),
            ScriptEvent::Sequence { id } => {
                self.push(StoryEvent::RunPackage { package: id });
                self.requested = Some(id);
                return;
            }
            ScriptEvent::OpenSaveMenu { v } => StoryEvent::OpenSaveMenu { v },
            ScriptEvent::ActorCommand {
                accessor,
                slot,
                values,
            } => StoryEvent::ActorCommand {
                accessor,
                slot,
                values,
            },
            ScriptEvent::SpawnFade(spawn) => StoryEvent::SpawnFade(spawn),
            ScriptEvent::StartPendingMessage => StoryEvent::StartPendingMessage,
            ScriptEvent::QueueRun => StoryEvent::QueueRun,
            ScriptEvent::CameraPan { x, y, count } => StoryEvent::CameraPan { x, y, count },
            ScriptEvent::CameraPanToActor { slot, count } => {
                StoryEvent::CameraPanToActor { slot, count }
            }
            ScriptEvent::ActorState {
                accessor,
                slot,
                values,
            } => StoryEvent::ActorState {
                accessor,
                slot,
                values,
            },
            ScriptEvent::ArenaTrigger { slot, min, max } => {
                StoryEvent::ArenaTrigger { slot, min, max }
            }
            ScriptEvent::ObjectMethod { value } => StoryEvent::ObjectMethod { value },
            ScriptEvent::FadeOut { frames } => StoryEvent::FadeOut { frames },
            ScriptEvent::FadeIn { frames } => StoryEvent::FadeIn { frames },
            ScriptEvent::ShowBgLayer { layer } => StoryEvent::ShowBgLayer { layer },
            ScriptEvent::HideBgLayer { layer } => StoryEvent::HideBgLayer { layer },
            ScriptEvent::ActivateZone { index } => StoryEvent::ActivateZone { index },
            ScriptEvent::RefreshArea => StoryEvent::RefreshArea,
            ScriptEvent::BgControl { layer, value } => StoryEvent::BgControl { layer, value },
            ScriptEvent::InsertObject => StoryEvent::InsertObject,
            ScriptEvent::SpawnObject { x, y, kind } => StoryEvent::SpawnObject { x, y, kind },
            ScriptEvent::ConstructObject { kind, x, y } => {
                StoryEvent::ConstructObject { kind, x, y }
            }
            ScriptEvent::ObjectCommand {
                accessor,
                object,
                values,
            } => StoryEvent::ObjectCommand {
                accessor,
                object,
                values,
            },
            ScriptEvent::SlotObject {
                accessor,
                slot,
                values,
            } => StoryEvent::SlotObject {
                accessor,
                slot,
                values,
            },
            ScriptEvent::SpawnAt { kind, x, y } => StoryEvent::SpawnAt { kind, x, y },
            ScriptEvent::SpawnActor { slot } => StoryEvent::SpawnActor { slot },
            ScriptEvent::LayerRect { shown, values } => StoryEvent::LayerRect { shown, values },
            ScriptEvent::AuxLayerRect { shown, values } => {
                StoryEvent::AuxLayerRect { shown, values }
            }
            ScriptEvent::OpponentBar { slot } => StoryEvent::OpponentBar { slot },
            ScriptEvent::Broadcast { message } => StoryEvent::Broadcast { message },
            ScriptEvent::QueueValue { value } => StoryEvent::QueueValue { value },
            ScriptEvent::SetAreaFlag => StoryEvent::SetAreaFlag,
            ScriptEvent::BgBlendTarget { layer, mask } => {
                StoryEvent::BgBlendTarget { layer, mask }
            }
            ScriptEvent::TableMethodCall { index, x, y } => {
                StoryEvent::TableMethodCall { index, x, y }
            }
            ScriptEvent::BgBlendAlpha { eva, evb } => StoryEvent::BgBlendAlpha { eva, evb },
            ScriptEvent::SpawnTemplateObject { id } => StoryEvent::SpawnTemplateObject { id },
            ScriptEvent::ResetScene => StoryEvent::ResetScene,
            ScriptEvent::FuseCharacters {
                target,
                mode,
                first,
                second,
                duration_frames,
            } => StoryEvent::FuseCharacters {
                target,
                mode,
                first,
                second,
                duration_frames,
            },
            ScriptEvent::CountdownTimer { frames } => StoryEvent::CountdownTimer { frames },
            ScriptEvent::SpawnDefaultObject => StoryEvent::SpawnDefaultObject,
            ScriptEvent::GameStateFlag { mask, set } => StoryEvent::GameStateFlag { mask, set },
            ScriptEvent::SpawnEffect4 { x, y, a, b } => StoryEvent::SpawnEffect4 { x, y, a, b },
        };
        self.push(mapped);
    }

    /// Accessor 164 (`0x08002AB6` -> `FUN_08013A90`): appends `technique` to character record
    /// `record`'s technique list (`+0x0D + count`), zeroes its pair bytes (`+0x2E + 2*count..+2`),
    /// and increments count (`+0x0C`).
    fn add_technique(&mut self, record: i32, technique: i32) -> Option<bool> {
        let index = usize::try_from(record).ok()?;
        let tech = u8::try_from(technique).ok()?;
        let rec = self.state.record_mut(index)?;
        let mut bytes = *rec.as_bytes();
        let count = usize::from(bytes[0x0C]);
        // Technique list spans 0x0D..0x14 (7 slots).
        if count >= 7 {
            return Some(false);
        }
        bytes[0x0D + count] = tech;
        bytes[0x2E + 2 * count] = 0;
        bytes[0x2F + 2 * count] = 0;
        bytes[0x0C] = (count + 1) as u8;
        *rec = PlayerRecord::from_bytes(bytes);
        Some(true)
    }

    /// The save scene is not hosted here: report it closed by B (result 1), so the script goes on
    /// as after a cancel (`save_select::SAVE_MENU_CANCEL_RESULT`).
    fn remove_technique(&mut self, record: i32, technique: i32) -> Option<bool> {
        self.state
            .remove_technique(usize::try_from(record).ok()?, u8::try_from(technique).ok()?)
    }

    fn replace_technique(
        &mut self,
        record: i32,
        old_technique: i32,
        new_technique: i32,
    ) -> Option<bool> {
        self.state.replace_technique(
            usize::try_from(record).ok()?,
            u8::try_from(old_technique).ok()?,
            u8::try_from(new_technique).ok()?,
        )
    }

    fn owned_copies(&mut self, item: i32) -> Option<i32> {
        let count = self.state.owned_copies(u32::try_from(item).ok()?);
        i32::try_from(count).ok()
    }

    fn give_item(&mut self, item: i32) -> Option<bool> {
        Some(self.state.give_item(u32::try_from(item).ok()?))
    }

    fn take_item(&mut self, item: i32) -> Option<bool> {
        let items = self.items.as_ref()?;
        self.state.take_item(items, u32::try_from(item).ok()?).ok()
    }

    fn item_equipped(&mut self, item: i32) -> Option<bool> {
        let items = self.items.as_ref()?;
        self.state.item_equipped(items, u16::try_from(item).ok()?)
    }

    fn save_menu_result(&mut self) -> Option<i32> {
        Some(crate::save_select::SAVE_MENU_CANCEL_RESULT)
    }

    fn add_supply(&mut self, item: i32) -> Option<i32> {
        let id = u16::try_from(item).ok()?;
        self.state.add_supplies(id, 1).map(i32::from)
    }

    fn decrement_supply(&mut self, item: i32) -> Option<i32> {
        let id = u16::try_from(item).ok()?;
        self.state.decrement_supply_wrapping(id).map(i32::from)
    }

    fn supply_count(&mut self, item: i32) -> Option<i32> {
        self.supply_count_of(item)
    }

    fn iwram_word(&mut self, address: u32) -> Option<i32> {
        iwram_word_at(address)
    }

    /// The leader's character picks the table entry; bit 0 or bit 1 of its flags byte is the answer.
    fn active_character_flags(&mut self) -> Option<bool> {
        let cid = self.state.leader_character()?;
        let entry = self.combat.as_ref()?.character(cid)?;
        Some(self.transformed || (entry.flags & CHARACTER_FLAG_BITS != 0))
    }

    fn character_key(&mut self, record: i32) -> Option<u16> {
        let index = usize::try_from(record).ok()?;
        let cid = self.state.record(index)?.character();
        Some(self.combat.as_ref()?.character(cid)?.profile_key)
    }

    fn set_character_key(&mut self, record: i32, key: i32) -> Option<()> {
        let index = usize::try_from(record).ok()?;
        let key = u16::try_from(key).ok()?;
        let cid = self.combat.as_ref()?.character_index_by_key(key)?;
        self.state.set_record_character(index, cid)
    }

    fn open_menu(&mut self, value: i32) -> Option<()> {
        self.push(StoryEvent::OpenMenu { value });
        self.menu_open = true;
        Some(())
    }

    fn menu_result(&mut self) -> Option<i32> {
        self.menu_answer.take()
    }

    /// Accessor 200: the level of the current record, from its experience (`0x080135D2`).
    fn current_level(&mut self) -> Option<i32> {
        let record = self.current_record()?;
        let level = self.combat.as_ref()?.level_from_xp(record.experience());
        Some(i32::from(level))
    }

    /// Accessor 234 (`0x0800393C`): the byte for technique `technique` of record `record`. A record
    /// that does not hold the technique gives 0; the original's miss path (`0x0803DF14`) is not
    /// decoded and is taken to only report it.
    fn technique_level(&mut self, record: i32, technique: i32) -> Option<i32> {
        let record = self.state.record(usize::try_from(record).ok()?)?;
        let technique = u8::try_from(technique).ok()?;
        Some(record.technique_level(technique).map_or(0, i32::from))
    }

    fn press_edges(&mut self) -> Option<u16> {
        Some(self.press_edges)
    }

    fn actor_position(&mut self, slot: i32) -> Option<(i32, i32)> {
        self.actor_positions.get(&slot).copied()
    }

    fn count_objects(&mut self, value: i32) -> Option<i32> {
        let census = self.census.as_deref()?;
        i32::try_from(count_matching(census, value)).ok()
    }

    /// The actor's footprint is the player's 16 x 8 (`ACTOR_FOOTPRINT`, **inferred** for the
    /// cutscene actors; the original reads each object's `+0x19C` and `+0x19D` bytes).
    fn free_rect_near_actor(&mut self, slot: i32, size: [i32; 2]) -> Option<[i32; 4]> {
        let (x, y) = self.actor_position(slot)?;
        let bitmap = self.collision.as_deref()?;
        find_rect_near_actor([x, y], ACTOR_FOOTPRINT, size, bitmap)
    }

    fn shop_add_entry(&mut self, entry: ShopEntry) -> Option<()> {
        self.shop_list.push(entry);
        Some(())
    }

    fn shop_open(&mut self) -> Option<()> {
        self.shop = Some(ShopMenu::new(std::mem::take(&mut self.shop_list)));
        Some(())
    }

    fn unknown(&mut self, accessor: u8, args: &[i32], pushes: usize) -> Vec<i32> {
        // Accessor 208 (0xD0, `cmd_set_active_slot`, `0x080036A4`): writes `record[leader].+0x14`
        // directly without changing `state[0]`.
        if accessor == 208
            && let [character_id] = args
            && self.set_leader_character_id(*character_id)
        {
            return vec![0; pushes];
        }
        *self.unknown.entry(accessor).or_insert(0) += 1;
        self.unknown_first_args
            .entry(accessor)
            .or_insert_with(|| args.to_vec());
        self.push(StoryEvent::Unknown {
            accessor,
            args: args.to_vec(),
        });
        vec![0; pushes]
    }

    fn set_active_character(&mut self, slot: i32) -> bool {
        u8::try_from(slot).is_ok_and(|slot| self.state.set_leader(slot).is_ok())
    }

    fn character_flags(&mut self, record: i32) -> Option<&mut u8> {
        usize::try_from(record)
            .ok()
            .and_then(|index| self.state.record_status_mut(index))
    }

    fn note_flag_test(&mut self, flag: i32) {
        if let Ok(flag) = u16::try_from(flag) {
            self.flags_tested.insert(flag);
        }
    }

    fn game_flags(&mut self) -> Option<&mut FlagSet> {
        Some(&mut self.state.flags)
    }

    /// Armed waits resume on the next frame. A nested package (accessors 181-184) does not use this:
    /// the runner does not poll the caller until the nested package has ended (`call_finished`).
    /// Other armed waits (accessor 56) are not modelled (open).
    fn armed_wait_done(&mut self) -> bool {
        true
    }

    /// Modal waits (accessors 50 and 58) hold while the game reports `set_busy`. The shop's list
    /// screen (accessor 206) holds until it closes.
    fn modal_wait_done(&mut self) -> bool {
        !self.busy && self.shop.is_none()
    }
}

impl script_vm::ScriptHost for SequenceScripts<'_> {
    fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
        match index {
            27 | 28 => {
                let Some(&flag) = stack.last() else {
                    return false;
                };
                if let Ok(flag) = u16::try_from(flag) {
                    self.flags_tested.insert(flag);
                }
                let Some(value) = self.state.flags.apply(27, flag) else {
                    return false;
                };
                let value = if index == 27 { value } else { 1 - value };
                stack.pop();
                stack.push(value);
                self.sync_flags();
                true
            }
            29 | 30 => {
                let Some(flag) = stack.pop() else {
                    return false;
                };
                let applied = self.state.flags.apply(index, flag).is_some();
                self.sync_flags();
                applied
            }
            16 => {
                // Accessor 16 is zenie (`0x080003A8`, the word at state `+0x4F4`), not the script's
                // own variable (`docs/re/game-state.md`, section 11).
                stack.push(i32::try_from(self.state.zenie()).unwrap_or(i32::MAX));
                true
            }
            127 => {
                // Replaces the supply id on top with that supply's count (`0x08000B08`).
                let Some(item) = stack.last().copied() else {
                    return false;
                };
                let Some(count) = self.supply_count_of(item) else {
                    return false;
                };
                if let Some(top) = stack.last_mut() {
                    *top = count;
                }
                true
            }
            22 | 23 => {
                // The current character's name: the string id at `+0x02` (22) or `+0x04` (23) of its
                // table entry (`0x0800062C`, `0x08000678`). The original pushes the ROM pointer of
                // that string from table `0x0806BCE8`; the port pushes the id (see `format_units`).
                let Some(entry) = self.current_character_entry() else {
                    return false;
                };
                let id = if index == 22 {
                    entry.name_id
                } else {
                    entry.name_upper_id
                };
                stack.push(i32::from(id));
                true
            }
            246 => {
                // Pushes the IWRAM word `0x03001004` (`0x08003BEA`).
                let Some(word) = iwram_word_at(IWRAM_WORD_246) else {
                    return false;
                };
                stack.push(word);
                true
            }
            12..=15 => {
                // The current character's HP, max HP, Ki and max Ki halfwords (`+0x16`, `+0x18`, `+0x1A`,
                // `+0x1C`). The story host keeps no character mirror, so the state's record answers.
                let offset = match index {
                    12 => STAT_HP,
                    13 => STAT_MAX_HP,
                    14 => STAT_KI,
                    _ => STAT_MAX_KI,
                };
                let Some(value) = self
                    .current_record()
                    .and_then(|record| record.script_halfword(offset))
                else {
                    return false;
                };
                stack.push(value);
                true
            }
            _ => script_vm::ScriptHost::read_accessor(&mut self.variables, index, stack),
        }
    }

    fn write_accessor(&mut self, index: u8, value: i32) -> bool {
        if index == 16 {
            // Accessor 16 stores `max(value, 0)` (`0x080005C4`).
            let zenie = u32::try_from(value.max(0)).unwrap_or(0);
            self.state.set_zenie(zenie);
            return true;
        }
        if (12..=15).contains(&index) {
            // The current character's HP (12, clamped to the max), max HP (13, sets both), Ki (14, clamped to
            // the max; mode 0 field, **inferred**) and max Ki (15, sets both), as `script_vm` writes them.
            let record_index = usize::from(self.variables.variables.global_3001068);
            let Some(record) = self.state.record_mut(record_index) else {
                return false;
            };
            let mut stats = record.stats();
            match index {
                12 => stats.hp = value.clamp(0, i32::from(stats.max_hp)) as u16,
                13 => {
                    stats.hp = value as u16;
                    stats.max_hp = value as u16;
                }
                14 => stats.ki = value.clamp(0, i32::from(stats.max_ki)) as u16,
                _ => {
                    stats.ki = value as u16;
                    stats.max_ki = value as u16;
                }
            }
            record.set_stats(&stats);
            return true;
        }
        script_vm::ScriptHost::write_accessor(&mut self.variables, index, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::choice::{ChoiceMenu, ChoiceOutcome};
    use crate::input::{GameButton, GameInput};
    use crate::sequence::{SequenceError, SequenceRunner, SequenceStatus};
    use crate::text::parse_string_table;
    use std::collections::VecDeque;

    /// The extracted sequences (`assets/text/sequences.json`). The tests never read the ROM.
    const SEQUENCES: &str = include_str!("../../../assets/text/sequences.json");
    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");
    const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");
    const STRINGS_JSON: &str = include_str!("../../../assets/text/strings.json");
    /// The fixed start: package 4 is New Game's script (`docs/re/field-flow.md`).
    const START_PACKAGE: u16 = 4;
    /// Frames to run one package before giving up.
    const FRAME_BOUND: u32 = 20_000;

    fn new_game() -> GameState {
        let tables = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        GameState::new_game(&tables).expect("new game builds")
    }

    fn sequences() -> SequenceSet {
        SequenceSet::from_json(SEQUENCES).expect("sequences.json loads")
    }

    /// How a drive ended.
    #[derive(Debug)]
    enum Outcome {
        Finished,
        Bound,
        Error(SequenceError),
    }

    /// Steps the package with A pressed for one frame in every eight, so every text box advances.
    /// Modal menus (accessor 167) are answered with selection 0, the headless default.
    fn drive<'a>(
        set: &'a SequenceSet,
        state: GameState,
        package: u16,
    ) -> (SequenceScripts<'a>, Outcome) {
        drive_answering(set, state, package, 0)
    }

    /// `drive`, with every modal menu answered with selection `answer`.
    fn drive_answering<'a>(
        set: &'a SequenceSet,
        state: GameState,
        package: u16,
        answer: i32,
    ) -> (SequenceScripts<'a>, Outcome) {
        let mut runner = match SequenceRunner::new(set, package) {
            Ok(runner) => runner,
            Err(error) => {
                return (
                    SequenceScripts::new(set, state, package),
                    Outcome::Error(error),
                );
            }
        };
        let mut host = SequenceScripts::new(set, state, package);
        host.set_items(ItemTable::parse(ITEMS_JSON).expect("items.json loads"));
        host.set_combat_tables(combat_tables());
        host.set_strings(parse_string_table(STRINGS_JSON).expect("strings.json loads"));
        let mut input = GameInput::from_current_bits(0);
        for frame in 0..FRAME_BOUND {
            let held = if frame % 8 == 4 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            host.set_press_edges(input.gba_current_bits() & !input.gba_previous_bits());
            let step = runner.step(&input, &mut host);
            if host.menu_open() {
                host.answer_menu(answer);
            }
            match step {
                Ok(SequenceStatus::Finished) => {
                    return (host, Outcome::Finished);
                }
                Ok(SequenceStatus::Running) => {}
                Err(error) => return (host, Outcome::Error(error)),
            }
        }
        (host, Outcome::Bound)
    }

    fn combat_tables() -> CombatTables {
        CombatTables::from_json(COMBAT_JSON).expect("combat.json loads")
    }

    /// Builds a sequence set from JSON given as a list of entries for package 1.
    fn small_set(entries: &str) -> SequenceSet {
        let text = format!(
            r#"{{"sequences":[{{"package":1,"address":"0x08000000","entries":[{entries}]}}]}}"#
        );
        SequenceSet::from_json(&text).expect("test sequence loads")
    }

    fn run_small(set: &SequenceSet) -> (SequenceScripts<'_>, Outcome) {
        drive(set, new_game(), 1)
    }

    #[test]
    fn printf_subset_matches_the_original_conversions() {
        let text = |units: &[u16]| String::from_utf16(units).expect("ascii output");
        let format = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let out = format_units(&format("ab%dc"), &[42], &[]).expect("formats");
        assert_eq!(text(&out.units), "ab42c");
        let out = format_units(&format("%d"), &[-5], &[]).expect("formats");
        assert_eq!(text(&out.units), "-5");
        let out = format_units(&format("%3d"), &[7], &[]).expect("formats");
        assert_eq!(text(&out.units), "  7");
        let out = format_units(&format("%03d"), &[7], &[]).expect("formats");
        assert_eq!(text(&out.units), "007");
        let out = format_units(&format("%3d"), &[-5], &[]).expect("formats");
        assert_eq!(text(&out.units), " -5");
        // The original pads before the sign: a zero-padded negative reads "0-5".
        let out = format_units(&format("%03d"), &[-5], &[]).expect("formats");
        assert_eq!(text(&out.units), "0-5");
        let out = format_units(&format("[%s]"), &[0x0800_0000], &[]).expect("formats");
        assert_eq!(text(&out.units), "[]");
        assert_eq!(out.unresolved_strings, 1);
        let names: Vec<Vec<u16>> = vec![vec![0x47, 0x6F, 0x6B, 0x75]];
        let out = format_units(&format("[%s]"), &[0], &names).expect("formats");
        assert_eq!(text(&out.units), "[Goku]");
        assert_eq!(out.unresolved_strings, 0);
        let out = format_units(&format("[%s]"), &[1], &names).expect("formats");
        assert_eq!(text(&out.units), "[]");
        assert_eq!(out.unresolved_strings, 1);
        let out = format_units(&format("%x%d"), &[9], &[]).expect("formats");
        assert_eq!(
            text(&out.units),
            "9",
            "an unknown conversion takes no argument"
        );
        let out = format_units(&format("end\0ignored"), &[], &[]).expect("formats");
        assert_eq!(text(&out.units), "end");
        assert_eq!(
            format_units(&format("%d%d"), &[1], &[]),
            Err(FormatError::MissingArgument { at: 3 })
        );
    }

    #[test]
    fn single_value_on_the_stack_is_the_next_entry() {
        // push 7; end. Kind 0 with one value left: the next entry is 7 (a control word).
        let set = small_set(
            r#"{"index":0,"address":"0x08000100","kind":0,"next":3,"mode":0,"bytes":"000000000711"},
               {"index":3,"control":"0x00000000"},
               {"index":7,"control":"0x00000000"}"#,
        );
        let mut runner = SequenceRunner::new(&set, 1).expect("package 1");
        let mut host = SequenceScripts::new(&set, new_game(), 1);
        let input = GameInput::from_current_bits(0);
        let status = runner.step(&input, &mut host).expect("steps");
        assert_eq!(status, SequenceStatus::Finished);
        assert_eq!(runner.cursor(), 7, "branch to the value left on the stack");
        assert!(host.faults().is_empty());
    }

    #[test]
    fn an_empty_stack_moves_to_the_record_next_entry() {
        // end, with nothing pushed: no branch, so the record's next entry (3) runs.
        let set = small_set(
            r#"{"index":0,"address":"0x08000100","kind":0,"next":3,"mode":0,"bytes":"00000011"},
               {"index":3,"control":"0x00000000"},
               {"index":7,"control":"0x00000000"}"#,
        );
        let (host, outcome) = run_small(&set);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty());
    }

    /// Accessor 210 pushes bit 0 of the input's press-edge word (`0x03003304`), so a record that
    /// sets flag `v` with it sets flag 1 only on a frame A went down.
    #[test]
    fn accessor_210_reads_the_a_press_edge_of_the_frame() {
        // read accessor 210 (push v); read accessor 29 (set flag v); end.
        let set = small_set(
            r#"{"index":0,"address":"0x08000100","kind":0,"next":3,"mode":0,"bytes":"00000002d2021d11"},
               {"index":3,"control":"0x00000000"}"#,
        );
        for edges in [0_u16, 1] {
            let mut runner = SequenceRunner::new(&set, 1).expect("the test package runs");
            let mut host = SequenceScripts::new(&set, new_game(), 1);
            host.set_press_edges(edges);
            let input = GameInput::from_current_bits(0);
            let mut finished = false;
            for _ in 0..16 {
                if let Ok(SequenceStatus::Finished) = runner.step(&input, &mut host) {
                    finished = true;
                    break;
                }
            }
            assert!(finished, "the record ends");
            assert!(host.faults().is_empty(), "{:?}", host.faults());
            assert_eq!(host.state().flag(1), edges == 1, "press edges {edges:#x}");
            assert_eq!(host.state().flag(0), edges == 0, "press edges {edges:#x}");
        }
    }

    #[test]
    fn a_flag_set_from_bytecode_reaches_the_game_state() {
        // push 5; read accessor 29 (set flag); end.
        let set = small_set(
            r#"{"index":0,"address":"0x08000100","kind":0,"next":3,"mode":0,"bytes":"0000000005021d11"},
               {"index":3,"control":"0x00000000"}"#,
        );
        let (mut host, outcome) = run_small(&set);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.state().flag(5));
        let events = host.take_events();
        assert!(
            events.contains(&StoryEvent::Flag { flag: 5, set: true }),
            "{events:?}"
        );
    }

    /// Runs the opening (package 4) with A pressed, prints every event and flag change in order,
    /// and checks the warp and the song the first record starts.
    #[test]
    fn opening_runs_to_the_end_with_its_warp_and_song() {
        let set = sequences();
        let (mut host, outcome) = drive(&set, new_game(), START_PACKAGE);
        eprintln!("opening outcome: {outcome:?}");
        let events = host.take_events();
        for event in &events {
            eprintln!("opening event: {event:?}");
        }
        for fault in host.faults() {
            eprintln!("opening fault: {fault:?}");
        }
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        assert!(events.contains(&StoryEvent::Song(36)), "song 36 starts");
        assert!(
            events.iter().any(|event| matches!(
                event,
                StoryEvent::Warp(Warp {
                    group: 0,
                    area: 2,
                    fade: true,
                    ..
                })
            )),
            "the first record warps to group 0 area 2 with a fade (field-flow.md says area 4)"
        );
    }

    /// Runs one package (`CHAIN_PACKAGE`) from saga `CHAIN_SAGA`'s flag state and prints every event in
    /// order, with the faults and the final state's map. A diagnostic for the saga chains
    /// (`docs/re/story-harness.md`, "Saga chains"); it runs only with `--ignored`.
    #[test]
    #[ignore = "diagnostic: set CHAIN_PACKAGE and CHAIN_SAGA, run with --ignored --nocapture"]
    fn saga_card_chain_events() {
        let package: u16 = std::env::var("CHAIN_PACKAGE")
            .expect("CHAIN_PACKAGE")
            .parse()
            .expect("CHAIN_PACKAGE is a package number");
        let saga: u8 = std::env::var("CHAIN_SAGA")
            .expect("CHAIN_SAGA")
            .parse()
            .expect("CHAIN_SAGA is a saga number");
        let mut state = new_game();
        let start = crate::saga_start::saga_start_entry(saga).expect("saga entry loads");
        for flag in start.flags {
            state.set_flag(flag).expect("flag in range");
        }
        if let Ok(record) = std::env::var("CHAIN_RECORD") {
            state.active_record = record.parse().expect("CHAIN_RECORD is a record index");
        }
        if let Ok(xp) = std::env::var("CHAIN_XP") {
            let xp: u32 = xp.parse().expect("CHAIN_XP is an experience value");
            for record in &mut state.records {
                let mut stats = record.stats();
                stats.exp = xp;
                record.set_stats(&stats);
            }
        }
        let set = sequences();
        let (mut host, outcome) = drive(&set, state, package);
        eprintln!("outcome {outcome:?} faults {:?}", host.faults());
        for event in host.take_events() {
            eprintln!("{event:?}");
        }
        let state = host.state();
        eprintln!("map {:?} position {:?}", state.map, state.position);
    }

    /// Package 516 alone (accessor 183's target in package 38). Its first record warps to group 0
    /// area 96 with no fade (the varint `81 40` decodes to 96), then plays song 37. It never warps
    /// to Snake Way (group 1, area 1): the Snake Way spawn is in package 38, after the call.
    #[test]
    fn package_516_warps_to_group_0_area_96_and_never_to_snake_way() {
        let set = sequences();
        let (mut host, outcome) = drive(&set, new_game(), 516);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        let events = host.take_events();
        assert_eq!(
            events.first(),
            Some(&StoryEvent::Warp(Warp {
                group: 0,
                area: 96,
                selector: 1,
                x: 0,
                y: 0,
                fade: false,
            }))
        );
        assert!(events.contains(&StoryEvent::Song(37)));
        assert!(
            !events.iter().any(|event| matches!(
                event,
                StoryEvent::Warp(Warp {
                    group: 1,
                    area: 1,
                    ..
                }) | StoryEvent::Spawn(Spawn {
                    group: 1,
                    area: 1,
                    ..
                })
            )),
            "{events:?}"
        );
    }

    /// The opening (package 4) runs package 38 through its kind 7 record. Package 38 starts package
    /// 516 first, and its own bytecode resumes after 516 ends (confirmed: `scene_push` runs the
    /// nested sequence to its end). The events are in that order, and the last area change is the
    /// spawn at group 1 area 1 (Snake Way) at (8, 167), after the warp to group 0 area 2.
    #[test]
    fn opening_runs_package_516_then_resumes_package_38() {
        let set = sequences();
        let (mut host, outcome) = drive(&set, new_game(), START_PACKAGE);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        let events = host.take_events();
        // Each event is searched for after the one before it, so an earlier song 37 does not count.
        let after = |from: usize, wanted: &StoryEvent| {
            events[from..]
                .iter()
                .position(|event| event == wanted)
                .map(|offset| from + offset)
                .unwrap_or_else(|| panic!("{wanted:?} is after {from} in {events:?}"))
        };
        let call = after(0, &StoryEvent::RunPackage { package: 516 });
        let nested_song = after(call, &StoryEvent::Song(37));
        let resumed_song = after(nested_song, &StoryEvent::Song(15));
        let warp_area_2 = after(
            resumed_song,
            &StoryEvent::Warp(Warp {
                group: 0,
                area: 2,
                selector: 0,
                x: 0,
                y: 0,
                fade: false,
            }),
        );
        let snake_way = after(
            warp_area_2,
            &StoryEvent::Spawn(Spawn {
                group: 1,
                area: 1,
                x: 8,
                y: 167,
            }),
        );
        assert!(snake_way > warp_area_2);
        let last_area_change = events
            .iter()
            .rev()
            .find(|event| matches!(event, StoryEvent::Warp(_) | StoryEvent::Spawn(_)));
        assert_eq!(
            last_area_change,
            Some(&StoryEvent::Spawn(Spawn {
                group: 1,
                area: 1,
                x: 8,
                y: 167,
            })),
            "the opening ends by placing the player on Snake Way"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, StoryEvent::Spawn(_)))
                .count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events.last(),
            Some(&StoryEvent::SpawnActor { slot: 0 }),
            "accessor 51 spawns the slot's actor (decoded; it was an unknown command)"
        );
    }

    /// The opening (package 4, A pressed every eighth frame) with the game's busy flag: a camera
    /// pan (accessor 50 with count 1) holds the script for its 113 frames, so the walk that follows
    /// it (accessor 96 to (80, 192)) comes after the pan's last frame. The pan with count 300 takes
    /// one frame, and the spawn on Snake Way comes before the first pan.
    #[test]
    fn opening_holds_each_camera_pan_until_it_ends_before_its_walk() {
        const PAN_FRAMES: u32 = 113;
        let set = sequences();
        let mut runner = SequenceRunner::new(&set, START_PACKAGE).expect("package 4 is in the set");
        let mut host = SequenceScripts::new(&set, new_game(), START_PACKAGE);
        let mut input = GameInput::from_current_bits(0);
        let mut busy_frames = 0_u32;
        let mut log = Vec::new();
        let mut finished = false;
        for frame in 0..FRAME_BOUND {
            host.set_busy(busy_frames > 0);
            let held = if frame % 8 == 4 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            let status = runner.step(&input, &mut host).expect("the opening runs");
            for event in host.take_events() {
                if let StoryEvent::CameraPan { count, .. } = event {
                    busy_frames = if count == 1 { PAN_FRAMES } else { 1 };
                }
                log.push((frame, event));
            }
            busy_frames = busy_frames.saturating_sub(1);
            if status == SequenceStatus::Finished {
                finished = true;
                break;
            }
        }
        assert!(finished, "the opening finishes");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        let frame_of = |wanted: &StoryEvent| {
            log.iter()
                .find(|(_, event)| event == wanted)
                .map(|(frame, _)| *frame)
                .unwrap_or_else(|| panic!("{wanted:?} is in the opening"))
        };
        let spawn = frame_of(&StoryEvent::Spawn(Spawn {
            group: 1,
            area: 1,
            x: 8,
            y: 167,
        }));
        let pan = frame_of(&StoryEvent::CameraPan {
            x: 32,
            y: 112,
            count: 1,
        });
        let walk = frame_of(&StoryEvent::ActorCommand {
            accessor: 96,
            slot: 0,
            values: vec![80, 192],
        });
        assert!(spawn < pan, "the spawn on Snake Way comes first");
        assert!(
            walk >= pan + PAN_FRAMES,
            "the walk waits for the pan: pan at {pan}, walk at {walk}"
        );
    }

    /// Package 28 is a shop: entry 1 is a choice menu. The record holds the sequence until the host
    /// answers it (the original's menu waits for the player), and the record's `next` follows once it
    /// is answered. Without the answer the sweep reports the package as bounded, not errored.
    #[test]
    fn a_choice_record_holds_the_sequence_until_it_is_answered() {
        const SHOP_PACKAGE: u16 = 28;
        const MENU_ENTRY: u16 = 1;
        let set = sequences();
        let mut runner = SequenceRunner::new(&set, SHOP_PACKAGE).expect("package 28 is in the set");
        let mut host = SequenceScripts::new(&set, new_game(), SHOP_PACKAGE);
        host.set_items(ItemTable::parse(ITEMS_JSON).expect("items.json loads"));
        let input = GameInput::from_current_bits(0);
        for _ in 0..50 {
            runner.step(&input, &mut host).expect("the shop runs");
        }
        assert_eq!(runner.cursor(), MENU_ENTRY, "the menu holds the sequence");
        assert!(host.take_events().iter().any(|event| matches!(
            event,
            StoryEvent::Choice {
                index: MENU_ENTRY,
                ..
            }
        )));
        host.answer_choice();
        runner.step(&input, &mut host).expect("the shop resumes");
        assert_ne!(
            runner.cursor(),
            MENU_ENTRY,
            "the answered menu lets the sequence move on"
        );
        assert!(host.faults().is_empty(), "{:?}", host.faults());
    }

    /// Plays the shop (package 28) as the cutscene screen does: each kind 3 record opens a
    /// `ChoiceMenu`, the player moves its cursor down to the next pick in `picks` and presses A, and
    /// the host's selection follows the cursor. Returns the host and the accessor 205 calls (the
    /// shop's list entries, as their popped values) once `count` of them have run.
    fn play_shop<'a>(
        set: &'a SequenceSet,
        state: GameState,
        picks: &[usize],
        count: usize,
    ) -> (SequenceScripts<'a>, Vec<Vec<i32>>) {
        const SHOP_PACKAGE: u16 = 28;
        let mut runner = SequenceRunner::new(set, SHOP_PACKAGE).expect("package 28 is in the set");
        let mut host = SequenceScripts::new(set, state, SHOP_PACKAGE);
        host.set_items(ItemTable::parse(ITEMS_JSON).expect("items.json loads"));
        let mut picks: VecDeque<usize> = picks.iter().copied().collect();
        let mut taps: VecDeque<GameButton> = VecDeque::new();
        let mut menu: Option<ChoiceMenu> = None;
        let mut listing = Vec::new();
        let mut input = GameInput::from_current_bits(0);
        let mut releasing = false;
        'frames: for _ in 0..FRAME_BOUND {
            let held = if releasing {
                releasing = false;
                0
            } else if let Some(button) = taps.pop_front() {
                releasing = true;
                button.mask()
            } else {
                0
            };
            input.advance(held);
            if let Some(open) = menu.as_mut() {
                let step = open.step(&input);
                host.set_choice_selection(open.selected());
                if let ChoiceOutcome::Selected(_) = step.outcome {
                    host.answer_choice();
                    menu = None;
                }
            } else if let Err(error) = runner.step(&input, &mut host) {
                panic!("the shop runs: {error}");
            }
            for event in host.take_events() {
                if let StoryEvent::Choice { lines, .. } = event {
                    // The shop loops back to its menu after the list; the picks end there.
                    let Some(pick) = picks.pop_front() else {
                        break 'frames;
                    };
                    taps.extend(std::iter::repeat_n(GameButton::Down, pick));
                    taps.push_back(GameButton::A);
                    menu = Some(ChoiceMenu::new(&lines));
                }
            }
            if let Some(shop) = host.shop() {
                // The list screen opened: the entries the script pushed, as accessor 205 passed them.
                listing = shop
                    .entries()
                    .iter()
                    .map(|entry| vec![entry.group, entry.item, entry.price, entry.stock])
                    .collect();
                break;
            }
            if listing.len() >= count {
                break;
            }
        }
        (host, listing)
    }

    /// The Items list of the shop with flag 119 clear: the group, item id and base price of each
    /// entry (`docs/re/shops.md`, entry 6). The prices are the bytecode's base prices.
    const ITEMS_LIST: [(i32, i32, i32); 8] = [
        (0, 0, 100),
        (0, 1, 200),
        (0, 2, 400),
        (0, 3, 600),
        (0, 10, 50),
        (0, 11, 100),
        (0, 12, 200),
        (0, 13, 350),
    ];

    /// The Equipment list with flag 119 clear (entry 7), group 1.
    const EQUIPMENT_LIST: [(i32, i32, i32); 13] = [
        (1, 5, 100),
        (1, 6, 300),
        (1, 7, 495),
        (1, 10, 850),
        (1, 48, 50),
        (1, 50, 500),
        (1, 82, 50),
        (1, 84, 475),
        (1, 85, 820),
        (1, 120, 350),
        (1, 122, 600),
        (1, 125, 840),
        (1, 121, 4500),
    ];

    /// The list entry an accessor 205 call carries: `[group, item, price, flags]`, bottom first.
    fn listed(entries: &[(i32, i32, i32)], percent: i32) -> Vec<Vec<i32>> {
        entries
            .iter()
            .map(|&(group, item, base)| vec![group, item, base * percent / 100, 0])
            .collect()
    }

    /// Buy then Items: the Items list runs at the base prices when nothing is equipped for a
    /// discount (confirmed bytecode, `docs/re/shops.md`).
    #[test]
    fn buying_items_lists_the_items_at_their_base_prices() {
        let set = sequences();
        let (host, listing) = play_shop(&set, new_game(), &[0, 0], ITEMS_LIST.len());
        assert_eq!(listing, listed(&ITEMS_LIST, 100));
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        assert_eq!(host.choice_selection(), 0, "the cursor stayed on Items");
    }

    /// Buy then Equipment (the second item): the selection reaches the bytecode, so the branch
    /// lands on entry 7 and the Equipment list runs.
    #[test]
    fn buying_equipment_lists_the_equipment_at_its_base_prices() {
        let set = sequences();
        let (_, listing) = play_shop(&set, new_game(), &[0, 1], EQUIPMENT_LIST.len());
        assert_eq!(listing, listed(&EQUIPMENT_LIST, 100));
    }

    /// Stylish Haori (body, item 27) and Monocle (accessories, item 129) are worn: each takes 10
    /// percent off the list (accessor 213 in the bytecode of entry 5), so the Items list is at 80.
    #[test]
    fn worn_discount_items_take_ten_percent_each_off_the_list() {
        let set = sequences();
        let items = ItemTable::parse(ITEMS_JSON).expect("items.json loads");
        let mut state = new_game();
        for item in [27_u16, 129] {
            let slot = items.item(item).expect("item in the table").slot;
            assert!(
                state.records[0].set_equipped_item(usize::from(slot), u32::from(item)),
                "item {item} equips in slot {slot}"
            );
        }
        let (_, listing) = play_shop(&set, state, &[0, 0], ITEMS_LIST.len());
        assert_eq!(listing, listed(&ITEMS_LIST, 80));
    }

    /// Two packages for the nested-call tests. Package 1 is bytecode that plays song 5, pushes the
    /// package `callee` and reads accessor 181 (starts it), then plays song 6. Package 2 plays song
    /// 9. Records are `next` (u16, little-endian), kind 0, then the program at +3.
    fn caller_and_callee(callee: u8) -> String {
        let caller = [
            "030000".to_owned(), // next 3, kind 0
            "0005".to_owned(),
            "0223".to_owned(),         // push 5, read accessor 35 (song)
            format!("00{callee:02x}"), // push the callee package
            "02b5".to_owned(),         // read accessor 181 (start the package)
            "0006".to_owned(),
            "0223".to_owned(), // push 6, song
            "11".to_owned(),   // end
        ]
        .concat();
        let callee_bytes = ["030000", "0009", "0223", "11"].concat();
        format!(
            r#"{{"sequences":[
                {{"package":1,"address":"0x08000000","entries":[
                    {{"index":0,"address":"0x08000100","kind":0,"next":3,"mode":0,"bytes":"{caller}"}},
                    {{"index":3,"control":"0x00000000"}}]}},
                {{"package":2,"address":"0x08000200","entries":[
                    {{"index":0,"address":"0x08000300","kind":0,"next":3,"mode":0,"bytes":"{callee_bytes}"}},
                    {{"index":3,"control":"0x00000000"}}]}}]}}"#
        )
    }

    /// Accessor 181 starts a nested package and the caller's bytecode waits for it: song 5, then
    /// the nested package's song 9, then the caller's song 6.
    #[test]
    fn nested_package_runs_to_its_end_before_the_caller_resumes() {
        let text = caller_and_callee(2);
        let set = SequenceSet::from_json(&text).expect("fixture loads");
        let (mut host, outcome) = drive(&set, new_game(), 1);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        assert_eq!(
            host.take_events(),
            vec![
                StoryEvent::Song(5),
                StoryEvent::RunPackage { package: 2 },
                StoryEvent::Song(9),
                StoryEvent::Song(6),
            ]
        );
    }

    /// A package that starts itself nests until `MAX_CALL_DEPTH`, which the runner reports.
    #[test]
    fn a_package_that_calls_itself_stops_at_the_depth_limit() {
        let text = caller_and_callee(1);
        let set = SequenceSet::from_json(&text).expect("fixture loads");
        let (_host, outcome) = drive(&set, new_game(), 1);
        assert!(
            matches!(
                outcome,
                Outcome::Error(SequenceError::CallDepth { package: 1 })
            ),
            "{outcome:?}"
        );
    }

    /// An id that is not a package is a fault for the record. The caller resumes at once.
    #[test]
    fn an_unknown_nested_package_is_a_fault_and_the_caller_resumes() {
        let text = caller_and_callee(99);
        let set = SequenceSet::from_json(&text).expect("fixture loads");
        let (mut host, outcome) = drive(&set, new_game(), 1);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert_eq!(host.faults().len(), 1, "{:?}", host.faults());
        assert!(matches!(
            host.faults()[0].error,
            StoryError::UnknownPackage(99)
        ));
        assert_eq!(
            host.take_events(),
            vec![
                StoryEvent::Song(5),
                StoryEvent::RunPackage { package: 99 },
                StoryEvent::Song(6),
            ]
        );
    }

    /// Runs every extracted package with A pressed and reports the outcomes and the unknown
    /// accessors, most called first.
    #[test]
    fn every_package_runs_to_its_end_or_the_bound() {
        let set = sequences();
        let mut finished = 0_usize;
        let mut bound = 0_usize;
        let mut errors = 0_usize;
        let mut unknown: BTreeMap<u8, usize> = BTreeMap::new();
        let mut unknown_packages: BTreeMap<u8, usize> = BTreeMap::new();
        let mut fault_kinds: BTreeMap<String, usize> = BTreeMap::new();
        let mut distinct: std::collections::BTreeSet<(u16, u16, String)> = Default::default();
        let mut faults = 0_usize;
        let mut packages = 0_usize;
        let mut waiting_on_menu = 0_usize;
        let mut waiting_on_shop = 0_usize;
        for package in set.packages().collect::<Vec<u16>>() {
            packages += 1;
            let (host, outcome) = drive(&set, new_game(), package);
            match outcome {
                Outcome::Finished => finished += 1,
                Outcome::Bound => {
                    bound += 1;
                    if host.choice_open() {
                        waiting_on_menu += 1;
                        eprintln!("package {package}: bound, waiting on a choice menu");
                    } else if host.shop().is_some() {
                        waiting_on_shop += 1;
                        eprintln!("package {package}: bound, waiting on a shop list");
                    } else {
                        eprintln!("package {package}: bound");
                    }
                }
                Outcome::Error(error) => {
                    errors += 1;
                    eprintln!("package {package}: error {error}");
                }
            }
            faults += host.faults().len();
            for fault in host.faults() {
                let text = format!("{:?}", fault.error);
                let kind: String = text.chars().take(70).collect();
                *fault_kinds
                    .entry(kind.chars().take(24).collect())
                    .or_insert(0) += 1;
                distinct.insert((
                    fault.package,
                    fault.index,
                    kind.chars().take(24).collect::<String>(),
                ));
            }
            for (accessor, count) in host.unknown_accessors() {
                *unknown.entry(*accessor).or_insert(0) += count;
                *unknown_packages.entry(*accessor).or_insert(0) += 1;
            }
        }
        let mut ranked: Vec<(u8, usize)> = unknown.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        eprintln!(
            "packages {packages}: finished {finished}, bound {bound} ({waiting_on_menu} waiting on a choice menu, {waiting_on_shop} on a shop list), errors {errors}, record faults {faults}"
        );
        eprintln!("distinct unknown accessors: {}", ranked.len());
        for (accessor, count) in ranked.iter().take(40) {
            let packages = unknown_packages.get(accessor).copied().unwrap_or(0);
            eprintln!(
                "unknown accessor {accessor} (0x{accessor:02X}): {count} calls in {packages} packages"
            );
        }
        for (kind, count) in &fault_kinds {
            eprintln!("record fault {kind}: {count}");
        }
        eprintln!("distinct faulting records: {}", distinct.len());
        assert_eq!(finished + bound + errors, packages);
        // The sweep's expected outcome. A change in these numbers is a change in how packages run:
        // check the packages named in `docs/re/dialogue.md` (Sweep) before updating them.
        // Bounded (39): 30 wait on a choice menu (6 kind-3 shop menus: 28, 30, 31, 33, 34, 36; plus
        // 24 kind-5 PoolText records whose final page has an interactive `-` choice menu split by
        // `sequence::split_pool_choice`, including 257, 258, 259 which now prompt before opening
        // their shop list, and 186, 266 which previously looped), 0 wait on an open shop list, and
        // 9 are loops (17, 27, 215, 216, 218, 227, 451, 464, 469). Errors: 6, 519 and 520 read a
        // table word past their package table.
        assert_eq!(
            (finished, bound, errors),
            // 480 finished and 39 bound (was 499 and 20): `sequence::split_pool_choice` now opens
            // interactive choice menus for 24 kind-5 PoolText prompts (19 previously finished, 3
            // previously waited on a shop list, and 2 previously looped).
            (480, 39, 3),
            "the sweep outcome changed"
        );
        assert_eq!(waiting_on_menu, 30, "packages waiting on a choice menu");
        assert_eq!(waiting_on_shop, 0, "packages waiting on a shop list");
    }

    /// The level-up package (3) names the leader and shows the level and the stat points, as kind 6
    /// lines. Record 0 is the new game's character (template 0) at level 60 (`docs/re/combat.md`).
    #[test]
    fn the_level_up_package_names_the_leader_and_gives_the_level() {
        let set = sequences();
        let (mut host, outcome) = drive(&set, new_game(), 3);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        let lines: Vec<String> = host
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                StoryEvent::Text { units, .. } => Some(String::from_utf16_lossy(&units)),
                _ => None,
            })
            .collect();
        assert_eq!(lines[0], "Goku has reached level 60!");
        assert!(lines[1].starts_with("Goku currently has "), "{lines:?}");
    }

    /// Every object event the sweep emits, counted by variant and kind. Accessor 178's kind is a
    /// string id (the title cards "Chapter 1", "Match 1 Fight!"), accessor 107's kind is a speed for
    /// the mover of vtable `0x0804B894`; neither reaches the walking enemy's constructor
    /// (`docs/re/script-commands.md`, `docs/re/player-damage.md` section 13).
    #[test]
    fn object_events_by_package() {
        let set = sequences();
        let mut constructed: BTreeMap<i32, usize> = BTreeMap::new();
        let mut spawned: BTreeMap<i32, usize> = BTreeMap::new();
        let mut inserted = 0_usize;
        let mut unknown_134: Vec<(u16, i32)> = Vec::new();
        for package in set.packages().collect::<Vec<u16>>() {
            let (mut host, _outcome) = drive(&set, new_game(), package);
            for event in host.take_events() {
                match event {
                    StoryEvent::ConstructObject { kind, .. } => {
                        *constructed.entry(kind).or_insert(0) += 1;
                    }
                    StoryEvent::SpawnObject { kind, .. } => {
                        *spawned.entry(kind).or_insert(0) += 1;
                    }
                    StoryEvent::InsertObject => inserted += 1,
                    StoryEvent::Unknown {
                        accessor: 134,
                        args,
                    } => {
                        unknown_134.push((package, args.first().copied().unwrap_or(0)));
                    }
                    _ => {}
                }
            }
        }
        let constructed_events: usize = constructed.values().sum();
        let spawned_events: usize = spawned.values().sum();
        // 52 (was 54), 311 (was 317), 127 (was 137): 24 kind-5 PoolText choice packages now wait
        // on their choice menu (`sequence::split_pool_choice`) before reaching post-choice events.
        assert_eq!(constructed_events, 52, "accessor 178 events");
        assert_eq!(spawned_events, 311, "accessor 107 events");
        assert_eq!(inserted, 127, "accessor 47 events");
        assert!(
            constructed
                .keys()
                .all(|kind| *kind == 0 || (1450..=1533).contains(kind)),
            "accessor 178 kinds are string ids: {constructed:?}"
        );
        assert_eq!(
            unknown_134,
            vec![(365, 56), (496, 75)],
            "accessor 134 calls (unmodelled)"
        );
    }

    /// Runs package 28 as the cutscene screen does until its list screen (accessor 206) opens. Each
    /// kind 3 record is answered with the next value of `answers` (the greeting's Buy is 0, the
    /// category menu's Items is 0 and Equipment is 1). Returns the runner and the host, the list open.
    fn open_shop_list<'a>(
        set: &'a SequenceSet,
        state: GameState,
        answers: &[usize],
    ) -> (SequenceRunner<'a>, SequenceScripts<'a>) {
        const SHOP_PACKAGE: u16 = 28;
        let mut runner = SequenceRunner::new(set, SHOP_PACKAGE).expect("package 28 is in the set");
        let mut host = SequenceScripts::new(set, state, SHOP_PACKAGE);
        host.set_items(ItemTable::parse(ITEMS_JSON).expect("items.json loads"));
        let mut answers: VecDeque<usize> = answers.iter().copied().collect();
        let input = GameInput::from_current_bits(0);
        for _ in 0..FRAME_BOUND {
            if host.shop().is_some() {
                return (runner, host);
            }
            if host.choice_open() {
                let answer = answers.pop_front().expect("a menu was not expected");
                host.set_choice_selection(answer);
                host.answer_choice();
            } else {
                runner.step(&input, &mut host).expect("the shop runs");
            }
        }
        panic!("the shop's list did not open");
    }

    /// An input frame where `button` was just pressed.
    fn tap(button: GameButton) -> GameInput {
        let mut input = GameInput::from_current_bits(0);
        input.advance(button.mask());
        input
    }

    /// The accessor that emitted an event, where the event names one or implies one.
    fn accessor_of(event: &StoryEvent) -> Option<u8> {
        match event {
            StoryEvent::ActorCommand { accessor, .. }
            | StoryEvent::ObjectCommand { accessor, .. }
            | StoryEvent::SlotObject { accessor, .. }
            | StoryEvent::Unknown { accessor, .. } => Some(*accessor),
            StoryEvent::Warp(_) => None,
            StoryEvent::Spawn(_) => Some(119),
            StoryEvent::SpawnFade(_) => Some(118),
            StoryEvent::Sfx(_) => None,
            StoryEvent::Song(_) => Some(35),
            StoryEvent::Flag { .. } => None,
            StoryEvent::RunPackage { .. } => None,
            StoryEvent::StartPendingMessage => Some(48),
            StoryEvent::QueueRun => Some(58),
            StoryEvent::QueueValue { .. } => Some(57),
            StoryEvent::CameraPan { .. } => Some(50),
            StoryEvent::CameraPanToActor { .. } => Some(49),
            StoryEvent::ActorState { accessor, .. } => Some(*accessor),
            StoryEvent::ArenaTrigger { .. } => Some(144),
            StoryEvent::ObjectMethod { .. } => Some(54),
            StoryEvent::FadeOut { .. } => Some(120),
            StoryEvent::FadeIn { .. } => Some(121),
            StoryEvent::ShowBgLayer { .. } => Some(37),
            StoryEvent::HideBgLayer { .. } => Some(38),
            StoryEvent::ActivateZone { .. } => Some(138),
            StoryEvent::RefreshArea => Some(139),
            StoryEvent::BgControl { .. } => Some(39),
            StoryEvent::InsertObject => Some(47),
            StoryEvent::SpawnObject { .. } => Some(107),
            StoryEvent::ConstructObject { .. } => Some(178),
            StoryEvent::SpawnAt { .. } => Some(53),
            StoryEvent::SpawnActor { .. } => Some(51),
            StoryEvent::LayerRect { shown: true, .. } => Some(43),
            StoryEvent::LayerRect { shown: false, .. } => Some(44),
            StoryEvent::AuxLayerRect { shown: true, .. } => Some(45),
            StoryEvent::AuxLayerRect { shown: false, .. } => Some(46),
            StoryEvent::OpponentBar { .. } => Some(143),
            StoryEvent::Broadcast { message: 0x1C } => Some(189),
            StoryEvent::Broadcast { message: 0x27 } => Some(239),
            StoryEvent::Broadcast { .. } => Some(145),
            StoryEvent::SetAreaFlag => Some(113),
            StoryEvent::BgBlendTarget { .. } => Some(40),
            StoryEvent::TableMethodCall { .. } => Some(41),
            StoryEvent::BgBlendAlpha { .. } => Some(42),
            StoryEvent::SpawnTemplateObject { .. } => Some(132),
            StoryEvent::ResetScene => Some(142),
            StoryEvent::FuseCharacters { .. } => Some(168),
            StoryEvent::CountdownTimer { frames: Some(_) } => Some(174),
            StoryEvent::CountdownTimer { frames: None } => Some(175),
            StoryEvent::SpawnDefaultObject => Some(176),
            StoryEvent::GameStateFlag { mask: 0x10, set: true } => Some(191),
            StoryEvent::GameStateFlag { mask: 0x10, set: false } => Some(192),
            StoryEvent::GameStateFlag { mask: 0x20, set: true } => Some(196),
            StoryEvent::GameStateFlag { mask: 0x20, set: false } => Some(197),
            StoryEvent::GameStateFlag { .. } => None,
            StoryEvent::SpawnEffect4 { .. } => Some(244),
            StoryEvent::Text { .. }
            | StoryEvent::Choice { .. }
            | StoryEvent::Subsequence { .. }
            | StoryEvent::Unsupported { .. }
            | StoryEvent::OpenSaveMenu { .. }
            | StoryEvent::OpenMenu { .. } => None,
        }
    }

    /// Tallies every event the sweep emits by the accessor that produced it (`accessor_of`), over
    /// all packages, and the number of packages each accessor appears in. The ranking is what the
    /// A3 queue of unported commands is ordered by (`docs/re/script-commands.md`). Printed, not
    /// asserted: the tallies move with every port.
    #[test]
    fn events_by_accessor_across_packages() {
        let set = sequences();
        let mut uses: BTreeMap<u8, usize> = BTreeMap::new();
        let mut packages_with: BTreeMap<u8, usize> = BTreeMap::new();
        for package in set.packages().collect::<Vec<u16>>() {
            let (mut host, _outcome) = drive(&set, new_game(), package);
            let mut seen: std::collections::BTreeSet<u8> = Default::default();
            for event in host.take_events() {
                if let Some(accessor) = accessor_of(&event) {
                    *uses.entry(accessor).or_insert(0) += 1;
                    seen.insert(accessor);
                }
            }
            for accessor in seen {
                *packages_with.entry(accessor).or_insert(0) += 1;
            }
        }
        let mut ranked: Vec<(u8, usize)> = uses.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        for (accessor, count) in &ranked {
            let packages = packages_with.get(accessor).copied().unwrap_or(0);
            eprintln!("event accessor {accessor}: {count} events in {packages} packages");
        }
        assert!(!ranked.is_empty(), "the sweep emits events");
    }

    /// The Items list opens with its first entry, Miso Soup (item 0), at 100 zenie. A purchase takes
    /// the price from zenie and adds the supply to the state (`docs/re/shops.md`, sections 5 and 7).
    #[test]
    fn buying_a_supply_from_the_items_list_takes_its_price_and_counts_it() {
        let set = sequences();
        let (_, mut host) = open_shop_list(&set, new_game(), &[0, 0]);
        assert_eq!(
            host.shop().map(|shop| shop.entries().len()),
            Some(ITEMS_LIST.len())
        );
        assert_eq!(host.state().zenie(), 100);
        let step = host
            .shop_step(&tap(GameButton::A))
            .expect("the list is open");
        assert_eq!(step.sound, Some(crate::shop::SFX_BOUGHT));
        assert_eq!(host.state().zenie(), 0, "100 zenie pays the price of 100");
        assert_eq!(host.state().supply_count(0), Some(1));
        assert!(host.faults().is_empty(), "{:?}", host.faults());
    }

    /// The Equipment list's first entry is Cotton Gi (item 5) at 100. The purchase gives the item to
    /// the owned list, so accessor 146 counts it.
    #[test]
    fn buying_equipment_from_the_list_gives_the_item() {
        let set = sequences();
        let (_, mut host) = open_shop_list(&set, new_game(), &[0, 1]);
        host.shop_step(&tap(GameButton::A))
            .expect("the list is open");
        assert_eq!(host.state().zenie(), 0);
        assert_eq!(host.state().owned_copies(5), 1);
    }

    /// With 99 zenie a 100 purchase is refused: nothing changes and the list stays open.
    #[test]
    fn a_purchase_the_zenie_cannot_pay_is_refused() {
        let set = sequences();
        let mut state = new_game();
        state.set_zenie(99);
        let (_, mut host) = open_shop_list(&set, state, &[0, 0]);
        let step = host
            .shop_step(&tap(GameButton::A))
            .expect("the list is open");
        assert_eq!(step.sound, Some(crate::shop::SFX_DENIED));
        assert_eq!(host.state().zenie(), 99);
        assert_eq!(host.state().supply_count(0), Some(0));
        assert!(host.shop().is_some(), "the list stays open");
    }

    /// B closes the list and the script goes on: the category menu comes back (entries 6 and 7 end
    /// with `next = 4`), so the host reports a choice again.
    #[test]
    fn b_closes_the_list_and_the_category_menu_comes_back() {
        let set = sequences();
        let (mut runner, mut host) = open_shop_list(&set, new_game(), &[0, 0]);
        let step = host
            .shop_step(&tap(GameButton::B))
            .expect("the list is open");
        assert!(step.closed);
        assert!(host.shop().is_none());
        let input = GameInput::from_current_bits(0);
        runner.step(&input, &mut host).expect("the shop resumes");
        assert!(host.choice_open(), "the category menu is back");
    }

    /// Accessor 16 is the zenie word: a script read sees the state, and a script write sets it
    /// (clamped at 0).
    #[test]
    fn accessor_16_reads_and_writes_the_zenie_word() {
        let set = sequences();
        let mut host = SequenceScripts::new(&set, new_game(), 28);
        host.state_mut().set_zenie(42);
        let mut stack = Vec::new();
        assert!(script_vm::ScriptHost::read_accessor(
            &mut host, 16, &mut stack
        ));
        assert_eq!(stack, vec![42]);
        assert!(script_vm::ScriptHost::write_accessor(&mut host, 16, -5));
        assert_eq!(host.state().zenie(), 0);
    }

    /// The Janemba prelude, run in the order the story gives it (`docs/re/gameplay-scenes.md`,
    /// "Janemba prelude"). Each package finishes on its own; flags 123 (Vegeta is available) and 124
    /// (Pikkon is down) are set by the packages that run first.
    fn after_janemba_prelude(set: &SequenceSet) -> GameState {
        let mut state = new_game();
        for package in [446_u16, 447, 448, 449, 450] {
            let (host, outcome) = drive(set, state, package);
            assert!(
                matches!(outcome, Outcome::Finished),
                "package {package} finishes"
            );
            state = host.into_state();
        }
        state
    }

    #[test]
    fn janemba_prelude_packages_finish_and_set_their_flags() {
        let set = sequences();
        let state = after_janemba_prelude(&set);
        assert!(state.flag(123), "446 sets flag 123");
        assert!(state.flag(124), "448 sets flag 124");
    }

    /// The fusion attempt (package 451) ends on a nonzero menu selection. Its entry 17 pushes the
    /// selection into context word 3, and the record then compares the word its nested package 501
    /// leaves in context word 2 (102 is the fused result). The package ends at entry 20, the fused
    /// character's line, and clears flag 279 on the way. The ending (452) then sets flag 125.
    /// Package 452's caller is not in the extracted bytecode (`docs/re/gameplay-scenes.md`), so the
    /// test starts it directly.
    #[test]
    fn janemba_fusion_ends_on_a_nonzero_selection_and_the_ending_sets_flag_125() {
        let set = sequences();
        let state = after_janemba_prelude(&set);
        let (host, outcome) = drive_answering(&set, state, 451, 1);
        assert!(
            matches!(outcome, Outcome::Finished),
            "451 finishes on a nonzero selection, got {outcome:?}"
        );
        let state = host.into_state();
        assert!(!state.flag(279), "the fusion pass clears flag 279");
        assert!(!state.flag(125), "the ending has not run yet");
        let (host, outcome) = drive(&set, state, 452);
        assert!(
            matches!(outcome, Outcome::Finished),
            "452 finishes, got {outcome:?}"
        );
        assert!(host.state().flag(125), "452 sets flag 125");
    }

    /// Accessor 155 reads bits 0 and 1 of the leader's character table entry, and accessor 156 the
    /// profile key of a record's character. Without the table both stay unknown (`None`).
    #[test]
    fn accessors_155_and_156_read_the_character_table_through_the_records() {
        let set = sequences();
        let tables = combat_tables();
        let mut host = SequenceScripts::new(&set, new_game(), 1);
        assert_eq!(host.active_character_flags(), None, "no table, no answer");
        assert_eq!(host.character_key(0), None, "no table, no answer");
        host.set_combat_tables(tables.clone());
        let leader = host.state().leader_character().expect("leader record");
        let entry = tables.character(leader).expect("leader entry");
        assert_eq!(host.active_character_flags(), Some(entry.flags & 0x03 != 0));
        let record = host.state().record(0).expect("record 0").character();
        let key = tables.character(record).expect("record 0 entry");
        assert_eq!(host.character_key(0), Some(key.profile_key));
        assert_eq!(host.character_key(9), None, "there are nine records");
        assert_eq!(
            host.character_key(-1),
            None,
            "a negative record is no record"
        );
    }

    /// Accessor 167 holds the script until the game answers, and the answer is taken once.
    #[test]
    fn accessor_167_opens_the_menu_and_the_answer_is_the_selection() {
        let set = sequences();
        let mut host = SequenceScripts::new(&set, new_game(), 1);
        assert_eq!(host.open_menu(2), Some(()));
        assert!(host.menu_open());
        assert_eq!(host.menu_result(), None, "the menu waits for the player");
        host.answer_menu(1);
        assert!(!host.menu_open());
        assert_eq!(host.menu_result(), Some(1));
        assert_eq!(host.menu_result(), None, "the answer is taken once");
        assert!(
            host.take_events()
                .iter()
                .any(|event| matches!(event, StoryEvent::OpenMenu { value: 2 })),
            "the game is told the menu opened"
        );
    }

    /// The field's collision (`resource_a` of group 4, area 1, selector 1) and an actor at (200, 120):
    /// the search answers the same rect as the bitmap test does (`collision_bitmap` tests).
    const REAL_COLLISION: &[u8] = include_bytes!("../../../assets/content/resources/0826a2d4.bin");

    /// Accessors 203 and 204 search the field's collision from the actor's position. Without a
    /// placed actor or without the collision bitmap the host has no answer.
    #[test]
    fn the_free_rect_query_needs_the_actor_and_the_field_collision() {
        let set = sequences();
        let mut host = SequenceScripts::new(&set, new_game(), START_PACKAGE);
        assert_eq!(host.free_rect_near_actor(4, [16, 8]), None);
        host.set_actor_positions(BTreeMap::from([(4, (200, 120))]));
        assert_eq!(host.free_rect_near_actor(4, [16, 8]), None);
        host.set_collision(REAL_COLLISION.to_vec());
        assert_eq!(
            host.free_rect_near_actor(4, [16, 8]),
            Some([240, 104, 256, 112])
        );
        assert_eq!(
            host.free_rect_near_actor(9, [16, 8]),
            None,
            "slot 9 is unplaced"
        );
    }

    #[test]
    fn accessor_208_updates_leader_character_and_kind6_dialogue_box_uses_it() {
        const PORTRAITS: &str = include_str!("../../../assets/portraits/portraits.json");
        let portraits = PortraitTable::from_json(PORTRAITS)
            .unwrap_or_else(|error| panic!("portraits.json: {error}"));
        let set = sequences();
        let mut host = SequenceScripts::new(&set, new_game(), START_PACKAGE);
        let initial_slot = host.state().leader();

        // Accessor 208 (0xD0): push 26 (character id) -> updates record[leader].+0x14 without
        // changing state[0] and does not count as an unknown accessor.
        let _ = host.unknown(208, &[26], 0);
        assert_eq!(host.state().leader(), initial_slot);
        assert_eq!(host.state().leader_character(), Some(26));
        assert!(!host.unknown_accessors().contains_key(&208));

        // Reset back to Goku (character 2) and build a kind-6 DialogueBox with mode 2 (leader face).
        let _ = host.unknown(208, &[2], 0);
        let units: Vec<u16> = "Goku reached level 51!".bytes().map(u16::from).collect();
        let dialogue = host.kind6_dialogue_box(2, &units, &portraits);
        assert_eq!(dialogue.speaker(), Some(2));
        assert_eq!(dialogue.portrait(), Some(0x39));
        assert_eq!(dialogue.view().lines, ["Goku reached level 51!"]);
    }

    /// BUG-0009: PKG 101 runs Webfoot's 2004 GBA ROM anti-piracy check (`02 f6` reading IWRAM
    /// `0x03001004`). With `BOOT_WORD_1004 == 0`, it branches past package 37 cleanly and never
    /// emits `"The game will not run on this hardware."`.
    #[test]
    fn package_101_passes_hardware_check_and_never_triggers_anti_piracy_trap() {
        let set = sequences();
        let (mut host, outcome) = drive(&set, new_game(), 101);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        let events = host.take_events();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, StoryEvent::RunPackage { package: 37 })),
            "PKG 101 must skip anti-piracy trap package 37"
        );
        for event in &events {
            if let StoryEvent::Text { units, .. } = event {
                let text = String::from_utf16_lossy(units);
                assert!(
                    !text.contains("The game will not run on this hardware."),
                    "anti-piracy message emitted: {text}"
                );
            }
        }
    }

    /// Accessors 49, 52, 69, and 144 map cleanly to `StoryEvent` variants in `SequenceScripts`,
    /// and accessors 55, 161, 162, 203, and 204 never fall back to `Unknown`.
    #[test]
    fn story_host_handles_top_script_accessors_without_unknown() {
        // Program:
        // - 49 (0x31) on unplaced slot 9 with count 30 -> CameraPanToActor { slot: 9, count: 30 }
        // - 52 (0x34) -> ActorState { accessor: 52, slot: None, values: [] }
        // - 69 (0x45) [4, 10, 20, 30] -> ActorState { accessor: 69, slot: Some(4), values: [10, 20, 30] }
        // - 144 (0x90) [98, 20, 100] -> ArenaTrigger { slot: 98, min: 20, max: 100 }
        // - 161 (0xA1) & 162 (0xA2) on unplaced slot 9 -> push 0, queued via 57
        // - 55 (0x37) with no census -> push 0, queued via 57
        // - 203 (0xCB) & 204 (0xCC) with no collision -> push (0, 0), queued via 57
        let program = [
            "030000",
            "0009001e0231",         // 49(9, 30)
            "0234",                 // 52()
            "0004000a0014001e0245", // 69(4, 10, 20, 30)
            "0062001400640290",     // 144(98, 20, 100)
            "000902a10239",         // 161(9) -> 57
            "000902a20239",         // 162(9) -> 57
            "000702370239",         // 55(7) -> 57
            "00090010000802cb0239", // 203(9, 16, 8) -> 57
            "00090010000802cc0239", // 204(9, 16, 8) -> 57
            "11",
        ]
        .concat();
        let set = small_set(&format!(
            r#"{{"index":0,"address":"0x08000100","kind":0,"next":3,"mode":0,"bytes":"{program}"}},
               {{"index":3,"control":"0x00000000"}}"#
        ));
        let (mut host, outcome) = run_small(&set);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        assert!(
            host.unknown_accessors().is_empty(),
            "no unknown accessors: {:?}",
            host.unknown_accessors()
        );
        assert_eq!(
            host.take_events(),
            vec![
                StoryEvent::CameraPanToActor { slot: 9, count: 30 },
                StoryEvent::ActorState {
                    accessor: 52,
                    slot: None,
                    values: Vec::new(),
                },
                StoryEvent::ActorState {
                    accessor: 69,
                    slot: Some(4),
                    values: vec![10, 20, 30],
                },
                StoryEvent::ArenaTrigger {
                    slot: 98,
                    min: 20,
                    max: 100,
                },
                StoryEvent::QueueValue { value: 0 },
                StoryEvent::QueueValue { value: 0 },
                StoryEvent::QueueValue { value: 0 },
                StoryEvent::QueueValue { value: 0 },
                StoryEvent::QueueValue { value: 0 },
            ]
        );
    }

    #[test]
    fn story_host_handles_accessor_164_add_technique_and_150_and_179() {
        // Record 0: add technique 9 (acc 164), read char flag 0 (acc 150 -> queue 57),
        // compute sin(64) * 50 (acc 179 -> queue 57), broadcast 0x1C (acc 189), broadcast 0x27 (acc 239).
        let program = [
            "030000",
            "0000000902a4", // 164(0, 9)
            "000002960239", // 150(0) -> 57
            "0032004002b30239", // 179(50, 64) -> 57
            "02bd",         // 189()
            "02ef",         // 239()
            "11",
        ]
        .concat();
        let set = small_set(&format!(
            r#"{{"index":0,"address":"0x08000100","kind":0,"next":3,"mode":0,"bytes":"{program}"}},
               {{"index":3,"control":"0x00000000"}}"#
        ));
        let mut state = new_game();
        let before_count = state.record(0).expect("record 0").techniques().len();
        *state.record_status_mut(0).expect("status 0") |= 0x01;
        let (mut host, outcome) = drive(&set, state, 1);
        assert!(matches!(outcome, Outcome::Finished), "{outcome:?}");
        assert!(host.faults().is_empty(), "{:?}", host.faults());
        assert!(
            host.unknown_accessors().is_empty(),
            "{:?}",
            host.unknown_accessors()
        );
        let techs = host.state().record(0).expect("record 0").techniques();
        assert_eq!(techs.len(), before_count + 1);
        assert_eq!(techs.last(), Some(&9));
        assert_eq!(
            host.take_events(),
            vec![
                StoryEvent::QueueValue { value: 1 },
                StoryEvent::QueueValue { value: 50 },
                StoryEvent::Broadcast { message: 0x1C },
                StoryEvent::Broadcast { message: 0x27 },
            ]
        );
    }
}
