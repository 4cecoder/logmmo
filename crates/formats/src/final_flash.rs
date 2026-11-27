//! Final Flash (technique 10): the 24-frame charge and the ball it releases.
//!
//! Confirmed in the emulator (run on area (21, 8, 1), Goku with technique 10 in slot 0, B held from frame
//! 2150): the entry `0x0801A0D0` enters the charge vtable `0x0804D9D4`; its update `0x0801B4ED` counts
//! frames at `+0x12`, and at counter 0x18 (frame 2175) it spawns the effect through `0x08036FA2` only if B
//! is still held. Released earlier, the charge ends with no effect (a one-frame tap ended at the release).
//! The effect's final vtable is `0x0804AF24` (set at `0x08036FEE`); its draw slot 0x0C and render slot 0x10
//! run once after the spawn. The broadcast box of the update is `0x0C` either side of its piece (confirmed).
//!
//! Inferred, not seen: the spawn origin (the Ki beam's facing table), the flight speed, the lifetime, the
//! power and scale of the hit, and the free Ki (Ki stayed 300 through the charge and spawn in the run).
//! The effect's update was not seen running per frame, so the flight is a model.

use crate::combat::{HitBox, HitDescriptor, HitRoute};
use crate::ki_beam::{BeamPiece, piece};

/// The entry state function of technique 10 (`0x0801A0D0`, bit 0 stripped).
pub const FINAL_FLASH_ACTION: u32 = 0x0801_A0D0;
/// The charge length: the spawn happens when the counter reaches this (`0x18`, confirmed).
pub const CHARGE_FRAMES: u16 = 0x18;
/// Half-size of the broadcast box around the ball (`0x0C`, confirmed in the update code).
pub const BOX_HALF: i32 = 0xC;
/// Growth per frame of the ball's counter, and the counter's limit (`0x20` per frame up to `0x100`,
/// confirmed in the update code; the draw of the growth is open).
pub const GROW_STEP: u32 = 0x20;
pub const GROW_LIMIT: u32 = 0x100;
/// The base power of the hit (inferred: the same as the other techniques' descriptors).
pub const POWER: u32 = 0x400;
/// The scale of the hit (inferred).
pub const SCALE: u32 = 41;
/// Flight speed in pixels a frame (inferred).
pub const SPEED: i32 = 3;
/// Frames the ball lives without a hit (inferred).
pub const LIFETIME: u16 = 0x90;
/// Facing order down, up, left, right, as the Ki beam's velocity table.
pub const VELOCITY: [(i32, i32); 4] = [(0, 1), (0, -1), (-1, 0), (1, 0)];
/// The spawn offset of the charge per facing (the Ki beam's origin table, inferred for this charge).
pub const ORIGIN: [(i32, i32); 4] = [(8, 16), (8, -16), (-16, -6), (32, -6)];

