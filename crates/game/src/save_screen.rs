//! Save select: the three save slots (`buus_formats::save_select`) over the title image, backed by
//! an 8 KB save file that mirrors the cartridge EEPROM.
//!
//! Not yet from the original: the slot frames, save-point icons, and prompts are not identified,
//! so rows are plain text with the selected row highlighted, the scroll arrows are text, and the
//! delete confirmation uses its own prompt.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use bevy::ecs::message::MessageWriter;
use bevy::ecs::system::SystemParam;
use bevy::prelude::{Assets, Image, Res, ResMut, Resource};
use buus_formats::game_state::GameState;
use buus_formats::menus::MenuScreen;
use buus_formats::save::SAVE_SIZE;
use buus_formats::save_select::{
    DrawLine, LineContent, SaveRequest, SaveSelect, SaveSelectOutcome,
};
use buus_formats::text::Font;

use crate::cutscene_screen::CutsceneFlow;
use crate::field_screen::FieldScene;
use crate::game_text::{ALIGN_CENTRE, ALIGN_LEFT, GameText, draw_ascii, draw_text};
use crate::gameplay::GameImage;
use crate::menu_screen::{MenuFlow, RGBA_SELECTED, RGBA_TEXT};
use crate::player_input::PlayerInput;
use crate::screen::Screen;
use crate::sfx::PlaySfx;
use crate::soundtrack::{OPENING_SONG, Soundtrack};

const TITLE_X: i32 = 0x78;

/// The save image and the file it lives in.
#[derive(Resource)]
pub struct SaveStore {
    path: PathBuf,
    pub image: Vec<u8>,
}

impl SaveStore {
    /// Reads the save file, or starts from a blank (all-empty) image when it is missing or the
    /// wrong size.
    pub fn open(path: PathBuf) -> Self {
        let image = fs::read(&path)
            .ok()
            .filter(|bytes| bytes.len() == SAVE_SIZE)
            .unwrap_or_else(|| vec![0; SAVE_SIZE]);
        Self { path, image }
    }

    /// Writes the save image back to its file.
    ///
    /// # Errors
    /// Fails when the directory or file cannot be written.
    pub fn write(&self) -> std::io::Result<()> {
        if let Some(directory) = self.path.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(&self.path, &self.image)
    }
}

/// The save file for this platform: `buus-fury/save.eep` under the platform's per-user data
/// folder (see [`data_dir_for`]).
pub fn default_save_path() -> PathBuf {
    data_dir_for(
        std::env::consts::OS,
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("HOME"),
        std::env::var_os("APPDATA"),
    )
    .join("buus-fury")
    .join("save.eep")
}

/// The per-user data folder for `os` (a `std::env::consts::OS` value). Windows uses `APPDATA`,
/// macOS uses `~/Library/Application Support`, and other systems use `XDG_DATA_HOME` or
/// `~/.local/share`. With none of those set, the current directory is used. Pure, so each rule is
/// testable on any host.
pub fn data_dir_for(
    os: &str,
    xdg_data_home: Option<OsString>,
    home: Option<OsString>,
    appdata: Option<OsString>,
) -> PathBuf {
    let fallback = || PathBuf::from(".");
    match os {
        "windows" => appdata.map(PathBuf::from).unwrap_or_else(fallback),
        "macos" => home
            .map(|home| PathBuf::from(home).join("Library/Application Support"))
            .unwrap_or_else(fallback),
        _ => xdg_data_home
            .map(PathBuf::from)
            .or_else(|| home.map(|home| PathBuf::from(home).join(".local/share")))
            .unwrap_or_else(fallback),
    }
}

#[cfg(test)]
mod data_dir_tests {
    use super::*;

    #[test]
    fn each_platform_uses_its_own_per_user_folder() {
        let home = Some(OsString::from("/home/player"));
        let xdg = Some(OsString::from("/xdg"));
        let appdata = Some(OsString::from("C:/Users/player/AppData/Roaming"));
        assert_eq!(
            data_dir_for("windows", xdg.clone(), home.clone(), appdata.clone()),
            PathBuf::from("C:/Users/player/AppData/Roaming")
        );
        assert_eq!(
            data_dir_for("macos", xdg.clone(), home.clone(), appdata.clone()),
            PathBuf::from("/home/player/Library/Application Support")
        );
        assert_eq!(
            data_dir_for("linux", xdg.clone(), home.clone(), appdata.clone()),
            PathBuf::from("/xdg")
        );
    }

    #[test]
    fn linux_without_xdg_falls_back_to_the_home_local_share_folder() {
        assert_eq!(
            data_dir_for("linux", None, Some(OsString::from("/home/player")), None),
            PathBuf::from("/home/player/.local/share")
        );
    }

    #[test]
    fn with_no_variables_the_current_directory_is_used() {
        assert_eq!(
            data_dir_for("windows", None, None, None),
            PathBuf::from(".")
        );
        assert_eq!(data_dir_for("linux", None, None, None), PathBuf::from("."));
    }
}

