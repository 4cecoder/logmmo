//! Kamehameha (technique 15, entry action `0x0801A35A`): a Ki beam held on B.
//!
//! Pure per-frame logic, confirmed in the emulator and in the decompiles (`docs/re/player-actions.md`,
//! "Kamehameha"). Two objects work together. The **controller** (vtable `0x0804D9F8`, update
//! `0x0801BE40`) charges for [`CHARGE_FRAMES`] frames, then drains Ki each frame while B is held and Ki
//! lasts. The **beam** (an effect of class `0x0804AEF8`, update `0x0802084C`) starts with the controller's
//! frame [`CHARGE_FRAMES`]: its head grows [`EXTEND_PIXELS`] a frame along the facing while the head's box
//! is on free ground and inside the bounds and no enemy is hit. Every frame it broadcasts two hit boxes
//! (the head box, and the sweep from the beam's origin to the head) with the descriptor of [`KiBeam::descriptor`].
//! When B is released or Ki runs out, the beam retracts from its tail at [`RETRACT_PIXELS`] a frame.
//!
//! Entry cost: the gate pays nothing; it needs Ki for `cost[k] * scale >> 4`, where `k` is the record byte
//! `+0x2E + 2 * cursor` (**confirmed** gate `0x0801A334`, which reads `0x0871DAA4 + k`).
//!
//! The Big Bang Kamehameha (technique 3, [`BIG_BANG_TABLES`]) is the same controller and beam with one
//! kind, `k` = 3, and its own tables: the gate needs a fixed 12 (`0x08019DE0`), the entry pays a fixed 2
//! (`0x08019DF8`, **confirmed** in the emulator: Ki 300 to 298), the drain rate is `0x496`, and the
//! controller reads B at frame [`CHARGE_FRAMES`] as the Kamehameha does (**confirmed**). Its descriptor
//! scale 164 comes from its owner record `0x087710FC` (**inferred**, see [`BIG_BANG_TABLES`]).
//!
//! Not ported: the charge aura object (`0x0801BDD4`), the sounds, the hand ball (`0x08038886`, its art is
//! open), and the beam's sprite placement beyond the pieces in the tables. The caller supplies the tile
//! test, the bounds test and the broadcast of each box to the targets.

use crate::combat::{HitBox, HitDescriptor, HitRoute, PlayerStats, ki_cost};
use crate::player_actions::ProjectileFrame;

/// The entry state function of technique 15 (`0x0801A35A`, bit 0 stripped).
pub const KI_BEAM_ACTION: u32 = 0x0801_A35A;

/// Controller frame at which the beam starts and the drain begins (`uVar1 == 0x18`, `0x0801BE40`).
pub const CHARGE_FRAMES: u16 = 0x18;

/// The head's growth per frame, in pixels, while it is free and in bounds and hits nothing
/// (`+0x38 += 3`, `FUN_0802084C`).
pub const EXTEND_PIXELS: i32 = 3;

/// The half size of the head's box (`head +- 8`, `FUN_0802084C`).
pub const HEAD_HALF: i32 = 8;

/// The margin of the sweep box from the origin to the head (`min - 6`, `max + 6`).
pub const SWEEP_MARGIN: i32 = 6;

/// The retraction per frame after the release (`+0x38 -= 3` with the origin moved `vel * 3`).
pub const RETRACT_PIXELS: i32 = 3;

/// One kind of a Ki beam: its gate cost, drain rate and hit scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeamKind {
    /// The Ki cost at scale 1.0 (the gate pays `cost * scale >> 4`).
    pub cost: u8,
    /// The drain rate: each frame the accumulator gains `rate * record_scale >> 4`.
    pub rate: u32,
    /// The message scale of the descriptor (word `+4` of the descriptor, 1024 = 1.0).
    pub scale: u32,
}

/// The Kamehameha kinds 0 to 2: cost bytes at `0x0871DAA4`, drain words at `0x0871E148`, and the scale
/// word `+2` of the records at `0x0871DA68 + 16 * k` (41, 164, 328). Kind 3 is not a Kamehameha kind.
pub const KAMEHAMEHA_KINDS: [Option<BeamKind>; 4] = [
    Some(BeamKind {
        cost: 15,
        rate: 0x6B,
        scale: 41,
    }),
    Some(BeamKind {
        cost: 45,
        rate: 0x180,
        scale: 164,
    }),
    Some(BeamKind {
        cost: 150,
        rate: 0x500,
        scale: 328,
    }),
    None,
];

/// The base power of the beam's descriptor (`0x086B80B0`, word `+4` = 0x400). Its route is Secondary.
pub const KI_BEAM_POWER: u32 = 0x400;

/// Descriptor byte 1 of the beam kind 0 (`0x086B80B0`, `01 05 00 00`, confirmed). The other kinds read
/// the next records of the same table (`01 06`, `01 07`, `01 08`, **inferred** from the table; only kind 0
/// was run in the emulator).
pub const BEAM_CLASS_BASE: u8 = 5;

/// Origin offset of the beam from the player's point, by facing (`0x0871E128`, read as two words).
pub const KI_BEAM_ORIGIN: [(i32, i32); 4] = [(8, 16), (8, -16), (-16, -6), (32, -6)];

/// Velocity of the head per unit of extension, by facing (`0x0807268C`, read as two words).
pub const KI_BEAM_VELOCITY: [(i32, i32); 4] = [(0, 1), (0, -1), (-1, 0), (1, 0)];

