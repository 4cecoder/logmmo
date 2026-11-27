//! Energy Punch (technique 8, entry action `0x0801A014`, vtable `0x0804DC38`): a short forward thrust
//! held on B, with a melee box in front of the player for the frames B is held.
//!
//! Traced in the emulator (`docs/re/player-actions.md`, "Energy Punch"): the Ki gate `0x08019FEC` and the
//! entry `0x0801A014` run on the tap frame, Ki goes 300 to 275 (kind 0), the update `0x0801B296` runs for
//! 60 frames (frames 1 to 60), and its box broadcast `0x08011C0C` runs every frame from frame 8 while B is
//! held. The per-frame damage resolver `0x0800E9D8` runs once per box frame against the enemy in front.
//!
//! The **controller** counts its frame `+0x12` from the entry. Frames below [`START_FRAME`] only animate.
//! From [`START_FRAME`] on, while B is held and the frame is below [`END_FRAME`], each frame broadcasts
//! the box made of the two points `player + VECTORS[facing][0]` and `player + VECTORS[facing][1]`
//! (**confirmed** table and sums). Any other frame, or a release of B at frame 8 or later, ends the state.
//!
//! Confirmed: the gate cost and the paid cost per kind ([`GATE_COST`], [`PAY_COST`]), the frame timing, the
//! vectors, the descriptor power word ([`PUNCH_POWER`], word `+4` of `0x086B80D0`, Secondary route).
//! Inferred: the hit scale per kind ([`PUNCH_SCALE`], the word the broadcast message carries at `+0x18`).
//! Open: the lunge (kind 1 and up move the player `0x60 / 256` pixels a frame along `LUNGE`, behind a tile
//! test) and the object spawned at frame 8 for kind 2 and up (`0x080507A0`); both are not applied here.
//! The art is not extracted, so the port draws nothing for the punch.

use crate::combat::{HitBox, HitDescriptor, HitRoute, PlayerStats, ki_cost};

/// The entry state function of technique 8 (`0x0801A014`, bit 0 stripped).
pub const ENERGY_PUNCH_ACTION: u32 = 0x0801_A014;

/// The controller frame from which the box is broadcast (`uVar1 < 8` animates only, `0x0801B296`).
pub const START_FRAME: u16 = 8;

/// The controller frame at which the state ends (`uVar1 < 0x3C`, `0x0801B296`).
pub const END_FRAME: u16 = 0x3C;

/// The base power of the punch's descriptor (`0x086B80D0`, word `+4` = `0x400`). Its route is Secondary.
pub const PUNCH_POWER: u32 = 0x400;

/// The Ki the gate needs for each kind at scale 1.0 (`0x0871DA98 + 0x30 + 4k`, read by `0x08019FEC`
/// through `0x080134B8`). Kind 0 is 25.
pub const GATE_COST: [u16; 4] = [25, 70, 290, 25];

/// The Ki the entry pays for each kind at scale 1.0 (`0x0871DA98 + 0x3C + 4k`, read by `0x0801A014`
/// through `0x08013598`). Kind 0 is 25 (confirmed: Ki 300 to 275 in the emulator).
pub const PAY_COST: [u16; 4] = [25, 70, 290, 50];

/// The hit scale of each kind (`0x0871DF90 + 4k`, the message word that the broadcast carries). **Inferred**
/// as the damage scale; the subscriber's copy of it is not traced.
pub const PUNCH_SCALE: [u32; 4] = [0x3E, 0x90, 0xE2, 0x08];

/// The two box points by facing (`0x0871DEF0 + 0x10 * facing`, the table `FUN_0801B296` reads at
/// `DAT_0801B4E0 - 0x80`). Each point is added to the player's whole-pixel point.
pub const VECTORS: [[(i32, i32); 2]; 4] = [
    [(0, 0), (16, 16)],
    [(0, -24), (16, 0)],
    [(-8, -24), (0, 8)],
    [(16, -24), (24, 8)],
];

/// The unit step of the lunge by facing (`0x0807268C`: down, up, left, right). Open: not applied.
pub const LUNGE: [(i32, i32); 4] = [(0, 1), (0, -1), (-1, 0), (1, 0)];

/// The Ki the gate needs for kind `kind` at scale `cost_scale` (16 = 1.0), or `None` for an unknown kind.
pub fn gate_cost(kind: u8, cost_scale: u8) -> Option<u32> {
    let base = *GATE_COST.get(usize::from(kind))?;
    Some(ki_cost(u32::from(base), cost_scale))
}

/// The Ki the entry pays for kind `kind` at scale `cost_scale`, or `None` for an unknown kind.
pub fn pay_cost(kind: u8, cost_scale: u8) -> Option<u32> {
    let base = *PAY_COST.get(usize::from(kind))?;
    Some(ki_cost(u32::from(base), cost_scale))
}

/// What one frame of the punch did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PunchStep {
    /// True when the state ended on this step (frame [`END_FRAME`], or B released from frame
    /// [`START_FRAME`]).
    pub finished: bool,
    /// True when the box of this frame struck at least one target (the `strike` callback's result).
    pub struck: bool,
}

/// One Energy Punch in progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnergyPunch {
    kind: u8,
    /// The controller's frame counter (`+0x12`), counted from the entry.
    frame: u16,
    done: bool,
}

