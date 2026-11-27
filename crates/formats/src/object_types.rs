//! The field object type table: 150 records of 0x1C bytes at `0x08711274`, one per type index that
//! a list-0 spawn entry (`area_spawns`) names at entry +0x08 under the factory `0x0800FD55`. The
//! records are read from `assets/content/rom-content.json` (key `object_types`), never from the ROM.
//! Layout, factories and evidence are in `docs/re/object-types.md`.

use std::error::Error;
use std::fmt::{Display, Formatter};

use serde::Deserialize;

use crate::area_spawns::{Factory, SpawnEntry};
use crate::behaviour::{ProfileTierWords, tier_from_profile};

pub const OBJECT_TYPE_TABLE_ADDRESS: u32 = 0x0871_1274;
pub const OBJECT_TYPE_RECORD_SIZE: usize = 0x1C;
pub const OBJECT_TYPE_COUNT: usize = 150;
/// The 8-byte component table indexed by record +0x08 (`FUN_0800AA9C`). Not parsed here.
pub const COMPONENT_TABLE_ADDRESS: u32 = 0x0870_F514;
/// The counter stored at object +0x28C is `counter_max << COUNTER_SHIFT` (`FUN_0800F68C`).
pub const COUNTER_SHIFT: u32 = 10;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ObjectTypeError {
    InvalidManifest(String),
    BadHex { offset: usize },
    WrongRecordSize { expected: usize, actual: usize },
    WrongLength { expected: usize, actual: usize },
    CountMismatch { expected: usize, actual: usize },
    TooManyRecords(usize),
}

impl Display for ObjectTypeError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidManifest(reason) => {
                write!(formatter, "object type manifest is invalid: {reason}")
            }
            Self::BadHex { offset } => {
                write!(formatter, "object type table has bad hex at byte {offset}")
            }
            Self::WrongRecordSize { expected, actual } => write!(
                formatter,
                "object type record size is {actual}, expected {expected}"
            ),
            Self::WrongLength { expected, actual } => write!(
                formatter,
                "object type table is {actual} bytes, expected {expected}"
            ),
            Self::TooManyRecords(count) => {
                write!(formatter, "object type table has {count} records, too many")
            }
            Self::CountMismatch { expected, actual } => write!(
                formatter,
                "object type table has {actual} records, expected {expected}"
            ),
        }
    }
}

impl Error for ObjectTypeError {}

/// The `object_types` key of `rom-content.json`, as `tools/extract_content.py` writes it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ObjectTypeSource {
    pub address: String,
    pub record_size: usize,
    pub count: usize,
    pub raw_hex: String,
}

#[derive(Deserialize)]
struct ObjectTypeManifest {
    object_types: ObjectTypeSource,
}

/// The combat-stat bytes the factory copies into the object (`FUN_0800E754`): record +0x0D, +0x0E,
/// +0x0F, +0x10 and +0x11 go to object +0x1B0, +0x1B2, +0x1B4 (and +0x1B6), +0x1B8 and +0x1B9.
/// Their names are the damage formula's inputs in `FUN_0800E9D8`; the stat meanings are **inferred**.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CombatStats {
    pub stat_0d: u8,
    pub stat_0e: u8,
    pub stat_0f: u8,
    pub stat_10: u8,
    pub stat_11: u8,
}

/// One 0x1C-byte record. Word fields are little-endian. Offsets are record offsets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObjectType {
    pub index: u16,
    /// +0x00. Not read by the factory chain (`FUN_0800F68C`, `FUN_0800E754`, `FUN_0800FD74`).
    pub header: u32,
    /// +0x04. Scaled by `COUNTER_SHIFT` into the object counter at +0x28C; the clamp is
    /// `FUN_0800FA80`. Zero means the record has no counter (see `has_counter`).
    pub counter_max: u32,
    /// +0x08. Index of an 8-byte entry in the component table at `COMPONENT_TABLE_ADDRESS`.
    pub component: u32,
    /// +0x0C. Not read by the factory chain.
    pub unread_0c: u8,
    pub stats: CombatStats,
    /// +0x14. Pointer to a descriptor; the word at descriptor +0x08 is called when the counter
    /// reaches zero (`FUN_0800FA2A`). The descriptor's target is not decoded.
    pub descriptor: u32,
    /// +0x18. Pointer, not read by the factory chain.
    pub link: u32,
}

