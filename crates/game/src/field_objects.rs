//! Placed field objects that run their behaviour trees (`buus_formats::behaviour`) each frame.
//!
//! The behaviour runtime asks the owner for its position, footprint, animation state, and moves
//! through `ObjectContext`; this module answers from the object's own state, the player, and the
//! map's collision bitmap.
//!
//! Players: the world holds a slice of [`PlayerView`]s. Each object works with one of them, its target
//! ([`pick_target`]): the player it overlaps, else the nearest. With one player that is always the player.
//!
//! Approximate or missing (marked where used):
//! - The footprint is the player's 16 x 8 for every object (the type's `+0x19C` bytes are not
//!   extracted).
//! - Animation states are recorded but not drawn: an object shows its walk frames while it moved
//!   this frame and its idle frame otherwise, facing the direction the tree last set.
//! - Footprint writes to the collision bitmap and projectiles are not modelled.

use std::collections::BTreeMap;

use buus_formats::area_spawns::{
    BT_GRAB_RUSH_INITIAL_REACH, BT_GRAB_RUSH_MAX_REACH, BT_GRAB_RUSH_MIN_VRAM_TILES,
    BT_GRAB_RUSH_STEP_SPEED, BT_GRAB_RUSH_STEP_VECTORS, GrabRushStateStep, step_grab_rush_spawner,
};
use buus_formats::behaviour::{
    AttackMessage, BehaviourLibrary, ObjectBehaviour, ObjectContext, TIER_ANIM_BASE,
    volley_spawn_offset,
};
use buus_formats::bytecode::ScriptGates;
use buus_formats::collision_bitmap::{rect_is_fully_set, write_rect};
use buus_formats::combat::{
    CombatTables, ContactBox, ENEMY_CONTACT_HIT, EnemyState, HitBox, HitDescriptor,
    hp_loss_from_hit,
};
use buus_formats::cutscene_actors::{CommandList, character_of_slot};
use buus_formats::enemy_hop::{EnemyEvent, EnemyHop, Phase, flee_step};
use buus_formats::game_state::GameState;
use buus_formats::object_registry::{ActorPose, FIELD_MADE_PLACEMENT, Registered};
use buus_formats::object_types::{CombatStats, ObjectSprites};
use buus_formats::player_states::contact_drain_hp_loss;
use buus_formats::rng::GameRng;
use buus_formats::transitions::Activation;

/// Actor positions are 24.8 fixed point.
const POSITION_SHIFT: u32 = 8;
/// Footprint `[width, height]` in pixels (the player's `+0x19C` bytes; inferred for objects).
const FOOTPRINT: [i32; 2] = [16, 8];

/// One placed object: its sprite, position, and behaviour state.
/// The tier attack animations are `TIER_ANIM_BASE + draw` for a draw below 3 (`4..=6`).
const TIER_ANIM_COUNT: u32 = 3;
/// The attack state's enter (`0x0800DEE8`) plays bank entry `0x083192A8 + 600 + 12 * draw`, that is index 50 or 51
/// (**confirmed** from the decompile; `draw` is `FUN_0803facc(2)`).
const ATTACK_STATE_SOUND_INDEX: usize = 50;
/// The keyframe shift of the tier attack states (**confirmed**: the state object `0x03001B50` holds 2 at +4, and
/// its update `0x0800DE6C` shows keyframe `ticks >> 2`). A keyframe lasts `1 << shift` ticks, so an attack with
/// `n` keyframes lasts `n << 2` ticks; the emulator run measures 16 for the 4 keyframes of slot 4 (frames 2007 to
/// 2022). When the keyframes run out the state calls owner slot 10 with 0, which is `play_anim(0)`, the idle.
const TIER_ATTACK_SHIFT: u32 = 2;

/// A non-looping animation in progress (the tier attack): ticks since the state was entered, and the ticks it
/// lasts. The original's update counts ticks in the state object (`+0x12`) and finishes when they reach the count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AnimClock {
    ticks: u32,
    length: u32,
}

/// Active `0x0804B380` grab/rush contact object spawned by `FUN_08037EA8` on frame `0x1C` (28)
/// of `FUN_08037D64` (`docs/re/area-spawns.md` section 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrabRushAttack {
    /// Whole-pixel launch origin (`launch_pos` from `step_grab_rush_spawner`).
    pub pos: [i32; 2],
    /// Facing direction (`0=Down, 1=Up, 2=Left, 3=Right`).
    pub facing: u8,
    /// Current extension in pixels (`8..=80`, stepping by 4).
    pub reach: i32,
    /// True once max reach (`0x50`) or player contact starts retraction.
    pub retracting: bool,
    /// True once this lunge has delivered its `ENEMY_CONTACT_HIT`.
    pub hit_delivered: bool,
}

impl GrabRushAttack {
    /// Contact rectangle (16x16 pixels) at the current extended tip of the lunge.
    #[must_use]
    pub fn hit_rect(&self) -> [i32; 4] {
        let dir = usize::from(self.facing & 3);
        let step = BT_GRAB_RUSH_STEP_VECTORS[dir];
        let x = self.pos[0] + step[0] * self.reach;
        let y = self.pos[1] + step[1] * self.reach;
        [x - 8, y - 8, x + 8, y + 8]
    }
}

/// Runtime controller for walking-attacker / grab-rush hosts (`vtable 0x0804CFF0`,
/// `FUN_08037D64`, List-0 `FieldObject` types `[5, 113, 131]`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GrabRushController {
    active: bool,
    counter: u16,
    anim_frame: u8,
    attack: Option<GrabRushAttack>,
}

impl GrabRushController {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active: false,
            counter: 0,
            anim_frame: 0,
            attack: None,
        }
    }

    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    #[must_use]
    pub const fn counter(&self) -> u16 {
        self.counter
    }

    #[must_use]
    pub const fn anim_frame(&self) -> u8 {
        self.anim_frame
    }

    #[must_use]
    pub const fn attack(&self) -> Option<&GrabRushAttack> {
        self.attack.as_ref()
    }
}

