//! Field player actions: the charged Ki blast on B.
//!
//! Pure per-frame logic. The routine is `0x0801B916` (`FUN_0801b916`, identity likely; see
//! `docs/re/player-actions.md`). It counts frames from 1 each step, shows animation frame
//! `frame >> 3` while the frame is below 0x28, spawns one blast at frame 0x10 whatever the Ki
//! gauge says, and from frame 0x28 keeps firing while B is held. Each fire costs Ki and restarts the
//! count.
//!
//! Also here: the blast easing read from the same routine (`pos' = (pos * 31 + 256 * target) >> 5`
//! toward the facing slot table at `0x0871E024`), as [`Projectile`].
//!
//! Not ported: the melee punch on A (not found; A in the walk state is a front-point query, see
//! the doc), the blast's launch velocity and lifetime (its controller `0x0801BA94` / `FUN_0800ED18`
//! was not read), and the spawned blast's sprite slot. The caller supplies the number of live
//! blasts and removes them when they expire.

use crate::combat::{
    HitBox, HitDescriptor, HitRoute, KI_BLAST_COST, KI_SCALE_ONE, PlayerStats, ki_cost,
    ki_fraction_cost,
};
use crate::input::{GameButton, GameInput};

/// Frame at which one blast is created (`uVar1 == 0x10`, sfx 0x9D).
pub const BLAST_SPAWN_FRAME: u16 = 0x10;
/// Frame from which the routine tests B and pays Ki (`uVar1 < 0x28` is the charge branch).
pub const BLAST_FIRE_FRAME: u16 = 0x28;
/// The animation frame is `frame >> BLAST_ANIM_SHIFT` while charging (frames 0..=4).
pub const BLAST_ANIM_SHIFT: u16 = 3;
/// The blast is paid only while fewer than this many blasts are live (`param_1+8 < 3`).
pub const BLAST_MAX_ACTIVE: u8 = 3;

/// Blast slot offsets in pixels, indexed `[facing][slot]`. Read from the table at `0x0871E024`
/// (`DAT_0801BA8C`, stride 0x18 per facing, 8 bytes per slot) through the vector add `FUN_08052FB4`
/// (confirmed: out = a + b). Values checked against the ROM bytes.
pub const BLAST_SLOT_OFFSETS: [[(i32, i32); 3]; 4] = [
    [(-26, 17), (38, 17), (6, 25)],
    [(-36, -24), (28, -24), (-4, -32)],
    [(-32, -38), (-32, 26), (-40, -6)],
    [(32, -38), (32, 26), (40, -6)],
];

/// The pixel target of blast slot `slot` for a player at `player_px` facing `facing`: the player
/// position plus the slot offset. `None` when the facing is above 3 or the slot above 2.
pub fn blast_slot_target(player_px: (i32, i32), facing: u8, slot: u8) -> Option<(i32, i32)> {
    let offset = BLAST_SLOT_OFFSETS
        .get(usize::from(facing))?
        .get(usize::from(slot))?;
    Some((
        player_px.0.wrapping_add(offset.0),
        player_px.1.wrapping_add(offset.1),
    ))
}

/// One easing step of a live blast toward its slot target (`0x0801B916`, confirmed formula):
/// `pos' = (pos * 31 + 256 * target) >> 5` per axis, with `pos` in 8.8 fixed point and `target`
/// in whole pixels. The fixed point is `pos = 256 * target`.
pub fn ease_blast_toward(pos: (i32, i32), target_px: (i32, i32)) -> (i32, i32) {
    (
        pos.0
            .wrapping_mul(31)
            .wrapping_add(target_px.0.wrapping_mul(256))
            >> 5,
        pos.1
            .wrapping_mul(31)
            .wrapping_add(target_px.1.wrapping_mul(256))
            >> 5,
    )
}

/// A live Ki blast that follows its slot in front of the player. Only the easing that was read
/// from `0x0801B916` is modelled: the blast's own launch velocity, lifetime and hitbox are open
/// (its controller `0x0801BA94` / `FUN_0800ED18` was not read).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Projectile {
    /// Position in 8.8 fixed point (world `+0x1A0` / `+0x1A4` of the blast object).
    pub pos: (i32, i32),
    /// The blast's index in the live list (`0..BLAST_MAX_ACTIVE`).
    pub slot: u8,
}

impl Projectile {
    /// A blast at `pos` (8.8 fixed point) occupying `slot`.
    pub fn new(pos: (i32, i32), slot: u8) -> Self {
        Self { pos, slot }
    }

    /// Advances one frame toward the slot target for the player at `player_px` facing `facing`.
    /// Returns false (and does not move) when the slot is not valid for that facing.
    pub fn step(&mut self, player_px: (i32, i32), facing: u8) -> bool {
        let Some(target) = blast_slot_target(player_px, facing, self.slot) else {
            return false;
        };
        self.pos = ease_blast_toward(self.pos, target);
        true
    }

    /// The position in whole pixels (floor of the 8.8 value).
    pub fn pixel_pos(&self) -> (i32, i32) {
        (self.pos.0 >> 8, self.pos.1 >> 8)
    }
}

/// Velocity of technique 7's projectile per facing, in 8.8 fixed point per frame: `(0, +768)`,
/// `(0, -768)`, `(-768, 0)`, `(+768, 0)`, that is 3 pixels per frame along one axis. Read from the
/// table at `0x08719C40` by the projectile init `FUN_080197B4` (confirmed: velocity = table[facing]
/// times the count argument, which is 1 for technique 7). The facing is the owner's byte `+0x10`
/// (confirmed). The direction names are **inferred**: the emulator blast (run 1, frames 9217 to
/// 9250) moved toward the left of the screen, but the facing byte itself was not read.
pub const PROJECTILE_VELOCITY: [(i32, i32); 4] = [(0, 768), (0, -768), (-768, 0), (768, 0)];

/// Frames a technique projectile takes to disappear once it hits or is blocked (the `+0x4C`
/// countdown, set to 0x10 by `FUN_08019888`; confirmed value, the exact on-screen timing is
/// inferred from the code order).
pub const PROJECTILE_FADE_FRAMES: u8 = 16;

