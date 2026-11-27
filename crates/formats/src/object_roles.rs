//! The role of each field object type and each list-0 placement (`assets/content/object-roles.json`,
//! written by `tools/object_roles.py` from the component trees and the factories).
//!
//! The roles are read from the evidence the generator used: a volley leaf, the enemy contact gate or the
//! tier node (`0x0802A288`) makes an enemy, the drain leaf makes an effect, the talk-pose gate makes an NPC, and a script
//! trigger with a drawn sprite is an NPC. Pickups have no evidence in the committed content (the
//! item give is script op 147 in package bytecode, not decoded per op), so no entry is a pickup.
//! `docs/re/object-types.md`, section 8, has the counts and the evidence of each rule.

use std::error::Error;
use std::fmt::{Display, Formatter};

use serde::Deserialize;

use crate::area_spawns::{Factory, SpawnEntry};

/// The roles of `docs/re/object-types.md` section 8.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectRole {
    /// Talkable: a scripted object or a field object that reacts to the talk pose.
    Npc,
    /// Attacks the player: a volley or a kind-0 contact sender. Its counter is its HP.
    Enemy,
    /// Decoration: a positioned sprite or a static field object.
    Prop,
    /// An item the player takes. No evidence in the committed content yet.
    Pickup,
    /// A zone or a script trigger without a drawn sprite.
    Trigger,
    /// A projectile or a drain effect (the drain leaf of the volley's shot).
    Effect,
    /// No evidence for a role.
    Unknown,
}

impl ObjectRole {
    /// True for the role that takes the hit formula and the HP counter (`load_objects`).
    pub fn is_enemy(self) -> bool {
        self == Self::Enemy
    }
}

/// One field object type: the role and the evidence the generator recorded.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TypeRole {
    pub index: u16,
    pub role: ObjectRole,
    /// The rule that gave the role (for the report and the tests).
    pub rule: String,
    /// The component (record +0x08) the rule read.
    pub component: u32,
    /// The record's counter maximum (+0x04).
    pub counter_max: u32,
    /// The evidence labels reachable from the component.
    pub evidence: Vec<String>,
    /// Placements in the content (all areas, all activations).
    pub placements: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
struct PlacementRules {
    positioned_sprite: ObjectRole,
    script_trigger_drawn: ObjectRole,
    script_trigger_undrawn: ObjectRole,
    drawn_min_resource_id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct RoleManifest {
    format: String,
    roles: Vec<ObjectRole>,
    placement_rules: PlacementRules,
    types: Vec<TypeRole>,
}

/// The format tag the generator writes.
pub const ROLE_FORMAT: &str = "object-roles-1";

/// The role table: one row per field object type, and the placement rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectRoles {
    types: Vec<TypeRole>,
    rules: PlacementRules,
}

/// Why `object-roles.json` could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleError {
    InvalidManifest(String),
    WrongFormat(String),
    /// A type index is not unique, or the table is not the 150 types of the field object table.
    BadTypeTable {
        count: usize,
    },
}

impl Display for RoleError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidManifest(text) => write!(formatter, "invalid object roles: {text}"),
            Self::WrongFormat(found) => write!(formatter, "unexpected object roles format {found}"),
            Self::BadTypeTable { count } => {
                write!(formatter, "object roles list {count} types, expected 150")
            }
        }
    }
}

impl Error for RoleError {}

/// The number of field object types (`object_types::OBJECT_TYPE_COUNT`).
const TYPE_COUNT: usize = 150;

impl ObjectRoles {
    /// Reads `object-roles.json`.
    ///
    /// # Errors
    /// Fails on bad JSON, another format tag, or a table that is not one row per type.
    pub fn from_json(bytes: &[u8]) -> Result<Self, RoleError> {
        let manifest: RoleManifest = serde_json::from_slice(bytes)
            .map_err(|error| RoleError::InvalidManifest(error.to_string()))?;
        if manifest.format != ROLE_FORMAT {
            return Err(RoleError::WrongFormat(manifest.format));
        }
        if manifest.types.len() != TYPE_COUNT {
            return Err(RoleError::BadTypeTable {
                count: manifest.types.len(),
            });
        }
        let mut seen = [false; TYPE_COUNT];
        for row in &manifest.types {
            let slot = seen
                .get_mut(usize::from(row.index))
                .ok_or(RoleError::BadTypeTable {
                    count: manifest.types.len(),
                })?;
            if *slot {
                return Err(RoleError::BadTypeTable {
                    count: manifest.types.len(),
                });
            }
            *slot = true;
        }
        Ok(Self {
            types: manifest.types,
            rules: manifest.placement_rules,
        })
    }

