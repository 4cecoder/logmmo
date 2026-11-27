//! Energy Sword (technique 9, entry action `0x0801A07E`, gate `0x0801A064`): a charge held on B that
//! drains Ki, then, on release, either an exit (short charge) or a timed active phase (long charge).
//!
//! Traced in the emulator (`docs/re/player-actions.md`, "Energy Sword"; `docs/re/lockstep.md`, the
//! `energy-sword-*` fixtures). The gate needs [`GATE_COST`] Ki (350 at scale 1.0); the entry pays nothing
//! (**confirmed**: Ki stays 999 on the press frame). While B is held the charge drains [`CHARGE_DRAIN`] Ki a
//! frame (**confirmed**: 4 a held frame, cumulative, 111 held frames took 444 Ki).
//!
//! On the first frame B is released the controller reads its charge counter. Below [`CHARGE_THRESHOLD`] it
//! leaves at once (**confirmed**: 49 held frames, the state ends the frame B is released). At or above it the
//! active phase starts (**confirmed**: 111 held frames, no Ki change after the release). The active phase
//! lasts [`ACTIVE_FRAMES`] frames and pays nothing (**confirmed**: Ki constant through the phase).
//!
//! The active strike (**confirmed** in the emulator, `energy_sword` trace in `docs/re/player-actions.md`):
//! the sword's effect (object `+0x0C`, vtable `0x0804B4AC`) has a box that the effect update `0x08037C72`
//! broadcasts to the field objects through `0x08011C70` (the contact slot `0x0800FAFA`). The box is the
//! frame-table entry of the effect (`0x0876CBD8`, 12 bytes: box offsets, then sprite attributes and pixels),
//! anchored at the player's whole-pixel point: `left = x - b0`, `top = y - b1`, `right = left + b2`,
//! `bottom = top + b3`. The frame index comes from the table of [`FRAME_INDEX_FACING_RIGHT`] (facing 3) or
//! [`FRAME_INDEX_OTHER`] (facings 0 to 2) at the player's animation byte `+0x11` (2 to 9). The message
//! descriptor is route Secondary, base power [`SWORD_POWER`] (ROM `0x086B8100` word +4) and the scale word
//! [`SWORD_SCALE`] (`0x2800`, the effect's message word `+4`; the hit damage of the resolver is scaled by it).
//!
//! Confirmed hits: the enemy at (176, 128) lost 281352 counter units on frame 2264 (box at frame index 14).
//! Open: the animation byte's progression is not decoded (it came from a helper, `0x080530A8`, an ARM thunk).
//! The emulator showed bytes 2, 2, 3, 4 on frames 2264 to 2267 and then the update dispatch stopped (no
//! `0x0801B088` call after 2267, the player's state object did not change). The port strikes on those four
//! observed frames ([`OBSERVED_ANIM`]) and then strikes nothing; the stall is **open**.
//! Inferred: the effect's position is the player's point (the steering of the effect by the player's frame
//! bits, `0x0801B09A`, did not move it in the observed frames). The sword's art is not drawn.

use crate::combat::{HitBox, HitDescriptor, HitRoute, PlayerStats, ki_cost};

/// The entry state function of technique 9 (`0x0801A07E`, bit 0 stripped).
pub const ENERGY_SWORD_ACTION: u32 = 0x0801_A07E;

/// The Ki the gate needs at scale 1.0 (`0x0801A064`: the constant `0xFF + 0x5F`, read through `0x080134B8`).
pub const GATE_COST: u32 = 350;

/// The Ki one held charge frame drains at scale 1.0 (`0x0801B20C` calls `0x08013598` with 4).
pub const CHARGE_DRAIN: u32 = 4;

/// The charge counter at which a release starts the active phase instead of an exit (`0x0801B088`,
/// compare `0x50`).
pub const CHARGE_THRESHOLD: u32 = 0x50;

/// The active phase length in frames (`0x0801B088`, the timer compare `0xB4`).
pub const ACTIVE_FRAMES: u32 = 0xB4;

/// The base power word of the sword's descriptor (`0x086B8100` word +4, confirmed bytes).
pub const SWORD_POWER: u32 = 0x400;

/// The scale word of the sword's message (`0x08037C72` writes `0x2800` at the message's `+4`).
pub const SWORD_SCALE: u32 = 0x2800;

