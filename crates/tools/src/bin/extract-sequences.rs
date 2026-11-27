//! Extracts the sequence (cutscene) packages to `sequences.json`.
//!
//! A package is one entry of the pointer table at ROM 0x0879B704 (522 entries, ending where the
//! dialogue pool 0 descriptor begins at 0x0879BF2C). Script accessors 181-184 take a package index
//! and start it through `0x08012588`, which walks the package as a base table: entry `i` is the
//! address of a record (or a small control word), and a record's first u16 is the index of the
//! next entry. See `docs/re/dialogue.md` (Sequences) for the record layouts and the evidence.
//!
//! A record's bytes run to the next record address of the same package when there is one. The last
//! record of a package runs to its first top-level `end` opcode (inferred, bytecode kinds only).
//! Kind 4 streams are compressed and have no stored length. A stream that is followed by another
//! record ends where that record starts; the last record of a package is read as a ROM window and
//! its decoder stops at the stream's end marker.

use buus_formats::dialogue_text::{LineRef, decode_pool, line_units};
use buus_formats::resource::decode_packed_stream;
use buus_formats::rom::Rom;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;
use std::path::Path;

const ROM_BASE: usize = 0x0800_0000;
const PACKAGE_TABLE: usize = 0x0879_B704;
/// The table ends where the dialogue pool 0 descriptor starts (0x0879BF2C), so it has 522 entries.
const PACKAGE_COUNT: usize = (0x0879_BF2C - 0x0879_B704) / 4;
const POOL_TABLE: usize = 0x087B_5B64;
const POOL_COUNT: usize = 7;
/// Largest record kind the runner dispatches: the handler table at `0x080728A0` has eight entries.
/// A word that points at a byte above this is data, not a record (`docs/re/dialogue.md`).
const MAX_RECORD_KIND: u8 = 7;
/// Largest index a record chain may use. Real packages stay far below this.
const MAX_INDEX: u16 = 4095;
/// Bytes read for a kind-5 or kind-7 record (inferred: the runner reads +0 to +7 for these kinds).
const FIXED_RECORD_BYTES: usize = 8;
/// Longest bytecode scan for an end opcode.
const MAX_PROGRAM_BYTES: usize = 4096;
/// Output size of a kind-4 packed stream, the same 0x800-byte buffer the type-4 blocks unpack into.
const PACKED_OUTPUT_BYTES: usize = 0x800;

/// Package indexes that start a sequence, with how they are started. The accessor entries come from
/// a constant-push scan of the decoded script blocks (`assets/scripts`, linear decode, the operand
/// immediately before accessors 181 and 183); package 4 is the fixed start at 0x08005C64.
const ENTRY_POINTS: [(usize, &str); 6] = [
    (4, "fixed start 0x08005C64"),
    (19, "accessor 181, block 515"),
    (37, "accessor 181, block 101"),
    (495, "accessor 181, block 262"),
    (514, "accessor 181, block 513"),
    (516, "accessor 183, blocks 17, 38, 152, 314"),
];

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: extract-sequences <rom.gba> <output-file.json>".into());
    }
    let rom = Rom::load(Path::new(&args[0]))?;
    let pools = load_pools(&rom)?;
    let bases = read_package_table(&rom)?;
    let package_of: BTreeMap<u32, usize> = bases
        .iter()
        .enumerate()
        .map(|(package, &address)| (address, package))
        .collect();

    let table_ends = base_table_ends(&bases);
    let mut walks = Vec::with_capacity(PACKAGE_COUNT);
    for (package, &base) in bases.iter().enumerate() {
        walks.push(walk_package(
            &rom,
            package,
            base,
            table_ends[package],
            &pools,
            &package_of,
        )?);
    }

    let reachable = reachable_packages(&walks);
    let mut sequences = Vec::with_capacity(PACKAGE_COUNT);
    let mut record_total = 0_usize;
    for walk in walks {
        record_total += walk.record_count;
        let starts: Vec<&str> = ENTRY_POINTS
            .iter()
            .filter(|(package, _)| *package == walk.package)
            .map(|(_, how)| *how)
            .collect();
        sequences.push(json!({
            "package": walk.package,
            "address": format!("{:#010x}", walk.base),
            "entry_points": starts,
            "reachable": reachable.contains(&walk.package),
            "entries": walk.entries,
        }));
    }
    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); extracted by extract-sequences",
        "package_table": format!("{PACKAGE_TABLE:#010x}"),
        "package_count": PACKAGE_COUNT,
        "pool_table": format!("{POOL_TABLE:#010x}"),
        "record_count": record_total,
        "reachable_count": reachable.len(),
        "notes": [
            "An entry is a record address, or a control word (high halfword zero) that ends the walk.",
            "Kind 0: bytecode at +3. Kind 1 and 3: inline UTF-16 text at +4 (units up to a zero unit). Kind 2: size at +4, bytecode at +8. Kind 4: packed stream at +4 (no length). Kind 5: pool line at +4, 8 bytes. Kind 6: pool line at +4, bytecode at +8. Kind 7: base table address at +4 (a jump to another package).",
            "The record's first u16 is the index of the next entry. Bytecode kinds may jump; jump targets are not enumerated.",
        ],
        "sequences": sequences,
    });
    let output = Path::new(&args[1]);
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(output, serde_json::to_string_pretty(&manifest)?)?;
    println!(
        "{PACKAGE_COUNT} packages, {record_total} records, {} reachable from the entry points",
        reachable.len()
    );
    Ok(())
}

