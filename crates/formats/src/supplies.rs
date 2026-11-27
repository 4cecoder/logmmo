//! The supply table at ROM `0x083BD2F8`, as extracted to `assets/content/supplies.json` by
//! `tools/extract_supplies.py`. The entry index is the supply id, which is the offset of its count
//! byte in the state (`GameState::supply_count`). The name and the description are string-table ids.
//!
//! Confirmed (`docs/re/shops.md`, section 5a; `docs/re/items.md`, section 12): the name at `+0x04`,
//! the description at `+0x08`, the tab at the low bit of `+0x00` (0 supplies, 1 story items), the
//! price at `+0x2C`, and the use script at `+0x30`. The extractor decodes each use script into its
//! writes; `use_supply` runs them against the active record the way the script VM does.

use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io;
use std::path::Path;

use serde::Deserialize;

use crate::combat::PlayerStats;
use crate::game_state::GameState;
use crate::items::ItemTable;

/// Supplies the table holds (the Inventory and the shop read ids below this, `0x08031E84`).
pub const SUPPLY_COUNT: usize = 0x53;

#[derive(Debug)]
pub enum SupplyError {
    Io { path: String, message: String },
    Json(String),
    Count { found: usize },
}

impl Display for SupplyError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "cannot read {path}: {message}"),
            Self::Json(message) => write!(f, "supplies.json is malformed: {message}"),
            Self::Count { found } => {
                write!(f, "supplies.json has {found} supplies, not {SUPPLY_COUNT}")
            }
        }
    }
}

impl std::error::Error for SupplyError {}

/// Why a supply could not be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UseError {
    /// The id is past the supply table.
    Unknown { item: u16 },
    /// The state holds no copy of the supply.
    NoCopies { item: u16 },
    /// The state has no active record.
    NoRecord { index: u8 },
}

impl Display for UseError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown { item } => write!(f, "supply {item} is not in the table"),
            Self::NoCopies { item } => write!(f, "no copy of supply {item} to use"),
            Self::NoRecord { index } => write!(f, "no character record {index} to use a supply on"),
        }
    }
}

impl std::error::Error for UseError {}

/// The tab of the Inventory a supply is listed on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tab {
    /// The SUPPLIES tab (flag bit 0 clear).
    Supplies,
    /// The STORY ITEMS tab (flag bit 0 set).
    Story,
}

/// A stat word of the active record that a script reads or writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stat {
    /// The current HP (`+0x16`, accessor 12).
    Hp,
    /// The current Ki (`+0x1A`, accessor 14).
    Ki,
}

/// One write of a use script (`docs/re/items.md`, section 12).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Write {
    /// `target = source + amount`, with the target clamped to `[0, its maximum]` as the accessor's
    /// write does. A script can read one word and write the other (`source` differs from `target`).
    Add {
        target: Stat,
        source: Stat,
        amount: i32,
    },
    /// `target = its maximum` (a full restore).
    ToMax { target: Stat },
}

/// A timed stat bonus the script starts (accessor 242). The game does not apply it yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Buff {
    pub seconds: u32,
    /// The four bonus values, in the order the script pushes them.
    pub stats: [i32; 4],
}

/// The effect of a supply's use script.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupplyEffect {
    /// The writes when the bonus item is not worn.
    pub plain: Vec<Write>,
    /// The writes when the bonus item is worn (accessor 213 answers 1).
    pub bonus: Vec<Write>,
    /// The item whose presence selects `bonus` (accessory slot: 119 food, 118 drinks).
    pub bonus_item: Option<u16>,
    /// The sound-table entry the script plays.
    pub sound: Option<u16>,
    /// True when the script takes one copy from the count (accessor 130).
    pub consumes: bool,
    pub buff: Option<Buff>,
}

/// One supply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Supply {
    pub id: u16,
    pub name_id: u16,
    pub name: String,
    pub description_id: u16,
    pub description: String,
    pub tab: Tab,
    pub price: u32,
    pub effect: SupplyEffect,
}

/// What `use_supply` did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupplyUse {
    /// True when the copy was taken (the script ran and consumed it).
    pub consumed: bool,
    /// True when the bonus writes ran (the bonus item was worn).
    pub bonus: bool,
    pub sound: Option<u16>,
    pub buff: Option<Buff>,
}

