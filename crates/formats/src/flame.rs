//! Flame Kamehameha (technique 11, entry action `0x0801A12E`): a charge aura, then a stream of flame
//! segments held on B.
//!
//! Pure per-frame logic from the decompiles (`docs/re/player-actions.md`, "Flame Kamehameha"). The
//! **controller** is the state block of `0x0801A12E` (vtable `0x0804E088`): its enter `0x0801B638` makes
//! the charge aura (a sprite object at the player plus [`AURA_OFFSET`]) and sets the segment count to
//! `kind + 3`. Its update `0x0801B6B0` animates the aura for [`CHARGE_FRAMES`] frames. At frame
//! [`CHARGE_FRAMES`] it removes the aura, and with B held it spawns the first segment at the player plus
//! [`FLAME_ORIGIN`]. From the next frame it drains Ki (the same accumulator as the Ki beam, rate
//! [`FLAME_RATE`]) and continues while B is held and Ki lasts. The **segments** (class `0x0802DB6C`,
//! update `0x0802DC1A`) each steer by the D-pad perpendicular to the facing, by up to `(generation + 1)^2`
//! pixels from their anchor, and each broadcasts its box every frame. A segment with segments left to
//! make spawns the next one, [`SPAWN_STEP`] away, at its own frame 8.
//!
//! Confirmed: the entry costs `FLAME_COST[kind]` (the gate), the charge length, the spawn frame, the
//! drain rate and scale, the origin and aura tables, the steering rule and the segment count. Inferred:
//! the order in which the list steps the segments (the new segment is first stepped on the next frame),
//! and that every segment ends with the controller (the leave `0x0801B81A` removes only the first
//! segment, so the children's end is not decoded). The caller supplies the broadcast of each box to the
//! enemies.

use crate::combat::{HitBox, HitDescriptor, HitRoute, PlayerStats, ki_cost};
use crate::player_actions::ProjectileFrame;

/// The entry state function of technique 11 (`0x0801A12E`, bit 0 stripped).
pub const FLAME_ACTION: u32 = 0x0801_A12E;

/// The controller frame at which the aura is removed and the first segment spawns
/// (`uVar2 == 0x18`, `0x0801B6B0`).
pub const CHARGE_FRAMES: u16 = 0x18;

/// The segment's own frame at which it spawns the next segment (`iVar4 == 8`, `0x0802DC1A`).
pub const SPAWN_COUNTER: u32 = 8;

/// The Ki the gate needs for each kind, before the record scale (`0x0871DA98 + 9 + k`, read by the gate
/// `0x0801A108` through `0x080134B8`).
pub const FLAME_COST: [u8; 3] = [15, 44, 145];

/// The drain rate of each kind (words at `0x0871DF9C + 0x7C + 4 * k`). Each frame the accumulator gains
/// `rate * record_scale >> 4`, and Ki loses the whole part of `acc >> 8` (as the Ki beam).
pub const FLAME_RATE: [u32; 3] = [107, 376, 1238];

/// The hit scale of each kind: word `+8` of the kind's 12-byte entry at `0x08756A04` (41, 164, 328).
/// It is the message scale (`M+4`) of the segment's hits.
pub const FLAME_SCALE: [u32; 3] = [41, 164, 328];

/// The base power of a segment's hit (the descriptor word `+4` of `0x086B80E8`).
pub const FLAME_POWER: u32 = 0x400;

/// The first segment's origin from the player's point, by facing (`0x0871DF9C + 0x5C + 8 * facing`).
pub const FLAME_ORIGIN: [(i32, i32); 4] = [(8, 16), (8, -32), (0, -6), (16, -6)];

/// The charge aura's offset from the player's point, by facing (`0x0871DF9C + 0x2C + 12 * facing`).
pub const AURA_OFFSET: [(i32, i32); 4] = [(8, -2), (12, -2), (12, -2), (4, -2)];

