//! Persistent thin Bevy display, audio & input client (`buus-viewer`).
//!
//! Opens the 1280x720 window ONCE and stays open forever across simulation engine hot-reloads.
//! Owns window, GPU texture, keyboard/gamepad polling, AND full stereo Music + SFX playback!
//! Protocol over `/tmp/buus_sim_viewer.sock`:
//!   viewer -> sim: [u16 gba_input_bits, u16 ctrl_flags] (4 bytes, LE)
//!   sim -> viewer: [u32 width, u32 height, i32 song_or_neg1, u32 sfx_count,
//!                   u16 sfx_ids[sfx_count], u8 rgba[width * height * 4]] (LE)

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::message::MessageWriter;
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::PrimaryWindow;
use buus_fury_pc::display::{DisplayViewport, fit_camera_to_window, toggle_fullscreen};
use buus_fury_pc::gameplay::GameImage;
use buus_fury_pc::input::GameButton;
use buus_fury_pc::save::load_options;
use buus_fury_pc::save_screen::{SaveStore, default_save_path};
use buus_fury_pc::sfx::{PlaySfx, SfxLevel, play_sound_effects};
use buus_fury_pc::soundtrack::{Soundtrack, TITLE_SONG, update_soundtrack};

const DEFAULT_SOCK: &str = "/tmp/buus_sim_viewer.sock";
const FLAG_RELOAD_ASSETS: u16 = 1 << 0;

#[derive(Resource)]
struct ViewerSocket {
    listener: UnixListener,
    stream: Option<UnixStream>,
    sock_path: PathBuf,
    frame_buf: Vec<u8>,
    sfx_buf: Vec<u8>,
}

impl Drop for ViewerSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.sock_path);
    }
}

fn poll_viewer_keys(
    keys: &ButtonInput<KeyCode>,
    mouse: &ButtonInput<MouseButton>,
    gamepads: &Query<&Gamepad>,
) -> (u16, u16) {
    let mut bits = 0u16;
    if keys.any_pressed([KeyCode::ArrowUp, KeyCode::KeyW]) {
        bits |= GameButton::Up.mask();
    }
    if keys.any_pressed([KeyCode::ArrowDown, KeyCode::KeyS]) {
        bits |= GameButton::Down.mask();
    }
    if keys.any_pressed([KeyCode::ArrowLeft, KeyCode::KeyA]) {
        bits |= GameButton::Left.mask();
    }
    if keys.any_pressed([KeyCode::ArrowRight, KeyCode::KeyD]) {
        bits |= GameButton::Right.mask();
    }
    if keys.any_pressed([KeyCode::Space, KeyCode::KeyJ, KeyCode::KeyZ])
        || mouse.pressed(MouseButton::Left)
    {
        bits |= GameButton::A.mask();
    }
    if keys.any_pressed([KeyCode::KeyK, KeyCode::KeyX]) || mouse.pressed(MouseButton::Right) {
        bits |= GameButton::B.mask();
    }
    if keys.any_pressed([KeyCode::KeyQ, KeyCode::Tab]) {
        bits |= GameButton::L.mask();
    }
    if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight, KeyCode::KeyE]) {
        bits |= GameButton::R.mask();
    }
    if keys.any_pressed([KeyCode::KeyM, KeyCode::Backspace]) {
        bits |= GameButton::Select.mask();
    }
    if keys.any_pressed([KeyCode::Escape, KeyCode::Enter]) {
        bits |= GameButton::Start.mask();
    }
    for pad in gamepads.iter() {
        if pad.pressed(GamepadButton::DPadUp) {
            bits |= GameButton::Up.mask();
        }
        if pad.pressed(GamepadButton::DPadDown) {
            bits |= GameButton::Down.mask();
        }
        if pad.pressed(GamepadButton::DPadLeft) {
            bits |= GameButton::Left.mask();
        }
        if pad.pressed(GamepadButton::DPadRight) {
            bits |= GameButton::Right.mask();
        }
        if pad.pressed(GamepadButton::South) {
            bits |= GameButton::A.mask();
        }
        if pad.pressed(GamepadButton::East) {
            bits |= GameButton::B.mask();
        }
        if pad.pressed(GamepadButton::LeftTrigger) {
            bits |= GameButton::L.mask();
        }
        if pad.pressed(GamepadButton::RightTrigger) {
            bits |= GameButton::R.mask();
        }
        if pad.pressed(GamepadButton::Start) {
            bits |= GameButton::Start.mask();
        }
        if pad.pressed(GamepadButton::Select) {
            bits |= GameButton::Select.mask();
        }
    }
    let mut flags = 0u16;
    if keys.just_pressed(KeyCode::F5) {
        flags |= FLAG_RELOAD_ASSETS;
    }
    (bits, flags)
}

