//! Runs the port headless with a button schedule and writes one JSON line of game state every
//! `--state-every` frames: the same fields, in the same units, as `gba-oracle --state-trace`
//! (`tools/analysis-emulator`). `tools/trace_diff.py` compares the two files frame by frame.
//!
//! Each line is `{"frame", "map", "pos", "hp", "ki", "flags", "screen_hint", "objects"}`. `frame` is
//! the count of completed frames, as the emulator writes it. `map` is `[group, area, selector]`,
//! `pos` whole pixels, `hp` and `ki` the leader record's whole values, `flags` the 64-byte store as
//! hex, `screen_hint` `"field"` on the field screen and `"other"` elsewhere, and `objects` is empty
//! (object decoding is open on both sides).
//!
//! Usage: state-trace [--assets DIR] [--save FILE] [--field-from-payload FILE] --out FILE --frames N
//!                    [--state-every N] [--press FRAME:BUTTON[+BUTTON]] [--hold START:END:BUTTON[+BUTTON]]
//!                    [--route FILE [--route-offset N]]
//!
//! Without `--save` the game starts a New Game, as the emulator does with no save file.
//! `--route` feeds a route file (`tools/routes/*.inputs`, absolute emulator frames from power-on) to the
//! port. Frame `F` of the route is port tick `F - N` (`--route-offset`, default 900, the boot frames the
//! emulator spends before the title), and inputs before the offset are boot-time and dropped. The
//! trace's `frame` is then the port tick, so emulator frame `F` is trace frame `F - N` (`--offset N` in
//! `tools/trace_diff.py`). The route-lockstep workflow is in `docs/re/lockstep.md`.
//! `--field-from-payload` starts on the field from a raw 0x8A8-byte game-state payload (the emulator's
//! state object at IWRAM 0x03001068, a Continue without the title), so a fixture begins at the
//! emulator's first field frame.

use buus_formats::game_state::GameState;
use buus_formats::input::GameButton;
use buus_fury_pc::headless::HeadlessGame;
use buus_fury_pc::state_trace::sample;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

/// The first emulator frame of a route fed to the port: the port's title starts at this frame.
const ROUTE_OFFSET: u64 = 900;

struct Options {
    assets: PathBuf,
    save: Option<PathBuf>,
    field_payload: Option<PathBuf>,
    out: PathBuf,
    frames: u64,
    every: u64,
    inputs: BTreeMap<u64, u16>,
}

