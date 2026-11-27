//! Experience a defeated field enemy pays the leader, from its object type record.
//!
//! The amount is the record's header word (`+0x00`, the whole u32). **Confirmed** in the emulator for three
//! types: type 8 (`0x4B`, 75 EXP, `docs/re/combat.md`), type 15 (`0x46`, 70 EXP, area (2, 12)) and type 85
//! (`0x190`, 400 EXP, the golden fighter at the cave mouth on (1, 15): the XP word `0x03001584` went from `0x898`
//! to `0xA28`, one frame after its counter reached zero). The reward path is the defeat callback `0x08018950`
//! and the message its dispatch frees (`0x08011A1E` to `0x0804F82C`), which adds the amount to the leader through
//! `0x080043D8`.
//!
//! The byte-only reading is refuted: type 85 pays `0x190`, and its low byte is `0x90` (144). **Inferred** for
//! the general case: the whole word. The headers of the strong types rise with their counters (type 8: 75 of 125,
//! type 15: 70 of 115, type 85: 400 of 565, type 28: `0x6865` of 45000, type 60: `0x177AF` of 125000), which a
//! whole-word reading fits and a halfword reading does not for type 60. Not measured: a kill of type 60 or 28.
//! **Open**: confirm with one kill of a type whose header is above `0xFFFF`.

/// The experience one defeat of an enemy with header word `header` pays (the whole word; **inferred**, see the
/// module note).
pub fn defeat_experience(header: u32) -> u32 {
    header
}

#[cfg(test)]
mod tests {
    use super::defeat_experience;

    #[test]
    fn the_confirmed_kills_pay_their_record_word() {
        let cases = [(0x4B, 75), (0x46, 70), (0x190, 400)];
        for (header, expected) in cases {
            assert_eq!(defeat_experience(header), expected, "header {header:#x}");
        }
    }

    #[test]
    fn the_whole_word_is_paid_not_the_low_byte() {
        assert_eq!(defeat_experience(0x0000_0190), 400);
        assert_eq!(defeat_experience(0x0000_0000), 0);
    }
}