/// The offset of the next segment from its parent, by facing (`0x08757284 + 8 + 8 * facing`, the same
/// pairs for the position and the anchor).
pub const SPAWN_STEP: [(i32, i32); 4] = [(0, 16), (0, -16), (-16, 0), (16, 0)];

/// The segment frame boxes, `[facing][animation]`, as `(left, top, width, height)` (the box bytes 0..3
/// of the frame entries at `0x087568B4 + 0x54 * facing + 12 * animation`; `tools/extract_flame.py`).
/// A segment's hit box is `(x - left, y - top)` to `+ (width, height)` at its position in whole pixels.
pub const FLAME_BOXES: [[(i32, i32, i32, i32); 7]; 4] = [
    [
        (4, 8, 8, 8),
        (8, 16, 16, 16),
        (8, 16, 16, 16),
        (8, 16, 16, 16),
        (16, 32, 32, 32),
        (16, 32, 32, 32),
        (16, 32, 32, 32),
    ],
    [
        (4, 0, 8, 8),
        (8, 0, 16, 16),
        (8, 0, 16, 16),
        (8, 0, 16, 16),
        (16, 0, 32, 32),
        (16, 0, 32, 32),
        (16, 0, 32, 32),
    ],
    [
        (8, 4, 8, 8),
        (16, 8, 16, 16),
        (16, 8, 16, 16),
        (16, 8, 16, 16),
        (24, 16, 32, 32),
        (24, 16, 32, 32),
        (24, 16, 32, 32),
    ],
    [
        (0, 4, 8, 8),
        (0, 8, 16, 16),
        (0, 8, 16, 16),
        (0, 8, 16, 16),
        (8, 16, 32, 32),
        (8, 16, 32, 32),
        (8, 16, 32, 32),
    ],
];

/// The aura's frames (`frame >> 3`, `assets/sprites/flame`).
pub const FLAME_AURA_FRAMES: [ProjectileFrame; 3] = [
    ProjectileFrame {
        pixels_address: 0x08720f24,
        file: "frames/08720f24.png",
        width: 8,
        height: 8,
        hflip: false,
        vflip: false,
    },
    ProjectileFrame {
        pixels_address: 0x08720f64,
        file: "frames/08720f64.png",
        width: 16,
        height: 16,
        hflip: false,
        vflip: false,
    },
    ProjectileFrame {
        pixels_address: 0x08721064,
        file: "frames/08721064.png",
        width: 16,
        height: 16,
        hflip: false,
        vflip: false,
    },
];

/// The segment frames, `[facing][animation]` (`assets/sprites/flame`).
pub const FLAME_FRAMES: [[ProjectileFrame; 7]; 4] = [
    [
        ProjectileFrame {
            pixels_address: 0x08755074,
            file: "frames/08755074.png",
            width: 8,
            height: 8,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x08754d34,
            file: "frames/08754d34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x08754e34,
            file: "frames/08754e34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x08754f34,
            file: "frames/08754f34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x08755cb4,
            file: "frames/08755cb4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x087560b4,
            file: "frames/087560b4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x087564b4,
            file: "frames/087564b4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: true,
        },
    ],
    [
        ProjectileFrame {
            pixels_address: 0x08755074,
            file: "frames/08755074.png",
            width: 8,
            height: 8,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754d34,
            file: "frames/08754d34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754e34,
            file: "frames/08754e34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754f34,
            file: "frames/08754f34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08755cb4,
            file: "frames/08755cb4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087560b4,
            file: "frames/087560b4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087564b4,
            file: "frames/087564b4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: false,
        },
    ],
    [
        ProjectileFrame {
            pixels_address: 0x08755034,
            file: "frames/08755034.png",
            width: 8,
            height: 8,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754a34,
            file: "frames/08754a34.png",
            width: 16,
            height: 16,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754b34,
            file: "frames/08754b34.png",
            width: 16,
            height: 16,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754c34,
            file: "frames/08754c34.png",
            width: 16,
            height: 16,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087550b4,
            file: "frames/087550b4.png",
            width: 32,
            height: 32,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087554b4,
            file: "frames/087554b4.png",
            width: 32,
            height: 32,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087558b4,
            file: "frames/087558b4.png",
            width: 32,
            height: 32,
            hflip: true,
            vflip: false,
        },
    ],
    [
        ProjectileFrame {
            pixels_address: 0x08755034,
            file: "frames/08755034.png",
            width: 8,
            height: 8,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754a34,
            file: "frames/08754a34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754b34,
            file: "frames/08754b34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x08754c34,
            file: "frames/08754c34.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087550b4,
            file: "frames/087550b4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087554b4,
            file: "frames/087554b4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x087558b4,
            file: "frames/087558b4.png",
            width: 32,
            height: 32,
            hflip: false,
            vflip: false,
        },
    ],
];