/// One walked package.
struct Walk {
    package: usize,
    base: u32,
    record_count: usize,
    entries: Vec<Value>,
    /// Package indexes that kind-7 records jump to.
    subsequences: BTreeSet<usize>,
}

/// A record as read from the base table, before its byte extent is known.
struct RawRecord {
    index: u16,
    address: u32,
    kind: u8,
    next: u16,
}

fn load_pools(rom: &Rom) -> Result<Vec<Vec<u8>>, Box<dyn Error>> {
    let mut pools = Vec::with_capacity(POOL_COUNT);
    for pool_index in 0..POOL_COUNT {
        let address = read_word(rom, POOL_TABLE + pool_index * 4)?;
        pools.push(decode_pool(rom_bytes(rom, address, None)?)?);
    }
    Ok(pools)
}

fn read_package_table(rom: &Rom) -> Result<Vec<u32>, Box<dyn Error>> {
    let mut bases = Vec::with_capacity(PACKAGE_COUNT);
    for index in 0..PACKAGE_COUNT {
        let word = read_word(rom, PACKAGE_TABLE + index * 4)?;
        if !is_rom_pointer(word) {
            return Err(format!("package {index} is {word:#010x}, not a ROM pointer").into());
        }
        bases.push(word);
    }
    Ok(bases)
}

/// The exclusive end of each package's base table: the next higher base address in the package
/// table, or the largest index the walk accepts when the table is the last one.
fn base_table_ends(bases: &[u32]) -> Vec<u32> {
    let sorted: BTreeSet<u32> = bases.iter().copied().collect();
    let far_end = bases
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_add(4 * (u32::from(MAX_INDEX) + 1));
    bases
        .iter()
        .map(|&base| sorted.range(base + 1..).next().copied().unwrap_or(far_end))
        .collect()
}

/// Reads one table word into `controls` (a control or invalid word) or `raw` (a record address).
/// Returns the record's `next` entry and kind, if it is a record.
fn classify_entry(
    rom: &Rom,
    index: u16,
    word: u32,
    controls: &mut BTreeMap<u16, Value>,
    raw: &mut BTreeMap<u16, RawRecord>,
) -> Result<Option<(u16, u8)>, Box<dyn Error>> {
    if word >> 16 == 0 {
        controls.insert(
            index,
            json!({ "index": index, "control": format!("{word:#06x}") }),
        );
        return Ok(None);
    }
    if !is_rom_pointer(word) {
        controls.insert(
            index,
            json!({ "index": index, "invalid": format!("{word:#010x}") }),
        );
        return Ok(None);
    }
    let next = read_half(rom, word as usize)?;
    let kind = rom_bytes(rom, word, Some(3))?[2];
    if kind > MAX_RECORD_KIND {
        controls.insert(
            index,
            json!({ "index": index, "invalid": format!("{word:#010x}") }),
        );
        return Ok(None);
    }
    raw.insert(
        index,
        RawRecord {
            index,
            address: word,
            kind,
            next,
        },
    );
    Ok(Some((next, kind)))
}

