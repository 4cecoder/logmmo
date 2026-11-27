//! The list 1 technique doors: solid objects that a technique hit opens, read from
//! `assets/content/technique-doors.json` (`tools/extract_technique_doors.py`).
//!
//! A list 1 object is built by `FUN_0800C65E` with the contact slot 9 `0x0800CA0A`, which is the same for every
//! list 1 object. A broadcast message with code 0 (a technique hit) reaches it when the message's hit value is
//! nonzero, its box overlaps the object's box, and the mask of the object (`+0x0E`) shares a bit with
//! `(1 << route) | (1 << class)` of the descriptor (`docs/re/story-harness.md`, "Kamehameha door (1, 16): the mask
//! rule"). The hit then runs the object's removal, which runs the program at the record's `+0x0C` (flag 11 for the
//! (1, 16) door).

use std::fmt;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::combat::{HitBox, HitDescriptor, HitRoute};
use crate::transitions::Activation;

/// The door's removal program, as the ROM holds it (raw bytecode, `tools/extract_content.py`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct DoorProgram {
    pub address: String,
    pub length: usize,
    pub hex: String,
    pub complete: bool,
}

/// One list 1 object of an area.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct TechniqueDoor {
    pub group: u8,
    pub area_id: u8,
    /// The record's position in the area's list 1.
    pub position: usize,
    /// The record's ROM address.
    pub address: String,
    pub index: u8,
    #[serde(rename = "type")]
    pub type_id: u8,
    pub mask: u16,
    /// The activation word (`0x0002000B` is FlagClear 11 for the (1, 16) door).
    pub activation: String,
    pub handler: String,
    /// `bytecode` (runs the program on removal), `none` (a bare return) or `package` (starts a package).
    pub handler_kind: String,
    pub program: Option<DoorProgram>,
    /// The box that blocks the walk while the door is present, `[x0, y0, x1, y1]` (measured in the emulator,
    /// `tools/measure_technique_doors.py`).
    pub footprint: Option<[i32; 4]>,
    /// Whether the builder writes the box into the walkable layer: its type record's `+0x1C` word is nonzero.
    /// A door with `solid: false` does not block the walk.
    pub solid: bool,
    /// The type record's word `+4` (the package a `package` door starts, from the object's `+4`).
    #[serde(default)]
    pub type_word4: Option<u32>,
}

/// The mask rule: the hit opens a door whose mask shares a bit with `(1 << route) | (1 << class)`, where the
/// route is descriptor byte 0 (Primary 0, Secondary 1) and the class is byte 1.
pub fn opens(mask: u16, hit: HitDescriptor) -> bool {
    let route = match hit.route {
        HitRoute::Primary => 0_u32,
        HitRoute::Secondary => 1_u32,
    };
    let route_bit = 1_u32 << route;
    let class_bit = 1_u32.checked_shl(u32::from(hit.class)).unwrap_or(0);
    u32::from(mask) & (route_bit | class_bit) != 0
}

fn parse_hex(text: &str) -> Option<u32> {
    u32::from_str_radix(text.strip_prefix("0x")?, 16).ok()
}

impl TechniqueDoor {
    /// The activation (`transitions::Activation::from_word`), or `None` when the word is not valid hex.
    pub fn activation(&self) -> Option<Activation> {
        parse_hex(&self.activation).map(Activation::from_word)
    }

    /// The ROM address of the door's removal program, when it is a bytecode door.
    pub fn program_address(&self) -> Option<u32> {
        self.program
            .as_ref()
            .and_then(|program| parse_hex(&program.address))
    }

    /// The removal program's bytes, decoded from its hex (`None` for a non-bytecode door or bad hex).
    pub fn program_bytes(&self) -> Option<Vec<u8>> {
        let hex = &self.program.as_ref()?.hex;
        (0..hex.len())
            .step_by(2)
            .map(|at| {
                hex.get(at..at + 2)
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            })
            .collect()
    }

    /// Whether a technique hit with `hit` opens this door at `hit_box`: the box overlaps the door's footprint
    /// (strict overlap), and the mask rule passes. The activation is not tested here.
    pub fn struck_by(&self, hit_box: HitBox, hit: HitDescriptor) -> bool {
        let Some([x0, y0, x1, y1]) = self.footprint else {
            return false;
        };
        opens(self.mask, hit) && hit_box.overlaps(&HitBox { x0, y0, x1, y1 })
    }
}

#[derive(Debug)]
pub enum TechniqueDoorError {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl fmt::Display for TechniqueDoorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "reading technique-doors.json: {error}"),
            Self::Json(error) => write!(formatter, "parsing technique-doors.json: {error}"),
        }
    }
}

impl std::error::Error for TechniqueDoorError {}

#[derive(Deserialize)]
struct TechniqueDoorsFile {
    doors: Vec<TechniqueDoor>,
}

