//! Field combat numbers: the hit formula, Ki cost and regeneration, experience and levelling.
//!
//! Pure logic. The ROM tables (experience thresholds, growth profiles, character and new-game
//! templates, and three literal-pool constants) are extracted by `tools/extract_combat.py` into
//! `assets/content/combat.json` and loaded with [`CombatTables::from_json`]. Nothing here reads the
//! ROM. Addresses, the formulas and the confidence of each one are in `docs/re/combat.md`.

use std::error::Error;
use std::fmt::{Display, Formatter};

use serde::Deserialize;

use crate::object_types::{COUNTER_SHIFT, CombatStats};
use crate::rng::GameRng;

/// The raw Ki cost of the charged Ki blast (`0x0801B916`, literal `0xA0`, identity likely). Ki is a
/// raw integer (confirmed by the emulator watch and the HUD bar arithmetic), and the new-game Ki
/// maximum is 90, so this cost is not payable at the start (see `docs/re/player-actions.md`).
pub const KI_BLAST_COST: u32 = 0xA0;
/// A gauge scale of 1.0 (`+0x56 = 0x10`, `cost * scale >> 4`). Confirmed: the effective pass
/// (`0x08013C66`) writes 0x10 and the emulator reads 0x10 in the active record at frame 9300.
pub const KI_SCALE_ONE: u8 = 0x10;
/// Numerator of the fraction-of-max Ki cost (`DAT_0801B234` = `0xCCD`, read from the ROM).
pub const KI_FRACTION_NUMERATOR: u32 = 0xCCD;
/// Offset added before the shift in the fraction-of-max Ki cost (`DAT_0801B238` = `0xFFFF`).
pub const KI_FRACTION_OFFSET: u32 = 0xFFFF;

const REGEN_STEP: u32 = 0x6E;
const REGEN_PERIOD: u32 = 0x1_0000;
const CRIT_STAT_MULTIPLIER: u32 = 0x52;
const DEFENCE_PASS_THROUGH: u16 = 199;
const DEFENCE_REDUCED_OFFSET: i32 = 0x96;
const DEFENCE_CAP: i32 = 0xDC;
const DEFENCE_BASE: i32 = 0xDD;
const DAMAGE_SCALE_CONST: i32 = 0x129;
const VARIANCE_RANGE: u32 = 0x1A;
const VARIANCE_BASE: i32 = 0x100;
const SCALE_ROUND: i32 = 0x3FF;
const STAT_POINTS_PER_LEVEL: u16 = 3;
const HIT_ROUND: i64 = 0x7F;
const NO_EXPERIENCE: u32 = 0;

/// Which of the attacker's two offence stats the hit uses, and which of the target's multiplier
/// bytes scales the result. The ROM selects it by the first byte of the hit descriptor
/// (`FUN_0800E9D8`, `pcVar3[0]`): zero is `Primary` (stat `+0x1B0`, multiplier `+0x1B8`, with the
/// crit roll); nonzero is `Secondary` (stat `+0x1B2`, multiplier `+0x1B9`, no crit, no power
/// scaling). Which attack is which kind is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitRoute {
    Primary,
    Secondary,
}

/// The inputs of one hit that come from the message and its descriptor (`FUN_0800E9D8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitDescriptor {
    pub route: HitRoute,
    /// Descriptor byte 1 equal to 3 (`pcVar3[1] == 3`): the Primary route skips the crit roll.
    pub skip_crit: bool,
    /// Descriptor byte 1 (the class of the attack). The list 1 technique doors test it as a bit index
    /// together with the route (`technique_doors::opens`). Zero for the attacks whose byte is not read.
    pub class: u8,
    /// Descriptor word +4: the base power of the hit (`iVar8`). Its game meaning is open.
    pub power: u32,
    /// Message word +4: the multiplier in the second scaling step (`iVar6`). Meaning open.
    pub scale: u32,
}

/// The descriptor that the enemy contact predicate `FUN_0803909C` builds for its broadcast
/// (**confirmed** from the decompile and the literal structure at `0x086B8090`: byte 0 = 1, so
/// the Secondary route; byte 1 = 1, so the crit roll is not skipped; word +4 = `0x400`, the base
/// power; message word +4 = `0x1000`, the scale). The message kind is the owner's byte `+0x1D0`
/// and the side is the owner's facing (`+0x10`). Which objects run this predicate is **likely**
/// (component 82, reached only by type 13 in the component trees). See `docs/re/player-damage.md`.
pub const ENEMY_CONTACT_HIT: HitDescriptor = HitDescriptor {
    class: 1,
    route: HitRoute::Secondary,
    skip_crit: false,
    power: 0x400,
    scale: 0x1000,
};

/// The descriptor of the tier node's attack (enter `0x0802A0C4`, hit record `0x086B8098`; **confirmed**): the
/// record's byte 0 is 0, the Primary route; byte 1 is 2, so the crit roll is not skipped; the record's word +4
/// is the base power 0x400; the scale is the message descriptor's word +4, which the enter writes as 0x400.
/// See `docs/re/behaviour-actions.md`, section 7c.
pub const TIER_ATTACK_HIT: HitDescriptor = HitDescriptor {
    class: 2,
    route: HitRoute::Primary,
    skip_crit: false,
    power: 0x400,
    scale: 0x400,
};

/// The result of one hit: the values `FUN_0800E9D8` writes into the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitOutcome {
    /// Whether the crit roll succeeded (message word +0x10; Primary route only).
    pub crit: bool,
    /// Message word +0x14: the damage before the target's multiplier.
    pub damage: i32,
    /// Message word +0x18: the value `FUN_0800FA2A` subtracts from the object counter, which is
    /// `HP << 10` (inferred units). The target-side modifiers at `+0x1C0`, `+0x1C4` and `+0x1C8`
    /// of the target object are not applied here; see docs/re/combat.md, "Open".
    pub hit: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelRange {
    pub from: u8,
    pub to: u8,
}

/// The player's record fields this module reads and writes (record offsets in the comments).
///
/// The base stats are the four bytes at `+0x28..+0x2B`. The mapping to the names is **inferred**:
/// the status screen shows STR 27, POW 26, END 27, SPD 50 for the new-game record, and the
/// values fix POW to `+0x2A` and SPD to `+0x2B`. STR and END both read 27, so their order between
/// `+0x28` and `+0x29` is **open**; this port takes `+0x28` as STR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerStats {
    /// `+0x16` HP current.
    pub hp: u16,
    /// `+0x18` HP maximum.
    pub max_hp: u16,
    /// `+0x1A` Ki (EP) current, the default gauge.
    pub ki: u16,
    /// `+0x1C` Ki (EP) maximum.
    pub max_ki: u16,
    /// `+0x24` experience, total.
    pub exp: u32,
    /// `+0x28` (STR, inferred).
    pub strength: u8,
    /// `+0x29` (END, inferred order against STR).
    pub endurance: u8,
    /// `+0x2A` (POW).
    pub power: u8,
    /// `+0x2B` (SPD).
    pub speed: u8,
    /// `+0x2C` stat points, +3 per level gained.
    pub stat_points: u16,
}

impl PlayerStats {
    /// True when the Ki gauge holds at least `cost` (`0x080134B8`).
    pub fn can_pay_ki(&self, cost: u32) -> bool {
        u32::from(self.ki) >= cost
    }

    /// Subtracts `cost` from the Ki gauge, clamped at zero (`0x08013598`).
    pub fn pay_ki(&mut self, cost: u32) {
        self.ki = self
            .ki
            .saturating_sub(u16::try_from(cost).unwrap_or(u16::MAX));
    }
}

/// The Ki cost of an action: `base * scale >> 4` (`0x08013598`, `0x080134B8`), with `scale` 0x10
/// meaning 1.0.
pub fn ki_cost(base: u32, scale: u8) -> u32 {
    base.wrapping_mul(u32::from(scale)) >> 4
}

/// The Ki cost as a fraction of the max gauge: `(0xCCD * max + 0xFFFF) >> 16` (`0x0801AF3C`,
/// formula and constants read from the ROM). At the new-game max of 90 it is 5, which is the Ki
/// drop the emulator shows when B is pressed at frame 9400 (90 to 85).
pub fn ki_fraction_cost(ki_max: u16) -> u32 {
    (KI_FRACTION_NUMERATOR * u32::from(ki_max) + KI_FRACTION_OFFSET) >> 16
}

/// Advances the regeneration clock by one call. Returns true on the call that completes a tick
/// (`FUN_0800E1D0`: the counter gains 0x6E per call and a tick is one wrap past 0x10000).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegenClock {
    counter: u32,
}

impl RegenClock {
    pub fn tick(&mut self) -> bool {
        self.counter = self.counter.wrapping_add(REGEN_STEP);
        if self.counter >= REGEN_PERIOD {
            self.counter &= REGEN_PERIOD - 1;
            true
        } else {
            false
        }
    }
}

/// One growth step: the level-up HP and Ki from four rolls in 0..=255 and the profile's words
/// `p0..p7` (`FUN_08013678`, confirmed for the arithmetic). Both current and maximum become the
/// new value (a full heal), and the stat points gain 3.
pub fn growth_step(record: &mut PlayerStats, profile: &[u32; 8], rolls: [u32; 4]) {
    let [p0, p1, p2, p3, p4, p5, p6, p7] = *profile;
    let [r0, r1, r2, r3] = rolls;

    let hp_base = ((((r0.wrapping_mul(p0)) >> 8).wrapping_add(p1)) >> 16)
        .wrapping_add(u32::from(record.max_hp));
    let hp_mult = (((r1.wrapping_mul(p2)) >> 8).wrapping_add(p3)) as i32;
    let hp_new = (hp_base as i32).wrapping_add(((hp_base as i32).wrapping_mul(hp_mult)) >> 16);
    let hp_new = hp_new as u16;

    let ki_base =
        ((r2.wrapping_mul(p4).wrapping_add(p5)) >> 16).wrapping_add(u32::from(record.max_ki));
    let ki_mult = (((r3.wrapping_mul(p6)) >> 8).wrapping_add(p7)) as i32;
    let ki_new = (ki_base as i32).wrapping_add(((ki_base as i32).wrapping_mul(ki_mult)) >> 16);
    let ki_new = ki_new as u16;

    record.hp = hp_new;
    record.max_hp = hp_new;
    record.ki = ki_new;
    record.max_ki = ki_new;
    record.stat_points = record.stat_points.wrapping_add(STAT_POINTS_PER_LEVEL);
}