impl ObjectType {
    pub fn parse(index: u16, bytes: &[u8]) -> Result<Self, ObjectTypeError> {
        let record: &[u8; OBJECT_TYPE_RECORD_SIZE] =
            bytes
                .try_into()
                .map_err(|_| ObjectTypeError::WrongRecordSize {
                    expected: OBJECT_TYPE_RECORD_SIZE,
                    actual: bytes.len(),
                })?;
        Ok(Self {
            index,
            header: word(record, 0x00),
            counter_max: word(record, 0x04),
            component: word(record, 0x08),
            unread_0c: record[0x0C],
            stats: CombatStats {
                stat_0d: record[0x0D],
                stat_0e: record[0x0E],
                stat_0f: record[0x0F],
                stat_10: record[0x10],
                stat_11: record[0x11],
            },
            descriptor: word(record, 0x14),
            link: word(record, 0x18),
        })
    }

    /// True when the record has a nonzero counter. Objects without one are never reduced by
    /// `FUN_0800FA2A`.
    pub fn has_counter(&self) -> bool {
        self.counter_max != 0
    }

    /// The counter the object starts with: `counter_max << COUNTER_SHIFT`. None on overflow.
    pub fn counter_start(&self) -> Option<u32> {
        self.counter_max.checked_mul(1 << COUNTER_SHIFT)
    }
}

fn word(record: &[u8; OBJECT_TYPE_RECORD_SIZE], offset: usize) -> u32 {
    let mut value = [0u8; 4];
    value.copy_from_slice(&record[offset..offset + 4]);
    u32::from_le_bytes(value)
}

/// Parses the whole table from its raw bytes. The length must be exactly `OBJECT_TYPE_COUNT`
/// records.
pub fn parse_object_type_table(bytes: &[u8]) -> Result<Vec<ObjectType>, ObjectTypeError> {
    let expected = OBJECT_TYPE_RECORD_SIZE * OBJECT_TYPE_COUNT;
    if bytes.len() != expected {
        return Err(ObjectTypeError::WrongLength {
            expected,
            actual: bytes.len(),
        });
    }
    let (records, _) = bytes.as_chunks::<OBJECT_TYPE_RECORD_SIZE>();
    records
        .iter()
        .enumerate()
        .map(|(index, record)| {
            let index =
                u16::try_from(index).map_err(|_| ObjectTypeError::TooManyRecords(records.len()))?;
            ObjectType::parse(index, record)
        })
        .collect()
}

/// Reads the `object_types` key from the content manifest bytes and parses the table.
pub fn load_object_types(manifest: &[u8]) -> Result<Vec<ObjectType>, ObjectTypeError> {
    let parsed: ObjectTypeManifest = serde_json::from_slice(manifest)
        .map_err(|error| ObjectTypeError::InvalidManifest(error.to_string()))?;
    let source = parsed.object_types;
    if source.record_size != OBJECT_TYPE_RECORD_SIZE {
        return Err(ObjectTypeError::WrongRecordSize {
            expected: OBJECT_TYPE_RECORD_SIZE,
            actual: source.record_size,
        });
    }
    if source.count != OBJECT_TYPE_COUNT {
        return Err(ObjectTypeError::CountMismatch {
            expected: OBJECT_TYPE_COUNT,
            actual: source.count,
        });
    }
    let bytes = decode_hex(&source.raw_hex)?;
    parse_object_type_table(&bytes)
}

/// The record a spawn entry selects: its type index (entry +0x08) into the table. None for the
/// other two factories, which do not read this table.
pub fn type_for_spawn<'table>(
    types: &'table [ObjectType],
    entry: &SpawnEntry,
) -> Option<&'table ObjectType> {
    let index = usize::try_from(entry.type_index()?).ok()?;
    types.get(index)
}

/// What a list-0 factory builds, as far as the code read shows. **Confirmed** for the factory
/// chains; the meaning of each role for the game is in `docs/re/object-types.md`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacementRole {
    /// `0x0800FD55`: an object with a type record (this table), a sprite id and a position.
    TypedField,
    /// `0x080111A9`: a positioned sprite with a sprite id and a position. No type record.
    PositionedSprite,
    /// `0x08017DA3`: a rectangle trigger that runs the script at entry +0x0C when touched.
    ScriptTrigger,
    Unknown(u32),
}

pub fn placement_role(factory: Factory) -> PlacementRole {
    match factory {
        Factory::FieldObject => PlacementRole::TypedField,
        Factory::PositionedSprite => PlacementRole::PositionedSprite,
        Factory::ParamObject => PlacementRole::ScriptTrigger,
        Factory::Unknown(raw) => PlacementRole::Unknown(raw),
    }
}

/// Sprite profiles in the table at `OBJECT_PROFILE_TABLE_ADDRESS` (0x086B6BDC).
pub const OBJECT_PROFILE_TABLE_ADDRESS: u32 = 0x086B_6BDC;
pub const OBJECT_PROFILE_COUNT: usize = 297;
/// A resource id of this value and up selects profile `id - OBJECT_PROFILE_RESOURCE_BASE`
/// (`FUN_08000158`, confirmed). Lower ids index the current area's sprite slots (not decoded).
pub const OBJECT_PROFILE_RESOURCE_BASE: u32 = 10;

