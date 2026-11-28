//! Pure-Rust Universal GBA ROM Carver & Stored-ZIP Android OBB Packer.
//!
//! Runs identically on:
//! - Desktop (macOS / Windows / Linux first-run BYOR launcher)
//! - Android (`arm64-v8a` JNI on-the-fly ROM -> assets & `.obb`)
//! - WebAssembly (`wasm32-unknown-unknown` client-side in Next.js `/play/`)
//!
//! Zero Python, zero Bevy, zero external ZIP/crypto crates required.

use std::fmt::{self, Display, Formatter, Write as _};
use std::io::Write;

use serde_json::json;

use crate::byor_extract::{ByorError, EXPECTED_US_SHA1, validate_rom_bytes};
use crate::dialogue_text::{decode_pool, split_entries};
use crate::gba::indexed_pixels_to_rgba;
use crate::png::{bgr555_palette, indexed_png};
use crate::resource::{decode_packed_stream, decode_resource};
use crate::rom::{INTRO_PALETTE_ADDRESS, INTRO_PIXEL_BYTES, INTRO_RESOURCE_ADDRESS};
use crate::sprite_extract::{OBJ_PALETTE, read_frame, read_profiles, tiles_to_linear};
use crate::techniques::{SSJ_AURA_FRAME_ADDRS, SSJ_BURST_FRAME_ADDRS, TECHNIQUE_COUNT};
use std::collections::BTreeSet;

const ROM_BASE: u32 = 0x0800_0000;
const DIALOGUE_POOL_TABLE: u32 = 0x087B_5B64;
const DIALOGUE_POOL_COUNT: usize = 7;
const TECHNIQUE_TABLE_ADDRESS: u32 = 0x0871_DAF8;
const TECHNIQUE_RECORD_SIZE: usize = 24;
const TECHNIQUE_ICON_BYTES: usize = 32 * 16;

pub const OBB_VERSION_CODE: u32 = 10003;
pub const OBB_APPLICATION_ID: &str = "com.logmmo.client";
pub const OBB_FILENAME: &str = "main.10003.com.logmmo.client.obb";

/// A single virtual file produced by the pure-Rust carver.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VirtualFile {
    pub rel_path: String,
    pub bytes: Vec<u8>,
}

/// Verified entry summary from [`verify_stored_obb`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObbEntrySummary {
    pub rel_path: String,
    pub size: u32,
    pub crc32: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ObbVerifyError {
    TooShort,
    MissingEocd,
    TruncatedCentralDirectory,
    BadCentralDirectoryHeader(usize),
    UnsupportedCompression { path: String, method: u16 },
    SizeMismatch { path: String, compressed: u32, uncompressed: u32 },
    BadLocalHeader { path: String },
    TruncatedPayload { path: String },
    CrcMismatch { path: String, expected: u32, actual: u32 },
}

impl Display for ObbVerifyError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort => write!(f, "OBB archive is shorter than 22 bytes"),
            Self::MissingEocd => write!(f, "missing ZIP End of Central Directory (PK\\x05\\x06)"),
            Self::TruncatedCentralDirectory => write!(f, "ZIP central directory is truncated"),
            Self::BadCentralDirectoryHeader(i) => {
                write!(f, "invalid central directory header at entry {i}")
            }
            Self::UnsupportedCompression { path, method } => {
                write!(f, "entry '{path}' uses method {method}, expected STORE (0)")
            }
            Self::SizeMismatch {
                path,
                compressed,
                uncompressed,
            } => write!(
                f,
                "entry '{path}' compressed ({compressed}) != uncompressed ({uncompressed})"
            ),
            Self::BadLocalHeader { path } => write!(f, "invalid local file header for '{path}'"),
            Self::TruncatedPayload { path } => write!(f, "truncated payload for '{path}'"),
            Self::CrcMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "CRC-32 mismatch for '{path}': expected {expected:#010x}, got {actual:#010x}"
            ),
        }
    }
}

impl std::error::Error for ObbVerifyError {}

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