/// The hit box of each animation frame, `[facing][anim]` as `[left, top, width, height]`, all
/// relative to the projectile's position (the box is `left = x - b0`, `top = y - b1`, then `b2`
/// and `b3`). Read from the animation frames at `0x0871370C`, 0x30 bytes per facing and 12 bytes
/// per animation frame (confirmed bytes; the box is the first four bytes of each frame).
pub const PROJECTILE_BOXES: [[[u8; 4]; 4]; 4] = [
    [[8, 8, 16, 16], [8, 8, 16, 16], [4, 8, 8, 16], [4, 8, 8, 16]],
    [[8, 8, 16, 16], [8, 8, 16, 16], [4, 8, 8, 16], [4, 8, 8, 16]],
    [[8, 8, 16, 16], [8, 8, 16, 16], [8, 4, 16, 8], [8, 4, 16, 8]],
    [[8, 8, 16, 16], [8, 8, 16, 16], [8, 4, 16, 8], [8, 4, 16, 8]],
];

/// One animation frame of technique 7's projectile as the OBJ layer draws it. The pixels are the ROM
/// bytes at `pixels_address` (8bpp, one byte per pixel, row-major, `width` x `height`), extracted by
/// `tools/extract_projectile.py` to `assets/sprites/projectiles/frames/<address>.png` (index 0 is
/// transparent, coloured by the global OBJ palette). `hflip` and `vflip` are the OBJ attr1 flips
/// the frame is drawn with. Read from the 12-byte frame entries at `0x0871370C` (confirmed bytes);
/// the frame of facing 2 and animation 1 is the 16x16 sprite in OAM entry 13 at frame 9230
/// (confirmed by the emulator: its tiles equal the ROM bytes at `0x0871310C`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectileFrame {
    pub pixels_address: u32,
    pub file: &'static str,
    pub width: usize,
    pub height: usize,
    pub hflip: bool,
    pub vflip: bool,
}

/// The projectile's frames, `[facing][animation]`; the animation index is
/// [`TechniqueProjectile::anim_index`]. Facings 0 and 1 share the vertical frame images and facings 2
/// and 3 the horizontal ones. Facing 1 is drawn flipped vertically and facing 2 flipped horizontally
/// (attr1 flips, confirmed in the frame bytes; which direction each facing is in is inferred from
/// [`PROJECTILE_VELOCITY`]).
pub const PROJECTILE_FRAMES: [[ProjectileFrame; 4]; 4] = [
    [
        ProjectileFrame {
            pixels_address: 0x0871_330C,
            file: "frames/0871330c.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_340C,
            file: "frames/0871340c.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_350C,
            file: "frames/0871350c.png",
            width: 8,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_358C,
            file: "frames/0871358c.png",
            width: 8,
            height: 16,
            hflip: false,
            vflip: false,
        },
    ],
    [
        ProjectileFrame {
            pixels_address: 0x0871_330C,
            file: "frames/0871330c.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x0871_340C,
            file: "frames/0871340c.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x0871_350C,
            file: "frames/0871350c.png",
            width: 8,
            height: 16,
            hflip: false,
            vflip: true,
        },
        ProjectileFrame {
            pixels_address: 0x0871_358C,
            file: "frames/0871358c.png",
            width: 8,
            height: 16,
            hflip: false,
            vflip: true,
        },
    ],
    [
        ProjectileFrame {
            pixels_address: 0x0871_300C,
            file: "frames/0871300c.png",
            width: 16,
            height: 16,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_310C,
            file: "frames/0871310c.png",
            width: 16,
            height: 16,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_320C,
            file: "frames/0871320c.png",
            width: 16,
            height: 8,
            hflip: true,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_328C,
            file: "frames/0871328c.png",
            width: 16,
            height: 8,
            hflip: true,
            vflip: false,
        },
    ],
    [
        ProjectileFrame {
            pixels_address: 0x0871_300C,
            file: "frames/0871300c.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_310C,
            file: "frames/0871310c.png",
            width: 16,
            height: 16,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_320C,
            file: "frames/0871320c.png",
            width: 16,
            height: 8,
            hflip: false,
            vflip: false,
        },
        ProjectileFrame {
            pixels_address: 0x0871_328C,
            file: "frames/0871328c.png",
            width: 16,
            height: 8,
            hflip: false,
            vflip: false,
        },
    ],
];

/// The damage descriptor of technique 7's projectile: the 12-byte descriptor at `0x086B80A8`
/// (confirmed bytes `01 04 00 00 | 00 04 00 00 | 01 05 00 00`) gives the Secondary route (byte 0
/// is 1), byte 1 is 4 (not 3, so no crit skip applies to the Secondary route anyway), and word +4
/// is 0x400 (the power). The message's +4 is 0x400 too (`0x08019888` stores it), which is the
/// scale of 1.0 in the second step. The route and the power are confirmed; that the damage
/// formula then uses this descriptor for the blast is confirmed by the call chain in
/// `docs/re/combat.md`.
pub const TECHNIQUE_BLAST_HIT: HitDescriptor = HitDescriptor {
    class: 4,
    route: HitRoute::Secondary,
    skip_crit: false,
    power: 0x400,
    scale: 0x400,
};

/// Where a technique projectile is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectilePhase {
    /// Moving in the facing direction.
    Flying,
    /// A hit was marked; the next step starts the fade and does not move.
    Hit,
    /// Fading with this many frames left. Stopped; it still does not move.
    Fading(u8),
    /// Removed. Every later step returns [`ProjectileStep::Expired`].
    Done,
}

/// What one step of a [`TechniqueProjectile`] tells the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectileStep {
    /// Still flying; the caller may test its hit box against the targets.
    Flying,
    /// Its box is not on free ground (the tile test of `FUN_08009324` failed): the fade starts.
    Blocked,
    /// Its box left the bounds of the view in its direction: removed at once (`FUN_08019B7C`).
    OutOfBounds,
    /// Fading after a hit or a block.
    Fading,
    /// Removed. This is returned on the step that ends the fade, and on every step after it.
    Expired,
}

