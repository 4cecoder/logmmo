//! The game state of Dragon Ball Z: Buu's Fury: story flags, the current map and position, the nine
//! character records, and the play time.
//!
//! The original keeps this state as one RAM object at IWRAM `0x03001068`, 0x8A8 bytes long. A
//! progress slot stores that object as it is (`save_slot_write` 0x0800491A copies it, then appends the
//! Adler-32 at 0x8A8). The port keeps the decoded fields as typed values and carries every byte it does
//! not decode in `carried`, so a load and a save leave those bytes unchanged.
//!
//! Layout and evidence: `docs/re/save.md` ("Slot layout") and `docs/re/game-state.md`.
//!
//! Flags are bits in the state object at offset `0x55` (`FUN_08004784`, `FUN_08004364`). A flag index
//! `i` is bit `i & 7` of byte `0x55 + (i >> 3)`. The store size is not known; see [`FLAG_BYTES`].

use std::error::Error;
use std::fmt::{Display, Formatter};

use crate::combat::{CombatError, CombatTables, PlayerStats};
use crate::items::{ItemTable, SLOT_COUNT};
use crate::save::{self, SLOT_STRIDE, SaveError, adler32};
use crate::save_select::{SaveRequest, SaveSelectOutcome};
use crate::script_vm::{self, VmError};
use crate::transitions::{Activation, MapKey};

/// Size of the state object, which is also the progress slot payload (`0x8A8`).
pub const STATE_SIZE: usize = 0x8A8;
/// Offset of the Adler-32 word after the payload.
const CHECKSUM_OFFSET: usize = STATE_SIZE;
/// Byte 0: the current character record index (`0x03001068`, read by accessor 21).
const ACTIVE_RECORD_OFFSET: usize = 0x00;
/// Byte 1: header flags. Bit 0 means the slot holds a game, bit 3 means save points can be chosen.
const HEADER_FLAGS_OFFSET: usize = 0x01;
/// Bit 0 of the header flags byte, set by the save header writer (`FUN_08004962`).
const HEADER_USED: u8 = 0x01;
/// Bit 3 of the header flags byte, set or cleared by the save header writer from its last argument.
const HEADER_POINT_SELECT: u8 = 0x08;
/// Flag store: byte `0x55 + (index >> 3)`, bit `index & 7` (`FUN_08004784`, `FUN_08004364`).
pub const FLAG_OFFSET: usize = 0x55;
/// Bytes of the flag store the port keeps, which is 512 flags. The real store size is open. The
/// highest flag index in the scripts that was checked is 293 (`docs/re/game-state.md`).
pub const FLAG_BYTES: usize = 0x40;
/// Play time, a word the save screen shows modulo 3600 (`save_select`, `0x080530CC`).
const PLAY_TIME_OFFSET: usize = 0x4D0;
/// Zenie (money), a u32 just before the character records (IWRAM `0x0300155C`). Read and written by
/// script accessor 16 (`0x080003A8` read, `0x080005C4` write clamped to 0). Confirmed by the
/// accessor code; the port's `script_vm` keeps its own copy of that word, not this one.
const ZENIE_OFFSET: usize = 0x4F4;
/// Supply counts (`docs/re/shops.md`, `docs/re/pause-menu.md`): one byte per supply id at
/// `SUPPLY_OFFSET + id`, for ids below `SUPPLY_COUNT` (the Inventory reads the same bytes, `0x08031E84`).
/// The bytes lie in `0x02..0x55`, before the flag store at `FLAG_OFFSET`.
pub const SUPPLY_COUNT: usize = 0x53;
const SUPPLY_OFFSET: usize = 0x02;
const _: () = assert!(SUPPLY_OFFSET + SUPPLY_COUNT <= FLAG_OFFSET);
/// Owned-item list (`FUN_08004448`, `FUN_0800441E`, `FUN_08004468`, `FUN_080045C8`): a count word at
/// `OWNED_COUNT_OFFSET`, then one word per copy from `OWNED_LIST_OFFSET`. A copy's id is the low 28
/// bits. The top nibble is 0 for a copy in the pack, or the record index plus 1 for a copy that record
/// wears. 250 words end at `0x4D0`, where the play-time word starts.
const OWNED_COUNT_OFFSET: usize = 0xE4;
const OWNED_LIST_OFFSET: usize = 0xE8;
/// Most copies the list holds. `FUN_08004448` refuses to add past 250 (compare with `0xFA`).
pub const OWNED_CAPACITY: usize = 0xFA;
const OWNED_ID_MASK: u32 = 0x0FFF_FFFF;
const OWNED_OWNER_SHIFT: u32 = 28;
/// Zenie at a new game (the emulator's Status page and state word at frame 9000).
pub const NEW_GAME_ZENIE: u32 = 100;
/// The nine character records start here, each `RECORD_SIZE` bytes.
const RECORDS_OFFSET: usize = 0x4F8;
pub const RECORD_COUNT: usize = 9;
pub const RECORD_SIZE: usize = 0x68;
/// Map key written by the save header writer: group, area id and selector at 0x8A0..0x8A2.
const MAP_OFFSET: usize = 0x8A0;
/// Saved position: x (i16) at 0x8A4, y (i16) at 0x8A6 (`FUN_08004962`, `FUN_08008D44`).
const POSITION_OFFSET: usize = 0x8A4;

/// Record offsets (`docs/re/combat.md`, character record).
const RECORD_STATUS: usize = 0x00;
const RECORD_TECHNIQUE_COUNT: usize = 0x0C;
const RECORD_TECHNIQUES: usize = 0x0D;
/// The byte after the character byte. `FUN_08013aba` resets it to 0 when the list shrinks to or below
/// it (inferred meaning: a cursor into the list).
const RECORD_TECHNIQUE_CURSOR: usize = 0x15;
/// A two-byte entry per technique, shifted with the list by `FUN_08013aba` (meaning not decoded).
const RECORD_TECHNIQUE_PAIRS: usize = 0x2E;
const RECORD_CHARACTER: usize = 0x14;
const RECORD_HP: usize = 0x16;
const RECORD_MAX_HP: usize = 0x18;
const RECORD_KI: usize = 0x1A;
const RECORD_MAX_KI: usize = 0x1C;
const RECORD_LINK: usize = 0x08;
const RECORD_ITEM_SLOTS: usize = 0x3C;
const RECORD_EXP: usize = 0x24;
const RECORD_STATS: usize = 0x28;
const RECORD_STAT_POINTS: usize = 0x2C;
/// The technique list sits at `+0x0D` and the character byte is at `+0x14`. The original writes the
/// list without a bound (`0x0801339C`); a longer list would overwrite the fields after it, so the
/// port allows the seven bytes before `+0x14` only. The longest template list is 4 (`docs/re/combat.md`).
const TECHNIQUE_CAPACITY: usize = RECORD_CHARACTER - RECORD_TECHNIQUES;
/// Status byte written by the template init (`0x0801339C`).
const STATUS_NEW_RECORD: u8 = 2;
/// Value the template init writes at `+0x08`.
const LINK_UNSET: u32 = 0xFFFF_FFFF;
/// Words at `+0x3C..+0x4C` set by the template init (`0x0801339C`).
const ITEM_SLOT_INIT: [u32; 4] = [0, 0x2C, 0x4D, 0x70];
/// Map of a new game. INFERRED from `docs/re/field-flow.md` (the start area is (0, 4)); the selector is
/// not decoded and is taken as 0.
const NEW_GAME_MAP: MapKey = MapKey {
    group: 0,
    area_id: 4,
    selector: 0,
};

/// Flag store of the state object. Fixed size, so the layout cannot drift.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FlagSet {
    bytes: [u8; FLAG_BYTES],
}

impl Default for FlagSet {
    fn default() -> Self {
        Self {
            bytes: [0; FLAG_BYTES],
        }
    }
}

impl FlagSet {
    /// Number of flags the store holds.
    pub const fn capacity() -> usize {
        FLAG_BYTES * 8
    }

    /// The store's bytes, in the order they sit in the state object from `FLAG_OFFSET`.
    pub fn as_bytes(&self) -> &[u8; FLAG_BYTES] {
        &self.bytes
    }

    /// Builds a store from the bytes that sit at `FLAG_OFFSET` in the state object.
    pub fn from_bytes(bytes: [u8; FLAG_BYTES]) -> Self {
        Self { bytes }
    }

    /// The flag at `index`, or None when the index is past the store.
    pub fn get(&self, index: u16) -> Option<bool> {
        let (byte, mask) = locate(usize::from(index))?;
        Some(self.bytes[byte] & mask != 0)
    }

    /// Sets the flag at `index`.
    pub fn set(&mut self, index: u16) -> Result<(), GameStateError> {
        let (byte, mask) = self.locate_checked(index)?;
        self.bytes[byte] |= mask;
        Ok(())
    }

    /// Clears the flag at `index`.
    pub fn clear(&mut self, index: u16) -> Result<(), GameStateError> {
        let (byte, mask) = self.locate_checked(index)?;
        self.bytes[byte] &= !mask;
        Ok(())
    }

    /// Runs one of the script flag accessors on the store: 27 tests the flag and returns its bit (0
    /// or 1); 29 sets and 30 clears the flag and return 0, which the caller discards (the original
    /// pushes nothing for 29 and 30). Returns None when the method is not a flag accessor or the flag
    /// is out of range.
    pub fn apply(&mut self, method: u8, flag: i32) -> Option<i32> {
        let index = u16::try_from(flag).ok()?;
        match method {
            27 => Some(i32::from(self.get(index)?)),
            29 => self.set(index).ok().map(|()| 0),
            30 => self.clear(index).ok().map(|()| 0),
            _ => None,
        }
    }

    fn locate_checked(&self, index: u16) -> Result<(usize, u8), GameStateError> {
        locate(usize::from(index)).ok_or(GameStateError::FlagOutOfRange {
            index,
            capacity: Self::capacity(),
        })
    }
}

/// Step limit for an activation's bytecode (`FUN_08004784` runs it without a limit; this bound only
/// stops a corrupt program).
pub(crate) const ACTIVATION_STEP_LIMIT: usize = 0x1000;
/// Stack limit for an activation's bytecode (the original context holds 0x17 words).
pub(crate) const ACTIVATION_STACK_LIMIT: usize = 0x18;

/// Answers the flag accessors of a script on the story flags (`docs/re/script-vm.md`). Accessors 27
/// and 28 replace the flag index on top of the stack with the flag's bit, or its complement for 28.
/// Accessors 29 and 30 pop the index and set or clear the flag, pushing nothing (**confirmed**:
/// `FUN_080007E6` and `FUN_080007FE` lower the count and call the setter).
struct FlagHost<'a> {
    flags: &'a mut FlagSet,
}