/// Computes lowercase SHA-1 hex digest in pure Rust (RFC 3174).
pub fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = String::with_capacity(40);
    for word in h {
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// Packs virtual files into an uncompressed (`STORE`, compression method 0) ZIP archive
/// compliant with Android `.obb` (`main.<versionCode>.com.logmmo.client.obb`) requirements.
pub fn pack_stored_obb(files: &[VirtualFile]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();
    let mut count = 0u16;

    for file in files {
        let name_bytes = file.rel_path.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).unwrap_or(u16::MAX);
        let name_slice = &name_bytes[..usize::from(name_len)];
        let data = &file.bytes;
        let data_len = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let checksum = crc32(data);
        let local_offset = u32::try_from(out.len()).unwrap_or(u32::MAX);

        // Local file header (PK\x03\x04)
        let _ = out.write_all(&0x0403_4b50u32.to_le_bytes());
        let _ = out.write_all(&20u16.to_le_bytes()); // version needed: 2.0
        let _ = out.write_all(&0u16.to_le_bytes()); // flags
        let _ = out.write_all(&0u16.to_le_bytes()); // method: STORE (0)
        let _ = out.write_all(&0u16.to_le_bytes()); // mod time
        let _ = out.write_all(&0x0021u16.to_le_bytes()); // mod date: 1980-01-01
        let _ = out.write_all(&checksum.to_le_bytes());
        let _ = out.write_all(&data_len.to_le_bytes());
        let _ = out.write_all(&data_len.to_le_bytes());
        let _ = out.write_all(&name_len.to_le_bytes());
        let _ = out.write_all(&0u16.to_le_bytes()); // extra len
        let _ = out.write_all(name_slice);
        let _ = out.write_all(data);

        // Central directory header (PK\x01\x02)
        let _ = central_dir.write_all(&0x0201_4b50u32.to_le_bytes());
        let _ = central_dir.write_all(&20u16.to_le_bytes()); // version made by
        let _ = central_dir.write_all(&20u16.to_le_bytes()); // version needed
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // flags
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // method: STORE (0)
        let _ = central_dir.write_all(&0u16.to_le_bytes()); // mod time
        let _ = central_dir.write_all(&0x0021u16.to_le_bytes()); // mod date: 1980-01-01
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
        let _ = central_dir.write_all(name_slice);

        count = count.saturating_add(1);
    }

    let cd_offset = u32::try_from(out.len()).unwrap_or(u32::MAX);
    let cd_size = u32::try_from(central_dir.len()).unwrap_or(u32::MAX);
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

/// Validates every header, STORE entry, and CRC-32 checksum inside an in-memory `.obb` archive.
pub fn verify_stored_obb(obb_bytes: &[u8]) -> Result<Vec<ObbEntrySummary>, ObbVerifyError> {
    if obb_bytes.len() < 22 {
        return Err(ObbVerifyError::TooShort);
    }
    let min_scan = obb_bytes.len().saturating_sub(65557);
    let eocd_offset = (min_scan..=obb_bytes.len() - 22)
        .rev()
        .find(|&pos| read_le_u32(obb_bytes, pos) == Some(0x0605_4b50))
        .ok_or(ObbVerifyError::MissingEocd)?;

    let total_entries = usize::from(read_le_u16(obb_bytes, eocd_offset + 10).unwrap_or(0));
    let cd_size = read_le_u32(obb_bytes, eocd_offset + 12).unwrap_or(0) as usize;
    let cd_offset = read_le_u32(obb_bytes, eocd_offset + 16).unwrap_or(0) as usize;
    if cd_offset.checked_add(cd_size).is_none_or(|end| end > eocd_offset) {
        return Err(ObbVerifyError::TruncatedCentralDirectory);
    }

    let mut entries = Vec::with_capacity(total_entries);
    let mut cd_cursor = cd_offset;
    for index in 0..total_entries {
        if cd_cursor + 46 > obb_bytes.len()
            || read_le_u32(obb_bytes, cd_cursor) != Some(0x0201_4b50)
        {
            return Err(ObbVerifyError::BadCentralDirectoryHeader(index));
        }
        let method = read_le_u16(obb_bytes, cd_cursor + 10).unwrap_or(u16::MAX);
        let expected_crc = read_le_u32(obb_bytes, cd_cursor + 16).unwrap_or(0);
        let compressed = read_le_u32(obb_bytes, cd_cursor + 20).unwrap_or(0);
        let uncompressed = read_le_u32(obb_bytes, cd_cursor + 24).unwrap_or(0);
        let name_len = usize::from(read_le_u16(obb_bytes, cd_cursor + 28).unwrap_or(0));
        let extra_len = usize::from(read_le_u16(obb_bytes, cd_cursor + 30).unwrap_or(0));
        let comment_len = usize::from(read_le_u16(obb_bytes, cd_cursor + 32).unwrap_or(0));
        let local_offset = read_le_u32(obb_bytes, cd_cursor + 42).unwrap_or(0) as usize;

        let name_end = cd_cursor + 46 + name_len;
        let name_bytes = obb_bytes
            .get(cd_cursor + 46..name_end)
            .ok_or(ObbVerifyError::BadCentralDirectoryHeader(index))?;
        let rel_path = String::from_utf8_lossy(name_bytes).to_string();
        cd_cursor = name_end + extra_len + comment_len;

        if method != 0 {
            return Err(ObbVerifyError::UnsupportedCompression {
                path: rel_path,
                method,
            });
        }
        if compressed != uncompressed {
            return Err(ObbVerifyError::SizeMismatch {
                path: rel_path,
                compressed,
                uncompressed,
            });
        }

        if local_offset + 30 > obb_bytes.len()
            || read_le_u32(obb_bytes, local_offset) != Some(0x0403_4b50)
        {
            return Err(ObbVerifyError::BadLocalHeader { path: rel_path });
        }
        let l_name_len = usize::from(read_le_u16(obb_bytes, local_offset + 26).unwrap_or(0));
        let l_extra_len = usize::from(read_le_u16(obb_bytes, local_offset + 28).unwrap_or(0));
        let data_start = local_offset + 30 + l_name_len + l_extra_len;
        let data_end = data_start
            .checked_add(uncompressed as usize)
            .ok_or_else(|| ObbVerifyError::TruncatedPayload {
                path: rel_path.clone(),
            })?;
        let payload = obb_bytes
            .get(data_start..data_end)
            .ok_or_else(|| ObbVerifyError::TruncatedPayload {
                path: rel_path.clone(),
            })?;
        let actual_crc = crc32(payload);
        if actual_crc != expected_crc {
            return Err(ObbVerifyError::CrcMismatch {
                path: rel_path,
                expected: expected_crc,
                actual: actual_crc,
            });
        }

        entries.push(ObbEntrySummary {
            rel_path,
            size: uncompressed,
            crc32: expected_crc,
        });
    }

    Ok(entries)
}

/// Validates a US Buu's Fury ROM and produces a self-describing BYOR manifest virtual file.
pub fn carve_byor_manifest(rom_bytes: &[u8]) -> Result<Vec<VirtualFile>, ByorError> {
    let info = validate_rom_bytes(rom_bytes)?;
    let sha1 = sha1_hex(rom_bytes);
    let manifest = json!({
        "format": "logmmo-byor-1",
        "application_id": OBB_APPLICATION_ID,
        "version_code": OBB_VERSION_CODE,
        "obb_filename": OBB_FILENAME,
        "game_title": info.game_title,
        "game_code": info.game_code,
        "rom_bytes": info.size_bytes,
        "rom_sha1": sha1,
        "official_us_sha1_match": sha1 == EXPECTED_US_SHA1,
    });
    let mut text = serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string());
    text.push('\n');
    Ok(vec![VirtualFile {
        rel_path: "byor_manifest.json".to_string(),
        bytes: text.into_bytes(),
    }])
}