/// The projectile of technique 7 (`FUN_080197B4`, a 100-byte object with its own vtable).
///
/// Confirmed from the code: it moves [`PROJECTILE_VELOCITY`] each frame, takes its hit box from
/// [`PROJECTILE_BOXES`] for its animation frame (the counter `+0x48 >> 3`, clamped to frames 2 and
/// 3 after frame 3), and is removed when it leaves the bounds or when its box is not free ground.
/// After a hit or a block it fades for [`PROJECTILE_FADE_FRAMES`] frames without moving. There is
/// no lifetime timer: the update has no counter other than the animation counter.
///
/// Not ported: the spawn point (`FUN_0800FF44` takes the player's box edge or centre, see the doc),
/// the spawn gate (`FUN_080116FC` over the object pool must be at least 0x100), the bounds object
/// and the tile bitmap, which are the caller's `is_free` and `in_bounds` closures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TechniqueProjectile {
    /// Position in 8.8 fixed point (`+0x20` / `+0x24`).
    pos: (i32, i32),
    /// Facing index 0..=3 (the owner's `+0x10`).
    facing: u8,
    /// The animation counter (`+0x48`), incremented each flying step.
    count: u32,
    phase: ProjectilePhase,
}

impl TechniqueProjectile {
    /// A projectile at `origin_px` (whole pixels) flying in `facing`. `None` when the facing is
    /// above 3.
    pub fn spawn(origin_px: (i32, i32), facing: u8) -> Option<Self> {
        if usize::from(facing) >= PROJECTILE_VELOCITY.len() {
            return None;
        }
        Some(Self {
            pos: (origin_px.0.wrapping_mul(256), origin_px.1.wrapping_mul(256)),
            facing,
            count: 0,
            phase: ProjectilePhase::Flying,
        })
    }

    /// The facing index.
    pub fn facing(&self) -> u8 {
        self.facing
    }

    /// The current phase.
    pub fn phase(&self) -> ProjectilePhase {
        self.phase
    }

    /// The position in whole pixels (floor of the 8.8 value).
    pub fn pixel_pos(&self) -> (i32, i32) {
        (self.pos.0 >> 8, self.pos.1 >> 8)
    }

    /// The animation index for a post-increment counter (`FUN_08019888`): `count >> 3` while it is
    /// at most 3, then 3 on odd and 2 on even values.
    pub fn anim_index(count: u32) -> usize {
        let index = count >> 3;
        if index <= 3 {
            usize::try_from(index).unwrap_or(0)
        } else if index % 2 == 1 {
            3
        } else {
            2
        }
    }

    /// The hit box at the current position and animation frame.
    pub fn hitbox(&self) -> HitBox {
        let (x, y) = self.pixel_pos();
        let boxes = PROJECTILE_BOXES
            .get(usize::from(self.facing))
            .copied()
            .unwrap_or([[0; 4]; 4]);
        let frame = boxes
            .get(Self::anim_index(self.count))
            .copied()
            .unwrap_or([0; 4]);
        let x0 = x - i32::from(frame[0]);
        let y0 = y - i32::from(frame[1]);
        HitBox {
            x0,
            y0,
            x1: x0 + i32::from(frame[2]),
            y1: y0 + i32::from(frame[3]),
        }
    }

    /// The animation frame drawn now: the frame of this facing at [`TechniqueProjectile::anim_index`].
    /// `None` when the facing is above 3.
    pub fn frame(&self) -> Option<ProjectileFrame> {
        PROJECTILE_FRAMES
            .get(usize::from(self.facing))?
            .get(Self::anim_index(self.count))
            .copied()
    }

    /// Marks that the projectile hit a target. The next [`TechniqueProjectile::step`] starts the
    /// fade without moving. Has no effect unless the projectile is flying.
    pub fn mark_hit(&mut self) {
        if self.phase == ProjectilePhase::Flying {
            self.phase = ProjectilePhase::Hit;
        }
    }

    /// Advances one frame. `is_free` tells whether a box lies on free ground, and `in_bounds`
    /// whether it lies inside the view in the projectile's direction. The order is the game's:
    /// move, bounds (removal), ground (fade), then the caller tests the hit box.
    pub fn step(
        &mut self,
        is_free: impl Fn(HitBox) -> bool,
        in_bounds: impl Fn(HitBox) -> bool,
    ) -> ProjectileStep {
        match self.phase {
            ProjectilePhase::Done => ProjectileStep::Expired,
            ProjectilePhase::Fading(left) => self.fade(left),
            ProjectilePhase::Hit => {
                self.phase = ProjectilePhase::Fading(PROJECTILE_FADE_FRAMES - 1);
                ProjectileStep::Fading
            }
            ProjectilePhase::Flying => {
                let Some(velocity) = PROJECTILE_VELOCITY.get(usize::from(self.facing)) else {
                    self.phase = ProjectilePhase::Done;
                    return ProjectileStep::Expired;
                };
                self.pos.0 = self.pos.0.wrapping_add(velocity.0);
                self.pos.1 = self.pos.1.wrapping_add(velocity.1);
                self.count = self.count.wrapping_add(1);
                let line = self.hitbox();
                if !in_bounds(line) {
                    self.phase = ProjectilePhase::Done;
                    return ProjectileStep::OutOfBounds;
                }
                if !is_free(line) {
                    self.phase = ProjectilePhase::Fading(PROJECTILE_FADE_FRAMES - 1);
                    return ProjectileStep::Blocked;
                }
                ProjectileStep::Flying
            }
        }
    }

    fn fade(&mut self, left: u8) -> ProjectileStep {
        if left <= 1 {
            self.phase = ProjectilePhase::Done;
            ProjectileStep::Expired
        } else {
            self.phase = ProjectilePhase::Fading(left - 1);
            ProjectileStep::Fading
        }
    }
}

/// What one step of an action tells the caller to show and do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionFrame {
    /// Animation frame within the action's sprite animation (0..=4 while charging, 0 after a
    /// fire). Which animation slot this indexes is open for the blast.
    pub anim_frame: u8,
    /// True on the step that creates the blast projectile (frame 0x10).
    pub spawn_blast: bool,
    /// Ki paid on this step (zero unless a fire happened).
    pub paid_ki: u32,
    /// True when B was released at or after frame 0x28: the action ends and the caller returns
    /// to its default state.
    pub finished: bool,
}

/// The state of one charged Ki blast action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KiBlastAction {
    frame: u16,
}

impl KiBlastAction {
    /// A fresh action (frame 0). The first [`KiBlastAction::step`] makes it frame 1.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current frame counter (the routine's controller `+0x12`).
    pub fn frame(&self) -> u16 {
        self.frame
    }

