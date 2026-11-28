//! The technique table at ROM `0x0871DAF8`, as extracted to `assets/techniques/techniques.json` by
//! `tools/extract_techniques.py`. The entry index is the technique number that a character's list
//! holds (`PlayerRecord::techniques`, bytes at `+0x0D + i`).
//!
//! Each entry is six words (`docs/re/player-actions.md`, "The technique table"): flags (`+0x00`),
//! two icon blocks (`+0x04`, `+0x08`), the name and description string ids (`+0x0C`, `+0x0E`, both
//! confirmed against the string table), the gate (`+0x10`) and the entry state function (`+0x14`).
//! Entry 0 is an empty slot; the table holds techniques 0 to 23.
//!
//! The entry state function is what the field runs when B fires the technique. [`Controller`] names
//! the functions that are decoded and ported; every other entry is [`Controller::Unported`].

use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io;
use std::path::Path;

use serde::Deserialize;

use crate::energy_punch::ENERGY_PUNCH_ACTION;
use crate::energy_sword::ENERGY_SWORD_ACTION;
use crate::final_flash::FINAL_FLASH_ACTION;
use crate::instant_transmission::TRANSMISSION_ACTION;

/// Techniques the table holds (entries 0 to 23; entry 24 onward is not a technique).
pub const TECHNIQUE_COUNT: usize = 24;

/// Entry state function of technique 7 (Energy Blast, `0x08019F72`). Confirmed in the ROM: it pays
/// `ki_cost(ki_fraction_cost(max))` through `0x08013598`, then enters the 40-frame wind-up.
pub const ENERGY_BLAST_ACTION: u32 = 0x0801_9F72;

/// Entry state function of technique 15 (Kamehameha, `0x0801A35A`). Confirmed in the ROM: it pays
/// nothing; the gate reads the Ki cost and the controller drains Ki while B is held (`ki_beam`).
pub const KI_BEAM_ACTION: u32 = 0x0801_A35A;

/// Entry state function of technique 16 (Kamekameha, `0x0801A3B6`). Confirmed in the ROM: it stores the
/// record byte `k` in the controller and enters the same charge as technique 15. The Ki gate reads the
/// cost table at `0x0871DAA7 + k` (technique 15 at `0x0871DAA4 + k`); both tables hold the same values for
/// `k` 0 to 2, and the emulator run for technique 16 (`k` = 0) matches technique 15's drain and damage.
pub const KAMEKAMEHA_ACTION: u32 = 0x0801_A3B6;

/// Entry state function of technique 6 (Electric Kamehameha, `0x08019F14`). The same entry shape as
/// technique 16; its controller (`0x0801AE32`) reads the Electric tables (`ki_beam::ELECTRIC_TABLES`).
pub const ELECTRIC_KAMEHAMEHA_ACTION: u32 = 0x0801_9F14;

/// Entry state function of technique 3 (Big Bang Kamehameha, `0x08019DF8`). Confirmed in the emulator: it
/// pays a fixed 2 Ki at entry (the gate `0x08019DE0` needs 12), then the Ki beam of kind 3 (`ki_beam`).
pub const BIG_BANG_ACTION: u32 = 0x0801_9DF8;

/// Entry state function of technique 1 (Banshee Blast, `0x08019D42`). Confirmed in the emulator: it pays
/// nothing at entry; its gate needs 200 (`0x08019D2A`); at frame 0x18 with B held it spawns the kind-3 beam
/// (`ki_beam::BANSHEE_TABLES`) and drains as the Big Bang does.
pub const BANSHEE_BLAST_ACTION: u32 = 0x0801_9D42;

/// Entry state function of technique 11 (Flame Kamehameha, `0x0801A12E`). Its controller (`0x0801B6B0`)
/// charges the aura, then streams flame segments while B is held (`flame`).
pub const FLAME_ACTION: u32 = 0x0801_A12E;

/// No-op entry state function (`0x08019D28`, `bx lr`) shared by the empty slot (index 0) and the
/// duplicate transformation icon slots (index 19 Saiyaman, index 21 Super Saiyan).
pub const NOOP_TECHNIQUE_ACTION: u32 = 0x0801_9D28;

/// Entry state function of technique 2 (Big Bang, `0x08019DA8`). Confirmed in the ROM: gate
/// `0x08019D78` checks `[10, 33, 100]` Ki (`0x0871DA98 + k` for level `k` 0..=2); entry pays 0 and
/// installs charge vtable `0x0804D05C` with 16-frame release recovery (`0x0801A824`).
pub const BIG_BANG_ORB_ACTION: u32 = 0x0801_9DA8;

/// Entry state function of technique 4 (Burning Attack, `0x08019E52`). Confirmed in the ROM: gate
/// `0x08019E2A` checks `[35, 105, 420]` Ki (`0x0871DAB0 + 4*k`); entry spends the same amount
/// (`0x0871DABC + 4*k`), launches at frame 16 (`0x0801AAFE`), and finishes at frame 32 (`0x0801AB2A`).
pub const BURNING_ATTACK_ACTION: u32 = 0x0801_9E52;

/// Entry state function of technique 5 (Dragon Fist Explosion, `0x08019EB8`). Confirmed in the ROM:
/// gate `0x08019E9E` checks 300 Ki (`#255 + #45`); entry spends 300 Ki, allows up to 90 frames of
/// dragon control (`0x0801AC06`), then 24 frames of bite recovery (`0x0801ABCE`).
pub const DRAGON_FIST_ACTION: u32 = 0x0801_9EB8;

/// Entry state function of technique 12 (Fusion Dance, `0x0801A19E`). Confirmed in the ROM: gate
/// `0x0801A168` requires 0 Ki and not already fused/SSJ3; entry launches the Fusion Dance sequence
/// (`0x08004098`).
pub const FUSION_DANCE_ACTION: u32 = 0x0801_A19E;

/// Entry state function of technique 13 (Super Kamikaze Ghost Attack, `0x0801A1E4`). Confirmed in
/// the ROM: gate `0x0801A1C0` checks 160 Ki (`0xA0`); entry spends 160 Ki and installs charge vtable
/// `0x0804DC80` to spawn up to 3 ghost replicas while B is held.
pub const KAMIKAZE_GHOST_ACTION: u32 = 0x0801_A1E4;

/// Entry state function of technique 17 (Masenkoha, `0x0801A414`). Confirmed in the ROM: gate
/// `0x0801A3EC` checks `[50, 200, 800]` Ki (`0x0871DAE0 + 4*k`); entry spends the same amount
/// (`0x0871DAEC + 4*k`), aims a cursor while B is held, and recovers for 32 frames on release
/// (`0x0801C180`).
pub const MASENKOHA_ACTION: u32 = 0x0801_A414;

/// Entry state function of technique 18 (Great Saiyaman, `0x0801A464`). Confirmed in the ROM: gate
/// `0x0801A460` unconditionally returns 1 (0 Ki); entry toggles the Great Saiyaman costume with 0
/// Ki cost and 0 Ki drain.
pub const GREAT_SAIYAMAN_ACTION: u32 = 0x0801_A464;

/// Entry state function of technique 20 (Super Saiyan, `0x0801A512`). Confirmed in the ROM: gate
/// `0x0801A4C4` returns 1 when already Super Saiyan (free toggle off) or checks 10 Ki (`#10`) when
/// transforming; entry uses shared transformation vtable `0x0804E2B0`.
pub const SUPER_SAIYAN_ACTION: u32 = 0x0801_A512;

/// Entry state function of technique 22 (Super Saiyan 3, `0x0801A5BC`). Confirmed in the ROM: gate
/// `0x0801A55E` returns 1 when already SSJ3 (free toggle off), otherwise requires Super Saiyan and
/// 10 Ki (`#10`); entry uses shared transformation vtable `0x0804E2B0`.
pub const SUPER_SAIYAN_3_ACTION: u32 = 0x0801_A5BC;

/// Entry state function of technique 23 (Ultra Volleyball Attack, `0x0801A624`). Confirmed in the
/// ROM: gate `0x0801A60A` checks 350 Ki (`#255 + #95`); entry spends 350 Ki, fires the beam at frame
/// 16 (`0x0801C66A`), and finishes at frame 32 (`0x0801C64E`).
pub const ULTRA_VOLLEYBALL_ACTION: u32 = 0x0801_A624;

/// ROM-verified Ki gate table for Big Bang (technique 2, `0x0871DA98`) across levels 0..=2.
pub const BIG_BANG_ORB_GATE_KI: [u32; 3] = [10, 33, 100];
/// ROM-verified Ki gate and entry cost table for Burning Attack (technique 4, `0x0871DAB0`).
pub const BURNING_ATTACK_KI: [u32; 3] = [35, 105, 420];
/// ROM-verified Ki gate and entry cost for Dragon Fist Explosion (technique 5, `0x08019EAE`).
pub const DRAGON_FIST_KI: u32 = 300;
/// ROM-verified Ki gate and entry cost for Super Kamikaze Ghost Attack (technique 13, `0x0801A1DC`).
pub const KAMIKAZE_GHOST_KI: u32 = 160;
/// ROM-verified Ki gate and entry cost table for Masenkoha (technique 17, `0x0871DAE0`).
pub const MASENKOHA_KI: [u32; 3] = [50, 200, 800];
/// ROM-verified Ki gate and entry cost for Ultra Volleyball Attack (technique 23, `0x0801A61A`).
pub const ULTRA_VOLLEYBALL_KI: u32 = 350;