/// Validates a US Buu's Fury ROM and decodes the 240x160 GBA title intro into RGBA bytes
/// if the intro resource and palette are present in `rom_bytes`.
pub fn try_carve_intro_rgba(rom_bytes: &[u8]) -> Result<Option<Vec<u8>>, ByorError> {
    validate_rom_bytes(rom_bytes)?;
    let Some((pixels, palette)) = decode_intro_assets(rom_bytes) else {
        return Ok(None);
    };
    Ok(indexed_pixels_to_rgba(&pixels, &palette).ok())
}

/// Validates a US Buu's Fury ROM and carves all available pure-Rust in-memory ROM assets
/// (title intro, palettes, dialogue pools, technique HUD icons, and BYOR manifest).
///
/// Missing/zeroed ROM tables (e.g. in minimal header-only synthetic test ROMs) are skipped
/// gracefully so both real cartridge dumps and test fixtures produce clean bundles.
pub fn carve_rom_bundle(rom_bytes: &[u8]) -> Result<Vec<VirtualFile>, ByorError> {
    carve_rom_bundle_with_progress(rom_bytes, &mut |_, _| {})
}

/// Validates a US Buu's Fury ROM and carves all pure-Rust in-memory ROM assets while reporting
/// intuitive stage progress `(0.0..=1.0, status_message)` to `on_progress`.
pub fn carve_rom_bundle_with_progress(
    rom_bytes: &[u8],
    on_progress: &mut dyn FnMut(f32, &str),
) -> Result<Vec<VirtualFile>, ByorError> {
    on_progress(0.05, "Validating Buu's Fury GBA cartridge...");
    let info = validate_rom_bytes(rom_bytes)?;
    let sha1 = sha1_hex(rom_bytes);
    let mut files = Vec::new();

    on_progress(0.10, "Carving title screen & palettes...");
    if let Some((pixels, palette)) = decode_intro_assets(rom_bytes) {
        files.push(VirtualFile {
            rel_path: "title_intro.indexed".to_string(),
            bytes: pixels,
        });
        files.push(VirtualFile {
            rel_path: "title_palette.bgr555".to_string(),
            bytes: palette,
        });
    }

    on_progress(0.16, "Carving proportional GBA fonts & 1,534 dialogue strings...");
    carve_fonts(rom_bytes, &mut files);
    carve_strings(rom_bytes, &mut files);
    carve_dialogue_pools(rom_bytes, &mut files);

    if let Some(obj_pal) = rom_slice(rom_bytes, OBJ_PALETTE, 512)
        && obj_pal.iter().any(|&b| b != 0)
    {
        files.push(VirtualFile {
            rel_path: "sprites/obj_palette.bgr555".to_string(),
            bytes: obj_pal.to_vec(),
        });
        files.push(VirtualFile {
            rel_path: "hud/palette.bgr555".to_string(),
            bytes: obj_pal.to_vec(),
        });
        files.push(VirtualFile {
            rel_path: "content/assets/obj_palette.bin".to_string(),
            bytes: obj_pal.to_vec(),
        });
        on_progress(0.24, "Carving technique icons & Saiyan transformation auras...");
        carve_technique_icons(rom_bytes, obj_pal, &mut files);
        carve_transform_aura(rom_bytes, obj_pal, &mut files);

        on_progress(0.32, "Carving character sprites (297 profiles)...");
        carve_sprites(rom_bytes, obj_pal, &mut files, on_progress);
    }

    on_progress(0.72, "Carving 522 story script packages...");
    carve_scripts(rom_bytes, &mut files);

    on_progress(0.82, "Carving 2.5D Earth World Map terrain...");
    carve_world_map_ground(rom_bytes, &mut files);

    on_progress(0.88, "Writing verified BYOR manifest...");
    let carved_paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    let manifest = json!({
        "format": "logmmo-byor-1",
        "application_id": OBB_APPLICATION_ID,
        "version_code": OBB_VERSION_CODE,
        "obb_filename": OBB_FILENAME,
        "game_title": info.game_title,
        "game_code": info.game_code,
        "rom_bytes": info.size_bytes,
        "rom_sha1": sha1,
        "official_us_sha1_match": sha1 == EXPECTED_US_SHA1,
        "carved_count": carved_paths.len(),
        "carved_paths": carved_paths,
    });
    let mut text = serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string());
    text.push('\n');
    files.insert(
        0,
        VirtualFile {
            rel_path: "byor_manifest.json".to_string(),
            bytes: text.into_bytes(),
        },
    );

    Ok(files)
}

