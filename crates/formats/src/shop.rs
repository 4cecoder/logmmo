//! The shop's list screen, opened by script accessor 206 (`0x08003626` -> `0x080315B0`, vtable
//! `0x080499A8`). The script fills the list with accessor 205 (`0x080035F4` -> `0x08031808`), one
//! entry per item: `group, item, price, stock`. Accessor 206 then runs the screen until B closes it.
//!
//! Decoded in `docs/re/shops.md` (section 7). Confirmed from the bytecode of the screen's input
//! methods (`0x08031C4C`, the input method; `0x08031D94`, the held-direction method): A buys the
//! selected entry in the quantity shown, Up and Down move the cursor one entry, Left and Right change
//! the quantity, and B closes the screen. Sounds are the sound bank entries 38, 39 and 41
//! (`docs/re/gameplay-scenes.md`). The purchase deducts `price * quantity` from zenie (`+0x4F4`);
//! a supply (group 0) adds to its count byte (`+0x02 + item`, saturating at 255), and equipment
//! (group 1) is given to the owned list once per copy. A supply is counted in its byte, not in the
//! owned list (inferred from the Inventory's reads of the same bytes).
//!
//! Inferred: the press that moves the cursor is an edge (`just_pressed`), so a held direction does
//! not repeat; the cursor does not move past the first or last entry; and a sound plays only when
//! the cursor or quantity actually changes. The original's list has no messages: a short purchase
//! plays the denied sound and nothing else.

use crate::game_state::GameState;
use crate::input::{GameButton, GameInput};
use crate::items::{ItemTable, effective_stats};

/// Sound bank entry played when the cursor moves or the quantity changes (`0x0831947C`).
pub const SFX_MOVE: usize = 39;
/// Sound bank entry played when a purchase or a quantity change is refused (`0x08319470`).
pub const SFX_DENIED: usize = 38;
/// Sound bank entry played after a purchase (`0x08319494`).
pub const SFX_BOUGHT: usize = 41;
/// Rows the list shows at once (`0x08031AA0`'s loop, `r6 < 3`).
pub const VISIBLE_ROWS: usize = 3;

/// Group of a supply (a consumable, counted by `GameState::add_supplies`).
const GROUP_SUPPLY: i32 = 0;
/// Group of an equipment piece (given with `GameState::give_item`).
const GROUP_EQUIPMENT: i32 = 1;

/// String IDs for the shop stat-preview rows (`0x0803185C`, `assets/text/strings.txt` 55..=66).
pub const SHOP_STAT_STR_TEXT_IDS: [u16; 3] = [55, 56, 57];
pub const SHOP_STAT_POW_TEXT_IDS: [u16; 3] = [58, 59, 60];
pub const SHOP_STAT_END_TEXT_IDS: [u16; 3] = [61, 62, 63];
pub const SHOP_STAT_SPD_TEXT_IDS: [u16; 3] = [64, 65, 66];

/// Direction of a single stat change in the shop equipment preview (`0x08031644`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatDelta {
    Up,
    Same,
    Down,
}

impl StatDelta {
    /// Compares a baseline effective stat against the preview effective stat.
    #[must_use]
    pub const fn compare(baseline: u16, preview: u16) -> Self {
        if preview > baseline {
            Self::Up
        } else if preview < baseline {
            Self::Down
        } else {
            Self::Same
        }
    }

    /// Selects the ROM string ID from a `[up, same, down]` triplet (`55..=66`).
    #[must_use]
    pub const fn text_id(self, ids: [u16; 3]) -> u16 {
        match self {
            Self::Up => ids[0],
            Self::Same => ids[1],
            Self::Down => ids[2],
        }
    }
}

/// Effective stat preview computed by `FUN_08031644` for the highlighted shop entry.
///
/// Copies baseline effective STR/POW/END/SPD (`record +0x4C/+0x4E/+0x50/+0x54`) from the active
/// character, and for equipment entries (`group == 1`) temporarily swaps the item into its slot,
/// runs `FUN_08013C66` (`items::effective_stats`), and restores the original slot word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShopStatPreview {
    pub baseline_str: u16,
    pub baseline_pow: u16,
    pub baseline_end: u16,
    pub baseline_spd: u16,
    pub preview_str: u16,
    pub preview_pow: u16,
    pub preview_end: u16,
    pub preview_spd: u16,
}

impl ShopStatPreview {
    /// STR delta between baseline and preview.
    #[must_use]
    pub const fn str_delta(self) -> StatDelta {
        StatDelta::compare(self.baseline_str, self.preview_str)
    }

