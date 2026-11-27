//! Music player for the extracted Buu's Fury songs.
//!
//! The original engine plays converted Scream Tracker 3 modules: 15 channels, ticks per row
//! ("speed"), BPM ("tempo"), and S3M effects numbered by letter. The data and the behavior
//! implemented here are documented in `docs/re/sound-driver.md`; each part notes the original
//! routine it follows. Assets come from `assets/audio` (written by `tools/extract_audio.py`), never
//! from the ROM.
//!
//! The mixer follows `voice_update` (0x0803E0B6), `voice_mix_loop` (IWRAM 0x03000868), and
//! `sound_output_clip` (IWRAM 0x03000A4C): nearest-sample playback, per-side volume
//! `volume * master * (64 ∓ pan) >> 10` with a signed pan, accumulation, then `>> 6` and an 8-bit
//! clamp per side.
//!
//! Approximation, until the original code is read: volume-slide clamping assumes 0..=64.

use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const CHANNELS: usize = 15;
const KEY_OFF: u8 = 0xFF;
const MAX_VOLUME: u8 = 64;
/// Voice positions are fixed point with 14 fractional bits (`param << 22` is `param * 256` samples).
const POSITION_FRACTION_BITS: u32 = 14;
/// `voice_update` (0x0803E0B6): increment = (4195 * (rate * pitch >> 14) + 2047) >> 12, where
/// 4195 ≈ 2^26 / 16000 turns Hz into a 14-bit-fraction step at the 16 kHz mix rate.
const STEP_MULTIPLIER: u64 = 4195;
const STEP_ROUNDING: u64 = 2047;
/// Default music volume option (`options_load` at 0x08006AE8 falls back to 4; the range is 0..=8).
pub const DEFAULT_MUSIC_VOLUME: u8 = 4;
const MAX_MASTER_VOLUME: u8 = 8;

const EFFECT_SET_SPEED: u8 = 1;
const EFFECT_POSITION_JUMP: u8 = 2;
const EFFECT_VOLUME_SLIDE: u8 = 4;
const EFFECT_PORTA_DOWN: u8 = 5;
const EFFECT_PORTA_UP: u8 = 6;
const EFFECT_TONE_PORTA: u8 = 7;
const EFFECT_VIBRATO: u8 = 8;
const EFFECT_SAMPLE_OFFSET: u8 = 15;
const EFFECT_RETRIGGER: u8 = 17;
const EFFECT_TEMPO: u8 = 20;
const EFFECT_FINE_VIBRATO: u8 = 21;
const EFFECT_PANNING: u8 = 24;
const EFFECT_NOTE_DELAY: u8 = 27;

const MASK_NOTE: u8 = 0x01;
const MASK_VOLUME: u8 = 0x04;
const MASK_EFFECT: u8 = 0x08;
const MASK_REPLAY_NOTE: u8 = 0x10;
const MASK_KEEP_SAMPLE: u8 = 0x20;
const MASK_REPLAY_VOLUME: u8 = 0x40;
const MASK_REPLAY_EFFECT: u8 = 0x80;

#[derive(Debug)]
pub enum MusicError {
    Io(PathBuf, std::io::Error),
    Json(PathBuf, serde_json::Error),
    Wav(PathBuf, &'static str),
    Format(String),
}

impl Display for MusicError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(path, error) => write!(formatter, "{}: {error}", path.display()),
            Self::Json(path, error) => write!(formatter, "{}: {error}", path.display()),
            Self::Wav(path, reason) => write!(formatter, "{}: {reason}", path.display()),
            Self::Format(reason) => write!(formatter, "{reason}"),
        }
    }
}

impl Error for MusicError {}

#[derive(Clone, Debug, Deserialize)]
pub struct PlayerTables {
    pub pitch: Vec<u32>,
    pub porta_up: Vec<u16>,
    pub porta_up_extra_fine: Vec<u16>,
    pub porta_down: Vec<u16>,
    pub porta_down_extra_fine: Vec<u16>,
    /// Signed sine for vibrato, indexed by the 6-bit phase (`music_vibrato_step`, 0x0803E8BC).
    pub vibrato_sine: Vec<i8>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum LoopMode {
    None,
    Forward,
    PingPong,
}

#[derive(Debug, Deserialize)]
struct SampleRecord {
    file: String,
    length: u32,
    #[serde(rename = "loop")]
    loop_mode: LoopMode,
    loop_start: Option<u32>,
    rate: u32,
}

#[derive(Debug, Deserialize)]
struct SongRecord {
    file: String,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    mix_rate: u32,
    tempo_constant: u32,
    tables: PlayerTables,
    samples: Vec<SampleRecord>,
    songs: Vec<SongRecord>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Song {
    pub index: usize,
    pub tempo_bpm_inferred: u8,
    pub speed_inferred: u8,
    pub order: Vec<u8>,
    pub patterns: Vec<Pattern>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Pattern {
    pub rows: u16,
    pub events: Vec<Event>,
}

/// One channel entry of a row. Field names follow the channel offsets the row reader writes.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Event {
    pub row: u16,
    pub channel: u8,
    pub mask: u8,
    pub ch_5a: Option<u8>,
    pub ch_5b: Option<u8>,
    pub ch_5c: Option<u8>,
    pub ch_5d_5e: Option<[u8; 2]>,
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub pcm: Vec<i8>,
    pub loop_mode: LoopMode,
    pub loop_start: u32,
    pub rate: u32,
}

#[derive(Clone, Debug)]
pub struct MusicBank {
    pub mix_rate: u32,
    pub tempo_constant: u32,
    pub tables: PlayerTables,
    pub samples: Vec<Sample>,
    pub songs: Vec<Song>,
}

impl MusicBank {
    /// Loads `audio.json`, every sample WAV, and every song from an extracted audio directory.
    ///
    /// # Errors
    /// Fails when a file is missing or malformed, or when the tables are too short for the player.
    pub fn load(directory: &Path) -> Result<Self, MusicError> {
        let manifest: Manifest = read_json(&directory.join("audio.json"))?;
        let samples = manifest
            .samples
            .iter()
            .map(|record| load_sample(directory, record))
            .collect::<Result<Vec<_>, _>>()?;
        let songs = manifest
            .songs
            .iter()
            .map(|record| read_json(&directory.join(&record.file)))
            .collect::<Result<Vec<Song>, _>>()?;
        let bank = Self {
            mix_rate: manifest.mix_rate,
            tempo_constant: manifest.tempo_constant,
            tables: manifest.tables,
            samples,
            songs,
        };
        bank.validate()?;
        Ok(bank)
    }

