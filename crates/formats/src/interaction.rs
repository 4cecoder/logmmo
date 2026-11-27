//! Talk and examine: the player's front box, and the script triggers that answer it. The rule is
//! from `FUN_08012A24` (the A-press query), `FUN_08017CE2` (the trigger's message handler) and the
//! front-box table at `0x083C33F8`; see `docs/re/interaction.md` for the evidence and the open
//! points. The data is `assets/content/talk.json`, written by `tools/extract_talk.py`.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// The talk manifest, in the content directory.
pub const MANIFEST_NAME: &str = "talk.json";

/// The derived talk actor commands, in the content directory (`talk-walkers.json`, written by the
/// `talk-walkers` binary from dry runs of each talk package).
pub const WALKERS_NAME: &str = "talk-walkers.json";

/// The accessors that move an actor on the field: walks (68, 73, 80, 95, 96, 97) and the placement
/// (93). A talk trigger whose package sends one of them to its own slot walks its NPC
/// (`docs/re/story-harness.md`, "Talk NPCs: the rule").
pub const MOVING_ACCESSORS: &[u8] = &[68, 73, 80, 93, 95, 96, 97];

/// The front box of each facing (`S + 20 + 16 * facing`, read from the ROM). Boxes are relative to
/// the player's pixel position and use `[x0, y0, x1, y1)` edges as the game's overlap test does.
/// Facing 0 extends down (+y); the other facing names are **inferred** from the shapes.
pub const FRONT_BOXES: [Rect; 4] = [
    Rect::new(0, 0, 16, 24),
    Rect::new(0, -16, 16, 8),
    Rect::new(-16, -8, 16, 8),
    Rect::new(0, -8, 32, 8),
];

/// A rectangle in pixels, `x0 <= x1` and `y0 <= y1` as the game stores them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// The rectangle moved by `(dx, dy)`.
    #[must_use]
    pub const fn offset(self, dx: i32, dy: i32) -> Self {
        Self::new(self.x0 + dx, self.y0 + dy, self.x1 + dx, self.y1 + dy)
    }

    /// The overlap test of `FUN_08017CE2`: strict on all four sides, so rectangles that only touch
    /// along an edge do not overlap.
    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }
}

/// The front box of the player at `position` (pixels) facing `facing`. `None` for a facing past
/// the four-entry table. The query is a rectangle, not a single point (**confirmed**: the
/// broadcast takes a rectangle).
#[must_use]
pub fn front_point(position: (i32, i32), facing: u8) -> Option<Rect> {
    let front = FRONT_BOXES.get(usize::from(facing))?;
    Some(front.offset(position.0, position.1))
}

/// The facing an answering NPC takes: the player's facing xor 1 (`FUN_08017CE2`, **confirmed**).
#[must_use]
pub const fn facing_after_talk(player_facing: u8) -> u8 {
    player_facing ^ 1
}

/// The activation kind of a talk trigger (list 0 entry +0x04, `FUN_08004784`). Only `Always` is
/// known to be active without evaluating the flags or a bytecode result, which this port does not
/// do yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Activation {
    Always,
    Never,
    Flag,
    Script,
}

/// An actor command a talk package appends to the trigger's own slot (`talk-walkers.json`).
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct OwnCommand {
    pub accessor: u8,
    pub values: Vec<i32>,
}

/// One trigger's box and the sequence package it starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TalkBox {
    pub rect: Rect,
    pub package: u16,
    /// The trigger's resource id: the sprite and the actor slot of its NPC, when the manifest names
    /// one. The slot is the resource id (`docs/re/cutscene-actors.md`, slots of 10 and up).
    pub resource_id: Option<u16>,
    /// The commands the trigger's package sends to the slot `resource_id` (empty when none).
    pub own_commands: Vec<OwnCommand>,
    pub script_address: u32,
    pub activation: Activation,
    /// The entry's raw activation word (`FUN_08004784`), for callers that evaluate flags; decode
    /// it with `transitions::Activation::from_word`.
    pub activation_word: u32,
    pub list_index: usize,
}

/// The trigger that answers a front box: the sequence package to start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TalkTarget {
    pub package: u16,
    pub script_address: u32,
    pub list_index: usize,
}

