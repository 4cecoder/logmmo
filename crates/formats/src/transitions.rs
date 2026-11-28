//! Map transitions: the trigger records that move the player from one map to another, read from
//! the area's list-E entries in `rom-content.json`, and the pure rule that decides when one fires.
//! The behaviour is from `FUN_080071F8` (door) and `FUN_080075AC` (edge); see
//! `docs/re/transitions.md` for the evidence and the open points.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::game_state::GameState;

/// Size of a trigger record (list E entries point to one of these).
pub const RECORD_SIZE: usize = 0x18;
/// Factory word of a door record: the object's `enter` is `FUN_080071F8` (vtable `0x08049BC4`).
pub const DOOR_FACTORY: u32 = 0x0800_72CD;
/// Factory word of an edge record: the object's `enter` is `FUN_080075AC` (vtable `0x0804A09C`).
pub const EDGE_FACTORY: u32 = 0x0800_7675;
/// Per-frame trigger-list walker (`FUN_080126D4`), called from `field_scene_zone_update`
/// (`0x08006E3C`, call site `0x08006E4E`) and the 2-actor scene update (`0x08021DFE`/`0x08021E06`).
pub const TRIGGER_WALK_FN: u32 = 0x0801_26D4;
/// Field scene slot-10 update (`0x08006E3C`, vtable `0x080494AC` `+0x28`), primary caller of
/// `FUN_080126D4`.
pub const FIELD_SCENE_ZONE_UPDATE_FN: u32 = 0x0800_6E3C;
/// Record `+0x04` handler factory (`0x0800776C`/`0x0800776D`): returns repeat-every-frame
/// singleton handler `0x0300195C` (`vt[1]` = `0x080125E8`). Used by 825 of 834 edge/door records.
pub const HANDLER_FACTORY_REPEAT: u32 = 0x0800_776D;
/// Record `+0x04` handler factory (`0x080077DE`/`0x080077DF`): returns one-shot singleton handler
/// `0x03001960` (`vt[1]` = `0x080077B4`, unlinks trigger via `FUN_0801268A` if list generation is
/// unchanged). Used by 9 of 834 edge/door records.
pub const HANDLER_FACTORY_ONESHOT: u32 = 0x0800_77DF;
/// Record `+0x04` handler factory (`0x08007790`/`0x08007791`): allocates an 8-byte edge-triggered
/// on-enter handler (vtable `0x0804E0AC`, `vt[2]` = `0x08007774`) that fires only when the player
/// enters the box (`frame_counter != last_frame + 1`).
pub const HANDLER_FACTORY_ON_ENTER: u32 = 0x0800_7791;
/// GBA A-button interact handler factories (`0x0800770D` save/chest/sign, `0x0800774F` facing-up
/// chalkboard/exhibit/chest, `0x08007753`/`0x08007759`/`0x0800775F` directional shop/prop interact,
/// `0x0802266F` special interact). These must NEVER auto-fire on walk-on collision (`BUG-0037`).
pub const HANDLER_FACTORIES_INTERACT: [u32; 6] = [
    0x0800_770D,
    0x0800_774F,
    0x0800_7753,
    0x0800_7759,
    0x0800_775F,
    0x0802_266F,
];
/// IWRAM address of the deferred/invalidated area-refresh flag set to `1` by accessor 139
/// (`0x08002702`) when `list[0x33]` (`+0xCC`, walk in progress) is nonzero.
pub const AREA_REFRESH_FLAG_ADDRESS: u32 = 0x0300_2A58;
/// IWRAM address of the disabled/walk-in player state object installed by `FUN_08010D7C`
/// (`player_disable_controller`). Initialized by the startup stub at `0x08048494..0x080484BE`
/// with vtable `0x0804E00C` at `+0x00` and animation frame-rate shift `3` at `+0x04`.
pub const DOORWAY_WALK_CONTROLLER_ADDRESS: u32 = 0x0300_2B54;
/// ROM vtable of the `0x03002B54` walk-in state object: slot 0 `0x08013340` (enter: resets anim
/// via `FUN_0800DE60` and clears `player[+0x1CC] = 0`), slot 1 `0x0800DEB0` (anim tick with
/// `>> 3` shift), slot 2 `0x08013352` (table walk at 0.5 px/frame), slot 3 `0x0804F5B0` (exit).
pub const DOORWAY_WALK_VTABLE_ADDRESS: u32 = 0x0804_E00C;
/// ROM constructor of the 32-frame exit fade scene (`FUN_08006D98`, vtable `0x0804BB74`,
/// slot 10 `FUN_08007132`).
pub const DOORWAY_EXIT_SCENE_CTOR: u32 = 0x0800_6D98;
/// ROM constructor of the 32-frame entry fade scene (`FUN_08006DD6`, vtable `0x0804B57C`,
/// slot 10 `FUN_080070E4`).
pub const DOORWAY_ENTRY_SCENE_CTOR: u32 = 0x0800_6DD6;
/// ROM address of the 4-direction 24.8 fixed-point velocity table read by `FUN_08013352`
/// (`(dx, dy)` i32 pairs for facing `0..=3`: Down, Up, Left, Right).
pub const DOORWAY_WALK_VELOCITY_TABLE_ADDRESS: u32 = 0x083C_34B0;
/// Number of frames in each doorway fade walk (`0x100 / 8 = 32` frames, moving `16` px total).
pub const DOORWAY_WALK_FRAMES: u8 = 32;
/// Maximum palette fade counter (`0x100`) used by `FUN_08007132` (exit) and `FUN_080070E4`
/// (entry), passed to `FUN_08007074(0, 0, 0, 0x100 - counter)`.
pub const DOORWAY_FADE_COUNTER_MAX: u16 = 0x0100;
/// Per-frame counter decrement/increment (`8`) stored at scene `+0x08` by `FUN_08006D98` and
/// `FUN_08006DD6`.
pub const DOORWAY_FADE_STEP: u16 = 8;
/// Per-frame walk step in 24.8 fixed-point subpixels (`128` = `0.5` px/frame) from ROM table
/// `0x083C34B0`.
pub const DOORWAY_WALK_STEP_SUBPIXELS: i32 = 128;
/// Sprite animation slot (`1` = walk) selected by `FUN_08010D7C` via `FUN_0800ECDA(player, 1)`.
pub const DOORWAY_WALK_ANIM_SLOT: u8 = 1;
/// Right-shift applied to the animation timer in `FUN_0800DEB0` (`*(u8 *)(0x03002B54 + 4) = 3`,
/// i.e. 8 frames per sprite animation frame).
pub const DOORWAY_WALK_ANIM_SHIFT: u8 = 3;
/// Default arrival lock frames observed between map change and `FUN_08006DD6` on `(1, 5, 1)` and
/// `(1, 4, 1)` (`docs/re/lockstep.md`, "The fade walks").
pub const DOORWAY_DEFAULT_ENTRY_LOCK_FRAMES: u8 = 32;
/// Confirmed 24.8 fixed-point `(dx, dy)` walk-in velocities from ROM `0x083C34B0` for facings
/// `0` (Down), `1` (Up), `2` (Left), and `3` (Right).
pub const DOORWAY_WALK_VELOCITIES: [(i32, i32); 4] = [
    (0, DOORWAY_WALK_STEP_SUBPIXELS),
    (0, -DOORWAY_WALK_STEP_SUBPIXELS),
    (-DOORWAY_WALK_STEP_SUBPIXELS, 0),
    (DOORWAY_WALK_STEP_SUBPIXELS, 0),
];
const MANIFEST_NAME: &str = "rom-content.json";
const DOOR_KEY: &str = "door_071f8";
const EDGE_KEY: &str = "edge_075ac";
/// IWRAM address of the word the trigger tests (the `+2` halfword of the object at 0x03003300,
/// which the player's `vt[0x84]` getter returns). Its value is the active-high held-button mask
/// (see `docs/re/transitions.md`, section 5). **likely**: the IDA trace reads it the same way.
pub const HELD_BUTTONS_ADDRESS: u32 = 0x0300_3302;
/// Held-button bits (GBA KEYINPUT layout, active high). Bits 4 and 5 are read by the movement
/// routine `0x080103A6`; the D-pad values are the trigger masks in the mask tables.
pub const BUTTON_A: u16 = 0x0001;
pub const BUTTON_B: u16 = 0x0002;
pub const BUTTON_RIGHT: u16 = 0x0010;
pub const BUTTON_LEFT: u16 = 0x0020;
pub const BUTTON_UP: u16 = 0x0040;
pub const BUTTON_DOWN: u16 = 0x0080;

