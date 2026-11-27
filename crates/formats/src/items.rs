//! The equipment item table at ROM `0x086F82EC`, as extracted to `assets/content/items.json` by
//! `tools/extract_items.py`. The table holds 162 entries of 0x2C bytes; the entry index is the item
//! id that a character record stores in its equip-slot words (`+0x3C + 4 * slot`). Entries 0, 44, 77
//! and 112 are the "-None-" placeholder of each slot (body, hands, feet, accessories).
//!
//! Field roles are in `docs/re/items.md`. Confirmed: the name and description ids, the slot byte
//! (`+0x14`), the stat modifiers (`+0x16..+0x1A`), the word at `+0x1C` (`0x08013C02`), the flags byte
//! (`+0x24`, OR'd into record byte `+0x13` when a script is present) and the script pointer (`+0x28`,
//! run by `0x08013C02`). Inferred: `tier` (`+0x15`) and `value` (`+0x20`). The ROM pointer at `+0x10`
//! is not decoded.

use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::io;
use std::path::Path;

use serde::Deserialize;

use crate::combat::PlayerStats;
use crate::game_state::PlayerRecord;

pub const ITEM_TABLE_ADDRESS: u32 = 0x086F_82EC;
pub const ITEM_RECORD_SIZE: usize = 0x2C;
pub const ITEM_COUNT: usize = 162;
pub const SLOT_COUNT: usize = 4;
pub const STAT_MOD_COUNT: usize = 5;

const NONE_NAME_PREFIX: &str = "-None- (";

/// One table entry. `stat_mods` are the signed bytes at `+0x16..+0x1A`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub id: u16,
    pub slot: u8,
    pub name_id: u16,
    pub name: String,
    pub description_id: u16,
    pub description: String,
    /// Byte `+0x15`. Inferred: a level or tier threshold that rises with the item's place in the table.
    pub tier: u8,
    /// Word `+0x10`: a ROM address of a compressed block (not decoded).
    pub blob_pointer: u32,
    pub stat_mods: [i8; STAT_MOD_COUNT],
    /// Word `+0x1C`. Nonzero only on the "Ton" weights, where `stat_mods[4]` is negative.
    pub bonus_word: u32,
    /// Word `+0x20`, signed. Inferred: the zenie value; `-1` on the placeholders.
    pub value: i32,
    /// Byte `+0x24`. Confirmed: OR'd into the record flag byte `+0x13` when `effect_script` is set.
    pub flags: u8,
    /// Word `+0x28`: bytecode run when the item is equipped (`0x08013C02`). None when zero.
    pub effect_script: Option<u32>,
}

impl Item {
    /// True for the per-slot placeholder ("-None- (Body)" and the others).
    pub fn is_none(&self) -> bool {
        self.name.starts_with(NONE_NAME_PREFIX)
    }
}

/// The stat bonus an equipped item adds, as the effective pass (`0x08013C02`) reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StatBonus {
    pub stat_mods: [i8; STAT_MOD_COUNT],
    pub bonus_word: u32,
    /// The record flag bits this item sets (`flags`), zero when the item has no script.
    pub record_flags: u8,
    pub effect_script: Option<u32>,
}

/// The outcome of `use_item`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UseResult {
    /// The placeholder for an empty slot. Nothing is equipped.
    Empty,
    /// The item goes into its slot. `bonus` is what the effective pass would add.
    Equipped { slot: u8, bonus: StatBonus },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemError {
    Io { path: String, message: String },
    Json(String),
    TableAddress { found: String },
    RecordSize { found: usize },
    Count { found: usize },
    Id { index: usize, found: u16 },
    Slot { id: u16, slot: u8 },
    Hex { text: String },
}