fn button_named(name: &str) -> Result<GameButton, Box<dyn Error>> {
    Ok(match name.to_ascii_uppercase().as_str() {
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

fn buttons_mask(text: &str) -> Result<u16, Box<dyn Error>> {
    let mut bits = 0_u16;
    for name in text.split('+') {
        bits |= button_named(name)?.mask();
    }
    Ok(bits)
}

/// Adds a route file's inputs to `inputs`, shifted so that emulator frame `offset` is tick 0. Lines are
/// `FRAME:BUTTON` or `START:END:BUTTON` (frames START..END-1), as in `tools/routes/*.inputs`; `#` starts
/// a comment. Frames before `offset` are boot-time and are dropped.
fn add_route(
    inputs: &mut BTreeMap<u64, u16>,
    text: &str,
    offset: u64,
) -> Result<(), Box<dyn Error>> {
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(':').collect();
        let (start, end, buttons) = match fields.as_slice() {
            [frame, buttons] => {
                let frame = frame.parse::<u64>()?;
                (frame, frame + 1, *buttons)
            }
            [start, end, buttons] => (start.parse::<u64>()?, end.parse::<u64>()?, *buttons),
            _ => {
                return Err(format!(
                    "route line {}: expected FRAME:BUTTON or START:END:BUTTON",
                    index + 1
                )
                .into());
            }
        };
        if start >= end {
            return Err(format!("route line {}: range {start}..{end} is empty", index + 1).into());
        }
        let mask = buttons_mask(buttons)?;
        for frame in start.max(offset)..end {
            *inputs.entry(frame - offset).or_insert(0) |= mask;
        }
    }
    Ok(())
}

fn parse_options(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let mut assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut save = None;
    let mut field_payload = None;
    let mut out = None;
    let mut frames = None;
    let mut every = 1_u64;
    let mut inputs = BTreeMap::new();
    let mut route = None;
    let mut route_offset = ROUTE_OFFSET;
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--assets" => assets = PathBuf::from(value),
            "--save" => save = Some(PathBuf::from(value)),
            "--field-from-payload" => field_payload = Some(PathBuf::from(value)),
            "--out" => out = Some(PathBuf::from(value)),
            "--frames" => frames = Some(value.parse::<u64>()?),
            "--route" => route = Some(PathBuf::from(value)),
            "--route-offset" => route_offset = value.parse::<u64>()?,
            "--state-every" => {
                every = value.parse::<u64>()?;
                if every == 0 {
                    return Err("--state-every must be positive".into());
                }
            }
            "--press" => {
                let (frame, buttons) = value
                    .split_once(':')
                    .ok_or("--press must use FRAME:BUTTON[+BUTTON]")?;
                let frame = frame.parse::<u64>()?;
                *inputs.entry(frame).or_insert(0) |= buttons_mask(buttons)?;
            }
            "--hold" => {
                let mut fields = value.splitn(3, ':');
                let (Some(start), Some(end), Some(buttons)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    return Err("--hold must use START:END:BUTTON[+BUTTON]".into());
                };
                let (start, end) = (start.parse::<u64>()?, end.parse::<u64>()?);
                if start >= end {
                    return Err(format!("--hold range {start}..{end} is empty").into());
                }
                let mask = buttons_mask(buttons)?;
                for frame in start..end {
                    *inputs.entry(frame).or_insert(0) |= mask;
                }
            }
            other => return Err(format!("unknown option {other:?}").into()),
        }
    }
    if let Some(path) = route {
        add_route(&mut inputs, &fs::read_to_string(&path)?, route_offset)?;
    }
    Ok(Options {
        assets,
        save,
        field_payload,
        out: out.ok_or("--out is required")?,
        frames: frames.ok_or("--frames is required")?,
        every,
        inputs,
    })
}

fn run(options: &Options) -> Result<usize, Box<dyn Error>> {
    let save_path = options
        .save
        .clone()
        .unwrap_or_else(|| options.out.with_extension("save.eep"));
    let mut game = HeadlessGame::new(&options.assets, save_path)?;
    if let Some(path) = &options.field_payload {
        let state = GameState::from_payload(&fs::read(path)?)?;
        game.resume_field(state)?;
    }
    let mut text = String::new();
    let mut lines = 0_usize;
    for frame in 0..options.frames {
        game.tick(options.inputs.get(&frame).copied().unwrap_or(0))?;
        let completed = frame + 1;
        if completed % options.every == 0 {
            text.push_str(&serde_json::to_string(&sample(&game, completed)?)?);
            text.push('\n');
            lines += 1;
        }
    }
    fs::write(&options.out, text)?;
    Ok(lines)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let options = parse_options(&args)?;
    let lines = run(&options)?;
    println!("state-trace: {lines} lines in {}", options.out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ROUTE_OFFSET, add_route};
    use buus_formats::input::GameButton;
    use std::collections::BTreeMap;

    #[test]
    fn route_frames_shift_to_port_ticks() {
        let mut inputs = BTreeMap::new();
        let route = "# comment\n\n300:START\n940:START\n800:905:RIGHT\n1000:1003:A+B\n";
        add_route(&mut inputs, route, ROUTE_OFFSET).expect("route parses");
        let right = GameButton::Right.mask();
        let both = GameButton::A.mask() | GameButton::B.mask();
        assert_eq!(inputs.get(&40), Some(&GameButton::Start.mask()));
        assert_eq!(inputs.len(), 5 + 1 + 3);
        assert_eq!(inputs.get(&0), Some(&right));
        assert_eq!(inputs.get(&4), Some(&right));
        assert!(!inputs.contains_key(&5));
        assert_eq!(inputs.get(&100), Some(&both));
        assert_eq!(inputs.get(&102), Some(&both));
    }

    #[test]
    fn bad_route_line_is_an_error() {
        let mut inputs = BTreeMap::new();
        assert!(add_route(&mut inputs, "940:START:A:B\n", ROUTE_OFFSET).is_err());
        assert!(add_route(&mut inputs, "950:940:A\n", ROUTE_OFFSET).is_err());
    }
}