    fn validate(&self) -> Result<(), MusicError> {
        let tables = &self.tables;
        // Vibrato indexes the extra fine tables by level, which reaches 60 at the largest depth.
        if tables.pitch.len() < 120
            || tables.porta_up.len() < 256
            || tables.porta_down.len() < 256
            || tables.porta_up_extra_fine.len() < 64
            || tables.porta_down_extra_fine.len() < 64
            || tables.vibrato_sine.len() < 64
        {
            return Err(MusicError::Format("player tables are too short".into()));
        }
        if self.mix_rate == 0 || self.tempo_constant == 0 {
            return Err(MusicError::Format(
                "mix rate and tempo constant must be nonzero".into(),
            ));
        }
        Ok(())
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, MusicError> {
    let text = fs::read_to_string(path).map_err(|error| MusicError::Io(path.to_owned(), error))?;
    serde_json::from_str(&text).map_err(|error| MusicError::Json(path.to_owned(), error))
}

fn load_sample(directory: &Path, record: &SampleRecord) -> Result<Sample, MusicError> {
    let path = directory.join(&record.file);
    let bytes = fs::read(&path).map_err(|error| MusicError::Io(path.clone(), error))?;
    let pcm = read_mono_u8_wav(&bytes).map_err(|reason| MusicError::Wav(path.clone(), reason))?;
    if u32::try_from(pcm.len()).ok() != Some(record.length) {
        return Err(MusicError::Wav(path, "length does not match audio.json"));
    }
    let loop_start = match record.loop_mode {
        LoopMode::None => 0,
        LoopMode::Forward | LoopMode::PingPong => record
            .loop_start
            .filter(|start| *start < record.length)
            .ok_or(MusicError::Wav(
                path,
                "looped sample needs a loop start inside the sample",
            ))?,
    };
    Ok(Sample {
        pcm,
        loop_mode: record.loop_mode,
        loop_start,
        rate: record.rate,
    })
}

/// Reads a mono 8-bit PCM WAV (unsigned samples) and returns signed samples.
///
/// # Errors
/// Returns a reason when the file is not a mono 8-bit PCM WAV.
pub fn read_mono_u8_wav(bytes: &[u8]) -> Result<Vec<i8>, &'static str> {
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("not a RIFF WAVE file");
    }
    let mut cursor = 12;
    let mut format_ok = false;
    while let Some(header) = bytes.get(cursor..cursor + 8) {
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let body = bytes
            .get(cursor + 8..cursor + 8 + size)
            .ok_or("chunk runs past the end of the file")?;
        match &header[0..4] {
            b"fmt " => {
                let format = body.get(0..2).ok_or("short fmt chunk")?;
                let channels = body.get(2..4).ok_or("short fmt chunk")?;
                let bits = body.get(14..16).ok_or("short fmt chunk")?;
                format_ok = format == [1, 0] && channels == [1, 0] && bits == [8, 0];
                if !format_ok {
                    return Err("only mono 8-bit PCM is supported");
                }
            }
            b"data" => {
                if !format_ok {
                    return Err("data chunk before fmt chunk");
                }
                return Ok(body
                    .iter()
                    .map(|value| (value ^ 0x80).cast_signed())
                    .collect());
            }
            _ => {}
        }
        cursor += 8 + size + (size & 1);
    }
    Err("no data chunk")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TickEffect {
    VolumeUp,
    VolumeDown,
    PortaDown,
    PortaUp,
    /// Step below the target (`0x0803E806`).
    TonePortaUp,
    /// Step at or above the target (`0x0803E7C4`).
    TonePortaDown,
    Vibrato,
    Retrigger,
    NoteDelay,
}

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    active: bool,
    sample: usize,
    /// Fixed point, `POSITION_FRACTION_BITS` fractional bits.
    position: u64,
    backwards: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Channel {
    mask: u8,
    note: u8,
    instrument: u8,
    volume: u8,
    effect: u8,
    param: u8,
    volume_slide_memory: u8,
    porta_memory: u8,
    retrigger_memory: u8,
    /// Vibrato speed memory (channel +0x4F).
    vibrato_speed: u8,
    /// Vibrato depth memory (channel +0x50): H stores the low nibble times 4, U the low nibble.
    vibrato_depth: u8,
    slide_amount: u8,
    counter: u8,
    vibrato_phase: u8,
    tick: Option<TickEffect>,
    note_on: bool,
    /// Tone portamento in progress (channel +0x4A bit 3).
    tone_porta: bool,
    /// Base pitch multiplier in 2.14 fixed point (`pitch[note]`, then slides; channel +0x40).
    step: u32,
    /// Voice pitch used by the mixer (channel +0x30): `step`, or the vibrato-modulated value.
    pitch: u32,
    /// Tone portamento target (channel +0x44).
    target_step: u32,
    channel_volume: u8,
    /// Signed offset from centre, about -64..=64 (voice +0x13).
    pan: i8,
    voice: Voice,
}

/// Plays one song from a [`MusicBank`] and renders interleaved stereo `i16` samples at the bank's
/// mix rate.
pub struct MusicPlayer<'a> {
    bank: &'a MusicBank,
    song: &'a Song,
    rows: Vec<Vec<Vec<Event>>>,
    channels: [Channel; CHANNELS],
    order_index: Option<usize>,
    pattern: usize,
    row: u16,
    pattern_rows: u16,
    speed: u8,
    tick_counter: u8,
    samples_per_tick: u32,
    samples_left: u32,
    jump: Option<u8>,
    loops: u32,
    master_volume: u8,
}

impl<'a> MusicPlayer<'a> {
    /// # Errors
    /// Fails when the song index is out of range or the song references missing patterns,
    /// channels, or samples.
    pub fn new(bank: &'a MusicBank, song_index: usize) -> Result<Self, MusicError> {
        let song = bank
            .songs
            .get(song_index)
            .ok_or_else(|| MusicError::Format(format!("no song {song_index}")))?;
        if song.order.is_empty() {
            return Err(MusicError::Format(format!(
                "song {song_index} has an empty order list"
            )));
        }
        let mut rows = Vec::with_capacity(song.patterns.len());
        for pattern in &song.patterns {
            let mut by_row = vec![Vec::new(); usize::from(pattern.rows)];
            for event in &pattern.events {
                let channel = usize::from(event.channel);
                if !(1..=CHANNELS).contains(&channel) {
                    return Err(MusicError::Format(format!(
                        "song {song_index}: channel {channel}"
                    )));
                }
                if event
                    .ch_5b
                    .is_some_and(|instrument| usize::from(instrument) >= bank.samples.len())
                {
                    return Err(MusicError::Format(format!(
                        "song {song_index}: missing sample"
                    )));
                }
                by_row
                    .get_mut(usize::from(event.row))
                    .ok_or_else(|| {
                        MusicError::Format(format!("song {song_index}: row out of range"))
                    })?
                    .push(*event);
            }
            rows.push(by_row);
        }
        if song
            .order
            .iter()
            .any(|pattern| usize::from(*pattern) >= rows.len())
        {
            return Err(MusicError::Format(format!(
                "song {song_index}: order names a missing pattern"
            )));
        }
        let mut player = Self {
            bank,
            song,
            rows,
            channels: [Channel::default(); CHANNELS],
            order_index: None,
            pattern: 0,
            row: 0,
            pattern_rows: 0,
            speed: song.speed_inferred.max(1),
            tick_counter: 1,
            samples_per_tick: 0,
            samples_left: 0,
            jump: None,
            loops: 0,
            master_volume: DEFAULT_MUSIC_VOLUME,
        };
        player.set_tempo(song.tempo_bpm_inferred);
        Ok(player)
    }

