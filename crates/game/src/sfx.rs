//! Plays the extracted sound effects (`assets/audio/sfx/sfx_NNN.wav`).
//!
//! The original plays an effect with `sfx_play` (0x0803E378) at volume 64 through voices whose
//! master volume is the options setting (default 6). Per side that is `64 × 6 × 64 ≫ 10 = 24`, so a
//! sample reaches the output at 24/64 = 0.375 of full scale, against 0.25 for music at its default
//! master of 4 (already applied when the soundtrack is rendered). The level is the master volume
//! over 16 (`m / 16`, so the default 6 gives 0.375), which keeps the two in the original balance.

use bevy::audio::{AudioPlayer, PlaybackSettings, Volume};
use bevy::ecs::message::{Message, MessageReader};
use bevy::prelude::{AssetServer, Commands, Res, Resource};
use buus_formats::save::OptionsRecord;

/// Number of effects in the sound-effect bank (`0x083192A8`).
pub const SFX_COUNT: usize = 64;

/// The output level of the sound effects, from the sound-effect option.
#[derive(Clone, Copy, Debug, PartialEq, Resource)]
pub struct SfxLevel(pub f32);

impl SfxLevel {
    /// The level for a sound-effect master volume (`sfx_set_master_volume`, 0..=8).
    pub fn from_option(master: u8) -> Self {
        Self(f32::from(master) / 16.0)
    }
}

impl Default for SfxLevel {
    fn default() -> Self {
        Self::from_option(OptionsRecord::default().sfx_volume)
    }
}

/// Request to play sound effect `0` (an index into the sound-effect bank).
#[derive(Clone, Copy, Debug, Message)]
pub struct PlaySfx(pub usize);

/// Modern PC headroom trim so GBA 8-bit SFX sit smoothly in the mastered mix without ear fatigue.
const MODERN_SFX_TRIM: f32 = 0.34;

pub fn play_sound_effects(
    mut requests: MessageReader<PlaySfx>,
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    level: Res<SfxLevel>,
) {
    for PlaySfx(index) in requests.read() {
        if *index >= SFX_COUNT {
            eprintln!("sfx: no sound effect {index}");
            continue;
        }
        commands.spawn((
            AudioPlayer::new(asset_server.load(format!("audio/sfx/sfx_{index:03}.wav"))),
            PlaybackSettings::DESPAWN.with_volume(Volume::Linear(level.0 * MODERN_SFX_TRIM)),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::SfxLevel;

    #[test]
    fn default_option_gives_the_original_balance() {
        assert!((SfxLevel::default().0 - 0.375).abs() < f32::EPSILON);
        assert!((SfxLevel::from_option(0).0).abs() < f32::EPSILON);
        assert!((SfxLevel::from_option(8).0 - 0.5).abs() < f32::EPSILON);
    }
}