/// The sprite profile index for a resource id. None for ids below 10 and for ids past the table.
pub fn profile_index_for_resource(resource_id: u32) -> Option<u32> {
    let index = resource_id.checked_sub(OBJECT_PROFILE_RESOURCE_BASE)?;
    let in_table = usize::try_from(index).is_ok_and(|index| index < OBJECT_PROFILE_COUNT);
    in_table.then_some(index)
}

/// The sprite profile a list-0 spawn entry draws, from its resource id (entry +0x10 for field
/// and parameter objects, +0x0C for positioned sprites). None for the other factories.
pub fn spawn_profile_index(entry: &SpawnEntry) -> Option<u32> {
    entry.resource_id().and_then(profile_index_for_resource)
}

/// How a component node is built, from its constructor (`FUN_0801920E`, `FUN_08018F90`,
/// `FUN_0801890A`). Other constructors are kept as `Unknown` (their bodies are not decoded).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeKind {
    /// Constructor `0x0801920E`, vtable `0x0804A710`. Children at `+0x10`, count at `+0x0C`.
    Composite,
    /// Constructor `0x08018F90`, vtable `0x0804AAF4`. Runs its children in order.
    Sequence,
    /// Constructor `0x0801890A`, vtable `0x0804BC98`. Its value at `+0x0C` is a component index
    /// the owner pushes (`FUN_0800AA4A` through the owner's vtable slot 26).
    PushState,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComponentNode {
    pub address: u32,
    pub ctor: u32,
    pub kind: NodeKind,
    /// The component index a `PushState` node pushes.
    pub state: Option<u32>,
    pub children: Vec<ComponentNode>,
}

impl ComponentNode {
    /// Every component index a `PushState` node in this tree names.
    pub fn pushed_states(&self) -> Vec<u32> {
        let mut states: Vec<u32> = self.state.into_iter().collect();
        for child in &self.children {
            states.extend(child.pushed_states());
        }
        states
    }
}

/// One 8-byte entry of the component table at `COMPONENT_TABLE_ADDRESS`: the root node
/// constructor descriptor and the handler descriptor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComponentEntry {
    pub index: u32,
    pub address: u32,
    pub root: u32,
    pub handler: u32,
    pub tree: ComponentNode,
}

/// One sprite a type's placements use, with the profile it selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpriteUse {
    pub resource_id: u32,
    pub profile_index: Option<u32>,
    pub placements: u32,
}

/// A type record's sprite and behaviour links, from the placements that use it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypeSprite {
    pub type_index: u16,
    pub placements: u32,
    /// The most used resource id and its profile (None when unused or below 10).
    pub resource_id: Option<u32>,
    pub profile_index: Option<u32>,
    pub sprites: Vec<SpriteUse>,
    /// Record +0x08: the component index of the type's initial state.
    pub component: u32,
    /// Record +0x14: the descriptor pointer, and the word at its +0x08 (the counter-zero callback).
    pub descriptor: Option<u32>,
    pub descriptor_callback: Option<u32>,
}

/// A positioned sprite (factory `0x080111A9`) and the profile its resource id selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PositionedSprite {
    pub group: u32,
    pub area_id: u32,
    pub entry_address: u32,
    pub resource_id: u32,
    pub profile_index: Option<u32>,
    pub x: u16,
    pub y: u16,
}

/// The `object_sprites` key of `rom-content.json`, as `tools/extract_content.py` writes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectSprites {
    pub types: Vec<TypeSprite>,
    pub positioned: Vec<PositionedSprite>,
    pub components: Vec<ComponentEntry>,
    /// The bytes the tier constructor reads from each sprite profile, by profile index (`None` for a null
    /// profile pointer). Empty when the manifest has no `tier_words`.
    pub profile_tiers: Vec<Option<ProfileTierWords>>,
    /// The sprite box of each facing of each profile, as offsets from the object's position. Empty when the
    /// manifest has no `sprite_boxes`.
    pub profile_sprite_boxes: Vec<Option<[[i32; 4]; 4]>>,
    /// The keyframe count of the tier attack slots 4, 5 and 6 of each profile (word 0 of each frame table, the
    /// count the animation state compares against; `None` for a slot the profile lacks). Empty when the manifest
    /// has no `attack_keyframes`.
    pub profile_attack_keyframes: Vec<Option<[Option<u32>; 3]>>,
}

impl ObjectSprites {
    /// A table with only the per-profile records (no types or components), for tools and tests.
    pub fn from_profiles(
        profile_tiers: Vec<Option<ProfileTierWords>>,
        profile_sprite_boxes: Vec<Option<[[i32; 4]; 4]>>,
        profile_attack_keyframes: Vec<Option<[Option<u32>; 3]>>,
    ) -> Self {
        Self {
            types: Vec::new(),
            positioned: Vec::new(),
            components: Vec::new(),
            profile_tiers,
            profile_sprite_boxes,
            profile_attack_keyframes,
        }
    }

