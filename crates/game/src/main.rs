use bevy::asset::RenderAssetUsages;
use bevy::audio::{AudioPlayer, PlaybackSettings};
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::{PrimaryWindow, WindowCloseRequested, WindowClosed};
use buus_fury_pc::bug_report::{
    BugOverlay, bug_overlay_closed, poll_bug_overlay_input, render_bug_overlay,
};
use buus_fury_pc::content::ContentBundle;
use buus_fury_pc::credits_screen::{CreditsFlow, render_credits, tick_credits};
use buus_fury_pc::cutscene_screen::{CutsceneFlow, render_cutscene, tick_cutscene};
use buus_fury_pc::display::{
    DisplayViewport, fit_camera_to_window, sync_non_field_image_size, toggle_aspect_mode,
    toggle_fullscreen,
};
use buus_fury_pc::field_screen::{FieldScene, render_field, tick_field};
use buus_fury_pc::game_text::GameText;
use buus_fury_pc::gameplay::GameImage;
use buus_fury_pc::hot_reload::{AssetHotReloader, tick_hot_reload};
use buus_fury_pc::launcher_byor::{
    ByorLauncherState, assets_are_ready, default_launcher_config_path, render_byor_launcher,
    setup_byor_screen, tick_byor_launcher,
};
use buus_fury_pc::gba::{FRAME_HEIGHT, FRAME_WIDTH, indexed_pixels_to_rgba};
use buus_fury_pc::map_render::{
    TILE_SIDE_PIXELS, VIEW_HEIGHT_PIXELS, VIEW_WIDTH_PIXELS, max_screenblock_scroll_tiles,
    render_circular_screenblock_viewport_rgb, render_screenblock_viewport_rgb,
};
use buus_fury_pc::menu_screen::{MenuFlow, render_menus, tick_menus};
use buus_fury_pc::net_coop::{NetCoop, default_host_bind_addr, tick_net_coop};
use buus_fury_pc::pause_screen::{PauseArt, PauseFlow, render_pause, tick_pause};
use buus_fury_pc::player_input::{PlayerInput, poll_game_input};
use buus_fury_pc::qa_control::{QaControlServer, QaInputOverride, tick_qa_control};
use buus_fury_pc::save::load_options;
use buus_fury_pc::save_screen::{
    SaveSelectFlow, SaveStore, default_save_path, render_save_select, tick_save_select,
};
use buus_fury_pc::screen::{
    Screen, on_credits, on_cutscene, on_field, on_menus, on_pause, on_save_select, on_sleep,
};
use buus_fury_pc::sfx::{PlaySfx, SfxLevel, play_sound_effects};
use buus_fury_pc::sleep_screen::{SleepFlow, render_sleep, tick_sleep};
use buus_fury_pc::soundtrack::{Soundtrack, TITLE_SONG, update_soundtrack};
use buus_fury_pc::updater::{UpdateChecker, render_update_banner, tick_update_checker};
use logmmo_discord::rpc::{DiscordRpcClient, PresenceUpdate, area_display_name};
use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

#[derive(Resource)]
struct DiscordRpcResource(DiscordRpcClient);

#[derive(Resource, Default)]
struct AudioAssetPath(Option<String>);

#[derive(Resource, Default)]
struct WindowCloseAudit(HashSet<Entity>);

#[derive(Resource)]
struct RomMapFrame {
    rgba: Vec<u8>,
    title: String,
    bundle: ContentBundle,
    map_key: (u8, u8, u8),
    component: usize,
    views: Vec<RomMapSelection>,
    offset: (u8, u8),
    max_offset: (u8, u8),
    tiles: Vec<u8>,
    palette: Vec<u8>,
    image: Option<Handle<Image>>,
}

