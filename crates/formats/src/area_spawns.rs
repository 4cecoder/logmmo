//! The four object lists of an area record and the 36-byte spawn entries of list 0, parsed from
//! the area records in `assets/content/rom-content.json`. Layout, evidence and confidence are in
//! `docs/re/area-spawns.md`.

use std::error::Error;
use std::fmt::{Display, Formatter};

use crate::content::{AreaObjectList, AreaRecord, ListEManifest};
pub use crate::transitions::Activation;

pub const SPAWN_ENTRY_SIZE: usize = 0x24;
pub const SPAWN_ENTRY_WORDS: usize = SPAWN_ENTRY_SIZE / 4;
pub const FIELD_OBJECT_FACTORY: u32 = 0x0800_FD55;
pub const POSITIONED_SPRITE_FACTORY: u32 = 0x0801_11A9;
pub const PARAM_OBJECT_FACTORY: u32 = 0x0801_7DA3;

const LIST_SPAWNS: usize = 0;
const LIST_POINTER_RECORDS: usize = 1;
const LIST_TRIGGER_RECORDS: usize = 2;
const LIST_FIXED_RECORDS: usize = 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SpawnError {
    MissingList {
        group: u8,
        area_id: u8,
        index: usize,
    },
    MissingEntry {
        group: u8,
        area_id: u8,
        index: usize,
        expected: usize,
        found: usize,
    },
    MissingRaw {
        address: u32,
    },
    BadHex {
        address: u32,
    },
    WrongEntrySize {
        address: u32,
        length: usize,
    },
}

impl Display for SpawnError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingList {
                group,
                area_id,
                index,
            } => write!(
                formatter,
                "area ({group}, {area_id}) has no object list {index}"
            ),
            Self::MissingEntry {
                group,
                area_id,
                index,
                expected,
                found,
            } => write!(
                formatter,
                "area ({group}, {area_id}) list {index} has {found} entries, expected {expected}"
            ),
            Self::MissingRaw { address } => {
                write!(formatter, "spawn entry at {address:#010x} has no raw bytes")
            }
            Self::BadHex { address } => {
                write!(formatter, "spawn entry at {address:#010x} is not hex")
            }
            Self::WrongEntrySize { address, length } => write!(
                formatter,
                "spawn entry at {address:#010x} is {length} bytes, expected {SPAWN_ENTRY_SIZE}"
            ),
        }
    }
}

impl Error for SpawnError {}

/// The factory word (entry word 0). Its Thumb entry point is the value minus one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Factory {
    /// `0x0800FD54`: builds a field object (0x29C bytes) from the type table.
    FieldObject,
    /// `0x080111A8`: builds a 0x1BC-byte object with a resource id and a position.
    PositionedSprite,
    /// `0x08017DA2`: builds an object through `FUN_08017C1C` (not decoded further).
    ParamObject,
    Unknown(u32),
}

impl Factory {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            FIELD_OBJECT_FACTORY => Self::FieldObject,
            POSITIONED_SPRITE_FACTORY => Self::PositionedSprite,
            PARAM_OBJECT_FACTORY => Self::ParamObject,
            other => Self::Unknown(other),
        }
    }
}

/// A position as two 16-bit values: low halfword x, high halfword y, in pixels. The field
/// object copies them into its 8.8 position as `x << 8` and `y << 8` (confirmed in the decompile).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpawnPosition {
    pub x: u16,
    pub y: u16,
}

impl SpawnPosition {
    pub fn from_word(word: u32) -> Self {
        let [x0, x1, y0, y1] = word.to_le_bytes();
        Self {
            x: u16::from_le_bytes([x0, x1]),
            y: u16::from_le_bytes([y0, y1]),
        }
    }
}

/// One list-0 entry: nine little-endian words, 0x24 bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpawnEntry {
    pub address: u32,
    pub words: [u32; SPAWN_ENTRY_WORDS],
    pub factory: Factory,
    pub activation: Activation,
}

impl SpawnEntry {
    pub fn parse(address: u32, bytes: &[u8]) -> Result<Self, SpawnError> {
        if bytes.len() != SPAWN_ENTRY_SIZE {
            return Err(SpawnError::WrongEntrySize {
                address,
                length: bytes.len(),
            });
        }
        let (chunks, _) = bytes.as_chunks::<4>();
        let mut words = [0; SPAWN_ENTRY_WORDS];
        for (word, chunk) in words.iter_mut().zip(chunks) {
            *word = u32::from_le_bytes(*chunk);
        }
        Ok(Self {
            address,
            words,
            factory: Factory::from_raw(words[0]),
            activation: Activation::from_word(words[1]),
        })
    }

    /// The position a parameter object (factory `0x08017DA2`) is built at: entry +0x08, read as x and
    /// y halfwords (`FUN_0800FD74` takes the pair from the entry through `FUN_080110D8`, **confirmed**
    /// for the four triggers of area (1, 4) by their live positions after construction).
    pub fn construction_position(&self) -> Option<SpawnPosition> {
        (self.factory == Factory::ParamObject).then(|| SpawnPosition::from_word(self.words[2]))
    }

    /// The position word: entry +0x0C for a field object, +0x08 for a positioned sprite. The
    /// parameter object's position is not decoded here (None); see `construction_position`.
    pub fn position(&self) -> Option<SpawnPosition> {
        let word = match self.factory {
            Factory::FieldObject => self.words[3],
            Factory::PositionedSprite => self.words[2],
            Factory::ParamObject | Factory::Unknown(_) => return None,
        };
        Some(SpawnPosition::from_word(word))
    }

    /// The field object's type index (entry +0x08), a row of the 0x1C-byte table at
    /// `0x08711274`.
    pub fn type_index(&self) -> Option<u32> {
        match self.factory {
            Factory::FieldObject => Some(self.words[2]),
            _ => None,
        }
    }

    /// The id passed to `FUN_08000158`: entry +0x10 (field object, parameter object) or +0x0C
    /// (positioned sprite).
    pub fn resource_id(&self) -> Option<u32> {
        match self.factory {
            Factory::FieldObject | Factory::ParamObject => Some(self.words[4]),
            Factory::PositionedSprite => Some(self.words[3]),
            Factory::Unknown(_) => None,
        }
    }
}

/// The player's box, which a parameter object clears from both layer bitmaps when it is built
/// (`FUN_08017C1C` takes the object's rect with `FUN_0800FDFA`; the footprint bytes are 16 by 8 for
/// the four objects of area (1, 4), **confirmed** from their live bytes `+0x19C` and `+0x19D`).
pub const CONSTRUCTED_FOOTPRINT: [i32; 2] = [16, 8];

