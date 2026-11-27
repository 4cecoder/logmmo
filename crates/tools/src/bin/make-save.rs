//! Writes an 8 KB EEPROM save image whose slot holds a new-game state placed on a chosen map and
//! position, for starting the analysis emulator (`gba-oracle --save`) somewhere other than the
//! opening. `--saga N` places the slot at saga N's start state instead (`GameState::saga_start`, the
//! map, position and flags of `assets/content/saga-starts.json`); the map and position arguments are
//! then left out. `--leader N` makes character record N the leader (state byte 0, `GameState::set_leader`).
//! `--techniques 7,15,14` replaces the leader's technique list, `--cursor N` sets its selection
//! (`+0x15`), `--ki N` / `--max-ki N` set its Ki (`+0x1A`, `+0x1C`), and `--max-hp N` its HP maximum (`+0x18`).
//! `--flags 115,121` sets those story flags (`GameState::set_flag`) on the placed state.
//!
//! The image is in EEPROM chip order, as an emulator's save file holds it: `eeprom_read_block`
//! (0x08040868) stores the first 16 bits of each 8-byte block at mirror bytes 6-7, so each block of
//! the RAM mirror (the port's save format) is stored reversed.

use buus_formats::combat::CombatTables;
use buus_formats::game_state::{GameState, Position};
use buus_formats::save::{OptionsRecord, SAVE_SIZE, write_options};
use buus_formats::transitions::MapKey;
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let Options {
        args,
        hp,
        max_hp,
        leader,
        techniques,
        cursor,
        ki,
        max_ki,
        saga,
        flags,
        xp,
    } = split_options(std::env::args().skip(1).collect())?;
    let usage = "usage: make-save <assets> <out.sav> <group> <area> <selector> <x> <y> [slot] | make-save <assets> <out.sav> --saga N [slot] [--hp N] [--max-hp N] [--leader N] [--techniques a,b] [--cursor N] [--ki N] [--max-ki N] [--xp N] [--flags a,b]";
    let assets = Path::new(args.first().ok_or(usage)?);
    let tables = CombatTables::from_json(&fs::read(assets.join("content").join("combat.json"))?)?;
    let (mut state, slot) = match saga {
        Some(saga) => {
            if args.len() != 2 && args.len() != 3 {
                return Err(usage.into());
            }
            let slot = match args.get(2) {
                Some(slot) => slot.parse()?,
                None => 0,
            };
            (GameState::saga_start(&tables, saga)?, slot)
        }
        None => {
            if args.len() != 7 && args.len() != 8 {
                return Err(usage.into());
            }
            let mut state = GameState::new_game(&tables)?;
            state.map = MapKey {
                group: args[2].parse()?,
                area_id: args[3].parse()?,
                selector: args[4].parse()?,
            };
            state.position = Position {
                x: args[5].parse()?,
                y: args[6].parse()?,
            };
            let slot = match args.get(7) {
                Some(slot) => slot.parse()?,
                None => 0,
            };
            (state, slot)
        }
    };
    if let Some(leader) = leader {
        state.set_leader(leader)?;
    }
    if let Some(flags) = &flags {
        for &flag in flags {
            state.set_flag(flag)?;
        }
    }
    let needs_record = hp.is_some()
        || max_hp.is_some()
        || techniques.is_some()
        || cursor.is_some()
        || ki.is_some()
        || max_ki.is_some()
        || xp.is_some();
    if needs_record {
        let record = state
            .leader_record_mut()
            .ok_or("the leader record is missing")?;
        let mut stats = record.stats();
        if let Some(hp) = hp {
            stats.hp = hp;
        }
        if let Some(max_hp) = max_hp {
            stats.max_hp = max_hp;
        }
        if let Some(ki) = ki {
            stats.ki = ki;
        }
        if let Some(max_ki) = max_ki {
            stats.max_ki = max_ki;
        }
        if let Some(xp) = xp {
            stats.exp = xp;
        }
        record.set_stats(&stats);
        if let Some(list) = &techniques {
            record.set_techniques(list)?;
        }
        if let Some(cursor) = cursor {
            record.set_technique_cursor(cursor);
        }
    }
    let mut image = vec![0; SAVE_SIZE];
    write_options(&mut image, &OptionsRecord::default())?;
    state.save_point(&mut image, slot, 0, false)?;
    for block in image.as_chunks_mut::<8>().0 {
        block.reverse();
    }
    fs::write(&args[1], image)?;
    Ok(())
}

/// The positional arguments and the record options.
struct Options {
    args: Vec<String>,
    hp: Option<u16>,
    max_hp: Option<u16>,
    leader: Option<u8>,
    techniques: Option<Vec<u8>>,
    cursor: Option<u8>,
    ki: Option<u16>,
    max_ki: Option<u16>,
    saga: Option<u8>,
    flags: Option<Vec<u16>>,
    xp: Option<u32>,
}

/// Removes the `--name VALUE` option pairs from the arguments; the rest are positional.
fn split_options(args: Vec<String>) -> Result<Options, Box<dyn Error>> {
    let mut rest = Vec::with_capacity(args.len());
    let mut options = Options {
        args: Vec::new(),
        hp: None,
        max_hp: None,
        leader: None,
        techniques: None,
        cursor: None,
        ki: None,
        max_ki: None,
        saga: None,
        flags: None,
        xp: None,
    };
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--hp" => options.hp = Some(next_value(&mut iter, "--hp")?.parse()?),
            "--max-hp" => options.max_hp = Some(next_value(&mut iter, "--max-hp")?.parse()?),
            "--leader" => options.leader = Some(next_value(&mut iter, "--leader")?.parse()?),
            "--techniques" => {
                let value = next_value(&mut iter, "--techniques")?;
                let list = value
                    .split(',')
                    .filter(|item| !item.is_empty())
                    .map(str::parse::<u8>)
                    .collect::<Result<Vec<u8>, _>>()?;
                options.techniques = Some(list);
            }
            "--cursor" => options.cursor = Some(next_value(&mut iter, "--cursor")?.parse()?),
            "--ki" => options.ki = Some(next_value(&mut iter, "--ki")?.parse()?),
            "--max-ki" => options.max_ki = Some(next_value(&mut iter, "--max-ki")?.parse()?),
            "--saga" => options.saga = Some(next_value(&mut iter, "--saga")?.parse()?),
            "--flags" => {
                let value = next_value(&mut iter, "--flags")?;
                let list = value
                    .split(',')
                    .filter(|item| !item.is_empty())
                    .map(str::parse::<u16>)
                    .collect::<Result<Vec<u16>, _>>()?;
                options.flags = Some(list);
            }
            "--xp" => options.xp = Some(next_value(&mut iter, "--xp")?.parse()?),
            _ => rest.push(arg),
        }
    }
    options.args = rest;
    Ok(options)
}

/// The value after an option flag.
fn next_value(
    iter: &mut impl Iterator<Item = String>,
    flag: &str,
) -> Result<String, Box<dyn Error>> {
    iter.next()
        .ok_or_else(|| format!("{flag} needs a value").into())
}
