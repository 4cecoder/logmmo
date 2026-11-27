use crate::input::{GameButton, GameInput};

const SINE_TABLE: [i32; 256] = [
    0, 1608, 3215, 4821, 6423, 8022, 9616, 11204, 12785, 14359, 15923, 17479, 19024, 20557, 22078,
    23586, 25079, 26557, 28020, 29465, 30893, 32302, 33692, 35061, 36409, 37736, 39039, 40319,
    41575, 42806, 44011, 45189, 46340, 47464, 48558, 49624, 50660, 51665, 52639, 53581, 54491,
    55368, 56212, 57022, 57797, 58538, 59243, 59913, 60547, 61144, 61705, 62228, 62714, 63162,
    63571, 63943, 64276, 64571, 64826, 65043, 65220, 65358, 65457, 65516, 65536, 65516, 65457,
    65358, 65220, 65043, 64826, 64571, 64276, 63943, 63571, 63162, 62714, 62228, 61705, 61144,
    60547, 59913, 59243, 58538, 57797, 57022, 56212, 55368, 54491, 53581, 52639, 51665, 50660,
    49624, 48558, 47464, 46340, 45189, 44011, 42806, 41575, 40319, 39039, 37736, 36409, 35061,
    33692, 32302, 30893, 29465, 28020, 26557, 25079, 23586, 22078, 20557, 19024, 17479, 15923,
    14359, 12785, 11204, 9616, 8022, 6423, 4821, 3215, 1608, 0, -1608, -3215, -4821, -6423, -8022,
    -9616, -11204, -12785, -14359, -15923, -17479, -19024, -20557, -22078, -23586, -25079, -26557,
    -28020, -29465, -30893, -32302, -33692, -35061, -36409, -37736, -39039, -40319, -41575, -42806,
    -44011, -45189, -46340, -47464, -48558, -49624, -50660, -51665, -52639, -53581, -54491, -55368,
    -56212, -57022, -57797, -58538, -59243, -59913, -60547, -61144, -61705, -62228, -62714, -63162,
    -63571, -63943, -64276, -64571, -64826, -65043, -65220, -65358, -65457, -65516, -65536, -65516,
    -65457, -65358, -65220, -65043, -64826, -64571, -64276, -63943, -63571, -63162, -62714, -62228,
    -61705, -61144, -60547, -59913, -59243, -58538, -57797, -57022, -56212, -55368, -54491, -53581,
    -52639, -51665, -50660, -49624, -48558, -47464, -46340, -45189, -44011, -42806, -41575, -40319,
    -39039, -37736, -36409, -35061, -33692, -32302, -30893, -29465, -28020, -26557, -25079, -23586,
    -22078, -20557, -19024, -17479, -15923, -14359, -12785, -11204, -9616, -8022, -6423, -4821,
    -3215, -1608,
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlayerMotionState {
    pub reverse: bool,
    pub speed: i32,
    pub turn_velocity: i32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlayerPosition {
    pub x: i32,
    pub y: i32,
    pub altitude: i32,
    pub heading: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MovementAnimation {
    pub animation_id: u8,
    pub direction_raw: u8,
}

pub fn update_player_motion(
    state: &mut PlayerMotionState,
    position: &mut PlayerPosition,
    input: &GameInput,
    map_width: u32,
    map_height: u32,
) -> MovementAnimation {
    let keys = input.gba_current_bits();
    if keys & GameButton::A.mask() != 0 {
        if position.altitude > 5_120 {
            position.altitude -= 1_024;
        }
    } else if keys & GameButton::B.mask() != 0 && position.altitude < 122_880 {
        position.altitude += 1_024;
    }

    let mut turn_input = 0;
    if keys & GameButton::Right.mask() != 0 {
        turn_input = 128;
    } else if keys & GameButton::Left.mask() != 0 {
        turn_input = -128;
    }

    if keys & GameButton::Up.mask() != 0 {
        state.speed = state.speed.wrapping_add(192);
    } else if keys & GameButton::Down.mask() != 0 {
        state.speed = state.speed.wrapping_sub(192);
    }
    state.speed = state.speed.wrapping_mul(15) / 16;

    if state.speed < 0 {
        state.reverse = true;
    } else if state.speed > 0 {
        state.reverse = false;
    }
    if state.reverse {
        turn_input = -turn_input;
    }

    let turn = state.turn_velocity.wrapping_add(turn_input);
    state.turn_velocity = turn.wrapping_sub(turn >> 3);
    if state.turn_velocity > 0 {
        state.turn_velocity -= 1;
    }

    position.heading = position.heading.wrapping_add(state.turn_velocity);
    let sine_index = ((position.heading >> 10) & 0xff) as usize;
    position.x = position
        .x
        .wrapping_add(SINE_TABLE[sine_index].wrapping_mul(state.speed) >> 18);
    let cosine_index = (sine_index + 64) & 0xff;
    position.y = position
        .y
        .wrapping_sub(SINE_TABLE[cosine_index].wrapping_mul(state.speed) >> 18);

    wrap_axis(&mut position.x, map_width);
    wrap_axis(&mut position.y, map_height);

    movement_animation(state)
}

fn movement_animation(state: &PlayerMotionState) -> MovementAnimation {
    if (-128..=128).contains(&state.turn_velocity) {
        MovementAnimation {
            animation_id: 15,
            direction_raw: u8::from(!state.reverse),
        }
    } else if state.turn_velocity < -128 {
        MovementAnimation {
            animation_id: 16,
            direction_raw: if state.reverse { 0 } else { 3 },
        }
    } else {
        MovementAnimation {
            animation_id: 16,
            direction_raw: if state.reverse { 2 } else { 1 },
        }
    }
}

fn wrap_axis(position: &mut i32, map_extent: u32) {
    let extent = (map_extent as i32).wrapping_shl(8);
    if *position >= 0 {
        if *position >> 8 >= map_extent as i32 {
            *position = position.wrapping_sub(extent);
        }
    } else {
        *position = position.wrapping_add(extent);
    }
}

#[cfg(test)]
mod tests {
    use super::{MovementAnimation, PlayerMotionState, PlayerPosition, update_player_motion};
    use crate::input::{GameButton, GameInput};

    #[test]
    fn coasts_with_fixed_point_friction_and_advances_forward() {
        let mut state = PlayerMotionState {
            speed: 160,
            ..PlayerMotionState::default()
        };
        let mut position = PlayerPosition {
            y: 10_000,
            ..PlayerPosition::default()
        };
        let animation =
            update_player_motion(&mut state, &mut position, &GameInput::default(), 256, 256);

        assert_eq!(state.speed, 150);
        assert_eq!(
            position,
            PlayerPosition {
                x: 0,
                y: 9_963,
                altitude: 0,
                heading: 0
            }
        );
        assert_eq!(
            animation,
            MovementAnimation {
                animation_id: 15,
                direction_raw: 1
            }
        );
    }

    #[test]
    fn applies_acceleration_and_friction_to_upward_motion() {
        let mut state = PlayerMotionState::default();
        let mut position = PlayerPosition {
            x: 36_864,
            y: 38_912,
            ..PlayerPosition::default()
        };
        let input = GameInput::from_current_bits(GameButton::Up.mask());

        for expected_y in [38_867, 38_780, 38_654] {
            update_player_motion(&mut state, &mut position, &input, 992, 416);
            assert_eq!(position.y, expected_y);
        }
    }
}
