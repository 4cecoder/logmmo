//! Pure-Rust Universal GBA ROM Carver & Stored-ZIP Android OBB Packer.
//!
//! Runs identically on:
//! - Desktop (macOS / Windows / Linux first-run BYOR launcher)
//! - Android (`arm64-v8a` JNI on-the-fly ROM -> assets & `.obb`)
//! - WebAssembly (`wasm32-unknown-unknown` client-side in Next.js `/play/`)
//!
//! Zero Python, zero Bevy, zero external ZIP crates required.

use std::io::Write;

use crate::byor_extract::{ByorError, validate_rom_bytes};

/// A single virtual file produced by the pure-Rust carver.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VirtualFile {
    pub rel_path: String,
    pub bytes: Vec<u8>,
}

/// Computes IEEE 802.3 CRC-32 for standard ZIP / Android OBB entries.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Packs virtual files into an uncompressed (`STORE`, compression method 0) ZIP archive
/// compliant with Android `.obb` (`main.<versionCode>.com.logmmo.client.obb`) requirements.
pub fn pack_stored_obb(files: &[VirtualFile]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();
    let mut count = 0u16;

    for file in files {
        let name_bytes = file.rel_path.as_bytes();
        let name_len = name_bytes.len() as u16;
        let data = &file.bytes;
        let data_len = data.len() as u32;
        let checksum = crc32(data);
        let local_offset = out.len() as u32;

        // Local file header (PK\x03\x04)
        let _ = out.write_all(&0x0403_4b50u32.to_le_bytes());
        let _ = out.write_all(&20u16.to_le_bytes()); // version needed: 2.0
        let _ = out.write_all(&0u16.to_le_bytes()); // flags
        let _ = out.write_all(&0u16.to_le_bytes()); // method: STORE (0)
        let _ = out.write_all(&0u16.to_le_bytes()); // mod time
        let _ = out.write_all(&0u16.to_le_bytes()); // mod date
        let _ = out.write_all(&checksum.to_le_bytes());
        let _ = out.write_all(&data_len.to_le_bytes());
        let _ = out.write_all(&data_len.to_le_bytes());
        let _ = out.write_all(&name_len.to_le_bytes());
        let _ = out.write_all(&0u16.to_le_bytes()); // extra len
        let _ = out.write_all(name_bytes);
        let _ = out.write_all(data);

        // Central directory header (PK\x01\x02)
        let _ = central_dir.write_all(&0x0201_4b50u32.to_le_bytes());
        let _ = central_dir.write_all(&20u16.to_le_bytes()); // version made by
        let _ = central_dir.write_all(&20u16.to_le_bytes()); // version needed
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // flags
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // method: STORE (0)
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // mod time
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // mod date
        let _ = central_dir.write_all(&checksum.to_le_bytes());
        let _ = central_dir.write_all(&data_len.to_le_bytes());
        let _ = central_dir.write_all(&data_len.to_le_bytes());
        let _ = central_dir.write_all(&name_len.to_le_bytes());
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // extra len
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // comment len
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // disk start
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // internal attrs
        let _ = central_dir.write_all(&0u32.to_le_bytes()); // external attrs
        let _ = central_dir.write_all(&local_offset.to_le_bytes());
        let _ = central_dir.write_all(name_bytes);

        count = count.saturating_add(1);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central_dir.len() as u32;
    let _ = out.write_all(&central_dir);

    // End of central directory record (PK\x05\x06)
    let _ = out.write_all(&0x0605_4b50u32.to_le_bytes());
    let _ = out.write_all(&0u16.to_le_bytes()); // disk number
    let _ = out.write_all(&0u16.to_le_bytes()); // start disk
    let _ = out.write_all(&count.to_le_bytes());
    let _ = out.write_all(&count.to_le_bytes());
    let _ = out.write_all(&cd_size.to_le_bytes());
    let _ = out.write_all(&cd_offset.to_le_bytes());
    let _ = out.write_all(&0u16.to_le_bytes()); // comment len
    out
}

/// Validates a US Buu's Fury ROM and produces a self-describing BYOR manifest + metadata
/// bundle ready to be merged with carved sprites/maps or packed directly into an `.obb`.
pub fn carve_byor_manifest(rom_bytes: &[u8]) -> Result<Vec<VirtualFile>, ByorError> {
    let info = validate_rom_bytes(rom_bytes)?;
    let meta = format!(
        "{{\n  \"format\": \"logmmo-byor-1\",\n  \"game_title\": \"{}\",\n  \"game_code\": \"{}\",\n  \"rom_bytes\": {}\n}}\n",
        info.game_title, info.game_code, info.size_bytes
    );
    Ok(vec![VirtualFile {
        rel_path: "byor_manifest.json".to_string(),
        bytes: meta.into_bytes(),
    }])
}