    /// Sets the music volume option (0..=8, as in the options menu; higher values are clamped).
    pub fn set_master_volume(&mut self, volume: u8) {
        self.master_volume = volume.min(MAX_MASTER_VOLUME);
    }

    /// Number of times playback has gone back to an earlier (or the same) order position, by
    /// wrapping past the end of the order list or by a position jump.
    #[must_use]
    pub fn loops(&self) -> u32 {
        self.loops
    }

    fn set_tempo(&mut self, bpm: u8) {
        self.samples_per_tick = self.bank.tempo_constant / u32::from(bpm.max(1));
    }

    /// Renders `frames` stereo frames into `out` (interleaved left, right).
    pub fn render(&mut self, frames: usize, out: &mut Vec<i16>) {
        out.reserve(frames * 2);
        for _ in 0..frames {
            if self.samples_left == 0 {
                self.tick();
                self.samples_left = self.samples_per_tick.max(1);
            }
            self.samples_left -= 1;
            let (left, right) = self.mix_frame();
            out.push(left);
            out.push(right);
        }
    }

    /// Renders the song from the start until playback first goes back to an earlier order
    /// position (its loop point), or `max_frames` frames, whichever comes first. Returns
    /// interleaved stereo samples. A song that loops to a later position than its start still
    /// returns one full pass from the start.
    pub fn render_until_loop(&mut self, max_frames: usize) -> Vec<i16> {
        const CHUNK: usize = 256;
        let mut out = Vec::new();
        let mut rendered = 0;
        while rendered < max_frames && self.loops == 0 {
            let frames = CHUNK.min(max_frames - rendered);
            self.render(frames, &mut out);
            rendered += frames;
        }
        out
    }

    // Follows 0x0803EFD0: count down; on zero read a row and run row effects, otherwise run tick
    // effects.
    fn tick(&mut self) {
        self.tick_counter = self.tick_counter.saturating_sub(1);
        if self.tick_counter == 0 {
            self.read_row();
            for index in 0..CHANNELS {
                self.row_effects(index);
            }
            self.tick_counter = self.speed.max(1);
        } else {
            for index in 0..CHANNELS {
                self.tick_effects(index);
            }
        }
    }

