//! External Simulation Engine (`buus-sim`).
//!
//! Runs the entire Buu's Fury game simulation (field, cutscenes, menus, combat, scripts,
//! QA control server) OUTSIDE the display window client (`buus-viewer`) using a single
//! pre-built Bevy `Schedule` (ZERO `run_system_once` calls -> O(1) constant RAM & CPU forever!).
//!
//! Streams composed 16:9 RGBA frames + active music song + SFX events over `/tmp/buus_sim_viewer.sock`.

use std::error::Error;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use bevy::asset::{Assets, RenderAssetUsages};
use bevy::ecs::message::Messages;
use bevy::ecs::schedule::{IntoScheduleConfigs, Schedule};
use bevy::image::Image;
use bevy::prelude::World;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use buus_fury_pc::credits_screen::{CreditsFlow, render_credits, tick_credits};
use buus_fury_pc::cutscene_screen::{CutsceneFlow, render_cutscene, tick_cutscene};
use buus_fury_pc::display::{DisplayViewport, sync_non_field_image_size};
use buus_fury_pc::field_screen::{FieldScene, render_field, tick_field};
use buus_fury_pc::game_text::GameText;
use buus_fury_pc::gameplay::GameImage;
use buus_fury_pc::gba::{FRAME_HEIGHT, FRAME_WIDTH, indexed_pixels_to_rgba};
use buus_fury_pc::menu_screen::{MenuFlow, render_menus, tick_menus};
use buus_fury_pc::net_coop::{NetCoop, tick_net_coop};
use buus_fury_pc::pause_screen::{PauseArt, PauseFlow, render_pause, tick_pause};
use buus_fury_pc::player_input::PlayerInput;
use buus_fury_pc::qa_control::{QaControlServer, QaInputOverride, tick_qa_control};
use buus_fury_pc::save::load_options;
use buus_fury_pc::save_screen::{
    SaveSelectFlow, SaveStore, default_save_path, render_save_select, tick_save_select,
};
use buus_fury_pc::screen::{
    Screen, on_credits, on_cutscene, on_field, on_menus, on_pause, on_save_select, on_sleep,
};
use buus_fury_pc::sfx::{PlaySfx, SfxLevel};
use buus_fury_pc::sleep_screen::{SleepFlow, render_sleep, tick_sleep};
use buus_fury_pc::soundtrack::{Soundtrack, TITLE_SONG};

const DEFAULT_SOCK: &str = "/tmp/buus_sim_viewer.sock";
const FLAG_RELOAD_ASSETS: u16 = 1 << 0;

fn load_intro_rgba(assets_dir: &std::path::Path) -> Vec<u8> {
    match (
        std::fs::read(assets_dir.join("title_intro.indexed")),
        std::fs::read(assets_dir.join("title_palette.bgr555")),
    ) {
        (Ok(px), Ok(pal)) => indexed_pixels_to_rgba(&px, &pal)
            .unwrap_or_else(|_| vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4]),
        _ => vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
    }
}

