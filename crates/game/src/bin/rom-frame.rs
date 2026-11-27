use bevy::asset::RenderAssetUsages;
use bevy::audio::{AudioPlayer, PlaybackSettings};
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use buus_fury_pc::gba::indexed_pixels_to_rgba;
use std::error::Error;
use std::fs;
use std::path::Path;

#[derive(Resource)]
struct FrameData {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

#[derive(Resource)]
struct SequenceData {
    frames: Vec<Vec<u8>>,
    fps: f32,
}

#[derive(Resource)]
struct Playback {
    frames: Vec<Vec<u8>>,
    index: usize,
    looping: bool,
    timer: Timer,
    image: Handle<Image>,
}

#[derive(Resource, Default)]
struct AudioAssetPath(Option<String>);

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let mut audio_asset = None;
    let view_args = if let [mode, _dir, _fps, audio_flag, audio_path] = args.as_slice()
        && mode == "--sequence"
        && audio_flag == "--audio"
    {
        let audio_path = Path::new(audio_path).canonicalize()?;
        if !audio_path.is_file() {
            return Err("audio path is not a file".into());
        }
        let root = audio_path
            .parent()
            .ok_or("audio path has no parent directory")?
            .to_path_buf();
        let name = audio_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("audio filename is not valid UTF-8")?
            .to_string();
        audio_asset = Some((root, name));
        &args[..3]
    } else {
        args.as_slice()
    };
    let (title, width, height, rgba, sequence) = match view_args {
        [path] => {
            let (width, height, rgba) = decode_ppm(Path::new(path))?;
            (
                format!("Buu's Fury — ROM frame: {path}"),
                width,
                height,
                rgba,
                None,
            )
        }
        [mode, pixels_path, palette_path, width, height] if mode == "--indexed" => {
            let width = parse_dimension(width)?;
            let height = parse_dimension(height)?;
            let pixels = fs::read(pixels_path)?;
            let palette = fs::read(palette_path)?;
            let expected_pixels = width
                .checked_mul(height)
                .ok_or("image dimensions overflow")?;
            if pixels.len() != expected_pixels {
                return Err(format!(
                    "indexed image has {} pixels; {width}×{height} requires {expected_pixels}",
                    pixels.len()
                )
                .into());
            }
            let rgba = indexed_pixels_to_rgba(&pixels, &palette)?;
            (
                format!("Buu's Fury — indexed ROM asset: {pixels_path}"),
                width,
                height,
                rgba,
                None,
            )
        }
        [mode, dir, fps] if mode == "--sequence" => {
            let fps = fps.parse::<f32>()?;
            if !fps.is_finite() || fps <= 0.0 {
                return Err("sequence FPS must be positive".into());
            }
            let mut paths = fs::read_dir(dir)?
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("frame_") && name.ends_with(".ppm"))
                })
                .collect::<Vec<_>>();
            paths.sort();
            if paths.is_empty() {
                return Err("sequence directory has no frame_*.ppm files".into());
            }
            let mut frames = Vec::with_capacity(paths.len());
            let (width, height, first) = decode_ppm(&paths[0])?;
            frames.push(first);
            for path in paths.iter().skip(1) {
                let (w, h, rgba) = decode_ppm(path)?;
                if (w, h) != (width, height) {
                    return Err("sequence frames have inconsistent dimensions".into());
                }
                frames.push(rgba);
            }
            (
                format!(
                    "Buu's Fury — captured sequence ({} frames at {fps} fps)",
                    frames.len()
                ),
                width,
                height,
                frames[0].clone(),
                Some(SequenceData { frames, fps }),
            )
        }
        _ => {
            return Err(
                "usage: rom-frame <capture.ppm> | rom-frame --indexed <pixels.bin> <palette.bin> <width> <height> | rom-frame --sequence <frames-dir> <fps> [--audio <capture.wav>]".into(),
            );
        }
    };
    let asset_root = audio_asset.as_ref().map_or_else(
        || "assets".to_string(),
        |(root, _)| root.to_string_lossy().into_owned(),
    );
    let audio_asset = AudioAssetPath(audio_asset.map(|(_, name)| name));
    let mut app = App::new();
    app.insert_resource(FrameData {
        width,
        height,
        rgba,
    })
    .add_plugins(
        DefaultPlugins
            .set(ImagePlugin::default_nearest())
            .set(AssetPlugin {
                file_path: asset_root,
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title,
                    resolution: ((width * 3) as u32, (height * 3) as u32).into(),
                    resizable: false,
                    ..default()
                }),
                ..default()
            }),
    )
    .insert_resource(audio_asset)
    .add_systems(Startup, (setup, setup_audio));
    if let Some(sequence) = sequence {
        app.insert_resource(sequence)
            .add_systems(Update, advance_sequence);
    }
    app.run();
    Ok(())
}

