//! Keyboard and gamepad input mapped to GBA button bits, as a Bevy resource wrapping
//! `buus_formats::input`.

use bevy::input::mouse::MouseWheel;
use bevy::prelude::{
    ButtonInput, Deref, DerefMut, Gamepad, GamepadAxis, GamepadButton, KeyCode, MessageReader,
    MouseButton, Query, Res, ResMut, Resource,
};

use crate::input::{GameButton, GameInput};

/// Left-stick deflection past which the stick counts as a direction press. Smaller deflections
/// are dead zone, so a resting stick with drift does not walk the player.
pub const STICK_THRESHOLD: f32 = 0.5;

/// The player's button state for the current frame.
#[derive(Clone, Copy, Debug, Default, Deref, DerefMut, Resource)]
pub struct PlayerInput(pub GameInput);

pub fn poll_game_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut wheel: MessageReader<MouseWheel>,
    screen: Option<Res<crate::screen::Screen>>,
    qa: Option<Res<crate::qa_control::QaInputOverride>>,
    pads: Query<&Gamepad>,
    mut input: ResMut<PlayerInput>,
) {
    let mut bits = current_button_bits(&keys);
    let on_field = screen
        .as_deref()
        .is_some_and(|s| *s == crate::screen::Screen::Field);
    let on_pause = screen
        .as_deref()
        .is_some_and(|s| *s == crate::screen::Screen::Pause);
    let on_menu_like = screen.is_some_and(|s| {
        matches!(
            *s,
            crate::screen::Screen::Menus
                | crate::screen::Screen::SaveSelect
                | crate::screen::Screen::Cutscene
                | crate::screen::Screen::Pause
        )
    });
    // Modern PC Action-RPG bindings on Field:
    // WASD movement, Shift = Sprint (R), Q/Tab/Scroll = Cycle Technique (L),
    // J/Space/LMB = Attack/Interact (A), K/RMB = Ki Technique (B), M = Map (Select), Esc = Pause (Start).
    if on_field {
        // Clear legacy KeyA/KeyS L/R bits on Field so WASD controls movement cleanly.
        bits &= !(GameButton::L.mask() | GameButton::R.mask());
        if keys.pressed(KeyCode::KeyW) {
            bits |= GameButton::Up.mask();
        }
        if keys.pressed(KeyCode::KeyS) {
            bits |= GameButton::Down.mask();
        }
        if keys.pressed(KeyCode::KeyA) {
            bits |= GameButton::Left.mask();
        }
        if keys.pressed(KeyCode::KeyD) {
            bits |= GameButton::Right.mask();
        }
        if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) || keys.pressed(KeyCode::KeyE) {
            bits |= GameButton::R.mask();
            bits &= !GameButton::Select.mask();
        }
        if keys.pressed(KeyCode::KeyQ) || keys.pressed(KeyCode::Tab) {
            bits |= GameButton::L.mask();
        }
        if keys.pressed(KeyCode::KeyJ) {
            bits |= GameButton::A.mask();
        }
        if keys.pressed(KeyCode::KeyK) {
            bits |= GameButton::B.mask();
        }
        if keys.pressed(KeyCode::KeyM) {
            bits |= GameButton::Select.mask();
        }
        if keys.pressed(KeyCode::Escape) {
            bits |= GameButton::Start.mask();
        }
    }
    // On PC menus / save select / cutscenes, Enter and Space confirm (A), and Escape cancels (B).
    if on_menu_like && keys.pressed(KeyCode::Enter) {
        bits |= GameButton::A.mask();
    }
    if keys.pressed(KeyCode::Space) {
        bits |= GameButton::A.mask();
    }
    if on_menu_like && (keys.pressed(KeyCode::Escape) || keys.pressed(KeyCode::Backspace)) {
        bits |= GameButton::B.mask();
    }
    // Mouse support: Left-click = A (confirm / attack) except on Pause where left-click performs
    // direct UI hit-testing (`handle_pause_tap`), Right-click = B (cancel / technique),
    // scroll wheel = Cycle Technique (L) on Field or Up/Down in menus.
    if !on_pause && mouse.pressed(MouseButton::Left) {
        bits |= GameButton::A.mask();
    }
    if mouse.pressed(MouseButton::Right) {
        bits |= GameButton::B.mask();
    }
    for ev in wheel.read() {
        if on_field {
            if ev.y.abs() > 0.0 {
                bits |= GameButton::L.mask();
            }
        } else if ev.y > 0.0 {
            bits |= GameButton::Up.mask();
        } else if ev.y < 0.0 {
            bits |= GameButton::Down.mask();
        }
    }
    for pad in &pads {
        bits |= gamepad_bits(pad);
    }
    if let Some(qa) = qa {
        bits |= qa.bits;
    }
    input.advance(bits);
}