impl Display for ItemError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, message } => write!(formatter, "cannot read {path}: {message}"),
            Self::Json(message) => write!(formatter, "item table is not valid JSON: {message}"),
            Self::TableAddress { found } => {
                write!(
                    formatter,
                    "item table address must be 0x086F82EC, got {found}"
                )
            }
            Self::RecordSize { found } => write!(
                formatter,
                "item record size must be {ITEM_RECORD_SIZE:#x}, got {found:#x}"
            ),
            Self::Count { found } => {
                write!(
                    formatter,
                    "item table must hold {ITEM_COUNT} entries, got {found}"
                )
            }
            Self::Id { index, found } => {
                write!(formatter, "item at position {index} has id {found}")
            }
            Self::Slot { id, slot } => write!(formatter, "item {id} has slot {slot}"),
            Self::Hex { text } => write!(formatter, "not a hex address: {text}"),
        }
    }
}

impl Error for ItemError {}

#[derive(Deserialize)]
struct ItemsFile {
    table_address: String,
    record_size: usize,
    count: usize,
    items: Vec<RawItem>,
}

#[derive(Deserialize)]
struct RawItem {
    id: u16,
    slot: u8,
    name_id: u16,
    name: String,
    description_id: u16,
    description: String,
    tier: u8,
    blob_pointer: String,
    stat_mods: [i8; STAT_MOD_COUNT],
    bonus_word: u32,
    value: i32,
    flags: u8,
    effect_script: Option<String>,
}

/// The whole item table, indexed by item id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemTable {
    items: Vec<Item>,
}

impl ItemTable {
    /// Reads `assets/content/items.json` (or a file in the same format).
    pub fn load(path: &Path) -> Result<Self, ItemError> {
        let text = fs::read_to_string(path).map_err(|error: io::Error| ItemError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        Self::parse(&text)
    }

    /// Parses the JSON text of the table and checks its address, record size, count, ids and slots.
    pub fn parse(text: &str) -> Result<Self, ItemError> {
        let file: ItemsFile =
            serde_json::from_str(text).map_err(|error| ItemError::Json(error.to_string()))?;
        let address = parse_hex(&file.table_address)?;
        if address != ITEM_TABLE_ADDRESS {
            return Err(ItemError::TableAddress {
                found: file.table_address,
            });
        }
        if file.record_size != ITEM_RECORD_SIZE {
            return Err(ItemError::RecordSize {
                found: file.record_size,
            });
        }
        if file.count != ITEM_COUNT || file.items.len() != ITEM_COUNT {
            return Err(ItemError::Count {
                found: file.items.len(),
            });
        }
        let items = file
            .items
            .into_iter()
            .enumerate()
            .map(|(index, raw)| convert(index, raw))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { items })
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The entry for item `id`, or None past the table.
    pub fn item(&self, id: u16) -> Option<&Item> {
        self.items.get(usize::from(id))
    }
}

fn convert(index: usize, raw: RawItem) -> Result<Item, ItemError> {
    if raw.id != u16::try_from(index).unwrap_or(u16::MAX) {
        return Err(ItemError::Id {
            index,
            found: raw.id,
        });
    }
    if usize::from(raw.slot) >= SLOT_COUNT {
        return Err(ItemError::Slot {
            id: raw.id,
            slot: raw.slot,
        });
    }
    let effect_script = raw
        .effect_script
        .map(|text| parse_hex(&text))
        .transpose()?
        .filter(|address| *address != 0);
    Ok(Item {
        id: raw.id,
        slot: raw.slot,
        name_id: raw.name_id,
        name: raw.name,
        description_id: raw.description_id,
        description: raw.description,
        tier: raw.tier,
        blob_pointer: parse_hex(&raw.blob_pointer)?,
        stat_mods: raw.stat_mods,
        bonus_word: raw.bonus_word,
        value: raw.value,
        flags: raw.flags,
        effect_script,
    })
}

fn parse_hex(text: &str) -> Result<u32, ItemError> {
    text.strip_prefix("0x")
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .ok_or_else(|| ItemError::Hex {
            text: text.to_string(),
        })
}

/// Equips `item` (or reports the placeholder). The bonus is returned, not applied: the effective
/// pass that folds equipped bonuses into the stats (`0x08013C66`) is not ported, so `stats` is
/// left unchanged. See `docs/re/items.md`.
pub fn use_item(_stats: &mut PlayerStats, item: &Item) -> UseResult {
    if item.is_none() {
        return UseResult::Empty;
    }
    let record_flags = if item.effect_script.is_some() {
        item.flags
    } else {
        0
    };
    UseResult::Equipped {
        slot: item.slot,
        bonus: StatBonus {
            stat_mods: item.stat_mods,
            bonus_word: item.bonus_word,
            record_flags,
            effect_script: item.effect_script,
        },
    }
}

/// Record word `+0x58` before any item adds to it (scratch `+4` starts at 0x100, `0x08013C66`).
const BONUS_WORD_BASE: u16 = 0x0100;

/// What the equipment pass (`0x08013C66`) computes for one record. The port applies only `stats`; the
/// other fields are the values the original writes into the record, kept so they can be read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EquipmentPass {
    /// STR, END, POW and SPD: the base stat plus the four items' bytes `+0x16..+0x1A` (confirmed).
    /// HP, Ki, XP and the stat points are copied from the record unchanged (no item byte reaches them).
    pub stats: PlayerStats,
    /// Record word `+0x58`: 0x100 plus the low halves of the items' `+0x1C` words (confirmed; meaning
    /// inferred, the "Ton" weights add to it).
    pub bonus_word: u16,
    /// Record word `+0x52`: a second power accumulator, base POW plus item byte `+0x19` (confirmed;
    /// its meaning is open).
    pub power_secondary: u16,
    /// Record byte `+0x13`: the `flags` of the equipped items that have an effect script (confirmed).
    pub record_flags: u8,
    /// The effect scripts (`+0x28`) of the equipped items, in slot order. They are not run (open).
    pub effect_scripts: Vec<u32>,
}