    /// POW delta between baseline and preview.
    #[must_use]
    pub const fn pow_delta(self) -> StatDelta {
        StatDelta::compare(self.baseline_pow, self.preview_pow)
    }

    /// END delta between baseline and preview.
    #[must_use]
    pub const fn end_delta(self) -> StatDelta {
        StatDelta::compare(self.baseline_end, self.preview_end)
    }

    /// SPD delta between baseline and preview.
    #[must_use]
    pub const fn spd_delta(self) -> StatDelta {
        StatDelta::compare(self.baseline_spd, self.preview_spd)
    }

    /// Confirmed ROM string ID for the STR preview line (`55`/`56`/`57`).
    #[must_use]
    pub const fn str_text_id(self) -> u16 {
        self.str_delta().text_id(SHOP_STAT_STR_TEXT_IDS)
    }

    /// Confirmed ROM string ID for the POW preview line (`58`/`59`/`60`).
    #[must_use]
    pub const fn pow_text_id(self) -> u16 {
        self.pow_delta().text_id(SHOP_STAT_POW_TEXT_IDS)
    }

    /// Confirmed ROM string ID for the END preview line (`61`/`62`/`63`).
    #[must_use]
    pub const fn end_text_id(self) -> u16 {
        self.end_delta().text_id(SHOP_STAT_END_TEXT_IDS)
    }

    /// Confirmed ROM string ID for the SPD preview line (`64`/`65`/`66`).
    #[must_use]
    pub const fn spd_text_id(self) -> u16 {
        self.spd_delta().text_id(SHOP_STAT_SPD_TEXT_IDS)
    }
}

/// Computes the `FUN_08031644` stat preview for `entry` against the active character record.
///
/// For supply entries (`group != 1`) or unknown item IDs, preview stats equal baseline stats.
#[must_use]
pub fn preview_equipment_stats(
    state: &GameState,
    items: &ItemTable,
    entry: &ShopEntry,
) -> Option<ShopStatPreview> {
    let record = state.record(usize::from(state.active_record))?;
    let base = effective_stats(record, items);
    let mut preview = base;
    if entry.group == GROUP_EQUIPMENT
        && let Ok(item_id) = u16::try_from(entry.item)
        && let Some(item) = items.item(item_id)
    {
        let mut temp = record.clone();
        if temp.set_equipped_item(usize::from(item.slot), u32::from(item_id)) {
            preview = effective_stats(&temp, items);
        }
    }
    Some(ShopStatPreview {
        baseline_str: u16::from(base.strength),
        baseline_pow: u16::from(base.power),
        baseline_end: u16::from(base.endurance),
        baseline_spd: u16::from(base.speed),
        preview_str: u16::from(preview.strength),
        preview_pow: u16::from(preview.power),
        preview_end: u16::from(preview.endurance),
        preview_spd: u16::from(preview.speed),
    })
}

/// One list entry as the script pushed it (accessor 205). `stock` is the fourth value; 0 means the
/// entry is never used up, which is what every shop package pushes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShopEntry {
    pub group: i32,
    pub item: i32,
    pub price: i32,
    pub stock: i32,
}

/// What one frame of the screen asks of the game: a sound to play, and whether the screen closed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShopStep {
    /// A sound bank entry (`SFX_MOVE`, `SFX_DENIED` or `SFX_BOUGHT`), if one plays this frame.
    pub sound: Option<usize>,
    /// B closed the screen. The script resumes after accessor 206.
    pub closed: bool,
}

/// The open list: the entries, the cursor and the quantity the next purchase takes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShopMenu {
    entries: Vec<ShopEntry>,
    cursor: usize,
    quantity: u32,
}

impl ShopMenu {
    /// Opens the list over `entries`, the cursor on the first entry and a quantity of one.
    pub fn new(entries: Vec<ShopEntry>) -> Self {
        Self {
            entries,
            cursor: 0,
            quantity: 1,
        }
    }

