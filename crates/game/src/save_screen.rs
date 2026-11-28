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
use crate::game_text::{ALIGN_CENTRE, ALIGN_LEFT, GameText, draw_ascii, draw_text, fill_rect_in};
use crate::gameplay::GameImage;
use crate::menu_screen::{MenuFlow, RGBA_SELECTED, RGBA_TEXT};
use crate::player_input::PlayerInput;
use crate::screen::Screen;
use crate::sfx::PlaySfx;
use crate::soundtrack::{OPENING_SONG, Soundtrack};
use crate::ui_theme::{
    BORDER_SLATE, CRIMSON_BRIGHT, CRIMSON_DEEP, CYAN_BRIGHT, CYAN_SOFT, DIVIDER_LINE, GOLD_BRIGHT,
    GOLD_CREAM, GOLD_DEEP, GOLD_PRIMARY, TEXT_BODY, TEXT_MUTED, VERSION_BADGE, draw_footer_bar,
    draw_glass_card, draw_idle_row, draw_in_box, draw_in_box_shadow, draw_pointer_arrow,
    draw_selected_pill, draw_toggle_pill, init_widescreen_backdrop, safe_margin_x,
    units_to_clean_string,
};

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
    /// Brief `"GAME SAVED TO SLOT N!"` confirmation banner countdown (`BUG-0036`) before returning
    /// cleanly to the field with the A-press edge consumed.
    saved_confirm: Option<(usize, u8)>,
}

impl SaveSelectFlow {
    /// Opens the save mode for a save circle (accessor 140).
    pub fn open_save_mode(&mut self, request: SaveRequest) {
        self.state = None;
        self.saved_confirm = None;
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
    if let Some((slot, frames_left)) = flow.saved_confirm {
        let next = frames_left.saturating_sub(1);
        if next == 0 || input.0.just_pressed(buus_formats::input::GameButton::B) {
            flow.saved_confirm = None;
            flow.state = None;
            // Consume A/B edge so tick_field on the same frame never re-opens the Save Circle!
            let held = input.0.gba_current_bits();
            input.0.advance(held);
            *screen = Screen::Field;
        } else {
            flow.saved_confirm = Some((slot, next));
        }
        return;
    }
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
                        // Refresh slot display and show emerald confirmation banner for 0.6s
                        // before returning cleanly to Field with input edge consumed (BUG-0036).
                        if let Ok(refreshed) = SaveSelect::new_save_mode(&store.image, slot, request)
                        {
                            flow.state = Some(refreshed);
                        }
                        flow.saved_confirm = Some((slot, 36));
                        return;
                    }
                    Err(error) => eprintln!("save: {error}"),
                }
            }
            flow.state = None;
            let held = input.0.gba_current_bits();
            input.0.advance(held);
            *screen = Screen::Field;
        }
        SaveSelectOutcome::Cancel => {
            flow.save_request = None;
            flow.state = None;
            // Consume B/Escape edge cleanly before returning to Field.
            let held = input.0.gba_current_bits();
            input.0.advance(held);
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
    display: Option<Res<crate::display::DisplayViewport>>,
    text: Res<GameText>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(state) = flow.state.as_ref() else {
        return;
    };
    let viewport = display.map_or(buus_formats::field_camera::GBA_VIEWPORT, |d| d.viewport);
    if viewport == buus_formats::field_camera::GBA_VIEWPORT {
        let frame = compose(state, &menus.background, &text);
        if let Some(mut target) = images.get_mut(&image.0) {
            crate::display::write_game_image(
                &mut target,
                buus_formats::gba::FRAME_WIDTH as u32,
                buus_formats::gba::FRAME_HEIGHT as u32,
                frame.clone(),
            );
        }
        flow.last_frame = Some(frame);
        return;
    }
    let vw = usize::try_from(viewport.width).unwrap_or(426);
    let vh = usize::try_from(viewport.height).unwrap_or(240);
    let mut frame = compose_widescreen_save(state, &text, vw, vh);
    if let Some((slot, _)) = flow.saved_confirm {
        let bw = 210i32;
        let bh = 28i32;
        let bx = (vw as i32 - bw) / 2;
        let by = (vh as i32 - bh) / 2;
        crate::ui_theme::blend_rect_in(&mut frame, vw, vh, bx, by, bw, bh, [10, 44, 28, 236]);
        crate::game_text::fill_rect_in(&mut frame, vw, vh, bx, by, bw, 2, [52, 211, 153, 255]);
        crate::game_text::fill_rect_in(
            &mut frame,
            vw,
            vh,
            bx,
            by + bh - 2,
            bw,
            2,
            [52, 211, 153, 255],
        );
        crate::game_text::draw_ascii_in(
            &mut frame,
            vw,
            vh,
            &text.small,
            &format!("GAME SAVED TO SLOT {}!", slot + 1),
            bx + bw / 2,
            by - 5,
            crate::game_text::ALIGN_CENTRE,
            [167, 243, 208, 255],
        );
    }
    if let Some(mut target) = images.get_mut(&image.0) {
        crate::display::write_game_image(&mut target, viewport.width, viewport.height, frame);
    }
    // Keep a 240x160 backdrop snapshot for the opening cutscene fade-out.
    flow.last_frame = Some(compose(state, &menus.background, &text));
}

