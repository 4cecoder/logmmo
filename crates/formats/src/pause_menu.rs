//! Pause menu of Dragon Ball Z: Buu's Fury, opened by START in the field (measured in the analysis
//! emulator: START at frame 9200 shows the Status page by frame 9220).
//!
//! The menu is a ring of five pages, `Journal`, `Status`, `Inventory`, `Equip`, `Options`. L and R
//! move one page left or right and the ring wraps. `Status` has a sub-screen, `Skills`, opened by A
//! and left by B. B on a page closes the menu (confirmed on Status and Journal).
//!
//! `PauseMenu::new` reads the active character record and the level table. `PauseMenu::step` takes
//! one frame of input and returns `PauseOutcome`. `PauseMenu::view` describes what to draw: string
//! table ids, numbers, positions and alignment. Positions are measured on the emulator frame; the
//! caller owns the fonts and the renderer, and nothing here depends on Bevy.
//!
//! Confirmed: the tab ring, START, L, R, A and B on Status, Skills and Journal, the Status layout,
//! the string ids of the Status, Journal, Inventory and footer text. Inferred and open items are
//! listed in `docs/re/pause-menu.md`; the ones that change code here are marked in the comments.

use crate::combat::{CombatTables, PlayerStats};
use crate::game_state::{FlagSet, GameState, PlayerRecord};
use crate::input::{GameButton, GameInput};
use crate::items::{ItemTable, SLOT_COUNT, effective_stats};
use crate::menus::{MenuOutcome, MenuScreen, MenuState, SoundEffect, TextItem, ValueRow};
use crate::save::OptionsRecord;
use crate::supplies::{SupplyTable, SupplyUse, Tab as SupplyTab, UseError, use_supply};
use crate::techniques::{Technique, TechniqueTable};

/// Ring order of the pages (confirmed by the frames: Journal's left neighbour is Options).
pub const TAB_ORDER: [PauseTab; 5] = [
    PauseTab::Journal,
    PauseTab::Status,
    PauseTab::Inventory,
    PauseTab::Equip,
    PauseTab::Options,
];

/// String table ids (`assets/text/strings.json`).
pub const TEXT_OPTIONS: u16 = 2;
pub const TEXT_CANCEL: u16 = 26;
pub const TEXT_SELECT: u16 = 23;
pub const TEXT_STATUS: u16 = 28;
pub const TEXT_SKILLS: u16 = 29;
pub const TEXT_JOURNAL: u16 = 30;
pub const TEXT_GOALS: u16 = 31;
pub const TEXT_COMPLETED_GOALS: u16 = 32;
pub const TEXT_INVENTORY: u16 = 33;
pub const TEXT_SUPPLIES: u16 = 34;
pub const TEXT_STORY_ITEMS: u16 = 35;
pub const TEXT_EQUIP: u16 = 36;
/// `%s LVL %d`: the character name and the level, drawn large.
pub const TEXT_NAME_LEVEL: u16 = 40;
pub const TEXT_STR: u16 = 47;
pub const TEXT_POW: u16 = 48;
pub const TEXT_END: u16 = 49;
pub const TEXT_SPD: u16 = 50;
pub const TEXT_HP: u16 = 190;
pub const TEXT_XP: u16 = 43;
pub const TEXT_NEXT_LEVEL: u16 = 44;
pub const TEXT_ZENIE: u16 = 45;
pub const TEXT_TIME: u16 = 46;
pub const TEXT_NO_SUPPLIES: u16 = 75;
/// `GOKU`, the green name tag. Used for every character until the name source is decoded (open).
pub const TEXT_NAME_TAG: u16 = 174;
/// Label of EP. The string table has no EP entry (open); the port draws this literal.
pub const LABEL_EP: &str = "EP:";

/// `No Equipment Available` (73): the Equip list of a slot with nothing owned for it.
pub const TEXT_NO_EQUIPMENT: u16 = 73;

/// Name string ids of the four empty slots (`-None- (Body)` 196, `(Hands)` 200, `(Feet)` 202,
/// `(Accessories)` 204), the placeholder entries of `items.json`.
pub const PLACEHOLDER_NAME_TEXT: [u16; SLOT_COUNT] = [196, 200, 202, 204];

const TITLE_CENTRE_X: i32 = 119;
const TITLE_Y: i32 = 7;
const TAB_LABEL_Y: i32 = 13;
const TAB_LABEL_LEFT_X: i32 = 34;
const TAB_LABEL_RIGHT_X: i32 = 204;
const TAB_ICON_LEFT_X: i32 = 14;
const TAB_ICON_RIGHT_X: i32 = 208;
const TAB_ICON_Y: i32 = 7;
const FOOTER_ICON_Y: i32 = 134;
const FOOTER_TEXT_Y: i32 = 137;
const FOOTER_LEFT_ICON_X: i32 = 14;
const FOOTER_LEFT_TEXT_X: i32 = 28;
const FOOTER_RIGHT_ICON_X: i32 = 185;
const FOOTER_RIGHT_TEXT_X: i32 = 201;
const LEFT_COLUMN_X: i32 = 82;
const LEFT_VALUE_X: i32 = 99;
const RIGHT_COLUMN_X: i32 = 178;
const RIGHT_VALUE_RIGHT_X: i32 = 222;
const ROW_PITCH: i32 = 12;
const STATUS_ROW_Y: i32 = 60;
const STATS_ROW_Y: i32 = 72;
const DIVIDER_X: i32 = 168;
const DIVIDER_Y: i32 = 71;
const DIVIDER_HEIGHT: i32 = 51;
const PORTRAIT_X: i32 = 16;
const PORTRAIT_Y: i32 = 60;
const PORTRAIT_WIDTH: i32 = 64;
const PORTRAIT_HEIGHT: i32 = 68;
const NAME_TAG_X: i32 = 16;
const NAME_TAG_Y: i32 = 33;
const NAME_LEVEL_X: i32 = 16;
const NAME_LEVEL_Y: i32 = 46;
const TAG_Y: i32 = 32;
/// One Journal entry: the story flag that the script sets when the entry is given, the goal string
/// ids the entry lists, and whether it is a side quest. The flags and the goal ids are inferred from
/// the entry's package (`docs/re/pause-menu.md`, "Journal goals").
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JournalEntry {
    pub flag: u16,
    pub goals: &'static [u16],
    pub side: bool,
}

/// The Journal entries with a decoded flag, in flag order. Flags rise with the story (inferred), so
/// the flag order is the story order. Flags 362 and 369 are side quests.
pub const JOURNAL_ENTRIES: &[JournalEntry] = &[
    JournalEntry {
        flag: 3,
        goals: &[615],
        side: false,
    },
    JournalEntry {
        flag: 12,
        goals: &[616],
        side: false,
    },
    JournalEntry {
        flag: 15,
        goals: &[617],
        side: false,
    },
    JournalEntry {
        flag: 21,
        goals: &[618],
        side: false,
    },
    JournalEntry {
        flag: 25,
        goals: &[619],
        side: false,
    },
    JournalEntry {
        flag: 35,
        goals: &[621],
        side: false,
    },
    JournalEntry {
        flag: 39,
        goals: &[622],
        side: false,
    },
    JournalEntry {
        flag: 43,
        goals: &[626],
        side: false,
    },
    JournalEntry {
        flag: 54,
        goals: &[630],
        side: false,
    },
    JournalEntry {
        flag: 55,
        goals: &[631],
        side: false,
    },
    JournalEntry {
        flag: 76,
        goals: &[634],
        side: false,
    },
    JournalEntry {
        flag: 121,
        goals: &[636, 637],
        side: false,
    },
    JournalEntry {
        flag: 127,
        goals: &[638],
        side: false,
    },
    JournalEntry {
        flag: 132,
        goals: &[641],
        side: false,
    },
    JournalEntry {
        flag: 133,
        goals: &[642],
        side: false,
    },
    JournalEntry {
        flag: 138,
        goals: &[644],
        side: false,
    },
    JournalEntry {
        flag: 147,
        goals: &[645],
        side: false,
    },
    JournalEntry {
        flag: 148,
        goals: &[646],
        side: false,
    },
    JournalEntry {
        flag: 362,
        goals: &[647],
        side: true,
    },
    JournalEntry {
        flag: 369,
        goals: &[653],
        side: true,
    },
];

/// The two Journal lists: the goals still open and the completed ones.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Journal {
    pub goals: Vec<u16>,
    pub completed: Vec<u16>,
}

/// Splits the Journal entries whose flag is set into GOALS and COMPLETED GOALS (**inferred**, see
/// `docs/re/pause-menu.md`). Main-story entries are taken in flag order: each one is completed when a
/// later main-story entry is set, and the last one stays a goal. Side quests are always goals while
/// their flag is set.
pub fn journal_from_flags(flags: &FlagSet) -> Journal {
    let set: Vec<&JournalEntry> = JOURNAL_ENTRIES
        .iter()
        .filter(|entry| flags.get(entry.flag) == Some(true))
        .collect();
    let main_last = set.iter().rposition(|entry| !entry.side);
    let mut journal = Journal::default();
    for (index, entry) in set.iter().enumerate() {
        let done = !entry.side && main_last.is_some_and(|last| index < last);
        if done {
            journal.completed.extend_from_slice(entry.goals);
        } else {
            journal.goals.extend_from_slice(entry.goals);
        }
    }
    journal
}

const GOALS_TAG_X: i32 = 24;
const COMPLETED_TAG_X: i32 = 63;
const GOAL_STAR_X: i32 = 15;
const GOAL_STAR_Y: i32 = 49;
const GOAL_TEXT_X: i32 = 32;
const GOAL_TEXT_Y: i32 = 52;
const GOAL_PITCH: i32 = 14;
const SUPPLIES_TAG_X: i32 = 24;
const STORY_TAG_X: i32 = 76;
const NO_SUPPLIES_Y: i32 = 81;
const SKILL_COLUMN_CENTRE_X: [i32; 2] = [63, 159];
const SKILL_ROW_NAME_Y: [i32; 2] = [33, 85];
/// Columns of the skill grid. Two columns, as measured (inferred for more than two rows).
const SKILL_COLUMNS: usize = 2;

const FOOTER_SECOND_ICON_X: i32 = 62;
// Equip page, measured on the frames at 9420 and 9520 (cap-top y of the rows, ink left x).
const EQUIP_NAME_X: i32 = 34;
const EQUIP_NAME_Y: i32 = 32;
const EQUIP_ROW_PITCH: i32 = 16;
const EQUIP_CURSOR_X: i32 = 2;
const EQUIP_STAT_LABEL_X: i32 = 175;
const EQUIP_STAT_VALUE_RIGHT_X: i32 = 210;
const EQUIP_STAT_Y: i32 = 38;
const EQUIP_MESSAGE_CENTRE_X: i32 = 119;
const EQUIP_MESSAGE_Y: i32 = 81;
/// The Inventory list shows this many rows; the cursor scrolls it (inferred from the Equip rows).
pub const INVENTORY_ROWS: usize = 4;
const INVENTORY_COUNT_RIGHT_X: i32 = 210;
const FOOTER_SECOND_TEXT_X: i32 = 76;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PauseTab {
    Journal,
    Status,
    Inventory,
    Equip,
    Options,
}

impl PauseTab {
    /// The string table id of the tab's title (`Journal` 30, `Status` 28, `Inventory` 33, `Equip`
    /// 36, `Options` 2).
    pub const fn title_text(self) -> u16 {
        match self {
            Self::Journal => TEXT_JOURNAL,
            Self::Status => TEXT_STATUS,
            Self::Inventory => TEXT_INVENTORY,
            Self::Equip => TEXT_EQUIP,
            Self::Options => TEXT_OPTIONS,
        }
    }