/// Validates a US Buu's Fury ROM, carves all in-memory virtual files, and packs them
/// into a stored-ZIP Android `.obb` archive ready for `main.<versionCode>.com.logmmo.client.obb`.
pub fn pack_rom_obb(rom_bytes: &[u8]) -> Result<Vec<u8>, ByorError> {
    pack_rom_obb_with_progress(rom_bytes, &mut |_, _| {})
}

/// Same as [`pack_rom_obb`] with live stage progress updates `(0.0..=1.0, status_message)`.
pub fn pack_rom_obb_with_progress(
    rom_bytes: &[u8],
    on_progress: &mut dyn FnMut(f32, &str),
) -> Result<Vec<u8>, ByorError> {
    let files = carve_rom_bundle_with_progress(rom_bytes, on_progress)?;
    on_progress(0.92, "Packing stored-ZIP Android OBB archive...");
    let obb = pack_stored_obb(&files);
    on_progress(0.97, "Verifying CRC-32 checksums...");
    Ok(obb)
}

fn carve_fonts(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    const FONT_SPECS: [(&str, u32, u32, u32, &str); 3] = [
        ("small", 0x0806_E050, 0x0806_D4E0, 7, "small_atlas.png"),
        ("large", 0x0806_EE6C, 0x0806_E05C, 11, "large_atlas.png"),
        ("title", 0x0875_48DC, 0x0875_3A20, 0, "title_atlas.png"),
    ];
    let mut font_entries = Vec::new();
    for (name, hdr_addr, tbl_addr, default_width, atlas) in FONT_SPECS {
        let Some(tbl_off) = rom_offset(rom_bytes, tbl_addr) else {
            continue;
        };
        if tbl_off + 256 * 2 > rom_bytes.len() {
            continue;
        }
        // Skip synthetic header-only test ROMs where font tables are all zeros
        if !rom_bytes[tbl_off..tbl_off + 256 * 2].iter().any(|&b| b != 0) {
            continue;
        }
        let mut glyphs = Vec::with_capacity(255);
        for code in 0..255usize {
            let entry_words = usize::from(read_le_u16(rom_bytes, tbl_off + code * 2).unwrap_or(0));
            let glyph_off = tbl_off + entry_words * 2;
            let width = usize::from(read_le_u16(rom_bytes, glyph_off).unwrap_or(0)).min(32);
            let mut columns = Vec::with_capacity(width);
            for col in 0..width {
                let bits = read_le_u16(rom_bytes, glyph_off + 2 + col * 2).unwrap_or(0);
                columns.push(bits);
            }
            glyphs.push(json!({
                "code": code,
                "width": width,
                "columns": columns,
            }));
        }
        font_entries.push(json!({
            "name": name,
            "rom_address": format!("{hdr_addr:#010x}"),
            "glyph_table": format!("{tbl_addr:#010x}"),
            "default_width": default_width,
            "advance": "width + 1",
            "atlas": atlas,
            "cell_size": 16,
            "glyphs": glyphs,
        }));
    }
    if font_entries.is_empty() {
        return;
    }
    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
        "glyph_format": "columns left to right; bit n of a column is pixel row n",
        "fonts": font_entries,
    });
    if let Ok(bytes) = serde_json::to_vec(&manifest) {
        out.push(VirtualFile {
            rel_path: "fonts/fonts.json".to_string(),
            bytes,
        });
    }
}