pub struct FieldObject {
    pub profile: usize,
    /// Position in 24.8 units.
    pub position: (i32, i32),
    /// Facing 0..3 as the trees write it (0 Down, 1 Up, 2 Left, 3 Right), the same numbering as
    /// the sprite banks.
    pub facing: u8,
    /// Visual facing for sprite rendering: tracks actual movement delta with hysteresis so enemies
    /// never moonwalk or jitter, without mutating behaviour-tree `facing`.
    pub render_facing: u8,
    /// True when the object moved this frame (drawn with its walk frames).
    pub moving: bool,
    component: Option<u32>,
    behaviour: Option<ObjectBehaviour>,
    /// The tree could not start; it is not retried.
    stopped: bool,
    words: BTreeMap<u32, u32>,
    anim_state: u32,
    /// The owner's flag `+0x291`: set once the solid footprint is claimed (`ObjectContext::claim_solid_footprint`).
    footprint_claimed: bool,
    /// The rect this object has cleared from the walkable bitmap (a parameter object's construction
    /// rect, moved by its wander; `wander::step`).
    pub footprint: Option<[i32; 4]>,
    /// The wander node of a moving trigger (`wander.rs`), or None.
    pub wander: Option<crate::wander::Wander>,
    /// The non-looping animation in progress, if any (see [`AnimClock`]). It ends by returning the owner to
    /// animation 0.
    anim_clock: Option<AnimClock>,
    velocity: (i32, i32),
    /// HP counter and combat stats, for types with a counter (record +0x04 nonzero).
    pub enemy: Option<(EnemyState, CombatStats)>,
    /// Animation slot drawn when the object is still, and the slot its walk frames come from.
    pub idle_slot: usize,
    pub walk_slot: usize,
    /// Set when the HP counter reached zero; the field removes the object.
    pub defeated: bool,
    /// The object's combat bytes (record `+0x0D..+0x11`, `FUN_0800E754`). They are the attacker's side of a
    /// hit it sends, such as the enemy contact.
    pub stats: CombatStats,
    /// The activation word of the spawn entry that built the object. `None` for objects the field
    /// makes itself (always present). The object is present while the gate passes for the story flags.
    pub gate: Option<Activation>,
    /// The placement id (`+0x198`): the spawn entry's index in the area's list 0, or
    /// [`FIELD_MADE_PLACEMENT`] for objects the field and the scripts make (`FUN_0800FD74`, param 5).
    pub placement: i32,
    /// The character record the object is bound to (`+0x58`), as the party index.
    pub character: Option<usize>,
    /// The script slot the object answers to, for objects a script made (`None` for placed objects).
    pub slot: Option<i32>,
    /// The object id the accessors 98 to 105 name (`+0x14`): the index of a map layer object in its
    /// map's layer records (`FieldObject::map_layer`). `None` for the other objects.
    pub object_id: Option<i32>,
    /// The object's command list (`CommandList`), run by the field every frame.
    pub list: CommandList,
    /// The animation id the script last played (accessors 60 and 61).
    pub animation: u8,
    /// Whether the object is drawn. Script actors bound to a slot without a sprite are not.
    pub visible: bool,
    /// Whether the object has a position. Placed objects always do; script actors have one once a
    /// command places them (accessor 93) or they are spawned at one (accessor 53).
    pub placed: bool,
    /// True for objects a script made. They outlive an area load, as the cutscene actors did.
    pub script_spawned: bool,
    /// The type 8 hop controller ([`EnemyHop`]), for enemies that run the class `0x0804A2E8`. When
    /// set, the object has no behaviour tree and the controller moves it.
    pub hop: Option<EnemyHop>,
    /// The grab-rush spawner controller (`0x0804CFF0` / `0x0804B380`, `step_grab_rush_spawner`)
    /// for List-0 `FieldObject` types `[5, 113, 131]`.
    pub grab_rush: Option<GrabRushController>,
    /// The experience the leader gains when this enemy is defeated (`0` for none). Set from the type
    /// record by the spawn (`enemy_rewards::defeat_experience`).
    pub experience: u32,
    /// Remaining frames of hit-flinch stun after taking damage (`0` when free to act).
    pub hurt_frames: u8,
    /// Post-flinch poise window preventing infinite melee stunlocks so bosses (e.g. Pikkon) fight back.
    pub poise_frames: u8,
    /// Knockback velocity in 24.8 fixed-point units applied during hit-flinch.
    pub knockback_vel: (i32, i32),
    /// Minimum frames to hold current facing before switching axes on diagonal movement.
    facing_hold: u8,
    /// Grace frames keeping `moving = true` across 1-frame micro-pauses so walk/idle never flickers.
    move_hold: u8,
}

impl FieldObject {
    /// An object at `pixels` with sprite `profile`, running behaviour `component` when given.
    pub fn new(
        profile: usize,
        pixels: (i32, i32),
        component: Option<u32>,
        enemy: Option<(EnemyState, CombatStats)>,
    ) -> Self {
        Self {
            profile,
            position: (pixels.0 << POSITION_SHIFT, pixels.1 << POSITION_SHIFT),
            facing: 0,
            render_facing: 0,
            moving: false,
            component,
            behaviour: None,
            stopped: false,
            words: BTreeMap::new(),
            anim_state: 0,
            footprint_claimed: false,
            footprint: None,
            wander: None,
            anim_clock: None,
            velocity: (0, 0),
            enemy,
            defeated: false,
            idle_slot: 0,
            walk_slot: 1,
            stats: CombatStats::default(),
            gate: None,
            placement: FIELD_MADE_PLACEMENT,
            character: None,
            slot: None,
            object_id: None,
            list: CommandList::default(),
            animation: 0,
            visible: true,
            placed: true,
            script_spawned: false,
            hop: None,
            grab_rush: None,
            experience: 0,
            hurt_frames: 0,
            poise_frames: 0,
            knockback_vel: (0, 0),
            facing_hold: 0,
            move_hold: 0,
        }
    }

    /// Triggers a hit-flinch stun and directional knockback velocity (24.8 fixed point),
    /// respecting post-flinch poise so bosses like Pikkon cannot be infinitely stunlocked.
    pub fn apply_hit_flinch(&mut self, knockback_dx: i32, knockback_dy: i32) {
        if self.poise_frames > 0 {
            return;
        }
        self.hurt_frames = 10;
        self.poise_frames = 36;
        self.knockback_vel = (knockback_dx, knockback_dy);
        self.anim_clock = None;
        self.moving = false;
        self.move_hold = 0;
    }

    /// An actor a script made for `slot`: its sprite is `profile`, and it is drawn only when
    /// `visible`. It has no position until a command places it.
    pub fn script_actor(profile: usize, slot: i32, visible: bool) -> Self {
        let mut object = Self::new(profile, (0, 0), None, None);
        object.slot = Some(slot);
        object.character = character_of_slot(slot);
        object.visible = visible;
        object.placed = false;
        object.script_spawned = true;
        object
    }

    /// An object a script made at `pixels` (accessor 53), placed and drawn with `profile`.
    pub fn script_object(profile: usize, pixels: (i32, i32)) -> Self {
        let mut object = Self::new(profile, pixels, None, None);
        object.script_spawned = true;
        object
    }

    /// The map layer object `index` of a render-mode-0 map (`0x0800D15A` and `0x0800D09E`, **confirmed**
    /// for the layer records and the id). It is built at the layer's rect corner `(rect[0], rect[1])`,
    /// with the rect as its extent. It has no tree and is not drawn (the layer's tile drawing does
    /// not follow its position yet, **open**), and it is not a placed actor of any slot.
    pub fn map_layer(index: i32, rect: [i32; 4]) -> Self {
        let mut object = Self::new(0, (rect[0], rect[1]), None, None);
        object.object_id = Some(index);
        object.visible = false;
        object.placed = false;
        object
    }

    /// An object a script made without a sprite: a mover (accessor 107) at `pixels`, which steers
    /// but is not drawn (its sprite is open).
    pub fn script_mover(pixels: (i32, i32)) -> Self {
        let mut object = Self::script_object(0, pixels);
        object.visible = false;
        object
    }

    /// Keeps a beaten story fighter in the world for its defeat package: it is paid, no longer hostile
    /// (no counter) and its behaviour tree no longer runs, so it neither moves nor attacks on its own.
    pub fn stand_down(&mut self) {
        self.defeated = false;
        self.enemy = None;
        self.experience = 0;
        self.behaviour = None;
        self.grab_rush = None;
        self.stopped = true;
        self.moving = false;
    }

    /// True when the object exists on the field now: its gate passes for the story flags, or for
    /// the bytecode gate's last result (`gates`, see `ScriptGates::refresh`).
    pub fn is_present(&self, state: &GameState, gates: &ScriptGates) -> bool {
        self.gate.is_none_or(|gate| gates.passes(gate, state))
    }

    /// The 16 by 8 box at the object's position (the footprint its walks move, `follow_footprint`).
    pub fn footprint_rect(&self) -> [i32; 4] {
        footprint_at(self.position)
    }

    /// The box a hit is tested against: the footprint (inferred, see the module notes).
    pub fn hit_box(&self) -> HitBox {
        let [x0, y0, x1, y1] = footprint_at(self.position);
        HitBox { x0, y0, x1, y1 }
    }

    /// Top-left in pixels.
    pub fn pixels(&self) -> (i32, i32) {
        (
            self.position.0 >> POSITION_SHIFT,
            self.position.1 >> POSITION_SHIFT,
        )
    }