    fn index(self) -> usize {
        TAB_ORDER
            .iter()
            .position(|tab| *tab == self)
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PauseOutcome {
    Stay,
    Close,
    /// The Options' Credits row was confirmed: the caller shows the Credits screen and returns to
    /// this menu when it ends.
    Credits,
    /// The Options' Sleep row was confirmed: the caller shows the sleep message on the field.
    Sleep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Font {
    /// The 7-pixel cap height font (`small` in `assets/fonts/fonts.json`).
    Small,
    /// The 10-pixel cap height font (`large`), used for the page title and the name line.
    Large,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Align {
    /// `x` is the left edge of the ink.
    Left,
    /// `x` is the centre of the ink.
    Centre,
    /// `x` is the right edge of the ink.
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Icon {
    /// The L shoulder icon (14, 7).
    TabLeft,
    /// The R shoulder icon (208, 7).
    TabRight,
    /// The A button icon.
    ButtonA,
    /// The B button icon.
    ButtonB,
    /// The character portrait, with the record's character index.
    Portrait { character: u8 },
    /// The star before a journal goal.
    GoalStar,
    /// The orange arrow beside the selected equip slot or list entry. Measured at x 2 on the row's
    /// cap-top less one; the arrow's exact shape is not decoded.
    EquipCursor,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LineValue {
    /// Only the string table text (`text_id`), with no argument.
    Blank,
    /// A fixed label that is not in the string table (`LABEL_EP`).
    Literal(&'static str),
    /// A number, drawn by the string's `%d` (or on its own when `text_id` is `None`).
    Number(i32),
    /// `current/max`, as HP and EP are drawn.
    Ratio { current: i32, max: i32 },
    /// `%d:%02d`: minutes and seconds of the play time (string 46).
    Clock { minutes: i32, seconds: i32 },
    /// `%s LVL %d` (string 40): the name's string id and the level.
    NameLevel { name_text: u16, level: i32 },
    /// An icon from `Icon`.
    Icon(Icon),
    /// A technique by its record index. Its name is not decoded (open).
    Technique(u8),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrawLine {
    pub text_id: Option<u16>,
    pub value: LineValue,
    pub x: i32,
    pub y: i32,
    pub font: Font,
    pub align: Align,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PauseView {
    pub tab: PauseTab,
    /// True while the Skills sub-screen is open (only on the Status tab).
    pub skills: bool,
    pub lines: Vec<DrawLine>,
    pub rects: Vec<Rect>,
    /// Index into the technique list of the skill under the cursor, when `skills` is set.
    pub skill_cursor: Option<usize>,
    /// The Options tab's labels and option value bars (empty on the other tabs). The caller draws
    /// them with the same code as the title's Options page.
    pub options_text: Vec<TextItem>,
    pub options_rows: Vec<ValueRow>,
}

/// One owned item the Equip list can offer (`PauseMenu::with_owned_equipment`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwnedEquipment {
    /// The item id (its index in the item table, the word a record stores in its slot).
    pub item: u16,
    /// The equip slot of the item (0 body, 1 hands, 2 feet, 3 accessories).
    pub slot: usize,
    /// The item's name string id.
    pub name_text: u16,
}

/// The two tabs of the Inventory page (`SUPPLIES` and `STORY ITEMS`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryTab {
    Supplies,
    StoryItems,
}

impl InventoryTab {
    fn other(self) -> Self {
        match self {
            Self::Supplies => Self::StoryItems,
            Self::StoryItems => Self::Supplies,
        }
    }
}

/// One line of the Inventory: an item the state holds at least one copy of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InventoryRow {
    /// The supply id (the count byte's index).
    pub item: u16,
    /// The name's string table id.
    pub name_text: u16,
    /// The copies held (never zero: an item with no copies is not listed).
    pub count: u8,
    pub tab: InventoryTab,
    /// True when the item has a use script that consumes a copy (A uses it).
    pub usable: bool,
}

/// The Inventory page: the tab, the cursor over the visible rows, the rows and the use waiting to
/// be applied.
#[derive(Clone, Debug, Eq, PartialEq)]
struct InventoryState {
    tab: InventoryTab,
    cursor: usize,
    rows: Vec<InventoryRow>,
    pending: Option<u16>,
}

impl InventoryState {
    fn new() -> Self {
        Self {
            tab: InventoryTab::Supplies,
            cursor: 0,
            rows: Vec::new(),
            pending: None,
        }
    }

    fn visible(&self) -> Vec<InventoryRow> {
        self.rows
            .iter()
            .copied()
            .filter(|row| row.tab == self.tab)
            .collect()
    }
}

/// The Equip page: the slot cursor, the open list and the choice waiting to be applied.
#[derive(Clone, Debug, Eq, PartialEq)]
struct EquipState {
    /// The selected slot row (0..SLOT_COUNT). Down is confirmed; Up is inferred.
    cursor: usize,
    /// True while the list of the selected slot is open (A on a slot, confirmed).
    list_open: bool,
    /// The selected entry of the open list.
    list_cursor: usize,
    /// Cached name string ids of the owned items in the selected slot.
    list_entries: Vec<u16>,
    /// The name string id of the item in each slot.
    names: [u16; SLOT_COUNT],
    /// The `(slot, item)` picked from the list, waiting for `PauseMenu::apply_equip_choice`.
    pending: Option<(usize, u16)>,
}

impl EquipState {
    fn new() -> Self {
        Self {
            cursor: 0,
            list_open: false,
            list_cursor: 0,
            list_entries: Vec::new(),
            names: PLACEHOLDER_NAME_TEXT,
            pending: None,
        }
    }
}

/// Values copied from the active record when the menu opens.
#[derive(Clone, Debug, Eq, PartialEq)]
struct StatusValues {
    character: u8,
    stats: PlayerStats,
    level: u8,
    next_level_xp: u32,
    play_time: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PauseMenu {
    tab: PauseTab,
    status: StatusValues,
    techniques: Vec<u8>,
    /// Unlocked technique indices widened to `u16` for native renderers.
    technique_ids: Vec<u16>,
    /// The name string id of each technique in `techniques` (`with_techniques`); empty until set.
    technique_names: Vec<Option<u16>>,
    goals: Vec<u16>,
    completed: Vec<u16>,
    completed_tab: bool,
    journal_cursor: usize,
    zenie: Option<u32>,
    skills_open: bool,
    skill_cursor: usize,
    equip: EquipState,
    owned: Vec<OwnedEquipment>,
    inventory: InventoryState,
    /// The Options tab's list and values (`0x080498F0`).
    options: MenuState,
    /// Sound effects played since the last `take_sounds`, as sound-effect bank entries.
    sounds: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PauseMenuError {
    /// The active record index is past the nine records of the state.
    NoActiveRecord { index: u8 },
}

impl std::fmt::Display for PauseMenuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoActiveRecord { index } => write!(f, "no record {index} for the pause menu"),
        }
    }
}

impl PauseMenu {
    /// Opens the menu on the Status page with the active record (`GameState::active_record`).
    /// The level comes from the XP table (`CombatTables::level_from_xp`); the next-level XP from
    /// `CombatTables::xp_to_next_level`.
    pub fn new(state: &GameState, tables: &CombatTables) -> Result<Self, PauseMenuError> {
        let index = usize::from(state.active_record);
        let record = state
            .records
            .get(index)
            .ok_or(PauseMenuError::NoActiveRecord {
                index: state.active_record,
            })?;
        let stats = record.stats();
        let status = StatusValues {
            character: record.character(),
            level: tables.level_from_xp(stats.exp),
            next_level_xp: tables.xp_to_next_level(stats.exp),
            stats,
            play_time: state.play_time,
        };
        let techniques = record.techniques().to_vec();
        let technique_ids = techniques.iter().copied().map(u16::from).collect();
        Ok(Self {
            tab: PauseTab::Status,
            status,
            techniques,
            technique_ids,
            technique_names: Vec::new(),
            goals: Vec::new(),
            completed: Vec::new(),
            completed_tab: false,
            journal_cursor: 0,
            zenie: None,
            skills_open: false,
            skill_cursor: 0,
            equip: EquipState::new(),
            owned: Vec::new(),
            inventory: InventoryState::new(),
            options: MenuState::new(MenuScreen::PauseOptions, OptionsRecord::default()),
            sounds: Vec::new(),
        })
    }

    /// Takes the stats and the slot names from the active record with its items applied
    /// (`items::effective_stats`). Until this is called the Status and Equip pages show the base
    /// stats and the placeholder names, which is what a new game has (the placeholders carry no
    /// bytes, so the two agree there). Whether the original's pages read the effective words is
    /// **inferred** (docs/re/pause-menu.md).
    pub fn with_equipment(
        mut self,
        state: &GameState,
        items: &ItemTable,
    ) -> Result<Self, PauseMenuError> {
        let index = usize::from(state.active_record);
        let record = state
            .records
            .get(index)
            .ok_or(PauseMenuError::NoActiveRecord {
                index: state.active_record,
            })?;
        self.status.stats = effective_stats(record, items);
        self.equip.names = slot_names(record, items);
        Ok(self)
    }

    /// Sets the items the Equip list offers. The owned list is not decoded (open), so the caller
    /// supplies it. Placeholders and ids past the table are dropped.
    pub fn with_owned_equipment(mut self, items: &ItemTable, owned: &[u16]) -> Self {
        self.owned = owned
            .iter()
            .filter_map(|&id| {
                let entry = items.item(id)?;
                (!entry.is_none()).then_some(OwnedEquipment {
                    item: id,
                    slot: usize::from(entry.slot),
                    name_text: entry.name_id,
                })
            })
            .collect();
        self.refresh_equip_list_entries();
        self
    }

    /// Names the Skills page's techniques from the table (their string-table name ids). A technique
    /// the table does not hold keeps the technique-number line.
    pub fn with_techniques(mut self, table: &TechniqueTable) -> Self {
        self.technique_names = self
            .techniques
            .iter()
            .map(|number| table.get(*number).map(Technique::name_id))
            .collect();
        self
    }

    /// Lists the supplies and story items the state holds (`inventory_rows`). Without this the
    /// Inventory page shows its empty message.
    pub fn with_inventory(mut self, state: &GameState, table: &SupplyTable) -> Self {
        self.inventory.rows = inventory_rows(state, table);
        self.inventory.cursor = 0;
        self
    }

    /// The Inventory tab shown.
    pub fn inventory_tab(&self) -> InventoryTab {
        self.inventory.tab
    }

    /// The cursor over the rows of the shown tab.
    pub fn inventory_cursor(&self) -> usize {
        self.inventory.cursor
    }

    /// The rows of the shown tab, in id order.
    pub fn inventory_rows(&self) -> Vec<InventoryRow> {
        self.inventory.visible()
    }

    /// The supply chosen with A and not yet applied.
    pub fn pending_supply(&self) -> Option<u16> {
        self.inventory.pending
    }

    /// Applies the supply chosen with A: runs its use on the active record (`use_supply`), then
    /// refreshes the rows and the Status values. Returns None when nothing was chosen.
    ///
    /// # Errors
    /// Fails when the supply cannot be used (see `UseError`); the state is then unchanged.
    pub fn apply_supply_choice(
        &mut self,
        state: &mut GameState,
        items: &ItemTable,
        table: &SupplyTable,
    ) -> Result<Option<SupplyUse>, UseError> {
        let Some(item) = self.inventory.pending.take() else {
            return Ok(None);
        };
        let used = use_supply(state, table, items, item)?;
        self.inventory.rows = inventory_rows(state, table);
        self.clamp_inventory_cursor();
        if let Some(record) = state.records.get(usize::from(state.active_record)) {
            self.status.stats = effective_stats(record, items);
        }
        Ok(Some(used))
    }

    fn clamp_inventory_cursor(&mut self) {
        let count = self.inventory.visible().len();
        self.inventory.cursor = self.inventory.cursor.min(count.saturating_sub(1));
    }

    /// The selected Equip slot row.
    pub fn equip_cursor(&self) -> usize {
        self.equip.cursor
    }

    /// True while the list of the selected slot is open.
    pub fn equip_list_open(&self) -> bool {
        self.equip.list_open
    }

    /// The `(slot, item)` chosen from the list and not yet applied.
    pub fn pending_equip(&self) -> Option<(usize, u16)> {
        self.equip.pending
    }

    /// Applies the choice waiting in the Equip list: writes the item into the active record's
    /// slot (`equip_item`) and refreshes the stats and names. Returns false when nothing was chosen.
    pub fn apply_equip_choice(
        &mut self,
        state: &mut GameState,
        items: &ItemTable,
    ) -> Result<bool, EquipError> {
        let Some((slot, item)) = self.equip.pending.take() else {
            return Ok(false);
        };
        equip_item(state, items, slot, item)?;
        let record = active_record(state)?;
        self.status.stats = effective_stats(record, items);
        self.equip.names = slot_names(record, items);
        Ok(true)
    }

    /// Sets the ZENIE value. The state has no zenie field that is decoded (open), so the caller
    /// supplies it. Without it the ZENIE line has no number.
    pub fn with_zenie(mut self, zenie: u32) -> Self {
        self.zenie = Some(zenie);
        self
    }

    /// Sets the Journal goals by string table id, for the caller that knows the story flags.
    pub fn with_goals(mut self, goals: Vec<u16>) -> Self {
        self.goals = goals;
        self
    }

    /// Sets the Journal's GOALS and COMPLETED GOALS lists from the story flags (`journal_from_flags`).
    pub fn with_journal(mut self, flags: &FlagSet) -> Self {
        let journal = journal_from_flags(flags);
        self.goals = journal.goals;
        self.completed = journal.completed;
        self
    }

    /// Shows the COMPLETED GOALS list instead of GOALS. The input that switches the tags is open
    /// (`docs/re/pause-menu.md`), so the caller chooses.
    pub fn with_completed_tab(mut self, shown: bool) -> Self {
        self.completed_tab = shown;
        self
    }

    /// The sound effects the menu played since the last call, as bank entries, in order.
    pub fn take_sounds(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.sounds)
    }

    pub fn tab(&self) -> PauseTab {
        self.tab
    }

    pub fn skills_open(&self) -> bool {
        self.skills_open
    }

    pub fn skill_cursor(&self) -> usize {
        self.skill_cursor
    }

    /// Character level derived from XP.
    pub fn level(&self) -> u16 {
        u16::from(self.status.level)
    }

    /// Effective player combat stats shown on Status & Equip.
    pub fn stats(&self) -> PlayerStats {
        self.status.stats
    }

    /// Current XP and XP required for the next level.
    pub fn xp(&self) -> (u32, u32) {
        (self.status.stats.exp, self.status.next_level_xp)
    }

    /// Total play time as `(minutes, seconds)`.
    pub fn play_time(&self) -> (u32, u32) {
        let clamped = self.status.play_time.max(0);
        let minutes = u32::try_from(clamped / 60).unwrap_or(0);
        let seconds = u32::try_from(clamped % 60).unwrap_or(0);
        (minutes, seconds)
    }

    /// Current Zenie balance (0 if unset).
    pub fn zenie(&self) -> u32 {
        self.zenie.unwrap_or(0)
    }

    /// Unlocked technique indices.
    pub fn techniques(&self) -> &[u16] {
        &self.technique_ids
    }

    /// Optional string-table name id for the technique at `idx`.
    pub fn technique_name_id(&self, idx: usize) -> Option<u16> {
        self.technique_names.get(idx).copied().flatten()
    }

    /// Name string ids for the four equipment slots.
    pub fn equip_slot_names(&self) -> [u16; SLOT_COUNT] {
        self.equip.names
    }

    /// Name string ids of owned equipment matching the currently selected slot.
    pub fn equip_list_entries(&self) -> &[u16] {
        &self.equip.list_entries
    }

    /// Selected cursor index inside the open Equip picker list.
    pub fn equip_list_cursor(&self) -> usize {
        self.equip.list_cursor
    }

    /// Whether the Journal is showing Completed Goals rather than Active Goals.
    pub fn journal_tab_completed(&self) -> bool {
        self.completed_tab
    }

    /// String-table ids of active Journal goals.
    pub fn journal_active_goals(&self) -> &[u16] {
        &self.goals
    }

    /// String-table ids of completed Journal goals.
    pub fn journal_completed_goals(&self) -> &[u16] {
        &self.completed
    }

    /// Selected row index inside the Journal list.
    pub fn journal_cursor(&self) -> usize {
        self.journal_cursor
    }

    /// Selected row index on the Options page (`0..5`).
    pub fn options_cursor(&self) -> usize {
        self.options.selected()
    }

    fn refresh_equip_list_entries(&mut self) {
        let slot = self.equip.cursor;
        self.equip.list_entries = self
            .owned
            .iter()
            .filter(|entry| entry.slot == slot)
            .map(|entry| entry.name_text)
            .collect();
    }

    /// Directly selects a top-level pause tab, closing any open Skills or Equip sub-lists.
    pub fn select_tab(&mut self, tab: PauseTab) {
        self.tab = tab;
        self.skills_open = false;
        self.equip.list_open = false;
        self.sounds.push(SoundEffect::Confirm.bank_index());
    }

    /// Opens or closes the Skills sub-screen on the Status tab.
    pub fn set_skills_open(&mut self, open: bool) {
        self.skills_open = open;
        if open {
            self.skill_cursor = 0;
        }
        self.sounds.push(SoundEffect::Confirm.bank_index());
    }

    /// Sets the selected skill cursor index on the Skills sub-screen.
    pub fn set_skill_cursor(&mut self, idx: usize) {
        if idx < self.techniques.len() {
            self.skill_cursor = idx;
            self.sounds.push(SoundEffect::Move.bank_index());
        }
    }

    /// Switches between Supplies and Story Items on the Inventory tab.
    pub fn set_inventory_tab(&mut self, tab: InventoryTab) {
        if self.inventory.tab != tab {
            self.inventory.tab = tab;
            self.inventory.cursor = 0;
            self.sounds.push(SoundEffect::Move.bank_index());
        }
    }

    /// Selects an Inventory row and triggers supply consumption if on the Supplies tab and usable.
    pub fn activate_inventory_row(&mut self, idx: usize) {
        let rows = self.inventory.visible();
        let Some(row) = rows.get(idx) else {
            return;
        };
        self.inventory.cursor = idx;
        if self.inventory.tab == InventoryTab::Supplies && row.usable {
            self.inventory.pending = Some(row.item);
            self.sounds.push(SoundEffect::Confirm.bank_index());
        } else {
            self.sounds.push(SoundEffect::Move.bank_index());
        }
    }

    /// Opens or closes the Equip picker sub-list directly.
    pub fn set_equip_list_open(&mut self, open: bool) {
        self.equip.list_open = open;
        if open {
            self.refresh_equip_list_entries();
            self.equip.list_cursor = 0;
        }
        self.sounds.push(SoundEffect::Move.bank_index());
    }

    /// Selects an Equip slot (opening its picker list) or picks an item from the open picker list.
    pub fn select_equip_row(&mut self, idx: usize) {
        if !self.equip.list_open {
            if idx < SLOT_COUNT {
                self.equip.cursor = idx;
                self.refresh_equip_list_entries();
                self.equip.list_open = true;
                self.equip.list_cursor = 0;
                self.sounds.push(SoundEffect::Confirm.bank_index());
            }
            return;
        }
        let slot = self.equip.cursor;
        let entries = self.owned_in_slot(slot);
        if let Some(entry) = entries.get(idx) {
            self.equip.list_cursor = idx;
            self.equip.pending = Some((slot, entry.item));
            self.equip.list_open = false;
            self.sounds.push(SoundEffect::Confirm.bank_index());
        }
    }

    /// Switches the Journal between Active Goals (`false`) and Completed Goals (`true`).
    pub fn set_journal_completed(&mut self, done: bool) {
        self.completed_tab = done;
        self.journal_cursor = 0;
        self.sounds.push(SoundEffect::Move.bank_index());
    }

    /// Selects a row on the Options tab (`0..5`).
    pub fn set_options_cursor(&mut self, idx: usize) {
        let target = idx.min(4);
        let opts = self.options.options();
        let mut next = MenuState::new(MenuScreen::PauseOptions, opts);
        let down = GameInput::from_current_bits(GameButton::Down.mask());
        let right = GameInput::from_current_bits(GameButton::Right.mask());
        let down_steps = target.min(3);
        for _ in 0..down_steps {
            let _ = next.step(&down);
        }
        if target == 4 {
            let _ = next.step(&right);
        }
        self.options = next;
        self.sounds.push(SoundEffect::Move.bank_index());
    }

    /// Sets music volume clamped to `0..=10` and updates the Options record.
    pub fn set_music_volume(&mut self, vol: u8) {
        let mut opts = self.options.options();
        opts.music_volume = vol.min(10);
        self.options.set_options(opts);
        self.sounds.push(SoundEffect::Move.bank_index());
    }

    /// Sets SFX volume clamped to `0..=10` and updates the Options record.
    pub fn set_sfx_volume(&mut self, vol: u8) {
        let mut opts = self.options.options();
        opts.sfx_volume = vol.min(10);
        self.options.set_options(opts);
        self.sounds.push(SoundEffect::Move.bank_index());
    }

    /// Sets text speed (`option0`) clamped to `0..=8` and updates the Options record.
    pub fn set_text_speed(&mut self, speed: u8) {
        let mut opts = self.options.options();
        opts.option0 = speed.min(crate::save::OPTION_MAX);
        self.options.set_options(opts);
        self.sounds.push(SoundEffect::Move.bank_index());
    }

    /// Advances one frame. B on a page closes the menu; on Skills it returns to Status. On Equip,
    /// B closes an open list first (inferred from the footer; not tested).
    pub fn step(&mut self, input: &GameInput) -> PauseOutcome {
        if self.skills_open {
            return self.step_skills(input);
        }
        if self.tab == PauseTab::Equip && self.equip.list_open {
            return self.step_equip_list(input);
        }
        if input.just_pressed(GameButton::L) {
            self.tab = neighbour_of(self.tab, false);
            self.sounds.push(SoundEffect::Confirm.bank_index());
        } else if input.just_pressed(GameButton::R) {
            self.tab = neighbour_of(self.tab, true);
            self.sounds.push(SoundEffect::Confirm.bank_index());
        }
        if self.tab == PauseTab::Options {
            let step = self.options.step(input);
            if let Some(sound) = step.sound {
                self.sounds.push(sound.bank_index());
            }
            match step.outcome {
                MenuOutcome::Credits => return PauseOutcome::Credits,
                MenuOutcome::Sleep => return PauseOutcome::Sleep,
                MenuOutcome::Leave => return PauseOutcome::Close,
                MenuOutcome::Stay
                | MenuOutcome::Enter(_)
                | MenuOutcome::SaveGameSelect
                | MenuOutcome::Multiplayer => {}
            }
        }
        if input.just_pressed(GameButton::B) {
            return PauseOutcome::Close;
        }
        if input.just_pressed(GameButton::A) && self.tab == PauseTab::Status {
            self.skills_open = true;
            self.skill_cursor = 0;
        }
        if self.tab == PauseTab::Equip {
            self.step_equip_slots(input);
        }
        if self.tab == PauseTab::Inventory {
            self.step_inventory(input);
        }
        PauseOutcome::Stay
    }

    /// Select switches between SUPPLIES and STORY ITEMS (inferred: the switch input is open in
    /// `docs/re/pause-menu.md`). Up and Down move the cursor over the shown rows (inferred; the
    /// list's motion is not traced). A uses the selected supply when it has a use script.
    fn step_inventory(&mut self, input: &GameInput) {
        if input.just_pressed(GameButton::Select) {
            self.inventory.tab = self.inventory.tab.other();
            self.inventory.cursor = 0;
            return;
        }
        let rows = self.inventory.visible();
        if input.just_pressed(GameButton::Down) && self.inventory.cursor + 1 < rows.len() {
            self.inventory.cursor += 1;
        } else if input.just_pressed(GameButton::Up) && self.inventory.cursor > 0 {
            self.inventory.cursor -= 1;
        }
        if input.just_pressed(GameButton::A)
            && let Some(row) = rows.get(self.inventory.cursor)
            && row.usable
        {
            self.inventory.pending = Some(row.item);
        }
    }

    /// Down and Up move the slot cursor (Down confirmed on the frames at 9500 and 9600; Up inferred).
    /// A opens the list of the selected slot (confirmed: the message shows with nothing owned).
    fn step_equip_slots(&mut self, input: &GameInput) {
        if input.just_pressed(GameButton::Down) && self.equip.cursor + 1 < SLOT_COUNT {
            self.equip.cursor += 1;
            self.refresh_equip_list_entries();
        } else if input.just_pressed(GameButton::Up) && self.equip.cursor > 0 {
            self.equip.cursor -= 1;
            self.refresh_equip_list_entries();
        }
        if input.just_pressed(GameButton::A) {
            self.refresh_equip_list_entries();
            self.equip.list_open = true;
            self.equip.list_cursor = 0;
        }
    }

    /// Up and Down move through the owned items of the slot (inferred). A picks the entry and
    /// closes the list (inferred: the list has no frame with an entry). B closes the list
    /// (inferred from the footer's Cancel).
    fn step_equip_list(&mut self, input: &GameInput) -> PauseOutcome {
        if input.just_pressed(GameButton::B) {
            self.equip.list_open = false;
            return PauseOutcome::Stay;
        }
        let slot = self.equip.cursor;
        let count = self.owned_in_slot(slot).len();
        if input.just_pressed(GameButton::Down) && self.equip.list_cursor + 1 < count {
            self.equip.list_cursor += 1;
        } else if input.just_pressed(GameButton::Up) && self.equip.list_cursor > 0 {
            self.equip.list_cursor -= 1;
        }
        if input.just_pressed(GameButton::A)
            && let Some(entry) = self.owned_in_slot(slot).get(self.equip.list_cursor)
        {
            self.equip.pending = Some((slot, entry.item));
            self.equip.list_open = false;
        }
        PauseOutcome::Stay
    }

    fn owned_in_slot(&self, slot: usize) -> Vec<OwnedEquipment> {
        self.owned
            .iter()
            .copied()
            .filter(|entry| entry.slot == slot)
            .collect()
    }

    fn step_skills(&mut self, input: &GameInput) -> PauseOutcome {
        if input.just_pressed(GameButton::B) {
            self.skills_open = false;
            return PauseOutcome::Stay;
        }
        let count = self.techniques.len();
        if count == 0 {
            return PauseOutcome::Stay;
        }
        // Left and Right move between the columns, Up and Down between the rows (inferred from
        // the two-column grid; Right is confirmed on the frames).
        if input.just_pressed(GameButton::Right) && self.skill_cursor + 1 < count {
            if self.skill_cursor % SKILL_COLUMNS != SKILL_COLUMNS - 1 {
                self.skill_cursor += 1;
            }
        } else if input.just_pressed(GameButton::Left)
            && !self.skill_cursor.is_multiple_of(SKILL_COLUMNS)
        {
            self.skill_cursor -= 1;
        } else if input.just_pressed(GameButton::Down) && self.skill_cursor + SKILL_COLUMNS < count
        {
            self.skill_cursor += SKILL_COLUMNS;
        } else if input.just_pressed(GameButton::Up) && self.skill_cursor >= SKILL_COLUMNS {
            self.skill_cursor -= SKILL_COLUMNS;
        }
        PauseOutcome::Stay
    }

    /// Describes the current page. The tab strip is common to every page; the page body follows.
    pub fn view(&self) -> PauseView {
        let mut lines = Vec::new();
        let mut rects = Vec::new();
        self.push_tab_strip(&mut lines);
        match self.tab {
            PauseTab::Status if self.skills_open => self.push_skills(&mut lines),
            PauseTab::Status => self.push_status(&mut lines, &mut rects),
            PauseTab::Journal => self.push_journal(&mut lines),
            PauseTab::Inventory => self.push_inventory(&mut lines),
            PauseTab::Equip => self.push_equip(&mut lines),
            PauseTab::Options => {}
        }
        self.push_footer(&mut lines);
        let (options_text, options_rows) = if self.tab == PauseTab::Options {
            (self.options.text(), self.options.value_rows())
        } else {
            (Vec::new(), Vec::new())
        };
        PauseView {
            tab: self.tab,
            skills: self.skills_open,
            lines,
            rects,
            skill_cursor: self.skills_open.then_some(self.skill_cursor),
            options_text,
            options_rows,
        }
    }

    /// The option values the Options tab shows and changes.
    pub fn options(&self) -> OptionsRecord {
        self.options.options()
    }

    /// Sets the option values the Options tab starts from (the saved record).
    pub fn set_options(&mut self, options: OptionsRecord) {
        self.options.set_options(options);
    }

    fn push_tab_strip(&self, lines: &mut Vec<DrawLine>) {
        let left = neighbour_of(self.tab, false);
        let right = neighbour_of(self.tab, true);
        lines.push(icon_line(
            Icon::TabLeft,
            TAB_ICON_LEFT_X,
            TAB_ICON_Y,
            Align::Left,
        ));
        lines.push(text_line(
            left.title_text(),
            TAB_LABEL_LEFT_X,
            TAB_LABEL_Y,
            Font::Small,
            Align::Left,
        ));
        lines.push(text_line(
            self.tab.title_text(),
            TITLE_CENTRE_X,
            TITLE_Y,
            Font::Large,
            Align::Centre,
        ));
        lines.push(text_line(
            right.title_text(),
            TAB_LABEL_RIGHT_X,
            TAB_LABEL_Y,
            Font::Small,
            Align::Right,
        ));
        lines.push(icon_line(
            Icon::TabRight,
            TAB_ICON_RIGHT_X,
            TAB_ICON_Y,
            Align::Left,
        ));
    }

    fn push_footer(&self, lines: &mut Vec<DrawLine>) {
        if matches!(self.tab, PauseTab::Inventory | PauseTab::Equip) || self.skills_open {
            lines.push(icon_line(
                Icon::ButtonA,
                FOOTER_LEFT_ICON_X,
                FOOTER_ICON_Y,
                Align::Left,
            ));
            lines.push(text_line(
                TEXT_SELECT,
                FOOTER_LEFT_TEXT_X,
                FOOTER_TEXT_Y,
                Font::Small,
                Align::Left,
            ));
            lines.push(icon_line(
                Icon::ButtonB,
                FOOTER_SECOND_ICON_X,
                FOOTER_ICON_Y,
                Align::Left,
            ));
            lines.push(text_line(
                TEXT_CANCEL,
                FOOTER_SECOND_TEXT_X,
                FOOTER_TEXT_Y,
                Font::Small,
                Align::Left,
            ));
        } else if self.tab == PauseTab::Status {
            lines.push(icon_line(
                Icon::ButtonB,
                FOOTER_LEFT_ICON_X,
                FOOTER_ICON_Y,
                Align::Left,
            ));
            lines.push(text_line(
                TEXT_CANCEL,
                FOOTER_LEFT_TEXT_X,
                FOOTER_TEXT_Y,
                Font::Small,
                Align::Left,
            ));
            lines.push(icon_line(
                Icon::ButtonA,
                FOOTER_RIGHT_ICON_X,
                FOOTER_ICON_Y,
                Align::Left,
            ));
            lines.push(text_line(
                TEXT_SKILLS,
                FOOTER_RIGHT_TEXT_X,
                FOOTER_TEXT_Y,
                Font::Small,
                Align::Left,
            ));
        } else {
            lines.push(icon_line(
                Icon::ButtonB,
                FOOTER_LEFT_ICON_X,
                FOOTER_ICON_Y,
                Align::Left,
            ));
            lines.push(text_line(
                TEXT_CANCEL,
                FOOTER_LEFT_TEXT_X,
                FOOTER_TEXT_Y,
                Font::Small,
                Align::Left,
            ));
        }
    }

    fn push_status(&self, lines: &mut Vec<DrawLine>, rects: &mut Vec<Rect>) {
        let status = &self.status;
        let stats = &status.stats;
        lines.push(icon_line(
            Icon::Portrait {
                character: status.character,
            },
            PORTRAIT_X,
            PORTRAIT_Y,
            Align::Left,
        ));
        lines.push(text_line(
            TEXT_NAME_TAG,
            NAME_TAG_X,
            NAME_TAG_Y,
            Font::Small,
            Align::Left,
        ));
        lines.push(DrawLine {
            text_id: Some(TEXT_NAME_LEVEL),
            value: LineValue::NameLevel {
                name_text: TEXT_NAME_TAG,
                level: i32::from(status.level),
            },
            x: NAME_LEVEL_X,
            y: NAME_LEVEL_Y,
            font: Font::Large,
            align: Align::Left,
        });
        lines.push(DrawLine {
            text_id: Some(TEXT_HP),
            value: LineValue::Blank,
            x: LEFT_COLUMN_X,
            y: STATUS_ROW_Y,
            font: Font::Small,
            align: Align::Left,
        });
        lines.push(value_line(
            LineValue::Ratio {
                current: i32::from(stats.hp),
                max: i32::from(stats.max_hp),
            },
            LEFT_VALUE_X,
            STATUS_ROW_Y,
        ));
        lines.push(DrawLine {
            text_id: None,
            value: LineValue::Literal(LABEL_EP),
            x: LEFT_COLUMN_X,
            y: STATUS_ROW_Y + ROW_PITCH,
            font: Font::Small,
            align: Align::Left,
        });
        lines.push(value_line(
            LineValue::Ratio {
                current: i32::from(stats.ki),
                max: i32::from(stats.max_ki),
            },
            LEFT_VALUE_X,
            STATUS_ROW_Y + ROW_PITCH,
        ));
        lines.push(text_with_number(
            TEXT_XP,
            i32::try_from(stats.exp).unwrap_or(i32::MAX),
            LEFT_COLUMN_X,
            STATUS_ROW_Y + 2 * ROW_PITCH,
        ));
        lines.push(text_with_number(
            TEXT_NEXT_LEVEL,
            i32::try_from(status.next_level_xp).unwrap_or(i32::MAX),
            LEFT_COLUMN_X,
            STATUS_ROW_Y + 3 * ROW_PITCH,
        ));
        if let Some(zenie) = self.zenie {
            lines.push(text_with_number(
                TEXT_ZENIE,
                i32::try_from(zenie).unwrap_or(i32::MAX),
                LEFT_COLUMN_X,
                STATUS_ROW_Y + 4 * ROW_PITCH,
            ));
        } else {
            lines.push(text_line(
                TEXT_ZENIE,
                LEFT_COLUMN_X,
                STATUS_ROW_Y + 4 * ROW_PITCH,
                Font::Small,
                Align::Left,
            ));
        }
        lines.push(DrawLine {
            text_id: Some(TEXT_TIME),
            value: LineValue::Clock {
                minutes: status.play_time / 60,
                seconds: status.play_time % 60,
            },
            x: LEFT_COLUMN_X,
            y: STATUS_ROW_Y + 5 * ROW_PITCH,
            font: Font::Small,
            align: Align::Left,
        });
        // The rows are STR, POW, END, SPD. The POW row shows `endurance` and the END row shows
        // `power`: the frame at 9250 reads POW 27 and END 26, the reverse of the names in
        // `combat.rs` (power = 26). Which field is which is open; see docs/re/pause-menu.md.
        for (row, (text, value)) in [
            (TEXT_STR, stats.strength),
            (TEXT_POW, stats.endurance),
            (TEXT_END, stats.power),
            (TEXT_SPD, stats.speed),
        ]
        .into_iter()
        .enumerate()
        {
            let y = STATS_ROW_Y + i32::try_from(row).unwrap_or_default() * ROW_PITCH;
            lines.push(text_line(text, RIGHT_COLUMN_X, y, Font::Small, Align::Left));
            lines.push(DrawLine {
                text_id: None,
                value: LineValue::Number(i32::from(value)),
                x: RIGHT_VALUE_RIGHT_X,
                y,
                font: Font::Small,
                align: Align::Right,
            });
        }
        rects.push(Rect {
            x: DIVIDER_X,
            y: DIVIDER_Y,
            width: 2,
            height: DIVIDER_HEIGHT,
        });
        rects.push(Rect {
            x: PORTRAIT_X,
            y: PORTRAIT_Y,
            width: PORTRAIT_WIDTH,
            height: PORTRAIT_HEIGHT,
        });
        rects.push(Rect {
            x: NAME_TAG_X,
            y: NAME_TAG_Y,
            width: 29,
            height: 10,
        });
    }

    /// Equip: four slot rows with the orange cursor, and the STR, POW, END, SPD panel (confirmed on
    /// the frames). With the list open the page shows the list alone: the message when nothing is owned
    /// for the slot (confirmed), else the owned names (layout inferred).
    fn push_equip(&self, lines: &mut Vec<DrawLine>) {
        if self.equip.list_open {
            let entries = self.owned_in_slot(self.equip.cursor);
            if entries.is_empty() {
                lines.push(text_line(
                    TEXT_NO_EQUIPMENT,
                    EQUIP_MESSAGE_CENTRE_X,
                    EQUIP_MESSAGE_Y,
                    Font::Small,
                    Align::Centre,
                ));
            }
            for (row, entry) in entries.iter().enumerate() {
                let y = EQUIP_NAME_Y + pitch_offset(row, EQUIP_ROW_PITCH);
                if row == self.equip.list_cursor {
                    lines.push(icon_line(
                        Icon::EquipCursor,
                        EQUIP_CURSOR_X,
                        y - 1,
                        Align::Left,
                    ));
                }
                lines.push(text_line(
                    entry.name_text,
                    EQUIP_NAME_X,
                    y,
                    Font::Small,
                    Align::Left,
                ));
            }
            return;
        }
        for (slot, name) in self.equip.names.iter().enumerate() {
            let y = EQUIP_NAME_Y + pitch_offset(slot, EQUIP_ROW_PITCH);
            if slot == self.equip.cursor {
                lines.push(icon_line(
                    Icon::EquipCursor,
                    EQUIP_CURSOR_X,
                    y - 1,
                    Align::Left,
                ));
            }
            lines.push(text_line(*name, EQUIP_NAME_X, y, Font::Small, Align::Left));
        }
        // The labels and values use the Status page's order: the POW row shows `endurance` and
        // the END row shows `power` (see push_status and docs/re/pause-menu.md).
        let stats = &self.status.stats;
        for (row, (text, value)) in [
            (TEXT_STR, stats.strength),
            (TEXT_POW, stats.endurance),
            (TEXT_END, stats.power),
            (TEXT_SPD, stats.speed),
        ]
        .into_iter()
        .enumerate()
        {
            let y = EQUIP_STAT_Y + pitch_offset(row, ROW_PITCH);
            lines.push(text_line(
                text,
                EQUIP_STAT_LABEL_X,
                y,
                Font::Small,
                Align::Left,
            ));
            lines.push(DrawLine {
                text_id: None,
                value: LineValue::Number(i32::from(value)),
                x: EQUIP_STAT_VALUE_RIGHT_X,
                y,
                font: Font::Small,
                align: Align::Right,
            });
        }
    }

    fn push_skills(&self, lines: &mut Vec<DrawLine>) {
        for (index, technique) in self.techniques.iter().enumerate() {
            let column = index % SKILL_COLUMNS;
            let row = index / SKILL_COLUMNS;
            let centre = SKILL_COLUMN_CENTRE_X
                .get(column)
                .copied()
                .unwrap_or_default();
            let top = SKILL_ROW_NAME_Y.get(row).copied().unwrap_or_default();
            let named = self.technique_names.get(index).copied().flatten();
            let (text_id, value) = match named {
                Some(name_id) => (Some(name_id), LineValue::Blank),
                None => (None, LineValue::Technique(*technique)),
            };
            lines.push(DrawLine {
                text_id,
                value,
                x: centre,
                y: top,
                font: Font::Small,
                align: Align::Centre,
            });
        }
    }

    fn push_journal(&self, lines: &mut Vec<DrawLine>) {
        lines.push(text_line(
            TEXT_GOALS,
            GOALS_TAG_X,
            TAG_Y,
            Font::Small,
            Align::Left,
        ));
        lines.push(text_line(
            TEXT_COMPLETED_GOALS,
            COMPLETED_TAG_X,
            TAG_Y,
            Font::Small,
            Align::Left,
        ));
        let rows = if self.completed_tab {
            &self.completed
        } else {
            &self.goals
        };
        for (row, goal) in rows.iter().enumerate() {
            let offset = i32::try_from(row).unwrap_or_default() * GOAL_PITCH;
            lines.push(icon_line(
                Icon::GoalStar,
                GOAL_STAR_X,
                GOAL_STAR_Y + offset,
                Align::Left,
            ));
            lines.push(text_line(
                *goal,
                GOAL_TEXT_X,
                GOAL_TEXT_Y + offset,
                Font::Small,
                Align::Left,
            ));
        }
    }

    fn push_inventory(&self, lines: &mut Vec<DrawLine>) {
        lines.push(text_line(
            TEXT_SUPPLIES,
            SUPPLIES_TAG_X,
            TAG_Y,
            Font::Small,
            Align::Left,
        ));
        lines.push(text_line(
            TEXT_STORY_ITEMS,
            STORY_TAG_X,
            TAG_Y,
            Font::Small,
            Align::Left,
        ));
        let rows = self.inventory.visible();
        if rows.is_empty() {
            lines.push(text_line(
                TEXT_NO_SUPPLIES,
                TITLE_CENTRE_X,
                NO_SUPPLIES_Y,
                Font::Small,
                Align::Centre,
            ));
            return;
        }
        let cursor = self.inventory.cursor;
        let top = (cursor + 1).saturating_sub(INVENTORY_ROWS);
        for (index, row) in rows.iter().enumerate().skip(top).take(INVENTORY_ROWS) {
            let y = EQUIP_NAME_Y + pitch_offset(index - top, EQUIP_ROW_PITCH);
            if index == cursor {
                lines.push(icon_line(
                    Icon::EquipCursor,
                    EQUIP_CURSOR_X,
                    y - 1,
                    Align::Left,
                ));
            }
            lines.push(text_line(
                row.name_text,
                EQUIP_NAME_X,
                y,
                Font::Small,
                Align::Left,
            ));
            lines.push(DrawLine {
                text_id: None,
                value: LineValue::Number(i32::from(row.count)),
                x: INVENTORY_COUNT_RIGHT_X,
                y,
                font: Font::Small,
                align: Align::Right,
            });
        }
    }
}

/// The Inventory's lines from the state: every supply id with at least one copy, in id order.
fn inventory_rows(state: &GameState, table: &SupplyTable) -> Vec<InventoryRow> {
    table
        .supplies()
        .iter()
        .filter_map(|supply| {
            let count = state.supply_count(supply.id).unwrap_or(0);
            (count > 0).then_some(InventoryRow {
                item: supply.id,
                name_text: supply.name_id,
                count,
                tab: match supply.tab {
                    SupplyTab::Supplies => InventoryTab::Supplies,
                    SupplyTab::Story => InventoryTab::StoryItems,
                },
                usable: supply.effect.consumes,
            })
        })
        .collect()
}

fn pitch_offset(index: usize, pitch: i32) -> i32 {
    i32::try_from(index).unwrap_or_default() * pitch
}

fn active_record(state: &GameState) -> Result<&PlayerRecord, EquipError> {
    state
        .records
        .get(usize::from(state.active_record))
        .ok_or(EquipError::NoActiveRecord {
            index: state.active_record,
        })
}

/// The name string id of each slot's item in `record` (the placeholder for an empty slot).
fn slot_names(record: &PlayerRecord, items: &ItemTable) -> [u16; SLOT_COUNT] {
    let mut names = PLACEHOLDER_NAME_TEXT;
    for (slot, name) in names.iter_mut().enumerate() {
        let item = record
            .equipped_item(slot)
            .and_then(|word| u16::try_from(word).ok())
            .and_then(|id| items.item(id));
        if let Some(entry) = item {
            *name = entry.name_id;
        }
    }
    names
}

/// Why an equip change was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EquipError {
    /// The slot is past the four equip slots.
    Slot { slot: usize },
    /// The item is not in the table, or it belongs to another slot.
    ItemSlot { item: u16, slot: usize },
    /// The active record index is past the records.
    NoActiveRecord { index: u8 },
}

impl std::fmt::Display for EquipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Slot { slot } => write!(f, "equip slot {slot} is past the four slots"),
            Self::ItemSlot { item, slot } => write!(f, "item {item} does not fit slot {slot}"),
            Self::NoActiveRecord { index } => write!(f, "no record {index} to equip"),
        }
    }
}