/// The frame boxes of the sword's effect (ROM `0x0876CBD8`, entries 0 to 17, box bytes `b0..b3` read as
/// signed). Confirmed: the entries used in the emulator (14, 13, 12) match the observed boxes.
pub const FRAME_BOXES: [[i32; 4]; 18] = [
    [8, 16, 8, 8],
    [16, 24, 16, 16],
    [16, 40, 16, 32],
    [32, 40, 32, 32],
    [32, 40, 32, 32],
    [-16, 16, 8, 8],
    [-16, 24, 16, 16],
    [-16, 40, 16, 32],
    [-16, 40, 32, 32],
    [-16, 40, 32, 32],
    [39, 10, 32, 8],
    [29, 2, 32, 32],
    [-4, 0, 8, 32],
    [-13, 2, 32, 32],
    [-23, 10, 32, 8],
    [-12, 46, 32, 32],
    [-4, 46, 8, 32],
    [28, 46, 32, 32],
];

/// The frame index for animation bytes 2 to 9 when the player faces right (facing 3, `0x08037C72`
/// `ldrb r0, [r1, #0x10]; cmp #3`, the bytes `0x0B0C0D0E 0x0F10110A` read from the sword's table).
pub const FRAME_INDEX_FACING_RIGHT: [u8; 8] = [0x0E, 0x0D, 0x0C, 0x0B, 0x0A, 0x11, 0x10, 0x0F];

/// The frame index for animation bytes 2 to 9 for facings 0 to 2 (the bytes `0x0D0C0B0A 0x11100F0E`).
pub const FRAME_INDEX_OTHER: [u8; 8] = [0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11];

/// The animation byte of each observed active frame, from the release frame on (frames 2264 to 2267).
/// Confirmed by the emulator; the progression after these frames is open.
pub const OBSERVED_ANIM: [u8; 4] = [2, 2, 3, 4];

/// The phase of the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwordPhase {
    /// B is held or was held: the charge drains Ki.
    Charge,
    /// The sword is out after a long charge; the timer runs and the strike follows [`OBSERVED_ANIM`].
    Active,
}

/// What one frame of the sword did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwordStep {
    /// The Ki the frame paid (the charge drain at scale 1.0 times the scale).
    pub paid: u32,
    /// True while the active phase is running on this frame.
    pub active: bool,
    /// True when the box of this frame struck at least one target.
    pub struck: bool,
    /// True when the state ended on this frame.
    pub finished: bool,
}

/// The frame index of animation byte `anim` (2 to 9) for `facing`, or `None` out of range.
pub fn frame_index(facing: u8, anim: u8) -> Option<u8> {
    let slot = usize::from(anim).checked_sub(2)?;
    let table = if facing == 3 {
        &FRAME_INDEX_FACING_RIGHT
    } else {
        &FRAME_INDEX_OTHER
    };
    table.get(slot).copied()
}

/// The strike box of the sword's effect for `facing` and animation byte `anim`, anchored at `player_px`.
/// `None` when the facing or the animation byte is outside the table.
pub fn strike_box(facing: u8, anim: u8, player_px: (i32, i32)) -> Option<HitBox> {
    let index = usize::from(frame_index(facing, anim)?);
    let [b0, b1, b2, b3] = *FRAME_BOXES.get(index)?;
    let left = player_px.0 - b0;
    let top = player_px.1 - b1;
    Some(HitBox {
        x0: left,
        y0: top,
        x1: left + b2,
        y1: top + b3,
    })
}

/// The descriptor of the sword's strike (route Secondary, [`SWORD_POWER`], [`SWORD_SCALE`]).
pub fn strike_descriptor() -> HitDescriptor {
    HitDescriptor {
        class: 0,
        route: HitRoute::Secondary,
        skip_crit: false,
        power: SWORD_POWER,
        scale: SWORD_SCALE,
    }
}

/// One Energy Sword in progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnergySword {
    phase: SwordPhase,
    /// The charge counter: held charge frames (inferred, see the module doc).
    charge: u32,
    /// The active-phase timer, counted from the release frame.
    active: u32,
    done: bool,
}