impl script_vm::ScriptHost for FlagHost<'_> {
    fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
        match index {
            27 | 28 => {
                let Some(flag) = stack.pop() else {
                    return false;
                };
                let Some(bit) = self.flags.apply(27, flag) else {
                    return false;
                };
                stack.push(if index == 27 { bit } else { 1 - bit });
                true
            }
            29 | 30 => {
                let Some(flag) = stack.pop() else {
                    return false;
                };
                self.flags.apply(index, flag).is_some()
            }
            _ => false,
        }
    }

    fn write_accessor(&mut self, _index: u8, _value: i32) -> bool {
        false
    }
}

fn locate(index: usize) -> Option<(usize, u8)> {
    let byte = index / 8;
    (byte < FLAG_BYTES).then_some((byte, 1_u8 << (index % 8)))
}

/// A position in the map, as the save header stores it (`FUN_08004962`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Position {
    pub x: i16,
    pub y: i16,
}

/// One 0x68-byte character record. The raw bytes are kept so that fields the port does not decode
/// survive a save. The decoded fields are read by the accessors below.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlayerRecord {
    raw: [u8; RECORD_SIZE],
}

impl PlayerRecord {
    pub fn from_bytes(raw: [u8; RECORD_SIZE]) -> Self {
        Self { raw }
    }

    pub fn as_bytes(&self) -> &[u8; RECORD_SIZE] {
        &self.raw
    }

    /// Byte `+0x00`. Bits 0 and 1 are the character flags of accessors 150 to 154.
    pub fn status(&self) -> u8 {
        self.raw[RECORD_STATUS]
    }

    /// Byte `+0x00` for writing, used by the character flag accessors 151 to 154.
    pub fn status_mut(&mut self) -> &mut u8 {
        &mut self.raw[RECORD_STATUS]
    }

    /// The item id in equip slot `slot` (0 body, 1 hands, 2 feet, 3 accessories): the word at
    /// `+0x3C + 4 * slot` (`0x080029D8`, `0x08013C66`). None past the four slots.
    pub fn equipped_item(&self, slot: usize) -> Option<u32> {
        (slot < SLOT_COUNT).then(|| read_u32(&self.raw, RECORD_ITEM_SLOTS + slot * 4))
    }

    /// Sets the item id in equip slot `slot`. Returns false when `slot` is past the four slots.
    pub fn set_equipped_item(&mut self, slot: usize, item: u32) -> bool {
        if slot >= SLOT_COUNT {
            return false;
        }
        write_u32(&mut self.raw, RECORD_ITEM_SLOTS + slot * 4, item);
        true
    }

    /// Byte `+0x14`: the character index into the character table.
    pub fn character(&self) -> u8 {
        self.raw[RECORD_CHARACTER]
    }

    /// Sets byte `+0x14`: the character index into the character table (accessor 157,
    /// `FUN_08013dd6`).
    pub fn set_character(&mut self, character: u8) {
        self.raw[RECORD_CHARACTER] = character;
    }

    /// The technique indices: `count` bytes from `+0x0D`, with `count` read from `+0x0C`.
    pub fn techniques(&self) -> &[u8] {
        let count = usize::from(self.raw[RECORD_TECHNIQUE_COUNT]).min(TECHNIQUE_CAPACITY);
        &self.raw[RECORD_TECHNIQUES..RECORD_TECHNIQUES + count]
    }

    /// Byte `+0x15`: the selected technique, an index into the list (`docs/re/player-actions.md`, the
    /// L press cycles it).
    pub fn technique_cursor(&self) -> u8 {
        self.raw[RECORD_TECHNIQUE_CURSOR]
    }

    /// The byte at `+0x2E + 2 * cursor`, the record's per-selection byte: the Kamehameha kind `k`
    /// (`0x0801A35A` reads it; `docs/re/player-actions.md`). `None` past the record.
    pub fn technique_pair(&self) -> Option<u8> {
        self.raw
            .get(RECORD_TECHNIQUE_PAIRS + 2 * usize::from(self.technique_cursor()))
            .copied()
    }

    /// The byte at `+0x2F + 2 * i`, where `i` is the list index of `technique`. Accessor 234 reads it
    /// (`FUN_08013BCC`; **inferred** to be the technique's level, from the learn script's comparisons).
    /// None when the list does not hold the technique.
    pub fn technique_level(&self, technique: u8) -> Option<u8> {
        let index = self
            .techniques()
            .iter()
            .position(|&held| held == technique)?;
        self.raw
            .get(RECORD_TECHNIQUE_PAIRS + 1 + 2 * index)
            .copied()
    }

    /// Experience total, the word at `+0x24`.
    pub fn experience(&self) -> u32 {
        read_u32(&self.raw, RECORD_EXP)
    }

    /// Sets the experience total (the word at `+0x24`).
    pub fn set_experience(&mut self, experience: u32) {
        write_u32(&mut self.raw, RECORD_EXP, experience);
    }

    /// Sets the selected technique index (byte `+0x15`).
    pub fn set_technique_cursor(&mut self, cursor: u8) {
        self.raw[RECORD_TECHNIQUE_CURSOR] = cursor;
    }

    /// Removes every entry equal to `technique` (accessor 165, `FUN_08013aba`). The original walks
    /// the list once and does not step back after a removal, so the entry that moves into a removed
    /// slot is not tested. Returns whether any entry was removed.
    pub fn remove_technique(&mut self, technique: u8) -> bool {
        let mut removed = false;
        let mut index = 0;
        while index < usize::from(self.raw[RECORD_TECHNIQUE_COUNT]).min(TECHNIQUE_CAPACITY) {
            if self.raw[RECORD_TECHNIQUES + index] == technique {
                removed = true;
                let count = self.raw[RECORD_TECHNIQUE_COUNT].wrapping_sub(1);
                self.raw[RECORD_TECHNIQUE_COUNT] = count;
                for shift in index..usize::from(count) {
                    self.raw[RECORD_TECHNIQUES + shift] = self.raw[RECORD_TECHNIQUES + shift + 1];
                    let pair = RECORD_TECHNIQUE_PAIRS + 2 * shift;
                    self.raw[pair] = self.raw[pair + 2];
                    self.raw[pair + 1] = self.raw[pair + 3];
                }
                if count <= self.raw[RECORD_TECHNIQUE_CURSOR] {
                    self.raw[RECORD_TECHNIQUE_CURSOR] = 0;
                }
            }
            index += 1;
        }
        removed
    }

    /// Replaces the first technique entry equal to `old_technique` with `new_technique`
    /// (accessor 166, `FUN_08013b12`). Leaves the count, cursor and pair bytes untouched.
    /// Returns whether an entry was replaced.
    pub fn replace_technique(&mut self, old_technique: u8, new_technique: u8) -> bool {
        let count = usize::from(self.raw[RECORD_TECHNIQUE_COUNT]).min(TECHNIQUE_CAPACITY);
        for index in 0..count {
            if self.raw[RECORD_TECHNIQUES + index] == old_technique {
                self.raw[RECORD_TECHNIQUES + index] = new_technique;
                return true;
            }
        }
        false
    }

    /// Replaces the technique list.
    pub fn set_techniques(&mut self, list: &[u8]) -> Result<(), GameStateError> {
        if list.len() > TECHNIQUE_CAPACITY {
            return Err(GameStateError::TechniqueList { count: list.len() });
        }
        let count = u8::try_from(list.len())
            .map_err(|_| GameStateError::TechniqueList { count: list.len() })?;
        self.raw[RECORD_TECHNIQUE_COUNT] = count;
        self.raw[RECORD_TECHNIQUES..RECORD_CHARACTER].fill(0);
        self.raw[RECORD_TECHNIQUES..RECORD_TECHNIQUES + list.len()].copy_from_slice(list);
        Ok(())
    }

    /// The signed halfword at `offset` of the record, as the script accessors read it (accessors 12, 13
    /// and 15 read HP at `+0x16`, max HP at `+0x18` and max Ki at `+0x1C`). None past the record.
    pub fn script_halfword(&self, offset: usize) -> Option<i32> {
        self.raw
            .get(offset..offset + 2)
            .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
            .map(|pair| i32::from(i16::from_le_bytes(pair)))
    }

    /// The fields of `PlayerStats` from the record.
    pub fn stats(&self) -> PlayerStats {
        let raw = &self.raw;
        PlayerStats {
            hp: read_u16(raw, RECORD_HP),
            max_hp: read_u16(raw, RECORD_MAX_HP),
            ki: read_u16(raw, RECORD_KI),
            max_ki: read_u16(raw, RECORD_MAX_KI),
            exp: read_u32(raw, RECORD_EXP),
            strength: raw[RECORD_STATS],
            endurance: raw[RECORD_STATS + 1],
            power: raw[RECORD_STATS + 2],
            speed: raw[RECORD_STATS + 3],
            stat_points: read_u16(raw, RECORD_STAT_POINTS),
        }
    }

    /// Writes the fields of `PlayerStats` into the record.
    pub fn set_stats(&mut self, stats: &PlayerStats) {
        write_u16(&mut self.raw, RECORD_HP, stats.hp);
        write_u16(&mut self.raw, RECORD_MAX_HP, stats.max_hp);
        write_u16(&mut self.raw, RECORD_KI, stats.ki);
        write_u16(&mut self.raw, RECORD_MAX_KI, stats.max_ki);
        write_u32(&mut self.raw, RECORD_EXP, stats.exp);
        self.raw[RECORD_STATS] = stats.strength;
        self.raw[RECORD_STATS + 1] = stats.endurance;
        self.raw[RECORD_STATS + 2] = stats.power;
        self.raw[RECORD_STATS + 3] = stats.speed;
        write_u16(&mut self.raw, RECORD_STAT_POINTS, stats.stat_points);
    }

    /// The record a new game starts with (`0x0801339C`): the status byte, the link word, the
    /// character, the technique list, the stats from the template, and the four item slots.
    fn from_template(tables: &CombatTables, index: usize) -> Result<Self, GameStateError> {
        let template = tables
            .template(index)
            .ok_or(CombatError::UnknownTemplate(index))?;
        let stats = tables.new_game_record(index)?;
        let mut record = Self {
            raw: [0; RECORD_SIZE],
        };
        record.raw[RECORD_STATUS] = STATUS_NEW_RECORD;
        write_u32(&mut record.raw, RECORD_LINK, LINK_UNSET);
        record.raw[RECORD_CHARACTER] = template.character;
        record.set_techniques(&template.technique_list)?;
        record.set_stats(&stats);
        for (slot, value) in ITEM_SLOT_INIT.iter().enumerate() {
            write_u32(&mut record.raw, RECORD_ITEM_SLOTS + slot * 4, *value);
        }
        Ok(record)
    }
}

fn read_u16(raw: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([raw[offset], raw[offset + 1]])
}