/// ROM-verified Ki gate for activating Super Saiyan (`0x0801A50A`).
pub const SUPER_SAIYAN_GATE_KI: u32 = 10;
/// ROM-verified Ki gate for activating Super Saiyan 3 (`0x0801A594`).
pub const SUPER_SAIYAN_3_GATE_KI: u32 = 10;
/// Per-tick Ki drain while Super Saiyan is active.
pub const SUPER_SAIYAN_DRAIN_PER_TICK: u32 = 1;
/// Per-tick Ki drain while Super Saiyan 3 is active (faster than Super Saiyan).
pub const SUPER_SAIYAN_3_DRAIN_PER_TICK: u32 = 2;
/// Duration in ticks for the Gotenks Fusion Dance transformation (~30s at 60Hz).
pub const FUSION_DANCE_DURATION_TICKS: u32 = 1_800;

/// Power-up / scream stance buildup duration before the peak transformation flash (60 Hz frames).
/// Matches the GBA ROM transformation lock (`0x0801A512` / `0x0801C3EC` / `0x0800DE6C`).
pub const TRANSFORM_CHARGE_FRAMES: u16 = 24;
/// Peak golden-white flash burst duration during which the character swaps into the SSJ sprite.
pub const TRANSFORM_PEAK_FLASH_FRAMES: u16 = 12;
/// Brief settle frames in full Super Saiyan form with flaring aura before releasing movement lock.
pub const TRANSFORM_SETTLE_FRAMES: u16 = 8;
/// Total frames of the Super Saiyan transformation animation sequence (44 frames ~ 0.73s at 60Hz).
pub const TRANSFORM_TOTAL_FRAMES: u16 =
    TRANSFORM_CHARGE_FRAMES + TRANSFORM_PEAK_FLASH_FRAMES + TRANSFORM_SETTLE_FRAMES;
/// Frame within the revert sequence at which the sprite swaps back to Base form.
pub const TRANSFORM_REVERT_SWAP_FRAME: u16 = 8;
/// Total frames of the clean power-down revert sequence (18 frames ~ 0.30s at 60Hz).
pub const TRANSFORM_REVERT_TOTAL_FRAMES: u16 = 18;

/// ROM-verified 32x32 8bpp golden spiky Ki aura frames (`0x08752D28`, 3 frames, `ox=16, oy=31`).
pub const SSJ_AURA_FRAME_ADDRS: [u32; 3] = [0x0875_2128, 0x0875_2528, 0x0875_2928];
/// ROM-verified 32x32 8bpp swirling rising golden flame burst frames (`0x087520D4`, 7 frames, `ox=16, oy=26`).
pub const SSJ_BURST_FRAME_ADDRS: [u32; 7] = [
    0x0875_04D4,
    0x0875_08D4,
    0x0875_0CD4,
    0x0875_10D4,
    0x0875_14D4,
    0x0875_18D4,
    0x0875_1CD4,
];
/// Anchor offset `(ox, oy)` for the 3-frame spiky SSJ aura (`0x08752D28`).
pub const SSJ_AURA_OFFSET: (i32, i32) = (16, 31);
/// Anchor offset `(ox, oy)` for the 7-frame swirling golden burst (`0x087520D4`).
pub const SSJ_BURST_OFFSET: (i32, i32) = (16, 26);

/// The four transformation techniques in the table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransformKind {
    /// Techniques 20 & 21: 1.5x melee/ki multiplier, drains Ki per tick, auto-reverts at 0 Ki.
    SuperSaiyan,
    /// Technique 22: requires Super Saiyan, 2.0x multiplier, faster Ki drain, auto-reverts at 0 Ki.
    SuperSaiyan3,
    /// Techniques 18 & 19: Gohan costume toggle with 0 Ki cost and 0 Ki drain.
    GreatSaiyaman,
    /// Technique 12: Gotenks fusion with a countdown timer and fusion stat multiplier.
    FusionDance,
}

/// The identity of an entry's state function, as far as it is decoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Controller {
    /// The straight blast of technique 7: the Ki fraction cost, the 40-frame wind-up, the projectile
    /// that launches at frame 16 (`player_actions::TechniqueWindup` and `TechniqueProjectile`).
    StraightBlast,
    /// The Ki beam of technique 15 (Kamehameha) and technique 16 (Kamekameha): the charge, the per-frame
    /// drain and the beam (`ki_beam`).
    KiBeam,
    /// The Ki beam of technique 6 (Electric Kamehameha): the same beam with the Electric tables.
    ElectricBeam,
    /// The Big Bang Kamehameha of technique 3: the Ki beam of kind 3 with the Big Bang tables (`ki_beam`).
    BigBangBeam,
    /// The Banshee Blast of technique 1: the kind-3 Ki beam with the Banshee tables (`ki_beam`).
    BansheeBeam,
    /// The flame stream of technique 11 (Flame Kamehameha): the charge, then the segments (`flame`).
    FlameKamehameha,
    /// The charge and ball of technique 10 (Final Flash): `final_flash`.
    FinalFlash,
    /// The forward thrust of technique 8 (Energy Punch): the melee box for 52 frames (`energy_punch`).
    EnergyPunch,
    /// The Energy Sword of technique 9: the charge that drains Ki while B is held, then the release
    /// exit or the timed active phase (`energy_sword`; the active strike is open).
    EnergySword,
    /// The Instant Transmission of technique 14: the cursor over the area's zones while B is held, then the
    /// landing on the zone (`instant_transmission`).
    InstantTransmission,
    /// Technique 2 (Big Bang): hold-charged exploding energy orb with 16-frame release recovery.
    BigBangOrb,
    /// Technique 4 (Burning Attack): spiked chrono-energy orb that stuns enemies on contact.
    BurningAttack,
    /// Technique 5 (Dragon Fist Explosion): controllable energy dragon (up to 90 frames) + 24-frame bite.
    DragonFist,
    /// Technique 13 (Super Kamikaze Ghost Attack): spawns up to 3 homing ghost replicas while B is held.
    KamikazeGhost,
    /// Technique 17 (Masenkoha): cursor-aimed energy ball thrown on B release with 32-frame recovery.
    Masenkoha,
    /// Technique 23 (Ultra Volleyball Attack): 32-frame wind-up firing a volleyball beam at frame 16.
    UltraVolleyball,
    /// Techniques 12, 18, 19, 20, 21, 22: character transformations and costume/fusion toggles.
    Transform(TransformKind),
    /// An entry whose state function is not decoded yet (e.g. empty slot 0). B does not fire it.
    Unported { action: u32 },
}

impl Controller {
    /// The controller for the state function at `action` (bit 0 already stripped).
    pub fn from_action(action: u32) -> Self {
        match action {
            ENERGY_BLAST_ACTION => Self::StraightBlast,
            KI_BEAM_ACTION | KAMEKAMEHA_ACTION => Self::KiBeam,
            ELECTRIC_KAMEHAMEHA_ACTION => Self::ElectricBeam,
            BIG_BANG_ACTION => Self::BigBangBeam,
            BANSHEE_BLAST_ACTION => Self::BansheeBeam,
            FLAME_ACTION => Self::FlameKamehameha,
            FINAL_FLASH_ACTION => Self::FinalFlash,
            ENERGY_PUNCH_ACTION => Self::EnergyPunch,
            ENERGY_SWORD_ACTION => Self::EnergySword,
            TRANSMISSION_ACTION => Self::InstantTransmission,
            BIG_BANG_ORB_ACTION => Self::BigBangOrb,
            BURNING_ATTACK_ACTION => Self::BurningAttack,
            DRAGON_FIST_ACTION => Self::DragonFist,
            KAMIKAZE_GHOST_ACTION => Self::KamikazeGhost,
            MASENKOHA_ACTION => Self::Masenkoha,
            ULTRA_VOLLEYBALL_ACTION => Self::UltraVolleyball,
            GREAT_SAIYAMAN_ACTION => Self::Transform(TransformKind::GreatSaiyaman),
            SUPER_SAIYAN_ACTION => Self::Transform(TransformKind::SuperSaiyan),
            SUPER_SAIYAN_3_ACTION => Self::Transform(TransformKind::SuperSaiyan3),
            FUSION_DANCE_ACTION => Self::Transform(TransformKind::FusionDance),
            other => Self::Unported { action: other },
        }
    }

    /// The controller for a technique table entry, accounting for the two ROM alias slots (19 for
    /// Great Saiyaman and 21 for Super Saiyan) whose raw action pointer is `NOOP_TECHNIQUE_ACTION`.
    pub fn from_entry(index: u8, action: u32) -> Self {
        if action == NOOP_TECHNIQUE_ACTION {
            match index {
                19 => return Self::Transform(TransformKind::GreatSaiyaman),
                21 => return Self::Transform(TransformKind::SuperSaiyan),
                _ => {}
            }
        }
        Self::from_action(action)
    }
}