/// The aura frames' boxes, as `(left, top)` (the aura object's offset of its sprite from its point).
pub const FLAME_AURA_OFFSETS: [(i32, i32); 3] = [(4, 4), (8, 8), (8, 8)];

/// The aura's frame index for controller frame `frame` (`frame >> 3`, `0x0801B6B0`).
pub fn aura_frame(frame: u16) -> usize {
    usize::from(frame >> 3).min(2)
}

/// The D-pad as the segments read it from the held word (bits 4 to 7: Right, Left, Up, Down).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Steer {
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
}

/// The hit descriptor of a segment's box of kind `kind`: the Secondary route, the crit roll not skipped,
/// base power [`FLAME_POWER`] and the kind's scale. `None` for an unknown kind.
pub fn flame_hit(kind: u8) -> Option<HitDescriptor> {
    let scale = *FLAME_SCALE.get(usize::from(kind))?;
    Some(HitDescriptor {
        class: 0,
        route: HitRoute::Secondary,
        skip_crit: false,
        power: FLAME_POWER,
        scale,
    })
}

/// The Ki the gate needs for kind `kind` at record scale `cost_scale`.
pub fn gate_cost(kind: u8, cost_scale: u8) -> Option<u32> {
    let base = *FLAME_COST.get(usize::from(kind))?;
    Some(ki_cost(u32::from(base), cost_scale))
}

/// The phase of the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlamePhase {
    /// The aura is charging (frames below [`CHARGE_FRAMES`]).
    Charging,
    /// The stream is out: it drains Ki and its segments live while B is held.
    Streaming,
    /// Left: no stream (released before the spawn frame, or ended). Every later step returns nothing.
    Done,
}

/// What one step of the flame tells the caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlameStep {
    /// Whole Ki taken this frame.
    pub drained: u16,
    /// Whether a target was hit by one of this frame's boxes.
    pub hit: bool,
    /// Whether the controller ended on this step.
    pub finished: bool,
}

/// One flame segment (`0x0802DB6C`): its position and anchor, its generation and the segments it may
/// still spawn, and its box for the hit broadcast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlameSegment {
    /// Position in 8.8 fixed point (`+0x20`, `+0x24`).
    x: i32,
    y: i32,
    /// The anchor the steering keeps the segment within, in whole pixels (`+0x58`, `+0x5C`).
    anchor: (i32, i32),
    /// The generation (`+0x44`): 0 for the first segment, one more for each child.
    generation: u32,
    /// The segments still to spawn (`+0x48`).
    remaining: u32,
    /// The segment's frame counter (`+0x40`).
    counter: u32,
    /// The animation index (`+0x4C`), 0..=6.
    animation: usize,
    facing: u8,
    /// The box broadcast next step (`+0x28`..`+0x34`).
    box_now: HitBox,
}

impl FlameSegment {
    fn new(
        position: (i32, i32),
        anchor: (i32, i32),
        facing: u8,
        generation: u32,
        remaining: u32,
    ) -> Self {
        let mut segment = Self {
            x: position.0 << 8,
            y: position.1 << 8,
            anchor,
            generation,
            remaining,
            counter: 0,
            animation: 0,
            facing,
            box_now: HitBox {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            },
        };
        segment.box_now = segment.box_at(0);
        segment
    }