impl std::error::Error for EquipError {}

/// Writes item `item` into equip slot `slot` of the active record (`PlayerRecord::set_equipped_item`,
/// the word at `+0x3C + 4 * slot`). The item must be in the table and belong to `slot`. The
/// slot's own placeholder id is accepted and empties the slot (inferred: the list never offers it).
pub fn equip_item(
    state: &mut GameState,
    items: &ItemTable,
    slot: usize,
    item: u16,
) -> Result<(), EquipError> {
    if slot >= SLOT_COUNT {
        return Err(EquipError::Slot { slot });
    }
    if items
        .item(item)
        .is_none_or(|entry| usize::from(entry.slot) != slot)
    {
        return Err(EquipError::ItemSlot { item, slot });
    }
    let index = usize::from(state.active_record);
    let record = state
        .records
        .get_mut(index)
        .ok_or(EquipError::NoActiveRecord {
            index: state.active_record,
        })?;
    if record.set_equipped_item(slot, u32::from(item)) {
        Ok(())
    } else {
        Err(EquipError::Slot { slot })
    }
}

fn neighbour_of(tab: PauseTab, forward: bool) -> PauseTab {
    let count = TAB_ORDER.len();
    let index = tab.index();
    let next = if forward {
        (index + 1) % count
    } else {
        (index + count - 1) % count
    };
    TAB_ORDER[next]
}

