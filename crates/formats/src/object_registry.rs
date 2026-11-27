//! The field's one object registry: placed field objects, script-spawned actors and the players
//! share these lookups, the list runner and the message delivery (`docs/re/script-commands.md`,
//! accessors 55, 98 to 105 and 145; `docs/re/cutscene-actors.md`).
//!
//! The registry is the game's `FieldObject` list. The functions here are generic over
//! [`Registered`], so the same rules run on any entry type and are tested without the game.

use std::collections::BTreeMap;

use crate::cutscene_actors::CommandList;

/// The placement id the field's own objects carry (`0xFFFFFFFF` in the object word `+0x198`,
/// **confirmed** from the factory `FUN_0800FD62`'s caller; objects the spawn list made carry their
/// list index instead).
pub const FIELD_MADE_PLACEMENT: i32 = -1;

/// A position, facing and animation an entry is drawn and walked with. Positions are 24.8 fixed
/// point, as the original keeps them (`+0x1A0`, `+0x1A4`).
pub trait ActorPose {
    fn position(&self) -> (i32, i32);
    fn set_position(&mut self, position: (i32, i32));
    fn facing(&self) -> u8;
    fn set_facing(&mut self, facing: u8);
    fn animation(&self) -> u8;
    fn set_animation(&mut self, animation: u8);
    fn placed(&self) -> bool;
    fn set_placed(&mut self);
    /// Accessor 77: removes/hides the actor once reached in its command list.
    fn despawn(&mut self) {}
}

/// An entry of the registry: its identity, its binding and its command list.
pub trait Registered: ActorPose {
    /// The script slot the entry answers to, when a script named it.
    fn slot(&self) -> Option<i32>;
    /// The spawn entry's placement id (`+0x198`), or [`FIELD_MADE_PLACEMENT`].
    fn placement(&self) -> i32;
    /// The character record the entry is bound to (`+0x58` in the original), as the party index.
    fn character(&self) -> Option<usize>;
    /// The object id the lookup `FUN_08011C70(manager + 0x18, 8, id)` matches: the word `+0x14` of
    /// a map layer object is its index in the map's layer records (**confirmed**, `FUN_0800CFE0`
    /// and `FUN_0800D233` answer code 8 when `u16 +0x14 == id`). None for entries without one.
    fn object_id(&self) -> Option<i32> {
        None
    }
    fn list(&self) -> &CommandList;
    fn list_mut(&mut self) -> &mut CommandList;
    /// Message `message` broadcast to the object list (accessor 145). The decoded classes have no
    /// receiver for message 0x13 (**confirmed** from the handlers `FUN_0800FAFA`, `FUN_080102D8`
    /// and `FUN_0800F40E`), so the default answers no.
    fn receive(&mut self, _message: i32) -> bool {
        false
    }
}

/// One object of the census the host reads for accessor 55: the two keys the match rules test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Census {
    pub placement: i32,
    pub character: Option<usize>,
}

/// The number of objects accessor 55 counts for `value` (`0x08011CCA`, **confirmed** rules): a
/// negative value names placement `-(value + 1)` (code 7); otherwise the character record `value`
/// is bound to (code 5, the record as `character_of_value` gives it, **inferred**).
pub fn count_matching(census: &[Census], value: i32) -> usize {
    if value < 0 {
        let wanted = placement_of_value(value);
        census
            .iter()
            .filter(|object| object.placement == wanted)
            .count()
    } else {
        let wanted = character_of_value(value);
        census
            .iter()
            .filter(|object| wanted.is_some() && object.character == wanted)
            .count()
    }
}

/// The placement word a script value names (`-(value + 1)`, **confirmed**).
pub fn placement_of_value(value: i32) -> i32 {
    value.wrapping_add(1).wrapping_neg()
}

/// The character index a script value names for accessor 55's code 5. `FUN_08000158` reads 0 as
/// the active record and 1 to 8 as records 1 to 8; the port takes the party index `value - 1`, and
/// the active record as party index 0 (**inferred**).
pub fn character_of_value(value: i32) -> Option<usize> {
    match value {
        0 => Some(0),
        1..=8 => usize::try_from(value - 1).ok(),
        _ => None,
    }
}

/// The census of the entries, in order.
pub fn census<T: Registered>(entries: &[T]) -> Vec<Census> {
    entries
        .iter()
        .map(|entry| Census {
            placement: entry.placement(),
            character: entry.character(),
        })
        .collect()
}

/// The index of the entry bound to `slot`.
pub fn find_slot<T: Registered>(entries: &[T], slot: i32) -> Option<usize> {
    entries.iter().position(|entry| entry.slot() == Some(slot))
}

/// The index of the entry whose object id is `id`. Accessors 98 to 105 name their object this way
/// (`FUN_08011C70(manager + 0x18, 8, id)`, **confirmed**); an id that names no entry is None.
pub fn find_object<T: Registered>(entries: &[T], id: i32) -> Option<usize> {
    entries
        .iter()
        .position(|entry| entry.object_id() == Some(id))
}

/// The entry bound to `slot`, made by `make` when none is.
pub fn slot_entry<T: Registered>(
    entries: &mut Vec<T>,
    slot: i32,
    make: impl FnOnce(i32) -> T,
) -> &mut T {
    let index = match find_slot(entries, slot) {
        Some(index) => index,
        None => {
            entries.push(make(slot));
            entries.len() - 1
        }
    };
    &mut entries[index]
}

/// The positions of the entries that have a slot, by slot (24.8). A link faces them whether or not
/// a command placed them: an entry that was never placed is at its start position (0, 0), as the
/// original's actor is (**inferred**).
pub fn slot_positions<T: Registered>(entries: &[T]) -> BTreeMap<i32, (i32, i32)> {
    entries
        .iter()
        .filter_map(|entry| Some((entry.slot()?, entry.position())))
        .collect()
}