/// The kind of the Big Bang Kamehameha (the `k` that `0x080207D2` receives).
pub const BIG_BANG_KIND: u8 = 3;

/// The tables one Ki-beam controller reads: per kind, the cost, drain and scale; the origin offset and
/// the pieces by facing; and the Ki paid at entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeamTables {
    /// The kinds, indexed by `k`; `None` for a kind the controller does not have.
    pub kinds: [Option<BeamKind>; 4],
    /// The origin offset by facing.
    pub origin: [(i32, i32); 4],
    /// The five pieces by facing, see [`BeamPiece`].
    pub pieces: [[BeamPiece; 5]; 4],
    /// Ki paid at entry (at scale 1.0), before the controller starts. Zero for the Kamehameha family.
    pub entry_cost: u8,
}

/// The tables of technique 15 and 16 (`0x0871DAA4`, `0x0871E148`, `0x0871E128`; technique 16 reads the
/// same values at `0x0871DAA7`, `0x0871E1A4`, `0x0871E184` for kinds 0 to 2).
pub const KAMEHAMEHA_TABLES: BeamTables = BeamTables {
    kinds: KAMEHAMEHA_KINDS,
    origin: KI_BEAM_ORIGIN,
    pieces: KI_BEAM_PIECES,
    entry_cost: 0,
};

/// The tables of technique 6, the Electric Kamehameha. Cost bytes at `0x0871DA9B` (15, 50, 150), drain
/// words at `0x0871DEE4` (128, 427, 1707), origin words at `0x0871DEC4` (the same as technique 15). The
/// scales are Kamehameha's. The kind-0 emulator run matched technique 15's damage and drained at the rate
/// ratio 128 / 107.
pub const ELECTRIC_TABLES: BeamTables = BeamTables {
    kinds: [
        Some(BeamKind {
            cost: 15,
            rate: 0x80,
            scale: 41,
        }),
        Some(BeamKind {
            cost: 50,
            rate: 0x1AB,
            scale: 164,
        }),
        Some(BeamKind {
            cost: 150,
            rate: 0x6AB,
            scale: 328,
        }),
        None,
    ],
    origin: KI_BEAM_ORIGIN,
    pieces: KI_BEAM_PIECES,
    entry_cost: 0,
};

/// The origin offset of the Big Bang Kamehameha by facing, from the table at `0x0871DDC8 + 0x30` (read as
/// two words). **Inferred**: the spawn vector at `+0x50` reads (64, -6) for facing right, which puts the
/// head past the type-6 enemy at (176, 128) from the player at (136, 128), and the emulator run hit that
/// enemy 75 times. The `+0x30` table gives (32, -6), the Kamehameha origin for facing right.
pub const BIG_BANG_ORIGIN: [(i32, i32); 4] = [(8, 16), (8, -32), (-16, -6), (32, -6)];

/// The tables of technique 3, the Big Bang Kamehameha. The gate needs 12 (`0x08019DE0`) and the entry
/// pays 2 (`0x08019DF8` through `0x08013598`, **confirmed** Ki 300 to 298); the drain rate is `0x496`
/// (`0x0801AB78`, **confirmed**). The descriptor scale 164 is word `+2` of the owner record `0x087710FC`
/// (`0x0801AB74`), which has the same layout as Kamehameha's records; **inferred**. The origin is
/// **inferred** (see [`BIG_BANG_ORIGIN`]).
pub const BIG_BANG_TABLES: BeamTables = BeamTables {
    kinds: [
        None,
        None,
        None,
        Some(BeamKind {
            cost: 12,
            rate: 0x496,
            scale: 164,
        }),
    ],
    origin: BIG_BANG_ORIGIN,
    pieces: [BIG_BANG_PIECES; 4],
    entry_cost: 2,
};

/// The kind Banshee Blast (technique 1) spawns: the emulator run of technique 1 with B held from 2150
/// shows `0x080207D2` receiving `r1 = 3` (**confirmed**), the Big Bang kind.
pub const BANSHEE_KIND: u8 = 3;

/// The tables of technique 1, Banshee Blast (`0x08019D42`, controller `0x0804DE7C`). The gate `0x08019D2A`
/// needs a flat 200 (`0x080134B8` with `r1 = 0xC8`, **confirmed** in the ROM), so the kind's cost is 200 here.
/// The entry pays nothing (**confirmed**: Ki 300 unchanged at the entry). The drain is the Big Bang drain
/// `0x496 * scale >> 4` a frame (**confirmed**: Ki 300 to 0 over the held run, about 4.58 a frame at scale
/// 0x10). The beam is the kind-3 beam with the Big Bang origin and pieces (**inferred** from the spawn's
/// vector table; the origin is the Big Bang one).
pub const BANSHEE_TABLES: BeamTables = BeamTables {
    kinds: [
        None,
        None,
        None,
        Some(BeamKind {
            cost: 200,
            rate: 0x496,
            scale: 164,
        }),
    ],
    origin: BIG_BANG_ORIGIN,
    pieces: [BIG_BANG_PIECES; 4],
    entry_cost: 0,
};

/// One drawn piece of the beam: its frame and the offset of its top-left corner from the point it is
/// placed at (the box bytes 0..1 of the piece table entry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeamPiece {
    pub frame: ProjectileFrame,
    pub offset: (i32, i32),
}

