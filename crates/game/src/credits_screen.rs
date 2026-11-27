//! The Credits screen (`buus_formats::credits`), pushed from the pause Options' Credits row. The
//! screen is black. Each page draws its name in the large font and its role lines in the small
//! font, both centred on x 119. The text fades with the scene's BLDALPHA value (`fade / 16`).
//!
//! The name's cap top is y 62 and the role's first cap top is y 90 (measured on the emulator
//! frames of the page `Jeffrey Lim`, rows 62-74 for the name and 90-95 and 98-103 for the two
//! role lines).

use bevy::ecs::message::MessageWriter;
use bevy::prelude::{Assets, Image, Res, ResMut, Resource};
use buus_formats::credits::{CreditsOutcome, CreditsState, CreditsView, FADE_FULL};

use crate::game_text::{ALIGN_CENTRE, GameText, draw_text, fill_rect};
use crate::gameplay::GameImage;
use crate::menu_screen::RGBA_TEXT;
use crate::player_input::PlayerInput;
use crate::screen::Screen;
use crate::sfx::PlaySfx;

const NAME_CENTRE_X: i32 = 119;
const NAME_CAP_Y: i32 = 62;
const ROLE_CENTRE_X: i32 = 119;
const ROLE_CAP_Y: i32 = 90;
/// The distance between the role's lines (rows 90 and 98 on the emulator frame).
const ROLE_PITCH: i32 = 8;
/// The line break of a role entry (`0x0A`).
const ROLE_NEWLINE: u16 = 0x0A;
const RGBA_BLACK: [u8; 4] = [0, 0, 0, 255];

/// The Credits screen's state while it is shown. `None` when the screen is not open.
#[derive(Default, Resource)]
pub struct CreditsFlow {
    state: Option<CreditsState>,
}

impl CreditsFlow {
    /// Starts the Credits at its first page.
    pub fn open(&mut self) {
        self.state = Some(CreditsState::new());
    }
}

/// Advances the Credits one frame: plays the leave sound and returns to the pause menu when the
/// scene ends.
pub fn tick_credits(
    input: Res<PlayerInput>,
    mut flow: ResMut<CreditsFlow>,
    mut screen: ResMut<Screen>,
    mut sfx: MessageWriter<PlaySfx>,
) {
    let Some(state) = flow.state.as_mut() else {
        *screen = Screen::Pause;
        return;
    };
    let step = state.step(&input.0);
    if let Some(bank) = step.sound {
        sfx.write(PlaySfx(bank as usize));
    }
    if step.outcome == CreditsOutcome::Finished {
        flow.state = None;
        *screen = Screen::Pause;
    }
}

pub fn render_credits(
    flow: Res<CreditsFlow>,
    text: Res<GameText>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(state) = flow.state.as_ref() else {
        return;
    };
    let frame = compose(&state.view(), &text);
    if let Some(mut target) = images.get_mut(&image.0) {
        crate::display::write_game_image(&mut target, buus_formats::gba::FRAME_WIDTH as u32, buus_formats::gba::FRAME_HEIGHT as u32, frame);
    }
}

fn compose(view: &CreditsView, text: &GameText) -> Vec<u8> {
    let width = buus_formats::gba::FRAME_WIDTH;
    let height = buus_formats::gba::FRAME_HEIGHT;
    let mut frame = vec![0; width * height * 4];
    fill_rect(&mut frame, 0, 0, width as i32, height as i32, RGBA_BLACK);
    let colour = faded(RGBA_TEXT, view.fade);
    draw_text(
        &mut frame,
        &text.large,
        text.string(view.name),
        NAME_CENTRE_X,
        NAME_CAP_Y,
        ALIGN_CENTRE,
        colour,
    );
    for (line, units) in text
        .string(view.role)
        .split(|unit| *unit == ROLE_NEWLINE)
        .enumerate()
    {
        let y = ROLE_CAP_Y + ROLE_PITCH * i32::try_from(line).unwrap_or(0);
        draw_text(
            &mut frame,
            &text.small,
            units,
            ROLE_CENTRE_X,
            y,
            ALIGN_CENTRE,
            colour,
        );
    }
    frame
}

/// The text colour at a BLDALPHA value: the colour's channels scaled by `fade / FADE_FULL`.
fn faded(colour: [u8; 4], fade: u8) -> [u8; 4] {
    let scale = |channel: u8| {
        let scaled = u16::from(channel) * u16::from(fade) / u16::from(FADE_FULL);
        u8::try_from(scaled).unwrap_or(u8::MAX)
    };
    [
        scale(colour[0]),
        scale(colour[1]),
        scale(colour[2]),
        colour[3],
    ]
}

#[cfg(test)]
mod tests {
    use super::{compose, faded};
    use crate::game_text::GameText;
    use crate::menu_screen::RGBA_TEXT;
    use buus_formats::credits::{CreditsState, FADE_FULL};
    use std::path::Path;

    fn ink(frame: &[u8]) -> usize {
        frame
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] > 0 || pixel[1] > 0 || pixel[2] > 0)
            .count()
    }

    #[test]
    fn a_faded_colour_is_black_at_zero_and_full_at_sixteen() {
        assert_eq!(faded(RGBA_TEXT, 0), [0, 0, 0, RGBA_TEXT[3]]);
        assert_eq!(faded(RGBA_TEXT, FADE_FULL), RGBA_TEXT);
    }

    #[test]
    fn the_first_page_draws_its_name_and_a_faded_page_draws_nothing() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("fonts and strings are extracted");
        let mut state = CreditsState::new();
        for _ in 0..256 {
            state.step(&buus_formats::input::GameInput::from_current_bits(0));
        }
        let view = state.view();
        let shown = compose(&view, &text);
        assert!(ink(&shown) > 200, "the name is drawn: {}", ink(&shown));
        let dark = buus_formats::credits::CreditsView { fade: 0, ..view };
        assert_eq!(ink(&compose(&dark, &text)), 0, "a fade of zero is black");
        if let Some(path) = std::env::var_os("CREDITS_PPM") {
            let mut ppm = b"P6 240 160 255\n".to_vec();
            ppm.extend(
                shown
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]]),
            );
            std::fs::write(path, ppm).expect("write the frame");
        }
    }
}