/// The supply table, indexed by supply id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupplyTable {
    supplies: Vec<Supply>,
}

#[derive(Deserialize)]
struct SuppliesFile {
    supplies: Vec<RawSupply>,
}

#[derive(Deserialize)]
struct RawSupply {
    id: u16,
    name_id: u16,
    name: String,
    description_id: u16,
    description: String,
    tab: String,
    price: u32,
    effect: RawEffect,
}

#[derive(Deserialize)]
struct RawEffect {
    plain: Vec<RawWrite>,
    bonus: Vec<RawWrite>,
    bonus_item: Option<u16>,
    sound: Option<u16>,
    consumes: bool,
    buff: Option<RawBuff>,
}

#[derive(Deserialize)]
struct RawWrite {
    target: String,
    source: Option<String>,
    amount: Option<i32>,
    to_max: Option<bool>,
}

#[derive(Deserialize)]
struct RawBuff {
    seconds: u32,
    stats: Vec<i32>,
}

impl SupplyTable {
    /// Reads `assets/content/supplies.json` (or a file in the same format).
    ///
    /// # Errors
    /// Fails when the file cannot be read, is not the table's JSON, or does not hold `SUPPLY_COUNT`
    /// supplies in id order.
    pub fn load(path: &Path) -> Result<Self, SupplyError> {
        let text = fs::read_to_string(path).map_err(|error: io::Error| SupplyError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        Self::parse(&text)
    }

    /// Parses the JSON text of the table.
    ///
    /// # Errors
    /// Fails on malformed JSON, a wrong count, ids that are not `0..SUPPLY_COUNT` in order, or an
    /// effect that names an unknown word or lacks an amount.
    pub fn parse(text: &str) -> Result<Self, SupplyError> {
        let file: SuppliesFile =
            serde_json::from_str(text).map_err(|error| SupplyError::Json(error.to_string()))?;
        if file.supplies.len() != SUPPLY_COUNT {
            return Err(SupplyError::Count {
                found: file.supplies.len(),
            });
        }
        let mut supplies = Vec::with_capacity(SUPPLY_COUNT);
        for (index, raw) in file.supplies.into_iter().enumerate() {
            if usize::from(raw.id) != index {
                return Err(SupplyError::Json(format!(
                    "supply {index} is listed as id {}",
                    raw.id
                )));
            }
            let effect = parse_effect(raw.effect)
                .map_err(|message| SupplyError::Json(format!("supply {index}: {message}")))?;
            let tab = match raw.tab.as_str() {
                "supplies" => Tab::Supplies,
                "story" => Tab::Story,
                other => {
                    return Err(SupplyError::Json(format!(
                        "supply {index} has tab {other:?}"
                    )));
                }
            };
            supplies.push(Supply {
                id: raw.id,
                name_id: raw.name_id,
                name: raw.name,
                description_id: raw.description_id,
                description: raw.description,
                tab,
                price: raw.price,
                effect,
            });
        }
        Ok(Self { supplies })
    }

    /// The supply with id `id`, or None past the table.
    pub fn supply(&self, id: u16) -> Option<&Supply> {
        self.supplies.get(usize::from(id))
    }

    /// Every supply in id order.
    pub fn supplies(&self) -> &[Supply] {
        &self.supplies
    }
}

fn parse_effect(raw: RawEffect) -> Result<SupplyEffect, String> {
    let plain = raw
        .plain
        .into_iter()
        .map(parse_write)
        .collect::<Result<Vec<_>, _>>()?;
    let bonus = raw
        .bonus
        .into_iter()
        .map(parse_write)
        .collect::<Result<Vec<_>, _>>()?;
    let buff = match raw.buff {
        Some(buff) => {
            let stats: [i32; 4] = buff
                .stats
                .try_into()
                .map_err(|_| "a buff has four stat values".to_string())?;
            Some(Buff {
                seconds: buff.seconds,
                stats,
            })
        }
        None => None,
    };
    Ok(SupplyEffect {
        plain,
        bonus,
        bonus_item: raw.bonus_item,
        sound: raw.sound,
        consumes: raw.consumes,
        buff,
    })
}

fn parse_word(name: &str) -> Result<Stat, String> {
    match name {
        "hp" => Ok(Stat::Hp),
        "ki" => Ok(Stat::Ki),
        other => Err(format!("unknown word {other:?}")),
    }
}

fn parse_write(raw: RawWrite) -> Result<Write, String> {
    let target = parse_word(&raw.target)?;
    if raw.to_max == Some(true) {
        return Ok(Write::ToMax { target });
    }
    let source = parse_word(
        raw.source
            .as_deref()
            .ok_or_else(|| "a write has neither to_max nor source".to_string())?,
    )?;
    let amount = raw
        .amount
        .ok_or_else(|| "a write has no amount".to_string())?;
    Ok(Write::Add {
        target,
        source,
        amount,
    })
}

/// The current and maximum value of `stat` in `stats`: (current, maximum).
fn words(stats: &PlayerStats, stat: Stat) -> (i32, i32) {
    match stat {
        Stat::Hp => (i32::from(stats.hp), i32::from(stats.max_hp)),
        Stat::Ki => (i32::from(stats.ki), i32::from(stats.max_ki)),
    }
}

fn set_word(stats: &mut PlayerStats, stat: Stat, value: i32) {
    let value = u16::try_from(value).unwrap_or(0);
    match stat {
        Stat::Hp => stats.hp = value,
        Stat::Ki => stats.ki = value,
    }
}

fn apply_write(stats: &mut PlayerStats, write: Write) {
    match write {
        Write::ToMax { target } => {
            let (_, maximum) = words(stats, target);
            set_word(stats, target, maximum);
        }
        Write::Add {
            target,
            source,
            amount,
        } => {
            let (current, _) = words(stats, source);
            let (_, maximum) = words(stats, target);
            set_word(stats, target, (current + amount).clamp(0, maximum));
        }
    }
}

/// Uses supply `item` on the active character record, the way its use script runs (`docs/re/items.md`,
/// section 12): the writes of the plain branch, or of the bonus branch when the bonus item is worn;
/// then one copy is taken when the script consumes one.
///
/// A supply whose script does not consume (the Dyna-Cap and the Lazarus Crystal) changes nothing and
/// returns `consumed: false`. The sound and the buff are returned for the caller.
///
/// # Errors
/// Fails when the id is not a supply, the state holds no copy, or the active record is missing.
pub fn use_supply(
    state: &mut GameState,
    table: &SupplyTable,
    items: &ItemTable,
    item: u16,
) -> Result<SupplyUse, UseError> {
    let supply = table.supply(item).ok_or(UseError::Unknown { item })?;
    if state.supply_count(item).unwrap_or(0) == 0 {
        return Err(UseError::NoCopies { item });
    }
    let effect = &supply.effect;
    if !effect.consumes {
        return Ok(SupplyUse {
            consumed: false,
            bonus: false,
            sound: None,
            buff: None,
        });
    }
    let bonus = effect
        .bonus_item
        .is_some_and(|worn| state.item_equipped(items, worn) == Some(true));
    let writes = if bonus { &effect.bonus } else { &effect.plain };
    let index = usize::from(state.active_record);
    let record = state.records.get_mut(index).ok_or(UseError::NoRecord {
        index: state.active_record,
    })?;
    let mut stats = record.stats();
    for write in writes {
        apply_write(&mut stats, *write);
    }
    record.set_stats(&stats);
    let consumed = state.take_supply(item);
    Ok(SupplyUse {
        consumed,
        bonus,
        sound: effect.sound,
        buff: effect.buff,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::CombatTables;

    const SUPPLIES_JSON: &str = include_str!("../../../assets/content/supplies.json");
    const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");
    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    const MISO: u16 = 0;
    const RICE_BALL: u16 = 1;
    const MILK: u16 = 10;
    const SENZU: u16 = 21;
    const HOLY_WATER: u16 = 20;
    const DYNA_CAP: u16 = 22;
    const LAZARUS: u16 = 23;
    const DRAGON_BALL: u16 = 26;
    const NO_SUCH_SUPPLY: u16 = 83;
    /// The accessory the food bonus needs (Majestic Chopsticks).
    const CHOPSTICKS: u16 = 119;
    /// The accessory the drink bonus needs (Primordial Twisty-Straw).
    const TWISTY_STRAW: u16 = 118;

    fn table() -> SupplyTable {
        SupplyTable::parse(SUPPLIES_JSON).expect("supplies.json loads")
    }

    fn items() -> ItemTable {
        ItemTable::parse(ITEMS_JSON).expect("items.json loads")
    }

    /// A new game with `count` copies of `item`.
    fn state_with(item: u16, count: u8) -> GameState {
        let combat = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let mut state = GameState::new_game(&combat).expect("a new game");
        state.add_supplies(item, count);
        state
    }

    fn active(state: &GameState) -> PlayerStats {
        state.records[usize::from(state.active_record)].stats()
    }

    fn set_stats(state: &mut GameState, hp: u16, ki: u16) {
        let index = usize::from(state.active_record);
        let mut stats = state.records[index].stats();
        stats.hp = hp;
        stats.ki = ki;
        state.records[index].set_stats(&stats);
    }

    fn wear(state: &mut GameState, item: u16) {
        let entry = items()
            .item(item)
            .expect("the item is in the table")
            .clone();
        let index = usize::from(state.active_record);
        assert!(state.records[index].set_equipped_item(usize::from(entry.slot), u32::from(item)));
    }

    #[test]
    fn the_extracted_table_holds_83_supplies_in_id_order() {
        let table = table();
        assert_eq!(table.supplies().len(), SUPPLY_COUNT);
        let miso = table.supply(MISO).expect("supply 0 is in the table");
        assert_eq!(miso.name, "Miso Soup");
        assert_eq!(table.supply(0x52).map(|supply| supply.id), Some(0x52));
        assert!(table.supply(0x53).is_none());
    }

    #[test]
    fn supplies_and_story_items_are_split_by_the_flag_bit() {
        let table = table();
        assert_eq!(table.supply(MISO).map(|s| s.tab), Some(Tab::Supplies));
        assert_eq!(table.supply(DYNA_CAP).map(|s| s.tab), Some(Tab::Supplies));
        assert_eq!(table.supply(DRAGON_BALL).map(|s| s.tab), Some(Tab::Story));
    }

    #[test]
    fn a_table_with_the_wrong_count_is_refused() {
        let text = r#"{"supplies":[]}"#;
        assert!(matches!(
            SupplyTable::parse(text),
            Err(SupplyError::Count { found: 0 })
        ));
    }

    #[test]
    fn the_food_restores_the_amount_its_description_gives() {
        let table = table();
        let expected = [
            (0_u16, 20_i32),
            (1, 40),
            (2, 80),
            (3, 120),
            (4, 200),
            (5, 400),
            (6, 800),
            (7, 600),
            (8, 1100),
            (9, 1500),
        ];
        for (id, amount) in expected {
            let supply = table.supply(id).expect("the food is in the table");
            assert_eq!(
                supply.effect.plain,
                vec![Write::Add {
                    target: Stat::Hp,
                    source: Stat::Hp,
                    amount,
                }],
                "{}",
                supply.name
            );
            assert_eq!(supply.effect.bonus_item, Some(CHOPSTICKS));
        }
    }

    #[test]
    fn drinks_restore_ki_and_their_bonus_branch_writes_hp_as_the_script_does() {
        let table = table();
        let milk = table.supply(MILK).expect("milk");
        assert_eq!(
            milk.effect.plain,
            vec![Write::Add {
                target: Stat::Ki,
                source: Stat::Ki,
                amount: 20,
            }]
        );
        assert_eq!(
            milk.effect.bonus,
            vec![Write::Add {
                target: Stat::Hp,
                source: Stat::Ki,
                amount: 25,
            }]
        );
        assert_eq!(milk.effect.bonus_item, Some(TWISTY_STRAW));
    }

    #[test]
    fn senzu_fills_both_words_and_holy_water_starts_a_thirty_second_buff() {
        let table = table();
        let senzu = table.supply(SENZU).expect("senzu");
        assert_eq!(
            senzu.effect.plain,
            vec![
                Write::ToMax { target: Stat::Hp },
                Write::ToMax { target: Stat::Ki },
            ]
        );
        let holy = table.supply(HOLY_WATER).expect("holy water");
        assert_eq!(
            holy.effect.buff,
            Some(Buff {
                seconds: 30,
                stats: [25, 25, 25, 25],
            })
        );
    }

    #[test]
    fn a_heal_stops_at_the_maximum_and_takes_one_copy() {
        let table = table();
        let items = items();
        let mut state = state_with(MISO, 2);
        let max = active(&state).max_hp;
        set_stats(&mut state, max - 5, 0);
        let used = use_supply(&mut state, &table, &items, MISO).expect("miso is used");
        assert!(used.consumed);
        assert!(!used.bonus);
        assert_eq!(used.sound, Some(11));
        assert_eq!(active(&state).hp, max, "the heal is capped at the maximum");
        assert_eq!(state.supply_count(MISO), Some(1), "one copy is taken");
    }

    #[test]
    fn a_heal_adds_its_amount_below_the_maximum() {
        let table = table();
        let items = items();
        let mut state = state_with(RICE_BALL, 1);
        assert!(
            active(&state).max_hp > 50,
            "the test heal stays below the maximum"
        );
        set_stats(&mut state, 10, 0);
        use_supply(&mut state, &table, &items, RICE_BALL).expect("rice ball is used");
        assert_eq!(active(&state).hp, 50, "rice ball restores 40 from 10");
        assert_eq!(state.supply_count(RICE_BALL), Some(0));
    }

    #[test]
    fn the_bonus_branch_runs_when_the_food_bonus_item_is_worn() {
        let table = table();
        let items = items();
        let mut state = state_with(RICE_BALL, 1);
        wear(&mut state, CHOPSTICKS);
        assert!(
            active(&state).max_hp > 60,
            "the test heal stays below the maximum"
        );
        set_stats(&mut state, 10, 0);
        let used = use_supply(&mut state, &table, &items, RICE_BALL).expect("rice ball is used");
        assert!(used.bonus);
        assert_eq!(
            active(&state).hp,
            10 + 50,
            "rice ball with the bonus restores 50"
        );
    }

    #[test]
    fn a_drink_restores_ki_capped_at_its_maximum() {
        let table = table();
        let items = items();
        let mut state = state_with(MILK, 1);
        let max_ki = active(&state).max_ki;
        set_stats(&mut state, 100, max_ki - 3);
        use_supply(&mut state, &table, &items, MILK).expect("milk is used");
        assert_eq!(active(&state).ki, max_ki);
        assert_eq!(active(&state).hp, 100, "the plain branch leaves HP alone");
    }

    #[test]
    fn senzu_restores_both_words_to_their_maxima() {
        let table = table();
        let items = items();
        let mut state = state_with(SENZU, 1);
        set_stats(&mut state, 1, 1);
        use_supply(&mut state, &table, &items, SENZU).expect("senzu is used");
        let stats = active(&state);
        assert_eq!((stats.hp, stats.ki), (stats.max_hp, stats.max_ki));
    }

    #[test]
    fn a_supply_without_a_consuming_script_changes_nothing() {
        let table = table();
        let items = items();
        for item in [DYNA_CAP, LAZARUS] {
            let mut state = state_with(item, 1);
            set_stats(&mut state, 5, 5);
            let before = state.clone();
            let used = use_supply(&mut state, &table, &items, item).expect("the copy is held");
            assert!(!used.consumed);
            assert_eq!(state.supply_count(item), Some(1));
            assert_eq!(state, before);
        }
    }

    #[test]
    fn using_a_supply_without_copies_or_with_an_unknown_id_is_refused() {
        let table = table();
        let items = items();
        let mut state = state_with(MISO, 0);
        assert_eq!(
            use_supply(&mut state, &table, &items, MISO),
            Err(UseError::NoCopies { item: MISO })
        );
        assert_eq!(
            use_supply(&mut state, &table, &items, NO_SUCH_SUPPLY),
            Err(UseError::Unknown {
                item: NO_SUCH_SUPPLY
            })
        );
    }
}