    /// The sprite box offsets of a profile by facing, or `None` when the manifest has none for it.
    pub fn sprite_boxes(&self, profile: usize) -> Option<[[i32; 4]; 4]> {
        self.profile_sprite_boxes.get(profile).copied().flatten()
    }

    /// The keyframe count of tier attack slot `slot` (4 to 6) of a profile, or `None` when the profile has no
    /// such slot (**confirmed** from the frame table layout; the count is `table[0]`).
    pub fn attack_keyframes(&self, profile: usize, slot: u32) -> Option<u32> {
        let index = usize::try_from(slot.checked_sub(4)?).ok()?;
        self.profile_attack_keyframes
            .get(profile)
            .copied()
            .flatten()
            .and_then(|counts| counts.get(index).copied().flatten())
    }

    /// The attack tier of a sprite profile (`0x0802A288`), or `None` when the profile has no tier bytes.
    pub fn attack_tier(&self, profile: usize) -> Option<u8> {
        self.profile_tiers
            .get(profile)
            .copied()
            .flatten()
            .map(tier_from_profile)
    }

    pub fn type_sprite(&self, index: u16) -> Option<&TypeSprite> {
        self.types.get(usize::from(index))
    }

    pub fn component(&self, index: u32) -> Option<&ComponentEntry> {
        self.components.iter().find(|entry| entry.index == index)
    }

    /// The profile of the positioned sprite at a list-0 entry address.
    pub fn positioned_profile(&self, entry_address: u32) -> Option<u32> {
        self.positioned
            .iter()
            .find(|sprite| sprite.entry_address == entry_address)
            .and_then(|sprite| sprite.profile_index)
    }
}

#[derive(Deserialize)]
struct ObjectSpritesManifest {
    object_sprites: ObjectSpritesSource,
}

#[derive(Deserialize)]
struct ObjectSpritesSource {
    profile_table: ProfileTableSource,
    types: Vec<TypeSpriteSource>,
    positioned: Vec<PositionedSource>,
    components: Vec<ComponentSource>,
}

#[derive(Deserialize)]
struct ProfileTableSource {
    address: String,
    count: usize,
    resource_id_base: u32,
    /// Per profile: byte 0 and the words at +0x64, +0x68, +0x6C (`tools/extract_content.py`).
    #[serde(default)]
    tier_words: Vec<Option<[u32; 4]>>,
    /// Per profile and facing: the sprite box `[x0, y0, x1, y1]` offsets from the position (`FUN_0800FE78`).
    #[serde(default)]
    sprite_boxes: Vec<Option<[[i32; 4]; 4]>>,
    /// Per profile: the keyframe counts of slots 4, 5 and 6, `null` for a missing slot (`tools/extract_content.py`).
    #[serde(default)]
    attack_keyframes: Vec<Option<[Option<u32>; 3]>>,
}

#[derive(Deserialize)]
struct SpriteUseSource {
    resource_id: u32,
    profile_index: Option<u32>,
    placements: u32,
}

#[derive(Deserialize)]
struct TypeSpriteSource {
    type_index: u16,
    placements: u32,
    resource_id: Option<u32>,
    profile_index: Option<u32>,
    sprites: Vec<SpriteUseSource>,
    component: u32,
    descriptor: Option<String>,
    descriptor_callback: Option<String>,
}

#[derive(Deserialize)]
struct PositionedSource {
    group: u32,
    area_id: u32,
    entry_address: String,
    resource_id: u32,
    profile_index: Option<u32>,
    x: u16,
    y: u16,
}

#[derive(Deserialize)]
struct ComponentSource {
    index: u32,
    address: String,
    root: String,
    handler: String,
    tree: NodeSource,
}

#[derive(Deserialize)]
struct NodeSource {
    address: String,
    ctor: String,
    kind: String,
    state: Option<u32>,
    #[serde(default)]
    children: Vec<NodeSource>,
}

fn parse_address(text: &str) -> Result<u32, ObjectTypeError> {
    text.strip_prefix("0x")
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .ok_or_else(|| ObjectTypeError::InvalidManifest(format!("bad address {text}")))
}

fn parse_optional_address(text: Option<&str>) -> Result<Option<u32>, ObjectTypeError> {
    text.map(parse_address).transpose()
}

fn profile_tier_words(words: [u32; 4]) -> Result<ProfileTierWords, ObjectTypeError> {
    let byte0 = u8::try_from(words[0]).map_err(|_| {
        ObjectTypeError::InvalidManifest(format!("profile byte 0 {} is not a byte", words[0]))
    })?;
    Ok(ProfileTierWords {
        byte0,
        word_64: words[1],
        word_68: words[2],
        word_6c: words[3],
    })
}