fn text_line(text: u16, x: i32, y: i32, font: Font, align: Align) -> DrawLine {
    DrawLine {
        text_id: Some(text),
        value: LineValue::Blank,
        x,
        y,
        font,
        align,
    }
}

fn text_with_number(text: u16, number: i32, x: i32, y: i32) -> DrawLine {
    DrawLine {
        text_id: Some(text),
        value: LineValue::Number(number),
        x,
        y,
        font: Font::Small,
        align: Align::Left,
    }
}

fn value_line(value: LineValue, x: i32, y: i32) -> DrawLine {
    DrawLine {
        text_id: None,
        value,
        x,
        y,
        font: Font::Small,
        align: Align::Left,
    }
}

fn icon_line(icon: Icon, x: i32, y: i32, align: Align) -> DrawLine {
    DrawLine {
        text_id: None,
        value: LineValue::Icon(icon),
        x,
        y,
        font: Font::Small,
        align,
    }
}

/// Base scene vtable shared by all pause-menu pages (`0x0804920C`).
pub const PAUSE_BASE_VTABLE: u32 = 0x0804_920C;
/// Pause Status page vtable (`0x08049758`, `vt[8]=0x08015516`, `vt[9]=0x080154D4`).
pub const PAUSE_STATUS_VTABLE: u32 = 0x0804_9758;
/// Pause Journal page vtable (`0x080498C4`, ctor `0x08014188`, `vt[8]=0x08014588`).
pub const PAUSE_JOURNAL_VTABLE: u32 = 0x0804_98C4;
/// Pause Inventory page vtable (`0x08049D48`, ctor `0x08016524`, `vt[8]=0x08016AA8`).
pub const PAUSE_INVENTORY_VTABLE: u32 = 0x0804_9D48;
/// Pause Equip slot page vtable (`0x08049588`, `vt[1]=0x08016CE8`, `vt[8]=0x08016FC4`).
pub const PAUSE_EQUIP_VTABLE: u32 = 0x0804_9588;
/// Pause Options page vtable (`0x080498F0`, `vt[1]=0x080147B8`, `vt[8]=0x08014AC8`).
pub const PAUSE_OPTIONS_VTABLE: u32 = 0x0804_98F0;
/// Equip List sub-screen vtable (`0x0804A8F4`, ctor `0x0801D674`, `vt[8]=0x0801DCD4`).
pub const EQUIP_LIST_VTABLE: u32 = 0x0804_A8F4;