/// The ball's pieces by kind `k` and facing: piece A and piece B (`assets/sprites/final_flash`, extracted by
/// `tools/extract_final_flash.py` from the table at `0x0876174C`). The offset is the negated box, so the piece's
/// top-left is the ball's centre minus the box's left and top (the render at `0x080372A4`). Only kinds 0 to 2
/// hold pointers in the ROM.
pub const FINAL_FLASH_PIECES: [[[BeamPiece; 2]; 4]; 3] = [
    [
        [
            BeamPiece {
                frame: piece(0x0875_FB2C, "frames/0875fb2c.png", 16, 16, false, true),
                offset: (-8, 0),
            },
            BeamPiece {
                frame: piece(0x0875_FC2C, "frames/0875fc2c.png", 16, 32, false, false),
                offset: (-8, 0),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0875_FB2C, "frames/0875fb2c.png", 16, 16, false, false),
                offset: (-8, -16),
            },
            BeamPiece {
                frame: piece(0x0875_FC2C, "frames/0875fc2c.png", 16, 32, false, false),
                offset: (-8, -32),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0875_F82C, "frames/0875f82c.png", 16, 16, true, false),
                offset: (-16, -8),
            },
            BeamPiece {
                frame: piece(0x0875_F92C, "frames/0875f92c.png", 32, 16, false, false),
                offset: (-32, -8),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0875_F82C, "frames/0875f82c.png", 16, 16, false, false),
                offset: (0, -8),
            },
            BeamPiece {
                frame: piece(0x0875_F92C, "frames/0875f92c.png", 32, 16, false, false),
                offset: (0, -8),
            },
        ],
    ],
    [
        [
            BeamPiece {
                frame: piece(0x0876_048C, "frames/0876048c.png", 32, 16, false, true),
                offset: (-16, 0),
            },
            BeamPiece {
                frame: piece(0x0876_068C, "frames/0876068c.png", 32, 32, false, false),
                offset: (-16, 0),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0876_048C, "frames/0876048c.png", 32, 16, false, false),
                offset: (-16, -16),
            },
            BeamPiece {
                frame: piece(0x0876_068C, "frames/0876068c.png", 32, 32, false, false),
                offset: (-16, -32),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0875_FE8C, "frames/0875fe8c.png", 16, 32, true, false),
                offset: (-16, -16),
            },
            BeamPiece {
                frame: piece(0x0876_008C, "frames/0876008c.png", 32, 32, false, false),
                offset: (-32, -16),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0875_FE8C, "frames/0875fe8c.png", 16, 32, false, false),
                offset: (0, -16),
            },
            BeamPiece {
                frame: piece(0x0876_008C, "frames/0876008c.png", 32, 32, false, false),
                offset: (0, -16),
            },
        ],
    ],
    [
        [
            BeamPiece {
                frame: piece(0x0876_10EC, "frames/087610ec.png", 32, 16, false, true),
                offset: (-16, 0),
            },
            BeamPiece {
                frame: piece(0x0876_12EC, "frames/087612ec.png", 32, 32, false, false),
                offset: (-16, 0),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0876_10EC, "frames/087610ec.png", 32, 16, false, false),
                offset: (-16, -16),
            },
            BeamPiece {
                frame: piece(0x0876_12EC, "frames/087612ec.png", 32, 32, false, false),
                offset: (-16, -32),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0876_0AEC, "frames/08760aec.png", 16, 32, true, false),
                offset: (-16, -16),
            },
            BeamPiece {
                frame: piece(0x0876_0CEC, "frames/08760cec.png", 32, 32, false, false),
                offset: (-32, -16),
            },
        ],
        [
            BeamPiece {
                frame: piece(0x0876_0AEC, "frames/08760aec.png", 16, 32, false, false),
                offset: (0, -16),
            },
            BeamPiece {
                frame: piece(0x0876_0CEC, "frames/08760cec.png", 32, 32, false, false),
                offset: (0, -16),
            },
        ],
    ],
];

/// The hit descriptor of the ball: the Secondary route, the crit roll not skipped.
pub fn final_flash_hit() -> HitDescriptor {
    HitDescriptor {
        class: 0,
        route: HitRoute::Secondary,
        skip_crit: false,
        power: POWER,
        scale: SCALE,
    }
}

/// What one charge frame did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeStep {
    /// Still charging.
    Charging,
    /// B was not held at the spawn frame, or the facing was invalid: the charge ends with no ball.
    Cancelled,
    /// The spawn frame with B held: the ball starts.
    Fire(FinalFlashBall),
}

/// The charge of technique 10 (the state at `0x0801B4ED`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FinalFlashCharge {
    frame: u16,
    facing: u8,
    kind: u8,
    origin: (i32, i32),
}

impl FinalFlashCharge {
    /// A charge at `origin_px` (whole pixels) facing `facing` for the record's kind `kind` (`k`). `None` when
    /// the facing is above 3.
    pub fn start(origin_px: (i32, i32), facing: u8, kind: u8) -> Option<Self> {
        if usize::from(facing) >= VELOCITY.len() {
            return None;
        }
        Some(Self {
            frame: 0,
            facing,
            kind,
            origin: origin_px,
        })
    }

