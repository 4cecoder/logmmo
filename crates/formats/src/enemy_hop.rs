//! Type 8 field enemy: the hop-and-contact controller of class `0x0804A2E8` (update `0x0801C80A`).
//!
//! Pure per-frame logic from the disassembly (`docs/re/enemy-census.md`, "Type 8 class"). The
//! class object keeps a state byte at `+0x54`:
//!
//! - **Hop** (state 0): position `x += dx`, `y += dy`, `dy += GRAVITY` each frame. A separate arc
//!   `arc_y` (`+0x4C`) with velocity `arc_v` (`+0x50`) steps `arc_v -= GRAVITY`, `arc_y += arc_v`.
//!   When `arc_y` drops below [`GROUND_LINE`] the enemy lands: state 1 with a [`PAUSE_FRAMES`] timer.
//! - **Pause** (state 1): the timer counts down. When it expires the update sends a contact through
//!   `FUN_08011C0C` with `ENEMY_CONTACT_HIT` (confirmed) if the enemy has a target, then aims at the
//!   target (`0x0801C750`, not decoded).
//!
//! Confirmed: the constants, the state layout and the broadcast of the contact. Inferred: what
//! re-arms the hop after the pause (this port restarts the arc from [`START_HEIGHT`] with zero
//! velocity, and keeps `dx`/`dy`); the initial velocity (passed in by the caller, the ctor's values
//! are not decoded); and the meaning of the units (the ROM compares `arc_y` with `0xF4` directly).
//! The caller supplies the target test and applies the hit (see `crates/game`).
//!
//! Movement (emulator, **confirmed** for the sampled hops, **inferred** as a rule): an unhit type 8
//! enemy at x 48 with the player at x 64 hopped left, away from the player, at [`HOP_STEP_X`] per
//! frame, and a hop with the player to its left went right, also away (three hops in two runs).
//! [`flee_step`] is that rule. It is not a homing move; the ROM's aim routine `0x0801C750` is a
//! contact-box query, not a steering step.

/// Per-frame gravity added to `dy` and subtracted from `arc_v` (`0x20`, confirmed).
pub const GRAVITY: i32 = 0x20;
/// The arc's landing line (`0xF4`, confirmed compare in the update).
pub const GROUND_LINE: i32 = 0xF4;
/// Frames the enemy waits on the ground after a landing (`30`, confirmed timer reload).
pub const PAUSE_FRAMES: i32 = 30;
/// Arc height the hop restarts from after the pause (inferred).
pub const START_HEIGHT: i32 = 0x180;
/// The object type that runs this class: type 8 (census, `docs/re/object-types.md` section 8).
pub const HOP_ENEMY_TYPE: u16 = 8;
/// Horizontal speed of a hop in 8.8 units per frame (`0x99`, measured on the enemy's position word
/// `+0x1A0` in the emulator, **confirmed** for the sampled frames).
pub const HOP_STEP_X: i32 = 0x99;

/// The horizontal velocity for the next hop: [`HOP_STEP_X`] away from the player's x (both in 8.8
/// units). An enemy level with the player, or left of it, moves right, so the result is never 0.
/// **Inferred** from the emulator runs (see the module notes).
pub fn flee_step(enemy_x: i32, player_x: i32) -> i32 {
    if enemy_x < player_x {
        -HOP_STEP_X
    } else {
        HOP_STEP_X
    }
}

/// The phase of the enemy's cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Airborne: position and arc integrate.
    Hop,
    /// On the ground: the timer counts down to the contact.
    Pause,
}

/// What one frame produced for the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemyEvent {
    /// Nothing happened this frame.
    Idle,
    /// The pause ended with a target: send the contact (`ENEMY_CONTACT_HIT`) to the target.
    Contact,
}

/// The hop controller. Positions are in the field's 8.8 units (`x << 8`), as the class object stores them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnemyHop {
    x: i32,
    y: i32,
    dx: i32,
    dy: i32,
    arc_y: i32,
    arc_v: i32,
    phase: Phase,
    timer: i32,
}

impl EnemyHop {
    /// An enemy at `(x, y)` (8.8 units) that starts airborne with horizontal velocity `(dx, dy)`.
    pub fn new(x: i32, y: i32, dx: i32, dy: i32) -> Self {
        Self {
            x,
            y,
            dx,
            dy,
            arc_y: START_HEIGHT,
            arc_v: 0,
            phase: Phase::Hop,
            timer: 0,
        }
    }

    /// The current position (8.8 units).
    pub fn position(&self) -> (i32, i32) {
        (self.x, self.y)
    }

    /// The current phase.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The pause timer (meaningful in [`Phase::Pause`]).
    pub fn timer(&self) -> i32 {
        self.timer
    }

