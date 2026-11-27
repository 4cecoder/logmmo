//! Save data for Dragon Ball Z: Buu's Fury: the 8 KB EEPROM image.
//!
//! The original keeps a RAM mirror of the whole 8 KB EEPROM (`save_init` 0x0803FB7C loads it at
//! boot; `save_write` 0x0803FBDE writes a range to the mirror and then to the chip in 8-byte
//! blocks). This module works on the mirror as a byte slice, so the game can back it with a file.
//! Layout, checksum and evidence are in `docs/re/save.md`.
//!
//! Records:
//! - Options at offset 0 (8 bytes): four option bytes, then a little-endian word that is the
//!   Adler-32 of the four bytes plus `OPTIONS_CHECKSUM_BIAS` (`options_load` 0x08006AE8,
//!   `options_save` 0x08006B5E).
//! - Progress slots at `SLOT_BASE + slot * SLOT_STRIDE`: `SLOT_PAYLOAD_SIZE` bytes of game state,
//!   then the Adler-32 of the payload as a little-endian word (`save_slot_read` 0x080048A0,
//!   `save_slot_write` 0x0800491A / 0x080049F2).

use std::error::Error;
use std::fmt::{Display, Formatter};

/// The EEPROM is 8 KB (`descriptor 0x087B797C`: 0x2000 bytes, 1024 eight-byte blocks).
pub const SAVE_SIZE: usize = 0x2000;

const ADLER_MODULUS: u64 = 65_521;
/// Largest run of bytes whose Adler-32 sums fit before the reduction (`save_checksum` uses 0x15B0).
const ADLER_CHUNK: usize = 0x15B0;

pub const OPTIONS_OFFSET: usize = 0;
pub const OPTIONS_SIZE: usize = 8;
/// Added to the options checksum before it is stored (`options_load` constant at 0x08006B9C).
pub const OPTIONS_CHECKSUM_BIAS: u32 = 0x1234_5678;
/// The three validated option bytes must be at most this value (`options_load` compares `> 8`).
pub const OPTION_MAX: u8 = 8;

pub const SLOT_BASE: usize = 0x10;
pub const SLOT_STRIDE: usize = 0x8B0;
pub const SLOT_PAYLOAD_SIZE: usize = 0x8A8;
const SLOT_CHECKSUM_OFFSET: usize = SLOT_PAYLOAD_SIZE;
const SLOT_CHECKSUM_SIZE: usize = 4;
/// How many whole slot records fit in the EEPROM. The game's own slot count is not confirmed.
pub const MAX_SLOTS: usize = (SAVE_SIZE - SLOT_BASE) / SLOT_STRIDE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionsRecord {
    /// Byte 0, default 4, range 0..=8. Written directly by the option setter at 0x080065E4 case 2.
    pub option0: u8,
    /// Byte 1, default 6, range 0..=8. Sound-effect volume (`sfx_set_master_volume`).
    pub sfx_volume: u8,
    /// Byte 2, default 4, range 0..=8. Music volume (`music_set_master_volume`).
    pub music_volume: u8,
    /// Byte 3, default 0. Stored and loaded, but the original does not range-check it. Purpose open.
    pub option3: u8,
}

impl Default for OptionsRecord {
    fn default() -> Self {
        Self {
            option0: 4,
            sfx_volume: 6,
            music_volume: 4,
            option3: 0,
        }
    }
}

impl OptionsRecord {
    /// Builds a record, rejecting the three validated bytes when they exceed `OPTION_MAX`.
    pub fn new(
        option0: u8,
        sfx_volume: u8,
        music_volume: u8,
        option3: u8,
    ) -> Result<Self, SaveError> {
        check_option("option0", option0)?;
        check_option("sfx_volume", sfx_volume)?;
        check_option("music_volume", music_volume)?;
        Ok(Self {
            option0,
            sfx_volume,
            music_volume,
            option3,
        })
    }

    fn data(&self) -> [u8; 4] {
        [
            self.option0,
            self.sfx_volume,
            self.music_volume,
            self.option3,
        ]
    }
}