/// The extracted tables, loaded from `assets/content/combat.json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CombatTables {
    experience: ExperienceTable,
    growth_profiles: GrowthProfiles,
    character_table: CharacterTable,
    templates: Templates,
    constants: Constants,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct ExperienceTable {
    first_level: u8,
    thresholds: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct GrowthProfiles {
    profiles: Vec<[u32; 8]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct CharacterTable {
    entries: Vec<CharacterEntry>,
}

/// One 0x18-byte character table entry. Only the fields decoded so far are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct CharacterEntry {
    pub index: u8,
    /// Byte +0x00. Bit 4 (0x10) means the character gains experience.
    pub flags: u8,
    /// Byte +0x0C, the growth profile index.
    pub growth_index: u8,
    /// Halfword +0x0E, the actor profile key.
    pub profile_key: u16,
    /// Halfword +0x02, the string id of the character's name (accessor 22 pushes it).
    pub name_id: u16,
    /// Halfword +0x04, the string id of the upper-case name (accessor 23 pushes it).
    pub name_upper_id: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Templates {
    entries: Vec<TemplateEntry>,
}

/// One new-game template (0x12 bytes at `0x086FDA4C`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TemplateEntry {
    pub index: usize,
    pub level: u8,
    pub hp: u16,
    pub ki: u16,
    pub base_stats: [u8; 4],
    pub character: u8,
    pub technique_list: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
struct Constants {
    #[serde(rename = "hit_scale_pool_0800eb40")]
    hit_scale: u32,
    #[serde(rename = "regen_active_ki_pool_0800e3a8")]
    regen_active_ki: u32,
    #[serde(rename = "regen_other_pool_0800e3ac")]
    regen_other: u32,
}

#[derive(Debug)]
pub enum CombatError {
    Json(serde_json::Error),
    EmptyExperienceTable,
    ExperienceNotSorted,
    UnknownTemplate(usize),
}

impl Display for CombatError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(error) => write!(f, "combat table is not valid JSON: {error}"),
            Self::EmptyExperienceTable => write!(f, "combat table has no experience thresholds"),
            Self::ExperienceNotSorted => write!(f, "experience thresholds are not nondecreasing"),
            Self::UnknownTemplate(index) => write!(f, "no new-game template {index}"),
        }
    }
}

impl Error for CombatError {}

impl From<serde_json::Error> for CombatError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl CombatTables {
    /// Parses and checks `assets/content/combat.json`.
    pub fn from_json(bytes: &[u8]) -> Result<Self, CombatError> {
        let tables: Self = serde_json::from_slice(bytes)?;
        if tables.experience.thresholds.is_empty() {
            return Err(CombatError::EmptyExperienceTable);
        }
        if tables
            .experience
            .thresholds
            .windows(2)
            .any(|pair| pair[1] < pair[0])
        {
            return Err(CombatError::ExperienceNotSorted);
        }
        Ok(tables)
    }

    /// The highest level in the table (200).
    pub fn max_level(&self) -> u8 {
        let count = u8::try_from(self.experience.thresholds.len()).unwrap_or(u8::MAX);
        self.experience
            .first_level
            .saturating_add(count)
            .saturating_sub(1)
    }

    /// The experience threshold of `level` (`0x08013378`). None outside the table.
    pub fn xp_for_level(&self, level: u8) -> Option<u32> {
        let index = level.checked_sub(self.experience.first_level)?;
        self.experience.thresholds.get(usize::from(index)).copied()
    }

    /// The level for a total experience: the largest level whose threshold is at most `xp`
    /// (`0x080135D2`). Below the first threshold it returns the first level.
    pub fn level_from_xp(&self, xp: u32) -> u8 {
        let thresholds = &self.experience.thresholds;
        let count = thresholds.partition_point(|threshold| *threshold <= xp);
        let index = count.saturating_sub(1);
        let level = usize::from(self.experience.first_level) + index;
        u8::try_from(level).unwrap_or(u8::MAX)
    }

    /// Experience still needed for the next level (`0x0801361C`). Zero at the top level.
    pub fn xp_to_next_level(&self, xp: u32) -> u32 {
        let level = self.level_from_xp(xp);
        if level >= self.max_level() {
            return 0;
        }
        self.xp_for_level(level.saturating_add(1))
            .unwrap_or(NO_EXPERIENCE)
            .saturating_sub(xp)
    }

    /// The growth profile at `index` (`0x086B72E0 + index * 0x20`). Only index 0 is extracted.
    pub fn growth_profile(&self, index: u8) -> Option<&[u32; 8]> {
        self.growth_profiles.profiles.get(usize::from(index))
    }

    /// The character table entry at `index` (`0x086B82EC + index * 0x18`).
    pub fn character(&self, index: u8) -> Option<&CharacterEntry> {
        self.character_table.entries.get(usize::from(index))
    }

    /// Finds the character table index whose `profile_key` (`+0x0E`) equals `profile_key`
    /// (`FUN_08013DD6`, `char_key_to_index`, used by accessor 157).
    pub fn character_index_by_key(&self, profile_key: u16) -> Option<u8> {
        self.character_table
            .entries
            .iter()
            .position(|entry| entry.profile_key == profile_key)
            .and_then(|index| u8::try_from(index).ok())
    }

    /// The new-game template at `index` (the `save_state_init` roster).
    pub fn template(&self, index: usize) -> Option<&TemplateEntry> {
        self.templates.entries.get(index)
    }

    /// Builds a new-game record from a template (`0x0801339C`): experience is the threshold of
    /// the template's level, HP and Ki are full, the base stats are copied.
    pub fn new_game_record(&self, template: usize) -> Result<PlayerStats, CombatError> {
        let entry = self
            .template(template)
            .ok_or(CombatError::UnknownTemplate(template))?;
        let exp = self.xp_for_level(entry.level).unwrap_or(NO_EXPERIENCE);
        let [strength, endurance, power, speed] = entry.base_stats;
        Ok(PlayerStats {
            hp: entry.hp,
            max_hp: entry.hp,
            ki: entry.ki,
            max_ki: entry.ki,
            exp,
            strength,
            endurance,
            power,
            speed,
            stat_points: 0,
        })
    }

    /// Adds experience (`0x08013914`). Nothing is added when the record has no HP or the
    /// character does not gain experience (flag 0x10). When the total reaches the next level's
    /// threshold, the growth steps run from the old level to the new one and the range is returned.
    pub fn gain_experience(
        &self,
        record: &mut PlayerStats,
        character: CharacterEntry,
        amount: u32,
        rng: &mut GameRng,
    ) -> Option<LevelRange> {
        if record.hp == 0 || character.flags & 0x10 == 0 {
            return None;
        }
        let from = self.level_from_xp(record.exp);
        let next = self.xp_for_level(from.checked_add(1)?)?;
        record.exp = record.exp.wrapping_add(amount);
        if record.exp < next {
            return None;
        }
        let to = self.level_from_xp(record.exp);
        let profile = *self.growth_profile(character.growth_index)?;
        self.level_up(record, &profile, from, to, rng);
        Some(LevelRange { from, to })
    }

    /// Runs the growth steps from `from` up to `to`, drawing four rolls per step from `rng`
    /// (`FUN_08013678`). Does nothing when `to <= from`.
    pub fn level_up(
        &self,
        record: &mut PlayerStats,
        profile: &[u32; 8],
        from: u8,
        to: u8,
        rng: &mut GameRng,
    ) {
        for _ in from..to {
            let rolls = [
                rng.next_range(0x100),
                rng.next_range(0x100),
                rng.next_range(0x100),
                rng.next_range(0x100),
            ];
            growth_step(record, profile, rolls);
        }
    }

    /// One regeneration tick over the nine records (`FUN_0800E1D0`). The active record gains Ki
    /// only; each other record gains HP and Ki. Each gain is `max * constant >> 16`, capped at max.
    pub fn regen_tick(&self, records: &mut [PlayerStats], active: usize) {
        for (index, record) in records.iter_mut().enumerate() {
            if index == active {
                record.ki = regen_gain(record.ki, record.max_ki, self.constants.regen_active_ki);
            } else {
                record.hp = regen_gain(record.hp, record.max_hp, self.constants.regen_other);
                record.ki = regen_gain(record.ki, record.max_ki, self.constants.regen_other);
            }
        }
    }

    /// The hit formula (`FUN_0800E9D8`) with its two random inputs passed in: `crit` is the
    /// Primary route's crit roll (ignored on the Secondary route and when `skip_crit` is set),
    /// and `variance` is the 0..=25 roll. Use [`CombatTables::damage_to_target`] for the rolls
    /// from the game RNG.
    pub fn resolve_hit(
        &self,
        attacker: &CombatStats,
        target: &CombatStats,
        hit: HitDescriptor,
        crit: bool,
        variance: u32,
    ) -> HitOutcome {
        let (offence, multiplier) = match hit.route {
            HitRoute::Primary => (i32::from(attacker.stat_0d), target.stat_10),
            HitRoute::Secondary => (i32::from(attacker.stat_0e), target.stat_11),
        };
        let mut power = hit.power as i32;
        let mut crit_result = false;
        if hit.route == HitRoute::Primary {
            crit_result = crit && !hit.skip_crit;
            if crit_result {
                power = power.wrapping_add(power >> 1);
            }
            power = (self.constants.hit_scale as i32)
                .wrapping_mul(power)
                .wrapping_mul(offence)
                >> 16;
        }

        let defence = defence_term(target.stat_0f);
        let scaled = power
            .wrapping_mul(DEFENCE_BASE - defence)
            .wrapping_mul(DAMAGE_SCALE_CONST)
            >> 16;
        let base = ((offence + 100).wrapping_mul(offence).wrapping_mul(offence) >> 13)
            .wrapping_add(offence);
        let multiplied = scaled
            .wrapping_mul(hit.scale as i32)
            .wrapping_add(SCALE_ROUND)
            >> 10;
        let variance_factor =
            ((multiplied.wrapping_mul(VARIANCE_BASE + variance as i32)) as u32 >> 8) as i32;
        let damage = base.wrapping_mul(variance_factor);

        let product = i64::from(multiplier).wrapping_mul(i64::from(damage));
        let hit_value = product.wrapping_add(HIT_ROUND) >> 7;

        HitOutcome {
            crit: crit_result,
            damage,
            hit: hit_value as u32,
        }
    }

    /// The hit formula with the crit and variance rolls drawn from `rng`. The draw order is the
    /// ROM's: the crit roll first (Primary route, unless `skip_crit`), then the variance roll.
    pub fn damage_to_target(
        &self,
        attacker: &CombatStats,
        attacker_crit_base: u32,
        target: &CombatStats,
        hit: HitDescriptor,
        rng: &mut GameRng,
    ) -> HitOutcome {
        let crit = if hit.route == HitRoute::Primary && !hit.skip_crit {
            let offence = u32::from(attacker.stat_0d);
            let threshold = CRIT_STAT_MULTIPLIER
                .wrapping_mul(offence)
                .wrapping_add(attacker_crit_base);
            rng.below(threshold)
        } else {
            false
        };
        let variance = rng.next_range(VARIANCE_RANGE);
        self.resolve_hit(attacker, target, hit, crit, variance)
    }
}

