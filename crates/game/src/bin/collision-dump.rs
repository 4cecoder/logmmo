//! Writes the port's composed collision bitmap for one area, as the field has it after the area is
//! entered: the asset's `resource_a`, the enter script's layer rectangles, and the construction
//! footprints of the parameter objects. Pair the file with an emulator snapshot through
//! `tools/collision_diff.py` (see `docs/re/lockstep.md`, "Collision differ").
//!
//! Usage: collision-dump [--assets DIR] --map GROUP AREA SELECTOR --position X Y --out FILE

use buus_formats::combat::CombatTables;
use buus_formats::game_state::GameState;
use buus_fury_pc::headless::HeadlessGame;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

const USAGE: &str = "usage: collision-dump [--assets DIR] [--saga N] --map GROUP AREA SELECTOR --position X Y --out FILE";

struct Options {
    assets: PathBuf,
    saga: Option<u8>,
    map: (u8, u8, u8),
    position: (i32, i32),
    out: PathBuf,
}

fn parse_args(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let mut assets = PathBuf::from("assets");
    let mut saga = None;
    let mut map = None;
    let mut position = None;
    let mut out = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--assets" => assets = PathBuf::from(next_value(&mut rest, flag)?),
            "--saga" => saga = Some(next_value(&mut rest, flag)?.parse::<u8>()?),
            "--map" => {
                let group = next_value(&mut rest, flag)?.parse::<u8>()?;
                let area = next_value(&mut rest, flag)?.parse::<u8>()?;
                let selector = next_value(&mut rest, flag)?.parse::<u8>()?;
                map = Some((group, area, selector));
            }
            "--position" => {
                let x = next_value(&mut rest, flag)?.parse::<i32>()?;
                let y = next_value(&mut rest, flag)?.parse::<i32>()?;
                position = Some((x, y));
            }
            "--out" => out = Some(PathBuf::from(next_value(&mut rest, flag)?)),
            other => return Err(format!("unknown argument {other:?}\n{USAGE}").into()),
        }
    }
    let (Some(map), Some(position), Some(out)) = (map, position, out) else {
        return Err(USAGE.into());
    };
    Ok(Options {
        assets,
        saga,
        map,
        position,
        out,
    })
}

fn next_value<'a>(
    rest: &mut impl Iterator<Item = &'a String>,
    flag: &str,
) -> Result<&'a str, Box<dyn Error>> {
    rest.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value\n{USAGE}").into())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = parse_args(&args)?;
    let combat = CombatTables::from_json(&fs::read(
        options.assets.join("content").join("combat.json"),
    )?)?;
    let save = options.out.with_extension("eep");
    let mut game = HeadlessGame::new(&options.assets, save)?;
    let state = match options.saga {
        Some(saga) => GameState::saga_start(&combat, saga)?,
        None => GameState::new_game(&combat)?,
    };
    game.resume_field(state)?;
    let (group, area, selector) = options.map;
    game.field_mut()
        .script_warp(group, area, selector, options.position)?;
    fs::write(&options.out, game.field().collision_bitmap())?;
    Ok(())
}