fn check_option(field: &'static str, value: u8) -> Result<(), SaveError> {
    if value > OPTION_MAX {
        Err(SaveError::OptionOutOfRange { field, value })
    } else {
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    /// The save image is shorter than the record it must contain.
    Truncated { needed: usize, actual: usize },
    /// The slot index does not fit in the EEPROM.
    SlotOutOfRange { slot: usize, max: usize },
    /// A validated option byte is above `OPTION_MAX`.
    OptionOutOfRange { field: &'static str, value: u8 },
}

impl Display for SaveError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated { needed, actual } => {
                write!(formatter, "save data is {actual} bytes, needs {needed}")
            }
            Self::SlotOutOfRange { slot, max } => {
                write!(formatter, "save slot {slot} is out of range (max {max})")
            }
            Self::OptionOutOfRange { field, value } => {
                write!(formatter, "option {field} is {value}, above {OPTION_MAX}")
            }
        }
    }
}

impl Error for SaveError {}

/// Adler-32 as computed by `save_checksum` (0x0803FC4E): `a` starts at 1, `b` at 0, both reduced
/// modulo 65521 after every `ADLER_CHUNK` bytes, and the result is `(b << 16) | a`.
pub fn adler32(data: &[u8]) -> u32 {
    let mut a: u64 = 1;
    let mut b: u64 = 0;
    for chunk in data.chunks(ADLER_CHUNK) {
        for &byte in chunk {
            a += u64::from(byte);
            b += a;
        }
        a %= ADLER_MODULUS;
        b %= ADLER_MODULUS;
    }
    // Both values are below 65521, so the cast is lossless and the shift fits.
    ((b as u32) << 16) | (a as u32)
}

/// The stored options word for four option bytes (`FUN_08006ADA` plus the bias).
pub fn options_checksum(data: &[u8; 4]) -> u32 {
    adler32(data).wrapping_add(OPTIONS_CHECKSUM_BIAS)
}

fn slice_at(save: &[u8], offset: usize, size: usize) -> Result<&[u8], SaveError> {
    let end = offset + size;
    save.get(offset..end).ok_or(SaveError::Truncated {
        needed: end,
        actual: save.len(),
    })
}

fn slice_at_mut(save: &mut [u8], offset: usize, size: usize) -> Result<&mut [u8], SaveError> {
    let actual = save.len();
    let end = offset + size;
    save.get_mut(offset..end).ok_or(SaveError::Truncated {
        needed: end,
        actual,
    })
}

/// Reads the options record (`options_load` 0x08006AE8).
///
/// A record whose checksum does not match, or whose bytes 0..=2 exceed `OPTION_MAX`, yields the
/// defaults instead of an error, as the original does. Only a short slice is an error.
pub fn load_options(save: &[u8]) -> Result<OptionsRecord, SaveError> {
    let bytes = slice_at(save, OPTIONS_OFFSET, OPTIONS_SIZE)?;
    let data: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
    let stored = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if options_checksum(&data) != stored {
        return Ok(OptionsRecord::default());
    }
    if data[0] > OPTION_MAX || data[1] > OPTION_MAX || data[2] > OPTION_MAX {
        return Ok(OptionsRecord::default());
    }
    Ok(OptionsRecord {
        option0: data[0],
        sfx_volume: data[1],
        music_volume: data[2],
        option3: data[3],
    })
}

/// The 8 bytes `options_save` (0x08006B5E) writes: four option bytes and their checksum word.
pub fn options_bytes(record: &OptionsRecord) -> [u8; OPTIONS_SIZE] {
    let data = record.data();
    let checksum = options_checksum(&data).to_le_bytes();
    [
        data[0],
        data[1],
        data[2],
        data[3],
        checksum[0],
        checksum[1],
        checksum[2],
        checksum[3],
    ]
}

/// Writes the options record into the save image without validating it, as the original does.
pub fn write_options(save: &mut [u8], record: &OptionsRecord) -> Result<(), SaveError> {
    let target = slice_at_mut(save, OPTIONS_OFFSET, OPTIONS_SIZE)?;
    target.copy_from_slice(&options_bytes(record));
    Ok(())
}