/// The defence term of the hit formula: the stat itself, or above 199 a quarter of it plus 150,
/// capped at 0xDC.
fn defence_term(stat: u8) -> i32 {
    let stat = u16::from(stat);
    if stat > DEFENCE_PASS_THROUGH {
        let reduced = i32::from(stat / 4) + DEFENCE_REDUCED_OFFSET;
        reduced.min(DEFENCE_CAP)
    } else {
        i32::from(stat)
    }
}

fn regen_gain(current: u16, max: u16, constant: u32) -> u16 {
    let max = i32::from(max);
    let increment = max.wrapping_mul(constant as i32) >> 16;
    let next = i32::from(current) + increment;
    if max < next { max as u16 } else { next as u16 }
}

/// An axis-aligned rectangle in whole pixels: `x0..x1` and `y0..y1`, with the far edges exclusive.
/// Field objects and hit messages use this shape (`FUN_0800FE78` for objects, the message box at
/// msg+4..+0x10 in `FUN_0800FAFA`; the projectile box comes from `FUN_08019B4E`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitBox {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl HitBox {
    /// Strict overlap, as the contact test of `FUN_0800FAFA` makes it: boxes that only touch at an
    /// edge do not overlap.
    pub fn overlaps(&self, other: &HitBox) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }
}

/// The HP counter of a field object (`+0x28C`, confirmed). `FUN_0800F68C` starts it at
/// `counter_max << COUNTER_SHIFT`, and `FUN_0800FA2A` subtracts each hit value from it. The counter
/// is taken as HP in 1/1024 units (**inferred**: the unit of a hit is not checked against a real
/// hit in the emulator; see docs/re/combat.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnemyState {
    /// The counter in counter units. Zero is defeat.
    pub hp: u32,
    /// The type record's counter maximum (record `+0x04`, the counter at spawn is this `<< 10`). The
    /// opponent bar divides by it (`0x0804F874`).
    pub counter_max: u32,
    /// Invulnerability frames. No code that sets or reads them was found, so the port never
    /// changes this field (**open**).
    pub invulnerable: u16,
    /// Knockback velocity in 8.8 fixed point. No code that sets or reads it was found, so the port
    /// never changes this field (**open**).
    pub knockback: (i32, i32),
}

/// The outcome of one hit on an [`EnemyState`] (`FUN_0800FA2A`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitResult {
    /// The counter was already zero. The game returns without subtracting.
    Ignored,
    /// The counter is still above zero; `remaining` is its new value.
    Damaged { remaining: u32 },
    /// The counter reached zero or below and is clamped to zero. The game then broadcasts event
    /// 0x11 and runs the object's death descriptor callback; the experience is not part of this
    /// (no per-type experience field was found).
    Defeated,
}

impl EnemyState {
    /// The state at spawn for a type with `counter_max` (`FUN_0800F68C`, confirmed). `None` when
    /// the shifted value does not fit in 32 bits.
    pub fn spawn(counter_max: u32) -> Option<Self> {
        let hp = counter_max.checked_mul(1 << COUNTER_SHIFT)?;
        Some(Self {
            hp,
            counter_max,
            invulnerable: 0,
            knockback: (0, 0),
        })
    }

    /// True once the counter has reached zero.
    pub fn is_defeated(&self) -> bool {
        self.hp == 0
    }

    /// Subtracts a hit value from the counter (`FUN_0800FA2A`, confirmed). The counter is clamped
    /// at zero and reaching zero is defeat. Invulnerability and knockback are not applied (open).
    pub fn apply_hit(&mut self, hit: u32) -> HitResult {
        if self.hp == 0 {
            return HitResult::Ignored;
        }
        let next = i64::from(self.hp) - i64::from(hit);
        match u32::try_from(next) {
            Ok(remaining) if remaining >= 1 => {
                self.hp = remaining;
                HitResult::Damaged { remaining }
            }
            _ => {
                self.hp = 0;
                HitResult::Defeated
            }
        }
    }
}

impl CombatTables {
    /// One hit from an attacker on an enemy: [`CombatTables::damage_to_target`] followed by
    /// [`EnemyState::apply_hit`] with the hit value it produced.
    pub fn strike_enemy(
        &self,
        attacker: &CombatStats,
        attacker_crit_base: u32,
        target: &CombatStats,
        hit: HitDescriptor,
        rng: &mut GameRng,
        enemy: &mut EnemyState,
    ) -> (HitOutcome, HitResult) {
        let outcome = self.damage_to_target(attacker, attacker_crit_base, target, hit, rng);
        let result = enemy.apply_hit(outcome.hit);
        (outcome, result)
    }
}

/// What the player's hit state did with one incoming hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitTaken {
    /// The player was invulnerable: nothing changed.
    Ignored,
    /// The hit landed. `hp_lost` is the HP removed; `defeat` is the state after it.
    Hurt { hp_lost: u16, defeat: PlayerDefeat },
}

/// The player's state after a hit. What the game does at zero HP is **open** (no game-over,
/// revive or save-return code was identified; see docs/re/combat.md, "Player defeat").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerDefeat {
    /// HP is above zero.
    Alive,
    /// HP is zero. The game's response is not decoded.
    Defeated,
}

/// The per-hit reaction values the caller supplies. The game's values for these are **open**: no
/// code that sets an invulnerability length or a knockback speed was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitReaction {
    /// Frames of invulnerability after a hit that lands.
    pub invulnerable_frames: u16,
    /// Knockback speed in whole pixels per frame, applied away from the attacker.
    pub knockback_speed: (i32, i32),
    /// Frames the knockback lasts.
    pub knockback_frames: u16,
}

/// The player's hit state: invulnerability frames and a knockback that moves the player for a
/// fixed number of frames. Pure logic; the caller decides the reaction values through
/// [`HitReaction`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayerHitState {
    invulnerable: u16,
    knockback: (i32, i32),
    knockback_left: u16,
}

impl PlayerHitState {
    /// Frames of invulnerability left.
    pub fn invulnerable_frames(&self) -> u16 {
        self.invulnerable
    }

    /// True while a hit cannot land.
    pub fn is_invulnerable(&self) -> bool {
        self.invulnerable > 0
    }

    /// The knockback velocity for this frame in whole pixels: zero once the knockback has run out.
    pub fn knockback_velocity(&self) -> (i32, i32) {
        if self.knockback_left > 0 {
            self.knockback
        } else {
            (0, 0)
        }
    }

    /// Advances one frame: both counters go down to zero.
    pub fn tick(&mut self) {
        self.invulnerable = self.invulnerable.saturating_sub(1);
        self.knockback_left = self.knockback_left.saturating_sub(1);
    }

    /// Applies one hit to the player. While invulnerable the hit does nothing. Otherwise the
    /// HP lost is the hit value in counter units divided by `2^COUNTER_SHIFT` (**inferred** unit,
    /// the same one the enemy counter uses), capped at the HP left. The invulnerability and the
    /// knockback start. The knockback direction per axis is away from the attacker: the sign of
    /// `player - attacker`, with a zero difference pushing in the positive direction (**inferred**).
    pub fn take_hit(
        &mut self,
        record: &mut PlayerStats,
        hit: HitOutcome,
        attacker_px: (i32, i32),
        player_px: (i32, i32),
        reaction: HitReaction,
    ) -> HitTaken {
        if self.is_invulnerable() {
            return HitTaken::Ignored;
        }
        let raw = hit.hit >> COUNTER_SHIFT;
        let hp_lost = u16::try_from(raw).unwrap_or(u16::MAX).min(record.hp);
        record.hp -= hp_lost;

        self.invulnerable = reaction.invulnerable_frames;
        self.knockback = (
            away(player_px.0, attacker_px.0, reaction.knockback_speed.0),
            away(player_px.1, attacker_px.1, reaction.knockback_speed.1),
        );
        self.knockback_left = reaction.knockback_frames;

        let defeat = if record.hp == 0 {
            PlayerDefeat::Defeated
        } else {
            PlayerDefeat::Alive
        };
        HitTaken::Hurt { hp_lost, defeat }
    }
}

fn away(player: i32, attacker: i32, speed: i32) -> i32 {
    if player < attacker { -speed } else { speed }
}

/// The fight-state object (`FUN_08033A2A`, vtable `0x0804AB04`) damages the player on frames where
/// `clock & 0xF == 0` (confirmed: the mask is the literal test in the decompile; the clock is the
/// word at IWRAM `0x03000F90 + 4`, which counts frames **inferred**).
pub const FIGHT_TICK_MASK: u32 = 0xF;
/// The object check `FUN_08029902` (vtable `0x0804AA94`, slot 1) sends a one-HP hit on frames where
/// `clock & 0x3F == 0` (confirmed mask).
pub const DEFEAT_CHECK_TICK_MASK: u32 = 0x3F;
/// The hit `FUN_08029902` sends: `0x400`, one whole HP in 1/1024 units (confirmed literal).
pub const ONE_HP_HIT: u32 = 1 << COUNTER_SHIFT;
/// Bit 0 of the record's byte `+0x13`. When set, `FUN_08010BF2` runs the effective-stat pass
/// (`FUN_08013C66`) after a hit (confirmed bit test; the meaning of the bit is **open**).
pub const RECORD_FLAG_RECALC_STATS: u8 = 0x01;

/// The hit value a fight-state tick deals: the attacker's `+0x1B2` word (`FUN_08033A2A` reads it
/// as a `ushort`, so the byte at `+0x1B3` is included; the Secondary-route offence is the byte at
/// `+0x1B2`, `stat_0e`) shifted by `COUNTER_SHIFT`. The whole-HP split then returns the value
/// itself (confirmed code).
pub fn fight_tick_hit(attacker_offence: u16) -> u32 {
    u32::from(attacker_offence) << COUNTER_SHIFT
}

/// True on a frame where the fight-state object applies its tick (`FUN_08033A2A`, confirmed mask).
pub fn fight_tick_due(frame: u32) -> bool {
    frame & FIGHT_TICK_MASK == 0
}

/// True on a frame where the one-HP object check applies its tick (`FUN_08029902`, confirmed mask).
pub fn defeat_check_tick_due(frame: u32) -> bool {
    frame & DEFEAT_CHECK_TICK_MASK == 0
}

/// The result of one hit on the player's HP word through the actor's slot `0x5C` (`FUN_08010BF2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerHit {
    /// The gate (`*(0x03001C34) + 4 != 0`) is set, or the hit is zero. Nothing changed.
    Ignored,
    /// The hit went into the sub-HP remainder but did not reach one whole HP.
    Held,
    /// Whole HP were taken. `defeated` is true when HP is now zero; `recalc_stats` is the record
    /// flag from [`RECORD_FLAG_RECALC_STATS`]. At zero the game calls the actor's slot `0x7C`,
    /// which forwards to the current state object (the handler is **open**).
    Lost {
        hp_lost: u16,
        defeated: bool,
        recalc_stats: bool,
    },
    /// HP was already zero. The game reports the object as done and changes nothing.
    AlreadyDefeated,
}