/// Confirmed pause-menu SFX bank indices (`(addr - 0x083192A8) / 12`).
pub const PAUSE_SFX_MOVE: usize = 39;
pub const PAUSE_SFX_CONFIRM: usize = 40;
pub const PAUSE_SFX_STAT_COMMIT: usize = 41;

/// Confirmed string IDs for the Equip choice modal (`0x0801D294`) and Inventory empty states.
pub const TEXT_EQUIP_TO: u16 = 70;
pub const TEXT_UNEQUIP_FROM: u16 = 71;
pub const TEXT_DROP: u16 = 72;
pub const TEXT_CANT_DROP_HERE: u16 = 74;
pub const TEXT_NO_STORY_ITEMS: u16 = 76;
pub const TEXT_USE: u16 = 77;

impl PauseTab {
    /// Confirmed GBA ROM vtable address for this pause-menu page.
    #[must_use]
    pub const fn rom_vtable(self) -> u32 {
        match self {
            Self::Journal => PAUSE_JOURNAL_VTABLE,
            Self::Status => PAUSE_STATUS_VTABLE,
            Self::Inventory => PAUSE_INVENTORY_VTABLE,
            Self::Equip => PAUSE_EQUIP_VTABLE,
            Self::Options => PAUSE_OPTIONS_VTABLE,
        }
    }
}

