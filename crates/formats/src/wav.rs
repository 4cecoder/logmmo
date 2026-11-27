//! Minimal WAV writer for interleaved stereo 16-bit PCM.

use std::error::Error;
use std::fmt::{Display, Formatter};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WavError {
    OddSampleCount(usize),
    TooLarge(usize),
}

impl Display for WavError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OddSampleCount(count) => {
                write!(
                    formatter,
                    "stereo PCM needs an even sample count, got {count}"
                )
            }
            Self::TooLarge(bytes) => {
                write!(formatter, "{bytes} bytes of PCM do not fit in a WAV file")
            }
        }
    }
}

impl Error for WavError {}

/// Encodes interleaved stereo (left, right) 16-bit samples as a WAV file.
///
/// # Errors
/// Fails on an odd number of samples or more data than a WAV file can hold.
pub fn stereo_i16_wav(rate: u32, pcm: &[i16]) -> Result<Vec<u8>, WavError> {
    if !pcm.len().is_multiple_of(2) {
        return Err(WavError::OddSampleCount(pcm.len()));
    }
    let data_bytes = pcm.len() * 2;
    let data_size = u32::try_from(data_bytes)
        .ok()
        .filter(|size| *size <= u32::MAX - 36)
        .ok_or(WavError::TooLarge(data_bytes))?;
    let mut wav = Vec::with_capacity(44 + data_bytes);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&rate.saturating_mul(4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    for sample in pcm {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::{WavError, stereo_i16_wav};

    #[test]
    fn writes_a_canonical_44_byte_header() {
        let wav = stereo_i16_wav(16_000, &[1, -1, 2, -2]).expect("valid PCM");
        assert_eq!(wav.len(), 44 + 8);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[4..8], &(36u32 + 8).to_le_bytes());
        assert_eq!(&wav[22..24], &2u16.to_le_bytes());
        assert_eq!(&wav[24..28], &16_000u32.to_le_bytes());
        assert_eq!(&wav[40..44], &8u32.to_le_bytes());
        assert_eq!(&wav[44..46], &1i16.to_le_bytes());
    }

    #[test]
    fn rejects_unpaired_samples() {
        assert_eq!(
            stereo_i16_wav(16_000, &[1]),
            Err(WavError::OddSampleCount(1))
        );
    }
}