/// The whole HP a hit takes from `hp` through the sub-HP accumulator (`FUN_08010BF2`, confirmed
/// arithmetic): `remainder + hit`, the whole part (`>> 10`) comes off, the rest stays in `remainder`.
/// None when no whole HP is lost this hit (the remainder is kept) or the hit does not fit in `i32`.
/// The loss is clamped at `hp`. The unit is 1/1024 HP: a drain tick of `0x400` is one HP
/// (`docs/re/player-damage.md`, section 9c).
pub fn hp_loss_from_hit(hp: u16, remainder: &mut i32, hit: u32) -> Option<u16> {
    let hit_signed = i32::try_from(hit).ok()?;
    let total = remainder.wrapping_add(hit_signed);
    let whole = total >> COUNTER_SHIFT;
    *remainder = total.wrapping_sub(whole.wrapping_shl(COUNTER_SHIFT));
    let whole = u32::try_from(whole).ok().filter(|whole| *whole > 0)?;
    u16::try_from(whole.min(u32::from(hp)))
        .ok()
        .filter(|loss| *loss > 0)
}

/// Applies one hit value to the player's HP word (`FUN_08010BF2`, confirmed arithmetic).
///
/// `remainder` is the actor's sub-HP accumulator at `+0x228`, in 1/1024 HP, and is updated in
/// place. `gate_open` is true when the player object's `+4` word is zero (the test at the top of
/// the routine). `record_flags` is the record's byte `+0x13`. Hit values are below `2^31`; a larger
/// value would wrap in the ROM's signed sum and is reported as [`PlayerHit::Held`].
pub fn damage_to_player(
    record: &mut PlayerStats,
    remainder: &mut i32,
    hit: u32,
    gate_open: bool,
    record_flags: u8,
) -> PlayerHit {
    if !gate_open || hit == 0 {
        return PlayerHit::Ignored;
    }
    if record.hp == 0 {
        return PlayerHit::AlreadyDefeated;
    }
    let Some(hp_lost) = hp_loss_from_hit(record.hp, remainder, hit) else {
        return PlayerHit::Held;
    };
    record.hp -= hp_lost;
    PlayerHit::Lost {
        hp_lost,
        defeated: record.hp == 0,
        recalc_stats: record_flags & RECORD_FLAG_RECALC_STATS != 0,
    }
}

/// The player's HP test that the fight-state and object-check routines make before they tick
/// (`FUN_08033A2A` and `FUN_08029902`, confirmed `hp < 1` test). True means the routine reports
/// done. The caller decides what ends: the routines do not change state on this path.
pub fn fight_is_over(record: &PlayerStats) -> bool {
    record.hp == 0
}

/// The player's defeat state (HP zero), as the HP-zero tests in `FUN_08033A2A`, `FUN_08029902`
/// and `FUN_08033ADA` read it. The response at zero is **open**.
pub fn player_defeat(record: &PlayerStats) -> PlayerDefeat {
    if record.hp == 0 {
        PlayerDefeat::Defeated
    } else {
        PlayerDefeat::Alive
    }
}

/// The reaction the decoded player-damage paths apply: none. `FUN_08010BF2` and the fight tick
/// start no invulnerability and no knockback (their code has no such store; confirmed absence in
/// those paths). Other hit sources may differ (**open**).
pub const DECODED_HIT_REACTION: HitReaction = HitReaction {
    invulnerable_frames: 0,
    knockback_speed: (0, 0),
    knockback_frames: 0,
};

/// Offset of the hit descriptor inside a contact message (`FUN_08010DDE` passes `msg + 0x14`
/// to `FUN_0800E9D8`, confirmed). Inside the descriptor: `+0x00` route byte, `+0x04` power,
/// `+0x08` descriptor pointer, `+0x0C` owner, `+0x10` crit flag out, `+0x14` damage out and
/// `+0x18` scaled hit out (confirmed offsets, from the resolve routine).
pub const CONTACT_DESCRIPTOR_OFFSET: u32 = 0x14;
/// Descriptor offset of the damage the resolve routine writes (`FUN_0800E9D8`, confirmed).
pub const CONTACT_DAMAGE_OUT: u32 = 0x14;
/// Descriptor offset of the scaled hit value the resolve routine writes (`FUN_0800E9D8`, confirmed).
pub const CONTACT_HIT_OUT: u32 = 0x18;

/// A message's box `(x0, y0, x1, y1)` in whole pixels, as `FUN_08010DDE` reads it from message words
/// `+4..+0x10` (confirmed order) and the player's box comes from `FUN_0800FE78`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContactBox {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl ContactBox {
    /// The strict overlap test of `FUN_08010DDE`: each edge of `self` is compared against the
    /// opposite edge of `other` with `<`, so touching edges do not overlap.
    pub fn overlaps_strict(&self, other: ContactBox) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }
}

/// String ID `"Start Fight"` in the Dojo versus setup menu (`0x080237F0`, `0x0806BE68`).
pub const DOJO_STRING_START_FIGHT: u16 = 0x60;
/// String ID `"Round 1"` (`0x6A` = 106); `DojoMatchScene` (`0x0802193A`) adds `p1_wins + p2_wins`.
pub const DOJO_STRING_ROUND_BASE: u16 = 0x6A;
/// String ID `"You Win!!"` (`0x6F` = 111), shown on a non-deciding round win (`0x08021DA2`).
pub const DOJO_STRING_YOU_WIN: u16 = 0x6F;
/// String ID `"You Lose!!"` (`0x70` = 112), shown on a non-deciding round loss (`0x08021D7C`).
pub const DOJO_STRING_YOU_LOSE: u16 = 0x70;
/// String ID `"Draw!!"` (`0x71` = 113), shown on a double KO or timeout (`0x08021DAE`).
pub const DOJO_STRING_DRAW: u16 = 0x71;
/// String ID `"Grab your prize!"` (`0x72` = 114), shown on the match-winning round (`0x08021D98`).
pub const DOJO_STRING_GRAB_YOUR_PRIZE: u16 = 0x72;
/// String ID `"Go back to training!"` (`0x73` = 115), shown on the match-losing round (`0x08021D72`).
pub const DOJO_STRING_GO_BACK_TO_TRAINING: u16 = 0x73;
/// String ID `"Pause"` (`0x27` = 39), shown when either Dojo player pauses (`0x08021E7C`).
pub const DOJO_STRING_PAUSE: u16 = 0x27;

/// Initial Dojo round timer in seconds (`0xB4` = 180s, `0x08021C4A`).
pub const DOJO_ROUND_DURATION_SECS: u32 = 0xB4;
/// Frames per second for the Dojo round timer and post-KO freeze (`0x3C` = 60, `0x08021C4E`, `0x08021DBE`).
pub const DOJO_FRAMES_PER_SECOND: u32 = 0x3C;
/// Post-KO frame count at which Dojo inputs are locked (`0xFF + 0x1D` = 284, `0x08021D3A`).
pub const DOJO_ROUND_END_INPUT_LOCK_FRAMES: u32 = 0x11C;
/// Post-KO / timeout hold frames before `DojoRoundScene` returns (`0xFF + 0x2D` = 300, `0x08021DC4`).
pub const DOJO_ROUND_END_HOLD_FRAMES: u32 = 0x12C;
/// Dojo arena spawn X coordinate passed to `FUN_08008E70` (`0x98` = 152, `0x0802193A`).
pub const DOJO_ARENA_SPAWN_X: i16 = 0x98;
/// Dojo arena spawn Y coordinate passed to `FUN_08008E70` (`0xDC` = 220, `0x0802193A`).
pub const DOJO_ARENA_SPAWN_Y: i16 = 0xDC;

/// Character stat mode chosen in the Dojo setup scene (`vtable 0x0804A3BC`, `0x08023AAA`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DojoCharacterMode {
    /// Fixed balanced tournament roster (`*(u8*)cfg == 1`, default in `0x080237F0`).
    Balanced,
    /// Characters loaded from each player's save slot (`*(u8*)cfg == 0`).
    InGame,
}

/// Round-count setting chosen in the Dojo setup scene (`0x080237F0`, `0x08023AAA`).
///
/// The setup scene writes `choice - 2` (`0`, `2`, `4`) into `cfg+4` (default `3` in `0x080237F0`),
/// and both `DojoMatchScene` (`0x0802193A`) and `DojoRoundScene` (`0x08021D6A`) test
/// `wins > (raw >> 1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DojoRounds {
    /// Best of 1 (first to 1 win; setup choice 2 -> raw `0`).
    One,
    /// Best of 3 (first to 2 wins; setup choice 4 -> raw `2`, default raw `3`).
    Three,
    /// Best of 5 (first to 3 wins; setup choice 6 -> raw `4`).
    Five,
}

impl DojoRounds {
    /// Maps a Dojo setup menu item ID (`0x08023AAA` switch cases `2`, `4`, `6`) to a round setting.
    pub fn from_setup_choice(choice: u32) -> Option<Self> {
        match choice {
            2 => Some(Self::One),
            4 => Some(Self::Three),
            6 => Some(Self::Five),
            _ => None,
        }
    }

    /// Raw integer written to `cfg+4` by `0x08023B4A` (`choice - 2`).
    pub const fn raw_setting(self) -> u32 {
        match self {
            Self::One => 0,
            Self::Three => 2,
            Self::Five => 4,
        }
    }

    /// Number of round wins required to win the match: `(raw >> 1) + 1` (`0x0802193A`, `0x08021D6A`).
    pub const fn wins_needed(self) -> u8 {
        ((self.raw_setting() >> 1) + 1) as u8
    }
}

/// Configuration state built by `DojoSetupScene` (`vtable 0x0804A3BC`, `0x080237F0` / `0x08023AAA`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DojoSetupConfig {
    pub mode: DojoCharacterMode,
    pub rounds: DojoRounds,
}

impl Default for DojoSetupConfig {
    /// Matches `FUN_080237F0`: Balanced Mode (`1`) and 3 Rounds (`3`, i.e. first to 2 wins).
    fn default() -> Self {
        Self {
            mode: DojoCharacterMode::Balanced,
            rounds: DojoRounds::Three,
        }
    }
}

/// Return code of `DojoRoundScene::vt[10]` (`0x08021CC0`, `vtable 0x08049424`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DojoRoundOutcome {
    /// Return code `1`: Fighter 0 (local player) reached 0 HP; Player 2 wins the round.
    Player2Win,
    /// Return code `2`: Fighter 1 (opponent) reached 0 HP; Player 1 wins the round.
    Player1Win,
    /// Return code `3`: Double KO on the same frame or 180-second timer expired.
    Draw,
    /// Return code `0xFF`: Link cable disconnect flag (`[0x03002BFC + 0x0C] != 0`).
    Disconnected,
}

