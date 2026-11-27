//! Object behaviour trees: the component roots that a field object runs, loaded from the
//! `object_sprites.components` key of `rom-content.json` and stepped one frame at a time.
//! Node semantics, predicates and evidence are in `docs/re/behaviour-actions.md`.
//!
//! Only the confirmed semantics are implemented. A leaf, gate or node whose body is not decoded
//! becomes `Unported`: it never finishes, its child (if any) never runs, and its name is reported
//! on every step that reaches it.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::{Display, Formatter};

use serde::Deserialize;

use crate::combat::{HitDescriptor, TIER_ATTACK_HIT};
use crate::fixed_math::div_rem;
use crate::rng::GameRng;

/// Owner word that the one-shot write leaf (`0x0802968C`) sets, `owner[+0x1E4]`.
pub const WRITE_OWNER_OFFSET: u32 = 0x1E4;
/// Owner word the timer gate `0x0804ED98` reads, `owner[+0x1E8]`.
pub const TIMER_STAMP_OFFSET: u32 = 0x1E8;
/// Owner word the timer gate `0x0804EDB8` reads, `owner[+0x1EC]`.
pub const TIMER_STAMP_OFFSET_B: u32 = 0x1EC;
/// Owner word the timer gate `0x0804ED78` reads, `owner[+0x210]` (**confirmed** from its bytes). The exit of
/// the animation-step state (`0x08018820`) writes the frame time here.
pub const TIMER_STAMP_OFFSET_C: u32 = 0x210;
/// Owner word the animation-step state sets on enter and clears on exit, `owner[+0x1C8]` (**confirmed**).
pub const ANIM_STEP_FLAG_OFFSET: u32 = 0x1C8;
/// The animation argument of the animation-step state (`0x080187D4` and `0x080187F0` pass 7; **confirmed**).
pub const ANIM_STEP_ARG: u32 = 7;
/// The player's state object, the address the player-state gate compares `target[+0x14]` with
/// (`0x08029B58`, literal `0x08029BD8`; **confirmed**). It is the talk pose, confirmed by the emulator
/// watch of `+0x14` (see `player_states::TALK_OBJECT`).
pub const PLAYER_STATE_OBJECT: u32 = crate::player_states::TALK_OBJECT;
/// Volley timing from `0x0802F5C4`: one shot per period, a shot count, then a rest (confirmed
/// values; the phase, where the first shot falls, is inferred).
pub const VOLLEY_PERIOD: u32 = 120;
pub const VOLLEY_SHOTS: u32 = 8;
pub const VOLLEY_REST: u32 = 480;
/// The shot's spawn offset in 8.8 for the second choice: +0x1000 (16 px) in x and -0x800 (-8 px)
/// in y. Literal words of `FUN_0802F458` (`0x0802F5DC` = 0xFFFFF800, the 0x1000 is an immediate).
const VOLLEY_OFFSET_X: i32 = 0x1000;
const VOLLEY_OFFSET_Y: i32 = -0x800;
/// The shot's spawn choice is drawn with `GameRng::below(VOLLEY_CHOICE_THRESHOLD)`: choice 1 when the
/// draw is below the threshold. The threshold is half the 16-bit range (the draw of `FUN_0803FACC(2)`,
/// **inferred**).
const VOLLEY_CHOICE_THRESHOLD: u32 = 0x8000;

/// The spawn offset of one volley shot in 8.8 (`FUN_0802F458`). Choice 0 is (0, 0) and choice 1 is
/// (+16 px, -8 px); the offset is added to the owner's position (`owner+0x68`, `owner+0x69`), not to
/// its centre. The two offsets are **confirmed** from the literal values; that the draw
/// `FUN_0803FACC(2)` picks one of the two is **inferred**.
pub fn volley_spawn_offset(choice: u8) -> (i32, i32) {
    if choice == 0 {
        (0, 0)
    } else {
        (VOLLEY_OFFSET_X, VOLLEY_OFFSET_Y)
    }
}

/// Outcome of one [`EnemyProjectile::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemyProjectileStep {
    /// Still in flight.
    Flying,
    /// The lifetime ran out on this step (or the projectile had no lifetime). Every later step
    /// returns this again without moving.
    Expired,
}

/// A volley projectile after its spawn: a point at an 8.8 position moving at a fixed 8.8
/// velocity for a lifetime. The sprite, speed, lifetime, hitbox and damage of the real projectile
/// are **open** (the spawned object is a field object built by `FUN_0800F68C` from a 0x20-byte
/// record; its update and box are not decoded). The caller supplies the velocity and lifetime and
/// tests its own box against the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnemyProjectile {
    pos: (i32, i32),
    velocity: (i32, i32),
    frames_left: u16,
}

impl EnemyProjectile {
    /// A projectile spawned at `owner` (8.8) plus the offset of `choice`, flying at `velocity`
    /// (8.8 per frame) for `lifetime` frames.
    pub fn spawn(owner: (i32, i32), choice: u8, velocity: (i32, i32), lifetime: u16) -> Self {
        let (offset_x, offset_y) = volley_spawn_offset(choice);
        Self {
            pos: (
                owner.0.wrapping_add(offset_x),
                owner.1.wrapping_add(offset_y),
            ),
            velocity,
            frames_left: lifetime,
        }
    }

    /// The position in 8.8 fixed point.
    pub fn pos(&self) -> (i32, i32) {
        self.pos
    }

    /// The position in whole pixels (floor of the 8.8 value).
    pub fn pixel_pos(&self) -> (i32, i32) {
        (self.pos.0 >> 8, self.pos.1 >> 8)
    }

    /// Advances one frame: moves by the velocity and counts the lifetime down. Returns
    /// [`EnemyProjectileStep::Expired`] on the step that uses up the last frame.
    pub fn step(&mut self) -> EnemyProjectileStep {
        if self.frames_left == 0 {
            return EnemyProjectileStep::Expired;
        }
        self.pos.0 = self.pos.0.wrapping_add(self.velocity.0);
        self.pos.1 = self.pos.1.wrapping_add(self.velocity.1);
        self.frames_left -= 1;
        if self.frames_left == 0 {
            EnemyProjectileStep::Expired
        } else {
            EnemyProjectileStep::Flying
        }
    }
}

/// The world a behaviour tree acts on. The game types are not used here; positions are in the
/// units the predicates use (`own_center` and `target_center` are whole pixels).
pub trait ObjectContext {
    /// Centre of the owner's rectangle, in pixels.
    fn own_center(&self) -> (i32, i32);
    /// Centre of the target (the player, `*0x03001B94`), in pixels; `None` when there is no target.
    fn target_center(&self) -> Option<(i32, i32)>;
    /// The owner's rectangle `[x0, y0, x1, y1]` in pixels (`FUN_0800FE78`: sprite box plus position).
    fn own_box(&self) -> [i32; 4];
    /// The target's rectangle `[x0, y0, x1, y1]` in pixels; `None` when there is no target.
    fn target_box(&self) -> Option<[i32; 4]>;
    /// The game's RNG (`crates/formats/src/rng.rs`).
    fn rng(&mut self) -> &mut GameRng;
    /// The global frame counter (`global+4`); the unit is inferred to be frames.
    fn frame_time(&self) -> u32;
    /// True while the target (the player) is moving: the flag halfword the shot's end gate reads
    /// (**inferred**, see `GateKind::ShotEnd`).
    fn target_moving(&self) -> bool;
    /// Reads an owner word at `offset` (the offset is the object's byte offset).
    fn owner_word(&self, offset: u32) -> u32;
    /// Writes an owner word at `offset`.
    fn set_owner_word(&mut self, offset: u32, value: u32);
    /// Spawns a volley projectile at the owner's position plus `volley_spawn_offset(choice)`.
    fn spawn_projectile(&mut self, choice: u8);
    /// The contact drain of one frame (`FUN_08029902`): applies one hit to the player when it can land
    /// (player gate set, HP at least 1, frame on the 64-frame mask). Returns true when no hit can land,
    /// which is the leaf's finish (`1` in the decompile).
    fn contact_drain(&mut self) -> bool;
    /// Sets the owner's velocity in 24.8 units.
    fn set_velocity(&mut self, velocity: (i32, i32));
    /// The owner's footprint `[x0, y0, x1, y1]` in pixels: the position plus the footprint bytes
    /// `+0x19C` (width) and `+0x19D` (height), as `FUN_0800FDFA` builds it.
    fn own_footprint(&self) -> [i32; 4];
    /// True when the proximity target (the object at `DAT_0802A004`, the player) has `+0x1CC` set. The object
    /// proximity gate `0x08029ED8` returns 0 without it (**confirmed** from the decompile).
    fn proximity_target_active(&self) -> bool;
    /// Writes the owner's facing byte `owner[+0x10]`.
    fn set_facing(&mut self, facing: u8);
    /// The owner's facing byte, `owner[+0x10]` (the steer leaf indexes its vectors with it).
    fn owner_facing(&self) -> u8;
    /// The player's footprint `[x0, y0, x1, y1]` in pixels (`FUN_0800FDFA` on the player); `None` when
    /// there is no player. The chase leaves test the player global at `0x03001C34`; the counter and the
    /// walk enter read `0x03001C34` and `0x03001B94`. All are taken as the same object (**inferred**).
    fn target_footprint(&self) -> Option<[i32; 4]>;
    /// The player's position `(x, y)` in 24.8 units (`+0x1A0`, `+0x1A4`); `None` when there is no player.
    fn target_position(&self) -> Option<(i32, i32)>;
    /// The owner's position `(x, y)` in 24.8 units (`owner[+0x68]`, `owner[+0x69]`).
    fn owner_position(&self) -> (i32, i32);
    /// Writes the owner's position in 24.8 units.
    fn set_owner_position(&mut self, position: (i32, i32));
    /// Owner slot 21 (`0x0800F9EE`, the probe): true when the owner's footprint placed at `point` (24.8)
    /// is free in the collision bitmap. True at once while the owner's flag `+0x291` is set.
    fn probe_point(&self, point: (i32, i32)) -> bool;
    /// Moves the owner by `(dx, dy)` in 24.8 units with the walk apply's policy (`move_with_probe`): the
    /// full step when free, else the x-only step, else the y-only step, else nothing. Returns the applied
    /// delta. The field implements it with `probe_point`.
    fn try_move(&mut self, dx: i32, dy: i32) -> (i32, i32);
    /// Owner slot 18 (`0x0800F740`): sets (`true`) or clears (`false`) the owner's footprint in the
    /// collision bitmap. A no-op while `+0x291` is set. Set means the cells are free for the probe
    /// (**inferred**: the probe tests set bits, and the walk clears them only around its probes).
    fn write_footprint(&mut self, set: bool);
    /// The owner's counter (`+0x28C`, the HP counter in 1/1024 units; `FieldObject` `EnemyState::hp`). Zero
    /// for an object without a counter.
    fn owner_counter(&self) -> u32;
    /// `0x0800F924` (the enter of the solid-footprint node): when the owner's flag `+0x291` is clear, sets it
    /// and writes the footprint as set (`write_footprint(true)`). Otherwise nothing happens.
    fn claim_solid_footprint(&mut self);
    /// Owner slot 13 (`0x0800FAC6`): true when the owner is in animation state `arg` and the frame is the
    /// one for `arg` (`FUN_0800EEB0`). Pure.
    fn anim_is_current(&self, arg: u32) -> bool;
    /// Owner slot 10 (`0x0800ECF0`): selects the frame pair for `arg`, then calls owner slot 11, which
    /// switches the animation state to the one for `arg`.
    fn play_anim(&mut self, arg: u32);
    /// `FUN_0800ECDA`: selects the frame pair for `arg` without changing the animation state.
    fn set_anim_frame(&mut self, arg: u32);
    /// The owner's animation state, `owner[+0x14]` (an IWRAM address of a state object).
    fn anim_state(&self) -> u32;
    /// `FUN_0800ED18`: exits the owner's current animation state and enters the one at `state`.
    fn switch_anim_state(&mut self, state: u32);
    /// Reads the global walk phase (`0x030032E5`, 0..7) and advances it modulo 8.
    fn take_walk_phase(&mut self) -> u8;
    /// The target's current state object, `target[+0x14]`. `None` when there is no target or the port does
    /// not model the target's states.
    fn target_state(&self) -> Option<u32>;
    /// Broadcasts the enemy contact message with kind `kind` (`0x08011C0C` with code 0). Returns true when
    /// the target accepted it (the target's contact handler returns nonzero).
    fn send_contact(&mut self, kind: u8) -> bool;
    /// True when the target exists and its contact gate `+0x1CC` is set (the tier node's enter gate,
    /// `0x0802A0C4`). False when there is no target.
    fn target_contact(&self) -> bool;
    /// The owner's attack tier (0..=3, see [`tier_from_profile`]); `None` when the owner has no sprite profile.
    fn attack_tier(&self) -> Option<u8>;
    /// The owner's sprite profile index (`owner[+0x58]`). It picks the attack sound (not played here).
    fn owner_profile(&self) -> usize;
    /// `FUN_0800EDF8` (the profile part): sets the owner's sprite profile, `owner[+0x58]`, to `profile`.
    fn set_owner_profile(&mut self, profile: usize);
    /// The owner's sprite box `[x0, y0, x1, y1]` for its current facing (`FUN_0800FE78` reads the profile's box
    /// at `profile + 0x10 + 0x10 * facing`). The tier node's geometry uses it, not the footprint.
    fn owner_sprite_box(&self) -> [i32; 4];
    /// The target's sprite box, read the same way as the owner's (`FUN_0800FE78` on the player object). The tier
    /// node's geometry uses it for the target's centre (**confirmed**: the decompile of `0x0802A0C4` reads the
    /// target through `FUN_0800FE78`, and emulator frame 2006 faces the owner left only with this centre).
    /// `None` when there is no target.
    fn target_sprite_box(&self) -> Option<[i32; 4]>;
    /// Sends an attack message to the target (the player's receiver `0x08010DDE`, event 0, kind 0). Returns
    /// true when the target accepted it: its contact gate is set and the message box overlaps its box strictly.
    fn send_attack(&mut self, message: AttackMessage) -> bool;
    /// Plays the sound effect at bank index `index` (`sfx_play` with the entry `0x083192A8 + 12 * index`,
    /// **confirmed**: `docs/re/sound-driver.md`).
    fn play_sound(&mut self, index: u32);
}

/// The message the tier node sends to the player (receiver `0x08010DDE`, event 0; the layout is
/// **confirmed** from the enter's stores: kind byte 0 at +0, the box at +4..+0x10, and the descriptor at +0x14,
/// whose byte 0 is the owner's facing, word +4 the scale, word +8 the hit record and word +0xC the owner).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttackMessage {
    /// The message box `[x0, y0, x1, y1]` in pixels.
    pub hit_box: [i32; 4],
    /// The owner's facing, written to the descriptor's byte 0.
    pub side: u8,
    /// The hit descriptor (route, crit skip, power, scale).
    pub hit: HitDescriptor,
}

/// The sprite profile bytes the tier constructor reads (`0x0802A288`, **confirmed**): byte 0 of the profile, and
/// the words at +0x64, +0x68 and +0x6C. The extractor writes them to `object_sprites.profile_table.tier_words`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProfileTierWords {
    pub byte0: u8,
    pub word_64: u32,
    pub word_68: u32,
    pub word_6c: u32,
}

/// The attack tier the constructor picks from a sprite profile (**confirmed** from the decompile). It starts at 3
/// and drops to 2 when byte 0 is below 7 or the word at +0x6C is zero; to 1 when byte 0 is below 6 or the word at
/// +0x68 is zero; to 0 when byte 0 is below 5 or the word at +0x64 is zero.
pub fn tier_from_profile(words: ProfileTierWords) -> u8 {
    let mut tier = 3_u8;
    if words.byte0 < 7 || words.word_6c == 0 {
        tier = 2;
    }
    if tier > 1 && (words.byte0 < 6 || words.word_68 == 0) {
        tier = 1;
    }
    if tier > 0 && (words.byte0 < 5 || words.word_64 == 0) {
        tier = 0;
    }
    tier
}

/// The first argument of the tier node's attack animation: owner slot 10 with `4 + FUN_0803FACC(tier)`
/// (**confirmed**). The draw is `GameRng::next_range(tier)`.
pub const TIER_ANIM_BASE: u32 = 4;
/// The sound choice of an accepted attack draws `FUN_0803FACC(2)` unless the owner's profile is one of the two
/// fixed sets below (the three `FUN_08000158` ids 0x60, 0xE5, 0xDC and the three 0xEE, 0xF4, 0xED, less 10;
/// **confirmed** from the decompile). The sound itself is not played: the object context has no audio hook.
const TIER_SOUND_FIXED: [usize; 3] = [86, 219, 210];
const TIER_SOUND_ALT: [usize; 3] = [228, 234, 227];
const TIER_SOUND_RANGE: u32 = 2;
/// The bank indices of the accepted attack's sound (**confirmed** from the decompile: the entries are
/// `0x08319410` (index 30), `0x083192A8 + 0x2E8` (index 62), and `0x083192A8 + 12 * (0x30 + draw)` for the
/// other profiles, index 48 or 49).
pub const TIER_SOUND_FIXED_INDEX: u32 = 30;
pub const TIER_SOUND_ALT_INDEX: u32 = 62;
pub const TIER_SOUND_OTHER_INDEX: u32 = 48;

/// The geometry of the tier enter (`0x0802A0C4`, **confirmed** from the stores). The owner's centre is
/// `((x0 + x1) >> 1, (y0 + y1) >> 1)` and so is the target's; `dx` and `dy` are target minus owner.
/// The horizontal branch (`|dy| < |dx|`) faces left (2) when `dx <= 0` and right (3) otherwise; its box is
/// `[ox0 - 4, cy, cx, oy1 + 3]` (left) or `[cx, cy, ox1 + 3, oy1 + 3]` (right). The vertical branch uses the
/// owner's footprint: it faces down (0) when `dy > 0` with the box `[fx0, oy0, fx1, oy1 - 6]`, and up (1)
/// otherwise with the box `[fx0, oy0, fx1, fy0]`. Ties go vertical.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TierAttackGeometry {
    pub facing: u8,
    pub hit_box: [i32; 4],
}

pub fn tier_attack_geometry(
    owner_box: [i32; 4],
    owner_footprint: [i32; 4],
    target_box: [i32; 4],
) -> TierAttackGeometry {
    let [ox0, oy0, ox1, oy1] = owner_box;
    let ocx = (ox0 + ox1) >> 1;
    let ocy = (oy0 + oy1) >> 1;
    let pcx = (target_box[0] + target_box[2]) >> 1;
    let pcy = (target_box[1] + target_box[3]) >> 1;
    let dx = pcx - ocx;
    let dy = pcy - ocy;
    if dy.wrapping_abs() < dx.wrapping_abs() {
        if dx <= 0 {
            TierAttackGeometry {
                facing: 2,
                hit_box: [ox0 - 4, ocy, ocx, oy1 + 3],
            }
        } else {
            TierAttackGeometry {
                facing: 3,
                hit_box: [ocx, ocy, ox1 + 3, oy1 + 3],
            }
        }
    } else {
        let [fx0, fy0, fx1, _] = owner_footprint;
        if dy > 0 {
            TierAttackGeometry {
                facing: 0,
                hit_box: [fx0, oy0, fx1, oy1 - 6],
            }
        } else {
            TierAttackGeometry {
                facing: 1,
                hit_box: [fx0, oy0, fx1, fy0],
            }
        }
    }
}