/// Offset of a progress slot, or an error if the slot does not fit in the EEPROM.
pub fn slot_offset(slot: usize) -> Result<usize, SaveError> {
    if slot >= MAX_SLOTS {
        return Err(SaveError::SlotOutOfRange {
            slot,
            max: MAX_SLOTS,
        });
    }
    Ok(SLOT_BASE + slot * SLOT_STRIDE)
}

/// Reads a progress slot's payload (`save_slot_read` 0x080048A0).
///
/// Returns `None` when the stored checksum does not match the payload. The original then starts
/// from a fresh state instead.
pub fn read_slot(save: &[u8], slot: usize) -> Result<Option<[u8; SLOT_PAYLOAD_SIZE]>, SaveError> {
    let record = slice_at(save, slot_offset(slot)?, SLOT_STRIDE)?;
    let mut payload = [0u8; SLOT_PAYLOAD_SIZE];
    payload.copy_from_slice(&record[..SLOT_PAYLOAD_SIZE]);
    let stored = read_word(record, SLOT_CHECKSUM_OFFSET);
    if adler32(&payload) == stored {
        Ok(Some(payload))
    } else {
        Ok(None)
    }
}

/// Writes a progress slot's payload and its checksum (`save_slot_write` 0x0800491A).
///
/// The four bytes after the checksum (0x8AC..0x8B0) are left as zero. The original leaves them
/// uninitialised, and whether the game reads them is open.
pub fn write_slot(
    save: &mut [u8],
    slot: usize,
    payload: &[u8; SLOT_PAYLOAD_SIZE],
) -> Result<(), SaveError> {
    let record = slice_at_mut(save, slot_offset(slot)?, SLOT_STRIDE)?;
    record.fill(0);
    record[..SLOT_PAYLOAD_SIZE].copy_from_slice(payload);
    let checksum = adler32(payload).to_le_bytes();
    record[SLOT_CHECKSUM_OFFSET..SLOT_CHECKSUM_OFFSET + SLOT_CHECKSUM_SIZE]
        .copy_from_slice(&checksum);
    Ok(())
}

fn read_word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// String ID for the save-mode screen title (`"Save Game"`), passed to `FUN_08005460(obj, 7, 13, 0)`
/// by script accessor 140 (`0x08002720`). Resolved from string table `0x0806BCE8`.
pub const SAVE_MODE_TITLE_TEXT_ID: u16 = 7;

/// String ID drawn by the `"Saving..."` modal (`0x080496FC::vt[9]` at `0x080394E8`,
/// loading `0x0806BCE8 + 0x20`).
pub const SAVING_MODAL_TEXT_ID: u16 = 8;

/// String ID for the normal select-game screen title (`"Select Game"`).
pub const SAVE_SELECT_TITLE_TEXT_ID: u16 = 9;

/// String ID for an empty slot on the normal select-game screen (`"New Game"`).
pub const SAVE_SELECT_EMPTY_TEXT_ID: u16 = 10;

/// String ID for the delete-mode title and delete-confirm header (`"Delete Game"`),
/// loaded from `0x0806BCE8 + 0x2C` by `0x0803968C` (`0x08049CEC::vt[9]`).
pub const DELETE_GAME_TITLE_TEXT_ID: u16 = 11;

/// String ID for an empty slot in save mode (`"Empty Game"`), passed to
/// `FUN_08005460(obj, 7, 13, 0)` by accessor 140 (`0x08002720`).
pub const SAVE_MODE_EMPTY_TEXT_ID: u16 = 13;

/// String ID for each save-slot header (`"Game %d"`), loaded from `0x0806BCE8 + 0x38`
/// by `0x08005578` and formatted with `slot + 1`.
pub const SAVE_SLOT_HEADER_TEXT_ID: u16 = 14;

/// String ID for the A-button prompt (`"Select"`) added by `0x08005740` (`0x0806BCE8 + 0x5C`).
pub const PROMPT_SELECT_TEXT_ID: u16 = 23;

/// String ID for the A-button prompt (`"Delete"`) on the delete-confirm box (`0x0803957C`).
pub const PROMPT_DELETE_TEXT_ID: u16 = 25;