/// The first box, in the game's order, that overlaps the front box. The game walks the object
/// list from the last entry to the first and stops at the first answer (`FUN_08011C70`, the loop
/// direction **confirmed**; the registration order of the list is **inferred** from the spawn
/// order). The caller passes only the boxes that should be active.
#[must_use]
pub fn find_talk_target(front: Rect, boxes: &[TalkBox]) -> Option<TalkTarget> {
    boxes.iter().rev().find_map(|talk| {
        talk.rect.overlaps(front).then_some(TalkTarget {
            package: talk.package,
            script_address: talk.script_address,
            list_index: talk.list_index,
        })
    })
}

#[derive(Debug)]
pub enum TalkError {
    Io(std::io::Error),
    Manifest(serde_json::Error),
    Row { index: usize, message: String },
}

impl fmt::Display for TalkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "reading the talk manifest: {error}"),
            Self::Manifest(error) => write!(f, "parsing the talk manifest: {error}"),
            Self::Row { index, message } => write!(f, "talk trigger {index}: {message}"),
        }
    }
}

impl std::error::Error for TalkError {}

impl From<std::io::Error> for TalkError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for TalkError {
    fn from(error: serde_json::Error) -> Self {
        Self::Manifest(error)
    }
}

#[derive(Deserialize)]
struct ManifestRaw {
    triggers: Vec<TriggerRaw>,
}

/// The derived file: the own-slot commands of the talk triggers whose packages send any.
#[derive(Deserialize, Serialize)]
pub struct WalkersFile {
    pub format: String,
    pub source: String,
    pub triggers: Vec<WalkerRecord>,
}

/// One talk trigger's own-slot commands, keyed by its area, list index, package and resource id.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct WalkerRecord {
    pub group: u8,
    pub area_id: u8,
    pub list_index: usize,
    pub package: u16,
    pub resource_id: u16,
    pub commands: Vec<OwnCommand>,
}

#[derive(Deserialize)]
struct TriggerRaw {
    group: u8,
    area_id: u8,
    list_index: usize,
    position: [i32; 2],
    footprint: Option<[i32; 2]>,
    package: u16,
    #[serde(default)]
    resource_id: Option<u16>,
    script_address: u32,
    activation: ActivationRaw,
}

#[derive(Deserialize)]
struct ActivationRaw {
    kind: Activation,
    #[serde(default)]
    raw: u32,
}

/// The talk triggers of every area, keyed by `(group, area_id)`. Triggers whose sprite profile
/// was not read (resource id below 10) are left out; there are 3 of them in the content.
#[derive(Debug, Default)]
pub struct TalkTable {
    areas: BTreeMap<(u8, u8), Vec<TalkBox>>,
}

impl TalkBox {
    /// Whether the trigger's package moves its own slot's actor (a walk or a placement).
    #[must_use]
    pub fn walks(&self) -> bool {
        self.own_commands
            .iter()
            .any(|command| MOVING_ACCESSORS.contains(&command.accessor))
    }
}

impl TalkTable {
    /// Reads `talk.json` and `talk-walkers.json` from the content directory.
    ///
    /// # Errors
    /// Fails when a file cannot be read or parsed, a box has an unusable footprint, or a walker
    /// record names no box.
    pub fn load(content_root: &Path) -> Result<Self, TalkError> {
        let mut table = Self::from_json(&fs::read_to_string(content_root.join(MANIFEST_NAME))?)?;
        table.apply_walkers(&fs::read_to_string(content_root.join(WALKERS_NAME))?)?;
        Ok(table)
    }

