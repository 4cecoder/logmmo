//! Cutscene command lists: the commands accessors 60, 61, 68, 71, 74, 77, 80, 83, 85, 87, 90, 91, 93, 96, 97
//! and 98 to 105 append to an object's list, and the list runner that plays them
//! (`docs/re/cutscene-actors.md`, `docs/re/script-commands.md`).
//!
//! Each registry entry has one list, run one command at a time by the list runner `FUN_080193AE`.
//! The runner calls the head command's per-frame step, then its done test; a finished command is
//! removed and the next one starts on the following frame. A walk (accessor 68) moves its object in
//! 24.8 fixed point, one step per frame, and snaps to its target on the last step. The lists are
//! generic over [`ActorPose`], so the game runs them on its field objects and the players.

use std::collections::{BTreeMap, VecDeque};

use crate::object_registry::ActorPose;

/// Fractional bits of a position (the original keeps x at actor +0x1A0 and y at +0x1A4).
const FRACTION_BITS: u32 = 8;
/// The animation a walk plays (accessor 68 stores kind byte 0x0F; play_anim(15) on start).
pub const WALK_ANIMATION: u8 = 15;
/// The animation a walk leaves on arrival (play_anim(0) when the walk completes).
const IDLE_ANIMATION: u8 = 0;
/// The speed accessor 96 gives its walk: `FUN_0805082C(0, &(x, y), 1, 100)` (`cmd_actor_move_100`).
const MOVE_100_SPEED: i32 = 100;
/// The script slots that resolve to the field's player: slot 0 is the leader and slot 1 is party
/// member 1 (`FUN_080001C6`, **confirmed**). Both are the one player today.
pub const PLAYER_SLOTS: [i32; 2] = [0, 1];
/// The sprite profile id of a script slot of 10 and up is the slot minus this base (`FUN_08000158`,
/// **confirmed**: the id 10 and up selects profile `id - 10`).
const PROFILE_ID_BASE: i32 = 10;

/// Confirmed GBA vtable and size metadata for cutscene list commands and object constructors
/// (accessors `74`, `90`, `93`, `107`, `178`; `docs/re/cutscene-actors.md`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CutsceneCommandMeta {
    /// Script accessor index.
    pub accessor: u8,
    /// Heap object size in bytes.
    pub object_size: u16,
    /// ROM vtable address.
    pub vtable: u32,
    /// Resolved slot 1 (`start`) Thumb address.
    pub start_fn: u32,
    /// Resolved slot 3 (`done`) Thumb address.
    pub done_fn: u32,
    /// True when the accessor appends to an actor's `+0x18C` list; false for root/manager objects.
    pub is_actor_list_command: bool,
}

/// Confirmed metadata table for accessors `74` (wait), `90` (sprite effect), `93` (place),
/// `107` (camera/scroll mover, root list), and `178` (centered title card label, manager list).
pub const CUTSCENE_COMMAND_META: [CutsceneCommandMeta; 5] = [
    CutsceneCommandMeta {
        accessor: 74,
        object_size: 0x0C,
        vtable: 0x0804_AB58,
        start_fn: 0x0804_E548,
        done_fn: 0x0801_59F4,
        is_actor_list_command: true,
    },
    CutsceneCommandMeta {
        accessor: 90,
        object_size: 0x10,
        vtable: 0x0804_C850,
        start_fn: 0x0801_62CC,
        done_fn: 0x0804_FBC0,
        is_actor_list_command: true,
    },
    CutsceneCommandMeta {
        accessor: 93,
        object_size: 0x10,
        vtable: 0x0804_B940,
        start_fn: 0x0801_5ABC,
        done_fn: 0x0804_FB94,
        is_actor_list_command: true,
    },
    CutsceneCommandMeta {
        accessor: 107,
        object_size: 0x30,
        vtable: 0x0804_B894,
        start_fn: 0x0804_E6E8,
        done_fn: 0x0804_FB98,
        is_actor_list_command: false,
    },
    CutsceneCommandMeta {
        accessor: 178,
        object_size: 0x1C,
        vtable: 0x0804_B3D8,
        start_fn: 0x0804_F53C,
        done_fn: 0x0804_FC40,
        is_actor_list_command: false,
    },
];

/// Looks up the confirmed ROM metadata for accessor `74`, `90`, `93`, `107`, or `178`.
#[must_use]
pub fn cutscene_command_meta(accessor: u8) -> Option<CutsceneCommandMeta> {
    CUTSCENE_COMMAND_META
        .iter()
        .copied()
        .find(|entry| entry.accessor == accessor)
}

/// Centered text-label surface geometry computed by accessor 178 (`0x08003030` -> `FUN_0802BFBC`
/// -> `FUN_0802BECC`, vtable `0x0804B3D8`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TitleCardLayout {
    /// Surface width rounded up to a 32-px tile strip (`(text_width + 0x21) & !0x1F`).
    pub aligned_width: u32,
    /// Surface height in pixels (always `0x20` = 32).
    pub height: u32,
    /// Top-left draw x (`center_x - aligned_width / 2`).
    pub origin_x: i32,
    /// Top-left draw y (`center_y - 0x10`).
    pub origin_y: i32,
}

impl TitleCardLayout {
    /// Computes the exact `FUN_0802BFBC` / `FUN_0802BECC` tile-aligned layout for a string of
    /// measured pixel width `text_width` centered at `(center_x, center_y)`.
    #[must_use]
    pub const fn compute(text_width: u32, center_x: i32, center_y: i32) -> Self {
        let aligned_width = text_width.saturating_add(0x21) & !0x1F;
        let half_w = (aligned_width / 2) as i32;
        Self {
            aligned_width,
            height: 0x20,
            origin_x: center_x - half_w,
            origin_y: center_y - 0x10,
        }
    }
}

/// Direction of a scripted palette fade scene (accessor 120 fade-out `0x080177D2`, accessor 121
/// fade-in `0x08017806`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CameraFadeDirection {
    /// Accessor 120 (`0x08002404`, vt `0x0804BBA4`, step `0x080177D2`): `256 -> 0` over `v` frames.
    FadeOut,
    /// Accessor 121 (`0x08002438`, vt `0x0804C588`, step `0x08017806`): `0 -> 256` over `v` frames.
    FadeIn,
}

/// Computes the exact integer palette brightness scale in `0..=256` on frame `step` (`1..=total`)
/// matching `FUN_080177D2` (fade-out) and `FUN_08017806` (fade-in).
#[must_use]
pub const fn fade_level_256(direction: CameraFadeDirection, step: u32, total_frames: u32) -> u16 {
    if total_frames == 0 {
        return match direction {
            CameraFadeDirection::FadeOut => 0,
            CameraFadeDirection::FadeIn => 256,
        };
    }
    let clamped = if step > total_frames {
        total_frames
    } else {
        step
    };
    let q = (256 * clamped) / total_frames;
    let level = match direction {
        CameraFadeDirection::FadeOut => 256 - q,
        CameraFadeDirection::FadeIn => q,
    };
    level as u16
}