/// The tier node's enter (`0x0802A0C4`). Nothing happens unless the target is in contact. Otherwise the owner
/// faces the target, sends the attack, and (when accepted) draws the sound choice; then it draws the tier's
/// animation index and plays it, whether or not the attack was accepted.
fn tier_enter<C: ObjectContext>(ctx: &mut C) {
    if !ctx.target_contact() {
        return;
    }
    let (Some(tier), Some(target)) = (ctx.attack_tier(), ctx.target_sprite_box()) else {
        return;
    };
    let geometry = tier_attack_geometry(ctx.owner_sprite_box(), ctx.own_footprint(), target);
    ctx.set_facing(geometry.facing);
    let accepted = ctx.send_attack(AttackMessage {
        hit_box: geometry.hit_box,
        side: geometry.facing,
        hit: TIER_ATTACK_HIT,
    });
    let profile = ctx.owner_profile();
    if accepted {
        let index = if TIER_SOUND_FIXED.contains(&profile) {
            TIER_SOUND_FIXED_INDEX
        } else if TIER_SOUND_ALT.contains(&profile) {
            TIER_SOUND_ALT_INDEX
        } else {
            TIER_SOUND_OTHER_INDEX + ctx.rng().next_range(TIER_SOUND_RANGE)
        };
        ctx.play_sound(index);
    }
    let draw = ctx.rng().next_range(u32::from(tier));
    ctx.play_anim(TIER_ANIM_BASE + draw);
}

/// Iteration budget of the walk step: `node[+0x08]`, written as 0x32 by the counter-50 and walk-to-point
/// constructors (**confirmed**).
pub const WALK_BUDGET: i32 = 50;
/// Animation state the chase steer leaf switches to: the object at `DAT_08018E44` (`0x03002B9C`).
pub const CHASE_STEER_STATE: u32 = 0x0300_2B9C;

/// The movement policy of the walk apply (`0x0803B934`, **confirmed** from the probe order): the full
/// step when `origin + delta` is free; else the x-only step, when `dx != 0` and `(target.x, origin.y)` is
/// free; else the y-only step, when `dy != 0` and `(origin.x, target.y)` is free; else no move. Returns the
/// applied delta. Points are 24.8 and `free` is owner slot 21.
pub fn move_with_probe(
    origin: (i32, i32),
    (dx, dy): (i32, i32),
    mut free: impl FnMut((i32, i32)) -> bool,
) -> (i32, i32) {
    let target = (origin.0.wrapping_add(dx), origin.1.wrapping_add(dy));
    if free(target) {
        return (dx, dy);
    }
    if dx != 0 && free((target.0, origin.1)) {
        return (dx, 0);
    }
    if dy != 0 && free((origin.0, target.1)) {
        return (0, dy);
    }
    (0, 0)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BehaviourError {
    InvalidManifest(String),
    BadHex { text: String },
    MissingField { node: String, field: &'static str },
    DuplicateComponent { index: u32 },
    DanglingDispatch { from: u32, to: u32 },
    DispatchCycle { component: u32 },
}

impl Display for BehaviourError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidManifest(message) => {
                write!(formatter, "invalid content manifest: {message}")
            }
            Self::BadHex { text } => write!(formatter, "bad hex value {text:?}"),
            Self::MissingField { node, field } => write!(formatter, "node {node} has no {field}"),
            Self::DuplicateComponent { index } => {
                write!(formatter, "component {index} listed twice")
            }
            Self::DanglingDispatch { from, to } => {
                write!(
                    formatter,
                    "component {from} dispatches to missing component {to}"
                )
            }
            Self::DispatchCycle { component } => {
                write!(formatter, "component {component} dispatches to itself")
            }
        }
    }
}

impl Error for BehaviourError {}

/// The predicate a gate tests each frame (slot 5 of its decorator vtable, `docs/re/behaviour-actions.md` 2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GateKind {
    /// Squared centre distance to the target `<= threshold` (`0x08029C90`, `0x08029BE0`).
    Proximity,
    /// Squared centre distance to the target `> threshold` (`0x080295DC`); false with no target.
    Far,
    /// The game's RNG draw is below `threshold` (`0x0804ED6C`, `0x080188A8`).
    Random,
    /// `threshold < frame_time - owner[stamp_offset]` (`0x0804ED98`, `0x0804EDB8`).
    Timer { stamp_offset: u32 },
    /// `owner[WRITE_OWNER_OFFSET] == threshold` (`0x0804EE5C`, gate ctor `0x08029E7C`).
    OwnerWordEquals,
    /// Strict overlap of the owner's rectangle with the target's, the target's x edges inset by 6 px
    /// (`0x08037B48`, gate ctor `0x08037B96`). Takes no threshold.
    PlayerBox,
    /// Object proximity (`0x08029ED8`, gate ctor `0x08029FE6`). Takes no threshold. Writes the owner's
    /// facing byte when the first overlap test passes; see `object_proximity`.
    ObjectProximity,
    /// The volley shot's end predicate (`0x080363C4`, gate ctor `0x080363FA`, child at `+0x14`). It counts
    /// the frames the target moves and opens when the count exceeds [`SHOT_END_COUNT`]. Takes no threshold.
    /// Its count is state of the gate (see `Live::ShotGate`).
    ShotEnd,
    /// The player-state box gate (`0x08029B58`, gate ctor `0x08029BB6`, child at `+0x0C`). Open when the
    /// target's current state is [`PLAYER_STATE_OBJECT`] and the owner's box, grown by 8 px on every side,
    /// overlaps the target's box strictly. Takes no threshold.
    PlayerStateBox,
    /// The enemy contact trigger (`0x0803909C`, gate ctor `0x08039102`, child at `+0x0C`). Sends the
    /// kind-`owner[+0x1D0]` contact message through [`ObjectContext::send_contact`]; open when a target
    /// accepted it. Takes no threshold.
    Trigger,
    /// The unread predicate `0x0804EDD8` (slot 5 of the decorator vtable `0x0804AABC`, gate ctor
    /// `0x080299DC`, child at `+0x10`). Open while `owner counter < node[+0x10] << 10` (signed compare). The
    /// ctor stores the descriptor threshold at node `+0x0C`, never `+0x10`, so the predicate reads a word the
    /// ctor does not write: the original reads a stale heap word there (`STALE_GATE_WORD`, **confirmed** by
    /// the emulator trace of area (15, 10), **inferred** as the rule for every gate of this ctor). Takes no
    /// threshold.
    StaleWordBelow,
    /// Predicate not decoded (the name is the extractor's predicate label).
    Unported(String),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GateParams {
    /// Descriptor `+0x0C` (the decorator threshold). Present for gates whose child is at `+0x10`.
    pub threshold: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LeafKind {
    /// Constructor `0x08018C08`: finishes on the N-th update, N = `+0x0C` (1 when N is 0).
    WaitFrames,
    /// Constructor `0x0802CCFE`: finishes at once.
    WaitOne,
    /// Constructor `0x0802968C`: writes `+0x0C` to `owner[+0x1E4]` and finishes.
    WriteOwnerWord,
    /// Constructor `0x0802F5C4`: fires a projectile every `VOLLEY_PERIOD` frames; never finishes.
    Volley,
    /// The drain leaf: constructor `0x0802995E` (word 0 of its descriptor), update `0x08029902`. Each frame
    /// it applies the contact drain (`ObjectContext::contact_drain`) and finishes when no hit can land.
    /// It is the first child of the OR composite of component 143 (the ctor's own layout is **inferred**).
    ContactDrain,
    /// Constructor `0x0802A09E` (counter 50, vtable `0x08049DA8`): near the player it plays frame 0, far
    /// it walks toward the player's position. Never finishes.
    Counter50,
    /// Constructor `0x0802E104` (walk to a fixed point, vtable `0x08049A3C`): walks to `+0x10`, `+0x14`
    /// (each `<< 8`) and finishes within 8 px on both axes.
    WalkPoint,
    /// Constructor `0x0801CFDA` (vtable `0x08049A2C`, update `0x0801CDC0`): steps toward the player on
    /// the minor axis or the major axis, and finishes when aligned or blocked.
    ChaseNear,
    /// Constructor `0x08018E28` (vtable `0x08049C58`, update `0x08018C3A`): steers from the player's
    /// centre, away from it as the arithmetic reads (see `chase_steer`).
    ChaseSteer,
    /// Constructor `0x0801CDA0` (vtable `0x080495E4`, update `0x0801CBA0`, descriptor `+0x0C` = speed): the
    /// same steer as `ChaseSteer` (away from the player's centre), with the animation calls of `steer_away`
    /// and the facing rule of the minor axis.
    SteerAway,
    /// The animation-step state (static getter `0x08018836` returning `0x03002B98`, vtable `0x080497A4`):
    /// enter plays animation 7 and sets `owner[+0x1C8]`; the update plays it again when it is not current,
    /// then the exit clears `owner[+0x1C8]` and stamps `owner[+0x210]` with the frame time. Finishes at once.
    AnimStep,
    /// The tier node (constructor `0x0802A288`, vtable `0x080497C4`, enter `0x0802A0C4`, update `0x0802A276`):
    /// while the target is in contact it faces the target, offers an attack box on the owner's side and,
    /// on the player's receiver, plays one of the attack animations `4..4 + tier` (see [`tier_enter`]). It
    /// finishes when the owner's animation 0 is current (`anim_is_current(0)`, **confirmed** from the update).
    TierAttack,
    /// Constructor `0x0802B7C6` (vtable `0x08049A6C`, update `0x0802B708`; **confirmed** from the disassembly).
    /// Never finishes. Each frame: plays animation 1 when it is not current; re-rolls the facing when the
    /// 16-bit RNG is below `chance` (descriptor `+0x0C`); moves the owner by the facing's [`STEER_VECTORS`]
    /// entry scaled by `speed` (descriptor `+0x10`, 24.8) when the footprint probe accepts the new point, and
    /// otherwise re-rolls the facing.
    Steer { chance: u32, speed: i32 },
    /// Constructor not decoded (the extractor's kind name).
    Unported(String),
}

/// The four facing vectors of the steer leaf, in 24.8 units, from the ROM table at `0x08752EB4` (**confirmed**:
/// facing 0 is (0, +1 px), 1 is (0, -1 px), 2 is (-1 px, 0), 3 is (+1 px, 0)). The ROM entries 4..7 are not
/// vectors; the port treats any other facing as no motion (**inferred** that spawned facings are 0..3).
pub const STEER_VECTORS: [(i32, i32); 4] = [(0, 256), (0, -256), (-256, 0), (256, 0)];

/// The decoded IWRAM objects that static getters return. The object's vtable is installed by a ROM stub,
/// so the getter's literal names the object and the vtable is fixed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IwramNode {
    /// Object `0x030030FC` (vtable `0x08049A5C`, getter `0x0802F21C`): on enter claims the owner's
    /// solid footprint (`ObjectContext::claim_solid_footprint`), and finishes at once.
    SolidFootprint,
    /// Object `0x030030DC` (leaf ctor `0x0802E09E`): enter sets frame `0x12` and switches to
    /// [`TRANSFORM_STATE`]; the update swaps the profile by [`PROFILE_UP_PAIRS`] while in that state and finishes
    /// when the owner is in it.
    ProfileUp,
    /// Object `0x030030D8` (static getter `0x0802E036`): the same enter, with the pairs of [`PROFILE_DOWN_PAIRS`].
    ProfileDown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LeafParams {
    /// Descriptor `+0x0C`.
    pub word_0c: Option<u32>,
    /// Descriptor `+0x10`, raw.
    pub word_10: Option<u32>,
    /// Descriptor `+0x14`, raw.
    pub word_14: Option<u32>,
}

/// Frames the target must count as moving before a volley shot ends (`0x080363C4`: the count is
/// compared with `+0x14 = 8` and ends when it is greater).
pub const SHOT_END_COUNT: u32 = 8;
/// Frames without movement after which the shot's count restarts (`0x080363C4`: `+0x18 = 0xF`).
pub const SHOT_END_GAP: u32 = 15;
/// The word the unread gate predicate `0x0804EDD8` reads at node `+0x10` (see [`GateKind::StaleWordBelow`]).
/// The emulator shows `0x0000B864` (low half `0xB864`; the high half alternated in one run) at the test of
/// area (15, 10), so the port uses that value. The ROM value is a stale heap word, not a parameter.
pub const STALE_GATE_WORD: u32 = 0x0000_B864;
/// The IWRAM object at `0x030030FC`, the one static getter `0x0802F21C` returns (component 216). Its vtable
/// `0x08049A5C` is installed by the stub at `0x08048960` (**confirmed**): enter `0x0804E53C`, which calls the
/// owner hook `0x0800F924`; update `0x0804FEB8`, which returns 1 at once; exit `0x0804F570`, empty.
pub const IWRAM_SOLID_FOOTPRINT: u32 = 0x0300_30FC;
/// The IWRAM object of the profile-up node (leaf ctor `0x0802E09E`, returns `0x030030DC`; vtable `0x0804CB38`,
/// enter `0x0804EB38`, update `0x0802E040`).
pub const IWRAM_PROFILE_UP: u32 = 0x0300_30DC;
/// The IWRAM object of the profile-down node (static getter `0x0802E036`, returns `0x030030D8`; vtable
/// `0x0804D2C8`, enter `0x0804EBC8`, update `0x0802DFD8`).
pub const IWRAM_PROFILE_DOWN: u32 = 0x0300_30D8;
/// Both profile nodes enter animation state `0x03001B30` with frame `0x12` (**confirmed** from both enters)
/// and finish when the owner is in that state.
pub const TRANSFORM_STATE: u32 = 0x0300_1B30;
pub const TRANSFORM_FRAME: u32 = 0x12;
/// The profile-up swaps (`0x0802E040`: profile `0x5E` to `0x60`, `0xDB` to `0xDC`, `0xE4` to `0xE5`).
pub const PROFILE_UP_PAIRS: [(usize, usize); 3] = [(0x5E, 0x60), (0xDB, 0xDC), (0xE4, 0xE5)];
/// The profile-down swaps (`0x0802DFD8`, the reverse pairs).
pub const PROFILE_DOWN_PAIRS: [(usize, usize); 3] = [(0x60, 0x5E), (0xDC, 0xDB), (0xE5, 0xE4)];

/// A behaviour node, as built from the extracted JSON.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Node {
    /// Constructor `0x0801920E`: all children start; the first to finish ends the node.
    Race(Vec<Node>),
    /// Constructor `0x080191C6` (vtable `0x0804BDA8`, slot 1 `0x08019108`): every child is updated
    /// each frame; the node finishes when all of them finished in the same frame.
    All(Vec<Node>),
    /// Constructor `0x080191E8` (vtable `0x0804B6D0`, slot 1 `0x08019162`): every child is updated each
    /// frame, and the node finishes when any of them finished in the frame. The enter and exit are the
    /// composite's (`0x080190DE`, `0x08019138`).
    Any(Vec<Node>),
    /// Constructor `0x08019284`: the root of component `index` runs in place of this node.
    Dispatch(u32),
    /// Constructor `0x08018F90`: children run in order, each to completion, index kept across frames.
    Sequence(Vec<Node>),
    /// Constructor `0x0801890A`: replaces the object's top state with component `state`.
    PushState(u32),
    /// A decorator: the predicate decides whether `child` runs. It never finishes by itself.
    Gate {
        kind: GateKind,
        params: GateParams,
        child: Box<Node>,
    },
    Leaf {
        kind: LeafKind,
        params: LeafParams,
    },
    /// A constructor that returns a fixed IWRAM address (`ldr r0,[pc]; bx lr`). The object at that
    /// address is not in the ROM, so it is never run and is reported as unported.
    StaticGetter(u32),
    /// A static getter whose IWRAM object is decoded (the getter's literal is the object's address).
    Iwram(IwramNode),
    /// A composite-like node whose update is not decoded (`0x080191C6`, `0x08019284`). Its children
    /// are kept for inspection and never run.
    Unported {
        kind: String,
        children: Vec<Node>,
    },
}

impl Node {
    /// Every unported node or leaf in this tree, by name (the children of unported nodes included).
    /// Dispatched components are not followed; use `BehaviourLibrary::unported_closure`.
    pub fn unported_names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        self.collect_unported(&mut names);
        names
    }

    /// True when some node in this tree is unported (including static getters). Dispatched
    /// components are not followed; use `BehaviourLibrary::unported_closure`.
    pub fn has_unported(&self) -> bool {
        !self.unported_names().is_empty()
    }

    fn dispatch_targets(&self, targets: &mut Vec<u32>) {
        match self {
            Self::Race(children)
            | Self::All(children)
            | Self::Any(children)
            | Self::Sequence(children) => {
                for child in children {
                    child.dispatch_targets(targets);
                }
            }
            Self::Gate { child, .. } => child.dispatch_targets(targets),
            Self::Dispatch(index) => targets.push(*index),
            // Unported nodes never run their children, so their dispatches are never entered.
            Self::Unported { .. }
            | Self::PushState(_)
            | Self::Leaf { .. }
            | Self::Iwram(_)
            | Self::StaticGetter(_) => {}
        }
    }

    fn collect_unported(&self, names: &mut BTreeSet<String>) {
        match self {
            Self::Race(children)
            | Self::All(children)
            | Self::Any(children)
            | Self::Sequence(children) => {
                for child in children {
                    child.collect_unported(names);
                }
            }
            Self::PushState(_) | Self::Dispatch(_) => {}
            Self::Gate { kind, child, .. } => {
                if let GateKind::Unported(name) = kind {
                    names.insert(format!("gate:{name}"));
                }
                child.collect_unported(names);
            }
            Self::Leaf { kind, .. } => {
                if let LeafKind::Unported(name) = kind {
                    names.insert(format!("leaf:{name}"));
                }
            }
            Self::StaticGetter(_) => {
                names.insert(String::from("static_getter"));
            }
            Self::Iwram(_) => {}
            Self::Unported { kind, children } => {
                names.insert(format!("node:{kind}"));
                for child in children {
                    child.collect_unported(names);
                }
            }
        }
    }
}

/// The component roots of the content manifest, by component index.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BehaviourLibrary {
    roots: BTreeMap<u32, Node>,
}

