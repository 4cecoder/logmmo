//! Pure-Rust ROM audio carver for *Dragon Ball Z: Buu's Fury* (GBA, US).
//!
//! Carves the complete `audio/` asset tree directly from the 8 MiB ROM into
//! [`crate::carver::VirtualFile`] entries matching [`crate::music::MusicBank`]:
//! - `audio/audio.json`
//! - `audio/samples/sample_000.wav` .. `sample_078.wav` (79 music samples, mono u8 PCM)
//! - `audio/sfx/sfx_000.wav` .. `sfx_063.wav` (64 sound effects, mono u8 PCM)
//! - `audio/songs/song_00.json` .. `song_52.json` (53 converted S3M songs)

use std::fmt::Write as _;

use serde::Serialize;

use crate::carver::VirtualFile;
use crate::music::CHANNELS;

const ROM_BASE: u32 = 0x0800_0000;
const MIX_RATE: u32 = 16_000;
const TEMPO_CONSTANT: u32 = 40_000;

const PITCH_TABLE_ADDR: u32 = 0x087B_6724;
const PITCH_TABLE_LEN: usize = 120;
const PORTA_UP_EF_ADDR: u32 = 0x087B_6984;
const PORTA_UP_ADDR: u32 = 0x087B_6A04;
const PORTA_DOWN_EF_ADDR: u32 = 0x087B_6C04;
const PORTA_DOWN_ADDR: u32 = 0x087B_6C84;
const VIBRATO_SINE_ADDR: u32 = 0x087B_6E84;
const PORTA_FINE_LEN: usize = 64;
const PORTA_MAIN_LEN: usize = 256;
const VIBRATO_SINE_LEN: usize = 64;

const SAMPLE_TABLE_ADDR: u32 = 0x0836_D18C;
const SAMPLE_COUNT: usize = 79;
const SFX_TABLE_ADDR: u32 = 0x0831_92A8;
const SFX_COUNT: usize = 64;
const SOUND_RECORD_SIZE: usize = 12;

const SONG_TABLE_ADDR: u32 = 0x083B_B78C;
const SONG_COUNT: usize = 53;
const SONG_RECORD_SIZE: usize = 20;
const MASK_SHORTCUT_LEN: usize = 14;
const MAX_ORDER_LEN: usize = 256;
const MAX_PATTERN_BYTES: usize = 65_536;

#[derive(Serialize)]
struct AudioManifest {
    source: &'static str,
    sample_format: &'static str,
    mix_rate: u32,
    tempo_constant: u32,
    tables: PlayerTablesJson,
    samples: Vec<SoundManifestEntry>,
    sound_effects: Vec<SoundManifestEntry>,
    songs: Vec<SongManifestEntry>,
}

#[derive(Serialize)]
struct PlayerTablesJson {
    pitch: Vec<u32>,
    porta_up_extra_fine: Vec<u16>,
    porta_up: Vec<u16>,
    porta_down_extra_fine: Vec<u16>,
    porta_down: Vec<u16>,
    vibrato_sine: Vec<i8>,
}

#[derive(Serialize)]
struct SoundManifestEntry {
    index: usize,
    file: String,
    rom_address: String,
    length: u16,
    #[serde(rename = "loop")]
    loop_mode: &'static str,
    loop_start: Option<u16>,
    rate: u16,
}

#[derive(Serialize)]
struct SongManifestEntry {
    index: usize,
    file: String,
    patterns: usize,
    order_length: usize,
    events: usize,
    tempo_bpm_inferred: u8,
    speed_inferred: u8,
}

#[derive(Serialize)]
struct SongJson {
    index: usize,
    rom_address: String,
    timing_word: String,
    tempo_bpm_inferred: u8,
    speed_inferred: u8,
    order: Vec<u8>,
    patterns: Vec<PatternJson>,
}

#[derive(Serialize)]
struct PatternJson {
    rom_address: String,
    rows: u16,
    events: Vec<EventJson>,
    raw: String,
}

#[derive(Serialize)]
struct EventJson {
    row: u16,
    channel: u8,
    mask: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    ch_5a: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ch_5b: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ch_5c: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ch_5d_5e: Option<[u8; 2]>,
}

