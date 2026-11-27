//! Wandering script triggers: parameter objects that walk inside a roam box (the wander node of
//! `FUN_0800A2A8`, its step check `FUN_0800A4F0`, and the footprint move of `FUN_0800A5A8`).
//!
//! The node's parameters come from the trigger's record R, whose caller is not found yet. The values in
//! [`parameters`] are measured from the emulator (docs/re/story-harness.md, "Moving triggers") and are
//! **inferred**. Positions are 24.8 units, as in `FieldObject`.

use buus_formats::area_spawns::CONSTRUCTED_FOOTPRINT;
use buus_formats::collision_bitmap::{rect_is_fully_set, write_rect};
use buus_formats::field_view::MapKey;
use buus_formats::rng::GameRng;

use crate::field_objects::FieldObject;

const POSITION_SHIFT: i32 = 8;
const DIRECTIONS: u32 = 5;
/// `rand(5)` picks one of these four; 4 stays.
const STAY: u32 = 4;

/// The parameters of one wandering trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WanderParameters {
    /// Roam box `[x0, y0, x1, y1]` in pixels: the footprint must stay inside it.
    pub roam: [i32; 4],
    /// Idle gate threshold (0 to 65536): the chance per idle frame that a move starts.
    pub threshold: u32,
    /// Speed in 1/256 px per frame.
    pub speed: i32,
    /// Frames a move lasts.
    pub duration: u32,
}

/// The measured wander parameters of the triggers that move (**inferred**, from the watch of
/// (1, 4) over 3000 frames: about one pixel every four frames, a move every 20 to 40 idle frames). The
/// trigger at (112, 240) in (1, 3) never moves in 3000 frames (threshold 0), so it has no entry.
pub fn parameters(key: MapKey, index: usize) -> Option<WanderParameters> {
    if (key.group, key.area_id) != (1, 4) {
        return None;
    }
    let roam = match index {
        0 => [64, 376, 80, 416],
        1 => [112, 376, 144, 408],
        2 => [168, 392, 208, 424],
        _ => return None,
    };
    Some(WanderParameters {
        roam,
        threshold: 2048,
        speed: 64,
        duration: 16,
    })
}

/// A wander node: the parameters and the move in progress.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wander {
    pub parameters: WanderParameters,
    /// Frames left in the move (0 when idle).
    pub timer: u32,
    /// Velocity of the move in 1/256 px per frame.
    pub velocity: (i32, i32),
}

impl Wander {
    pub fn new(parameters: WanderParameters) -> Self {
        Self {
            parameters,
            timer: 0,
            velocity: (0, 0),
        }
    }
}

/// The footprint rect of a position (the 16 by 8 box from its pixel top-left).
fn rect_at(position: (i32, i32)) -> [i32; 4] {
    let x = position.0 >> POSITION_SHIFT;
    let y = position.1 >> POSITION_SHIFT;
    [
        x,
        y,
        x + CONSTRUCTED_FOOTPRINT[0],
        y + CONSTRUCTED_FOOTPRINT[1],
    ]
}

fn inside(rect: [i32; 4], roam: [i32; 4]) -> bool {
    rect[0] >= roam[0] && rect[1] >= roam[1] && rect[2] <= roam[2] && rect[3] <= roam[3]
}

/// Moves `object` to `target` (24.8) when the target's footprint is inside the roam box and walkable.
/// The move is the footprint protocol of `FUN_0800A5A8`: the old rect is set, then the new rect is
/// cleared. Returns false (and leaves the bitmap as it was) when the target is blocked.
fn move_to(
    object: &mut FieldObject,
    wander: &Wander,
    target: (i32, i32),
    collision: &mut [u8],
) -> bool {
    let candidate = rect_at(target);
    let old = object.footprint;
    if let Some(old) = old {
        write_rect(old, collision, true);
    }
    let allowed =
        inside(candidate, wander.parameters.roam) && rect_is_fully_set(candidate, collision);
    if !allowed {
        if let Some(old) = old {
            write_rect(old, collision, false);
        }
        return false;
    }
    write_rect(candidate, collision, false);
    object.footprint = Some(candidate);
    object.position = target;
    true
}