/// The script slot whose actor has sprite profile `profile` (the inverse of the profile id rule
/// above): a placed object of that profile is the slot's actor (`FUN_08011C70` matches the key).
pub fn slot_of_profile(profile: usize) -> Option<i32> {
    i32::try_from(profile).ok()?.checked_add(PROFILE_ID_BASE)
}

/// What a script slot number names (`FUN_080001C6`, `docs/re/cutscene-actors.md`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlotBinding {
    /// Slot 0: the active object, or the leader's profile when none is set (**confirmed**).
    Leader,
    /// Slots 1 to 8: party member `n - 1` (its character profile, **confirmed**).
    Party(u8),
    /// Slot 9: the fixed object (**confirmed**).
    Fixed,
    /// Slots 10 and up: the sprite profile `slot - 10`, which is also the live object the field
    /// placed with that profile (**inferred** from the kind-5 query).
    Profile(usize),
    /// Slots below 0: pool entry `-(slot + 1)` (`FUN_08011C70`; the pool's meaning is **open**).
    Pool(usize),
}

/// The slot number's binding. A pure function of the number; the live object a binding names is
/// looked up by the caller.
pub fn bind_slot(slot: i32) -> SlotBinding {
    match slot {
        ..=-1 => SlotBinding::Pool(usize::try_from(slot.unsigned_abs() - 1).unwrap_or(0)),
        0 => SlotBinding::Leader,
        1..=8 => SlotBinding::Party(u8::try_from(slot - 1).unwrap_or(0)),
        9 => SlotBinding::Fixed,
        _ => SlotBinding::Profile(usize::try_from(slot - PROFILE_ID_BASE).unwrap_or(0)),
    }
}

/// The player a script slot drives, as an index into the players (`None` when the slot names no
/// player). This is the one place the slot-to-player mapping lives, so several players can be bound
/// later (roadmap track G): the leader and party member 1 map to player 0 now.
pub fn player_of_slot(slot: i32) -> Option<usize> {
    match bind_slot(slot) {
        SlotBinding::Leader | SlotBinding::Party(0) => Some(0),
        SlotBinding::Party(_)
        | SlotBinding::Fixed
        | SlotBinding::Profile(_)
        | SlotBinding::Pool(_) => None,
    }
}

/// The character index a slot's object is bound to (the `+0x58` record binding, **inferred** from
/// the slot's party member). The leader is character 0.
pub fn character_of_slot(slot: i32) -> Option<usize> {
    match bind_slot(slot) {
        SlotBinding::Leader => Some(0),
        SlotBinding::Party(member) => Some(usize::from(member)),
        SlotBinding::Fixed | SlotBinding::Profile(_) | SlotBinding::Pool(_) => None,
    }
}

/// The sprite profile of an object kind: 10 and up are profile `kind - 10` (`FUN_08000158`,
/// **inferred** for accessor 53; the kinds below 10 read the area's sprite slots, **open**).
pub fn profile_of_kind(kind: i32) -> Option<usize> {
    if kind >= PROFILE_ID_BASE {
        usize::try_from(kind - PROFILE_ID_BASE).ok()
    } else {
        None
    }
}

/// A walk's step plan, computed once when the walk starts (`FUN_080192CE`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WalkPlan {
    /// Frames the walk takes, including the last step that snaps to the target.
    pub frames: i32,
    /// Per-frame movement in 24.8 fixed point.
    pub step_x: i32,
    pub step_y: i32,
}

/// Plans a walk from `(from_x, from_y)` (whole pixels) to `(target_x, target_y)` at `speed`.
///
/// The frame count is `floor(distance * 100 / speed) + 1` (**confirmed** from the arithmetic in
/// `FUN_080192CE` and `FUN_0803FB1E`; the division helper `FUN_08046E5C` is read as `b / a`,
/// **inferred**). The per-frame step is `(delta << 8) / frames` (**confirmed** arithmetic). A
/// speed of 0 or less is not decoded; it is planned as one frame (**open**).
pub fn plan_walk(from_x: i32, from_y: i32, target_x: i32, target_y: i32, speed: i32) -> WalkPlan {
    let dx = i64::from(target_x) - i64::from(from_x);
    let dy = i64::from(target_y) - i64::from(from_y);
    let distance_squared = (dx * dx + dy * dy) as u64;
    // floor(256 * sqrt(dx^2 + dy^2)): the original's 8.8 distance.
    let distance_fixed = i64::try_from(isqrt(distance_squared << 16)).unwrap_or(i64::MAX);
    let frames = if speed > 0 {
        ((distance_fixed * 100 / i64::from(speed)) >> FRACTION_BITS) + 1
    } else {
        1
    };
    let frames = i32::try_from(frames).unwrap_or(i32::MAX);
    let frames_wide = i64::from(frames);
    WalkPlan {
        frames,
        step_x: i32::try_from((dx * 256) / frames_wide).unwrap_or(0),
        step_y: i32::try_from((dy * 256) / frames_wide).unwrap_or(0),
    }
}

/// Floor of the square root of `value`, exact for all `u64` inputs.
fn isqrt(value: u64) -> u64 {
    let mut root = (value as f64).sqrt() as u64;
    while root.checked_mul(root).is_none_or(|square| square > value) {
        root -= 1;
    }
    while (root + 1)
        .checked_mul(root + 1)
        .is_some_and(|square| square <= value)
    {
        root += 1;
    }
    root
}

/// The facing code a walk sets from its per-frame step (`FUN_08020610`, **confirmed**):
/// 2 left, 3 right when the horizontal step dominates; otherwise 1 up when the vertical step is
/// negative, else 0 down. The codes are the original's; their drawing is open.
fn facing_from_step(step_x: i32, step_y: i32) -> u8 {
    if step_y.unsigned_abs() < step_x.unsigned_abs() {
        if step_x < 0 { 2 } else { 3 }
    } else if step_y < 0 {
        1
    } else {
        0
    }
}

/// The facing a link sets on its owner, toward the linked object (`FUN_0801599C`, **confirmed**
/// arithmetic). `dx` and `dy` are the linked object minus the owner, in 24.8.
fn facing_toward(dx: i32, dy: i32) -> u8 {
    if dx.unsigned_abs() < dy.unsigned_abs() {
        if dy < 1 { 1 } else { 0 }
    } else if dx < 1 {
        2
    } else {
        3
    }
}

/// What a command append did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplyOutcome {
    /// The command was stored.
    Used,
    /// The accessor is not a list command.
    Ignored,
    /// A list command with the wrong number of values; nothing was stored.
    Malformed,
}