#[derive(Default, Resource)]
pub struct SaveSelectFlow {
    state: Option<SaveSelect>,
    /// The New Game or Continue choice that ended the screen, for the gameplay that follows.
    pub chosen: Option<SaveSelectOutcome>,
    /// The slot the running game was started from or last saved to (the cursor the save mode
    /// starts on, IWRAM `0x03001910` in the original).
    current_slot: usize,
    /// Set by a save circle: the next screen opens in save mode with this request.
    save_request: Option<SaveRequest>,
    /// The frame the screen drew last (the New Game press fades from it, `CutsceneFlow::start_opening`).
    last_frame: Option<Vec<u8>>,
}

impl SaveSelectFlow {
    /// Opens the save mode for a save circle (accessor 140).
    pub fn open_save_mode(&mut self, request: SaveRequest) {
        self.state = None;
        self.save_request = Some(request);
    }
}

/// What New Game starts: the opening sequence and its song.
#[derive(SystemParam)]
pub struct Opening<'w> {
    cutscene: ResMut<'w, CutsceneFlow>,
    soundtrack: ResMut<'w, Soundtrack>,
    field: ResMut<'w, FieldScene>,
}

pub fn tick_save_select(
    mut input: ResMut<PlayerInput>,
    mut flow: ResMut<SaveSelectFlow>,
    mut store: ResMut<SaveStore>,
    mut screen: ResMut<Screen>,
    mut menus: ResMut<MenuFlow>,
    mut opening: Opening,
    mut sfx: MessageWriter<PlaySfx>,
) {
    if flow.state.is_none() {
        let opened = match flow.save_request {
            Some(request) => SaveSelect::new_save_mode(&store.image, flow.current_slot, request),
            None => SaveSelect::new(&store.image),
        };
        match opened {
            Ok(state) => flow.state = Some(state),
            Err(error) => {
                eprintln!("save select: cannot read the save image: {error}");
                menus.enter(MenuScreen::StartMenu);
                *screen = Screen::Menus;
                return;
            }
        }
    }
    let step = {
        let Some(state) = flow.state.as_mut() else {
            return;
        };
        match state.step(&input, &mut store.image) {
            Ok(step) => step,
            Err(error) => {
                eprintln!("save select: {error}");
                return;
            }
        }
    };
    if let Some(sound) = step.sound {
        sfx.write(PlaySfx(sound.bank_index() as usize));
    }
    if step.deleted.is_some()
        && let Err(error) = store.write()
    {
        eprintln!("save select: could not write the save file: {error}");
    }
    match step.outcome {
        SaveSelectOutcome::Stay => {}
        SaveSelectOutcome::Back => {
            flow.state = None;
            menus.enter(MenuScreen::StartMenu);
            *screen = Screen::Menus;
        }
        outcome @ SaveSelectOutcome::Save { slot } => {
            let request = flow.save_request.take();
            flow.state = None;
            if let Some(request) = request {
                let frames = opening.field.frame_count();
                let state = &mut opening.field.state_for_save(request.position);
                match state.commit_save_menu(&mut store.image, outcome, request, frames) {
                    Ok(_) => {
                        flow.current_slot = slot;
                        opening.field.state = state.clone();
                        if let Err(error) = store.write() {
                            eprintln!("save: could not write the save file: {error}");
                        }
                    }
                    Err(error) => eprintln!("save: {error}"),
                }
            }
            *screen = Screen::Field;
        }
        SaveSelectOutcome::Cancel => {
            flow.save_request = None;
            flow.state = None;
            *screen = Screen::Field;
        }
        outcome @ SaveSelectOutcome::NewGame { slot } => {
            flow.current_slot = slot;
            flow.chosen = Some(outcome);
            flow.state = None;
            if let Err(error) = opening.field.new_game() {
                eprintln!("save select: cannot start a new game: {error}");
            }
            let backdrop = flow.last_frame.take();
            *screen = if opening
                .cutscene
                .start_opening(opening.field.state.clone(), backdrop)
            {
                opening.soundtrack.wanted = Some(OPENING_SONG);
                Screen::Cutscene
            } else {
                Screen::Field
            };
        }
        outcome @ SaveSelectOutcome::Continue { slot } => {
            flow.current_slot = slot;
            flow.chosen = Some(outcome);
            flow.state = None;
            match GameState::load_from(&store.image, slot) {
                Ok(Some(state)) => {
                    if let Err(error) = opening.field.resume(state) {
                        eprintln!("save select: cannot resume slot {slot}: {error}");
                    }
                }
                Ok(None) => eprintln!("save select: slot {slot} is empty"),
                Err(error) => eprintln!("save select: cannot read slot {slot}: {error}"),
            }
            // Consume the A-press edge so chained tick_field on the same frame cannot
            // immediately re-trigger the Save Circle that Goku spawns on!
            let held = input.0.gba_current_bits();
            input.0.advance(held);
            *screen = Screen::Field;
        }
    }
}