    /// Attaches the own-slot commands of `talk-walkers.json` to their boxes. A record is matched by
    /// its area, its list index, its package and its resource id.
    ///
    /// # Errors
    /// Fails on malformed JSON, or a record that names no box of the table.
    pub fn apply_walkers(&mut self, text: &str) -> Result<(), TalkError> {
        let file: WalkersFile = serde_json::from_str(text)?;
        for (index, record) in file.triggers.into_iter().enumerate() {
            let talk = self
                .areas
                .get_mut(&(record.group, record.area_id))
                .and_then(|boxes| {
                    boxes.iter_mut().find(|talk| {
                        talk.list_index == record.list_index
                            && talk.package == record.package
                            && talk.resource_id == Some(record.resource_id)
                    })
                })
                .ok_or_else(|| TalkError::Row {
                    index,
                    message: format!(
                        "no talk box at area ({}, {}) list {} package {}",
                        record.group, record.area_id, record.list_index, record.package
                    ),
                })?;
            talk.own_commands = record.commands;
        }
        Ok(())
    }

    /// Every box with its area, in area order (`(group, area_id)`, then list order).
    pub fn all_boxes(&self) -> impl Iterator<Item = ((u8, u8), &TalkBox)> {
        self.areas
            .iter()
            .flat_map(|(area, boxes)| boxes.iter().map(move |talk| (*area, talk)))
    }

    /// Parses the manifest text.
    ///
    /// # Errors
    /// Fails on malformed JSON or a negative footprint.
    pub fn from_json(text: &str) -> Result<Self, TalkError> {
        let manifest: ManifestRaw = serde_json::from_str(text)?;
        let mut areas: BTreeMap<(u8, u8), Vec<TalkBox>> = BTreeMap::new();
        for (index, raw) in manifest.triggers.into_iter().enumerate() {
            let Some([width, height]) = raw.footprint else {
                continue;
            };
            if width < 0 || height < 0 {
                return Err(TalkError::Row {
                    index,
                    message: format!("negative footprint {width}x{height}"),
                });
            }
            let [x, y] = raw.position;
            let rect = Rect::new(x, y, x + width, y + height);
            areas
                .entry((raw.group, raw.area_id))
                .or_default()
                .push(TalkBox {
                    rect,
                    package: raw.package,
                    resource_id: raw.resource_id,
                    own_commands: Vec::new(),
                    script_address: raw.script_address,
                    activation: raw.activation.kind,
                    activation_word: raw.activation.raw,
                    list_index: raw.list_index,
                });
        }
        Ok(Self { areas })
    }

    /// The walking talk triggers of an area: a box that names a resource id and whose package
    /// moves that slot (`TalkBox::walks`).
    #[must_use]
    pub fn walking_npcs(&self, group: u8, area_id: u8) -> Vec<&TalkBox> {
        self.boxes(group, area_id)
            .iter()
            .filter(|talk| talk.resource_id.is_some() && talk.walks())
            .collect()
    }

    /// The boxes of an area, in list order (empty when the area has none).
    #[must_use]
    pub fn boxes(&self, group: u8, area_id: u8) -> &[TalkBox] {
        self.areas.get(&(group, area_id)).map_or(&[], Vec::as_slice)
    }

    /// The number of boxes in all areas.
    #[must_use]
    pub fn len(&self) -> usize {
        self.areas.values().map(Vec::len).sum()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content")
    }

    #[test]
    fn front_boxes_match_the_rom_table() {
        assert_eq!(front_point((100, 50), 0), Some(Rect::new(100, 50, 116, 74)));
        assert_eq!(front_point((100, 50), 1), Some(Rect::new(100, 34, 116, 58)));
        assert_eq!(front_point((100, 50), 2), Some(Rect::new(84, 42, 116, 58)));
        assert_eq!(front_point((100, 50), 3), Some(Rect::new(100, 42, 132, 58)));
        assert_eq!(front_point((100, 50), 4), None);
    }

    #[test]
    fn overlap_is_strict_on_every_side() {
        let front = Rect::new(10, 10, 20, 20);
        assert!(front.overlaps(Rect::new(19, 19, 30, 30)));
        assert!(
            !front.overlaps(Rect::new(20, 10, 30, 20)),
            "touching the right edge"
        );
        assert!(
            !front.overlaps(Rect::new(0, 0, 10, 10)),
            "touching the top-left corner"
        );
        assert!(
            !front.overlaps(Rect::new(10, 20, 20, 30)),
            "touching the bottom edge"
        );
    }