impl DojoRoundOutcome {
    /// Exact integer return value of `0x08021CC0` consumed by `DojoMatchScene` (`0x0802193A`).
    pub const fn code(self) -> u8 {
        match self {
            Self::Player2Win => 1,
            Self::Player1Win => 2,
            Self::Draw => 3,
            Self::Disconnected => 0xFF,
        }
    }
}

/// Per-frame status of `DojoRoundState::step` (`0x08021CC0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DojoRoundStep {
    /// Round is still in progress (or holding after a banner was already shown).
    Running { inputs_locked: bool, paused: bool },
    /// The round just resolved and spawned its result banner (`0x08021D56..0x08021DC0`).
    BannerShown {
        outcome: DojoRoundOutcome,
        banner_string_id: u16,
        inputs_locked: bool,
    },
    /// The 300-frame post-round hold completed (or link disconnected) and the scene popped.
    Finished(DojoRoundOutcome),
}

/// Per-round state machine for `DojoRoundScene` (`vtable 0x08049424`, `0x08021C40` / `0x08021CC0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DojoRoundState {
    rounds: DojoRounds,
    p1_wins: u8,
    p2_wins: u8,
    timer_secs: u32,
    sub_second_frames: u32,
    end_timer: u32,
    post_ko_freeze: u32,
    paused: bool,
    pause_owner_mask: u8,
    inputs_locked: bool,
    banner_shown: bool,
}

impl DojoRoundState {
    /// Initializes a new Dojo round (`0x08021C40`: 180s timer, 60f sub-second counter, unpaused).
    pub fn new(rounds: DojoRounds, p1_wins: u8, p2_wins: u8) -> Self {
        Self {
            rounds,
            p1_wins,
            p2_wins,
            timer_secs: DOJO_ROUND_DURATION_SECS,
            sub_second_frames: DOJO_FRAMES_PER_SECOND,
            end_timer: 0,
            post_ko_freeze: 0,
            paused: false,
            pause_owner_mask: 0,
            inputs_locked: false,
            banner_shown: false,
        }
    }

    /// Remaining round time in whole seconds (`[0x03002BFC + 0x04]`).
    pub const fn timer_secs(&self) -> u32 {
        self.timer_secs
    }

    /// Whether fighter inputs are currently frozen (`[0x03002BFC + 0x10] != 0`).
    pub const fn inputs_locked(&self) -> bool {
        self.inputs_locked
    }

    /// Whether the round is currently paused (`self+0x18 != 0`).
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Advances one frame of `DojoRoundScene::vt[10]` (`0x08021CC0`).
    pub fn step(
        &mut self,
        p1_hp: i16,
        p2_hp: i16,
        p1_start_pressed: bool,
        p2_start_pressed: bool,
        disconnected: bool,
    ) -> DojoRoundStep {
        if disconnected {
            return DojoRoundStep::Finished(DojoRoundOutcome::Disconnected);
        }

        let mut banner_event: Option<(DojoRoundOutcome, u16)> = None;

        if !self.paused || self.end_timer > 0 {
            let mut result_mask: u8 = 0;
            if p1_hp == 0 {
                result_mask |= 1;
            }
            if p2_hp == 0 {
                result_mask |= 2;
            }

            if self.timer_secs > 0 {
                self.sub_second_frames = self.sub_second_frames.saturating_sub(1);
                if self.sub_second_frames == 0 {
                    self.sub_second_frames = DOJO_FRAMES_PER_SECOND;
                    self.timer_secs -= 1;
                    if self.timer_secs == 0 && result_mask == 0 {
                        self.inputs_locked = true;
                    }
                }
            }

            if self.end_timer >= DOJO_ROUND_END_INPUT_LOCK_FRAMES {
                self.inputs_locked = true;
            }

            if self.timer_secs == 0 && result_mask == 0 {
                result_mask = 3;
            }

            if result_mask == 0 {
                self.end_timer = 0;
            } else {
                let outcome = match result_mask {
                    1 => DojoRoundOutcome::Player2Win,
                    2 => DojoRoundOutcome::Player1Win,
                    _ => DojoRoundOutcome::Draw,
                };

                if !self.banner_shown {
                    let threshold = self.rounds.raw_setting() >> 1;
                    let banner_id = match outcome {
                        DojoRoundOutcome::Player2Win => {
                            if u32::from(self.p2_wins) + 1 > threshold {
                                DOJO_STRING_GO_BACK_TO_TRAINING
                            } else {
                                DOJO_STRING_YOU_LOSE
                            }
                        }
                        DojoRoundOutcome::Player1Win => {
                            if u32::from(self.p1_wins) + 1 > threshold {
                                DOJO_STRING_GRAB_YOUR_PRIZE
                            } else {
                                DOJO_STRING_YOU_WIN
                            }
                        }
                        DojoRoundOutcome::Draw | DojoRoundOutcome::Disconnected => DOJO_STRING_DRAW,
                    };
                    self.banner_shown = true;
                    self.post_ko_freeze = DOJO_FRAMES_PER_SECOND;
                    banner_event = Some((outcome, banner_id));
                }

                self.end_timer += 1;
                if self.end_timer >= DOJO_ROUND_END_HOLD_FRAMES {
                    return DojoRoundStep::Finished(outcome);
                }
            }

            if self.post_ko_freeze > 0 {
                self.post_ko_freeze -= 1;
            }
        }

        // Pause toggle (`0x08021E0A..0x08021EAA`): only active while `end_timer == 0`.
        if self.end_timer != 0 {
            self.paused = false;
        } else if p1_start_pressed || p2_start_pressed {
            if !self.paused {
                let mut mask = 0u8;
                if p2_start_pressed {
                    mask |= 1;
                }
                if p1_start_pressed {
                    mask |= 2;
                }
                self.pause_owner_mask = mask;
                self.paused = true;
            } else {
                let owner_unpaused = (p2_start_pressed && (self.pause_owner_mask & 1) != 0)
                    || (p1_start_pressed && (self.pause_owner_mask & 2) != 0);
                if owner_unpaused {
                    self.paused = false;
                }
            }
        }

        match banner_event {
            Some((outcome, banner_string_id)) => DojoRoundStep::BannerShown {
                outcome,
                banner_string_id,
                inputs_locked: self.inputs_locked,
            },
            None => DojoRoundStep::Running {
                inputs_locked: self.inputs_locked,
                paused: self.paused,
            },
        }
    }
}

/// Final outcome of a multi-round Dojo match (`DojoMatchScene`, `vtable 0x08049450`, `0x0802193A`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DojoMatchOutcome {
    Player1Victory,
    Player2Victory,
    Disconnected,
}

/// Match-level round scoreboard for `DojoMatchScene` (`vtable 0x08049450`, `0x08021874` / `0x0802193A`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DojoMatchState {
    config: DojoSetupConfig,
    p1_wins: u8,
    p2_wins: u8,
}

impl DojoMatchState {
    /// Initializes a new Dojo match (`0x08021874`: zeroes both players' win counters).
    pub const fn new(config: DojoSetupConfig) -> Self {
        Self {
            config,
            p1_wins: 0,
            p2_wins: 0,
        }
    }

    pub const fn p1_wins(&self) -> u8 {
        self.p1_wins
    }

    pub const fn p2_wins(&self) -> u8 {
        self.p2_wins
    }

    /// String ID pushed to the Round Banner scene `0x0804A8AC` (`0x6A + p1_wins + p2_wins`, `0x0802193A`).
    pub const fn current_round_string_id(&self) -> u16 {
        DOJO_STRING_ROUND_BASE + (self.p1_wins as u16) + (self.p2_wins as u16)
    }

    /// Checks whether either player has exceeded `rounds >> 1` (`0x0802193A`).
    pub const fn match_winner(&self) -> Option<DojoMatchOutcome> {
        let threshold = (self.config.rounds.raw_setting() >> 1) as u8;
        if self.p1_wins > threshold {
            Some(DojoMatchOutcome::Player1Victory)
        } else if self.p2_wins > threshold {
            Some(DojoMatchOutcome::Player2Victory)
        } else {
            None
        }
    }

    /// Creates a `DojoRoundState` for the next round using the current score.
    pub fn next_round(&self) -> DojoRoundState {
        DojoRoundState::new(self.config.rounds, self.p1_wins, self.p2_wins)
    }

    /// Applies a completed round's outcome (`0x0802193A`: `1 -> p2++`, `2 -> p1++`, `3 -> draw`, `0xFF -> abort`).
    pub fn record_round(&mut self, outcome: DojoRoundOutcome) -> Option<DojoMatchOutcome> {
        match outcome {
            DojoRoundOutcome::Player2Win => {
                self.p2_wins = self.p2_wins.saturating_add(1);
                self.match_winner()
            }
            DojoRoundOutcome::Player1Win => {
                self.p1_wins = self.p1_wins.saturating_add(1);
                self.match_winner()
            }
            DojoRoundOutcome::Draw => self.match_winner(),
            DojoRoundOutcome::Disconnected => Some(DojoMatchOutcome::Disconnected),
        }
    }
}

/// Button mask tested by the grab-struggle escape loop (`FUN_08033A2A`: A, B, and D-pad, `0xF3`).
pub const GRAB_ESCAPE_INPUT_MASK: u16 = 0xF3;
/// Number of button presses required to break out of a grab (`8 < count` in `FUN_08033A2A`).
pub const GRAB_ESCAPE_PRESSES_REQUIRED: u32 = 9;
/// Idle frames after which the grab-struggle press counter resets (`10 < frame - last` in `FUN_08033A2A`).
pub const GRAB_ESCAPE_IDLE_RESET_FRAMES: u32 = 11;

/// Result of one frame of the enemy grab-struggle state (`FUN_08033A2A`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrabStruggleStep {
    /// Grab continues; `tick_damage_hit` is `Some(attacker_offence << 10)` every 16 frames.
    Holding { tick_damage_hit: Option<u32> },
    /// Player mashed 9 valid inputs without an 11-frame pause and broke free.
    Escaped,
    /// Player reached 0 HP (or left the grabbed state).
    EndedByDefeat,
}

/// State machine for the enemy grab / mash-to-escape loop (`FUN_08033A2A`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GrabStruggleState {
    last_input_frame: u32,
    press_count: u32,
}

impl GrabStruggleState {
    /// Advances one frame of `FUN_08033A2A`.
    pub fn step(
        &mut self,
        frame: u32,
        buttons_pressed: u16,
        player_hp: i16,
        attacker_offence: u16,
    ) -> GrabStruggleStep {
        if player_hp < 1 {
            return GrabStruggleStep::EndedByDefeat;
        }
        if (buttons_pressed & GRAB_ESCAPE_INPUT_MASK) != 0 {
            self.last_input_frame = frame;
            self.press_count += 1;
            if self.press_count >= GRAB_ESCAPE_PRESSES_REQUIRED {
                return GrabStruggleStep::Escaped;
            }
        } else if frame.saturating_sub(self.last_input_frame) >= GRAB_ESCAPE_IDLE_RESET_FRAMES {
            self.press_count = 0;
        }
        let tick_damage_hit = if fight_tick_due(frame) {
            Some(fight_tick_hit(attacker_offence))
        } else {
            None
        };
        GrabStruggleStep::Holding { tick_damage_hit }
    }
}

