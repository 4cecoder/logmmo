//! Pure-Rust in-memory ROM carver for `text/sequences.json` and `techniques/techniques.json`.
//!
//! Ported from `crates/tools/src/bin/extract-sequences.rs` and the technique table extractor
//! (`ROM 0x0871DAF8`) so desktop, Android JNI, and WebAssembly BYOR builds can carve these assets
//! directly from `rom_bytes` without external tools.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::carver::VirtualFile;
use crate::dialogue_text::{LineRef, decode_pool, line_units};
use crate::resource::decode_packed_stream;

const ROM_BASE: usize = 0x0800_0000;
const ROM_END_LIMIT: u32 = 0x0A00_0000;

const PACKAGE_TABLE: usize = 0x0879_B704;
/// The table ends where the dialogue pool 0 descriptor starts (`0x0879BF2C`), so it has 522 entries.
const PACKAGE_COUNT: usize = (0x0879_BF2C - 0x0879_B704) / 4;
const POOL_TABLE: usize = 0x087B_5B64;
const POOL_COUNT: usize = 7;
/// Largest record kind the runner dispatches (`0x080728A0` has 8 entries).
const MAX_RECORD_KIND: u8 = 7;
/// Largest index a record chain may use.
const MAX_INDEX: u16 = 4095;
/// Bytes read for a kind-5 or kind-7 record.
const FIXED_RECORD_BYTES: usize = 8;
/// Longest bytecode scan / ROM window.
const MAX_PROGRAM_BYTES: usize = 4096;
/// Output size of a kind-4 packed stream.
const PACKED_OUTPUT_BYTES: usize = 0x800;

const ENTRY_POINTS: [(usize, &str); 6] = [
    (4, "fixed start 0x08005C64"),
    (19, "accessor 181, block 515"),
    (37, "accessor 181, block 101"),
    (495, "accessor 181, block 262"),
    (514, "accessor 181, block 513"),
    (516, "accessor 183, blocks 17, 38, 152, 314"),
];

const TECHNIQUE_TABLE_ADDRESS: u32 = 0x0871_DAF8;
const TECHNIQUE_RECORD_SIZE: usize = 24;
const TECHNIQUE_COUNT: usize = 24;
const STRING_TABLE_PTRS: u32 = 0x0806_BCE8;
const STRING_COUNT: usize = 1534;
const VTABLE_SLOT_COUNT: usize = 16;
const MAX_VTABLE_OFFSET: i32 = 0x4_0000;

/// Carves `text/sequences.json` and `techniques/techniques.json` directly from `rom_bytes`.
///
/// Missing or zeroed ROM tables (such as in minimal synthetic test ROMs) are skipped gracefully.
pub fn carve_sequences_and_techniques(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    carve_sequences(rom_bytes, out);
    carve_techniques(rom_bytes, out);
}

struct Walk {
    package: usize,
    base: u32,
    record_count: usize,
    entries: Vec<Value>,
    subsequences: BTreeSet<usize>,
}

struct RawRecord {
    index: u16,
    address: u32,
    kind: u8,
    next: u16,
}