#[derive(Debug)]
pub enum TransitionError {
    Io(std::io::Error),
    Manifest(serde_json::Error),
    NoTriggers,
    MissingMaskTable(&'static str),
    Record(String),
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "reading the content manifest: {error}"),
            Self::Manifest(error) => write!(f, "parsing the content manifest: {error}"),
            Self::NoTriggers => write!(f, "the content manifest has no map_triggers key"),
            Self::MissingMaskTable(key) => write!(f, "map_triggers has no mask table {key}"),
            Self::Record(message) => write!(f, "trigger record: {message}"),
        }
    }
}

impl std::error::Error for TransitionError {}

impl From<std::io::Error> for TransitionError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for TransitionError {
    fn from(error: serde_json::Error) -> Self {
        Self::Manifest(error)
    }
}

/// Which factory built the record. The door and the edge differ in the function that runs on
/// entry and in the destination rule (see [`transition_at`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TriggerKind {
    Door,
    Edge,
}

/// Dispatch policy of the handler object constructed by `FUN_08009AEC` from record `+0x04`
/// (`docs/re/transitions.md`, section 2c/3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TriggerHandlerMode {
    /// `0x0800776D` -> singleton `0x0300195C`: fires every frame while conditions hold.
    Repeat,
    /// `0x080077DF` -> singleton `0x03001960`: fires once and unlinks itself via `FUN_0801268A`
    /// if the list generation (`list[0x32]`) did not change during the enter callback.
    OneShot,
    /// `0x08007791` -> 8-byte object (vtable `0x0804E0AC`): fires only on box entry
    /// (`list[0x31] != last_frame + 1`).
    OnEnter,
    /// GBA A-button interact zones (chests, chalkboards, exhibits, shop counters, signs).
    Interact,
    /// Any other factory address stored at record `+0x04`.
    Unknown(u32),
}

impl TriggerHandlerMode {
    /// Classifies a record `+0x04` handler factory address (`FUN_08009AEC`).
    #[must_use]
    pub const fn from_factory(factory: u32) -> Self {
        match factory {
            HANDLER_FACTORY_REPEAT => Self::Repeat,
            HANDLER_FACTORY_ONESHOT => Self::OneShot,
            HANDLER_FACTORY_ON_ENTER => Self::OnEnter,
            0x0800_770D
            | 0x0800_774F
            | 0x0800_7753
            | 0x0800_7759
            | 0x0800_775F
            | 0x0802_266F => Self::Interact,
            other => Self::Unknown(other),
        }
    }
}

/// The activation word of a spawn or trigger record, decoded from `FUN_08004784` (confirmed for
/// every case). The word is the same in list 0, list E, the map triggers and the talk and save
/// triggers, so every table uses this one type. The gate is tested when the area loads and again
/// whenever a story flag changes (see [`Activation::is_active`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Activation {
    /// Word 0.
    Always,
    /// Nonzero with a zero high halfword.
    Never,
    /// High halfword 1: active when the flag is set.
    FlagSet(u16),
    /// High halfword 2: active when the flag is clear.
    FlagClear(u16),
    /// High halfword 3: active when the flag is set, and the test clears it. [`Activation::is_active`]
    /// only reads the flag; `GameState::take_activation` applies the clear.
    FlagTake(u16),
    /// High halfword 4 or more: the word is a ROM address of raw bytecode. It is evaluated only
    /// when the bytecode is at hand (`GameState::evaluate_script`).
    Script(u32),
}

impl Activation {
    pub fn from_word(word: u32) -> Self {
        let flag = (word & 0xFFFF) as u16;
        match word >> 16 {
            0 if word == 0 => Self::Always,
            0 => Self::Never,
            1 => Self::FlagSet(flag),
            2 => Self::FlagClear(flag),
            3 => Self::FlagTake(flag),
            _ => Self::Script(word),
        }
    }

    /// Whether the gate passes for the state's flags, with no side effect. `None` for `Script`,
    /// whose bytecode is not in the state (its result needs `GameState::evaluate_script`).
    pub fn is_active(self, state: &GameState) -> Option<bool> {
        activation_passes(self, |index| state.flag(index))
    }
}

/// The map a transition goes to: the area's group and id plus the selector (the map variant).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct MapKey {
    pub group: u8,
    pub area_id: u8,
    pub selector: u8,
}

/// The record's destination fields (record +0x11 to +0x16).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Destination {
    pub map: MapKey,
    pub x: u16,
    pub y: u16,
}

/// One trigger record of an area. Coordinates are the record's own units, the same units that
/// `FUN_08008D44` takes as its position argument.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Trigger {
    pub kind: TriggerKind,
    pub index: usize,
    pub activation: Activation,
    pub record_address: u32,
    /// Handler factory address at record `+0x04`, invoked by `FUN_08009AEC` to create the
    /// object stored at `trigger_obj + 0x0C` (`HANDLER_FACTORY_*`).
    pub handler_factory: u32,
    /// The selector whose spawn block holds the record (`docs/re/transitions.md`, section 2b). `None`
    /// for a list E record, which applies to every selector of the area.
    pub selector: Option<u8>,
    /// Record +0x08 and +0x0A (inferred: the corner of a box whose far corner is `box_end`).
    pub anchor: (u16, u16),
    /// Record +0x0C and +0x0E (inferred, see `anchor`).
    pub box_end: (u16, u16),
    /// The record's +0x10 byte, stored as the entering actor's facing (meaning of the values open).
    pub facing: u8,
    /// The cell-attribute bit that fires the trigger: table entry `facing & 0x0F`. `None` when the
    /// index is past the four entries confirmed in the table.
    pub mask: Option<u8>,
    pub destination: Destination,
}

/// The triggers of each area, read from the content manifest.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TriggerTable {
    areas: BTreeMap<(u8, u8), Vec<Trigger>>,
}

#[derive(Deserialize)]
struct ManifestTriggers {
    map_triggers: Option<RawTriggers>,
    #[serde(default)]
    spawn_triggers: Option<RawSpawnTriggers>,
}

#[derive(Deserialize)]
struct RawTriggers {
    mask_tables: BTreeMap<String, RawMaskTable>,
    areas: Vec<RawArea>,
}

#[derive(Deserialize)]
struct RawSpawnTriggers {
    areas: Vec<RawSpawnArea>,
}

#[derive(Deserialize)]
struct RawSpawnArea {
    group: u8,
    area_id: u8,
    selector: u8,
    entries: Vec<RawEntry>,
}

#[derive(Deserialize)]
struct RawMaskTable {
    entries: Vec<u8>,
}