/// One scripted boss phase entry from the list-0 defeat-closure table (`0x0800F68C`, `0x0800F67E`,
/// `0x0800424E` `run_package_closure`, extracted to `assets/content/defeat-packages.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BossPhaseTrigger {
    pub list_index: u16,
    pub enemy_type: u16,
    pub defeat_package: u16,
}

/// The three-phase Janemba story boss chain in group 18, area 14 (`assets/content/defeat-packages.json`):
/// - Phase 1 (type 51, entry `0x0808CB70`): defeat runs package 450 (Vegeta takes over).
/// - Phase 2 (type 122, entry `0x0808CB98`): defeat runs package 451 (Goku/Vegeta fusion dance loop).
/// - Phase 3 (type 122, entry `0x0808CBC0`): defeat runs package 452 (Janemba ending, sets flag 125).
pub const JANEMBA_BOSS_PHASES: [BossPhaseTrigger; 3] = [
    BossPhaseTrigger {
        list_index: 0,
        enemy_type: 51,
        defeat_package: 450,
    },
    BossPhaseTrigger {
        list_index: 1,
        enemy_type: 122,
        defeat_package: 451,
    },
    BossPhaseTrigger {
        list_index: 2,
        enemy_type: 122,
        defeat_package: 452,
    },
];

/// Resolves the defeat sequence package ID for a scripted boss phase (`0x0800F67E` -> `0x0800424E`).
pub fn boss_defeat_package(
    phases: &[BossPhaseTrigger],
    list_index: u16,
    enemy_type: u16,
) -> Option<u16> {
    phases
        .iter()
        .find(|phase| phase.list_index == list_index && phase.enemy_type == enemy_type)
        .map(|phase| phase.defeat_package)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn tables() -> CombatTables {
        match CombatTables::from_json(COMBAT_JSON) {
            Ok(tables) => tables,
            Err(error) => panic!("combat.json must load: {error}"),
        }
    }

    fn stats(stat_0d: u8, stat_0e: u8, stat_0f: u8, stat_10: u8, stat_11: u8) -> CombatStats {
        CombatStats {
            stat_0d,
            stat_0e,
            stat_0f,
            stat_10,
            stat_11,
        }
    }

    fn primary(power: u32, scale: u32, skip_crit: bool) -> HitDescriptor {
        HitDescriptor {
            class: 0,
            route: HitRoute::Primary,
            skip_crit,
            power,
            scale,
        }
    }

    #[test]
    fn new_game_record_is_the_status_screen_at_level_six() {
        let tables = tables();
        let record = tables
            .new_game_record(0)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(record.hp, 135);
        assert_eq!(record.max_hp, 135);
        assert_eq!(record.ki, 90);
        assert_eq!(record.max_ki, 90);
        assert_eq!(record.exp, 2200);
        assert_eq!(tables.level_from_xp(record.exp), 60);
        assert_eq!(tables.xp_to_next_level(record.exp), 675);
        assert_eq!(
            (
                record.strength,
                record.power,
                record.endurance,
                record.speed
            ),
            (27, 26, 27, 50)
        );
        assert_eq!(record.stat_points, 0);
    }

    #[test]
    fn experience_table_round_trips_levels() {
        let tables = tables();
        assert_eq!(tables.max_level(), 200);
        assert_eq!(tables.xp_for_level(49), None);
        assert_eq!(tables.xp_for_level(50), Some(0));
        assert_eq!(tables.xp_for_level(60), Some(2200));
        assert_eq!(tables.xp_for_level(200), Some(50_410_227));
        assert_eq!(tables.xp_for_level(201), None);
        assert_eq!(tables.level_from_xp(0), 50);
        assert_eq!(tables.level_from_xp(2199), 59);
        assert_eq!(tables.level_from_xp(2200), 60);
        assert_eq!(tables.level_from_xp(u32::MAX), 200);
        assert_eq!(tables.xp_to_next_level(u32::MAX), 0);
    }

    #[test]
    fn rejects_unsorted_thresholds() {
        let json = br#"{"experience":{"first_level":50,"thresholds":[0,10,5]},
            "growth_profiles":{"profiles":[]},"character_table":{"entries":[]},
            "templates":{"entries":[]},"constants":{"hit_scale_pool_0800eb40":1,
            "regen_active_ki_pool_0800e3a8":1,"regen_other_pool_0800e3ac":1}}"#;
        assert!(matches!(
            CombatTables::from_json(json),
            Err(CombatError::ExperienceNotSorted)
        ));
    }

    #[test]
    fn growth_step_matches_hand_computed_rolls() {
        let profile = [0x50000, 0x60000, 0x200, 0x400, 0x100, 0x30000, 0x80, 0x500];
        let mut zero = PlayerStats {
            hp: 135,
            max_hp: 135,
            ki: 90,
            max_ki: 90,
            exp: 2200,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        };
        growth_step(&mut zero, &profile, [0, 0, 0, 0]);
        assert_eq!((zero.hp, zero.max_hp), (143, 143));
        assert_eq!((zero.ki, zero.max_ki), (94, 94));
        assert_eq!(zero.stat_points, 3);

        let mut high = PlayerStats {
            hp: 135,
            max_hp: 135,
            ki: 90,
            max_ki: 90,
            exp: 2200,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        };
        growth_step(&mut high, &profile, [255, 255, 255, 255]);
        assert_eq!((high.hp, high.max_hp), (148, 148));
        assert_eq!((high.ki, high.max_ki), (94, 94));
    }

    #[test]
    fn level_up_from_new_game_uses_the_profile_and_stat_points() {
        let tables = tables();
        let profile = match tables.growth_profile(0) {
            Some(profile) => *profile,
            None => panic!("growth profile 0 must be extracted"),
        };
        let mut record = tables
            .new_game_record(0)
            .unwrap_or_else(|error| panic!("{error}"));
        let mut rng = GameRng::from_state(1, 2);
        tables.level_up(&mut record, &profile, 60, 62, &mut rng);
        assert_eq!(record.stat_points, 6);
        assert!(record.max_hp > 135 && record.max_hp < 135 + 2 * 20);
        assert_eq!(record.hp, record.max_hp);
    }

    #[test]
    fn gain_experience_levels_up_at_the_threshold() {
        let tables = tables();
        let profile_entry = match tables.character(2) {
            Some(entry) => *entry,
            None => panic!("character 2 must be extracted"),
        };
        let mut record = tables
            .new_game_record(0)
            .unwrap_or_else(|error| panic!("{error}"));
        let mut rng = GameRng::from_state(3, 4);
        assert_eq!(
            tables.gain_experience(&mut record, profile_entry, 674, &mut rng),
            None
        );
        assert_eq!(record.exp, 2874);
        assert_eq!(
            tables.gain_experience(&mut record, profile_entry, 1, &mut rng),
            Some(LevelRange { from: 60, to: 61 })
        );
        assert_eq!(record.stat_points, 3);
    }

    #[test]
    fn gain_experience_needs_hp_and_the_experience_flag() {
        let tables = tables();
        let mut record = tables
            .new_game_record(0)
            .unwrap_or_else(|error| panic!("{error}"));
        let mut rng = GameRng::from_state(3, 4);
        let no_flag = CharacterEntry {
            index: 0,
            flags: 0,
            growth_index: 0,
            profile_key: 0,
            name_id: 0,
            name_upper_id: 0,
        };
        assert_eq!(
            tables.gain_experience(&mut record, no_flag, 5000, &mut rng),
            None
        );
        assert_eq!(record.exp, 2200);
        record.hp = 0;
        let flagged = CharacterEntry {
            flags: 0x10,
            ..no_flag
        };
        assert_eq!(
            tables.gain_experience(&mut record, flagged, 5000, &mut rng),
            None
        );
        assert_eq!(record.exp, 2200);
    }

    #[test]
    fn ki_cost_scales_by_sixteenths() {
        assert_eq!(ki_cost(KI_BLAST_COST, KI_SCALE_ONE), 160);
        assert_eq!(ki_cost(KI_BLAST_COST, 8), 80);
        assert_eq!(ki_cost(160, 0), 0);
    }

    #[test]
    fn ki_blast_cost_is_not_payable_at_new_game_ki() {
        let record = PlayerStats {
            hp: 135,
            max_hp: 135,
            ki: 90,
            max_ki: 90,
            exp: 2200,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        };
        let blast = ki_cost(KI_BLAST_COST, KI_SCALE_ONE);
        assert_eq!(blast, 160);
        assert!(!record.can_pay_ki(blast), "160 Ki cannot be paid from 90");
    }

    #[test]
    fn fraction_cost_is_payable_at_new_game_ki_and_matches_emulator_drop() {
        assert_eq!(ki_fraction_cost(90), 5);
        assert_eq!(ki_fraction_cost(200), 11);
        assert_eq!(ki_fraction_cost(0), 0);
        let mut record = PlayerStats {
            hp: 135,
            max_hp: 135,
            ki: 90,
            max_ki: 90,
            exp: 2200,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        };
        let cost = ki_fraction_cost(record.max_ki);
        assert!(record.can_pay_ki(cost));
        record.pay_ki(cost);
        assert_eq!(record.ki, 85);
    }

    #[test]
    fn regen_tick_gives_active_ki_and_others_hp_and_ki() {
        let tables = tables();
        let base = PlayerStats {
            hp: 100,
            max_hp: 135,
            ki: 0,
            max_ki: 90,
            exp: 0,
            strength: 0,
            endurance: 0,
            power: 0,
            speed: 0,
            stat_points: 0,
        };
        let mut records = [base; 9];
        tables.regen_tick(&mut records, 0);
        assert_eq!(records[0].ki, 2);
        assert_eq!(records[0].hp, 100);
        assert_eq!(records[1].hp, 106);
        assert_eq!(records[1].ki, 4);
    }

    #[test]
    fn regen_caps_at_max() {
        assert_eq!(regen_gain(89, 90, 0x7AE), 90);
        assert_eq!(regen_gain(134, 135, 0xCCD), 135);
    }

    #[test]
    fn regen_clock_ticks_every_596_calls() {
        let mut clock = RegenClock::default();
        let ticks: Vec<usize> = (1..=1200).filter(|_| clock.tick()).collect();
        assert_eq!(ticks.len(), 2);
        let mut clock = RegenClock::default();
        let first = (1..).find(|_| clock.tick());
        assert_eq!(first, Some(596));
    }

    #[test]
    fn primary_hit_matches_hand_computed_damage() {
        let tables = tables();
        let attacker = stats(27, 0, 0, 0, 0);
        let target = stats(0, 0, 27, 128, 0);
        let outcome = tables.resolve_hit(&attacker, &target, primary(100, 16, true), false, 0);
        assert_eq!(outcome.damage, 76);
        assert_eq!(outcome.hit, 76);
        assert!(!outcome.crit);
    }

    #[test]
    fn high_defence_reduces_the_damage_term() {
        let tables = tables();
        let attacker = stats(27, 0, 0, 0, 0);
        let target = stats(0, 0, 250, 128, 0);
        let outcome = tables.resolve_hit(&attacker, &target, primary(100, 16, true), false, 0);
        assert_eq!(outcome.damage, 38);
        assert_eq!(outcome.hit, 38);
    }

    #[test]
    fn crit_scales_power_by_one_and_a_half() {
        let tables = tables();
        let attacker = stats(27, 0, 0, 0, 0);
        let target = stats(0, 0, 27, 128, 0);
        let outcome = tables.resolve_hit(&attacker, &target, primary(100, 16, false), true, 0);
        assert!(outcome.crit);
        assert_eq!(outcome.damage, 114);
        assert_eq!(outcome.hit, 114);
    }

    #[test]
    fn crit_is_ignored_when_skipped() {
        let tables = tables();
        let attacker = stats(27, 0, 0, 0, 0);
        let target = stats(0, 0, 27, 128, 0);
        let outcome = tables.resolve_hit(&attacker, &target, primary(100, 16, true), true, 0);
        assert!(!outcome.crit);
        assert_eq!(outcome.damage, 76);
    }

    #[test]
    fn secondary_route_uses_second_stats_and_no_power_scaling() {
        let tables = tables();
        let attacker = stats(27, 10, 0, 0, 0);
        let target = stats(0, 0, 27, 0, 128);
        let hit = HitDescriptor {
            class: 0,
            route: HitRoute::Secondary,
            skip_crit: false,
            power: 100,
            scale: 16,
        };
        let outcome = tables.resolve_hit(&attacker, &target, hit, true, 0);
        assert!(!outcome.crit);
        assert_eq!(outcome.damage, 22);
        assert_eq!(outcome.hit, 22);
    }

    #[test]
    fn enemy_contact_descriptor_is_secondary_without_crit() {
        let tables = tables();
        let attacker = stats(27, 40, 0, 0, 0);
        let target = stats(0, 0, 27, 0, 128);
        let outcome = tables.resolve_hit(&attacker, &target, ENEMY_CONTACT_HIT, true, 0);
        assert!(!outcome.crit);
        let unscaled = HitDescriptor {
            class: 0,
            scale: 0x400,
            ..ENEMY_CONTACT_HIT
        };
        let base = tables.resolve_hit(&attacker, &target, unscaled, false, 0);
        assert!(outcome.hit > base.hit);
    }

    #[test]
    fn damage_to_target_draws_crit_then_variance() {
        let tables = tables();
        let attacker = stats(27, 0, 0, 0, 0);
        let target = stats(0, 0, 27, 128, 0);
        let mut rng = GameRng::from_state(0, 0);
        let outcome =
            tables.damage_to_target(&attacker, 0, &target, primary(100, 16, true), &mut rng);
        let mut replay = GameRng::from_state(0, 0);
        let variance = replay.next_range(VARIANCE_RANGE);
        let expected =
            tables.resolve_hit(&attacker, &target, primary(100, 16, true), false, variance);
        assert_eq!(outcome, expected);
    }

    fn enemy_contact() -> HitDescriptor {
        HitDescriptor {
            class: 0,
            route: HitRoute::Secondary,
            skip_crit: false,
            power: 20_000,
            scale: 16,
        }
    }

    fn reaction() -> HitReaction {
        HitReaction {
            invulnerable_frames: 30,
            knockback_speed: (3, 2),
            knockback_frames: 8,
        }
    }

    #[test]
    fn contact_hit_damages_by_the_formula_and_starts_invulnerability() {
        let tables = tables();
        let attacker = stats(0, 27, 0, 0, 0);
        let target = stats(27, 0, 27, 0, 0x80);
        let hit = tables.resolve_hit(&attacker, &target, enemy_contact(), false, 0);
        assert!(
            hit.hit >= 1024,
            "fixture must lose at least one HP: {}",
            hit.hit
        );
        let mut record = tables.new_game_record(0).expect("template 0 exists");
        let before = record.hp;
        let mut state = PlayerHitState::default();

        let taken = state.take_hit(&mut record, hit, (100, 50), (120, 50), reaction());

        let expected_loss = (hit.hit >> COUNTER_SHIFT) as u16;
        assert_eq!(
            taken,
            HitTaken::Hurt {
                hp_lost: expected_loss,
                defeat: PlayerDefeat::Alive,
            }
        );
        assert_eq!(record.hp, before - expected_loss);
        assert!(state.is_invulnerable());
        assert_eq!(state.invulnerable_frames(), 30);
    }

    #[test]
    fn second_contact_during_invulnerability_does_nothing() {
        let tables = tables();
        let attacker = stats(0, 27, 0, 0, 0);
        let target = stats(27, 0, 27, 0, 0x80);
        let hit = tables.resolve_hit(&attacker, &target, enemy_contact(), false, 0);
        let mut record = tables.new_game_record(0).expect("template 0 exists");
        let mut state = PlayerHitState::default();
        state.take_hit(&mut record, hit, (100, 50), (120, 50), reaction());
        let after_first = record;
        let state_after_first = state;

        let taken = state.take_hit(&mut record, hit, (100, 50), (120, 50), reaction());

        assert_eq!(taken, HitTaken::Ignored);
        assert_eq!(record, after_first);
        assert_eq!(state, state_after_first);
    }

    #[test]
    fn invulnerability_runs_out_after_its_frames() {
        let tables = tables();
        let attacker = stats(0, 27, 0, 0, 0);
        let target = stats(27, 0, 27, 0, 0x80);
        let hit = tables.resolve_hit(&attacker, &target, enemy_contact(), false, 0);
        let mut record = tables.new_game_record(0).expect("template 0 exists");
        let mut state = PlayerHitState::default();
        state.take_hit(&mut record, hit, (100, 50), (120, 50), reaction());
        for _ in 0..30 {
            state.tick();
        }
        assert!(!state.is_invulnerable());
        let taken = state.take_hit(&mut record, hit, (100, 50), (120, 50), reaction());
        assert!(matches!(taken, HitTaken::Hurt { .. }));
    }

    #[test]
    fn knockback_moves_the_player_away_from_the_attacker_then_stops() {
        let tables = tables();
        let attacker = stats(0, 27, 0, 0, 0);
        let target = stats(27, 0, 27, 0, 0x80);
        let hit = tables.resolve_hit(&attacker, &target, enemy_contact(), false, 0);
        let mut record = tables.new_game_record(0).expect("template 0 exists");
        let mut state = PlayerHitState::default();
        let attacker_px = (100, 50);
        let mut player_px = (120, 40);

        state.take_hit(&mut record, hit, attacker_px, player_px, reaction());
        let velocity = state.knockback_velocity();
        assert_eq!(velocity, (3, -2));
        let distance_before =
            (player_px.0 - attacker_px.0).pow(2) + (player_px.1 - attacker_px.1).pow(2);
        for _ in 0..8 {
            player_px = (
                player_px.0 + state.knockback_velocity().0,
                player_px.1 + state.knockback_velocity().1,
            );
            state.tick();
        }
        let distance_after =
            (player_px.0 - attacker_px.0).pow(2) + (player_px.1 - attacker_px.1).pow(2);
        assert!(distance_after > distance_before);
        assert_eq!(state.knockback_velocity(), (0, 0));
    }

    #[test]
    fn sub_hp_hits_accumulate_until_a_whole_hp_comes_off() {
        let mut hp = 100_u16;
        let mut remainder = 0_i32;
        assert_eq!(hp_loss_from_hit(hp, &mut remainder, 600), None);
        assert_eq!(remainder, 600, "600 of 1024 is kept, no HP lost yet");
        assert_eq!(hp_loss_from_hit(hp, &mut remainder, 600), Some(1));
        assert_eq!(remainder, 176, "1200 - 1024 is kept");
        hp -= 1;
        assert_eq!(hp, 99);
        assert_eq!(hp_loss_from_hit(hp, &mut remainder, ONE_HP_HIT), Some(1));
        assert_eq!(remainder, 176);
    }

    #[test]
    fn the_whole_loss_is_clamped_at_the_hp_left() {
        let mut remainder = 0_i32;
        assert_eq!(
            hp_loss_from_hit(3, &mut remainder, 20 << COUNTER_SHIFT),
            Some(3)
        );
        assert_eq!(
            hp_loss_from_hit(0, &mut remainder, 20 << COUNTER_SHIFT),
            None
        );
        assert_eq!(
            hp_loss_from_hit(9, &mut remainder, u32::MAX),
            None,
            "does not fit in i32"
        );
    }

    #[test]
    fn hp_zero_yields_the_defeated_outcome() {
        let tables = tables();
        let attacker = stats(0, 27, 0, 0, 0);
        let target = stats(27, 0, 27, 0, 0x80);
        let hit = tables.resolve_hit(&attacker, &target, enemy_contact(), false, 0);
        let mut record = tables.new_game_record(0).expect("template 0 exists");
        record.hp = 1;
        let mut state = PlayerHitState::default();

        let taken = state.take_hit(&mut record, hit, (100, 50), (120, 50), reaction());

        assert_eq!(
            taken,
            HitTaken::Hurt {
                hp_lost: 1,
                defeat: PlayerDefeat::Defeated,
            }
        );
        assert_eq!(record.hp, 0);
    }
}