    /// Runs one frame of the object's tree against `world`.
    pub fn step(&mut self, library: &BehaviourLibrary, world: &mut ObjectWorld<'_>) {
        if self.facing_hold > 0 {
            self.facing_hold -= 1;
        }
        if self.poise_frames > 0 {
            self.poise_frames -= 1;
        }
        // Universal enemy hit-flinch stun + collision-safe knockback recoil.
        if self.hurt_frames > 0 {
            self.hurt_frames -= 1;
            let (kx, ky) = self.knockback_vel;
            if (kx != 0 || ky != 0) && self.hurt_frames >= 5 {
                let (x, y) = self.position;
                let applied = [(kx, ky), (kx, 0), (0, ky)]
                    .into_iter()
                    .filter(|delta| *delta != (0, 0))
                    .find(|(dx, dy)| {
                        rect_is_fully_set(footprint_at((x + dx, y + dy)), &*world.collision)
                    })
                    .unwrap_or((0, 0));
                self.position = (x + applied.0, y + applied.1);
                if self.hurt_frames.is_multiple_of(2) {
                    self.knockback_vel = (kx * 3 / 4, ky * 3 / 4);
                }
            } else {
                self.knockback_vel = (0, 0);
            }
            self.moving = false;
            return;
        }

        let before = self.position;
        if let Some(clock) = self.anim_clock.as_mut() {
            clock.ticks += 1;
            if clock.ticks >= clock.length {
                self.anim_clock = None;
                self.anim_state = 0;
            }
        }
        if let Some(component) = self.component
            && self.behaviour.is_none()
            && !self.stopped
        {
            let mut context = Context::new(self, world);
            match ObjectBehaviour::start(library, component, &mut context) {
                Ok(behaviour) => self.behaviour = Some(behaviour),
                Err(error) => {
                    eprintln!("field object: behaviour {component} does not start: {error}");
                    self.stopped = true;
                }
            }
        }
        if let Some(mut behaviour) = self.behaviour.take() {
            let mut context = Context::new(self, world);
            behaviour.step(library, &mut context);
            let velocity = context.object.velocity;
            if velocity != (0, 0) {
                context.try_move(velocity.0, velocity.1);
            }
            self.behaviour = Some(behaviour);
        }
        if let Some(mut hop) = self.hop.take() {
            self.step_hop(&mut hop, world);
            self.hop = Some(hop);
        }
        if let Some(mut grab_rush) = self.grab_rush.take() {
            self.step_grab_rush(&mut grab_rush, world);
            self.grab_rush = Some(grab_rush);
        }

        // Keep visual `render_facing` aligned with actual travel direction (prevents moonwalking
        // and diagonal jitter) without mutating behaviour-tree `self.facing`.
        let dx = self.position.0 - before.0;
        let dy = self.position.1 - before.1;
        if dx != 0 || dy != 0 {
            self.move_hold = 4;
            self.moving = true;
            if self.enemy.is_some() && self.anim_clock.is_none() {
                let desired = travel_facing(dx, dy);
                let opposite = match self.render_facing {
                    0 => 1,
                    1 => 0,
                    2 => 3,
                    _ => 2,
                };
                if desired != self.render_facing && (desired == opposite || self.facing_hold == 0) {
                    self.render_facing = desired;
                    self.facing_hold = 10;
                }
            } else {
                self.render_facing = self.facing;
            }
        } else {
            self.move_hold = self.move_hold.saturating_sub(1);
            self.moving = self.move_hold > 0;
            if !self.moving {
                self.render_facing = self.facing;
            }
        }
    }

    /// Runs the `0x0804CFF0` grab-rush attack spawner (`step_grab_rush_spawner`) and its active
    /// `0x0804B380` lunge for one frame.
    fn step_grab_rush(&mut self, controller: &mut GrabRushController, world: &mut ObjectWorld<'_>) {
        if self.defeated || self.enemy.as_ref().is_some_and(|(enemy, _)| enemy.hp == 0) {
            *controller = GrabRushController::new();
            return;
        }
        let own = footprint_at(self.position);
        let target = pick_target(world.players, own);

        if !controller.active {
            if let Some(player) = target.and_then(|index| world.players.get(index)) {
                let own_c = centre(own);
                let player_c = centre(player.footprint());
                let dx = player_c.0 - own_c.0;
                let dy = player_c.1 - own_c.1;
                if dx.abs() <= BT_GRAB_RUSH_MAX_REACH && dy.abs() <= BT_GRAB_RUSH_MAX_REACH {
                    self.facing = if dx.abs() > dy.abs() {
                        if dx < 0 { 2 } else { 3 }
                    } else if dy < 0 {
                        1
                    } else {
                        0
                    };
                    controller.active = true;
                    controller.counter = 0;
                    controller.anim_frame = 0;
                    controller.attack = None;
                }
            }
            return;
        }

        if let Some(mut attack) = controller.attack.take() {
            if attack.retracting {
                attack.reach -= BT_GRAB_RUSH_STEP_SPEED;
            } else {
                attack.reach += BT_GRAB_RUSH_STEP_SPEED;
                if attack.reach >= BT_GRAB_RUSH_MAX_REACH {
                    attack.reach = BT_GRAB_RUSH_MAX_REACH;
                    attack.retracting = true;
                }
            }
            if !attack.hit_delivered
                && let Some(index) = target
                && let Some(player) = world.players.get(index).copied()
                && player.contact
                && rects_overlap(player.footprint(), attack.hit_rect())
            {
                let hit = world.combat.damage_to_target(
                    &self.stats,
                    0,
                    &player.stats,
                    ENEMY_CONTACT_HIT,
                    world.rng,
                );
                world.hurts.push(PendingHurt {
                    hit: hit.hit,
                    push: None,
                });
                attack.hit_delivered = true;
                attack.retracting = true;
            }
            if !attack.retracting || attack.reach > 0 {
                controller.attack = Some(attack);
            }
        }

        match step_grab_rush_spawner(
            controller.counter,
            [self.position.0, self.position.1],
            self.facing,
            BT_GRAB_RUSH_MIN_VRAM_TILES,
            controller.attack.is_some(),
        ) {
            GrabRushStateStep::Animate {
                next_counter,
                anim_frame,
            } => {
                controller.counter = next_counter;
                controller.anim_frame = anim_frame;
                self.anim_state = u32::from(anim_frame);
            }
            GrabRushStateStep::Spawn {
                next_counter,
                anim_frame,
                launch_pos,
                facing,
            } => {
                controller.counter = next_counter;
                controller.anim_frame = anim_frame;
                self.anim_state = u32::from(anim_frame);
                controller.attack = Some(GrabRushAttack {
                    pos: launch_pos,
                    facing,
                    reach: BT_GRAB_RUSH_INITIAL_REACH,
                    retracting: false,
                    hit_delivered: false,
                });
            }
            GrabRushStateStep::WaitForDespawn { next_counter } => {
                controller.counter = next_counter;
            }
            GrabRushStateStep::FinishState { .. } => {
                controller.active = false;
                controller.counter = 0;
                controller.anim_frame = 0;
                self.anim_state = 0;
            }
        }
    }

    /// Runs the type 8 hop controller for one frame. The enemy stops once defeated. Its target is the
    /// player picked by [`pick_target`]; a contact at the end of a pause hurts that player (see
    /// [`FieldObject::hop_contact`]).
    fn step_hop(&mut self, hop: &mut EnemyHop, world: &mut ObjectWorld<'_>) {
        if self.defeated || self.enemy.as_ref().is_some_and(|(enemy, _)| enemy.hp == 0) {
            return;
        }
        let own = footprint_at(self.position);
        let target = pick_target(world.players, own);
        if hop.phase() == Phase::Pause
            && let Some(player) = target.and_then(|index| world.players.get(index))
        {
            hop.set_dx(flee_step(self.position.0, player.position.0));
        }
        if hop.step(target.is_some()) == EnemyEvent::Contact
            && let Some(index) = target
        {
            self.hop_contact(index, own, world);
        }
        self.position = hop.position();
    }

    /// The contact of the hop controller: the target takes [`ENEMY_CONTACT_HIT`] through the hit formula,
    /// with this object's stats as the attacker, when the target's contact gate is set and the two
    /// footprints strictly overlap (**inferred**: the class's receiver box test, see `docs/re/combat.md`).
    fn hop_contact(&self, index: usize, own: [i32; 4], world: &mut ObjectWorld<'_>) {
        let Some(player) = world.players.get(index).copied() else {
            return;
        };
        if !player.contact || !rects_overlap(player.footprint(), own) {
            return;
        }
        let hit = world.combat.damage_to_target(
            &self.stats,
            0,
            &player.stats,
            ENEMY_CONTACT_HIT,
            world.rng,
        );
        world.hurts.push(PendingHurt {
            hit: hit.hit,
            push: None,
        });
    }
}