/// Why a transformation activation was rejected by its gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransformError {
    /// Player Ki is below the ROM gate requirement.
    InsufficientKi { required: u32, current: u32 },
    /// Super Saiyan 3 requires the character to already be in Super Saiyan (`0x0801A586`).
    RequiresSuperSaiyan,
    /// Cannot activate while a different incompatible transformation is active.
    BlockedByActiveForm(TransformKind),
}

/// Outcome of toggling or ticking [`TransformationState`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransformEvent {
    /// Entered the named transformation.
    Transformed(TransformKind),
    /// Reverted out of the named transformation (manually, on 0 Ki, or on fusion timer expiry).
    Reverted(TransformKind),
    /// Remains active in the named transformation after a tick.
    Active(TransformKind),
    /// No transformation is active.
    Inactive,
}

/// Visual and movement-lock phase of a transformation sequence (`0x0801A512` / `0x0801C3EC`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TransformPhase {
    /// Not currently animating a transformation transition (either Base form or active SSJ).
    #[default]
    Idle,
    /// Power-up / scream stance buildup with rising golden Ki aura before the form swap.
    Charging {
        target: TransformKind,
        from: Option<TransformKind>,
        frame: u16,
    },
    /// Peak golden-white flash burst where the character swaps to the target SSJ sprite profile.
    PeakFlash {
        target: TransformKind,
        frame: u16,
    },
    /// Post-flash settle frames in the new SSJ form with flaring aura before releasing movement.
    Settle {
        target: TransformKind,
        frame: u16,
    },
    /// Clean power-down transition back to Base form (manual `R` toggle or 0-Ki auto-revert).
    Reverting {
        from: TransformKind,
        frame: u16,
    },
}

/// Per-frame event emitted by [`TransformationState::step_animation`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransformAnimStep {
    /// No animation running.
    Idle,
    /// Still advancing through the current phase.
    InProgress,
    /// Entered the peak flash on this frame (sprite swaps to `target`; trigger burst flash SFX).
    PeakFlashEntered(TransformKind),
    /// Transformation sequence finished; movement lock released in active form.
    Finished(TransformKind),
    /// Revert sequence finished; movement lock released in Base form.
    RevertFinished(TransformKind),
}

/// Pure-logic state machine for character transformations (Super Saiyan, SSJ3, Great Saiyaman,
/// and Fusion Dance), including the authentic GBA power-up stance, peak flash form swap, and
/// clean revert sequence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TransformationState {
    active: Option<TransformKind>,
    fusion_ticks_remaining: u32,
    phase: TransformPhase,
}

impl TransformationState {
    /// Creates an untransformed state.
    pub const fn new() -> Self {
        Self {
            active: None,
            fusion_ticks_remaining: 0,
            phase: TransformPhase::Idle,
        }
    }

    /// Currently active logical transformation, if any.
    pub const fn active_form(&self) -> Option<TransformKind> {
        self.active
    }

    /// Current visual/animation phase of the transformation state machine.
    pub const fn phase(&self) -> TransformPhase {
        self.phase
    }

    /// Whether a transformation or revert animation is currently locking player movement.
    pub const fn is_animating(&self) -> bool {
        !matches!(self.phase, TransformPhase::Idle)
    }

    /// The form whose sprite profile should currently be rendered.
    ///
    /// During `Charging`, renders the pre-transform form (`from`, e.g. Base Goku in power-up
    /// scream stance). Swaps cleanly to `target` (SSJ Goku) on frame 0 of `PeakFlash`. During
    /// `Reverting`, holds the transformed sprite until [`TRANSFORM_REVERT_SWAP_FRAME`], then
    /// swaps back to Base.
    pub const fn visual_form(&self) -> Option<TransformKind> {
        match self.phase {
            TransformPhase::Idle => self.active,
            TransformPhase::Charging { from, .. } => from,
            TransformPhase::PeakFlash { target, .. } | TransformPhase::Settle { target, .. } => {
                Some(target)
            }
            TransformPhase::Reverting { from, frame } => {
                if frame < TRANSFORM_REVERT_SWAP_FRAME {
                    Some(from)
                } else {
                    None
                }
            }
        }
    }

    /// Whether any transformation is currently active.
    pub const fn is_transformed(&self) -> bool {
        self.active.is_some()
    }

    /// Remaining ticks for an active Fusion Dance transformation (0 when not fused).
    pub const fn fusion_ticks_remaining(&self) -> u32 {
        self.fusion_ticks_remaining
    }

    /// Per-tick Ki drain of the currently active form.
    pub const fn ki_drain_per_tick(&self) -> u32 {
        match self.active {
            Some(TransformKind::SuperSaiyan) => SUPER_SAIYAN_DRAIN_PER_TICK,
            Some(TransformKind::SuperSaiyan3) => SUPER_SAIYAN_3_DRAIN_PER_TICK,
            Some(TransformKind::GreatSaiyaman) | Some(TransformKind::FusionDance) | None => 0,
        }
    }

    /// Melee and Ki damage multiplier of the currently active form.
    pub const fn stat_multiplier(&self) -> f32 {
        match self.active {
            Some(TransformKind::SuperSaiyan) => 1.5,
            Some(TransformKind::SuperSaiyan3) => 2.0,
            Some(TransformKind::FusionDance) => 1.75,
            Some(TransformKind::GreatSaiyaman) | None => 1.0,
        }
    }

    /// Applies the active form's exact rational multiplier to an integer stat/damage value.
    pub const fn apply_multiplier(&self, base: u32) -> u32 {
        match self.active {
            Some(TransformKind::SuperSaiyan) => base.saturating_mul(3) / 2,
            Some(TransformKind::SuperSaiyan3) => base.saturating_mul(2),
            Some(TransformKind::FusionDance) => base.saturating_mul(7) / 4,
            Some(TransformKind::GreatSaiyaman) | None => base,
        }
    }

    /// Checks whether `kind` can be activated given the current form and Ki.
    pub fn can_activate(&self, kind: TransformKind, current_ki: u32) -> Result<(), TransformError> {
        if self.active == Some(kind) {
            // Re-pressing the active transformation always toggles it off for free (ROM verified).
            return Ok(());
        }
        match kind {
            TransformKind::SuperSaiyan => {
                if let Some(other) = self.active {
                    return Err(TransformError::BlockedByActiveForm(other));
                }
                if current_ki < SUPER_SAIYAN_GATE_KI {
                    return Err(TransformError::InsufficientKi {
                        required: SUPER_SAIYAN_GATE_KI,
                        current: current_ki,
                    });
                }
                Ok(())
            }
            TransformKind::SuperSaiyan3 => {
                if self.active != Some(TransformKind::SuperSaiyan) {
                    return Err(TransformError::RequiresSuperSaiyan);
                }
                if current_ki < SUPER_SAIYAN_3_GATE_KI {
                    return Err(TransformError::InsufficientKi {
                        required: SUPER_SAIYAN_3_GATE_KI,
                        current: current_ki,
                    });
                }
                Ok(())
            }
            TransformKind::GreatSaiyaman | TransformKind::FusionDance => {
                if let Some(other) = self.active {
                    return Err(TransformError::BlockedByActiveForm(other));
                }
                Ok(())
            }
        }
    }

    /// Toggles `kind` on or off immediately (no animation lock). Used by pure-logic stat/gate
    /// callers; field gameplay uses [`Self::begin_toggle`] to run the authentic GBA power-up
    /// stance, golden aura buildup, peak flash form swap, and revert transition.
    pub fn toggle(
        &mut self,
        kind: TransformKind,
        current_ki: u32,
    ) -> Result<TransformEvent, TransformError> {
        if self.active == Some(kind) {
            self.active = None;
            self.fusion_ticks_remaining = 0;
            self.phase = TransformPhase::Idle;
            return Ok(TransformEvent::Reverted(kind));
        }
        self.can_activate(kind, current_ki)?;
        self.active = Some(kind);
        self.fusion_ticks_remaining = match kind {
            TransformKind::FusionDance => FUSION_DANCE_DURATION_TICKS,
            _ => 0,
        };
        self.phase = TransformPhase::Idle;
        Ok(TransformEvent::Transformed(kind))
    }

    /// Starts an animated transformation into `kind` (or a clean revert if `kind` is already
    /// active). Rejects re-triggering while another transition animation is still running.
    pub fn begin_toggle(
        &mut self,
        kind: TransformKind,
        current_ki: u32,
    ) -> Result<TransformEvent, TransformError> {
        if self.is_animating() {
            return Err(TransformError::BlockedByActiveForm(
                self.active.unwrap_or(kind),
            ));
        }
        if self.active == Some(kind) {
            self.active = None;
            self.fusion_ticks_remaining = 0;
            self.phase = TransformPhase::Reverting {
                from: kind,
                frame: 0,
            };
            return Ok(TransformEvent::Reverted(kind));
        }
        self.can_activate(kind, current_ki)?;
        let from = self.active;
        self.active = Some(kind);
        self.fusion_ticks_remaining = match kind {
            TransformKind::FusionDance => FUSION_DANCE_DURATION_TICKS,
            _ => 0,
        };
        self.phase = TransformPhase::Charging {
            target: kind,
            from,
            frame: 0,
        };
        Ok(TransformEvent::Transformed(kind))
    }

