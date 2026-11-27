//! The "Watch This!" minigame's screen (accessor 167, the fusion in Janemba's loop). The rules and
//! the state machine are `buus_formats::minigame`. This module draws the panel over the cutscene
//! frame and holds its art.
//!
//! From the original (`docs/re/gameplay-scenes.md`, "Janemba prelude and fusion loop"):
//! - The panel is the 160 x 64 background (`assets/minigame/panel.bin`, decoded from the resource at
//!   `0x08071758`), at (40, 48). The three OBJ blocks that the panel's draw builds sit at x 40, 104
//!   and 168 and y 48 (**confirmed** from the OAM builder `0x08028224`, the final positions).
//! - The icons are 16 x 16, one per cell at panel-relative (20 + 24 * cell, 44), with index 0
//!   transparent (the blit `0x0803F922` skips zeros; **confirmed**).
//! - The title is drawn at panel-relative (80, 28) (`text_draw` at `0x0803DADA`, **confirmed** for the
//!   position), centred (**inferred**), in the large font. The colour is white (**inferred**).
//!
//! Not drawn yet: the intro's slide (the blocks move over the 8 intro steps), the flashing (the
//! alternate surface is not decoded), and the sound effects (`FUN_08027D18` has no caller found).
//! The icon palette is the global OBJ palette (`assets/sprites/obj_palette.bgr555`), which the
//! decoded icons use (**inferred** from the palette indices they reference).

use std::error::Error;
use std::fs;
use std::path::Path;

use buus_formats::minigame::{MinigameView, SEQUENCE_LENGTH, WatchThis};
use buus_formats::png::bgr555_palette;

use crate::game_text::{ALIGN_CENTRE, GameText, draw_text, put_pixel};

pub const PANEL_X: i32 = 40;
pub const PANEL_Y: i32 = 48;
pub const PANEL_WIDTH: usize = 160;
pub const PANEL_HEIGHT: usize = 64;
const CELL_X: i32 = 20;
const CELL_Y: i32 = 44;
const CELL_PITCH: i32 = 24;
const ICON_SIZE: usize = 16;
const ICON_COUNT: usize = 6;
const TITLE_X: i32 = 80;
const TITLE_Y: i32 = 28;
const RGBA_TITLE: [u8; 4] = [248, 248, 248, 255];

/// The minigame's decoded art: the panel's indices, the six icons' indices, and the OBJ palette.
pub struct MinigameArt {
    panel: Vec<u8>,
    icons: Vec<u8>,
    palette: Vec<[u8; 3]>,
}

impl MinigameArt {
    /// Reads `panel.bin` and `icons.bin` from `dir` and the palette from `palette`.
    ///
    /// # Errors
    /// Fails when a file is missing, or a file's size is not the one the extractor writes.
    pub fn load(dir: &Path, palette: &Path) -> Result<Self, Box<dyn Error>> {
        let panel = fs::read(dir.join("panel.bin"))?;
        let icons = fs::read(dir.join("icons.bin"))?;
        let palette = bgr555_palette(&fs::read(palette)?);
        if panel.len() != PANEL_WIDTH * PANEL_HEIGHT {
            return Err(format!(
                "panel.bin is {} bytes, not {}",
                panel.len(),
                PANEL_WIDTH * PANEL_HEIGHT
            )
            .into());
        }
        if icons.len() != ICON_COUNT * ICON_SIZE * ICON_SIZE {
            return Err(format!(
                "icons.bin is {} bytes, not {}",
                icons.len(),
                ICON_COUNT * ICON_SIZE * ICON_SIZE
            )
            .into());
        }
        Ok(Self {
            panel,
            icons,
            palette,
        })
    }

    fn colour(&self, index: u8) -> [u8; 4] {
        let [red, green, blue] = self
            .palette
            .get(usize::from(index))
            .copied()
            .unwrap_or([0, 0, 0]);
        [red, green, blue, 255]
    }

    fn icon(&self, value: u8) -> Option<&[u8]> {
        let start = usize::from(value) * ICON_SIZE * ICON_SIZE;
        self.icons.get(start..start + ICON_SIZE * ICON_SIZE)
    }
}