#[cfg(test)]
mod player_damage_tests {
    use super::*;

    fn record(hp: u16) -> PlayerStats {
        PlayerStats {
            hp,
            max_hp: 135,
            ki: 90,
            max_ki: 90,
            exp: 0,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        }
    }

    #[test]
    fn a_sub_hp_hit_is_held_in_the_remainder() {
        let mut hp = record(10);
        let mut remainder = 0;
        let taken = damage_to_player(&mut hp, &mut remainder, 600, true, 0);
        assert_eq!(taken, PlayerHit::Held);
        assert_eq!(hp.hp, 10);
        assert_eq!(remainder, 600);
    }

    #[test]
    fn the_remainder_carries_into_the_next_whole_hp() {
        let mut hp = record(10);
        let mut remainder = 600;
        let taken = damage_to_player(&mut hp, &mut remainder, 600, true, 0);
        assert_eq!(
            taken,
            PlayerHit::Lost {
                hp_lost: 1,
                defeated: false,
                recalc_stats: false,
            }
        );
        assert_eq!(hp.hp, 9);
        assert_eq!(remainder, 1200 - 1024);
    }

    #[test]
    fn a_closed_gate_or_a_zero_hit_changes_nothing() {
        let mut hp = record(10);
        let mut remainder = 300;
        assert_eq!(
            damage_to_player(&mut hp, &mut remainder, 5000, false, 0),
            PlayerHit::Ignored
        );
        assert_eq!(
            damage_to_player(&mut hp, &mut remainder, 0, true, 0),
            PlayerHit::Ignored
        );
        assert_eq!(hp.hp, 10);
        assert_eq!(remainder, 300);
    }