/// One row of the Equip List sub-screen (`FUN_0801D674` / `FUN_0801DC80`, stored at `obj+0x154+8n`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EquipListRow {
    /// Index into `game_state + 0xE8` (the owned equipment list).
    pub owned_index: usize,
    /// Item ID (`packed_word & 0x0FFF_FFFF`).
    pub item_id: u32,
    /// Owner nibble (`packed_word >> 28`): `0` = unowned, `1..` = `character_index + 1`.
    pub owner_nibble: u8,
}

/// Result of building the Equip List for one equipment slot (`FUN_0801D674`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EquipListSnapshot {
    pub slot: usize,
    pub rows: Vec<EquipListRow>,
    /// Initial cursor (`obj+0x13C`): index of the row worn by the active character, or `0`.
    pub initial_cursor: usize,
    /// Initial scroll (`obj+0x138`): `initial_cursor.saturating_sub(2)`.
    pub initial_scroll: usize,
}

/// Reproduces the Equip List builder (`FUN_0801D674`) over the raw packed owned-equipment words
/// (`game_state + 0xE8`).
#[must_use]
pub fn build_equip_list_from_owned(
    owned_words: &[u32],
    active_char: u8,
    slot: usize,
    items: &ItemTable,
) -> EquipListSnapshot {
    let mut rows = Vec::new();
    let mut initial_cursor = 0;
    let active_owner = active_char.saturating_add(1);
    for (owned_index, &word) in owned_words.iter().enumerate() {
        let item_id = word & 0x0FFF_FFFF;
        let owner_nibble = (word >> 28) as u8;
        if let Ok(id16) = u16::try_from(item_id)
            && let Some(item) = items.item(id16)
            && usize::from(item.slot) == slot
        {
            if owner_nibble == active_owner {
                initial_cursor = rows.len();
            }
            rows.push(EquipListRow {
                owned_index,
                item_id,
                owner_nibble,
            });
        }
    }
    let initial_scroll = initial_cursor.saturating_sub(2);
    EquipListSnapshot {
        slot,
        rows,
        initial_cursor,
        initial_scroll,
    }
}

/// One selectable action in the Equip Choice modal (`FUN_0801D0A8` / `FUN_0801D294`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EquipChoiceAction {
    /// `"Equip to %s"` (string ID 70), shown when not already worn by the active character.
    EquipToActive,
    /// `"Unequip from %s"` (string ID 71), shown when worn by any character (`owner_nibble != 0`).
    UnequipFromOwner,
    /// `"Drop"` (string ID 72), always present as the final row.
    Drop,
}

impl EquipChoiceAction {
    /// Confirmed ROM string ID for this choice row (`0x0801D294`).
    #[must_use]
    pub const fn text_id(self) -> u16 {
        match self {
            Self::EquipToActive => TEXT_EQUIP_TO,
            Self::UnequipFromOwner => TEXT_UNEQUIP_FROM,
            Self::Drop => TEXT_DROP,
        }
    }
}

/// Outcome of confirming an action in the Equip Choice modal (`FUN_0801D466`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EquipChoiceResult {
    /// Equip was refused because `active_level < min_level` or `!char_can_equip`.
    Refused,
    /// Equipped (`FUN_080045C8`), scene returns `1` -> switches back to Equip slot page.
    Equip { scene_return: i32 },
    /// Dropped (`FUN_08004656`), scene returns `2` -> removes row and rebuilds list.
    Drop { scene_return: i32 },
    /// Unequipped (`FUN_08004544`), scene returns `3` -> updates owner and stat preview.
    Unequip { scene_return: i32 },
    /// Drop blocked by field room check, scene returns `4` (`"Can't drop here!"`, ID 74).
    CantDropHere { scene_return: i32 },
}

/// State of the Equip Choice modal constructed by `FUN_0801D0A8`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EquipChoiceMenu {
    can_equip: bool,
    show_equip: bool,
    show_remove: bool,
}

impl EquipChoiceMenu {
    /// Constructs the choice availability flags exactly as `FUN_0801D0A8`.
    #[must_use]
    pub const fn from_item(
        owner_nibble: u8,
        active_char: u8,
        active_level: u8,
        min_level: u8,
        char_can_equip: bool,
    ) -> Self {
        let can_equip = active_level >= min_level && char_can_equip;
        let show_equip = owner_nibble != active_char.saturating_add(1);
        let show_remove = owner_nibble != 0;
        Self {
            can_equip,
            show_equip,
            show_remove,
        }
    }

    /// Whether the active character satisfies level and equip-capability checks (`+0x120`).
    #[must_use]
    pub const fn can_equip(self) -> bool {
        self.can_equip
    }

    /// Ordered list of visible choice rows (`FUN_0801D294`).
    #[must_use]
    pub fn actions(self) -> Vec<EquipChoiceAction> {
        let mut out = Vec::with_capacity(3);
        if self.show_equip {
            out.push(EquipChoiceAction::EquipToActive);
        }
        if self.show_remove {
            out.push(EquipChoiceAction::UnequipFromOwner);
        }
        out.push(EquipChoiceAction::Drop);
        out
    }