/// String ID for the B-button prompt (`"Cancel"`) added by `0x08005740` (`0x0806BCE8 + 0x68`)
/// and `0x0803957C`.
pub const PROMPT_CANCEL_TEXT_ID: u16 = 26;

/// String ID for the delete-confirm prompt body (`"Are you sure?"`), loaded from
/// `0x0806BCE8 + 0x6C` by `0x0803968C` (`0x08049CEC::vt[9]`).
pub const CONFIRM_ARE_YOU_SURE_TEXT_ID: u16 = 27;

/// Scene return code passed to `FUN_0803D876` on cancel in save mode (`0x08005948`, event 1)
/// and delete-confirm (`0x08039708`, event 1). Accessor 140 pushes `1 - 1 = 0`.
pub const SCENE_RETURN_CANCEL: i32 = 1;

/// Scene return code passed to `FUN_0803D876` after `"Saving..."` (`0x080496FC`) finishes
/// in `FUN_080058C6`. Accessor 140 pushes `2 - 1 = 1`.
pub const SCENE_RETURN_SAVED: i32 = 2;

/// Scene return code passed to `FUN_0803D876` on delete confirmation (`0x08039708`, event 0).
pub const SCENE_RETURN_DELETE_CONFIRM: i32 = 2;

/// Converts a save-mode scene return code (`FUN_0803D876`) into the value script accessor 140
/// (`0x08002720`) pushes onto the script stack (`result - 1`: `0` cancel, `1` saved).
#[must_use]
pub const fn accessor_140_script_result(scene_return: i32) -> i32 {
    scene_return.saturating_sub(1)
}

/// Modal prompt scenes pushed by the save-slot screens.
///
/// Confirmed from GBA vtables:
/// - `SavingModal`: vtable `0x080496FC`, pushed by `0x080058C6` on A in save mode (`0x08049504`).
///   Non-interactive (`vt[8]` = `0x08050238` ignores all input); `vt[5]` (`0x080067F4`) calls
///   `vt[10]` (`0x08039544` -> `FUN_08004962`) once child widgets are idle and returns `1`.
/// - `DeleteConfirm`: vtable `0x08049CEC`, pushed by `0x08005ABE` on A in delete mode (`0x0804947C`).
///   Interactive (`vt[8]` = `0x08039708`: A -> `2`, B -> `1`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavePromptKind {
    /// Non-interactive `"Saving..."` progress/commit modal (`0x080496FC`).
    SavingModal,
    /// Interactive `"Delete Game"` / `"Are you sure?"` confirm modal (`0x08049CEC`).
    DeleteConfirm,
}

impl SavePromptKind {
    /// Primary text ID drawn in the modal box (`vt[9]`).
    #[must_use]
    pub const fn title_text_id(self) -> u16 {
        match self {
            Self::SavingModal => SAVING_MODAL_TEXT_ID,
            Self::DeleteConfirm => DELETE_GAME_TITLE_TEXT_ID,
        }
    }

    /// Optional secondary body text ID drawn below the title (`vt[9]`).
    #[must_use]
    pub const fn body_text_id(self) -> Option<u16> {
        match self {
            Self::SavingModal => None,
            Self::DeleteConfirm => Some(CONFIRM_ARE_YOU_SURE_TEXT_ID),
        }
    }

    /// Optional A-button prompt text ID (`vt[1]`).
    #[must_use]
    pub const fn accept_label_text_id(self) -> Option<u16> {
        match self {
            Self::SavingModal => None,
            Self::DeleteConfirm => Some(PROMPT_DELETE_TEXT_ID),
        }
    }

    /// Optional B-button prompt text ID (`vt[1]`).
    #[must_use]
    pub const fn cancel_label_text_id(self) -> Option<u16> {
        match self {
            Self::SavingModal => None,
            Self::DeleteConfirm => Some(PROMPT_CANCEL_TEXT_ID),
        }
    }

    /// Whether the modal accepts player button input (`vt[8]`).
    #[must_use]
    pub const fn is_interactive(self) -> bool {
        match self {
            Self::SavingModal => false,
            Self::DeleteConfirm => true,
        }
    }
}