/// One frame of a wandering object. Idle: the gate, then a direction (`rand(5)`), then the move starts
/// when its first step is allowed. Moving: one step per frame, stopped when a step is blocked, and
/// snapped to the whole pixel when the duration ends (`FUN_0800A2A8`).
pub fn step(
    object: &mut FieldObject,
    wander: &mut Wander,
    collision: &mut [u8],
    rng: &mut GameRng,
) {
    if wander.timer == 0 {
        let parameters = wander.parameters;
        if parameters.threshold == 0 || !rng.below(parameters.threshold) {
            return;
        }
        let direction = match rng.next_range(DIRECTIONS) {
            0 => (0, 1),
            1 => (0, -1),
            2 => (-1, 0),
            3 => (1, 0),
            STAY.. => return,
        };
        wander.velocity = (
            direction.0 * parameters.speed,
            direction.1 * parameters.speed,
        );
        let target = (
            object.position.0 + wander.velocity.0,
            object.position.1 + wander.velocity.1,
        );
        if !move_to(object, wander, target, collision) {
            return;
        }
        wander.timer = parameters.duration;
        return;
    }
    let target = (
        object.position.0 + wander.velocity.0,
        object.position.1 + wander.velocity.1,
    );
    if !move_to(object, wander, target, collision) {
        wander.timer = 0;
        return;
    }
    wander.timer -= 1;
    if wander.timer == 0 {
        // The snap to the whole pixel (the original stores the target cell `<< 8`).
        let snapped = (
            (object.position.0 + 0x80) & !0xff,
            (object.position.1 + 0x80) & !0xff,
        );
        if snapped != object.position {
            move_to(object, wander, snapped, collision);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buus_formats::collision_bitmap::write_rect;

    const BITMAP_BYTES: usize = 0x2000;

    fn open_bitmap() -> Vec<u8> {
        vec![0xFF; BITMAP_BYTES]
    }

    fn cleared_cells(bitmap: &[u8]) -> usize {
        bitmap.iter().map(|byte| byte.count_zeros() as usize).sum()
    }

    fn trigger(parameters: WanderParameters, pixels: (i32, i32), bitmap: &mut [u8]) -> FieldObject {
        let mut object = FieldObject::new(0, pixels, None, None);
        let rect = rect_at(object.position);
        write_rect(rect, bitmap, false);
        object.footprint = Some(rect);
        object.wander = Some(Wander::new(parameters));
        object
    }

    fn parameters(threshold: u32) -> WanderParameters {
        WanderParameters {
            roam: [64, 376, 80, 416],
            threshold,
            speed: 64,
            duration: 16,
        }
    }

    #[test]
    fn the_footprint_stays_in_the_roam_box_and_is_the_only_cleared_area() {
        let mut bitmap = open_bitmap();
        let mut object = trigger(parameters(65_536), (64, 384), &mut bitmap);
        let mut wander = object.wander.take().expect("wander");
        let mut rng = GameRng::from_state(0x1234_5678, 0x9abc_def0);
        let mut moved = false;
        for _ in 0..2_000 {
            step(&mut object, &mut wander, &mut bitmap, &mut rng);
            object.wander = Some(wander);
            let rect = object.footprint.expect("footprint");
            assert!(inside(rect, wander.parameters.roam), "{rect:?}");
            assert!(!rect_is_fully_set(rect, &bitmap));
            moved |= rect != rect_at((64 << 8, 384 << 8));
            wander = object.wander.take().expect("wander");
        }
        assert!(moved, "the trigger should move with a threshold of 65536");
        // Exactly the footprint's cells are cleared: 2 cells by 1 or 2 rows.
        let rect = object.footprint.expect("footprint");
        let rows = ((rect[3] + 7) >> 3) - (rect[1] >> 3);
        let columns = ((rect[2] + 7) >> 3) - (rect[0] >> 3);
        assert_eq!(
            cleared_cells(&bitmap),
            usize::try_from(rows * columns).unwrap_or(0)
        );
    }

    #[test]
    fn a_threshold_of_zero_never_moves() {
        let mut bitmap = open_bitmap();
        let mut object = trigger(parameters(0), (64, 384), &mut bitmap);
        let mut wander = object.wander.take().expect("wander");
        let mut rng = GameRng::from_state(1, 2);
        for _ in 0..500 {
            step(&mut object, &mut wander, &mut bitmap, &mut rng);
        }
        assert_eq!(object.position, (64 << 8, 384 << 8));
    }

    #[test]
    fn a_blocked_step_does_not_move_the_trigger() {
        let mut bitmap = open_bitmap();
        // A wall of cleared cells just to the right of the trigger, so every step right is blocked.
        write_rect([80, 376, 96, 416], &mut bitmap, false);
        let mut object = trigger(parameters(65_536), (64, 384), &mut bitmap);
        let before = object.footprint;
        let mut wander = Wander {
            timer: 0,
            velocity: (64, 0),
            ..Wander::new(parameters(0))
        };
        // A one-pixel step right: the candidate's cells are cleared, so the move is refused.
        let target = (object.position.0 + 256, object.position.1);
        assert!(!move_to(&mut object, &wander, target, &mut bitmap));
        assert_eq!(object.footprint, before);
        wander.timer = 4;
        step(
            &mut object,
            &mut wander,
            &mut bitmap,
            &mut GameRng::from_state(3, 4),
        );
        assert_eq!(object.footprint, before);
    }
}