/// The pieces by facing, in the order: body (repeated from the origin to the head), head while flying
/// (two animation frames, shown by `(frames >> 2) & 1`), head once stopped (two frames). From
/// `0x0871D168` (`tools/extract_beam.py`). Which piece the game shows at each step is **inferred**
/// from the tile copies in `FUN_0802084C`.
pub const KI_BEAM_PIECES: [[BeamPiece; 5]; 4] = [
    [
        BeamPiece {
            frame: piece(0x0871_A668, "frames/0871a668.png", 8, 32, false, false),
            offset: (-4, 0),
        },
        BeamPiece {
            frame: piece(0x0871_A868, "frames/0871a868.png", 16, 16, false, true),
            offset: (-8, 0),
        },
        BeamPiece {
            frame: piece(0x0871_A968, "frames/0871a968.png", 16, 16, false, true),
            offset: (-8, 0),
        },
        BeamPiece {
            frame: piece(0x0871_AA68, "frames/0871aa68.png", 16, 16, false, true),
            offset: (-8, 0),
        },
        BeamPiece {
            frame: piece(0x0871_AB68, "frames/0871ab68.png", 16, 16, false, true),
            offset: (-8, 0),
        },
    ],
    [
        BeamPiece {
            frame: piece(0x0871_A668, "frames/0871a668.png", 8, 32, false, false),
            offset: (-4, -32),
        },
        BeamPiece {
            frame: piece(0x0871_A868, "frames/0871a868.png", 16, 16, false, false),
            offset: (-8, -16),
        },
        BeamPiece {
            frame: piece(0x0871_A968, "frames/0871a968.png", 16, 16, false, false),
            offset: (-8, -16),
        },
        BeamPiece {
            frame: piece(0x0871_AA68, "frames/0871aa68.png", 16, 16, false, false),
            offset: (-8, -16),
        },
        BeamPiece {
            frame: piece(0x0871_AB68, "frames/0871ab68.png", 16, 16, false, false),
            offset: (-8, -16),
        },
    ],
    [
        BeamPiece {
            frame: piece(0x0871_9E68, "frames/08719e68.png", 32, 8, false, false),
            offset: (-32, -4),
        },
        BeamPiece {
            frame: piece(0x0871_A068, "frames/0871a068.png", 16, 16, true, false),
            offset: (-16, -8),
        },
        BeamPiece {
            frame: piece(0x0871_A168, "frames/0871a168.png", 16, 16, true, false),
            offset: (-16, -8),
        },
        BeamPiece {
            frame: piece(0x0871_A268, "frames/0871a268.png", 16, 16, true, false),
            offset: (-16, -8),
        },
        BeamPiece {
            frame: piece(0x0871_A368, "frames/0871a368.png", 16, 16, true, false),
            offset: (-16, -8),
        },
    ],
    [
        BeamPiece {
            frame: piece(0x0871_9E68, "frames/08719e68.png", 32, 8, false, false),
            offset: (0, -4),
        },
        BeamPiece {
            frame: piece(0x0871_A068, "frames/0871a068.png", 16, 16, false, false),
            offset: (0, -8),
        },
        BeamPiece {
            frame: piece(0x0871_A168, "frames/0871a168.png", 16, 16, false, false),
            offset: (0, -8),
        },
        BeamPiece {
            frame: piece(0x0871_A268, "frames/0871a268.png", 16, 16, false, false),
            offset: (0, -8),
        },
        BeamPiece {
            frame: piece(0x0871_A368, "frames/0871a368.png", 16, 16, false, false),
            offset: (0, -8),
        },
    ],
];

/// The Big Bang Kamehameha's five pieces (body, head flying two frames, head stopped two frames), from the
/// kind-3 set at `0x0877103C` (`tools/extract_beam.py`). The set has no facing axis, so the same frames
/// serve all four facings, drawn without a flip.
pub const BIG_BANG_PIECES: [BeamPiece; 5] = [
    BeamPiece {
        frame: piece(0x0876_FCF4, "frames/0876fcf4.png", 16, 16, false, false),
        offset: (0, -8),
    },
    BeamPiece {
        frame: piece(0x0876_FEF4, "frames/0876fef4.png", 16, 16, false, false),
        offset: (0, -8),
    },
    BeamPiece {
        frame: piece(0x0876_FFF4, "frames/0876fff4.png", 16, 16, false, false),
        offset: (0, -8),
    },
    BeamPiece {
        frame: piece(0x0877_00F4, "frames/087700f4.png", 16, 16, false, false),
        offset: (0, -16),
    },
    BeamPiece {
        frame: piece(0x0877_01F4, "frames/087701f4.png", 16, 16, false, false),
        offset: (0, -16),
    },
];

pub const fn piece(
    pixels_address: u32,
    file: &'static str,
    width: usize,
    height: usize,
    hflip: bool,
    vflip: bool,
) -> ProjectileFrame {
    ProjectileFrame {
        pixels_address,
        file,
        width,
        height,
        hflip,
        vflip,
    }
}

/// The kind `kind` of `tables`, or `None` for a kind the controller does not have.
pub fn kind_of(tables: &BeamTables, kind: u8) -> Option<BeamKind> {
    tables.kinds.get(usize::from(kind)).copied().flatten()
}