    /// The charge counter (`+0x12`).
    pub fn frame(&self) -> u16 {
        self.frame
    }

    /// Advances one frame. Releasing B at any frame ends the charge (the tap run ended at the release, frame
    /// 2152, before the spawn; **confirmed**). The spawn needs B still held at counter 0x18.
    pub fn step(&mut self, b_held: bool) -> ChargeStep {
        self.frame = self.frame.saturating_add(1);
        if !b_held || self.frame > CHARGE_FRAMES {
            return ChargeStep::Cancelled;
        }
        if self.frame < CHARGE_FRAMES {
            return ChargeStep::Charging;
        }
        let (dx, dy) = ORIGIN[usize::from(self.facing)];
        let start = (self.origin.0 + dx, self.origin.1 + dy);
        match FinalFlashBall::spawn(start, self.facing, self.kind) {
            Some(ball) => ChargeStep::Fire(ball),
            None => ChargeStep::Cancelled,
        }
    }
}

/// The pieces of the ball for kind `kind` and `facing` (piece A, then piece B), or `None` when the kind has no
/// art in the ROM or the facing is above 3.
pub fn pieces(kind: u8, facing: u8) -> Option<&'static [BeamPiece; 2]> {
    FINAL_FLASH_PIECES
        .get(usize::from(kind))?
        .get(usize::from(facing))
}

/// The ball the charge releases: it grows for a few frames, then flies along its facing and ends on a hit
/// or at the lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FinalFlashBall {
    pos: (i32, i32),
    facing: u8,
    kind: u8,
    grow: u32,
    life: u16,
}

impl FinalFlashBall {
    /// A ball at `origin_px` flying in `facing`, drawn with the pieces of kind `kind`. `None` when the facing
    /// is above 3.
    pub fn spawn(origin_px: (i32, i32), facing: u8, kind: u8) -> Option<Self> {
        if usize::from(facing) >= VELOCITY.len() {
            return None;
        }
        Some(Self {
            pos: origin_px,
            facing,
            kind,
            grow: 0,
            life: 0,
        })
    }

    /// The record's kind `k` the ball was spawned with (selects its pieces, see [`pieces`]).
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The centre in whole pixels.
    pub fn pixel_pos(&self) -> (i32, i32) {
        self.pos
    }

    /// The facing index.
    pub fn facing(&self) -> u8 {
        self.facing
    }

    /// The growth counter (`0` at spawn, `GROW_LIMIT` once grown).
    pub fn grow(&self) -> u32 {
        self.grow
    }

    /// The broadcast box of this frame: `BOX_HALF` either side of the centre.
    pub fn hit_box(&self) -> HitBox {
        HitBox {
            x0: self.pos.0 - BOX_HALF,
            y0: self.pos.1 - BOX_HALF,
            x1: self.pos.0 + BOX_HALF,
            y1: self.pos.1 + BOX_HALF,
        }
    }