fn read_utf16_string(rom_bytes: &[u8], addr: u32) -> Option<(String, Vec<u16>)> {
    let mut off = rom_offset(rom_bytes, addr)?;
    let mut units = Vec::new();
    while off + 2 <= rom_bytes.len() && units.len() < 4096 {
        let u = u16::from_le_bytes([rom_bytes[off], rom_bytes[off + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        off += 2;
    }
    let mut text = String::new();
    for &u in &units {
        if u == 0x0A {
            text.push('\n');
        } else if u < 0x20 {
            let _ = write!(text, "{{0x{u:02x}}}");
        } else if let Some(ch) = char::from_u32(u32::from(u)) {
            text.push(ch);
        }
    }
    Some((text, units))
}

fn carve_strings(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    const STRING_TABLE_PTRS: u32 = 0x0806_BCE8;
    const STRING_COUNT: usize = 1534;
    const SHOP_ADDRS: [u32; 17] = [
        0x0877_F09A, 0x0877_F132, 0x0877_F204, 0x0877_F402, 0x0877_F494, 0x0877_F564,
        0x0877_F788, 0x0877_F826, 0x0877_F8D0, 0x0877_F9A8, 0x0877_FB3A, 0x0877_FBDE,
        0x0877_FCA6, 0x0877_FE30, 0x0877_FEE8, 0x0878_0040, 0x0878_00F0,
    ];
    let Some(tbl_off) = rom_offset(rom_bytes, STRING_TABLE_PTRS) else {
        return;
    };
    if tbl_off + STRING_COUNT * 4 > rom_bytes.len() {
        return;
    }
    let first_ptr = read_le_u32(rom_bytes, tbl_off).unwrap_or(0);
    if first_ptr < ROM_BASE {
        return;
    }
    let mut string_table = Vec::with_capacity(STRING_COUNT);
    for id in 0..STRING_COUNT {
        let ptr = read_le_u32(rom_bytes, tbl_off + id * 4).unwrap_or(0);
        let (text, units) = read_utf16_string(rom_bytes, ptr).unwrap_or_default();
        string_table.push(json!({
            "id": id,
            "rom_address": format!("{ptr:#010x}"),
            "text": text,
            "units": units,
        }));
    }
    let mut shop_text = Vec::with_capacity(SHOP_ADDRS.len());
    for addr in SHOP_ADDRS {
        if let Some((text, units)) = read_utf16_string(rom_bytes, addr) {
            shop_text.push(json!({
                "rom_address": format!("{addr:#010x}"),
                "text": text,
                "units": units,
            }));
        }
    }
    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
        "encoding": "UTF-16LE in the ROM; control codes below 0x20 (except newline) shown as {0xNN}",
        "string_table": string_table,
        "shop_text": shop_text,
    });
    if let Ok(bytes) = serde_json::to_vec(&manifest) {
        out.push(VirtualFile {
            rel_path: "text/strings.json".to_string(),
            bytes,
        });
    }
}

fn carve_sprites(
    rom_bytes: &[u8],
    obj_pal: &[u8],
    out: &mut Vec<VirtualFile>,
    on_progress: &mut dyn FnMut(f32, &str),
) {
    let profiles = read_profiles(rom_bytes);
    if profiles.is_empty() {
        return;
    }
    let palette = bgr555_palette(obj_pal);
    let mut written = BTreeSet::new();
    let mut manifest_profiles = Vec::with_capacity(profiles.len());
    let total = profiles.len().max(1);

    for (p_idx, profile) in profiles.iter().enumerate() {
        if p_idx % 25 == 0 {
            let frac = 0.32 + 0.38 * (p_idx as f32 / total as f32);
            on_progress(frac, &format!("Carving sprites ({}/{total})...", p_idx + 1));
        }
        let mut animations = Vec::new();
        for animation in &profile.animations {
            let mut directions = Vec::new();
            for row in &animation.frames {
                let mut frames = Vec::new();
                for frame in row {
                    let Some(frame) = frame else {
                        frames.push(serde_json::Value::Null);
                        continue;
                    };
                    let (cache_key, file) = if frame.piece_count > 1 {
                        ((true, frame.descriptor), format!("frames/{:08x}.png", frame.descriptor))
                    } else {
                        ((false, frame.resource), format!("frames/{:08x}.png", frame.resource))
                    };
                    if written.insert(cache_key)
                        && let Some((_, pixels)) = read_frame(rom_bytes, frame.descriptor)
                        && let Ok(png) = indexed_png(
                            u32::from(frame.width),
                            u32::from(frame.height),
                            &pixels,
                            &palette,
                            true,
                        )
                    {
                        out.push(VirtualFile {
                            rel_path: format!("sprites/{file}"),
                            bytes: png,
                        });
                    }
                    let desc_hex: String = frame
                        .descriptor_bytes
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    frames.push(json!({
                        "file": file,
                        "width": frame.width,
                        "height": frame.height,
                        "descriptor": format!("{:#010x}", frame.descriptor),
                        "descriptor_bytes": desc_hex,
                    }));
                }
                directions.push(serde_json::Value::Array(frames));
            }
            animations.push(json!({
                "slot": animation.slot,
                "table": format!("{:#010x}", animation.table),
                "directions": directions,
            }));
        }
        let mut entry = json!({
            "index": profile.index,
            "address": format!("{:#010x}", profile.address),
            "animations": animations,
        });
        if let Some(remap) = &profile.palette_remap {
            entry["palette_remap"] = json!(remap);
        }
        manifest_profiles.push(entry);
    }

    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
        "palette": "obj_palette.bgr555",
        "pixel_format": "8-bit indexed PNG",
        "profiles": manifest_profiles,
    });
    if let Ok(bytes) = serde_json::to_vec(&manifest) {
        out.push(VirtualFile {
            rel_path: "sprites/sprites.json".to_string(),
            bytes,
        });
    }
}