    // Follows the row reader at 0x0803EEE4.
    fn read_row(&mut self) {
        self.row = self.row.saturating_add(1);
        if self.order_index.is_none() || self.row >= self.pattern_rows {
            let next = match (self.jump.take(), self.order_index) {
                (Some(target), _) => usize::from(target),
                (None, Some(index)) => index + 1,
                (None, None) => 0,
            };
            let next = if next >= self.song.order.len() {
                0
            } else {
                next
            };
            if self.order_index.is_some_and(|current| next <= current) {
                self.loops += 1;
            }
            self.order_index = Some(next);
            self.pattern = usize::from(self.song.order[next]);
            self.pattern_rows = self.song.patterns[self.pattern].rows;
            self.row = 0;
        }
        for channel in &mut self.channels {
            channel.mask = 0;
        }
        let Some(events) = self
            .rows
            .get(self.pattern)
            .and_then(|rows| rows.get(usize::from(self.row)))
        else {
            return;
        };
        for event in events {
            let channel = &mut self.channels[usize::from(event.channel) - 1];
            channel.mask = event.mask;
            if let Some(note) = event.ch_5a {
                channel.note = note;
            }
            if let Some(instrument) = event.ch_5b {
                channel.instrument = instrument;
            }
            if let Some(volume) = event.ch_5c {
                channel.volume = volume;
            }
            if let Some([effect, param]) = event.ch_5d_5e {
                channel.effect = effect;
                channel.param = param;
            }
        }
    }

    // Follows 0x0803EE84 and the handler table at 0x087B6904.
    fn row_effects(&mut self, index: usize) {
        let channel = &mut self.channels[index];
        channel.tick = None;
        // An active voice goes back to its base pitch at each row, which drops any vibrato.
        if channel.note_on {
            channel.pitch = channel.step;
        }
        let mask = channel.mask;
        if mask == 0 {
            return;
        }
        let effect = if mask & (MASK_EFFECT | MASK_REPLAY_EFFECT) != 0 {
            channel.effect
        } else {
            0
        };
        // Note delay and tone portamento (0x0803E848) do not call the note handler.
        if effect != EFFECT_NOTE_DELAY && effect != EFFECT_TONE_PORTA {
            self.note_handler(index);
        }
        let param = self.channels[index].param;
        match effect {
            EFFECT_SET_SPEED => self.speed = param.max(1),
            EFFECT_POSITION_JUMP => {
                self.jump = Some(param);
                self.row = self.pattern_rows;
            }
            EFFECT_VOLUME_SLIDE => self.volume_slide(index),
            EFFECT_PORTA_DOWN => self.porta(index, false),
            EFFECT_PORTA_UP => self.porta(index, true),
            EFFECT_TONE_PORTA => self.tone_porta(index),
            EFFECT_VIBRATO => self.vibrato(index, false),
            EFFECT_FINE_VIBRATO => self.vibrato(index, true),
            EFFECT_SAMPLE_OFFSET => {
                if mask & (MASK_NOTE | MASK_REPLAY_NOTE) != 0 {
                    self.channels[index].voice.position = u64::from(param) << 22;
                }
            }
            EFFECT_RETRIGGER => {
                let channel = &mut self.channels[index];
                if param != 0 {
                    channel.retrigger_memory = param;
                }
                channel.counter = channel.retrigger_memory & 0x0F;
                channel.tick = Some(TickEffect::Retrigger);
            }
            EFFECT_TEMPO => self.set_tempo(param),
            EFFECT_PANNING => self.channels[index].pan = param.cast_signed(),
            EFFECT_NOTE_DELAY => {
                let channel = &mut self.channels[index];
                channel.counter = param;
                channel.tick = Some(TickEffect::NoteDelay);
            }
            _ => {}
        }
    }

    // Follows the default handler at 0x0803E4E4.
    fn note_handler(&mut self, index: usize) {
        let tables = &self.bank.tables;
        let channel = &mut self.channels[index];
        let mask = channel.mask;
        if mask & (MASK_NOTE | MASK_REPLAY_NOTE) != 0 {
            if channel.note == KEY_OFF {
                channel.note_on = false;
                channel.voice.active = false;
                return;
            }
            channel.channel_volume = channel.volume.min(MAX_VOLUME);
            let target = tables
                .pitch
                .get(usize::from(channel.note))
                .copied()
                .unwrap_or(0);
            channel.note_on = true;
            channel.tone_porta = false;
            set_step(channel, target);
            if mask & MASK_KEEP_SAMPLE == 0 {
                channel.voice.sample = usize::from(channel.instrument);
            }
            channel.voice.position = 0;
            channel.voice.backwards = false;
            channel.voice.active = true;
        } else if mask & (MASK_VOLUME | MASK_REPLAY_VOLUME) != 0 {
            channel.channel_volume = channel.volume.min(MAX_VOLUME);
        }
    }

    // Effect D (0x0803E608).
    fn volume_slide(&mut self, index: usize) {
        let channel = &mut self.channels[index];
        if channel.param != 0 {
            channel.volume_slide_memory = channel.param;
        }
        let memory = channel.volume_slide_memory;
        let (high, low) = (memory >> 4, memory & 0x0F);
        if low == 0 {
            channel.slide_amount = high;
            channel.tick = Some(TickEffect::VolumeUp);
            if high == 0x0F {
                slide_volume(channel, true);
            }
        } else if high == 0 {
            channel.slide_amount = low;
            channel.tick = Some(TickEffect::VolumeDown);
            if low == 0x0F {
                slide_volume(channel, false);
            }
        } else if low == 0x0F {
            channel.slide_amount = high;
            slide_volume(channel, true);
        } else if high == 0x0F {
            channel.slide_amount = low;
            slide_volume(channel, false);
        }
    }

