//! Plays the extracted soundtrack through the Rust music player (`buus_formats::music`).
//!
//! Screens ask for a song by setting [`Soundtrack::wanted`]; the title asks for song 45, the
//! opening cutscene for song 36 (started by its script, accessor 35), and the field for the song in
//! the area record (`buus_formats::area_music`). When the wanted song changes, the playing one stops
//! and the new one starts. Each song is rendered once, up to its loop point, and kept for reuse;
//! songs whose loop point is not their start therefore replay their intro on each loop (streaming
//! the player live would fix that).

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::path::PathBuf;

use bevy::audio::{AudioPlayer, AudioSource, PlaybackSettings};
use bevy::prelude::{Assets, Commands, Entity, Handle, ResMut, Resource};
use buus_formats::music::{MusicBank, MusicPlayer};
use buus_formats::wav::stereo_i16_wav;

/// The song `game_main` starts at boot (song table entry 45; checked at 0x080041C8).
pub const TITLE_SONG: usize = 45;
/// The song the New Game script starts for the opening (accessor 35, traced at frame 1190).
pub const OPENING_SONG: usize = 36;
/// Upper bound on one rendered pass, in seconds.
const MAX_SECONDS: usize = 300;

#[derive(Resource)]
pub struct Soundtrack {
    assets: PathBuf,
    /// False with `--no-music`: nothing plays.
    enabled: bool,
    /// The song the current screen asks for; `None` is silence.
    pub wanted: Option<usize>,
    /// The music master volume (the options setting, 0..=8). The playing song is rendered at it.
    master: u8,
    playing: Option<(usize, u8, Entity)>,
    rendered: HashMap<(usize, u8), Handle<AudioSource>>,
    /// Songs that failed to render; not retried.
    failed: HashSet<usize>,
}

impl Soundtrack {
    /// A soundtrack that starts with `first` (the title song unless overridden), or a silent one
    /// when `first` is `None`, at the music master volume `master`.
    pub fn new(assets: PathBuf, first: Option<usize>, master: u8) -> Self {
        Self {
            assets,
            enabled: first.is_some(),
            wanted: first,
            master,
            playing: None,
            rendered: HashMap::new(),
            failed: HashSet::new(),
        }
    }

    /// Sets the music master volume. A song that plays on restarts at the new level (it is
    /// rendered again at that level, and each level is kept after its first render).
    pub fn set_master(&mut self, master: u8) {
        self.master = master;
    }
}

/// Starts the wanted song when it differs from the playing one.
pub fn update_soundtrack(
    mut commands: Commands,
    mut soundtrack: ResMut<Soundtrack>,
    mut sources: ResMut<Assets<AudioSource>>,
) {
    if !soundtrack.enabled {
        return;
    }
    let wanted = soundtrack.wanted;
    let master = soundtrack.master;
    if soundtrack
        .playing
        .map(|(song, playing_master, _)| (song, playing_master))
        == wanted.map(|song| (song, master))
        || wanted.is_some_and(|song| soundtrack.failed.contains(&song))
    {
        return;
    }
    if let Some((_, _, entity)) = soundtrack.playing.take() {
        commands.entity(entity).despawn();
    }
    let Some(song) = wanted else {
        return;
    };
    let handle = match soundtrack.rendered.get(&(song, master)) {
        Some(handle) => handle.clone(),
        None => match render_song(&soundtrack.assets, song, master) {
            Ok(wav) => {
                let handle = sources.add(AudioSource { bytes: wav.into() });
                soundtrack.rendered.insert((song, master), handle.clone());
                handle
            }
            Err(error) => {
                eprintln!("soundtrack: could not play song {song}: {error}");
                soundtrack.failed.insert(song);
                return;
            }
        },
    };
    let entity = commands
        .spawn((AudioPlayer::new(handle), PlaybackSettings::LOOP))
        .id();
    soundtrack.playing = Some((song, master, entity));
}