/// Reads every list 1 object from `technique-doors.json` in the content directory.
///
/// # Errors
/// Fails when the file is missing or malformed.
pub fn load_technique_doors(content_root: &Path) -> Result<Vec<TechniqueDoor>, TechniqueDoorError> {
    let text = fs::read_to_string(content_root.join("technique-doors.json"))
        .map_err(TechniqueDoorError::Io)?;
    let file: TechniqueDoorsFile = serde_json::from_str(&text).map_err(TechniqueDoorError::Json)?;
    Ok(file.doors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::{ENEMY_CONTACT_HIT, TIER_ATTACK_HIT};
    use crate::player_actions::TECHNIQUE_BLAST_HIT;

    fn kamehameha() -> HitDescriptor {
        HitDescriptor {
            class: 5,
            route: HitRoute::Secondary,
            skip_crit: false,
            power: 0x400,
            scale: 41,
        }
    }

    #[test]
    fn the_mask_rule_matches_the_route_and_class_bits() {
        assert!(opens(0x0020, kamehameha()), "class 5 is bit 5");
        assert!(
            !opens(0x0020, TECHNIQUE_BLAST_HIT),
            "the Energy Blast is class 4"
        );
        assert!(
            !opens(0x0020, ENEMY_CONTACT_HIT),
            "enemy contact is class 1"
        );
        assert!(
            !opens(0x0020, TIER_ATTACK_HIT),
            "the tier attack is Primary class 2"
        );
        assert!(
            opens(0x0003, TECHNIQUE_BLAST_HIT),
            "route 1 is bit 1, which a mask 3 door takes"
        );
        assert!(opens(0x0001, TIER_ATTACK_HIT), "a Primary hit is bit 0");
        assert!(!opens(0x0000, kamehameha()), "a zero mask takes nothing");
    }

    #[test]
    fn a_class_past_the_mask_width_takes_nothing() {
        let far = HitDescriptor {
            route: HitRoute::Primary,
            class: 40,
            ..kamehameha()
        };
        assert!(opens(0x0001, far), "the Primary route is bit 0 alone");
        assert!(
            !opens(0xFFFE, far),
            "a class of 40 has no bit in a 16-bit mask"
        );
    }

    #[test]
    fn the_content_has_the_1_16_door_with_its_box_and_program() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let doors = load_technique_doors(&root).expect("technique-doors.json loads");
        assert_eq!(doors.len(), 125, "every list 1 entry of the 53 areas");
        let door = doors
            .iter()
            .find(|door| (door.group, door.area_id) == (1, 16))
            .expect("area (1, 16) has the Kamehameha door");
        assert_eq!(door.mask, 0x0020);
        assert_eq!(door.activation(), Some(Activation::FlagClear(11)));
        assert_eq!(door.handler_kind, "bytecode");
        assert_eq!(door.footprint, Some([104, 120, 144, 136]));
        assert_eq!(door.program_address(), Some(0x0807_5AC0));
        assert_eq!(
            door.program_bytes(),
            Some(vec![
                0x00, 0x18, 0x02, 0x1F, 0x00, 0x0B, 0x02, 0x1D, 0x02, 0x8B, 0x11
            ])
        );
    }

    #[test]
    fn a_hit_strikes_the_door_only_inside_its_box_with_a_matching_class() {
        let door = TechniqueDoor {
            group: 1,
            area_id: 16,
            position: 0,
            address: String::from("0x08075acc"),
            index: 0,
            type_id: 3,
            mask: 0x0020,
            activation: String::from("0x0002000b"),
            handler: String::from("0x0800421f"),
            handler_kind: String::from("bytecode"),
            program: None,
            footprint: Some([104, 120, 144, 136]),
            solid: true,
            type_word4: None,
        };
        let inside = HitBox {
            x0: 130,
            y0: 112,
            x1: 142,
            y1: 138,
        };
        let outside = HitBox {
            x0: 200,
            y0: 112,
            x1: 212,
            y1: 138,
        };
        assert!(door.struck_by(inside, kamehameha()));
        assert!(!door.struck_by(outside, kamehameha()));
        assert!(!door.struck_by(inside, TECHNIQUE_BLAST_HIT));
    }

    #[test]
    fn every_door_has_a_measured_box_and_the_builder_solidity_flag() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let doors = load_technique_doors(&root).expect("technique-doors.json loads");
        assert!(
            doors.iter().all(|door| door.footprint.is_some()),
            "every one of the 125 doors has a box"
        );
        let solid = doors.iter().filter(|door| door.solid).count();
        assert_eq!(
            solid, 123,
            "two doors have a zero type flag and do not block"
        );
        let open_by_builder: Vec<(u8, u8)> = doors
            .iter()
            .filter(|door| !door.solid)
            .map(|door| (door.group, door.area_id))
            .collect();
        assert_eq!(open_by_builder, vec![(13, 53), (18, 10)]);
    }

    #[test]
    fn only_the_flag_set_and_refresh_programs_run_inline() {
        use crate::bytecode;
        use crate::combat::CombatTables;
        use crate::game_state::GameState;
        use crate::sequence::SequenceSet;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let doors = load_technique_doors(&root).expect("doors");
        let sequences = SequenceSet::from_json(
            &std::fs::read_to_string(root.join("../text/sequences.json")).expect("sequences"),
        )
        .expect("sequence set");
        let combat =
            CombatTables::from_json(&std::fs::read(root.join("combat.json")).expect("combat"))
                .expect("combat tables");
        let state = GameState::new_game(&combat).expect("new game");
        let mut inline = Vec::new();
        for door in doors.iter().filter(|door| door.handler_kind == "bytecode") {
            let bytes = door
                .program_bytes()
                .expect("a bytecode door has its program");
            if bytecode::run_program(&sequences, state.clone(), &bytes).is_inline() {
                inline.push((door.group, door.area_id));
            }
        }
        assert_eq!(inline, vec![(1, 16), (15, 25)]);
    }
}