impl ActorPose for FieldObject {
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
        self.facing = facing.min(3);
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
        self.visible = false;
        self.placed = false;
        self.defeated = true;
    }
}

impl Registered for FieldObject {
    fn slot(&self) -> Option<i32> {
        self.slot
    }

    fn placement(&self) -> i32 {
        self.placement
    }

    fn character(&self) -> Option<usize> {
        self.character
    }

    fn object_id(&self) -> Option<i32> {
        self.object_id
    }

    fn list(&self) -> &CommandList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut CommandList {
        &mut self.list
    }
}

/// One player as the placed objects see it this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerView {
    /// Position in 24.8 units (`+0x1A0`, `+0x1A4`).
    pub position: (i32, i32),
    /// The sprite profile the player is drawn with (`+0x58`); its sprite boxes are the player's hit boxes.
    pub profile: usize,
    /// The player's facing 0..3 (`+0x10`), the index of its sprite box.
    pub facing: u8,
    /// The state object at `+0x14` when it is a static one (see `player_states::FieldState`). `None` for the
    /// heap wind-up, which no gate can name.
    pub state: Option<u32>,
    /// The contact gate `+0x1CC` (**inferred** set while the field has control and the player is alive).
    pub contact: bool,
    /// The player is walking this frame: the flag the shot's end gate reads (**inferred**).
    pub moving: bool,
    /// HP, written by the contact hits and the drain.
    pub hp: u16,
    /// The sub-HP accumulator of the player object (`+0x228`, 1/1024 HP): the part of a hit that is
    /// not yet a whole HP (`combat::hp_loss_from_hit`).
    pub hp_remainder: i32,
    /// The combat bytes the hit formula reads: defence (`+0x1B4`) and the multipliers (`+0x1B8`, `+0x1B9`).
    pub stats: CombatStats,
}

/// A hit an object delivered to a player. The original's receiver queues it and the player's hurt slot applies
/// it on the next frame (`docs/re/lockstep.md`, tier hit: the HP changes one frame after the attack's enter, and
/// the push with it). The field applies the queue at the start of its next step ([`apply_hurt`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingHurt {
    /// The hit value of the hit formula, in 1/1024 HP (`hp_loss_from_hit`).
    pub hit: u32,
    /// The attacker's facing, which starts the push (`player_states::knockback_velocity`). `None` when the hit
    /// pushes nothing (the hop contact).
    pub push: Option<u8>,
}

/// Applies one queued hit to a player's HP word and sub-HP accumulator (`hp_loss_from_hit`).
pub fn apply_hurt(hp: &mut u16, remainder: &mut i32, hit: u32) {
    if let Some(loss) = hp_loss_from_hit(*hp, remainder, hit) {
        *hp = hp.saturating_sub(loss);
    }
}

impl PlayerView {
    /// The player's footprint `[x0, y0, x1, y1]` in pixels.
    pub fn footprint(&self) -> [i32; 4] {
        footprint_at(self.position)
    }

    /// The player's sprite box (`FUN_0800FE78` on the player object): the profile box of its facing at its
    /// position. The receiver of the enemy messages tests against it (`FUN_08010DDE`, event 0, **confirmed**).
    /// The footprint stands in when the profile has no box.
    pub fn sprite_box(&self, sprites: &ObjectSprites) -> [i32; 4] {
        sprite_box_at(
            sprites.sprite_boxes(self.profile),
            pixel_position(self.position),
            self.facing,
            self.footprint(),
        )
    }
}

/// The box `FUN_0800FE78` gives an object at `pixels` for `facing`: the profile's box offsets for that facing,
/// or `fallback` when the profile has none.
fn sprite_box_at(
    boxes: Option<[[i32; 4]; 4]>,
    pixels: (i32, i32),
    facing: u8,
    fallback: [i32; 4],
) -> [i32; 4] {
    match boxes {
        Some(boxes) => {
            let [x0, y0, x1, y1] = boxes[usize::from(facing & 3)];
            [pixels.0 + x0, pixels.1 + y0, pixels.0 + x1, pixels.1 + y1]
        }
        None => fallback,
    }
}

fn pixel_position(position: (i32, i32)) -> (i32, i32) {
    (position.0 >> POSITION_SHIFT, position.1 >> POSITION_SHIFT)
}

/// What every object sees this frame: the players, the collision bitmap, and the shared counters.
pub struct ObjectWorld<'a> {
    pub collision: &'a mut [u8],
    /// The players, in the field's order. Each object picks its target among them ([`pick_target`]).
    pub players: &'a mut [PlayerView],
    /// The sprite profiles: the tier byte, the sprite boxes and the attack keyframes, by profile index.
    pub sprites: &'a ObjectSprites,
    /// The hit formula's tables (`FUN_0800E9D8`, `combat.json`).
    pub combat: &'a CombatTables,
    pub rng: &'a mut GameRng,
    pub frame: u32,
    pub walk_phase: &'a mut u8,
    /// Volley shots spawned this frame, as 24.8 positions; the field creates their objects.
    pub spawns: &'a mut Vec<(i32, i32)>,
    /// Sound effects requested this frame, as bank indices (`sfx_play`); the field plays them.
    pub sounds: &'a mut Vec<usize>,
    /// Hits delivered this frame, applied to the players by the field on its next step.
    pub hurts: &'a mut Vec<PendingHurt>,
}

/// The player an object works with: the first whose footprint strictly overlaps the object's `own`
/// footprint, else the nearest by centre (the first on a tie). `None` when there are no players.
pub fn pick_target(players: &[PlayerView], own: [i32; 4]) -> Option<usize> {
    if let Some(index) = players
        .iter()
        .position(|player| rects_overlap(player.footprint(), own))
    {
        return Some(index);
    }
    let own_centre = centre(own);
    players
        .iter()
        .map(|player| distance_squared(centre(player.footprint()), own_centre))
        .enumerate()
        .min_by_key(|(_, distance)| *distance)
        .map(|(index, _)| index)
}

/// The strict overlap of two rectangles: the edges that only touch do not overlap.
fn rects_overlap(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

fn distance_squared(a: (i32, i32), b: (i32, i32)) -> i64 {
    let dx = i64::from(a.0 - b.0);
    let dy = i64::from(a.1 - b.1);
    dx * dx + dy * dy
}

fn footprint_at(position: (i32, i32)) -> [i32; 4] {
    let x = position.0 >> POSITION_SHIFT;
    let y = position.1 >> POSITION_SHIFT;
    [x, y, x + FOOTPRINT[0], y + FOOTPRINT[1]]
}

fn centre(rect: [i32; 4]) -> (i32, i32) {
    ((rect[0] + rect[2]) / 2, (rect[1] + rect[3]) / 2)
}

struct Context<'o, 'w, 'a> {
    object: &'o mut FieldObject,
    world: &'w mut ObjectWorld<'a>,
    /// The player this object works with for this frame ([`pick_target`]).
    target: Option<usize>,
}

impl<'o, 'w, 'a> Context<'o, 'w, 'a> {
    fn new(object: &'o mut FieldObject, world: &'w mut ObjectWorld<'a>) -> Self {
        let target = pick_target(world.players, footprint_at(object.position));
        Self {
            object,
            world,
            target,
        }
    }

    fn target_view(&self) -> Option<&PlayerView> {
        self.target.and_then(|index| self.world.players.get(index))
    }

    fn target_view_mut(&mut self) -> Option<&mut PlayerView> {
        let index = self.target?;
        self.world.players.get_mut(index)
    }
}