fn node_kind(text: &str) -> NodeKind {
    match text {
        "composite" => NodeKind::Composite,
        "sequence" => NodeKind::Sequence,
        "push_state" => NodeKind::PushState,
        _ => NodeKind::Unknown,
    }
}

impl NodeSource {
    fn into_node(self) -> Result<ComponentNode, ObjectTypeError> {
        Ok(ComponentNode {
            address: parse_address(&self.address)?,
            ctor: parse_address(&self.ctor)?,
            kind: node_kind(&self.kind),
            state: self.state,
            children: self
                .children
                .into_iter()
                .map(NodeSource::into_node)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

impl ObjectSpritesSource {
    fn into_sprites(self) -> Result<ObjectSprites, ObjectTypeError> {
        let table = self.profile_table;
        if parse_address(&table.address)? != OBJECT_PROFILE_TABLE_ADDRESS
            || table.count != OBJECT_PROFILE_COUNT
            || table.resource_id_base != OBJECT_PROFILE_RESOURCE_BASE
        {
            return Err(ObjectTypeError::InvalidManifest(
                "profile table does not match the sprite profile constants".to_string(),
            ));
        }
        let profile_tiers = table
            .tier_words
            .into_iter()
            .map(|words| words.map(profile_tier_words).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        let profile_sprite_boxes = table.sprite_boxes;
        let profile_attack_keyframes = table.attack_keyframes;
        if self.types.len() != OBJECT_TYPE_COUNT {
            return Err(ObjectTypeError::CountMismatch {
                expected: OBJECT_TYPE_COUNT,
                actual: self.types.len(),
            });
        }
        let types = self
            .types
            .into_iter()
            .map(|source| {
                let sprites = source
                    .sprites
                    .into_iter()
                    .map(|sprite| SpriteUse {
                        resource_id: sprite.resource_id,
                        profile_index: sprite.profile_index,
                        placements: sprite.placements,
                    })
                    .collect();
                Ok(TypeSprite {
                    type_index: source.type_index,
                    placements: source.placements,
                    resource_id: source.resource_id,
                    profile_index: source.profile_index,
                    sprites,
                    component: source.component,
                    descriptor: parse_optional_address(source.descriptor.as_deref())?,
                    descriptor_callback: parse_optional_address(
                        source.descriptor_callback.as_deref(),
                    )?,
                })
            })
            .collect::<Result<Vec<_>, ObjectTypeError>>()?;
        let positioned = self
            .positioned
            .into_iter()
            .map(|sprite| {
                Ok(PositionedSprite {
                    group: sprite.group,
                    area_id: sprite.area_id,
                    entry_address: parse_address(&sprite.entry_address)?,
                    resource_id: sprite.resource_id,
                    profile_index: sprite.profile_index,
                    x: sprite.x,
                    y: sprite.y,
                })
            })
            .collect::<Result<Vec<_>, ObjectTypeError>>()?;
        let components = self
            .components
            .into_iter()
            .map(|source| {
                Ok(ComponentEntry {
                    index: source.index,
                    address: parse_address(&source.address)?,
                    root: parse_address(&source.root)?,
                    handler: parse_address(&source.handler)?,
                    tree: source.tree.into_node()?,
                })
            })
            .collect::<Result<Vec<_>, ObjectTypeError>>()?;
        Ok(ObjectSprites {
            types,
            positioned,
            components,
            profile_tiers,
            profile_sprite_boxes,
            profile_attack_keyframes,
        })
    }
}

/// Reads the `object_sprites` key from the content manifest bytes.
pub fn load_object_sprites(manifest: &[u8]) -> Result<ObjectSprites, ObjectTypeError> {
    let parsed: ObjectSpritesManifest = serde_json::from_slice(manifest)
        .map_err(|error| ObjectTypeError::InvalidManifest(error.to_string()))?;
    parsed.object_sprites.into_sprites()
}

fn decode_hex(text: &str) -> Result<Vec<u8>, ObjectTypeError> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return Err(ObjectTypeError::BadHex { offset: 0 });
    }
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    pairs
        .iter()
        .enumerate()
        .map(|(offset, pair)| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok())
                .ok_or(ObjectTypeError::BadHex { offset: offset * 2 })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area_spawns::SpawnEntry;
    use serde_json::json;

    // Records copied from assets/content/rom-content.json, key object_types (raw_hex).
    const RECORD_0: &str = "ec2c0000001e0000120000006422002f80600000f416070800000000";
    const RECORD_1: &str = "7f210000a0120000170000006b2546376080000020897008400f7108";
    const RECORD_28: &str = "65680000c8af0000a90000006e2a264140190000f416070800000000";
    const RECORD_52: &str = "00000000000000000a0100006900000080800000f416070800000000";
    const RECORD_141: &str = "0000000000000000170300000000000000000000f416070800000000";
    const RECORD_149: &str = "900100004e020000360300005012001880800000208970086a127108";
    // Area (0, 15), entry 0x08072950: always active, type 0x1C, position (149, 156).
    const ALWAYS_FIELD_ENTRY: &str =
        "55fd0008000000001c00000095009c002b0000004829070801000000ec16070850290708";
    // Area (0, 93), entry 0x08074408: positioned sprite.
    const POSITIONED_ENTRY: &str =
        "a911010800000000300070008d00000001000000004407085ba700080c000000a37d0108";
    // Area (0, 93), entry 0x08074428: parameter object.
    const PARAM_ENTRY: &str =
        "a37d010800000000b80068000cfb7708be00000001000000204407080844070828440708";

    fn record(hex: &str) -> Vec<u8> {
        decode_hex(hex).unwrap_or_default()
    }

    fn spawn(address: u32, hex: &str) -> SpawnEntry {
        let bytes = record(hex);
        SpawnEntry::parse(address, &bytes).unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn parses_fields_of_record_0() {
        let parsed =
            ObjectType::parse(0, &record(RECORD_0)).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(parsed.header, 0x0000_2CEC);
        assert_eq!(parsed.counter_max, 0x1E00);
        assert_eq!(parsed.component, 0x12);
        assert_eq!(parsed.unread_0c, 0x64);
        assert_eq!(
            parsed.stats,
            CombatStats {
                stat_0d: 0x22,
                stat_0e: 0x00,
                stat_0f: 0x2F,
                stat_10: 0x80,
                stat_11: 0x60,
            }
        );
        assert_eq!(parsed.descriptor, 0x0807_16F4);
        assert_eq!(parsed.link, 0);
        assert!(parsed.has_counter());
        assert_eq!(parsed.counter_start(), Some(0x1E00 << 10));
    }

    #[test]
    fn record_without_counter_has_no_counter() {
        let parsed =
            ObjectType::parse(52, &record(RECORD_52)).unwrap_or_else(|error| panic!("{error}"));
        assert!(!parsed.has_counter());
        assert_eq!(parsed.counter_start(), Some(0));
        assert_eq!(parsed.component, 0x010A);
        assert_eq!(parsed.stats.stat_0d, 0);
        assert_eq!(parsed.stats.stat_10, 0x80);
    }

    #[test]
    fn parses_other_records() {
        let r28 =
            ObjectType::parse(28, &record(RECORD_28)).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(r28.counter_max, 0xAFC8);
        assert_eq!(r28.component, 0xA9);
        assert_eq!(r28.stats.stat_0d, 0x2A);
        assert_eq!(r28.stats.stat_0f, 0x41);
        let r1 = ObjectType::parse(1, &record(RECORD_1)).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(r1.counter_max, 0x12A0);
        assert_eq!(r1.descriptor, 0x0870_8920);
        let r141 =
            ObjectType::parse(141, &record(RECORD_141)).unwrap_or_else(|error| panic!("{error}"));
        assert!(!r141.has_counter());
        assert_eq!(r141.stats.stat_0d, 0);
        let last =
            ObjectType::parse(149, &record(RECORD_149)).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(last.header, 0x0000_0190);
        assert_eq!(last.counter_max, 0x0000_024E);
        assert_eq!(last.descriptor, 0x0870_8920);
        assert_eq!(last.link, 0x0871_126A);
    }

    #[test]
    fn rejects_wrong_record_size() {
        assert_eq!(
            ObjectType::parse(0, &[0u8; 27]),
            Err(ObjectTypeError::WrongRecordSize {
                expected: OBJECT_TYPE_RECORD_SIZE,
                actual: 27,
            })
        );
    }

    #[test]
    fn table_needs_exactly_150_records() {
        let mut bytes = Vec::new();
        for _ in 0..OBJECT_TYPE_COUNT {
            bytes.extend_from_slice(&record(RECORD_0));
        }
        let table = parse_object_type_table(&bytes).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(table.len(), OBJECT_TYPE_COUNT);
        assert_eq!(table[149].index, 149);
        assert_eq!(
            parse_object_type_table(&bytes[..bytes.len() - 1]),
            Err(ObjectTypeError::WrongLength {
                expected: OBJECT_TYPE_RECORD_SIZE * OBJECT_TYPE_COUNT,
                actual: OBJECT_TYPE_RECORD_SIZE * OBJECT_TYPE_COUNT - 1,
            })
        );
    }

    #[test]
    fn manifest_key_is_read_and_checked() {
        let raw: String = format!("{RECORD_0}{RECORD_1}");
        let manifest = format!(
            r#"{{"object_types": {{"address": "0x08711274", "record_size": 28, "count": 150, "raw_hex": "{raw}"}}}}"#
        );
        assert_eq!(
            load_object_types(manifest.as_bytes()),
            Err(ObjectTypeError::WrongLength {
                expected: OBJECT_TYPE_RECORD_SIZE * OBJECT_TYPE_COUNT,
                actual: 2 * OBJECT_TYPE_RECORD_SIZE,
            })
        );
        let bad = r#"{"object_types": {"address": "0x08711274", "record_size": 28, "count": 149, "raw_hex": ""}}"#;
        assert_eq!(
            load_object_types(bad.as_bytes()),
            Err(ObjectTypeError::CountMismatch {
                expected: 150,
                actual: 149,
            })
        );
        assert!(matches!(
            load_object_types(b"{}"),
            Err(ObjectTypeError::InvalidManifest(_))
        ));
    }

    #[test]
    fn spawn_entry_selects_its_record() {
        let table: Vec<ObjectType> = [RECORD_0, RECORD_1]
            .iter()
            .enumerate()
            .map(|(index, hex)| {
                ObjectType::parse(index as u16, &record(hex))
                    .unwrap_or_else(|error| panic!("{error}"))
            })
            .collect();
        let field = spawn(0x0807_2950, ALWAYS_FIELD_ENTRY);
        assert_eq!(field.type_index(), Some(0x1C));
        assert_eq!(type_for_spawn(&table, &field), None);
        assert_eq!(
            type_for_spawn(&table[..1], &spawn(0x0807_2950, ALWAYS_FIELD_ENTRY)),
            None
        );
        let positioned = spawn(0x0807_4408, POSITIONED_ENTRY);
        assert_eq!(type_for_spawn(&table, &positioned), None);
        let param = spawn(0x0807_4428, PARAM_ENTRY);
        assert_eq!(type_for_spawn(&table, &param), None);
    }

    #[test]
    fn factories_map_to_roles() {
        assert_eq!(
            placement_role(Factory::FieldObject),
            PlacementRole::TypedField
        );
        assert_eq!(
            placement_role(Factory::PositionedSprite),
            PlacementRole::PositionedSprite
        );
        assert_eq!(
            placement_role(Factory::ParamObject),
            PlacementRole::ScriptTrigger
        );
        assert_eq!(
            placement_role(Factory::Unknown(0x0800_0001)),
            PlacementRole::Unknown(0x0800_0001)
        );
    }

    /// A minimal `object_sprites` manifest: type 0x1C uses resource 43 (profile 33), and component
    /// 18 is a composite that pushes component 19. Positioned entry 0x08074408 uses resource 141.
    fn sprite_manifest(type_count: usize) -> String {
        let types: Vec<serde_json::Value> = (0..type_count)
            .map(|index| {
                if index == 0x1C {
                    json!({
                        "type_index": index, "placements": 1, "resource_id": 43,
                        "profile_index": 33,
                        "sprites": [{"resource_id": 43, "profile_index": 33, "placements": 1}],
                        "component": 18, "descriptor": "0x080716f4",
                        "descriptor_callback": "0x0800a9b8"
                    })
                } else {
                    json!({
                        "type_index": index, "placements": 0, "resource_id": null,
                        "profile_index": null, "sprites": [], "component": 0,
                        "descriptor": null, "descriptor_callback": null
                    })
                }
            })
            .collect();
        json!({
            "object_sprites": {
                "profile_table": {"address": "0x086b6bdc", "count": 297, "resource_id_base": 10},
                "types": types,
                "positioned": [{
                    "group": 0, "area_id": 93, "entry_address": "0x08074408",
                    "resource_id": 141, "profile_index": 131, "x": 48, "y": 112
                }],
                "components": [{
                    "index": 18, "address": "0x0870f5a4", "root": "0x086fe0a8",
                    "handler": "0x086fe0e0",
                    "tree": {
                        "address": "0x086fe0a8", "ctor": "0x0801920e", "kind": "composite",
                        "state": null,
                        "children": [{
                            "address": "0x086fe094", "ctor": "0x0801890a",
                            "kind": "push_state", "state": 19, "children": []
                        }]
                    }
                }]
            }
        })
        .to_string()
    }

    #[test]
    fn resource_ids_select_profiles_from_ten_up() {
        assert_eq!(profile_index_for_resource(0), None);
        assert_eq!(profile_index_for_resource(9), None);
        assert_eq!(profile_index_for_resource(10), Some(0));
        assert_eq!(profile_index_for_resource(43), Some(33));
        assert_eq!(profile_index_for_resource(306), Some(296));
        assert_eq!(profile_index_for_resource(307), None);
    }

    #[test]
    fn profile_tiers_come_from_the_content_and_pick_the_tier() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/content/rom-content.json"
        );
        let bytes = std::fs::read(path).unwrap_or_else(|error| panic!("{error}"));
        let sprites = load_object_sprites(&bytes).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(sprites.profile_tiers.len(), OBJECT_PROFILE_COUNT);
        assert!(sprites.profile_tiers.iter().all(Option::is_some));
        // Profile 0: byte 2 with a zero word at +0x68, so tier 0. Profile 7: byte 19 with zero words at
        // +0x68 and +0x6C, so tier 1 (the ROM bytes, read by the extractor).
        assert_eq!(sprites.attack_tier(0), Some(0));
        assert_eq!(sprites.attack_tier(7), Some(1));
        assert_eq!(sprites.attack_tier(OBJECT_PROFILE_COUNT), None);
    }

    #[test]
    fn attack_keyframes_come_from_the_content_per_slot() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/content/rom-content.json"
        );
        let bytes = std::fs::read(path).unwrap_or_else(|error| panic!("{error}"));
        let sprites = load_object_sprites(&bytes).unwrap_or_else(|error| panic!("{error}"));
        // Profile 210 (the type 88 enemy) has only slot 4 of the attack slots, with four keyframes; profile 107
        // (Goku) has slots 4 to 6 with four each.
        assert_eq!(sprites.attack_keyframes(210, 4), Some(4));
        assert_eq!(sprites.attack_keyframes(210, 5), None);
        assert_eq!(sprites.attack_keyframes(107, 6), Some(4));
        assert_eq!(
            sprites.attack_keyframes(107, 3),
            None,
            "slot 3 is not an attack slot"
        );
    }

