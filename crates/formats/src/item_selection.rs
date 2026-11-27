//! Pause Inventory list partition (`FUN_080164D0`, `inventory_lists_split`) and cursor clamp
//! (`0x08016B4E..0x08016B62` in `PauseInventory::vt[8]` at `0x08016AA8`, vtable `0x08049D48`).
//!
//! `FUN_08016524` constructs the `0x3D4`-byte Pause Inventory scene and calls `FUN_080164D0` to
//! scan the 83 supply count bytes (`0..0x53`) at `game_state + 0x02`, splitting nonzero entries
//! into Supplies (bit 0 clear at `0x083BD2F8 + id * 0x34`) and Story Items (bit 0 set).

use std::error::Error;
use std::fmt::{Display, Formatter};

pub const RECOVERED_ITEM_DEFINITION_COUNT: usize = 83;
pub const CATEGORY_RECORD_STRIDE: usize = 0x34;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemCategory {
    Primary,
    Secondary,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemSelectionLists {
    pub primary: Vec<u8>,
    pub secondary: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemSelectionError {
    WrongDefinitionCount { actual: usize },
    WrongCategoryTableLength { actual: usize },
}

impl Display for ItemSelectionError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongDefinitionCount { actual } => write!(
                formatter,
                "expected {RECOVERED_ITEM_DEFINITION_COUNT} item availability flags, got {actual}"
            ),
            Self::WrongCategoryTableLength { actual } => write!(
                formatter,
                "expected a category table of at least {} bytes, got {actual}",
                (RECOVERED_ITEM_DEFINITION_COUNT - 1) * CATEGORY_RECORD_STRIDE + 1
            ),
        }
    }
}

impl Error for ItemSelectionError {}

impl ItemSelectionLists {
    /// Reproduces the list partition in `FUN_000164d0`.
    ///
    /// The original scans 83 availability bytes. A nonzero byte includes the
    /// record; bit 0 of the corresponding 0x34-byte-stride category record
    /// selects the secondary list. The remaining category bits are not
    /// interpreted here.
    pub fn from_recovered_tables(
        availability: &[u8],
        category_records: &[u8],
    ) -> Result<Self, ItemSelectionError> {
        if availability.len() != RECOVERED_ITEM_DEFINITION_COUNT {
            return Err(ItemSelectionError::WrongDefinitionCount {
                actual: availability.len(),
            });
        }

        let required_category_bytes =
            (RECOVERED_ITEM_DEFINITION_COUNT - 1) * CATEGORY_RECORD_STRIDE + 1;
        if category_records.len() < required_category_bytes {
            return Err(ItemSelectionError::WrongCategoryTableLength {
                actual: category_records.len(),
            });
        }

        let mut lists = Self {
            primary: Vec::new(),
            secondary: Vec::new(),
        };

        for (index, enabled) in availability.iter().copied().enumerate() {
            if enabled == 0 {
                continue;
            }

            let category_flags = category_records[index * CATEGORY_RECORD_STRIDE];
            let destination = if category_flags & 1 == 0 {
                &mut lists.primary
            } else {
                &mut lists.secondary
            };
            destination.push(index as u8);
        }

        Ok(lists)
    }

    pub fn category_of(&self, item_index: u8) -> Option<ItemCategory> {
        if self.primary.contains(&item_index) {
            Some(ItemCategory::Primary)
        } else if self.secondary.contains(&item_index) {
            Some(ItemCategory::Secondary)
        } else {
            None
        }
    }
}

/// Vtable address of the Pause Inventory scene (`0x08049D48`, ctor `0x08016524`).
pub const PAUSE_INVENTORY_VTABLE: u32 = 0x0804_9D48;

/// ROM base address of the 83-entry supply/category table (`0x083BD2F8`, stride `0x34`).
pub const SUPPLY_CATEGORY_TABLE_ROM_ADDR: u32 = 0x083B_D2F8;

/// Clamps the Inventory list cursor after rebuilding lists (`0x08016B4E..0x08016B62`).
///
/// After using an item (`scene_push() == 1`), `0x08016AA8` calls `FUN_080164D0` and clamps
/// `obj+0x124` to `count - 1` (and then to `0` if negative/empty).
#[must_use]
pub const fn clamp_inventory_cursor(cursor: usize, list_len: usize) -> usize {
    if list_len == 0 {
        0
    } else if cursor >= list_len {
        list_len - 1
    } else {
        cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_recovered_tables_splits_primary_and_secondary() {
        let mut availability = [0u8; RECOVERED_ITEM_DEFINITION_COUNT];
        availability[2] = 3;
        availability[10] = 1;
        availability[82] = 5;

        let mut categories = vec![0u8; RECOVERED_ITEM_DEFINITION_COUNT * CATEGORY_RECORD_STRIDE];
        categories[10 * CATEGORY_RECORD_STRIDE] = 1;

        let lists = ItemSelectionLists::from_recovered_tables(&availability, &categories)
            .expect("valid tables");
        assert_eq!(lists.primary, vec![2, 82]);
        assert_eq!(lists.secondary, vec![10]);
        assert_eq!(lists.category_of(2), Some(ItemCategory::Primary));
        assert_eq!(lists.category_of(10), Some(ItemCategory::Secondary));
        assert_eq!(lists.category_of(5), None);
    }

    #[test]
    fn clamp_inventory_cursor_matches_08016b4e() {
        assert_eq!(clamp_inventory_cursor(0, 0), 0);
        assert_eq!(clamp_inventory_cursor(3, 0), 0);
        assert_eq!(clamp_inventory_cursor(2, 5), 2);
        assert_eq!(clamp_inventory_cursor(5, 5), 4);
        assert_eq!(clamp_inventory_cursor(9, 1), 0);
    }
}