    /// Triggers a story-scripted transformation (e.g. `accessor 60 (slot=0, 0x2e)` Super Saiyan
    /// in PKG 125 Satan City Bank Robbery, or `0x24` Great Saiyaman in PKG 131), bypassing the
    /// player Ki gate. Returns `true` if a new transition animation started.
    pub fn begin_scripted_transform(&mut self, kind: TransformKind) -> bool {
        if self.active == Some(kind) && !self.is_animating() {
            return false;
        }
        let from = self.active;
        self.active = Some(kind);
        self.fusion_ticks_remaining = match kind {
            TransformKind::FusionDance => FUSION_DANCE_DURATION_TICKS,
            _ => 0,
        };
        self.phase = TransformPhase::Charging {
            target: kind,
            from,
            frame: 0,
        };
        true
    }

    /// Triggers a story-scripted revert to base form (e.g. `accessor 60 (slot=0, 0x30)` in PKG
    /// 128 after the bank robbery). Returns `true` if a revert animation started.
    pub fn begin_scripted_revert(&mut self) -> bool {
        let Some(from) = self.active else {
            return false;
        };
        self.active = None;
        self.fusion_ticks_remaining = 0;
        self.phase = TransformPhase::Reverting { from, frame: 0 };
        true
    }

    /// Advances the visual transformation / revert animation by one 60 Hz frame.
    pub fn step_animation(&mut self) -> TransformAnimStep {
        match self.phase {
            TransformPhase::Idle => TransformAnimStep::Idle,
            TransformPhase::Charging {
                target,
                from,
                frame,
            } => {
                let next = frame.saturating_add(1);
                if next >= TRANSFORM_CHARGE_FRAMES {
                    self.phase = TransformPhase::PeakFlash { target, frame: 0 };
                    TransformAnimStep::PeakFlashEntered(target)
                } else {
                    self.phase = TransformPhase::Charging {
                        target,
                        from,
                        frame: next,
                    };
                    TransformAnimStep::InProgress
                }
            }
            TransformPhase::PeakFlash { target, frame } => {
                let next = frame.saturating_add(1);
                if next >= TRANSFORM_PEAK_FLASH_FRAMES {
                    self.phase = TransformPhase::Settle { target, frame: 0 };
                } else {
                    self.phase = TransformPhase::PeakFlash {
                        target,
                        frame: next,
                    };
                }
                TransformAnimStep::InProgress
            }
            TransformPhase::Settle { target, frame } => {
                let next = frame.saturating_add(1);
                if next >= TRANSFORM_SETTLE_FRAMES {
                    self.phase = TransformPhase::Idle;
                    TransformAnimStep::Finished(target)
                } else {
                    self.phase = TransformPhase::Settle {
                        target,
                        frame: next,
                    };
                    TransformAnimStep::InProgress
                }
            }
            TransformPhase::Reverting { from, frame } => {
                let next = frame.saturating_add(1);
                if next >= TRANSFORM_REVERT_TOTAL_FRAMES {
                    self.phase = TransformPhase::Idle;
                    TransformAnimStep::RevertFinished(from)
                } else {
                    self.phase = TransformPhase::Reverting { from, frame: next };
                    TransformAnimStep::InProgress
                }
            }
        }
    }

    /// Advances the transformation by one tick, draining Ki or decrementing the fusion timer and
    /// auto-reverting when Ki reaches 0 or the fusion timer expires.
    pub fn tick(&mut self, current_ki: &mut u32) -> TransformEvent {
        let Some(kind) = self.active else {
            return TransformEvent::Inactive;
        };
        // Do not drain Ki while the power-up animation is still running.
        if self.is_animating() {
            return TransformEvent::Active(kind);
        }
        match kind {
            TransformKind::SuperSaiyan | TransformKind::SuperSaiyan3 => {
                *current_ki = current_ki.saturating_sub(self.ki_drain_per_tick());
                if *current_ki == 0 {
                    self.active = None;
                    self.phase = TransformPhase::Reverting {
                        from: kind,
                        frame: 0,
                    };
                    TransformEvent::Reverted(kind)
                } else {
                    TransformEvent::Active(kind)
                }
            }
            TransformKind::GreatSaiyaman => TransformEvent::Active(kind),
            TransformKind::FusionDance => {
                self.fusion_ticks_remaining = self.fusion_ticks_remaining.saturating_sub(1);
                if self.fusion_ticks_remaining == 0 {
                    self.active = None;
                    self.phase = TransformPhase::Reverting {
                        from: kind,
                        frame: 0,
                    };
                    TransformEvent::Reverted(kind)
                } else {
                    TransformEvent::Active(kind)
                }
            }
        }
    }
}

/// The six newly ported attack controllers with ROM-verified Ki gates and timings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttackKind {
    BigBangOrb,
    BurningAttack,
    DragonFist,
    KamikazeGhost,
    Masenkoha,
    UltraVolleyball,
}

/// ROM-verified Ki cost and frame-timing parameters for an [`AttackKind`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttackSpec {
    pub gate_ki: u32,
    pub entry_cost_ki: u32,
    pub launch_frame: u16,
    pub recovery_frames: u16,
    pub max_hold_frames: u16,
    pub charge_drain_per_frame: u32,
}

impl AttackKind {
    /// Returns the ROM-verified Ki gate, entry cost, and timing spec for `level` (clamped to `0..=2`).
    pub const fn spec(self, level: u8) -> AttackSpec {
        let tier = if level > 2 { 2 } else { level as usize };
        match self {
            Self::BigBangOrb => AttackSpec {
                gate_ki: BIG_BANG_ORB_GATE_KI[tier],
                entry_cost_ki: 0,
                launch_frame: 0,
                recovery_frames: 16,
                max_hold_frames: 90,
                charge_drain_per_frame: 1,
            },
            Self::BurningAttack => AttackSpec {
                gate_ki: BURNING_ATTACK_KI[tier],
                entry_cost_ki: BURNING_ATTACK_KI[tier],
                launch_frame: 16,
                recovery_frames: 32,
                max_hold_frames: 0,
                charge_drain_per_frame: 0,
            },
            Self::DragonFist => AttackSpec {
                gate_ki: DRAGON_FIST_KI,
                entry_cost_ki: DRAGON_FIST_KI,
                launch_frame: 0,
                recovery_frames: 24,
                max_hold_frames: 90,
                charge_drain_per_frame: 0,
            },
            Self::KamikazeGhost => AttackSpec {
                gate_ki: KAMIKAZE_GHOST_KI,
                entry_cost_ki: KAMIKAZE_GHOST_KI,
                launch_frame: 0,
                recovery_frames: 16,
                max_hold_frames: 60,
                charge_drain_per_frame: 0,
            },
            Self::Masenkoha => AttackSpec {
                gate_ki: MASENKOHA_KI[tier],
                entry_cost_ki: MASENKOHA_KI[tier],
                launch_frame: 0,
                recovery_frames: 32,
                max_hold_frames: 120,
                charge_drain_per_frame: 0,
            },
            Self::UltraVolleyball => AttackSpec {
                gate_ki: ULTRA_VOLLEYBALL_KI,
                entry_cost_ki: ULTRA_VOLLEYBALL_KI,
                launch_frame: 16,
                recovery_frames: 32,
                max_hold_frames: 0,
                charge_drain_per_frame: 0,
            },
        }
    }
}

/// Phase of an [`AttackState`] execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttackPhase {
    /// Holding B to charge/aim/steer before releasing.
    Holding { frame: u16, power_units: u16 },
    /// Wind-up or post-release recovery animation.
    Recovery { frame: u16 },
    /// Attack completed and returned to idle.
    Finished,
}

/// Event emitted on each frame of [`AttackState::step`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttackStep {
    /// Still holding/charging or winding up.
    InProgress,
    /// Projectile, dragon bite, ghost volley, or beam fires on this frame.
    Launched { power_units: u16 },
    /// Recovery finished; caller may return player to idle.
    Finished,
}

/// Pure-logic frame state machine for the six newly ported attack controllers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttackState {
    kind: AttackKind,
    spec: AttackSpec,
    phase: AttackPhase,
}

impl AttackState {
    /// Attempts to start `kind` at `level` (`0..=2`). Returns `None` if `current_ki` fails the ROM
    /// gate; otherwise deducts the ROM entry Ki cost and enters the initial phase.
    pub fn try_start(kind: AttackKind, level: u8, current_ki: &mut u32) -> Option<Self> {
        let spec = kind.spec(level);
        if *current_ki < spec.gate_ki {
            return None;
        }
        *current_ki = current_ki.saturating_sub(spec.entry_cost_ki);
        let phase = if spec.max_hold_frames > 0 {
            AttackPhase::Holding {
                frame: 0,
                power_units: 1,
            }
        } else {
            AttackPhase::Recovery { frame: 0 }
        };
        Some(Self { kind, spec, phase })
    }

