use buus_formats::gba_render::{TextBackgroundRegisters, TextDisplayRegisters, compose_gba_frame};
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let require_exact = matches!(args.as_slice(), [_, _, flag] if flag == "--require-exact");
    let (capture_path, output_path) = match args.as_slice() {
        [capture_path, output_path] => (capture_path, output_path),
        [capture_path, output_path, flag] if flag == "--require-exact" => {
            (capture_path, output_path)
        }
        _ => {
            return Err(
                "usage: compare-gba-capture <capture-directory> <output.ppm> [--require-exact]"
                    .into(),
            );
        }
    };
    let capture_dir = Path::new(capture_path);
    let capture_text = fs::read_to_string(capture_dir.join("capture.txt"))?;
    let display_control = parse_hex_line(&capture_text, "dispcnt")? as u16;
    let bg_controls = parse_array_line(&capture_text, "bgcnt")?;
    let horizontal_offsets = parse_array_line(&capture_text, "bg_hofs")?;
    let vertical_offsets = parse_array_line(&capture_text, "bg_vofs")?;
    let backgrounds = std::array::from_fn(|index| TextBackgroundRegisters {
        control: bg_controls[index] as u16,
        horizontal_offset: horizontal_offsets[index] as u16,
        vertical_offset: vertical_offsets[index] as u16,
    });
    let vram = fs::read(capture_dir.join("vram.bin"))?;
    let palette = fs::read(capture_dir.join("palette.bin"))?;
    let oam = fs::read(capture_dir.join("oam.bin"))?;
    let rendered = compose_gba_frame(
        &vram,
        &palette,
        &oam,
        TextDisplayRegisters {
            display_control,
            backgrounds,
        },
    )?;
    let original = read_ppm(&capture_dir.join("frame.ppm"))?;
    if rendered.len() / 4 != original.len() / 3 {
        return Err("reference frame and native compositor have different dimensions".into());
    }
    let (difference_sum, differing_channels, maximum_difference) =
        compare_channels(&rendered, &original)?;
    write_ppm(Path::new(output_path), &rendered)?;
    let channel_count = original.len();
    println!(
        "mean_absolute_channel_error={:.4}",
        difference_sum as f64 / channel_count as f64
    );
    println!(
        "different_channels={differing_channels}/{channel_count} max_channel_error={maximum_difference}"
    );
    println!("native_frame={}", Path::new(output_path).display());
    if require_exact && differing_channels != 0 {
        return Err(format!("native compositor differs in {differing_channels} channels (max error {maximum_difference})").into());
    }
    Ok(())
}

fn compare_channels(native: &[u8], reference: &[u8]) -> Result<(u64, usize, u8), Box<dyn Error>> {
    if !native.len().is_multiple_of(4)
        || !reference.len().is_multiple_of(3)
        || native.len() / 4 != reference.len() / 3
    {
        return Err("reference frame and native compositor have different dimensions".into());
    }
    let mut difference_sum = 0u64;
    let mut differing_channels = 0usize;
    let mut maximum_difference = 0u8;
    for (native, reference) in native
        .as_chunks::<4>()
        .0
        .iter()
        .zip(reference.as_chunks::<3>().0.iter())
    {
        for channel in 0..3 {
            let difference = native[channel].abs_diff(reference[channel]);
            difference_sum += u64::from(difference);
            differing_channels += usize::from(difference != 0);
            maximum_difference = maximum_difference.max(difference);
        }
    }
    Ok((difference_sum, differing_channels, maximum_difference))
}

fn parse_hex_line(text: &str, key: &str) -> Result<u32, Box<dyn Error>> {
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .ok_or_else(|| format!("capture is missing {key}"))?;
    Ok(u32::from_str_radix(value.trim_start_matches("0x"), 16)?)
}

fn parse_array_line(text: &str, key: &str) -> Result<[u32; 4], Box<dyn Error>> {
    let line = text
        .lines()
        .find(|line| line.starts_with(&format!("{key}=")))
        .ok_or_else(|| format!("capture is missing {key}"))?;
    let value = line
        .split_once('=')
        .map(|(_, value)| value.trim())
        .ok_or_else(|| format!("capture line {key} is malformed"))?;
    let contents = if value == "[" {
        let line_index = text
            .lines()
            .position(|entry| entry == line)
            .ok_or_else(|| format!("capture line {key} is missing"))?;
        text.lines()
            .skip(line_index + 1)
            .take_while(|entry| !entry.trim_start().starts_with(']'))
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        value
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string()
    };
    let values = contents
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            if let Some(hex) = entry.strip_prefix("0x") {
                u32::from_str_radix(hex, 16)
            } else {
                entry.parse()
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    values
        .try_into()
        .map_err(|values: Vec<u32>| format!("{key} has {} values; expected 4", values.len()).into())
}

fn read_ppm(path: &Path) -> Result<Vec<u8>, Box<dyn Error>> {
    let data = fs::read(path)?;
    let mut position = 0;
    if next_token(&data, &mut position)? != b"P6" {
        return Err("reference frame must be a binary P6 PPM".into());
    }
    let width = parse_decimal(next_token(&data, &mut position)?)?;
    let height = parse_decimal(next_token(&data, &mut position)?)?;
    if parse_decimal(next_token(&data, &mut position)?)? != 255 {
        return Err("reference PPM must use 8-bit channels".into());
    }
    if !data.get(position).is_some_and(u8::is_ascii_whitespace) {
        return Err("reference PPM header has no pixel separator".into());
    }
    position += 1;
    let pixels = data[position..].to_vec();
    if pixels.len() != width * height * 3 {
        return Err("reference PPM pixel data has the wrong size".into());
    }
    Ok(pixels)
}

fn next_token<'a>(data: &'a [u8], position: &mut usize) -> Result<&'a [u8], Box<dyn Error>> {
    while data.get(*position).is_some_and(u8::is_ascii_whitespace) {
        *position += 1;
    }
    let start = *position;
    while data
        .get(*position)
        .is_some_and(|byte| !byte.is_ascii_whitespace())
    {
        *position += 1;
    }
    if start == *position {
        return Err("reference PPM header is truncated".into());
    }
    Ok(&data[start..*position])
}

fn parse_decimal(value: &[u8]) -> Result<usize, Box<dyn Error>> {
    Ok(std::str::from_utf8(value)?.parse()?)
}

fn write_ppm(path: &Path, rgba: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut output = format!("P6\n{} {}\n255\n", 240, 160).into_bytes();
    output.reserve(240 * 160 * 3);
    for pixel in rgba.as_chunks::<4>().0 {
        output.extend_from_slice(&pixel[..3]);
    }
    fs::write(path, output)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::compare_channels;

    #[test]
    fn reports_exact_channel_parity() {
        assert_eq!(
            compare_channels(&[10, 20, 30, 255], &[10, 20, 30]).unwrap(),
            (0, 0, 0)
        );
    }

    #[test]
    fn reports_channel_error_for_parity_gate() {
        assert_eq!(
            compare_channels(&[10, 22, 34, 255], &[10, 20, 30]).unwrap(),
            (6, 2, 4)
        );
    }
}