pub fn render_save_select(
    mut flow: ResMut<SaveSelectFlow>,
    menus: Res<MenuFlow>,
    text: Res<GameText>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(state) = flow.state.as_ref() else {
        return;
    };
    let frame = compose(state, &menus.background, &text);
    if let Some(mut target) = images.get_mut(&image.0) {
        crate::display::write_game_image(&mut target, buus_formats::gba::FRAME_WIDTH as u32, buus_formats::gba::FRAME_HEIGHT as u32, frame.clone());
    }
    flow.last_frame = Some(frame);
}

fn compose(state: &SaveSelect, _background: &[u8], text: &GameText) -> Vec<u8> {
    let view = state.view();
    let mut frame = vec![0u8; buus_formats::gba::FRAME_WIDTH * buus_formats::gba::FRAME_HEIGHT * 4];
    crate::game_text::fill_rect(&mut frame, 0, 0, 240, 160, [10, 16, 36, 255]);
    crate::game_text::fill_rect(&mut frame, 0, 0, 240, 3, [240, 168, 32, 255]);
    crate::game_text::fill_rect(&mut frame, 0, 157, 240, 3, [240, 168, 32, 255]);
    crate::game_text::fill_rect(&mut frame, 8, 28, 224, 56, [18, 30, 64, 255]);
    crate::game_text::fill_rect(&mut frame, 8, 92, 224, 56, [18, 30, 64, 255]);
    draw_line(&mut frame, text, &text.large, &view.title, RGBA_TEXT);
    for row in &view.rows {
        let rgba = if row.selected {
            RGBA_SELECTED
        } else {
            RGBA_TEXT
        };
        for line in &row.lines {
            draw_line(&mut frame, text, &text.small, line, rgba);
        }
    }
    if view.up_arrow {
        draw_ascii(
            &mut frame,
            &text.small,
            "^",
            TITLE_X,
            24,
            ALIGN_CENTRE,
            RGBA_TEXT,
        );
    }
    if view.down_arrow {
        draw_ascii(
            &mut frame,
            &text.small,
            "v",
            TITLE_X,
            138,
            ALIGN_CENTRE,
            RGBA_TEXT,
        );
    }
    if let Some(slot) = view.confirm_delete {
        let prompt = format!("Delete game {}?  A: Yes  B: No", slot + 1);
        draw_ascii(
            &mut frame,
            &text.small,
            &prompt,
            TITLE_X,
            144,
            ALIGN_CENTRE,
            RGBA_SELECTED,
        );
    }
    frame
}

fn draw_line(frame: &mut [u8], text: &GameText, font: &Font, line: &DrawLine, rgba: [u8; 4]) {
    let align = if line.x == TITLE_X {
        ALIGN_CENTRE
    } else {
        ALIGN_LEFT
    };
    match line.content {
        LineContent::Text(id) => {
            draw_text(frame, font, text.string(id), line.x, line.y, align, rgba)
        }
        LineContent::Number(number) => {
            draw_ascii(
                frame,
                font,
                &number.to_string(),
                line.x,
                line.y,
                align,
                rgba,
            );
        }
        LineContent::PlayTime { minutes, seconds } => {
            draw_ascii(
                frame,
                font,
                &format!("{minutes}:{seconds:02}"),
                line.x,
                line.y,
                align,
                rgba,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::compose;
    use crate::game_text::GameText;
    use crate::menu_screen::{RGBA_SELECTED, RGBA_TEXT};
    use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
    use buus_formats::save::SAVE_SIZE;
    use buus_formats::save_select::SaveSelect;
    use std::path::Path;

    #[test]
    fn blank_save_shows_highlighted_and_plain_new_game_rows() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("assets/fonts and assets/text are extracted");
        let state = SaveSelect::new(&vec![0; SAVE_SIZE]).expect("a blank save image is valid");
        let frame = compose(&state, &vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4], &text);
        let pixels = frame.as_chunks::<4>().0;
        let selected = pixels
            .iter()
            .filter(|pixel| **pixel == RGBA_SELECTED)
            .count();
        let plain = pixels.iter().filter(|pixel| **pixel == RGBA_TEXT).count();
        assert!(
            selected > 20,
            "the selected slot is drawn: {selected} pixels"
        );
        assert!(
            plain > 20,
            "the title and other slot are drawn: {plain} pixels"
        );
        if let Some(path) = std::env::var_os("SAVE_FRAME_PPM") {
            let mut ppm = format!("P6 {FRAME_WIDTH} {FRAME_HEIGHT} 255\n").into_bytes();
            ppm.extend(
                pixels
                    .iter()
                    .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]),
            );
            std::fs::write(path, ppm).expect("write the debug frame");
        }
    }
}