    /// The position in whole pixels.
    pub fn position(&self) -> (i32, i32) {
        (self.x >> 8, self.y >> 8)
    }

    /// The animation index for the drawn frame.
    pub fn animation(&self) -> usize {
        self.animation
    }

    /// The facing 0..=3.
    pub fn facing(&self) -> u8 {
        self.facing
    }

    /// The hit box as it is broadcast next (`FUN_08019B4E`).
    pub fn hit_box(&self) -> HitBox {
        self.box_now
    }

    /// The box for the position and animation `animation`: `(x - left, y - top)` to `+ (width, height)`.
    fn box_at(&self, animation: usize) -> HitBox {
        let (left, top, width, height) = FLAME_BOXES[usize::from(self.facing)][animation];
        let (px, py) = self.position();
        let x0 = px - left;
        let y0 = py - top;
        HitBox {
            x0,
            y0,
            x1: x0 + width,
            y1: y0 + height,
        }
    }

    /// The steering of one frame (`0x0802DC1A`): facings 0 and 1 move in x with Left and Right, facings 2
    /// and 3 move in y with Up and Down, by `(generation + 1)^2 / 2` pixels, and stay within
    /// `(generation + 1)^2` pixels of the anchor.
    fn steer(&mut self, steer: Steer) {
        let generation = i32::try_from(self.generation).unwrap_or(i32::MAX);
        let reach = generation
            .saturating_add(1)
            .saturating_mul(generation.saturating_add(1));
        let step = reach.saturating_mul(0x100) >> 1;
        if self.facing < 2 {
            if steer.left {
                self.x -= step;
                if reach < (self.anchor.0 * 0x100 - self.x) >> 8 {
                    self.x = (self.anchor.0 - reach) * 0x100;
                }
            } else if steer.right {
                self.x += step;
                if reach < (self.x - self.anchor.0 * 0x100) >> 8 {
                    self.x = (self.anchor.0 + reach) * 0x100;
                }
            }
        } else if steer.up {
            self.y -= step;
            if reach < (self.anchor.1 * 0x100 - self.y) >> 8 {
                self.y = (self.anchor.1 - reach) * 0x100;
            }
        } else if steer.down {
            self.y += step;
            if reach < (self.y - self.anchor.1 * 0x100) >> 8 {
                self.y = (self.anchor.1 + reach) * 0x100;
            }
        }
    }

    /// Advances the frame counter and the animation (`0x0802DC1A`, the part before the steering). Returns
    /// the child to spawn at frame [`SPAWN_COUNTER`] when the segment has segments left.
    fn animate(&mut self) -> Option<FlameSegment> {
        self.counter = self.counter.saturating_add(1);
        let quarter = self.counter >> 2;
        let mut spawn = None;
        if self.remaining == 0 {
            if quarter > 6 {
                let mut anim = (quarter & 3) + 4;
                if anim == 7 {
                    anim = 5;
                }
                self.animation = usize::try_from(anim).unwrap_or(0);
            } else {
                self.animation = usize::try_from(quarter).unwrap_or(0);
            }
        } else {
            if self.counter == SPAWN_COUNTER {
                let (dx, dy) = SPAWN_STEP[usize::from(self.facing)];
                let (px, py) = self.position();
                spawn = Some(FlameSegment::new(
                    (px + dx, py + dy),
                    (self.anchor.0 + dx, self.anchor.1 + dy),
                    self.facing,
                    self.generation + 1,
                    self.remaining - 1,
                ));
            }
            let mut anim = quarter;
            if anim > 3 {
                anim &= 3;
                if anim == 0 {
                    anim = 2;
                }
            }
            self.animation = usize::try_from(anim).unwrap_or(0);
        }
        spawn
    }
}

/// One Flame Kamehameha: the controller and its segments (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlameKamehameha {
    kind: u8,
    facing: u8,
    /// The controller's frame counter (`+0x12`), counted from the entry.
    frame: u16,
    phase: FlamePhase,
    /// The drain accumulator's low byte (`+0x18`, kept as `acc & 0xFF`).
    accumulator: u32,
    /// The player's point at the entry, for the aura (`+0x0C` object) and the first segment's origin.
    player_px: (i32, i32),
    /// The segments in spawn order: the first, then its children.
    segments: Vec<FlameSegment>,
}

