//! Development viewer: plays a captured GBA field frame with the reconstructed movement, camera, and
//! actor animation. It reads emulator captures and, optionally, the ROM (for actor frames) and a
//! content bundle (for the streamed map), so it is a verification tool, not part of the game.

use bevy::asset::RenderAssetUsages;
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use buus_fury_pc::captured_gameplay::{CapturedGameplay, update_captured_image};
use buus_fury_pc::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use buus_fury_pc::input::GameInput;
use buus_fury_pc::player_input::{PlayerInput, poll_game_input};
use std::error::Error;
use std::path::PathBuf;

const USAGE: &str = "usage: capture-viewer <capture-dir> [--actor-slot <oam-slot>] [--rom <rom.gba>] [--content-bundle <bundle-dir>]";

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let capture = PathBuf::from(args.next().ok_or(USAGE)?);
    let mut actor_slot = 11_usize;
    let mut rom = None;
    let mut content_bundle = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--actor-slot" => actor_slot = args.next().ok_or(USAGE)?.parse()?,
            "--rom" => rom = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--content-bundle" => content_bundle = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            _ => return Err(USAGE.into()),
        }
    }
    let scene = CapturedGameplay::load_with_content(
        &capture,
        actor_slot,
        rom.as_deref(),
        content_bundle.as_deref(),
    )?;

    App::new()
        .add_plugins(
            DefaultPlugins
                .set(ImagePlugin::default_nearest())
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Buu's Fury — capture viewer".to_string(),
                        resolution: ((FRAME_WIDTH * 3) as u32, (FRAME_HEIGHT * 3) as u32).into(),
                        resizable: false,
                        ..default()
                    }),
                    ..default()
                }),
        )
        .insert_resource(scene)
        .insert_resource(PlayerInput::default())
        .insert_resource(Time::<Fixed>::from_hz(60.0))
        .add_systems(Startup, setup)
        .add_systems(FixedUpdate, (poll_game_input, update).chain())
        .run();
    Ok(())
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut scene: ResMut<CapturedGameplay>,
) {
    let Ok(frame) = scene.tick(&GameInput::default()) else {
        eprintln!("Could not render the captured scene.");
        return;
    };
    let image = Image::new(
        Extent3d {
            width: FRAME_WIDTH as u32,
            height: FRAME_HEIGHT as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        frame,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    let texture = images.add(image);
    scene.set_image(texture.clone());
    commands.spawn(Camera2d);
    commands.spawn((
        Sprite::from_image(texture),
        Transform::from_scale(Vec3::splat(3.0)),
    ));
}

fn update(
    input: Res<PlayerInput>,
    mut scene: ResMut<CapturedGameplay>,
    mut images: ResMut<Assets<Image>>,
) {
    update_captured_image(&input, &mut scene, &mut images);
}