impl BehaviourLibrary {
    /// Reads `object_sprites.components` from the `rom-content.json` bytes.
    pub fn from_manifest(manifest: &[u8]) -> Result<Self, BehaviourError> {
        let parsed: ManifestSource = serde_json::from_slice(manifest)
            .map_err(|error| BehaviourError::InvalidManifest(error.to_string()))?;
        let mut roots = BTreeMap::new();
        for component in parsed.object_sprites.components {
            let node = build_node(component.tree)?;
            if roots.insert(component.index, node).is_some() {
                return Err(BehaviourError::DuplicateComponent {
                    index: component.index,
                });
            }
        }
        let library = Self { roots };
        library.validate_dispatch()?;
        Ok(library)
    }

    pub fn root(&self, index: u32) -> Option<&Node> {
        self.roots.get(&index)
    }

    /// Whether the tree of component `index` reaches a volley leaf (`0x0802F5C4`), following
    /// dispatch and push-state edges. This is the hostile test for a field object: the volley fires
    /// the projectiles that hurt the player (`docs/re/player-damage.md`, section 9). Components not in
    /// the library are not hostile.
    pub fn fires_volley(&self, index: u32) -> bool {
        let mut seen = BTreeSet::new();
        let mut components = vec![index];
        while let Some(current) = components.pop() {
            if !seen.insert(current) {
                continue;
            }
            let Some(root) = self.root(current) else {
                continue;
            };
            let mut nodes: Vec<&Node> = vec![root];
            while let Some(node) = nodes.pop() {
                match node {
                    Node::Leaf {
                        kind: LeafKind::Volley,
                        ..
                    } => return true,
                    Node::Dispatch(next) | Node::PushState(next) => components.push(*next),
                    Node::Race(children)
                    | Node::All(children)
                    | Node::Any(children)
                    | Node::Sequence(children)
                    | Node::Unported { children, .. } => nodes.extend(children.iter()),
                    Node::Gate { child, .. } => nodes.push(child),
                    Node::Leaf { .. } | Node::Iwram(_) | Node::StaticGetter(_) => {}
                }
            }
        }
        false
    }

    /// Unported names of the tree at `index` and of every component it reaches by dispatch.
    pub fn unported_closure(&self, index: u32) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![index];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            if let Some(node) = self.roots.get(&current) {
                names.extend(node.unported_names());
                stack.extend(self.dispatch_children(current));
            }
        }
        names
    }

    fn dispatch_children(&self, index: u32) -> Vec<u32> {
        let mut targets = Vec::new();
        if let Some(node) = self.roots.get(&index) {
            node.dispatch_targets(&mut targets);
        }
        targets
    }

    /// Every dispatch names a loaded component, and no component dispatches back to itself
    /// (directly or through other dispatches). Otherwise entering the tree would not terminate.
    fn validate_dispatch(&self) -> Result<(), BehaviourError> {
        for &from in self.roots.keys() {
            for to in self.dispatch_children(from) {
                if !self.roots.contains_key(&to) {
                    return Err(BehaviourError::DanglingDispatch { from, to });
                }
            }
        }
        for &index in self.roots.keys() {
            if self.dispatch_reaches(index, index) {
                return Err(BehaviourError::DispatchCycle { component: index });
            }
        }
        Ok(())
    }

    fn dispatch_reaches(&self, start: u32, goal: u32) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = self.dispatch_children(start);
        while let Some(index) = stack.pop() {
            if index == goal {
                return true;
            }
            if seen.insert(index) {
                stack.extend(self.dispatch_children(index));
            }
        }
        false
    }

    pub fn indices(&self) -> impl Iterator<Item = u32> + '_ {
        self.roots.keys().copied()
    }

    pub fn len(&self) -> usize {
        self.roots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }
}

#[derive(Deserialize)]
struct ManifestSource {
    object_sprites: ObjectSpritesSource,
}

#[derive(Deserialize)]
struct ObjectSpritesSource {
    components: Vec<ComponentSource>,
}

#[derive(Deserialize)]
struct ComponentSource {
    index: u32,
    tree: NodeSource,
}

#[derive(Deserialize)]
struct NodeSource {
    kind: String,
    #[serde(default)]
    ctor: String,
    #[serde(default)]
    state: Option<u32>,
    #[serde(default)]
    children: Vec<NodeSource>,
    #[serde(default)]
    child: Option<Box<NodeSource>>,
    #[serde(default)]
    predicate: Option<String>,
    #[serde(default)]
    threshold: Option<u32>,
    #[serde(default)]
    params: BTreeMap<String, u32>,
    #[serde(default)]
    returns: Option<String>,
}

fn build_node(source: NodeSource) -> Result<Node, BehaviourError> {
    let kind = source.kind.as_str();
    match kind {
        "composite" => Ok(Node::Race(build_children(source.children)?)),
        "sequence" => Ok(Node::Sequence(build_children(source.children)?)),
        "push_state" => Ok(Node::PushState(required(source.state, kind, "state")?)),
        "static_getter" => {
            let text = required(source.returns, kind, "returns")?;
            Ok(match parse_hex(&text)? {
                IWRAM_SOLID_FOOTPRINT => Node::Iwram(IwramNode::SolidFootprint),
                IWRAM_PROFILE_DOWN => Node::Iwram(IwramNode::ProfileDown),
                IWRAM_PROFILE_UP => Node::Iwram(IwramNode::ProfileUp),
                address => Node::StaticGetter(address),
            })
        }
        "composite_any" if source.ctor == "0x080191c6" => {
            Ok(Node::All(build_children(source.children)?))
        }
        "component_dispatch" => Ok(Node::Dispatch(required(source.state, kind, "state")?)),
        "composite_any" => Ok(Node::Unported {
            kind: source.kind,
            children: build_children(source.children)?,
        }),
        "gate" => build_gate(source),
        "wait_frames" => Ok(leaf(LeafKind::WaitFrames, &source)),
        "wait_one" => Ok(leaf(LeafKind::WaitOne, &source)),
        "write_owner_word" => Ok(leaf(LeafKind::WriteOwnerWord, &source)),
        "volley" => Ok(leaf(LeafKind::Volley, &source)),
        "composite_or" => Ok(Node::Any(build_children(source.children)?)),
        "unknown" if source.ctor == "0x0802995e" => Ok(leaf(LeafKind::ContactDrain, &source)),
        "unknown" if source.ctor == "0x0801cda0" => speed_leaf(LeafKind::SteerAway, source),
        "counter_50" => speed_leaf(LeafKind::Counter50, source),
        "walk_point" => {
            required(source.params.get("0x10").copied(), kind, "0x10")?;
            required(source.params.get("0x14").copied(), kind, "0x14")?;
            speed_leaf(LeafKind::WalkPoint, source)
        }
        "unknown" if source.ctor == "0x08018836" => Ok(leaf(LeafKind::AnimStep, &source)),
        "unknown" if source.ctor == "0x0802a288" => Ok(leaf(LeafKind::TierAttack, &source)),
        "unknown" if source.ctor == "0x0801cfda" => speed_leaf(LeafKind::ChaseNear, source),
        "unknown" if source.ctor == "0x08018e28" => speed_leaf(LeafKind::ChaseSteer, source),
        "steer" => steer_leaf(source),
        "unknown" if source.ctor == "0x0802e09e" => Ok(Node::Iwram(IwramNode::ProfileUp)),
        "unknown" => {
            let name = format!("unknown:{}", source.ctor);
            Ok(leaf(LeafKind::Unported(name), &source))
        }
        other => Ok(leaf(LeafKind::Unported(other.to_owned()), &source)),
    }
}

fn build_children(children: Vec<NodeSource>) -> Result<Vec<Node>, BehaviourError> {
    children.into_iter().map(build_node).collect()
}

fn build_gate(source: NodeSource) -> Result<Node, BehaviourError> {
    let predicate = required(source.predicate.clone(), "gate", "predicate")?;
    let kind = gate_kind(&predicate);
    let child = source.child.ok_or_else(|| BehaviourError::MissingField {
        node: String::from("gate"),
        field: "child",
    })?;
    let params = GateParams {
        threshold: source.threshold,
    };
    if takes_threshold(&kind) && params.threshold.is_none() {
        return Err(BehaviourError::MissingField {
            node: predicate,
            field: "threshold",
        });
    }
    Ok(Node::Gate {
        kind,
        params,
        child: Box::new(build_node(*child)?),
    })
}

fn gate_kind(predicate: &str) -> GateKind {
    match predicate {
        "proximity_0x08029c90" | "proximity_0x08029be0" => GateKind::Proximity,
        "far" => GateKind::Far,
        "random" => GateKind::Random,
        "timer_0x0804ed98" => GateKind::Timer {
            stamp_offset: TIMER_STAMP_OFFSET,
        },
        "timer_0x0804edb8" => GateKind::Timer {
            stamp_offset: TIMER_STAMP_OFFSET_B,
        },
        "unread_0x0804ee5c" => GateKind::OwnerWordEquals,
        "player_aabb_0x08037b48" => GateKind::PlayerBox,
        "object_proximity_0x08029ed8" => GateKind::ObjectProximity,
        "shot_end_0x080363c4" => GateKind::ShotEnd,
        "player_state_box_0x08029b58" => GateKind::PlayerStateBox,
        "timer_0x0804ed78" => GateKind::Timer {
            stamp_offset: TIMER_STAMP_OFFSET_C,
        },
        "trigger_0x0803909c" => GateKind::Trigger,
        "unread_0x0804edd8" => GateKind::StaleWordBelow,
        other => GateKind::Unported(other.to_owned()),
    }
}

fn takes_threshold(kind: &GateKind) -> bool {
    !matches!(
        kind,
        GateKind::Unported(_)
            | GateKind::PlayerBox
            | GateKind::ObjectProximity
            | GateKind::ShotEnd
            | GateKind::PlayerStateBox
            | GateKind::Trigger
            | GateKind::StaleWordBelow
    )
}

/// A leaf whose speed is descriptor `+0x0C` (node `+0x04`). The speed is required: a missing field fails
/// the load rather than defaulting.
fn speed_leaf(kind: LeafKind, source: NodeSource) -> Result<Node, BehaviourError> {
    required(source.params.get("0x0c").copied(), &source.kind, "0x0c")?;
    Ok(leaf(kind, &source))
}

/// The steer leaf: chance at descriptor `+0x0C`, speed at `+0x10` (both required).
fn steer_leaf(source: NodeSource) -> Result<Node, BehaviourError> {
    let chance = required(source.params.get("0x0c").copied(), &source.kind, "0x0c")?;
    let speed = required(source.params.get("0x10").copied(), &source.kind, "0x10")?;
    Ok(leaf(
        LeafKind::Steer {
            chance,
            speed: speed as i32,
        },
        &source,
    ))
}

fn leaf(kind: LeafKind, source: &NodeSource) -> Node {
    Node::Leaf {
        kind,
        params: LeafParams {
            word_0c: source.params.get("0x0c").copied(),
            word_10: source.params.get("0x10").copied(),
            word_14: source.params.get("0x14").copied(),
        },
    }
}

fn required<T>(value: Option<T>, node: &str, field: &'static str) -> Result<T, BehaviourError> {
    value.ok_or_else(|| BehaviourError::MissingField {
        node: node.to_owned(),
        field,
    })
}

fn parse_hex(text: &str) -> Result<u32, BehaviourError> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(digits, 16).map_err(|_| BehaviourError::BadHex {
        text: text.to_owned(),
    })
}

/// Live state of one node, created when the node is entered.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Live {
    Race(Vec<Live>),
    Sequence {
        index: usize,
        child: Option<Box<Live>>,
    },
    Gate {
        active: Option<Box<Live>>,
    },
    Dispatch(Box<Live>),
    Walk(WalkState),
    Wait {
        remaining: u32,
    },
    Volley {
        timer: u32,
        shots: u32,
        rest: u32,
    },
    /// The shot's end gate (`GateKind::ShotEnd`): `count` frames of movement, the frame of the last counted
    /// one, and the child's state while the gate is open.
    ShotGate {
        count: u32,
        last: u32,
        active: Option<Box<Live>>,
    },
    Idle,
}

fn enter<C: ObjectContext>(node: &Node, library: &BehaviourLibrary, ctx: &mut C) -> Live {
    match node {
        Node::Race(children) | Node::All(children) | Node::Any(children) => Live::Race(
            children
                .iter()
                .map(|child| enter(child, library, ctx))
                .collect(),
        ),
        Node::Sequence(children) => Live::Sequence {
            index: 0,
            child: children
                .first()
                .map(|first| Box::new(enter(first, library, ctx))),
        },
        Node::Gate {
            kind: GateKind::ShotEnd,
            ..
        } => Live::ShotGate {
            count: 0,
            last: ctx.frame_time().wrapping_sub(SHOT_END_GAP + 1),
            active: None,
        },
        Node::Gate { .. } => Live::Gate { active: None },
        Node::Dispatch(index) => match library.root(*index) {
            Some(root) => Live::Dispatch(Box::new(enter(root, library, ctx))),
            None => Live::Idle,
        },
        Node::Leaf {
            kind: LeafKind::Counter50,
            params,
        } => {
            let mut walk = WalkState::new(params.word_0c.unwrap_or(0));
            if let Some(player) = ctx.target_position() {
                walk.target = player;
                walk_enter(&mut walk, ctx);
            }
            Live::Walk(walk)
        }
        Node::Leaf {
            kind: LeafKind::WalkPoint,
            params,
        } => {
            let mut walk = WalkState::new(params.word_0c.unwrap_or(0));
            walk.target = (
                params.word_10.unwrap_or(0).wrapping_shl(8) as i32,
                params.word_14.unwrap_or(0).wrapping_shl(8) as i32,
            );
            walk_enter(&mut walk, ctx);
            Live::Walk(walk)
        }
        Node::Leaf {
            kind: LeafKind::WaitFrames,
            params,
        } => Live::Wait {
            remaining: params.word_0c.unwrap_or(0),
        },
        Node::Leaf {
            kind: LeafKind::Volley,
            ..
        } => Live::Volley {
            timer: 0,
            shots: 0,
            rest: 0,
        },
        Node::Leaf {
            kind: LeafKind::AnimStep,
            ..
        } => {
            ctx.play_anim(ANIM_STEP_ARG);
            ctx.set_owner_word(ANIM_STEP_FLAG_OFFSET, 1);
            Live::Idle
        }
        Node::Leaf {
            kind: LeafKind::TierAttack,
            ..
        } => {
            tier_enter(ctx);
            Live::Idle
        }
        Node::Iwram(IwramNode::SolidFootprint) => {
            ctx.claim_solid_footprint();
            Live::Idle
        }
        Node::Iwram(IwramNode::ProfileUp | IwramNode::ProfileDown) => {
            ctx.set_anim_frame(TRANSFORM_FRAME);
            ctx.switch_anim_state(TRANSFORM_STATE);
            Live::Idle
        }
        Node::Leaf { .. } | Node::PushState(_) | Node::StaticGetter(_) | Node::Unported { .. } => {
            Live::Idle
        }
    }
}

/// What one update of a node reports to its parent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Running,
    Finished,
    /// The object replaces its top state with this component. Everything above it is exited.
    Pushed(u32),
}

/// Where an object's top state is, and how the last step went.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepReport {
    pub status: Status,
    /// Names of the unported nodes the step reached (sorted).
    pub unported: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Top {
    component: u32,
    live: Live,
    finished: bool,
}

/// One object's behaviour: the top component state and its live tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectBehaviour {
    top: Option<Top>,
}

impl ObjectBehaviour {
    /// Starts the object in component `component`, entering its tree (entry side effects run now, as in
    /// the ROM). Fails when the library has no such root.
    pub fn start<C: ObjectContext>(
        library: &BehaviourLibrary,
        component: u32,
        ctx: &mut C,
    ) -> Result<Self, BehaviourError> {
        let root = library
            .root(component)
            .ok_or(BehaviourError::MissingField {
                node: format!("component {component}"),
                field: "root",
            })?;
        Ok(Self {
            top: Some(Top {
                component,
                live: enter(root, library, ctx),
                finished: false,
            }),
        })
    }

    /// The component the object is in, or `None` once it has no state.
    pub fn component(&self) -> Option<u32> {
        self.top.as_ref().map(|top| top.component)
    }

    /// True when the top state has finished. A finished top state is not re-entered.
    pub fn is_finished(&self) -> bool {
        self.top.as_ref().is_some_and(|top| top.finished)
    }

    /// Advances the top state by one frame.
    pub fn step<C: ObjectContext>(
        &mut self,
        library: &BehaviourLibrary,
        ctx: &mut C,
    ) -> StepReport {
        let mut unported = BTreeSet::new();
        let Some(top) = self.top.as_mut() else {
            return StepReport {
                status: Status::Running,
                unported,
            };
        };
        if top.finished {
            return StepReport {
                status: Status::Finished,
                unported,
            };
        }
        let Some(root) = library.root(top.component) else {
            unported.insert(format!("missing component {}", top.component));
            return StepReport {
                status: Status::Running,
                unported,
            };
        };
        let status = update(root, &mut top.live, library, ctx, &mut unported);
        match status {
            Status::Running => {}
            Status::Finished => top.finished = true,
            Status::Pushed(state) => match library.root(state) {
                Some(next) => {
                    top.component = state;
                    top.live = enter(next, library, ctx);
                }
                None => {
                    unported.insert(format!("missing component {state}"));
                    return StepReport {
                        status: Status::Running,
                        unported,
                    };
                }
            },
        }
        StepReport { status, unported }
    }
}