    #[test]
    fn talk_answers_with_the_last_overlapping_box() {
        let boxes = [
            talk_box(Rect::new(0, 0, 50, 50), 1, 0),
            talk_box(Rect::new(0, 0, 50, 50), 2, 1),
            talk_box(Rect::new(200, 0, 210, 10), 3, 2),
        ];
        let front = Rect::new(10, 10, 26, 34);
        let target = find_talk_target(front, &boxes);
        assert_eq!(target.map(|t| t.package), Some(2));
        assert_eq!(target.map(|t| t.list_index), Some(1));
    }

    #[test]
    fn npc_turns_to_face_the_player() {
        assert_eq!(facing_after_talk(0), 1);
        assert_eq!(facing_after_talk(3), 2);
    }

    #[test]
    fn snake_way_npc_answers_from_the_front_and_not_from_behind() {
        let table = TalkTable::load(&content_root()).expect("talk.json loads");
        let boxes = table.boxes(1, 1);
        let trigger = boxes
            .iter()
            .find(|talk| talk.package == 41)
            .expect("Snake Way has the package 41 trigger");
        assert_eq!(trigger.rect, Rect::new(80, 192, 96, 200));
        assert_eq!(trigger.script_address, 0x0878_068C);

        let player = (80, 176);
        let facing_npc = front_point(player, 0).expect("facing 0 exists");
        let hit = find_talk_target(facing_npc, boxes).expect("facing the NPC finds it");
        assert_eq!(hit.package, 41);
        assert_eq!(hit.script_address, trigger.script_address);

        let facing_away = front_point(player, 1).expect("facing 1 exists");
        assert_eq!(find_talk_target(facing_away, boxes), None);
    }

    #[test]
    fn the_derived_walkers_are_the_nine_talk_npcs_that_move_their_slot() {
        let table = TalkTable::load(&content_root()).expect("talk.json and talk-walkers.json load");
        let walkers: Vec<(u8, u8, u16)> = table
            .all_boxes()
            .filter(|(_, talk)| talk.walks())
            .map(|((group, area_id), talk)| (group, area_id, talk.package))
            .collect();
        assert_eq!(walkers.len(), 9, "{walkers:?}");
        assert_eq!(table.walking_npcs(1, 3).len(), 1, "the (1, 3) door guard");
    }

    #[test]
    fn the_door_guard_walks_and_the_plane_guard_of_area_1_4_does_not() {
        let table = TalkTable::load(&content_root()).expect("talk.json and talk-walkers.json load");
        let guard = table
            .boxes(1, 3)
            .iter()
            .find(|talk| talk.resource_id == Some(304))
            .expect("(1, 3) has the guard");
        assert!(guard.walks());
        assert_eq!(guard.own_commands.first().map(|c| c.accessor), Some(96));
        let plane = table
            .boxes(1, 4)
            .iter()
            .find(|talk| talk.package == 65)
            .expect("(1, 4) has talk trigger 3, package 65");
        assert_eq!(plane.resource_id, Some(304));
        assert!(
            !plane.walks(),
            "package 65 is one text line (\"The Higher Plane is on the other dock\")"
        );
    }

    #[test]
    fn a_walker_record_must_name_a_talk_box() {
        let mut table = TalkTable::from_json(
            &fs::read_to_string(content_root().join(MANIFEST_NAME)).expect("talk.json reads"),
        )
        .expect("talk.json parses");
        let text = r#"{"format":"talk-walkers-1","source":"","triggers":[{"group":9,"area_id":9,"list_index":0,"package":1,"resource_id":10,"commands":[]}]}"#;
        assert!(table.apply_walkers(text).is_err());
    }

    #[test]
    fn content_talk_table_has_every_footprinted_trigger() {
        let table = TalkTable::load(&content_root()).expect("talk.json loads");
        assert_eq!(table.len(), 188);
        assert!(!table.is_empty());
        assert!(table.boxes(0, 0).is_empty());
    }

    fn talk_box(rect: Rect, package: u16, list_index: usize) -> TalkBox {
        TalkBox {
            rect,
            package,
            resource_id: None,
            own_commands: Vec::new(),
            script_address: 0x0877_0000 + u32::from(package),
            activation: Activation::Always,
            activation_word: 0,
            list_index,
        }
    }
}