    #[test]
    fn loads_sprite_key_and_selects_profiles() {
        let sprites = load_object_sprites(sprite_manifest(OBJECT_TYPE_COUNT).as_bytes())
            .unwrap_or_else(|error| panic!("{error}"));
        let type_28 = sprites
            .type_sprite(0x1C)
            .unwrap_or_else(|| panic!("type 0x1C missing"));
        assert_eq!(type_28.profile_index, Some(33));
        assert_eq!(type_28.placements, 1);
        assert_eq!(type_28.component, 18);
        assert_eq!(type_28.descriptor, Some(0x0807_16F4));
        assert_eq!(type_28.descriptor_callback, Some(0x0800_A9B8));
        assert_eq!(
            sprites
                .type_sprite(0)
                .and_then(|sprite| sprite.profile_index),
            None
        );
        assert_eq!(sprites.type_sprite(150), None);
        assert_eq!(sprites.positioned_profile(0x0807_4408), Some(131));
        assert_eq!(sprites.positioned_profile(0x0807_4409), None);
        let component = sprites
            .component(18)
            .unwrap_or_else(|| panic!("component 18 missing"));
        assert_eq!(component.address, 0x0870_F5A4);
        assert_eq!(component.tree.kind, NodeKind::Composite);
        assert_eq!(component.tree.children[0].kind, NodeKind::PushState);
        assert_eq!(component.tree.pushed_states(), vec![19]);
        assert!(sprites.component(19).is_none());
    }