/// The index of supply `item` in the supply bytes, or None past `SUPPLY_COUNT`.
fn supply_index(item: u16) -> Option<usize> {
    let index = usize::from(item);
    (index < SUPPLY_COUNT).then_some(index)
}

fn read_u32(raw: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        raw[offset],
        raw[offset + 1],
        raw[offset + 2],
        raw[offset + 3],
    ])
}

fn write_u16(raw: &mut [u8], offset: usize, value: u16) {
    raw[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(raw: &mut [u8], offset: usize, value: u32) {
    raw[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// The carried bytes of a new game: zero except the starting zenie.
fn new_game_carried() -> [u8; STATE_SIZE] {
    let mut carried = [0; STATE_SIZE];
    write_u32(&mut carried, ZENIE_OFFSET, NEW_GAME_ZENIE);
    carried
}

/// One copy in the owned-item list. `owner` is the index of the record that wears it, None for a
/// copy in the pack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwnedItem {
    pub id: u32,
    pub owner: Option<usize>,
}

fn owned_entry(word: u32) -> OwnedItem {
    let nibble = word >> OWNED_OWNER_SHIFT;
    OwnedItem {
        id: word & OWNED_ID_MASK,
        owner: usize::try_from(nibble)
            .ok()
            .and_then(|nibble| nibble.checked_sub(1)),
    }
}

/// The whole game state. See the module comment for what is decoded and what is carried.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GameState {
    /// Byte 0: the current character record index. The save screen calls it the slot's key.
    pub active_record: u8,
    /// Byte 1: header flags (`HEADER_USED`, `HEADER_POINT_SELECT`).
    pub header_flags: u8,
    /// Story flags at `FLAG_OFFSET`.
    pub flags: FlagSet,
    /// Current map: group, area id and selector. Live copy; the save writes it to 0x8A0..0x8A2.
    pub map: MapKey,
    /// Position on the map. Live copy; the save writes it to 0x8A4 and 0x8A6.
    pub position: Position,
    /// The nine character records, in order.
    pub records: Vec<PlayerRecord>,
    /// Play time word at `PLAY_TIME_OFFSET`, signed as the save screen reads it.
    pub play_time: i32,
    /// Every byte of the state object the port does not decode, carried unchanged. The bytes of the
    /// decoded fields are zero here; `to_payload` writes those fields over it.
    carried: [u8; STATE_SIZE],
}

/// Errors from building, reading and writing the game state.
#[derive(Debug)]
pub enum GameStateError {
    /// The save image or slot is shorter than it must be.
    Truncated { needed: usize, actual: usize },
    /// The stored Adler-32 does not match the payload. The original falls back to a fresh state here.
    BadChecksum { stored: u32, computed: u32 },
    /// The state does not hold exactly `RECORD_COUNT` records.
    RecordCount { actual: usize },
    /// A technique list longer than the record can hold.
    TechniqueList { count: usize },
    /// A flag index past the store.
    FlagOutOfRange { index: u16, capacity: usize },
    /// The slot index does not fit the save image.
    Save(SaveError),
    /// A new-game template could not be built.
    Combat(CombatError),
    /// An owned copy is worn by a record index past the nine records.
    OwnerOutOfRange { owner: usize },
    /// Removing a worn copy needs its equip slot from the item table, and the id is not in it.
    ItemNotInTable { item: u32 },
    /// A leader index past the records (accessor 149 writes it into state byte 0).
    LeaderOutOfRange { slot: u8, count: usize },
}

impl Display for GameStateError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated { needed, actual } => {
                write!(formatter, "game state needs {needed} bytes, got {actual}")
            }
            Self::BadChecksum { stored, computed } => write!(
                formatter,
                "slot checksum {stored:#010x} does not match payload {computed:#010x}"
            ),
            Self::RecordCount { actual } => {
                write!(
                    formatter,
                    "game state has {actual} records, needs {RECORD_COUNT}"
                )
            }
            Self::TechniqueList { count } => {
                write!(
                    formatter,
                    "technique list of {count} entries does not fit a record"
                )
            }
            Self::FlagOutOfRange { index, capacity } => {
                write!(formatter, "flag {index} is past the {capacity}-flag store")
            }
            Self::Save(error) => write!(formatter, "{error}"),
            Self::Combat(error) => write!(formatter, "{error}"),
            Self::OwnerOutOfRange { owner } => {
                write!(
                    formatter,
                    "owned copy is worn by record {owner}, past the records"
                )
            }
            Self::ItemNotInTable { item } => {
                write!(formatter, "item {item} is not in the item table")
            }
            Self::LeaderOutOfRange { slot, count } => {
                write!(
                    formatter,
                    "leader {slot} is past the {count} character records"
                )
            }
        }
    }
}

impl Error for GameStateError {}

impl From<SaveError> for GameStateError {
    fn from(error: SaveError) -> Self {
        Self::Save(error)
    }
}

impl From<CombatError> for GameStateError {
    fn from(error: CombatError) -> Self {
        Self::Combat(error)
    }
}