/// The rects a list 0 pass clears from the walkable bitmap: one per parameter object whose
/// activation passes (`FUN_08008B30` runs the entry's factory only when `FUN_08004784` passes).
/// Each rect is `[x, y, x + 16, y + 8]` at the entry's construction position. The clear is
/// unconditional in the constructor (`FUN_08017C1C` calls `FUN_08009930(rect, layer, 0)` on both
/// layers). **Confirmed** for area (1, 4) (live cells cleared at frame 2014, before any move).
pub fn construction_footprints(
    spawns: &[SpawnEntry],
    passes: impl Fn(Activation) -> bool,
) -> Vec<[i32; 4]> {
    spawns
        .iter()
        .filter(|spawn| passes(spawn.activation))
        .filter_map(SpawnEntry::construction_position)
        .map(|position| {
            let x = i32::from(position.x);
            let y = i32::from(position.y);
            [
                x,
                y,
                x + CONSTRUCTED_FOOTPRINT[0],
                y + CONSTRUCTED_FOOTPRINT[1],
            ]
        })
        .collect()
}

/// Entries of a list whose records are not decoded: the list's record array address and count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixedRecords {
    pub address: u32,
    pub count: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AreaSpawns {
    pub group: u8,
    pub area_id: u8,
    pub address: u32,
    /// List 0 (record +0x14, count +0x04): spawned field objects, gated by the activation word.
    pub spawns: Vec<SpawnEntry>,
    /// List 1 (record +0x18, count +0x05): record addresses; word 0 is an activation word.
    pub list1_records: Vec<u32>,
    /// List 2 (record +0x1C, count +0x06): record addresses; word 0 is an activation word.
    pub list2_records: Vec<u32>,
    /// List 3 (record +0x20, count +0x07): unconditional 8-byte records, not decoded.
    pub list3_records: FixedRecords,
}

pub fn parse_area_spawns(record: &AreaRecord) -> Result<AreaSpawns, SpawnError> {
    let spawns = parse_spawn_list(record, LIST_SPAWNS)?;
    let list1 = pointer_list(record, LIST_POINTER_RECORDS)?;
    let list2 = pointer_list(record, LIST_TRIGGER_RECORDS)?;
    let list3 = find_list(record, LIST_FIXED_RECORDS)?;
    Ok(AreaSpawns {
        group: record.group,
        area_id: record.area_id,
        address: record.address,
        spawns,
        list1_records: list1,
        list2_records: list2,
        list3_records: FixedRecords {
            address: list3.pointer_array_address,
            count: list3.count,
        },
    })
}

pub fn parse_area_spawn_table(records: &[AreaRecord]) -> Result<Vec<AreaSpawns>, SpawnError> {
    records.iter().map(parse_area_spawns).collect()
}

fn find_list(record: &AreaRecord, index: usize) -> Result<&AreaObjectList, SpawnError> {
    record
        .lists
        .iter()
        .find(|list| list.index == index)
        .ok_or(SpawnError::MissingList {
            group: record.group,
            area_id: record.area_id,
            index,
        })
}

fn check_count(record: &AreaRecord, list: &AreaObjectList, found: usize) -> Result<(), SpawnError> {
    if found == list.count {
        return Ok(());
    }
    Err(SpawnError::MissingEntry {
        group: record.group,
        area_id: record.area_id,
        index: list.index,
        expected: list.count,
        found,
    })
}

fn pointer_list(record: &AreaRecord, index: usize) -> Result<Vec<u32>, SpawnError> {
    let list = find_list(record, index)?;
    check_count(record, list, list.entry_addresses.len())?;
    Ok(list.entry_addresses.clone())
}

fn parse_spawn_list(record: &AreaRecord, index: usize) -> Result<Vec<SpawnEntry>, SpawnError> {
    let list = find_list(record, index)?;
    check_count(record, list, list.entries.len())?;
    list.entries
        .iter()
        .map(|entry| {
            let hex = entry.raw_hex.as_deref().ok_or(SpawnError::MissingRaw {
                address: entry.address,
            })?;
            let bytes = decode_hex(hex).ok_or(SpawnError::BadHex {
                address: entry.address,
            })?;
            SpawnEntry::parse(entry.address, &bytes)
        })
        .collect()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    pairs
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(digits, 16).ok()
        })
        .collect()
}

pub const LIST_E_RECORD_SIZE: usize = 0x18;
/// Factory words of the list E records (`FUN_08008AA0` calls word 0 of each record).
pub const LIST_E_EDGE_FACTORY: u32 = 0x0800_7675;
pub const LIST_E_MESSAGE_FACTORY: u32 = 0x0800_76C5;
pub const LIST_E_PACKAGE_ZONE_FACTORY: u32 = 0x0800_742D;
pub const LIST_E_BYTECODE_ZONE_FACTORY: u32 = 0x0800_7387;
pub const LIST_E_BASE_FACTORIES: [u32; 3] = [0x0800_7499, 0x0800_7543, 0x0802_4A55];

/// What a list E record builds, from its factory word (`docs/re/area-spawns.md` section 7).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListEKind {
    /// `0x08007675` (builder `FUN_08007674`, vtable `0x0804A09C`): a zone that tests the player
    /// against a rectangle and sends a message. The transitions in `transitions.rs`.
    Edge,
    /// `0x080076C5` (builder `FUN_080076C4`, vtable `0x0804B070`): slot 1 sends message 0x17.
    MessageOnSlot1,
    /// `0x0800742D` (builder `FUN_0800742C`, vtable `0x08049BD4`): slot 1 (`FUN_080073F0`) starts
    /// the script package at record +0x10 as a cutscene. The package address is a sequence
    /// package in `text/sequences.json`. Its box is at record +0x08 and +0x0C (`zone_triggers.rs`).
    PackageZone,
    /// `0x08007387` (builder `FUN_08007386`, vtable `0x08049784`): slot 1 (`FUN_08007368`) runs the
    /// raw bytecode at record +0x10. The bytecode is not in the assets, so it does not run yet.
    BytecodeZone,
    /// The other base-object factories (vtables `0x08049794`, `0x0804C11C`, `0x080499D4`): no
    /// contact message in their vtable slots.
    BaseObject,
    Unknown(u32),
}

