//! Extracts the dialogue pools to `dialogue.json` and `dialogue.txt`.
//!
//! The pools are the seven packed resources listed in the pointer table at ROM 0x087B5B64 (the
//! first is 0x0879BF2C, 65,348 output bytes). See `buus_formats::dialogue_text` and
//! `docs/re/dialogue.md`.

use buus_formats::dialogue_text::{decode_pool, split_entries};
use buus_formats::rom::Rom;
use serde_json::json;
use std::error::Error;
use std::fmt::Write;
use std::fs;
use std::path::Path;

const POOL_TABLE: usize = 0x087B_5B64;
const POOL_COUNT: usize = 7;
const ROM_BASE: usize = 0x0800_0000;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: extract-dialogue <rom.gba> <output-dir>".into());
    }
    let rom = Rom::load(Path::new(&args[0]))?;
    let out = Path::new(&args[1]);
    fs::create_dir_all(out)?;

    let mut pools = Vec::with_capacity(POOL_COUNT);
    let mut lines = String::new();
    let mut total = 0;
    for pool_index in 0..POOL_COUNT {
        let slot = POOL_TABLE - ROM_BASE + pool_index * 4;
        let word = rom
            .bytes
            .get(slot..slot + 4)
            .ok_or("the dialogue pool table is past the ROM")?;
        let address = u32::from_le_bytes([word[0], word[1], word[2], word[3]]) as usize;
        let descriptor = address
            .checked_sub(ROM_BASE)
            .and_then(|offset| rom.bytes.get(offset..))
            .ok_or_else(|| format!("pool {pool_index} at {address:#010x} is not in the ROM"))?;
        let pool = decode_pool(descriptor)?;
        let entries = split_entries(&pool);
        let records: Vec<_> = entries
            .iter()
            .map(|entry| {
                json!({
                    "id": entry.id,
                    "pool_offset": entry.pool_offset,
                    "text": entry.text(),
                })
            })
            .collect();
        for entry in &entries {
            writeln!(lines, "[{pool_index}:{:03}] {}", entry.id, entry.text())?;
        }
        total += entries.len();
        pools.push(json!({
            "index": pool_index,
            "descriptor": format!("{address:#010x}"),
            "pool_bytes": pool.len(),
            "count": entries.len(),
            "entries": records,
        }));
    }
    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); extracted by extract-dialogue",
        "pool_table": format!("{POOL_TABLE:#010x}"),
        "entry_separator": "0x0B (inferred; pool 6 has none, so entries there are whole runs)",
        "count": total,
        "pools": pools,
    });
    fs::write(
        out.join("dialogue.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;
    fs::write(out.join("dialogue.txt"), lines)?;
    println!("{total} dialogue entries from {POOL_COUNT} pools");
    Ok(())
}
