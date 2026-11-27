//! Extracts the script packages.
//!
//! `script_run` (0x08004098) takes `table[id]`, a package whose first word points at the block
//! it executes. A block starts with a u16, a type byte at +2, and a byte at +3. Type 0 is raw
//! bytecode at +3, run by `bytecode_run` (0x08004038); type 4 is a packed stream at +4 that
//! unpacks into a 0x800-byte buffer. Type 3 blocks hold UTF-16 text at +4. Types 5, 6, and 7 are
//! not identified; they are kept raw, with a trial stream decode recorded.
//!
//! Raw blocks have no stored length, so each block runs to the next block start that any package
//! references (or 0x800 bytes at most).

use buus_formats::resource::decode_packed_stream;
use buus_formats::rom::Rom;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::Path;

const SCRIPT_TABLE: u32 = 0x0879_B704;
const ROM_BASE: u32 = 0x0800_0000;
const MAX_BLOCK: u32 = 0x800;
const PACKAGE_WORDS: u32 = 8;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: extract-scripts <rom.gba> <output-dir>".into());
    }
    let rom = Rom::load(Path::new(&args[0]))?;
    let out = Path::new(&args[1]);
    fs::create_dir_all(out.join("blocks"))?;
    let end = ROM_BASE + u32::try_from(rom.bytes.len())?;
    let is_rom = |value: u32| (ROM_BASE..end).contains(&value);
    let word = |address: u32| -> Option<u32> {
        let offset = usize::try_from(address.checked_sub(ROM_BASE)?).ok()?;
        rom.bytes
            .get(offset..)?
            .first_chunk::<4>()
            .map(|bytes| u32::from_le_bytes(*bytes))
    };

    let mut packages = Vec::new();
    while let Some(holder) = word(SCRIPT_TABLE + 4 * u32::try_from(packages.len())?) {
        if !is_rom(holder) {
            break;
        }
        let words: Vec<u32> = (0..PACKAGE_WORDS)
            .map_while(|index| word(holder + 4 * index))
            .collect();
        packages.push((holder, words));
    }
    let starts: BTreeSet<u32> = packages
        .iter()
        .flat_map(|(_, words)| words.iter().copied().filter(|value| is_rom(*value)))
        .collect();

    let mut records = Vec::new();
    let mut by_type = std::collections::BTreeMap::<u8, (usize, usize)>::new();
    for (id, (holder, words)) in packages.iter().enumerate() {
        let Some(&block) = words.first().filter(|value| is_rom(**value)) else {
            records.push(json!({"id": id, "package": format!("{holder:#010x}"), "error": "first word is not a ROM pointer"}));
            continue;
        };
        let next = starts
            .range(block + 1..)
            .next()
            .copied()
            .unwrap_or(block + MAX_BLOCK);
        let length = (next - block).min(MAX_BLOCK);
        let offset = usize::try_from(block - ROM_BASE)?;
        let bytes = rom
            .bytes
            .get(offset..offset + usize::try_from(length)?)
            .ok_or("block runs past the ROM")?;
        let kind = bytes
            .get(2)
            .copied()
            .ok_or("block shorter than its header")?;
        let header = hex(bytes.get(..4).unwrap_or(bytes));

        let (file, decoded, note) = match kind {
            0 => {
                let name = format!("blocks/{id:03}_bytecode.bin");
                fs::write(out.join(&name), bytes.get(3..).unwrap_or_default())?;
                (
                    name,
                    true,
                    "raw bytecode from +3; length runs to the next block".to_owned(),
                )
            }
            3 => {
                let units: Vec<u16> = bytes
                    .get(4..)
                    .unwrap_or_default()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .take_while(|unit| *unit != 0)
                    .collect();
                let name = format!("blocks/{id:03}_text.txt");
                fs::write(out.join(&name), String::from_utf16_lossy(&units))?;
                (name, true, "UTF-16 text from +4".to_owned())
            }
            _ => {
                let stream = rom.bytes.get(offset + 4..).unwrap_or_default();
                match decode_packed_stream(stream, MAX_BLOCK as usize) {
                    Ok(code) => {
                        let name = format!("blocks/{id:03}_type{kind}_unpacked.bin");
                        fs::write(out.join(&name), &code)?;
                        (
                            name,
                            true,
                            format!("packed stream from +4, {} bytes", code.len()),
                        )
                    }
                    Err(error) => {
                        let name = format!("blocks/{id:03}_type{kind}_raw.bin");
                        fs::write(out.join(&name), bytes)?;
                        (
                            name,
                            false,
                            format!("kept raw; stream decode failed: {error}"),
                        )
                    }
                }
            }
        };
        let entry = by_type.entry(kind).or_default();
        entry.0 += 1;
        entry.1 += usize::from(decoded);
        records.push(json!({
            "id": id,
            "package": format!("{holder:#010x}"),
            "package_words": words.iter().map(|value| format!("{value:#010x}")).collect::<Vec<_>>(),
            "block": format!("{block:#010x}"),
            "header": header,
            "type": kind,
            "file": file,
            "decoded": decoded,
            "note": note,
        }));
    }

    let summary: Value = by_type
        .iter()
        .map(|(kind, (count, decoded))| {
            (
                kind.to_string(),
                json!({"blocks": count, "decoded": decoded}),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); extracted by extract-scripts",
        "table": format!("{SCRIPT_TABLE:#010x}"),
        "types": summary,
        "packages": records,
    });
    fs::write(
        out.join("scripts.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;
    println!(
        "{} packages; by type (blocks, decoded): {:?}",
        packages.len(),
        by_type
    );
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