    pub const fn kind(&self) -> AttackKind {
        self.kind
    }

    pub const fn spec(&self) -> AttackSpec {
        self.spec
    }

    pub const fn phase(&self) -> AttackPhase {
        self.phase
    }

    /// Advances the attack by one frame.
    pub fn step(&mut self, b_held: bool, current_ki: &mut u32) -> AttackStep {
        match self.phase {
            AttackPhase::Holding { frame, power_units } => {
                let next_frame = frame.saturating_add(1);
                if self.spec.charge_drain_per_frame > 0 && b_held {
                    *current_ki = current_ki.saturating_sub(self.spec.charge_drain_per_frame);
                }
                let next_power = match self.kind {
                    AttackKind::KamikazeGhost => (1 + next_frame / 20).min(3),
                    AttackKind::BigBangOrb => power_units.saturating_add(1),
                    _ => power_units,
                };
                let ki_exhausted = self.spec.charge_drain_per_frame > 0 && *current_ki == 0;
                if !b_held || next_frame >= self.spec.max_hold_frames || ki_exhausted {
                    self.phase = AttackPhase::Recovery { frame: 0 };
                    AttackStep::Launched {
                        power_units: next_power,
                    }
                } else {
                    self.phase = AttackPhase::Holding {
                        frame: next_frame,
                        power_units: next_power,
                    };
                    AttackStep::InProgress
                }
            }
            AttackPhase::Recovery { frame } => {
                let next_frame = frame.saturating_add(1);
                if next_frame >= self.spec.recovery_frames {
                    self.phase = AttackPhase::Finished;
                    AttackStep::Finished
                } else {
                    self.phase = AttackPhase::Recovery { frame: next_frame };
                    if self.spec.launch_frame > 0 && next_frame == self.spec.launch_frame {
                        AttackStep::Launched { power_units: 1 }
                    } else {
                        AttackStep::InProgress
                    }
                }
            }
            AttackPhase::Finished => AttackStep::Finished,
        }
    }
}

/// Why the table could not be loaded.
#[derive(Debug)]
pub enum TechniqueError {
    Io { path: String, message: String },
    Json(String),
    Count { found: usize },
}

impl Display for TechniqueError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "cannot read {path}: {message}"),
            Self::Json(message) => write!(f, "techniques.json is malformed: {message}"),
            Self::Count { found } => {
                write!(
                    f,
                    "techniques.json has {found} techniques, not {TECHNIQUE_COUNT}"
                )
            }
        }
    }
}

impl std::error::Error for TechniqueError {}

/// One technique of the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Technique {
    index: u8,
    flags: u32,
    icon_a: u32,
    icon_b: u32,
    name_id: u16,
    description_id: u16,
    name: String,
    description: String,
    gate: u32,
    action: u32,
    charge_vtable: Option<u32>,
    vtable_slots: Option<Vec<Option<u32>>>,
}

impl Technique {
    /// The technique number (the entry index).
    pub fn index(&self) -> u8 {
        self.index
    }

    /// The flags word (`+0x00`). Its low byte is 0xFF or 0x02; the meaning is open.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// The first icon block's ROM address (`+0x04`). The data kind is open.
    pub fn icon_a(&self) -> u32 {
        self.icon_a
    }

    /// The second icon block's ROM address (`+0x08`). The data kind is open.
    pub fn icon_b(&self) -> u32 {
        self.icon_b
    }

    /// The string-table index of the name (`+0x0C`).
    pub fn name_id(&self) -> u16 {
        self.name_id
    }

    /// The string-table index of the description (`+0x0E`).
    pub fn description_id(&self) -> u16 {
        self.description_id
    }

    /// The name, as the extractor read it from the string table.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The description, as the extractor read it from the string table.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The gate function (`+0x10`, Thumb address without bit 0). Its use is open.
    pub fn gate(&self) -> u32 {
        self.gate
    }

    /// The entry state function (`+0x14`, Thumb address without bit 0).
    pub fn action(&self) -> u32 {
        self.action
    }

    /// The decoded controller of this entry's state function.
    pub fn controller(&self) -> Controller {
        Controller::from_entry(self.index, self.action)
    }

    /// The charge vtable the entry action installs (`0x08xxxxxx`, the ROM address of the vtable), or
    /// `None` when the scan found none. Found by `tools/extract_techniques.py`; confirmed for 7 and the
    /// techniques listed in that script's docstring.
    pub fn charge_vtable(&self) -> Option<u32> {
        self.charge_vtable
    }

    /// The 16 slots of the charge vtable, each the resolved `vt + word[k]` address (bit 0 kept, as in
    /// the ROM), `None` for a slot that is not a self-relative offset. `None` when there is no vtable.
    pub fn vtable_slots(&self) -> Option<&[Option<u32>]> {
        self.vtable_slots.as_deref()
    }
}

#[derive(Deserialize)]
struct RawDocument {
    techniques: Vec<RawTechnique>,
}

#[derive(Deserialize)]
struct RawTechnique {
    index: u8,
    flags: u32,
    icon_a: u32,
    icon_b: u32,
    name_id: u16,
    description_id: u16,
    name: String,
    description: String,
    gate: u32,
    action: u32,
    charge_vtable: Option<String>,
    vtable_slots: Option<Vec<Option<String>>>,
}

fn parse_address(text: &str) -> Result<u32, TechniqueError> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(digits, 16)
        .map_err(|error| TechniqueError::Json(format!("bad address {text}: {error}")))
}

fn parse_address_field(text: Option<&str>) -> Result<Option<u32>, TechniqueError> {
    text.map(parse_address).transpose()
}

fn parse_slot_fields(
    slots: Option<Vec<Option<String>>>,
) -> Result<Option<Vec<Option<u32>>>, TechniqueError> {
    let Some(slots) = slots else {
        return Ok(None);
    };
    slots
        .iter()
        .map(|slot| parse_address_field(slot.as_deref()))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// The whole technique table, indexed by technique number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TechniqueTable {
    techniques: Vec<Technique>,
}

impl TechniqueTable {
    /// Parses `techniques.json`. The entries must be the 24 techniques in index order.
    pub fn parse(json: &str) -> Result<Self, TechniqueError> {
        let document: RawDocument =
            serde_json::from_str(json).map_err(|error| TechniqueError::Json(error.to_string()))?;
        if document.techniques.len() != TECHNIQUE_COUNT {
            return Err(TechniqueError::Count {
                found: document.techniques.len(),
            });
        }
        let mut techniques = Vec::with_capacity(TECHNIQUE_COUNT);
        for (position, raw) in document.techniques.into_iter().enumerate() {
            if usize::from(raw.index) != position {
                return Err(TechniqueError::Json(format!(
                    "entry {position} is labelled {}",
                    raw.index
                )));
            }
            techniques.push(Technique {
                index: raw.index,
                flags: raw.flags,
                icon_a: raw.icon_a,
                icon_b: raw.icon_b,
                name_id: raw.name_id,
                description_id: raw.description_id,
                name: raw.name,
                description: raw.description,
                gate: raw.gate,
                action: raw.action,
                charge_vtable: parse_address_field(raw.charge_vtable.as_deref())?,
                vtable_slots: parse_slot_fields(raw.vtable_slots)?,
            });
        }
        Ok(Self { techniques })
    }