type RomMapSelection = (u8, u8, u8, usize);

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mut intro = None;
    let mut audio_path = None;
    let mut map_view = None;
    let mut assets_dir = PathBuf::from("assets");
    let mut map_offset = (0, 0);
    let mut song = Some(TITLE_SONG);
    let mut coop_host: Option<String> = None;
    let mut coop_join: Option<String> = None;
    let mut coop_name = std::env::var("USER").unwrap_or_else(|_| "ZFighter".to_string());
    let mut coop_unlock_now = false;
    let mut coop_max_slots = buus_fury_pc::coop::MAX_COOP_PLAYERS;
    let mut coop_world = "World-1".to_string();
    let mut qa_control_addr: Option<String> = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--intro-indexed" => {
                let pixels_path = args.next().ok_or("--intro-indexed requires a pixel file")?;
                let palette_path = args.next().ok_or("--intro-indexed requires a palette file")?;
                let pixels = fs::read(pixels_path)?;
                let palette = fs::read(palette_path)?;
                if pixels.len() != FRAME_WIDTH * FRAME_HEIGHT {
                    return Err(format!(
                        "intro has {} pixels; {}x{} requires {}",
                        pixels.len(), FRAME_WIDTH, FRAME_HEIGHT, FRAME_WIDTH * FRAME_HEIGHT
                    ).into());
                }
                intro = Some(indexed_pixels_to_rgba(&pixels, &palette)?);
            }
            "--map" => {
                if map_view.is_some() {
                    return Err("--map may be provided only once".into());
                }
                let group = args.next().ok_or("--map requires a group")?.parse::<u8>()?;
                let area_id = args.next().ok_or("--map requires an area ID")?.parse::<u8>()?;
                let selector = args.next().ok_or("--map requires a selector")?.parse::<u8>()?;
                let component = args.next().ok_or("--map requires a component index")?.parse::<usize>()?;
                map_view = Some((group, area_id, selector, component));
            }
            "--song" => {
                song = Some(args.next().ok_or("--song requires a song number")?.parse::<usize>()?);
            }
            "--no-music" => song = None,
            "--assets" => {
                assets_dir = PathBuf::from(args.next().ok_or("--assets requires a directory")?);
            }
            "--map-offset" => {
                map_offset = (
                    args.next().ok_or("--map-offset requires X and Y tile offsets")?.parse::<u8>()?,
                    args.next().ok_or("--map-offset requires X and Y tile offsets")?.parse::<u8>()?,
                );
            }
            "--audio" => {
                let path = PathBuf::from(args.next().ok_or("--audio requires a WAV file")?).canonicalize()?;
                let filename = path.file_name().and_then(|name| name.to_str()).ok_or("audio filename is not valid UTF-8")?;
                audio_path = Some((path.parent().ok_or("audio file has no parent directory")?.to_path_buf(), filename.to_string()));
            }
            "--host" => {
                let addr = args.next().unwrap_or_else(default_host_bind_addr);
                coop_host = Some(addr);
            }
            "--join" => {
                let addr = args.next().ok_or("--join requires host:port (e.g. 192.168.1.10:7777)")?;
                coop_join = Some(addr);
            }
            "--name" => {
                coop_name = args.next().ok_or("--name requires a player name")?;
            }
            "--coop-unlock-now" => {
                coop_unlock_now = true;
            }
            "--max-slots" => {
                coop_max_slots = args
                    .next()
                    .ok_or("--max-slots requires a number (1..=5)")?
                    .parse::<usize>()?;
            }
            "--world" => {
                coop_world = args.next().ok_or("--world requires a world/channel name")?;
            }
            "--qa-control" => {
                qa_control_addr = Some(
                    args.next()
                        .ok_or("--qa-control requires bind addr (e.g. 127.0.0.1:7890)")?,
                );
            }
            _ => return Err("usage: buus-fury-pc [--assets <dir>] [--song <n> | --no-music] [--host <bind:port>] [--join <host:port>] [--name <player>] [--coop-unlock-now] [--map <group> <area-id> <selector> <component> [--map-offset <x> <y>]] [--intro-indexed <pixels.bin> <palette.bin>] [--audio <file.wav>]".into()),
        }
    }
    if map_view.is_some() && intro.is_some() {
        return Err("--map and --intro-indexed are separate modes".into());
    }
    if intro.is_none() && map_view.is_none() {
        let pixels = fs::read(assets_dir.join("title_intro.indexed"));
        let palette = fs::read(assets_dir.join("title_palette.bgr555"));
        intro = Some(match (pixels, palette) {
            (Ok(px), Ok(pal)) => indexed_pixels_to_rgba(&px, &pal)
                .unwrap_or_else(|_| vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4]),
            _ => vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
        });
    }
    let rom_map_frame = map_view
        .map(|(group, area_id, selector, component)| {
            let bundle = ContentBundle::load(&assets_dir.join("content"))?;
            let map = bundle
                .map(group, area_id, selector)
                .ok_or("map not found in the content bundle")?;
            component_screenblock(&bundle, map, component, (0, 0))?;
            let max_offset = component_scroll_limits(&bundle, map, component)?;
            let atlas = bundle.assemble_map_tiles(map)?;
            let palette = bundle
                .bg_palette()
                .ok_or("BG palette is not loaded")?
                .to_vec();
            let views = loaded_map_views(&bundle);
            if !views.contains(&(group, area_id, selector, component)) {
                return Err(
                    format!("map component {component} is not a loaded resource grid").into(),
                );
            }
            let mut frame = RomMapFrame {
                rgba: Vec::new(),
                title: format!(
                    "Buu's Fury — map ({group}, {area_id}, {selector}), component {component}"
                ),
                bundle,
                map_key: (group, area_id, selector),
                component,
                views,
                offset: (
                    map_offset.0.min(max_offset.0),
                    map_offset.1.min(max_offset.1),
                ),
                max_offset,
                tiles: atlas.bytes,
                palette,
                image: None,
            };
            frame.rgba = render_rom_map(&frame)?;
            Ok::<_, Box<dyn Error>>(frame)
        })
        .transpose()?;
    let asset_root = audio_path.as_ref().map_or_else(
        || "assets".to_string(),
        |(root, _)| root.to_string_lossy().into_owned(),
    );
    let audio_asset_path = AudioAssetPath(audio_path.map(|(_, filename)| filename));
    let (window_width, window_height, window_title) = match rom_map_frame.as_ref() {
        Some(frame) => (
            (VIEW_WIDTH_PIXELS * 3) as u32,
            (VIEW_HEIGHT_PIXELS * 3) as u32,
            frame.title.clone(),
        ),
        None => (
            1280u32,
            720u32,
            "Buu's Fury - PC Widescreen Remaster".to_string(),
        ),
    };
    let mut app = App::new();
    app.insert_resource(audio_asset_path)
        .insert_resource(WindowCloseAudit::default())
        .add_plugins(
            DefaultPlugins
                .set(ImagePlugin::default_nearest())
                .set(AssetPlugin {
                    file_path: asset_root,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: window_title,
                        resolution: (window_width, window_height).into(),
                        resizable: true,
                        ..default()
                    }),
                    ..default()
                }),
        )
        .add_systems(Startup, setup_audio)
        .add_systems(Update, report_window_close);
    if let Some(frame) = rom_map_frame {
        app.insert_resource(frame)
            .add_systems(Startup, setup_rom_map)
            .add_systems(Update, (pan_rom_map, cycle_rom_map_component).chain());
    } else if !assets_are_ready(&assets_dir) {
        let byor_state =
            ByorLauncherState::discover(assets_dir.clone(), default_launcher_config_path());
        app.insert_resource(DiscordRpcResource(DiscordRpcClient::spawn()))
            .insert_resource(byor_state)
            .add_systems(Startup, setup_byor_screen)
            .add_systems(
                Update,
                (tick_byor_launcher, render_byor_launcher, tick_discord_rpc).chain(),
            );
    } else {
        let save = SaveStore::open(default_save_path());
        // An unreadable or invalid options record falls back to the defaults (`options_load`).
        let options = load_options(&save.image).unwrap_or_default();
        if coop_host.is_some() && coop_join.is_some() {
            return Err("--host and --join cannot be used together".into());
        }
        let net_coop = if let Some(bind_addr) = coop_host {
            NetCoop::host_with_config(
                &bind_addr,
                coop_world,
                coop_max_slots,
                coop_name,
                coop_unlock_now,
            )?
        } else if let Some(server_addr) = coop_join {
            NetCoop::join(&server_addr, coop_name, None)?
        } else {
            NetCoop::offline()
        };
        buus_fury_pc::online_coop::spawn_session_probe();
        let qa_server = match qa_control_addr {
            Some(addr) => QaControlServer::bind(&addr)?,
            None => QaControlServer::default(),
        };
        app.insert_resource(qa_server)
            .insert_resource(QaInputOverride::default())
            .insert_resource(AssetHotReloader::new(assets_dir.clone()))
            .insert_resource(DisplayViewport::default())
            .insert_resource(net_coop)
            .insert_resource(Soundtrack::new(
                assets_dir.clone(),
                song,
                options.music_volume,
            ))
            .add_systems(Update, (update_soundtrack, tick_hot_reload))
            .add_systems(
                Update,
                (toggle_fullscreen, toggle_aspect_mode, fit_camera_to_window).chain(),
            )
            .add_message::<PlaySfx>()
            .add_systems(Update, play_sound_effects)
            .insert_resource(SfxLevel::from_option(options.sfx_volume))
            .insert_resource(GameText::load(&assets_dir)?)
            .insert_resource(MenuFlow::new(intro.unwrap_or_default(), options))
            .insert_resource(save)
            .insert_resource(SaveSelectFlow::default())
            .insert_resource(FieldScene::load(&assets_dir)?)
            .insert_resource(CutsceneFlow::load(&assets_dir)?)
            .insert_resource(PauseFlow::default())
            .insert_resource(PauseArt::load(&assets_dir)?)
            .insert_resource(CreditsFlow::default())
            .insert_resource(SleepFlow::default())
            .insert_resource(Screen::default())
            // Title flow, then save select, then the field after New Game or Continue.
            .insert_resource(PlayerInput::default())
            .insert_resource(BugOverlay::new(PathBuf::from("qa_bugs")))
            .insert_resource(UpdateChecker::default())
            .insert_resource(DiscordRpcResource(DiscordRpcClient::spawn()))
            .insert_resource(Time::<Fixed>::from_hz(60.0))
            .add_systems(Startup, setup_game)
            .add_systems(
                Update,
                (poll_bug_overlay_input, tick_update_checker, tick_discord_rpc),
            )
            .add_systems(
                FixedUpdate,
                (
                    tick_qa_control,
                    poll_game_input.run_if(bug_overlay_closed),
                    sync_non_field_image_size.run_if(bug_overlay_closed),
                    (tick_menus, render_menus, render_update_banner)
                        .chain()
                        .run_if(on_menus)
                        .run_if(bug_overlay_closed),
                    (tick_save_select, render_save_select)
                        .chain()
                        .run_if(on_save_select)
                        .run_if(bug_overlay_closed),
                    (tick_cutscene, render_cutscene)
                        .chain()
                        .run_if(on_cutscene)
                        .run_if(bug_overlay_closed),
                    (tick_field, tick_net_coop, render_field)
                        .chain()
                        .run_if(on_field)
                        .run_if(bug_overlay_closed),
                    (tick_pause, render_pause)
                        .chain()
                        .run_if(on_pause)
                        .run_if(bug_overlay_closed),
                    (tick_credits, render_credits)
                        .chain()
                        .run_if(on_credits)
                        .run_if(bug_overlay_closed),
                    (tick_sleep, render_sleep)
                        .chain()
                        .run_if(on_sleep)
                        .run_if(bug_overlay_closed),
                    render_bug_overlay,
                )
                    .chain(),
            );
    }
    app.run();
    Ok(())
}