/// Walks a package. First the chain from entry 0 (each record's `next`), which gives the subsequence
/// targets. Then every entry of the base table up to its first word that is neither a control word
/// nor a ROM address, bounded by `table_end`: a bytecode branch can name an entry the chain does
/// not reach (`docs/re/dialogue.md`, Sequences). The table's length is not stored; this bound is
/// inferred from the layout of the ROM.
fn walk_package(
    rom: &Rom,
    package: usize,
    base: u32,
    table_end: u32,
    pools: &[Vec<u8>],
    package_of: &BTreeMap<u32, usize>,
) -> Result<Walk, Box<dyn Error>> {
    let mut controls: BTreeMap<u16, Value> = BTreeMap::new();
    let mut raw: BTreeMap<u16, RawRecord> = BTreeMap::new();
    let mut subsequences = BTreeSet::new();
    let mut todo: Vec<u16> = vec![0];
    while let Some(index) = todo.pop() {
        if raw.contains_key(&index) || controls.contains_key(&index) || index > MAX_INDEX {
            continue;
        }
        let word = read_word(rom, base as usize + usize::from(index) * 4)?;
        if let Some((next, kind)) = classify_entry(rom, index, word, &mut controls, &mut raw)? {
            if kind == 7 {
                let target = read_word(rom, word as usize + 4)?;
                if let Some(&target_package) = package_of.get(&target) {
                    subsequences.insert(target_package);
                }
            }
            todo.push(next);
        }
    }

    let mut index: u16 = 0;
    while index <= MAX_INDEX {
        let address = base + 4 * u32::from(index);
        if address >= table_end || address as usize + 4 > ROM_BASE + rom.bytes.len() {
            break;
        }
        let word = read_word(rom, address as usize)?;
        let in_rom = (word as usize).saturating_add(4) <= ROM_BASE + rom.bytes.len();
        if word >> 16 != 0 && !(is_rom_pointer(word) && in_rom) {
            break;
        }
        if !raw.contains_key(&index) && !controls.contains_key(&index) {
            classify_entry(rom, index, word, &mut controls, &mut raw)?;
        }
        index += 1;
    }

    let addresses: BTreeSet<u32> = raw.values().map(|record| record.address).collect();
    let mut entries: Vec<Value> = controls.into_values().collect();
    for record in raw.values() {
        let following = addresses.range(record.address + 1..).next().copied();
        let (bytes, extent) = record_bytes(rom, record, following)?;
        entries.push(record_json(rom, record, &bytes, extent, pools, package_of)?);
    }
    entries.sort_by_key(|entry| entry["index"].as_u64().unwrap_or(0));
    Ok(Walk {
        package,
        base,
        record_count: raw.len(),
        entries,
        subsequences,
    })
}

/// The record's bytes and how its end was found. `following` is the next record address of the
/// same package, if any; bytes never run past it.
fn record_bytes(
    rom: &Rom,
    record: &RawRecord,
    following: Option<u32>,
) -> Result<(Vec<u8>, &'static str), Box<dyn Error>> {
    let (own, own_extent) = match record.kind {
        5 | 7 => (FIXED_RECORD_BYTES, "fixed-8"),
        1 | 3 => {
            let units = inline_units(rom, record.address + 4)?;
            ((units.len() + 1) * 2 + 4, "unit-terminator")
        }
        0 => (
            3 + bytecode_extent(rom, record.address + 3)?,
            "reachable-end",
        ),
        2 | 6 => (
            8 + bytecode_extent(rom, record.address + 8)?,
            "reachable-end",
        ),
        4 => match following {
            Some(next) => ((next - record.address) as usize, "next-record"),
            None => {
                // The last record has no stored length. The packed decoder stops at its own end
                // marker, so a window of ROM bytes holds the whole stream (inferred).
                let offset = (record.address as usize).saturating_sub(ROM_BASE);
                let size = MAX_PROGRAM_BYTES.min(rom.bytes.len().saturating_sub(offset));
                return Ok((
                    rom_bytes(rom, record.address, Some(size))?.to_vec(),
                    "rom-window",
                ));
            }
        },
        _ => return Ok((Vec::new(), "unknown")),
    };
    if let Some(next) = following {
        let room = (next - record.address) as usize;
        if room < own {
            return Ok((
                rom_bytes(rom, record.address, Some(room))?.to_vec(),
                "next-record",
            ));
        }
    }
    Ok((
        rom_bytes(rom, record.address, Some(own))?.to_vec(),
        own_extent,
    ))
}