    /// Reads and parses the table at `path`.
    pub fn load(path: &Path) -> Result<Self, TechniqueError> {
        let text = fs::read_to_string(path).map_err(|error: io::Error| TechniqueError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        Self::parse(&text)
    }

    /// The technique with `index`, or `None` past the table.
    pub fn get(&self, index: u8) -> Option<&Technique> {
        self.techniques.get(usize::from(index))
    }

    /// All 24 techniques in index order.
    pub fn techniques(&self) -> &[Technique] {
        &self.techniques
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSET: &str = include_str!("../../../assets/techniques/techniques.json");

    fn asset() -> TechniqueTable {
        TechniqueTable::parse(ASSET).expect("the extracted technique table parses")
    }

    fn document(entries: &str) -> String {
        format!("{{\"techniques\": [{entries}]}}")
    }

    fn entry(index: u8) -> String {
        format!(
            "{{\"index\": {index}, \"flags\": 2, \"icon_a\": 1, \"icon_b\": 2, \"name_id\": 3, \
             \"description_id\": 4, \"name\": \"N{index}\", \"description\": \"D\", \
             \"gate\": 5, \"action\": 6, \"raw\": []}}"
        )
    }

    #[test]
    fn the_extracted_table_holds_the_24_techniques_in_order() {
        let table = asset();
        assert_eq!(table.techniques().len(), TECHNIQUE_COUNT);
        for (position, technique) in table.techniques().iter().enumerate() {
            assert_eq!(usize::from(technique.index()), position);
        }
    }

    #[test]
    fn energy_blast_is_technique_7_with_its_confirmed_name_and_controller() {
        let table = asset();
        let blast = table.get(7).expect("technique 7 exists");
        assert_eq!(blast.name(), "Energy Blast");
        assert_eq!(blast.name_id(), 1324);
        assert_eq!(blast.description_id(), 1325);
        assert_eq!(blast.action(), ENERGY_BLAST_ACTION);
        assert_eq!(blast.controller(), Controller::StraightBlast);
    }

    #[test]
    fn kamehameha_is_technique_15_with_the_ki_beam_controller() {
        let table = asset();
        let kamehameha = table.get(15).expect("technique 15 exists");
        assert_eq!(kamehameha.name(), "Kamehameha");
        assert_eq!(kamehameha.action(), KI_BEAM_ACTION);
        assert_eq!(kamehameha.controller(), Controller::KiBeam);
    }

    #[test]
    fn kamekameha_is_technique_16_with_the_ki_beam_controller() {
        let table = asset();
        let kamekameha = table.get(16).expect("technique 16 exists");
        assert_eq!(kamekameha.name(), "Kamekameha");
        assert_eq!(kamekameha.action(), KAMEKAMEHA_ACTION);
        assert_eq!(kamekameha.controller(), Controller::KiBeam);
    }

    #[test]
    fn electric_kamehameha_is_technique_6_with_the_electric_beam_controller() {
        let table = asset();
        let electric = table.get(6).expect("technique 6 exists");
        assert_eq!(electric.name(), "Electric Kamehameha");
        assert_eq!(electric.action(), ELECTRIC_KAMEHAMEHA_ACTION);
        assert_eq!(electric.controller(), Controller::ElectricBeam);
    }

    #[test]
    fn banshee_blast_is_technique_1_with_the_banshee_controller() {
        let table = asset();
        let banshee = table.get(1).expect("technique 1 exists");
        assert_eq!(banshee.action(), BANSHEE_BLAST_ACTION);
        assert_eq!(banshee.controller(), Controller::BansheeBeam);
    }

    #[test]
    fn flame_kamehameha_is_technique_11_with_the_flame_controller_with_the_flame_controller() {
        let table = asset();
        let flame = table.get(11).expect("technique 11 exists");
        assert_eq!(flame.name(), "Flame Kamehameha");
        assert_eq!(flame.action(), FLAME_ACTION);
        assert_eq!(flame.controller(), Controller::FlameKamehameha);
    }

    #[test]
    fn instant_transmission_is_technique_14_with_the_aim_controller() {
        let table = asset();
        let transmission = table.get(14).expect("technique 14 exists");
        assert_eq!(transmission.name(), "Instant Transmission");
        assert_eq!(transmission.action(), TRANSMISSION_ACTION);
        assert_eq!(transmission.controller(), Controller::InstantTransmission);
    }

    #[test]
    fn the_other_entries_name_their_controller_without_firing_it() {
        let table = asset();
        let banshee = table.get(1).expect("technique 1 exists");
        assert_eq!(banshee.name(), "Banshee Blast");
        assert_eq!(banshee.controller(), Controller::BansheeBeam);
        let big_bang = table.get(3).expect("technique 3 exists");
        assert_eq!(big_bang.action(), BIG_BANG_ACTION);
        assert_eq!(big_bang.controller(), Controller::BigBangBeam);
    }

    #[test]
    fn every_action_and_gate_address_is_thumb_code_in_the_rom_window() {
        let table = asset();
        for technique in table.techniques().iter().skip(1) {
            for address in [technique.action(), technique.gate()] {
                assert_eq!(address & 1, 0, "bit 0 is stripped");
                assert!(
                    (0x0800_0000..0x0A00_0000).contains(&address),
                    "{address:08X} is outside the cartridge"
                );
            }
        }
    }

    #[test]
    fn a_missing_name_string_is_an_empty_name_not_an_error() {
        let table = asset();
        assert_eq!(table.get(0).map(Technique::name), Some(""));
        assert_eq!(table.get(24).map(Technique::index), None);
    }

    #[test]
    fn a_table_with_the_wrong_count_is_refused() {
        let json = document(&entry(0));
        assert!(matches!(
            TechniqueTable::parse(&json),
            Err(TechniqueError::Count { found: 1 })
        ));
    }

    #[test]
    fn a_table_whose_labels_are_out_of_order_is_refused() {
        let entries: Vec<String> = (0..TECHNIQUE_COUNT)
            .map(|index| {
                entry(if index == 3 {
                    4
                } else {
                    u8::try_from(index).unwrap_or(0)
                })
            })
            .collect();
        let json = document(&entries.join(","));
        assert!(matches!(
            TechniqueTable::parse(&json),
            Err(TechniqueError::Json(_))
        ));
    }

    #[test]
    fn malformed_json_is_refused() {
        assert!(matches!(
            TechniqueTable::parse("{"),
            Err(TechniqueError::Json(_))
        ));
    }

    #[test]
    fn a_well_formed_synthetic_table_parses_its_fields() {
        let entries: Vec<String> = (0..TECHNIQUE_COUNT)
            .map(|index| entry(u8::try_from(index).unwrap_or(0)))
            .collect();
        let table = TechniqueTable::parse(&document(&entries.join(","))).expect("parses");
        let first = table.get(0).expect("entry 0");
        assert_eq!(first.name(), "N0");
        assert_eq!(first.flags(), 2);
        assert_eq!(first.icon_a(), 1);
        assert_eq!(first.icon_b(), 2);
        assert_eq!(first.gate(), 5);
        assert_eq!(first.action(), 6);
        assert_eq!(first.controller(), Controller::Unported { action: 6 });
    }

    #[test]
    fn energy_blast_has_its_charge_vtable_and_slot_targets() {
        let table = asset();
        let Some(blast) = table.get(7) else {
            panic!("technique 7 is in the table");
        };
        assert_eq!(blast.charge_vtable(), Some(0x0804_DC14));
        let Some(slots) = blast.vtable_slots() else {
            panic!("technique 7 has a vtable");
        };
        assert_eq!(slots.len(), 16);
        assert_eq!(
            slots[0],
            Some(0x0801_AF2F),
            "slot 0 is the entry of the wind-up"
        );
        assert_eq!(
            slots[1],
            Some(0x0801_AF3D),
            "slot 1 is the 40-frame wind-up step"
        );
    }

    #[test]
    fn kamehameha_uses_its_own_charge_vtable_and_the_shared_no_op_slot() {
        let table = asset();
        let Some(kamehameha) = table.get(15) else {
            panic!("technique 15 is in the table");
        };
        assert_eq!(kamehameha.charge_vtable(), Some(0x0804_D9F8));
        let Some(slots) = kamehameha.vtable_slots() else {
            panic!("technique 15 has a vtable");
        };
        assert_eq!(
            slots[1],
            Some(0x0804_E4E1),
            "slot 1 is the shared stub, not a step"
        );
    }

    #[test]
    fn techniques_without_a_scanned_vtable_report_none() {
        let table = asset();
        for index in [0_u8, 12, 14, 18] {
            let Some(technique) = table.get(index) else {
                panic!("entry {index} is in the table");
            };
            assert_eq!(technique.charge_vtable(), None, "entry {index}");
            assert!(technique.vtable_slots().is_none(), "entry {index}");
        }
    }

    #[test]
    fn every_scanned_charge_vtable_is_in_the_rom_data_window() {
        let table = asset();
        for technique in table.techniques() {
            if let Some(vtable) = technique.charge_vtable() {
                assert!(
                    (0x0804_0000..0x0806_0000).contains(&vtable),
                    "technique {} vtable {vtable:#x}",
                    technique.index()
                );
            }
        }
    }

    #[test]
    fn a_malformed_vtable_address_is_refused() {
        let entries: Vec<String> = (0..TECHNIQUE_COUNT)
            .map(|index| {
                let slots = if index == 3 {
                    ", \"charge_vtable\": \"0xZZ\""
                } else {
                    ""
                };
                entry(u8::try_from(index).unwrap_or(0)).replace('}', &format!("{slots}}}"))
            })
            .collect();
        assert!(matches!(
            TechniqueTable::parse(&document(&entries.join(","))),
            Err(TechniqueError::Json(_))
        ));
    }

    #[test]
    fn every_technique_1_to_23_resolves_to_its_exact_non_stub_controller() {
        let table = asset();
        assert_eq!(
            table.get(0).expect("entry 0").controller(),
            Controller::Unported {
                action: NOOP_TECHNIQUE_ACTION,
            }
        );

        let expected: [(u8, &str, Controller); 23] = [
            (1, "Banshee Blast", Controller::BansheeBeam),
            (2, "Big Bang", Controller::BigBangOrb),
            (3, "Big Bang Kamehameha", Controller::BigBangBeam),
            (4, "Burning Attack", Controller::BurningAttack),
            (5, "Dragon Fist Explosion", Controller::DragonFist),
            (6, "Electric Kamehameha", Controller::ElectricBeam),
            (7, "Energy Blast", Controller::StraightBlast),
            (8, "Energy Punch", Controller::EnergyPunch),
            (9, "Energy Sword", Controller::EnergySword),
            (10, "Final Flash", Controller::FinalFlash),
            (11, "Flame Kamehameha", Controller::FlameKamehameha),
            (12, "Fusion Dance", Controller::Transform(TransformKind::FusionDance)),
            (13, "Super Kamikaze Ghost Attack", Controller::KamikazeGhost),
            (14, "Instant Transmission", Controller::InstantTransmission),
            (15, "Kamehameha", Controller::KiBeam),
            (16, "Kamekameha", Controller::KiBeam),
            (17, "Masenkoha", Controller::Masenkoha),
            (18, "Saiyaman", Controller::Transform(TransformKind::GreatSaiyaman)),
            (19, "Saiyaman", Controller::Transform(TransformKind::GreatSaiyaman)),
            (20, "Super Saiyan", Controller::Transform(TransformKind::SuperSaiyan)),
            (21, "Super Saiyan", Controller::Transform(TransformKind::SuperSaiyan)),
            (22, "Super Saiyan 3", Controller::Transform(TransformKind::SuperSaiyan3)),
            (23, "Ultra Volleyball Attack", Controller::UltraVolleyball),
        ];

        for (index, name, controller) in expected {
            let tech = table.get(index).expect("technique exists");
            assert_eq!(tech.name(), name, "index {index}");
            assert_eq!(tech.controller(), controller, "index {index}");
            assert!(
                !matches!(tech.controller(), Controller::Unported { .. }),
                "index {index} must not be Unported"
            );
        }
    }

    #[test]
    fn super_saiyan_gate_multiplier_drain_manual_toggle_and_auto_revert() {
        let mut state = TransformationState::new();
        assert_eq!(state.active_form(), None);
        assert_eq!(state.stat_multiplier(), 1.0);
        assert_eq!(state.apply_multiplier(100), 100);

        // Fails below ROM 10-Ki gate.
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan, SUPER_SAIYAN_GATE_KI - 1),
            Err(TransformError::InsufficientKi {
                required: SUPER_SAIYAN_GATE_KI,
                current: SUPER_SAIYAN_GATE_KI - 1,
            })
        );

        // Activates at 10 Ki with 1.5x multiplier and 1 Ki/tick drain.
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan, 10),
            Ok(TransformEvent::Transformed(TransformKind::SuperSaiyan))
        );
        assert_eq!(state.active_form(), Some(TransformKind::SuperSaiyan));
        assert_eq!(state.stat_multiplier(), 1.5);
        assert_eq!(state.apply_multiplier(100), 150);
        assert_eq!(state.ki_drain_per_tick(), SUPER_SAIYAN_DRAIN_PER_TICK);

        // Manual toggle off succeeds even at 0 Ki.
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan, 0),
            Ok(TransformEvent::Reverted(TransformKind::SuperSaiyan))
        );
        assert!(!state.is_transformed());

        // Re-activate and tick until Ki drains to 0 -> auto-revert.
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan, 10),
            Ok(TransformEvent::Transformed(TransformKind::SuperSaiyan))
        );
        let mut ki = 3;
        assert_eq!(
            state.tick(&mut ki),
            TransformEvent::Active(TransformKind::SuperSaiyan)
        );
        assert_eq!(ki, 2);
        assert_eq!(
            state.tick(&mut ki),
            TransformEvent::Active(TransformKind::SuperSaiyan)
        );
        assert_eq!(ki, 1);
        assert_eq!(
            state.tick(&mut ki),
            TransformEvent::Reverted(TransformKind::SuperSaiyan)
        );
        assert_eq!(ki, 0);
        assert_eq!(state.active_form(), None);
        assert_eq!(state.tick(&mut ki), TransformEvent::Inactive);
    }

    #[test]
    fn super_saiyan_3_requires_ssj_has_2x_multiplier_faster_drain_and_auto_revert() {
        let mut state = TransformationState::new();

        // Cannot go straight from base form to SSJ3 (ROM 0x0801A586).
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan3, 100),
            Err(TransformError::RequiresSuperSaiyan)
        );

        // Transform to SSJ first, then SSJ3 fails if Ki < 10.
        state
            .toggle(TransformKind::SuperSaiyan, 10)
            .expect("enters SSJ");
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan3, 9),
            Err(TransformError::InsufficientKi {
                required: SUPER_SAIYAN_3_GATE_KI,
                current: 9,
            })
        );

        // Enter SSJ3: 2.0x multiplier, 2 Ki/tick drain, blocks toggling SSJ directly.
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan3, 10),
            Ok(TransformEvent::Transformed(TransformKind::SuperSaiyan3))
        );
        assert_eq!(state.stat_multiplier(), 2.0);
        assert_eq!(state.apply_multiplier(100), 200);
        assert_eq!(state.ki_drain_per_tick(), SUPER_SAIYAN_3_DRAIN_PER_TICK);
        assert!(state.ki_drain_per_tick() > SUPER_SAIYAN_DRAIN_PER_TICK);
        assert_eq!(
            state.toggle(TransformKind::SuperSaiyan, 50),
            Err(TransformError::BlockedByActiveForm(
                TransformKind::SuperSaiyan3
            ))
        );

        // Auto-reverts when Ki reaches 0.
        let mut ki = 3;
        assert_eq!(
            state.tick(&mut ki),
            TransformEvent::Active(TransformKind::SuperSaiyan3)
        );
        assert_eq!(ki, 1);
        assert_eq!(
            state.tick(&mut ki),
            TransformEvent::Reverted(TransformKind::SuperSaiyan3)
        );
        assert_eq!(ki, 0);
        assert_eq!(state.active_form(), None);
    }

    #[test]
    fn great_saiyaman_is_free_costume_toggle_with_zero_drain() {
        let mut state = TransformationState::new();
        assert_eq!(
            state.toggle(TransformKind::GreatSaiyaman, 0),
            Ok(TransformEvent::Transformed(TransformKind::GreatSaiyaman))
        );
        assert_eq!(state.stat_multiplier(), 1.0);
        assert_eq!(state.ki_drain_per_tick(), 0);

        let mut ki = 50;
        for _ in 0..10 {
            assert_eq!(
                state.tick(&mut ki),
                TransformEvent::Active(TransformKind::GreatSaiyaman)
            );
        }
        assert_eq!(ki, 50);

        assert_eq!(
            state.toggle(TransformKind::GreatSaiyaman, 0),
            Ok(TransformEvent::Reverted(TransformKind::GreatSaiyaman))
        );
        assert_eq!(state.active_form(), None);
    }

    #[test]
    fn fusion_dance_sets_multiplier_and_auto_reverts_when_timer_expires() {
        let mut state = TransformationState::new();
        assert_eq!(
            state.toggle(TransformKind::FusionDance, 0),
            Ok(TransformEvent::Transformed(TransformKind::FusionDance))
        );
        assert_eq!(state.stat_multiplier(), 1.75);
        assert_eq!(state.apply_multiplier(100), 175);
        assert_eq!(state.ki_drain_per_tick(), 0);
        assert_eq!(state.fusion_ticks_remaining(), FUSION_DANCE_DURATION_TICKS);

        let mut ki = 25;
        for _ in 0..(FUSION_DANCE_DURATION_TICKS - 1) {
            assert_eq!(
                state.tick(&mut ki),
                TransformEvent::Active(TransformKind::FusionDance)
            );
        }
        assert_eq!(state.fusion_ticks_remaining(), 1);
        assert_eq!(
            state.tick(&mut ki),
            TransformEvent::Reverted(TransformKind::FusionDance)
        );
        assert_eq!(state.fusion_ticks_remaining(), 0);
        assert_eq!(state.active_form(), None);
        assert_eq!(ki, 25);
    }

    #[test]
    fn big_bang_orb_enforces_leveled_gates_drains_on_hold_and_recovers_16_frames() {
        for (level, expected_gate) in BIG_BANG_ORB_GATE_KI.into_iter().enumerate() {
            let level = u8::try_from(level).unwrap_or(0);
            let mut too_low = expected_gate - 1;
            assert!(AttackState::try_start(AttackKind::BigBangOrb, level, &mut too_low).is_none());

            let mut ki = expected_gate;
            let mut attack =
                AttackState::try_start(AttackKind::BigBangOrb, level, &mut ki).expect("starts");
            // Entry pays 0 Ki; drain happens during hold.
            assert_eq!(ki, expected_gate);
            assert_eq!(attack.step(true, &mut ki), AttackStep::InProgress);
            assert_eq!(ki, expected_gate - 1);
            // Release B launches orb with accumulated power, then 16-frame recovery.
            assert_eq!(
                attack.step(false, &mut ki),
                AttackStep::Launched { power_units: 3 }
            );
            for _ in 0..15 {
                assert_eq!(attack.step(false, &mut ki), AttackStep::InProgress);
            }
            assert_eq!(attack.step(false, &mut ki), AttackStep::Finished);
        }
    }

    #[test]
    fn burning_attack_and_ultra_volleyball_launch_at_frame_16_and_finish_at_frame_32() {
        for (level, cost) in BURNING_ATTACK_KI.into_iter().enumerate() {
            let level = u8::try_from(level).unwrap_or(0);
            let mut too_low = cost - 1;
            assert!(
                AttackState::try_start(AttackKind::BurningAttack, level, &mut too_low).is_none()
            );

            let mut ki = cost + 5;
            let mut attack =
                AttackState::try_start(AttackKind::BurningAttack, level, &mut ki).expect("starts");
            assert_eq!(ki, 5);
            for frame in 1..=32 {
                let step = attack.step(false, &mut ki);
                let expected = match frame {
                    16 => AttackStep::Launched { power_units: 1 },
                    32 => AttackStep::Finished,
                    _ => AttackStep::InProgress,
                };
                assert_eq!(step, expected, "BurningAttack frame {frame}");
            }
        }

        let mut too_low = ULTRA_VOLLEYBALL_KI - 1;
        assert!(AttackState::try_start(AttackKind::UltraVolleyball, 0, &mut too_low).is_none());
        let mut ki = ULTRA_VOLLEYBALL_KI;
        let mut volley =
            AttackState::try_start(AttackKind::UltraVolleyball, 0, &mut ki).expect("starts");
        assert_eq!(ki, 0);
        for frame in 1..=32 {
            let step = volley.step(false, &mut ki);
            let expected = match frame {
                16 => AttackStep::Launched { power_units: 1 },
                32 => AttackStep::Finished,
                _ => AttackStep::InProgress,
            };
            assert_eq!(step, expected, "UltraVolleyball frame {frame}");
        }
    }

    #[test]
    fn dragon_fist_ghost_attack_and_masenkoha_gates_and_timings() {
        // Dragon Fist: 300 Ki gate+cost, up to 90 control frames, 24-frame bite recovery.
        let mut too_low = DRAGON_FIST_KI - 1;
        assert!(AttackState::try_start(AttackKind::DragonFist, 0, &mut too_low).is_none());
        let mut ki = DRAGON_FIST_KI;
        let mut dragon =
            AttackState::try_start(AttackKind::DragonFist, 0, &mut ki).expect("starts");
        assert_eq!(ki, 0);
        for _ in 0..89 {
            assert_eq!(dragon.step(true, &mut ki), AttackStep::InProgress);
        }
        assert_eq!(
            dragon.step(true, &mut ki),
            AttackStep::Launched { power_units: 1 }
        );
        for _ in 0..23 {
            assert_eq!(dragon.step(false, &mut ki), AttackStep::InProgress);
        }
        assert_eq!(dragon.step(false, &mut ki), AttackStep::Finished);

        // Super Kamikaze Ghost Attack: 160 Ki gate+cost, spawns up to 3 ghosts while held.
        let mut too_low = KAMIKAZE_GHOST_KI - 1;
        assert!(AttackState::try_start(AttackKind::KamikazeGhost, 0, &mut too_low).is_none());
        let mut ki = KAMIKAZE_GHOST_KI;
        let mut ghosts =
            AttackState::try_start(AttackKind::KamikazeGhost, 0, &mut ki).expect("starts");
        assert_eq!(ki, 0);
        for _ in 0..40 {
            assert_eq!(ghosts.step(true, &mut ki), AttackStep::InProgress);
        }
        assert_eq!(
            ghosts.step(false, &mut ki),
            AttackStep::Launched { power_units: 3 }
        );
        for _ in 0..15 {
            assert_eq!(ghosts.step(false, &mut ki), AttackStep::InProgress);
        }
        assert_eq!(ghosts.step(false, &mut ki), AttackStep::Finished);

        // Masenkoha: [50, 200, 800] Ki gate+cost, cursor aim while held, 32-frame throw recovery.
        for (level, cost) in MASENKOHA_KI.into_iter().enumerate() {
            let level = u8::try_from(level).unwrap_or(0);
            let mut too_low = cost - 1;
            assert!(AttackState::try_start(AttackKind::Masenkoha, level, &mut too_low).is_none());
            let mut ki = cost;
            let mut masenko =
                AttackState::try_start(AttackKind::Masenkoha, level, &mut ki).expect("starts");
            assert_eq!(ki, 0);
            assert_eq!(masenko.step(true, &mut ki), AttackStep::InProgress);
            assert_eq!(
                masenko.step(false, &mut ki),
                AttackStep::Launched { power_units: 1 }
            );
            for _ in 0..31 {
                assert_eq!(masenko.step(false, &mut ki), AttackStep::InProgress);
            }
            assert_eq!(masenko.step(false, &mut ki), AttackStep::Finished);
        }
    }

    #[test]
    fn ssj_phase_state_machine_idle_charge_peak_flash_active_and_revert() {
        let mut state = TransformationState::new();
        assert_eq!(state.phase(), TransformPhase::Idle);
        assert!(!state.is_animating());
        assert_eq!(state.visual_form(), None);

        // Begin Super Saiyan transformation: enters Charging lock, still shows Base sprite.
        assert_eq!(
            state.begin_toggle(TransformKind::SuperSaiyan, SUPER_SAIYAN_GATE_KI),
            Ok(TransformEvent::Transformed(TransformKind::SuperSaiyan))
        );
        assert!(state.is_animating());
        assert!(state.is_transformed());
        assert_eq!(state.visual_form(), None, "base sprite stays visible during charge buildup");
        assert!(matches!(
            state.phase(),
            TransformPhase::Charging {
                target: TransformKind::SuperSaiyan,
                from: None,
                frame: 0
            }
        ));

        // Re-toggling while animating is rejected cleanly.
        assert!(state.begin_toggle(TransformKind::SuperSaiyan, 50).is_err());

        // Ki does NOT drain while the transformation animation is running.
        let mut ki = 10;
        assert_eq!(
            state.tick(&mut ki),
            TransformEvent::Active(TransformKind::SuperSaiyan)
        );
        assert_eq!(ki, 10);

        // Advance through Charging frames 0..23 -> enters PeakFlash on frame 24 and swaps sprite!
        for _ in 0..(TRANSFORM_CHARGE_FRAMES - 1) {
            assert_eq!(state.step_animation(), TransformAnimStep::InProgress);
            assert_eq!(state.visual_form(), None);
        }
        assert_eq!(
            state.step_animation(),
            TransformAnimStep::PeakFlashEntered(TransformKind::SuperSaiyan)
        );
        assert_eq!(
            state.phase(),
            TransformPhase::PeakFlash {
                target: TransformKind::SuperSaiyan,
                frame: 0
            }
        );
        assert_eq!(
            state.visual_form(),
            Some(TransformKind::SuperSaiyan),
            "sprite swaps to authentic SSJ at peak flash"
        );

        // Advance through PeakFlash (12 frames) -> Settle (8 frames) -> Idle (active SSJ).
        for _ in 0..TRANSFORM_PEAK_FLASH_FRAMES {
            assert_eq!(state.step_animation(), TransformAnimStep::InProgress);
            assert_eq!(state.visual_form(), Some(TransformKind::SuperSaiyan));
        }
        assert_eq!(
            state.phase(),
            TransformPhase::Settle {
                target: TransformKind::SuperSaiyan,
                frame: 0
            }
        );
        for _ in 0..(TRANSFORM_SETTLE_FRAMES - 1) {
            assert_eq!(state.step_animation(), TransformAnimStep::InProgress);
        }
        assert_eq!(
            state.step_animation(),
            TransformAnimStep::Finished(TransformKind::SuperSaiyan)
        );
        assert_eq!(state.phase(), TransformPhase::Idle);
        assert!(!state.is_animating());
        assert_eq!(state.active_form(), Some(TransformKind::SuperSaiyan));
        assert_eq!(state.visual_form(), Some(TransformKind::SuperSaiyan));

        // Manual revert via R/technique plays clean Reverting flash and swaps back to Base mid-flash.
        assert_eq!(
            state.begin_toggle(TransformKind::SuperSaiyan, 0),
            Ok(TransformEvent::Reverted(TransformKind::SuperSaiyan))
        );
        assert!(state.is_animating());
        assert_eq!(state.active_form(), None);
        assert_eq!(
            state.visual_form(),
            Some(TransformKind::SuperSaiyan),
            "holds SSJ sprite during first half of revert flash"
        );
        for _ in 0..TRANSFORM_REVERT_SWAP_FRAME {
            assert_eq!(state.step_animation(), TransformAnimStep::InProgress);
        }
        assert_eq!(
            state.visual_form(),
            None,
            "swaps back to Base sprite at revert midpoint"
        );
        for _ in TRANSFORM_REVERT_SWAP_FRAME..(TRANSFORM_REVERT_TOTAL_FRAMES - 1) {
            assert_eq!(state.step_animation(), TransformAnimStep::InProgress);
        }
        assert_eq!(
            state.step_animation(),
            TransformAnimStep::RevertFinished(TransformKind::SuperSaiyan)
        );
        assert_eq!(state.phase(), TransformPhase::Idle);
        assert!(!state.is_animating());

        // Auto-revert when Ki hits 0 also triggers clean Reverting phase.
        state
            .toggle(TransformKind::SuperSaiyan, SUPER_SAIYAN_GATE_KI)
            .expect("enters SSJ");
        let mut low_ki = 1;
        assert_eq!(
            state.tick(&mut low_ki),
            TransformEvent::Reverted(TransformKind::SuperSaiyan)
        );
        assert_eq!(low_ki, 0);
        assert_eq!(
            state.phase(),
            TransformPhase::Reverting {
                from: TransformKind::SuperSaiyan,
                frame: 0
            }
        );
    }
}
