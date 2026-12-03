//! Window display: fullscreen toggle (F11), aspect mode toggle (F10), and dynamic PC widescreen
//! or native GBA integer scaling.
//!
//! The frame sprite is spawned at [`SPRITE_SCALE`]. The camera's orthographic scale is set so that
//! every logical world pixel becomes a whole number of physical screen pixels (the largest that
//! fits the window). In [`DisplayAspectMode::Widescreen`] (default), the logical viewport expands
//! to match the PC window's aspect ratio at crisp integer pixel scaling (e.g. `426x240` at 16:9),
//! while [`DisplayAspectMode::NativeGba`] keeps the original `240x160` framing.

use bevy::prelude::*;
use bevy::render::render_resource::Extent3d;
use bevy::window::{MonitorSelection, PrimaryWindow, WindowMode};
use buus_formats::field_camera::{
    FieldViewport, GBA_VIEWPORT, WIDESCREEN_16_9_HEIGHT, WIDESCREEN_16_9_VIEWPORT,
};

/// The scale the frame sprite is spawned at, so one sprite pixel is three world units.
pub const SPRITE_SCALE: f32 = 3.0;

/// Active framing mode for the PC display.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum DisplayAspectMode {
    /// Responsive PC widescreen (16:9 default `426x240`, expanding cleanly to the window aspect
    /// ratio with crisp integer pixel scaling).
    #[default]
    Widescreen,
    /// Original GBA `240x160` framing with integer letterboxing.
    NativeGba,
}

/// Live Bevy resource tracking the active logical viewport and integer pixel zoom.
#[derive(Resource, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DisplayViewport {
    pub mode: DisplayAspectMode,
    pub viewport: FieldViewport,
    pub zoom: u32,
}

impl Default for DisplayViewport {
    fn default() -> Self {
        Self {
            mode: DisplayAspectMode::Widescreen,
            viewport: WIDESCREEN_16_9_VIEWPORT,
            zoom: 3,
        }
    }
}

/// The largest whole number of screen pixels per native pixel that fits the window, at least 1.
#[must_use]
pub fn integer_zoom(
    window_width: u32,
    window_height: u32,
    frame_width: u32,
    frame_height: u32,
) -> u32 {
    if frame_width == 0 || frame_height == 0 {
        return 1;
    }
    (window_width / frame_width)
        .min(window_height / frame_height)
        .max(1)
}

/// Computes the logical [`FieldViewport`] and whole-number pixel zoom for `window_width x
/// window_height` under `mode`.
///
/// In [`DisplayAspectMode::Widescreen`], chooses the largest integer zoom targeting the
/// `WIDESCREEN_16_9_HEIGHT` (240px) vertical resolution (falling back to 1x on small windows),
/// then derives an integer-aligned logical viewport covering the full window aspect ratio.
#[must_use]
pub fn resolve_display_viewport(
    window_width: u32,
    window_height: u32,
    mode: DisplayAspectMode,
) -> (FieldViewport, u32) {
    match mode {
        DisplayAspectMode::NativeGba => {
            let zoom = integer_zoom(
                window_width,
                window_height,
                GBA_VIEWPORT.width,
                GBA_VIEWPORT.height,
            );
            (GBA_VIEWPORT, zoom)
        }
        DisplayAspectMode::Widescreen => {
            if window_width == 0 || window_height == 0 {
                return (WIDESCREEN_16_9_VIEWPORT, 1);
            }
            let zoom = (window_height / WIDESCREEN_16_9_HEIGHT).max(1);
            let logical_width = (window_width / zoom).max(GBA_VIEWPORT.width);
            let logical_height = (window_height / zoom).max(GBA_VIEWPORT.height);
            (FieldViewport::new(logical_width, logical_height), zoom)
        }
    }
}

/// The orthographic scale that shows `zoom` screen pixels per native pixel for a sprite spawned
/// at [`SPRITE_SCALE`]. Larger scale means more world units per screen pixel, so it zooms out.
#[must_use]
pub fn camera_scale(zoom: u32) -> f32 {
    let zoom = u16::try_from(zoom).unwrap_or(u16::MAX);
    SPRITE_SCALE / f32::from(zoom.max(1))
}

/// Writes an RGBA frame of `width x height` into `image`, resizing the GPU texture extent
/// cleanly whenever the viewport dimensions change (e.g. `426x240` widescreen field <-> `240x160`
/// menus).
pub fn write_game_image(image: &mut Image, width: u32, height: u32, rgba: Vec<u8>) {
    if image.texture_descriptor.size.width != width
        || image.texture_descriptor.size.height != height
    {
        image.texture_descriptor.size = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
    }
    image.data = Some(rgba);
}

/// Ensures non-field screens (which still render 240x160) have a matching `GameImage` extent
/// after returning from the widescreen field.
pub fn sync_non_field_image_size(
    screen: Res<crate::screen::Screen>,
    image: Res<crate::gameplay::GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    if matches!(
        *screen,
        crate::screen::Screen::Menus
            | crate::screen::Screen::SaveSelect
            | crate::screen::Screen::Field
            | crate::screen::Screen::Cutscene
            | crate::screen::Screen::Pause
    ) {
        return;
    }
    let w = u32::try_from(buus_formats::gba::FRAME_WIDTH).unwrap_or(240);
    let h = u32::try_from(buus_formats::gba::FRAME_HEIGHT).unwrap_or(160);
    if let Some(mut target) = images.get_mut(&image.0)
        && (target.texture_descriptor.size.width != w || target.texture_descriptor.size.height != h)
    {
        target.texture_descriptor.size = Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        target.data = Some(vec![0; (w * h * 4) as usize]);
    }
}