impl FlameKamehameha {
    /// Starts technique 11 for kind `kind` (the record byte `k`) from the player's point `player_px` and
    /// facing `facing`. Pays nothing; `None` when the kind or facing is unknown or Ki is below the gate's
    /// cost.
    pub fn start(
        stats: &PlayerStats,
        kind: u8,
        facing: u8,
        player_px: (i32, i32),
        cost_scale: u8,
    ) -> Option<Self> {
        if usize::from(facing) >= FLAME_ORIGIN.len() {
            return None;
        }
        let cost = gate_cost(kind, cost_scale)?;
        if u32::from(stats.ki) < cost {
            return None;
        }
        Some(Self {
            kind,
            facing,
            frame: 0,
            phase: FlamePhase::Charging,
            accumulator: 0,
            player_px,
            segments: Vec::new(),
        })
    }

    /// The phase.
    pub fn phase(&self) -> FlamePhase {
        self.phase
    }

    /// The facing 0..=3.
    pub fn facing(&self) -> u8 {
        self.facing
    }

    /// The controller's frame counter.
    pub fn frame(&self) -> u16 {
        self.frame
    }

    /// The charge aura while it is shown: its position in whole pixels and its frame index.
    pub fn aura(&self) -> Option<((i32, i32), usize)> {
        if self.phase != FlamePhase::Charging || self.frame >= CHARGE_FRAMES {
            return None;
        }
        let (dx, dy) = AURA_OFFSET[usize::from(self.facing)];
        Some((
            (self.player_px.0 + dx, self.player_px.1 + dy),
            aura_frame(self.frame),
        ))
    }

    /// The live segments, in spawn order.
    pub fn segments(&self) -> &[FlameSegment] {
        &self.segments
    }

    /// The segment count the controller spawns (`kind + 3` less the first, the `+0x04` count of the enter).
    pub fn segment_count(&self) -> u32 {
        u32::from(self.kind) + 2
    }

    /// Advances one frame.
    ///
    /// `b_held` is whether B is held, `steer` the D-pad, `record_scale` the record's drain scale (`+0x56`,
    /// 0x10 = 1.0). `strike` applies one segment box to the targets with the descriptor of [`flame_hit`]
    /// and returns whether any target was hit.
    pub fn step(
        &mut self,
        stats: &mut PlayerStats,
        b_held: bool,
        steer: Steer,
        record_scale: u8,
        mut strike: impl FnMut(HitBox, HitDescriptor) -> bool,
    ) -> FlameStep {
        let mut out = FlameStep::default();
        match self.phase {
            FlamePhase::Done => {}
            FlamePhase::Charging => {
                self.frame = self.frame.saturating_add(1);
                if self.frame < CHARGE_FRAMES {
                    return out;
                }
                if !b_held {
                    self.phase = FlamePhase::Done;
                    out.finished = true;
                    return out;
                }
                self.spawn_first();
                self.phase = FlamePhase::Streaming;
            }
            FlamePhase::Streaming => {
                self.frame = self.frame.saturating_add(1);
                out.drained = self.drain(stats, record_scale);
                if stats.ki == 0 || !b_held {
                    self.phase = FlamePhase::Done;
                    self.segments.clear();
                    out.finished = true;
                    return out;
                }
                out.hit = self.step_segments(steer, &mut strike);
            }
        }
        out
    }

    /// Makes the first segment at the player's point plus the origin of the facing (`0x0801B6B0` at the
    /// spawn frame). It has `kind + 2` segments to spawn.
    fn spawn_first(&mut self) {
        let (dx, dy) = FLAME_ORIGIN[usize::from(self.facing)];
        let position = (self.player_px.0 + dx, self.player_px.1 + dy);
        self.segments.push(FlameSegment::new(
            position,
            position,
            self.facing,
            0,
            self.segment_count(),
        ));
    }