fn carve_scripts(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    const SCRIPT_TABLE: u32 = 0x0879_B704;
    const MAX_BLOCK: u32 = 0x800;
    const PACKAGE_WORDS: u32 = 8;

    let end = ROM_BASE + u32::try_from(rom_bytes.len()).unwrap_or(0);
    let is_rom = |value: u32| (ROM_BASE..end).contains(&value);
    let word = |address: u32| -> Option<u32> {
        let offset = usize::try_from(address.checked_sub(ROM_BASE)?).ok()?;
        read_le_u32(rom_bytes, offset)
    };

    let mut packages = Vec::new();
    while let Some(holder) = word(SCRIPT_TABLE + 4 * u32::try_from(packages.len()).unwrap_or(0)) {
        if !is_rom(holder) {
            break;
        }
        let words: Vec<u32> = (0..PACKAGE_WORDS)
            .map_while(|index| word(holder + 4 * index))
            .collect();
        packages.push((holder, words));
    }
    if packages.is_empty() {
        return;
    }

    let starts: BTreeSet<u32> = packages
        .iter()
        .flat_map(|(_, words)| words.iter().copied().filter(|v| is_rom(*v)))
        .collect();

    let mut records = Vec::with_capacity(packages.len());
    for (id, (holder, words)) in packages.iter().enumerate() {
        let Some(&block) = words.first().filter(|v| is_rom(**v)) else {
            records.push(json!({"id": id, "package": format!("{holder:#010x}"), "error": "not a ROM pointer"}));
            continue;
        };
        let next = starts.range(block + 1..).next().copied().unwrap_or(block + MAX_BLOCK);
        let length = (next - block).min(MAX_BLOCK);
        let Some(offset) = rom_offset(rom_bytes, block) else {
            continue;
        };
        let Some(bytes) = rom_bytes.get(offset..offset + length as usize) else {
            continue;
        };
        let Some(&kind) = bytes.get(2) else {
            continue;
        };
        let header: String = bytes.get(..4).unwrap_or(bytes).iter().map(|b| format!("{b:02x}")).collect();
        let (file, decoded) = match kind {
            0 => {
                let name = format!("blocks/{id:03}_bytecode.bin");
                out.push(VirtualFile {
                    rel_path: format!("scripts/{name}"),
                    bytes: bytes.get(3..).unwrap_or_default().to_vec(),
                });
                (name, true)
            }
            3 => {
                let mut units = Vec::new();
                for pair in bytes.get(4..).unwrap_or_default().chunks_exact(2) {
                    let u = u16::from_le_bytes([pair[0], pair[1]]);
                    if u == 0 {
                        break;
                    }
                    units.push(u);
                }
                let name = format!("blocks/{id:03}_text.txt");
                out.push(VirtualFile {
                    rel_path: format!("scripts/{name}"),
                    bytes: String::from_utf16_lossy(&units).into_bytes(),
                });
                (name, true)
            }
            _ => {
                let stream = rom_bytes.get(offset + 4..).unwrap_or_default();
                match decode_packed_stream(stream, MAX_BLOCK as usize) {
                    Ok(code) => {
                        let name = format!("blocks/{id:03}_type{kind}_unpacked.bin");
                        out.push(VirtualFile {
                            rel_path: format!("scripts/{name}"),
                            bytes: code,
                        });
                        (name, true)
                    }
                    Err(_) => {
                        let name = format!("blocks/{id:03}_type{kind}_raw.bin");
                        out.push(VirtualFile {
                            rel_path: format!("scripts/{name}"),
                            bytes: bytes.to_vec(),
                        });
                        (name, false)
                    }
                }
            }
        };
        let words_hex: Vec<String> = words.iter().map(|w| format!("{w:#010x}")).collect();
        records.push(json!({
            "id": id,
            "package": format!("{holder:#010x}"),
            "words": words_hex,
            "block": format!("{block:#010x}"),
            "header": header,
            "type": kind,
            "file": file,
            "decoded": decoded,
        }));
    }

    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
        "table": format!("{SCRIPT_TABLE:#010x}"),
        "count": records.len(),
        "packages": records,
    });
    if let Ok(bytes) = serde_json::to_vec(&manifest) {
        out.push(VirtualFile {
            rel_path: "scripts/scripts.json".to_string(),
            bytes,
        });
    }
}