impl GameState {
    /// A new game: nine records from the templates, no flags, the start map, play time 0. Bytes the
    /// port does not decode are zero, as `save_state_init` (0x08004838) leaves them.
    pub fn new_game(tables: &CombatTables) -> Result<Self, GameStateError> {
        let records = (0..RECORD_COUNT)
            .map(|index| PlayerRecord::from_template(tables, index))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            active_record: 0,
            header_flags: 0,
            flags: FlagSet::default(),
            map: NEW_GAME_MAP,
            position: Position::default(),
            records,
            play_time: 0,
            carried: new_game_carried(),
        })
    }

    /// Zenie (money), the word at `ZENIE_OFFSET`. Carried through saves with the other bytes.
    pub fn zenie(&self) -> u32 {
        read_u32(&self.carried, ZENIE_OFFSET)
    }

    pub fn set_zenie(&mut self, zenie: u32) {
        write_u32(&mut self.carried, ZENIE_OFFSET, zenie);
    }

    /// The count of supply `item` (a consumable, ids below `SUPPLY_COUNT`), one byte at
    /// `SUPPLY_OFFSET + item`. None for an id past the supplies.
    pub fn supply_count(&self, item: u16) -> Option<u8> {
        let index = supply_index(item)?;
        Some(self.carried[SUPPLY_OFFSET + index])
    }

    /// Adds `count` to supply `item`, saturating at 255 as the shop's byte store does
    /// (`docs/re/shops.md`, section 5a). Returns the new count, or None for an id past the supplies.
    pub fn add_supplies(&mut self, item: u16, count: u8) -> Option<u8> {
        let index = supply_index(item)?;
        let slot = &mut self.carried[SUPPLY_OFFSET + index];
        *slot = slot.saturating_add(count);
        Some(*slot)
    }

    /// Subtracts one from supply `item`'s byte with wraparound (accessor 130: `ldrb`, `add #0xFF`, `strb`, no
    /// clamp, **confirmed** from the disassembly). Returns the new byte, or None for an id past the supplies.
    pub fn decrement_supply_wrapping(&mut self, item: u16) -> Option<u8> {
        let index = supply_index(item)?;
        let slot = &mut self.carried[SUPPLY_OFFSET + index];
        *slot = slot.wrapping_sub(1);
        Some(*slot)
    }

    /// Takes one copy of supply `item` (the shop's decrement). Returns false, and
    /// changes nothing, when the count is already zero or the id is not a supply.
    pub fn take_supply(&mut self, item: u16) -> bool {
        let Some(index) = supply_index(item) else {
            return false;
        };
        let slot = &mut self.carried[SUPPLY_OFFSET + index];
        if *slot == 0 {
            return false;
        }
        *slot -= 1;
        true
    }

    /// Flag `index` is set. Past the store the flag reads as clear.
    pub fn flag(&self, index: u16) -> bool {
        self.flags.get(index).unwrap_or(false)
    }

    pub fn set_flag(&mut self, index: u16) -> Result<(), GameStateError> {
        self.flags.set(index)
    }

    pub fn clear_flag(&mut self, index: u16) -> Result<(), GameStateError> {
        self.flags.clear(index)
    }

    /// The leader: the index of the character record that leads the party (state byte 0, the
    /// current record index at `0x03001068`). Accessor 149 writes it, and the field draws that
    /// record's character.
    pub fn leader(&self) -> u8 {
        self.active_record
    }

    /// Makes record `slot` the leader (accessor 149, `FUN_08002A44`). Fails when `slot` is past the
    /// records.
    ///
    /// # Errors
    /// Returns [`GameStateError::LeaderOutOfRange`] when `slot` is not one of the records.
    pub fn set_leader(&mut self, slot: u8) -> Result<(), GameStateError> {
        if usize::from(slot) >= self.records.len() {
            return Err(GameStateError::LeaderOutOfRange {
                slot,
                count: self.records.len(),
            });
        }
        self.active_record = slot;
        Ok(())
    }

    /// The leader's character record, None when the leader index is past the records.
    pub fn leader_record(&self) -> Option<&PlayerRecord> {
        self.records.get(usize::from(self.active_record))
    }

    /// The character record at `index` (`0x4F8 + index * 0x68`), None past the records.
    pub fn record(&self, index: usize) -> Option<&PlayerRecord> {
        self.records.get(index)
    }

    /// Record `index` for writing (the script accessors 12 to 15 write the current character's HP and Ki).
    pub fn record_mut(&mut self, index: usize) -> Option<&mut PlayerRecord> {
        self.records.get_mut(index)
    }

    /// The leader's record for writing.
    pub fn leader_record_mut(&mut self) -> Option<&mut PlayerRecord> {
        self.records.get_mut(usize::from(self.active_record))
    }

    /// The character index (`+0x14` of the leader's record) that picks the leader's table entry,
    /// sprite profile, portraits and growth. None when the leader index is past the records.
    pub fn leader_character(&self) -> Option<u8> {
        self.leader_record().map(PlayerRecord::character)
    }

    /// The record flag byte for a character record, for the character flag accessors 151 to 154.
    pub fn record_status_mut(&mut self, index: usize) -> Option<&mut u8> {
        self.records.get_mut(index).map(PlayerRecord::status_mut)
    }

    /// Removes technique `technique` from character record `index` (accessor 165). None when there is
    /// no such record.
    pub fn remove_technique(&mut self, index: usize, technique: u8) -> Option<bool> {
        self.records
            .get_mut(index)
            .map(|record| record.remove_technique(technique))
    }

    /// Replaces the first entry equal to `old_technique` with `new_technique` in character record
    /// `index` (accessor 166, `FUN_08013b12`). None when there is no such record.
    pub fn replace_technique(
        &mut self,
        index: usize,
        old_technique: u8,
        new_technique: u8,
    ) -> Option<bool> {
        self.records
            .get_mut(index)
            .map(|record| record.replace_technique(old_technique, new_technique))
    }

    /// Sets byte `+0x14` (character table index) of character record `index` (accessor 157,
    /// `FUN_08013dd6`). None when there is no such record.
    pub fn set_record_character(&mut self, index: usize, character: u8) -> Option<()> {
        self.records
            .get_mut(index)
            .map(|record| record.set_character(character))
    }

    /// Whether the active character holds item `item` in the slot the item table gives it (accessor
    /// 213, `0x080029D8`). The test compares the whole slot word, so an empty slot matches its own
    /// placeholder id (0 for the body slot). None when the item is not in the table or the active
    /// record index is past the records.
    pub fn item_equipped(&self, items: &ItemTable, item: u16) -> Option<bool> {
        let record = self.records.get(usize::from(self.active_record))?;
        let entry = items.item(item)?;
        let held = record.equipped_item(usize::from(entry.slot))?;
        Some(held == u32::from(item))
    }

    /// Copies in the owned-item list, worn or in the pack. The count word is clamped to
    /// `OWNED_CAPACITY`, so a corrupt count cannot read past the list.
    pub fn owned_count(&self) -> usize {
        usize::try_from(read_u32(&self.carried, OWNED_COUNT_OFFSET))
            .map_or(OWNED_CAPACITY, |count| count.min(OWNED_CAPACITY))
    }

    /// Every copy in the owned-item list, in list order.
    pub fn owned_entries(&self) -> Vec<OwnedItem> {
        (0..self.owned_count())
            .map(|index| owned_entry(read_u32(&self.carried, OWNED_LIST_OFFSET + index * 4)))
            .collect()
    }

    /// The copies of item `id` in the list, in the pack or worn (accessor 146, `FUN_0800441E`).
    pub fn owned_copies(&self, id: u32) -> usize {
        self.owned_entries()
            .iter()
            .filter(|entry| entry.id == id)
            .count()
    }

    /// The list holds at least one copy of item `id`.
    pub fn owns(&self, id: u32) -> bool {
        self.owned_copies(id) > 0
    }

    /// The distinct item ids in the list, in the order they first appear.
    pub fn owned_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = Vec::new();
        for entry in self.owned_entries() {
            if !ids.contains(&entry.id) {
                ids.push(entry.id);
            }
        }
        ids
    }

    /// Adds one copy of item `id` to the pack (accessor 147, `FUN_08004448`). Returns false and
    /// changes nothing when the list is full. The id is not checked against the item table, as the
    /// original does not check it.
    pub fn give_item(&mut self, id: u32) -> bool {
        let count = self.owned_count();
        if count >= OWNED_CAPACITY {
            return false;
        }
        write_u32(
            &mut self.carried,
            OWNED_LIST_OFFSET + count * 4,
            id & OWNED_ID_MASK,
        );
        let next = u32::try_from(count + 1).unwrap_or(0);
        write_u32(&mut self.carried, OWNED_COUNT_OFFSET, next);
        true
    }

    /// Removes one copy of item `id` (accessor 148, `FUN_08004468`). A copy in the pack goes first.
    /// Otherwise the first copy goes, and if a record wears it that record's slot is set back to the
    /// slot's placeholder (`ITEM_SLOT_INIT`). Returns Ok(false) when the list holds no copy. The
    /// table gives the slot of a worn copy, so an id past the table is an error when one is worn.
    pub fn take_item(&mut self, items: &ItemTable, id: u32) -> Result<bool, GameStateError> {
        let entries = self.owned_entries();
        let position = entries
            .iter()
            .position(|entry| entry.id == id && entry.owner.is_none())
            .or_else(|| entries.iter().position(|entry| entry.id == id));
        let Some(index) = position else {
            return Ok(false);
        };
        let Some(&entry) = entries.get(index) else {
            return Ok(false);
        };
        if let Some(owner) = entry.owner {
            let slot = u16::try_from(id)
                .ok()
                .and_then(|item| items.item(item))
                .map(|item| usize::from(item.slot))
                .ok_or(GameStateError::ItemNotInTable { item: id })?;
            let placeholder = *ITEM_SLOT_INIT
                .get(slot)
                .ok_or(GameStateError::ItemNotInTable { item: id })?;
            let record = self
                .records
                .get_mut(owner)
                .ok_or(GameStateError::OwnerOutOfRange { owner })?;
            record.set_equipped_item(slot, placeholder);
        }
        self.remove_owned_at(index, entries.len());
        Ok(true)
    }

    /// Shifts the list down over entry `index` and lowers the count. `count` is the list length.
    fn remove_owned_at(&mut self, index: usize, count: usize) {
        for position in index..count.saturating_sub(1) {
            let next = read_u32(&self.carried, OWNED_LIST_OFFSET + (position + 1) * 4);
            write_u32(&mut self.carried, OWNED_LIST_OFFSET + position * 4, next);
        }
        let next = u32::try_from(count.saturating_sub(1)).unwrap_or(0);
        write_u32(&mut self.carried, OWNED_COUNT_OFFSET, next);
    }

    /// Evaluates a trigger's activation word (`FUN_08004784`). Returns None for a bytecode activation,
    /// which is not evaluated. `FlagTake` clears the flag when it passes, as the original does. Past the
    /// flag store a flag reads as clear.
    pub fn take_activation(&mut self, activation: Activation) -> Option<bool> {
        match activation {
            Activation::Always => Some(true),
            Activation::Never => Some(false),
            Activation::FlagSet(index) => Some(self.flag(index)),
            Activation::FlagClear(index) => Some(!self.flag(index)),
            Activation::FlagTake(index) => {
                if !self.flag(index) {
                    return Some(false);
                }
                self.clear_flag(index).ok().map(|()| true)
            }
            Activation::Script(_) => None,
        }
    }

    /// Runs an activation's raw bytecode on the story flags and returns whether it is active. The
    /// bytecode runs through the script VM with flag accessors 27, 29 and 30 answered from this
    /// store, so it can set flags as it runs. Any other host accessor fails the run.
    ///
    /// The result is the bottom of the value stack, nonzero meaning active. **confirmed** from the
    /// layout the original uses: `FUN_08004784` reads context word 1 after `bytecode_run`, and the
    /// push handler (`bc_op_00`, `0x08003C74`) stores each value at word `count + 1` after it
    /// increments the count at word 0, so word 1 is the first value on the stack, the one nothing
    /// above it covers. An empty stack reads a stale word in the original; the port treats it as
    /// inactive (**inferred**).
    ///
    /// # Errors
    /// Fails when the program leaves the VM's supported opcodes or accessors, or runs past the step
    /// limit.
    pub fn evaluate_script(&mut self, program: &[u8]) -> Result<bool, VmError> {
        let mut host = FlagHost {
            flags: &mut self.flags,
        };
        let execution = script_vm::execute_with_host(
            program,
            ACTIVATION_STEP_LIMIT,
            ACTIVATION_STACK_LIMIT,
            &mut host,
        )?;
        Ok(execution.stack.first().is_some_and(|&value| value != 0))
    }

    /// The 0x8A8-byte state object as it sits in a slot.
    pub fn to_payload(&self) -> Result<[u8; STATE_SIZE], GameStateError> {
        if self.records.len() != RECORD_COUNT {
            return Err(GameStateError::RecordCount {
                actual: self.records.len(),
            });
        }
        let mut out = self.carried;
        out[ACTIVE_RECORD_OFFSET] = self.active_record;
        out[HEADER_FLAGS_OFFSET] = self.header_flags;
        out[FLAG_OFFSET..FLAG_OFFSET + FLAG_BYTES].copy_from_slice(self.flags.as_bytes());
        out[PLAY_TIME_OFFSET..PLAY_TIME_OFFSET + 4].copy_from_slice(&self.play_time.to_le_bytes());
        for (index, record) in self.records.iter().enumerate() {
            let start = RECORDS_OFFSET + index * RECORD_SIZE;
            out[start..start + RECORD_SIZE].copy_from_slice(record.as_bytes());
        }
        out[MAP_OFFSET] = self.map.group;
        out[MAP_OFFSET + 1] = self.map.area_id;
        out[MAP_OFFSET + 2] = self.map.selector;
        out[POSITION_OFFSET..POSITION_OFFSET + 2].copy_from_slice(&self.position.x.to_le_bytes());
        out[POSITION_OFFSET + 2..POSITION_OFFSET + 4]
            .copy_from_slice(&self.position.y.to_le_bytes());
        Ok(out)
    }

    /// Reads a 0x8A8-byte state object. Does not check the checksum.
    pub fn from_payload(payload: &[u8]) -> Result<Self, GameStateError> {
        let payload = payload.get(..STATE_SIZE).ok_or(GameStateError::Truncated {
            needed: STATE_SIZE,
            actual: payload.len(),
        })?;
        let mut carried = [0_u8; STATE_SIZE];
        carried.copy_from_slice(payload);
        carried[ACTIVE_RECORD_OFFSET] = 0;
        carried[HEADER_FLAGS_OFFSET] = 0;
        carried[FLAG_OFFSET..FLAG_OFFSET + FLAG_BYTES].fill(0);
        carried[PLAY_TIME_OFFSET..PLAY_TIME_OFFSET + 4].fill(0);
        carried[RECORDS_OFFSET..STATE_SIZE].fill(0);
        let mut flag_bytes = [0_u8; FLAG_BYTES];
        flag_bytes.copy_from_slice(&payload[FLAG_OFFSET..FLAG_OFFSET + FLAG_BYTES]);
        let records = (0..RECORD_COUNT)
            .map(|index| {
                let start = RECORDS_OFFSET + index * RECORD_SIZE;
                let mut raw = [0_u8; RECORD_SIZE];
                raw.copy_from_slice(&payload[start..start + RECORD_SIZE]);
                PlayerRecord::from_bytes(raw)
            })
            .collect();
        let x = i16::from_le_bytes([payload[POSITION_OFFSET], payload[POSITION_OFFSET + 1]]);
        let y = i16::from_le_bytes([payload[POSITION_OFFSET + 2], payload[POSITION_OFFSET + 3]]);
        let play_time = i32::from_le_bytes([
            payload[PLAY_TIME_OFFSET],
            payload[PLAY_TIME_OFFSET + 1],
            payload[PLAY_TIME_OFFSET + 2],
            payload[PLAY_TIME_OFFSET + 3],
        ]);
        Ok(Self {
            active_record: payload[ACTIVE_RECORD_OFFSET],
            header_flags: payload[HEADER_FLAGS_OFFSET],
            flags: FlagSet::from_bytes(flag_bytes),
            map: MapKey {
                group: payload[MAP_OFFSET],
                area_id: payload[MAP_OFFSET + 1],
                selector: payload[MAP_OFFSET + 2],
            },
            position: Position { x, y },
            records,
            play_time,
            carried,
        })
    }

    /// Writes one slot: the payload, then its Adler-32 (little-endian) at 0x8A8, then zeros up to the
    /// 0x8B0 stride. `slot` must be at least `SLOT_STRIDE` bytes.
    pub fn to_slot(&self, slot: &mut [u8]) -> Result<(), GameStateError> {
        let actual = slot.len();
        let slot = slot
            .get_mut(..SLOT_STRIDE)
            .ok_or(GameStateError::Truncated {
                needed: SLOT_STRIDE,
                actual,
            })?;
        let payload = self.to_payload()?;
        slot[..STATE_SIZE].copy_from_slice(&payload);
        slot[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]
            .copy_from_slice(&adler32(&payload).to_le_bytes());
        slot[CHECKSUM_OFFSET + 4..].fill(0);
        Ok(())
    }

    /// Reads one slot and checks its checksum. A slot that was never written fails the check.
    pub fn from_slot(slot: &[u8]) -> Result<Self, GameStateError> {
        let slot = slot.get(..SLOT_STRIDE).ok_or(GameStateError::Truncated {
            needed: SLOT_STRIDE,
            actual: slot.len(),
        })?;
        let payload = &slot[..STATE_SIZE];
        let stored = read_u32(slot, CHECKSUM_OFFSET);
        let computed = adler32(payload);
        if stored != computed {
            return Err(GameStateError::BadChecksum { stored, computed });
        }
        Self::from_payload(payload)
    }

    /// Writes the state into progress slot `slot` of a save image.
    pub fn save_to(&self, save: &mut [u8], slot: usize) -> Result<(), GameStateError> {
        let offset = save::slot_offset(slot)?;
        let end = offset + SLOT_STRIDE;
        let actual = save.len();
        let target = save.get_mut(offset..end).ok_or(GameStateError::Truncated {
            needed: end,
            actual,
        })?;
        self.to_slot(target)
    }

    /// Reads progress slot `slot`. Returns None when the checksum fails, which the save screen shows as an
    /// empty slot.
    pub fn load_from(save: &[u8], slot: usize) -> Result<Option<Self>, GameStateError> {
        match save::read_slot(save, slot)? {
            Some(payload) => Self::from_payload(&payload).map(Some),
            None => Ok(None),
        }
    }

    /// The save header writer (`FUN_08004962`): sets the used bit, sets or clears the save point bit on
    /// this state, then writes a copy whose play time has `elapsed` added. The original adds its
    /// counter (`0x03000F94`) to the copy only, so the live play time is unchanged. What `elapsed` counts
    /// is open.
    pub fn save_point(
        &mut self,
        save: &mut [u8],
        slot: usize,
        elapsed: i32,
        point_select: bool,
    ) -> Result<(), GameStateError> {
        self.header_flags |= HEADER_USED;
        if point_select {
            self.header_flags |= HEADER_POINT_SELECT;
        } else {
            self.header_flags &= !HEADER_POINT_SELECT;
        }
        let mut copy = self.clone();
        copy.play_time = copy.play_time.wrapping_add(elapsed);
        copy.save_to(save, slot)
    }

    /// Writes the outcome of the save scene (`save_select::SaveSelect::new_save_mode`). A `Save`
    /// outcome runs `SavePoint::commit` for the chosen slot; any other outcome writes nothing.
    pub fn commit_save_menu(
        &mut self,
        save: &mut [u8],
        outcome: SaveSelectOutcome,
        request: SaveRequest,
        frame_counter: i32,
    ) -> Result<Option<SaveReport>, GameStateError> {
        match outcome {
            SaveSelectOutcome::Save { slot } => request
                .save_point(slot)
                .commit(self, save, frame_counter)
                .map(Some),
            SaveSelectOutcome::Stay
            | SaveSelectOutcome::Cancel
            | SaveSelectOutcome::NewGame { .. }
            | SaveSelectOutcome::Continue { .. }
            | SaveSelectOutcome::Back => Ok(None),
        }
    }

    /// `FUN_0800432C`: subtracts the frame counter from the live play time (`play -= counter`). Confirmed
    /// from the decompile; its caller is open. Together with `save_point`'s addition this keeps
    /// `live + counter` equal to the time shown when the game is saved.
    pub fn rebase_play_time(&mut self, counter: i32) {
        self.play_time = self.play_time.wrapping_sub(counter);
    }
}