#[derive(Deserialize)]
struct RawArea {
    group: u8,
    area_id: u8,
    entries: Vec<RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    index: usize,
    activation: u32,
    kind: String,
    #[serde(default)]
    record_address: u32,
    #[serde(default)]
    raw_hex: Option<String>,
}

impl TriggerTable {
    /// Reads `rom-content.json` from the content directory.
    pub fn load(content_root: &Path) -> Result<Self, TransitionError> {
        Self::from_manifest_bytes(&fs::read(content_root.join(MANIFEST_NAME))?)
    }

    /// Reads the `map_triggers` key of a manifest (list E records) and its `spawn_triggers` key (the
    /// per-selector spawn blocks, when present). Other keys are ignored.
    pub fn from_manifest_bytes(bytes: &[u8]) -> Result<Self, TransitionError> {
        let manifest: ManifestTriggers = serde_json::from_slice(bytes)?;
        let raw = manifest
            .map_triggers
            .as_ref()
            .ok_or(TransitionError::NoTriggers)?;
        let door_mask = mask_table(raw, DOOR_KEY)?;
        let edge_mask = mask_table(raw, EDGE_KEY)?;
        let mut areas: BTreeMap<(u8, u8), Vec<Trigger>> = BTreeMap::new();
        for area in &raw.areas {
            let mut triggers = Vec::with_capacity(area.entries.len());
            for entry in &area.entries {
                if let Some(trigger) = decode_entry(entry, &door_mask, &edge_mask, None)? {
                    triggers.push(trigger);
                }
            }
            areas.insert((area.group, area.area_id), triggers);
        }
        if let Some(spawns) = manifest.spawn_triggers {
            for area in spawns.areas {
                let selector = Some(area.selector);
                let triggers = areas.entry((area.group, area.area_id)).or_default();
                for entry in &area.entries {
                    if let Some(trigger) = decode_entry(entry, &door_mask, &edge_mask, selector)? {
                        triggers.push(trigger);
                    }
                }
            }
        }
        Ok(Self { areas })
    }

    /// The triggers of one area, every selector: list E records first, then the spawn blocks.
    /// Empty when the area has none.
    pub fn triggers(&self, group: u8, area_id: u8) -> &[Trigger] {
        self.areas.get(&(group, area_id)).map_or(&[], Vec::as_slice)
    }

    /// The triggers that exist on one map (group, area and selector): the list E records of the
    /// area and the spawn-block records of that selector.
    pub fn triggers_on(
        &self,
        group: u8,
        area_id: u8,
        selector: u8,
    ) -> impl Iterator<Item = &Trigger> + '_ {
        self.triggers(group, area_id)
            .iter()
            .filter(move |trigger| trigger.selector.is_none_or(|spawn| spawn == selector))
    }

    /// Number of areas that have at least one trigger record.
    pub fn area_count(&self) -> usize {
        self.areas
            .values()
            .filter(|triggers| !triggers.is_empty())
            .count()
    }
}

/// Decodes one manifest entry. Only edge and door records are triggers; the other factories are skipped.
fn decode_entry(
    entry: &RawEntry,
    door_mask: &[Option<u8>; 4],
    edge_mask: &[Option<u8>; 4],
    selector: Option<u8>,
) -> Result<Option<Trigger>, TransitionError> {
    let kind = match entry.kind.as_str() {
        DOOR_KEY => TriggerKind::Door,
        EDGE_KEY => TriggerKind::Edge,
        _ => return Ok(None),
    };
    let mask_table = match kind {
        TriggerKind::Door => door_mask,
        TriggerKind::Edge => edge_mask,
    };
    let hex = entry.raw_hex.as_deref().ok_or_else(|| {
        TransitionError::Record(format!("no raw bytes at {:#x}", entry.record_address))
    })?;
    let bytes = decode_hex(hex).ok_or_else(|| {
        TransitionError::Record(format!("bad hex at {:#x}", entry.record_address))
    })?;
    let mut trigger = Trigger::decode(kind, &bytes, mask_table)?;
    trigger.index = entry.index;
    trigger.activation = Activation::from_word(entry.activation);
    trigger.record_address = entry.record_address;
    trigger.selector = selector;
    Ok(Some(trigger))
}

fn mask_table(raw: &RawTriggers, key: &'static str) -> Result<[Option<u8>; 4], TransitionError> {
    let table = raw
        .mask_tables
        .get(key)
        .ok_or(TransitionError::MissingMaskTable(key))?;
    let mut entries = [None; 4];
    for (slot, value) in entries.iter_mut().zip(table.entries.iter()) {
        *slot = Some(*value);
    }
    Ok(entries)
}

impl Trigger {
    /// Decodes one 0x18-byte record. `kind` must match the factory word at +0x00.
    pub fn decode(
        kind: TriggerKind,
        bytes: &[u8],
        mask_table: &[Option<u8>; 4],
    ) -> Result<Self, TransitionError> {
        if bytes.len() != RECORD_SIZE {
            return Err(TransitionError::Record(format!(
                "expected {RECORD_SIZE} bytes, got {}",
                bytes.len()
            )));
        }
        let factory = u32_at(bytes, 0);
        let expected = match kind {
            TriggerKind::Door => DOOR_FACTORY,
            TriggerKind::Edge => EDGE_FACTORY,
        };
        if factory != expected {
            return Err(TransitionError::Record(format!(
                "factory {factory:#x} does not match {kind:?}"
            )));
        }
        let facing = bytes[0x10];
        let mask = mask_table
            .get(usize::from(facing & 0x0F))
            .copied()
            .flatten();
        Ok(Self {
            kind,
            index: 0,
            activation: Activation::Always,
            record_address: 0,
            handler_factory: u32_at(bytes, 4),
            selector: None,
            anchor: (u16_at(bytes, 8), u16_at(bytes, 10)),
            box_end: (u16_at(bytes, 12), u16_at(bytes, 14)),
            facing,
            mask,
            destination: Destination {
                map: MapKey {
                    group: bytes[0x11],
                    area_id: bytes[0x12],
                    selector: bytes[0x13],
                },
                x: u16_at(bytes, 0x14),
                y: u16_at(bytes, 0x16),
            },
        })
    }
}

impl Trigger {
    /// True when the point is inside the record's box, `anchor <= p < box_end` on both axes.
    /// The coordinates are signed 16-bit halfwords (`FUN_080126D4`, confirmed: `x0 <= x < x1` and
    /// `y0 <= y < y1`, where `(x, y)` is the player actor's `+0x1A0 >> 8`, `+0x1A4 >> 8`).
    pub fn contains(&self, x: i32, y: i32) -> bool {
        inside_box(self.anchor, self.box_end, x, y)
    }

    /// Returns the dispatch policy of the handler factory at record `+0x04` (`FUN_08009AEC`).
    #[must_use]
    pub const fn handler_mode(&self) -> TriggerHandlerMode {
        TriggerHandlerMode::from_factory(self.handler_factory)
    }
}

/// Computes the destination actor facing from record `+0x10` (`FUN_080075AC` for edges,
/// `FUN_080071F8` for doors).
///
/// In `FUN_080075AC` (edge enter), if the high nibble of `+0x10` is nonzero, the destination
/// facing is `(raw >> 4) - 1`; otherwise it is `raw` (which equals `raw & 0x0F`). In
/// `FUN_080071F8` (door enter), the raw byte `+0x10` is written directly.
#[must_use]
pub const fn destination_facing(kind: TriggerKind, raw_facing: u8) -> u8 {
    match kind {
        TriggerKind::Door => raw_facing,
        TriggerKind::Edge => {
            let high = raw_facing >> 4;
            if high == 0 { raw_facing } else { high - 1 }
        }
    }
}