    /// Advances one frame.
    ///
    /// `cost_scale` is the record's Ki cost scale (`+0x56`, [`KI_SCALE_ONE`] is 1.0).
    /// `active_blasts` is the number of blasts already live (`param_1+8`). The paying test is
    /// `ki >= cost_scale * 160 >> 4` (`0x080134B8`), and the cost is taken with `0x08013598`.
    pub fn step(
        &mut self,
        input: &GameInput,
        stats: &mut PlayerStats,
        cost_scale: u8,
        active_blasts: u8,
    ) -> ActionFrame {
        self.frame = self.frame.wrapping_add(1);
        let mut out = ActionFrame {
            anim_frame: 0,
            spawn_blast: false,
            paid_ki: 0,
            finished: false,
        };
        if self.frame < BLAST_FIRE_FRAME {
            out.anim_frame = u8::try_from(self.frame >> BLAST_ANIM_SHIFT).unwrap_or(0);
            out.spawn_blast = self.frame == BLAST_SPAWN_FRAME;
            return out;
        }
        if !input.held(GameButton::B) {
            out.finished = true;
            return out;
        }
        if active_blasts < BLAST_MAX_ACTIVE {
            let cost = ki_cost(KI_BLAST_COST, cost_scale);
            if stats.can_pay_ki(cost) {
                stats.pay_ki(cost);
                out.paid_ki = cost;
                self.frame = 0;
            }
        }
        out
    }

    /// The Ki cost of one blast at the default scale (160).
    pub fn default_cost() -> u32 {
        ki_cost(KI_BLAST_COST, KI_SCALE_ONE)
    }
}

/// The field button roles. Each role was read from the walk state `0x08012DEE` (its press-edge word
/// `+4`: bit 0 = A, bit 1 = B) and from the L / R handlers (bit 9 = L, bit 8 = R, the bit order of
/// [`GameButton`]). Confirmed in the emulator (see `docs/re/player-actions.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldAction {
    /// A: the front-point query `0x08012A24` (talk, examine). Not an attack.
    Talk,
    /// B alone: fire the selected technique (`0x08012B5E`, technique list entry `sel`).
    Technique,
    /// L: move the selected technique to the next list entry (`FUN_08013B34`).
    CycleTechnique,
    /// B while R is held: start the Ki hold drain (`0x08012BC6`, sub-object `0x0801DFE0`).
    HoldDrain,
}

/// Which button does what in the field. Only the roles above are confirmed; the press edge of
/// any other button starts nothing that was found.
pub struct FieldButtons;

impl FieldButtons {
    /// The talk / examine button.
    pub const TALK: GameButton = GameButton::A;
    /// The technique button (B alone) and the hold-drain button (B with [`Self::HOLD_MODIFIER`]).
    pub const TECHNIQUE: GameButton = GameButton::B;
    /// The technique selector.
    pub const CYCLE: GameButton = GameButton::L;
    /// Held with B to start the hold drain. Held alone it enters a state that does nothing visible.
    pub const HOLD_MODIFIER: GameButton = GameButton::R;

    /// The action started by a press edge of `button`, given the held state in `input`. `None`
    /// when the press starts nothing or `button` is not a field button.
    pub fn press_action(input: &GameInput, button: GameButton) -> Option<FieldAction> {
        if !input.just_pressed(button) {
            return None;
        }
        match button {
            GameButton::A => Some(FieldAction::Talk),
            GameButton::B if input.held(Self::HOLD_MODIFIER) => Some(FieldAction::HoldDrain),
            GameButton::B => Some(FieldAction::Technique),
            GameButton::L => Some(FieldAction::CycleTechnique),
            _ => None,
        }
    }
}

/// The next technique selection after one L press (`FUN_08013B34`, confirmed): `sel + 1`, or 0
/// when that reaches `count`. A count of 0 leaves the selection at 0 (the routine returns without
/// writing). Live emulator values: `sel` goes 0 -> 1 on the first press and 1 -> 2 on the second,
/// with `count` 3.
pub fn cycle_selection(selected: u8, count: u8) -> u8 {
    if count == 0 {
        return 0;
    }
    let next = selected.wrapping_add(1);
    if next >= count { 0 } else { next }
}

/// Goku's technique list as it was in the live record (`+0x0D`, count `+0x0C`), read from the
/// IWRAM snapshot at frame 9600. The template entry 0 list is `[7, 20, 15, 14]`, so the live list
/// differs; the cause is not identified.
pub const LIVE_TECHNIQUE_LIST: [u8; 3] = [7, 15, 14];

/// Frame at which the wind-up of technique 7 shows its effect (`FUN_08019858`, confirmed call).
pub const TECHNIQUE_EFFECT_FRAME: u16 = 0x10;
/// The wind-up ends at this frame (`uVar1 < 0x28` is the wind-up branch of `0x0801AF3C`).
pub const TECHNIQUE_WINDUP_FRAMES: u16 = 0x28;

/// One frame of a [`TechniqueWindup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindupFrame {
    /// The wind-up frame counter after this step (1 on the first step).
    pub frame: u16,
    /// True on the step that starts the effect (frame 0x10).
    pub effect: bool,
    /// True on the step that leaves the state (frame 0x28). The flag at `+4` of the wind-up object
    /// was 0 in every run, so no re-fire happened.
    pub finished: bool,
}

/// The state entered by the selected technique 7 (the 5 Ki technique that B fires for Goku with
/// the selection at 0). Confirmed: the entry function `0x08019F72` pays
/// `ki_cost(ki_fraction_cost(max), scale)` through `0x08013598`, then the state `0x0801AF3C` runs
/// for 40 steps. The emulator run pressed B at frame 9200: Ki went 90 -> 85 at frame 9201, and
/// `0x0801AF3C` ran on frames 9202 to 9241 (40 calls).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TechniqueWindup {
    frame: u16,
}

impl TechniqueWindup {
    /// Starts technique 7 on a press of B. Pays the fraction-of-max cost, scaled by the record's
    /// cost scale (`+0x56`). Returns `None` and pays nothing when Ki is short.
    pub fn start(stats: &mut PlayerStats, cost_scale: u8) -> Option<Self> {
        let cost = ki_cost(ki_fraction_cost(stats.max_ki), cost_scale);
        if !stats.can_pay_ki(cost) {
            return None;
        }
        stats.pay_ki(cost);
        Some(Self { frame: 0 })
    }