fn build_sim_schedule() -> Schedule {
    let mut schedule = Schedule::default();
    schedule.add_systems(
        (
            tick_qa_control,
            sync_non_field_image_size,
            (tick_menus, render_menus).chain().run_if(on_menus),
            (tick_save_select, render_save_select)
                .chain()
                .run_if(on_save_select),
            (tick_cutscene, render_cutscene).chain().run_if(on_cutscene),
            (tick_field, tick_net_coop, render_field)
                .chain()
                .run_if(on_field),
            (tick_pause, render_pause).chain().run_if(on_pause),
            (tick_credits, render_credits).chain().run_if(on_credits),
            (tick_sleep, render_sleep).chain().run_if(on_sleep),
        )
            .chain(),
    );
    schedule
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mut assets_dir = PathBuf::from("assets");
    let mut sock_path = PathBuf::from(DEFAULT_SOCK);
    let mut qa_control_addr: Option<String> = None;
    let mut headless = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--assets" => {
                assets_dir = PathBuf::from(args.next().ok_or("--assets requires a path")?);
            }
            "--sock" => {
                sock_path = PathBuf::from(args.next().ok_or("--sock requires a path")?);
            }
            "--qa-control" => {
                qa_control_addr = Some(
                    args.next()
                        .ok_or("--qa-control requires bind addr (e.g. 127.0.0.1:7891)")?,
                );
            }
            "--headless" => headless = true,
            _ => {}
        }
    }

    let intro = load_intro_rgba(&assets_dir);
    let save = SaveStore::open(default_save_path());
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

    let qa_server = match qa_control_addr {
        Some(addr) => QaControlServer::bind(&addr)?,
        None => QaControlServer::default(),
    };

    let mut world = World::new();
    world.insert_resource(images);
    world.insert_resource(GameImage(frame.clone()));
    world.insert_resource(qa_server);
    world.insert_resource(QaInputOverride::default());
    world.insert_resource(DisplayViewport::default());
    world.insert_resource(NetCoop::offline());
    world.insert_resource(Soundtrack::new(
        assets_dir.clone(),
        Some(TITLE_SONG),
        options.music_volume,
    ));
    world.insert_resource(SfxLevel::from_option(options.sfx_volume));
    world.insert_resource(GameText::load(&assets_dir)?);
    world.insert_resource(MenuFlow::new(intro, options));
    world.insert_resource(save);
    world.insert_resource(SaveSelectFlow::default());
    world.insert_resource(FieldScene::load(&assets_dir)?);
    world.insert_resource(CutsceneFlow::load(&assets_dir)?);
    world.insert_resource(PauseFlow::default());
    world.insert_resource(PauseArt::load(&assets_dir)?);
    world.insert_resource(CreditsFlow::default());
    world.insert_resource(SleepFlow::default());
    world.insert_resource(Screen::default());
    world.insert_resource(PlayerInput::default());
    world.insert_resource(bevy::input::ButtonInput::<bevy::input::keyboard::KeyCode>::default());
    world.init_resource::<Messages<PlaySfx>>();
    world.init_resource::<Messages<bevy::app::AppExit>>();

    // Single reusable Schedule compiled ONCE — zero per-frame entity leaks!
    let mut schedule = build_sim_schedule();
    let mut stream: Option<UnixStream> = None;
    let mut tick_count: u64 = 0;
    let mut sfx_bytes: Vec<u8> = Vec::with_capacity(64);
    let frame_period = Duration::from_micros(16_667);
    eprintln!(
        "[buus-sim] Simulation engine started (O(1) Schedule, audio-sync enabled, assets={})",
        assets_dir.display()
    );

    loop {
        let loop_start = Instant::now();
        tick_count = tick_count.wrapping_add(1);

        if !headless
            && stream.is_none()
            && (tick_count == 1 || tick_count.is_multiple_of(30))
            && let Ok(s) = UnixStream::connect(&sock_path)
        {
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
            eprintln!(
                "[buus-sim] Attached to persistent viewer at {}",
                sock_path.display()
            );
            stream = Some(s);
        }

        let mut viewer_bits = 0u16;
        let mut reload_assets = false;
        let mut send_frame = false;
        if let Some(s) = stream.as_mut() {
            let mut pkt = [0u8; 4];
            match s.read_exact(&mut pkt) {
                Ok(()) => {
                    viewer_bits = u16::from_le_bytes([pkt[0], pkt[1]]);
                    let flags = u16::from_le_bytes([pkt[2], pkt[3]]);
                    reload_assets = (flags & FLAG_RELOAD_ASSETS) != 0;
                    send_frame = true;
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        || err.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => {
                    eprintln!(
                        "[buus-sim] Viewer disconnected; continuing headless until viewer returns"
                    );
                    stream = None;
                }
            }
        }

        if reload_assets {
            let started = Instant::now();
            let mut field = world.resource_mut::<FieldScene>();
            match field.reload_assets(&assets_dir) {
                Ok(()) => eprintln!(
                    "[buus-sim] Hot-reloaded assets in {}ms",
                    started.elapsed().as_millis()
                ),
                Err(err) => eprintln!("[buus-sim] Asset reload error: {err}"),
            }
        }

        let qa_bits = world.resource::<QaInputOverride>().bits;
        world
            .resource_mut::<PlayerInput>()
            .0
            .advance(viewer_bits | qa_bits);

        // Run the pre-compiled Schedule (zero entity/system allocations per frame!).
        schedule.run(&mut world);

        // Drain SFX messages every frame so Messages<PlaySfx> NEVER leaks, and forward to viewer!
        sfx_bytes.clear();
        let mut sfx_count: u32 = 0;
        {
            let mut sfx_msgs = world.resource_mut::<Messages<PlaySfx>>();
            for PlaySfx(id) in sfx_msgs.drain() {
                if let Ok(id16) = u16::try_from(id) {
                    sfx_bytes.extend_from_slice(&id16.to_le_bytes());
                    sfx_count += 1;
                }
            }
        }
        // Also clear AppExit messages so they never accumulate.
        world.resource_mut::<Messages<bevy::app::AppExit>>().clear();

        let song_id: i32 = world
            .resource::<Soundtrack>()
            .wanted
            .and_then(|s| i32::try_from(s).ok())
            .unwrap_or(-1);

        if send_frame && let Some(s) = stream.as_mut() {
            let images = world.resource::<Assets<Image>>();
            if let Some(img) = images.get(&frame)
                && let Some(data) = img.data.as_deref()
            {
                let mut hdr = [0u8; 16];
                hdr[0..4].copy_from_slice(&img.texture_descriptor.size.width.to_le_bytes());
                hdr[4..8].copy_from_slice(&img.texture_descriptor.size.height.to_le_bytes());
                hdr[8..12].copy_from_slice(&song_id.to_le_bytes());
                hdr[12..16].copy_from_slice(&sfx_count.to_le_bytes());
                if s.write_all(&hdr).is_err()
                    || (!sfx_bytes.is_empty() && s.write_all(&sfx_bytes).is_err())
                    || s.write_all(data).is_err()
                {
                    stream = None;
                }
            }
        }

        if stream.is_none() {
            let elapsed = loop_start.elapsed();
            if elapsed < frame_period {
                std::thread::sleep(frame_period - elapsed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_schedule_validates_all_screens_without_missing_resources() {
        let assets_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let intro = load_intro_rgba(&assets_dir);
        let save = SaveStore::open(PathBuf::from("/tmp/buus_sim_test_nonexistent.eep"));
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
        world.insert_resource(GameImage(frame));
        world.insert_resource(QaControlServer::default());
        world.insert_resource(QaInputOverride::default());
        world.insert_resource(DisplayViewport::default());
        world.insert_resource(NetCoop::offline());
        world.insert_resource(Soundtrack::new(
            assets_dir.clone(),
            Some(TITLE_SONG),
            options.music_volume,
        ));
        world.insert_resource(SfxLevel::from_option(options.sfx_volume));
        world.insert_resource(GameText::load(&assets_dir).expect("text loads"));
        world.insert_resource(MenuFlow::new(intro, options));
        world.insert_resource(save);
        world.insert_resource(SaveSelectFlow::default());
        world.insert_resource(FieldScene::load(&assets_dir).expect("field loads"));
        world.insert_resource(CutsceneFlow::load(&assets_dir).expect("cutscene loads"));
        world.insert_resource(PauseFlow::default());
        world.insert_resource(PauseArt::load(&assets_dir).expect("pause art loads"));
        world.insert_resource(CreditsFlow::default());
        world.insert_resource(SleepFlow::default());
        world.insert_resource(Screen::default());
        world.insert_resource(PlayerInput::default());
        world.insert_resource(
            bevy::input::ButtonInput::<bevy::input::keyboard::KeyCode>::default(),
        );
        world.init_resource::<Messages<PlaySfx>>();
        world.init_resource::<Messages<bevy::app::AppExit>>();

        let mut schedule = build_sim_schedule();
        for screen in [
            Screen::Menus,
            Screen::SaveSelect,
            Screen::Cutscene,
            Screen::Field,
            Screen::Pause,
            Screen::Credits,
            Screen::Sleep,
        ] {
            *world.resource_mut::<Screen>() = screen;
            schedule.run(&mut world);
        }
    }
}