/// Runtime state of the per-frame trigger-list walker (`FUN_080126D4`, `FUN_08012628`,
/// `FUN_08012900`, and accessor 139 `0x08002702`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TriggerWalkState {
    /// `list[0x34]` (`+0xD0`): enables or disables the trigger walk.
    pub enabled: bool,
    /// `list[0x31]` (`+0xC4`): incremented on every active walk tick; used by `OnEnter` handlers.
    pub frame_counter: u32,
    /// `list[0x32]` (`+0xC8`): incremented when the trigger list is rebuilt (`FUN_08012628` /
    /// `FUN_08012900`); checked by `OneShot` handlers (`0x080077B4`) before self-unlinking.
    pub generation: u32,
    /// `list[0x33]` (`+0xCC`): true while inside `FUN_080126D4`; tested by accessor 139
    /// (`0x08002702`) before setting `0x03002A58 = 1`.
    pub in_progress: bool,
    /// `*(u32 *)0x03002A58`: set to `1` when accessor 139 refreshes the area while a walk is in
    /// progress.
    pub deferred_refresh_flag: bool,
}

impl Default for TriggerWalkState {
    fn default() -> Self {
        Self {
            enabled: true,
            frame_counter: 1,
            generation: 0,
            in_progress: false,
            deferred_refresh_flag: false,
        }
    }
}

impl TriggerWalkState {
    /// Models the `FUN_080126D4` reverse-order walk over `triggers`, returning the winning
    /// transition (if any) when `enabled` and `player_active` (`*(i16*)(player->vt[0x80]() + 0x16)
    /// != 0`) both hold.
    pub fn walk_reverse(
        &mut self,
        triggers: &[Trigger],
        player: PlayerSample,
        player_active: bool,
        passes: impl Fn(Activation) -> bool,
    ) -> Option<Transition> {
        if !self.enabled || !player_active {
            return None;
        }
        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.in_progress = true;
        let result = transition_where(triggers.iter().rev(), player, passes);
        self.in_progress = false;
        result
    }

    /// Models accessor 139 (`0x08002702`): if a trigger walk is currently in progress
    /// (`list[0x33] != 0`), sets the deferred refresh flag (`0x03002A58 = 1`), then resets the
    /// list counters and increments `generation` as `FUN_08008AA0` -> `FUN_08012900` does.
    pub fn on_accessor_139_refresh(&mut self) {
        if self.in_progress {
            self.deferred_refresh_flag = true;
        }
        self.frame_counter = 1;
        self.in_progress = false;
        self.generation = self.generation.wrapping_add(1);
    }
}

/// True when `(x, y)` is in the box from `anchor` (inclusive) to `box_end` (exclusive), with signed
/// halfwords. Shared by the map triggers and the list E zones (`zone_triggers.rs`).
pub fn inside_box(anchor: (u16, u16), box_end: (u16, u16), x: i32, y: i32) -> bool {
    let signed = |value: u16| i32::from(value.cast_signed());
    (signed(anchor.0)..signed(box_end.0)).contains(&x)
        && (signed(anchor.1)..signed(box_end.1)).contains(&y)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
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

/// The player's state the trigger rule reads: the position of the player (in the same units as
/// the record) and the 16-bit word the trigger tests. That word is the `+2` halfword of the
/// object returned by the player's `vt[0x84]` getter, which is the held-button mask at
/// [`HELD_BUTTONS_ADDRESS`], not a map cell attribute (`docs/re/transitions.md`, section 5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlayerSample {
    pub x: i32,
    pub y: i32,
    pub cell_attribute: u16,
}

/// Where a fired trigger sends the player.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transition {
    pub trigger_index: usize,
    pub kind: TriggerKind,
    pub map: MapKey,
    pub position: (i32, i32),
    pub facing: u8,
}

/// Whether a trigger's activation passes, given the flag reader. `None` when the word is
/// bytecode (`Script`), which is not evaluated here.
pub fn activation_passes(activation: Activation, flag: impl Fn(u16) -> bool) -> Option<bool> {
    match activation {
        Activation::Always => Some(true),
        Activation::Never => Some(false),
        Activation::FlagSet(index) | Activation::FlagTake(index) => Some(flag(index)),
        Activation::FlagClear(index) => Some(!flag(index)),
        Activation::Script(_) => None,
    }
}

/// True when the cell attribute has the trigger's bit. Triggers with no confirmed bit never fire.
pub fn fires_on_cell(trigger: &Trigger, cell_attribute: u16) -> bool {
    trigger
        .mask
        .is_some_and(|mask| cell_attribute & u16::from(mask) != 0)
}

/// The first active trigger of the area whose box holds the player (pixels, see
/// [`Trigger::contains`]) and whose direction bit is held, with its destination. The first match
/// wins, in list-E order.
///
/// Edge (`FUN_080075AC`): the player goes to the record's destination as given.
/// Door (`FUN_080071F8`): the destination is shifted by the player's offset from the record's
/// anchor, `dest - anchor + player` (confirmed arithmetic; the anchor meaning is inferred).
pub fn transition_at(
    triggers: &[Trigger],
    player: PlayerSample,
    flag: impl Fn(u16) -> bool,
) -> Option<Transition> {
    transition_where(triggers, player, |activation| {
        activation_passes(activation, &flag) == Some(true)
    })
}

/// [`transition_at`] with the gate test given: `passes` says whether a trigger's activation holds
/// (the field passes the flags and the results of bytecode gates).
pub fn transition_where<'a>(
    triggers: impl IntoIterator<Item = &'a Trigger>,
    player: PlayerSample,
    passes: impl Fn(Activation) -> bool,
) -> Option<Transition> {
    triggers.into_iter().find_map(|trigger| {
        let active = passes(trigger.activation);
        if !active
            || !trigger.contains(player.x, player.y)
            || !fires_on_cell(trigger, player.cell_attribute)
        {
            return None;
        }
        let destination = trigger.destination;
        let position = match trigger.kind {
            TriggerKind::Edge => (i32::from(destination.x), i32::from(destination.y)),
            TriggerKind::Door => (
                i32::from(destination.x) - i32::from(trigger.anchor.0) + player.x,
                i32::from(destination.y) - i32::from(trigger.anchor.1) + player.y,
            ),
        };
        Some(Transition {
            trigger_index: trigger.index,
            kind: trigger.kind,
            map: destination.map,
            position,
            facing: trigger.facing,
        })
    })
}

/// Returns the 24.8 fixed-point `(dx, dy)` per-frame velocity from ROM table `0x083C34B0`
/// (`FUN_08013352`) for the given facing byte (`0` = Down, `1` = Up, `2` = Left, `3` = Right).
/// Out-of-range facings return `(0, 0)`.
#[must_use]
pub const fn doorway_walk_velocity(facing: u8) -> (i32, i32) {
    match facing {
        0 => DOORWAY_WALK_VELOCITIES[0],
        1 => DOORWAY_WALK_VELOCITIES[1],
        2 => DOORWAY_WALK_VELOCITIES[2],
        3 => DOORWAY_WALK_VELOCITIES[3],
        _ => (0, 0),
    }
}

/// Phase of the 32-frame doorway walk-in transition (`0x03002B54`, `FUN_08006D98`, `FUN_08006DD6`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DoorwayWalkPhase {
    /// Exit fade scene (`FUN_08006D98`, vtable `0x0804BB74`, slot 10 `FUN_08007132`): `counter`
    /// decrements from `0x100` by `8` each tick (32 ticks) while `FUN_08013352` advances the
    /// player 0.5 px/frame in the exit facing direction, ignoring collision.
    ExitFade { counter: u16 },
    /// Post-warp arrival lock while the destination area loads (`FUN_08008D44`) before
    /// `FUN_08006DD6` starts the entry fade walk.
    EntryLock { remaining: u8 },
    /// Entry fade scene (`FUN_08006DD6`, vtable `0x0804B57C`, slot 10 `FUN_080070E4`): `counter`
    /// increments from `0` by `8` each tick (32 ticks) while `FUN_08013352` advances the player
    /// 0.5 px/frame in the destination facing direction, ignoring collision.
    EntryFade { counter: u16 },
    /// Both fade scenes have finished and normal player control resumes.
    Done,
}