/// The Ki the gate needs for kind `kind` at record scale `cost_scale` (`0x080134B8`), from the
/// Kamehameha tables.
pub fn gate_cost(kind: u8, cost_scale: u8) -> Option<u32> {
    gate_cost_with(&KAMEHAMEHA_TABLES, kind, cost_scale)
}

/// The Ki the gate needs for kind `kind` at record scale `cost_scale`, from `tables`.
pub fn gate_cost_with(tables: &BeamTables, kind: u8, cost_scale: u8) -> Option<u32> {
    let base = kind_of(tables, kind)?.cost;
    Some(ki_cost(u32::from(base), cost_scale))
}

/// Where the beam is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KiBeamPhase {
    /// Charging before frame [`CHARGE_FRAMES`]: no Ki is taken and no beam exists yet.
    Charging,
    /// The beam is out: it drains Ki and grows and hits while B is held.
    Beam,
    /// Released: the beam shrinks from its tail, with no hits.
    Retracting,
    /// Gone. Every later step returns nothing.
    Done,
}

/// What one step of a [`KiBeam`] tells the caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KiBeamStep {
    /// Whole Ki taken this frame.
    pub drained: u16,
    /// Whether a target was hit by one of this frame's boxes.
    pub hit: bool,
    /// Whether the beam ended on this step.
    pub finished: bool,
}

/// One Kamehameha: the controller and its beam (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KiBeam {
    tables: &'static BeamTables,
    kind: u8,
    facing: u8,
    /// The controller's frame counter (`+0x12`), counted from the entry.
    frame: u16,
    /// The beam's own frame counter (`+0x18`), counted from its start.
    beam_frame: u32,
    phase: KiBeamPhase,
    /// The drain accumulator's low byte (`+0x04`, kept as `acc & 0xFF`).
    accumulator: u32,
    /// The beam's origin in whole pixels (`+0x20`, `+0x24`).
    origin: (i32, i32),
    /// The head's extension along the facing (`+0x38`).
    extension: i32,
    /// Set once the head is blocked or hits a target (`+0x11`); only the drawn piece depends on it.
    stopped: bool,
}

impl KiBeam {
    /// Starts technique 15 for kind `kind` (the record byte `k`) from the player's point `player_px`.
    /// Pays nothing: it returns `None` when the kind is not known, the facing is above 3, or Ki is
    /// below the gate's cost.
    pub fn start(
        stats: &mut PlayerStats,
        kind: u8,
        facing: u8,
        player_px: (i32, i32),
        cost_scale: u8,
    ) -> Option<Self> {
        Self::start_with(
            &KAMEHAMEHA_TABLES,
            stats,
            kind,
            facing,
            player_px,
            cost_scale,
        )
    }

    /// Starts the Ki beam of a controller that reads `tables` (technique 6 passes [`ELECTRIC_TABLES`],
    /// technique 3 passes [`BIG_BANG_TABLES`]). It returns `None` without paying when the kind, the
    /// facing or the gate fails; otherwise it pays the tables' entry cost.
    pub fn start_with(
        tables: &'static BeamTables,
        stats: &mut PlayerStats,
        kind: u8,
        facing: u8,
        player_px: (i32, i32),
        cost_scale: u8,
    ) -> Option<Self> {
        if usize::from(facing) >= tables.origin.len() {
            return None;
        }
        let cost = gate_cost_with(tables, kind, cost_scale)?;
        if u32::from(stats.ki) < cost {
            return None;
        }
        let offset = tables.origin.get(usize::from(facing)).copied()?;
        let entry = u16::try_from(ki_cost(u32::from(tables.entry_cost), cost_scale))
            .unwrap_or(u16::MAX)
            .min(stats.ki);
        stats.ki -= entry;
        Some(Self {
            tables,
            kind,
            facing,
            frame: 0,
            beam_frame: 0,
            phase: KiBeamPhase::Charging,
            accumulator: 0,
            origin: (player_px.0 + offset.0, player_px.1 + offset.1),
            extension: 0,
            stopped: false,
        })
    }

    /// The five pieces of this beam's facing (body, head flying two frames, head stopped two frames), or
    /// `None` past the table.
    pub fn pieces(&self) -> Option<[BeamPiece; 5]> {
        self.tables.pieces.get(usize::from(self.facing)).copied()
    }

    /// The descriptor of this beam's hits (`0x086B80B0` with the kind's scale): the Secondary route, no
    /// crit skip, base power [`KI_BEAM_POWER`]. `None` when the kind is not the controller's.
    pub fn descriptor(&self) -> Option<HitDescriptor> {
        let scale = kind_of(self.tables, self.kind)?.scale;
        Some(HitDescriptor {
            class: BEAM_CLASS_BASE.saturating_add(self.kind),
            route: HitRoute::Secondary,
            skip_crit: false,
            power: KI_BEAM_POWER,
            scale,
        })
    }

    /// The phase.
    pub fn phase(&self) -> KiBeamPhase {
        self.phase
    }

    /// Controller frame counter during charge (`0..CHARGE_FRAMES`).
    pub fn charge_frame(&self) -> u16 {
        self.frame
    }

    /// The facing index 0..=3.
    pub fn facing(&self) -> u8 {
        self.facing
    }

    /// The beam's origin in whole pixels.
    pub fn origin(&self) -> (i32, i32) {
        self.origin
    }