/// F11 switches the primary window between windowed and borderless fullscreen.
pub fn toggle_fullscreen(
    keys: Res<ButtonInput<KeyCode>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    if !keys.just_pressed(KeyCode::F11) {
        return;
    }
    for mut window in &mut windows {
        window.mode = match window.mode {
            WindowMode::Windowed => WindowMode::BorderlessFullscreen(MonitorSelection::Current),
            _ => WindowMode::Windowed,
        };
    }
}

/// F10 toggles between [`DisplayAspectMode::Widescreen`] and [`DisplayAspectMode::NativeGba`],
/// except on the Title/Menu screen while an auto-update banner claims F10.
pub fn toggle_aspect_mode(
    keys: Res<ButtonInput<KeyCode>>,
    viewport: Option<ResMut<DisplayViewport>>,
    screen: Option<Res<crate::screen::Screen>>,
    checker: Option<Res<crate::updater::UpdateChecker>>,
) {
    if !keys.just_pressed(KeyCode::F10) {
        return;
    }
    let menu_claims_f10 = screen
        .as_deref()
        .is_none_or(|s| *s == crate::screen::Screen::Menus)
        && checker.as_ref().is_some_and(|c| c.wants_f10());
    if menu_claims_f10 {
        return;
    }
    if let Some(mut state) = viewport {
        state.mode = match state.mode {
            DisplayAspectMode::Widescreen => DisplayAspectMode::NativeGba,
            DisplayAspectMode::NativeGba => DisplayAspectMode::Widescreen,
        };
    }
}

/// Keeps the camera cleanly fitted to the actual active `GameImage` texture dimensions (zero
/// clipping in windowed or fullscreen on any aspect ratio) without ever mutating simulation state.
pub fn fit_camera_to_window(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cameras: Query<&mut Projection, With<Camera2d>>,
    mut viewport_res: Option<ResMut<DisplayViewport>>,
    image: Option<Res<crate::gameplay::GameImage>>,
    images: Option<Res<Assets<Image>>>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    // Bevy's OrthographicProjection operates in logical window pixels, not Retina physical pixels.
    let win_w = window.width().round().max(1.0);
    let win_h = window.height().round().max(1.0);

    // Keep the simulation's logical viewport locked to 16:9 (426x240) or Native GBA (240x160)
    // so toggling fullscreen/windowed NEVER alters gameplay camera bounds or entity positions.
    if let Some(ref mut state) = viewport_res {
        state.viewport = match state.mode {
            DisplayAspectMode::Widescreen => WIDESCREEN_16_9_VIEWPORT,
            DisplayAspectMode::NativeGba => GBA_VIEWPORT,
        };
        state.zoom = integer_zoom(
            win_w as u32,
            win_h as u32,
            state.viewport.width,
            state.viewport.height,
        );
    }

    // Fit the ACTUAL rendered GameImage texture cleanly edge-to-edge (aspect-preserving, zero clipping).
    let (frame_w, frame_h) = image
        .and_then(|img_res| {
            images.as_deref().and_then(|assets| {
                assets.get(&img_res.0).map(|img| {
                    (
                        img.texture_descriptor.size.width.max(1) as f32,
                        img.texture_descriptor.size.height.max(1) as f32,
                    )
                })
            })
        })
        .unwrap_or((
            WIDESCREEN_16_9_VIEWPORT.width as f32,
            WIDESCREEN_16_9_VIEWPORT.height as f32,
        ));
    let fit_scale = ((frame_w * SPRITE_SCALE) / win_w).max((frame_h * SPRITE_SCALE) / win_h);
    for mut projection in &mut cameras {
        if let Projection::Orthographic(ortho) = &mut *projection
            && (ortho.scale - fit_scale).abs() > 1e-4
        {
            ortho.scale = fit_scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_size_sets_the_largest_whole_zoom() {
        assert_eq!(
            integer_zoom(720, 480, 240, 160),
            3,
            "the default window is 3x"
        );
        assert_eq!(
            integer_zoom(1920, 1080, 240, 160),
            6,
            "1080p is 6x, height-limited"
        );
        assert_eq!(
            integer_zoom(2560, 1440, 240, 160),
            9,
            "1440p is 9x, height-limited"
        );
    }

    #[test]
    fn a_window_smaller_than_the_frame_still_shows_1x() {
        assert_eq!(integer_zoom(100, 80, 240, 160), 1);
        assert_eq!(integer_zoom(0, 0, 240, 160), 1);
    }

    #[test]
    fn a_zero_sized_frame_is_treated_as_1x() {
        assert_eq!(integer_zoom(1920, 1080, 0, 160), 1);
    }

    #[test]
    fn the_default_window_keeps_the_camera_at_its_original_scale() {
        assert!((camera_scale(3) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_higher_zoom_makes_the_camera_scale_smaller() {
        assert!(camera_scale(6) < camera_scale(3));
        assert!((camera_scale(6) - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn widescreen_viewport_scales_cleanly_at_1080p_720p_and_1440p() {
        assert_eq!(
            resolve_display_viewport(1280, 720, DisplayAspectMode::Widescreen),
            (FieldViewport::new(426, 240), 3)
        );
        assert_eq!(
            resolve_display_viewport(1920, 1080, DisplayAspectMode::Widescreen),
            (FieldViewport::new(480, 270), 4)
        );
        assert_eq!(
            resolve_display_viewport(2560, 1440, DisplayAspectMode::Widescreen),
            (FieldViewport::new(426, 240), 6)
        );
        assert_eq!(
            resolve_display_viewport(1920, 1080, DisplayAspectMode::NativeGba),
            (GBA_VIEWPORT, 6)
        );
    }
}
