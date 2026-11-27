use crate::input::GameInput;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UiBinding {
    pub button_mask: u16,
    pub value: u16,
    pub state: u16,
}

pub fn update_ui_state(
    input: &GameInput,
    press_bindings: &mut [UiBinding],
    hold_bindings: &mut [UiBinding],
) {
    let newly_pressed = input.gba_current_bits() & !input.gba_previous_bits();

    if newly_pressed != 0 {
        for binding in press_bindings {
            if binding.button_mask & newly_pressed != 0 {
                binding.state = binding.value;
            }
        }
    } else if input.gba_current_bits() & input.gba_previous_bits() != 0 {
        for binding in hold_bindings {
            binding.state = binding.value;
        }
    }
}