fn carve_sequences(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(pools) = load_pools(rom_bytes) else {
        return;
    };
    let Some(bases) = read_package_table(rom_bytes) else {
        return;
    };
    let package_of: BTreeMap<u32, usize> = bases
        .iter()
        .enumerate()
        .map(|(package, &address)| (address, package))
        .collect();

    let table_ends = base_table_ends(&bases);
    let mut walks = Vec::with_capacity(PACKAGE_COUNT);
    for (package, &base) in bases.iter().enumerate() {
        let Some(walk) = walk_package(
            rom_bytes,
            package,
            base,
            table_ends[package],
            &pools,
            &package_of,
        ) else {
            return;
        };
        walks.push(walk);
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
        "source": "Dragon Ball Z: Buu's Fury (GBA); carved natively by LogMMO",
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
    if let Ok(bytes) = serde_json::to_vec(&manifest) {
        out.push(VirtualFile {
            rel_path: "text/sequences.json".to_string(),
            bytes,
        });
    }
}

fn load_pools(rom_bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut pools = Vec::with_capacity(POOL_COUNT);
    for pool_index in 0..POOL_COUNT {
        let address = read_word(rom_bytes, POOL_TABLE + pool_index * 4)?;
        if !is_rom_pointer(address) {
            return None;
        }
        let slice = rom_slice(rom_bytes, address, None)?;
        let decoded = decode_pool(slice).ok()?;
        pools.push(decoded);
    }
    Some(pools)
}

fn read_package_table(rom_bytes: &[u8]) -> Option<Vec<u32>> {
    let mut bases = Vec::with_capacity(PACKAGE_COUNT);
    for index in 0..PACKAGE_COUNT {
        let word = read_word(rom_bytes, PACKAGE_TABLE + index * 4)?;
        if !is_rom_pointer(word) || rom_slice(rom_bytes, word, Some(4)).is_none() {
            return None;
        }
        bases.push(word);
    }
    Some(bases)
}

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

fn classify_entry(
    rom_bytes: &[u8],
    index: u16,
    word: u32,
    controls: &mut BTreeMap<u16, Value>,
    raw: &mut BTreeMap<u16, RawRecord>,
) -> Option<Option<(u16, u8)>> {
    if word >> 16 == 0 {
        controls.insert(
            index,
            json!({ "index": index, "control": format!("{word:#06x}") }),
        );
        return Some(None);
    }
    if !is_rom_pointer(word) {
        controls.insert(
            index,
            json!({ "index": index, "invalid": format!("{word:#010x}") }),
        );
        return Some(None);
    }
    let next = read_half(rom_bytes, word as usize)?;
    let kind = rom_slice(rom_bytes, word, Some(3))?[2];
    if kind > MAX_RECORD_KIND {
        controls.insert(
            index,
            json!({ "index": index, "invalid": format!("{word:#010x}") }),
        );
        return Some(None);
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
    Some(Some((next, kind)))
}

fn walk_package(
    rom_bytes: &[u8],
    package: usize,
    base: u32,
    table_end: u32,
    pools: &[Vec<u8>],
    package_of: &BTreeMap<u32, usize>,
) -> Option<Walk> {
    let mut controls: BTreeMap<u16, Value> = BTreeMap::new();
    let mut raw: BTreeMap<u16, RawRecord> = BTreeMap::new();
    let mut subsequences = BTreeSet::new();
    let mut todo: Vec<u16> = vec![0];
    while let Some(index) = todo.pop() {
        if raw.contains_key(&index) || controls.contains_key(&index) || index > MAX_INDEX {
            continue;
        }
        let word = read_word(rom_bytes, base as usize + usize::from(index) * 4)?;
        if let Some((next, kind)) =
            classify_entry(rom_bytes, index, word, &mut controls, &mut raw)?
        {
            if kind == 7 {
                let target = read_word(rom_bytes, word as usize + 4)?;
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
        if address >= table_end || address as usize + 4 > ROM_BASE + rom_bytes.len() {
            break;
        }
        let word = read_word(rom_bytes, address as usize)?;
        let in_rom = (word as usize).saturating_add(4) <= ROM_BASE + rom_bytes.len();
        if word >> 16 != 0 && !(is_rom_pointer(word) && in_rom) {
            break;
        }
        if !raw.contains_key(&index) && !controls.contains_key(&index) {
            classify_entry(rom_bytes, index, word, &mut controls, &mut raw)?;
        }
        index += 1;
    }

    let addresses: BTreeSet<u32> = raw.values().map(|record| record.address).collect();
    let mut entries: Vec<Value> = controls.into_values().collect();
    for record in raw.values() {
        let following = addresses.range(record.address + 1..).next().copied();
        let (bytes, extent) = record_bytes(rom_bytes, record, following)?;
        entries.push(record_json(
            rom_bytes, record, &bytes, extent, pools, package_of,
        )?);
    }
    entries.sort_by_key(|entry| entry["index"].as_u64().unwrap_or(0));
    Some(Walk {
        package,
        base,
        record_count: raw.len(),
        entries,
        subsequences,
    })
}

fn record_bytes(
    rom_bytes: &[u8],
    record: &RawRecord,
    following: Option<u32>,
) -> Option<(Vec<u8>, &'static str)> {
    let (own, own_extent) = match record.kind {
        5 | 7 => (FIXED_RECORD_BYTES, "fixed-8"),
        1 | 3 => {
            let units = inline_units(rom_bytes, record.address + 4)?;
            ((units.len() + 1) * 2 + 4, "unit-terminator")
        }
        0 => (
            3 + bytecode_extent(rom_bytes, record.address + 3)?,
            "reachable-end",
        ),
        2 | 6 => (
            8 + bytecode_extent(rom_bytes, record.address + 8)?,
            "reachable-end",
        ),
        4 => match following {
            Some(next) => ((next - record.address) as usize, "next-record"),
            None => {
                let offset = (record.address as usize).saturating_sub(ROM_BASE);
                let size = MAX_PROGRAM_BYTES.min(rom_bytes.len().saturating_sub(offset));
                return Some((
                    rom_slice(rom_bytes, record.address, Some(size))?.to_vec(),
                    "rom-window",
                ));
            }
        },
        _ => return Some((Vec::new(), "unknown")),
    };
    if let Some(next) = following {
        let room = (next - record.address) as usize;
        if room < own {
            return Some((
                rom_slice(rom_bytes, record.address, Some(room))?.to_vec(),
                "next-record",
            ));
        }
    }
    Some((
        rom_slice(rom_bytes, record.address, Some(own))?.to_vec(),
        own_extent,
    ))
}

fn record_json(
    rom_bytes: &[u8],
    record: &RawRecord,
    bytes: &[u8],
    extent: &str,
    pools: &[Vec<u8>],
    package_of: &BTreeMap<u32, usize>,
) -> Option<Value> {
    let mut value = json!({
        "index": record.index,
        "address": format!("{:#010x}", record.address),
        "kind": record.kind,
        "next": record.next,
        "mode": bytes.get(3).copied().unwrap_or(0),
        "extent": extent,
        "bytes": hex(bytes),
    });
    let object = value.as_object_mut()?;
    match record.kind {
        1 | 3 => {
            object.insert(
                "units".into(),
                json!(inline_units(rom_bytes, record.address + 4)?),
            );
        }
        5 | 6 => {
            let line = LineRef::from_word(read_word(rom_bytes, record.address as usize + 4)?);
            object.insert(
                "line".into(),
                json!({ "pool": line.pool, "offset": line.offset, "len": line.len }),
            );
            object.insert("units".into(), json!(line_units(pools, line)));
        }
        2 => {
            object.insert(
                "size".into(),
                json!(read_word(rom_bytes, record.address as usize + 4)?),
            );
        }
        4 => {
            let unpacked = bytes
                .get(4..)
                .map(|stream| decode_packed_stream(stream, PACKED_OUTPUT_BYTES));
            let val = match unpacked {
                Some(Ok(program)) => json!(hex(&program)),
                _ => Value::Null,
            };
            object.insert("unpacked".into(), val);
        }
        7 => {
            let target = read_word(rom_bytes, record.address as usize + 4)?;
            object.insert("target".into(), json!(format!("{target:#010x}")));
            object.insert("package".into(), json!(package_of.get(&target)));
        }
        _ => {}
    }
    Some(value)
}

fn inline_units(rom_bytes: &[u8], address: u32) -> Option<Vec<u16>> {
    let mut units = Vec::new();
    let mut at = address as usize;
    loop {
        let unit = read_half(rom_bytes, at)?;
        if unit == 0 {
            return Some(units);
        }
        units.push(unit);
        at += 2;
        if units.len() > MAX_PROGRAM_BYTES {
            return None;
        }
    }
}

fn bytecode_extent(rom_bytes: &[u8], start: u32) -> Option<usize> {
    let offset = (start as usize).checked_sub(ROM_BASE)?;
    let size = MAX_PROGRAM_BYTES.min(rom_bytes.len().checked_sub(offset)?);
    let code = rom_bytes.get(offset..offset + size)?;
    let mut extent = 0_usize;
    let mut seen = BTreeSet::new();
    let mut todo: Vec<usize> = vec![0];
    while let Some(mut at) = todo.pop() {
        loop {
            if !seen.insert(at) {
                break;
            }
            let op = *code.get(at)?;
            let len = instruction_length(code, at)?;
            extent = extent.max(at + len);
            let operand = at + 1;
            match op {
                0x11 => break,
                0x12 => {
                    todo.push(branch_target(code, operand, false)?);
                    break;
                }
                0x13 => {
                    todo.push(branch_target(code, operand, false)?);
                }
                0x1C => {
                    todo.push(branch_target(code, operand, true)?);
                }
                _ => {}
            }
            at += len;
        }
    }
    Some(extent)
}

fn instruction_length(code: &[u8], at: usize) -> Option<usize> {
    let op = *code.get(at)?;
    let end = match op {
        0x00 | 0x02 | 0x03 | 0x15..=0x1A => at + 2,
        0x01 => skip_varint(code, at + 1)?,
        0x12 | 0x13 | 0x1C => at + 3,
        0x1D => {
            let count = *code.get(at + 1)?;
            let mut next = at + 2;
            for _ in 0..count {
                next = skip_varint(code, next)?;
            }
            next
        }
        _ => at + 1,
    };
    (end <= code.len()).then_some(end - at)
}

fn branch_target(code: &[u8], operand: usize, backward: bool) -> Option<usize> {
    let high = *code.get(operand)?;
    let low = *code.get(operand + 1)?;
    let offset = usize::from(u16::from_be_bytes([high, low]));
    let target = if backward {
        operand.checked_sub(offset)?
    } else {
        operand.checked_add(offset)?
    };
    (target < code.len()).then_some(target)
}

fn skip_varint(code: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let byte = *code.get(at)?;
        at += 1;
        if byte & 0x80 == 0 {
            return Some(at);
        }
    }
}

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

struct TechniqueRecordRaw {
    words: [u32; 6],
    flags: u32,
    icon_a: u32,
    icon_b: u32,
    name_id: u16,
    description_id: u16,
    gate: u32,
    action: u32,
}

fn carve_techniques(rom_bytes: &[u8], out: &mut Vec<VirtualFile>) {
    let Some(table) = rom_slice(
        rom_bytes,
        TECHNIQUE_TABLE_ADDRESS,
        Some(TECHNIQUE_COUNT * TECHNIQUE_RECORD_SIZE),
    ) else {
        return;
    };
    if !table.iter().any(|&b| b != 0) {
        return;
    }

    let mut parsed = Vec::with_capacity(TECHNIQUE_COUNT);
    let mut code_addrs = BTreeSet::new();
    for idx in 0..TECHNIQUE_COUNT {
        let base = idx * TECHNIQUE_RECORD_SIZE;
        let words = [
            read_le_u32(table, base).unwrap_or(0),
            read_le_u32(table, base + 4).unwrap_or(0),
            read_le_u32(table, base + 8).unwrap_or(0),
            read_le_u32(table, base + 12).unwrap_or(0),
            read_le_u32(table, base + 16).unwrap_or(0),
            read_le_u32(table, base + 20).unwrap_or(0),
        ];
        if !is_rom_pointer(words[4]) || !is_rom_pointer(words[5]) {
            return;
        }
        let gate = words[4] & !1;
        let action = words[5] & !1;
        code_addrs.insert(gate);
        code_addrs.insert(action);
        parsed.push(TechniqueRecordRaw {
            words,
            flags: words[0],
            icon_a: words[1],
            icon_b: words[2],
            name_id: (words[3] & 0xFFFF) as u16,
            description_id: (words[3] >> 16) as u16,
            gate,
            action,
        });
    }

    let str_table_off = string_table_offset(rom_bytes);
    let mut entries = Vec::with_capacity(TECHNIQUE_COUNT);
    for (idx, rec) in parsed.iter().enumerate() {
        let name = str_table_off
            .and_then(|off| read_string_by_id(rom_bytes, off, rec.name_id))
            .unwrap_or_default();
        let description = str_table_off
            .and_then(|off| read_string_by_id(rom_bytes, off, rec.description_id))
            .unwrap_or_default();

        let end_addr = code_addrs
            .range(rec.action + 1..)
            .next()
            .copied()
            .unwrap_or(rec.action.saturating_add(0x80))
            .min(rec.action.saturating_add(0x80));

        let (charge_vtable, vtable_slots) = match find_charge_vtable(rom_bytes, rec.action, end_addr)
        {
            Some((vt, slots)) => (Some(format!("0x{vt:08X}")), Some(slots)),
            None => (None, None),
        };

        let raw: Vec<String> = rec.words.iter().map(|w| format!("{w:08X}")).collect();
        entries.push(json!({
            "index": idx,
            "flags": rec.flags,
            "icon_a": rec.icon_a,
            "icon_b": rec.icon_b,
            "name_id": rec.name_id,
            "description_id": rec.description_id,
            "name": name,
            "description": description,
            "gate": rec.gate,
            "action": rec.action,
            "charge_vtable": charge_vtable,
            "vtable_slots": vtable_slots,
            "raw": raw,
        }));
    }

    let manifest = json!({
        "source": "ROM table at 0x0871DAF8, 24 entries of 0x18 bytes; carved natively by LogMMO",
        "table_address": format!("0x{TECHNIQUE_TABLE_ADDRESS:08X}"),
        "entry_bytes": TECHNIQUE_RECORD_SIZE,
        "techniques": entries,
    });
    if let Ok(bytes) = serde_json::to_vec(&manifest) {
        out.push(VirtualFile {
            rel_path: "techniques/techniques.json".to_string(),
            bytes,
        });
    }
}

/// Scans Thumb instructions in `action..end_addr` for an immediate `LDR rt, [pc, #imm]` followed
/// directly by `STR rt, [rn, #0]` or `STMIA rn!, {..., rt, ...}` loading a charge vtable pointer
/// in `0x0804_0000..0x0806_0000`.
fn find_charge_vtable(
    rom_bytes: &[u8],
    action: u32,
    end_addr: u32,
) -> Option<(u32, Vec<Option<String>>)> {
    let mut addr = action;
    while addr + 4 <= end_addr {
        let i0 = read_half(rom_bytes, addr as usize)?;
        let i1 = read_half(rom_bytes, addr as usize + 2)?;
        if (i0 & 0xF800) == 0x4800 {
            let rt = (i0 >> 8) & 7;
            let stores_immediately = ((i1 & 0xFFC0) == 0x6000 && (i1 & 7) == rt)
                || ((i1 & 0xF800) == 0xC000 && (i1 & (1 << rt)) != 0);
            if stores_immediately {
                let imm = u32::from(i0 & 0xFF) << 2;
                let pool_addr = (addr & !3).saturating_add(4).saturating_add(imm);
                if let Some(vt) = read_word(rom_bytes, pool_addr as usize)
                    && (0x0804_0000..0x0806_0000).contains(&vt)
                    && rom_slice(rom_bytes, vt, Some(VTABLE_SLOT_COUNT * 4)).is_some()
                {
                    let mut slots = Vec::with_capacity(VTABLE_SLOT_COUNT);
                    for k in 0..VTABLE_SLOT_COUNT {
                        let w = read_word(rom_bytes, vt as usize + k * 4)?;
                        let sw = w as i32;
                        let target = vt.wrapping_add_signed(sw);
                        if (-MAX_VTABLE_OFFSET..=MAX_VTABLE_OFFSET).contains(&sw)
                            && (0x0800_0000..0x0880_0000).contains(&target)
                            && (target & 1) == 1
                        {
                            slots.push(Some(format!("0x{target:08X}")));
                        } else {
                            slots.push(None);
                        }
                    }
                    return Some((vt, slots));
                }
            }
        }
        addr += 2;
    }
    None
}

fn string_table_offset(rom_bytes: &[u8]) -> Option<usize> {
    let off = (STRING_TABLE_PTRS as usize).checked_sub(ROM_BASE)?;
    if off + STRING_COUNT * 4 > rom_bytes.len() {
        return None;
    }
    let first_ptr = read_le_u32(rom_bytes, off)?;
    (first_ptr as usize >= ROM_BASE).then_some(off)
}

fn read_string_by_id(rom_bytes: &[u8], tbl_off: usize, id: u16) -> Option<String> {
    if usize::from(id) >= STRING_COUNT {
        return None;
    }
    let ptr = read_le_u32(rom_bytes, tbl_off + usize::from(id) * 4)?;
    let mut off = (ptr as usize).checked_sub(ROM_BASE)?;
    let mut units = Vec::new();
    while off + 2 <= rom_bytes.len() && units.len() < 4096 {
        let u = u16::from_le_bytes([rom_bytes[off], rom_bytes[off + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        off += 2;
    }
    let mut text = String::new();
    for u in units {
        if u == 0x0A {
            text.push('\n');
        } else if u < 0x20 {
            let _ = write!(text, "{{0x{u:02x}}}");
        } else if let Some(ch) = char::from_u32(u32::from(u)) {
            text.push(ch);
        }
    }
    Some(text)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn is_rom_pointer(word: u32) -> bool {
    (ROM_BASE as u32..ROM_END_LIMIT).contains(&word)
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let chunk = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
}

fn read_word(rom_bytes: &[u8], address: usize) -> Option<u32> {
    let bytes = rom_slice(rom_bytes, address as u32, Some(4))?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_half(rom_bytes: &[u8], address: usize) -> Option<u16> {
    let bytes = rom_slice(rom_bytes, address as u32, Some(2))?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn rom_slice(rom_bytes: &[u8], address: u32, size: Option<usize>) -> Option<&[u8]> {
    let offset = (address as usize).checked_sub(ROM_BASE)?;
    let end = match size {
        Some(size) => offset.checked_add(size)?,
        None => rom_bytes.len(),
    };
    rom_bytes.get(offset..end)
}