/// The global frame counter at `0x03000F94` (the word after the scene-stack pointer at `0x03000F90`).
/// `frame_loop` (`0x0803D7FA`) adds 1 once per pass of its loop (confirmed). Its use as play time is
/// confirmed; its unit is open (see `docs/re/save.md`).
pub const FRAME_COUNTER_ADDRESS: u32 = 0x0300_0F94;

/// Modulus the save screen applies to the play time word (`FUN_080530CC`, confirmed).
pub const PLAY_TIME_MODULUS: i32 = 3600;

/// Splits a play time word into the minutes and seconds the save screen shows (`%d:%02d`, with the
/// value reduced modulo 3600 first). The screen divides by 60, as `FUN_08053140` does (confirmed).
pub fn play_time_minutes_seconds(play_time: i32) -> (i32, i32) {
    let shown = play_time % PLAY_TIME_MODULUS;
    (shown / 60, shown % 60)
}

/// A save point the game can trigger: the slot the save writes, the position the save stores (the
/// object's `+0x118`/`+0x11C` words in the original), and the point-select flag (`+0x120`, which sets
/// header bit 3). Slot and flag are read from the caller's object; their sources are open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SavePoint {
    pub slot: usize,
    pub position: Position,
    pub point_select: bool,
}

/// What a save wrote: the play time of the saved copy (live play time plus the frame counter) and the
/// minutes and seconds the save screen shows for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveReport {
    pub slot: usize,
    pub play_time: i32,
    pub minutes: i32,
    pub seconds: i32,
}