fn record_json(
    rom: &Rom,
    record: &RawRecord,
    bytes: &[u8],
    extent: &str,
    pools: &[Vec<u8>],
    package_of: &BTreeMap<u32, usize>,
) -> Result<Value, Box<dyn Error>> {
    let mut value = json!({
        "index": record.index,
        "address": format!("{:#010x}", record.address),
        "kind": record.kind,
        "next": record.next,
        "mode": bytes.get(3).copied().unwrap_or(0),
        "extent": extent,
        "bytes": hex(bytes),
    });
    let Some(object) = value.as_object_mut() else {
        return Err("record JSON is not an object".into());
    };
    match record.kind {
        1 | 3 => {
            object.insert(
                "units".into(),
                json!(inline_units(rom, record.address + 4)?),
            );
        }
        5 | 6 => {
            let line = LineRef::from_word(read_word(rom, record.address as usize + 4)?);
            object.insert(
                "line".into(),
                json!({ "pool": line.pool, "offset": line.offset, "len": line.len }),
            );
            object.insert("units".into(), json!(line_units(pools, line)));
        }
        2 => {
            object.insert(
                "size".into(),
                json!(read_word(rom, record.address as usize + 4)?),
            );
        }
        4 => {
            let unpacked = bytes
                .get(4..)
                .map(|stream| decode_packed_stream(stream, PACKED_OUTPUT_BYTES));
            let value = match unpacked {
                Some(Ok(program)) => json!(hex(&program)),
                _ => Value::Null,
            };
            object.insert("unpacked".into(), value);
        }
        7 => {
            let target = read_word(rom, record.address as usize + 4)?;
            object.insert("target".into(), json!(format!("{target:#010x}")));
            object.insert("package".into(), json!(package_of.get(&target)));
        }
        _ => {}
    }
    Ok(value)
}

/// UTF-16LE units from `address` up to a zero unit. The terminator is inferred: the text is drawn
/// from a pointer with no length, so a zero unit is the only end rule the record gives.
fn inline_units(rom: &Rom, address: u32) -> Result<Vec<u16>, Box<dyn Error>> {
    let mut units = Vec::new();
    let mut at = address as usize;
    loop {
        let unit = read_half(rom, at)?;
        if unit == 0 {
            return Ok(units);
        }
        units.push(unit);
        at += 2;
        if units.len() > MAX_PROGRAM_BYTES {
            return Err(format!("inline text at {address:#010x} has no terminator").into());
        }
    }
}

/// Length of the bytecode at `start`: every byte the program can reach from offset 0, following the
/// jumps (`0x12`, `0x13`, `0x1C`), up to the furthest end of an instruction. A program may branch
/// past its first `end` opcode (package 32, entry 0: `jump_if_zero` lands on a `push 2; end` after
/// the first `end`), so the first `end` is not the extent. Branch targets are relative to the
/// address of the offset bytes (`docs/re/script-vm.md`). Inferred: the extent is what the runner
/// can reach, the bytes after it are not part of the record.
fn bytecode_extent(rom: &Rom, start: u32) -> Result<usize, Box<dyn Error>> {
    let code = rom_bytes(rom, start, Some(MAX_PROGRAM_BYTES))?;
    let mut extent = 0_usize;
    let mut seen = BTreeSet::new();
    let mut todo: Vec<usize> = vec![0];
    while let Some(mut at) = todo.pop() {
        loop {
            if !seen.insert(at) {
                break;
            }
            let op = *code
                .get(at)
                .ok_or_else(|| format!("bytecode at {start:#010x} runs past its window"))?;
            let len = instruction_length(code, at)?;
            extent = extent.max(at + len);
            let operand = at + 1;
            match op {
                0x11 => break,
                0x12 => {
                    todo.push(branch_target(code, operand, start, false)?);
                    break;
                }
                0x13 => {
                    todo.push(branch_target(code, operand, start, false)?);
                }
                0x1C => {
                    todo.push(branch_target(code, operand, start, true)?);
                }
                _ => {}
            }
            at += len;
        }
    }
    Ok(extent)
}