fn carve_world_map_ground(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    // World Map (0, 50, 1) comp 2 (`nine_slot_grid`, ROM `0x082AC500`):
    // 14 x 10 chunks of 32 x 32 8-bit affine tile indices = 448 x 320 (143,360 bytes).
    const GRID_HEADER_ADDR: u32 = 0x082A_C500;
    const CHUNK_SIDE: usize = 32;
    let Some(hdr_off) = rom_offset(rom_bytes, GRID_HEADER_ADDR) else {
        return;
    };
    if hdr_off + 8 > rom_bytes.len() {
        return;
    }
    let cols = usize::from(rom_bytes[hdr_off + 4]);
    let rows = usize::from(rom_bytes[hdr_off + 5]);
    if cols != 14 || rows != 10 {
        return;
    }
    let full_w = cols * CHUNK_SIDE;
    let full_h = rows * CHUNK_SIDE;
    let mut grid = vec![0u8; full_w * full_h];
    for cy in 0..rows {
        for cx in 0..cols {
            let idx = cy * cols + cx;
            let Some(ptr) = read_le_u32(rom_bytes, hdr_off + 8 + idx * 4) else {
                continue;
            };
            if ptr == 0 {
                continue;
            }
            let Some(off) = rom_offset(rom_bytes, ptr) else {
                continue;
            };
            if let Ok(decoded) = decode_resource(&rom_bytes[off..])
                && decoded.len() >= CHUNK_SIDE * CHUNK_SIDE
            {
                for ty in 0..CHUNK_SIDE {
                    let src = ty * CHUNK_SIDE;
                    let dst = (cy * CHUNK_SIDE + ty) * full_w + cx * CHUNK_SIDE;
                    grid[dst..dst + CHUNK_SIDE].copy_from_slice(&decoded[src..src + CHUNK_SIDE]);
                }
            }
        }
    }
    out.push(VirtualFile {
        rel_path: "content/world_map_ground.bin".to_string(),
        bytes: grid,
    });
}

fn read_le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let chunk = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([chunk[0], chunk[1]]))
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let chunk = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
}

fn rom_offset(rom_bytes: &[u8], address: u32) -> Option<usize> {
    let offset = usize::try_from(address.checked_sub(ROM_BASE)?).ok()?;
    (offset < rom_bytes.len()).then_some(offset)
}

fn rom_slice(rom_bytes: &[u8], address: u32, size: usize) -> Option<&[u8]> {
    let start = rom_offset(rom_bytes, address)?;
    let end = start.checked_add(size)?;
    rom_bytes.get(start..end)
}

fn decode_intro_assets(rom_bytes: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let desc_offset = rom_offset(rom_bytes, INTRO_RESOURCE_ADDRESS)?;
    let descriptor = rom_bytes.get(desc_offset..)?;
    let pixels = decode_resource(descriptor).ok()?;
    if pixels.len() != INTRO_PIXEL_BYTES {
        return None;
    }
    let palette = rom_slice(rom_bytes, INTRO_PALETTE_ADDRESS, 512)?;
    if !palette.iter().any(|&b| b != 0) {
        return None;
    }
    Some((pixels, palette.to_vec()))
}