fn setup_viewer(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let image = Image::new(
        Extent3d {
            width: 426,
            height: 240,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        vec![0; 426 * 240 * 4],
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

#[allow(clippy::too_many_arguments)]
fn pump_sim_socket(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    gamepads: Query<&Gamepad>,
    mut sock: ResMut<ViewerSocket>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
    mut soundtrack: ResMut<Soundtrack>,
    mut sfx: MessageWriter<PlaySfx>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    // Always accept a freshly-started buus-sim (hot-swap without closing the window!).
    if let Ok((new_stream, _)) = sock.listener.accept() {
        let _ = new_stream.set_nonblocking(false);
        let _ = new_stream.set_read_timeout(Some(std::time::Duration::from_millis(2000)));
        let _ = new_stream.set_write_timeout(Some(std::time::Duration::from_millis(2000)));
        sock.stream = Some(new_stream);
        eprintln!("[buus-viewer] Connected to simulation engine (live hot-swap + audio ready)");
        if let Ok(mut win) = windows.single_mut() {
            win.title = "Buu's Fury - Live Split Viewer [CONNECTED]".to_string();
        }
    }

    let (bits, flags) = poll_viewer_keys(&keys, &mouse, &gamepads);
    let mut packet = [0u8; 4];
    packet[0..2].copy_from_slice(&bits.to_le_bytes());
    packet[2..4].copy_from_slice(&flags.to_le_bytes());

    let mut disconnected = false;
    let mut received: Option<(u32, u32)> = None;
    let mut song_id: Option<i32> = None;

    {
        let ViewerSocket {
            stream,
            frame_buf,
            sfx_buf,
            ..
        } = &mut *sock;
        if let Some(stream) = stream.as_mut() {
            if stream.write_all(&packet).is_err() {
                disconnected = true;
            } else {
                let mut hdr = [0u8; 16];
                match stream.read_exact(&mut hdr) {
                    Ok(()) => {
                        let w = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                        let h = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                        let song = i32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
                        let sfx_count = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
                        let sfx_len = usize::try_from(sfx_count)
                            .ok()
                            .and_then(|c| c.checked_mul(2))
                            .unwrap_or(0);
                        let expected = usize::try_from(w)
                            .ok()
                            .and_then(|ww| usize::try_from(h).ok().and_then(|hh| ww.checked_mul(hh)))
                            .and_then(|px| px.checked_mul(4))
                            .unwrap_or(0);
                        if expected > 0 && expected <= 16 * 1024 * 1024 && sfx_len <= 1024 {
                            sfx_buf.resize(sfx_len, 0);
                            frame_buf.resize(expected, 0);
                            let sfx_ok = sfx_len == 0 || stream.read_exact(sfx_buf).is_ok();
                            if sfx_ok && stream.read_exact(frame_buf).is_ok() {
                                received = Some((w, h));
                                song_id = Some(song);
                                for chunk in sfx_buf.as_chunks::<2>().0 {
                                    let id = u16::from_le_bytes(*chunk);
                                    sfx.write(PlaySfx(usize::from(id)));
                                }
                            } else {
                                disconnected = true;
                            }
                        } else {
                            disconnected = true;
                        }
                    }
                    Err(err)
                        if err.kind() == ErrorKind::WouldBlock
                            || err.kind() == ErrorKind::TimedOut => {}
                    Err(_) => disconnected = true,
                }
            }
        }
    }

    if let Some(song) = song_id {
        soundtrack.wanted = if song >= 0 {
            usize::try_from(song).ok()
        } else {
            None
        };
    }

    if let Some((w, h)) = received
        && let Some(mut target) = images.get_mut(&image.0)
    {
        // Zero-allocation buffer swap (avoids cloning 408 KB on every frame!)
        let mut next = std::mem::take(&mut sock.frame_buf);
        if let Some(prev) = target.data.as_mut() {
            std::mem::swap(prev, &mut next);
            sock.frame_buf = next;
            if target.texture_descriptor.size.width != w
                || target.texture_descriptor.size.height != h
            {
                target.texture_descriptor.size = Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                };
            }
        } else {
            buus_fury_pc::display::write_game_image(&mut target, w, h, next);
        }
    }

    if disconnected {
        sock.stream = None;
        eprintln!("[buus-viewer] Simulation engine reloading... holding window open");
        if let Ok(mut win) = windows.single_mut() {
            win.title = "Buu's Fury - Live Split Viewer [RELOADING SIM...]".to_string();
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut sock_path = PathBuf::from(DEFAULT_SOCK);
    let mut assets_dir = PathBuf::from("assets");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--sock" => {
                if let Some(p) = args.next() {
                    sock_path = PathBuf::from(p);
                }
            }
            "--assets" => {
                if let Some(p) = args.next() {
                    assets_dir = PathBuf::from(p);
                }
            }
            _ => {}
        }
    }
    let _ = std::fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path)?;
    listener.set_nonblocking(true)?;
    eprintln!(
        "[buus-viewer] Listening on {} (audio + live hot-swap enabled)",
        sock_path.display()
    );

    let save = SaveStore::open(default_save_path());
    let options = load_options(&save.image).unwrap_or_default();

    App::new()
        .add_plugins(
            DefaultPlugins
                .set(ImagePlugin::default_nearest())
                .set(AssetPlugin {
                    file_path: assets_dir.to_string_lossy().into_owned(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Buu's Fury - Live Split Viewer [WAITING FOR SIM]".to_string(),
                        resolution: (1280u32, 720u32).into(),
                        resizable: true,
                        ..default()
                    }),
                    ..default()
                }),
        )
        .insert_resource(DisplayViewport::default())
        .insert_resource(Soundtrack::new(
            assets_dir,
            Some(TITLE_SONG),
            options.music_volume,
        ))
        .insert_resource(SfxLevel::from_option(options.sfx_volume))
        .add_message::<PlaySfx>()
        .insert_resource(ViewerSocket {
            listener,
            stream: None,
            sock_path,
            frame_buf: Vec::new(),
            sfx_buf: Vec::new(),
        })
        .insert_resource(Time::<Fixed>::from_hz(60.0))
        .add_systems(Startup, setup_viewer)
        .add_systems(
            Update,
            (
                update_soundtrack,
                play_sound_effects,
                toggle_fullscreen,
                fit_camera_to_window,
            ),
        )
        .add_systems(FixedUpdate, pump_sim_socket)
        .run();
    Ok(())
}