impl ObjectContext for Context<'_, '_, '_> {
    fn own_center(&self) -> (i32, i32) {
        centre(self.own_box())
    }

    fn target_center(&self) -> Option<(i32, i32)> {
        self.target_view().map(|player| centre(player.footprint()))
    }

    fn own_box(&self) -> [i32; 4] {
        footprint_at(self.object.position)
    }

    fn target_box(&self) -> Option<[i32; 4]> {
        self.target_view().map(PlayerView::footprint)
    }

    fn rng(&mut self) -> &mut GameRng {
        self.world.rng
    }

    fn frame_time(&self) -> u32 {
        self.world.frame
    }

    fn target_moving(&self) -> bool {
        self.target_view().is_some_and(|player| player.moving)
    }

    fn owner_word(&self, offset: u32) -> u32 {
        self.object.words.get(&offset).copied().unwrap_or(0)
    }

    fn set_owner_word(&mut self, offset: u32, value: u32) {
        self.object.words.insert(offset, value);
    }

    fn spawn_projectile(&mut self, choice: u8) {
        let (dx, dy) = volley_spawn_offset(choice);
        let (x, y) = self.object.position;
        self.world
            .spawns
            .push((x.wrapping_add(dx), y.wrapping_add(dy)));
    }

    fn contact_drain(&mut self) -> bool {
        let frame = self.world.frame;
        let Some(player) = self.target_view_mut() else {
            return true;
        };
        let hp_before = player.hp;
        let loss = contact_drain_hp_loss(player.contact, hp_before, frame);
        player.hp = hp_before.saturating_sub(loss);
        !(player.contact && hp_before > 0)
    }

    fn set_velocity(&mut self, velocity: (i32, i32)) {
        self.object.velocity = velocity;
    }

    fn own_footprint(&self) -> [i32; 4] {
        footprint_at(self.object.position)
    }

    fn proximity_target_active(&self) -> bool {
        self.target_contact()
    }

    fn set_facing(&mut self, facing: u8) {
        self.object.facing = facing & 3;
    }

    fn owner_facing(&self) -> u8 {
        self.object.facing
    }

    fn target_footprint(&self) -> Option<[i32; 4]> {
        self.target_box()
    }

    fn target_position(&self) -> Option<(i32, i32)> {
        self.target_view().map(|player| player.position)
    }

    fn owner_position(&self) -> (i32, i32) {
        self.object.position
    }

    fn set_owner_position(&mut self, position: (i32, i32)) {
        self.object.position = position;
    }

    fn probe_point(&self, point: (i32, i32)) -> bool {
        rect_is_fully_set(footprint_at(point), &*self.world.collision)
    }

    fn try_move(&mut self, dx: i32, dy: i32) -> (i32, i32) {
        let (x, y) = self.object.position;
        let applied = [(dx, dy), (dx, 0), (0, dy)]
            .into_iter()
            .filter(|delta| *delta != (0, 0))
            .find(|(step_x, step_y)| self.probe_point((x + step_x, y + step_y)))
            .unwrap_or((0, 0));
        self.object.position = (x + applied.0, y + applied.1);
        applied
    }

    /// Lifts (`set`) or restores the object's own cells in the collision bitmap, at its current
    /// position (`FUN_0800F740`). Only an object that holds a footprint writes (the walking NPCs,
    /// `FieldObject::footprint`): the behaviour trees' writes on the other objects stay off, because
    /// their 16 by 8 box is an approximation and turning them on changes the energy sword golden
    /// (`energy-sword-charge-110`, observed: the port took a hit the original does not).
    fn write_footprint(&mut self, set: bool) {
        if self.object.footprint.is_none() {
            return;
        }
        write_rect(
            footprint_at(self.object.position),
            &mut *self.world.collision,
            set,
        );
    }

    fn owner_counter(&self) -> u32 {
        self.object.enemy.as_ref().map_or(0, |(enemy, _)| enemy.hp)
    }

    fn claim_solid_footprint(&mut self) {
        if !self.object.footprint_claimed {
            self.object.footprint_claimed = true;
            self.write_footprint(true);
        }
    }

    fn anim_is_current(&self, arg: u32) -> bool {
        self.object.anim_state == arg
    }

    fn play_anim(&mut self, arg: u32) {
        self.object.anim_state = arg;
        self.object.anim_clock =
            if (TIER_ANIM_BASE..TIER_ANIM_BASE + TIER_ANIM_COUNT).contains(&arg) {
                let draw = usize::try_from(self.rng().next_range(2)).unwrap_or(0);
                self.world.sounds.push(ATTACK_STATE_SOUND_INDEX + draw);
                // A slot the profile lacks has no frame table; the original would read a null table. The port
                // ends such an animation at once (**inferred**).
                let keyframes = self
                    .world
                    .sprites
                    .attack_keyframes(self.object.profile, arg)
                    .unwrap_or(0);
                Some(AnimClock {
                    ticks: 0,
                    length: keyframes.saturating_mul(1 << TIER_ATTACK_SHIFT),
                })
            } else {
                None
            };
    }

    fn set_anim_frame(&mut self, _arg: u32) {}

    fn anim_state(&self) -> u32 {
        self.object.anim_state
    }

    fn switch_anim_state(&mut self, state: u32) {
        self.object.anim_state = state;
    }

    fn take_walk_phase(&mut self) -> u8 {
        let phase = *self.world.walk_phase;
        *self.world.walk_phase = (phase + 1) % 8;
        phase
    }

    fn target_state(&self) -> Option<u32> {
        self.target_view().and_then(|player| player.state)
    }

    fn target_contact(&self) -> bool {
        self.target_view().is_some_and(|player| player.contact)
    }

    fn attack_tier(&self) -> Option<u8> {
        self.world.sprites.attack_tier(self.object.profile)
    }

    fn owner_profile(&self) -> usize {
        self.object.profile
    }

    fn set_owner_profile(&mut self, profile: usize) {
        self.object.profile = profile;
    }

    fn owner_sprite_box(&self) -> [i32; 4] {
        sprite_box_at(
            self.world.sprites.sprite_boxes(self.object.profile),
            pixel_position(self.object.position),
            self.object.facing,
            self.own_box(),
        )
    }

    fn target_sprite_box(&self) -> Option<[i32; 4]> {
        self.target_view()
            .map(|player| player.sprite_box(self.world.sprites))
    }

    fn play_sound(&mut self, index: u32) {
        self.world
            .sounds
            .push(usize::try_from(index).unwrap_or(usize::MAX));
    }

    /// The target player accepts kind 0 and kind 2 messages (`FUN_08010DDE` event 0) while its contact gate
    /// is set, and only inside the strict box test. An accepted message is a hit of
    /// [`ENEMY_CONTACT_HIT`] through the hit formula `FUN_0800E9D8` ([`CombatTables::damage_to_target`]),
    /// with this object's combat stats as the attacker and the player's as the target. The HP loss is the
    /// hit's value in 1/1024 HP (**inferred** units, see `docs/re/combat.md`).
    fn send_contact(&mut self, kind: u8) -> bool {
        if !matches!(kind, 0 | 2) {
            return false;
        }
        let [x0, y0, x1, y1] = self.own_box();
        let side = self.object.facing;
        self.deliver_message(ContactBox { x0, y0, x1, y1 }, ENEMY_CONTACT_HIT, side)
    }

    /// The tier node's attack (`0x0802A0C4` sends the message to `FUN_08010DDE` with kind 0 and its own box and
    /// descriptor; the receiver's rule is the one of [`Context::deliver_message`]).
    fn send_attack(&mut self, message: AttackMessage) -> bool {
        let [x0, y0, x1, y1] = message.hit_box;
        self.deliver_message(ContactBox { x0, y0, x1, y1 }, message.hit, message.side)
    }
}

impl Context<'_, '_, '_> {
    /// The player's receiver for a message of kind 0 or 2 (`FUN_08010DDE`, event 0), for the target: accepted
    /// when the target's contact gate is set and the message box overlaps its box strictly. An accepted
    /// message is one hit through the hit formula `FUN_0800E9D8` with `hit` ([`CombatTables::damage_to_target`]),
    /// this object's combat stats as the attacker and the player's as the target. The HP loss is the hit's
    /// value in 1/1024 HP (**inferred** units, see `docs/re/combat.md`). `side` is the attacker's facing, the
    /// descriptor's byte 0, which starts the push.
    fn deliver_message(&mut self, message: ContactBox, hit: HitDescriptor, side: u8) -> bool {
        let Some(index) = self.target else {
            return false;
        };
        let Some(player) = self.world.players.get(index).copied() else {
            return false;
        };
        let [px0, py0, px1, py1] = player.sprite_box(self.world.sprites);
        let player_box = ContactBox {
            x0: px0,
            y0: py0,
            x1: px1,
            y1: py1,
        };
        if !(player.contact && message.overlaps_strict(player_box)) {
            return false;
        }
        let hit = self.world.combat.damage_to_target(
            &self.object.stats,
            0,
            &player.stats,
            hit,
            self.world.rng,
        );
        self.world.hurts.push(PendingHurt {
            hit: hit.hit,
            push: Some(side),
        });
        true
    }
}