impl ListEKind {
    pub fn from_factory(factory: u32) -> Self {
        if factory == LIST_E_EDGE_FACTORY {
            Self::Edge
        } else if factory == LIST_E_MESSAGE_FACTORY {
            Self::MessageOnSlot1
        } else if factory == LIST_E_PACKAGE_ZONE_FACTORY {
            Self::PackageZone
        } else if factory == LIST_E_BYTECODE_ZONE_FACTORY {
            Self::BytecodeZone
        } else if LIST_E_BASE_FACTORIES.contains(&factory) {
            Self::BaseObject
        } else {
            Self::Unknown(factory)
        }
    }
}

/// One list E entry, decoded from the 8-byte entry and its 0x18-byte record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListEEntry {
    pub index: usize,
    /// The entry's activation word (`FUN_08004784`).
    pub activation: Activation,
    /// Address of the record R. The factory is word 0 of R.
    pub record_address: u32,
    pub factory: u32,
    /// R +0x04: a pointer read by the base object constructor (`FUN_08009AEC`).
    pub pointer: u32,
    /// R +0x08 (a rectangle's first halfwords for the edge kind).
    pub word_08: u32,
    /// R +0x0C.
    pub word_0c: u32,
    /// R +0x10: the edge kind's flags (low nibble is the mask index).
    pub flags: u8,
    pub record: [u8; LIST_E_RECORD_SIZE],
}

impl ListEEntry {
    pub fn kind(&self) -> ListEKind {
        ListEKind::from_factory(self.factory)
    }
}

/// The list E entries of one area record, in table order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AreaListE {
    pub group: u8,
    pub area_id: u8,
    pub entries: Vec<ListEEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ListEError {
    BadAddress {
        group: u8,
        area_id: u8,
        index: usize,
    },
    BadHex {
        group: u8,
        area_id: u8,
        index: usize,
    },
    BadRecord {
        group: u8,
        area_id: u8,
        index: usize,
        length: usize,
    },
    UnexpectedRecordSize {
        size: usize,
    },
}

impl Display for ListEError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadAddress {
                group,
                area_id,
                index,
            } => write!(
                formatter,
                "list E entry {index} of area ({group}, {area_id}) has no record address"
            ),
            Self::BadHex {
                group,
                area_id,
                index,
            } => write!(
                formatter,
                "list E entry {index} of area ({group}, {area_id}) has record bytes that are not hex"
            ),
            Self::BadRecord {
                group,
                area_id,
                index,
                length,
            } => write!(
                formatter,
                "list E entry {index} of area ({group}, {area_id}) has a {length}-byte record, expected {LIST_E_RECORD_SIZE}"
            ),
            Self::UnexpectedRecordSize { size } => write!(
                formatter,
                "the manifest says list E records are {size} bytes, expected {LIST_E_RECORD_SIZE}"
            ),
        }
    }
}

impl Error for ListEError {}

/// Parses the `list_e` key of the content manifest. Record bytes are checked for length; the
/// addresses are the ones the extractor read from the ROM.
pub fn parse_list_e(manifest: &ListEManifest) -> Result<Vec<AreaListE>, ListEError> {
    if manifest.record_size != LIST_E_RECORD_SIZE {
        return Err(ListEError::UnexpectedRecordSize {
            size: manifest.record_size,
        });
    }
    manifest
        .areas
        .iter()
        .map(|area| {
            let entries =
                area.entries
                    .iter()
                    .map(|entry| {
                        let record_address =
                            parse_hex_u32(&entry.record_address).ok_or(ListEError::BadAddress {
                                group: area.group,
                                area_id: area.area_id,
                                index: entry.index,
                            })?;
                        let bytes = decode_hex(&entry.raw_hex).ok_or(ListEError::BadHex {
                            group: area.group,
                            area_id: area.area_id,
                            index: entry.index,
                        })?;
                        let record = <[u8; LIST_E_RECORD_SIZE]>::try_from(bytes.as_slice())
                            .map_err(|_| ListEError::BadRecord {
                                group: area.group,
                                area_id: area.area_id,
                                index: entry.index,
                                length: bytes.len(),
                            })?;
                        Ok(ListEEntry::from_record(
                            entry.index,
                            entry.activation,
                            record_address,
                            record,
                        ))
                    })
                    .collect::<Result<Vec<_>, ListEError>>()?;
            Ok(AreaListE {
                group: area.group,
                area_id: area.area_id,
                entries,
            })
        })
        .collect()
}

impl ListEEntry {
    fn from_record(
        index: usize,
        activation: u32,
        record_address: u32,
        record: [u8; LIST_E_RECORD_SIZE],
    ) -> Self {
        let (chunks, _) = record.as_chunks::<4>();
        let mut words = [0_u32; LIST_E_RECORD_SIZE / 4];
        for (word, chunk) in words.iter_mut().zip(chunks) {
            *word = u32::from_le_bytes(*chunk);
        }
        Self {
            index,
            activation: Activation::from_word(activation),
            record_address,
            factory: words[0],
            pointer: words[1],
            word_08: words[2],
            word_0c: words[3],
            flags: record[0x10],
            record,
        }
    }
}

fn parse_hex_u32(text: &str) -> Option<u32> {
    let digits = text.strip_prefix("0x")?;
    u32::from_str_radix(digits, 16).ok()
}

/// Confirmed ROM addresses for the extending grab/rush contact-attack class (`0x0804B380`)
/// spawned dynamically by List-0 field objects (`0x0800FD55`, vtable `0x0804C484`) via their
/// behaviour tree (`docs/re/area-spawns.md` section 10).
///
/// Spawn chain (all ROM-confirmed):
/// - List-0 `FieldObject` types `[5, 113, 131]` (initial components `[28, 568, 760]`) reach
///   component `33` (`0x0870F514 + 33 * 8`, root sequence `0x086FE4E0`).
/// - Sequence child 1 (`0x086FE4F4`) points to leaf descriptor `0x0876CCD4`, whose ctor word is
///   `0x08037E8D` (`FUN_08037E8C`), returning the boot-initialized IWRAM leaf singleton
///   `0x0300329C` (vtable `0x0804B630`, initialized at `0x08048CB0`..`0x08048CC4`).
/// - Leaf enter (`0x0804B630` slot 0 = `0x08037E2D`) installs field-object state singleton
///   `0x03003294` (vtable `0x0804CFF0`) via `FUN_0800ED18`.
/// - State update (`0x0804CFF0` slot 1 = `0x08037D65`, `FUN_08037D64`) ticks `[owner + 0x12]`
///   and at frame `0x1C` (28) calls `FUN_08037EA8` (`BL` at `0x08037DEE`) to spawn the `0x5C`-byte
///   `0x0804B380` grab/rush contact object and insert it via `FUN_0801191A`.
pub const BT_GRAB_RUSH_VTABLE: u32 = 0x0804_B380;
pub const BT_GRAB_RUSH_CTOR: u32 = 0x0803_7EA8;
pub const BT_GRAB_RUSH_STATE_VTABLE: u32 = 0x0804_CFF0;
pub const BT_GRAB_RUSH_STATE_UPDATE: u32 = 0x0803_7D64;
pub const BT_GRAB_RUSH_STATE_SINGLETON: u32 = 0x0300_3294;
pub const BT_GRAB_RUSH_LEAF_VTABLE: u32 = 0x0804_B630;
pub const BT_GRAB_RUSH_LEAF_CTOR: u32 = 0x0803_7E8C;
pub const BT_GRAB_RUSH_LEAF_DESCRIPTOR: u32 = 0x0876_CCD4;
pub const BT_GRAB_RUSH_COMPONENT: u32 = 33;