/// Confirmed parabolic arc constants for accessor 103 (`0x08001D12`, vt `0x0804DD08`,
/// start `0x0802BDF4`, step `0x0802BE5A`, done `0x0804FBC4`).
const ARC_103_FRAMES: i32 = 44;
const ARC_103_GRAVITY: i32 = 32;
const ARC_103_VEL_SCALE: i32 = 1491;
const ARC_103_VY_BIAS: i32 = -47_712;
const ARC_103_VY_LIFT: i32 = 512;
/// Confirmed shimmer/fade frame counts for accessor 98 (`0x08001B6C`, vt `0x0804E0FC`,
/// step `0x08030AB0`): 64 frames (step >= 8, every 8 frames) when flag != 0 (despawns object),
/// 40 frames (step >= 5) when flag == 0.
const SHIMMER_98_HIDE_FRAMES: i32 = 64;
const SHIMMER_98_SHOW_FRAMES: i32 = 40;
/// Confirmed pose duration for accessor 62 (`0x08000E1C`, vt `0x0804C414`, anim 20, done >= 24).
const POSE_62_ANIMATION: u8 = 20;
const POSE_62_FRAMES: i32 = 24;
/// Confirmed pose animation for accessor 70 (`0x08001104`, vt `0x0804C428`, anim 18).
const POSE_70_ANIMATION: u8 = 18;

/// One command object in a list, with its per-command state.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Command {
    /// Accessor 68 (and 96 at speed 100, 97 at its speed): walk to `(target_x, target_y)`. The plan
    /// is made on start.
    Walk {
        target_x: i32,
        target_y: i32,
        speed: i32,
        plan: Option<WalkPlan>,
        remaining: i32,
        done: bool,
        /// Whether the start sets the walk's facing and animation (accessors 68, 80, 96, 97). Accessor
        /// 73's start only plans the walk (`FUN_0802055C`), so it leaves the pose alone.
        posed: bool,
    },
    /// Accessor 103 (`0x08001D12`, vt `0x0804DD08`): 44-frame parabolic arc to `(target_x, target_y)`
    /// with gravity `32` in 24.8 fixed point (`0x0802BDF4` / `0x0802BE5A` / `0x0804FBC4`).
    Arc {
        target_x: i32,
        target_y: i32,
        vx: i32,
        vy: i32,
        remaining: i32,
        done: bool,
    },
    /// Accessor 98 (`0x08001B6C`, vt `0x0804E0FC`): shimmer/fade animation lasting 64 frames when
    /// `despawn_on_done` is true (clears `object + 0x1C` on finish) or 40 frames when false
    /// (`0x0804EC24` / `0x08030AB0` / `0x0804FBC8`).
    Shimmer {
        remaining: i32,
        despawn_on_done: bool,
    },
    /// Accessor 62 (`0x08000E1C`, vt `0x0804C414`) and accessor 70 (`0x08001104`, vt `0x0804C428`):
    /// timed pose animation (`anim`, optional `facing`) held for `remaining` frames.
    TimedPose {
        animation: u8,
        facing: Option<u8>,
        remaining: i32,
    },
    /// Accessor 60 and 61: play animation `id` (`play_anim` is actor slot 10, **confirmed**).
    Animate(u8),
    /// Accessor 83: set the object's facing byte (**confirmed**).
    Face(u8),
    /// Accessors 74 (wait), 76 (RGB palette tint/flash `0x08001304`, `frames.max(2)`), 87 (screen
    /// shake `0x08015AA8` -> `FUN_0800797C(frames, strength)`), and 104 (object wait): wait
    /// `remaining` frames. The done test counts down to zero (**confirmed** `0x080159F4`,
    /// `0x08015A50`, `0x08015AB4`, `0x0804FBB0`).
    Wait { remaining: i32 },
    /// Accessor 71: the owner faces the object at `target` every frame while the link is the
    /// list's last command (**inferred** from the per-frame hook and the done and keep-alive slots).
    Link { target: i32 },
    /// Accessor 93 (actor) and accessor 105 (object, `0x0802CAB8`): the object is placed at
    /// `(x, y)` on its start frame (**confirmed**).
    Place { x: i32, y: i32 },
    /// Accessor 95: a walk at speed 100 to the point of the object in `slot` plus `offset`, read on
    /// the start frame (`FUN_08015B1E`, **confirmed**: the target is the other object's position in
    /// whole pixels, and the walk's plan is accessor 68's). The start turns it into that walk, or
    /// into an empty command when `slot` names no placed object (**inferred**).
    Follow { slot: i32, offset: (i32, i32) },
    /// Accessor 77: despawn/remove the actor when reached in its command list (used when NPCs walk
    /// through doorways or exit tournament rounds in PKG 70, PKG 101, etc.).
    Despawn,
    /// Empty no-op command (used when Follow targets an unplaced slot).
    Register,
    /// Accessor 75: the sound entry `value` plays on the start (`FUN_08015A04`, `sfx_play` at volume
    /// 0x40, **confirmed**). The command is done at once; the cutscene plays the sound from the
    /// event (`CutsceneEffect::Sfx`).
    Sound,
    /// Accessors 63 (`0x08027C30`), 90 (`0x080162CC`), 91, and 101 (`0x08027C90`, spawns effect
    /// `0x37` at `(x, y)`): one-shot sprite effect registered on start, done at once.
    Effect,
    /// Accessor 85 (`0x0802CBB4`, vt `0x0804BF14`): calls `FUN_0800ECB0(actor, &[a, b])` (sprite
    /// resource swap) and copies `[c, d]` to `actor+0x178..+0x17C`; done at once.
    Values([i32; 4]),
    /// Accessor 86 (`0x0802B97C`, vt `0x0804DD30`): writes `byte` to `*(u8*)(actor + 8)` (render
    /// priority/mode byte); done at once.
    RenderMode(u8),
    /// Accessors 99 (despawn) and 100 (payload 1): object commands whose start runs once.
    Object { accessor: u8, values: Vec<i32> },
}

impl Command {
    fn walk(target_x: i32, target_y: i32, speed: i32) -> Self {
        Self::Walk {
            target_x,
            target_y,
            speed,
            plan: None,
            remaining: 0,
            done: false,
            posed: true,
        }
    }

    /// A walk that does not set the pose on its start (accessor 73, and the object walk 102, whose
    /// start and step never write the facing or the animation, **confirmed**).
    fn walk_unposed(target_x: i32, target_y: i32, speed: i32) -> Self {
        match Self::walk(target_x, target_y, speed) {
            Self::Walk {
                target_x,
                target_y,
                speed,
                plan,
                remaining,
                done,
                ..
            } => Self::Walk {
                target_x,
                target_y,
                speed,
                plan,
                remaining,
                done,
                posed: false,
            },
            other => other,
        }
    }