    #[test]
    fn a_hit_larger_than_the_hp_left_clamps_at_zero_and_defeats() {
        let mut hp = record(5);
        let mut remainder = 0;
        let taken = damage_to_player(&mut hp, &mut remainder, 20 << COUNTER_SHIFT, true, 0);
        assert_eq!(
            taken,
            PlayerHit::Lost {
                hp_lost: 5,
                defeated: true,
                recalc_stats: false,
            }
        );
        assert_eq!(hp.hp, 0);
        assert_eq!(remainder, 0);
    }

    #[test]
    fn a_player_at_zero_hp_is_already_defeated_and_untouched() {
        let mut hp = record(0);
        let mut remainder = 512;
        let taken = damage_to_player(&mut hp, &mut remainder, 4096, true, 0);
        assert_eq!(taken, PlayerHit::AlreadyDefeated);
        assert_eq!(hp.hp, 0);
        assert_eq!(remainder, 512);
    }

    #[test]
    fn record_flag_bit_zero_requests_a_stat_recalculation() {
        let mut hp = record(10);
        let mut remainder = 0;
        let taken = damage_to_player(&mut hp, &mut remainder, 2048, true, 0x01);
        assert_eq!(
            taken,
            PlayerHit::Lost {
                hp_lost: 2,
                defeated: false,
                recalc_stats: true,
            }
        );
    }

    #[test]
    fn a_fight_tick_takes_the_attacker_offence_in_whole_hp() {
        assert_eq!(fight_tick_hit(27), 27 << COUNTER_SHIFT);
        let mut hp = record(100);
        let mut remainder = 0;
        let taken = damage_to_player(&mut hp, &mut remainder, fight_tick_hit(27), true, 0);
        assert_eq!(
            taken,
            PlayerHit::Lost {
                hp_lost: 27,
                defeated: false,
                recalc_stats: false,
            }
        );
        assert_eq!(hp.hp, 73);
        assert_eq!(remainder, 0);
    }

    #[test]
    fn fight_ticks_fall_every_sixteen_frames() {
        assert!(fight_tick_due(0x30));
        assert!(fight_tick_due(0));
        assert!(!fight_tick_due(0x31));
        assert!(!fight_tick_due(0x38));
    }

    #[test]
    fn the_object_check_sends_one_hp_every_sixty_four_frames() {
        assert_eq!(ONE_HP_HIT, 0x400);
        assert!(defeat_check_tick_due(0x40));
        assert!(!defeat_check_tick_due(0x20));
        let mut hp = record(3);
        let mut remainder = 0;
        let taken = damage_to_player(&mut hp, &mut remainder, ONE_HP_HIT, true, 0);
        assert_eq!(
            taken,
            PlayerHit::Lost {
                hp_lost: 1,
                defeated: false,
                recalc_stats: false,
            }
        );
        assert_eq!(hp.hp, 2);
    }

    #[test]
    fn the_fight_ends_when_the_player_is_at_zero_hp() {
        assert!(!fight_is_over(&record(1)));
        assert!(fight_is_over(&record(0)));
        assert_eq!(player_defeat(&record(0)), PlayerDefeat::Defeated);
        assert_eq!(player_defeat(&record(1)), PlayerDefeat::Alive);
    }

    #[test]
    fn the_decoded_hit_starts_no_invulnerability_or_knockback() {
        let mut hp = record(50);
        let mut state = PlayerHitState::default();
        let hit = HitOutcome {
            crit: false,
            damage: 0,
            hit: fight_tick_hit(10),
        };
        let taken = state.take_hit(&mut hp, hit, (0, 0), (8, 0), DECODED_HIT_REACTION);
        assert_eq!(
            taken,
            HitTaken::Hurt {
                hp_lost: 10,
                defeat: PlayerDefeat::Alive,
            }
        );
        assert!(!state.is_invulnerable());
        assert_eq!(state.knockback_velocity(), (0, 0));
    }

    #[test]
    fn dojo_setup_defaults_and_round_thresholds_match_rom() {
        let cfg = DojoSetupConfig::default();
        assert_eq!(cfg.mode, DojoCharacterMode::Balanced);
        assert_eq!(cfg.rounds, DojoRounds::Three);
        assert_eq!(DojoRounds::from_setup_choice(2), Some(DojoRounds::One));
        assert_eq!(DojoRounds::from_setup_choice(4), Some(DojoRounds::Three));
        assert_eq!(DojoRounds::from_setup_choice(6), Some(DojoRounds::Five));
        assert_eq!(DojoRounds::from_setup_choice(9), None);
        assert_eq!(DojoRounds::One.wins_needed(), 1);
        assert_eq!(DojoRounds::Three.wins_needed(), 2);
        assert_eq!(DojoRounds::Five.wins_needed(), 3);
    }

    #[test]
    fn dojo_round_ko_shows_banner_locks_inputs_at_284_and_finishes_at_300() {
        let mut match_state = DojoMatchState::new(DojoSetupConfig::default());
        assert_eq!(
            match_state.current_round_string_id(),
            DOJO_STRING_ROUND_BASE
        );

        // Round 1: Player 1 KOs Player 2 (non-deciding win -> "You Win!!").
        let mut round = match_state.next_round();
        let first = round.step(50, 0, false, false, false);
        assert_eq!(
            first,
            DojoRoundStep::BannerShown {
                outcome: DojoRoundOutcome::Player1Win,
                banner_string_id: DOJO_STRING_YOU_WIN,
                inputs_locked: false,
            }
        );
        for frame in 2..DOJO_ROUND_END_HOLD_FRAMES {
            let step = round.step(50, 0, false, false, false);
            assert_eq!(
                step,
                DojoRoundStep::Running {
                    inputs_locked: frame > DOJO_ROUND_END_INPUT_LOCK_FRAMES,
                    paused: false,
                }
            );
        }
        assert_eq!(
            round.step(50, 0, false, false, false),
            DojoRoundStep::Finished(DojoRoundOutcome::Player1Win)
        );
        assert_eq!(match_state.record_round(DojoRoundOutcome::Player1Win), None);
        assert_eq!(
            match_state.current_round_string_id(),
            DOJO_STRING_ROUND_BASE + 1
        );

        // Round 2: Player 1 KOs Player 2 again (deciding win -> "Grab your prize!").
        let mut round2 = match_state.next_round();
        assert_eq!(
            round2.step(40, 0, false, false, false),
            DojoRoundStep::BannerShown {
                outcome: DojoRoundOutcome::Player1Win,
                banner_string_id: DOJO_STRING_GRAB_YOUR_PRIZE,
                inputs_locked: false,
            }
        );
        assert_eq!(
            match_state.record_round(DojoRoundOutcome::Player1Win),
            Some(DojoMatchOutcome::Player1Victory)
        );
    }

    #[test]
    fn dojo_round_loss_timeout_pause_owner_and_disconnect() {
        // Deciding loss in 1-round match shows "Go back to training!".
        let mut round = DojoRoundState::new(DojoRounds::One, 0, 0);
        // P1 pauses; P2 cannot unpause; P1 unpauses.
        assert_eq!(
            round.step(10, 10, true, false, false),
            DojoRoundStep::Running {
                inputs_locked: false,
                paused: true,
            }
        );
        assert_eq!(
            round.step(10, 10, false, true, false),
            DojoRoundStep::Running {
                inputs_locked: false,
                paused: true,
            }
        );
        assert_eq!(
            round.step(10, 10, true, false, false),
            DojoRoundStep::Running {
                inputs_locked: false,
                paused: false,
            }
        );
        // Disconnect immediately pops with 0xFF.
        assert_eq!(
            round.step(10, 10, false, false, true),
            DojoRoundStep::Finished(DojoRoundOutcome::Disconnected)
        );
        assert_eq!(DojoRoundOutcome::Disconnected.code(), 0xFF);

        // Deciding loss banner.
        let mut loss_round = DojoRoundState::new(DojoRounds::One, 0, 0);
        assert_eq!(
            loss_round.step(0, 10, false, false, false),
            DojoRoundStep::BannerShown {
                outcome: DojoRoundOutcome::Player2Win,
                banner_string_id: DOJO_STRING_GO_BACK_TO_TRAINING,
                inputs_locked: false,
            }
        );

        // Timeout (180 * 60 frames) produces Draw + locks inputs.
        let mut timeout_round = DojoRoundState::new(DojoRounds::Three, 0, 0);
        let total_frames = DOJO_ROUND_DURATION_SECS * DOJO_FRAMES_PER_SECOND;
        for _ in 0..(total_frames - 1) {
            let step = timeout_round.step(20, 20, false, false, false);
            assert_eq!(
                step,
                DojoRoundStep::Running {
                    inputs_locked: false,
                    paused: false,
                }
            );
        }
        assert_eq!(
            timeout_round.step(20, 20, false, false, false),
            DojoRoundStep::BannerShown {
                outcome: DojoRoundOutcome::Draw,
                banner_string_id: DOJO_STRING_DRAW,
                inputs_locked: true,
            }
        );
    }

    #[test]
    fn grab_struggle_escapes_after_nine_presses_and_resets_when_idle() {
        let mut state = GrabStruggleState::default();
        for f in 1..=5 {
            let step = state.step(f, 0x01, 20, 12);
            assert_eq!(
                step,
                GrabStruggleStep::Holding {
                    tick_damage_hit: None
                }
            );
        }
        // Idle for 11 frames resets press count.
        assert_eq!(
            state.step(16, 0, 20, 12),
            GrabStruggleStep::Holding {
                tick_damage_hit: Some(12 << COUNTER_SHIFT),
            }
        );
        // Now 9 fresh presses escape.
        for f in 17..=24 {
            assert_eq!(
                state.step(f, 0x02, 20, 12),
                GrabStruggleStep::Holding {
                    tick_damage_hit: None
                }
            );
        }
        assert_eq!(state.step(25, 0x02, 20, 12), GrabStruggleStep::Escaped);
        assert_eq!(state.step(26, 0x02, 0, 12), GrabStruggleStep::EndedByDefeat);
    }

    #[test]
    fn janemba_three_phase_boss_chain_resolves_defeat_packages() {
        assert_eq!(boss_defeat_package(&JANEMBA_BOSS_PHASES, 0, 51), Some(450));
        assert_eq!(boss_defeat_package(&JANEMBA_BOSS_PHASES, 1, 122), Some(451));
        assert_eq!(boss_defeat_package(&JANEMBA_BOSS_PHASES, 2, 122), Some(452));
        assert_eq!(boss_defeat_package(&JANEMBA_BOSS_PHASES, 0, 122), None);
    }
}