fn tick_discord_rpc(
    mut rpc: ResMut<DiscordRpcResource>,
    screen: Option<Res<Screen>>,
    field: Option<Res<FieldScene>>,
) {
    let update = match (screen.as_deref(), field.as_deref()) {
        (Some(Screen::Menus | Screen::SaveSelect) | None, _) => PresenceUpdate::title_or_setup(),
        (Some(_), Some(scene)) => {
            let character = scene.leader_character_name();
            let is_ssj = scene.is_super_saiyan();
            let level = scene.player_level();
            let map = scene.map_key();
            let area = area_display_name(map.group, map.area_id);
            PresenceUpdate::in_game(character, is_ssj, level, &area)
        }
        (Some(_), None) => PresenceUpdate::title_or_setup(),
    };
    rpc.0.set_presence(update);
}

fn report_window_close(
    mut close_requests: MessageReader<WindowCloseRequested>,
    mut closed_windows: MessageReader<WindowClosed>,
    mut audit: ResMut<WindowCloseAudit>,
) {
    for close_request in close_requests.read() {
        audit.0.insert(close_request.window);
        eprintln!(
            "Buu's Fury received an OS window-close request for {:?}.",
            close_request.window
        );
    }
    for closed_window in closed_windows.read() {
        if audit.0.remove(&closed_window.window) {
            eprintln!(
                "Buu's Fury window {:?} closed after the OS close request.",
                closed_window.window
            );
        } else {
            eprintln!(
                "Buu's Fury window {:?} closed without an OS close-request event; check preceding Bevy/winit logs for the external cause.",
                closed_window.window
            );
        }
    }
}