fn update<C: ObjectContext>(
    node: &Node,
    live: &mut Live,
    library: &BehaviourLibrary,
    ctx: &mut C,
    unported: &mut BTreeSet<String>,
) -> Status {
    match (node, &mut *live) {
        (Node::Race(children), Live::Race(lives)) => {
            for (child, child_live) in children.iter().zip(lives.iter_mut()) {
                match update(child, child_live, library, ctx, unported) {
                    Status::Running => {}
                    other => return other,
                }
            }
            Status::Running
        }
        (Node::All(children), Live::Race(lives)) => {
            let mut finished = true;
            for (child, child_live) in children.iter().zip(lives.iter_mut()) {
                match update(child, child_live, library, ctx, unported) {
                    Status::Running => finished = false,
                    Status::Finished => {}
                    pushed @ Status::Pushed(_) => return pushed,
                }
            }
            if finished {
                Status::Finished
            } else {
                Status::Running
            }
        }
        (Node::Any(children), Live::Race(lives)) => {
            let mut finished = false;
            for (child, child_live) in children.iter().zip(lives.iter_mut()) {
                match update(child, child_live, library, ctx, unported) {
                    Status::Running => {}
                    Status::Finished => finished = true,
                    pushed @ Status::Pushed(_) => return pushed,
                }
            }
            if finished {
                Status::Finished
            } else {
                Status::Running
            }
        }
        (Node::Dispatch(index), Live::Dispatch(inner)) => match library.root(*index) {
            Some(root) => update(root, inner, library, ctx, unported),
            None => {
                unported.insert(format!("missing component {index}"));
                Status::Running
            }
        },
        (Node::Dispatch(index), _) => {
            unported.insert(format!("missing component {index}"));
            Status::Running
        }
        (Node::Sequence(children), Live::Sequence { index, child }) => {
            let Some(current) = children.get(*index) else {
                *child = None;
                *index = 0;
                return Status::Finished;
            };
            let current_live = child.get_or_insert_with(|| Box::new(enter(current, library, ctx)));
            match update(current, current_live, library, ctx, unported) {
                Status::Running => Status::Running,
                Status::Pushed(state) => Status::Pushed(state),
                Status::Finished => {
                    *child = None;
                    *index += 1;
                    if *index >= children.len() {
                        *index = 0;
                        Status::Finished
                    } else {
                        Status::Running
                    }
                }
            }
        }
        (
            Node::Gate {
                kind: GateKind::ShotEnd,
                child,
                ..
            },
            Live::ShotGate {
                count,
                last,
                active,
            },
        ) => {
            let now = ctx.frame_time();
            if ctx.target_moving() {
                *last = now;
                *count += 1;
            } else if now.wrapping_sub(*last) > SHOT_END_GAP {
                *count = 0;
            }
            if *count > SHOT_END_COUNT {
                let child_live = active.get_or_insert_with(|| Box::new(enter(child, library, ctx)));
                update(child, child_live, library, ctx, unported)
            } else {
                *active = None;
                Status::Running
            }
        }
        (
            Node::Gate {
                kind,
                params,
                child,
            },
            Live::Gate { active },
        ) => match evaluate_gate(kind, params.threshold, ctx) {
            Err(name) => {
                unported.insert(name);
                Status::Running
            }
            Ok(false) => {
                *active = None;
                Status::Running
            }
            Ok(true) => {
                let child_live = active.get_or_insert_with(|| Box::new(enter(child, library, ctx)));
                update(child, child_live, library, ctx, unported)
            }
        },
        (Node::PushState(state), _) => Status::Pushed(*state),
        (
            Node::Leaf {
                kind: LeafKind::Counter50,
                ..
            },
            Live::Walk(walk),
        ) => counter_50_update(walk, ctx),
        (
            Node::Leaf {
                kind: LeafKind::WalkPoint,
                ..
            },
            Live::Walk(walk),
        ) => walk_point_update(walk, ctx),
        (
            Node::Leaf {
                kind: LeafKind::ChaseNear,
                params,
            },
            _,
        ) => chase_near(params.word_0c.unwrap_or(0) as i32, ctx),
        (
            Node::Leaf {
                kind: LeafKind::ChaseSteer,
                params,
            },
            _,
        ) => chase_steer(params.word_0c.unwrap_or(0) as i32, ctx),
        (
            Node::Leaf {
                kind: LeafKind::SteerAway,
                params,
            },
            _,
        ) => steer_away(params.word_0c.unwrap_or(0) as i32, ctx),
        (
            Node::Leaf {
                kind: LeafKind::WaitFrames,
                ..
            },
            Live::Wait { remaining },
        ) => {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                Status::Finished
            } else {
                Status::Running
            }
        }
        (
            Node::Leaf {
                kind: LeafKind::WaitOne,
                ..
            },
            _,
        ) => Status::Finished,
        (
            Node::Leaf {
                kind: LeafKind::WriteOwnerWord,
                params,
            },
            _,
        ) => {
            ctx.set_owner_word(WRITE_OWNER_OFFSET, params.word_0c.unwrap_or(0));
            Status::Finished
        }
        (
            Node::Leaf {
                kind: LeafKind::Volley,
                ..
            },
            Live::Volley { timer, shots, rest },
        ) => update_volley(timer, shots, rest, ctx),
        (
            Node::Leaf {
                kind: LeafKind::ContactDrain,
                ..
            },
            _,
        ) => {
            if ctx.contact_drain() {
                Status::Finished
            } else {
                Status::Running
            }
        }
        (
            Node::Leaf {
                kind: LeafKind::Unported(name),
                ..
            },
            _,
        ) => {
            unported.insert(format!("leaf:{name}"));
            Status::Running
        }
        (
            Node::Leaf {
                kind: LeafKind::AnimStep,
                ..
            },
            _,
        ) => anim_step_update(ctx),
        (
            Node::Leaf {
                kind: LeafKind::Steer { chance, speed },
                ..
            },
            _,
        ) => steer_update(*chance, *speed, ctx),
        (
            Node::Leaf {
                kind: LeafKind::TierAttack,
                ..
            },
            _,
        ) => {
            if ctx.anim_is_current(0) {
                Status::Finished
            } else {
                Status::Running
            }
        }
        (Node::Iwram(IwramNode::SolidFootprint), _) => Status::Finished,
        (Node::Iwram(IwramNode::ProfileUp), _) => profile_update(ctx, &PROFILE_UP_PAIRS),
        (Node::Iwram(IwramNode::ProfileDown), _) => profile_update(ctx, &PROFILE_DOWN_PAIRS),
        (Node::StaticGetter(_), _) => {
            unported.insert(String::from("static_getter"));
            Status::Running
        }
        (Node::Unported { kind, .. }, _) => {
            unported.insert(format!("node:{kind}"));
            Status::Running
        }
        // The live state does not match the node: this cannot happen for a tree built by `enter`.
        // Re-enter the node so the next frame starts from a consistent state.
        _ => {
            *live = enter(node, library, ctx);
            Status::Running
        }
    }
}

/// The animation-step state's update, with its exit (`0x080187F0` and `0x08018820`; **confirmed** from the
/// bytes). It plays the animation when it is not current, then the exit clears the flag and stamps the frame
/// time that the timer gate `0x0804ED78` reads. The exit runs here, when the state finishes; the ROM runs it
/// when the parent exits the child, which is the same frame in a sequence or a race.
/// The profile nodes' update (`0x0802E040`, `0x0802DFD8`): while the owner is in [`TRANSFORM_STATE`] it swaps
/// the owner's profile by the first matching pair (the ROM's table-driven chain; a profile with no pair keeps
/// its id, **open**: the ROM passes an unset register there). It finishes when the owner is in the state.
fn profile_update<C: ObjectContext>(ctx: &mut C, pairs: &[(usize, usize)]) -> Status {
    if ctx.anim_state() == TRANSFORM_STATE {
        let profile = ctx.owner_profile();
        if let Some((_, to)) = pairs.iter().find(|(from, _)| *from == profile) {
            ctx.set_owner_profile(*to);
        }
    }
    if ctx.anim_state() == TRANSFORM_STATE {
        Status::Finished
    } else {
        Status::Running
    }
}

/// The steer update `0x0802B708` (see [`LeafKind::Steer`]). The re-roll uses the RNG twice in the ROM's
/// order: the chance draw, then the new facing from `FUN_0803FACC(4)`.
fn steer_update<C: ObjectContext>(chance: u32, speed: i32, ctx: &mut C) -> Status {
    if !ctx.anim_is_current(1) {
        ctx.play_anim(1);
    }
    if ctx.rng().below(chance) {
        let facing = ctx.rng().next_range(4);
        ctx.set_facing(facing as u8);
    }
    let vector = STEER_VECTORS
        .get(usize::from(ctx.owner_facing()))
        .copied()
        .unwrap_or((0, 0));
    let step = (
        vector.0.wrapping_mul(speed) >> 8,
        vector.1.wrapping_mul(speed) >> 8,
    );
    let (x, y) = ctx.owner_position();
    let candidate = (x.wrapping_add(step.0), y.wrapping_add(step.1));
    ctx.write_footprint(true);
    if ctx.probe_point(candidate) {
        ctx.set_owner_position(candidate);
    } else {
        let facing = ctx.rng().next_range(4);
        ctx.set_facing(facing as u8);
    }
    ctx.write_footprint(false);
    Status::Running
}

fn anim_step_update<C: ObjectContext>(ctx: &mut C) -> Status {
    if !ctx.anim_is_current(ANIM_STEP_ARG) {
        ctx.play_anim(ANIM_STEP_ARG);
        ctx.set_owner_word(ANIM_STEP_FLAG_OFFSET, 1);
    }
    ctx.set_owner_word(ANIM_STEP_FLAG_OFFSET, 0);
    let now = ctx.frame_time();
    ctx.set_owner_word(TIMER_STAMP_OFFSET_C, now);
    Status::Finished
}

/// Live state of a walk leaf (`node` fields: `+0x04` speed, `+0x08` budget, `+0x0C`/`+0x10` candidate,
/// `+0x14` candidate flag, `+0x18` phase, `+0x1C`/`+0x20` target). All positions are 24.8.
#[derive(Clone, Debug, Eq, PartialEq)]
struct WalkState {
    speed: i32,
    budget: i32,
    phase: u8,
    target: (i32, i32),
    candidate: (i32, i32),
    candidate_set: bool,
}

impl WalkState {
    fn new(speed: u32) -> Self {
        Self {
            speed: speed as i32,
            budget: WALK_BUDGET,
            phase: 0,
            target: (0, 0),
            candidate: (0, 0),
            candidate_set: false,
        }
    }
}

fn add_point(first: (i32, i32), second: (i32, i32)) -> (i32, i32) {
    (
        first.0.wrapping_add(second.0),
        first.1.wrapping_add(second.1),
    )
}

fn sub_point(first: (i32, i32), second: (i32, i32)) -> (i32, i32) {
    (
        first.0.wrapping_sub(second.0),
        first.1.wrapping_sub(second.1),
    )
}

fn wrapping_abs(value: i32) -> i32 {
    if value < 0 {
        value.wrapping_neg()
    } else {
        value
    }
}

/// Squared distance of two 24.8 points in whole pixels, as the slide's nearest choice computes it.
fn pixel_distance_squared(point: (i32, i32), target: (i32, i32)) -> i32 {
    let dx = target.0.wrapping_sub(point.0) >> 8;
    let dy = target.1.wrapping_sub(point.1) >> 8;
    dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy))
}

/// Walk enter (`0x0803BB00`, **confirmed** shape): takes the global phase into `node[+0x18]`, runs one
/// step with the footprint cleared around it, and clears the candidate flag when the step returns 0.
fn walk_enter<C: ObjectContext>(walk: &mut WalkState, ctx: &mut C) {
    walk.phase = ctx.take_walk_phase();
    ctx.write_footprint(true);
    let moved = walk_step(walk, ctx);
    ctx.write_footprint(false);
    if !moved {
        walk.candidate_set = false;
    }
}

/// Walk per-frame step (`0x0803BB48`, **confirmed** shape). A step runs when the phase is 0, the phase
/// then counts down modulo 8, and the walk apply moves the owner. Always returns 0 (never finishes).
fn walk_frame<C: ObjectContext>(walk: &mut WalkState, ctx: &mut C) {
    if walk.phase == 0 {
        ctx.write_footprint(true);
        let moved = walk_step(walk, ctx);
        ctx.write_footprint(false);
        if !moved {
            walk.candidate_set = false;
        }
    }
    walk.phase = (walk.phase + 7) & 7;
    walk_apply(walk, ctx);
}

/// Walk step (`0x0803B6EA`, **confirmed** loop shape; the initial error term is **inferred** from the
/// Bresenham form). From the owner's position it walks toward the target one 0x100 unit per iteration on
/// the major axis, taking a diagonal step when the error term allows it. Each new point is probed with
/// owner slot 21; a blocked point hands over to `walk_slide`. Without a block, once the iteration budget
/// is spent the candidate is the target. Returns whether the step completed (the slide's result when it
/// ran; the ROM returns r0 from the last call).
fn walk_step<C: ObjectContext>(walk: &mut WalkState, ctx: &mut C) -> bool {
    let (own_x, own_y) = ctx.owner_position();
    let (target_x, target_y) = walk.target;
    let abs_dx = wrapping_abs(target_x.wrapping_sub(own_x));
    let abs_dy = wrapping_abs(target_y.wrapping_sub(own_y));
    let minor_x = abs_dx >> 8;
    let minor_y = abs_dy >> 8;
    let (mut error, error_major, error_diagonal, major_pixels, major);
    if abs_dy > abs_dx {
        error_major = minor_x.wrapping_mul(2);
        error = error_major.wrapping_sub(minor_y);
        error_diagonal = minor_x.wrapping_sub(minor_y).wrapping_mul(2);
        major_pixels = minor_y;
        major = (0, 0x100);
    } else {
        error_major = minor_y.wrapping_mul(2);
        error = error_major.wrapping_sub(minor_x);
        error_diagonal = minor_y.wrapping_sub(minor_x).wrapping_mul(2);
        major_pixels = minor_x;
        major = (0x100, 0);
    }
    let mut diagonal = (0x100, 0x100);
    let mut major = major;
    if target_x < own_x {
        diagonal.0 = -0x100;
        major.0 = -major.0;
    }
    if target_y < own_y {
        diagonal.1 = -0x100;
        major.1 = -major.1;
    }
    let mut remaining = if major_pixels + 1 < walk.budget {
        major_pixels
    } else {
        walk.budget
    };
    let mut position = (own_x, own_y);
    loop {
        loop {
            loop {
                remaining -= 1;
                if remaining < 1 {
                    walk.candidate = walk.target;
                    walk.candidate_set = true;
                    return true;
                }
                if error >= 0 {
                    break;
                }
                error = error.wrapping_add(error_major);
                position = add_point(position, major);
                if !ctx.probe_point(position) {
                    position = sub_point(position, major);
                    return walk_slide(walk, ctx, position, major);
                }
            }
            error = error.wrapping_add(error_diagonal);
            position = add_point(position, diagonal);
            if !ctx.probe_point(position) {
                break;
            }
        }
        let side = if major.0 == diagonal.0 {
            (0, diagonal.1)
        } else {
            (diagonal.0, 0)
        };
        position = add_point(sub_point(position, diagonal), major);
        if !ctx.probe_point(position) {
            position = sub_point(position, major);
            return walk_slide(walk, ctx, position, major);
        }
        position = add_point(position, side);
        if !ctx.probe_point(position) {
            position = sub_point(position, diagonal);
            return walk_slide(walk, ctx, position, side);
        }
    }
}

/// Slide (`0x0803B4FC`, **confirmed** loop shape; the choice rule is **inferred**). From a blocked point,
/// two sweeps run perpendicular to `axis`, at most 256 steps each. Each sweep reverses its direction when
/// a step is blocked. The first free point whose neighbour along the stored direction is also free is the
/// sidestep. When both sweeps or neither find one, the nearer of the two sweep ends to the target is kept.
/// Writes the candidate and sets its flag; returns whether a sidestep was free.
fn walk_slide<C: ObjectContext>(
    walk: &mut WalkState,
    ctx: &mut C,
    start: (i32, i32),
    axis: (i32, i32),
) -> bool {
    let (axis_x, axis_y) = axis;
    let mut first = start;
    let mut first_direction = (axis_y.wrapping_neg(), axis_x);
    let mut first_stored = axis;
    let mut first_found = false;
    for _ in 0..256 {
        first = add_point(first, first_direction);
        if ctx.probe_point(first) {
            let candidate = add_point(first, first_stored);
            if ctx.probe_point(candidate) {
                first_found = true;
                break;
            }
        } else {
            first = sub_point(first, first_direction);
            let previous = first_stored;
            first_stored = first_direction;
            first_direction = (previous.0.wrapping_neg(), previous.1.wrapping_neg());
        }
    }
    let mut second = start;
    let mut second_direction = (axis_y, axis_x.wrapping_neg());
    let mut second_stored = axis;
    let mut second_found = false;
    for _ in 0..256 {
        second = add_point(second, second_direction);
        if ctx.probe_point(second) {
            let candidate = add_point(second, second_stored);
            if ctx.probe_point(candidate) {
                second_found = true;
                break;
            }
        } else {
            second = sub_point(second, second_direction);
            let previous = second_stored;
            second_stored = second_direction;
            second_direction = (previous.0.wrapping_neg(), previous.1.wrapping_neg());
        }
    }
    let chosen = match (first_found, second_found) {
        (false, true) => second,
        (true, false) => first,
        _ => {
            let target = walk.target;
            if pixel_distance_squared(first, target) < pixel_distance_squared(second, target) {
                first
            } else {
                second
            }
        }
    };
    walk.candidate = chosen;
    walk.candidate_set = true;
    first_found || second_found
}

/// Walk apply (`0x0803B934`, **confirmed** order of calls). Sets the facing from the candidate's offset,
/// plays animation 1 when it is not current, clears the footprint around the move, and moves the owner
/// by the candidate's offset scaled to `speed` along the major axis (`speed * d / major`, `div_rem`).
/// The ROM writes a scratch position into the player (`0x03001C34`) and restores it before any hook, so
/// it has no net effect and is not reproduced.
fn walk_apply<C: ObjectContext>(walk: &WalkState, ctx: &mut C) {
    let (own_x, own_y) = ctx.owner_position();
    let dx = (walk.candidate.0 >> 8).wrapping_sub(own_x >> 8);
    let dy = (walk.candidate.1 >> 8).wrapping_sub(own_y >> 8);
    let abs_dx = wrapping_abs(dx);
    let abs_dy = wrapping_abs(dy);
    let (facing, major) = if abs_dy < abs_dx {
        (if dx < 1 { 2 } else { 3 }, abs_dx)
    } else {
        (if dy < 1 { 1 } else { 0 }, abs_dy)
    };
    ctx.set_facing(facing);
    let major = if major == 0 { 1 } else { major };
    if !ctx.anim_is_current(1) {
        ctx.play_anim(1);
    }
    ctx.write_footprint(true);
    let scaled_x = walk.speed.wrapping_mul(dx.wrapping_mul(0x100)) >> 8;
    let scaled_y = walk.speed.wrapping_mul(dy.wrapping_mul(0x100));
    let divisor = major.wrapping_mul(0x100);
    let step_x = div_rem(scaled_x.wrapping_shl(8), divisor).map(|(quotient, _)| quotient);
    let step_y = div_rem((scaled_y >> 8) << 8, divisor).map(|(quotient, _)| quotient);
    if let (Some(step_x), Some(step_y)) = (step_x, step_y) {
        ctx.try_move(step_x, step_y);
    }
    ctx.write_footprint(false);
}

/// Counter 50 update (`0x0802A028`, **confirmed**): copies the player's position to the target. Within
/// `(dx*dx >> 8) + (dy*dy >> 8) <= 0x400` (24.8) it plays frame 0 and stays; otherwise it runs the walk
/// per-frame step. Never finishes. With no player it does nothing.
fn counter_50_update<C: ObjectContext>(walk: &mut WalkState, ctx: &mut C) -> Status {
    let Some(player) = ctx.target_position() else {
        return Status::Running;
    };
    walk.target = player;
    let (own_x, own_y) = ctx.owner_position();
    let dx = player.0.wrapping_sub(own_x);
    let dy = player.1.wrapping_sub(own_y);
    let near = (dx.wrapping_mul(dx) >> 8).wrapping_add(dy.wrapping_mul(dy) >> 8) < 0x401;
    if near {
        ctx.play_anim(0);
    } else {
        walk_frame(walk, ctx);
    }
    Status::Running
}

