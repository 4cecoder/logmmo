//! Compares checkpoints of an emulator frame dump with a port frame dump, both written as PPM with
//! one file per sample (`frame_NNNNNN.ppm`, numbered from zero, taken after every `--interval`
//! completed frames, as `gba-oracle --sample` and `frame-dump --sample` write them).
//!
//! The port starts `--offset` emulator frames after the emulator's replay anchor, so a checkpoint
//! at emulator frame G is port frame G - offset. Prints one markdown row per checkpoint.
//!
//! Usage: compare-frame-dumps --reference DIR --candidate DIR --interval N --offset N NAME@FRAME ...

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: compare-frame-dumps --reference DIR --candidate DIR --interval N --offset N NAME@FRAME ...";

/// One decoded 8-bit RGB frame.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Frame {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

/// Differences between two frames of the same size.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Difference {
    differing_pixels: usize,
    total_pixels: usize,
    max_channel_error: u8,
    mean_absolute_error: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Checkpoint {
    name: String,
    emulator_frame: u64,
}

fn parse_ppm(bytes: &[u8]) -> Result<Frame, Box<dyn Error>> {
    let mut fields = Vec::new();
    let mut position = 0;
    while fields.len() < 4 {
        while bytes.get(position).is_some_and(u8::is_ascii_whitespace) {
            position += 1;
        }
        let start = position;
        while bytes
            .get(position)
            .is_some_and(|byte| !byte.is_ascii_whitespace())
        {
            position += 1;
        }
        if start == position {
            return Err("truncated PPM header".into());
        }
        fields.push(std::str::from_utf8(&bytes[start..position])?.to_string());
    }
    position += 1;
    if fields[0] != "P6" || fields[3] != "255" {
        return Err("only binary P6 PPM with maxval 255 is supported".into());
    }
    let width = fields[1].parse::<usize>()?;
    let height = fields[2].parse::<usize>()?;
    let rgb = bytes
        .get(position..)
        .ok_or("PPM has no pixel data")?
        .to_vec();
    if rgb.len() != width * height * 3 {
        return Err(format!(
            "PPM pixel data has {} bytes; {width}x{height} needs {}",
            rgb.len(),
            width * height * 3
        )
        .into());
    }
    Ok(Frame { width, height, rgb })
}

fn difference(reference: &Frame, candidate: &Frame) -> Result<Difference, Box<dyn Error>> {
    if reference.width != candidate.width || reference.height != candidate.height {
        return Err("frames have different sizes".into());
    }
    let total_pixels = reference.width * reference.height;
    let mut differing_pixels = 0;
    let mut max_channel_error = 0_u8;
    let mut channel_sum = 0_u64;
    for (a, b) in reference
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(candidate.rgb.as_chunks::<3>().0.iter())
    {
        let mut pixel_differs = false;
        for (&x, &y) in a.iter().zip(b) {
            let error = x.abs_diff(y);
            pixel_differs |= error != 0;
            max_channel_error = max_channel_error.max(error);
            channel_sum += u64::from(error);
        }
        differing_pixels += usize::from(pixel_differs);
    }
    let channels = (total_pixels * 3).max(1);
    Ok(Difference {
        differing_pixels,
        total_pixels,
        max_channel_error,
        mean_absolute_error: channel_sum as f64 / channels as f64,
    })
}

fn parse_checkpoint(text: &str) -> Result<Checkpoint, Box<dyn Error>> {
    let (name, frame) = text
        .split_once('@')
        .ok_or("checkpoint must be NAME@EMULATOR_FRAME")?;
    if name.is_empty() {
        return Err("checkpoint name is empty".into());
    }
    Ok(Checkpoint {
        name: name.to_string(),
        emulator_frame: frame.parse()?,
    })
}

/// The sample file number for a frame count, or an error when the frame is not on a sample.
fn sample_index(completed_frames: u64, interval: u64) -> Result<u64, Box<dyn Error>> {
    if interval == 0 || completed_frames == 0 || !completed_frames.is_multiple_of(interval) {
        return Err(format!(
            "frame {completed_frames} is not a multiple of the {interval}-frame interval"
        )
        .into());
    }
    Ok(completed_frames / interval - 1)
}

fn frame_path(directory: &Path, index: u64) -> PathBuf {
    directory.join(format!("frame_{index:06}.ppm"))
}

struct Arguments {
    reference: PathBuf,
    candidate: PathBuf,
    interval: u64,
    offset: u64,
    checkpoints: Vec<Checkpoint>,
}