    /// The current frame counter.
    pub fn frame(&self) -> u16 {
        self.frame
    }

    /// Advances one frame. The button is not read: the state ends on its own at frame 0x28.
    pub fn step(&mut self) -> WindupFrame {
        self.frame = self.frame.wrapping_add(1);
        WindupFrame {
            frame: self.frame,
            effect: self.frame == TECHNIQUE_EFFECT_FRAME,
            finished: self.frame >= TECHNIQUE_WINDUP_FRAMES,
        }
    }
}

/// Per-frame increment of the hold drain's 16.16 accumulator at the record's second scale 0x10
/// (`DAT_08012D20 = 0x3277`, read from the ROM; the rate is `0x3277 * scale >> 4`).
pub const HOLD_DRAIN_RATE: u32 = 0x3277;

/// The Ki hold drain of R + B (`0x08012BC6`). Each frame the accumulator gains the rate, the
/// whole part (`>> 16`) is taken from Ki through `0x08013504`, and the fraction is kept. About one
/// Ki per five frames at scale 0x10.
///
/// Confirmed in the emulator: holding R and B from frame 9300 (B from 9320) took Ki 90 -> 74 over
/// the 84 frames from 9322 to 9405, which this model gives exactly. The state outlived the hold
/// by about 25 frames; what ends it is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KiHoldDrain {
    accumulator: u32,
}

impl KiHoldDrain {
    /// A fresh drain with an empty accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// The fraction kept from the last step (`0..0x10000`).
    pub fn accumulator(&self) -> u32 {
        self.accumulator
    }

    /// Advances one frame and returns the Ki taken. `rate_scale` is the record's second scale
    /// (`+0x57`, 0x10 = 1.0). Ki never goes below 0.
    pub fn step(&mut self, stats: &mut PlayerStats, rate_scale: u8) -> u16 {
        let rate = HOLD_DRAIN_RATE.wrapping_mul(u32::from(rate_scale)) >> 4;
        let total = self.accumulator.wrapping_add(rate);
        self.accumulator = total & 0xFFFF;
        let taken = u16::try_from(total >> 16).unwrap_or(u16::MAX);
        stats.ki = stats.ki.saturating_sub(taken);
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActionFrame, BLAST_FIRE_FRAME, BLAST_SPAWN_FRAME, KiBlastAction, Projectile,
        blast_slot_target, ease_blast_toward,
    };
    use crate::combat::PlayerStats;
    use crate::input::{GameButton, GameInput};

    fn stats(ki: u16) -> PlayerStats {
        PlayerStats {
            hp: 135,
            max_hp: 135,
            ki,
            max_ki: 200,
            exp: 0,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        }
    }

    fn held(button: GameButton) -> GameInput {
        GameInput::from_current_bits(button.mask())
    }

    fn charge(
        action: &mut KiBlastAction,
        input: &GameInput,
        record: &mut PlayerStats,
        frames: u16,
    ) -> Vec<ActionFrame> {
        (0..frames)
            .map(|_| action.step(input, record, 0x10, 0))
            .collect()
    }

    #[test]
    fn charge_animates_by_eighths_and_spawns_once_at_frame_16() {
        let mut action = KiBlastAction::new();
        let mut record = stats(200);
        let input = held(GameButton::B);
        let frames = charge(&mut action, &input, &mut record, BLAST_FIRE_FRAME - 1);

        for (index, frame) in frames.iter().enumerate() {
            let counter = index as u16 + 1;
            assert_eq!(usize::from(frame.anim_frame), usize::from(counter >> 3));
            assert_eq!(frame.spawn_blast, counter == BLAST_SPAWN_FRAME);
            assert_eq!(frame.paid_ki, 0);
            assert!(!frame.finished);
        }
        assert_eq!(record.ki, 200, "charging alone costs nothing");
    }

    #[test]
    fn fire_pays_160_at_frame_40_and_restarts_the_count() {
        let mut action = KiBlastAction::new();
        let mut record = stats(200);
        let input = held(GameButton::B);
        charge(&mut action, &input, &mut record, BLAST_FIRE_FRAME - 1);

        let fire = action.step(&input, &mut record, 0x10, 0);
        assert_eq!(fire.paid_ki, 160);
        assert_eq!(fire.anim_frame, 0);
        assert_eq!(record.ki, 40);
        assert_eq!(action.frame(), 0);

        let next = action.step(&input, &mut record, 0x10, 1);
        assert_eq!(next.anim_frame, 0);
        assert!(!next.spawn_blast);
        assert_eq!(action.frame(), 1);
    }

    #[test]
    fn no_fire_without_enough_ki_and_the_count_keeps_running() {
        let mut action = KiBlastAction::new();
        let mut record = stats(90);
        let input = held(GameButton::B);
        charge(&mut action, &input, &mut record, BLAST_FIRE_FRAME);
        let frame = action.step(&input, &mut record, 0x10, 0);
        assert_eq!(frame.paid_ki, 0);
        assert_eq!(record.ki, 90);
        assert_eq!(action.frame(), BLAST_FIRE_FRAME + 1);
    }

    #[test]
    fn no_fire_with_three_blasts_live() {
        let mut action = KiBlastAction::new();
        let mut record = stats(200);
        let input = held(GameButton::B);
        charge(&mut action, &input, &mut record, BLAST_FIRE_FRAME - 1);
        let frame = action.step(&input, &mut record, 0x10, 3);
        assert_eq!(frame.paid_ki, 0);
        assert_eq!(record.ki, 200);
    }

    #[test]
    fn release_after_frame_40_finishes_without_paying() {
        let mut action = KiBlastAction::new();
        let mut record = stats(200);
        charge(
            &mut action,
            &held(GameButton::B),
            &mut record,
            BLAST_FIRE_FRAME - 1,
        );
        let frame = action.step(&GameInput::default(), &mut record, 0x10, 0);
        assert!(frame.finished);
        assert_eq!(frame.paid_ki, 0);
        assert_eq!(record.ki, 200);
    }

    #[test]
    fn release_before_frame_40_does_not_end_the_charge() {
        let mut action = KiBlastAction::new();
        let mut record = stats(200);
        let frame = action.step(&GameInput::default(), &mut record, 0x10, 0);
        assert!(!frame.finished);
    }