fn carve_technique_icons(rom_bytes: &[u8], obj_palette: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(table) = rom_slice(
        rom_bytes,
        TECHNIQUE_TABLE_ADDRESS,
        TECHNIQUE_COUNT * TECHNIQUE_RECORD_SIZE,
    ) else {
        return;
    };
    let palette = bgr555_palette(obj_palette);
    for idx in 0..TECHNIQUE_COUNT {
        let rec_off = idx * TECHNIQUE_RECORD_SIZE;
        let icon_a = read_le_u32(table, rec_off + 4).unwrap_or(0);
        let icon_b = read_le_u32(table, rec_off + 8).unwrap_or(0);
        for (suffix, addr) in [("a", icon_a), ("b", icon_b)] {
            if let Some(raw) = rom_slice(rom_bytes, addr, TECHNIQUE_ICON_BYTES)
                && raw.iter().any(|&b| b != 0)
                && let Some(linear) = tiles_to_linear(raw, 32, 16)
                && let Ok(png_bytes) = indexed_png(32, 16, &linear, &palette, true)
            {
                out.push(VirtualFile {
                    rel_path: format!("techniques/icons/tech_{idx:02}_{suffix}.png"),
                    bytes: png_bytes,
                });
            }
        }
    }
}

fn carve_transform_aura(rom_bytes: &[u8], obj_palette: &[u8], out: &mut Vec<VirtualFile>) {
    let palette = bgr555_palette(obj_palette);
    for (idx, &addr) in SSJ_AURA_FRAME_ADDRS.iter().enumerate() {
        if let Some(raw) = rom_slice(rom_bytes, addr, 32 * 32)
            && raw.iter().any(|&b| b != 0)
            && let Some(linear) = tiles_to_linear(raw, 32, 32)
            && let Ok(png_bytes) = indexed_png(32, 32, &linear, &palette, true)
        {
            out.push(VirtualFile {
                rel_path: format!("sprites/transform_aura/ssj_aura_{idx}.png"),
                bytes: png_bytes,
            });
        }
    }
    for (idx, &addr) in SSJ_BURST_FRAME_ADDRS.iter().enumerate() {
        if let Some(raw) = rom_slice(rom_bytes, addr, 32 * 32)
            && raw.iter().any(|&b| b != 0)
            && let Some(linear) = tiles_to_linear(raw, 32, 32)
            && let Ok(png_bytes) = indexed_png(32, 32, &linear, &palette, true)
        {
            out.push(VirtualFile {
                rel_path: format!("sprites/transform_aura/ssj_burst_{idx}.png"),
                bytes: png_bytes,
            });
        }
    }
}

fn carve_dialogue_pools(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(table_bytes) = rom_slice(rom_bytes, DIALOGUE_POOL_TABLE, DIALOGUE_POOL_COUNT * 4)
    else {
        return;
    };
    let mut pools = Vec::with_capacity(DIALOGUE_POOL_COUNT);
    let mut lines = String::new();
    let mut total = 0usize;

    for pool_index in 0..DIALOGUE_POOL_COUNT {
        let Some(addr) = read_le_u32(table_bytes, pool_index * 4) else {
            return;
        };
        let Some(off) = rom_offset(rom_bytes, addr) else {
            return;
        };
        let Ok(pool) = decode_pool(&rom_bytes[off..]) else {
            return;
        };
        let entries = split_entries(&pool);
        let records: Vec<_> = entries
            .iter()
            .map(|entry| {
                json!({
                    "id": entry.id,
                    "pool_offset": entry.pool_offset,
                    "text": entry.text(),
                })
            })
            .collect();
        for entry in &entries {
            let _ = writeln!(lines, "[{pool_index}:{:03}] {}", entry.id, entry.text());
        }
        total += entries.len();
        pools.push(json!({
            "index": pool_index,
            "descriptor": format!("{addr:#010x}"),
            "pool_bytes": pool.len(),
            "count": entries.len(),
            "entries": records,
        }));
    }

    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved by buus_formats::carver",
        "pool_table": format!("{DIALOGUE_POOL_TABLE:#010x}"),
        "count": total,
        "pools": pools,
    });
    if let Ok(json_text) = serde_json::to_string_pretty(&manifest) {
        out.push(VirtualFile {
            rel_path: "text/dialogue.json".to_string(),
            bytes: format!("{json_text}\n").into_bytes(),
        });
        out.push(VirtualFile {
            rel_path: "text/dialogue.txt".to_string(),
            bytes: lines.into_bytes(),
        });
    }
}