    /// Resolves confirming `action` (`FUN_0801D466`).
    #[must_use]
    pub const fn resolve(
        self,
        action: EquipChoiceAction,
        can_drop_in_field: bool,
    ) -> EquipChoiceResult {
        match action {
            EquipChoiceAction::EquipToActive => {
                if self.can_equip {
                    EquipChoiceResult::Equip { scene_return: 1 }
                } else {
                    EquipChoiceResult::Refused
                }
            }
            EquipChoiceAction::UnequipFromOwner => EquipChoiceResult::Unequip { scene_return: 3 },
            EquipChoiceAction::Drop => {
                if can_drop_in_field {
                    EquipChoiceResult::Drop { scene_return: 2 }
                } else {
                    EquipChoiceResult::CantDropHere { scene_return: 4 }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Align, DrawLine, EquipError, Font, Icon, JOURNAL_ENTRIES, Journal, LineValue, PauseMenu,
        PauseOutcome, PauseTab, PauseView, TAB_ORDER, TEXT_HP, TEXT_JOURNAL, TEXT_NO_EQUIPMENT,
        TEXT_STATUS, TEXT_XP, equip_item, journal_from_flags,
    };
    use crate::combat::CombatTables;
    use crate::game_state::{FlagSet, GameState};
    use crate::input::{GameButton, GameInput};
    use crate::items::ItemTable;
    use crate::save::OptionsRecord;

    const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");

    fn item_table() -> ItemTable {
        ItemTable::parse(ITEMS_JSON).unwrap_or_else(|error| panic!("{error}"))
    }

    fn equip_page() -> PauseMenu {
        let mut menu = new_menu();
        press(&mut menu, GameButton::R);
        press(&mut menu, GameButton::R);
        assert_eq!(menu.tab(), PauseTab::Equip);
        menu
    }

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn tables() -> CombatTables {
        CombatTables::from_json(COMBAT_JSON).unwrap_or_else(|error| panic!("{error}"))
    }

    fn new_menu() -> PauseMenu {
        let state = GameState::new_game(&tables()).unwrap_or_else(|error| panic!("{error}"));
        PauseMenu::new(&state, &tables()).unwrap_or_else(|error| panic!("{error}"))
    }

    fn press(menu: &mut PauseMenu, button: GameButton) -> PauseOutcome {
        menu.step(&GameInput::from_current_bits(button.mask()))
    }

    fn find_text(view: &PauseView, text: u16) -> &DrawLine {
        view.lines
            .iter()
            .find(|line| line.text_id == Some(text))
            .unwrap_or_else(|| panic!("no line for text {text}"))
    }

    fn find_value(view: &PauseView, x: i32, y: i32) -> &LineValue {
        &view
            .lines
            .iter()
            .find(|line| line.x == x && line.y == y && line.text_id.is_none())
            .unwrap_or_else(|| panic!("no value at {x},{y}"))
            .value
    }

    #[test]
    fn opens_on_status_with_the_measured_values() {
        let mut menu = new_menu();
        assert_eq!(menu.tab(), PauseTab::Status);
        let view = menu.view();

        assert_eq!(
            find_value(&view, 99, 60),
            &LineValue::Ratio {
                current: 135,
                max: 135
            }
        );
        assert_eq!(
            find_value(&view, 99, 72),
            &LineValue::Ratio {
                current: 90,
                max: 90
            }
        );
        assert_eq!(find_text(&view, TEXT_XP).value, LineValue::Number(2200));
        assert_eq!(find_text(&view, TEXT_XP).x, 82);
        assert_eq!(find_text(&view, TEXT_XP).y, 84);
        assert_eq!(find_text(&view, 44).value, LineValue::Number(675));
        assert_eq!(
            find_text(&view, 40).value,
            LineValue::NameLevel {
                name_text: 174,
                level: 60,
            }
        );
        assert_eq!(find_value(&view, 222, 72), &LineValue::Number(27));
        assert_eq!(find_value(&view, 222, 96), &LineValue::Number(26));
        assert_eq!(find_value(&view, 222, 108), &LineValue::Number(50));
        assert_eq!(press(&mut menu, GameButton::A), PauseOutcome::Stay);
        assert!(menu.skills_open());
    }

    #[test]
    fn status_shows_hp_and_level_from_the_record() {
        let view = new_menu().view();
        assert_eq!(find_text(&view, TEXT_HP).x, 82);
        assert_eq!(find_text(&view, TEXT_HP).y, 60);
        assert_eq!(find_text(&view, TEXT_STATUS).x, 119);
        assert_eq!(find_text(&view, TEXT_STATUS).font, Font::Large);
        assert_eq!(find_text(&view, TEXT_JOURNAL).x, 34);
        assert_eq!(find_text(&view, TEXT_JOURNAL).align, Align::Left);
    }

    #[test]
    fn play_time_is_minutes_and_seconds_and_zenie_is_supplied() {
        let tables = tables();
        let mut state = GameState::new_game(&tables).unwrap_or_else(|error| panic!("{error}"));
        state.play_time = 125;
        let menu = PauseMenu::new(&state, &tables)
            .unwrap_or_else(|error| panic!("{error}"))
            .with_zenie(100);
        let view = menu.view();
        assert_eq!(
            find_text(&view, 46).value,
            LineValue::Clock {
                minutes: 2,
                seconds: 5,
            }
        );
        assert_eq!(find_text(&view, 45).value, LineValue::Number(100));
    }

    #[test]
    fn zenie_without_a_supplied_value_has_no_number() {
        let view = new_menu().view();
        assert_eq!(find_text(&view, 45).value, LineValue::Blank);
    }

    #[test]
    fn options_tab_lists_the_option_rows_with_credits_and_sleep() {
        let mut menu = new_menu();
        press(&mut menu, GameButton::L);
        press(&mut menu, GameButton::L);
        assert_eq!(menu.tab(), PauseTab::Options);
        let view = menu.view();
        assert_eq!(
            view.options_text
                .iter()
                .map(|item| item.string_id)
                .collect::<Vec<_>>(),
            [16, 17, 18, 20, 19]
        );
        assert_eq!(view.options_rows.len(), 3);
        assert!(new_menu().view().options_text.is_empty());
        menu.set_options(OptionsRecord::new(4, 2, 7, 0).expect("valid options"));
        assert_eq!(menu.view().options_rows[1].value, 7);
        press(&mut menu, GameButton::Down);
        press(&mut menu, GameButton::Right);
        assert_eq!(menu.options().music_volume, 8);
        assert_eq!(menu.options().sfx_volume, 2);
    }

    #[test]
    fn ring_wraps_and_matches_the_measured_neighbours() {
        let mut menu = new_menu();
        press(&mut menu, GameButton::L);
        assert_eq!(menu.tab(), PauseTab::Journal);
        press(&mut menu, GameButton::L);
        assert_eq!(menu.tab(), PauseTab::Options);
        press(&mut menu, GameButton::R);
        assert_eq!(menu.tab(), PauseTab::Journal);
        press(&mut menu, GameButton::R);
        assert_eq!(menu.tab(), PauseTab::Status);
        press(&mut menu, GameButton::R);
        assert_eq!(menu.tab(), PauseTab::Inventory);
        press(&mut menu, GameButton::R);
        assert_eq!(menu.tab(), PauseTab::Equip);
        press(&mut menu, GameButton::R);
        assert_eq!(menu.tab(), PauseTab::Options);
        assert_eq!(TAB_ORDER[1], PauseTab::Status);
    }

    #[test]
    fn journal_and_inventory_tabs_name_their_neighbours() {
        let mut menu = new_menu();
        press(&mut menu, GameButton::L);
        let journal = menu.view();
        assert_eq!(find_text(&journal, 2).x, 34);
        assert_eq!(find_text(&journal, 28).align, Align::Right);
        assert_eq!(find_text(&journal, 28).x, 204);

        press(&mut menu, GameButton::R);
        press(&mut menu, GameButton::R);
        let inventory = menu.view();
        assert_eq!(find_text(&inventory, 75).align, Align::Centre);
        assert_eq!(find_text(&inventory, 75).value, LineValue::Blank);
    }

    fn text_ids(menu: &PauseMenu) -> Vec<u16> {
        menu.view()
            .lines
            .iter()
            .filter_map(|line| line.text_id)
            .collect()
    }

    fn flags_with(set: &[u16]) -> FlagSet {
        let mut flags = FlagSet::default();
        for &flag in set {
            flags.set(flag).expect("flag is in the store");
        }
        flags
    }

    #[test]
    fn journal_entries_are_in_flag_order_with_unique_flags() {
        let flags: Vec<u16> = JOURNAL_ENTRIES.iter().map(|entry| entry.flag).collect();
        let mut sorted = flags.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(flags, sorted);
        assert!(JOURNAL_ENTRIES.iter().all(|entry| !entry.goals.is_empty()));
    }

    #[test]
    fn an_empty_journal_has_no_goals() {
        let journal = journal_from_flags(&FlagSet::default());
        assert_eq!(journal, Journal::default());
    }

    #[test]
    fn the_latest_main_entry_is_the_goal_and_earlier_ones_are_completed() {
        let journal = journal_from_flags(&flags_with(&[3, 12]));
        assert_eq!(journal.completed, vec![615]);
        assert_eq!(journal.goals, vec![616]);
        let journal = journal_from_flags(&flags_with(&[3]));
        assert_eq!(journal.goals, vec![615]);
        assert!(journal.completed.is_empty());
    }

    #[test]
    fn a_side_quest_is_a_goal_and_does_not_complete_the_main_story() {
        let journal = journal_from_flags(&flags_with(&[3, 12, 362]));
        assert_eq!(journal.completed, vec![615]);
        assert_eq!(journal.goals, vec![616, 647]);
    }

    #[test]
    fn with_journal_draws_goals_and_the_completed_tab_draws_the_other_list() {
        let flags = flags_with(&[3, 12]);
        let mut menu = new_menu().with_journal(&flags);
        press(&mut menu, GameButton::L);
        let view = menu.view();
        assert_eq!((find_text(&view, 616).x, find_text(&view, 616).y), (32, 52));
        assert!(!text_ids(&menu).contains(&615));
        let mut menu = new_menu().with_journal(&flags).with_completed_tab(true);
        press(&mut menu, GameButton::L);
        let view = menu.view();
        assert_eq!((find_text(&view, 615).x, find_text(&view, 615).y), (32, 52));
        assert!(!text_ids(&menu).contains(&616));
    }

    #[test]
    fn journal_lists_the_goals_given_by_the_caller() {
        let mut menu = new_menu().with_goals(vec![614]);
        press(&mut menu, GameButton::L);
        let view = menu.view();
        let goal = find_text(&view, 614);
        assert_eq!((goal.x, goal.y), (32, 52));
    }

    #[test]
    fn b_on_status_closes_and_a_on_journal_does_nothing() {
        let mut menu = new_menu();
        press(&mut menu, GameButton::L);
        assert_eq!(press(&mut menu, GameButton::A), PauseOutcome::Stay);
        assert!(!menu.skills_open());
        assert_eq!(press(&mut menu, GameButton::B), PauseOutcome::Close);
    }

    #[test]
    fn skills_opens_from_status_and_b_returns_to_status() {
        let mut menu = new_menu();
        assert_eq!(press(&mut menu, GameButton::A), PauseOutcome::Stay);
        assert!(menu.skills_open());
        // L does not change the page while Skills is open (confirmed on the frames).
        press(&mut menu, GameButton::L);
        assert_eq!(menu.tab(), PauseTab::Status);
        assert_eq!(press(&mut menu, GameButton::B), PauseOutcome::Stay);
        assert!(!menu.skills_open());
        assert_eq!(press(&mut menu, GameButton::B), PauseOutcome::Close);
    }

    #[test]
    fn the_skills_page_names_each_technique_from_the_table() {
        let table = crate::techniques::TechniqueTable::parse(include_str!(
            "../../../assets/techniques/techniques.json"
        ))
        .expect("the extracted technique table parses");
        let mut menu = new_menu().with_techniques(&table);
        press(&mut menu, GameButton::A);
        let named: Vec<Option<u16>> = menu
            .view()
            .lines
            .iter()
            .filter(|line| matches!(line.value, LineValue::Blank))
            .map(|line| line.text_id)
            .collect();
        assert!(
            named.contains(&Some(1324)),
            "technique 7 is named Energy Blast in {named:?}"
        );
    }

    #[test]
    fn skill_cursor_moves_on_the_two_column_grid() {
        let mut menu = new_menu();
        press(&mut menu, GameButton::A);
        assert_eq!(menu.skill_cursor(), 0);
        press(&mut menu, GameButton::Right);
        assert_eq!(menu.skill_cursor(), 1);
        press(&mut menu, GameButton::Right);
        assert_eq!(menu.skill_cursor(), 1);
        press(&mut menu, GameButton::Down);
        assert_eq!(menu.skill_cursor(), 3);
        press(&mut menu, GameButton::Left);
        assert_eq!(menu.skill_cursor(), 2);
        press(&mut menu, GameButton::Up);
        assert_eq!(menu.skill_cursor(), 0);
        let view = menu.view();
        assert!(view.skills);
        assert_eq!(view.skill_cursor, Some(0));
        assert_eq!(
            view.lines
                .iter()
                .filter(|l| matches!(l.value, LineValue::Technique(_)))
                .count(),
            4
        );
    }

    #[test]
    fn equip_page_at_a_new_game_lists_four_empty_slots_and_the_base_stats() {
        let menu = equip_page();
        let view = menu.view();
        for (slot, name) in [196_u16, 200, 202, 204].into_iter().enumerate() {
            let y = 32 + 16 * i32::try_from(slot).unwrap_or_default();
            let line = view
                .lines
                .iter()
                .find(|line| line.text_id == Some(name) && line.x == 34 && line.y == y);
            assert!(
                line.is_some(),
                "slot {slot} shows placeholder {name} at y {y}"
            );
        }
        let cursor = view
            .lines
            .iter()
            .find(|line| line.value == LineValue::Icon(Icon::EquipCursor));
        assert_eq!(cursor.map(|line| (line.x, line.y)), Some((2, 31)));
        assert_eq!(find_value(&view, 210, 38), &LineValue::Number(27));
        assert_eq!(find_value(&view, 210, 50), &LineValue::Number(27));
        assert_eq!(find_value(&view, 210, 62), &LineValue::Number(26));
        assert_eq!(find_value(&view, 210, 74), &LineValue::Number(50));
        assert!(find_text_opt(&view, 23).is_some(), "footer Select");
        assert!(find_text_opt(&view, 26).is_some(), "footer Cancel");
    }

    fn find_text_opt(view: &PauseView, text: u16) -> Option<&DrawLine> {
        view.lines.iter().find(|line| line.text_id == Some(text))
    }

    #[test]
    fn down_moves_the_slot_cursor_and_a_without_owned_items_shows_the_message() {
        let mut menu = equip_page();
        press(&mut menu, GameButton::Down);
        press(&mut menu, GameButton::Down);
        assert_eq!(menu.equip_cursor(), 2);
        press(&mut menu, GameButton::A);
        assert!(menu.equip_list_open());
        let view = menu.view();
        let message = find_text(&view, TEXT_NO_EQUIPMENT);
        assert_eq!(
            (message.x, message.y, message.align),
            (119, 81, Align::Centre)
        );
        assert!(
            find_text_opt(&view, 196).is_none(),
            "the slot rows are replaced by the list"
        );
        press(&mut menu, GameButton::B);
        assert!(!menu.equip_list_open());
        assert_eq!(menu.tab(), PauseTab::Equip);
    }

    #[test]
    fn choosing_an_owned_item_writes_the_slot_and_the_effective_stats() {
        let items = item_table();
        let state_tables = tables();
        let mut state =
            GameState::new_game(&state_tables).unwrap_or_else(|error| panic!("{error}"));
        let mut menu = PauseMenu::new(&state, &state_tables)
            .unwrap_or_else(|error| panic!("{error}"))
            .with_equipment(&state, &items)
            .unwrap_or_else(|error| panic!("{error}"))
            .with_owned_equipment(&items, &[5, 1]);
        press(&mut menu, GameButton::R);
        press(&mut menu, GameButton::R);
        press(&mut menu, GameButton::A);
        press(&mut menu, GameButton::Down);
        press(&mut menu, GameButton::A);
        assert_eq!(menu.pending_equip(), Some((0, 1)));
        assert_eq!(state.records[0].equipped_item(0), Some(0));
        assert_eq!(menu.apply_equip_choice(&mut state, &items), Ok(true));
        assert_eq!(menu.pending_equip(), None);
        assert_eq!(state.records[0].equipped_item(0), Some(1));
        assert_eq!(menu.apply_equip_choice(&mut state, &items), Ok(false));

        // The Dirty Shirt adds [0,0,1,1,0]: the power field goes 26 -> 27 (the END row on this page).
        let view = menu.view();
        assert_eq!(find_text(&view, 236).y, 32);
        assert_eq!(find_value(&view, 210, 62), &LineValue::Number(27));
        let record = &state.records[0];
        assert_eq!(crate::items::effective_stats(record, &items).power, 27);
    }

    #[test]
    fn an_item_is_written_only_to_its_own_slot() {
        let items = item_table();
        let mut state = GameState::new_game(&tables()).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            equip_item(&mut state, &items, 1, 5),
            Err(EquipError::ItemSlot { item: 5, slot: 1 })
        );
        assert_eq!(
            equip_item(&mut state, &items, 4, 5),
            Err(EquipError::Slot { slot: 4 })
        );
        assert_eq!(state.records[0].equipped_item(0), Some(0));
        assert_eq!(equip_item(&mut state, &items, 0, 5), Ok(()));
        assert_eq!(state.records[0].equipped_item(0), Some(5));
        assert_eq!(state.item_equipped(&items, 5), Some(true));
    }
}

#[cfg(test)]
mod inventory_tests {
    use super::{InventoryTab, PauseMenu, PauseOutcome, PauseTab, TEXT_NO_SUPPLIES};
    use crate::combat::CombatTables;
    use crate::game_state::GameState;
    use crate::input::{GameButton, GameInput};
    use crate::items::ItemTable;
    use crate::supplies::{SupplyTable, UseError};

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");
    const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");
    const SUPPLIES_JSON: &str = include_str!("../../../assets/content/supplies.json");
    const MISO: u16 = 0;
    const RICE_BALL: u16 = 1;
    const DYNA_CAP: u16 = 22;
    const DRAGON_BALL_ONE: u16 = 26;
    const MISO_NAME: u16 = 655;
    const RICE_BALL_NAME: u16 = 659;

    fn tables() -> CombatTables {
        CombatTables::from_json(COMBAT_JSON).unwrap_or_else(|error| panic!("{error}"))
    }

    fn supplies() -> SupplyTable {
        SupplyTable::parse(SUPPLIES_JSON).unwrap_or_else(|error| panic!("{error}"))
    }

    fn items() -> ItemTable {
        ItemTable::parse(ITEMS_JSON).unwrap_or_else(|error| panic!("{error}"))
    }

    fn dragon_ball_name() -> u16 {
        supplies()
            .supply(DRAGON_BALL_ONE)
            .map_or(0, |supply| supply.name_id)
    }

    fn state_with(counts: &[(u16, u8)]) -> GameState {
        let mut state = GameState::new_game(&tables()).unwrap_or_else(|error| panic!("{error}"));
        for &(item, count) in counts {
            state.add_supplies(item, count);
        }
        state
    }

    fn inventory(state: &GameState) -> PauseMenu {
        PauseMenu::new(state, &tables())
            .unwrap_or_else(|error| panic!("{error}"))
            .with_inventory(state, &supplies())
    }

    fn press(menu: &mut PauseMenu, button: GameButton) -> PauseOutcome {
        menu.step(&GameInput::from_current_bits(button.mask()))
    }

    fn inventory_page(state: &GameState) -> PauseMenu {
        let mut menu = inventory(state);
        press(&mut menu, GameButton::R);
        assert_eq!(menu.tab(), PauseTab::Inventory);
        menu
    }

    fn text_lines(menu: &PauseMenu) -> Vec<u16> {
        menu.view()
            .lines
            .iter()
            .filter_map(|line| line.text_id)
            .collect()
    }

    #[test]
    fn the_supplies_tab_lists_the_held_supplies_in_id_order_with_their_counts() {
        let state = state_with(&[(RICE_BALL, 2), (MISO, 3)]);
        let menu = inventory_page(&state);
        let rows = menu.inventory_rows();
        let ids: Vec<u16> = rows.iter().map(|row| row.item).collect();
        assert_eq!(ids, vec![MISO, RICE_BALL]);
        assert_eq!(rows.first().map(|row| row.count), Some(3));
        assert_eq!(rows.first().map(|row| row.name_text), Some(MISO_NAME));
        assert!(text_lines(&menu).contains(&MISO_NAME));
        assert!(text_lines(&menu).contains(&RICE_BALL_NAME));
        assert!(!text_lines(&menu).contains(&TEXT_NO_SUPPLIES));
    }

    #[test]
    fn an_empty_inventory_shows_the_empty_message_and_zero_counts_are_hidden() {
        let empty = inventory_page(&state_with(&[]));
        assert!(text_lines(&empty).contains(&TEXT_NO_SUPPLIES));
        assert!(empty.inventory_rows().is_empty());

        let zero = inventory_page(&state_with(&[(MISO, 0)]));
        assert!(zero.inventory_rows().is_empty());
    }

    #[test]
    fn story_items_are_on_their_own_tab() {
        let state = state_with(&[(DRAGON_BALL_ONE, 1), (MISO, 1)]);
        let mut menu = inventory_page(&state);
        assert_eq!(menu.inventory_tab(), InventoryTab::Supplies);
        assert!(!text_lines(&menu).contains(&dragon_ball_name()));
        press(&mut menu, GameButton::Select);
        assert_eq!(menu.inventory_tab(), InventoryTab::StoryItems);
        assert!(text_lines(&menu).contains(&dragon_ball_name()));
        assert!(!text_lines(&menu).contains(&MISO_NAME));
    }

    #[test]
    fn using_a_supply_heals_caps_at_the_maximum_and_decrements_the_count() {
        let mut state = state_with(&[(MISO, 2)]);
        let max = state.records[0].stats().max_hp;
        let mut stats = state.records[0].stats();
        stats.hp = max - 5;
        state.records[0].set_stats(&stats);
        let mut menu = inventory_page(&state);

        press(&mut menu, GameButton::A);
        assert_eq!(menu.pending_supply(), Some(MISO));
        let used = menu
            .apply_supply_choice(&mut state, &items(), &supplies())
            .unwrap_or_else(|error| panic!("{error}"))
            .unwrap_or_else(|| panic!("a supply was chosen"));
        assert!(used.consumed);
        assert_eq!(state.records[0].stats().hp, max);
        assert_eq!(state.supply_count(MISO), Some(1));
        assert_eq!(menu.inventory_rows().first().map(|row| row.count), Some(1));
        assert_eq!(menu.pending_supply(), None);
    }

    #[test]
    fn the_last_copy_removes_the_row() {
        let mut state = state_with(&[(RICE_BALL, 1)]);
        let mut menu = inventory_page(&state);
        press(&mut menu, GameButton::A);
        menu.apply_supply_choice(&mut state, &items(), &supplies())
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(menu.inventory_rows().is_empty());
        assert!(text_lines(&menu).contains(&TEXT_NO_SUPPLIES));
    }

    #[test]
    fn a_supply_without_a_use_script_is_not_chosen() {
        let state = state_with(&[(DYNA_CAP, 1)]);
        let mut menu = inventory_page(&state);
        press(&mut menu, GameButton::A);
        assert_eq!(menu.pending_supply(), None);
    }

    #[test]
    fn the_cursor_moves_over_the_shown_rows_and_stops_at_the_ends() {
        let state = state_with(&[(MISO, 1), (RICE_BALL, 1)]);
        let mut menu = inventory_page(&state);
        press(&mut menu, GameButton::Up);
        assert_eq!(menu.inventory_cursor(), 0);
        press(&mut menu, GameButton::Down);
        press(&mut menu, GameButton::Down);
        assert_eq!(menu.inventory_cursor(), 1);
        press(&mut menu, GameButton::A);
        assert_eq!(menu.pending_supply(), Some(RICE_BALL));
    }

    #[test]
    fn using_with_no_copies_left_is_refused_by_the_state() {
        let mut state = state_with(&[(MISO, 1)]);
        let mut menu = inventory_page(&state);
        press(&mut menu, GameButton::A);
        state.take_supply(MISO);
        let result = menu.apply_supply_choice(&mut state, &items(), &supplies());
        assert_eq!(result, Err(UseError::NoCopies { item: MISO }));
    }

    #[test]
    fn pause_tabs_map_to_confirmed_rom_vtables() {
        assert_eq!(PauseTab::Journal.rom_vtable(), 0x0804_98C4);
        assert_eq!(PauseTab::Status.rom_vtable(), 0x0804_9758);
        assert_eq!(PauseTab::Inventory.rom_vtable(), 0x0804_9D48);
        assert_eq!(PauseTab::Equip.rom_vtable(), 0x0804_9588);
        assert_eq!(PauseTab::Options.rom_vtable(), 0x0804_98F0);
    }

    #[test]
    fn build_equip_list_filters_by_slot_and_focuses_active_wearer() {
        let items = ItemTable::parse(include_str!("../../../assets/content/items.json"))
            .expect("items json");
        let mut body_ids = Vec::new();
        let mut other_id = None;
        for item in items.items() {
            if !item.is_none() {
                if item.slot == 0 && body_ids.len() < 4 {
                    body_ids.push(u32::from(item.id));
                } else if item.slot != 0 && other_id.is_none() {
                    other_id = Some(u32::from(item.id));
                }
            }
        }
        assert_eq!(body_ids.len(), 4);
        let other = other_id.expect("other slot item");
        let owned = [
            body_ids[0],
            other,
            body_ids[1],
            body_ids[2],
            (3u32 << 28) | body_ids[3],
        ];
        let snap = super::build_equip_list_from_owned(&owned, 2, 0, &items);
        assert_eq!(snap.rows.len(), 4);
        assert_eq!(snap.initial_cursor, 3);
        assert_eq!(snap.initial_scroll, 1);
        assert_eq!(snap.rows[3].owned_index, 4);
        assert_eq!(snap.rows[3].owner_nibble, 3);
    }

    #[test]
    fn equip_choice_menu_matches_0801d0a8_and_0801d466() {
        let unowned_locked = super::EquipChoiceMenu::from_item(0, 2, 10, 25, true);
        assert!(!unowned_locked.can_equip());
        assert_eq!(
            unowned_locked.actions(),
            vec![
                super::EquipChoiceAction::EquipToActive,
                super::EquipChoiceAction::Drop
            ]
        );
        assert_eq!(
            unowned_locked.resolve(super::EquipChoiceAction::EquipToActive, true),
            super::EquipChoiceResult::Refused
        );

        let worn_by_other = super::EquipChoiceMenu::from_item(1, 2, 50, 10, true);
        assert!(worn_by_other.can_equip());
        assert_eq!(
            worn_by_other.actions(),
            vec![
                super::EquipChoiceAction::EquipToActive,
                super::EquipChoiceAction::UnequipFromOwner,
                super::EquipChoiceAction::Drop,
            ]
        );
        assert_eq!(
            worn_by_other.resolve(super::EquipChoiceAction::EquipToActive, true),
            super::EquipChoiceResult::Equip { scene_return: 1 }
        );
        assert_eq!(
            worn_by_other.resolve(super::EquipChoiceAction::UnequipFromOwner, true),
            super::EquipChoiceResult::Unequip { scene_return: 3 }
        );
        assert_eq!(
            worn_by_other.resolve(super::EquipChoiceAction::Drop, true),
            super::EquipChoiceResult::Drop { scene_return: 2 }
        );
        assert_eq!(
            worn_by_other.resolve(super::EquipChoiceAction::Drop, false),
            super::EquipChoiceResult::CantDropHere { scene_return: 4 }
        );

        let worn_by_self = super::EquipChoiceMenu::from_item(3, 2, 50, 10, true);
        assert_eq!(
            worn_by_self.actions(),
            vec![
                super::EquipChoiceAction::UnequipFromOwner,
                super::EquipChoiceAction::Drop
            ]
        );
    }
}
