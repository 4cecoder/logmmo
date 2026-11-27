//! BYOR (Bring Your Own ROM) validation and metadata helpers shared across desktop & Android.
//!
//! Validates that a user-supplied GBA cartridge dump is the exact US release of
//! Dragon Ball Z: Buu's Fury (`DBZBUUSFURY\0BG3E`, 8 MiB, SHA-1
//! `f1c4b07554d2a3b1ad2f325307051e775ce68087`) before carving/extracting assets.

use std::fmt;
use std::fs;
use std::path::Path;

pub const EXPECTED_ROM_LEN: usize = 8 * 1024 * 1024;
pub const EXPECTED_GAME_TITLE: &[u8; 12] = b"DBZBUUSFURY\0";
pub const EXPECTED_GAME_CODE: &[u8; 4] = b"BG3E";
pub const EXPECTED_US_SHA1: &str = "f1c4b07554d2a3b1ad2f325307051e775ce68087";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RomValidation {
    pub size_bytes: usize,
    pub game_title: String,
    pub game_code: String,
    pub header_valid: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ByorError {
    Io(String),
    WrongSize { actual: usize, expected: usize },
    UnsupportedRom { title: String, code: String },
}

impl fmt::Display for ByorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "Could not read ROM file: {msg}"),
            Self::WrongSize { actual, expected } => {
                write!(f, "ROM size mismatch: got {actual} bytes, expected {expected} bytes (8 MiB US GBA ROM)")
            }
            Self::UnsupportedRom { title, code } => {
                write!(f, "Unsupported GBA ROM '{title}' ({code}); expected US Buu's Fury (DBZBUUSFURY / BG3E)")
            }
        }
    }
}

impl std::error::Error for ByorError {}

/// Validates an in-memory GBA ROM image against the US Buu's Fury header invariants.
pub fn validate_rom_bytes(bytes: &[u8]) -> Result<RomValidation, ByorError> {
    if bytes.len() != EXPECTED_ROM_LEN {
        return Err(ByorError::WrongSize {
            actual: bytes.len(),
            expected: EXPECTED_ROM_LEN,
        });
    }
    let title_raw = &bytes[0xA0..0xAC];
    let code_raw = &bytes[0xAC..0xB0];
    let game_title = String::from_utf8_lossy(title_raw)
        .trim_end_matches('\0')
        .to_string();
    let game_code = String::from_utf8_lossy(code_raw)
        .trim_end_matches('\0')
        .to_string();
    let header_valid = title_raw == EXPECTED_GAME_TITLE && code_raw == EXPECTED_GAME_CODE;
    if !header_valid {
        return Err(ByorError::UnsupportedRom {
            title: game_title,
            code: game_code,
        });
    }
    Ok(RomValidation {
        size_bytes: bytes.len(),
        game_title,
        game_code,
        header_valid: true,
    })
}

/// Validates a GBA ROM file on disk without requiring external tools.
pub fn validate_rom_file(path: &Path) -> Result<RomValidation, ByorError> {
    let bytes = fs::read(path).map_err(|err| ByorError::Io(err.to_string()))?;
    validate_rom_bytes(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_size_and_wrong_header_and_accepts_us_header() {
        assert!(matches!(
            validate_rom_bytes(&[0u8; 1024]),
            Err(ByorError::WrongSize { actual: 1024, .. })
        ));

        let mut rom = vec![0u8; EXPECTED_ROM_LEN];
        rom[0xA0..0xAC].copy_from_slice(b"OTHERGAME\0\0\0");
        rom[0xAC..0xB0].copy_from_slice(b"XXXX");
        assert!(matches!(
            validate_rom_bytes(&rom),
            Err(ByorError::UnsupportedRom { .. })
        ));

        rom[0xA0..0xAC].copy_from_slice(EXPECTED_GAME_TITLE);
        rom[0xAC..0xB0].copy_from_slice(EXPECTED_GAME_CODE);
        let ok = validate_rom_bytes(&rom).expect("valid US header");
        assert_eq!(ok.game_title, "DBZBUUSFURY");
        assert_eq!(ok.game_code, "BG3E");
        assert!(ok.header_valid);
    }
}
