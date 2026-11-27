use crate::collision_bitmap::rect_is_fully_set;
use crate::input::{GameButton, GameInput};
use crate::player_movement::PlayerPosition;

const ANIMATION_BY_MOTION_AND_CURRENT: [[u8; 4]; 9] = [
    [0, 1, 2, 3],
    [2, 2, 2, 2],
    [3, 3, 3, 3],
    [1, 1, 1, 1],
    [1, 1, 2, 2],
    [1, 1, 3, 3],
    [0, 0, 0, 0],
    [2, 2, 0, 0],
    [3, 3, 0, 0],
];

pub fn update_field_movement(
    controller_active: &mut bool,
    position: &mut PlayerPosition,
    current_animation: u8,
    input: &GameInput,
    step_raw: i32,
    hitbox: [u8; 2],
    collision_map: &[u8],
) -> u8 {
    let keys = input.gba_current_bits();
    let horizontal = if keys & GameButton::Left.mask() != 0 {
        1
    } else if keys & GameButton::Right.mask() != 0 {
        2
    } else {
        0
    };
    let vertical = if keys & GameButton::Up.mask() != 0 {
        3
    } else if keys & GameButton::Down.mask() != 0 {
        6
    } else {
        0
    };
    let motion = horizontal + vertical;
    if motion == 0 {
        *controller_active = false;
        return current_animation;
    }

    if !*controller_active {
        *controller_active = true;
        return current_animation;
    }
    let animation = ANIMATION_BY_MOTION_AND_CURRENT[motion][usize::from(current_animation.min(3))];

    if horizontal == 1 {
        move_with_collision(
            position,
            position.x.wrapping_sub(step_raw),
            position.y,
            2,
            hitbox,
            collision_map,
        );
    } else if horizontal == 2 {
        move_with_collision(
            position,
            position.x.wrapping_add(step_raw),
            position.y,
            2,
            hitbox,
            collision_map,
        );
    }
    if vertical == 3 {
        move_with_collision(
            position,
            position.x,
            position.y.wrapping_sub(step_raw),
            1,
            hitbox,
            collision_map,
        );
    } else if vertical == 6 {
        move_with_collision(
            position,
            position.x,
            position.y.wrapping_add(step_raw),
            1,
            hitbox,
            collision_map,
        );
    }
    animation
}

fn move_with_collision(
    position: &mut PlayerPosition,
    target_x: i32,
    target_y: i32,
    snap_axis: u8,
    hitbox: [u8; 2],
    collision_map: &[u8],
) {
    let target = PlayerPosition {
        x: target_x,
        y: target_y,
        ..*position
    };
    if can_place(target, hitbox, collision_map) {
        *position = target;
        return;
    }

    if snap_axis & 1 != 0 {
        let pixel_x = target.x >> 8;
        if near_tile_edge(pixel_x) {
            let snapped_x = ((pixel_x + 4) >> 3) << 3;
            let snapped = PlayerPosition {
                x: snapped_x << 8,
                ..target
            };
            if can_place(snapped, hitbox, collision_map) {
                *position = snapped;
            }
        }
    }
    if snap_axis & 2 != 0 {
        let pixel_y = target.y >> 8;
        if near_tile_edge(pixel_y) {
            let snapped_y = ((pixel_y + 4) >> 3) << 3;
            let snapped = PlayerPosition {
                y: snapped_y << 8,
                ..target
            };
            if can_place(snapped, hitbox, collision_map) {
                *position = snapped;
            }
        }
    }
}

fn near_tile_edge(pixel: i32) -> bool {
    matches!(pixel & 7, 0 | 1 | 6 | 7)
}

/// True when the player box at `position` lies on walkable pixels only (the walk's wall test).
pub fn can_place(position: PlayerPosition, hitbox: [u8; 2], collision_map: &[u8]) -> bool {
    let x = position.x >> 8;
    let y = position.y >> 8;
    rect_is_fully_set(
        [x, y, x + i32::from(hitbox[0]), y + i32::from(hitbox[1])],
        collision_map,
    )
}