/// Walk to a point update (`0x0802E0A8`, **confirmed**): runs the walk per-frame step, then finishes when
/// the owner is within 0x800 (8 px) of the target on both axes.
fn walk_point_update<C: ObjectContext>(walk: &mut WalkState, ctx: &mut C) -> Status {
    walk_frame(walk, ctx);
    let (own_x, own_y) = ctx.owner_position();
    let near_x = wrapping_abs(walk.target.0.wrapping_sub(own_x)) < 0x800;
    let near_y = wrapping_abs(walk.target.1.wrapping_sub(own_y)) < 0x800;
    if near_x && near_y {
        Status::Finished
    } else {
        Status::Running
    }
}

/// Chase, near (`0x0801CDC0`, vtable `0x08049A2C`, **confirmed** control flow). Aligned on the minor axis
/// (gap under 3 px) it plays frame 1 and finishes, with the facing toward the player. Otherwise it steps
/// `speed` along the major axis toward the player and moves when the step is free; a blocked step finishes
/// the leaf. With no player it returns 0.
fn chase_near<C: ObjectContext>(speed: i32, ctx: &mut C) -> Status {
    let Some(player) = ctx.target_footprint() else {
        return Status::Running;
    };
    let own = ctx.own_footprint();
    let (player_cx, player_cy) = ((player[0] + player[2]) >> 1, (player[1] + player[3]) >> 1);
    let (own_cx, own_cy) = ((own[0] + own[2]) >> 1, (own[1] + own[3]) >> 1);
    let dx = player_cx - own_cx;
    let dy = player_cy - own_cy;
    let (abs_dx, abs_dy) = (wrapping_abs(dx), wrapping_abs(dy));
    let step = if abs_dy < abs_dx {
        if abs_dy < 3 {
            if ctx.anim_is_current(1) {
                ctx.play_anim(0);
            }
            ctx.set_facing(if dx < 1 { 2 } else { 3 });
            return Status::Finished;
        }
        let (facing, sign) = if dy < 1 { (1, -speed) } else { (0, speed) };
        ctx.set_facing(facing);
        (0, sign)
    } else {
        if abs_dx < 3 {
            if ctx.anim_is_current(1) {
                ctx.play_anim(0);
            }
            ctx.set_facing(u8::from(dy < 1));
            return Status::Finished;
        }
        let (facing, sign) = if dx < 1 { (2, -speed) } else { (3, speed) };
        ctx.set_facing(facing);
        (sign, 0)
    };
    ctx.write_footprint(true);
    let (own_x, own_y) = ctx.owner_position();
    let candidate = (own_x.wrapping_add(step.0), own_y.wrapping_add(step.1));
    if !ctx.probe_point(candidate) {
        if ctx.anim_is_current(1) {
            ctx.play_anim(0);
        }
        ctx.write_footprint(false);
        return Status::Finished;
    }
    if !ctx.anim_is_current(1) {
        ctx.play_anim(1);
    }
    ctx.set_owner_position(candidate);
    ctx.write_footprint(false);
    Status::Running
}

/// The shared move of the two steers: the owner's footprint is written while it moves, the owner moves by
/// `-(speed * d / major)` (full step, then a step of `speed` on x, then on y) and the call finishes when all
/// three are blocked. `dx`, `dy` are the player's centre minus the owner's; `major` is the larger magnitude.
fn steer_move<C: ObjectContext>(speed: i32, dx: i32, dy: i32, major: i32, ctx: &mut C) -> Status {
    ctx.write_footprint(true);
    let scaled_x = speed.wrapping_mul(dx.wrapping_mul(0x100)) >> 8;
    let scaled_y = speed.wrapping_mul(dy.wrapping_mul(0x100)) >> 8;
    let divisor = major.wrapping_mul(0x100);
    let step_x = div_rem(scaled_x.wrapping_shl(8), divisor).map(|(quotient, _)| quotient);
    let step_y = div_rem(scaled_y.wrapping_shl(8), divisor).map(|(quotient, _)| quotient);
    let (Some(step_x), Some(step_y)) = (step_x, step_y) else {
        ctx.write_footprint(false);
        return Status::Running;
    };
    let (own_x, own_y) = ctx.owner_position();
    let full = (own_x.wrapping_sub(step_x), own_y.wrapping_sub(step_y));
    let status = if ctx.probe_point(full) {
        ctx.set_owner_position(full);
        Status::Running
    } else {
        let x_sign = if dx < 0 { -speed } else { speed };
        let x_only = (own_x.wrapping_sub(x_sign), own_y);
        if ctx.probe_point(x_only) {
            ctx.set_owner_position(x_only);
            Status::Running
        } else {
            let y_sign = if dy < 0 { -speed } else { speed };
            let y_only = (own_x, own_y.wrapping_sub(y_sign));
            if ctx.probe_point(y_only) {
                ctx.set_owner_position(y_only);
                Status::Running
            } else {
                Status::Finished
            }
        }
    };
    ctx.write_footprint(false);
    status
}

/// Chase, steer (`0x08018C3A`, vtable `0x08049C58`, **confirmed** arithmetic, checked in the disassembly).
/// Without a player it finishes. The facing follows the dominant axis of the offset from the owner's centre
/// to the player's centre; with a zero offset it returns 0. Otherwise it switches to the chase state and
/// moves the owner by `-(speed * d / major)` (the sign is as read: the owner moves away from the player's
/// centre). The move tries the full step, then a step of `speed` on x, then on y, and finishes when all
/// three are blocked.
fn chase_steer<C: ObjectContext>(speed: i32, ctx: &mut C) -> Status {
    let Some(player) = ctx.target_footprint() else {
        return Status::Finished;
    };
    let own = ctx.own_footprint();
    let (player_cx, player_cy) = ((player[0] + player[2]) >> 1, (player[1] + player[3]) >> 1);
    let (own_cx, own_cy) = ((own[0] + own[2]) >> 1, (own[1] + own[3]) >> 1);
    let dx = player_cx - own_cx;
    let dy = player_cy - own_cy;
    let (abs_dx, abs_dy) = (wrapping_abs(dx), wrapping_abs(dy));
    let (facing, major) = if abs_dy < abs_dx {
        (if dx >= 0 { 3 } else { 2 }, abs_dx)
    } else {
        (u8::from(dy < 0), abs_dy)
    };
    ctx.set_facing(facing);
    if major == 0 {
        return Status::Running;
    }
    if ctx.anim_state() != CHASE_STEER_STATE {
        ctx.set_anim_frame(1);
        ctx.switch_anim_state(CHASE_STEER_STATE);
    }
    steer_move(speed, dx, dy, major, ctx)
}

/// Steer away (`0x0801CBA0`, the update of the leaf `0x0801CDA0`; **confirmed** arithmetic from the
/// decompile). The same steps as `chase_steer`: the owner moves by `-(speed * d / major)` and tries the full
/// step, then a step of `speed` on x, then on y, and finishes when all three are blocked. It differs in
/// three places: the facing follows the minor-axis rule (`dx < 1` gives 3 on the major x axis, `dy > 0` gives
/// 1 on the y axis); the owner plays animation 1 (`anim_is_current` then `play_anim`) before the step; and
/// it does not switch the animation state. Without a player it finishes; with a zero offset it returns 0.
fn steer_away<C: ObjectContext>(speed: i32, ctx: &mut C) -> Status {
    let Some(player) = ctx.target_footprint() else {
        return Status::Finished;
    };
    let own = ctx.own_footprint();
    let (player_cx, player_cy) = ((player[0] + player[2]) >> 1, (player[1] + player[3]) >> 1);
    let (own_cx, own_cy) = ((own[0] + own[2]) >> 1, (own[1] + own[3]) >> 1);
    let dx = player_cx - own_cx;
    let dy = player_cy - own_cy;
    let (abs_dx, abs_dy) = (wrapping_abs(dx), wrapping_abs(dy));
    let (facing, major) = if abs_dy < abs_dx {
        (if dx < 1 { 3 } else { 2 }, abs_dx)
    } else {
        (u8::from(dy > 0), abs_dy)
    };
    ctx.set_facing(facing);
    if major == 0 {
        return Status::Running;
    }
    if !ctx.anim_is_current(1) {
        ctx.play_anim(1);
    }
    steer_move(speed, dx, dy, major, ctx)
}

fn update_volley<C: ObjectContext>(
    timer: &mut u32,
    shots: &mut u32,
    rest: &mut u32,
    ctx: &mut C,
) -> Status {
    if *rest > 0 {
        *rest -= 1;
        if *rest == 0 {
            *shots = 0;
        }
        return Status::Running;
    }
    *timer += 1;
    if *timer < VOLLEY_PERIOD {
        return Status::Running;
    }
    *timer = 0;
    let choice = u8::from(ctx.rng().below(VOLLEY_CHOICE_THRESHOLD));
    ctx.spawn_projectile(choice);
    *shots += 1;
    if *shots >= VOLLEY_SHOTS {
        *rest = VOLLEY_REST;
    }
    Status::Running
}

/// The gate's predicate. `Err` names an unported predicate or a gate without its threshold; the
/// child then never runs.
fn evaluate_gate<C: ObjectContext>(
    kind: &GateKind,
    threshold: Option<u32>,
    ctx: &mut C,
) -> Result<bool, String> {
    Ok(match kind {
        GateKind::Unported(name) => return Err(format!("gate:{name}")),
        GateKind::PlayerBox => player_box_overlaps(ctx.own_box(), ctx.target_box()),
        GateKind::PlayerStateBox => {
            ctx.target_state() == Some(PLAYER_STATE_OBJECT)
                && grown_box_overlaps(ctx.own_box(), ctx.target_box(), PLAYER_STATE_GROW)
        }
        GateKind::Trigger => {
            let kind = ctx.owner_word(CONTACT_KIND_OFFSET) as u8;
            ctx.send_contact(kind)
        }
        GateKind::StaleWordBelow => {
            let limit = STALE_GATE_WORD.wrapping_shl(10) as i32;
            (ctx.owner_counter() as i32) < limit
        }
        GateKind::ObjectProximity => {
            if !ctx.proximity_target_active() {
                return Ok(false);
            }
            let Some(target) = ctx.target_sprite_box() else {
                return Ok(false);
            };
            match object_proximity(ctx.owner_sprite_box(), ctx.own_footprint(), target) {
                None => false,
                Some((facing, open)) => {
                    ctx.set_facing(facing);
                    open
                }
            }
        }
        GateKind::Proximity => {
            let limit = needed_threshold(kind, threshold)?;
            ctx.target_center().is_some_and(|target| {
                squared_distance(ctx.own_center(), target) <= i64::from(limit)
            })
        }
        GateKind::Far => {
            let limit = needed_threshold(kind, threshold)?;
            ctx.target_center()
                .is_some_and(|target| i64::from(limit) < squared_distance(ctx.own_center(), target))
        }
        GateKind::Random => {
            let limit = needed_threshold(kind, threshold)?;
            ctx.rng().below(limit)
        }
        GateKind::Timer { stamp_offset } => {
            let limit = needed_threshold(kind, threshold)?;
            let stamp = ctx.owner_word(*stamp_offset);
            let elapsed = ctx.frame_time().wrapping_sub(stamp) as i32;
            i64::from(limit) < i64::from(elapsed)
        }
        GateKind::OwnerWordEquals => {
            let limit = needed_threshold(kind, threshold)?;
            ctx.owner_word(WRITE_OWNER_OFFSET) == limit
        }
        GateKind::ShotEnd => {
            return Err(String::from("gate:shot_end is stateful (Live::ShotGate)"));
        }
    })
}

fn needed_threshold(kind: &GateKind, threshold: Option<u32>) -> Result<u32, String> {
    threshold.ok_or_else(|| format!("gate:{kind:?} without threshold"))
}

/// The owner's box and the target's box overlap strictly, the target's x edges inset by 6 px
/// (`0x08037B48`: `target.x0 + 6 < owner.x1`, `owner.x0 < target.x1 - 6`, and the y tests).
/// No target: no overlap.
fn player_box_overlaps(own: [i32; 4], target: Option<[i32; 4]>) -> bool {
    target.is_some_and(|[x0, y0, x1, y1]| {
        let (x0, x1) = (x0 + 6, x1 - 6);
        x0 < own[2] && own[0] < x1 && y0 < own[3] && own[1] < y1
    })
}

/// The owner's box is grown by this many pixels on each side in the player-state gate (`0x08029B58`, the
/// `+ 8` and `- 8` terms; **confirmed**).
const PLAYER_STATE_GROW: i32 = 8;

/// Owner word of the contact kind byte the trigger sends (`owner[+0x1D0]`, **confirmed**).
const CONTACT_KIND_OFFSET: u32 = 0x1D0;

/// Strict overlap of `own` grown by `grow` on every side with `target` (`0x08029B58`: `own.x0 - g < t.x1`,
/// `t.x0 < own.x1 + g`, and the y tests). No target: no overlap.
fn grown_box_overlaps(own: [i32; 4], target: Option<[i32; 4]>, grow: i32) -> bool {
    target.is_some_and(|[x0, y0, x1, y1]| {
        own[0] - grow < x1 && x0 < own[2] + grow && own[1] - grow < y1 && y0 < own[3] + grow
    })
}

/// The object-proximity predicate `0x08029ED8`, read from its disassembly (confirmed for the tests
/// and the facing values; the gate's meaning as "target near the owner" is inferred from the name).
/// `own` is the owner's frame rectangle, `footprint` its footprint rectangle, `target` the target's frame
/// rectangle. Returns `None` when the first overlap test fails, which writes no facing. Otherwise returns
/// the facing (0 = down, 1 = up, 2 = left, 3 = right) and whether the gate opens.
fn object_proximity(own: [i32; 4], footprint: [i32; 4], target: [i32; 4]) -> Option<(u8, bool)> {
    let [o0, o1, o2, o3] = own;
    let [t0, t1, t2, t3] = target;
    if !(o0 - 4 < t2 && t0 < o2 + 3 && o1 < t3 && t1 < o3 - 6) {
        return None;
    }
    let own_cx = (o0 + o2) >> 1;
    let own_cy = (o1 + o3) >> 1;
    let dx = ((t0 + t2) >> 1) - own_cx;
    let dy = ((t1 + t3) >> 1) - own_cy;
    if dx.abs() > dy.abs() {
        let facing = if dx > 0 { 3 } else { 2 };
        let (left, right) = if dx > 0 {
            (own_cx, o2 + 3)
        } else {
            (o0 - 4, own_cx)
        };
        let open = left < t2 && t0 < right && own_cy < t3 && t1 < o3 + 3;
        Some((facing, open))
    } else {
        let [f0, f1, f2, _] = footprint;
        let facing = if dy > 0 { 0 } else { 1 };
        let bottom = if dy > 0 { o3 - 6 } else { f1 };
        let open = f0 < t2 && t0 < f2 && o1 < t3 && t1 < bottom;
        Some((facing, open))
    }
}