/// Carves `audio/audio.json`, 79 music sample WAVs, 64 SFX WAVs, and 53 song JSONs from
/// `rom_bytes` into `out`.
///
/// Missing or zeroed ROM tables (such as synthetic header-only unit test ROMs) cause an early
/// return without panicking or emitting partial files.
pub fn carve_audio(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(tables) = read_player_tables(rom_bytes) else {
        return;
    };

    let mut staged = Vec::with_capacity(1 + SAMPLE_COUNT + SFX_COUNT + SONG_COUNT);
    let Some(samples) = carve_sound_bank(
        rom_bytes,
        SAMPLE_TABLE_ADDR,
        SAMPLE_COUNT,
        "samples/sample",
        &mut staged,
    ) else {
        return;
    };
    let Some(sound_effects) = carve_sound_bank(
        rom_bytes,
        SFX_TABLE_ADDR,
        SFX_COUNT,
        "sfx/sfx",
        &mut staged,
    ) else {
        return;
    };
    let Some(songs) = carve_songs(rom_bytes, &mut staged) else {
        return;
    };

    let manifest = AudioManifest {
        source: "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
        sample_format: "mono unsigned 8-bit WAV (ROM data is signed 8-bit PCM)",
        mix_rate: MIX_RATE,
        tempo_constant: TEMPO_CONSTANT,
        tables,
        samples,
        sound_effects,
        songs,
    };
    let Ok(manifest_bytes) = serde_json::to_vec(&manifest) else {
        return;
    };

    out.push(VirtualFile {
        rel_path: "audio/audio.json".to_string(),
        bytes: manifest_bytes,
    });
    out.append(&mut staged);
}

fn read_player_tables(rom_bytes: &[u8]) -> Option<PlayerTablesJson> {
    let pitch = read_u32_table(rom_bytes, PITCH_TABLE_ADDR, PITCH_TABLE_LEN)?;
    if !pitch.iter().any(|&v| v != 0) {
        return None;
    }
    let porta_up_extra_fine = read_u16_table(rom_bytes, PORTA_UP_EF_ADDR, PORTA_FINE_LEN)?;
    let porta_up = read_u16_table(rom_bytes, PORTA_UP_ADDR, PORTA_MAIN_LEN)?;
    let porta_down_extra_fine = read_u16_table(rom_bytes, PORTA_DOWN_EF_ADDR, PORTA_FINE_LEN)?;
    let porta_down = read_u16_table(rom_bytes, PORTA_DOWN_ADDR, PORTA_MAIN_LEN)?;
    let vibrato_raw = rom_slice(rom_bytes, VIBRATO_SINE_ADDR, VIBRATO_SINE_LEN)?;
    let vibrato_sine = vibrato_raw.iter().map(|&b| b.cast_signed()).collect();

    Some(PlayerTablesJson {
        pitch,
        porta_up_extra_fine,
        porta_up,
        porta_down_extra_fine,
        porta_down,
        vibrato_sine,
    })
}

fn carve_sound_bank(
    rom_bytes: &[u8],
    table_addr: u32,
    count: usize,
    rel_prefix: &str,
    out: &mut Vec<VirtualFile>,
) -> Option<Vec<SoundManifestEntry>> {
    let table = rom_slice(rom_bytes, table_addr, count * SOUND_RECORD_SIZE)?;
    let mut entries = Vec::with_capacity(count);

    for index in 0..count {
        let rec_off = index * SOUND_RECORD_SIZE;
        let addr = read_le_u32(table, rec_off)?;
        let loop_flag = read_le_u16(table, rec_off + 4)?;
        let loop_start_raw = read_le_u16(table, rec_off + 6)?;
        let length = read_le_u16(table, rec_off + 8)?;
        let rate = read_le_u16(table, rec_off + 10)?;

        if addr < ROM_BASE || rate == 0 {
            return None;
        }
        let pcm_signed = rom_slice(rom_bytes, addr, usize::from(length))?;
        let (loop_mode, loop_start) = match loop_flag {
            0 => ("none", None),
            1 => ("forward", Some(loop_start_raw)),
            2 | 3 => ("ping-pong", Some(loop_start_raw)),
            _ => return None,
        };

        let file = format!("{rel_prefix}_{index:03}.wav");
        out.push(VirtualFile {
            rel_path: format!("audio/{file}"),
            bytes: mono_u8_wav(u32::from(rate), pcm_signed),
        });
        entries.push(SoundManifestEntry {
            index,
            file,
            rom_address: format!("{addr:#010x}"),
            length,
            loop_mode,
            loop_start,
            rate,
        });
    }

    Some(entries)
}