/// Draws the panel, the cells' icons and the title over `frame` (an RGBA field frame).
pub fn draw_minigame(frame: &mut [u8], text: &GameText, art: &MinigameArt, game: &WatchThis) {
    draw_view(frame, text, art, game.view());
}

fn draw_view(frame: &mut [u8], text: &GameText, art: &MinigameArt, view: MinigameView) {
    for row in 0..PANEL_HEIGHT {
        for column in 0..PANEL_WIDTH {
            let index = art.panel[row * PANEL_WIDTH + column];
            put_pixel(
                frame,
                PANEL_X + i32::try_from(column).unwrap_or(0),
                PANEL_Y + i32::try_from(row).unwrap_or(0),
                art.colour(index),
            );
        }
    }
    for (cell, icon) in view.cells.iter().enumerate().take(SEQUENCE_LENGTH) {
        let Some(value) = *icon else {
            continue;
        };
        let Some(pixels) = art.icon(value) else {
            continue;
        };
        let left = PANEL_X + CELL_X + i32::try_from(cell).unwrap_or(0) * CELL_PITCH;
        for (index, pixel) in pixels.iter().enumerate() {
            if *pixel == 0 {
                continue;
            }
            let x = left + i32::try_from(index % ICON_SIZE).unwrap_or(0);
            let y = PANEL_Y + CELL_Y + i32::try_from(index / ICON_SIZE).unwrap_or(0);
            put_pixel(frame, x, y, art.colour(*pixel));
        }
    }
    if let Some(id) = view.title {
        draw_text(
            frame,
            &text.large,
            text.string(id),
            PANEL_X + TITLE_X,
            PANEL_Y + TITLE_Y,
            ALIGN_CENTRE,
            RGBA_TITLE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{MinigameArt, PANEL_HEIGHT, PANEL_WIDTH, draw_view};
    use crate::game_text::GameText;
    use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
    use buus_formats::minigame::MinigameView;
    use std::path::Path;

    fn assets() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    }

    #[test]
    fn the_extracted_art_loads_at_its_sizes() {
        let assets = assets();
        let art = MinigameArt::load(
            &assets.join("minigame"),
            &assets.join("sprites").join("obj_palette.bgr555"),
        )
        .expect("the minigame art is extracted");
        assert_eq!(art.panel.len(), PANEL_WIDTH * PANEL_HEIGHT);
        assert!(art.icon(5).is_some(), "six icons");
        assert!(art.icon(6).is_none(), "no seventh icon");
    }

    #[test]
    fn an_icon_draws_in_its_cell_and_a_blank_cell_draws_nothing() {
        let assets = assets();
        let art = MinigameArt::load(
            &assets.join("minigame"),
            &assets.join("sprites").join("obj_palette.bgr555"),
        )
        .expect("art");
        let text = GameText::load(&assets).expect("fonts and strings");
        let blank = vec![0_u8; FRAME_WIDTH * FRAME_HEIGHT * 4];
        let mut frame = blank.clone();
        let view = MinigameView {
            title: None,
            cells: [Some(0), None, None, None, None],
        };
        draw_view(&mut frame, &text, &art, view);
        let pixel = |x: usize, y: usize| {
            let start = (y * FRAME_WIDTH + x) * 4;
            frame.get(start..start + 4).map(<[u8]>::to_vec)
        };
        // Cell 0 is at panel (20, 44): the panel covers its frame, the icon covers its centre.
        let inside = pixel(40 + 20 + 8, 48 + 44 + 8).expect("pixel in frame");
        assert_ne!(inside, vec![0, 0, 0, 0], "the panel and icon are drawn");
        // Cell 1 is blank: its centre shows the panel's colour, not an icon's.
        let panel_index = art.panel[(44 + 8) * PANEL_WIDTH + 24 + 8];
        let cell_one = pixel(40 + 20 + 24 + 8, 48 + 44 + 8).expect("pixel in frame");
        assert_eq!(
            cell_one,
            art.colour(panel_index).to_vec(),
            "a blank cell shows the panel"
        );
    }
}