/// Per-frame output produced by [`DoorwayWalkIn::tick`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DoorwayWalkStep {
    /// 24.8 fixed-point subpixel displacement `(dx, dy)` to add directly to player `(x, y)`
    /// without collision checks (`FUN_08013352`).
    pub delta_subpixels: (i32, i32),
    /// Facing byte (`player[+0x10]`) active on this frame.
    pub facing: u8,
    /// Palette black-fade alpha (`0..=256`) passed as `param_4` to `FUN_08007074(0, 0, 0, alpha)`.
    /// `0` is full brightness and `256` (`0x100`) is solid black.
    pub fade_alpha: u16,
    /// Animation timer (`player[+0x12]`) updated by `FUN_0800DEB0`; divide by `1 << 3`
    /// (`DOORWAY_WALK_ANIM_SHIFT`) for the sprite frame index.
    pub anim_timer: u16,
    /// True on the 32nd exit-fade frame (`counter == 0`) when the host must warp to
    /// `transition.map` at `transition.position` and switch facing to [`DoorwayWalkIn::entry_facing`].
    pub warp_now: bool,
    /// True once the transition is complete and normal field input/control resumes.
    pub finished: bool,
    /// True while `FUN_08010D7C` / `FUN_08013340` keeps player contact (`+0x1CC`) disabled.
    pub contact_disabled: bool,
}

/// Pure-Rust state machine for the GBA 32-frame doorway/edge walk-in transition (`0x03002B54`).
///
/// Models the full sequence in `FUN_080071F8` (door) and `FUN_080075AC` (edge):
/// 1. `FUN_08006D98` + `scene_push`: 32 frames at 0.5 px/frame (`128` subpixels) in `exit_facing`,
///    fading palette alpha `8..=256`, with contact disabled (`+0x1CC = 0`).
/// 2. Map switch (`FUN_08008D44`) on exit frame 32, followed by an optional arrival lock
///    (`entry_lock_frames`, `32` by default).
/// 3. `FUN_08006DD6` + `scene_push`: 32 frames at 0.5 px/frame (`128` subpixels) in `entry_facing`,
///    fading palette alpha `248..=0`, then returning control to the player.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DoorwayWalkIn {
    transition: Transition,
    exit_facing: u8,
    entry_facing: u8,
    entry_lock_frames: u8,
    anim_timer: u16,
    phase: DoorwayWalkPhase,
}

impl DoorwayWalkIn {
    /// Starts a new doorway walk-in transition from a fired [`Transition`] with an explicit
    /// post-warp arrival lock duration in frames.
    #[must_use]
    pub const fn new(transition: Transition, entry_lock_frames: u8) -> Self {
        let exit_facing = transition.facing & 0x0F;
        let entry_facing = destination_facing(transition.kind, transition.facing);
        Self {
            transition,
            exit_facing,
            entry_facing,
            entry_lock_frames,
            anim_timer: 0,
            phase: DoorwayWalkPhase::ExitFade {
                counter: DOORWAY_FADE_COUNTER_MAX,
            },
        }
    }

    /// Starts a new doorway walk-in transition using [`DOORWAY_DEFAULT_ENTRY_LOCK_FRAMES`] (`32`).
    #[must_use]
    pub const fn with_default_lock(transition: Transition) -> Self {
        Self::new(transition, DOORWAY_DEFAULT_ENTRY_LOCK_FRAMES)
    }

    /// The fired transition (destination map, pre-walk destination pixels, kind, and raw facing).
    #[must_use]
    pub const fn transition(&self) -> Transition {
        self.transition
    }

    /// Current phase of the transition.
    #[must_use]
    pub const fn phase(&self) -> DoorwayWalkPhase {
        self.phase
    }

    /// Facing byte (`player[+0x10]`) applied during the 32-frame exit walk.
    #[must_use]
    pub const fn exit_facing(&self) -> u8 {
        self.exit_facing
    }

    /// Facing byte (`new_player[+0x10]`) applied after warp and during the 32-frame entry walk.
    #[must_use]
    pub const fn entry_facing(&self) -> u8 {
        self.entry_facing
    }

