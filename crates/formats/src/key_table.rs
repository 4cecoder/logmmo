//! The four-byte key table behind accessor 82 (`0x0800154A`, `0x0802B8F0`, **confirmed**).
//!
//! The script packs four operands into a key and the game picks the table entry whose four bytes
//! are nearest to it by squared distance (`0x0802B8F0`). The entry's value is a ROM pointer, which
//! the command appends to the slot's list (`0x0801936A`) as a command of vtable `0x0804D4A8`. What
//! that command does is open. A zero value is an entry with no command.
//!
//! The key is in memory order (`[d, c, b, a]` for the operands `a` to `d` popped top first; the
//! table compares byte 0 first). The table is `0x0802B978` (20 entries of 8 bytes, read from the ROM).

/// The 20 entries, in ROM order. The first entry at the least distance wins.
pub const KEY_TABLE: [([u8; 4], u32); 20] = [
    ([0x00, 0x00, 0x00, 0x00], 0x0000_0000),
    ([0x00, 0x00, 0x00, 0x40], 0x0805_692C),
    ([0x00, 0x00, 0x00, 0x80], 0x0805_6A2C),
    ([0x00, 0x00, 0x00, 0xC0], 0x0805_6B2C),
    ([0xFF, 0x00, 0x00, 0x00], 0x0000_0000),
    ([0xFF, 0x00, 0x00, 0x40], 0x0805_6C2C),
    ([0xFF, 0x00, 0x00, 0x80], 0x0805_6D2C),
    ([0xFF, 0x00, 0x00, 0xC0], 0x0805_6E2C),
    ([0xFF, 0xFF, 0xFF, 0x00], 0x0000_0000),
    ([0xFF, 0xFF, 0xFF, 0x20], 0x0805_6F2C),
    ([0xFF, 0xFF, 0xFF, 0x40], 0x0805_702C),
    ([0xFF, 0xFF, 0xFF, 0x60], 0x0805_712C),
    ([0xFF, 0xFF, 0xFF, 0x80], 0x0805_722C),
    ([0xFF, 0xFF, 0xFF, 0xC0], 0x0805_732C),
    ([0xFF, 0xFF, 0xFF, 0xFF], 0x0805_742C),
    ([0x80, 0xFF, 0x80, 0x00], 0x0000_0000),
    ([0x80, 0xFF, 0x80, 0x20], 0x0805_752C),
    ([0x80, 0xFF, 0x80, 0x40], 0x0805_762C),
    ([0x80, 0xFF, 0x80, 0x60], 0x0805_772C),
    ([0x80, 0xFF, 0x80, 0x80], 0x0805_782C),
];

/// The value of the entry nearest to `key` by squared byte distance (`0x0802B8F0`). The first entry
/// at the least distance wins, as the original's strict `<` keeps the first.
pub fn nearest_value(key: [u8; 4]) -> u32 {
    let mut best = (i64::MAX, 0_u32);
    for (entry, value) in KEY_TABLE {
        let distance: i64 = entry
            .iter()
            .zip(key)
            .map(|(&a, b)| {
                let difference = i64::from(a) - i64::from(b);
                difference * difference
            })
            .sum();
        if distance < best.0 {
            best = (distance, value);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::{KEY_TABLE, nearest_value};

    #[test]
    fn an_exact_key_gives_its_entry_value() {
        for (entry, value) in KEY_TABLE {
            assert_eq!(nearest_value(entry), value, "entry {entry:02X?}");
        }
    }

    #[test]
    fn a_near_key_gives_the_nearest_entry() {
        assert_eq!(nearest_value([0x00, 0x00, 0x00, 0x44]), 0x0805_692C);
        assert_eq!(nearest_value([0xFE, 0x00, 0x00, 0x40]), 0x0805_6C2C);
    }

    #[test]
    fn a_tie_goes_to_the_earlier_entry() {
        // Entries 1 (0x40) and 2 (0x80) are both 0x20 away from 0x60.
        assert_eq!(nearest_value([0x00, 0x00, 0x00, 0x60]), 0x0805_692C);
    }
}