    pub fn entries(&self) -> &[ShopEntry] {
        &self.entries
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn quantity(&self) -> u32 {
        self.quantity
    }

    /// The first visible row: one above the cursor, kept within the list (`0x080318C0`). The rows
    /// shown are `top()..top() + VISIBLE_ROWS`.
    pub fn top(&self) -> usize {
        let last = self.entries.len().saturating_sub(VISIBLE_ROWS);
        self.cursor.saturating_sub(1).min(last)
    }

    /// The entry under the cursor, if the list has any.
    pub fn selected(&self) -> Option<&ShopEntry> {
        self.entries.get(self.cursor)
    }

    /// Computes the `FUN_08031644` stat preview for the currently highlighted entry.
    #[must_use]
    pub fn stat_preview(&self, state: &GameState, items: &ItemTable) -> Option<ShopStatPreview> {
        let entry = self.selected()?;
        preview_equipment_stats(state, items, entry)
    }

    /// Runs one frame of the screen against the game state. A purchase changes zenie and the
    /// items of `state`; B closes the screen.
    pub fn step(&mut self, state: &mut GameState, input: &GameInput) -> ShopStep {
        let mut step = ShopStep::default();
        if input.just_pressed(GameButton::A) {
            step.sound = self.buy(state);
        } else if input.just_pressed(GameButton::Up) {
            step.sound = self.move_cursor(false);
        } else if input.just_pressed(GameButton::Down) {
            step.sound = self.move_cursor(true);
        }
        if input.just_pressed(GameButton::Left) {
            step.sound = self.change_quantity(false, state).or(step.sound);
        } else if input.just_pressed(GameButton::Right) {
            step.sound = self.change_quantity(true, state).or(step.sound);
        }
        if input.just_pressed(GameButton::B) {
            step.closed = true;
        }
        step
    }

    /// Moves the cursor one entry and resets the quantity to one. Returns the move sound when the
    /// cursor moved.
    fn move_cursor(&mut self, down: bool) -> Option<usize> {
        self.quantity = 1;
        let moved = if down {
            if self.cursor + 1 < self.entries.len() {
                self.cursor += 1;
                true
            } else {
                false
            }
        } else if self.cursor > 0 {
            self.cursor -= 1;
            true
        } else {
            false
        };
        moved.then_some(SFX_MOVE)
    }

    /// Raises or lowers the quantity. Raising needs zenie for one more unit and, for an entry with
    /// stock, a unit left in the stock. Lowering stops at one and then plays the denied sound.
    fn change_quantity(&mut self, up: bool, state: &GameState) -> Option<usize> {
        if !up {
            return if self.quantity > 1 {
                self.quantity -= 1;
                Some(SFX_MOVE)
            } else {
                Some(SFX_DENIED)
            };
        }
        let entry = *self.selected()?;
        let next = i64::from(self.quantity) + 1;
        let cost = i64::from(entry.price) * next;
        let affordable = i64::from(state.zenie()) >= cost;
        let in_stock = entry.stock == 0 || i64::from(self.quantity) < i64::from(entry.stock);
        if affordable && in_stock {
            self.quantity += 1;
            Some(SFX_MOVE)
        } else {
            Some(SFX_DENIED)
        }
    }

    /// Buys the quantity of the selected entry. A short purchase plays the denied sound and changes
    /// nothing. The original's zenie check uses one unit's price; the quantity was checked when it
    /// was raised, so the check here covers the whole purchase.
    fn buy(&mut self, state: &mut GameState) -> Option<usize> {
        let entry = *self.selected()?;
        let total = i64::from(entry.price) * i64::from(self.quantity);
        let zenie = i64::from(state.zenie());
        if total < 0 || zenie < total {
            return Some(SFX_DENIED);
        }
        let left = u32::try_from(zenie - total).unwrap_or(0);
        state.set_zenie(left);
        self.give(entry, state);
        if entry.stock != 0 {
            self.use_stock(entry.stock);
        }
        self.quantity = 1;
        Some(SFX_BOUGHT)
    }

    /// Gives the bought copies. A supply adds to its count, saturating at 255. Equipment is given
    /// once per copy; the original does not check the owned list's capacity, so a full list drops
    /// the copy and the zenie stays spent (`GameState::give_item` refuses without an error).
    fn give(&self, entry: ShopEntry, state: &mut GameState) {
        let Ok(item) = u16::try_from(entry.item) else {
            return;
        };
        match entry.group {
            GROUP_SUPPLY => {
                let count = u8::try_from(self.quantity).unwrap_or(u8::MAX);
                state.add_supplies(item, count);
            }
            GROUP_EQUIPMENT => {
                for _ in 0..self.quantity {
                    state.give_item(u32::from(item));
                }
            }
            _ => {}
        }
    }

    /// Takes the bought quantity from the entry's stock. An entry that runs out is removed, and the
    /// cursor moves back onto the list (`0x08031D12`).
    fn use_stock(&mut self, stock: i32) {
        let Some(entry) = self.entries.get_mut(self.cursor) else {
            return;
        };
        let left = i64::from(stock) - i64::from(self.quantity);
        if left > 0 {
            entry.stock = i32::try_from(left).unwrap_or(stock);
            return;
        }
        self.entries.remove(self.cursor);
        if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len().saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::CombatTables;

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn state_with_zenie(zenie: u32) -> GameState {
        let tables = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let mut state = GameState::new_game(&tables).expect("new game builds");
        state.set_zenie(zenie);
        state
    }

    fn pressed(button: GameButton) -> GameInput {
        let mut input = GameInput::from_current_bits(0);
        input.advance(button.mask());
        input
    }

    fn supply(item: i32, price: i32) -> ShopEntry {
        ShopEntry {
            group: GROUP_SUPPLY,
            item,
            price,
            stock: 0,
        }
    }

    fn equipment(item: i32, price: i32) -> ShopEntry {
        ShopEntry {
            group: GROUP_EQUIPMENT,
            item,
            price,
            stock: 0,
        }
    }

    #[test]
    fn a_purchase_takes_the_price_and_adds_one_supply() {
        let mut state = state_with_zenie(100);
        let mut shop = ShopMenu::new(vec![supply(0, 100)]);
        let step = shop.step(&mut state, &pressed(GameButton::A));
        assert_eq!(step.sound, Some(SFX_BOUGHT));
        assert_eq!(state.zenie(), 0);
        assert_eq!(state.supply_count(0), Some(1));
        assert!(!step.closed);
    }

    #[test]
    fn a_purchase_refused_for_lack_of_zenie_changes_nothing() {
        let mut state = state_with_zenie(99);
        let mut shop = ShopMenu::new(vec![supply(0, 100)]);
        let step = shop.step(&mut state, &pressed(GameButton::A));
        assert_eq!(step.sound, Some(SFX_DENIED));
        assert_eq!(state.zenie(), 99);
        assert_eq!(state.supply_count(0), Some(0));
        assert_eq!(shop.entries().len(), 1);
    }

    #[test]
    fn equipment_is_given_once_per_copy() {
        let mut state = state_with_zenie(300);
        let mut shop = ShopMenu::new(vec![equipment(5, 100)]);
        shop.step(&mut state, &pressed(GameButton::Right));
        shop.step(&mut state, &pressed(GameButton::Right));
        assert_eq!(shop.quantity(), 3);
        shop.step(&mut state, &pressed(GameButton::A));
        assert_eq!(state.zenie(), 0);
        assert_eq!(state.owned_copies(5), 3);
        assert_eq!(shop.quantity(), 1, "the quantity resets after a purchase");
    }

    #[test]
    fn the_quantity_stops_at_what_zenie_can_pay() {
        let mut state = state_with_zenie(250);
        let mut shop = ShopMenu::new(vec![supply(1, 100)]);
        let first = shop.step(&mut state, &pressed(GameButton::Right));
        assert_eq!(first.sound, Some(SFX_MOVE));
        let second = shop.step(&mut state, &pressed(GameButton::Right));
        assert_eq!(second.sound, Some(SFX_DENIED), "three units would cost 300");
        assert_eq!(shop.quantity(), 2);
        shop.step(&mut state, &pressed(GameButton::Left));
        shop.step(&mut state, &pressed(GameButton::Left));
        assert_eq!(shop.quantity(), 1, "the quantity never goes below one");
    }

    #[test]
    fn a_stocked_entry_runs_out_and_leaves_the_list() {
        let mut state = state_with_zenie(1_000);
        let stocked = ShopEntry {
            group: GROUP_SUPPLY,
            item: 2,
            price: 10,
            stock: 2,
        };
        let mut shop = ShopMenu::new(vec![supply(0, 10), stocked]);
        shop.step(&mut state, &pressed(GameButton::Down));
        shop.step(&mut state, &pressed(GameButton::Right));
        shop.step(&mut state, &pressed(GameButton::Right));
        assert_eq!(shop.quantity(), 2, "the stock of two is the limit");
        shop.step(&mut state, &pressed(GameButton::A));
        assert_eq!(shop.entries().len(), 1, "the stocked entry is gone");
        assert_eq!(shop.cursor(), 0, "the cursor moves back onto the list");
        assert_eq!(state.supply_count(2), Some(2));
    }

    #[test]
    fn the_cursor_stays_on_the_list_and_the_window_follows_it() {
        let mut state = state_with_zenie(0);
        let entries: Vec<ShopEntry> = (0..6).map(|item| supply(item, 1)).collect();
        let mut shop = ShopMenu::new(entries);
        assert_eq!(shop.top(), 0);
        let up = shop.step(&mut state, &pressed(GameButton::Up));
        assert_eq!(up.sound, None, "the first entry does not move");
        for _ in 0..4 {
            shop.step(&mut state, &pressed(GameButton::Down));
        }
        assert_eq!(shop.cursor(), 4);
        assert_eq!(
            shop.top(),
            3,
            "one row above the cursor, and three rows visible"
        );
        for _ in 0..10 {
            shop.step(&mut state, &pressed(GameButton::Down));
        }
        assert_eq!(shop.cursor(), 5);
        assert_eq!(shop.top(), 3, "the window stops at the last three rows");
    }

    #[test]
    fn b_closes_the_screen_without_a_purchase() {
        let mut state = state_with_zenie(100);
        let mut shop = ShopMenu::new(vec![supply(0, 100)]);
        let step = shop.step(&mut state, &pressed(GameButton::B));
        assert!(step.closed);
        assert_eq!(step.sound, None);
        assert_eq!(state.zenie(), 100);
    }

    #[test]
    fn an_empty_list_buys_nothing() {
        let mut state = state_with_zenie(100);
        let mut shop = ShopMenu::new(Vec::new());
        assert_eq!(shop.step(&mut state, &pressed(GameButton::A)).sound, None);
        assert_eq!(
            shop.step(&mut state, &pressed(GameButton::Right)).sound,
            None
        );
        assert_eq!(state.zenie(), 100);
    }

    #[test]
    fn stat_preview_recomputes_effective_stats_for_equipment_without_mutating_state() {
        let items =
            crate::items::ItemTable::parse(include_str!("../../../assets/content/items.json"))
                .expect("items json");
        let combat = crate::combat::CombatTables::from_json(include_bytes!(
            "../../../assets/content/combat.json"
        ))
        .expect("combat json");
        let state = GameState::new_game(&combat).expect("new_game");
        let active_idx = usize::from(state.active_record);
        let before_bytes = *state.record(active_idx).expect("active").as_bytes();

        let mut tested = false;
        for item in items.items() {
            if !item.is_none() && item.stat_mods[0] > 0 {
                let id = item.id;
                let entry = ShopEntry {
                    group: GROUP_EQUIPMENT,
                    item: i32::from(id),
                    price: 100,
                    stock: 0,
                };
                let preview = preview_equipment_stats(&state, &items, &entry).expect("preview");
                assert_eq!(
                    state.record(active_idx).expect("active").as_bytes(),
                    &before_bytes
                );
                let any_diff = preview.str_delta() != StatDelta::Same
                    || preview.pow_delta() != StatDelta::Same
                    || preview.end_delta() != StatDelta::Same
                    || preview.spd_delta() != StatDelta::Same;
                assert!(any_diff, "item {id} should alter at least one stat");
                tested = true;
                break;
            }
        }
        assert!(
            tested,
            "expected at least one stat-modifying equipment item"
        );

        let supply = ShopEntry {
            group: GROUP_SUPPLY,
            item: 0,
            price: 100,
            stock: 0,
        };
        let neutral = preview_equipment_stats(&state, &items, &supply).expect("supply preview");
        assert_eq!(neutral.str_delta(), StatDelta::Same);
        assert_eq!(neutral.str_text_id(), 56);
        assert_eq!(neutral.pow_text_id(), 59);
        assert_eq!(neutral.end_text_id(), 62);
        assert_eq!(neutral.spd_text_id(), 65);
    }

    #[test]
    fn stat_delta_text_ids_match_strings_55_to_66() {
        assert_eq!(
            StatDelta::compare(10, 15).text_id(SHOP_STAT_STR_TEXT_IDS),
            55
        );
        assert_eq!(
            StatDelta::compare(10, 10).text_id(SHOP_STAT_STR_TEXT_IDS),
            56
        );
        assert_eq!(
            StatDelta::compare(10, 5).text_id(SHOP_STAT_STR_TEXT_IDS),
            57
        );
        assert_eq!(
            StatDelta::compare(10, 12).text_id(SHOP_STAT_SPD_TEXT_IDS),
            64
        );
        assert_eq!(
            StatDelta::compare(10, 8).text_id(SHOP_STAT_SPD_TEXT_IDS),
            66
        );
    }
}
