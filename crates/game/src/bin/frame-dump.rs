//! Runs the port headless with the same button schedule as the emulator replay and writes PPM frames
//! named like `gba-oracle --sample` output (`frame_NNNNNN.ppm`, numbered by sample, taken after
//! every `--sample` completed frames). Also writes `screens.txt`, one line per screen change.
//!
//! Usage: frame-dump [--assets DIR] --out DIR --frames N [--sample K] [--press F:BTN[+BTN] ...]

use buus_formats::input::GameButton;
use buus_fury_pc::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use buus_fury_pc::headless::HeadlessGame;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn button_named(name: &str) -> Result<GameButton, Box<dyn Error>> {
    Ok(match name {
        "A" => GameButton::A,
        "B" => GameButton::B,
        "SELECT" => GameButton::Select,
        "START" => GameButton::Start,
        "RIGHT" => GameButton::Right,
        "LEFT" => GameButton::Left,
        "UP" => GameButton::Up,
        "DOWN" => GameButton::Down,
        "R" => GameButton::R,
        "L" => GameButton::L,
        other => return Err(format!("unknown GBA button {other:?}").into()),
    })
}

/// Parses `FRAME:BUTTON[+BUTTON]` into the frame and the button bits. The bits are active high;
/// the emulator inverts its key register (`0x03ff ^ pressed`), so both sides see the same presses.
fn parse_press(text: &str) -> Result<(u64, u16), Box<dyn Error>> {
    let (frame, buttons) = text
        .split_once(':')
        .ok_or("--press must use FRAME:BUTTON[+BUTTON]")?;
    let frame = frame.parse::<u64>()?;
    let mut bits = 0_u16;
    for name in buttons.split('+') {
        bits |= button_named(name)?.mask();
    }
    Ok((frame, bits))
}

fn write_ppm(path: &Path, rgba: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut ppm = format!("P6\n{FRAME_WIDTH} {FRAME_HEIGHT}\n255\n").into_bytes();
    for pixel in rgba.as_chunks::<4>().0 {
        ppm.extend_from_slice(&pixel[..3]);
    }
    fs::write(path, ppm)?;
    Ok(())
}

struct Options {
    assets: PathBuf,
    out: PathBuf,
    frames: u64,
    sample: u64,
    presses: BTreeMap<u64, u16>,
}

fn parse_args(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let usage = "usage: frame-dump [--assets DIR] --out DIR --frames N [--sample K] [--press F:BTN[+BTN] ...]";
    let mut assets = PathBuf::from("assets");
    let mut out = None;
    let mut frames = None;
    let mut sample = 1_u64;
    let mut presses = BTreeMap::new();
    let mut index = 0;
    while index < args.len() {
        let value = || args.get(index + 1).map(String::as_str).ok_or(usage);
        match args[index].as_str() {
            "--assets" => assets = PathBuf::from(value()?),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--frames" => frames = Some(value()?.parse::<u64>()?),
            "--sample" => sample = value()?.parse::<u64>()?,
            "--press" => {
                let (frame, bits) = parse_press(value()?)?;
                *presses.entry(frame).or_insert(0) |= bits;
            }
            _ => return Err(usage.into()),
        }
        index += 2;
    }
    let out = out.ok_or(usage)?;
    let frames = frames.ok_or(usage)?;
    if sample == 0 {
        return Err("--sample must be at least 1".into());
    }
    Ok(Options {
        assets,
        out,
        frames,
        sample,
        presses,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let options = parse_args(&args)?;
    let frames_dir = options.out.join("frames");
    fs::create_dir_all(&frames_dir)?;
    let mut game = HeadlessGame::new(&options.assets, options.out.join("save.eep"))?;
    let mut screens = fs::File::create(options.out.join("screens.txt"))?;
    let mut last_screen = game.screen();
    writeln!(screens, "0 {last_screen:?}")?;
    let mut sampled = 0_u64;
    for frame_index in 0..options.frames {
        let bits = options.presses.get(&frame_index).copied().unwrap_or(0);
        game.tick(bits)?;
        if game.screen() != last_screen {
            last_screen = game.screen();
            writeln!(screens, "{} {last_screen:?}", frame_index + 1)?;
        }
        let completed = frame_index + 1;
        if completed % options.sample == 0 {
            let path = frames_dir.join(format!("frame_{sampled:06}.ppm"));
            write_ppm(&path, &game.rgba()?)?;
            sampled += 1;
        }
    }
    Ok(())
}