/// Runs the equipment pass for `record` against `items`, as `0x08013C66` does before the global
/// bonus block (`0x080046AE`, a timed effect, not applied here). Empty slots hold their placeholder,
/// whose bytes are zero, so they add nothing. A slot word that is not a table index adds nothing
/// (inferred: the original would read past the table, which valid saves do not reach).
pub fn equipment_pass(record: &PlayerRecord, items: &ItemTable) -> EquipmentPass {
    let base = record.stats();
    let mut strength = i32::from(base.strength);
    let mut endurance = i32::from(base.endurance);
    let mut power = i32::from(base.power);
    let mut power_secondary = i32::from(base.power);
    let mut speed = i32::from(base.speed);
    let mut bonus_word = BONUS_WORD_BASE;
    let mut record_flags = 0_u8;
    let mut effect_scripts = Vec::new();
    for slot in 0..SLOT_COUNT {
        let Some(item) = record
            .equipped_item(slot)
            .and_then(|word| u16::try_from(word).ok())
            .and_then(|id| items.item(id))
        else {
            continue;
        };
        let [
            strength_mod,
            endurance_mod,
            power_mod,
            power_second_mod,
            speed_mod,
        ] = item.stat_mods;
        strength += i32::from(strength_mod);
        endurance += i32::from(endurance_mod);
        power += i32::from(power_mod);
        power_secondary += i32::from(power_second_mod);
        speed += i32::from(speed_mod);
        let low_bonus = u16::try_from(item.bonus_word & 0xFFFF).unwrap_or_default();
        bonus_word = bonus_word.wrapping_add(low_bonus);
        if let Some(script) = item.effect_script {
            record_flags |= item.flags;
            effect_scripts.push(script);
        }
    }
    EquipmentPass {
        stats: PlayerStats {
            strength: clamp_stat(strength),
            endurance: clamp_stat(endurance),
            power: clamp_stat(power),
            speed: clamp_stat(speed),
            ..base
        },
        bonus_word,
        power_secondary: u16::try_from(power_secondary.max(0)).unwrap_or(u16::MAX),
        record_flags,
        effect_scripts,
    }
}

