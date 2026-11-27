//! The walk-on zones of list E: the two base-object factories whose slot 1 runs a script when the
//! player enters their box. `0x0800742D` runs a script package (a cutscene); `0x08007387` runs raw
//! bytecode. The records are the same 0x18-byte list E records that `area_spawns::parse_list_e`
//! reads; their evidence is `docs/re/area-spawns.md` section 7 and `docs/re/transitions.md`.
//!
//! The package address at record +0x10 is the `package` address of a sequence in
//! `assets/text/sequences.json`; [`package_addresses`] reads that mapping. The bytecode zone's bytes
//! are not in the assets, so its script is recorded but never runs.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::area_spawns::{AreaListE, ListEEntry, ListEKind};
use crate::bytecode::ScriptGates;
use crate::game_state::GameState;
use crate::transitions::{Activation, TriggerHandlerMode, inside_box};

/// What a zone runs when the player enters it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZoneScript {
    /// The script package at `address` (record +0x10), run as a cutscene.
    Package { address: u32 },
    /// Raw bytecode at `address` (record +0x10). Recorded only; the bytes are not extracted.
    Bytecode { address: u32 },
}

/// One zone: a box, the gate that enables it, and the script it runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ZoneTrigger {
    /// Position in the area's list E.
    pub index: usize,
    pub record_address: u32,
    pub activation: Activation,
    /// Record +0x08 and +0x0A: the corner of the box (inclusive).
    pub anchor: (u16, u16),
    /// Record +0x0C and +0x0E: the far corner of the box (exclusive). **inferred**, as for the edges.
    pub box_end: (u16, u16),
    /// Record +0x04 handler dispatch policy (`0x080077DF` OneShot, `0x08007791` OnEnter, `0x0800776D` Repeat).
    pub handler_mode: TriggerHandlerMode,
    pub script: ZoneScript,
}

impl ZoneTrigger {
    /// True when the point (in pixels) is inside the zone's box.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        inside_box(self.anchor, self.box_end, x, y)
    }

    /// True when the zone's gate passes: its flags, or the last result of its bytecode gate.
    pub fn passes(&self, state: &GameState, gates: &ScriptGates) -> bool {
        gates.passes(self.activation, state)
    }

    /// The bytecode address of a bytecode zone, for `bytecode::BytecodeTable`.
    pub fn bytecode_address(&self) -> Option<u32> {
        match self.script {
            ZoneScript::Bytecode { address } => Some(address),
            ZoneScript::Package { .. } => None,
        }
    }

    /// The sequence package id of a package zone, from the address map of [`package_addresses`].
    /// `None` for a bytecode zone or an address that is not a sequence.
    pub fn package_id(&self, packages: &BTreeMap<u32, u16>) -> Option<u16> {
        match self.script {
            ZoneScript::Package { address } => packages.get(&address).copied(),
            ZoneScript::Bytecode { .. } => None,
        }
    }
}

/// The zones of every area, in list E order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ZoneTable {
    areas: BTreeMap<(u8, u8), Vec<ZoneTrigger>>,
}

impl ZoneTable {
    /// Builds the table from the parsed list E of every area. Entries of other kinds are skipped.
    pub fn from_list_e(areas: &[AreaListE]) -> Self {
        let mut table = BTreeMap::new();
        for area in areas {
            let zones: Vec<ZoneTrigger> = area.entries.iter().filter_map(zone_from_entry).collect();
            if !zones.is_empty() {
                table.insert((area.group, area.area_id), zones);
            }
        }
        Self { areas: table }
    }

    /// The zones of one area, in list E order. Empty when the area has none.
    pub fn zones(&self, group: u8, area_id: u8) -> &[ZoneTrigger] {
        self.areas.get(&(group, area_id)).map_or(&[], Vec::as_slice)
    }

    /// Every zone of every area, in area order.
    pub fn all(&self) -> impl Iterator<Item = &ZoneTrigger> {
        self.areas.values().flatten()
    }
}

/// The zone a list E entry builds, or None for the other kinds.
pub fn zone_from_entry(entry: &ListEEntry) -> Option<ZoneTrigger> {
    let script_address = u32::from_le_bytes([
        entry.record[0x10],
        entry.record[0x11],
        entry.record[0x12],
        entry.record[0x13],
    ]);
    let script = match entry.kind() {
        ListEKind::PackageZone => ZoneScript::Package {
            address: script_address,
        },
        ListEKind::BytecodeZone => ZoneScript::Bytecode {
            address: script_address,
        },
        ListEKind::Edge
        | ListEKind::MessageOnSlot1
        | ListEKind::BaseObject
        | ListEKind::Unknown(_) => return None,
    };
    Some(ZoneTrigger {
        index: entry.index,
        record_address: entry.record_address,
        activation: entry.activation,
        anchor: halfwords(entry.word_08),
        box_end: halfwords(entry.word_0c),
        handler_mode: TriggerHandlerMode::from_factory(entry.pointer),
        script,
    })
}

fn halfwords(word: u32) -> (u16, u16) {
    let [x0, x1, y0, y1] = word.to_le_bytes();
    (u16::from_le_bytes([x0, x1]), u16::from_le_bytes([y0, y1]))
}