    #[test]
    fn spawn_entries_pick_their_sprite_profile() {
        let field = spawn(0x0807_2950, ALWAYS_FIELD_ENTRY);
        assert_eq!(spawn_profile_index(&field), Some(33));
        let positioned = spawn(0x0807_4408, POSITIONED_ENTRY);
        assert_eq!(spawn_profile_index(&positioned), Some(131));
        let param = spawn(0x0807_4428, PARAM_ENTRY);
        assert_eq!(spawn_profile_index(&param), Some(180));
    }

    #[test]
    fn sprite_manifest_is_checked() {
        assert_eq!(
            load_object_sprites(sprite_manifest(149).as_bytes()).map(|_| ()),
            Err(ObjectTypeError::CountMismatch {
                expected: OBJECT_TYPE_COUNT,
                actual: 149,
            })
        );
        let wrong_table = sprite_manifest(OBJECT_TYPE_COUNT).replace("0x086b6bdc", "0x086b6bd8");
        assert!(matches!(
            load_object_sprites(wrong_table.as_bytes()),
            Err(ObjectTypeError::InvalidManifest(_))
        ));
        assert!(matches!(
            load_object_sprites(b"{}"),
            Err(ObjectTypeError::InvalidManifest(_))
        ));
    }

    #[test]
    fn bad_hex_is_reported_with_offset() {
        assert_eq!(decode_hex("zz"), Err(ObjectTypeError::BadHex { offset: 0 }));
        assert_eq!(
            decode_hex("0a0"),
            Err(ObjectTypeError::BadHex { offset: 0 })
        );
    }
}