/// The record's stats with its four equipped items applied: `equipment_pass(...).stats`.
pub fn effective_stats(record: &PlayerRecord, items: &ItemTable) -> PlayerStats {
    equipment_pass(record, items).stats
}

/// The original stores a negative sum as 0 (`0x08013C66`). A sum past 255 cannot be held by
/// `PlayerStats` (a byte); it is clamped there (inferred: not reached with the table's modifiers).
fn clamp_stat(value: i32) -> u8 {
    u8::try_from(value.max(0)).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::{CombatTables, PlayerStats};
    use crate::game_state::GameState;

    const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");
    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn table() -> ItemTable {
        match ItemTable::parse(ITEMS_JSON) {
            Ok(table) => table,
            Err(error) => panic!("items.json must load: {error}"),
        }
    }

    fn stats() -> PlayerStats {
        PlayerStats {
            hp: 1,
            max_hp: 1,
            ki: 0,
            max_ki: 0,
            exp: 0,
            strength: 0,
            endurance: 0,
            power: 0,
            speed: 0,
            stat_points: 0,
        }
    }

    #[test]
    fn table_loads_with_162_entries_in_slot_order() {
        let table = table();
        assert_eq!(table.items().len(), ITEM_COUNT);
        let none_ids: Vec<u16> = table
            .items()
            .iter()
            .filter(|item| item.is_none())
            .map(|item| item.id)
            .collect();
        assert_eq!(none_ids, vec![0, 44, 77, 112]);
        for (slot, first) in [0_u8, 1, 2, 3].iter().zip([0_u16, 44, 77, 112]) {
            let item = table.item(first).expect("placeholder present");
            assert_eq!(item.slot, *slot);
        }
    }

    #[test]
    fn known_item_fields_match_the_rom() {
        let table = table();
        let gi = table.item(5).expect("Cotton Gi present");
        assert_eq!(gi.name, "Cotton Gi");
        assert_eq!(gi.description, "A simple cotton gi.");
        assert_eq!(gi.name_id, 198);
        assert_eq!(gi.slot, 0);
        assert_eq!(gi.stat_mods, [0, 0, 1, 1, 0]);
        assert_eq!(gi.value, 100);
        assert_eq!(gi.effect_script, None);

        let ring = table.item(153).expect("Crisis Ring present");
        assert_eq!(ring.name, "Crisis Ring");
        assert_eq!(ring.slot, 3);
        assert_eq!(ring.flags, 1);
        assert_eq!(ring.effect_script, Some(0x086F_3C12));

        let weight = table.item(72).expect("Kiloton Armbands present");
        assert_eq!(weight.bonus_word, 0x100);
        assert_eq!(weight.stat_mods[4], -25);
    }

    #[test]
    fn use_item_equips_a_piece_and_reports_placeholders_as_empty() {
        let table = table();
        let mut stats = stats();
        let before = stats;
        let gi = table.item(5).expect("Cotton Gi present");
        match use_item(&mut stats, gi) {
            UseResult::Equipped { slot, bonus } => {
                assert_eq!(slot, 0);
                assert_eq!(bonus.stat_mods, [0, 0, 1, 1, 0]);
                assert_eq!(bonus.record_flags, 0);
            }
            UseResult::Empty => panic!("Cotton Gi is not a placeholder"),
        }
        assert_eq!(stats, before);
        let none = table.item(44).expect("hands placeholder present");
        assert_eq!(use_item(&mut stats, none), UseResult::Empty);
    }

    #[test]
    fn scripted_item_carries_its_flags_into_the_bonus() {
        let table = table();
        let mut stats = stats();
        let ring = table.item(153).expect("Crisis Ring present");
        match use_item(&mut stats, ring) {
            UseResult::Equipped { bonus, .. } => {
                assert_eq!(bonus.record_flags, 1);
                assert_eq!(bonus.effect_script, Some(0x086F_3C12));
            }
            UseResult::Empty => panic!("Crisis Ring is not a placeholder"),
        }
    }

    #[test]
    fn bad_tables_are_refused() {
        let wrong_count = ITEMS_JSON.replacen("\"count\": 162", "\"count\": 161", 1);
        assert!(matches!(
            ItemTable::parse(&wrong_count),
            Err(ItemError::Count { .. })
        ));
        let wrong_address = ITEMS_JSON.replacen("0x086f82ec", "0x086f82ed", 1);
        assert!(matches!(
            ItemTable::parse(&wrong_address),
            Err(ItemError::TableAddress { .. })
        ));
    }

    fn new_game_record() -> PlayerRecord {
        let tables = match CombatTables::from_json(COMBAT_JSON) {
            Ok(tables) => tables,
            Err(error) => panic!("combat.json must load: {error}"),
        };
        let state = match GameState::new_game(&tables) {
            Ok(state) => state,
            Err(error) => panic!("new game must build: {error}"),
        };
        state.records[0].clone()
    }

    #[test]
    fn new_game_placeholders_leave_the_base_stats_unchanged() {
        let table = table();
        let record = new_game_record();
        assert_eq!(effective_stats(&record, &table), record.stats());
        let pass = equipment_pass(&record, &table);
        assert_eq!(pass.bonus_word, BONUS_WORD_BASE);
        assert_eq!(pass.power_secondary, u16::from(record.stats().power));
        assert_eq!(pass.record_flags, 0);
        assert!(pass.effect_scripts.is_empty());
    }

    #[test]
    fn equipped_items_add_their_bytes_to_the_base_stats() {
        let table = table();
        let mut record = new_game_record();
        let base = record.stats();
        assert_eq!(
            (base.strength, base.endurance, base.power, base.speed),
            (27, 27, 26, 50)
        );
        // Body: Cotton Gi [0,0,1,1,0]. Hands: Kiloton Armbands [0,0,0,0,-25], bonus 0x100.
        // Feet: placeholder. Accessories: Crisis Ring [5,2,10,10,0], flags 1, script 0x086F3C12.
        assert!(record.set_equipped_item(0, 5));
        assert!(record.set_equipped_item(1, 72));
        assert!(record.set_equipped_item(2, 77));
        assert!(record.set_equipped_item(3, 153));
        let pass = equipment_pass(&record, &table);
        assert_eq!(pass.stats.strength, 32);
        assert_eq!(pass.stats.endurance, 29);
        assert_eq!(pass.stats.power, 37);
        assert_eq!(pass.stats.speed, 25);
        assert_eq!(pass.power_secondary, 37);
        assert_eq!(pass.bonus_word, 0x0200);
        assert_eq!(pass.record_flags, 1);
        assert_eq!(pass.effect_scripts, vec![0x086F_3C12]);
        assert_eq!(pass.stats.hp, base.hp);
        assert_eq!(pass.stats.max_hp, base.max_hp);
        assert_eq!(pass.stats.ki, base.ki);
        assert_eq!(pass.stats.exp, base.exp);
        assert_eq!(pass.stats.stat_points, base.stat_points);
    }

    #[test]
    fn negative_sums_stop_at_zero_and_unknown_words_add_nothing() {
        let table = table();
        let mut record = new_game_record();
        record.set_stats(&PlayerStats {
            speed: 10,
            ..record.stats()
        });
        assert!(record.set_equipped_item(1, 72));
        assert_eq!(effective_stats(&record, &table).speed, 0);
        assert!(record.set_equipped_item(0, 9999));
        assert_eq!(effective_stats(&record, &table).speed, 0);
        assert!(record.set_equipped_item(1, 44));
        assert_eq!(effective_stats(&record, &table).speed, 10);
    }
}