#[derive(Debug)]
pub enum ZoneError {
    Io(std::io::Error),
    Json(serde_json::Error),
    BadAddress(String),
}

impl Display for ZoneError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "reading sequences.json: {error}"),
            Self::Json(error) => write!(formatter, "parsing sequences.json: {error}"),
            Self::BadAddress(text) => write!(formatter, "sequence address {text:?} is not hex"),
        }
    }
}

impl Error for ZoneError {}

#[derive(Deserialize)]
struct SequenceFile {
    sequences: Vec<SequenceEntry>,
}

#[derive(Deserialize)]
struct SequenceEntry {
    package: u16,
    address: String,
}

/// Reads the package address of every sequence in `text/sequences.json`, keyed by address. The
/// package id is the one the cutscene runner takes.
///
/// # Errors
/// Fails when the file cannot be read, is not the sequence file, or has an address that is not hex.
pub fn load_package_addresses(path: &Path) -> Result<BTreeMap<u32, u16>, ZoneError> {
    let bytes = fs::read(path).map_err(ZoneError::Io)?;
    package_addresses(&bytes)
}

/// The package address of every sequence in a `sequences.json` document.
///
/// # Errors
/// Fails when the JSON is not the sequence file, or an address is not `0x` hex.
pub fn package_addresses(json: &[u8]) -> Result<BTreeMap<u32, u16>, ZoneError> {
    let file: SequenceFile = serde_json::from_slice(json).map_err(ZoneError::Json)?;
    file.sequences
        .iter()
        .map(|sequence| {
            let digits = sequence
                .address
                .strip_prefix("0x")
                .ok_or_else(|| ZoneError::BadAddress(sequence.address.clone()))?;
            let address = u32::from_str_radix(digits, 16)
                .map_err(|_| ZoneError::BadAddress(sequence.address.clone()))?;
            Ok((address, sequence.package))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area_spawns::parse_list_e;
    use crate::content::ContentManifest;

    const SEQUENCES: &[u8] = include_bytes!("../../../assets/text/sequences.json");

    fn checked_in_zones() -> ZoneTable {
        let bytes = include_bytes!("../../../assets/content/rom-content.json");
        let manifest: ContentManifest =
            serde_json::from_slice(bytes).unwrap_or_else(|error| panic!("manifest: {error}"));
        let list_e = manifest
            .list_e
            .unwrap_or_else(|| panic!("manifest has no list_e key"));
        let parsed = parse_list_e(&list_e).unwrap_or_else(|error| panic!("list E: {error}"));
        ZoneTable::from_list_e(&parsed)
    }

    #[test]
    fn checked_in_manifest_has_166_package_and_271_bytecode_zones() {
        let table = checked_in_zones();
        let all = table.all().count();
        assert_eq!(all, 166 + 271);
        let packages = table
            .all()
            .filter(|zone| matches!(zone.script, ZoneScript::Package { .. }))
            .count();
        assert_eq!(packages, 166);
    }

    #[test]
    fn every_package_zone_resolves_to_a_sequence_and_bytecode_zones_do_not() {
        let table = checked_in_zones();
        let packages = package_addresses(SEQUENCES).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(packages.len(), 522);
        let mut resolved = 0;
        for (group, area) in [(0, 16), (0, 50), (13, 33), (8, 16)] {
            for zone in table.zones(group, area) {
                match zone.script {
                    ZoneScript::Package { .. } => {
                        assert!(zone.package_id(&packages).is_some(), "{zone:?}");
                        resolved += 1;
                    }
                    ZoneScript::Bytecode { .. } => {
                        assert_eq!(zone.package_id(&packages), None);
                    }
                }
            }
        }
        assert!(resolved > 0, "the sampled areas have package zones");
        let unresolved = table
            .all()
            .filter(|zone| zone.package_id(&packages).is_none())
            .count();
        assert_eq!(unresolved, 271, "only the bytecode zones lack a package");
    }

    #[test]
    fn the_first_zone_of_area_0_16_is_a_package_box() {
        let table = checked_in_zones();
        let packages = package_addresses(SEQUENCES).unwrap_or_else(|error| panic!("{error}"));
        let zone = &table.zones(0, 16)[0];
        assert_eq!(zone.record_address, 0x0807_2984);
        assert_eq!(
            zone.script,
            ZoneScript::Package {
                address: 0x0877_E0A4
            }
        );
        assert_eq!(zone.activation, Activation::Always);
        assert_eq!(
            zone.anchor,
            (0xFFF1, 0xFFF9),
            "(-15, -7) as signed halfwords"
        );
        assert_eq!(zone.box_end, (0x018F, 0x00E3));
        assert!(zone.contains(0, 0));
        assert!(!zone.contains(399, 0), "the far corner is exclusive");
        assert_eq!(zone.package_id(&packages), Some(22));
    }

    #[test]
    fn sequence_addresses_must_be_hex() {
        assert!(matches!(
            package_addresses(br#"{"sequences":[{"package":1,"address":"877c5a4"}]}"#),
            Err(ZoneError::BadAddress(_))
        ));
        let map = package_addresses(br#"{"sequences":[{"package":7,"address":"0x0877c5a4"}]}"#)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(map.get(&0x0877_C5A4), Some(&7));
    }
}