    /// The row of field object type `index`.
    pub fn type_role(&self, index: u16) -> Option<&TypeRole> {
        self.types.iter().find(|row| row.index == index)
    }

    /// The role of a list-0 placement, from its factory and the ids it carries.
    pub fn role_for_spawn(&self, spawn: &SpawnEntry) -> ObjectRole {
        match spawn.factory {
            Factory::FieldObject => spawn
                .type_index()
                .and_then(|index| u16::try_from(index).ok())
                .and_then(|index| self.type_role(index))
                .map_or(ObjectRole::Unknown, |row| row.role),
            Factory::PositionedSprite => self.rules.positioned_sprite,
            Factory::ParamObject => self.script_trigger_role(spawn.resource_id()),
            Factory::Unknown(_) => ObjectRole::Unknown,
        }
    }

    /// The role of a script trigger by its resource id: a drawn sprite is an NPC, a slot id is a trigger.
    pub fn script_trigger_role(&self, resource_id: Option<u32>) -> ObjectRole {
        match resource_id {
            Some(id) if id >= self.rules.drawn_min_resource_id => self.rules.script_trigger_drawn,
            Some(_) => self.rules.script_trigger_undrawn,
            None => ObjectRole::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area_spawns::SpawnEntry;

    /// A minimal table: the 150 rows, with the roles given for the indices in `roles`.
    fn table(roles: &[(u16, &str)]) -> String {
        let rows: Vec<String> = (0..150_u16)
            .map(|index| {
                let role = roles
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map_or("unknown", |(_, role)| role);
                format!(
                    r#"{{"index":{index},"role":"{role}","rule":"x","component":0,"counter_max":0,"evidence":[],"placements":0}}"#
                )
            })
            .collect();
        format!(
            r#"{{"format":"object-roles-1","roles":["npc","enemy","prop","pickup","trigger","effect","unknown"],
            "placement_rules":{{"positioned_sprite":"prop","script_trigger_drawn":"npc","script_trigger_undrawn":"trigger","drawn_min_resource_id":10}},
            "types":[{}]}}"#,
            rows.join(",")
        )
    }

    fn field_entry(type_index: u32) -> SpawnEntry {
        let mut words = [0_u32; 9];
        words[0] = 0x0800_FD55;
        words[1] = 0;
        words[2] = type_index;
        SpawnEntry {
            address: 0,
            words,
            factory: Factory::FieldObject,
            activation: crate::area_spawns::Activation::Always,
        }
    }

    #[test]
    fn parses_one_row_per_type_and_reads_the_role() {
        let roles =
            ObjectRoles::from_json(table(&[(6, "enemy"), (2, "npc")]).as_bytes()).expect("parses");
        assert_eq!(
            roles.type_role(6).map(|row| row.role),
            Some(ObjectRole::Enemy)
        );
        assert_eq!(
            roles.type_role(2).map(|row| row.role),
            Some(ObjectRole::Npc)
        );
        assert_eq!(
            roles.type_role(0).map(|row| row.role),
            Some(ObjectRole::Unknown)
        );
        assert!(roles.type_role(150).is_none());
    }

    #[test]
    fn a_field_placement_takes_its_type_role() {
        let roles = ObjectRoles::from_json(table(&[(6, "enemy")]).as_bytes()).expect("parses");
        assert_eq!(roles.role_for_spawn(&field_entry(6)), ObjectRole::Enemy);
        assert_eq!(roles.role_for_spawn(&field_entry(7)), ObjectRole::Unknown);
    }