/// Converts a non-zero `(dx, dy)` movement vector into the 4-way facing byte
/// (`0=Down, 1=Up, 2=Left, 3=Right`) so enemies always face their travel direction.
fn travel_facing(dx: i32, dy: i32) -> u8 {
    if dx.abs() > dy.abs() {
        if dx < 0 { 2 } else { 3 }
    } else if dy < 0 {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use buus_formats::behaviour::{ANIM_STEP_ARG, TIMER_STAMP_OFFSET_C};
    use buus_formats::combat::TIER_ATTACK_HIT;
    use buus_formats::player_states::{IDLE_OBJECT, TALK_OBJECT};

    use super::*;
    use buus_formats::behaviour::ProfileTierWords;
    use buus_formats::enemy_hop::EnemyHop;

    /// One object: an animation step, then a timer gate on its stamp (threshold 2) that walks it to x = 80.
    const STEP_THEN_WALK: &[u8] = br#"{"object_sprites":{"components":[
        {"index":1,"tree":{"kind":"sequence","ctor":"0x08018f90","children":[
          {"kind":"unknown","ctor":"0x08018836","params":{}},
          {"kind":"gate","ctor":"0x08039854","predicate":"timer_0x0804ed78","child_offset":"0x10",
           "threshold":2,"child":{"kind":"walk_point","ctor":"0x0802e104",
           "params":{"0x0c":256,"0x10":80,"0x14":32}}}]}},
        {"index":2,"tree":{"kind":"gate","ctor":"0x08039102","predicate":"trigger_0x0803909c",
          "child_offset":"0x0c","child":{"kind":"wait_one","ctor":"0x0802ccfe"}}}]}}"#;

    /// One object whose walk runs only while the player-state gate is open (`0x08029BB6`, the talk pose).
    const TALK_GATE: &[u8] = br#"{"object_sprites":{"components":[
        {"index":3,"tree":{"kind":"gate","ctor":"0x08029bb6","predicate":"player_state_box_0x08029b58",
          "child_offset":"0x0c","child":{"kind":"walk_point","ctor":"0x0802e104",
          "params":{"0x0c":256,"0x10":80,"0x14":32}}}}]}}"#;

    /// The player's combat bytes as the field builds them for a new game (the attacker side reads them
    /// from the same record). Defence 27, both multipliers 0x80.
    fn player_stats() -> CombatStats {
        CombatStats {
            stat_0d: 27,
            stat_0e: 27,
            stat_0f: 27,
            stat_10: 0x80,
            stat_11: 0x80,
        }
    }

    /// A player standing with its position at `pixels`, facing down, drawn with profile 0 (see
    /// [`test_sprites`]), contact enabled, 100 HP.
    fn player_at(pixels: (i32, i32), state: Option<u32>) -> PlayerView {
        PlayerView {
            position: (pixels.0 << POSITION_SHIFT, pixels.1 << POSITION_SHIFT),
            profile: 0,
            facing: 0,
            state,
            contact: true,
            moving: false,
            hp: 100,
            hp_remainder: 0,
            stats: player_stats(),
        }
    }

    /// The sprite table of the tests: profile 0 has the tier 3 bytes (byte 0 of at least 7 and every word set),
    /// an 8 px box around the position for every facing, and four keyframes in each attack slot.
    fn test_sprites() -> ObjectSprites {
        ObjectSprites::from_profiles(
            vec![Some(ProfileTierWords {
                byte0: 10,
                word_64: 1,
                word_68: 1,
                word_6c: 1,
            })],
            vec![Some([[-8, -8, 8, 8]; 4])],
            vec![Some([Some(4), Some(4), Some(4)])],
        )
    }

    /// The behaviour library, the collision bitmap, the combat tables, the sprite table and the game RNG of one
    /// test field.
    struct TestField {
        library: BehaviourLibrary,
        collision: Vec<u8>,
        combat: CombatTables,
        sprites: ObjectSprites,
        rng: GameRng,
    }

    impl TestField {
        fn new(manifest: &[u8]) -> Self {
            Self {
                library: BehaviourLibrary::from_manifest(manifest).expect("loads"),
                // Free collision everywhere in the first 64 cells of each row.
                collision: vec![0xFF; 0x20 * 64],
                combat: CombatTables::from_json(include_bytes!(
                    "../../../assets/content/combat.json"
                ))
                .expect("combat.json loads"),
                sprites: test_sprites(),
                rng: GameRng::default(),
            }
        }

        /// Runs one field frame for `object` against `players`. The hits it delivers are applied to the
        /// players at once here (the field applies them one step later; its own test is the golden fixture).
        /// The sound effects the frame requested.
        fn frame(
            &mut self,
            object: &mut FieldObject,
            players: &mut [PlayerView],
            frame: u32,
        ) -> Vec<usize> {
            let mut walk_phase = 0_u8;
            let mut spawns = Vec::new();
            let mut sounds = Vec::new();
            let mut hurts = Vec::new();
            let mut world = ObjectWorld {
                collision: &mut self.collision,
                players: &mut *players,
                sprites: &self.sprites,
                combat: &self.combat,
                rng: &mut self.rng,
                frame,
                walk_phase: &mut walk_phase,
                spawns: &mut spawns,
                sounds: &mut sounds,
                hurts: &mut hurts,
            };
            object.step(&self.library, &mut world);
            if let Some(player) = players.first_mut() {
                for hurt in hurts {
                    apply_hurt(&mut player.hp, &mut player.hp_remainder, hurt.hit);
                }
            }
            sounds
        }
    }

    #[test]
    fn timer_on_the_animation_stamp_starts_the_walk_three_frames_after_the_step() {
        let mut field = TestField::new(STEP_THEN_WALK);
        let mut players = [player_at((200, 200), None)];
        let mut object = FieldObject::new(0, (32, 32), Some(1), None);

        field.frame(&mut object, &mut players, 100);
        assert_eq!(
            object.pixels(),
            (32, 32),
            "the step itself does not move the object"
        );
        assert_eq!(
            object.anim_state, ANIM_STEP_ARG,
            "the step plays animation 7"
        );
        assert_eq!(
            object.words.get(&TIMER_STAMP_OFFSET_C),
            Some(&100),
            "the exit stamps frame 100"
        );

        for frame in 101..=102 {
            field.frame(&mut object, &mut players, frame);
            assert_eq!(
                object.pixels(),
                (32, 32),
                "the gate is closed at frame {frame}"
            );
        }
        field.frame(&mut object, &mut players, 103);
        assert!(
            object.pixels().0 > 32,
            "the gate opens at frame 103 and the walk starts"
        );

        for frame in 104..=160 {
            field.frame(&mut object, &mut players, frame);
        }
        let (x, y) = object.pixels();
        assert_eq!(y, 32, "the walk is along the row");
        assert!(
            (72..=80).contains(&x),
            "the walk ends within 8 px of x = 80, at {x}"
        );
    }

    /// The HP the hit formula takes from a player for `object`'s contact at the field's current RNG state.
    fn formula_loss(field: &TestField, object: &FieldObject) -> u32 {
        let mut rng = field.rng;
        field
            .combat
            .damage_to_target(
                &object.stats,
                0,
                &player_stats(),
                ENEMY_CONTACT_HIT,
                &mut rng,
            )
            .hit
            >> 10
    }

    #[test]
    fn contact_costs_the_hit_formula_value_for_kinds_zero_and_two_in_contact() {
        let mut field = TestField::new(STEP_THEN_WALK);
        let mut object = FieldObject::new(0, (32, 32), Some(2), None);
        // Offence 1 keeps the loss small: the formula gives three HP here.
        object.stats = CombatStats {
            stat_0d: 0,
            stat_0e: 1,
            stat_0f: 0,
            stat_10: 0x80,
            stat_11: 0x80,
        };
        object.words.insert(0x1D0, 0);

        // The player's box [36, 52) x [32, 40) overlaps the object's [32, 48) x [32, 40).
        let expected = formula_loss(&field, &object);
        assert!(
            expected > 1,
            "the formula gives more than the old flat HP, got {expected}"
        );
        let mut players = [player_at((36, 32), None)];
        field.frame(&mut object, &mut players, 10);
        assert_eq!(
            u32::from(100 - players[0].hp),
            expected,
            "an accepted kind-0 contact costs the formula's HP"
        );

        let mut players = [player_at((36, 32), None)];
        object.words.insert(0x1D0, 1);
        field.frame(&mut object, &mut players, 11);
        assert_eq!(
            players[0].hp, 100,
            "kind 1 is an attack on objects, not on the player"
        );

        object.words.insert(0x1D0, 0);
        let mut players = [player_at((36, 32), None)];
        players[0].contact = false;
        field.frame(&mut object, &mut players, 12);
        assert_eq!(
            players[0].hp, 100,
            "no contact while the contact gate is clear"
        );

        let mut players = [player_at((200, 200), None)];
        field.frame(&mut object, &mut players, 13);
        assert_eq!(
            players[0].hp, 100,
            "no contact when the boxes do not overlap"
        );
    }

    #[test]
    fn the_enemy_contact_of_type_13_is_the_formula_value_and_it_is_large() {
        // Record 13 of `object_types` has offence (`+0x0E`) 0x2E (46) and no other offence (`player-damage.md`).
        let mut field = TestField::new(STEP_THEN_WALK);
        let mut object = FieldObject::new(0, (32, 32), Some(2), None);
        object.stats = CombatStats {
            stat_0d: 0,
            stat_0e: 0x2E,
            stat_0f: 0,
            stat_10: 0x80,
            stat_11: 0x80,
        };
        object.words.insert(0x1D0, 0);
        let expected = formula_loss(&field, &object);
        assert!(
            expected > 100,
            "offence 46 is far above the player's 100 HP, got {expected}"
        );
        let mut players = [player_at((36, 32), None)];
        field.frame(&mut object, &mut players, 10);
        assert_eq!(players[0].hp, 0, "the loss saturates at the player's HP");
    }

    #[test]
    fn a_zero_offence_contact_does_no_damage() {
        let mut field = TestField::new(STEP_THEN_WALK);
        let mut object = FieldObject::new(0, (32, 32), Some(2), None);
        object.words.insert(0x1D0, 0);
        let mut players = [player_at((36, 32), None)];
        field.frame(&mut object, &mut players, 10);
        assert_eq!(
            players[0].hp, 100,
            "the formula is zero when the offence is zero"
        );
    }

    #[test]
    fn player_state_gate_opens_only_in_the_talk_state_and_overlapping() {
        let mut field = TestField::new(TALK_GATE);
        // The owner's box is [32, 48) x [32, 40); grown by 8 px it is [24, 56) x [24, 48).
        let mut object = FieldObject::new(0, (32, 32), Some(3), None);
        let mut talking = [player_at((50, 32), Some(TALK_OBJECT))];
        field.frame(&mut object, &mut talking, 10);
        assert!(
            object.pixels().0 > 32,
            "the talking player overlaps the grown box, so the walk runs"
        );

        let mut object = FieldObject::new(0, (32, 32), Some(3), None);
        let mut standing = [player_at((50, 32), Some(IDLE_OBJECT))];
        field.frame(&mut object, &mut standing, 10);
        assert_eq!(
            object.pixels(),
            (32, 32),
            "the same overlap while standing keeps it closed"
        );

        let mut object = FieldObject::new(0, (32, 32), Some(3), None);
        // The player's box starts at x = 56, the grown box ends at 56: they only touch.
        let mut touching = [player_at((56, 32), Some(TALK_OBJECT))];
        field.frame(&mut object, &mut touching, 10);
        assert_eq!(
            object.pixels(),
            (32, 32),
            "a touching box does not open the gate"
        );

        let mut object = FieldObject::new(0, (32, 32), Some(3), None);
        let mut far = [player_at((200, 200), Some(TALK_OBJECT))];
        field.frame(&mut object, &mut far, 10);
        assert_eq!(
            object.pixels(),
            (32, 32),
            "a talking player far away does not open it"
        );
    }

    #[test]
    fn an_overlapping_player_is_the_target_before_a_talking_one() {
        let mut field = TestField::new(TALK_GATE);
        let mut object = FieldObject::new(0, (32, 32), Some(3), None);
        // The first player overlaps the object while standing; the second is talking but further away.
        let mut players = [
            player_at((50, 32), Some(IDLE_OBJECT)),
            player_at((120, 32), Some(TALK_OBJECT)),
        ];
        field.frame(&mut object, &mut players, 10);
        assert_eq!(
            object.pixels(),
            (32, 32),
            "the target is the overlapping player, and it is standing"
        );
    }

    #[test]
    fn with_no_overlap_the_nearest_player_is_the_target() {
        let players = [
            player_at((200, 200), Some(IDLE_OBJECT)),
            player_at((100, 32), Some(TALK_OBJECT)),
        ];
        assert_eq!(pick_target(&players, [32, 32, 48, 40]), Some(1));
        assert_eq!(pick_target(&[], [32, 32, 48, 40]), None);
    }

    /// A type 8 enemy at `pixels` running the hop controller, with no behaviour tree.
    fn hop_enemy_at(pixels: (i32, i32), velocity: (i32, i32)) -> FieldObject {
        let mut object = FieldObject::new(0, pixels, None, None);
        object.stats = CombatStats {
            stat_0d: 0,
            stat_0e: 1,
            stat_0f: 0,
            stat_10: 0x80,
            stat_11: 0x80,
        };
        object.hop = Some(EnemyHop::new(
            object.position.0,
            object.position.1,
            velocity.0 << POSITION_SHIFT,
            0,
        ));
        object
    }

    #[test]
    fn a_hop_enemy_hurts_an_overlapping_player_each_cycle_and_moves_along_its_velocity() {
        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        let mut object = hop_enemy_at((32, 32), (1, 0));
        let mut players = [player_at((32, 32), None)];
        for frame in 0..200 {
            field.frame(&mut object, &mut players, frame);
        }
        assert!(
            players[0].hp < 100,
            "the overlapping player takes the contact, HP {}",
            players[0].hp
        );
        assert!(object.pixels().0 > 32, "the enemy moved along its velocity");
    }

    /// An object that runs the tier node (`0x0802A288`) at `pixels`, with profile 0 (tier 3) and stats that hit.
    fn tier_enemy_at(pixels: (i32, i32)) -> FieldObject {
        let mut object = FieldObject::new(0, pixels, Some(1), None);
        object.stats = CombatStats {
            stat_0d: 0x40,
            stat_0e: 0x40,
            stat_0f: 0,
            stat_10: 0x80,
            stat_11: 0x80,
        };
        object
    }

    #[test]
    fn a_tier_node_object_attacks_a_player_in_contact_and_the_player_takes_damage() {
        let mut field = TestField::new(
            br#"{"object_sprites":{"components":[
                {"index":1,"tree":{"kind":"unknown","ctor":"0x0802a288","params":{}}}]}}"#,
        );
        let mut object = tier_enemy_at((32, 32));
        let mut players = [player_at((48, 32), None)];
        field.frame(&mut object, &mut players, 0);
        assert_eq!(object.facing, 3, "the player stands to the right");
        assert!(
            players[0].hp < 100,
            "the attack lands on the player in contact, HP {}",
            players[0].hp
        );
    }

    #[test]
    fn the_attack_animation_lasts_four_ticks_per_keyframe_and_returns_to_idle() {
        let mut field = TestField::new(
            br#"{"object_sprites":{"components":[
                {"index":1,"tree":{"kind":"unknown","ctor":"0x0802a288","params":{}}}]}}"#,
        );
        let mut object = tier_enemy_at((32, 32));
        let mut players = [player_at((48, 32), None)];
        field.frame(&mut object, &mut players, 0);
        assert!(
            (TIER_ANIM_BASE..TIER_ANIM_BASE + TIER_ANIM_COUNT).contains(&object.anim_state),
            "the attack plays, state {}",
            object.anim_state
        );
        let mut steps = 0_u32;
        while object.anim_state != 0 && steps < 100 {
            field.frame(&mut object, &mut players, 0);
            steps += 1;
        }
        assert_eq!(
            steps,
            4 * (1 << TIER_ATTACK_SHIFT),
            "four keyframes of four ticks, measured from the entry frame"
        );
    }

    #[test]
    fn an_attack_plays_the_hit_sound_then_the_swing_sound_of_its_state() {
        let mut field = TestField::new(
            br#"{"object_sprites":{"components":[
                {"index":1,"tree":{"kind":"unknown","ctor":"0x0802a288","params":{}}}]}}"#,
        );
        let mut object = tier_enemy_at((32, 32));
        let mut players = [player_at((48, 32), None)];
        let sounds = field.frame(&mut object, &mut players, 0);
        // Profile 0 is in neither fixed set: the hit plays entry 48 or 49, then the attack state's enter
        // plays entry 50 or 51.
        assert_eq!(sounds.len(), 2, "sounds {sounds:?}");
        assert!((48..50).contains(&sounds[0]), "the hit: {}", sounds[0]);
        assert!((50..52).contains(&sounds[1]), "the swing: {}", sounds[1]);
    }

    #[test]
    fn the_receiver_tests_the_players_sprite_box_not_its_footprint() {
        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        // Profile 0 boxes are 8 px around the position: the player at (64, 64) has the sprite box
        // [56, 56, 72, 72] and the footprint [64, 64, 80, 72].
        let mut object = tier_enemy_at((32, 32));
        let mut players = [player_at((64, 64), None)];
        let message = ContactBox {
            x0: 60,
            y0: 50,
            x1: 70,
            y1: 58,
        };
        let mut walk_phase = 0_u8;
        let mut spawns = Vec::new();
        let mut sounds = Vec::new();
        let mut hurts = Vec::new();
        let side = object.facing;
        let delivered = {
            let mut world = ObjectWorld {
                collision: &mut field.collision,
                players: &mut players,
                sprites: &field.sprites,
                combat: &field.combat,
                rng: &mut field.rng,
                frame: 0,
                walk_phase: &mut walk_phase,
                spawns: &mut spawns,
                sounds: &mut sounds,
                hurts: &mut hurts,
            };
            let mut context = Context::new(&mut object, &mut world);
            context.deliver_message(message, TIER_ATTACK_HIT, side)
        };
        assert!(
            delivered,
            "the message overlaps the sprite box, which the receiver tests"
        );
        assert_eq!(hurts.len(), 1, "the hit is queued for the player");
        assert_eq!(players[0].hp, 100, "the player takes it on the next step");
        assert_eq!(
            hurts[0].push,
            Some(side),
            "the hit carries the attacker's facing"
        );
    }

    #[test]
    fn a_tier_node_object_does_not_attack_a_player_out_of_reach() {
        let mut field = TestField::new(
            br#"{"object_sprites":{"components":[
                {"index":1,"tree":{"kind":"unknown","ctor":"0x0802a288","params":{}}}]}}"#,
        );
        let mut object = tier_enemy_at((32, 32));
        let mut players = [player_at((120, 120), None)];
        field.frame(&mut object, &mut players, 0);
        assert_eq!(players[0].hp, 100, "no contact, no attack");
    }

    #[test]
    fn a_hop_enemy_does_not_hurt_a_player_out_of_its_footprint() {
        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        let mut object = hop_enemy_at((32, 32), (0, 0));
        let mut players = [player_at((200, 200), None)];
        for frame in 0..200 {
            field.frame(&mut object, &mut players, frame);
        }
        assert_eq!(players[0].hp, 100, "no overlap, no contact");
    }

    #[test]
    fn a_hop_enemy_hops_away_from_a_player_it_does_not_touch() {
        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        let mut object = hop_enemy_at((48, 120), (0, 0));
        let mut players = [player_at((64, 120), None)];
        for frame in 0..300 {
            field.frame(&mut object, &mut players, frame);
        }
        assert!(
            object.pixels().0 < 48,
            "the hop moves left, away from the player at 64, to {}",
            object.pixels().0
        );
        assert_eq!(players[0].hp, 100, "no overlap, no contact");
    }

    #[test]
    fn a_defeated_hop_enemy_stops_moving_and_hurts_nobody() {
        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        let mut object = hop_enemy_at((32, 32), (1, 0));
        object.defeated = true;
        let mut players = [player_at((32, 32), None)];
        for frame in 0..200 {
            field.frame(&mut object, &mut players, frame);
        }
        assert_eq!(object.pixels(), (32, 32));
        assert_eq!(players[0].hp, 100);
    }

    #[test]
    fn a_grab_rush_host_spawns_lunge_at_frame_28_hits_player_and_finishes() {
        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        let Some(enemy) = EnemyState::spawn(10) else {
            panic!("spawn");
        };
        let mut object = FieldObject::new(0, (40, 80), None, Some((enemy, CombatStats::default())));
        object.stats = CombatStats {
            stat_0d: 0,
            stat_0e: 1,
            stat_0f: 0,
            stat_10: 0x80,
            stat_11: 0x80,
        };
        object.grab_rush = Some(GrabRushController::new());
        // Player 60 px to the right (within 80 px engagement range, facing Right -> launch offset [+48, -20]).
        let mut players = [player_at((100, 60), None)];

        let mut saw_spawn = false;
        let mut saw_finish = false;
        for frame in 0..80 {
            field.frame(&mut object, &mut players, frame);
            if let Some(ctrl) = object.grab_rush.as_ref() {
                if ctrl.attack().is_some() {
                    saw_spawn = true;
                }
                if saw_spawn && !ctrl.is_active() {
                    saw_finish = true;
                    break;
                }
            }
        }
        assert!(
            saw_spawn,
            "grab-rush host spawns 0x0804B380 attack at frame 0x1C"
        );
        assert!(
            saw_finish,
            "attack state finishes once lunge retracts and despawns"
        );
        assert!(
            players[0].hp < 100,
            "spawned grab-rush lunge delivers ENEMY_CONTACT_HIT (hp={})",
            players[0].hp
        );
    }

    #[test]
    fn a_defeated_grab_rush_host_never_spawns_or_hurts() {
        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        let mut object = FieldObject::new(0, (40, 80), None, None);
        object.grab_rush = Some(GrabRushController::new());
        object.defeated = true;
        let mut players = [player_at((90, 60), None)];
        for frame in 0..50 {
            field.frame(&mut object, &mut players, frame);
        }
        assert_eq!(players[0].hp, 100);
        assert!(
            object
                .grab_rush
                .as_ref()
                .is_some_and(|ctrl| !ctrl.is_active() && ctrl.attack().is_none())
        );
    }

    #[test]
    fn enemy_movement_faces_travel_direction_without_rapid_jitter() {
        assert_eq!(super::travel_facing(256, 0), 3); // Right
        assert_eq!(super::travel_facing(-256, 0), 2); // Left
        assert_eq!(super::travel_facing(0, -256), 1); // Up
        assert_eq!(super::travel_facing(0, 256), 0); // Down

        let mut field = TestField::new(br#"{"object_sprites":{"components":[]}}"#);
        let mut enemy = FieldObject::new(
            0,
            (80, 80),
            None,
            Some((
                buus_formats::combat::EnemyState::spawn(1000).expect("spawn"),
                CombatStats::default(),
            )),
        );
        enemy.facing = 2; // Facing Left initially
        // Trigger hit-flinch with rightward knockback
        enemy.apply_hit_flinch(640, 0);
        assert_eq!(enemy.hurt_frames, 12);
        let start_x = enemy.position.0;
        let mut players = [player_at((40, 80), None)];
        for frame in 0..6 {
            field.frame(&mut enemy, &mut players, frame);
        }
        assert!(
            enemy.position.0 > start_x,
            "enemy must knock back away from attacker during hit-flinch"
        );
        assert!(enemy.hurt_frames > 0, "enemy remains stunned during flinch");
    }
}