fn parse_arguments(args: &[String]) -> Result<Arguments, Box<dyn Error>> {
    let mut reference = None;
    let mut candidate = None;
    let mut interval = None;
    let mut offset = None;
    let mut checkpoints = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let value = args.get(index + 1).ok_or(USAGE);
        match args[index].as_str() {
            "--reference" => reference = Some(PathBuf::from(value?)),
            "--candidate" => candidate = Some(PathBuf::from(value?)),
            "--interval" => interval = Some(value?.parse::<u64>()?),
            "--offset" => offset = Some(value?.parse::<u64>()?),
            other if other.contains('@') => {
                checkpoints.push(parse_checkpoint(other)?);
                index += 1;
                continue;
            }
            _ => return Err(USAGE.into()),
        }
        index += 2;
    }
    Ok(Arguments {
        reference: reference.ok_or(USAGE)?,
        candidate: candidate.ok_or(USAGE)?,
        interval: interval.ok_or(USAGE)?,
        offset: offset.ok_or(USAGE)?,
        checkpoints,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let arguments = parse_arguments(&args)?;
    if arguments.checkpoints.is_empty() {
        return Err("give at least one NAME@EMULATOR_FRAME checkpoint".into());
    }
    println!(
        "| checkpoint | emulator frame | port frame | mean abs error | differing pixels | max channel error | verdict |"
    );
    println!("|---|---|---|---|---|---|---|");
    for checkpoint in &arguments.checkpoints {
        let port_frame = checkpoint
            .emulator_frame
            .checked_sub(arguments.offset)
            .ok_or_else(|| format!("{} is before the port's start", checkpoint.name))?;
        let reference_index = sample_index(checkpoint.emulator_frame, arguments.interval)?;
        let candidate_index = sample_index(port_frame, arguments.interval)?;
        let reference = parse_ppm(&fs::read(frame_path(
            &arguments.reference,
            reference_index,
        ))?)?;
        let candidate = parse_ppm(&fs::read(frame_path(
            &arguments.candidate,
            candidate_index,
        ))?)?;
        let result = difference(&reference, &candidate)?;
        let verdict = if result.differing_pixels == 0 {
            "match"
        } else {
            "diff"
        };
        println!(
            "| {} | {} | {} | {:.2} | {}/{} | {} | {} |",
            checkpoint.name,
            checkpoint.emulator_frame,
            port_frame,
            result.mean_absolute_error,
            result.differing_pixels,
            result.total_pixels,
            result.max_channel_error,
            verdict
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Frame, difference, parse_arguments, parse_checkpoint, parse_ppm, sample_index};

    fn ppm(width: usize, height: usize, rgb: &[u8]) -> Vec<u8> {
        let mut bytes = format!("P6\n{width} {height}\n255\n").into_bytes();
        bytes.extend_from_slice(rgb);
        bytes
    }

    #[test]
    fn parses_a_binary_ppm_with_pixels() {
        let frame = parse_ppm(&ppm(2, 1, &[1, 2, 3, 4, 5, 6])).expect("valid PPM");

        assert_eq!(
            frame,
            Frame {
                width: 2,
                height: 1,
                rgb: vec![1, 2, 3, 4, 5, 6]
            }
        );
    }

    #[test]
    fn rejects_a_ppm_with_missing_pixels() {
        assert!(parse_ppm(&ppm(2, 2, &[0; 3])).is_err());
    }

    #[test]
    fn identical_frames_have_no_differing_pixels() {
        let frame = Frame {
            width: 1,
            height: 2,
            rgb: vec![9; 6],
        };

        let result = difference(&frame, &frame).expect("same size");

        assert_eq!(result.differing_pixels, 0);
        assert_eq!(result.max_channel_error, 0);
        assert_eq!(result.mean_absolute_error, 0.0);
    }

    #[test]
    fn counts_pixels_not_channels_and_reports_the_largest_error() {
        let reference = Frame {
            width: 2,
            height: 1,
            rgb: vec![0, 0, 0, 10, 10, 10],
        };
        let candidate = Frame {
            width: 2,
            height: 1,
            rgb: vec![0, 3, 0, 10, 10, 14],
        };

        let result = difference(&reference, &candidate).expect("same size");

        assert_eq!(result.differing_pixels, 2);
        assert_eq!(result.total_pixels, 2);
        assert_eq!(result.max_channel_error, 4);
        assert!((result.mean_absolute_error - 7.0 / 6.0).abs() < 1e-9);
    }

    #[test]
    fn mismatched_sizes_are_an_error() {
        let small = Frame {
            width: 1,
            height: 1,
            rgb: vec![0; 3],
        };
        let large = Frame {
            width: 2,
            height: 1,
            rgb: vec![0; 6],
        };

        assert!(difference(&small, &large).is_err());
    }

    #[test]
    fn checkpoint_names_and_frames_parse() {
        let checkpoint = parse_checkpoint("title@850").expect("valid checkpoint");

        assert_eq!(checkpoint.name, "title");
        assert_eq!(checkpoint.emulator_frame, 850);
        assert!(parse_checkpoint("@850").is_err());
        assert!(parse_checkpoint("title").is_err());
    }

    #[test]
    fn sample_index_counts_samples_from_one_interval() {
        assert_eq!(sample_index(50, 50).expect("on a sample"), 0);
        assert_eq!(sample_index(1000, 50).expect("on a sample"), 19);
        assert!(sample_index(55, 50).is_err());
        assert!(sample_index(0, 50).is_err());
    }

    #[test]
    fn arguments_collect_checkpoints_after_the_options() {
        let args: Vec<String> = [
            "--reference",
            "ref",
            "--candidate",
            "cand",
            "--interval",
            "50",
            "--offset",
            "900",
            "title@950",
            "save@1030",
        ]
        .iter()
        .map(|text| (*text).to_string())
        .collect();

        let parsed = parse_arguments(&args).expect("valid arguments");

        assert_eq!(parsed.interval, 50);
        assert_eq!(parsed.offset, 900);
        assert_eq!(parsed.checkpoints.len(), 2);
    }
}