    // Effects E (0x0803E6AA) and F (0x0803E738).
    fn porta(&mut self, index: usize, up: bool) {
        let tables = &self.bank.tables;
        let channel = &mut self.channels[index];
        if channel.param != 0 {
            channel.porta_memory = channel.param;
        }
        if !channel.note_on {
            return;
        }
        let memory = channel.porta_memory;
        let low = usize::from(memory & 0x0F);
        match memory >> 4 {
            0x0F => {
                let factor = if up {
                    tables.porta_up[low]
                } else {
                    tables.porta_down[low]
                };
                let step = scale(channel.step, factor, if up { 14 } else { 16 });
                set_step(channel, step);
            }
            0x0E => {
                let factor = if up {
                    tables.porta_up_extra_fine[low]
                } else {
                    tables.porta_down_extra_fine[low]
                };
                let step = scale(channel.step, factor, if up { 15 } else { 16 });
                set_step(channel, step);
            }
            _ => {
                channel.tick = Some(if up {
                    TickEffect::PortaUp
                } else {
                    TickEffect::PortaDown
                });
            }
        }
    }

    // Effect G (0x0803E848). The note sets the target (+0x44) and the slide direction is chosen
    // from the step at this row. It does not call the note handler, so it does not retrigger the
    // sample, and a voice that is not sounding ignores it (volume included).
    fn tone_porta(&mut self, index: usize) {
        let tables = &self.bank.tables;
        let channel = &mut self.channels[index];
        if channel.param != 0 {
            channel.porta_memory = channel.param;
        }
        if !channel.note_on {
            return;
        }
        let mask = channel.mask;
        let slides = if mask & (MASK_NOTE | MASK_REPLAY_NOTE) != 0 {
            if channel.note == KEY_OFF {
                false
            } else {
                channel.target_step = tables
                    .pitch
                    .get(usize::from(channel.note))
                    .copied()
                    .unwrap_or(0);
                channel.tone_porta = true;
                true
            }
        } else {
            channel.tone_porta
        };
        if slides {
            channel.tick = Some(if channel.step < channel.target_step {
                TickEffect::TonePortaUp
            } else {
                TickEffect::TonePortaDown
            });
        }
        if mask & (MASK_VOLUME | MASK_REPLAY_VOLUME) != 0 {
            channel.channel_volume = channel.volume.min(MAX_VOLUME);
        }
    }

    // Effects H (0x0803E904) and U (0x0803EC5A). H runs only on a sounding voice; U does not check.
    // Speed and depth are separate memories, each replaced only by a nonzero nibble. H scales the
    // depth by 4 and U does not.
    fn vibrato(&mut self, index: usize, fine: bool) {
        let tables = &self.bank.tables;
        let channel = &mut self.channels[index];
        if !fine && !channel.note_on {
            return;
        }
        if channel.mask & (MASK_NOTE | MASK_REPLAY_NOTE) != 0 {
            channel.vibrato_phase = 0;
        }
        let speed = channel.param >> 4;
        let depth = channel.param & 0x0F;
        if depth != 0 {
            channel.vibrato_depth = if fine { depth } else { depth << 2 };
        }
        if speed != 0 {
            channel.vibrato_speed = speed;
        }
        channel.tick = Some(TickEffect::Vibrato);
        vibrato_step(channel, tables);
    }

    // Follows 0x0803EEC8 and the tick handlers stored at channel +0x54.
    fn tick_effects(&mut self, index: usize) {
        let Some(effect) = self.channels[index].tick else {
            return;
        };
        let tables = &self.bank.tables;
        let channel = &mut self.channels[index];
        match effect {
            TickEffect::VolumeUp => slide_volume(channel, true),
            TickEffect::VolumeDown => slide_volume(channel, false),
            TickEffect::PortaDown => {
                let factor = tables.porta_down[usize::from(channel.porta_memory)];
                let step = scale(channel.step, factor, 16);
                set_step(channel, step);
            }
            TickEffect::PortaUp => {
                let factor = tables.porta_up[usize::from(channel.porta_memory)];
                let step = scale(channel.step, factor, 14);
                set_step(channel, step);
            }
            TickEffect::TonePortaUp => {
                let factor = tables.porta_up[usize::from(channel.porta_memory)];
                let step = scale_wrapping(channel.step, factor, 14);
                if step > channel.target_step {
                    finish_tone_porta(channel);
                } else {
                    set_step(channel, step);
                }
            }
            TickEffect::TonePortaDown => {
                let factor = tables.porta_down[usize::from(channel.porta_memory)];
                let step = scale_wrapping(channel.step, factor, 16);
                if step < channel.target_step {
                    finish_tone_porta(channel);
                } else {
                    set_step(channel, step);
                }
            }
            TickEffect::Vibrato => vibrato_step(channel, tables),
            TickEffect::Retrigger => {
                channel.counter = channel.counter.saturating_sub(1);
                if channel.counter == 0 {
                    channel.voice.position = 0;
                    channel.voice.backwards = false;
                    channel.voice.active = channel.note_on;
                    channel.counter = channel.retrigger_memory & 0x0F;
                }
            }
            TickEffect::NoteDelay => {
                channel.counter = channel.counter.saturating_sub(1);
                if channel.counter == 0 {
                    channel.tick = None;
                    self.note_handler(index);
                }
            }
        }
    }