/// List-0 `FieldObject` type indices (table `0x08711274`) whose behaviour trees reach component 33
/// (`0x0804B380` grab/rush attack): type 5 (initial component 28, 6 areas), type 113 (initial
/// component 568, unused in list 0), and type 131 (initial component 760, 17 areas; 22 distinct
/// areas total).
pub const BT_GRAB_RUSH_OBJECT_TYPES: [u32; 3] = [5, 113, 131];

/// List-0 `FieldObject` type indices whose behaviour trees reach the `0x0804A830` contact-attack
/// state (`0x0804CCF4` / `0x0802D0DC` -> `0x0802D79C`, leaf `0x08756A94`, direct components
/// `381` and `752`; 33 distinct areas total).
pub const BT_CONTACT_ATTACK_A830_OBJECT_TYPES: [u32; 4] = [16, 77, 89, 129];

/// Frame counter `[owner + 0x12]` thresholds in `FUN_08037D64` (`0x0804CFF0` slot 1).
pub const BT_GRAB_RUSH_WINDUP_END_FRAME: u16 = 0x18;
pub const BT_GRAB_RUSH_SPAWN_FRAME: u16 = 0x1C;
pub const BT_GRAB_RUSH_WAIT_START_FRAME: u16 = 0x20;

/// Minimum free VRAM tile count checked by `FUN_080116FC` at `0x08037DA0..0x08037DAA` before
/// spawning the `0x0804B380` grab/rush object (which allocates `0x700` sprite tiles).
pub const BT_GRAB_RUSH_MIN_VRAM_TILES: i32 = 0x700;

/// Four-direction pixel launch offsets `(dx, dy)` read from `0x0876CCB0 + 4 + facing * 8` in
/// `FUN_08037D64` (`0x08037DC6..0x08037DDC`), indexed by facing `0=Down, 1=Up, 2=Left, 3=Right`.
pub const BT_GRAB_RUSH_LAUNCH_OFFSETS: [[i32; 2]; 4] = [[7, 16], [-12, -56], [-24, -20], [48, -20]];

/// Four-direction unit step vectors `(vx, vy)` read from `0x0876CCE0 + 8 + facing * 8` in
/// `FUN_08037EA8` / `FUN_08037FB4`, indexed by facing `0=Down, 1=Up, 2=Left, 3=Right`.
pub const BT_GRAB_RUSH_STEP_VECTORS: [[i32; 2]; 4] = [[0, 1], [0, -1], [-1, 0], [1, 0]];

/// Four-direction player-grab attachment offsets `(gx, gy)` read from `0x0876CCE0 + 40 + facing * 8`
/// in `FUN_08037FB4` when the grab hits the player.
pub const BT_GRAB_RUSH_GRAB_OFFSETS: [[i32; 2]; 4] = [[8, 20], [8, 0], [-8, 16], [0, 16]];

/// Extension parameters of `0x0804B380` (`FUN_08037EA8` / `FUN_08037FB4`): starts at reach 8,
/// extends by 4 pixels per frame up to `0x50` (80), then retracts by 4 pixels per frame.
pub const BT_GRAB_RUSH_INITIAL_REACH: i32 = 8;
pub const BT_GRAB_RUSH_STEP_SPEED: i32 = 4;
pub const BT_GRAB_RUSH_MAX_REACH: i32 = 0x50;

/// How a contact-sending class from `docs/re/player-damage.md` section 12 is instantiated in the
/// ROM (`docs/re/area-spawns.md` section 10). None of them are standalone area-list walking
/// enemies: field enemies are standard List-0 `FieldObject`s (`0x0800FD55`, vtable `0x0804C484`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContactAttackOrigin {
    /// Spawned dynamically by a List-0 field object's behaviour-tree attack state.
    BehaviourTreeState,
    /// Behaviour-tree leaf node instantiated directly from a component-tree descriptor.
    BehaviourTreeLeaf,
    /// Spawned by a player ki/melee technique (`player-actions`) or script-triggered effect.
    PlayerTechniqueOrScript,
}

/// Confirmed ROM spawn entry for one contact-sending class from `docs/re/player-damage.md`
/// section 12.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContactSenderSpawnSpec {
    /// Vtable address of the contact-sending object class.
    pub vtable: u32,
    /// Primary constructor address (`BL` or descriptor pointer target).
    pub ctor: u32,
    /// Representative caller address (`BL` site or boot-init/descriptor table reference).
    pub spawner_site: u32,
    /// Classification of what instantiates this contact sender.
    pub origin: ContactAttackOrigin,
}

