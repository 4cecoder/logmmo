use buus_fury_pc::captured_gameplay::CapturedGameplay;
use buus_fury_pc::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use buus_fury_pc::input::{GameButton, GameInput};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (
        capture_path,
        output_path,
        actor_slot,
        rom_path,
        bundle_path,
        reference_path,
        wait_frames,
        held_button,
        held_frames,
        require_exact,
    ) = parse_args(&args)?;
    let mut scene = CapturedGameplay::load_with_content(
        &capture_path,
        actor_slot,
        rom_path.as_deref(),
        bundle_path.as_deref(),
    )?;
    let mut rgba = Vec::new();
    for _ in 0..wait_frames {
        rgba = scene.tick(&GameInput::default())?;
    }
    let held_input = held_button.map_or_else(GameInput::default, |button| {
        GameInput::from_current_bits(button.mask())
    });
    for _ in 0..held_frames {
        rgba = scene.tick(&held_input)?;
    }
    if rgba.is_empty() {
        rgba = scene.tick(&GameInput::default())?;
    }
    let ppm = encode_ppm(&rgba)?;
    fs::write(&output_path, &ppm)?;
    println!("native_frame={}", output_path.display());
    println!(
        "actor_position_raw=({}, {})",
        scene.position.x, scene.position.y
    );

    let reference_path = reference_path.unwrap_or_else(|| capture_path.join("frame.ppm"));
    let reference = read_ppm(&reference_path)?;
    let native_pixels = read_ppm_bytes(&ppm)?;
    let (differing_channels, max_error) = compare_rgb(&native_pixels, &reference)?;
    println!(
        "different_channels={differing_channels}/{} max_channel_error={max_error}",
        reference.len()
    );
    if require_exact && differing_channels != 0 {
        return Err(format!(
            "native captured-gameplay frame differs from oracle in {differing_channels} channels"
        )
        .into());
    }
    Ok(())
}

type ParsedArgs = (
    PathBuf,
    PathBuf,
    usize,
    Option<PathBuf>,
    Option<PathBuf>,
    Option<PathBuf>,
    usize,
    Option<GameButton>,
    usize,
    bool,
);

fn parse_args(args: &[String]) -> Result<ParsedArgs, Box<dyn Error>> {
    if args.len() < 2 {
        return Err(usage().into());
    }
    let capture_path = PathBuf::from(&args[0]);
    let output_path = PathBuf::from(&args[1]);
    let mut actor_slot = 11;
    let mut rom_path = None;
    let mut bundle_path = None;
    let mut reference_path = None;
    let mut wait_frames = 0;
    let mut held_button = None;
    let mut held_frames = 0;
    let mut require_exact = false;
    let mut index = 2;
    while index < args.len() {
        match args[index].as_str() {
            "--actor-slot" => {
                index += 1;
                actor_slot = args
                    .get(index)
                    .ok_or("--actor-slot requires a value")?
                    .parse()?;
            }
            "--rom" => {
                index += 1;
                rom_path = Some(PathBuf::from(
                    args.get(index).ok_or("--rom requires a path")?,
                ));
            }
            "--content-bundle" => {
                index += 1;
                bundle_path = Some(PathBuf::from(
                    args.get(index)
                        .ok_or("--content-bundle requires a directory")?,
                ));
            }
            "--reference" => {
                index += 1;
                reference_path = Some(PathBuf::from(
                    args.get(index).ok_or("--reference requires a PPM path")?,
                ));
            }
            "--wait" => {
                index += 1;
                wait_frames = args
                    .get(index)
                    .ok_or("--wait requires a frame count")?
                    .parse()?;
            }
            "--hold" => {
                index += 1;
                held_button = Some(parse_button(
                    args.get(index).ok_or("--hold requires a button")?,
                )?);
            }
            "--frames" => {
                index += 1;
                held_frames = args
                    .get(index)
                    .ok_or("--frames requires a count")?
                    .parse()?;
            }
            "--require-exact" => require_exact = true,
            _ => return Err(usage().into()),
        }
        index += 1;
    }
    if held_frames > 0 && held_button.is_none() {
        return Err("--frames requires --hold BUTTON".into());
    }
    Ok((
        capture_path,
        output_path,
        actor_slot,
        rom_path,
        bundle_path,
        reference_path,
        wait_frames,
        held_button,
        held_frames,
        require_exact,
    ))
}

fn parse_button(name: &str) -> Result<GameButton, Box<dyn Error>> {
    match name.to_ascii_uppercase().as_str() {
        "UP" => Ok(GameButton::Up),
        "DOWN" => Ok(GameButton::Down),
        "LEFT" => Ok(GameButton::Left),
        "RIGHT" => Ok(GameButton::Right),
        "A" => Ok(GameButton::A),
        "B" => Ok(GameButton::B),
        "SELECT" => Ok(GameButton::Select),
        "START" => Ok(GameButton::Start),
        "L" => Ok(GameButton::L),
        "R" => Ok(GameButton::R),
        _ => Err(format!("unknown GBA button {name:?}").into()),
    }
}