fn squared_distance(first: (i32, i32), second: (i32, i32)) -> i64 {
    let dx = i64::from(first.0) - i64::from(second.0);
    let dy = i64::from(first.1) - i64::from(second.1);
    dx * dx + dy * dy
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use super::*;

    const FRAMES: u32 = 600;
    /// Component trees in `rom-content.json`, and how many reach an unported node after the ports
    /// (pinned so a regression shows up here). The extractor now takes every table entry 0..=826 as a
    /// root (827 trees) and walks the children of unknown constructors by pointer scan. Before that walk
    /// fix the extraction had 638 trees, reached from the type records only, and 519 / 408 unported.
    /// The player-state gate (`0x08029BB6`, 93 occurrences), the timer gate `0x08039854` (36) and the
    /// trigger gate (7) are ported, and so is the animation-step leaf `0x08018836` (39). That took the
    /// counts from 694 / 549 to 673 / 425 (measured by this test, not counted by hand).
    const TREE_COUNT: usize = 827;
    // The tier node (0x0802A288) is decoded: 28 fewer trees hold an Unported node (673 -> 645), and 46
    // fewer hold an undecoded leaf other than a static getter (425 -> 379).
    // This step decodes the static getters of the solid footprint `0x0802F21C` (object `0x030030FC`), the
    // profile-up leaf `0x0802E09E` (object `0x030030DC`), the profile-down getter `0x0802E036` (object
    // `0x030030D8`), the steer leaf `0x0802B7C6`, and the gate `0x0804EDD8`. 11 fewer trees hold an Unported
    // node (645 -> 634), and 10 fewer hold an undecoded leaf other than a static getter (379 -> 369). Most
    // of the 321 getter trees still wait on the other static getters (their objects are unported).
    const TREES_WITH_UNPORTED: usize = 634;
    const TREES_WITH_UNPORTED_EXCL_STATIC: usize = 369;
    /// Tier node leaves (`0x0802A288`) in the content's component trees, all decoded as `TierAttack`.
    const TIER_LEAVES: usize = 58;

    #[derive(Debug)]
    struct MockContext {
        own: (i32, i32),
        target: Option<(i32, i32)>,
        rng: GameRng,
        time: u32,
        owner: BTreeMap<u32, u32>,
        projectiles: Vec<(i32, i32)>,
        drain_calls: u32,
        drain_done: bool,
        velocity: Option<(i32, i32)>,
        footprint: [i32; 4],
        proximity_active: bool,
        facing: Option<u8>,
        owner_pos: (i32, i32),
        player_pos: Option<(i32, i32)>,
        player_footprint: Option<[i32; 4]>,
        /// Blocked rectangles in 24.8 `[x0, y0, x1, y1]`; a point inside one (`x0 <= x < x1`) is not free.
        walls: Vec<[i32; 4]>,
        footprint_writes: Vec<bool>,
        footprint_claimed: bool,
        counter: u32,
        current_anim: Option<u32>,
        anim_state: u32,
        frame_sets: Vec<u32>,
        state_switches: Vec<u32>,
        walk_phase: u8,
        moving: bool,
        target_state: Option<u32>,
        contacts: Vec<u8>,
        contact_accepted: bool,
        contact_gate: bool,
        tier: Option<u8>,
        profile: usize,
        attacks: Vec<AttackMessage>,
        attack_accepted: bool,
        sounds: Vec<u32>,
    }

    impl MockContext {
        fn new(target: Option<(i32, i32)>) -> Self {
            Self {
                own: (0, 0),
                target,
                rng: GameRng::from_state(0x1234, 0x5678),
                time: 0,
                owner: BTreeMap::new(),
                projectiles: Vec::new(),
                drain_calls: 0,
                drain_done: true,
                velocity: None,
                footprint: [0, 0, 16, 16],
                proximity_active: true,
                facing: None,
                owner_pos: (0, 0),
                player_pos: None,
                player_footprint: None,
                walls: Vec::new(),
                footprint_writes: Vec::new(),
                footprint_claimed: false,
                counter: 0,
                current_anim: None,
                anim_state: 0,
                frame_sets: Vec::new(),
                state_switches: Vec::new(),
                walk_phase: 0,
                moving: false,
                target_state: None,
                contacts: Vec::new(),
                contact_accepted: false,
                contact_gate: true,
                tier: Some(3),
                profile: 0,
                attacks: Vec::new(),
                attack_accepted: false,
                sounds: Vec::new(),
            }
        }
    }

    impl ObjectContext for MockContext {
        fn own_center(&self) -> (i32, i32) {
            self.own
        }

        fn target_center(&self) -> Option<(i32, i32)> {
            self.target
        }

        fn own_box(&self) -> [i32; 4] {
            box_around(self.own)
        }

        fn target_box(&self) -> Option<[i32; 4]> {
            self.target.map(box_around)
        }

        fn rng(&mut self) -> &mut GameRng {
            &mut self.rng
        }

        fn frame_time(&self) -> u32 {
            self.time
        }

        fn target_moving(&self) -> bool {
            self.moving
        }

        fn owner_word(&self, offset: u32) -> u32 {
            self.owner.get(&offset).copied().unwrap_or(0)
        }

        fn set_owner_word(&mut self, offset: u32, value: u32) {
            self.owner.insert(offset, value);
        }

        fn spawn_projectile(&mut self, choice: u8) {
            self.projectiles.push(volley_spawn_offset(choice));
        }

        fn contact_drain(&mut self) -> bool {
            self.drain_calls += 1;
            self.drain_done
        }

        fn set_velocity(&mut self, velocity: (i32, i32)) {
            self.velocity = Some(velocity);
        }

        fn own_footprint(&self) -> [i32; 4] {
            self.footprint
        }

        fn proximity_target_active(&self) -> bool {
            self.proximity_active
        }

        fn set_facing(&mut self, facing: u8) {
            self.facing = Some(facing);
        }

        fn owner_facing(&self) -> u8 {
            self.facing.unwrap_or(0)
        }

        fn target_footprint(&self) -> Option<[i32; 4]> {
            self.player_footprint
        }

        fn target_position(&self) -> Option<(i32, i32)> {
            self.player_pos
        }

        fn owner_position(&self) -> (i32, i32) {
            self.owner_pos
        }

        fn set_owner_position(&mut self, position: (i32, i32)) {
            self.owner_pos = position;
        }

        fn probe_point(&self, point: (i32, i32)) -> bool {
            point_is_free(&self.walls, point)
        }

        fn try_move(&mut self, dx: i32, dy: i32) -> (i32, i32) {
            let walls = &self.walls;
            let applied = move_with_probe(self.owner_pos, (dx, dy), |point| {
                point_is_free(walls, point)
            });
            self.owner_pos = add_point(self.owner_pos, applied);
            applied
        }

        fn write_footprint(&mut self, set: bool) {
            self.footprint_writes.push(set);
        }

        fn owner_counter(&self) -> u32 {
            self.counter
        }

        fn claim_solid_footprint(&mut self) {
            if !self.footprint_claimed {
                self.footprint_claimed = true;
                self.write_footprint(true);
            }
        }

        fn anim_is_current(&self, arg: u32) -> bool {
            self.current_anim == Some(arg)
        }

        fn play_anim(&mut self, arg: u32) {
            self.current_anim = Some(arg);
        }

        fn set_anim_frame(&mut self, arg: u32) {
            self.frame_sets.push(arg);
        }

        fn anim_state(&self) -> u32 {
            self.anim_state
        }

        fn switch_anim_state(&mut self, state: u32) {
            self.anim_state = state;
            self.state_switches.push(state);
        }

        fn take_walk_phase(&mut self) -> u8 {
            let phase = self.walk_phase;
            self.walk_phase = (phase + 1) & 7;
            phase
        }

        fn target_state(&self) -> Option<u32> {
            self.target_state
        }

        fn send_contact(&mut self, kind: u8) -> bool {
            self.contacts.push(kind);
            self.contact_accepted
        }

        fn target_contact(&self) -> bool {
            self.target.is_some() && self.contact_gate
        }

        fn attack_tier(&self) -> Option<u8> {
            self.tier
        }

        fn owner_profile(&self) -> usize {
            self.profile
        }

        fn set_owner_profile(&mut self, profile: usize) {
            self.profile = profile;
        }

        fn owner_sprite_box(&self) -> [i32; 4] {
            box_around(self.own)
        }

        fn target_sprite_box(&self) -> Option<[i32; 4]> {
            self.target.map(box_around)
        }

        fn send_attack(&mut self, message: AttackMessage) -> bool {
            self.attacks.push(message);
            self.attack_accepted
        }

        fn play_sound(&mut self, index: u32) {
            self.sounds.push(index);
        }
    }

    fn tier_leaf() -> Node {
        Node::Leaf {
            kind: LeafKind::TierAttack,
            params: LeafParams::default(),
        }
    }

    #[test]
    fn tier_is_picked_from_the_profile_bytes_in_the_constructor_order() {
        let cases = [
            (7, 1, 1, 1, 3),
            (7, 1, 1, 0, 2),
            (6, 1, 1, 1, 2),
            (6, 1, 0, 1, 1),
            (5, 1, 1, 1, 1),
            (5, 0, 1, 1, 0),
            (4, 1, 1, 1, 0),
        ];
        for (byte0, word_64, word_68, word_6c, expected) in cases {
            let words = ProfileTierWords {
                byte0,
                word_64,
                word_68,
                word_6c,
            };
            assert_eq!(tier_from_profile(words), expected, "{words:?}");
        }
    }

    #[test]
    fn tier_geometry_faces_the_dominant_axis_and_offers_the_box_on_that_side() {
        let owner = [-8, -8, 8, 8];
        let footprint = [-8, -4, 8, 8];
        let right = tier_attack_geometry(owner, footprint, [32, -8, 48, 8]);
        assert_eq!(right.facing, 3);
        assert_eq!(right.hit_box, [0, 0, 11, 11]);
        let left = tier_attack_geometry(owner, footprint, [-48, -8, -32, 8]);
        assert_eq!(left.facing, 2);
        assert_eq!(left.hit_box, [-12, 0, 0, 11]);
        let down = tier_attack_geometry(owner, footprint, [-8, 32, 8, 48]);
        assert_eq!(down.facing, 0);
        assert_eq!(down.hit_box, [-8, -8, 8, 2]);
        let up = tier_attack_geometry(owner, footprint, [-8, -48, 8, -32]);
        assert_eq!(up.facing, 1);
        assert_eq!(up.hit_box, [-8, -8, 8, -4]);
        let tie = tier_attack_geometry(owner, footprint, [32, 32, 48, 48]);
        assert_eq!(tie.facing, 0, "equal axes take the vertical branch");
    }

    #[test]
    fn tier_enter_faces_the_target_and_plays_an_attack_animation_in_range() {
        let mut ctx = MockContext::new(Some((40, 0)));
        let mut object = ObjectBehaviour::start(&library(vec![(1, tier_leaf())]), 1, &mut ctx)
            .expect("root starts");
        assert_eq!(ctx.facing, Some(3));
        assert_eq!(ctx.attacks.len(), 1);
        let message = ctx.attacks[0];
        assert_eq!(message.hit_box, [0, 0, 11, 11]);
        assert_eq!(message.side, 3);
        assert_eq!(message.hit, TIER_ATTACK_HIT);
        let played = ctx.current_anim.expect("an attack animation plays");
        assert!(
            (TIER_ANIM_BASE..TIER_ANIM_BASE + 3).contains(&played),
            "played {played}"
        );
        let library = library(vec![(1, tier_leaf())]);
        ctx.current_anim = Some(0);
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
    }

    #[test]
    fn tier_enter_does_nothing_without_contact_or_a_tier() {
        let mut ctx = MockContext::new(Some((40, 0)));
        ctx.contact_gate = false;
        let _ = ObjectBehaviour::start(&library(vec![(1, tier_leaf())]), 1, &mut ctx);
        assert_eq!(ctx.facing, None);
        assert!(ctx.attacks.is_empty());
        assert_eq!(ctx.current_anim, None);
        let mut ctx = MockContext::new(Some((40, 0)));
        ctx.tier = None;
        let _ = ObjectBehaviour::start(&library(vec![(1, tier_leaf())]), 1, &mut ctx);
        assert!(ctx.attacks.is_empty());
    }

    #[test]
    fn tier_enter_draws_the_sound_choice_only_for_an_accepted_attack_with_another_profile() {
        let run = |profile: usize, accepted: bool| {
            let mut ctx = MockContext::new(Some((40, 0)));
            ctx.profile = profile;
            ctx.attack_accepted = accepted;
            let _ = ObjectBehaviour::start(&library(vec![(1, tier_leaf())]), 1, &mut ctx);
            ctx.rng.state()
        };
        let plain = run(0, true);
        let fixed = run(TIER_SOUND_FIXED[0], true);
        let rejected = run(0, false);
        let mut one_more = GameRng::from_state(fixed[0], fixed[1]);
        one_more.next_range(TIER_SOUND_RANGE);
        assert_eq!(
            plain,
            one_more.state(),
            "an accepted attack draws the sound choice"
        );
        assert_ne!(rejected, plain, "a rejected attack draws no sound choice");
    }

    #[test]
    fn tier_enter_plays_the_bank_entry_of_its_profile_set_only_when_accepted() {
        let played = |profile: usize, accepted: bool| {
            let mut ctx = MockContext::new(Some((40, 0)));
            ctx.profile = profile;
            ctx.attack_accepted = accepted;
            let _ = ObjectBehaviour::start(&library(vec![(1, tier_leaf())]), 1, &mut ctx);
            ctx.sounds
        };
        assert_eq!(
            played(TIER_SOUND_FIXED[0], true),
            vec![TIER_SOUND_FIXED_INDEX]
        );
        assert_eq!(played(TIER_SOUND_ALT[0], true), vec![TIER_SOUND_ALT_INDEX]);
        let other = played(0, true);
        assert!(
            other == vec![TIER_SOUND_OTHER_INDEX] || other == vec![TIER_SOUND_OTHER_INDEX + 1],
            "the other profiles play entry 48 or 49, played {other:?}"
        );
        assert!(
            played(0, false).is_empty(),
            "a rejected attack plays nothing"
        );
    }

    #[test]
    fn tier_node_leaves_in_the_content_decode_and_none_is_unported() {
        let library = load_content();
        let mut leaves = 0_usize;
        for index in library.indices().collect::<Vec<_>>() {
            let names = library.unported_closure(index);
            assert!(
                names.iter().all(|name| !name.contains("0x0802a288")),
                "component {index} still names the tier node: {names:?}"
            );
            leaves += library
                .root(index)
                .map_or(0, |root| count_leaves(root, &LeafKind::TierAttack));
        }
        assert_eq!(leaves, TIER_LEAVES, "tier leaves in the component trees");
    }

    fn count_leaves(node: &Node, wanted: &LeafKind) -> usize {
        match node {
            Node::Race(children)
            | Node::All(children)
            | Node::Any(children)
            | Node::Sequence(children) => children
                .iter()
                .map(|child| count_leaves(child, wanted))
                .sum(),
            Node::Unported { children, .. } => children
                .iter()
                .map(|child| count_leaves(child, wanted))
                .sum(),
            Node::Gate { child, .. } => count_leaves(child, wanted),
            Node::Leaf { kind, .. } => usize::from(kind == wanted),
            _ => 0,
        }
    }

    fn point_is_free(walls: &[[i32; 4]], (x, y): (i32, i32)) -> bool {
        !walls
            .iter()
            .any(|&[x0, y0, x1, y1]| x0 <= x && x < x1 && y0 <= y && y < y1)
    }

    fn load_content() -> BehaviourLibrary {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content/rom-content.json");
        let bytes = std::fs::read(path).expect("rom-content.json is in assets/content");
        BehaviourLibrary::from_manifest(&bytes).expect("component trees load")
    }

    fn library(roots: Vec<(u32, Node)>) -> BehaviourLibrary {
        BehaviourLibrary {
            roots: roots.into_iter().collect(),
        }
    }

    fn wait(frames: u32) -> Node {
        Node::Leaf {
            kind: LeafKind::WaitFrames,
            params: LeafParams {
                word_0c: Some(frames),
                ..LeafParams::default()
            },
        }
    }

    fn wait_one() -> Node {
        Node::Leaf {
            kind: LeafKind::WaitOne,
            params: LeafParams::default(),
        }
    }

    fn gate(kind: GateKind, threshold: u32, child: Node) -> Node {
        Node::Gate {
            kind,
            params: GateParams {
                threshold: Some(threshold),
            },
            child: Box::new(child),
        }
    }

    /// A 16 by 16 px box centred on `centre`.
    fn box_around(centre: (i32, i32)) -> [i32; 4] {
        [centre.0 - 8, centre.1 - 8, centre.0 + 8, centre.1 + 8]
    }

    fn step(
        object: &mut ObjectBehaviour,
        library: &BehaviourLibrary,
        ctx: &mut MockContext,
    ) -> Status {
        ctx.time += 1;
        object.step(library, ctx).status
    }

    #[test]
    fn component_249_moves_into_the_near_branch() {
        let library = load_content();
        let mut object = ObjectBehaviour::start(&library, 249, &mut MockContext::new(None))
            .expect("component 249 exists");
        let mut far = MockContext::new(Some((1000, 1000)));

        assert_eq!(step(&mut object, &library, &mut far), Status::Pushed(99));
        assert_eq!(object.component(), Some(99));
        for _ in 1..FRAMES {
            assert_eq!(step(&mut object, &library, &mut far), Status::Running);
        }
        assert_eq!(
            object.component(),
            Some(99),
            "far player keeps component 99"
        );
        assert!(!object.is_finished());

        let mut near = MockContext::new(Some((50, 50)));
        assert_eq!(step(&mut object, &library, &mut near), Status::Pushed(100));
        assert_eq!(
            object.component(),
            Some(100),
            "near player pushes component 100"
        );

        let report = object.step(&library, &mut near);
        assert_eq!(report.status, Status::Running);
        assert_eq!(
            near.owner_word(WRITE_OWNER_OFFSET),
            1,
            "the one-shot write of component 100 runs on the first frame"
        );
        assert!(
            !report.unported.contains("gate:object_proximity_0x08029ed8"),
            "the object-proximity gate is ported; the owner at the origin is too far to open it"
        );
    }

    #[test]
    fn every_component_tree_steps_600_frames() {
        let library = load_content();
        assert!(!library.is_empty());
        let mut with_unported = 0_usize;
        let mut with_undecoded_leaf = 0_usize;
        for index in library.indices().collect::<Vec<_>>() {
            let names = library.unported_closure(index);
            if !names.is_empty() {
                with_unported += 1;
            }
            if names.iter().any(|name| name != "static_getter") {
                with_undecoded_leaf += 1;
            }
            for target in [Some((0, 0)), Some((100_000, 100_000)), None] {
                let mut object =
                    ObjectBehaviour::start(&library, index, &mut MockContext::new(None))
                        .expect("indexed root starts");
                let mut ctx = MockContext::new(target);
                for _ in 0..FRAMES {
                    step(&mut object, &library, &mut ctx);
                }
            }
        }
        eprintln!(
            "component trees: {}; with an Unported node (incl. static getters): {with_unported}; \
             with an Unported node other than a static getter: {with_undecoded_leaf}",
            library.len()
        );
        assert_eq!(library.len(), TREE_COUNT);
        assert_eq!(with_unported, TREES_WITH_UNPORTED);
        assert_eq!(with_undecoded_leaf, TREES_WITH_UNPORTED_EXCL_STATIC);
    }

    #[test]
    fn solid_footprint_claims_once_and_finishes_at_once() {
        let library = library(vec![(1, Node::Iwram(IwramNode::SolidFootprint))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(ctx.footprint_writes, vec![true]);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
        assert_eq!(ctx.footprint_writes, vec![true], "the claim is made once");
    }

    #[test]
    fn steer_moves_along_the_facing_vector_and_never_finishes() {
        let library = library(vec![(
            1,
            Node::Leaf {
                kind: LeafKind::Steer {
                    chance: 0,
                    speed: 128,
                },
                params: LeafParams::default(),
            },
        )]);
        let mut ctx = MockContext::new(None);
        ctx.facing = Some(3);
        ctx.owner_pos = (0, 0);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(
            ctx.owner_pos,
            (128, 0),
            "half a pixel right per frame at speed 128"
        );
        assert_eq!(ctx.current_anim, Some(1), "the walk animation plays");
    }

    #[test]
    fn profile_up_swaps_the_profile_once_in_the_transform_state() {
        let library = library(vec![(1, Node::Iwram(IwramNode::ProfileUp))]);
        let mut ctx = MockContext::new(None);
        ctx.profile = 0x5E;
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(ctx.anim_state, TRANSFORM_STATE);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
        assert_eq!(ctx.profile, 0x60);
    }

    #[test]
    fn stale_word_gate_opens_only_below_the_stale_word() {
        let open = gate(GateKind::StaleWordBelow, 0, Node::PushState(9));
        let tree = library(vec![(1, open), (9, wait_one())]);
        let mut ctx = MockContext::new(None);
        ctx.counter = 0xEB000;
        let mut object = ObjectBehaviour::start(&tree, 1, &mut ctx).expect("root");
        assert_eq!(step(&mut object, &tree, &mut ctx), Status::Pushed(9));

        let closed = gate(GateKind::StaleWordBelow, 0, Node::PushState(9));
        let tree = library(vec![(1, closed)]);
        let mut ctx = MockContext::new(None);
        ctx.counter = 0x0300_0000;
        let mut object = ObjectBehaviour::start(&tree, 1, &mut ctx).expect("root");
        assert_eq!(step(&mut object, &tree, &mut ctx), Status::Running);
    }

    #[test]
    fn wait_frames_finishes_on_the_nth_update() {
        let library = library(vec![(1, wait(3))]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
        assert!(object.is_finished());
    }

    #[test]
    fn wait_frames_zero_finishes_at_once() {
        let library = library(vec![(1, wait(0))]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(
            step(&mut object, &library, &mut MockContext::new(None)),
            Status::Finished
        );
    }

    #[test]
    fn sequence_keeps_its_index_across_frames() {
        let library = library(vec![
            (1, Node::Sequence(vec![wait(2), Node::PushState(7)])),
            (7, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Pushed(7));
        assert_eq!(object.component(), Some(7));
    }

    #[test]
    fn race_ends_at_the_first_child_to_finish() {
        let library = library(vec![(1, Node::Race(vec![wait(5), wait_one()]))]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(
            step(&mut object, &library, &mut MockContext::new(None)),
            Status::Finished
        );
    }

    #[test]
    fn closed_gate_never_runs_its_child() {
        let library = library(vec![
            (1, gate(GateKind::Proximity, 100, Node::PushState(9))),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        for _ in 0..10 {
            assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        }
        ctx.target = Some((0, 0));
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Pushed(9));
    }

    #[test]
    fn proximity_and_far_use_squared_centre_distance() {
        let proximity = library(vec![
            (1, gate(GateKind::Proximity, 25, Node::PushState(9))),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&proximity, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(Some((5, 0)));
        assert_eq!(step(&mut object, &proximity, &mut ctx), Status::Pushed(9));

        let far = library(vec![
            (1, gate(GateKind::Far, 25, Node::PushState(9))),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&far, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(
            step(&mut object, &far, &mut MockContext::new(Some((5, 0)))),
            Status::Running
        );
        assert_eq!(
            step(&mut object, &far, &mut MockContext::new(Some((6, 0)))),
            Status::Pushed(9)
        );
        let mut object =
            ObjectBehaviour::start(&far, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(
            step(&mut object, &far, &mut MockContext::new(None)),
            Status::Running
        );
    }

    #[test]
    fn random_gate_uses_the_game_rng() {
        let never = library(vec![
            (1, gate(GateKind::Random, 0, Node::PushState(9))),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&never, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        for _ in 0..100 {
            assert_eq!(step(&mut object, &never, &mut ctx), Status::Running);
        }
        let always = library(vec![
            (1, gate(GateKind::Random, 0x1_0000, Node::PushState(9))),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&always, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(step(&mut object, &always, &mut ctx), Status::Pushed(9));
    }

    fn anim_step_leaf() -> Node {
        Node::Leaf {
            kind: LeafKind::AnimStep,
            params: LeafParams::default(),
        }
    }

    #[test]
    fn player_state_box_opens_only_in_the_player_state_and_near_the_box() {
        let library = library(vec![
            (
                1,
                Node::Gate {
                    kind: GateKind::PlayerStateBox,
                    params: GateParams::default(),
                    child: Box::new(Node::PushState(9)),
                },
            ),
            (9, wait_one()),
        ]);
        // The owner's box is [92, 108) in both axes; grown by 8 px it is [84, 116).
        // A target centred at (120, 100) has the box [112, 128) x [92, 108), which overlaps the grown box.
        let overlapping = (120, 100);
        // Centred at (124, 100) its left edge is 116, which only touches the grown box: no overlap.
        let touching = (124, 100);

        let mut in_state = MockContext::new(Some(overlapping));
        in_state.own = (100, 100);
        in_state.target_state = Some(PLAYER_STATE_OBJECT);
        let mut object = ObjectBehaviour::start(&library, 1, &mut in_state).expect("root");
        assert_eq!(
            object.step(&library, &mut in_state).status,
            Status::Pushed(9)
        );

        let mut other_state = MockContext::new(Some(overlapping));
        other_state.own = (100, 100);
        other_state.target_state = Some(PLAYER_STATE_OBJECT + 0x10);
        let mut object = ObjectBehaviour::start(&library, 1, &mut other_state).expect("root");
        assert_eq!(
            object.step(&library, &mut other_state).status,
            Status::Running
        );

        let mut touch = MockContext::new(Some(touching));
        touch.own = (100, 100);
        touch.target_state = Some(PLAYER_STATE_OBJECT);
        let mut object = ObjectBehaviour::start(&library, 1, &mut touch).expect("root");
        assert_eq!(object.step(&library, &mut touch).status, Status::Running);

        let mut no_player = MockContext::new(None);
        no_player.own = (100, 100);
        no_player.target_state = Some(PLAYER_STATE_OBJECT);
        let mut object = ObjectBehaviour::start(&library, 1, &mut no_player).expect("root");
        assert_eq!(
            object.step(&library, &mut no_player).status,
            Status::Running
        );
    }

    #[test]
    fn timer_gate_on_the_animation_stamp_reads_the_frame_the_step_ended() {
        let library = library(vec![
            (
                1,
                Node::Sequence(vec![
                    anim_step_leaf(),
                    gate(
                        GateKind::Timer {
                            stamp_offset: TIMER_STAMP_OFFSET_C,
                        },
                        3,
                        Node::PushState(9),
                    ),
                ]),
            ),
            (9, wait_one()),
        ]);
        let mut ctx = MockContext::new(None);
        ctx.time = 10;
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(
            ctx.owner_word(ANIM_STEP_FLAG_OFFSET),
            1,
            "enter sets the flag"
        );
        assert_eq!(
            ctx.current_anim,
            Some(ANIM_STEP_ARG),
            "enter plays animation 7"
        );
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(
            ctx.owner_word(TIMER_STAMP_OFFSET_C),
            10,
            "the step stamps the frame it ends"
        );
        assert_eq!(
            ctx.owner_word(ANIM_STEP_FLAG_OFFSET),
            0,
            "the exit clears the flag"
        );

        // Elapsed is time - 10; the gate needs more than 3 frames, so it opens at time 14.
        for time in 11..=13 {
            ctx.time = time;
            assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        }
        ctx.time = 14;
        assert_eq!(object.step(&library, &mut ctx).status, Status::Pushed(9));
    }

    #[test]
    fn animation_step_plays_seven_only_when_it_is_not_current() {
        let library = library(vec![(1, anim_step_leaf())]);
        let mut ctx = MockContext::new(None);
        ctx.current_anim = Some(2);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
        assert_eq!(ctx.current_anim, Some(ANIM_STEP_ARG));

        let mut ctx = MockContext::new(None);
        ctx.current_anim = Some(ANIM_STEP_ARG);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        ctx.frame_sets.clear();
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
        assert_eq!(ctx.current_anim, Some(ANIM_STEP_ARG));
    }

    #[test]
    fn trigger_sends_the_owner_kind_and_opens_when_accepted() {
        let library = library(vec![
            (
                1,
                Node::Gate {
                    kind: GateKind::Trigger,
                    params: GateParams::default(),
                    child: Box::new(Node::PushState(9)),
                },
            ),
            (9, wait_one()),
        ]);
        let mut refused = MockContext::new(None);
        refused.owner.insert(0x1D0, 2);
        let mut object = ObjectBehaviour::start(&library, 1, &mut refused).expect("root");
        assert_eq!(object.step(&library, &mut refused).status, Status::Running);
        assert_eq!(refused.contacts, vec![2]);

        let mut accepted = MockContext::new(None);
        accepted.contact_accepted = true;
        accepted.owner.insert(0x1D0, 0);
        let mut object = ObjectBehaviour::start(&library, 1, &mut accepted).expect("root");
        assert_eq!(
            object.step(&library, &mut accepted).status,
            Status::Pushed(9)
        );
        assert_eq!(accepted.contacts, vec![0]);
    }

    #[test]
    fn manifest_maps_the_three_new_gate_constructors_and_the_animation_step() {
        let manifest = br#"{"object_sprites":{"components":[
            {"index":1,"tree":{"kind":"gate","ctor":"0x08029bb6","predicate":"player_state_box_0x08029b58",
              "child_offset":"0x0c","child":{"kind":"push_state","ctor":"0x0801890a","state":9}}},
            {"index":2,"tree":{"kind":"gate","ctor":"0x08039854","predicate":"timer_0x0804ed78",
              "child_offset":"0x10","threshold":12,"child":{"kind":"wait_one","ctor":"0x0802ccfe"}}},
            {"index":3,"tree":{"kind":"gate","ctor":"0x08039102","predicate":"trigger_0x0803909c",
              "child_offset":"0x0c","child":{"kind":"push_state","ctor":"0x0801890a","state":9}}},
            {"index":4,"tree":{"kind":"unknown","ctor":"0x08018836","params":{}}},
            {"index":9,"tree":{"kind":"wait_one","ctor":"0x0802ccfe"}}]}}"#;
        let library = BehaviourLibrary::from_manifest(manifest).expect("loads");
        assert_eq!(
            library.root(1),
            Some(&Node::Gate {
                kind: GateKind::PlayerStateBox,
                params: GateParams { threshold: None },
                child: Box::new(Node::PushState(9)),
            })
        );
        assert_eq!(
            library.root(2),
            Some(&Node::Gate {
                kind: GateKind::Timer {
                    stamp_offset: TIMER_STAMP_OFFSET_C,
                },
                params: GateParams {
                    threshold: Some(12),
                },
                child: Box::new(Node::Leaf {
                    kind: LeafKind::WaitOne,
                    params: LeafParams::default(),
                }),
            })
        );
        assert!(matches!(
            library.root(3),
            Some(Node::Gate {
                kind: GateKind::Trigger,
                ..
            })
        ));
        assert_eq!(library.root(4), Some(&anim_step_leaf()));
        assert!(library.unported_closure(1).is_empty());
        assert!(library.unported_closure(2).is_empty());
        assert!(library.unported_closure(3).is_empty());
        assert!(library.unported_closure(4).is_empty());
    }

    #[test]
    fn timer_gate_compares_elapsed_frames_with_the_stamp() {
        let library = library(vec![
            (
                1,
                gate(
                    GateKind::Timer {
                        stamp_offset: TIMER_STAMP_OFFSET,
                    },
                    50,
                    Node::PushState(9),
                ),
            ),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        ctx.time = 40;
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        ctx.time = 100;
        assert_eq!(object.step(&library, &mut ctx).status, Status::Pushed(9));
    }

    #[test]
    fn contact_drain_leaf_runs_each_frame_and_finishes_when_no_hit_can_land() {
        let library = library(vec![(
            1,
            Node::Leaf {
                kind: LeafKind::ContactDrain,
                params: LeafParams::default(),
            },
        )]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        ctx.drain_done = false;
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        ctx.drain_done = true;
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
        assert_eq!(ctx.drain_calls, 3);
    }

    #[test]
    fn the_or_composite_of_component_143_decodes_to_the_drain_and_the_shot_end() {
        let library = load_content();
        let Some(Node::Sequence(children)) = library.root(143) else {
            panic!("component 143 is a sequence");
        };
        let Some(Node::Any(or_children)) = children.first() else {
            panic!("the first step is the OR composite");
        };
        let [
            Node::Leaf {
                kind: LeafKind::ContactDrain,
                ..
            },
            Node::Gate {
                kind: GateKind::ShotEnd,
                child,
                ..
            },
        ] = or_children.as_slice()
        else {
            panic!("the drain, then the shot end gate: {or_children:?}");
        };
        assert!(
            matches!(**child, Node::PushState(144)),
            "the shot end pushes component 144"
        );
        assert!(library.unported_closure(143).is_empty());
    }

    #[test]
    fn component_144_is_the_steer_away_then_the_far_push() {
        let library = load_content();
        let Some(Node::Race(children)) = library.root(144) else {
            panic!("component 144 is a race");
        };
        let [
            Node::Gate {
                kind: GateKind::Proximity,
                params: near_params,
                child: near,
            },
            Node::Gate {
                kind: GateKind::Far,
                params: far_params,
                child: far,
            },
        ] = children.as_slice()
        else {
            panic!("the near gate, then the far gate: {children:?}");
        };
        assert_eq!(near_params.threshold, Some(3136));
        assert_eq!(far_params.threshold, Some(3136));
        assert!(matches!(
            **near,
            Node::Leaf {
                kind: LeafKind::SteerAway,
                params: LeafParams {
                    word_0c: Some(256),
                    ..
                },
            }
        ));
        assert!(matches!(**far, Node::PushState(142)));
        assert!(library.unported_closure(144).is_empty());
    }

    #[test]
    fn or_composite_finishes_when_any_child_finishes() {
        let library = library(vec![(1, Node::Any(vec![wait(1), wait(5)]))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
    }

    #[test]
    fn or_composite_waits_for_the_first_of_its_children_to_finish() {
        let library = library(vec![(1, Node::Any(vec![wait(3), wait(2)]))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
    }

    #[test]
    fn or_composite_passes_a_push_up_at_once() {
        let library = library(vec![
            (1, Node::Any(vec![wait(5), Node::PushState(9)])),
            (9, wait_one()),
        ]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Pushed(9));
    }

    #[test]
    fn or_composite_with_no_children_runs_forever() {
        let library = library(vec![(1, Node::Any(Vec::new()))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
    }

    fn shot_end_library() -> BehaviourLibrary {
        library(vec![
            (
                1,
                Node::Gate {
                    kind: GateKind::ShotEnd,
                    params: GateParams::default(),
                    child: Box::new(Node::PushState(9)),
                },
            ),
            (9, wait_one()),
        ])
    }

    #[test]
    fn shot_end_pushes_its_child_after_nine_counted_frames_of_movement() {
        let library = shot_end_library();
        let mut ctx = MockContext::new(None);
        ctx.moving = true;
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        for frame in 1..=SHOT_END_COUNT {
            ctx.time = frame;
            assert_eq!(
                step(&mut object, &library, &mut ctx),
                Status::Running,
                "frame {frame}"
            );
        }
        ctx.time = SHOT_END_COUNT + 1;
        assert_eq!(
            step(&mut object, &library, &mut ctx),
            Status::Pushed(9),
            "the shot ends by pushing component 144 in the real tree"
        );
    }

    #[test]
    fn shot_end_does_not_end_while_the_target_stands_still() {
        let library = shot_end_library();
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        for frame in 1..=200 {
            ctx.time = frame;
            assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        }
    }

    #[test]
    fn shot_end_count_restarts_after_a_gap_longer_than_the_gap() {
        let library = shot_end_library();
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        ctx.moving = true;
        for frame in 1..=5 {
            ctx.time = frame;
            step(&mut object, &library, &mut ctx);
        }
        ctx.moving = false;
        ctx.time = 5 + SHOT_END_GAP;
        step(&mut object, &library, &mut ctx);
        ctx.time = 5 + SHOT_END_GAP + 1;
        step(&mut object, &library, &mut ctx);
        ctx.moving = true;
        for frame in 0..SHOT_END_COUNT {
            ctx.time = 5 + SHOT_END_GAP + 2 + frame;
            assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        }
    }

    #[test]
    fn write_owner_word_sets_the_field_and_finishes() {
        let library = library(vec![(
            1,
            Node::Leaf {
                kind: LeafKind::WriteOwnerWord,
                params: LeafParams {
                    word_0c: Some(1),
                    ..LeafParams::default()
                },
            },
        )]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
        assert_eq!(ctx.owner_word(WRITE_OWNER_OFFSET), 1);
    }

    #[test]
    fn volley_fires_every_120_frames_eight_times_then_rests() {
        let library = library(vec![(
            1,
            Node::Leaf {
                kind: LeafKind::Volley,
                params: LeafParams::default(),
            },
        )]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        for _ in 0..119 {
            assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        }
        assert!(ctx.projectiles.is_empty());
        step(&mut object, &library, &mut ctx);
        assert_eq!(ctx.projectiles.len(), 1);
        for _ in 0..(960 - 120) {
            step(&mut object, &library, &mut ctx);
        }
        assert_eq!(ctx.projectiles.len(), 8);
        for _ in 0..(VOLLEY_REST + VOLLEY_PERIOD) {
            step(&mut object, &library, &mut ctx);
        }
        assert_eq!(ctx.projectiles.len(), 9);
        assert!(!object.is_finished());
    }

    #[test]
    fn unported_leaf_never_finishes_and_is_reported() {
        let library = library(vec![(
            1,
            Node::Leaf {
                kind: LeafKind::Unported(String::from("drift")),
                params: LeafParams::default(),
            },
        )]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        for _ in 0..5 {
            let report = object.step(&library, &mut ctx);
            assert_eq!(report.status, Status::Running);
            assert!(report.unported.contains("leaf:drift"));
        }
        assert!(!object.is_finished());
    }

    #[test]
    fn unported_gate_never_runs_its_child() {
        let library = library(vec![(
            1,
            Node::Gate {
                kind: GateKind::Unported(String::from("trigger_0x0803909c")),
                params: GateParams { threshold: None },
                child: Box::new(Node::PushState(9)),
            },
        )]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let report = object.step(&library, &mut MockContext::new(Some((0, 0))));
        assert_eq!(report.status, Status::Running);
        assert!(report.unported.contains("gate:trigger_0x0803909c"));
    }

    #[test]
    fn push_to_a_missing_component_is_reported_and_keeps_the_state() {
        let library = library(vec![(1, Node::PushState(42))]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let report = object.step(&library, &mut MockContext::new(None));
        assert_eq!(report.status, Status::Running);
        assert!(report.unported.contains("missing component 42"));
        assert_eq!(object.component(), Some(1));
    }

    #[test]
    fn manifest_loader_reads_nested_gate_children() {
        let manifest = br#"{"object_sprites":{"components":[{"index":5,"tree":{
            "kind":"composite","ctor":"0x0801920e","children":[
              {"kind":"gate","ctor":"0x08029d14","predicate":"proximity_0x08029c90","threshold":10000,
               "child":{"kind":"push_state","ctor":"0x0801890a","state":7}},
              {"kind":"static_getter","ctor":"0x080299a2","returns":"0x03002fec"}]}}]}}"#;
        let library = BehaviourLibrary::from_manifest(manifest).expect("loads");
        let expected = Node::Race(vec![
            gate(GateKind::Proximity, 10_000, Node::PushState(7)),
            Node::StaticGetter(0x0300_2FEC),
        ]);
        assert_eq!(library.root(5), Some(&expected));
    }

    fn dispatch(index: u32) -> Node {
        Node::Dispatch(index)
    }

    #[test]
    fn dispatch_runs_the_referenced_root_in_place() {
        let library = library(vec![(1, dispatch(2)), (2, wait(2))]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
        assert!(object.is_finished());
    }

    #[test]
    fn dispatched_push_replaces_the_top_state() {
        let library = library(vec![
            (1, Node::Race(vec![dispatch(2)])),
            (2, Node::PushState(7)),
            (7, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(
            step(&mut object, &library, &mut MockContext::new(None)),
            Status::Pushed(7)
        );
        assert_eq!(object.component(), Some(7));
    }

    #[test]
    fn all_finishes_only_when_every_child_finishes_in_the_same_frame() {
        let library = library(vec![(1, Node::All(vec![wait(1), wait(3)]))]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Finished);
    }

    #[test]
    fn all_with_no_children_finishes_at_once() {
        let library = library(vec![(1, Node::All(Vec::new()))]);
        assert_eq!(
            step(
                &mut ObjectBehaviour::start(&library, 1, &mut MockContext::new(None))
                    .expect("root"),
                &library,
                &mut MockContext::new(None)
            ),
            Status::Finished
        );
    }

    #[test]
    fn all_returns_a_push_at_once() {
        let library = library(vec![
            (1, Node::All(vec![Node::PushState(9), wait(5)])),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(
            step(&mut object, &library, &mut MockContext::new(None)),
            Status::Pushed(9)
        );
    }

    #[test]
    fn owner_word_equals_gate_opens_on_the_written_value() {
        let library = library(vec![
            (1, gate(GateKind::OwnerWordEquals, 3, Node::PushState(9))),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(None);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        ctx.set_owner_word(WRITE_OWNER_OFFSET, 2);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        ctx.set_owner_word(WRITE_OWNER_OFFSET, 3);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Pushed(9));
    }

    #[test]
    fn player_box_overlap_is_strict_and_insets_the_target_in_x() {
        let own = [0, 0, 16, 16];
        assert!(player_box_overlaps(own, Some([8, 0, 30, 16])));
        assert!(!player_box_overlaps(own, Some([10, 0, 30, 16])));
        assert!(!player_box_overlaps(own, Some([-30, 0, -10, 16])));
        assert!(!player_box_overlaps(own, Some([0, 16, 16, 30])));
        assert!(!player_box_overlaps(own, None));
    }

    #[test]
    fn player_box_gate_runs_its_child_while_the_target_overlaps() {
        let library = library(vec![
            (
                1,
                Node::Gate {
                    kind: GateKind::PlayerBox,
                    params: GateParams::default(),
                    child: Box::new(Node::PushState(9)),
                },
            ),
            (9, wait_one()),
        ]);
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        let mut ctx = MockContext::new(Some((0, 0)));
        ctx.own = (100, 100);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        ctx.own = (4, 0);
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Pushed(9));
    }

    #[test]
    fn manifest_maps_dispatch_and_the_any_child_constructor() {
        let manifest = br#"{"object_sprites":{"components":[
            {"index":1,"tree":{"kind":"composite_any","ctor":"0x080191c6","children":[
              {"kind":"component_dispatch","ctor":"0x08019284","state":2},
              {"kind":"wait_one","ctor":"0x0802ccfe"}]}},
            {"index":2,"tree":{"kind":"wait_frames","ctor":"0x08018c08","params":{"0x0c":4}}}]}}"#;
        let library = BehaviourLibrary::from_manifest(manifest).expect("loads");
        assert_eq!(
            library.root(1),
            Some(&Node::All(vec![
                Node::Dispatch(2),
                Node::Leaf {
                    kind: LeafKind::WaitOne,
                    params: LeafParams::default(),
                },
            ]))
        );
    }

    #[test]
    fn manifest_rejects_dispatch_to_a_missing_component() {
        let manifest = br#"{"object_sprites":{"components":[
            {"index":1,"tree":{"kind":"component_dispatch","ctor":"0x08019284","state":9}}]}}"#;
        assert_eq!(
            BehaviourLibrary::from_manifest(manifest),
            Err(BehaviourError::DanglingDispatch { from: 1, to: 9 })
        );
    }

    #[test]
    fn manifest_rejects_a_dispatch_cycle() {
        let manifest = br#"{"object_sprites":{"components":[
            {"index":1,"tree":{"kind":"component_dispatch","ctor":"0x08019284","state":2}},
            {"index":2,"tree":{"kind":"component_dispatch","ctor":"0x08019284","state":1}}]}}"#;
        assert_eq!(
            BehaviourLibrary::from_manifest(manifest),
            Err(BehaviourError::DispatchCycle { component: 1 })
        );
    }

    #[test]
    fn unported_closure_follows_dispatch() {
        let library = library(vec![
            (1, dispatch(2)),
            (
                2,
                Node::Leaf {
                    kind: LeafKind::Unported(String::from("drift")),
                    params: LeafParams::default(),
                },
            ),
        ]);
        assert!(library.unported_closure(1).contains("leaf:drift"));
        assert!(library.root(1).is_some_and(|node| !node.has_unported()));
    }

    #[test]
    fn object_proximity_misses_when_the_first_overlap_test_fails() {
        let own = [100, 100, 116, 116];
        assert_eq!(object_proximity(own, own, [200, 100, 216, 116]), None);
        assert_eq!(object_proximity(own, own, [104, 90, 120, 100]), None);
    }

    #[test]
    fn object_proximity_faces_the_dominant_axis() {
        let own = [100, 100, 116, 116];
        assert_eq!(
            object_proximity(own, own, [110, 104, 122, 116]),
            Some((3, true)),
            "target to the right (dx > 0)"
        );
        assert_eq!(
            object_proximity(own, own, [88, 104, 100, 116]),
            Some((2, true)),
            "target to the left (dx <= 0)"
        );
    }

    #[test]
    fn object_proximity_vertical_branch_uses_the_footprint_top() {
        let own = [100, 100, 116, 116];
        assert_eq!(
            object_proximity(own, own, [104, 104, 120, 120]),
            Some((0, true)),
            "target below (dy > 0)"
        );
        assert_eq!(
            object_proximity(own, own, [106, 100, 114, 106]),
            Some((1, false)),
            "target above; the footprint top equals the target top, so the gate stays closed"
        );
    }

    #[test]
    fn object_proximity_gate_needs_an_active_target_and_writes_facing() {
        let library = library(vec![
            (
                1,
                Node::Gate {
                    kind: GateKind::ObjectProximity,
                    params: GateParams::default(),
                    child: Box::new(Node::PushState(9)),
                },
            ),
            (9, wait_one()),
        ]);
        let mut ctx = MockContext::new(Some((50, 50)));
        ctx.own = (50, 50);
        ctx.proximity_active = false;
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(ctx.facing, None, "an inactive target writes no facing");

        ctx.proximity_active = true;
        ctx.target = None;
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Running);
        assert_eq!(ctx.facing, None, "no target writes no facing");
    }

    #[test]
    fn object_proximity_gate_pushes_and_faces_the_target_on_the_right() {
        let library = library(vec![
            (
                1,
                Node::Gate {
                    kind: GateKind::ObjectProximity,
                    params: GateParams::default(),
                    child: Box::new(Node::PushState(9)),
                },
            ),
            (9, wait_one()),
        ]);
        let mut ctx = MockContext::new(None);
        ctx.own = (108, 108);
        ctx.target = Some((116, 110));
        ctx.footprint = [100, 100, 116, 116];
        let mut object =
            ObjectBehaviour::start(&library, 1, &mut MockContext::new(None)).expect("root");
        assert_eq!(step(&mut object, &library, &mut ctx), Status::Pushed(9));
        assert_eq!(ctx.facing, Some(3));
    }

    fn speed_leaf_node(kind: LeafKind, speed: u32) -> Node {
        Node::Leaf {
            kind,
            params: LeafParams {
                word_0c: Some(speed),
                ..LeafParams::default()
            },
        }
    }

    fn walk_point_leaf(speed: u32, target_px: (u32, u32)) -> Node {
        Node::Leaf {
            kind: LeafKind::WalkPoint,
            params: LeafParams {
                word_0c: Some(speed),
                word_10: Some(target_px.0),
                word_14: Some(target_px.1),
            },
        }
    }

    #[test]
    fn move_with_probe_takes_the_full_then_the_axis_steps() {
        assert_eq!(move_with_probe((0, 0), (256, 512), |_| true), (256, 512));
        // The target is blocked (y >= 500); the x-only point (256, 0) is free.
        assert_eq!(move_with_probe((0, 0), (256, 512), |p| p.1 < 500), (256, 0));
        // Target and x-only blocked (x >= 100); the y-only point (0, 512) is free.
        assert_eq!(move_with_probe((0, 0), (256, 512), |p| p.0 < 100), (0, 512));
        assert_eq!(move_with_probe((0, 0), (256, 512), |_| false), (0, 0));
        // With dx = 0 the x-only step is not tried.
        assert_eq!(move_with_probe((0, 0), (0, 512), |p| p.1 < 500), (0, 0));
    }

    #[test]
    fn walk_apply_scales_the_candidate_offset_to_the_speed() {
        let mut ctx = MockContext::new(None);
        // Candidate 3 px right and 4 px down: the major axis is y, so y moves 256 and x moves 192.
        let walk = WalkState {
            speed: 256,
            budget: WALK_BUDGET,
            phase: 0,
            target: (0, 0),
            candidate: (768, 1024),
            candidate_set: true,
        };
        walk_apply(&walk, &mut ctx);
        assert_eq!(ctx.owner_pos, (192, 256));
        assert_eq!(ctx.facing, Some(0));
        assert_eq!(ctx.current_anim, Some(1));
        assert_eq!(ctx.footprint_writes, vec![true, false]);
    }

    #[test]
    fn walk_apply_faces_left_when_the_candidate_is_behind_on_the_major_axis() {
        let mut ctx = MockContext::new(None);
        ctx.owner_pos = (5 * 256, 0);
        let walk = WalkState {
            speed: 256,
            budget: WALK_BUDGET,
            phase: 0,
            target: (0, 0),
            candidate: (0, 0),
            candidate_set: true,
        };
        walk_apply(&walk, &mut ctx);
        assert_eq!(ctx.facing, Some(2));
        assert_eq!(ctx.owner_pos, (4 * 256, 0));
    }

    #[test]
    fn walk_point_walks_one_pixel_per_frame_and_finishes_within_eight_pixels() {
        let library = library(vec![(1, walk_point_leaf(256, (10, 0)))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        // Enter runs one step with the footprint cleared around it; the candidate is the target.
        assert_eq!(ctx.footprint_writes, vec![true, false]);
        assert_eq!(ctx.owner_pos, (0, 0));
        let first = object.step(&library, &mut ctx).status;
        assert_eq!(first, Status::Running);
        assert_eq!(ctx.owner_pos, (256, 0));
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(ctx.owner_pos, (512, 0));
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
        assert_eq!(ctx.owner_pos, (768, 0));
        assert_eq!(ctx.facing, Some(3));
    }

    #[test]
    fn walk_step_candidate_is_the_target_when_nothing_blocks() {
        let library = library(vec![(1, walk_point_leaf(256, (10, 0)))]);
        let mut ctx = MockContext::new(None);
        let object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        let Some(Live::Walk(walk)) = object.top.as_ref().map(|top| top.live.clone()) else {
            panic!("the walk leaf is live");
        };
        assert_eq!(walk.candidate, (2560, 0));
        assert!(walk.candidate_set);
    }

    #[test]
    fn walk_step_slides_around_a_wall_to_the_free_side() {
        // The owner at the origin walks along +x to a target 10 px away. A vertical wall at x 1280 to 1536
        // (24.8) blocks the fifth step; the slide's second sweep (-y) finds a free sidestep at y = -256.
        let wall = [[1280, 0, 1536, 25_600]];
        let library = library(vec![(1, walk_point_leaf(256, (10, 0)))]);
        let mut ctx = MockContext::new(None);
        ctx.walls = wall.to_vec();
        let object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        let Some(Live::Walk(walk)) = object.top.as_ref().map(|top| top.live.clone()) else {
            panic!("the walk leaf is live");
        };
        assert_eq!(walk.candidate, (1024, -256));
        assert!(walk.candidate_set);
    }

    #[test]
    fn counter_50_plays_frame_zero_when_near_and_walks_when_far() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::Counter50, 51))]);
        let mut ctx = MockContext::new(None);
        ctx.player_pos = Some((2560, 0));
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        // Far: the walk apply plays animation 1 and moves the owner by the speed (51 = 0.2 px) toward the player.
        assert_eq!(ctx.current_anim, Some(1));
        assert_eq!(ctx.owner_pos, (51, 0));
        ctx.owner_pos = (2560, 0);
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(ctx.current_anim, Some(0));
    }

    #[test]
    fn counter_50_near_test_uses_squared_24_8_distance_over_256() {
        // dx = dy = 16 in 24.8 (0.0625 px): (16*16 >> 8) * 2 = 2 <= 0x400, near.
        let library = library(vec![(1, speed_leaf_node(LeafKind::Counter50, 51))]);
        let mut ctx = MockContext::new(None);
        ctx.player_pos = Some((16, 16));
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        ctx.owner_pos = (0, 0);
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(ctx.current_anim, Some(0));
        assert_eq!(ctx.owner_pos, (0, 0));
    }

    #[test]
    fn chase_near_steps_along_the_major_axis_and_stops_when_blocked() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::ChaseNear, 256))]);
        let mut ctx = MockContext::new(None);
        // Player centre (108, 18), owner centre (8, 8): the x offset dominates, the y gap is 10 px.
        ctx.player_footprint = Some([100, 10, 116, 26]);
        ctx.footprint = [0, 0, 16, 16];
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        // The minor axis (y) is stepped by the speed, facing down (0).
        assert_eq!(ctx.facing, Some(0));
        assert_eq!(ctx.owner_pos, (0, 256));
        assert_eq!(ctx.footprint_writes, vec![true, false]);
    }

    #[test]
    fn chase_near_finishes_when_aligned_and_faces_the_player() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::ChaseNear, 256))]);
        let mut ctx = MockContext::new(None);
        // Player centre y 10, owner centre y 8: a 2 px gap, under the 3 px threshold.
        ctx.player_footprint = Some([100, 2, 116, 18]);
        ctx.footprint = [0, 0, 16, 16];
        ctx.current_anim = Some(1);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
        assert_eq!(ctx.facing, Some(3));
        assert_eq!(ctx.current_anim, Some(0));
        assert_eq!(ctx.owner_pos, (0, 0));
    }

    #[test]
    fn chase_near_finishes_when_the_step_is_blocked() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::ChaseNear, 256))]);
        let mut ctx = MockContext::new(None);
        ctx.player_footprint = Some([100, 10, 116, 26]);
        ctx.footprint = [0, 0, 16, 16];
        ctx.walls = vec![[-1000, 200, 1000, 1000]];
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
        assert_eq!(ctx.owner_pos, (0, 0));
        assert!(!ctx.footprint_writes[ctx.footprint_writes.len() - 1]);
    }

    #[test]
    fn chase_near_without_a_player_does_nothing() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::ChaseNear, 256))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert!(ctx.footprint_writes.is_empty());
    }

    #[test]
    fn chase_steer_moves_by_the_negated_scaled_offset_and_switches_state() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::ChaseSteer, 256))]);
        let mut ctx = MockContext::new(None);
        // Player centre (208, 8), owner centre (8, 8): dx = 200, dy = 0.
        ctx.player_footprint = Some([200, 0, 216, 16]);
        ctx.footprint = [0, 0, 16, 16];
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(ctx.facing, Some(3));
        assert_eq!(ctx.state_switches, vec![CHASE_STEER_STATE]);
        assert_eq!(ctx.frame_sets, vec![1]);
        assert_eq!(ctx.owner_pos, (-256, 0));
    }

    #[test]
    fn chase_steer_with_no_offset_returns_zero_without_switching() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::ChaseSteer, 256))]);
        let mut ctx = MockContext::new(None);
        ctx.player_footprint = Some([0, 0, 16, 16]);
        ctx.footprint = [0, 0, 16, 16];
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert!(ctx.state_switches.is_empty());
        assert_eq!(ctx.facing, Some(0));
    }

    #[test]
    fn chase_steer_without_a_player_finishes() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::ChaseSteer, 256))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
    }

    #[test]
    fn steer_away_moves_by_the_negated_scaled_offset_without_switching_state() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::SteerAway, 256))]);
        let mut ctx = MockContext::new(None);
        // Player centre (208, 8), owner centre (8, 8): dx = 200, dy = 0.
        ctx.player_footprint = Some([200, 0, 216, 16]);
        ctx.footprint = [0, 0, 16, 16];
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(ctx.facing, Some(2));
        assert!(ctx.state_switches.is_empty());
        assert_eq!(ctx.owner_pos, (-256, 0));
    }

    #[test]
    fn steer_away_faces_down_when_the_player_is_below_on_the_minor_axis() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::SteerAway, 256))]);
        let mut ctx = MockContext::new(None);
        // Player centre (8, 208): dx = 0, dy = 200, so the y axis is the major one.
        ctx.player_footprint = Some([0, 200, 16, 216]);
        ctx.footprint = [0, 0, 16, 16];
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(ctx.facing, Some(1));
        assert_eq!(ctx.owner_pos, (0, -256));
    }

    #[test]
    fn steer_away_with_no_offset_returns_zero() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::SteerAway, 256))]);
        let mut ctx = MockContext::new(None);
        ctx.player_footprint = Some([0, 0, 16, 16]);
        ctx.footprint = [0, 0, 16, 16];
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Running);
        assert_eq!(ctx.facing, Some(0));
        assert_eq!(ctx.owner_pos, (0, 0));
    }

    #[test]
    fn steer_away_without_a_player_finishes() {
        let library = library(vec![(1, speed_leaf_node(LeafKind::SteerAway, 256))]);
        let mut ctx = MockContext::new(None);
        let mut object = ObjectBehaviour::start(&library, 1, &mut ctx).expect("root");
        assert_eq!(object.step(&library, &mut ctx).status, Status::Finished);
    }

    #[test]
    fn walk_phase_is_global_and_advances_once_per_walk_entry() {
        let library = library(vec![(1, walk_point_leaf(256, (10, 0)))]);
        let mut ctx = MockContext::new(None);
        drop(ObjectBehaviour::start(&library, 1, &mut ctx).expect("root"));
        drop(ObjectBehaviour::start(&library, 1, &mut ctx).expect("root"));
        assert_eq!(ctx.walk_phase, 2);
    }

    #[test]
    fn volley_spawn_offsets_are_the_two_literal_choices() {
        assert_eq!(volley_spawn_offset(0), (0, 0));
        assert_eq!(volley_spawn_offset(1), (16 * 256, -8 * 256));
    }

    #[test]
    fn enemy_projectile_spawns_at_owner_plus_offset_and_expires_after_its_lifetime() {
        let owner = (100 * 256, 50 * 256);
        let mut shot = EnemyProjectile::spawn(owner, 1, (256, 0), 3);
        assert_eq!(shot.pos(), (116 * 256, 42 * 256));
        assert_eq!(shot.pixel_pos(), (116, 42));

        assert_eq!(shot.step(), EnemyProjectileStep::Flying);
        assert_eq!(shot.step(), EnemyProjectileStep::Flying);
        assert_eq!(shot.step(), EnemyProjectileStep::Expired);
        assert_eq!(shot.pixel_pos(), (119, 42));
        assert_eq!(shot.step(), EnemyProjectileStep::Expired);
        assert_eq!(shot.pixel_pos(), (119, 42));
    }

    #[test]
    fn fires_volley_follows_dispatch_and_push_and_ignores_other_trees() {
        let volley = Node::Leaf {
            kind: LeafKind::Volley,
            params: LeafParams::default(),
        };
        let library = library(vec![
            (1, Node::Dispatch(2)),
            (2, Node::PushState(3)),
            (3, Node::Sequence(vec![wait(1), volley])),
            (
                4,
                Node::Race(vec![wait(1), Node::StaticGetter(0x0300_2FEC)]),
            ),
            (5, Node::PushState(4)),
        ]);
        assert!(library.fires_volley(1));
        assert!(library.fires_volley(3));
        assert!(!library.fires_volley(4));
        assert!(!library.fires_volley(5));
        assert!(!library.fires_volley(99));
    }

    #[test]
    fn fires_volley_in_the_content_marks_the_type_six_component_only() {
        let content = load_content();
        assert!(
            content.fires_volley(37),
            "type 6 (component 37) fires the volley"
        );
        assert!(
            !content.fires_volley(82),
            "type 13 (component 82) has no volley leaf"
        );
    }

    #[test]
    fn enemy_projectile_with_zero_lifetime_never_moves() {
        let mut shot = EnemyProjectile::spawn((0, 0), 0, (256, 256), 0);
        assert_eq!(shot.step(), EnemyProjectileStep::Expired);
        assert_eq!(shot.pos(), (0, 0));
    }
}