/// Confirmed spawn origins for all 16 contact-sending classes audited in `docs/re/player-damage.md`
/// section 12 (`docs/re/area-spawns.md` section 10).
pub const CONTACT_SENDER_SPAWN_SPECS: &[ContactSenderSpawnSpec] = &[
    ContactSenderSpawnSpec {
        vtable: 0x0804_B380,
        ctor: 0x0803_7EA8,
        spawner_site: 0x0803_7D64,
        origin: ContactAttackOrigin::BehaviourTreeState,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_A830,
        ctor: 0x0802_D79C,
        spawner_site: 0x0802_D0DC,
        origin: ContactAttackOrigin::BehaviourTreeState,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_A138,
        ctor: 0x0801_8BCA,
        spawner_site: 0x086F_DC84,
        origin: ContactAttackOrigin::BehaviourTreeLeaf,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_A2E8,
        ctor: 0x0801_C6E4,
        spawner_site: 0x0802_6994,
        origin: ContactAttackOrigin::BehaviourTreeState,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_A368,
        ctor: 0x0801_C900,
        spawner_site: 0x0802_E278,
        origin: ContactAttackOrigin::BehaviourTreeState,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_B9B4,
        ctor: 0x0803_59D4,
        spawner_site: 0x0803_481C,
        origin: ContactAttackOrigin::BehaviourTreeState,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_C098,
        ctor: 0x0803_55EC,
        spawner_site: 0x0803_507C,
        origin: ContactAttackOrigin::BehaviourTreeState,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_CDD4,
        ctor: 0x0802_8C04,
        spawner_site: 0x0802_A8AA,
        origin: ContactAttackOrigin::BehaviourTreeState,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_B454,
        ctor: 0x0801_97B4,
        spawner_site: 0x0801_9858,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_AEF8,
        ctor: 0x0802_06B8,
        spawner_site: 0x0801_A8F0,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_AF24,
        ctor: 0x0803_6FA2,
        spawner_site: 0x0801_B4EC,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_C99C,
        ctor: 0x0802_DB6C,
        spawner_site: 0x0801_B6B0,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_D1B8,
        ctor: 0x0803_8AD8,
        spawner_site: 0x0801_ABBE,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_A26C,
        ctor: 0x0803_7480,
        spawner_site: 0x0801_A7C0,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_A33C,
        ctor: 0x0802_1280,
        spawner_site: 0x0801_C0BA,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
    ContactSenderSpawnSpec {
        vtable: 0x0804_C55C,
        ctor: 0x0803_83D4,
        spawner_site: 0x0801_C62C,
        origin: ContactAttackOrigin::PlayerTechniqueOrScript,
    },
];

/// Outcome of one frame of `FUN_08037D64` (`0x0804CFF0` slot 1), the field-object attack state
/// that spawns the `0x0804B380` grab/rush object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrabRushStateStep {
    /// Windup or hold frame: sets owner animation frame `[owner + 0x11]` and keeps waiting.
    Animate { next_counter: u16, anim_frame: u8 },
    /// Frame `0x1C` (28) with `free_vram_tiles >= 0x700`: sets anim frame 3 and spawns `0x0804B380`
    /// at whole-pixel `launch_pos` with `facing`.
    Spawn {
        next_counter: u16,
        anim_frame: u8,
        launch_pos: [i32; 2],
        facing: u8,
    },
    /// Frame `>= 0x20` (32) while the spawned `0x0804B380` object is still in the object manager.
    WaitForDespawn { next_counter: u16 },
    /// Frame `>= 0x20` (32) once the spawned object is gone: clears the attack state on the owner
    /// via vtable slot `+0x28` with argument `0`.
    FinishState { next_counter: u16 },
}

/// Steps the `0x0804CFF0` slot-1 state update (`FUN_08037D64`, `0x08037D64..0x08037E2A`).
///
/// `counter` is the owner's `[owner + 0x12]` halfword before incrementing; `owner_pos_8_8` is the
/// owner's 8.8 fixed-point position at `[owner + 0x1A0..0x1A8]`; `facing` is `[owner + 0x10]`
/// (`0=Down, 1=Up, 2=Left, 3=Right`).
#[must_use]
pub fn step_grab_rush_spawner(
    counter: u16,
    owner_pos_8_8: [i32; 2],
    facing: u8,
    free_vram_tiles: i32,
    spawned_still_active: bool,
) -> GrabRushStateStep {
    let next_counter = counter.wrapping_add(1);
    if next_counter < BT_GRAB_RUSH_WINDUP_END_FRAME {
        // 0x08037D78: (r0 << 29) >> 31 extracts bit 2 (toggles every 4 frames).
        let anim_frame = ((next_counter >> 2) & 1) as u8;
        return GrabRushStateStep::Animate {
            next_counter,
            anim_frame,
        };
    }
    if next_counter < BT_GRAB_RUSH_SPAWN_FRAME {
        return GrabRushStateStep::Animate {
            next_counter,
            anim_frame: 2,
        };
    }
    if next_counter < BT_GRAB_RUSH_WAIT_START_FRAME {
        if next_counter == BT_GRAB_RUSH_SPAWN_FRAME
            && free_vram_tiles >= BT_GRAB_RUSH_MIN_VRAM_TILES
        {
            let dir = usize::from(facing & 3);
            let offset = BT_GRAB_RUSH_LAUNCH_OFFSETS[dir];
            let launch_pos = [
                (owner_pos_8_8[0] >> 8) + offset[0],
                (owner_pos_8_8[1] >> 8) + offset[1],
            ];
            return GrabRushStateStep::Spawn {
                next_counter,
                anim_frame: 3,
                launch_pos,
                facing: facing & 3,
            };
        }
        return GrabRushStateStep::Animate {
            next_counter,
            anim_frame: 3,
        };
    }
    if spawned_still_active {
        GrabRushStateStep::WaitForDespawn { next_counter }
    } else {
        GrabRushStateStep::FinishState { next_counter }
    }
}

impl SpawnEntry {
    /// Returns `true` if this list-0 `FieldObject` entry spawns one of the object types
    /// (`[5, 113, 131]`) whose behaviour tree reaches component 33 and spawns the `0x0804B380`
    /// grab/rush attack (`docs/re/area-spawns.md` section 10).
    #[must_use]
    pub fn is_grab_rush_host(&self) -> bool {
        self.type_index()
            .is_some_and(|type_id| BT_GRAB_RUSH_OBJECT_TYPES.contains(&type_id))
    }