impl SavePoint {
    /// Runs the save header writer (`FUN_08004962`) for this save point: stores the position on the
    /// live state, then writes the slot with `frame_counter` added to the copy's play time. The live
    /// state keeps its play time.
    pub fn commit(
        &self,
        state: &mut GameState,
        save: &mut [u8],
        frame_counter: i32,
    ) -> Result<SaveReport, GameStateError> {
        state.position = self.position;
        state.save_point(save, self.slot, frame_counter, self.point_select)?;
        let play_time = state.play_time.wrapping_add(frame_counter);
        let (minutes, seconds) = play_time_minutes_seconds(play_time);
        Ok(SaveReport {
            slot: self.slot,
            play_time,
            minutes,
            seconds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_select::SaveSelect;
    use crate::script_runner::{RunStatus, ScriptEvent, ScriptHost, ScriptRunner};
    use crate::script_vm;

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn tables() -> CombatTables {
        CombatTables::from_json(COMBAT_JSON).expect("combat.json loads")
    }

    fn new_game() -> GameState {
        GameState::new_game(&tables()).expect("new game builds")
    }

    /// A host that holds a `GameState` and answers the flag accessors from it.
    struct GameHost {
        state: GameState,
        events: Vec<ScriptEvent>,
    }

    impl script_vm::ScriptHost for GameHost {
        fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
            match index {
                27 => {
                    let Some(&flag) = stack.last() else {
                        return false;
                    };
                    match self.state.flags.apply(27, flag) {
                        Some(value) => {
                            stack.pop();
                            stack.push(value);
                            true
                        }
                        None => false,
                    }
                }
                29 | 30 => {
                    let Some(flag) = stack.pop() else {
                        return false;
                    };
                    self.state.flags.apply(index, flag).is_some()
                }
                _ => false,
            }
        }

        fn write_accessor(&mut self, _index: u8, _value: i32) -> bool {
            false
        }
    }

    impl ScriptHost for GameHost {
        fn emit(&mut self, event: ScriptEvent) {
            self.events.push(event);
        }

        fn unknown(&mut self, _accessor: u8, _args: &[i32], pushes: usize) -> Vec<i32> {
            vec![0; pushes]
        }

        fn set_active_character(&mut self, slot: i32) -> bool {
            match u8::try_from(slot) {
                Ok(slot) => {
                    self.state.active_record = slot;
                    true
                }
                Err(_) => false,
            }
        }

        fn character_flags(&mut self, record: i32) -> Option<&mut u8> {
            usize::try_from(record)
                .ok()
                .and_then(|index| self.state.record_status_mut(index))
        }

        fn game_flags(&mut self) -> Option<&mut FlagSet> {
            Some(&mut self.state.flags)
        }
    }

    #[test]
    fn the_leader_is_the_record_index_and_follows_set_leader() {
        let mut state = new_game();
        assert_eq!(state.leader(), 0);
        assert_eq!(
            state.leader_character(),
            Some(2),
            "Goku is record 0's character"
        );
        state.set_leader(4).expect("record 4 exists");
        assert_eq!(state.leader(), 4);
        assert_eq!(state.leader_character(), Some(26));
        assert!(state.set_leader(9).is_err(), "there are nine records");
        assert_eq!(state.leader(), 4, "a rejected leader leaves the old one");
    }

    #[test]
    fn the_technique_cursor_is_per_record() {
        let mut state = new_game();
        state.set_leader(1).expect("record 1 exists");
        state
            .leader_record_mut()
            .expect("leader record")
            .set_technique_cursor(2);
        assert_eq!(state.records[1].technique_cursor(), 2);
        assert_eq!(state.records[0].technique_cursor(), 0);
    }

    #[test]
    fn new_game_has_nine_records_from_the_templates() {
        let tables = tables();
        let state = GameState::new_game(&tables).expect("new game builds");
        assert_eq!(state.records.len(), RECORD_COUNT);
        for (index, record) in state.records.iter().enumerate() {
            let expected = tables.new_game_record(index).expect("template exists");
            assert_eq!(record.stats(), expected, "record {index} stats");
            let template = tables.template(index).expect("template exists");
            assert_eq!(record.character(), template.character);
            assert_eq!(record.techniques(), template.technique_list.as_slice());
            assert_eq!(record.status(), STATUS_NEW_RECORD);
        }
        assert_eq!(state.active_record, 0);
        assert_eq!(state.play_time, 0);
        assert_eq!(state.flags, FlagSet::default());
    }

    fn item_table() -> ItemTable {
        ItemTable::parse(include_str!("../../../assets/content/items.json"))
            .expect("items.json loads")
    }

    #[test]
    fn equipped_items_follow_the_item_table_slot_and_round_trip_through_a_slot() {
        let items = item_table();
        let mut state = new_game();
        assert_eq!(state.item_equipped(&items, 0), Some(true));
        assert_eq!(state.item_equipped(&items, 5), Some(false));
        assert_eq!(state.item_equipped(&items, 44), Some(true));
        assert_eq!(state.item_equipped(&items, 9999), None);

        let active = usize::from(state.active_record);
        assert!(state.records[active].set_equipped_item(0, 5));
        assert_eq!(state.item_equipped(&items, 5), Some(true));
        assert_eq!(state.item_equipped(&items, 0), Some(false));
        assert!(!state.records[active].set_equipped_item(4, 5));

        let mut slot = vec![0_u8; SLOT_STRIDE];
        state.to_slot(&mut slot).expect("slot is big enough");
        let loaded = GameState::from_slot(&slot).expect("checksum holds");
        assert_eq!(loaded.records[active].equipped_item(0), Some(5));
        assert_eq!(loaded.item_equipped(&items, 5), Some(true));

        let mut cleared = loaded;
        assert!(cleared.records[active].set_equipped_item(0, 0));
        assert_eq!(cleared.item_equipped(&items, 0), Some(true));
        assert_eq!(cleared.item_equipped(&items, 5), Some(false));
    }

    #[test]
    fn new_game_round_trips_through_a_slot() {
        let state = new_game();
        let mut slot = vec![0xEE_u8; SLOT_STRIDE];
        state.to_slot(&mut slot).expect("slot is big enough");
        assert_eq!(
            &slot[STATE_SIZE + 4..],
            &[0_u8; SLOT_STRIDE - STATE_SIZE - 4][..]
        );
        let loaded = GameState::from_slot(&slot).expect("checksum holds");
        assert_eq!(loaded, state);
    }

    #[test]
    fn decoded_fields_sit_at_the_documented_offsets() {
        let mut state = new_game();
        state.active_record = 3;
        state.header_flags = 0x09;
        state.play_time = 3725;
        state.map = MapKey {
            group: 7,
            area_id: 42,
            selector: 2,
        };
        state.position = Position { x: -5, y: 300 };
        state.set_flag(293).expect("293 is in the store");
        let payload = state.to_payload().expect("payload builds");
        assert_eq!(payload[0], 3);
        assert_eq!(payload[1], 0x09);
        assert_eq!(&payload[0x4D0..0x4D4], &3725_i32.to_le_bytes());
        assert_eq!(&payload[0x8A0..0x8A3], &[7, 42, 2]);
        assert_eq!(&payload[0x8A4..0x8A6], &(-5_i16).to_le_bytes());
        assert_eq!(&payload[0x8A6..0x8A8], &300_i16.to_le_bytes());
        assert_eq!(payload[FLAG_OFFSET + 293 / 8], 1 << (293 % 8));
        assert_eq!(payload[RECORDS_OFFSET + 0x14], state.records[0].character());
        assert_eq!(
            payload[RECORDS_OFFSET + RECORD_SIZE],
            state.records[1].status()
        );
    }

    #[test]
    fn slot_checksum_is_adler32_of_the_payload() {
        let state = new_game();
        let mut slot = vec![0_u8; SLOT_STRIDE];
        state.to_slot(&mut slot).expect("slot is big enough");
        let payload = state.to_payload().expect("payload builds");
        assert_eq!(
            &slot[STATE_SIZE..STATE_SIZE + 4],
            &adler32(&payload).to_le_bytes()
        );
    }

    #[test]
    fn a_slot_that_was_never_written_fails_the_checksum() {
        let slot = vec![0_u8; SLOT_STRIDE];
        assert!(matches!(
            GameState::from_slot(&slot),
            Err(GameStateError::BadChecksum { .. })
        ));
        let mut corrupt = vec![0_u8; SLOT_STRIDE];
        new_game()
            .to_slot(&mut corrupt)
            .expect("slot is big enough");
        corrupt[0x20] ^= 0xFF;
        assert!(matches!(
            GameState::from_slot(&corrupt),
            Err(GameStateError::BadChecksum { .. })
        ));
    }

    #[test]
    fn carried_bytes_survive_a_round_trip() {
        let mut slot = vec![0_u8; SLOT_STRIDE];
        let mut state = new_game();
        state.carried[0x100] = 0xA5;
        state.carried[0x200] = 0x5A;
        state.to_slot(&mut slot).expect("slot is big enough");
        let loaded = GameState::from_slot(&slot).expect("checksum holds");
        assert_eq!(loaded.carried[0x100], 0xA5);
        assert_eq!(loaded.carried[0x200], 0x5A);
    }

    #[test]
    fn flags_set_clear_and_test() {
        let mut state = new_game();
        assert!(!state.flag(0));
        state.set_flag(0).expect("flag 0 exists");
        assert!(state.flag(0));
        assert_eq!(state.flags.as_bytes()[0], 1);
        state.set_flag(293).expect("flag 293 exists");
        assert!(state.flag(293));
        assert_eq!(state.flags.as_bytes()[36], 1 << 5);
        assert!(!state.flag(292));
        state.clear_flag(0).expect("flag 0 exists");
        assert!(!state.flag(0));
        assert!(state.flag(293));
    }

    #[test]
    fn flags_past_the_store_are_an_error_and_read_clear() {
        let mut state = new_game();
        let past = u16::try_from(FlagSet::capacity()).expect("capacity fits u16");
        assert!(matches!(
            state.set_flag(past),
            Err(GameStateError::FlagOutOfRange { .. })
        ));
        assert!(matches!(
            state.clear_flag(past),
            Err(GameStateError::FlagOutOfRange { .. })
        ));
        assert!(!state.flag(past));
        assert_eq!(state.flags.apply(29, i32::from(past)), None);
        assert_eq!(state.flags.apply(29, -1), None);
    }

    #[test]
    fn activations_follow_the_original_test() {
        let mut state = new_game();
        assert_eq!(state.take_activation(Activation::Always), Some(true));
        assert_eq!(state.take_activation(Activation::Never), Some(false));
        assert_eq!(state.take_activation(Activation::Script(0x0004_0000)), None);
        assert_eq!(state.take_activation(Activation::FlagSet(9)), Some(false));
        assert_eq!(state.take_activation(Activation::FlagClear(9)), Some(true));
        state.set_flag(9).expect("flag exists");
        assert_eq!(state.take_activation(Activation::FlagSet(9)), Some(true));
        assert_eq!(state.take_activation(Activation::FlagClear(9)), Some(false));
        assert_eq!(state.take_activation(Activation::FlagTake(9)), Some(true));
        assert!(!state.flag(9));
        assert_eq!(state.take_activation(Activation::FlagTake(9)), Some(false));
    }

    #[test]
    fn activation_words_decode_and_evaluate() {
        let mut state = new_game();
        state.set_flag(0x52).expect("flag exists");
        let set = Activation::from_word(0x0001_0052);
        let take = Activation::from_word(0x0003_0052);
        assert_eq!(state.take_activation(set), Some(true));
        assert_eq!(state.take_activation(take), Some(true));
        assert_eq!(state.take_activation(take), Some(false));
    }

    #[test]
    fn activation_bytecode_reads_and_sets_the_flags() {
        let mut state = new_game();
        // push 9; accessor 27 (test); end.
        let test_flag = [0x00, 9, 0x02, 27, 0x11];
        assert_eq!(state.evaluate_script(&test_flag), Ok(false));
        state.set_flag(9).expect("flag exists");
        assert_eq!(state.evaluate_script(&test_flag), Ok(true));
        // push 9; accessor 30 (clear); push 1; end: 30 pushes nothing, so the result is the pushed 1.
        let clear_then_true = [0x00, 9, 0x02, 30, 0x00, 1, 0x11];
        assert_eq!(state.evaluate_script(&clear_then_true), Ok(true));
        assert!(!state.flag(9), "accessor 30 cleared the flag");
        // push 9; accessor 29 (set); end: 29 pushes nothing, so the stack is empty and inactive.
        let set_only = [0x00, 9, 0x02, 29, 0x11];
        assert_eq!(state.evaluate_script(&set_only), Ok(false));
        assert!(state.flag(9), "accessor 29 set the flag");
        // An empty stack is inactive; an accessor the store does not answer fails the run.
        assert_eq!(state.evaluate_script(&[0x11]), Ok(false));
        // The result is the bottom of the stack (word 1 of the original context), not the top:
        // push 1; push 0; end is active, push 0; push 1; end is inactive.
        assert_eq!(state.evaluate_script(&[0x00, 1, 0x00, 0, 0x11]), Ok(true));
        assert_eq!(state.evaluate_script(&[0x00, 0, 0x00, 1, 0x11]), Ok(false));
        assert!(state.evaluate_script(&[0x00, 9, 0x02, 5, 0x11]).is_err());
    }

    #[test]
    fn activations_read_the_state_without_side_effects() {
        let mut state = new_game();
        state.set_flag(0x52).expect("flag exists");
        assert_eq!(Activation::FlagTake(0x52).is_active(&state), Some(true));
        assert!(state.flag(0x52), "is_active does not clear a take flag");
        assert_eq!(Activation::FlagClear(0x52).is_active(&state), Some(false));
        assert_eq!(Activation::Script(0x0807_0000).is_active(&state), None);
    }

    #[test]
    fn save_select_accepts_a_slot_written_by_the_port() {
        let mut state = new_game();
        state.play_time = 0;
        let mut save = vec![0_u8; crate::save::SAVE_SIZE];
        state
            .save_point(&mut save, 1, 125, true)
            .expect("slot 1 is in the save image");
        let screen = SaveSelect::new(&save).expect("save image reads");
        let slot = screen.slot(1).expect("slot 1 exists");
        assert!(slot.used());
        assert_eq!(slot.play_time(), 125);
        assert_eq!(slot.key(), 0);
        assert!(!screen.slot(0).expect("slot 0 exists").used());
        let loaded = GameState::load_from(&save, 1)
            .expect("slot reads")
            .expect("checksum holds");
        assert_eq!(
            loaded.records[0].stats().exp,
            tables().xp_for_level(60).expect("level 60 is in the table")
        );
        assert_eq!(tables().level_from_xp(loaded.records[0].stats().exp), 60);
    }

    #[test]
    fn save_point_accumulates_play_time_on_the_copy_only() {
        let mut state = new_game();
        let mut save = vec![0_u8; crate::save::SAVE_SIZE];
        state
            .save_point(&mut save, 0, 100, false)
            .expect("slot 0 is in the save image");
        assert_eq!(state.play_time, 0);
        assert_eq!(state.header_flags, HEADER_USED);
        let loaded = GameState::load_from(&save, 0)
            .expect("slot reads")
            .expect("checksum holds");
        assert_eq!(loaded.play_time, 100);
        assert_eq!(loaded.header_flags, HEADER_USED);
    }

    #[test]
    fn rebase_then_save_point_writes_the_time_elapsed_since_the_rebase() {
        let mut state = new_game();
        state.play_time = 900;
        state.rebase_play_time(500);
        assert_eq!(state.play_time, 400);
        let mut save = vec![0_u8; crate::save::SAVE_SIZE];
        let point = SavePoint {
            slot: 2,
            position: Position { x: 80, y: 192 },
            point_select: false,
        };
        let report = point
            .commit(&mut state, &mut save, 625)
            .expect("slot 2 is in the save image");
        assert_eq!(state.play_time, 400);
        assert_eq!(state.position, Position { x: 80, y: 192 });
        assert_eq!(report.play_time, 1025);
        assert_eq!((report.minutes, report.seconds), (17, 5));
        let loaded = GameState::load_from(&save, 2)
            .expect("slot reads")
            .expect("checksum holds");
        assert_eq!(loaded.play_time, 1025);
        assert_eq!(loaded.position, Position { x: 80, y: 192 });
    }

    #[test]
    fn save_point_flow_is_shown_as_a_used_slot_with_its_play_time_and_level() {
        let mut state = new_game();
        state.play_time = 0;
        state.rebase_play_time(1000);
        let mut save = vec![0_u8; crate::save::SAVE_SIZE];
        let point = SavePoint {
            slot: 1,
            position: Position { x: 0, y: 0 },
            point_select: true,
        };
        let report = point
            .commit(&mut state, &mut save, 1125)
            .expect("slot 1 is in the save image");
        assert_eq!(report.play_time, 125);
        assert_eq!((report.minutes, report.seconds), (2, 5));
        let screen = SaveSelect::new(&save).expect("save image reads");
        let slot = screen.slot(1).expect("slot 1 exists");
        assert!(slot.used());
        assert_eq!(slot.play_time(), 125);
        assert_eq!(slot.key(), 0);
        let loaded = GameState::load_from(&save, 1)
            .expect("slot reads")
            .expect("checksum holds");
        assert_eq!(
            loaded.header_flags & HEADER_POINT_SELECT,
            HEADER_POINT_SELECT
        );
        assert_eq!(tables().level_from_xp(loaded.records[0].stats().exp), 60);
    }

    #[test]
    fn removing_a_technique_shifts_the_list_and_skips_the_entry_that_moves_in() {
        let mut record = PlayerRecord::from_bytes([0; RECORD_SIZE]);
        record.set_techniques(&[7, 9, 9, 11]).expect("list fits");
        record.raw[RECORD_TECHNIQUE_PAIRS..RECORD_TECHNIQUE_PAIRS + 8]
            .copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(record.remove_technique(9));
        // The second 9 moves into slot 1 after the removal, and the walk has passed that slot.
        assert_eq!(record.techniques(), &[7, 9, 11]);
        assert_eq!(
            &record.raw[RECORD_TECHNIQUE_PAIRS..RECORD_TECHNIQUE_PAIRS + 6],
            &[1, 2, 5, 6, 7, 8]
        );
        assert!(!record.remove_technique(42));
        assert_eq!(record.techniques(), &[7, 9, 11]);
    }

    #[test]
    fn removing_a_technique_from_a_missing_record_is_none() {
        let mut state = new_game();
        assert_eq!(state.remove_technique(0, 255), Some(false));
        assert_eq!(state.remove_technique(RECORD_COUNT, 7), None);
    }

    #[test]
    fn play_time_splits_into_minutes_and_seconds_modulo_3600() {
        assert_eq!(play_time_minutes_seconds(0), (0, 0));
        assert_eq!(play_time_minutes_seconds(125), (2, 5));
        assert_eq!(play_time_minutes_seconds(3599), (59, 59));
        assert_eq!(play_time_minutes_seconds(3600), (0, 0));
        assert_eq!(play_time_minutes_seconds(3661), (1, 1));
        assert_eq!(FRAME_COUNTER_ADDRESS, 0x0300_0F94);
    }

    #[test]
    fn continue_restores_the_map_position_flags_and_records() {
        let mut state = new_game();
        state.map = MapKey {
            group: 1,
            area_id: 2,
            selector: 3,
        };
        state.position = Position { x: 96, y: 128 };
        state.active_record = 4;
        state.set_flag(293).expect("flag exists");
        state.records[2]
            .set_techniques(&[7, 9, 11])
            .expect("list fits");
        let mut save = vec![0_u8; crate::save::SAVE_SIZE];
        state
            .save_to(&mut save, 2)
            .expect("slot 2 is in the save image");
        let loaded = GameState::load_from(&save, 2)
            .expect("slot reads")
            .expect("checksum holds");
        assert_eq!(loaded.map, state.map);
        assert_eq!(loaded.position, state.position);
        assert_eq!(loaded.active_record, 4);
        assert!(loaded.flag(293));
        assert_eq!(loaded.records[2].techniques(), &[7, 9, 11]);
        assert_eq!(loaded, state);
    }

    #[test]
    fn script_flag_accessors_read_and_write_the_game_state() {
        let mut host = GameHost {
            state: new_game(),
            events: Vec::new(),
        };
        let mut stack = vec![5];
        assert!(script_vm::ScriptHost::read_accessor(
            &mut host, 29, &mut stack
        ));
        assert!(stack.is_empty());
        assert!(host.state.flag(5));
        let mut stack = vec![5];
        assert!(script_vm::ScriptHost::read_accessor(
            &mut host, 27, &mut stack
        ));
        assert_eq!(stack, vec![1]);
        let mut stack = vec![5];
        assert!(script_vm::ScriptHost::read_accessor(
            &mut host, 30, &mut stack
        ));
        assert!(!host.state.flag(5));
    }

    #[test]
    fn script_mask_accessors_use_the_game_state_flags() {
        // Push base 3, count 4, mask 5; accessor 187 (0xBB) sets 3 and 5, clears 4 and 6 by the mask.
        // Then push base 3, count 4; accessor 186 (0xBA) returns the mask 5.
        let program = [
            0x00, 3, 0x00, 4, 0x00, 5, 0x02, 0xbb, 0x00, 3, 0x00, 4, 0x02, 0xba, 0x11,
        ];
        let mut runner = ScriptRunner::new(&program);
        let mut host = GameHost {
            state: new_game(),
            events: Vec::new(),
        };
        host.state.set_flag(4).expect("flag exists");
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(runner.execution().stack, vec![5]);
        assert!(host.state.flag(3));
        assert!(!host.state.flag(4));
        assert!(host.state.flag(5));
        assert!(!host.state.flag(6));
        assert_eq!(host.state.flags.as_bytes()[0], 0b0010_1000);
        assert!(host.events.is_empty());
    }

    #[test]
    fn character_flag_accessors_write_the_record_status_byte() {
        let program = [0x00, 2, 0x02, 0x97, 0x00, 2, 0x02, 0x99, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = GameHost {
            state: new_game(),
            events: Vec::new(),
        };
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(host.state.records[2].status(), STATUS_NEW_RECORD | 0b11);
    }
}

#[cfg(test)]
mod save_menu_tests {
    use super::*;
    use crate::combat::CombatTables;
    use crate::input::{GameButton, GameInput};
    use crate::save_select::{SaveSelect, SaveSelectOutcome};

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn press(screen: &mut SaveSelect, save: &mut [u8], button: GameButton) -> SaveSelectOutcome {
        screen
            .step(&GameInput::from_current_bits(button.mask()), save)
            .unwrap_or_else(|error| panic!("step failed: {error}"))
            .outcome
    }

    #[test]
    fn save_mode_writes_the_game_to_the_chosen_slot_and_select_mode_shows_it_used() {
        let tables = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let mut state = GameState::new_game(&tables).expect("new game builds");
        state.play_time = 0;
        state.rebase_play_time(1000);
        let mut save = vec![0_u8; crate::save::SAVE_SIZE];
        let request = SaveRequest {
            position: Position { x: 96, y: 40 },
            point_select: false,
        };
        let mut screen =
            SaveSelect::new_save_mode(&save, 0, request).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(screen.cursor(), 0);
        assert_eq!(
            press(&mut screen, &mut save, GameButton::Down),
            SaveSelectOutcome::Stay
        );
        assert_eq!(
            press(&mut screen, &mut save, GameButton::A),
            SaveSelectOutcome::Stay
        );
        assert_eq!(screen.confirming_save(), Some(1));
        let outcome = press(&mut screen, &mut save, GameButton::A);
        assert_eq!(outcome, SaveSelectOutcome::Save { slot: 1 });

        let report = state
            .commit_save_menu(&mut save, outcome, request, 1125)
            .unwrap_or_else(|error| panic!("{error}"))
            .expect("a save outcome writes");
        assert_eq!(report.slot, 1);
        assert_eq!((report.minutes, report.seconds), (2, 5));

        let select = SaveSelect::new(&save).unwrap_or_else(|error| panic!("{error}"));
        let slot = select.slot(1).expect("slot 1 exists");
        assert!(slot.used());
        assert_eq!(slot.play_time(), 125);
        assert!(!select.slot(0).expect("slot 0 exists").used());
        let loaded = GameState::load_from(&save, 1)
            .unwrap_or_else(|error| panic!("{error}"))
            .expect("checksum holds");
        assert_eq!(loaded.position, Position { x: 96, y: 40 });
    }

    #[test]
    fn cancel_and_no_confirm_write_nothing() {
        let tables = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let mut state = GameState::new_game(&tables).expect("new game builds");
        let mut save = vec![0_u8; crate::save::SAVE_SIZE];
        let before = save.clone();
        let request = SaveRequest {
            position: Position::default(),
            point_select: true,
        };
        let mut screen =
            SaveSelect::new_save_mode(&save, 2, request).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(screen.cursor(), 2);
        press(&mut screen, &mut save, GameButton::A);
        assert_eq!(
            press(&mut screen, &mut save, GameButton::B),
            SaveSelectOutcome::Stay
        );
        assert_eq!(screen.confirming_save(), None);
        let outcome = press(&mut screen, &mut save, GameButton::B);
        assert_eq!(outcome, SaveSelectOutcome::Cancel);
        assert_eq!(
            state
                .commit_save_menu(&mut save, outcome, request, 0)
                .unwrap_or_else(|error| panic!("{error}")),
            None
        );
        assert_eq!(save, before);
    }

    #[test]
    fn zenie_starts_at_100_and_round_trips_through_a_slot() {
        let tables = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let mut state = GameState::new_game(&tables).expect("new game builds");
        assert_eq!(state.zenie(), NEW_GAME_ZENIE);
        state.set_zenie(4321);
        let mut save = vec![0; crate::save::SAVE_SIZE];
        state.save_to(&mut save, 0).expect("slot 0 is written");
        let loaded = GameState::load_from(&save, 0)
            .expect("slot 0 reads")
            .expect("slot 0 holds a game");
        assert_eq!(loaded.zenie(), 4321);
    }
}

#[cfg(test)]
mod owned_item_tests {
    use super::*;
    use crate::combat::CombatTables;
    use crate::save::SAVE_SIZE;
    use crate::script_runner::{RunStatus, ScriptEvent, ScriptHost, ScriptRunner};
    use crate::script_vm;

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");
    const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");

    fn new_game() -> GameState {
        let tables = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        GameState::new_game(&tables).expect("new game builds")
    }

    fn items() -> ItemTable {
        ItemTable::parse(ITEMS_JSON).expect("items.json loads")
    }

    /// A host that holds the state and the item table. Accessor 16 is the zenie word.
    struct OwnedHost {
        state: GameState,
        items: ItemTable,
        unknown: Vec<u8>,
    }

    impl script_vm::ScriptHost for OwnedHost {
        fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
            match index {
                16 => {
                    let zenie =
                        i32::try_from(self.state.zenie()).expect("zenie fits a script word");
                    stack.push(zenie);
                    true
                }
                _ => false,
            }
        }

        fn write_accessor(&mut self, index: u8, value: i32) -> bool {
            match index {
                16 => {
                    let zenie = u32::try_from(value.max(0)).expect("clamped value fits");
                    self.state.set_zenie(zenie);
                    true
                }
                _ => false,
            }
        }
    }

    impl ScriptHost for OwnedHost {
        fn emit(&mut self, _event: ScriptEvent) {}

        fn unknown(&mut self, accessor: u8, _args: &[i32], pushes: usize) -> Vec<i32> {
            self.unknown.push(accessor);
            vec![0; pushes]
        }

        fn set_active_character(&mut self, _slot: i32) -> bool {
            false
        }

        fn character_flags(&mut self, _record: i32) -> Option<&mut u8> {
            None
        }

        fn owned_copies(&mut self, item: i32) -> Option<i32> {
            let id = u32::try_from(item).ok()?;
            i32::try_from(self.state.owned_copies(id)).ok()
        }

        fn give_item(&mut self, item: i32) -> Option<bool> {
            let id = u32::try_from(item).ok()?;
            Some(self.state.give_item(id))
        }

        fn take_item(&mut self, item: i32) -> Option<bool> {
            let id = u32::try_from(item).ok()?;
            self.state.take_item(&self.items, id).ok()
        }
    }

    #[test]
    fn a_new_game_has_an_empty_owned_list_and_zenie_100() {
        let state = new_game();
        assert_eq!(state.owned_count(), 0);
        assert!(state.owned_entries().is_empty());
        assert!(!state.owns(1));
        assert_eq!(state.zenie(), NEW_GAME_ZENIE);
    }

    #[test]
    fn give_and_take_round_trip_through_a_save_slot() {
        let items = items();
        let mut state = new_game();
        assert!(state.give_item(1));
        assert!(state.give_item(5));
        assert!(state.give_item(5));
        assert_eq!(state.owned_count(), 3);
        assert_eq!(state.owned_copies(5), 2);
        assert_eq!(state.owned_ids(), vec![1, 5]);

        let mut save = vec![0; SAVE_SIZE];
        state.save_to(&mut save, 1).expect("slot 1 is written");
        let mut loaded = GameState::load_from(&save, 1)
            .expect("slot 1 reads")
            .expect("slot 1 holds a game");
        assert_eq!(loaded.owned_entries(), state.owned_entries());

        assert!(loaded.take_item(&items, 5).expect("take succeeds"));
        assert_eq!(loaded.owned_copies(5), 1);
        assert!(loaded.take_item(&items, 5).expect("take succeeds"));
        assert!(
            !loaded
                .take_item(&items, 5)
                .expect("take of a missing copy succeeds")
        );
        assert_eq!(loaded.owned_ids(), vec![1]);

        let mut again = vec![0; SAVE_SIZE];
        loaded.save_to(&mut again, 1).expect("slot 1 is written");
        let reloaded = GameState::load_from(&again, 1)
            .expect("slot 1 reads")
            .expect("slot 1 holds a game");
        assert_eq!(reloaded.owned_entries(), loaded.owned_entries());
        assert_eq!(reloaded.owned_count(), 1);
    }

    #[test]
    fn the_list_sits_at_0xe4_in_the_payload() {
        let mut state = new_game();
        assert!(state.give_item(7));
        let payload = state.to_payload().expect("payload builds");
        assert_eq!(&payload[0xE4..0xE8], &[1, 0, 0, 0]);
        assert_eq!(&payload[0xE8..0xEC], &[7, 0, 0, 0]);
    }

    #[test]
    fn taking_a_worn_copy_puts_the_slot_placeholder_back() {
        let items = items();
        let mut state = new_game();
        assert_eq!(items.item(1).map(|item| item.slot), Some(0));
        state.records[0].set_equipped_item(0, 1);
        write_u32(
            &mut state.carried,
            OWNED_LIST_OFFSET,
            1 | (1 << OWNED_OWNER_SHIFT),
        );
        write_u32(&mut state.carried, OWNED_COUNT_OFFSET, 1);
        assert_eq!(
            state.owned_entries(),
            vec![OwnedItem {
                id: 1,
                owner: Some(0)
            }]
        );
        assert!(state.take_item(&items, 1).expect("take succeeds"));
        assert_eq!(state.records[0].equipped_item(0), Some(ITEM_SLOT_INIT[0]));
        assert_eq!(state.owned_count(), 0);
    }

    #[test]
    fn a_copy_worn_by_a_missing_record_or_missing_from_the_table_changes_nothing() {
        let items = items();
        let mut state = new_game();
        write_u32(
            &mut state.carried,
            OWNED_LIST_OFFSET,
            1 | (10 << OWNED_OWNER_SHIFT),
        );
        write_u32(&mut state.carried, OWNED_COUNT_OFFSET, 1);
        let before = state.clone();
        assert!(matches!(
            state.take_item(&items, 1),
            Err(GameStateError::OwnerOutOfRange { owner: 9 })
        ));
        assert_eq!(state, before);

        write_u32(
            &mut state.carried,
            OWNED_LIST_OFFSET,
            0x0FFF_0000 | (1 << OWNED_OWNER_SHIFT),
        );
        assert!(matches!(
            state.take_item(&items, 0x0FFF_0000),
            Err(GameStateError::ItemNotInTable { item: 0x0FFF_0000 })
        ));
        assert_eq!(state.owned_count(), 1);
    }

    #[test]
    fn a_pack_copy_goes_before_a_worn_copy_of_the_same_id() {
        let items = items();
        let mut state = new_game();
        state.records[0].set_equipped_item(0, 1);
        write_u32(
            &mut state.carried,
            OWNED_LIST_OFFSET,
            1 | (1 << OWNED_OWNER_SHIFT),
        );
        write_u32(&mut state.carried, OWNED_COUNT_OFFSET, 1);
        assert!(state.give_item(1));
        assert!(state.take_item(&items, 1).expect("take succeeds"));
        assert_eq!(
            state.owned_entries(),
            vec![OwnedItem {
                id: 1,
                owner: Some(0)
            }]
        );
        assert_eq!(state.records[0].equipped_item(0), Some(1));
    }

    #[test]
    fn give_refuses_the_251st_copy() {
        let mut state = new_game();
        for _ in 0..OWNED_CAPACITY {
            assert!(state.give_item(1));
        }
        assert!(!state.give_item(1));
        assert_eq!(state.owned_count(), OWNED_CAPACITY);
    }

    #[test]
    fn zenie_round_trips_through_a_slot_as_the_word_at_0x4f4() {
        let mut state = new_game();
        state.set_zenie(4321);
        let payload = state.to_payload().expect("payload builds");
        assert_eq!(&payload[0x4F4..0x4F8], &4321_u32.to_le_bytes());
    }

    #[test]
    fn accessors_146_147_148_and_zenie_16_act_on_the_list() {
        // Give 7 twice, read its count (146) into zenie (write 16), then take one copy (148).
        let program = [
            0x00, 7, 0x02, 0x93, 0x00, 7, 0x02, 0x93, 0x00, 7, 0x02, 0x92, 0x03, 16, 0x00, 7, 0x02,
            0x94, 0x11,
        ];
        let mut runner = ScriptRunner::new(&program);
        let mut host = OwnedHost {
            state: new_game(),
            items: items(),
            unknown: Vec::new(),
        };
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert!(host.unknown.is_empty());
        assert_eq!(host.state.zenie(), 2);
        assert_eq!(host.state.owned_copies(7), 1);
    }

    #[test]
    fn an_item_past_the_table_is_sent_to_unknown_when_worn() {
        // Accessor 148 with a copy worn by record 9 (past the nine records) cannot be taken.
        let mut state = new_game();
        write_u32(
            &mut state.carried,
            OWNED_LIST_OFFSET,
            1 | (10 << OWNED_OWNER_SHIFT),
        );
        write_u32(&mut state.carried, OWNED_COUNT_OFFSET, 1);
        let program = [0x00, 1, 0x02, 0x94, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = OwnedHost {
            state,
            items: items(),
            unknown: Vec::new(),
        };
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(host.unknown, vec![0x94]);
        assert_eq!(host.state.owned_count(), 1);
    }
}

#[cfg(test)]
mod supply_tests {
    use super::*;
    use crate::combat::CombatTables;

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn new_game() -> GameState {
        let tables = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        GameState::new_game(&tables).expect("new game builds")
    }

    #[test]
    fn supply_counts_are_bytes_that_add_and_saturate() {
        let mut state = new_game();
        assert_eq!(state.supply_count(0), Some(0));
        assert_eq!(state.add_supplies(0, 3), Some(3));
        assert_eq!(state.add_supplies(0, 250), Some(253));
        assert_eq!(
            state.add_supplies(0, 10),
            Some(255),
            "the byte saturates at 255"
        );
        assert_eq!(
            state.supply_count(1),
            Some(0),
            "other supplies are untouched"
        );
    }

    #[test]
    fn supply_counts_sit_before_the_flag_store_and_past_the_supplies_are_refused() {
        let mut state = new_game();
        state.add_supplies(0x52, 1);
        assert_eq!(state.supply_count(0x53), None);
        assert_eq!(state.add_supplies(0x53, 1), None);
        assert_eq!(state.carried[SUPPLY_OFFSET + 0x52], 1);
        assert_eq!(
            state.carried[FLAG_OFFSET], 0,
            "the flag store starts after the supplies"
        );
    }

    #[test]
    fn supply_counts_survive_a_slot_round_trip() {
        let mut state = new_game();
        state.add_supplies(7, 4);
        let mut slot = vec![0; SLOT_STRIDE];
        state.to_slot(&mut slot).expect("the state serialises");
        let loaded = GameState::from_slot(&slot).expect("the slot loads");
        assert_eq!(loaded.supply_count(7), Some(4));
    }
}