/// Runs one frame of every entry's list (`FUN_080193AE` with message 0x0C). The list is taken out
/// of its entry while it runs, so the entry can be updated with it.
pub fn step_lists<T: Registered>(entries: &mut [T], positions: &BTreeMap<i32, (i32, i32)>) {
    for entry in entries {
        if entry.list().is_empty() {
            continue;
        }
        let mut list = std::mem::take(entry.list_mut());
        list.step(entry, positions);
        *entry.list_mut() = list;
    }
}

/// Whether the entry bound to `slot` has a command still to run.
pub fn slot_busy<T: Registered>(entries: &[T], slot: i32) -> bool {
    find_slot(entries, slot).is_some_and(|index| entries[index].list().is_busy())
}

/// Whether any entry has a command still to run (the queue's wait, accessor 58).
pub fn any_busy<T: Registered>(entries: &[T]) -> bool {
    entries.iter().any(|entry| entry.list().is_busy())
}

/// Delivers `message` to every entry; the number of entries that took it.
pub fn broadcast<T: Registered>(entries: &mut [T], message: i32) -> usize {
    entries
        .iter_mut()
        .map(|entry| entry.receive(message))
        .filter(|took| *took)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default)]
    struct Entry {
        slot: Option<i32>,
        placement: i32,
        character: Option<usize>,
        position: (i32, i32),
        placed: bool,
        facing: u8,
        animation: u8,
        list: CommandList,
    }

    impl ActorPose for Entry {
        fn position(&self) -> (i32, i32) {
            self.position
        }
        fn set_position(&mut self, position: (i32, i32)) {
            self.position = position;
        }
        fn facing(&self) -> u8 {
            self.facing
        }
        fn set_facing(&mut self, facing: u8) {
            self.facing = facing;
        }
        fn animation(&self) -> u8 {
            self.animation
        }
        fn set_animation(&mut self, animation: u8) {
            self.animation = animation;
        }
        fn placed(&self) -> bool {
            self.placed
        }
        fn set_placed(&mut self) {
            self.placed = true;
        }
    }

    impl Registered for Entry {
        fn slot(&self) -> Option<i32> {
            self.slot
        }
        fn placement(&self) -> i32 {
            self.placement
        }
        fn character(&self) -> Option<usize> {
            self.character
        }
        fn list(&self) -> &CommandList {
            &self.list
        }
        fn list_mut(&mut self) -> &mut CommandList {
            &mut self.list
        }
        fn receive(&mut self, message: i32) -> bool {
            message == 0x13 && self.slot.is_some()
        }
    }

    fn entry(placement: i32) -> Entry {
        Entry {
            placement,
            ..Entry::default()
        }
    }

    #[test]
    fn a_negative_value_counts_the_placement_it_names() {
        let entries = [entry(0), entry(1), entry(1), entry(FIELD_MADE_PLACEMENT)];
        assert_eq!(placement_of_value(-1), 0);
        assert_eq!(placement_of_value(-2), 1);
        assert_eq!(count_matching(&census(&entries), -2), 2);
        assert_eq!(count_matching(&census(&entries), -1), 1);
        assert_eq!(count_matching(&census(&entries), -5), 0);
    }

    /// The argument of code 7 is `-(value + 1)` for a negative value (`FUN_08000C4E`, **confirmed**),
    /// so it is never negative and the field's own objects (placement -1) can never match it.
    #[test]
    fn the_field_made_placement_is_never_matched_by_accessor_55() {
        let entries = [entry(FIELD_MADE_PLACEMENT)];
        for value in [-1, -2, -1000, 0, 1, 8] {
            assert_eq!(count_matching(&census(&entries), value), 0, "value {value}");
        }
    }

    #[test]
    fn a_non_negative_value_counts_the_character_it_names() {
        let mut bound = entry(0);
        bound.character = Some(1);
        let entries = [bound, entry(0)];
        assert_eq!(character_of_value(2), Some(1));
        assert_eq!(character_of_value(0), Some(0));
        assert_eq!(character_of_value(9), None);
        assert_eq!(count_matching(&census(&entries), 2), 1);
        assert_eq!(count_matching(&census(&entries), 9), 0);
    }

    #[test]
    fn slots_find_or_make_their_entry() {
        let mut entries: Vec<Entry> = Vec::new();
        assert_eq!(find_slot(&entries, 40), None);
        slot_entry(&mut entries, 40, |slot| Entry {
            slot: Some(slot),
            ..Entry::default()
        });
        slot_entry(&mut entries, 40, |slot| Entry {
            slot: Some(slot),
            ..Entry::default()
        });
        assert_eq!(entries.len(), 1);
        assert_eq!(find_slot(&entries, 40), Some(0));
    }

    #[test]
    fn broadcast_counts_the_entries_that_take_the_message() {
        let mut entries = [
            Entry {
                slot: Some(1),
                ..Entry::default()
            },
            Entry::default(),
        ];
        assert_eq!(broadcast(&mut entries, 0x13), 1);
        assert_eq!(broadcast(&mut entries, 0x14), 0);
    }

    #[test]
    fn slot_positions_list_the_entries_with_a_slot() {
        let mut placed = Entry {
            slot: Some(7),
            position: (256, 512),
            ..Entry::default()
        };
        placed.set_placed();
        let unplaced = Entry {
            slot: Some(8),
            ..Entry::default()
        };
        let free = Entry::default();
        let positions = slot_positions(&[placed, unplaced, free]);
        assert_eq!(positions, BTreeMap::from([(7, (256, 512)), (8, (0, 0))]));
    }
}