    /// Returns `true` if this list-0 `FieldObject` entry spawns one of the object types
    /// (`[16, 77, 89, 129]`) whose behaviour tree reaches the `0x0804A830` contact-attack state
    /// (`docs/re/area-spawns.md` section 10).
    #[must_use]
    pub fn is_contact_attack_a830_host(&self) -> bool {
        self.type_index()
            .is_some_and(|type_id| BT_CONTACT_ATTACK_A830_OBJECT_TYPES.contains(&type_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{AreaObjectRecord, ListEAreaRecord, ListEEntryRecord, ListEManifest};

    // Copied from assets/content/rom-content.json, list 0 of the areas named in each comment.
    // Area (0, 50), entry 0x08072CB4: script activation, type 0x8D, position (1982, 448).
    const SCRIPT_ENTRY: &str =
        "55fd0008a02c07088d000000be07c0010b000000a055050801000000ec160708099f0308";
    // Area (0, 50), entry 0x08072D18: flag clear, index 0x189, type 0x8D, position (408, 1000).
    const FLAG_ENTRY: &str =
        "55fd0008890102008d0000009801e803fd000000102d070804000000d42c0708e02c0708";
    // Area (0, 15), entry 0x08072950: always active, type 0x1C, position (149, 156).
    const ALWAYS_FIELD_ENTRY: &str =
        "55fd0008000000001c00000095009c002b0000004829070801000000ec16070850290708";
    // Area (0, 93), entry 0x08074408: positioned sprite, always, position (48, 112), id 0x8D.
    const POSITIONED_ENTRY: &str =
        "a911010800000000300070008d00000001000000004407085ba700080c000000a37d0108";
    // Area (0, 93), entry 0x08074428: parameter object, always, id 0xBE.
    const PARAM_ENTRY: &str =
        "a37d010800000000b80068000cfb7708be00000001000000204407080844070828440708";

    fn bytes(hex: &str) -> Vec<u8> {
        decode_hex(hex).unwrap_or_default()
    }

    fn entry(address: u32, hex: &str) -> SpawnEntry {
        SpawnEntry::parse(address, &bytes(hex)).unwrap_or_else(|error| panic!("{error}"))
    }

    fn object(address: u32, hex: &str) -> AreaObjectRecord {
        AreaObjectRecord {
            address,
            factory_raw: None,
            activation_raw: None,
            raw_hex: Some(hex.to_owned()),
        }
    }

    fn list(
        index: usize,
        count: usize,
        addresses: Vec<u32>,
        entries: Vec<AreaObjectRecord>,
    ) -> AreaObjectList {
        AreaObjectList {
            index,
            count,
            pointer_array_address: 0x0808_0000 + index as u32 * 0x100,
            entry_addresses: addresses,
            entries,
        }
    }

    fn area(lists: Vec<AreaObjectList>) -> AreaRecord {
        AreaRecord {
            group: 0,
            area_id: 50,
            address: 0x0808_1000,
            lists,
        }
    }

    #[test]
    fn script_activation_and_field_fields_decode() {
        let spawn = entry(0x0807_2CB4, SCRIPT_ENTRY);
        assert_eq!(spawn.factory, Factory::FieldObject);
        assert_eq!(spawn.activation, Activation::Script(0x0807_2CA0));
        assert_eq!(spawn.type_index(), Some(0x8D));
        assert_eq!(spawn.resource_id(), Some(0x0B));
        assert_eq!(spawn.position(), Some(SpawnPosition { x: 1982, y: 448 }));
    }

    #[test]
    fn flag_activation_reads_index_from_low_halfword() {
        let spawn = entry(0x0807_2D18, FLAG_ENTRY);
        assert_eq!(spawn.activation, Activation::FlagClear(0x189));
        assert_eq!(spawn.position(), Some(SpawnPosition { x: 408, y: 1000 }));
        assert_eq!(spawn.resource_id(), Some(0xFD));
    }

    #[test]
    fn always_field_object_decodes() {
        let spawn = entry(0x0807_2950, ALWAYS_FIELD_ENTRY);
        assert_eq!(spawn.activation, Activation::Always);
        assert_eq!(spawn.type_index(), Some(0x1C));
        assert_eq!(spawn.position(), Some(SpawnPosition { x: 149, y: 156 }));
    }

    #[test]
    fn positioned_sprite_uses_word_two_for_position() {
        let spawn = entry(0x0807_4408, POSITIONED_ENTRY);
        assert_eq!(spawn.factory, Factory::PositionedSprite);
        assert_eq!(spawn.position(), Some(SpawnPosition { x: 48, y: 112 }));
        assert_eq!(spawn.resource_id(), Some(0x8D));
        assert_eq!(spawn.type_index(), None);
    }

    #[test]
    fn parameter_object_has_no_decoded_position() {
        let spawn = entry(0x0807_4428, PARAM_ENTRY);
        assert_eq!(spawn.factory, Factory::ParamObject);
        assert_eq!(spawn.position(), None);
        assert_eq!(spawn.resource_id(), Some(0xBE));
    }

    #[test]
    fn activation_words_classify_like_the_decompile() {
        let cases = [
            (0, Activation::Always),
            (1, Activation::Never),
            (0x0001_0005, Activation::FlagSet(5)),
            (0x0002_0189, Activation::FlagClear(0x189)),
            (0x0003_0010, Activation::FlagTake(0x10)),
            (0x0807_2CA0, Activation::Script(0x0807_2CA0)),
        ];
        for (word, expected) in cases {
            assert_eq!(Activation::from_word(word), expected, "word {word:#010x}");
        }
    }

    #[test]
    fn unknown_factory_keeps_its_word() {
        let mut hex = SCRIPT_ENTRY.to_owned();
        hex.replace_range(0..8, "00000008");
        let spawn = entry(0x0807_2CB4, &hex);
        assert_eq!(spawn.factory, Factory::Unknown(0x0800_0000));
        assert_eq!(spawn.position(), None);
        assert_eq!(spawn.resource_id(), None);
    }

    #[test]
    fn wrong_length_and_bad_hex_are_errors() {
        assert_eq!(
            SpawnEntry::parse(0x0807_2CB4, &[0; 8]),
            Err(SpawnError::WrongEntrySize {
                address: 0x0807_2CB4,
                length: 8
            })
        );
        assert_eq!(decode_hex("0g"), None);
        assert_eq!(decode_hex("abc"), None);
    }

    #[test]
    fn area_record_parses_all_four_lists() {
        let record = area(vec![
            list(
                0,
                2,
                vec![0x0807_2CB4, 0x0807_2D18],
                vec![
                    object(0x0807_2CB4, SCRIPT_ENTRY),
                    object(0x0807_2D18, FLAG_ENTRY),
                ],
            ),
            list(1, 1, vec![0x0807_5ACC], Vec::new()),
            list(2, 0, Vec::new(), Vec::new()),
            list(3, 3, Vec::new(), Vec::new()),
        ]);
        let spawns = parse_area_spawns(&record).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(spawns.spawns.len(), 2);
        assert_eq!(spawns.list1_records, vec![0x0807_5ACC]);
        assert!(spawns.list2_records.is_empty());
        assert_eq!(
            spawns.list3_records,
            FixedRecords {
                address: 0x0808_0300,
                count: 3
            }
        );
    }

    #[test]
    fn count_mismatch_is_an_error() {
        let record = area(vec![
            list(0, 2, Vec::new(), vec![object(0x0807_2CB4, SCRIPT_ENTRY)]),
            list(1, 0, Vec::new(), Vec::new()),
            list(2, 0, Vec::new(), Vec::new()),
            list(3, 0, Vec::new(), Vec::new()),
        ]);
        assert_eq!(
            parse_area_spawns(&record),
            Err(SpawnError::MissingEntry {
                group: 0,
                area_id: 50,
                index: 0,
                expected: 2,
                found: 1
            })
        );
    }

    #[test]
    fn missing_raw_bytes_and_missing_list_are_errors() {
        let mut no_raw = object(0x0807_2CB4, SCRIPT_ENTRY);
        no_raw.raw_hex = None;
        let record = area(vec![list(0, 1, Vec::new(), vec![no_raw])]);
        assert_eq!(
            parse_area_spawns(&record),
            Err(SpawnError::MissingRaw {
                address: 0x0807_2CB4
            })
        );
        let record = area(vec![list(0, 0, Vec::new(), Vec::new())]);
        assert_eq!(
            parse_area_spawns(&record),
            Err(SpawnError::MissingList {
                group: 0,
                area_id: 50,
                index: 1
            })
        );
    }

    #[test]
    fn table_parse_keeps_record_order() {
        let empty = |group: u8| AreaRecord {
            group,
            area_id: 1,
            address: 0x0808_2000,
            lists: (0..4)
                .map(|index| list(index, 0, Vec::new(), Vec::new()))
                .collect(),
        };
        let parsed = parse_area_spawn_table(&[empty(0), empty(4)]).unwrap_or_default();
        assert_eq!(
            parsed.iter().map(|area| area.group).collect::<Vec<_>>(),
            vec![0, 4]
        );
    }

    // Edge record: factory 0x08007675, pointer 0x080077DF, then 0x61 0x00 0xD9 0x00 at +8 (the
    // bytes of entry 1 of area (0, 93) in docs/re/transitions.md), flags 0 at +0x10.
    const LIST_E_EDGE_RECORD: &str = "75760008df7700086100d900000000000000000000000000";
    // Record of a base object (factory 0x0800742D), from the checked-in manifest.
    const LIST_E_BASE_RECORD: &str = "2d740008df770008f1fff9ff8f01e300a4e0770800000000";

    fn list_e_manifest(areas: Vec<ListEAreaRecord>) -> ListEManifest {
        ListEManifest {
            record_size: LIST_E_RECORD_SIZE,
            areas,
        }
    }

    fn list_e_area(entries: Vec<(u32, &str)>) -> ListEAreaRecord {
        ListEAreaRecord {
            group: 0,
            area_id: 93,
            entries: entries
                .into_iter()
                .enumerate()
                .map(|(index, (activation, hex))| ListEEntryRecord {
                    index,
                    activation,
                    record_address: format!("0x{:08x}", 0x0807_2984_u32 + index as u32 * 0x18),
                    raw_hex: hex.to_owned(),
                })
                .collect(),
        }
    }

    #[test]
    fn list_e_base_record_decodes_its_words() {
        let parsed = parse_list_e(&list_e_manifest(vec![list_e_area(vec![(
            0,
            LIST_E_BASE_RECORD,
        )])]))
        .unwrap_or_else(|error| panic!("list E parse: {error}"));
        let entry = &parsed[0].entries[0];
        assert_eq!(entry.record_address, 0x0807_2984);
        assert_eq!(entry.factory, 0x0800_742D);
        assert_eq!(entry.kind(), ListEKind::PackageZone);
        assert_eq!(entry.activation, Activation::Always);
        assert_eq!(entry.pointer, 0x0800_77DF);
        assert_eq!(entry.word_08, 0xFFF9_FFF1);
        assert_eq!(entry.word_0c, 0x00E3_018F);
        assert_eq!(entry.flags, 0xA4);
    }

    #[test]
    fn list_e_factories_map_to_kinds() {
        assert_eq!(ListEKind::from_factory(0x0800_7675), ListEKind::Edge);
        assert_eq!(
            ListEKind::from_factory(0x0800_76C5),
            ListEKind::MessageOnSlot1
        );
        assert_eq!(ListEKind::from_factory(0x0802_4A55), ListEKind::BaseObject);
        assert_eq!(
            ListEKind::from_factory(0x0800_7387),
            ListEKind::BytecodeZone
        );
        assert_eq!(
            ListEKind::from_factory(0x0800_72CD),
            ListEKind::Unknown(0x0800_72CD)
        );
    }

    #[test]
    fn list_e_edge_record_keeps_its_flags_and_pointer() {
        let parsed = parse_list_e(&list_e_manifest(vec![list_e_area(vec![(
            0x0000_0000,
            LIST_E_EDGE_RECORD,
        )])]))
        .unwrap_or_else(|error| panic!("list E parse: {error}"));
        let entry = &parsed[0].entries[0];
        assert_eq!(entry.kind(), ListEKind::Edge);
        assert_eq!(entry.pointer, 0x0800_77DF);
        assert_eq!(entry.flags, 0x00);
    }

    #[test]
    fn list_e_activation_words_use_the_gate_classes() {
        let parsed = parse_list_e(&list_e_manifest(vec![list_e_area(vec![
            (0x0000_0000, LIST_E_BASE_RECORD),
            (0x0001_0010, LIST_E_BASE_RECORD),
            (0x0002_0010, LIST_E_BASE_RECORD),
            (0x0000_0005, LIST_E_BASE_RECORD),
            (0x0807_0000, LIST_E_BASE_RECORD),
        ])]))
        .unwrap_or_else(|error| panic!("list E parse: {error}"));
        let activations: Vec<Activation> = parsed[0]
            .entries
            .iter()
            .map(|entry| entry.activation)
            .collect();
        assert_eq!(
            activations,
            vec![
                Activation::Always,
                Activation::FlagSet(0x10),
                Activation::FlagClear(0x10),
                Activation::Never,
                Activation::Script(0x0807_0000),
            ]
        );
    }

    #[test]
    fn list_e_bad_records_are_errors() {
        let short = &LIST_E_BASE_RECORD[..46];
        assert_eq!(
            parse_list_e(&list_e_manifest(vec![list_e_area(vec![(0, short)])])),
            Err(ListEError::BadRecord {
                group: 0,
                area_id: 93,
                index: 0,
                length: 23,
            })
        );
        assert_eq!(
            parse_list_e(&list_e_manifest(vec![list_e_area(vec![(0, "zz")])])),
            Err(ListEError::BadHex {
                group: 0,
                area_id: 93,
                index: 0,
            })
        );
        let mut bad_address = list_e_area(vec![(0, LIST_E_BASE_RECORD)]);
        bad_address.entries[0].record_address = "8072984".to_owned();
        assert_eq!(
            parse_list_e(&list_e_manifest(vec![bad_address])),
            Err(ListEError::BadAddress {
                group: 0,
                area_id: 93,
                index: 0,
            })
        );
        let wrong_size = ListEManifest {
            record_size: 0x14,
            areas: Vec::new(),
        };
        assert_eq!(
            parse_list_e(&wrong_size),
            Err(ListEError::UnexpectedRecordSize { size: 0x14 })
        );
    }

    #[test]
    fn list_e_of_the_checked_in_manifest_matches_the_extractor_counts() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/content/rom-content.json");
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("manifest: {error}"));
        let manifest: crate::content::ContentManifest =
            serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("manifest JSON: {error}"));
        let list_e = manifest
            .list_e
            .unwrap_or_else(|| panic!("manifest has no list_e key"));
        let parsed = parse_list_e(&list_e).unwrap_or_else(|error| panic!("list E: {error}"));
        assert_eq!(parsed.len(), 222);
        let entries: Vec<&ListEEntry> = parsed.iter().flat_map(|area| &area.entries).collect();
        assert_eq!(entries.len(), 598);
        let count = |kind: ListEKind| entries.iter().filter(|entry| entry.kind() == kind).count();
        assert_eq!(count(ListEKind::PackageZone), 166);
        assert_eq!(count(ListEKind::BytecodeZone), 271);
        assert_eq!(count(ListEKind::BaseObject), 46);
        assert_eq!(count(ListEKind::Edge), 99);
        assert_eq!(count(ListEKind::MessageOnSlot1), 16);
        let unknown = entries
            .iter()
            .filter(|entry| matches!(entry.kind(), ListEKind::Unknown(_)))
            .count();
        assert_eq!(unknown, 0);
        let scripts = entries
            .iter()
            .filter(|entry| matches!(entry.activation, Activation::Script(_)))
            .count();
        assert_eq!(scripts, 74);
    }