impl EnergyPunch {
    /// Starts technique 8 for kind `kind` (the record byte `k`). The gate needs [`gate_cost`]; the entry
    /// pays [`pay_cost`]. `None` when the kind is unknown or Ki is below the gate.
    pub fn start(stats: &mut PlayerStats, kind: u8, cost_scale: u8) -> Option<Self> {
        let gate = gate_cost(kind, cost_scale)?;
        let pay = pay_cost(kind, cost_scale)?;
        if !stats.can_pay_ki(gate) {
            return None;
        }
        stats.pay_ki(pay);
        Some(Self {
            kind,
            frame: 0,
            done: false,
        })
    }

    /// The kind this punch was started with.
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The controller's frame counter.
    pub fn frame(&self) -> u16 {
        self.frame
    }

    /// Advances one frame. `facing` is the player's facing index (0 down, 1 up, 2 left, 3 right) and
    /// `player_px` its whole-pixel point. `strike` receives the box and its descriptor on each box frame
    /// and returns whether it struck a target. Returns nothing once finished.
    pub fn step(
        &mut self,
        b_held: bool,
        facing: u8,
        player_px: (i32, i32),
        mut strike: impl FnMut(HitBox, HitDescriptor) -> bool,
    ) -> PunchStep {
        let mut out = PunchStep::default();
        if self.done {
            return out;
        }
        self.frame = self.frame.saturating_add(1);
        if self.frame < START_FRAME {
            return out;
        }
        let Some(vectors) = VECTORS.get(usize::from(facing)) else {
            self.done = true;
            out.finished = true;
            return out;
        };
        if self.frame >= END_FRAME || !b_held {
            self.done = true;
            out.finished = true;
            return out;
        }
        let first = (player_px.0 + vectors[0].0, player_px.1 + vectors[0].1);
        let second = (player_px.0 + vectors[1].0, player_px.1 + vectors[1].1);
        let hit = HitBox {
            x0: first.0.min(second.0),
            y0: first.1.min(second.1),
            x1: first.0.max(second.0),
            y1: first.1.max(second.1),
        };
        let descriptor = HitDescriptor {
            class: 0,
            route: HitRoute::Secondary,
            skip_crit: false,
            power: PUNCH_POWER,
            scale: PUNCH_SCALE
                .get(usize::from(self.kind))
                .copied()
                .unwrap_or(0),
        };
        out.struck = strike(hit, descriptor);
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
            max_ki: 300,
            exp: 0,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        }
    }

    #[test]
    fn kind_zero_costs_25_at_the_neutral_scale_for_gate_and_entry() {
        assert_eq!(gate_cost(0, 16), Some(25));
        assert_eq!(pay_cost(0, 16), Some(25));
        assert_eq!(gate_cost(4, 16), None);
    }

    #[test]
    fn the_entry_pays_the_cost_and_refuses_below_the_gate() {
        let mut s = stats(300);
        assert!(EnergyPunch::start(&mut s, 0, 16).is_some());
        assert_eq!(s.ki, 275, "the entry pays 25 (confirmed Ki 300 to 275)");
        let mut low = stats(24);
        assert!(EnergyPunch::start(&mut low, 0, 16).is_none());
        assert_eq!(low.ki, 24, "a refused start pays nothing");
    }

    #[test]
    fn the_box_is_empty_before_frame_8_and_then_strikes_every_held_frame() {
        let mut s = stats(300);
        let mut punch = EnergyPunch::start(&mut s, 0, 16).expect("affordable");
        let mut boxes = Vec::new();
        for _ in 0..(START_FRAME - 1) {
            let step = punch.step(true, 3, (100, 100), |hit, _| {
                boxes.push(hit);
                true
            });
            assert!(!step.struck && !step.finished);
        }
        assert!(boxes.is_empty(), "no box before frame 8");
        let step = punch.step(true, 3, (100, 100), |hit, _| {
            boxes.push(hit);
            true
        });
        assert!(step.struck, "the strike result is returned");
        assert_eq!(
            boxes,
            vec![HitBox {
                x0: 116,
                y0: 76,
                x1: 124,
                y1: 108,
            }],
            "facing right: the box is (x+16..x+24, y-24..y+8)"
        );
    }

    #[test]
    fn the_state_ends_at_frame_60_while_b_is_held() {
        let mut s = stats(300);
        let mut punch = EnergyPunch::start(&mut s, 0, 16).expect("affordable");
        let mut frames_with_boxes = 0u16;
        let mut finished_at = None;
        for _ in 0..80 {
            let step = punch.step(true, 0, (0, 0), |_, _| {
                frames_with_boxes += 1;
                false
            });
            if step.finished {
                finished_at = Some(punch.frame());
                break;
            }
        }
        assert_eq!(finished_at, Some(END_FRAME));
        assert_eq!(frames_with_boxes, END_FRAME - START_FRAME, "52 box frames");
    }

    #[test]
    fn releasing_b_at_frame_8_or_later_ends_the_state() {
        let mut s = stats(300);
        let mut punch = EnergyPunch::start(&mut s, 0, 16).expect("affordable");
        for _ in 0..(START_FRAME - 1) {
            punch.step(true, 0, (0, 0), |_, _| true);
        }
        let step = punch.step(false, 0, (0, 0), |_, _| true);
        assert!(step.finished, "B released at frame 8 ends the punch");
        let after = punch.step(true, 0, (0, 0), |_, _| true);
        assert_eq!(after, PunchStep::default(), "a finished punch does nothing");
    }

    #[test]
    fn releasing_b_before_frame_8_is_ignored_until_frame_8() {
        let mut s = stats(300);
        let mut punch = EnergyPunch::start(&mut s, 0, 16).expect("affordable");
        let step = punch.step(false, 0, (0, 0), |_, _| true);
        assert!(!step.finished, "the animation frames do not read B");
    }
}