/// The length of the instruction at `at`, by the operand sizes of `docs/re/script-vm.md`.
fn instruction_length(code: &[u8], at: usize) -> Result<usize, Box<dyn Error>> {
    let op = *code.get(at).ok_or("instruction past the window")?;
    let end = match op {
        0x00 | 0x02 | 0x03 | 0x15..=0x1A => at + 2,
        0x01 => skip_varint(code, at + 1)?,
        0x12 | 0x13 | 0x1C => at + 3,
        0x1D => {
            let count = *code.get(at + 1).ok_or("truncated push_varints")?;
            let mut next = at + 2;
            for _ in 0..count {
                next = skip_varint(code, next)?;
            }
            next
        }
        _ => at + 1,
    };
    if end > code.len() {
        return Err("instruction runs past the window".into());
    }
    Ok(end - at)
}

/// The target of a branch whose offset bytes start at `operand`. A loop end counts back from the
/// offset bytes; the other branches count forward from them.
fn branch_target(
    code: &[u8],
    operand: usize,
    start: u32,
    backward: bool,
) -> Result<usize, Box<dyn Error>> {
    let high = *code.get(operand).ok_or("branch past the window")?;
    let low = *code.get(operand + 1).ok_or("branch past the window")?;
    let offset = usize::from(u16::from_be_bytes([high, low]));
    let target = if backward {
        operand.checked_sub(offset)
    } else {
        operand.checked_add(offset)
    }
    .ok_or_else(|| format!("branch at {start:#010x} leaves the window"))?;
    if target >= code.len() {
        return Err(format!("branch at {start:#010x} to {target} leaves the window").into());
    }
    Ok(target)
}

fn skip_varint(code: &[u8], mut at: usize) -> Result<usize, Box<dyn Error>> {
    loop {
        let byte = *code.get(at).ok_or("truncated varint")?;
        at += 1;
        if byte & 0x80 == 0 {
            return Ok(at);
        }
    }
}

/// Packages reachable from the entry points through kind-7 subsequence records.
fn reachable_packages(walks: &[Walk]) -> BTreeSet<usize> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<usize> = ENTRY_POINTS.iter().map(|&(package, _)| package).collect();
    while let Some(package) = todo.pop() {
        if !seen.insert(package) {
            continue;
        }
        if let Some(walk) = walks.get(package) {
            todo.extend(walk.subsequences.iter().copied());
        }
    }
    seen
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn is_rom_pointer(word: u32) -> bool {
    (0x0800_0000..0x0A00_0000).contains(&word)
}

fn read_word(rom: &Rom, address: usize) -> Result<u32, Box<dyn Error>> {
    let bytes = rom_bytes(rom, address as u32, Some(4))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_half(rom: &Rom, address: usize) -> Result<u16, Box<dyn Error>> {
    let bytes = rom_bytes(rom, address as u32, Some(2))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// The ROM bytes from `address`, `size` long; `None` runs to the end of the ROM.
fn rom_bytes(rom: &Rom, address: u32, size: Option<usize>) -> Result<&[u8], Box<dyn Error>> {
    let offset = (address as usize)
        .checked_sub(ROM_BASE)
        .ok_or_else(|| format!("{address:#010x} is below the ROM"))?;
    let end = match size {
        Some(size) => offset.checked_add(size).ok_or("ROM range overflows")?,
        None => rom.bytes.len(),
    };
    rom.bytes
        .get(offset..end)
        .ok_or_else(|| format!("{address:#010x} is past the ROM end").into())
}