    /// The drain of one frame (`0x0801B6B0` with `0x08013504`): the accumulator gains
    /// `rate * scale >> 4`, Ki loses the whole part of `acc >> 8`, and the low byte is kept.
    fn drain(&mut self, stats: &mut PlayerStats, record_scale: u8) -> u16 {
        let rate = FLAME_RATE.get(usize::from(self.kind)).copied().unwrap_or(0);
        let gain = rate.wrapping_mul(u32::from(record_scale)) >> 4;
        let total = self.accumulator.wrapping_add(gain);
        self.accumulator = total & 0xFF;
        let whole = u16::try_from(total >> 8).unwrap_or(u16::MAX);
        let taken = whole.min(stats.ki);
        stats.ki -= taken;
        taken
    }

    /// One frame of every live segment, in spawn order. A segment spawns its child at its frame 8, and the
    /// child is first stepped on the next frame. The segment steers, then broadcasts the box it had at the
    /// end of its last step, then takes the new box.
    fn step_segments(
        &mut self,
        steer: Steer,
        strike: &mut impl FnMut(HitBox, HitDescriptor) -> bool,
    ) -> bool {
        let Some(descriptor) = flame_hit(self.kind) else {
            return false;
        };
        let mut hit = false;
        let live = self.segments.len();
        let mut children = Vec::new();
        for index in 0..live {
            let Some(segment) = self.segments.get_mut(index) else {
                continue;
            };
            if let Some(child) = segment.animate() {
                children.push(child);
            }
            segment.steer(steer);
            if strike(segment.box_now, descriptor) {
                hit = true;
            }
            segment.box_now = segment.box_at(segment.animation);
        }
        self.segments.extend(children);
        hit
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
            max_ki: 90,
            exp: 0,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        }
    }

    fn no_strike(_: HitBox, _: HitDescriptor) -> bool {
        false
    }

    fn charge(kind: u8, facing: u8, ki: u16) -> (FlameKamehameha, PlayerStats) {
        let player = stats(ki);
        let flame =
            FlameKamehameha::start(&player, kind, facing, (100, 100), 0x10).expect("affordable");
        (flame, player)
    }

    #[test]
    fn the_entry_costs_the_gate_and_pays_nothing() {
        let (_, player) = charge(0, 3, 90);
        assert_eq!(player.ki, 90, "the gate pays nothing");
        assert!(FlameKamehameha::start(&stats(14), 0, 3, (0, 0), 0x10).is_none());
        assert!(FlameKamehameha::start(&stats(15), 0, 3, (0, 0), 0x10).is_some());
        assert!(FlameKamehameha::start(&stats(144), 2, 3, (0, 0), 0x10).is_none());
        assert!(FlameKamehameha::start(&stats(145), 2, 3, (0, 0), 0x10).is_some());
        assert!(FlameKamehameha::start(&stats(90), 0, 4, (0, 0), 0x10).is_none());
        assert!(FlameKamehameha::start(&stats(90), 3, 0, (0, 0), 0x10).is_none());
    }

    #[test]
    fn the_gate_cost_is_scaled_by_the_record() {
        assert_eq!(gate_cost(0, 0x10), Some(15));
        assert_eq!(gate_cost(1, 0x20), Some(88));
        assert_eq!(gate_cost(3, 0x10), None);
    }

    #[test]
    fn the_aura_shows_for_the_charge_with_frame_over_eight() {
        let (mut flame, mut player) = charge(0, 3, 90);
        let mut frames = Vec::new();
        for _ in 0..CHARGE_FRAMES - 1 {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
            frames.push(flame.aura().map(|(_, index)| index));
        }
        assert_eq!(frames[0], Some(0), "frame 1");
        assert_eq!(frames[6], Some(0), "frame 7 is still index 0");
        assert_eq!(frames[7], Some(1), "frame 8 is index 1 (frame >> 3)");
        assert_eq!(frames[14], Some(1), "frame 15");
        assert!(
            flame.segments().is_empty(),
            "nothing spawns before the spawn frame"
        );
        assert_eq!(player.ki, 90, "no Ki while charging");
    }

    #[test]
    fn released_before_the_spawn_frame_ends_without_a_stream() {
        let (mut flame, mut player) = charge(0, 3, 90);
        for _ in 0..5 {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        let early = flame.step(&mut player, false, Steer::default(), 0x10, no_strike);
        assert!(
            !early.finished,
            "release below the spawn frame does not end the charge"
        );
        for _ in 6..CHARGE_FRAMES - 1 {
            flame.step(&mut player, false, Steer::default(), 0x10, no_strike);
        }
        let end = flame.step(&mut player, false, Steer::default(), 0x10, no_strike);
        assert!(end.finished, "at the spawn frame without B it ends");
        assert_eq!(flame.phase(), FlamePhase::Done);
        assert!(flame.aura().is_none());
        assert!(flame.segments().is_empty());
    }

    #[test]
    fn the_spawn_frame_makes_the_first_segment_without_draining() {
        let (mut flame, mut player) = charge(0, 3, 90);
        for _ in 0..CHARGE_FRAMES {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        assert_eq!(flame.phase(), FlamePhase::Streaming);
        assert_eq!(flame.segments().len(), 1);
        let first = flame.segments()[0];
        assert_eq!(first.position(), (100 + 16, 100 - 6), "facing 3 origin");
        assert_eq!(player.ki, 90, "the spawn frame does not drain");
    }

    #[test]
    fn the_drain_is_the_accumulator_of_the_rate() {
        let (mut flame, mut player) = charge(0, 3, 200);
        for _ in 0..CHARGE_FRAMES {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        let mut taken = 0_u16;
        for _ in 0..256 {
            taken += flame
                .step(&mut player, true, Steer::default(), 0x10, no_strike)
                .drained;
        }
        assert_eq!(
            taken, 107,
            "107 Ki per 256 frames at rate 107 and scale 1.0"
        );
        assert_eq!(player.ki, 200 - 107);
    }

    #[test]
    fn b_released_while_streaming_ends_and_clears_the_segments() {
        let (mut flame, mut player) = charge(0, 3, 90);
        for _ in 0..=CHARGE_FRAMES {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        let end = flame.step(&mut player, false, Steer::default(), 0x10, no_strike);
        assert!(end.finished);
        assert!(flame.segments().is_empty());
    }

    #[test]
    fn the_stream_runs_out_with_ki() {
        let (mut flame, mut player) = charge(0, 3, 90);
        for _ in 0..CHARGE_FRAMES {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        player.ki = 0;
        let end = flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        assert!(end.finished);
        assert_eq!(flame.phase(), FlamePhase::Done);
    }

    #[test]
    fn each_segment_spawns_its_child_at_its_frame_eight() {
        let (mut flame, mut player) = charge(0, 3, 90);
        for _ in 0..CHARGE_FRAMES {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        for _ in 0..SPAWN_COUNTER {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        assert_eq!(
            flame.segments().len(),
            2,
            "the first segment spawned its child"
        );
        let child = flame.segments()[1];
        assert_eq!(child.generation, 1);
        assert_eq!(child.remaining, 1, "kind 0 has three segments in all");
        assert_eq!(child.position(), (132, 94), "one SPAWN_STEP for facing 3");
        assert_eq!(child.animation(), 0, "its first frame");
        for _ in 0..SPAWN_COUNTER {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        assert_eq!(
            flame.segments().len(),
            3,
            "the child spawned the last segment"
        );
        assert_eq!(
            flame.segments()[2].remaining,
            0,
            "the last segment spawns nothing"
        );
    }

    #[test]
    fn the_segment_animation_grows_then_cycles_as_the_spawner_and_the_last_segment() {
        let mut last = FlameSegment::new((0, 0), (0, 0), 3, 2, 0);
        let mut seen = Vec::new();
        for _ in 0..40 {
            last.animate();
            seen.push(last.animation());
        }
        assert_eq!(seen[2], 0, "counters 1 to 3 are index 0");
        assert_eq!(seen[3], 1, "counter 4 is the first quarter");
        assert_eq!(seen[15], 4, "counter 16 is quarter 4");
        assert_eq!(seen[27], 5, "counter 28 is quarter 7, read as 5");
        assert_eq!(seen[31], 4, "counter 32 is quarter 8, read as 4");
        assert!(seen.iter().all(|index| *index <= 6));
    }

    #[test]
    fn a_spawner_keeps_its_animation_in_the_middle_frames() {
        let mut spawner = FlameSegment::new((0, 0), (0, 0), 3, 0, 2);
        let mut seen = Vec::new();
        for _ in 0..40 {
            spawner.animate();
            seen.push(spawner.animation());
        }
        assert_eq!(
            seen[15], 2,
            "counter 16 is quarter 4, masked to 0 and read as 2"
        );
        assert_eq!(seen[16], 2, "counter 17 is still quarter 4");
        assert!(seen[16..].iter().all(|index| (1..=3).contains(index)));
    }

    #[test]
    fn steering_moves_the_horizontal_facings_by_the_generation_reach() {
        let mut segment = FlameSegment::new((100, 100), (100, 100), 0, 0, 0);
        segment.steer(Steer {
            left: true,
            ..Steer::default()
        });
        assert_eq!(
            segment.position(),
            (99, 100),
            "one half pixel for generation 0 (rounds down)"
        );
        for _ in 0..10 {
            segment.steer(Steer {
                right: true,
                ..Steer::default()
            });
        }
        assert_eq!(
            segment.position(),
            (101, 100),
            "held at the anchor plus the reach of one"
        );
    }

    #[test]
    fn steering_moves_the_vertical_facings_with_up_and_down() {
        let mut segment = FlameSegment::new((100, 100), (100, 100), 2, 1, 0);
        segment.steer(Steer {
            down: true,
            ..Steer::default()
        });
        assert_eq!(segment.position(), (100, 102), "reach 4, step 2");
        for _ in 0..10 {
            segment.steer(Steer {
                down: true,
                ..Steer::default()
            });
        }
        assert_eq!(
            segment.position(),
            (100, 104),
            "clamped to the anchor plus the reach"
        );
        segment.steer(Steer {
            up: true,
            ..Steer::default()
        });
        assert_eq!(
            segment.position().1,
            102,
            "up is a step of two from the clamp"
        );
    }

    #[test]
    fn a_segment_box_is_its_position_less_the_frame_offset() {
        let segment = FlameSegment::new((100, 100), (100, 100), 0, 0, 0);
        assert_eq!(
            segment.hit_box(),
            HitBox {
                x0: 96,
                y0: 92,
                x1: 104,
                y1: 100,
            },
            "facing 0 frame 0 is (4, 8, 8, 8)"
        );
    }

    #[test]
    fn the_hit_descriptor_is_the_secondary_route_with_the_kind_scale() {
        assert_eq!(
            flame_hit(0),
            Some(HitDescriptor {
                class: 0,
                route: HitRoute::Secondary,
                skip_crit: false,
                power: FLAME_POWER,
                scale: 41,
            })
        );
        assert_eq!(flame_hit(2).map(|hit| hit.scale), Some(328));
        assert_eq!(flame_hit(3), None);
    }

    #[test]
    fn a_hit_on_a_box_is_reported_and_the_stream_strikes_each_frame() {
        let (mut flame, mut player) = charge(0, 3, 90);
        for _ in 0..CHARGE_FRAMES {
            flame.step(&mut player, true, Steer::default(), 0x10, no_strike);
        }
        let mut calls = 0_u32;
        let step = flame.step(&mut player, true, Steer::default(), 0x10, |_, _| {
            calls += 1;
            true
        });
        assert!(step.hit);
        assert_eq!(calls, 1, "one segment is out on the first step");
    }
}