    /// The head's position: the origin plus the extension along the velocity.
    pub fn head(&self) -> (i32, i32) {
        let (vx, vy) = KI_BEAM_VELOCITY
            .get(usize::from(self.facing))
            .copied()
            .unwrap_or((0, 0));
        (
            self.origin.0 + self.extension * vx,
            self.origin.1 + self.extension * vy,
        )
    }

    /// The head's extension in pixels.
    pub fn extension(&self) -> i32 {
        self.extension
    }

    /// Whether the head has stopped (blocked or hit): the drawn head is the stopped pair.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    /// The beam's frame counter, for the head animation (`(frames >> 2) & 1`).
    pub fn beam_frame(&self) -> u32 {
        self.beam_frame
    }

    /// Advances one frame.
    ///
    /// `b_held` is whether B is held, `record_scale` the record's drain scale (`+0x56`, 0x10 = 1.0).
    /// `is_free` tells whether a box lies on free ground (the tile test), `in_bounds` whether it overlaps
    /// the bounds of the view. `strike` applies one hit box to the targets (with the descriptor of
    /// [`KiBeam::descriptor`]) and returns whether any target was hit. The head box is struck only when it is free,
    /// and the head extends only when it is in bounds and nothing was hit; the sweep is always struck.
    pub fn step(
        &mut self,
        stats: &mut PlayerStats,
        b_held: bool,
        record_scale: u8,
        is_free: impl Fn(HitBox) -> bool,
        in_bounds: impl Fn(HitBox) -> bool,
        mut strike: impl FnMut(HitBox, HitDescriptor) -> bool,
    ) -> KiBeamStep {
        let mut out = KiBeamStep::default();
        if self.phase == KiBeamPhase::Charging {
            self.frame = self.frame.saturating_add(1);
            if self.frame < CHARGE_FRAMES {
                return out;
            }
            if !b_held {
                self.phase = KiBeamPhase::Done;
                out.finished = true;
                return out;
            }
            self.phase = KiBeamPhase::Beam;
        }
        match self.phase {
            KiBeamPhase::Beam => {
                self.frame = self.frame.saturating_add(1);
                self.beam_frame = self.beam_frame.saturating_add(1);
                out.drained = self.drain(stats, record_scale);
                if stats.ki == 0 || !b_held {
                    self.phase = KiBeamPhase::Retracting;
                } else {
                    out.hit = self.fire(&is_free, &in_bounds, &mut strike);
                }
            }
            KiBeamPhase::Retracting => {
                self.retract();
                if self.extension < 0 {
                    self.phase = KiBeamPhase::Done;
                    out.finished = true;
                }
            }
            KiBeamPhase::Charging | KiBeamPhase::Done => {}
        }
        out
    }

    /// The drain of one frame (`0x0801BE40` with `0x08013504`): the accumulator gains
    /// `rate * scale >> 4`, Ki loses the whole part of `acc >> 8`, and the low byte is kept.
    fn drain(&mut self, stats: &mut PlayerStats, record_scale: u8) -> u16 {
        let rate = kind_of(self.tables, self.kind).map_or(0, |kind| kind.rate);
        let gain = rate.wrapping_mul(u32::from(record_scale)) >> 4;
        let total = self.accumulator.wrapping_add(gain);
        self.accumulator = total & 0xFF;
        let whole = u16::try_from(total >> 8).unwrap_or(u16::MAX);
        let taken = whole.min(stats.ki);
        stats.ki -= taken;
        taken
    }

    /// The beam's hit step (`0x0802084C` in state 1): the head box, then the sweep.
    fn fire(
        &mut self,
        is_free: &impl Fn(HitBox) -> bool,
        in_bounds: &impl Fn(HitBox) -> bool,
        strike: &mut impl FnMut(HitBox, HitDescriptor) -> bool,
    ) -> bool {
        let Some(descriptor) = self.descriptor() else {
            return false;
        };
        let (hx, hy) = self.head();
        let head_box = HitBox {
            x0: hx - HEAD_HALF,
            y0: hy - HEAD_HALF,
            x1: hx + HEAD_HALF,
            y1: hy + HEAD_HALF,
        };
        let mut hit = false;
        if is_free(head_box) {
            if strike(head_box, descriptor) {
                hit = true;
                self.stopped = true;
            } else if in_bounds(head_box) {
                self.extension += EXTEND_PIXELS;
            }
        } else {
            self.stopped = true;
        }
        let sweep = HitBox {
            x0: hx.min(self.origin.0) - SWEEP_MARGIN,
            y0: hy.min(self.origin.1) - SWEEP_MARGIN,
            x1: hx.max(self.origin.0) + SWEEP_MARGIN,
            y1: hy.max(self.origin.1) + SWEEP_MARGIN,
        };
        let swept = strike(sweep, descriptor);
        hit || swept
    }

    /// The retraction of one frame: the origin moves along the velocity and the extension shrinks.
    fn retract(&mut self) {
        let (vx, vy) = KI_BEAM_VELOCITY
            .get(usize::from(self.facing))
            .copied()
            .unwrap_or((0, 0));
        self.origin.0 += vx * RETRACT_PIXELS;
        self.origin.1 += vy * RETRACT_PIXELS;
        self.extension -= RETRACT_PIXELS;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BANSHEE_KIND, BANSHEE_TABLES, BIG_BANG_KIND, BIG_BANG_PIECES, BIG_BANG_TABLES,
        CHARGE_FRAMES, ELECTRIC_TABLES, EXTEND_PIXELS, KAMEHAMEHA_TABLES, KI_BEAM_PIECES, KiBeam,
        KiBeamPhase, gate_cost, gate_cost_with,
    };
    use crate::combat::{HitBox, HitDescriptor, HitRoute, PlayerStats};
    use std::cell::Cell;