    #[test]
    fn parameter_objects_clear_their_rect_at_the_construction_position() {
        let spawns = [
            entry(
                0,
                "a37d01080000000040008001fc0e7808f900000001000000d8500708a1a7000840000000",
            ),
            entry(
                0,
                "a37d010800000000800088010c0f7808f90000000100000004510708a1a7000840000000",
            ),
            entry(
                0,
                "a37d010800000000c000a0011c0f7808f9000000010000003051070823a200081e000000",
            ),
            entry(
                0,
                "a37d010800000000680018012c0f780830010000010000005c510708a911010801000000",
            ),
            entry(
                0,
                "a9110108010000005801b001a100000001000000ec160708e85007081451070840510708",
            ),
        ];
        assert_eq!(
            construction_footprints(&spawns, |_| true),
            vec![
                [64, 384, 80, 392],
                [128, 392, 144, 400],
                [192, 416, 208, 424],
                [104, 280, 120, 288],
            ]
        );
        assert!(construction_footprints(&spawns, |_| false).is_empty());
    }

    #[test]
    fn grab_rush_spawner_state_matches_fun_08037d64() {
        // Frames 1..23: bit 2 toggles anim_frame 0/1 every 4 frames.
        assert_eq!(
            step_grab_rush_spawner(0, [100 << 8, 200 << 8], 0, 0x800, false),
            GrabRushStateStep::Animate {
                next_counter: 1,
                anim_frame: 0,
            }
        );
        assert_eq!(
            step_grab_rush_spawner(3, [100 << 8, 200 << 8], 0, 0x800, false),
            GrabRushStateStep::Animate {
                next_counter: 4,
                anim_frame: 1,
            }
        );
        // Frames 24..27: anim_frame 2.
        assert_eq!(
            step_grab_rush_spawner(23, [100 << 8, 200 << 8], 0, 0x800, false),
            GrabRushStateStep::Animate {
                next_counter: 24,
                anim_frame: 2,
            }
        );
        // Frame 28 with insufficient VRAM skips spawn and holds anim_frame 3.
        assert_eq!(
            step_grab_rush_spawner(27, [100 << 8, 200 << 8], 3, 0x6FF, false),
            GrabRushStateStep::Animate {
                next_counter: 28,
                anim_frame: 3,
            }
        );
        // Frame 28 with enough VRAM spawns at (owner >> 8) + launch_offset[facing].
        assert_eq!(
            step_grab_rush_spawner(27, [100 << 8, 200 << 8], 3, 0x700, false),
            GrabRushStateStep::Spawn {
                next_counter: 28,
                anim_frame: 3,
                launch_pos: [148, 180],
                facing: 3,
            }
        );
        // Frame 32+ polls spawned object presence, then finishes state when gone.
        assert_eq!(
            step_grab_rush_spawner(31, [100 << 8, 200 << 8], 0, 0x700, true),
            GrabRushStateStep::WaitForDespawn { next_counter: 32 }
        );
        assert_eq!(
            step_grab_rush_spawner(32, [100 << 8, 200 << 8], 0, 0x700, false),
            GrabRushStateStep::FinishState { next_counter: 33 }
        );
    }

    #[test]
    fn checked_in_manifest_contains_expected_bt_contact_attack_hosts() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/content/rom-content.json");
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("manifest: {error}"));
        let manifest: crate::content::ContentManifest =
            serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("manifest JSON: {error}"));
        let parsed = parse_area_spawn_table(&manifest.areas)
            .unwrap_or_else(|error| panic!("spawns: {error}"));

        let grab_areas: Vec<(u8, u8)> = parsed
            .iter()
            .filter(|area| area.spawns.iter().any(SpawnEntry::is_grab_rush_host))
            .map(|area| (area.group, area.area_id))
            .collect();
        assert_eq!(grab_areas.len(), 22);
        assert!(grab_areas.contains(&(0, 99)));
        assert!(grab_areas.contains(&(12, 23)));

        let a830_areas: Vec<(u8, u8)> = parsed
            .iter()
            .filter(|area| {
                area.spawns
                    .iter()
                    .any(SpawnEntry::is_contact_attack_a830_host)
            })
            .map(|area| (area.group, area.area_id))
            .collect();
        assert_eq!(a830_areas.len(), 33);
        assert_eq!(CONTACT_SENDER_SPAWN_SPECS.len(), 16);
    }
}