    /// True while the transition is still running (any phase other than [`DoorwayWalkPhase::Done`]).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        !matches!(self.phase, DoorwayWalkPhase::Done)
    }

    /// True once the transition has finished.
    #[must_use]
    pub const fn is_finished(&self) -> bool {
        matches!(self.phase, DoorwayWalkPhase::Done)
    }

    /// Advances the transition by one GBA frame.
    pub fn tick(&mut self) -> DoorwayWalkStep {
        match self.phase {
            DoorwayWalkPhase::ExitFade { counter } => {
                let delta_subpixels = doorway_walk_velocity(self.exit_facing);
                self.anim_timer = self.anim_timer.wrapping_add(1);
                let next_counter = counter.saturating_sub(DOORWAY_FADE_STEP);
                let fade_alpha = DOORWAY_FADE_COUNTER_MAX.saturating_sub(next_counter);
                let warp_now = next_counter == 0;
                if warp_now {
                    self.anim_timer = 0;
                    self.phase = if self.entry_lock_frames > 0 {
                        DoorwayWalkPhase::EntryLock {
                            remaining: self.entry_lock_frames,
                        }
                    } else {
                        DoorwayWalkPhase::EntryFade { counter: 0 }
                    };
                } else {
                    self.phase = DoorwayWalkPhase::ExitFade {
                        counter: next_counter,
                    };
                }
                DoorwayWalkStep {
                    delta_subpixels,
                    facing: self.exit_facing,
                    fade_alpha,
                    anim_timer: self.anim_timer,
                    warp_now,
                    finished: false,
                    contact_disabled: true,
                }
            }
            DoorwayWalkPhase::EntryLock { remaining } => {
                let next_remaining = remaining.saturating_sub(1);
                self.phase = if next_remaining > 0 {
                    DoorwayWalkPhase::EntryLock {
                        remaining: next_remaining,
                    }
                } else {
                    DoorwayWalkPhase::EntryFade { counter: 0 }
                };
                DoorwayWalkStep {
                    delta_subpixels: (0, 0),
                    facing: self.entry_facing,
                    fade_alpha: DOORWAY_FADE_COUNTER_MAX,
                    anim_timer: 0,
                    warp_now: false,
                    finished: false,
                    contact_disabled: true,
                }
            }
            DoorwayWalkPhase::EntryFade { counter } => {
                let delta_subpixels = doorway_walk_velocity(self.entry_facing);
                self.anim_timer = self.anim_timer.wrapping_add(1);
                let next_counter = counter
                    .saturating_add(DOORWAY_FADE_STEP)
                    .min(DOORWAY_FADE_COUNTER_MAX);
                let fade_alpha = DOORWAY_FADE_COUNTER_MAX.saturating_sub(next_counter);
                let finished = next_counter >= DOORWAY_FADE_COUNTER_MAX;
                if finished {
                    self.phase = DoorwayWalkPhase::Done;
                } else {
                    self.phase = DoorwayWalkPhase::EntryFade {
                        counter: next_counter,
                    };
                }
                DoorwayWalkStep {
                    delta_subpixels,
                    facing: self.entry_facing,
                    fade_alpha,
                    anim_timer: self.anim_timer,
                    warp_now: false,
                    finished,
                    contact_disabled: !finished,
                }
            }
            DoorwayWalkPhase::Done => DoorwayWalkStep {
                delta_subpixels: (0, 0),
                facing: self.entry_facing,
                fade_alpha: 0,
                anim_timer: self.anim_timer,
                warp_now: false,
                finished: true,
                contact_disabled: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Edge record of area (0, 91), list-E entry 1, ROM 0x08074370 (activation word 0).
    const EDGE_RECORD: [u8; RECORD_SIZE] = [
        0x75, 0x76, 0x00, 0x08, 0xDF, 0x77, 0x00, 0x08, 0x61, 0x00, 0xD9, 0x00, 0x88, 0x00, 0xF0,
        0x00, 0x00, 0x03, 0x01, 0x01, 0x8C, 0x00, 0x40, 0x00,
    ];

    /// Door record at ROM 0x0819D634 (factory 0x080072CD). Not linked to an area yet: its
    /// pointer is only in another table, so it is checked by decoding, not by a map.
    const DOOR_RECORD: [u8; RECORD_SIZE] = [
        0xCD, 0x72, 0x00, 0x08, 0x6D, 0x77, 0x00, 0x08, 0x08, 0x00, 0x00, 0x00, 0x31, 0x00, 0x09,
        0x00, 0x01, 0x13, 0x02, 0x00, 0x18, 0x01, 0x80, 0x01,
    ];

    fn table() -> [Option<u8>; 4] {
        [Some(0x80), Some(0x40), Some(0x20), Some(0x10)]
    }

    fn edge() -> Trigger {
        let mut trigger = Trigger::decode(TriggerKind::Edge, &EDGE_RECORD, &table())
            .unwrap_or_else(|error| panic!("edge fixture: {error}"));
        trigger.activation = Activation::from_word(0);
        trigger
    }

    fn door() -> Trigger {
        Trigger::decode(TriggerKind::Door, &DOOR_RECORD, &table())
            .unwrap_or_else(|error| panic!("door fixture: {error}"))
    }

    fn no_flags(_: u16) -> bool {
        false
    }

    #[test]
    fn decodes_the_edge_record_fields() {
        let trigger = edge();
        assert_eq!(trigger.anchor, (97, 217));
        assert_eq!(trigger.box_end, (136, 240));
        assert_eq!(trigger.facing, 0);
        assert_eq!(trigger.mask, Some(0x80));
        assert_eq!(
            trigger.destination,
            Destination {
                map: MapKey {
                    group: 3,
                    area_id: 1,
                    selector: 1,
                },
                x: 140,
                y: 64,
            }
        );
    }

    #[test]
    fn decodes_the_door_record_fields() {
        let trigger = door();
        assert_eq!(trigger.kind, TriggerKind::Door);
        assert_eq!(trigger.anchor, (8, 0));
        assert_eq!(trigger.facing, 1);
        assert_eq!(trigger.mask, Some(0x40));
        assert_eq!(
            trigger.destination,
            Destination {
                map: MapKey {
                    group: 0x13,
                    area_id: 2,
                    selector: 0,
                },
                x: 280,
                y: 384,
            }
        );
    }

    #[test]
    fn edge_fires_only_on_its_cell_bit_and_goes_to_the_record_destination() {
        let triggers = [edge()];
        let on_cell = PlayerSample {
            x: 100,
            y: 220,
            cell_attribute: 0x0080,
        };
        let off_cell = PlayerSample {
            cell_attribute: 0x0040,
            ..on_cell
        };
        let transition = transition_at(&triggers, on_cell, no_flags);
        assert_eq!(
            transition,
            Some(Transition {
                trigger_index: 0,
                kind: TriggerKind::Edge,
                map: MapKey {
                    group: 3,
                    area_id: 1,
                    selector: 1,
                },
                position: (140, 64),
                facing: 0,
            })
        );
        assert_eq!(transition_at(&triggers, off_cell, no_flags), None);
    }

    #[test]
    fn door_keeps_the_player_offset_from_the_anchor() {
        let triggers = [door()];
        let player = PlayerSample {
            x: 20,
            y: 5,
            cell_attribute: 0x0040,
        };
        let transition = transition_at(&triggers, player, no_flags);
        assert_eq!(
            transition.map(|t| (t.kind, t.position, t.facing)),
            Some((TriggerKind::Door, (20 + 280 - 8, 5 + 384), 1))
        );
    }

    #[test]
    fn activation_words_follow_the_flag_gate() {
        assert_eq!(Activation::from_word(0), Activation::Always);
        assert_eq!(Activation::from_word(0x0000_1234), Activation::Never);
        assert_eq!(
            Activation::from_word(0x0001_0052),
            Activation::FlagSet(0x52)
        );
        assert_eq!(
            Activation::from_word(0x0002_0052),
            Activation::FlagClear(0x52)
        );
        assert_eq!(
            Activation::from_word(0x0003_0052),
            Activation::FlagTake(0x52)
        );
        assert_eq!(
            Activation::from_word(0x0004_0000),
            Activation::Script(0x0004_0000)
        );
        let set = |flag: u16| flag == 0x52;
        assert_eq!(
            activation_passes(Activation::FlagSet(0x52), set),
            Some(true)
        );
        assert_eq!(
            activation_passes(Activation::FlagClear(0x52), set),
            Some(false)
        );
        assert_eq!(activation_passes(Activation::Script(4), set), None);
    }

    #[test]
    fn the_manifest_edge_fires_on_its_held_mask_bit_only() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let table =
            TriggerTable::load(&root).unwrap_or_else(|error| panic!("content manifest: {error}"));
        let triggers = table.triggers(0, 93);
        let player = |held: u16| PlayerSample {
            x: 110,
            y: 230,
            cell_attribute: held,
        };
        let outside = PlayerSample {
            y: 200,
            ..player(BUTTON_DOWN)
        };
        assert_eq!(transition_at(triggers, outside, no_flags), None);
        let down = transition_at(triggers, player(BUTTON_DOWN), no_flags);
        assert_eq!(
            down.map(|t| (t.map.group, t.map.area_id, t.map.selector, t.position)),
            Some((9, 11, 1, (252, 208)))
        );
        assert_eq!(transition_at(triggers, player(BUTTON_UP), no_flags), None);
        assert_eq!(
            transition_at(triggers, player(BUTTON_DOWN | BUTTON_A), no_flags),
            down
        );
    }

    #[test]
    fn an_inactive_trigger_does_not_fire() {
        let mut trigger = edge();
        trigger.activation = Activation::Never;
        let player = PlayerSample {
            x: 100,
            y: 220,
            cell_attribute: 0x0080,
        };
        assert_eq!(transition_at(&[trigger], player, no_flags), None);
    }

    #[test]
    fn a_mask_index_past_the_table_never_fires() {
        let mut bytes = EDGE_RECORD;
        bytes[0x10] = 0x05;
        let trigger = Trigger::decode(TriggerKind::Edge, &bytes, &table())
            .unwrap_or_else(|error| panic!("index 5 fixture: {error}"));
        assert_eq!(trigger.mask, None);
        let player = PlayerSample {
            x: 100,
            y: 220,
            cell_attribute: 0xFFFF,
        };
        assert_eq!(transition_at(&[trigger], player, no_flags), None);
    }

    #[test]
    fn every_list_e_edge_box_sits_on_the_edge_its_direction_names() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let table =
            TriggerTable::load(&root).unwrap_or_else(|error| panic!("content manifest: {error}"));
        let edges: Vec<&Trigger> = table
            .areas
            .values()
            .flatten()
            .filter(|trigger| trigger.kind == TriggerKind::Edge)
            .filter(|trigger| trigger.selector.is_none())
            .collect();
        assert_eq!(edges.len(), 99);
        for trigger in edges {
            let (x0, y0) = (
                trigger.anchor.0.cast_signed(),
                trigger.anchor.1.cast_signed(),
            );
            let (x1, y1) = (
                trigger.box_end.0.cast_signed(),
                trigger.box_end.1.cast_signed(),
            );
            assert!(x0 < x1 && y0 < y1, "{trigger:?}");
            match trigger.mask.map(u16::from) {
                Some(BUTTON_LEFT) => assert!(x0 <= 9, "{trigger:?}"),
                Some(BUTTON_UP) => assert!(y0 <= 57, "{trigger:?}"),
                Some(BUTTON_RIGHT) => assert!(x0 >= 201, "{trigger:?}"),
                Some(BUTTON_DOWN) => assert!(y0 >= 137, "{trigger:?}"),
                other => panic!("edge with mask {other:?}"),
            }
        }
    }

    #[test]
    fn a_factory_must_match_its_kind() {
        let result = Trigger::decode(TriggerKind::Door, &EDGE_RECORD, &table());
        assert!(matches!(result, Err(TransitionError::Record(_))));
    }

    #[test]
    fn loads_the_edge_triggers_from_the_checked_in_manifest() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let table =
            TriggerTable::load(&root).unwrap_or_else(|error| panic!("content manifest: {error}"));
        let triggers = table.triggers(0, 93);
        let edge = triggers
            .iter()
            .find(|trigger| trigger.kind == TriggerKind::Edge)
            .unwrap_or_else(|| panic!("area (0, 93) has no edge trigger in the manifest"));
        assert_eq!(edge.index, 1);
        assert_eq!(edge.anchor, (0x0061, 0x00d9));
        assert_eq!(
            edge.destination,
            Destination {
                map: MapKey {
                    group: 9,
                    area_id: 11,
                    selector: 1,
                },
                x: 252,
                y: 208,
            }
        );
        assert!(table.area_count() > 0);
        assert!(table.triggers(0, 0).is_empty());
    }

    #[test]
    fn a_manifest_without_the_key_is_an_error() {
        let result = TriggerTable::from_manifest_bytes(b"{\"format\": \"x\"}");
        assert!(matches!(result, Err(TransitionError::NoTriggers)));
    }

    fn checked_in_table() -> TriggerTable {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        TriggerTable::load(&root).unwrap_or_else(|error| panic!("content manifest: {error}"))
    }

    fn at(x: i32, y: i32, bits: u16) -> PlayerSample {
        PlayerSample {
            x,
            y,
            cell_attribute: bits,
        }
    }

    #[test]
    fn snake_way_road_end_is_a_spawn_block_edge_for_selector_one() {
        let table = checked_in_table();
        let exits: Vec<&Trigger> = table.triggers_on(1, 1, 1).collect();
        assert_eq!(
            exits.len(),
            1,
            "Snake Way (1, 1, 1) has one exit: the road end"
        );
        let exit = exits[0];
        assert_eq!(exit.kind, TriggerKind::Edge);
        assert_eq!(exit.selector, Some(1));
        assert_eq!(exit.record_address, 0x0829_B478);
        assert_eq!(
            exit.destination,
            Destination {
                map: MapKey {
                    group: 1,
                    area_id: 2,
                    selector: 0,
                },
                x: 16,
                y: 156,
            }
        );
        let fire = |x, y, bits| transition_where(exits.iter().copied(), at(x, y, bits), |_| true);
        assert!(fire(968, 160, 0x10).is_some(), "the box starts at x 968");
        assert!(fire(967, 160, 0x10).is_none());
        assert!(fire(968, 159, 0x10).is_none());
        assert!(fire(968, 160, 0).is_none(), "needs the RIGHT bit");
        assert!(fire(977, 160, 0x10).is_none(), "the box ends before x 977");
        let transition = fire(968, 200, 0x10).expect("east walk into the box leaves");
        assert_eq!(transition.map, exit.destination.map);
        assert_eq!(transition.position, (16, 156));
        assert!(
            table
                .triggers_on(1, 1, 2)
                .all(|trigger| trigger.record_address != 0x0829_B478),
            "the road end belongs to selector 1 only"
        );
    }

    #[test]
    fn area_one_two_one_exits_come_from_its_spawn_block() {
        let table = checked_in_table();
        let exits: Vec<&Trigger> = table.triggers_on(1, 2, 1).collect();
        assert_eq!(exits.len(), 2, "(1, 2, 1) has an up exit and a left exit");
        let up = transition_where(exits.iter().copied(), at(340, 5, 0x40), |_| true)
            .expect("the up edge at x 328 to 361 leaves");
        assert_eq!(
            up.map,
            MapKey {
                group: 1,
                area_id: 5,
                selector: 0,
            }
        );
        assert_eq!(up.position, (344, 300));
        let left = transition_where(exits.iter().copied(), at(5, 150, 0x20), |_| true)
            .expect("the left edge at x 0 to 9 leaves");
        assert_eq!(
            left.map,
            MapKey {
                group: 1,
                area_id: 1,
                selector: 0,
            }
        );
        assert_eq!(left.position, (952, 188));
        assert!(
            transition_where(exits.iter().copied(), at(400, 150, 0x40), |_| true).is_none(),
            "no exit at x 400"
        );
    }

    #[test]
    fn decodes_handler_factory_modes_from_fixtures() {
        assert_eq!(edge().handler_factory, HANDLER_FACTORY_ONESHOT);
        assert_eq!(edge().handler_mode(), TriggerHandlerMode::OneShot);
        assert_eq!(door().handler_factory, HANDLER_FACTORY_REPEAT);
        assert_eq!(door().handler_mode(), TriggerHandlerMode::Repeat);
        assert_eq!(
            TriggerHandlerMode::from_factory(HANDLER_FACTORY_ON_ENTER),
            TriggerHandlerMode::OnEnter
        );
        assert_eq!(
            TriggerHandlerMode::from_factory(0x0800_9999),
            TriggerHandlerMode::Unknown(0x0800_9999)
        );
    }

    #[test]
    fn destination_facing_decodes_edge_high_nibble_override() {
        assert_eq!(destination_facing(TriggerKind::Edge, 0x00), 0);
        assert_eq!(destination_facing(TriggerKind::Edge, 0x03), 3);
        assert_eq!(destination_facing(TriggerKind::Edge, 0x10), 0);
        assert_eq!(destination_facing(TriggerKind::Edge, 0x42), 3);
        assert_eq!(destination_facing(TriggerKind::Door, 0x42), 0x42);
    }

    #[test]
    fn trigger_walk_state_respects_gates_reverse_order_and_accessor_139() {
        let mut state = TriggerWalkState::default();
        let triggers = vec![edge()];
        let inside_down = PlayerSample {
            x: 100,
            y: 220,
            cell_attribute: BUTTON_DOWN,
        };
        assert!(
            state
                .walk_reverse(&triggers, inside_down, false, |_| true)
                .is_none()
        );
        assert_eq!(state.frame_counter, 1);

        let hit = state.walk_reverse(&triggers, inside_down, true, |_| true);
        assert!(hit.is_some());
        assert_eq!(state.frame_counter, 2);
        assert!(!state.in_progress);

        state.in_progress = true;
        state.on_accessor_139_refresh();
        assert!(state.deferred_refresh_flag);
        assert_eq!(state.generation, 1);
        assert_eq!(state.frame_counter, 1);
        assert!(!state.in_progress);
    }
    #[test]
    fn doorway_walk_velocity_matches_rom_table_083c34b0() {
        assert_eq!(doorway_walk_velocity(0), (0, 128));
        assert_eq!(doorway_walk_velocity(1), (0, -128));
        assert_eq!(doorway_walk_velocity(2), (-128, 0));
        assert_eq!(doorway_walk_velocity(3), (128, 0));
        assert_eq!(doorway_walk_velocity(4), (0, 0));
        assert_eq!(doorway_walk_velocity(0xFF), (0, 0));
    }

    #[test]
    fn doorway_walk_in_exit_lock_and_entry_run_32_frames_each_at_half_pixel() {
        let transition = Transition {
            trigger_index: 1,
            kind: TriggerKind::Edge,
            map: MapKey {
                group: 1,
                area_id: 4,
                selector: 0,
            },
            position: (120, 491),
            facing: 1,
        };
        let mut walk = DoorwayWalkIn::with_default_lock(transition);
        assert!(walk.is_active());
        assert_eq!(
            walk.phase(),
            DoorwayWalkPhase::ExitFade {
                counter: DOORWAY_FADE_COUNTER_MAX
            }
        );

        let mut exit_dx = 0;
        let mut exit_dy = 0;
        for frame in 1..=DOORWAY_WALK_FRAMES {
            let step = walk.tick();
            exit_dx += step.delta_subpixels.0;
            exit_dy += step.delta_subpixels.1;
            assert_eq!(step.facing, 1);
            assert_eq!(step.fade_alpha, u16::from(frame) * DOORWAY_FADE_STEP);
            assert_eq!(step.warp_now, frame == DOORWAY_WALK_FRAMES);
            assert!(!step.finished);
            assert!(step.contact_disabled);
        }
        assert_eq!((exit_dx, exit_dy), (0, -4096));
        assert_eq!(
            walk.phase(),
            DoorwayWalkPhase::EntryLock {
                remaining: DOORWAY_DEFAULT_ENTRY_LOCK_FRAMES
            }
        );

        for _ in 0..DOORWAY_DEFAULT_ENTRY_LOCK_FRAMES {
            let step = walk.tick();
            assert_eq!(step.delta_subpixels, (0, 0));
            assert_eq!(step.fade_alpha, DOORWAY_FADE_COUNTER_MAX);
            assert!(!step.warp_now);
            assert!(!step.finished);
            assert!(step.contact_disabled);
        }
        assert_eq!(walk.phase(), DoorwayWalkPhase::EntryFade { counter: 0 });

        let mut entry_dx = 0;
        let mut entry_dy = 0;
        for frame in 1..=DOORWAY_WALK_FRAMES {
            let step = walk.tick();
            entry_dx += step.delta_subpixels.0;
            entry_dy += step.delta_subpixels.1;
            assert_eq!(step.facing, 1);
            assert_eq!(
                step.fade_alpha,
                DOORWAY_FADE_COUNTER_MAX - u16::from(frame) * DOORWAY_FADE_STEP
            );
            assert!(!step.warp_now);
            assert_eq!(step.finished, frame == DOORWAY_WALK_FRAMES);
            assert_eq!(step.contact_disabled, frame != DOORWAY_WALK_FRAMES);
        }
        assert_eq!((entry_dx, entry_dy), (0, -4096));
        assert!(walk.is_finished());
        assert!(!walk.is_active());

        let idle = walk.tick();
        assert_eq!(idle.delta_subpixels, (0, 0));
        assert_eq!(idle.fade_alpha, 0);
        assert!(idle.finished);
        assert!(!idle.contact_disabled);
    }

    #[test]
    fn king_yemma_castle_exit_1_walks_up_16_pixels_over_32_frames() {
        let table = checked_in_table();
        let triggers: Vec<Trigger> = table.triggers_on(1, 3, 1).cloned().collect();
        let mut walker = TriggerWalkState::default();
        let fired = walker
            .walk_reverse(&triggers, at(111, 215, BUTTON_UP), true, |_| true)
            .unwrap_or_else(|| panic!("(1, 3, 1) Exit 1 must fire at (111, 215) with UP"));
        assert_eq!(fired.trigger_index, 1);
        assert_eq!(fired.kind, TriggerKind::Edge);
        assert_eq!(
            fired.map,
            MapKey {
                group: 1,
                area_id: 4,
                selector: 0,
            }
        );
        assert_eq!(fired.position, (120, 491));
        assert_eq!(fired.facing, 1);

        let mut walk = DoorwayWalkIn::with_default_lock(fired);
        let mut x_sub = 111 << 8;
        let mut y_sub = 215 << 8;
        for frame in 1..=DOORWAY_WALK_FRAMES {
            let step = walk.tick();
            x_sub += step.delta_subpixels.0;
            y_sub += step.delta_subpixels.1;
            assert_eq!(step.warp_now, frame == DOORWAY_WALK_FRAMES);
        }
        assert_eq!((x_sub >> 8, y_sub >> 8), (111, 199));
    }

    #[test]
    fn hercule_street_north_door_walks_up_16_pixels_from_y_16_to_0() {
        let table = checked_in_table();
        let triggers: Vec<Trigger> = table.triggers_on(3, 1, 1).cloned().collect();
        let mut walker = TriggerWalkState::default();
        let fired = walker
            .walk_reverse(&triggers, at(472, 16, BUTTON_UP), true, |_| true)
            .unwrap_or_else(|| panic!("(3, 1, 1) north door must fire at (472, 16) with UP"));
        assert_eq!(fired.trigger_index, 0);
        assert_eq!(fired.kind, TriggerKind::Door);
        assert_eq!(
            fired.map,
            MapKey {
                group: 3,
                area_id: 2,
                selector: 0,
            }
        );
        // Door destination keeps pre-walk offset: (472 - 472 + 472, 216 - 0 + 16) = (472, 232).
        assert_eq!(fired.position, (472, 232));

        let mut walk = DoorwayWalkIn::new(fired, 0);
        let mut x_sub = 472 << 8;
        let mut y_sub = 16 << 8;
        for frame in 1..=DOORWAY_WALK_FRAMES {
            let step = walk.tick();
            x_sub += step.delta_subpixels.0;
            y_sub += step.delta_subpixels.1;
            assert_eq!(step.warp_now, frame == DOORWAY_WALK_FRAMES);
        }
        assert_eq!((x_sub >> 8, y_sub >> 8), (472, 0));
        assert_eq!(walk.phase(), DoorwayWalkPhase::EntryFade { counter: 0 });
    }

    #[test]
    fn doorway_walk_in_respects_edge_high_nibble_entry_facing_and_zero_lock() {
        let transition = Transition {
            trigger_index: 0,
            kind: TriggerKind::Edge,
            map: MapKey {
                group: 1,
                area_id: 5,
                selector: 0,
            },
            position: (344, 300),
            facing: 0x41,
        };
        let mut walk = DoorwayWalkIn::new(transition, 0);
        assert_eq!(walk.exit_facing(), 1);
        assert_eq!(walk.entry_facing(), 3);
        for _ in 0..DOORWAY_WALK_FRAMES {
            let step = walk.tick();
            assert_eq!(step.delta_subpixels, (0, -128));
        }
        assert_eq!(walk.phase(), DoorwayWalkPhase::EntryFade { counter: 0 });
        let first_entry = walk.tick();
        assert_eq!(first_entry.facing, 3);
        assert_eq!(first_entry.delta_subpixels, (128, 0));
        assert_eq!(first_entry.fade_alpha, 248);
    }
}