fn setup_audio(mut commands: Commands, asset_server: Res<AssetServer>, path: Res<AudioAssetPath>) {
    if let Some(path) = path.0.as_ref() {
        commands.spawn((
            AudioPlayer::new(asset_server.load(path.clone())),
            PlaybackSettings::ONCE,
        ));
    }
}

fn parse_dimension(value: &str) -> Result<usize, Box<dyn Error>> {
    let dimension = value.parse::<usize>()?;
    if dimension == 0 {
        return Err("image dimensions must be positive".into());
    }
    Ok(dimension)
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    frame: Res<FrameData>,
    sequence: Option<Res<SequenceData>>,
    audio_asset: Res<AudioAssetPath>,
) {
    let image = Image::new(
        Extent3d {
            width: frame.width as u32,
            height: frame.height as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        frame.rgba.clone(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    let texture = images.add(image);
    if let Some(sequence) = sequence {
        commands.insert_resource(Playback {
            frames: sequence.frames.clone(),
            index: 0,
            looping: audio_asset.0.is_none(),
            timer: Timer::from_seconds(1.0 / sequence.fps, TimerMode::Repeating),
            image: texture.clone(),
        });
    }
    commands.spawn(Camera2d);
    commands.spawn((
        Sprite::from_image(texture),
        Transform::from_scale(Vec3::splat(3.0)),
    ));
}

fn advance_sequence(
    time: Res<Time>,
    mut playback: ResMut<Playback>,
    mut images: ResMut<Assets<Image>>,
) {
    if playback.timer.tick(time.delta()).just_finished() {
        let Some(index) = next_frame_index(playback.index, playback.frames.len(), playback.looping)
        else {
            return;
        };
        playback.index = index;
        if let Some(mut image) = images.get_mut(&playback.image) {
            image.data = Some(playback.frames[playback.index].clone());
        }
    }
}

fn next_frame_index(index: usize, frame_count: usize, looping: bool) -> Option<usize> {
    if index + 1 < frame_count {
        Some(index + 1)
    } else if looping && frame_count > 0 {
        Some(0)
    } else {
        None
    }
}

fn decode_ppm(path: &Path) -> Result<(usize, usize, Vec<u8>), Box<dyn Error>> {
    let data = fs::read(path)?;
    let mut position = 0;
    let magic = next_token(&data, &mut position)?;
    if magic != b"P6" {
        return Err("capture must be a binary P6 PPM".into());
    }
    let width = parse_token(next_token(&data, &mut position)?)?;
    let height = parse_token(next_token(&data, &mut position)?)?;
    if parse_token(next_token(&data, &mut position)?)? != 255 {
        return Err("capture PPM must use 8-bit channels".into());
    }
    if !data.get(position).is_some_and(u8::is_ascii_whitespace) {
        return Err("capture PPM header has no pixel separator".into());
    }
    position += 1;
    let rgb = &data[position..];
    if rgb.len() != width * height * 3 {
        return Err("capture PPM pixel data has the wrong size".into());
    }
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in rgb.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
    }
    Ok((width, height, rgba))
}

fn next_token<'a>(data: &'a [u8], position: &mut usize) -> Result<&'a [u8], Box<dyn Error>> {
    while data.get(*position).is_some_and(u8::is_ascii_whitespace) {
        *position += 1;
    }
    let start = *position;
    while data
        .get(*position)
        .is_some_and(|byte| !byte.is_ascii_whitespace())
    {
        *position += 1;
    }
    if start == *position {
        return Err("capture PPM header is truncated".into());
    }
    Ok(&data[start..*position])
}

fn parse_token(token: &[u8]) -> Result<usize, Box<dyn Error>> {
    Ok(std::str::from_utf8(token)?.parse()?)
}

#[cfg(test)]
mod tests {
    use super::next_frame_index;

    #[test]
    fn audio_synced_sequence_stops_on_its_last_frame() {
        assert_eq!(next_frame_index(2, 3, false), None);
    }

    #[test]
    fn silent_sequence_loops_back_to_its_first_frame() {
        assert_eq!(next_frame_index(2, 3, true), Some(0));
    }
}