    /// Whether the list runner keeps this command as the last node when it is done (slot 4
    /// returns nonzero only for the link object, **confirmed**).
    fn keeps_list_alive(&self) -> bool {
        matches!(self, Self::Link { .. })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Queued {
    command: Command,
    started: bool,
}

/// One object's command list. The list belongs to the object; the object is the body the runner
/// moves.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommandList {
    queue: VecDeque<Queued>,
}

impl CommandList {
    /// Appends the list command of `accessor` with its popped values (the values as the script
    /// pushed them, bottom first).
    pub fn append(&mut self, accessor: u8, values: &[i32]) -> ApplyOutcome {
        match command_for(accessor, values) {
            Ok(Some(command)) => {
                self.push(command);
                ApplyOutcome::Used
            }
            Ok(None) => ApplyOutcome::Ignored,
            Err(()) => ApplyOutcome::Malformed,
        }
    }

    /// Appends the object command of accessors 98 to 105 with the values after its object id.
    /// Accessor 100 always stores payload 1 (**confirmed** from the ObjectCommand's values).
    /// Accessor 102 is a walk of the object to `(x, y)` at `speed` (**confirmed**: the object's
    /// start and step, `FUN_0801947C` and `FUN_080194C6`, and the planner `FUN_080192CE`). Accessor
    /// 104 waits `value` frames (**confirmed**: its done test counts the value down,
    /// `FUN_080159F4`). The others store their values with no effect yet (open).
    pub fn append_object(&mut self, accessor: u8, values: &[i32]) -> ApplyOutcome {
        let expected = match accessor {
            98 | 104 => 1,
            99 | 100 => 0,
            101 | 103 | 105 => 2,
            102 => 3,
            _ => return ApplyOutcome::Ignored,
        };
        if values.len() != expected {
            return ApplyOutcome::Malformed;
        }
        let command = match (accessor, values) {
            // Accessor 98 (`0x08001B6C`, vt `0x0804E0FC`): shimmer/fade lasting 64 frames when
            // flag != 0 (despawns on finish) or 40 frames when flag == 0.
            (98, [flag]) => {
                let despawn_on_done = *flag != 0;
                Command::Shimmer {
                    remaining: if despawn_on_done {
                        SHIMMER_98_HIDE_FRAMES
                    } else {
                        SHIMMER_98_SHOW_FRAMES
                    },
                    despawn_on_done,
                }
            }
            // Accessor 101 (`0x08001C5E`, vt `0x0804C43C`): spawns particle effect 0x37 at (x, y).
            (101, [_, _]) => Command::Effect,
            (102, [x, y, speed]) => Command::walk_unposed(*x, *y, *speed),
            // Accessor 103 (`0x08001D12`, vt `0x0804DD08`): 44-frame parabolic arc to (x, y).
            (103, [x, y]) => Command::Arc {
                target_x: *x,
                target_y: *y,
                vx: 0,
                vy: 0,
                remaining: ARC_103_FRAMES,
                done: false,
            },
            // A zero or negative count would never reach zero in the original; it waits one frame
            // (**inferred**, as accessor 74).
            (104, [frames]) => Command::Wait {
                remaining: (*frames).max(1),
            },
            // Accessor 105 (`0x08001DAE`, vt `0x0804CD60`, start `0x0802CAB8`): instant place.
            (105, [x, y]) => Command::Place { x: *x, y: *y },
            _ => Command::Object {
                accessor,
                values: if accessor == 100 {
                    vec![1]
                } else {
                    values.to_vec()
                },
            },
        };
        self.push(command);
        ApplyOutcome::Used
    }

    /// Appends a walk to `(target_x, target_y)` at `speed` (the mover of accessor 107 is a walk at
    /// its kind as speed, **inferred**).
    pub fn push_walk(&mut self, target_x: i32, target_y: i32, speed: i32) {
        self.push(Command::walk(target_x, target_y, speed));
    }

    fn push(&mut self, command: Command) {
        self.queue.push_back(Queued {
            command,
            started: false,
        });
    }

    /// Whether the list has a command still to run. A last link does not count (the runner reports
    /// the list finished).
    pub fn is_busy(&self) -> bool {
        match self.queue.front() {
            None => false,
            Some(head) => !(self.queue.len() == 1 && head.command.keeps_list_alive()),
        }
    }