    /// Sets the horizontal velocity the next hop uses. It takes effect at the next launch, so the
    /// caller sets it while the enemy is on the ground.
    pub fn set_dx(&mut self, dx: i32) {
        self.dx = dx;
    }

    /// Advances one frame. `has_target` is true when a target is set (the class's `+0x1C` pointer).
    pub fn step(&mut self, has_target: bool) -> EnemyEvent {
        match self.phase {
            Phase::Hop => {
                self.x += self.dx;
                self.y += self.dy;
                self.dy += GRAVITY;
                self.arc_v -= GRAVITY;
                self.arc_y += self.arc_v;
                if self.arc_y < GROUND_LINE {
                    self.phase = Phase::Pause;
                    self.timer = PAUSE_FRAMES;
                }
                EnemyEvent::Idle
            }
            Phase::Pause => {
                self.timer -= 1;
                if self.timer >= 0 {
                    return EnemyEvent::Idle;
                }
                let event = if has_target {
                    EnemyEvent::Contact
                } else {
                    EnemyEvent::Idle
                };
                self.phase = Phase::Hop;
                self.arc_y = START_HEIGHT;
                self.arc_v = 0;
                self.dy = 0;
                event
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hop_lands_before_the_pause_and_gravity_steps_the_arc() {
        let mut enemy = EnemyHop::new(0, 0, 0, 0);
        assert_eq!(enemy.phase(), Phase::Hop);
        let mut frames = 0;
        while enemy.phase() == Phase::Hop {
            enemy.step(false);
            frames += 1;
            assert!(frames < 100, "the hop must land");
        }
        assert_eq!(enemy.timer(), PAUSE_FRAMES);
        assert!(frames > 1, "the arc takes several frames to fall");
    }

    #[test]
    fn the_position_integrates_the_velocity_and_gravity_while_airborne() {
        let mut enemy = EnemyHop::new(0x100, 0x200, 3, 0);
        enemy.step(false);
        assert_eq!(enemy.position(), (0x100 + 3, 0x200));
        enemy.step(false);
        assert_eq!(enemy.position(), (0x100 + 6, 0x200 + GRAVITY));
    }

    #[test]
    fn the_hop_flees_from_the_player_along_x() {
        assert_eq!(
            flee_step(100, 200),
            -HOP_STEP_X,
            "player to the right: move left"
        );
        assert_eq!(
            flee_step(300, 200),
            HOP_STEP_X,
            "player to the left: move right"
        );
        assert_eq!(
            flee_step(200, 200),
            HOP_STEP_X,
            "level with the player: never zero"
        );
    }

    #[test]
    fn a_new_launch_uses_the_velocity_set_on_the_ground() {
        let mut enemy = EnemyHop::new(0x1000, 0, 0, 0);
        while enemy.phase() == Phase::Hop {
            enemy.step(false);
        }
        enemy.set_dx(-HOP_STEP_X);
        let (x_before, _) = enemy.position();
        while enemy.phase() == Phase::Pause {
            enemy.step(false);
        }
        enemy.step(false);
        assert_eq!(enemy.position().0, x_before - HOP_STEP_X);
    }

    #[test]
    fn the_pause_sends_one_contact_when_a_target_is_set() {
        let mut enemy = EnemyHop::new(0, 0, 0, 0);
        while enemy.phase() == Phase::Hop {
            enemy.step(true);
        }
        let mut contacts = 0;
        for _ in 0..PAUSE_FRAMES + 2 {
            if enemy.step(true) == EnemyEvent::Contact {
                contacts += 1;
            }
        }
        assert_eq!(contacts, 1, "one contact per pause, not one per frame");
        assert_eq!(
            enemy.phase(),
            Phase::Hop,
            "the hop restarts after the pause"
        );
    }

    #[test]
    fn the_pause_sends_no_contact_without_a_target() {
        let mut enemy = EnemyHop::new(0, 0, 0, 0);
        while enemy.phase() == Phase::Hop {
            enemy.step(false);
        }
        for _ in 0..PAUSE_FRAMES + 2 {
            assert_eq!(enemy.step(false), EnemyEvent::Idle);
        }
    }

    #[test]
    fn a_full_cycle_repeats_with_the_pause_length() {
        let mut enemy = EnemyHop::new(0, 0, 0, 0);
        let mut contact_frames = Vec::new();
        for frame in 0..600 {
            if enemy.step(true) == EnemyEvent::Contact {
                contact_frames.push(frame);
            }
        }
        assert!(contact_frames.len() >= 3, "several cycles in 600 frames");
        for pair in contact_frames.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(
                gap > PAUSE_FRAMES,
                "a hop lies between two contacts ({gap})"
            );
        }
    }
}