    #[test]
    fn cost_scales_with_the_record_scale() {
        let mut action = KiBlastAction::new();
        let mut record = stats(200);
        let input = held(GameButton::B);
        charge(&mut action, &input, &mut record, BLAST_FIRE_FRAME - 1);
        let fire = action.step(&input, &mut record, 0x08, 0);
        assert_eq!(fire.paid_ki, 80);
        assert_eq!(record.ki, 120);
        assert_eq!(KiBlastAction::default_cost(), 160);
    }

    #[test]
    fn blast_slot_offsets_match_the_rom_table() {
        assert_eq!(blast_slot_target((100, 50), 0, 0), Some((74, 67)));
        assert_eq!(blast_slot_target((100, 50), 1, 2), Some((96, 18)));
        assert_eq!(blast_slot_target((100, 50), 3, 1), Some((132, 76)));
        assert_eq!(blast_slot_target((100, 50), 4, 0), None);
        assert_eq!(blast_slot_target((100, 50), 0, 3), None);
    }

    #[test]
    fn one_ease_step_moves_a_thirty_second_of_the_way() {
        assert_eq!(ease_blast_toward((0, 0), (10, 0)), (80, 0));
        assert_eq!(ease_blast_toward((2560, 0), (10, 0)), (2560, 0));
    }

    #[test]
    fn projectile_settles_on_its_slot_in_front_of_the_player() {
        let mut blast = Projectile::new((0, 0), 0);
        for _ in 0..300 {
            assert!(blast.step((100, 50), 0));
        }
        let target = blast_slot_target((100, 50), 0, 0).unwrap_or((0, 0));
        assert!((blast.pos.0 - target.0 * 256).abs() < 32);
        assert!((blast.pos.1 - target.1 * 256).abs() < 32);
        let (px, py) = blast.pixel_pos();
        assert!((px - target.0).abs() <= 1);
        assert!((py - target.1).abs() <= 1);
    }

    #[test]
    fn projectile_follows_the_player_when_the_player_moves() {
        let mut blast = Projectile::new((7424, 3328), 1);
        assert!(blast.step((100, 50), 0));
        let before = blast.pos;
        for _ in 0..400 {
            blast.step((120, 50), 0);
        }
        assert!(blast.pos.0 > before.0);
        let target = blast_slot_target((120, 50), 0, 1).unwrap_or((0, 0));
        assert!((blast.pos.0 - target.0 * 256).abs() < 32);
    }

    #[test]
    fn projectile_rejects_an_invalid_facing_without_moving() {
        let mut blast = Projectile::new((5, 6), 0);
        assert!(!blast.step((100, 50), 4));
        assert_eq!(blast.pos, (5, 6));
    }
}

#[cfg(test)]
mod field_tests {
    use super::{
        FieldAction, FieldButtons, KiHoldDrain, LIVE_TECHNIQUE_LIST, TECHNIQUE_EFFECT_FRAME,
        TECHNIQUE_WINDUP_FRAMES, TechniqueWindup, cycle_selection,
    };
    use crate::combat::PlayerStats;
    use crate::input::{GameButton, GameInput};

    fn stats(ki: u16, max_ki: u16) -> PlayerStats {
        PlayerStats {
            hp: 135,
            max_hp: 135,
            ki,
            max_ki,
            exp: 0,
            strength: 27,
            endurance: 27,
            power: 26,
            speed: 50,
            stat_points: 0,
        }
    }

    /// Input where `mask` was pressed this frame (press edges are set, the held word has them too).
    fn pressed(mask: u16) -> GameInput {
        let mut input = GameInput::default();
        input.advance(mask);
        input
    }

    #[test]
    fn a_talks_b_fires_the_technique_and_l_cycles_it() {
        let a = pressed(GameButton::A.mask());
        assert_eq!(
            FieldButtons::press_action(&a, FieldButtons::TALK),
            Some(FieldAction::Talk)
        );
        let b = pressed(GameButton::B.mask());
        assert_eq!(
            FieldButtons::press_action(&b, FieldButtons::TECHNIQUE),
            Some(FieldAction::Technique)
        );
        let l = pressed(GameButton::L.mask());
        assert_eq!(
            FieldButtons::press_action(&l, FieldButtons::CYCLE),
            Some(FieldAction::CycleTechnique)
        );
    }

    #[test]
    fn b_with_r_held_starts_the_hold_drain_and_r_alone_starts_nothing() {
        let both = pressed(GameButton::B.mask() | GameButton::R.mask());
        assert_eq!(
            FieldButtons::press_action(&both, GameButton::B),
            Some(FieldAction::HoldDrain)
        );
        let r = pressed(GameButton::R.mask());
        assert_eq!(FieldButtons::press_action(&r, GameButton::R), None);
    }

    #[test]
    fn a_held_button_is_not_a_new_press() {
        let mut input = pressed(GameButton::B.mask());
        input.advance(GameButton::B.mask());
        assert_eq!(
            FieldButtons::press_action(&input, GameButton::B),
            None,
            "B still held is not a press edge"
        );
    }

    #[test]
    fn selection_cycles_through_the_live_list_and_wraps() {
        let count = u8::try_from(LIVE_TECHNIQUE_LIST.len()).unwrap_or(0);
        assert_eq!(cycle_selection(0, count), 1);
        assert_eq!(cycle_selection(1, count), 2);
        assert_eq!(cycle_selection(2, count), 0);
        assert_eq!(cycle_selection(0, 0), 0);
        assert_eq!(cycle_selection(0, 1), 0);
    }

    #[test]
    fn live_list_starts_with_technique_seven() {
        assert_eq!(LIVE_TECHNIQUE_LIST[0], 7);
    }

    #[test]
    fn technique_costs_five_ki_from_ninety_and_pays_before_the_wind_up() {
        let mut record = stats(90, 90);
        let windup = TechniqueWindup::start(&mut record, 0x10);
        assert!(windup.is_some());
        assert_eq!(record.ki, 85, "emulator: Ki 90 -> 85 on the frame after B");
    }

    #[test]
    fn technique_refuses_when_ki_is_short() {
        let mut record = stats(4, 90);
        assert_eq!(TechniqueWindup::start(&mut record, 0x10), None);
        assert_eq!(record.ki, 4);
    }