fn setup_audio(mut commands: Commands, asset_server: Res<AssetServer>, path: Res<AudioAssetPath>) {
    if let Some(path) = path.0.as_ref() {
        commands.spawn((
            AudioPlayer::new(asset_server.load(path.clone())),
            PlaybackSettings::ONCE,
        ));
    }
}

fn setup_game(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let w = buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT.width;
    let h = buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT.height;
    let image = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        vec![0; (w * h * 4) as usize],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    let texture = images.add(image);
    commands.insert_resource(GameImage(texture.clone()));
    commands.spawn(Camera2d);
    commands.spawn((
        Sprite::from_image(texture),
        Transform::from_scale(Vec3::splat(3.0)),
    ));
}

fn setup_rom_map(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut frame: ResMut<RomMapFrame>,
) {
    let image = Image::new(
        Extent3d {
            width: VIEW_WIDTH_PIXELS as u32,
            height: VIEW_HEIGHT_PIXELS as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        frame.rgba.clone(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    let texture = images.add(image);
    frame.image = Some(texture.clone());
    commands.spawn(Camera2d);
    commands.spawn((
        Sprite::from_image(texture),
        Transform::from_scale(Vec3::splat(3.0)),
    ));
}

fn pan_rom_map(
    keys: Res<ButtonInput<KeyCode>>,
    mut frame: ResMut<RomMapFrame>,
    mut images: ResMut<Assets<Image>>,
) {
    let mut offset = frame.offset;
    if keys.just_pressed(KeyCode::ArrowLeft) {
        offset.0 = step_map_offset(offset.0, -1, frame.max_offset.0);
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        offset.0 = step_map_offset(offset.0, 1, frame.max_offset.0);
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        offset.1 = step_map_offset(offset.1, -1, frame.max_offset.1);
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        offset.1 = step_map_offset(offset.1, 1, frame.max_offset.1);
    }
    if offset == frame.offset {
        return;
    }
    frame.offset = offset;
    let Ok(rgba) = render_rom_map(&frame) else {
        return;
    };
    if let Some(mut image) = frame
        .image
        .as_ref()
        .and_then(|handle| images.get_mut(handle))
    {
        image.data = Some(rgba.clone());
        frame.rgba = rgba;
    }
}

fn cycle_rom_map_component(
    keys: Res<ButtonInput<KeyCode>>,
    mut frame: ResMut<RomMapFrame>,
    mut images: ResMut<Assets<Image>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let direction = if keys.just_pressed(KeyCode::PageDown) {
        1
    } else if keys.just_pressed(KeyCode::PageUp) {
        -1
    } else {
        return;
    };
    let Some(next) = next_view(&frame.views, frame.map_key, frame.component, direction) else {
        return;
    };
    frame.map_key = (next.0, next.1, next.2);
    frame.component = next.3;
    let (tiles, max_offset) = {
        let Some(map) = frame.bundle.map(next.0, next.1, next.2) else {
            return;
        };
        let Ok(atlas) = frame.bundle.assemble_map_tiles(map) else {
            return;
        };
        let Ok(max_offset) = component_scroll_limits(&frame.bundle, map, next.3) else {
            return;
        };
        (atlas.bytes, max_offset)
    };
    frame.tiles = tiles;
    frame.max_offset = max_offset;
    frame.offset = (0, 0);
    let Ok(rgba) = render_rom_map(&frame) else {
        return;
    };
    if let Some(mut image) = frame
        .image
        .as_ref()
        .and_then(|handle| images.get_mut(handle))
    {
        image.data = Some(rgba.clone());
        frame.rgba = rgba;
    }
    if let Ok(mut window) = windows.single_mut() {
        let (group, area_id, selector) = frame.map_key;
        window.title = format!(
            "Buu's Fury — map ({group}, {area_id}, {selector}), component {}",
            frame.component
        );
    }
}

fn next_view(
    views: &[RomMapSelection],
    current_map: (u8, u8, u8),
    current_component: usize,
    direction: i8,
) -> Option<RomMapSelection> {
    let current = (
        current_map.0,
        current_map.1,
        current_map.2,
        current_component,
    );
    let index = views.iter().position(|view| *view == current)?;
    let next = (index as isize + isize::from(direction)).rem_euclid(views.len() as isize);
    views.get(next as usize).copied()
}

fn loaded_map_views(bundle: &ContentBundle) -> Vec<RomMapSelection> {
    bundle
        .manifest
        .maps
        .iter()
        .flat_map(|map| {
            map.descriptor
                .components
                .iter()
                .filter(|component| {
                    component_screenblock(bundle, map, component.index, (0, 0)).is_ok()
                        && bundle.assemble_map_tiles(map).is_ok()
                })
                .map(|component| (map.group, map.area_id, map.selector, component.index))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn step_map_offset(offset: u8, direction: i8, max_offset: u8) -> u8 {
    (i16::from(offset) + i16::from(direction)).clamp(0, i16::from(max_offset)) as u8
}

fn component_screenblock(
    bundle: &ContentBundle,
    map: &buus_fury_pc::content::AreaMap,
    component_index: usize,
    offset: (usize, usize),
) -> Result<Vec<u8>, Box<dyn Error>> {
    let component = map
        .descriptor
        .components
        .iter()
        .find(|component| component.index == component_index)
        .ok_or("map component is missing")?;
    if component.kind == "resource_grid" {
        Ok(bundle.compose_resource_grid_window(map, component_index, offset.0, offset.1)?)
    } else {
        Ok(
            bundle.compose_component_window(
                map,
                component_index,
                offset.0 as u8,
                offset.1 as u8,
            )?,
        )
    }
}

fn component_scroll_limits(
    bundle: &ContentBundle,
    map: &buus_fury_pc::content::AreaMap,
    component_index: usize,
) -> Result<(u8, u8), Box<dyn Error>> {
    let component = map
        .descriptor
        .components
        .iter()
        .find(|component| component.index == component_index)
        .ok_or("map component is missing")?;
    if component.kind != "resource_grid" {
        let screenblock = bundle.compose_component_window(map, component_index, 0, 0)?;
        return Ok(max_screenblock_scroll_tiles(&screenblock)?);
    }

    let dimensions = bundle.resource_grid_dimensions(map, component_index)?;
    Ok(grid_scroll_limits(
        dimensions,
        map.descriptor.dimensions_raw,
    ))
}

fn grid_scroll_limits(grid_dimensions: [u8; 2], area_dimensions: [u16; 2]) -> (u8, u8) {
    let grid_width_tiles = usize::from(grid_dimensions[0]) * 32;
    let grid_height_tiles = usize::from(grid_dimensions[1]) * 32;
    let area_width_tiles =
        usize::from(area_dimensions[0]).saturating_sub(VIEW_WIDTH_PIXELS) / TILE_SIDE_PIXELS;
    let area_height_tiles =
        usize::from(area_dimensions[1]).saturating_sub(VIEW_HEIGHT_PIXELS) / TILE_SIDE_PIXELS;
    (
        grid_width_tiles
            .saturating_sub(VIEW_WIDTH_PIXELS / TILE_SIDE_PIXELS)
            .min(area_width_tiles)
            .min(u8::MAX as usize) as u8,
        grid_height_tiles
            .saturating_sub(VIEW_HEIGHT_PIXELS / TILE_SIDE_PIXELS)
            .min(area_height_tiles)
            .min(u8::MAX as usize) as u8,
    )
}

fn render_rom_map(frame: &RomMapFrame) -> Result<Vec<u8>, Box<dyn Error>> {
    let (group, area_id, selector) = frame.map_key;
    let map = frame
        .bundle
        .map(group, area_id, selector)
        .ok_or("map not found in the content bundle")?;
    let is_grid =
        map.descriptor.components.iter().any(|component| {
            component.index == frame.component && component.kind == "resource_grid"
        });
    let global_offset = (usize::from(frame.offset.0), usize::from(frame.offset.1));
    let screenblock = component_screenblock(&frame.bundle, map, frame.component, global_offset)?;
    let viewport_offset = if is_grid {
        (global_offset.0 % 32, global_offset.1 % 32)
    } else {
        global_offset
    };
    let render_viewport = if is_grid {
        render_circular_screenblock_viewport_rgb
    } else {
        render_screenblock_viewport_rgb
    };
    let rgb = render_viewport(
        &screenblock,
        &frame.tiles,
        &frame.palette,
        viewport_offset.0 * 8,
        viewport_offset.1 * 8,
    )?;
    Ok(rgb
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{RomMapSelection, grid_scroll_limits, next_view, step_map_offset};

    #[test]
    fn map_offset_stops_at_loaded_screenblock_edges() {
        assert_eq!(step_map_offset(0, -1, 2), 0);
        assert_eq!(step_map_offset(2, 1, 2), 2);
        assert_eq!(step_map_offset(1, 1, 2), 2);
        assert_eq!(step_map_offset(1, 1, 12), 2);
    }

    #[test]
    fn map_view_navigation_wraps_across_loaded_area_components() {
        let views: [RomMapSelection; 3] = [(0, 1, 6, 3), (4, 1, 1, 0), (4, 1, 1, 2)];
        assert_eq!(next_view(&views, (0, 1, 6), 3, -1), Some((4, 1, 1, 2)));
        assert_eq!(next_view(&views, (4, 1, 1), 2, 1), Some((0, 1, 6, 3)));
        assert_eq!(next_view(&views, (4, 1, 1), 0, 1), Some((4, 1, 1, 2)));
        assert_eq!(next_view(&views, (8, 8, 8), 0, 1), None);
        assert_eq!(next_view(&[], (0, 1, 6), 3, 1), None);
    }

    #[test]
    fn grid_scroll_limits_respect_both_area_extent_and_chunk_grid() {
        assert_eq!(grid_scroll_limits([4, 2], [753, 257]), (64, 12));
        assert_eq!(grid_scroll_limits([1, 1], [1, 1]), (0, 0));
        assert_eq!(grid_scroll_limits([4, 2], [320, 180]), (10, 2));
    }
}