fn carve_songs(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) -> Option<Vec<SongManifestEntry>> {
    let table = rom_slice(rom_bytes, SONG_TABLE_ADDR, SONG_COUNT * SONG_RECORD_SIZE)?;
    let mut entries = Vec::with_capacity(SONG_COUNT);

    for index in 0..SONG_COUNT {
        let rec_addr = SONG_TABLE_ADDR + u32::try_from(index * SONG_RECORD_SIZE).ok()?;
        let rec_off = index * SONG_RECORD_SIZE;
        let pat_tbl_addr = read_le_u32(table, rec_off)?;
        let order_addr = read_le_u32(table, rec_off + 4)?;
        let sample_tbl_addr = read_le_u32(table, rec_off + 8)?;
        let mask_tbl_addr = read_le_u32(table, rec_off + 12)?;
        let timing_word = read_le_u32(table, rec_off + 16)?;

        if pat_tbl_addr < ROM_BASE
            || order_addr < ROM_BASE
            || sample_tbl_addr < ROM_BASE
            || mask_tbl_addr < ROM_BASE
        {
            return None;
        }

        let order = read_order_list(rom_bytes, order_addr)?;
        let pattern_count = order.iter().copied().max().map_or(0, |m| usize::from(m) + 1);
        if pattern_count == 0 {
            return None;
        }
        let mask_tbl = rom_slice(rom_bytes, mask_tbl_addr, MASK_SHORTCUT_LEN)?;
        let pat_ptrs = read_u32_table(rom_bytes, pat_tbl_addr, pattern_count)?;

        let mut patterns = Vec::with_capacity(pattern_count);
        let mut total_events = 0usize;
        for pat_addr in pat_ptrs {
            let pat = decode_pattern(rom_bytes, pat_addr, mask_tbl)?;
            total_events += pat.events.len();
            patterns.push(pat);
        }

        let tempo_bpm_inferred = (timing_word & 0xFF) as u8;
        let speed_inferred = ((timing_word >> 8) & 0xFF) as u8;
        let file = format!("songs/song_{index:02}.json");
        let song = SongJson {
            index,
            rom_address: format!("{rec_addr:#010x}"),
            timing_word: format!("{timing_word:#010x}"),
            tempo_bpm_inferred,
            speed_inferred,
            order,
            patterns,
        };
        let song_bytes = serde_json::to_vec(&song).ok()?;
        out.push(VirtualFile {
            rel_path: format!("audio/{file}"),
            bytes: song_bytes,
        });

        entries.push(SongManifestEntry {
            index,
            file,
            patterns: song.patterns.len(),
            order_length: song.order.len(),
            events: total_events,
            tempo_bpm_inferred,
            speed_inferred,
        });
    }

    Some(entries)
}

fn read_order_list(rom_bytes: &[u8], addr: u32) -> Option<Vec<u8>> {
    let start = rom_offset(rom_bytes, addr)?;
    let tail = rom_bytes.get(start..)?;
    let mut order = Vec::new();
    for &byte in tail.iter().take(MAX_ORDER_LEN + 1) {
        if byte == 0xFF {
            return (!order.is_empty()).then_some(order);
        }
        order.push(byte);
    }
    None
}