    fn mix_frame(&mut self) -> (i16, i16) {
        let mut left = 0i32;
        let mut right = 0i32;
        let master = i32::from(self.master_volume);
        for channel in &mut self.channels {
            if !channel.voice.active {
                continue;
            }
            let Some(sample) = self.bank.samples.get(channel.voice.sample) else {
                channel.voice.active = false;
                continue;
            };
            let Some(value) = next_sample(&mut channel.voice, sample, channel.pitch) else {
                channel.voice.active = false;
                continue;
            };
            if !channel.voice.active {
                // A one-shot that has ended clears the channel's note-on bit (+0x4A bit 2).
                channel.note_on = false;
            }
            let scaled = i32::from(channel.channel_volume) * master;
            let pan = i32::from(channel.pan);
            let left_volume = (scaled * (64 - pan).max(0)) >> 10;
            let right_volume = (scaled * (64 + pan).max(0)) >> 10;
            left += i32::from(value) * left_volume;
            right += i32::from(value) * right_volume;
        }
        (output_level(left), output_level(right))
    }
}

/// `sound_output_clip`: take the accumulated side `>> 6`, clamp to signed 8 bits, and widen the
/// 8-bit result to 16 bits.
fn output_level(accumulated: i32) -> i16 {
    let clipped = (accumulated >> 6).clamp(-128, 127);
    i16::try_from(clipped << 8).unwrap_or_default()
}

/// Vibrato (`music_vibrato_step`, 0x0803E8BC): advance the phase by the speed, then set the voice
/// pitch from `level = sine[phase] * depth >> 6`. A positive level scales the base step by
/// `porta_up_extra_fine[level] >> 15`, a negative one by `porta_down_extra_fine[-level] >> 16`.
/// The base step (+0x40) is unchanged.
fn vibrato_step(channel: &mut Channel, tables: &PlayerTables) {
    channel.vibrato_phase = channel.vibrato_phase.wrapping_add(channel.vibrato_speed) & 0x3F;
    let sine = tables
        .vibrato_sine
        .get(usize::from(channel.vibrato_phase))
        .copied()
        .unwrap_or(0);
    let level = (i32::from(sine) * i32::from(channel.vibrato_depth)) >> 6;
    let index = usize::try_from(level.unsigned_abs()).unwrap_or(0);
    channel.pitch = if level < 0 {
        let factor = tables
            .porta_down_extra_fine
            .get(index)
            .copied()
            .unwrap_or(0);
        scale_wrapping(channel.step, factor, 16)
    } else {
        let factor = tables.porta_up_extra_fine.get(index).copied().unwrap_or(0);
        scale_wrapping(channel.step, factor, 15)
    };
}

/// Tone portamento reached its target (`0x0803E7C4` and `0x0803E806` clamp): the step and voice
/// pitch become the target, and the slide ends.
fn finish_tone_porta(channel: &mut Channel) {
    let target = channel.target_step;
    set_step(channel, target);
    channel.tick = None;
    channel.tone_porta = false;
}

/// Sets the base step (+0x40) and the voice pitch (+0x30) together, as the original does for
/// every slide.
fn set_step(channel: &mut Channel, step: u32) {
    channel.step = step;
    channel.pitch = step;
}

/// 32-bit multiply then logical shift, as the ARM `muls` in the tone portamento and vibrato code
/// does (0x0803E7C4, 0x0803E806, 0x0803E8BC). Overflow wraps.
fn scale_wrapping(step: u32, factor: u16, shift: u32) -> u32 {
    u32::from(factor).wrapping_mul(step) >> shift
}

fn slide_volume(channel: &mut Channel, up: bool) {
    channel.channel_volume = if up {
        channel
            .channel_volume
            .saturating_add(channel.slide_amount)
            .min(MAX_VOLUME)
    } else {
        channel.channel_volume.saturating_sub(channel.slide_amount)
    };
}

fn scale(step: u32, factor: u16, shift: u32) -> u32 {
    u32::try_from((u64::from(step) * u64::from(factor)) >> shift).unwrap_or(u32::MAX)
}

/// Returns the voice's current sample value and advances it by one output frame, following the
/// loop handling of `voice_render` (0x0803E152). Returns `None` when a one-shot sample has ended.
fn next_sample(voice: &mut Voice, sample: &Sample, pitch: u32) -> Option<i8> {
    let length = u64::try_from(sample.pcm.len()).ok()?;
    if length == 0 {
        return None;
    }
    let one = 1u64 << POSITION_FRACTION_BITS;
    let end = length * one;
    let loop_start = u64::from(sample.loop_start) * one;
    let index = usize::try_from(voice.position >> POSITION_FRACTION_BITS).ok()?;
    let value = *sample.pcm.get(index)?;

    let hertz = (u64::from(sample.rate) * u64::from(pitch)) >> 14;
    let increment = (STEP_MULTIPLIER * hertz + STEP_ROUNDING) >> 12;
    if voice.backwards {
        // Ping-pong: positions stay in [loop_start, end) while playing backwards.
        let distance = voice.position.saturating_sub(loop_start);
        if increment <= distance {
            voice.position -= increment;
        } else {
            voice.position = (loop_start + (increment - distance)).min(end.saturating_sub(1));
            voice.backwards = false;
        }
        return Some(value);
    }
    voice.position += increment;
    if voice.position >= end {
        match sample.loop_mode {
            LoopMode::None => voice.active = false,
            LoopMode::Forward => {
                let span = end - loop_start;
                voice.position = loop_start + (voice.position - end) % span.max(1);
            }
            LoopMode::PingPong => {
                let overshoot = voice.position - end;
                voice.position = end.saturating_sub(1 + overshoot).max(loop_start);
                voice.backwards = true;
            }
        }
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::{
        Event, LoopMode, MusicBank, MusicPlayer, Pattern, PlayerTables, Sample, Song,
        read_mono_u8_wav,
    };

    /// The 64-entry vibrato sine from ROM (`tables.vibrato_sine`).
    const SINE: [i8; 64] = [
        0, 6, 12, 19, 24, 30, 36, 41, 45, 49, 53, 56, 59, 61, 63, 64, 64, 64, 63, 61, 59, 56, 53,
        49, 45, 41, 36, 30, 24, 19, 12, 6, 0, -6, -12, -19, -24, -30, -36, -41, -45, -49, -53, -56,
        -59, -61, -63, -64, -64, -64, -63, -61, -59, -56, -53, -49, -45, -41, -36, -30, -24, -19,
        -12, -6,
    ];

    fn tables() -> PlayerTables {
        PlayerTables {
            pitch: (0..120).map(|note| 0x200u32 << (note / 12)).collect(),
            porta_up: vec![1 << 14; 256],
            porta_up_extra_fine: vec![1 << 15; 64],
            porta_down: vec![u16::MAX; 256],
            porta_down_extra_fine: vec![u16::MAX; 64],
            vibrato_sine: SINE.to_vec(),
        }
    }

    fn bank(song: Song) -> MusicBank {
        MusicBank {
            mix_rate: 16_000,
            tempo_constant: 40_000,
            tables: tables(),
            samples: vec![Sample {
                pcm: vec![100; 64],
                loop_mode: LoopMode::Forward,
                loop_start: 0,
                rate: 16_000,
            }],
            songs: vec![song],
        }
    }

    fn note_event(row: u16, channel: u8, note: u8, volume: u8) -> Event {
        Event {
            row,
            channel,
            mask: 0x07,
            ch_5a: Some(note),
            ch_5b: Some(0),
            ch_5c: Some(volume),
            ch_5d_5e: None,
        }
    }

    fn song(events: Vec<Event>, rows: u16) -> Song {
        Song {
            index: 0,
            tempo_bpm_inferred: 125,
            speed_inferred: 1,
            order: vec![0],
            patterns: vec![Pattern { rows, events }],
        }
    }

    fn effect_event(
        row: u16,
        mask: u8,
        note: Option<u8>,
        volume: Option<u8>,
        effect: [u8; 2],
    ) -> Event {
        Event {
            row,
            channel: 1,
            mask,
            ch_5a: note,
            ch_5b: None,
            ch_5c: volume,
            ch_5d_5e: Some(effect),
        }
    }

    /// Runs one row's effects on every channel (row reader, then row handlers).
    fn run_row(player: &mut MusicPlayer<'_>) {
        player.read_row();
        for index in 0..super::CHANNELS {
            player.row_effects(index);
        }
    }

    /// Runs one tick's effects on every channel.
    fn run_tick(player: &mut MusicPlayer<'_>) {
        for index in 0..super::CHANNELS {
            player.tick_effects(index);
        }
    }

    #[test]
    fn tone_porta_slides_up_and_stops_on_the_target() {
        let bank = {
            let mut bank = bank(song(
                vec![
                    note_event(0, 1, 60, 64),
                    effect_event(1, 0x09, Some(72), None, [7, 0x10]),
                ],
                4,
            ));
            bank.tables.porta_up[0x10] = 24_576;
            bank
        };
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        assert_eq!(player.channels[0].step, 0x4000);
        run_row(&mut player);
        assert_eq!(
            player.channels[0].step, 0x4000,
            "the row does not move the step"
        );
        run_tick(&mut player);
        assert_eq!(player.channels[0].step, 0x6000);
        run_tick(&mut player);
        assert_eq!(player.channels[0].step, 0x8000, "clamped to the target");
        assert_eq!(player.channels[0].pitch, 0x8000);
        assert!(player.channels[0].tick.is_none());
        assert!(!player.channels[0].tone_porta);
    }

    #[test]
    fn tone_porta_slides_down_and_stops_on_the_target() {
        let bank = {
            let mut bank = bank(song(
                vec![
                    note_event(0, 1, 72, 64),
                    effect_event(1, 0x09, Some(60), None, [7, 0x20]),
                ],
                4,
            ));
            bank.tables.porta_down[0x20] = 0xC000;
            bank
        };
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        run_row(&mut player);
        run_tick(&mut player);
        assert_eq!(player.channels[0].step, 0x6000);
        run_tick(&mut player);
        assert_eq!(player.channels[0].step, 0x4800);
        run_tick(&mut player);
        assert_eq!(player.channels[0].step, 0x4000, "clamped to the target");
        assert_eq!(player.channels[0].pitch, 0x4000);
        assert!(player.channels[0].tick.is_none());
    }

    #[test]
    fn tone_porta_note_does_not_retrigger_the_sample() {
        let bank = bank(song(
            vec![
                note_event(0, 1, 60, 64),
                effect_event(1, 0x09, Some(72), None, [7, 0x10]),
            ],
            4,
        ));
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        player.channels[0].voice.position = 1000 << 14;
        run_row(&mut player);
        assert_eq!(player.channels[0].voice.position, 1000 << 14);
        assert_eq!(player.channels[0].step, 0x4000);
        assert_eq!(player.channels[0].target_step, 0x8000);
    }

    #[test]
    fn tone_porta_ignores_a_voice_that_is_not_sounding() {
        let bank = bank(song(
            vec![Event {
                row: 0,
                channel: 1,
                mask: 0x0D,
                ch_5a: Some(72),
                ch_5b: None,
                ch_5c: Some(40),
                ch_5d_5e: Some([7, 0x10]),
            }],
            2,
        ));
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        let channel = &player.channels[0];
        assert!(channel.tick.is_none());
        assert_eq!(channel.target_step, 0);
        assert_eq!(channel.channel_volume, 0, "volume is skipped too");
    }

    #[test]
    fn vibrato_runs_on_the_row_and_each_tick_through_the_sine() {
        let mut bank = bank(song(
            vec![
                note_event(0, 1, 60, 64),
                effect_event(1, 0x08, None, None, [8, 0xFF]),
            ],
            4,
        ));
        bank.tables.porta_up_extra_fine = vec![0xC000; 64];
        bank.tables.porta_down_extra_fine = vec![0x8000; 64];
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        run_row(&mut player);
        {
            let channel = &player.channels[0];
            assert_eq!(channel.vibrato_speed, 15);
            assert_eq!(channel.vibrato_depth, 60, "H scales the depth nibble by 4");
            assert_eq!(channel.vibrato_phase, 15);
            assert_eq!(channel.step, 0x4000, "the base step is unchanged");
            assert_eq!(
                channel.pitch, 0x6000,
                "sine 64 * 60 >> 6 = 60: up factor 1.5"
            );
        }
        run_tick(&mut player);
        assert_eq!(player.channels[0].pitch, 0x6000, "phase 30, level 11");
        run_tick(&mut player);
        assert_eq!(
            player.channels[0].pitch, 0x2000,
            "phase 45, level -58: down factor 0.5"
        );
    }

    #[test]
    fn vibrato_keeps_speed_and_depth_as_separate_memories() {
        let bank = bank(song(
            vec![
                note_event(0, 1, 60, 64),
                effect_event(1, 0x08, None, None, [8, 0x35]),
                effect_event(2, 0x08, None, None, [8, 0x40]),
            ],
            4,
        ));
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        run_row(&mut player);
        assert_eq!(player.channels[0].vibrato_speed, 3);
        assert_eq!(player.channels[0].vibrato_depth, 20);
        run_row(&mut player);
        assert_eq!(player.channels[0].vibrato_speed, 4);
        assert_eq!(
            player.channels[0].vibrato_depth, 20,
            "a zero depth nibble keeps the memory"
        );
    }

    #[test]
    fn fine_vibrato_keeps_its_depth_unscaled_and_needs_no_sounding_voice() {
        let bank = bank(song(vec![effect_event(0, 0x08, None, None, [21, 0x2A])], 2));
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        let channel = &player.channels[0];
        assert_eq!(channel.vibrato_speed, 2);
        assert_eq!(channel.vibrato_depth, 10);
        assert_eq!(channel.vibrato_phase, 2);
        assert!(channel.tick.is_some());
    }

    #[test]
    fn the_next_row_returns_the_voice_pitch_to_the_base_step() {
        let mut bank = bank(song(
            vec![
                note_event(0, 1, 60, 64),
                effect_event(1, 0x08, None, None, [8, 0xFF]),
            ],
            4,
        ));
        bank.tables.porta_up_extra_fine = vec![0xC000; 64];
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        run_row(&mut player);
        run_row(&mut player);
        assert_ne!(player.channels[0].pitch, player.channels[0].step);
        run_row(&mut player);
        assert_eq!(player.channels[0].pitch, 0x4000);
    }

    #[test]
    fn a_one_shot_that_ends_clears_the_note_on_bit() {
        let mut bank = bank(song(vec![note_event(0, 1, 0, 64)], 2));
        bank.samples[0] = Sample {
            pcm: vec![100; 4],
            loop_mode: LoopMode::None,
            loop_start: 0,
            rate: 16_000,
        };
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        let mut out = Vec::new();
        player.render(320, &mut out);
        assert!(!player.channels[0].note_on);
    }

    #[test]
    fn a_note_sounds_and_key_off_silences_it() {
        let bank = bank(song(
            vec![note_event(0, 1, 60, 64), note_event(1, 1, 0xFF, 64)],
            2,
        ));
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        let mut out = Vec::new();
        // 125 BPM: 320 samples per tick, one tick per row.
        player.render(320, &mut out);
        assert!(out.iter().any(|value| *value != 0), "row 0 should sound");
        out.clear();
        player.render(320, &mut out);
        assert!(
            out.iter().all(|value| *value == 0),
            "row 1 key-off should silence"
        );
    }

    #[test]
    fn hard_left_pan_silences_the_right_side() {
        let mut left_event = note_event(0, 1, 60, 64);
        left_event.mask |= 0x08;
        // Pan is a signed offset from centre: 0xC0 is -64, fully left.
        left_event.ch_5d_5e = Some([24, 0xC0]);
        let bank = bank(song(vec![left_event], 1));
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        let mut out = Vec::new();
        player.render(4, &mut out);
        assert!(out[0] > 0);
        assert_eq!(out[1], 0);
    }

    #[test]
    fn position_jump_and_order_wrap_count_loops() {
        let mut jump = note_event(0, 1, 60, 64);
        jump.mask |= 0x08;
        jump.ch_5d_5e = Some([2, 0]);
        let bank = bank(song(vec![jump], 4));
        let mut player = MusicPlayer::new(&bank, 0).expect("synthetic song is valid");
        let mut out = Vec::new();
        player.render(320 * 3, &mut out);
        assert_eq!(player.loops(), 2);
    }

    #[test]
    fn rejects_out_of_range_channels_and_samples() {
        let mut bad_channel = note_event(0, 16, 60, 64);
        let bank_one = bank(song(vec![bad_channel], 1));
        assert!(MusicPlayer::new(&bank_one, 0).is_err());
        bad_channel.channel = 1;
        bad_channel.ch_5b = Some(5);
        let bank_two = bank(song(vec![bad_channel], 1));
        assert!(MusicPlayer::new(&bank_two, 0).is_err());
    }

    #[test]
    fn reads_mono_unsigned_wav_as_signed() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&40u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&[1, 0, 1, 0]);
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&[1, 0, 8, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&3u32.to_le_bytes());
        wav.extend_from_slice(&[0x80, 0xFF, 0x00, 0]);
        assert_eq!(read_mono_u8_wav(&wav), Ok(vec![0, 127, -128]));
    }

    #[test]
    fn rejects_stereo_wav() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&36u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&[1, 0, 2, 0]);
        wav.extend_from_slice(&[0; 8]);
        wav.extend_from_slice(&[2, 0, 8, 0]);
        assert!(read_mono_u8_wav(&wav).is_err());
    }
}