/// Execution plan for committing a save from save mode (`0x08005948` event 0 -> `0x080058C6`).
///
/// Confirmed from `0x08005948` and `0x080058C6`: pressing A on either an empty or an already
/// occupied slot performs no overwrite confirmation prompt. It immediately pushes `"Saving..."`
/// (`0x080496FC`), commits via `0x08039544` (`FUN_08004962`), writes the chosen slot to IWRAM
/// `0x03001910`, and closes the save scene with `FUN_0803D876(2)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveCommitPlan {
    /// Target slot index (`0..MAX_SLOTS`).
    pub slot: usize,
    /// True if the target slot already held a valid save before this write.
    pub overwrites_existing: bool,
    /// Always `false` in the GBA ROM (`0x080058C6` has no overwrite confirmation box).
    pub requires_confirm: bool,
    /// Text ID shown while committing (`SAVING_MODAL_TEXT_ID` = 8, `"Saving..."`).
    pub modal_text_id: u16,
    /// Return code passed to `FUN_0803D876` (`SCENE_RETURN_SAVED` = 2).
    pub scene_return_code: i32,
    /// Active slot value written to IWRAM `0x03001910` after `scene_push` returns.
    pub active_slot_iwram_update: usize,
}

/// Builds the confirmed GBA save-commit plan for pressing A on `slot` in save mode (`0x08005948`).
pub fn plan_save_commit(slot: usize, slot_occupied: bool) -> Result<SaveCommitPlan, SaveError> {
    if slot >= MAX_SLOTS {
        return Err(SaveError::SlotOutOfRange {
            slot,
            max: MAX_SLOTS,
        });
    }
    Ok(SaveCommitPlan {
        slot,
        overwrites_existing: slot_occupied,
        requires_confirm: false,
        modal_text_id: SAVING_MODAL_TEXT_ID,
        scene_return_code: SCENE_RETURN_SAVED,
        active_slot_iwram_update: slot,
    })
}

/// Result of dispatching a scene event to the delete-confirm modal (`0x08049CEC::vt[8]` at `0x08039708`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeleteConfirmOutcome {
    /// Event ignored; modal stays open.
    Stay,
    /// Event 0 (A): confirm deletion (`FUN_0803D876(2)`).
    Confirm,
    /// Event 1 (B): cancel deletion (`FUN_0803D876(1)`).
    Cancel,
}

impl DeleteConfirmOutcome {
    /// Scene return code passed to `FUN_0803D876`, or `None` if the modal remains open.
    #[must_use]
    pub const fn scene_return_code(self) -> Option<i32> {
        match self {
            Self::Stay => None,
            Self::Confirm => Some(SCENE_RETURN_DELETE_CONFIRM),
            Self::Cancel => Some(SCENE_RETURN_CANCEL),
        }
    }
}

