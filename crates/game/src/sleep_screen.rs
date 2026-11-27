//! The sleep message (`buus_formats::sleep`), from the pause Options' Sleep row. The field stays
//! frozen under the message box; A or B dismisses the message after the wake, and the field
//! continues.

use bevy::prelude::{Assets, Image, Res, ResMut, Resource};
use buus_formats::dialogue::DialogueView;
use buus_formats::sleep::{SleepOutcome, SleepState};

use crate::cutscene_screen::{GLYPH_DROP, LINE_HEIGHT, TEXT_INSET, wrap};
use crate::field_screen::FieldScene;
use crate::game_text::{ALIGN_CENTRE, GameText, draw_ascii, fill_rect};
use crate::gameplay::GameImage;
use crate::menu_screen::RGBA_TEXT;
use crate::player_input::PlayerInput;
use crate::screen::Screen;

/// The sleep message's panel, centred at the top of the frame. Measured on the emulator frame
/// 3240 (the yellow edge and the blue fill), with the message's lines centred on x 120.
const PANEL_X: i32 = 40;
const PANEL_Y: i32 = 40;
const PANEL_WIDTH: i32 = 168;
const PANEL_HEIGHT: i32 = 76;
const RGBA_EDGE: [u8; 4] = [248, 208, 0, 255];
const RGBA_FILL: [u8; 4] = [32, 96, 168, 255];
const CENTRE_X: i32 = 120;

/// The sleep message while it is open. `None` when the screen is not open.
#[derive(Default, Resource)]
pub struct SleepFlow {
    state: Option<SleepState>,
}

impl SleepFlow {
    /// Opens the sleep message in the asleep state.
    pub fn open(&mut self) {
        self.state = Some(SleepState::new());
    }
}

pub fn tick_sleep(
    input: Res<PlayerInput>,
    mut flow: ResMut<SleepFlow>,
    mut screen: ResMut<Screen>,
) {
    let Some(state) = flow.state.as_mut() else {
        *screen = Screen::Field;
        return;
    };
    if state.step(&input.0) == SleepOutcome::Finished {
        flow.state = None;
        *screen = Screen::Field;
    }
}

/// Draws the message in the sleep panel: every row is shown and each row is centred.
fn draw_message(frame: &mut [u8], text: &GameText, view: &DialogueView) {
    fill_rect(
        frame,
        PANEL_X,
        PANEL_Y,
        PANEL_WIDTH,
        PANEL_HEIGHT,
        RGBA_EDGE,
    );
    fill_rect(
        frame,
        PANEL_X + 1,
        PANEL_Y + 1,
        PANEL_WIDTH - 2,
        PANEL_HEIGHT - 2,
        RGBA_FILL,
    );
    let wrap_width = u32::try_from(PANEL_WIDTH - 2 * TEXT_INSET).unwrap_or(0);
    let rows: Vec<String> = view
        .lines
        .iter()
        .flat_map(|line| wrap(&text.large, line, wrap_width))
        .collect();
    for (row, line) in rows.iter().enumerate() {
        let row_y = PANEL_Y + TEXT_INSET + i32::try_from(row).unwrap_or(0) * LINE_HEIGHT;
        draw_ascii(
            frame,
            &text.large,
            line,
            CENTRE_X,
            row_y + LINE_HEIGHT - GLYPH_DROP,
            ALIGN_CENTRE,
            RGBA_TEXT,
        );
    }
}

pub fn render_sleep(
    flow: Res<SleepFlow>,
    field: Res<FieldScene>,
    text: Res<GameText>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(state) = flow.state.as_ref() else {
        return;
    };
    let mut frame = match field.compose() {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("sleep: {error}");
            return;
        }
    };
    draw_message(&mut frame, &text, &state.view());
    if let Some(mut target) = images.get_mut(&image.0) {
        crate::display::write_game_image(&mut target, buus_formats::gba::FRAME_WIDTH as u32, buus_formats::gba::FRAME_HEIGHT as u32, frame);
    }
}

#[cfg(test)]
mod tests {
    use super::draw_message;
    use crate::field_screen::FieldScene;
    use crate::game_text::GameText;
    use buus_formats::sleep::SleepState;
    use std::path::Path;

    #[test]
    fn the_sleep_message_draws_over_the_field() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("fonts and strings are extracted");
        let field = FieldScene::load(&assets).expect("the field loads");
        let mut frame = field.compose().expect("the field composes");
        draw_message(&mut frame, &text, &SleepState::new().view());
        if let Some(path) = std::env::var_os("SLEEP_PPM") {
            let mut ppm = b"P6 240 160 255\n".to_vec();
            ppm.extend(
                frame
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]]),
            );
            std::fs::write(path, ppm).expect("write the frame");
        }
    }
}