    /// Whether the list has no commands at all.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// One frame of the list (`FUN_080193AE` with message 0x0C): the head's step and done test,
    /// then removal and the next start. `positions` are the 24.8 positions of the slotted objects,
    /// which a link faces.
    pub fn step<B: ActorPose>(&mut self, body: &mut B, positions: &BTreeMap<i32, (i32, i32)>) {
        let Some(mut head) = self.queue.pop_front() else {
            return;
        };
        if !head.started {
            head.started = true;
            start_command(body, &mut head.command, positions);
            self.queue.push_front(head);
            return;
        }
        step_command(body, &mut head.command, positions);
        let last = self.queue.is_empty();
        if !is_done(&head.command) || (last && head.command.keeps_list_alive()) {
            self.queue.push_front(head);
            return;
        }
        if let Some(mut next) = self.queue.pop_front() {
            next.started = true;
            start_command(body, &mut next.command, positions);
            self.queue.push_front(next);
        }
    }
}

/// The command a list accessor appends (`Ok(None)` for an accessor that is not a list command,
/// `Err` for a list command with the wrong number of values).
fn command_for(accessor: u8, values: &[i32]) -> Result<Option<Command>, ()> {
    let command = match (accessor, values) {
        (60 | 61, [byte]) => Command::Animate(low_byte(*byte)),
        (62, [_, _]) => Command::TimedPose {
            animation: POSE_62_ANIMATION,
            facing: None,
            remaining: POSE_62_FRAMES,
        },
        (63, []) => Command::Effect,
        (70, [facing, frames]) => Command::TimedPose {
            animation: POSE_70_ANIMATION,
            facing: Some(low_byte(*facing)),
            remaining: (*frames).max(1),
        },
        (74, [frames]) | (87, [_, frames]) => Command::Wait {
            remaining: (*frames).max(1),
        },
        (76, [_, _, _, frames]) => Command::Wait {
            remaining: (*frames).max(2),
        },
        (83, [byte]) => Command::Face(low_byte(*byte)),
        (86, [byte]) => Command::RenderMode(low_byte(*byte)),
        (68 | 80 | 97, [target_x, target_y, speed]) => Command::walk(*target_x, *target_y, *speed),
        (73, [target_x, target_y, speed]) => Command::walk_unposed(*target_x, *target_y, *speed),
        (96, [target_x, target_y]) => Command::walk(*target_x, *target_y, MOVE_100_SPEED),
        (93, [x, y]) => Command::Place { x: *x, y: *y },
        (95, [slot, x, y]) => Command::Follow {
            slot: *slot,
            offset: (*x, *y),
        },
        (71, [target]) => Command::Link { target: *target },
        (77, []) => Command::Despawn,
        (90 | 91, [_]) => Command::Effect,
        (75, [_]) => Command::Sound,
        (85, [a, b, c, d]) => Command::Values([*a, *b, *c, *d]),
        (
            60 | 61 | 62 | 63 | 68 | 70 | 71 | 73 | 74 | 75 | 76 | 77 | 80 | 83 | 85 | 86 | 87
            | 90 | 91 | 93 | 95 | 96 | 97,
            _,
        ) => {
            return Err(());
        }
        _ => return Ok(None),
    };
    Ok(Some(command))
}

/// Start (slot 1): a walk plans its steps and sets facing and the walk animation; the other
/// commands apply their one-shot effect.
fn start_command<B: ActorPose>(
    body: &mut B,
    command: &mut Command,
    positions: &BTreeMap<i32, (i32, i32)>,
) {
    if let Command::Follow { slot, offset } = *command {
        *command = match positions.get(&slot) {
            Some(&(x, y)) => Command::Walk {
                target_x: (x >> FRACTION_BITS) + offset.0,
                target_y: (y >> FRACTION_BITS) + offset.1,
                speed: MOVE_100_SPEED,
                plan: None,
                remaining: 0,
                done: false,
                posed: true,
            },
            None => Command::Register,
        };
    }
    match command {
        Command::Walk {
            target_x,
            target_y,
            speed,
            plan,
            remaining,
            done,
            posed,
        } => {
            let (x, y) = body.position();
            let made = plan_walk(
                x >> FRACTION_BITS,
                y >> FRACTION_BITS,
                *target_x,
                *target_y,
                *speed,
            );
            *plan = Some(made);
            *remaining = made.frames;
            *done = false;
            if *posed {
                body.set_facing(facing_from_step(made.step_x, made.step_y));
                body.set_animation(WALK_ANIMATION);
            }
        }
        Command::Arc {
            target_x,
            target_y,
            vx,
            vy,
            remaining,
            done,
        } => {
            let (x, y) = body.position();
            let dx = *target_x - (x >> FRACTION_BITS);
            let dy = *target_y - (y >> FRACTION_BITS);
            *vx = dx.wrapping_mul(ARC_103_VEL_SCALE) >> FRACTION_BITS;
            *vy = (dy
                .wrapping_mul(ARC_103_VEL_SCALE)
                .wrapping_add(ARC_103_VY_BIAS)
                >> FRACTION_BITS)
                .wrapping_sub(ARC_103_VY_LIFT);
            *remaining = ARC_103_FRAMES;
            *done = false;
        }
        Command::TimedPose {
            animation, facing, ..
        } => {
            if let Some(facing) = *facing {
                body.set_facing(facing);
            }
            body.set_animation(*animation);
        }
        Command::Animate(id) => body.set_animation(*id),
        Command::Face(facing) => body.set_facing(*facing),
        Command::Place { x, y } => {
            body.set_position((shift_up(*x), shift_up(*y)));
            body.set_placed();
        }
        Command::Despawn => body.despawn(),
        Command::Object { accessor: 99, .. } => body.despawn(),
        Command::Link { .. }
        | Command::Follow { .. }
        | Command::Register
        | Command::Sound
        | Command::Effect
        | Command::Values(_)
        | Command::RenderMode(_)
        | Command::Shimmer { .. }
        | Command::Wait { .. }
        | Command::Object { .. } => {}
    }
}

/// Step (slot 2): the per-frame work. A link faces its target, and a walk moves one step and
/// snaps on its last frame.
fn step_command<B: ActorPose>(
    body: &mut B,
    command: &mut Command,
    positions: &BTreeMap<i32, (i32, i32)>,
) {
    match command {
        Command::Walk {
            target_x,
            target_y,
            plan: Some(made),
            remaining,
            done,
            ..
        } if !*done => {
            let (x, y) = body.position();
            body.set_position((x + made.step_x, y + made.step_y));
            *remaining -= 1;
            if *remaining <= 0 {
                body.set_position((shift_up(*target_x), shift_up(*target_y)));
                *done = true;
                body.set_animation(IDLE_ANIMATION);
            }
        }
        Command::Arc {
            target_x,
            target_y,
            vx,
            vy,
            remaining,
            done,
        } if !*done => {
            *vy = vy.wrapping_add(ARC_103_GRAVITY);
            let (x, y) = body.position();
            body.set_position((x.wrapping_add(*vx), y.wrapping_add(*vy)));
            *remaining -= 1;
            if *remaining <= 0 {
                body.set_position((shift_up(*target_x), shift_up(*target_y)));
                *done = true;
            }
        }
        Command::Shimmer {
            remaining,
            despawn_on_done,
        } => {
            if *remaining > 0 {
                *remaining -= 1;
                if *remaining == 0 && *despawn_on_done {
                    body.despawn();
                }
            }
        }
        Command::TimedPose { remaining, .. } => {
            if *remaining > 0 {
                *remaining -= 1;
                if *remaining == 0 {
                    body.set_animation(IDLE_ANIMATION);
                }
            }
        }
        Command::Wait { remaining } => {
            if *remaining > 0 {
                *remaining -= 1;
            }
        }
        Command::Link { target } => {
            if let Some(&(tx, ty)) = positions.get(target) {
                let (x, y) = body.position();
                body.set_facing(facing_toward(tx - x, ty - y));
            }
        }
        _ => {}
    }
}

/// The done test (slot 3). A walk is done when it snapped (**confirmed**: slot 3 reads the done
/// byte at +0x20). Accessor 60 is done at once for id 0, and for other ids the original asks the
/// object's slot 13, which is open, so the port treats it as done too. The other commands return 1
/// (**confirmed**).
fn is_done(command: &Command) -> bool {
    match command {
        Command::Walk { done, .. } | Command::Arc { done, .. } => *done,
        Command::Wait { remaining }
        | Command::Shimmer { remaining, .. }
        | Command::TimedPose { remaining, .. } => *remaining <= 0,
        Command::Animate(_)
        | Command::Face(_)
        | Command::Place { .. }
        | Command::Follow { .. }
        | Command::Link { .. }
        | Command::Despawn
        | Command::Register
        | Command::Sound
        | Command::Effect
        | Command::Values(_)
        | Command::RenderMode(_)
        | Command::Object { .. } => true,
    }
}

fn shift_up(whole: i32) -> i32 {
    whole << FRACTION_BITS
}

/// The stored byte is the low byte of the value the script pushed.
fn low_byte(value: i32) -> u8 {
    (value & 0xFF) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object_registry::{Registered, any_busy, slot_busy, slot_entry, step_lists};

    /// A plain body with the pose a field object has.
    #[derive(Clone, Debug, Default)]
    struct Body {
        slot: Option<i32>,
        position: (i32, i32),
        facing: u8,
        animation: u8,
        placed: bool,
        despawned: bool,
        list: CommandList,
    }

    impl ActorPose for Body {
        fn position(&self) -> (i32, i32) {
            self.position
        }
        fn set_position(&mut self, position: (i32, i32)) {
            self.position = position;
        }
        fn facing(&self) -> u8 {
            self.facing
        }
        fn set_facing(&mut self, facing: u8) {
            self.facing = facing;
        }
        fn animation(&self) -> u8 {
            self.animation
        }
        fn set_animation(&mut self, animation: u8) {
            self.animation = animation;
        }
        fn placed(&self) -> bool {
            self.placed
        }
        fn set_placed(&mut self) {
            self.placed = true;
        }
        fn despawn(&mut self) {
            self.despawned = true;
        }
    }

    impl Registered for Body {
        fn slot(&self) -> Option<i32> {
            self.slot
        }
        fn placement(&self) -> i32 {
            -1
        }
        fn character(&self) -> Option<usize> {
            None
        }
        fn list(&self) -> &CommandList {
            &self.list
        }
        fn list_mut(&mut self) -> &mut CommandList {
            &mut self.list
        }
    }

    /// Bodies by slot, as the field keeps them.
    struct Bodies(Vec<Body>);

    impl Bodies {
        fn new() -> Self {
            Self(Vec::new())
        }
        fn place(&mut self, slot: i32, x: i32, y: i32) {
            let body = slot_entry(&mut self.0, slot, |slot| Body {
                slot: Some(slot),
                ..Body::default()
            });
            body.set_position((shift_up(x), shift_up(y)));
            body.set_placed();
        }
        fn apply(&mut self, accessor: u8, slot: i32, values: &[i32]) -> ApplyOutcome {
            let body = slot_entry(&mut self.0, slot, |slot| Body {
                slot: Some(slot),
                ..Body::default()
            });
            body.list.append(accessor, values)
        }
        fn step(&mut self) {
            let positions = crate::object_registry::slot_positions(&self.0);
            step_lists(&mut self.0, &positions);
        }
        fn is_busy(&self, slot: i32) -> bool {
            slot_busy(&self.0, slot)
        }
        fn any_busy(&self) -> bool {
            any_busy(&self.0)
        }
        fn body(&self, slot: i32) -> &Body {
            self.0
                .iter()
                .find(|body| body.slot == Some(slot))
                .expect("the slot has a body")
        }
        fn whole(&self, slot: i32) -> (i32, i32) {
            let (x, y) = self.body(slot).position;
            (x >> FRACTION_BITS, y >> FRACTION_BITS)
        }
    }

    #[test]
    fn walk_plan_matches_the_original_arithmetic() {
        // 3-4-5 triangle at speed 100: 5 * 100 / 100 = 5, plus one frame.
        let plan = plan_walk(0, 0, 3, 4, 100);
        assert_eq!(plan.frames, 6);
        assert_eq!(plan.step_x, 3 * 256 / 6);
        assert_eq!(plan.step_y, 4 * 256 / 6);
    }

    #[test]
    fn walk_plan_frames_scale_with_speed() {
        let fast = plan_walk(0, 0, 40, 0, 100).frames;
        let slow = plan_walk(0, 0, 40, 0, 50).frames;
        assert!(slow > fast);
        assert_eq!(plan_walk(0, 0, 40, 0, 0).frames, 1, "speed 0 is one frame");
    }

    #[test]
    fn isqrt_is_exact_at_square_boundaries() {
        for root in [0_u64, 1, 2, 255, 256, 65_535, 1 << 31] {
            assert_eq!(isqrt(root * root), root);
            assert_eq!(isqrt(root * root + 2 * root), root);
        }
    }

    #[test]
    fn walk_moves_one_step_a_frame_and_snaps_to_the_target() {
        let mut bodies = Bodies::new();
        bodies.place(3, 0, 0);
        bodies.apply(68, 3, &[3, 4, 100]);
        bodies.step(); // start: plan only
        assert!(bodies.is_busy(3));
        let frames = plan_walk(0, 0, 3, 4, 100).frames;
        for _ in 0..frames {
            bodies.step();
        }
        assert_eq!(bodies.whole(3), (3, 4));
        assert!(!bodies.is_busy(3));
        assert_eq!(bodies.body(3).animation, IDLE_ANIMATION);
    }

    #[test]
    fn walk_facing_follows_the_dominant_step_axis() {
        let mut right = Bodies::new();
        right.place(1, 0, 0);
        right.apply(68, 1, &[10, 0, 100]);
        right.step();
        right.step();
        assert_eq!(right.body(1).facing, 3);
        let mut up = Bodies::new();
        up.place(1, 0, 10);
        up.apply(68, 1, &[0, 0, 100]);
        up.step();
        up.step();
        assert_eq!(up.body(1).facing, 1);
    }

    #[test]
    fn the_list_runs_one_command_at_a_time() {
        let mut bodies = Bodies::new();
        bodies.place(2, 0, 0);
        bodies.apply(68, 2, &[2, 0, 100]);
        bodies.apply(68, 2, &[4, 0, 100]);
        bodies.step(); // start the first walk
        let first = plan_walk(0, 0, 2, 0, 100).frames;
        for _ in 0..first {
            bodies.step();
        }
        assert_eq!(bodies.whole(2).0, 2, "the first walk ended at its target");
        for _ in 0..plan_walk(2, 0, 4, 0, 100).frames {
            bodies.step();
        }
        assert_eq!(bodies.whole(2), (4, 0));
        assert!(!bodies.is_busy(2));
    }

    #[test]
    fn accessor_74_waits_its_value_in_frames_before_the_next_command() {
        let mut bodies = Bodies::new();
        bodies.place(4, 0, 0);
        bodies.apply(74, 4, &[3]);
        bodies.apply(96, 4, &[5, 0]);
        assert!(bodies.is_busy(4));
        bodies.step(); // start the wait
        bodies.step();
        bodies.step();
        assert_eq!(bodies.whole(4), (0, 0), "the wait holds the walk");
        bodies.step();
        bodies.step();
        assert!(bodies.is_busy(4));
    }

    #[test]
    fn accessor_74_with_a_zero_value_waits_one_frame() {
        let mut bodies = Bodies::new();
        bodies.apply(74, 4, &[0]);
        bodies.step();
        bodies.step();
        assert!(!bodies.is_busy(4));
    }

    #[test]
    fn accessor_61_plays_its_animation_and_is_done_at_once() {
        let mut bodies = Bodies::new();
        bodies.place(6, 0, 0);
        assert_eq!(bodies.apply(61, 6, &[9]), ApplyOutcome::Used);
        bodies.step();
        assert_eq!(bodies.body(6).animation, 9);
        bodies.step();
        assert!(!bodies.is_busy(6));
    }

    #[test]
    fn wrong_value_counts_are_malformed_and_store_nothing() {
        let mut list = CommandList::default();
        assert_eq!(list.append(68, &[1, 2]), ApplyOutcome::Malformed);
        assert_eq!(list.append(74, &[1, 2]), ApplyOutcome::Malformed);
        assert_eq!(list.append(61, &[]), ApplyOutcome::Malformed);
        assert!(list.is_empty());
        assert_eq!(list.append(57, &[1]), ApplyOutcome::Ignored);
        assert!(list.is_empty());
    }

    #[test]
    fn link_faces_its_target_and_stays_as_the_last_command() {
        let mut bodies = Bodies::new();
        bodies.place(1, 0, 0);
        bodies.place(2, 0, 50);
        bodies.apply(71, 1, &[2]);
        bodies.step(); // start
        bodies.step(); // face
        assert_eq!(bodies.body(1).facing, 0, "the target is below");
        assert!(!bodies.is_busy(1), "a last link does not keep a wait");
        bodies.place(2, 50, 0);
        bodies.step();
        assert_eq!(bodies.body(1).facing, 3, "the target moved to the right");
    }

    #[test]
    fn one_byte_commands_set_animation_and_facing() {
        let mut bodies = Bodies::new();
        bodies.apply(60, 5, &[9]);
        bodies.apply(83, 5, &[2]);
        bodies.step();
        bodies.step();
        assert_eq!(bodies.body(5).animation, 9);
        bodies.step();
        bodies.step();
        assert_eq!(bodies.body(5).facing, 2);
        assert!(!bodies.is_busy(5));
    }

    #[test]
    fn accessor_93_places_the_object_on_its_start_frame() {
        let mut bodies = Bodies::new();
        assert_eq!(bodies.apply(93, 40, &[8, 176]), ApplyOutcome::Used);
        bodies.step();
        assert!(bodies.is_busy(40), "the start frame keeps the list busy");
        bodies.step();
        assert_eq!(bodies.whole(40), (8, 176));
        assert!(bodies.body(40).placed);
        assert!(!bodies.is_busy(40));
    }

    #[test]
    fn a_walk_placed_by_93_starts_from_the_placed_position() {
        let mut bodies = Bodies::new();
        bodies.apply(93, 161, &[8, 176]);
        bodies.apply(96, 161, &[82, 192]);
        for _ in 0..200 {
            bodies.step();
        }
        assert_eq!(bodies.whole(161), (82, 192));
        assert!(!bodies.any_busy());
    }

    #[test]
    fn accessor_97_is_a_walk_at_the_speed_it_pops() {
        let mut by_97 = Bodies::new();
        let mut by_68 = Bodies::new();
        by_97.apply(97, 1, &[30, 40, 50]);
        by_68.apply(68, 1, &[30, 40, 50]);
        for _ in 0..400 {
            by_97.step();
            by_68.step();
        }
        assert_eq!(by_97.whole(1), by_68.whole(1));
        assert_eq!(by_97.whole(1), (30, 40));
    }

    #[test]
    fn accessor_96_is_a_walk_at_speed_100() {
        let mut by_96 = Bodies::new();
        let mut by_68 = Bodies::new();
        by_96.apply(96, 1, &[30, 40]);
        by_68.apply(68, 1, &[30, 40, 100]);
        for _ in 0..200 {
            by_96.step();
            by_68.step();
        }
        assert_eq!(by_96.whole(1), (30, 40));
        assert_eq!(by_96.whole(1), by_68.whole(1));
    }

    #[test]
    fn accessor_73_walks_like_68_without_setting_the_pose() {
        let mut by_73 = Bodies::new();
        let mut by_68 = Bodies::new();
        by_73.apply(73, 1, &[30, 40, 50]);
        by_68.apply(68, 1, &[30, 40, 50]);
        by_73.step();
        by_68.step();
        assert_eq!(by_73.body(1).animation, 0);
        assert_eq!(by_68.body(1).animation, WALK_ANIMATION);
        for _ in 0..200 {
            by_73.step();
            by_68.step();
        }
        assert_eq!(by_73.whole(1), (30, 40));
        assert_eq!(by_73.whole(1), by_68.whole(1));
    }

    #[test]
    fn accessor_95_walks_to_another_actors_point_plus_the_offset() {
        let mut by_95 = Bodies::new();
        by_95.place(4, 100, 50);
        by_95.apply(95, 1, &[4, 10, 20]);
        let mut by_96 = Bodies::new();
        by_96.place(4, 100, 50);
        by_96.apply(96, 1, &[110, 70]);
        for _ in 0..300 {
            by_95.step();
            by_96.step();
        }
        assert_eq!(by_95.whole(1), (110, 70));
        assert_eq!(by_95.whole(1), by_96.whole(1));
    }

    #[test]
    fn accessor_95_with_no_placed_target_does_nothing() {
        let mut bodies = Bodies::new();
        bodies.apply(95, 1, &[9, 10, 20]);
        bodies.step();
        bodies.step();
        assert!(!bodies.any_busy());
        assert_eq!(bodies.whole(1), (0, 0));
    }

    #[test]
    fn accessor_80_is_a_walk_at_the_speed_it_pops() {
        let mut by_80 = Bodies::new();
        let mut by_68 = Bodies::new();
        by_80.apply(80, 1, &[30, 40, 50]);
        by_68.apply(68, 1, &[30, 40, 50]);
        for _ in 0..200 {
            by_80.step();
            by_68.step();
        }
        assert_eq!(by_80.whole(1), (30, 40));
        assert_eq!(by_80.whole(1), by_68.whole(1));
    }

    #[test]
    fn accessor_75_is_done_at_once_and_needs_its_sound_value() {
        let mut list = CommandList::default();
        assert_eq!(list.append(75, &[3]), ApplyOutcome::Used);
        assert_eq!(list.append(75, &[]), ApplyOutcome::Malformed);
        assert_eq!(list.queue.len(), 1);
        let mut body = Body::default();
        for _ in 0..2 {
            list.step(&mut body, &BTreeMap::new());
        }
        assert!(!list.is_busy());
    }

    #[test]
    fn accessors_90_and_91_are_done_at_once_and_wrong_counts_are_malformed() {
        let mut list = CommandList::default();
        assert_eq!(list.append(90, &[2]), ApplyOutcome::Used);
        assert_eq!(list.append(91, &[2]), ApplyOutcome::Used);
        assert_eq!(list.append(91, &[]), ApplyOutcome::Malformed);
        assert_eq!(list.queue.len(), 2);
        let mut body = Body::default();
        for _ in 0..4 {
            list.step(&mut body, &BTreeMap::new());
        }
        assert!(!list.is_busy());
    }

    #[test]
    fn object_commands_store_their_values_and_check_their_counts() {
        let mut list = CommandList::default();
        assert_eq!(list.append_object(98, &[1]), ApplyOutcome::Used);
        assert_eq!(list.append_object(99, &[]), ApplyOutcome::Used);
        assert_eq!(list.append_object(100, &[]), ApplyOutcome::Used);
        assert_eq!(list.append_object(102, &[1, 2, 3]), ApplyOutcome::Used);
        assert_eq!(list.append_object(102, &[1]), ApplyOutcome::Malformed);
        assert_eq!(list.append_object(56, &[]), ApplyOutcome::Ignored);
        assert_eq!(list.queue.len(), 4);
    }

    #[test]
    fn object_walk_102_moves_the_object_in_the_planned_frames_without_posing_it() {
        let mut list = CommandList::default();
        assert_eq!(
            list.append_object(102, &[280, 248, 166]),
            ApplyOutcome::Used
        );
        let mut body = Body {
            position: (shift_up(280), shift_up(262)),
            ..Body::default()
        };
        let plan = plan_walk(280, 262, 280, 248, 166);
        list.step(&mut body, &BTreeMap::new());
        assert_eq!(
            body.position,
            (shift_up(280), shift_up(262)),
            "the start frame only plans"
        );
        for _ in 0..plan.frames {
            assert!(list.is_busy());
            list.step(&mut body, &BTreeMap::new());
        }
        assert_eq!(
            body.position,
            (shift_up(280), shift_up(248)),
            "it snaps to the target"
        );
        assert!(!list.is_busy());
        assert_eq!(
            (body.facing, body.animation),
            (0, 0),
            "the walk does not pose the object"
        );
    }

    #[test]
    fn object_wait_104_holds_its_list_for_its_value_in_frames() {
        let mut list = CommandList::default();
        assert_eq!(list.append_object(104, &[3]), ApplyOutcome::Used);
        let mut body = Body::default();
        list.step(&mut body, &BTreeMap::new());
        for _ in 0..2 {
            list.step(&mut body, &BTreeMap::new());
            assert!(list.is_busy());
        }
        list.step(&mut body, &BTreeMap::new());
        assert!(!list.is_busy());
    }

    #[test]
    fn object_commands_run_their_list_and_are_done_at_once() {
        let mut list = CommandList::default();
        assert_eq!(list.append_object(101, &[4, 5]), ApplyOutcome::Used);
        let mut bodies = Bodies::new();
        bodies.0.push(Body {
            slot: Some(3),
            list,
            ..Body::default()
        });
        bodies.step();
        assert!(bodies.is_busy(3), "the start frame keeps the list busy");
        bodies.step();
        assert!(!bodies.any_busy());
    }

    #[test]
    fn confirmed_cutscene_command_meta_title_card_and_fade_curves() {
        let meta93 = cutscene_command_meta(93);
        assert_eq!(meta93.map(|m| m.vtable), Some(0x0804_B940));
        assert_eq!(meta93.map(|m| m.start_fn), Some(0x0801_5ABC));
        assert_eq!(
            cutscene_command_meta(107).map(|m| m.is_actor_list_command),
            Some(false)
        );
        assert_eq!(
            cutscene_command_meta(178).map(|m| m.vtable),
            Some(0x0804_B3D8)
        );

        let card = TitleCardLayout::compute(40, 120, 80);
        // (40 + 33) & !31 = 73 & !31 = 64; origin = (120 - 32, 80 - 16) = (88, 64).
        assert_eq!(card.aligned_width, 64);
        assert_eq!(card.height, 32);
        assert_eq!((card.origin_x, card.origin_y), (88, 64));

        assert_eq!(fade_level_256(CameraFadeDirection::FadeOut, 0, 100), 256);
        assert_eq!(fade_level_256(CameraFadeDirection::FadeOut, 50, 100), 128);
        assert_eq!(fade_level_256(CameraFadeDirection::FadeOut, 100, 100), 0);
        assert_eq!(fade_level_256(CameraFadeDirection::FadeIn, 0, 100), 0);
        assert_eq!(fade_level_256(CameraFadeDirection::FadeIn, 50, 100), 128);
        assert_eq!(fade_level_256(CameraFadeDirection::FadeIn, 100, 100), 256);
    }

    #[test]
    fn object_arc_103_follows_44_frame_parabola_and_snaps_to_target() {
        let mut list = CommandList::default();
        assert_eq!(list.append_object(103, &[144, 100]), ApplyOutcome::Used);
        let mut body = Body {
            position: (shift_up(100), shift_up(100)),
            ..Body::default()
        };
        list.step(&mut body, &BTreeMap::new());
        let mut min_y = body.position.1;
        for _ in 0..43 {
            assert!(list.is_busy());
            list.step(&mut body, &BTreeMap::new());
            min_y = min_y.min(body.position.1);
        }
        assert!(
            min_y < shift_up(100),
            "arc must rise above the start/end baseline"
        );
        list.step(&mut body, &BTreeMap::new());
        assert!(!list.is_busy());
        assert_eq!(body.position, (shift_up(144), shift_up(100)));
    }

    #[test]
    fn object_shimmer_98_runs_64_frames_with_despawn_or_40_frames_without() {
        let mut hide = CommandList::default();
        assert_eq!(hide.append_object(98, &[1]), ApplyOutcome::Used);
        let mut body = Body::default();
        hide.step(&mut body, &BTreeMap::new()); // start
        for _ in 0..63 {
            hide.step(&mut body, &BTreeMap::new());
            assert!(hide.is_busy());
            assert!(!body.despawned);
        }
        hide.step(&mut body, &BTreeMap::new());
        assert!(!hide.is_busy());
        assert!(body.despawned);

        let mut show = CommandList::default();
        assert_eq!(show.append_object(98, &[0]), ApplyOutcome::Used);
        let mut body2 = Body::default();
        show.step(&mut body2, &BTreeMap::new()); // start
        for _ in 0..39 {
            show.step(&mut body2, &BTreeMap::new());
            assert!(show.is_busy());
        }
        show.step(&mut body2, &BTreeMap::new());
        assert!(!show.is_busy());
        assert!(!body2.despawned);
    }

    #[test]
    fn object_place_105_and_actor_commands_62_63_70_76_86_work() {
        let mut obj = CommandList::default();
        assert_eq!(obj.append_object(105, &[72, 96]), ApplyOutcome::Used);
        let mut body = Body::default();
        obj.step(&mut body, &BTreeMap::new());
        assert_eq!(body.position, (shift_up(72), shift_up(96)));
        assert!(body.placed);
        obj.step(&mut body, &BTreeMap::new());
        assert!(!obj.is_busy());

        let mut actor = CommandList::default();
        assert_eq!(actor.append(63, &[]), ApplyOutcome::Used);
        assert_eq!(actor.append(86, &[3]), ApplyOutcome::Used);
        assert_eq!(actor.append(76, &[31, 0, 0, 2]), ApplyOutcome::Used);
        assert_eq!(actor.append(70, &[2, 3]), ApplyOutcome::Used);
        assert_eq!(actor.append(62, &[0, 0]), ApplyOutcome::Used);
        let mut b = Body::default();
        for _ in 0..40 {
            actor.step(&mut b, &BTreeMap::new());
        }
        assert!(!actor.is_busy());
        assert_eq!(b.facing, 2);
        assert_eq!(b.animation, 0);
    }
}