    #[test]
    fn wind_up_has_its_effect_at_16_and_ends_at_40_steps() {
        let mut record = stats(90, 90);
        let mut windup = TechniqueWindup::start(&mut record, 0x10)
            .unwrap_or_else(|| unreachable!("90 Ki pays the 5 Ki technique"));
        let mut steps = 0_u16;
        loop {
            let frame = windup.step();
            steps += 1;
            assert_eq!(frame.frame, steps);
            assert_eq!(frame.effect, steps == TECHNIQUE_EFFECT_FRAME);
            if frame.finished {
                break;
            }
            assert!(steps < TECHNIQUE_WINDUP_FRAMES, "must finish by step 40");
        }
        assert_eq!(
            steps, 40,
            "emulator: 0x0801AF3C ran 40 times, frames 9202-9241"
        );
        assert_eq!(record.ki, 85, "the wind-up itself pays nothing more");
    }

    #[test]
    fn hold_drain_first_takes_one_ki_on_the_sixth_frame() {
        let mut record = stats(90, 90);
        let mut drain = KiHoldDrain::new();
        let early: u16 = (0..5).map(|_| drain.step(&mut record, 0x10)).sum();
        assert_eq!(early, 0, "5 frames give 5 * 0x3277 < 0x10000");
        assert_eq!(record.ki, 90);
        assert_eq!(drain.step(&mut record, 0x10), 1, "the 6th frame carries");
        assert_eq!(record.ki, 89);
        assert_eq!(drain.accumulator(), 6 * 0x3277 - 0x10000);
    }

    #[test]
    fn hold_drain_over_84_frames_takes_16_ki_as_in_the_emulator() {
        let mut record = stats(90, 90);
        let mut drain = KiHoldDrain::new();
        for _ in 0..84 {
            drain.step(&mut record, 0x10);
        }
        assert_eq!(record.ki, 74, "emulator: Ki 90 -> 74 over frames 9322-9405");
    }

    #[test]
    fn hold_drain_stops_at_zero_ki() {
        let mut record = stats(1, 90);
        let mut drain = KiHoldDrain::new();
        for _ in 0..50 {
            drain.step(&mut record, 0x10);
        }
        assert_eq!(record.ki, 0);
    }
}

#[cfg(test)]
mod technique_projectile_tests {
    use super::{
        PROJECTILE_FADE_FRAMES, ProjectileStep, TECHNIQUE_BLAST_HIT, TECHNIQUE_EFFECT_FRAME,
        TechniqueProjectile, TechniqueWindup,
    };
    use crate::combat::{CombatTables, EnemyState, HitBox, HitResult, PlayerStats};
    use crate::object_types::CombatStats;
    use crate::rng::GameRng;

    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");

    fn tables() -> CombatTables {
        match CombatTables::from_json(COMBAT_JSON) {
            Ok(tables) => tables,
            Err(error) => panic!("combat.json must load: {error}"),
        }
    }