#[cfg(test)]
mod tests {
    use super::update_field_movement;
    use crate::input::{GameButton, GameInput};
    use crate::player_movement::PlayerPosition;

    fn open_collision_map() -> Vec<u8> {
        vec![0xff; 0x2000]
    }

    #[test]
    fn first_directional_frame_activates_walk_controller_without_moving() {
        let mut active = false;
        let mut position = PlayerPosition {
            x: 36_864,
            y: 38_912,
            ..PlayerPosition::default()
        };
        let animation = update_field_movement(
            &mut active,
            &mut position,
            2,
            &GameInput::from_current_bits(GameButton::Up.mask()),
            352,
            [16, 8],
            &open_collision_map(),
        );

        assert!(active);
        assert_eq!(animation, 2);
        assert_eq!(position.y, 38_912);
    }

    #[test]
    fn a_press_after_a_neutral_frame_loses_its_first_frame_again() {
        let mut active = true;
        let mut position = PlayerPosition {
            x: 36_864,
            y: 38_912,
            ..PlayerPosition::default()
        };
        let collision_map = open_collision_map();
        for buttons in [GameButton::Up.mask(), 0, GameButton::Up.mask()] {
            update_field_movement(
                &mut active,
                &mut position,
                1,
                &GameInput::from_current_bits(buttons),
                352,
                [16, 8],
                &collision_map,
            );
        }

        assert!(active);
        assert_eq!(position.y, 38_912 - 352, "only the first press moves");
    }

    #[test]
    fn repeated_up_frames_move_by_the_captured_fixed_point_step() {
        let mut active = true;
        let mut position = PlayerPosition {
            x: 36_864,
            y: 38_912,
            ..PlayerPosition::default()
        };
        let animation = update_field_movement(
            &mut active,
            &mut position,
            1,
            &GameInput::from_current_bits(GameButton::Up.mask()),
            352,
            [16, 8],
            &open_collision_map(),
        );

        assert_eq!(animation, 1);
        assert_eq!(
            position,
            PlayerPosition {
                x: 36_864,
                y: 38_560,
                altitude: 0,
                heading: 0
            }
        );
    }

    #[test]
    fn directional_steps_are_rejected_when_the_actor_box_hits_an_unset_cell() {
        let mut active = true;
        let mut position = PlayerPosition {
            x: 36_864,
            y: 38_912,
            ..PlayerPosition::default()
        };
        let mut collision_map = open_collision_map();
        // Cell x=18 sits in word 0 of row 18 (x >> 5 == 0), so its byte offset is row * 0x20.
        let blocked_cell = 18 * 0x20;
        collision_map[blocked_cell..blocked_cell + 4].fill(0);

        update_field_movement(
            &mut active,
            &mut position,
            1,
            &GameInput::from_current_bits(GameButton::Up.mask()),
            352,
            [16, 8],
            &collision_map,
        );

        assert_eq!(position.y, 38_912);
    }

    #[test]
    fn maps_cardinal_and_diagonal_input_to_the_rom_animation_table() {
        let mut active = true;
        let mut position = PlayerPosition::default();
        let collision_map = open_collision_map();
        for (buttons, current, expected) in [
            (GameButton::Up.mask(), 2, 1),
            (GameButton::Right.mask(), 2, 3),
            (GameButton::Left.mask(), 2, 2),
            (GameButton::Down.mask(), 2, 0),
            (GameButton::Up.mask() | GameButton::Right.mask(), 2, 3),
        ] {
            assert_eq!(
                update_field_movement(
                    &mut active,
                    &mut position,
                    current,
                    &GameInput::from_current_bits(buttons),
                    0,
                    [16, 8],
                    &collision_map,
                ),
                expected
            );
        }
    }
}