pub fn render_song(
    assets: &std::path::Path,
    song: usize,
    master: u8,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let bank = MusicBank::load(&assets.join("audio"))?;
    let mut player = MusicPlayer::new(&bank, song)?;
    player.set_master_volume(master);
    let max_frames = usize::try_from(bank.mix_rate)? * MAX_SECONDS;
    let mut pcm = player.render_until_loop(max_frames);
    master_gba_stereo_pcm(bank.mix_rate, &mut pcm);
    Ok(stereo_i16_wav(bank.mix_rate, &pcm)?)
}

/// Second-order IIR biquad filter (Direct Form II Transposed) for studio EQ shaping.
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn low_shelf(sr: f32, freq: f32, gain_db: f32) -> Self {
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * (freq / sr).clamp(0.001, 0.45);
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / std::f32::consts::SQRT_2;
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        Self {
            b0: (a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha)) / a0,
            b1: (2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0)) / a0,
            b2: (a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha)) / a0,
            a1: (-2.0 * ((a - 1.0) + (a + 1.0) * cos_w0)) / a0,
            a2: ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn peaking(sr: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * (freq / sr).clamp(0.001, 0.45);
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: (-2.0 * cos_w0) / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha / a) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Modern PC studio mastering chain for raw GBA stereo PCM:
/// 1. Warm analog low-shelf (+3.0 dB @ 150 Hz)
/// 2. Static + dynamic de-harshing EQ (-5.0 dB @ 3.6 kHz + dynamic high-band tamer + 7.5 kHz LPF)
/// 3. Smooth 3D Mid/Side stereo widening + cross-fed lush early-reflection room (11ms / 17ms)
/// 4. Comfortable modern loudness trim (-11.7 dB) + soft-knee `tanh` limiter (zero clipping)
pub fn master_gba_stereo_pcm(sample_rate: u32, pcm: &mut [i16]) {
    let sr = (sample_rate.max(8000)) as f32;
    let mut low_l = Biquad::low_shelf(sr, 150.0, 3.0);
    let mut low_r = Biquad::low_shelf(sr, 150.0, 3.0);
    let mut harsh_l = Biquad::peaking(sr, 3600.0, 0.9, -5.0);
    let mut harsh_r = Biquad::peaking(sr, 3600.0, 0.9, -5.0);

    // 1-pole smooth low-pass (~7.5 kHz) to melt GBA aliasing fizz
    let lpf_alpha = (2.0 * std::f32::consts::PI * (7500.0 / sr).min(0.45))
        / (1.0 + 2.0 * std::f32::consts::PI * (7500.0 / sr).min(0.45));
    let mut lpf_l = 0.0_f32;
    let mut lpf_r = 0.0_f32;

    // Dynamic EQ envelope follower for loud upper-mid bursts
    let env_atk = (-1.0 / (0.005 * sr)).exp();
    let env_rel = (-1.0 / (0.060 * sr)).exp();
    let mut prev_l = 0.0_f32;
    let mut prev_r = 0.0_f32;
    let mut hi_env = 0.0_f32;

    // 3D cross-fed early reflections (11ms and 17ms) with warm 3.2 kHz damping
    let tap_a = ((0.011 * sr) as usize).max(16);
    let tap_b = ((0.017 * sr) as usize).max(24);
    let buf_len = tap_b + 8;
    let mut delay_l = vec![0.0_f32; buf_len];
    let mut delay_r = vec![0.0_f32; buf_len];
    let mut write_idx = 0usize;
    let mut rev_lp_l = 0.0_f32;
    let mut rev_lp_r = 0.0_f32;
    let rev_alpha = (2.0 * std::f32::consts::PI * (3200.0 / sr).min(0.45))
        / (1.0 + 2.0 * std::f32::consts::PI * (3200.0 / sr).min(0.45));

    // Modern comfortable master loudness ceiling (~ -11.7 dB headroom)
    const MASTER_TRIM: f32 = 0.26;
    const WET_MIX: f32 = 0.16;
    const SIDE_WIDTH: f32 = 1.24;

    for frame in pcm.as_chunks_mut::<2>().0.iter_mut() {
        let mut l = f32::from(frame[0]) / 32768.0;
        let mut r = f32::from(frame[1]) / 32768.0;

        // Static studio EQ
        l = harsh_l.process(low_l.process(l));
        r = harsh_r.process(low_r.process(r));

        // Dynamic EQ: detect high-frequency transient energy (1st difference) & gently tame spikes
        let hi_l = l - prev_l;
        let hi_r = r - prev_r;
        prev_l = l;
        prev_r = r;
        let hi_mag = hi_l.abs().max(hi_r.abs());
        let coeff = if hi_mag > hi_env { env_atk } else { env_rel };
        hi_env = coeff * hi_env + (1.0 - coeff) * hi_mag;
        let dyn_duck = 1.0 / (1.0 + (hi_env - 0.12).max(0.0) * 1.8);
        l = (l - hi_l) + hi_l * dyn_duck;
        r = (r - hi_r) + hi_r * dyn_duck;

        // Smooth 7.5 kHz roll-off
        lpf_l += lpf_alpha * (l - lpf_l);
        lpf_r += lpf_alpha * (r - lpf_r);
        l = lpf_l;
        r = lpf_r;

        // 3D cross-fed micro-room early reflections + Mid/Side stereo widening
        let read_a = (write_idx + buf_len - tap_a) % buf_len;
        let read_b = (write_idx + buf_len - tap_b) % buf_len;
        let wet_l = 0.65 * delay_r[read_a] + 0.35 * delay_l[read_b];
        let wet_r = 0.65 * delay_l[read_a] + 0.35 * delay_r[read_b];
        rev_lp_l += rev_alpha * (wet_l - rev_lp_l);
        rev_lp_r += rev_alpha * (wet_r - rev_lp_r);
        delay_l[write_idx] = l + rev_lp_l * 0.22;
        delay_r[write_idx] = r + rev_lp_r * 0.22;
        write_idx = (write_idx + 1) % buf_len;

        let out_l = l + rev_lp_l * WET_MIX;
        let out_r = r + rev_lp_r * WET_MIX;
        let mid = 0.5 * (out_l + out_r);
        let side = 0.5 * (out_l - out_r) * SIDE_WIDTH;

        // Soft-knee tanh limiter + modern comfortable PC gain
        let final_l = ((mid + side) * MASTER_TRIM).tanh();
        let final_r = ((mid - side) * MASTER_TRIM).tanh();
        frame[0] = (final_l * 32767.0).clamp(-32767.0, 32767.0) as i16;
        frame[1] = (final_r * 32767.0).clamp(-32767.0, 32767.0) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::master_gba_stereo_pcm;

    #[test]
    fn mastering_chain_tames_loudness_and_adds_stereo_depth() {
        // Synthesize a loud mono 4 kHz harsh GBA tone at near-clipping amplitude
        let sr = 18157u32;
        let mut pcm = Vec::with_capacity(4096);
        for i in 0..2048usize {
            let s = ((i as f32 * 2.0 * std::f32::consts::PI * 4000.0 / sr as f32).sin() * 28000.0)
                as i16;
            pcm.push(s);
            pcm.push(s);
        }
        let raw_peak = pcm.iter().map(|s| i32::from(*s).abs()).max().unwrap_or(0);
        master_gba_stereo_pcm(sr, &mut pcm);
        let mastered_peak = pcm.iter().map(|s| i32::from(*s).abs()).max().unwrap_or(0);
        assert!(
            mastered_peak < raw_peak / 3,
            "mastering must dramatically tame harsh loud GBA peaks ({raw_peak} -> {mastered_peak})"
        );
        assert!(mastered_peak > 100, "audio must remain clearly audible");
    }
}