    fn goku_with_ki(ki: u16) -> PlayerStats {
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

    /// Steps until the projectile reports [`ProjectileStep::Expired`], returning every step
    /// including the last one.
    fn run_to_expiry(projectile: &mut TechniqueProjectile) -> Vec<ProjectileStep> {
        let mut steps = Vec::new();
        for _ in 0..64 {
            let step = projectile.step(|_| true, |_| true);
            steps.push(step);
            if step == ProjectileStep::Expired {
                return steps;
            }
        }
        panic!("the projectile did not expire within 64 steps");
    }

    #[test]
    fn technique_seven_effect_launches_a_projectile_that_flies_in_its_facing() {
        let mut stats = goku_with_ki(90);
        let Some(mut windup) = TechniqueWindup::start(&mut stats, 0x10) else {
            panic!("ki 90 pays technique 7");
        };
        let mut launched = None;
        for _ in 0..TECHNIQUE_EFFECT_FRAME {
            if windup.step().effect {
                launched = TechniqueProjectile::spawn((100, 50), 2);
            }
        }
        let Some(mut projectile) = launched else {
            panic!("the effect frame must launch the projectile");
        };
        for _ in 0..10 {
            assert_eq!(projectile.step(|_| true, |_| true), ProjectileStep::Flying);
        }
        assert_eq!(
            projectile.pixel_pos(),
            (70, 50),
            "facing 2 moves -3 px per frame in x"
        );

        let mut down = TechniqueProjectile::spawn((100, 50), 0).expect("facing 0");
        let mut up = TechniqueProjectile::spawn((100, 50), 1).expect("facing 1");
        let mut right = TechniqueProjectile::spawn((100, 50), 3).expect("facing 3");
        for _ in 0..4 {
            down.step(|_| true, |_| true);
            up.step(|_| true, |_| true);
            right.step(|_| true, |_| true);
        }
        assert_eq!(down.pixel_pos(), (100, 62));
        assert_eq!(up.pixel_pos(), (100, 38));
        assert_eq!(right.pixel_pos(), (112, 50));
        assert!(TechniqueProjectile::spawn((0, 0), 4).is_none());
    }

    #[test]
    fn projectile_expires_after_sixteen_frames_when_blocked_or_hit() {
        let mut blocked = TechniqueProjectile::spawn((100, 50), 3).expect("facing 3");
        assert_eq!(blocked.step(|_| false, |_| true), ProjectileStep::Blocked);
        let steps = run_to_expiry(&mut blocked);
        assert_eq!(steps.len() + 1, usize::from(PROJECTILE_FADE_FRAMES));

        let mut hit = TechniqueProjectile::spawn((100, 50), 3).expect("facing 3");
        for _ in 0..5 {
            hit.step(|_| true, |_| true);
        }
        hit.mark_hit();
        let before = hit.pixel_pos();
        assert_eq!(hit.step(|_| true, |_| true), ProjectileStep::Fading);
        assert_eq!(hit.pixel_pos(), before, "a hit projectile stops");
        let steps = run_to_expiry(&mut hit);
        assert_eq!(steps.len() + 1, usize::from(PROJECTILE_FADE_FRAMES));
    }

    #[test]
    fn projectile_is_removed_at_once_when_it_leaves_the_bounds() {
        let mut projectile = TechniqueProjectile::spawn((0, 0), 2).expect("facing 2");
        assert_eq!(
            projectile.step(|_| true, |_| false),
            ProjectileStep::OutOfBounds
        );
        assert_eq!(projectile.step(|_| true, |_| true), ProjectileStep::Expired);
    }

    #[test]
    fn hit_box_follows_the_animation_frame() {
        let projectile = TechniqueProjectile::spawn((100, 50), 2).expect("facing 2");
        assert_eq!(
            projectile.hitbox(),
            HitBox {
                x0: 92,
                y0: 42,
                x1: 108,
                y1: 58
            }
        );
        assert_eq!(TechniqueProjectile::anim_index(1), 0);
        assert_eq!(TechniqueProjectile::anim_index(8), 1);
        assert_eq!(TechniqueProjectile::anim_index(24), 3);
        assert_eq!(TechniqueProjectile::anim_index(32), 2);
        assert_eq!(TechniqueProjectile::anim_index(40), 3);
    }

    #[test]
    fn projectile_overlapping_an_enemy_deals_the_formula_damage_and_defeats_at_zero() {
        let tables = tables();
        let attacker = CombatStats {
            stat_0d: 0,
            stat_0e: 27,
            stat_0f: 0,
            stat_10: 0,
            stat_11: 0,
        };
        let target = CombatStats {
            stat_0d: 0,
            stat_0e: 0,
            stat_0f: 27,
            stat_10: 0,
            stat_11: 0x80,
        };
        let enemy_box = HitBox {
            x0: 110,
            y0: 40,
            x1: 130,
            y1: 60,
        };
        let Some(mut enemy) = EnemyState::spawn(60) else {
            panic!("counter_max 60 fits");
        };
        assert_eq!(enemy.hp, 60 << 10);

        let Some(mut projectile) = TechniqueProjectile::spawn((100, 50), 3) else {
            panic!("facing 3 is valid");
        };
        let mut overlap_frame = None;
        for frame in 1..=20 {
            assert_eq!(projectile.step(|_| true, |_| true), ProjectileStep::Flying);
            if projectile.hitbox().overlaps(&enemy_box) {
                overlap_frame = Some(frame);
                break;
            }
        }
        assert_eq!(overlap_frame, Some(1));
        projectile.mark_hit();

        // Formula by hand, variance 0: T = 38 (offence 27), scaled 900, damage 38 * 900 = 34200,
        // hit = (0x80 * 34200 + 0x7F) >> 7 = 34200 in counter units.
        let outcome = tables.resolve_hit(&attacker, &target, TECHNIQUE_BLAST_HIT, false, 0);
        assert_eq!(outcome.damage, 34_200);
        assert_eq!(outcome.hit, 34_200);

        assert_eq!(
            enemy.apply_hit(outcome.hit),
            HitResult::Damaged {
                remaining: 61_440 - 34_200
            }
        );
        assert_eq!(enemy.apply_hit(outcome.hit), HitResult::Defeated);
        assert!(enemy.is_defeated());
        assert_eq!(enemy.hp, 0);
        assert_eq!(enemy.apply_hit(outcome.hit), HitResult::Ignored);

        let mut rng = GameRng::from_state(1, 2);
        let Some(mut fresh) = EnemyState::spawn(60) else {
            panic!("counter_max 60 fits");
        };
        let (strike, result) = tables.strike_enemy(
            &attacker,
            0,
            &target,
            TECHNIQUE_BLAST_HIT,
            &mut rng,
            &mut fresh,
        );
        assert_eq!(
            result,
            HitResult::Damaged {
                remaining: 61_440 - strike.hit
            }
        );

        let mut record = match tables.new_game_record(0) {
            Ok(record) => record,
            Err(error) => panic!("template 0: {error}"),
        };
        let start_exp = record.exp;
        let Some(character) = tables.character(2).copied() else {
            panic!("character 2 is in the table");
        };
        let xp_reward = 40;
        let levelled = tables.gain_experience(&mut record, character, xp_reward, &mut rng);
        assert_eq!(levelled, None, "40 XP does not reach level 61");
        assert_eq!(record.exp, start_exp + xp_reward);
        assert_eq!(tables.level_from_xp(record.exp), 60);
    }
}

#[cfg(test)]
mod projectile_frame_tests {
    use super::{PROJECTILE_FRAMES, ProjectileFrame, TechniqueProjectile};
    use crate::png::decode_indexed_png;

    /// Every frame file the table names, as the extractor wrote it.
    const FRAME_FILES: [(&str, &[u8]); 8] = [
        (
            "frames/0871300c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871300c.png"),
        ),
        (
            "frames/0871310c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871310c.png"),
        ),
        (
            "frames/0871320c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871320c.png"),
        ),
        (
            "frames/0871328c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871328c.png"),
        ),
        (
            "frames/0871330c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871330c.png"),
        ),
        (
            "frames/0871340c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871340c.png"),
        ),
        (
            "frames/0871350c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871350c.png"),
        ),
        (
            "frames/0871358c.png",
            include_bytes!("../../../assets/sprites/projectiles/frames/0871358c.png"),
        ),
    ];

    fn file_bytes(frame: ProjectileFrame) -> Option<&'static [u8]> {
        FRAME_FILES
            .iter()
            .find(|(name, _)| *name == frame.file)
            .map(|(_, bytes)| *bytes)
    }

    #[test]
    fn every_projectile_frame_is_a_png_of_its_size() {
        for row in PROJECTILE_FRAMES {
            for frame in row {
                let Some(bytes) = file_bytes(frame) else {
                    panic!("no file for {}", frame.file);
                };
                let decoded = decode_indexed_png(bytes).expect("frame PNG decodes");
                assert_eq!(decoded.width as usize, frame.width, "{}", frame.file);
                assert_eq!(decoded.height as usize, frame.height, "{}", frame.file);
                assert_eq!(decoded.pixels.len(), frame.width * frame.height);
            }
        }
    }

    #[test]
    fn frames_follow_the_animation_counter() {
        let mut projectile = TechniqueProjectile::spawn((100, 50), 2).expect("facing 2");
        assert_eq!(projectile.frame(), Some(PROJECTILE_FRAMES[2][0]));
        projectile.count = 8;
        assert_eq!(projectile.frame(), Some(PROJECTILE_FRAMES[2][1]));
        assert_eq!(
            projectile.frame().map(|frame| frame.pixels_address),
            Some(0x0871_310C)
        );
        projectile.count = 32;
        assert_eq!(projectile.frame(), Some(PROJECTILE_FRAMES[2][2]));
    }
}
