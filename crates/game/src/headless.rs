//! Headless frame driver for the opening fidelity comparison (`dev-tools` only). It runs the same
//! Bevy systems as `main`, one call per 60 Hz frame, on a bare `World`: no window, no audio, and no
//! save file of its own. The composed RGBA frame is read back from the game image.

use crate::credits_screen::{CreditsFlow, render_credits, tick_credits};
use crate::cutscene_screen::{CutsceneFlow, render_cutscene, tick_cutscene};
use crate::field_screen::{FieldScene, render_field, tick_field};
use crate::game_text::GameText;
use crate::gameplay::GameImage;
use crate::menu_screen::{MenuFlow, render_menus, tick_menus};
use crate::pause_screen::{PauseArt, PauseFlow, render_pause, tick_pause};
use crate::save::load_options;
use crate::save_screen::{SaveSelectFlow, SaveStore, render_save_select, tick_save_select};
use crate::screen::Screen;
use crate::sfx::{PlaySfx, SfxLevel};
use crate::sleep_screen::{SleepFlow, render_sleep, tick_sleep};
use crate::soundtrack::{Soundtrack, TITLE_SONG};
use bevy::asset::{Assets, RenderAssetUsages};
use bevy::ecs::message::Messages;
use bevy::ecs::system::RunSystemOnce;
use bevy::image::Image;
use bevy::prelude::{Handle, World};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use buus_formats::game_state::GameState;
use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH, indexed_pixels_to_rgba};
use std::error::Error;
use std::path::{Path, PathBuf};

use crate::player_input::PlayerInput;

/// One running game, stepped one 60 Hz frame at a time.
pub struct HeadlessGame {
    world: World,
    frame: Handle<Image>,
}

impl HeadlessGame {
    /// Starts the title flow as `main` does, with the save file at `save_path` (missing means a
    /// blank save, as on the emulator).
    ///
    /// # Errors
    /// Fails when an asset cannot be loaded or the intro image is malformed.
    pub fn new(assets: &Path, save_path: PathBuf) -> Result<Self, Box<dyn Error>> {
        let intro = match (
            std::fs::read(assets.join("title_intro.indexed")),
            std::fs::read(assets.join("title_palette.bgr555")),
        ) {
            (Ok(px), Ok(pal)) => indexed_pixels_to_rgba(&px, &pal)?,
            _ => vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
        };
        let save = SaveStore::open(save_path);
        let options = load_options(&save.image).unwrap_or_default();
        let mut images = Assets::<Image>::default();
        let frame = images.add(Image::new(
            Extent3d {
                width: FRAME_WIDTH as u32,
                height: FRAME_HEIGHT as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        ));
        let mut world = World::new();
        world.insert_resource(images);
        world.insert_resource(GameImage(frame.clone()));
        world.insert_resource(Soundtrack::new(
            assets.to_path_buf(),
            Some(TITLE_SONG),
            options.music_volume,
        ));
        world.insert_resource(SfxLevel::from_option(options.sfx_volume));
        world.insert_resource(GameText::load(assets)?);
        world.insert_resource(MenuFlow::new(intro, options));
        world.insert_resource(save);
        world.insert_resource(SaveSelectFlow::default());
        world.insert_resource(FieldScene::load(assets)?);
        world.insert_resource(crate::net_coop::NetCoop::offline());
        world.insert_resource(CutsceneFlow::load(assets)?);
        world.insert_resource(PauseFlow::default());
        world.insert_resource(PauseArt::load(assets)?);
        world.insert_resource(CreditsFlow::default());
        world.insert_resource(SleepFlow::default());
        world.insert_resource(Screen::default());
        world.insert_resource(PlayerInput::default());
        world.init_resource::<Messages<PlaySfx>>();
        Ok(Self { world, frame })
    }

    /// Runs one frame with the GBA buttons `bits` held (bit `GameButton::mask`), then the active
    /// screen's tick and render systems.
    ///
    /// # Errors
    /// Fails when a system cannot run.
    pub fn tick(&mut self, bits: u16) -> Result<(), Box<dyn Error>> {
        self.world.resource_mut::<PlayerInput>().advance(bits);
        let screen = *self.world.resource::<Screen>();
        let result = match screen {
            Screen::Menus => self.run_pair(tick_menus, render_menus),
            Screen::SaveSelect => self.run_pair(tick_save_select, render_save_select),
            Screen::Cutscene => self.run_pair(tick_cutscene, render_cutscene),
            Screen::Field => {
                self.run_pair(tick_field, crate::net_coop::tick_net_coop)?;
                self.run_pair(crate::net_coop::tick_net_coop, render_field)
            }
            Screen::Pause => self.run_pair(tick_pause, render_pause),
            Screen::Credits => self.run_pair(tick_credits, render_credits),
            Screen::Sleep => self.run_pair(tick_sleep, render_sleep),
        };
        result.map_err(|error| format!("{screen:?}: {error}").into())
    }

    /// The screen the game is on.
    pub fn screen(&self) -> Screen {
        *self.world.resource::<Screen>()
    }

    /// The field screen's state, for the story harness to read.
    pub fn field(&self) -> &FieldScene {
        self.world.resource::<FieldScene>()
    }

    /// The field screen, for the story harness to warp the player.
    pub fn field_mut(&mut self) -> &mut FieldScene {
        self.world.resource_mut::<FieldScene>().into_inner()
    }

    /// Starts the field from a saved state, as Continue does: the field takes the state's map,
    /// position and records, and the screen becomes the field. The title and save select are not run.
    ///
    /// # Errors
    /// Fails when the saved map is not in the content bundle.
    pub fn resume_field(&mut self, state: GameState) -> Result<(), Box<dyn Error>> {
        self.world.resource_mut::<FieldScene>().resume(state)?;
        *self.world.resource_mut::<Screen>() = Screen::Field;
        Ok(())
    }

    /// The cutscene screen's state, for the story harness to read.
    pub fn cutscene(&self) -> &CutsceneFlow {
        self.world.resource::<CutsceneFlow>()
    }

    /// The composed frame as RGBA bytes, `FRAME_WIDTH` by `FRAME_HEIGHT`.
    ///
    /// # Errors
    /// Fails when the game image has no data yet.
    pub fn rgba(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        self.world
            .resource::<Assets<Image>>()
            .get(&self.frame)
            .and_then(|image| image.data.clone())
            .ok_or_else(|| "the game image has no frame data".into())
    }

    fn run_pair<T, R, TM, RM>(&mut self, tick: T, render: R) -> Result<(), String>
    where
        T: bevy::ecs::system::IntoSystem<(), (), TM>,
        R: bevy::ecs::system::IntoSystem<(), (), RM>,
    {
        self.world
            .run_system_once(tick)
            .map_err(|error| format!("tick: {error:?}"))?;
        self.world
            .run_system_once(render)
            .map_err(|error| format!("render: {error:?}"))
    }
}