fn decode_pattern(rom_bytes: &[u8], addr: u32, mask_tbl: &[u8]) -> Option<PatternJson> {
    let start = rom_offset(rom_bytes, addr)?;
    let slice = rom_bytes.get(start..)?;
    let rows = *slice.first()?;
    let mut pos = 1usize;
    let mut row = 0u8;
    let mut events = Vec::new();
    let mut last_mask = [0u8; CHANNELS + 1];

    while row < rows {
        if pos >= MAX_PATTERN_BYTES {
            return None;
        }
        let tag = *slice.get(pos)?;
        pos += 1;
        if tag == 0 {
            row += 1;
            continue;
        }
        let channel = tag & 0x0F;
        let code = usize::from(tag >> 4);
        let ch_idx = usize::from(channel);
        if ch_idx == 0 || ch_idx > CHANNELS {
            return None;
        }

        let mask = match code {
            0 => {
                let m = *slice.get(pos)?;
                pos += 1;
                last_mask[ch_idx] = m;
                m
            }
            1 => last_mask[ch_idx],
            _ => *mask_tbl.get(code - 2)?,
        };

        let ch_5a = if mask & 0x01 != 0 {
            let v = *slice.get(pos)?;
            pos += 1;
            Some(v)
        } else {
            None
        };
        let ch_5b = if mask & 0x02 != 0 {
            let v = *slice.get(pos)?;
            pos += 1;
            Some(v)
        } else {
            None
        };
        let ch_5c = if mask & 0x04 != 0 {
            let v = *slice.get(pos)?;
            pos += 1;
            Some(v)
        } else {
            None
        };
        let ch_5d_5e = if mask & 0x08 != 0 {
            let v0 = *slice.get(pos)?;
            let v1 = *slice.get(pos + 1)?;
            pos += 2;
            Some([v0, v1])
        } else {
            None
        };

        events.push(EventJson {
            row: u16::from(row),
            channel,
            mask,
            ch_5a,
            ch_5b,
            ch_5c,
            ch_5d_5e,
        });
    }

    let raw_slice = slice.get(..pos)?;
    let mut raw = String::with_capacity(raw_slice.len() * 2);
    for &byte in raw_slice {
        let _ = write!(raw, "{byte:02x}");
    }

    Some(PatternJson {
        rom_address: format!("{addr:#010x}"),
        rows: u16::from(rows),
        events,
        raw,
    })
}

/// Encodes signed 8-bit ROM PCM bytes as a canonical 44-byte-header mono unsigned 8-bit PCM WAV.
fn mono_u8_wav(rate: u32, pcm_signed: &[u8]) -> Vec<u8> {
    let data_size = u32::try_from(pcm_signed.len()).unwrap_or(u32::MAX - 36);
    let mut wav = Vec::with_capacity(44 + pcm_signed.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32.saturating_add(data_size)).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes()); // byte rate = rate * 1 * 1
    wav.extend_from_slice(&1u16.to_le_bytes()); // block align
    wav.extend_from_slice(&8u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    wav.extend(pcm_signed.iter().map(|&b| b ^ 0x80));
    wav
}

fn read_u16_table(rom_bytes: &[u8], addr: u32, count: usize) -> Option<Vec<u16>> {
    let bytes = rom_slice(rom_bytes, addr, count * 2)?;
    let mut out = Vec::with_capacity(count);
    for chunk in bytes.chunks_exact(2) {
        out.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    Some(out)
}

fn read_u32_table(rom_bytes: &[u8], addr: u32, count: usize) -> Option<Vec<u32>> {
    let bytes = rom_slice(rom_bytes, addr, count * 4)?;
    let mut out = Vec::with_capacity(count);
    for chunk in bytes.chunks_exact(4) {
        out.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Some(out)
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

#[cfg(test)]
mod tests {
    use super::{carve_audio, mono_u8_wav};
    use crate::music::read_mono_u8_wav;

    #[test]
    fn zeroed_rom_returns_early_without_panicking() {
        let mut out = Vec::new();
        carve_audio(&[], &mut out);
        assert!(out.is_empty());

        let zero_8m = vec![0u8; 8 * 1024 * 1024];
        carve_audio(&zero_8m, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn mono_u8_wav_round_trips_through_music_reader() {
        let signed = [0u8, 127u8, 0x80u8, 0xFFu8];
        let wav = mono_u8_wav(16_000, &signed);
        assert_eq!(wav.len(), 44 + signed.len());
        let decoded = read_mono_u8_wav(&wav).expect("valid mono u8 WAV");
        assert_eq!(decoded, vec![0i8, 127i8, -128i8, -1i8]);
    }
}