    const SCALE: u8 = 0x10;
    const PLAYER: (i32, i32) = (100, 50);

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

    fn beam(ki: u16, facing: u8) -> (KiBeam, PlayerStats) {
        let mut record = stats(ki);
        let beam = KiBeam::start(&mut record, 0, facing, PLAYER, SCALE).expect("the gate passes");
        (beam, record)
    }

    fn big_bang(ki: u16, facing: u8) -> (KiBeam, PlayerStats) {
        let mut record = stats(ki);
        let beam = KiBeam::start_with(
            &BIG_BANG_TABLES,
            &mut record,
            BIG_BANG_KIND,
            facing,
            PLAYER,
            SCALE,
        )
        .expect("the gate passes");
        (beam, record)
    }

    fn banshee(ki: u16, facing: u8) -> Option<(KiBeam, PlayerStats)> {
        let mut record = stats(ki);
        KiBeam::start_with(
            &BANSHEE_TABLES,
            &mut record,
            BANSHEE_KIND,
            facing,
            PLAYER,
            SCALE,
        )
        .map(|beam| (beam, record))
    }

    fn free(_: HitBox) -> bool {
        true
    }

    #[test]
    fn the_banshee_gate_needs_200_and_pays_nothing_at_entry() {
        assert_eq!(
            gate_cost_with(&BANSHEE_TABLES, BANSHEE_KIND, SCALE),
            Some(200)
        );
        assert!(banshee(199, 3).is_none(), "199 Ki is below the gate");
        let (_, record) = banshee(200, 3).expect("200 Ki passes the gate");
        assert_eq!(
            record.ki, 200,
            "the entry pays nothing (confirmed Ki 300 unchanged)"
        );
    }