impl EnergySword {
    /// Starts technique 9 when Ki covers the gate ([`GATE_COST`] at `cost_scale`). The entry pays nothing.
    /// `None` when Ki is below the gate; a refused start changes nothing.
    pub fn start(stats: &PlayerStats, cost_scale: u8) -> Option<Self> {
        if !stats.can_pay_ki(ki_cost(GATE_COST, cost_scale)) {
            return None;
        }
        Some(Self {
            phase: SwordPhase::Charge,
            charge: 0,
            active: 0,
            done: false,
        })
    }

    /// The current phase.
    pub fn phase(&self) -> SwordPhase {
        self.phase
    }

    /// The charge counter (held charge frames).
    pub fn charge(&self) -> u32 {
        self.charge
    }

    /// The active-phase timer.
    pub fn active_frames(&self) -> u32 {
        self.active
    }

    /// Advances one frame with B's held state. `facing` and `player_px` place the strike box; `strike`
    /// receives the box and the descriptor on each strike frame and returns whether it struck a target.
    pub fn step(
        &mut self,
        stats: &mut PlayerStats,
        b_held: bool,
        cost_scale: u8,
        facing: u8,
        player_px: (i32, i32),
        mut strike: impl FnMut(HitBox, HitDescriptor) -> bool,
    ) -> SwordStep {
        let mut out = SwordStep::default();
        if self.done {
            out.finished = true;
            return out;
        }
        match self.phase {
            SwordPhase::Charge => {
                if b_held {
                    let cost = ki_cost(CHARGE_DRAIN, cost_scale);
                    stats.pay_ki(cost);
                    out.paid = cost;
                    self.charge = self.charge.saturating_add(1);
                } else if self.charge < CHARGE_THRESHOLD {
                    self.done = true;
                    out.finished = true;
                } else {
                    self.phase = SwordPhase::Active;
                    self.active = 0;
                    out.active = true;
                }
            }
            SwordPhase::Active => {
                self.active = self.active.saturating_add(1);
                if self.active >= ACTIVE_FRAMES {
                    self.done = true;
                    out.finished = true;
                    return out;
                }
                out.active = true;
                let observed = usize::try_from(self.active - 1).ok();
                if let Some(anim) = observed.and_then(|slot| OBSERVED_ANIM.get(slot)).copied()
                    && let Some(hit) = strike_box(facing, anim, player_px)
                {
                    out.struck = strike(hit, strike_descriptor());
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(ki: u16) -> PlayerStats {
        PlayerStats {
            hp: 135,
            max_hp: 135,
            ki,
            max_ki: 999,
            exp: 0,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        }
    }

    fn hold(sword: &mut EnergySword, s: &mut PlayerStats, frames: u32) {
        for _ in 0..frames {
            sword.step(s, true, 16, 3, (160, 128), |_, _| false);
        }
    }

    #[test]
    fn the_gate_is_350_ki_and_the_entry_pays_nothing() {
        assert_eq!(ki_cost(GATE_COST, 16), 350);
        let s = stats(349);
        assert!(EnergySword::start(&s, 16).is_none());
        assert_eq!(s.ki, 349, "a refused start pays nothing");
        let s = stats(350);
        let sword = EnergySword::start(&s, 16).expect("350 covers the gate");
        assert_eq!(sword.phase(), SwordPhase::Charge);
        assert_eq!(
            s.ki, 350,
            "the entry pays nothing (confirmed Ki 999 on the press)"
        );
    }

    #[test]
    fn each_held_charge_frame_drains_four_ki() {
        let mut s = stats(999);
        let mut sword = EnergySword::start(&s, 16).expect("affordable");
        let step = sword.step(&mut s, true, 16, 3, (160, 128), |_, _| false);
        assert_eq!(step.paid, 4);
        hold(&mut sword, &mut s, 110);
        assert_eq!(
            s.ki,
            999 - 4 * 111,
            "111 held frames (confirmed 999 to 555)"
        );
        assert_eq!(sword.charge(), 111);
    }

    #[test]
    fn a_release_before_the_threshold_exits_at_once() {
        let mut s = stats(999);
        let mut sword = EnergySword::start(&s, 16).expect("affordable");
        hold(&mut sword, &mut s, 49);
        let step = sword.step(&mut s, false, 16, 3, (160, 128), |_, _| false);
        assert!(
            step.finished,
            "49 held frames: the release leaves (confirmed at 2201)"
        );
        assert!(!step.active);
        assert_eq!(s.ki, 999 - 4 * 49, "no payment on the release frame");
    }

    #[test]
    fn a_release_at_the_threshold_starts_the_active_phase_for_180_frames() {
        let mut s = stats(999);
        let mut sword = EnergySword::start(&s, 16).expect("affordable");
        hold(&mut sword, &mut s, CHARGE_THRESHOLD);
        let ki_before = s.ki;
        let release = sword.step(&mut s, false, 16, 3, (160, 128), |_, _| false);
        assert!(release.active && !release.finished);
        assert_eq!(sword.phase(), SwordPhase::Active);
        let mut active_frames = 1_u32;
        loop {
            let step = sword.step(&mut s, false, 16, 3, (160, 128), |_, _| false);
            if step.finished {
                break;
            }
            assert!(step.active);
            assert_eq!(step.paid, 0, "the active phase pays nothing");
            active_frames += 1;
        }
        assert_eq!(
            active_frames, ACTIVE_FRAMES,
            "the release frame and 179 timer frames"
        );
        assert_eq!(
            s.ki, ki_before,
            "Ki is constant through the active phase (confirmed)"
        );
    }

    #[test]
    fn the_charge_stops_paying_when_b_is_released_and_nothing_resumes_it() {
        let mut s = stats(999);
        let mut sword = EnergySword::start(&s, 16).expect("affordable");
        hold(&mut sword, &mut s, 10);
        let _ = sword.step(&mut s, false, 16, 3, (160, 128), |_, _| false);
        let step = sword.step(&mut s, true, 16, 3, (160, 128), |_, _| false);
        assert!(
            step.finished,
            "a released charge below the threshold is over for good"
        );
        assert_eq!(s.ki, 999 - 40);
    }

    #[test]
    fn the_frame_index_follows_the_facing_tables_for_animation_bytes_two_to_nine() {
        assert_eq!(
            frame_index(3, 2),
            Some(14),
            "the emulator's frame 2264 used entry 14"
        );
        assert_eq!(frame_index(3, 3), Some(13), "frame 2266 used entry 13");
        assert_eq!(frame_index(3, 4), Some(12), "frame 2267 used entry 12");
        assert_eq!(frame_index(2, 2), Some(10));
        assert_eq!(frame_index(3, 1), None);
        assert_eq!(frame_index(3, 10), None);
    }

    #[test]
    fn the_strike_boxes_match_the_emulator_boxes_of_frames_2264_and_2266() {
        assert_eq!(
            strike_box(3, 2, (160, 128)),
            Some(HitBox {
                x0: 183,
                y0: 118,
                x1: 215,
                y1: 126,
            }),
            "frame 2264 (confirmed effect box)"
        );
        assert_eq!(
            strike_box(3, 3, (160, 128)),
            Some(HitBox {
                x0: 173,
                y0: 126,
                x1: 205,
                y1: 158,
            }),
            "frame 2266 (confirmed effect box)"
        );
    }

    #[test]
    fn the_strike_descriptor_is_secondary_with_the_decoded_power_and_scale() {
        let d = strike_descriptor();
        assert_eq!(d.route, HitRoute::Secondary);
        assert_eq!(d.power, 0x400);
        assert_eq!(d.scale, 0x2800);
        assert!(!d.skip_crit);
    }

    #[test]
    fn the_active_phase_strikes_on_the_four_observed_frames_and_then_stops() {
        let mut s = stats(999);
        let mut sword = EnergySword::start(&s, 16).expect("affordable");
        hold(&mut sword, &mut s, CHARGE_THRESHOLD);
        let _ = sword.step(&mut s, false, 16, 3, (160, 128), |_, _| false);
        let mut boxes = Vec::new();
        for _ in 0..8 {
            let _ = sword.step(&mut s, false, 16, 3, (160, 128), |hit, _| {
                boxes.push(hit);
                true
            });
        }
        assert_eq!(
            boxes.len(),
            OBSERVED_ANIM.len(),
            "one strike per observed frame"
        );
        assert_eq!(boxes[0], strike_box(3, 2, (160, 128)).expect("box"));
        assert_eq!(boxes[2], strike_box(3, 3, (160, 128)).expect("box"));
    }
}