    #[test]
    fn script_triggers_split_by_drawn_sprite_and_positioned_sprites_are_props() {
        let roles = ObjectRoles::from_json(table(&[]).as_bytes()).expect("parses");
        assert_eq!(roles.script_trigger_role(Some(12)), ObjectRole::Npc);
        assert_eq!(roles.script_trigger_role(Some(9)), ObjectRole::Trigger);
        assert_eq!(roles.script_trigger_role(None), ObjectRole::Unknown);
        let mut words = [0_u32; 9];
        words[0] = 0x0801_11A9;
        let positioned = SpawnEntry {
            address: 0,
            words,
            factory: Factory::PositionedSprite,
            activation: crate::area_spawns::Activation::Always,
        };
        assert_eq!(roles.role_for_spawn(&positioned), ObjectRole::Prop);
    }

    #[test]
    fn rejects_another_format_and_a_short_table() {
        let other = table(&[]).replace("object-roles-1", "object-roles-0");
        assert!(matches!(
            ObjectRoles::from_json(other.as_bytes()),
            Err(RoleError::WrongFormat(_))
        ));
        let short = r#"{"format":"object-roles-1","roles":[],
            "placement_rules":{"positioned_sprite":"prop","script_trigger_drawn":"npc","script_trigger_undrawn":"trigger","drawn_min_resource_id":10},
            "types":[]}"#;
        assert!(matches!(
            ObjectRoles::from_json(short.as_bytes()),
            Err(RoleError::BadTypeTable { count: 0 })
        ));
    }

    #[test]
    fn the_committed_table_loads_with_the_known_enemies() {
        let bytes = include_bytes!("../../../assets/content/object-roles.json");
        let roles = ObjectRoles::from_json(bytes).expect("the committed table parses");
        assert_eq!(
            roles.type_role(6).map(|row| row.role),
            Some(ObjectRole::Enemy)
        );
        assert_eq!(
            roles.type_role(13).map(|row| row.role),
            Some(ObjectRole::Enemy)
        );
        assert_eq!(
            roles.type_role(24).map(|row| row.role),
            Some(ObjectRole::Effect)
        );
        assert!(roles.type_role(13).is_some_and(|row| row.role.is_enemy()));
        for census_enemy in [8, 89] {
            let row = roles
                .type_role(census_enemy)
                .expect("the census types are in the table");
            assert_eq!(row.role, ObjectRole::Enemy, "type {census_enemy}");
            assert!(
                row.evidence.iter().any(|label| label == "census_class"),
                "type {census_enemy} carries the census evidence"
            );
        }
        // Type 2 has the talk-pose gate and a counter. Its tree also reaches the tier node through the proximity
        // gate, the object-proximity gate, a random gate and a sequence (an attack, not a talk), so it is an enemy.
        let attacker = roles.type_role(2).expect("type 2 is in the table");
        assert_eq!(attacker.role, ObjectRole::Enemy);
        assert!(
            attacker.evidence.iter().any(|label| label == "tier_attack"),
            "type 2 carries the tier-node evidence"
        );
    }

    /// Types 10 and 21 both reach the tier node and the talk-pose gate. The emulator showed type 10 talking
    /// and never hurting the player (`TALK_VERIFIED_NPC_TYPES`), so it is an npc. Type 21 attacks (the
    /// emulator, area 15/3 and 15/11), so it stays an enemy.
    #[test]
    fn the_talk_verified_type_10_is_an_npc_and_the_attacking_type_21_stays_an_enemy() {
        let bytes = include_bytes!("../../../assets/content/object-roles.json");
        let roles = ObjectRoles::from_json(bytes).expect("the committed table parses");
        let talker = roles.type_role(10).expect("type 10 is in the table");
        assert_eq!(talker.role, ObjectRole::Npc);
        assert!(
            talker.evidence.iter().any(|label| label == "emulator_talk"),
            "type 10 carries the emulator evidence"
        );
        let attacker = roles.type_role(21).expect("type 21 is in the table");
        assert_eq!(attacker.role, ObjectRole::Enemy);
        assert!(
            attacker.evidence.iter().any(|label| label == "tier_attack"),
            "type 21 carries the tier-node evidence"
        );
    }
}