fn current_button_bits(keys: &ButtonInput<KeyCode>) -> u16 {
    let mut bits = 0;
    for (button, pressed) in [
        (GameButton::A, keys.pressed(KeyCode::KeyX)),
        (GameButton::B, keys.pressed(KeyCode::KeyZ)),
        (
            GameButton::Select,
            keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        ),
        (GameButton::Start, keys.pressed(KeyCode::Enter)),
        (GameButton::Right, keys.pressed(KeyCode::ArrowRight)),
        (GameButton::Left, keys.pressed(KeyCode::ArrowLeft)),
        (GameButton::Up, keys.pressed(KeyCode::ArrowUp)),
        (GameButton::Down, keys.pressed(KeyCode::ArrowDown)),
        (
            GameButton::R,
            keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::KeyE),
        ),
        (
            GameButton::L,
            keys.pressed(KeyCode::KeyA)
                || keys.pressed(KeyCode::KeyQ)
                || keys.pressed(KeyCode::Tab),
        ),
    ] {
        if pressed {
            bits |= button.mask();
        }
    }
    bits
}

fn gamepad_bits(pad: &Gamepad) -> u16 {
    let stick_x = pad.get(GamepadAxis::LeftStickX).unwrap_or(0.0);
    let stick_y = pad.get(GamepadAxis::LeftStickY).unwrap_or(0.0);
    button_bits(|button| pad.pressed(button), stick_x, stick_y)
}

/// Maps one gamepad to GBA buttons: South is A, East is B, the shoulders are L and R, and the
/// left stick or the D-pad gives the directions. `pressed` is injected so the mapping can be
/// tested without hardware.
fn button_bits(pressed: impl Fn(GamepadButton) -> bool, stick_x: f32, stick_y: f32) -> u16 {
    let mut bits = 0;
    for (button, down) in [
        (GameButton::A, pressed(GamepadButton::South)),
        (GameButton::B, pressed(GamepadButton::East)),
        (GameButton::Select, pressed(GamepadButton::Select)),
        (GameButton::Start, pressed(GamepadButton::Start)),
        (
            GameButton::Right,
            pressed(GamepadButton::DPadRight) || stick_x > STICK_THRESHOLD,
        ),
        (
            GameButton::Left,
            pressed(GamepadButton::DPadLeft) || stick_x < -STICK_THRESHOLD,
        ),
        (
            GameButton::Up,
            pressed(GamepadButton::DPadUp) || stick_y > STICK_THRESHOLD,
        ),
        (
            GameButton::Down,
            pressed(GamepadButton::DPadDown) || stick_y < -STICK_THRESHOLD,
        ),
        (GameButton::R, pressed(GamepadButton::RightTrigger)),
        (GameButton::L, pressed(GamepadButton::LeftTrigger)),
    ] {
        if down {
            bits |= button.mask();
        }
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::{button_bits, current_button_bits};
    use crate::input::GameButton;
    use bevy::prelude::{ButtonInput, GamepadButton, KeyCode};

    #[test]
    fn arrow_keys_map_to_the_recovered_gba_direction_bits() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::ArrowUp);
        keys.press(KeyCode::ArrowLeft);

        let bits = current_button_bits(&keys);

        assert_ne!(bits & GameButton::Up.mask(), 0);
        assert_ne!(bits & GameButton::Left.mask(), 0);
        assert_eq!(bits & GameButton::Right.mask(), 0);
        assert_eq!(bits & GameButton::Down.mask(), 0);
    }

    #[test]
    fn south_is_a_east_is_b_and_the_d_pad_is_a_direction() {
        let held = |button: GamepadButton| {
            matches!(button, GamepadButton::South | GamepadButton::DPadLeft)
        };

        let bits = button_bits(held, 0.0, 0.0);

        assert_ne!(bits & GameButton::A.mask(), 0);
        assert_ne!(bits & GameButton::Left.mask(), 0);
        assert_eq!(bits & GameButton::B.mask(), 0);
        assert_eq!(bits & GameButton::Right.mask(), 0);
    }

    #[test]
    fn shoulders_map_to_l_and_r() {
        let bits = button_bits(
            |button| {
                matches!(
                    button,
                    GamepadButton::LeftTrigger | GamepadButton::RightTrigger
                )
            },
            0.0,
            0.0,
        );

        assert_ne!(bits & GameButton::L.mask(), 0);
        assert_ne!(bits & GameButton::R.mask(), 0);
    }

    #[test]
    fn a_stick_inside_the_dead_zone_presses_nothing() {
        assert_eq!(button_bits(|_| false, 0.3, -0.3), 0);
    }

    #[test]
    fn a_stick_past_the_threshold_gives_directions_on_both_axes() {
        let bits = button_bits(|_| false, -0.9, 0.9);

        assert_ne!(bits & GameButton::Left.mask(), 0);
        assert_ne!(bits & GameButton::Up.mask(), 0);
        assert_eq!(bits & GameButton::Right.mask(), 0);
        assert_eq!(bits & GameButton::Down.mask(), 0);
    }
}