    /// Advances one frame: the growth, the move, then the broadcast of the box. `strike` applies the box with
    /// [`final_flash_hit`] and returns whether anything was hit. Returns `true` when the ball ends (a hit or
    /// the lifetime).
    pub fn step(&mut self, mut strike: impl FnMut(HitBox, HitDescriptor) -> bool) -> bool {
        self.life = self.life.saturating_add(1);
        if self.grow < GROW_LIMIT {
            self.grow = (self.grow + GROW_STEP).min(GROW_LIMIT);
        }
        let (dx, dy) = VELOCITY[usize::from(self.facing)];
        self.pos = (self.pos.0 + dx * SPEED, self.pos.1 + dy * SPEED);
        let hit = strike(self.hit_box(), final_flash_hit());
        hit || self.life >= LIFETIME
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_releases_on_the_spawn_frame_with_b_held() {
        let mut charge = FinalFlashCharge::start((100, 100), 3, 0).expect("facing 3");
        for _ in 0..(CHARGE_FRAMES - 1) {
            assert_eq!(charge.step(true), ChargeStep::Charging);
        }
        match charge.step(true) {
            ChargeStep::Fire(ball) => {
                assert_eq!(ball.facing(), 3);
                assert_eq!(ball.pixel_pos(), (100 + 32, 100 - 6));
            }
            other => panic!("expected a ball, got {other:?}"),
        }
    }

    #[test]
    fn releasing_b_before_the_spawn_cancels_the_charge() {
        let mut charge = FinalFlashCharge::start((0, 0), 0, 0).expect("facing 0");
        for _ in 0..5 {
            charge.step(true);
        }
        assert_eq!(charge.step(false), ChargeStep::Cancelled);
    }

    #[test]
    fn a_released_b_at_the_spawn_frame_cancels_the_ball() {
        let mut charge = FinalFlashCharge::start((0, 0), 1, 0).expect("facing 1");
        for _ in 0..(CHARGE_FRAMES - 1) {
            charge.step(true);
        }
        assert_eq!(charge.step(false), ChargeStep::Cancelled);
    }

    #[test]
    fn an_invalid_facing_starts_nothing() {
        assert_eq!(FinalFlashCharge::start((0, 0), 4, 0), None);
        assert_eq!(FinalFlashBall::spawn((0, 0), 9, 0), None);
    }

    #[test]
    fn the_ball_grows_then_stops_growing_at_the_limit() {
        let mut ball = FinalFlashBall::spawn((0, 0), 2, 0).expect("facing 2");
        for _ in 0..(GROW_LIMIT / GROW_STEP + 3) {
            ball.step(|_, _| false);
        }
        assert_eq!(ball.grow(), GROW_LIMIT);
    }

    #[test]
    fn the_ball_flies_along_its_facing_and_boxes_its_centre() {
        let mut ball = FinalFlashBall::spawn((50, 50), 3, 0).expect("facing 3");
        let mut boxes = Vec::new();
        let finished = ball.step(|hit, descriptor| {
            boxes.push((hit, descriptor));
            false
        });
        assert!(!finished);
        assert_eq!(ball.pixel_pos(), (50 + SPEED, 50));
        assert_eq!(
            boxes[0].0,
            HitBox {
                x0: 53 - BOX_HALF,
                y0: 50 - BOX_HALF,
                x1: 53 + BOX_HALF,
                y1: 50 + BOX_HALF,
            }
        );
        assert_eq!(boxes[0].1, final_flash_hit());
    }

    #[test]
    fn a_hit_ends_the_ball() {
        let mut ball = FinalFlashBall::spawn((0, 0), 0, 0).expect("facing 0");
        assert!(ball.step(|_, _| true));
    }

    #[test]
    fn the_ball_ends_at_its_lifetime() {
        let mut ball = FinalFlashBall::spawn((0, 0), 0, 0).expect("facing 0");
        let mut finished_at = None;
        for frame in 1..=LIFETIME {
            if ball.step(|_, _| false) {
                finished_at = Some(frame);
                break;
            }
        }
        assert_eq!(finished_at, Some(LIFETIME));
    }

    #[test]
    fn the_pieces_of_kind_zero_match_the_extracted_table() {
        let pair = pieces(0, 3).expect("kind 0 facing 3");
        assert_eq!(pair[0].frame.file, "frames/0875f82c.png");
        assert_eq!((pair[0].frame.width, pair[0].frame.height), (16, 16));
        assert_eq!(pair[0].offset, (0, -8));
        assert_eq!(pair[1].frame.file, "frames/0875f92c.png");
        assert_eq!((pair[1].frame.width, pair[1].frame.height), (32, 16));
        assert_eq!(pair[1].offset, (0, -8));
    }

    #[test]
    fn a_kind_without_art_or_a_bad_facing_has_no_pieces() {
        assert!(pieces(3, 0).is_none());
        assert!(pieces(0, 4).is_none());
    }

    #[test]
    fn the_ball_keeps_the_kind_it_was_spawned_with() {
        let ball = FinalFlashBall::spawn((0, 0), 1, 2).expect("facing 1");
        assert_eq!(ball.kind(), 2);
    }
}