    #[test]
    fn the_banshee_drains_0x496_a_frame_only_after_its_frame_18_spawn() {
        let (mut action, mut record) = banshee(300, 3).expect("the gate passes");
        for _ in 0..CHARGE_FRAMES - 1 {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        assert_eq!(action.phase(), KiBeamPhase::Charging);
        assert_eq!(record.ki, 300, "no drain before the spawn");
        let spawn = action.step(&mut record, true, SCALE, free, free, strike_none);
        assert_eq!(action.phase(), KiBeamPhase::Beam);
        assert_eq!(spawn.drained, 4, "1174 >> 8 at the spawn frame");
        let next = action.step(&mut record, true, SCALE, free, free, strike_none);
        assert_eq!(next.drained, 5, "150 + 1174 >> 8 with the low byte carried");
        assert_eq!(record.ki, 291);
    }

    #[test]
    fn the_banshee_is_not_spawned_when_b_is_released_at_frame_18() {
        let (mut action, mut record) = banshee(300, 3).expect("the gate passes");
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, false, SCALE, free, free, strike_none);
        }
        assert_eq!(
            action.phase(),
            KiBeamPhase::Done,
            "a tap ends at frame 0x18"
        );
        assert_eq!(record.ki, 300, "a tap pays nothing");
    }

    fn strike_none(_: HitBox, _: HitDescriptor) -> bool {
        false
    }

    #[test]
    fn the_gate_needs_the_cost_in_ki_and_pays_nothing() {
        assert_eq!(gate_cost(0, SCALE), Some(15));
        assert_eq!(gate_cost(1, SCALE), Some(45));
        assert_eq!(gate_cost(3, SCALE), None);
        assert!(KiBeam::start(&mut stats(14), 0, 3, PLAYER, SCALE).is_none());
        let (_, record) = beam(15, 3);
        assert_eq!(record.ki, 15, "the entry pays nothing");
        assert!(KiBeam::start(&mut stats(90), 0, 4, PLAYER, SCALE).is_none());
    }

    #[test]
    fn the_electric_tables_are_the_rom_words_and_the_gate_reads_its_own_costs() {
        assert_eq!(gate_cost_with(&ELECTRIC_TABLES, 0, SCALE), Some(15));
        assert_eq!(gate_cost_with(&ELECTRIC_TABLES, 1, SCALE), Some(50));
        assert_eq!(gate_cost_with(&ELECTRIC_TABLES, 2, SCALE), Some(150));
        let rates = ELECTRIC_TABLES.kinds.map(|kind| kind.map(|kind| kind.rate));
        assert_eq!(rates, [Some(0x80), Some(0x1AB), Some(0x6AB), None]);
        assert_eq!(ELECTRIC_TABLES.origin, KAMEHAMEHA_TABLES.origin);
    }

    #[test]
    fn the_origin_is_the_player_point_plus_the_facing_offset() {
        let (right, _) = beam(90, 3);
        assert_eq!(right.origin(), (132, 44));
        let (down, _) = beam(90, 0);
        assert_eq!(down.origin(), (108, 66));
        assert_eq!(right.head(), (132, 44));
    }

    #[test]
    fn nothing_is_drained_before_the_charge_frame() {
        let (mut action, mut record) = beam(90, 3);
        for _ in 0..(CHARGE_FRAMES - 1) {
            let step = action.step(&mut record, true, SCALE, free, free, strike_none);
            assert_eq!(step.drained, 0);
        }
        assert_eq!(action.phase(), KiBeamPhase::Charging);
        assert_eq!(record.ki, 90);
    }

    #[test]
    fn releasing_b_before_the_charge_frame_ends_at_the_charge_frame_without_a_beam() {
        let (mut action, mut record) = beam(90, 3);
        for _ in 0..5 {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        let mut finished_at = None;
        for frame in 6..=CHARGE_FRAMES {
            let step = action.step(&mut record, false, SCALE, free, free, strike_none);
            assert_eq!(step.drained, 0);
            if step.finished {
                finished_at = Some(frame);
                break;
            }
        }
        assert_eq!(
            finished_at,
            Some(CHARGE_FRAMES),
            "the controller reads B at frame 0x18"
        );
        assert_eq!(action.phase(), KiBeamPhase::Done);
        assert_eq!(record.ki, 90);
    }

    #[test]
    fn the_drain_is_the_game_rate_and_matches_the_emulator_run() {
        // Emulator (docs/re/player-actions.md, Kamehameha): Ki 89 -> 74 over frames 2138 to 2174.
        let (mut action, mut record) = beam(90, 3);
        let mut steps = 0;
        while action.phase() != KiBeamPhase::Beam {
            action.step(&mut record, true, SCALE, free, free, strike_none);
            steps += 1;
        }
        assert_eq!(steps, CHARGE_FRAMES);
        let start = record.ki;
        let mut taken = 0;
        for _ in 0..36 {
            taken += action
                .step(&mut record, true, SCALE, free, free, strike_none)
                .drained;
        }
        assert_eq!(start - record.ki, taken);
        assert_eq!(taken, 15, "107 / 256 Ki a frame over 36 frames is 15");
    }

    #[test]
    fn the_beam_grows_three_pixels_a_frame_until_it_is_blocked() {
        let (mut action, mut record) = beam(90, 3);
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        let start = action.extension();
        for _ in 0..4 {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        assert_eq!(action.extension(), start + 4 * EXTEND_PIXELS);
        assert!(!action.stopped());
        let wall = |hit: HitBox| hit.x0 < 200;
        for _ in 0..40 {
            action.step(&mut record, true, SCALE, wall, free, strike_none);
        }
        assert!(action.stopped(), "the head stops at the wall");
        let at_wall = action.extension();
        action.step(&mut record, true, SCALE, wall, free, strike_none);
        assert_eq!(action.extension(), at_wall);
    }

    #[test]
    fn a_hit_on_the_head_stops_the_growth_and_both_boxes_are_struck() {
        let (mut action, mut record) = beam(90, 3);
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        let struck = Cell::new(0u32);
        let (probe, _) = beam(90, 3);
        let descriptor = probe.descriptor().expect("kind 0 has a descriptor");
        let step = action.step(&mut record, true, SCALE, free, free, |_, desc| {
            struck.set(struck.get() + 1);
            assert_eq!(desc, descriptor);
            true
        });
        assert!(step.hit);
        assert!(action.stopped());
        assert_eq!(struck.get(), 2, "the head box and the sweep");
        let before = action.extension();
        action.step(&mut record, true, SCALE, free, free, |_, _| true);
        assert_eq!(
            action.extension(),
            before,
            "the head does not grow while it hits"
        );
    }

    #[test]
    fn the_sweep_runs_from_the_origin_to_the_head_with_a_six_pixel_margin() {
        let (mut action, mut record) = beam(90, 3);
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        let boxes = std::cell::RefCell::new(Vec::new());
        let origin = action.origin();
        let head = action.head();
        action.step(&mut record, true, SCALE, free, free, |hit, _| {
            boxes.borrow_mut().push(hit);
            false
        });
        let sweep = *boxes.borrow().last().expect("the sweep is struck");
        assert_eq!(sweep.x0, origin.0 - 6);
        assert_eq!(
            sweep.x1,
            head.0 + 6,
            "the sweep uses the head before this frame's growth"
        );
        assert_eq!(sweep.y0, origin.1.min(head.1) - 6);
        assert_eq!(sweep.y1, origin.1.max(head.1) + 6);
    }

    #[test]
    fn releasing_b_retracts_the_beam_from_its_tail_without_hits() {
        let (mut action, mut record) = beam(90, 3);
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        for _ in 0..6 {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        let head = action.head();
        let mut frames = 0;
        let mut struck = 0;
        loop {
            let step = action.step(&mut record, false, SCALE, free, free, |_, _| {
                struck += 1;
                true
            });
            assert!(!step.hit);
            frames += 1;
            if step.finished {
                break;
            }
            assert_eq!(
                action.head(),
                head,
                "the head stays while the tail retracts"
            );
        }
        assert_eq!(struck, 0);
        assert_eq!(action.phase(), KiBeamPhase::Done);
        assert!(frames >= 1);
    }

    #[test]
    fn running_out_of_ki_ends_the_drain_and_retracts() {
        let (mut action, mut record) = beam(15, 3);
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        for _ in 0..40 {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        assert_eq!(record.ki, 0);
        assert_eq!(action.phase(), KiBeamPhase::Retracting);
    }

    #[test]
    fn the_hit_descriptor_is_the_secondary_route_at_the_kind_scale() {
        let (kamehameha, _) = beam(90, 3);
        assert_eq!(
            kamehameha.descriptor(),
            Some(HitDescriptor {
                class: 5,
                route: HitRoute::Secondary,
                skip_crit: false,
                power: 0x400,
                scale: 41,
            })
        );
        let mut record = stats(90);
        let kind_three = KiBeam::start_with(&ELECTRIC_TABLES, &mut record, 3, 3, PLAYER, SCALE);
        assert!(kind_three.is_none(), "the Electric tables have no kind 3");
    }

    #[test]
    fn the_big_bang_gate_needs_12_and_pays_2_at_entry() {
        assert_eq!(
            gate_cost_with(&BIG_BANG_TABLES, BIG_BANG_KIND, SCALE),
            Some(12)
        );
        let mut short = stats(13);
        assert!(
            KiBeam::start_with(&BIG_BANG_TABLES, &mut short, 3, 3, PLAYER, SCALE).is_some(),
            "13 Ki passes the gate"
        );
        assert_eq!(short.ki, 11, "the entry pays 2");
        let mut too_short = stats(11);
        assert!(
            KiBeam::start_with(&BIG_BANG_TABLES, &mut too_short, 3, 3, PLAYER, SCALE).is_none(),
            "11 Ki is below the gate"
        );
        assert_eq!(too_short.ki, 11, "a refused start pays nothing");
        let (_, record) = big_bang(300, 3);
        assert_eq!(record.ki, 298, "Ki 300 to 298 (confirmed in the emulator)");
    }

    #[test]
    fn the_big_bang_descriptor_uses_the_owner_record_scale() {
        let (beam, _) = big_bang(90, 3);
        assert_eq!(
            beam.descriptor(),
            Some(HitDescriptor {
                class: 8,
                route: HitRoute::Secondary,
                skip_crit: false,
                power: 0x400,
                scale: 164,
            })
        );
    }

    #[test]
    fn a_tap_on_b_releases_before_frame_18_and_no_beam_is_made() {
        let (mut action, mut record) = big_bang(90, 3);
        for _ in 0..(CHARGE_FRAMES - 2) {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        let mut finished = false;
        for _ in 0..4 {
            let step = action.step(&mut record, false, SCALE, free, free, |_, _| {
                panic!("a tap makes no beam, so nothing is struck")
            });
            assert_eq!(step.drained, 0);
            if step.finished {
                finished = true;
                break;
            }
        }
        assert!(finished, "the controller ends at frame 0x18 on a release");
        assert_eq!(action.phase(), KiBeamPhase::Done);
        assert_eq!(action.extension(), 0, "no head was grown");
        assert_eq!(record.ki, 88, "only the entry payment is taken");
    }

    #[test]
    fn holding_b_makes_the_beam_at_frame_18_and_the_drain_starts_there() {
        let (mut action, mut record) = big_bang(90, 3);
        for frame in 1..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
            assert_eq!(action.phase(), KiBeamPhase::Charging, "frame {frame}");
        }
        assert_eq!(record.ki, 88, "no drain before frame 0x18");
        let step = action.step(&mut record, true, SCALE, free, free, strike_none);
        assert_eq!(action.phase(), KiBeamPhase::Beam);
        assert!(step.drained > 0, "the beam drains on its first frame");
        assert_eq!(action.origin(), (132, 44), "the player point plus (32, -6)");
    }

    #[test]
    fn the_big_bang_drain_is_0x496_a_frame_and_accumulates_the_low_byte() {
        let (mut action, mut record) = big_bang(300, 3);
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        let start = record.ki;
        let mut per_frame = Vec::new();
        for _ in 0..36 {
            per_frame.push(
                action
                    .step(&mut record, true, SCALE, free, free, strike_none)
                    .drained,
            );
        }
        assert_eq!(
            per_frame[..3],
            [5, 4, 5],
            "the frame-0x18 drain of 4 came first; the low byte then carries 150, 44, 194"
        );
        assert_eq!(start - record.ki, 165, "36 frames of 0x496: 1174 * 36 >> 8");
        assert_eq!(per_frame.iter().sum::<u16>(), 165);
    }

    #[test]
    fn the_big_bang_ends_at_ki_zero_while_b_is_held() {
        let (mut action, mut record) = big_bang(14, 3);
        assert_eq!(record.ki, 12, "the entry pays 2 of 14");
        for _ in 0..CHARGE_FRAMES {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        for _ in 0..3 {
            action.step(&mut record, true, SCALE, free, free, strike_none);
        }
        assert_eq!(record.ki, 0, "the drains of 4 and 5 take the rest of Ki");
        assert_eq!(
            action.phase(),
            KiBeamPhase::Retracting,
            "running out of Ki ends the drain and retracts the beam"
        );
        let mut frames = 0;
        loop {
            let step = action.step(&mut record, true, SCALE, free, free, strike_none);
            frames += 1;
            if step.finished {
                break;
            }
            assert!(frames < 200, "the beam must retract");
        }
        assert_eq!(action.phase(), KiBeamPhase::Done);
    }

    #[test]
    fn every_piece_is_an_extracted_frame_of_a_known_size() {
        let kamehameha = KI_BEAM_PIECES.iter().flatten();
        for piece in kamehameha.chain(BIG_BANG_PIECES.iter()) {
            assert!(piece.frame.file.starts_with("frames/"));
            assert!(piece.frame.width * piece.frame.height > 0);
        }
    }
}