fn line_to_string(text: &GameText, content: LineContent) -> String {
    match content {
        LineContent::Text(id) => {
            let s = units_to_clean_string(text.string(id));
            if !s.is_empty() {
                return s.to_uppercase();
            }
            match id {
                7 => "SAVE GAME".to_string(),
                9 => "SELECT GAME".to_string(),
                10 => "NEW GAME".to_string(),
                11 => "DELETE GAME".to_string(),
                13 => "EMPTY SLOT".to_string(),
                _ => "SAVE SLOT".to_string(),
            }
        }
        LineContent::Number(n) => format!("{n}"),
        LineContent::PlayTime { minutes, seconds } => format!("{minutes}:{seconds:02}"),
    }
}

/// Composes the 16:9 / 20:9 widescreen remastered Save Select / Save Game screen using the shared
/// Capsule Corp obsidian-navy glass theme.
pub fn compose_widescreen_save(
    state: &SaveSelect,
    text: &GameText,
    vw: usize,
    vh: usize,
) -> Vec<u8> {
    let view = state.view();
    let mut frame = init_widescreen_backdrop(vw, vh, None);
    let w = i32::try_from(vw).unwrap_or(426);
    let h = i32::try_from(vh).unwrap_or(240);
    let margin = safe_margin_x(w);
    let card_w = (w - margin * 2).min(380).max(280);
    let x0 = (w - card_w) / 2;

    let delete_mode = matches!(view.title.content, LineContent::Text(11));
    let header_accent = if delete_mode {
        CRIMSON_BRIGHT
    } else {
        GOLD_PRIMARY
    };
    let corner_accent = if delete_mode {
        CRIMSON_DEEP
    } else {
        CYAN_BRIGHT
    };

    // Top gold/crimson accent rail
    fill_rect_in(&mut frame, vw, vh, 0, 0, w, 2, header_accent);
    fill_rect_in(&mut frame, vw, vh, 0, 2, w, 1, GOLD_DEEP);

    // 1. Top Header Glass Card
    let hdr_y = 10;
    let hdr_h = 28;
    draw_glass_card(
        &mut frame,
        vw,
        vh,
        x0,
        hdr_y,
        card_w,
        hdr_h,
        header_accent,
        corner_accent,
    );
    fill_rect_in(
        &mut frame,
        vw,
        vh,
        x0 + 6,
        hdr_y + 6,
        3,
        hdr_h - 12,
        header_accent,
    );
    let title_str = line_to_string(text, view.title.content);
    draw_in_box_shadow(
        &mut frame,
        vw,
        vh,
        &text.large,
        &title_str,
        x0 + 16,
        hdr_y,
        hdr_h,
        ALIGN_LEFT,
        if delete_mode {
            CRIMSON_BRIGHT
        } else {
            GOLD_BRIGHT
        },
    );
    draw_toggle_pill(
        &mut frame,
        vw,
        vh,
        &text.small,
        x0 + card_w - 74,
        hdr_y + 6,
        66,
        16,
        !delete_mode,
        "3 SLOTS",
        "DELETE",
    );

    // 2. Save Slot Glass Container
    let body_y = hdr_y + hdr_h + 10;
    let body_h = (h - 26 - body_y).max(132);
    draw_glass_card(
        &mut frame,
        vw,
        vh,
        x0,
        body_y,
        card_w,
        body_h,
        BORDER_SLATE,
        CYAN_BRIGHT,
    );

    let slot_x = x0 + 12;
    let slot_w = card_w - 24;
    let slot_h = 54;
    let slot_pitch = 62;
    let slot_y0 = body_y + 14;

    for (idx, row) in view.rows.iter().enumerate() {
        let sy = slot_y0 + i32::try_from(idx).unwrap_or(0) * slot_pitch;
        if sy + slot_h > body_y + body_h - 6 {
            break;
        }
        if row.selected {
            if delete_mode {
                draw_glass_card(
                    &mut frame,
                    vw,
                    vh,
                    slot_x,
                    sy,
                    slot_w,
                    slot_h,
                    CRIMSON_BRIGHT,
                    CRIMSON_DEEP,
                );
                draw_pointer_arrow(&mut frame, vw, vh, slot_x + 9, sy + slot_h / 2, CRIMSON_BRIGHT);
            } else {
                draw_selected_pill(&mut frame, vw, vh, slot_x, sy, slot_w, slot_h, true);
            }
        } else {
            draw_idle_row(&mut frame, vw, vh, slot_x, sy, slot_w, slot_h);
        }

        let mut slot_num = String::new();
        let mut status_lbl = String::new();
        let mut play_time = String::new();
        for line in &row.lines {
            match line.content {
                LineContent::Number(n) => slot_num = format!("SLOT {n}"),
                LineContent::PlayTime { minutes, seconds } => {
                    play_time = format!("TIME {minutes}:{seconds:02}");
                }
                LineContent::Text(_) => {
                    status_lbl = line_to_string(text, line.content);
                }
            }
        }
        if slot_num.is_empty() {
            slot_num = format!("SLOT {}", idx + 1);
        }
        if status_lbl.is_empty() {
            status_lbl = if play_time.is_empty() {
                "NEW GAME".to_string()
            } else {
                "SAVED ADVENTURE".to_string()
            };
        }

        // Slot badge on left
        let badge_w = 56;
        draw_toggle_pill(
            &mut frame,
            vw,
            vh,
            &text.small,
            slot_x + 20,
            sy + 18,
            badge_w,
            18,
            row.selected && !delete_mode,
            &slot_num,
            &slot_num,
        );

        // Main slot title / status
        draw_in_box_shadow(
            &mut frame,
            vw,
            vh,
            &text.small,
            &status_lbl,
            slot_x + 20 + badge_w + 12,
            sy + 8,
            20,
            ALIGN_LEFT,
            if row.selected { GOLD_CREAM } else { TEXT_BODY },
        );

        // Play time or empty hint below
        let sub_text = if play_time.is_empty() {
            "PRESS A TO START A NEW ADVENTURE".to_string()
        } else {
            play_time
        };
        draw_in_box(
            &mut frame,
            vw,
            vh,
            &text.small,
            &sub_text,
            slot_x + 20 + badge_w + 12,
            sy + 28,
            18,
            ALIGN_LEFT,
            if row.selected { CYAN_SOFT } else { TEXT_MUTED },
        );
    }

    // Subtle scroll indicators when slot 3 is above/below
    if view.up_arrow {
        draw_in_box(
            &mut frame,
            vw,
            vh,
            &text.small,
            "^ MORE ABOVE",
            w / 2,
            body_y + 2,
            12,
            ALIGN_CENTRE,
            CYAN_BRIGHT,
        );
    }
    if view.down_arrow {
        draw_in_box(
            &mut frame,
            vw,
            vh,
            &text.small,
            "v MORE BELOW",
            w / 2,
            body_y + body_h - 14,
            12,
            ALIGN_CENTRE,
            CYAN_BRIGHT,
        );
    }

    // Delete confirmation modal card
    if let Some(slot) = view.confirm_delete {
        let mw = (card_w - 40).min(290);
        let mh = 44;
        let mx = (w - mw) / 2;
        let my = (h - mh) / 2;
        draw_glass_card(
            &mut frame,
            vw,
            vh,
            mx,
            my,
            mw,
            mh,
            CRIMSON_BRIGHT,
            GOLD_BRIGHT,
        );
        let prompt = format!("DELETE SLOT {}?", slot + 1);
        draw_in_box_shadow(
            &mut frame,
            vw,
            vh,
            &text.small,
            &prompt,
            w / 2,
            my + 5,
            16,
            ALIGN_CENTRE,
            CRIMSON_BRIGHT,
        );
        fill_rect_in(&mut frame, vw, vh, mx + 16, my + 22, mw - 32, 1, DIVIDER_LINE);
        draw_in_box(
            &mut frame,
            vw,
            vh,
            &text.small,
            "[A] CONFIRM DELETE   [B] CANCEL",
            w / 2,
            my + 24,
            16,
            ALIGN_CENTRE,
            GOLD_CREAM,
        );
    }

    // 3. Footer Bar
    draw_footer_bar(
        &mut frame,
        vw,
        vh,
        &text.small,
        "[UP/DN] SLOT  [A] OPEN  [SEL] DEL  [B] BACK",
        VERSION_BADGE,
    );
    frame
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