fn usage() -> &'static str {
    "usage: verify-captured-gameplay <capture-dir> <output.ppm> [--actor-slot N] [--rom ROM] [--content-bundle DIR] [--reference FRAME.ppm] [--wait FRAMES] [--hold BUTTON --frames FRAMES] [--require-exact]"
}

fn encode_ppm(rgba: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let pixel_count = FRAME_WIDTH * FRAME_HEIGHT;
    if rgba.len() != pixel_count * 4 {
        return Err(format!(
            "native frame has {} bytes; expected {} RGBA pixels",
            rgba.len(),
            pixel_count
        )
        .into());
    }
    let mut ppm = format!("P6\n{FRAME_WIDTH} {FRAME_HEIGHT}\n255\n").into_bytes();
    for pixel in rgba.as_chunks::<4>().0 {
        ppm.extend_from_slice(&pixel[..3]);
    }
    Ok(ppm)
}

fn read_ppm(path: &Path) -> Result<Vec<u8>, Box<dyn Error>> {
    read_ppm_bytes(&fs::read(path)?)
}

fn read_ppm_bytes(data: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut position = 0;
    if next_token(data, &mut position)? != b"P6" {
        return Err("reference frame must be a binary P6 PPM".into());
    }
    let width = parse_decimal(next_token(data, &mut position)?)?;
    let height = parse_decimal(next_token(data, &mut position)?)?;
    if (width, height) != (FRAME_WIDTH, FRAME_HEIGHT) {
        return Err(format!(
            "reference frame is {width}x{height}; expected {FRAME_WIDTH}x{FRAME_HEIGHT}"
        )
        .into());
    }
    if parse_decimal(next_token(data, &mut position)?)? != 255 {
        return Err("reference PPM must use 8-bit channels".into());
    }
    if !data
        .get(position)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        return Err("reference PPM header has no pixel separator".into());
    }
    position += 1;
    let pixels = data
        .get(position..)
        .ok_or("reference PPM has no pixel data")?;
    if pixels.len() != width * height * 3 {
        return Err("reference PPM pixel data has the wrong size".into());
    }
    Ok(pixels.to_vec())
}

fn next_token<'a>(data: &'a [u8], position: &mut usize) -> Result<&'a [u8], Box<dyn Error>> {
    while data
        .get(*position)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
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

fn parse_decimal(token: &[u8]) -> Result<usize, Box<dyn Error>> {
    Ok(std::str::from_utf8(token)?.parse()?)
}

fn compare_rgb(native: &[u8], reference: &[u8]) -> Result<(usize, u8), Box<dyn Error>> {
    if native.len() != reference.len() || !native.len().is_multiple_of(3) {
        return Err("native and reference PPM pixel counts differ".into());
    }
    let mut differing_channels = 0;
    let mut max_error = 0;
    for (native, reference) in native.iter().zip(reference) {
        let error = native.abs_diff(*reference);
        differing_channels += usize::from(error != 0);
        max_error = max_error.max(error);
    }
    Ok((differing_channels, max_error))
}

#[cfg(test)]
mod tests {
    use super::{compare_rgb, encode_ppm, parse_args, parse_button, read_ppm_bytes};
    use buus_fury_pc::gba::{FRAME_HEIGHT, FRAME_WIDTH};
    use buus_fury_pc::input::GameButton;

    #[test]
    fn ppm_round_trip_preserves_native_rgb_channels() {
        let mut rgba = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
        rgba[..4].copy_from_slice(&[12, 34, 56, 0]);
        let ppm = encode_ppm(&rgba).unwrap();
        let pixels = read_ppm_bytes(&ppm).unwrap();
        assert_eq!(&pixels[..3], &[12, 34, 56]);
        assert_eq!(pixels.len(), FRAME_WIDTH * FRAME_HEIGHT * 3);
    }

    #[test]
    fn reports_channel_errors_against_the_capture() {
        assert_eq!(compare_rgb(&[1, 2, 3], &[1, 4, 3]).unwrap(), (1, 2));
    }

    #[test]
    fn parses_case_insensitive_buttons_for_oracle_replays() {
        assert_eq!(parse_button("up").unwrap(), GameButton::Up);
        assert_eq!(parse_button("RIGHT").unwrap(), GameButton::Right);
        assert!(parse_button("JUMP").is_err());
    }

    #[test]
    fn requires_a_button_when_replaying_held_frames() {
        let args = vec![
            "capture".into(),
            "frame.ppm".into(),
            "--frames".into(),
            "3".into(),
        ];
        assert!(parse_args(&args).is_err());
    }
}