/// Dispatches a GBA scene event ID (`0` = A, `1` = B) to the delete-confirm handler (`0x08039708`).
#[must_use]
pub const fn step_delete_confirm(event_id: u32) -> DeleteConfirmOutcome {
    match event_id {
        0 => DeleteConfirmOutcome::Confirm,
        1 => DeleteConfirmOutcome::Cancel,
        _ => DeleteConfirmOutcome::Stay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_save() -> Vec<u8> {
        vec![0xFF; SAVE_SIZE]
    }

    fn naive_adler(data: &[u8]) -> u32 {
        let mut a: u64 = 1;
        let mut b: u64 = 0;
        for &byte in data {
            a = (a + u64::from(byte)) % ADLER_MODULUS;
            b = (b + a) % ADLER_MODULUS;
        }
        ((b as u32) << 16) | (a as u32)
    }

    #[test]
    fn adler32_matches_known_vectors() {
        assert_eq!(adler32(&[]), 1);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(adler32(&[0, 0, 0, 0]), 0x0004_0001);
    }

    #[test]
    fn adler32_chunked_reduction_matches_naive_reduction() {
        let data: Vec<u8> = (0..(3 * ADLER_CHUNK + 17))
            .map(|index| (index * 37 % 256) as u8)
            .collect();
        assert_eq!(adler32(&data), naive_adler(&data));
        let all_ff = vec![0xFF; 2 * ADLER_CHUNK + 5];
        assert_eq!(adler32(&all_ff), naive_adler(&all_ff));
    }

    #[test]
    fn options_checksum_adds_bias() {
        assert_eq!(options_checksum(&[4, 6, 4, 0]), 0x1262_5687);
    }

    #[test]
    fn default_options_bytes_match_original_defaults() {
        let bytes = options_bytes(&OptionsRecord::default());
        assert_eq!(bytes, [4, 6, 4, 0, 0x87, 0x56, 0x62, 0x12]);
    }

    #[test]
    fn options_round_trip() {
        let record = OptionsRecord::new(1, 8, 0, 200).expect("valid options");
        let mut save = blank_save();
        write_options(&mut save, &record).expect("write");
        assert_eq!(load_options(&save).expect("load"), record);
    }

    #[test]
    fn blank_save_falls_back_to_defaults() {
        let save = blank_save();
        assert_eq!(load_options(&save).expect("load"), OptionsRecord::default());
    }

    #[test]
    fn bad_checksum_falls_back_to_defaults() {
        let mut save = blank_save();
        write_options(&mut save, &OptionsRecord::new(0, 1, 2, 3).expect("valid")).expect("write");
        save[OPTIONS_OFFSET + 5] ^= 0x01;
        assert_eq!(load_options(&save).expect("load"), OptionsRecord::default());
    }

    #[test]
    fn out_of_range_validated_byte_falls_back_to_defaults() {
        for index in [0usize, 1, 2] {
            let mut data = [4u8, 6, 4, 0];
            data[index] = 9;
            let mut save = blank_save();
            let checksum = options_checksum(&data).to_le_bytes();
            save[..4].copy_from_slice(&data);
            save[4..8].copy_from_slice(&checksum);
            assert_eq!(
                load_options(&save).expect("load"),
                OptionsRecord::default(),
                "byte {index} = 9 must fall back"
            );
        }
    }

    #[test]
    fn option3_is_loaded_without_range_check() {
        let data = [0u8, 0, 0, 0xC8];
        let mut save = blank_save();
        let checksum = options_checksum(&data).to_le_bytes();
        save[..4].copy_from_slice(&data);
        save[4..8].copy_from_slice(&checksum);
        assert_eq!(load_options(&save).expect("load").option3, 0xC8);
    }

    #[test]
    fn options_new_rejects_values_above_eight() {
        assert_eq!(
            OptionsRecord::new(4, 9, 4, 0),
            Err(SaveError::OptionOutOfRange {
                field: "sfx_volume",
                value: 9
            })
        );
        assert!(OptionsRecord::new(8, 8, 8, 255).is_ok());
    }

    #[test]
    fn loaded_volumes_are_within_range() {
        let mut save = blank_save();
        for value in 0..=OPTION_MAX {
            let record = OptionsRecord::new(value, value, value, 0).expect("valid");
            write_options(&mut save, &record).expect("write");
            let loaded = load_options(&save).expect("load");
            assert!(loaded.option0 <= OPTION_MAX);
            assert!(loaded.sfx_volume <= OPTION_MAX);
            assert!(loaded.music_volume <= OPTION_MAX);
        }
    }

    #[test]
    fn short_save_is_an_error() {
        assert_eq!(
            load_options(&[0u8; 7]),
            Err(SaveError::Truncated {
                needed: 8,
                actual: 7
            })
        );
    }

    #[test]
    fn slot_round_trip() {
        let mut payload = [0u8; SLOT_PAYLOAD_SIZE];
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        let mut save = blank_save();
        write_slot(&mut save, 1, &payload).expect("write");
        assert_eq!(read_slot(&save, 1).expect("read"), Some(payload));
    }

    #[test]
    fn slot_checksum_is_stored_after_payload() {
        let payload = [7u8; SLOT_PAYLOAD_SIZE];
        let mut save = blank_save();
        write_slot(&mut save, 0, &payload).expect("write");
        let offset = slot_offset(0).expect("offset");
        let stored = read_word(&save[offset..], SLOT_CHECKSUM_OFFSET);
        assert_eq!(stored, adler32(&payload));
    }

    #[test]
    fn corrupt_slot_reads_as_none() {
        let payload = [3u8; SLOT_PAYLOAD_SIZE];
        let mut save = blank_save();
        write_slot(&mut save, 2, &payload).expect("write");
        let offset = slot_offset(2).expect("offset");
        save[offset + 100] ^= 0x40;
        assert_eq!(read_slot(&save, 2).expect("read"), None);
    }

    #[test]
    fn slot_offsets_follow_the_stride() {
        assert_eq!(slot_offset(0), Ok(0x10));
        assert_eq!(slot_offset(1), Ok(0x10 + 0x8B0));
        assert_eq!(MAX_SLOTS, 3);
        assert_eq!(
            slot_offset(MAX_SLOTS),
            Err(SaveError::SlotOutOfRange {
                slot: MAX_SLOTS,
                max: MAX_SLOTS
            })
        );
    }

    #[test]
    fn slot_record_fits_in_save() {
        let last = slot_offset(MAX_SLOTS - 1).expect("offset") + SLOT_STRIDE;
        assert!(last <= SAVE_SIZE);
    }

    #[test]
    fn accessor_140_script_result_matches_gba_subtract_one() {
        assert_eq!(accessor_140_script_result(SCENE_RETURN_CANCEL), 0);
        assert_eq!(accessor_140_script_result(SCENE_RETURN_SAVED), 1);
    }

    #[test]
    fn saving_modal_is_non_interactive_and_uses_saving_text_id() {
        let prompt = SavePromptKind::SavingModal;
        assert_eq!(prompt.title_text_id(), SAVING_MODAL_TEXT_ID);
        assert_eq!(prompt.body_text_id(), None);
        assert_eq!(prompt.accept_label_text_id(), None);
        assert_eq!(prompt.cancel_label_text_id(), None);
        assert!(!prompt.is_interactive());
    }

    #[test]
    fn delete_confirm_modal_is_interactive_and_uses_confirmed_text_ids() {
        let prompt = SavePromptKind::DeleteConfirm;
        assert_eq!(prompt.title_text_id(), DELETE_GAME_TITLE_TEXT_ID);
        assert_eq!(prompt.body_text_id(), Some(CONFIRM_ARE_YOU_SURE_TEXT_ID));
        assert_eq!(prompt.accept_label_text_id(), Some(PROMPT_DELETE_TEXT_ID));
        assert_eq!(prompt.cancel_label_text_id(), Some(PROMPT_CANCEL_TEXT_ID));
        assert!(prompt.is_interactive());
    }

    #[test]
    fn full_slot_save_commits_directly_without_overwrite_confirm() {
        let occupied = plan_save_commit(1, true).expect("valid slot");
        assert!(occupied.overwrites_existing);
        assert!(!occupied.requires_confirm);
        assert_eq!(occupied.modal_text_id, SAVING_MODAL_TEXT_ID);
        assert_eq!(occupied.scene_return_code, SCENE_RETURN_SAVED);
        assert_eq!(occupied.active_slot_iwram_update, 1);

        let empty = plan_save_commit(0, false).expect("valid slot");
        assert!(!empty.overwrites_existing);
        assert!(!empty.requires_confirm);
        assert_eq!(empty.active_slot_iwram_update, 0);

        assert_eq!(
            plan_save_commit(MAX_SLOTS, false),
            Err(SaveError::SlotOutOfRange {
                slot: MAX_SLOTS,
                max: MAX_SLOTS
            })
        );
    }

    #[test]
    fn delete_confirm_event_handler_maps_a_to_2_and_b_to_1() {
        assert_eq!(step_delete_confirm(0), DeleteConfirmOutcome::Confirm);
        assert_eq!(step_delete_confirm(0).scene_return_code(), Some(2));
        assert_eq!(step_delete_confirm(1), DeleteConfirmOutcome::Cancel);
        assert_eq!(step_delete_confirm(1).scene_return_code(), Some(1));
        assert_eq!(step_delete_confirm(2), DeleteConfirmOutcome::Stay);
        assert_eq!(step_delete_confirm(2).scene_return_code(), None);
    }
}
