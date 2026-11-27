//! Field camera recovered from per-frame oracle traces of the Snake Way field.
//!
//! The camera lives at the start of the IWRAM map state (`0x030019a4`) as two
//! 22.10 fixed-point words, and the map state stores its clamp limits at
//! `+0x9c` (X in the low halfword, Y in the high halfword). Each frame, after
//! the player moves, the camera eases toward a target offset from the player's
//! integer pixel position. BG scroll registers are written from the previous
//! frame's camera. See `analysis/dynamic-trace/camera.md`.

/// Fractional bits of the camera fixed-point words.
const CAMERA_FRACTION_BITS: u32 = 10;

/// The camera limits of a map from its descriptor's `dimensions_raw` (`+8`, `+10`): the width and
/// height minus one, in pixels. `0x0800953E` stores them at `ctx + 0x9C` and `ctx + 0x9E`, and
/// `0x080094F0` clamps the camera to `[0, limit]` on each axis. The view size is not subtracted.
/// Emulator (`gba-oracle --watch 0x03001A40`): (1, 1, 1) 753 x 257 gives (752, 256), (1, 12, 1)
/// 89 x 185 gives (88, 184), (1, 17, 1) 161 x 241 gives (160, 240), (3, 1, 1) 401 x 81 gives (400, 80).
#[must_use]
pub fn map_limits(dimensions: [u16; 2]) -> (i32, i32) {
    (
        i32::from(dimensions[0]).max(1) - 1,
        i32::from(dimensions[1]).max(1) - 1,
    )
}

/// Player pixel X minus this is the camera X target.
const TARGET_OFFSET_X: i32 = 112;
/// Player pixel Y minus this is the camera Y target.
const TARGET_OFFSET_Y: i32 = 80;
/// X eases by `(target - camera) * 3 >> 6` per frame.
const EASE_X: (i32, u32) = (3, 6);
/// Y eases by `(target - camera) * 9 >> 7` per frame.
const EASE_Y: (i32, u32) = (9, 7);
/// Just under 0.4 in 16.16 fixed point.
const PARALLAX_TWO_FIFTHS: i32 = 0x6666;
/// Just under 0.2 in 16.16 fixed point.
const PARALLAX_ONE_FIFTH: i32 = 0x3333;
const PARALLAX_ONE: i32 = 0x1_0000;

/// Camera state in the game's fixed-point units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldCamera {
    pub x: i32,
    pub y: i32,
    pub limit_x: i32,
    pub limit_y: i32,
}

impl FieldCamera {
    /// Builds the camera from the map-state words: X, Y, and the packed limits.
    #[must_use]
    pub fn from_map_state(x: i32, y: i32, packed_limits: u32) -> Self {
        Self {
            x,
            y,
            limit_x: i32::from(packed_limits as u16),
            limit_y: i32::from((packed_limits >> 16) as u16),
        }
    }

    /// Integer pixel position of the camera (what the BG0 scroll register shows).
    #[must_use]
    pub fn pixels(self) -> (i32, i32) {
        (
            self.x >> CAMERA_FRACTION_BITS,
            self.y >> CAMERA_FRACTION_BITS,
        )
    }

    /// Eases the camera toward the player, given the actor's 24.8 world position.
    pub fn follow(&mut self, player_x: i32, player_y: i32) {
        self.x = ease_axis(self.x, player_x, TARGET_OFFSET_X, EASE_X, self.limit_x);
        self.y = ease_axis(self.y, player_y, TARGET_OFFSET_Y, EASE_Y, self.limit_y);
    }
}

/// A camera pan a script pushes (accessor 50, `FUN_08001FE4` -> `FUN_08007858`). The camera moves
/// from where it is toward a point in whole pixels, scaled by `0x400` (the camera's own units). Its
/// length is `(max(|dx|, |dy|) / count) >> 10) + 1` frames, and each frame moves the camera by the
/// axis delta divided by that length. The last frame sets the target (**confirmed** by the
/// emulator: the pan to (32, 112) with count 1 takes 113 frames at 1014 units a frame; the snap on
/// the last frame is **inferred**).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraPan {
    target_x: i32,
    target_y: i32,
    step_x: i32,
    step_y: i32,
    frames_left: u32,
}

impl CameraPan {
    /// Plans a pan from `camera` to `target_pixels` over `count` (the original's speed operand). A
    /// count below 1 is planned as 1 (**open**: the original's divide by zero is not decoded).
    #[must_use]
    pub fn new(camera: FieldCamera, target_pixels: (i32, i32), count: i32) -> Self {
        let target_x = target_pixels.0 << CAMERA_FRACTION_BITS;
        let target_y = target_pixels.1 << CAMERA_FRACTION_BITS;
        let delta_x = i64::from(target_x) - i64::from(camera.x);
        let delta_y = i64::from(target_y) - i64::from(camera.y);
        let largest = delta_x.abs().max(delta_y.abs());
        let count = i64::from(count.max(1));
        let frames = ((largest / count) >> CAMERA_FRACTION_BITS) + 1;
        let frames = u32::try_from(frames).unwrap_or(u32::MAX);
        let divisor = i64::from(frames);
        Self {
            target_x,
            target_y,
            step_x: i32::try_from(delta_x / divisor).unwrap_or(0),
            step_y: i32::try_from(delta_y / divisor).unwrap_or(0),
            frames_left: frames,
        }
    }

    /// Frames the pan takes, including the frame that sets the target.
    #[must_use]
    pub fn frames(&self) -> u32 {
        self.frames_left
    }

    /// Runs one frame of the pan on `camera`. Returns true while the pan still runs after this
    /// frame, and false once it has reached its target (and on every call after that).
    pub fn step(&mut self, camera: &mut FieldCamera) -> bool {
        if self.frames_left == 0 {
            return false;
        }
        self.frames_left -= 1;
        if self.frames_left == 0 {
            camera.x = self.target_x;
            camera.y = self.target_y;
            return false;
        }
        camera.x += self.step_x;
        camera.y += self.step_y;
        true
    }
}

fn ease_axis(
    camera: i32,
    player: i32,
    offset: i32,
    (numerator, shift): (i32, u32),
    limit: i32,
) -> i32 {
    let target = ((player >> 8) - offset) << CAMERA_FRACTION_BITS;
    let eased = camera + (((target - camera) * numerator) >> shift);
    eased.clamp(0, limit.max(0) << CAMERA_FRACTION_BITS)
}

/// Per-layer parallax factors in 16.16 fixed point, `(horizontal, vertical)`.
///
/// Measured on the Snake Way field (map descriptor `0x0829b494`); other maps
/// may use different factors.
const LAYER_PARALLAX: [(i32, i32); 4] = [
    (PARALLAX_ONE, PARALLAX_ONE),
    (PARALLAX_ONE, PARALLAX_ONE),
    (PARALLAX_TWO_FIFTHS, PARALLAX_TWO_FIFTHS),
    (PARALLAX_ONE_FIFTH, PARALLAX_TWO_FIFTHS),
];

/// Scroll contribution of `camera_pixels` for one BG layer, before the layer's base offset.
#[must_use]
pub fn layer_scroll(layer: usize, camera_pixels: (i32, i32)) -> (i32, i32) {
    let (horizontal, vertical) = LAYER_PARALLAX
        .get(layer)
        .copied()
        .unwrap_or((PARALLAX_ONE, PARALLAX_ONE));
    (
        (camera_pixels.0 * horizontal) >> 16,
        (camera_pixels.1 * vertical) >> 16,
    )
}

/// Native GBA viewport width in world pixels.
pub const GBA_VIEWPORT_WIDTH: u32 = 240;
/// Native GBA viewport height in world pixels.
pub const GBA_VIEWPORT_HEIGHT: u32 = 160;
/// Default PC 16:9 widescreen viewport width in world pixels (`426x240`).
pub const WIDESCREEN_16_9_WIDTH: u32 = 426;
/// Default PC 16:9 widescreen viewport height in world pixels (`426x240`).
pub const WIDESCREEN_16_9_HEIGHT: u32 = 240;

/// Native GBA 240x160 viewport preset.
pub const GBA_VIEWPORT: FieldViewport = FieldViewport {
    width: GBA_VIEWPORT_WIDTH,
    height: GBA_VIEWPORT_HEIGHT,
};

/// Default PC 16:9 widescreen 426x240 viewport preset.
pub const WIDESCREEN_16_9_VIEWPORT: FieldViewport = FieldViewport {
    width: WIDESCREEN_16_9_WIDTH,
    height: WIDESCREEN_16_9_HEIGHT,
};

/// Active camera viewport dimensions in world pixels (arbitrary PC widescreen or native GBA).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FieldViewport {
    pub width: u32,
    pub height: u32,
}

impl Default for FieldViewport {
    fn default() -> Self {
        WIDESCREEN_16_9_VIEWPORT
    }
}

impl FieldViewport {
    /// Constructs a viewport with dimensions clamped to at least `1x1` world pixels.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width: if width == 0 { 1 } else { width },
            height: if height == 0 { 1 } else { height },
        }
    }

    /// Derives a responsive viewport matching the window's aspect ratio at `base_height` world
    /// pixels (e.g. `240` for 16:9 PC widescreen -> `426x240` at 1920x1080, `240x160` for GBA).
    #[must_use]
    pub fn from_window_aspect(window_width: u32, window_height: u32, base_height: u32) -> Self {
        let height = base_height.max(1);
        if window_width == 0 || window_height == 0 {
            return Self::new(GBA_VIEWPORT_WIDTH, height);
        }
        let scaled_width = (u64::from(height) * u64::from(window_width)) / u64::from(window_height);
        let width = u32::try_from(scaled_width).unwrap_or(u32::MAX).max(1);
        Self::new(width, height)
    }

    /// Camera target offset `(offset_x, offset_y)` from the player's whole-pixel anchor.
    /// Matches the GBA's `(112, 80)` exactly at `240x160` (`240/2 - 8 = 112`, `160/2 = 80`).
    #[must_use]
    pub fn target_offset(self) -> (i32, i32) {
        let half_w = i32::try_from(self.width / 2).unwrap_or(i32::MAX);
        let half_h = i32::try_from(self.height / 2).unwrap_or(i32::MAX);
        (half_w - 8, half_h)
    }
}

/// Camera clamp bounds in whole world pixels for a specific map and [`FieldViewport`].
///
/// When the map is wider (or taller) than the viewport, the camera clamps to
/// `[0, world_size - viewport_size]`. When the map is narrower (or shorter) than the viewport,
/// `min == max == -((viewport_size - world_size) / 2)` so the map sits centered inside the
/// widescreen frame with no out-of-bounds scrolling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportBounds {
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
}

impl ViewportBounds {
    /// Computes bounds from explicit world dimensions `(world_width, world_height)` in pixels.
    #[must_use]
    pub fn from_world_size(world_width: i32, world_height: i32, viewport: FieldViewport) -> Self {
        let (min_x, max_x) = axis_bounds(
            world_width,
            i32::try_from(viewport.width).unwrap_or(i32::MAX),
        );
        let (min_y, max_y) = axis_bounds(
            world_height,
            i32::try_from(viewport.height).unwrap_or(i32::MAX),
        );
        Self {
            min_x,
            max_x,
            min_y,
            max_y,
        }
    }

    /// Computes bounds from the GBA map-state camera limits `(limit_x, limit_y)` where
    /// `world_width = limit_x + 240` and `world_height = limit_y + 160`.
    #[must_use]
    pub fn from_gba_limits(limit_x: i32, limit_y: i32, viewport: FieldViewport) -> Self {
        let world_width = limit_x
            .max(0)
            .saturating_add(i32::try_from(GBA_VIEWPORT_WIDTH).unwrap_or(240));
        let world_height = limit_y
            .max(0)
            .saturating_add(i32::try_from(GBA_VIEWPORT_HEIGHT).unwrap_or(160));
        Self::from_world_size(world_width, world_height, viewport)
    }

    /// Returns `true` when the map is narrower than the viewport on X and centered.
    #[must_use]
    pub const fn is_centered_x(self) -> bool {
        self.min_x == self.max_x && self.min_x < 0
    }

    /// Returns `true` when the map is shorter than the viewport on Y and centered.
    #[must_use]
    pub const fn is_centered_y(self) -> bool {
        self.min_y == self.max_y && self.min_y < 0
    }

    /// Clamps a whole-pixel camera coordinate `(x, y)` to these bounds.
    #[must_use]
    pub fn clamp_pixels(self, x: i32, y: i32) -> (i32, i32) {
        (
            x.clamp(self.min_x, self.max_x),
            y.clamp(self.min_y, self.max_y),
        )
    }

    /// Clamps a 22.10 fixed-point camera coordinate `(x, y)` to these bounds.
    #[must_use]
    pub fn clamp_fixed(self, x: i32, y: i32) -> (i32, i32) {
        let min_x = self.min_x << CAMERA_FRACTION_BITS;
        let max_x = self.max_x << CAMERA_FRACTION_BITS;
        let min_y = self.min_y << CAMERA_FRACTION_BITS;
        let max_y = self.max_y << CAMERA_FRACTION_BITS;
        (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    }
}

fn axis_bounds(world_size: i32, viewport_size: i32) -> (i32, i32) {
    let world = world_size.max(0);
    let view = viewport_size.max(1);
    if world >= view {
        (0, world - view)
    } else {
        let margin = (view - world) / 2;
        (-margin, -margin)
    }
}

fn ease_axis_clamped(
    camera: i32,
    player: i32,
    offset: i32,
    (numerator, shift): (i32, u32),
    min_px: i32,
    max_px: i32,
) -> i32 {
    let target = ((player >> 8) - offset) << CAMERA_FRACTION_BITS;
    let eased = camera + (((target - camera) * numerator) >> shift);
    eased.clamp(
        min_px << CAMERA_FRACTION_BITS,
        max_px << CAMERA_FRACTION_BITS,
    )
}

impl FieldCamera {
    /// Eases the camera toward the 24.8 player position for an arbitrary [`FieldViewport`],
    /// deriving the map's world pixel size from `(limit_x + 240, limit_y + 160)`.
    ///
    /// At [`GBA_VIEWPORT`] (`240x160`), this matches [`Self::follow`] bit-for-bit.
    pub fn follow_viewport(&mut self, player_x: i32, player_y: i32, viewport: FieldViewport) {
        let bounds = ViewportBounds::from_gba_limits(self.limit_x, self.limit_y, viewport);
        self.follow_with_bounds(player_x, player_y, viewport, bounds);
    }

    /// Eases the camera toward the 24.8 player position using explicit `(world_width, world_height)`
    /// pixel dimensions and an arbitrary [`FieldViewport`].
    pub fn follow_in_world(
        &mut self,
        player_x: i32,
        player_y: i32,
        world_size: (i32, i32),
        viewport: FieldViewport,
    ) {
        let bounds = ViewportBounds::from_world_size(world_size.0, world_size.1, viewport);
        self.follow_with_bounds(player_x, player_y, viewport, bounds);
    }

    /// Snaps the camera cleanly into `bounds` (centering narrow axes immediately on map load).
    pub fn clamp_to_viewport(&mut self, viewport: FieldViewport) {
        let bounds = ViewportBounds::from_gba_limits(self.limit_x, self.limit_y, viewport);
        let (x, y) = bounds.clamp_fixed(self.x, self.y);
        self.x = x;
        self.y = y;
    }

    /// Visible world-pixel rectangle `(x0, y0, x1, y1)` for `viewport`.
    #[must_use]
    pub fn visible_world_rect(self, viewport: FieldViewport) -> (i32, i32, i32, i32) {
        let (x, y) = self.pixels();
        let w = i32::try_from(viewport.width).unwrap_or(i32::MAX);
        let h = i32::try_from(viewport.height).unwrap_or(i32::MAX);
        (x, y, x.saturating_add(w), y.saturating_add(h))
    }

    /// Clamped half-open tile range `(tx0, ty0, tx1, ty1)` visible in `viewport` for a map of
    /// `map_tiles` tiles of side `tile_size` pixels.
    #[must_use]
    pub fn visible_tile_range(
        self,
        viewport: FieldViewport,
        tile_size: i32,
        map_tiles: (i32, i32),
    ) -> (i32, i32, i32, i32) {
        if tile_size <= 0 || map_tiles.0 <= 0 || map_tiles.1 <= 0 {
            return (0, 0, 0, 0);
        }
        let (x0, y0, x1, y1) = self.visible_world_rect(viewport);
        let tx0 = x0.div_euclid(tile_size).clamp(0, map_tiles.0);
        let ty0 = y0.div_euclid(tile_size).clamp(0, map_tiles.1);
        let tx1 = (x1 + tile_size - 1)
            .div_euclid(tile_size)
            .clamp(tx0, map_tiles.0);
        let ty1 = (y1 + tile_size - 1)
            .div_euclid(tile_size)
            .clamp(ty0, map_tiles.1);
        (tx0, ty0, tx1, ty1)
    }

    fn follow_with_bounds(
        &mut self,
        player_x: i32,
        player_y: i32,
        viewport: FieldViewport,
        bounds: ViewportBounds,
    ) {
        let (offset_x, offset_y) = viewport.target_offset();
        self.x = ease_axis_clamped(
            self.x,
            player_x,
            offset_x,
            EASE_X,
            bounds.min_x,
            bounds.max_x,
        );
        self.y = ease_axis_clamped(
            self.y,
            player_y,
            offset_y,
            EASE_Y,
            bounds.min_y,
            bounds.max_y,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{CameraPan, FieldCamera, layer_scroll, map_limits};

    fn snake_way(x: i32, y: i32) -> FieldCamera {
        FieldCamera::from_map_state(x, y, 0x0100_02f0)
    }

    #[test]
    fn unpacks_map_state_limits() {
        let camera = snake_way(32_768, 73_728);
        assert_eq!((camera.limit_x, camera.limit_y), (752, 256));
        assert_eq!(camera.pixels(), (32, 72));
    }

    #[test]
    fn eases_x_toward_player_like_the_oracle_trace() {
        // Frames 9600 -> 9601 of the right-walk probe.
        let mut camera = snake_way(141_922, 73_728);
        camera.follow(71_712, 38_912);
        assert_eq!(camera.x, 143_333);
        assert_eq!(camera.y, 73_728);
    }

    #[test]
    fn eases_y_faster_than_x() {
        // Frames 9802 -> 9803 of the down-walk probe.
        let mut camera = snake_way(221_163, 73_800);
        camera.follow(84_032, 39_616);
        assert_eq!(camera.y, 73_938);
        assert_eq!(camera.x, 221_163);
    }

    #[test]
    fn clamps_to_the_map_limits() {
        let mut camera = snake_way(100, 73_728);
        camera.follow(0, 38_912);
        assert_eq!(camera.x, 0);
        let mut camera = snake_way(770_000, 73_728);
        camera.follow(1_000_000, 38_912);
        assert_eq!(camera.x, 752 << 10);
    }

    /// The limit words the emulator holds at `0x03001A40` (`--watch`) on each map, from the
    /// descriptor's `dimensions_raw`: (1, 1, 1), (1, 12, 1), (1, 17, 1), (3, 1, 1) and the world map.
    #[test]
    fn map_limits_are_the_descriptor_size_minus_one() {
        assert_eq!(map_limits([753, 257]), (752, 256));
        assert_eq!(map_limits([89, 185]), (88, 184));
        assert_eq!(map_limits([161, 241]), (160, 240));
        assert_eq!(map_limits([401, 81]), (400, 80));
        assert_eq!(map_limits([3345, 2401]), (3344, 2400));
    }

    #[test]
    fn a_small_map_clamps_the_camera_to_its_last_pixel() {
        let mut camera = FieldCamera::from_map_state(0, 0, 0);
        (camera.limit_x, camera.limit_y) = map_limits([161, 241]);
        for _ in 0..300 {
            camera.follow(400 << 8, 400 << 8);
        }
        assert_eq!((camera.x, camera.y), (160 << 10, 240 << 10));
    }

    /// Map (1, 12, 1) is 89 by 185, smaller than the 240 by 160 view. The camera still moves
    /// between 0 and the last map pixel, as the emulator shows (`0x030019A4` 88, `0x030019A8` 184).
    #[test]
    fn a_map_smaller_than_the_view_pins_the_camera_between_zero_and_its_last_pixel() {
        let mut camera = FieldCamera::from_map_state(0, 0, 0);
        (camera.limit_x, camera.limit_y) = map_limits([89, 185]);
        camera.follow(0, 0);
        assert_eq!((camera.x, camera.y), (0, 0));
        for _ in 0..300 {
            camera.follow(300 << 8, 300 << 8);
        }
        assert_eq!((camera.x, camera.y), (88 << 10, 184 << 10));
        for _ in 0..300 {
            camera.follow(0, 0);
        }
        assert_eq!((camera.x, camera.y), (0, 0));
    }

    #[test]
    fn a_one_pixel_map_rests_at_the_origin() {
        let mut camera = FieldCamera::from_map_state(0, 0, 0);
        (camera.limit_x, camera.limit_y) = map_limits([1, 1]);
        for _ in 0..300 {
            camera.follow(400 << 8, 400 << 8);
        }
        assert_eq!((camera.x, camera.y), (0, 0));
        assert_eq!(map_limits([0, 0]), (0, 0));
    }

    #[test]
    fn applies_measured_layer_parallax() {
        assert_eq!(layer_scroll(0, (215, 72)), (215, 72));
        assert_eq!(layer_scroll(1, (215, 72)), (215, 72));
        assert_eq!(layer_scroll(2, (215, 135)), (85, 53));
        assert_eq!(layer_scroll(3, (215, 135)), (42, 53));
        assert_eq!(layer_scroll(2, (35, 0)), (13, 0));
    }

    /// The pan to (32, 112) with count 1 that the opening runs at the second accessor 50: the
    /// emulator runs it for 113 frames, the camera Y rising 1014 units a frame to 112 pixels.
    #[test]
    fn a_pan_with_count_one_takes_the_emulator_frame_count() {
        let mut camera = snake_way(32_768, 0);
        let mut pan = CameraPan::new(camera, (32, 112), 1);
        assert_eq!(pan.frames(), 113);
        let mut ran = 0;
        while pan.step(&mut camera) {
            ran += 1;
            assert_eq!(camera.y, ran * 1014);
        }
        assert_eq!(ran + 1, 113);
        assert_eq!(camera.pixels(), (32, 112));
        assert_eq!(camera.y, 112 << 10);
        assert!(!pan.step(&mut camera));
    }

    /// The first accessor 50 of the opening (count 300) reaches its point in one frame.
    #[test]
    fn a_pan_with_a_large_count_reaches_its_point_in_one_frame() {
        let mut camera = snake_way(32_768, 0x168db);
        let mut pan = CameraPan::new(camera, (32, 0), 300);
        assert_eq!(pan.frames(), 1);
        assert!(!pan.step(&mut camera));
        assert_eq!((camera.x, camera.y), (32_768, 0));
    }

    #[test]
    fn gba_240x160_follow_viewport_matches_follow_exactly() {
        let mut a = snake_way(141_922, 73_728);
        let mut b = a;
        a.follow(71_712, 38_912);
        b.follow_viewport(71_712, 38_912, super::GBA_VIEWPORT);
        assert_eq!(a, b);
    }

    #[test]
    fn widescreen_426x240_clamps_wide_map_without_oob() {
        // Snake Way limits (752, 256) => world size (992, 416).
        // With 426x240 viewport: max_x = 992 - 426 = 566, max_y = 416 - 240 = 176.
        let bounds =
            super::ViewportBounds::from_gba_limits(752, 256, super::WIDESCREEN_16_9_VIEWPORT);
        assert_eq!((bounds.min_x, bounds.max_x), (0, 566));
        assert_eq!((bounds.min_y, bounds.max_y), (0, 176));
        assert!(!bounds.is_centered_x());
        assert!(!bounds.is_centered_y());

        let mut camera = snake_way(0, 0);
        for _ in 0..200 {
            camera.follow_viewport(992 << 8, 416 << 8, super::WIDESCREEN_16_9_VIEWPORT);
        }
        assert_eq!(camera.pixels(), (566, 176));

        for _ in 0..200 {
            camera.follow_viewport(0, 0, super::WIDESCREEN_16_9_VIEWPORT);
        }
        assert_eq!(camera.pixels(), (0, 0));
    }

    #[test]
    fn narrow_map_centers_cleanly_in_widescreen_viewport() {
        // Area (1, 12, 1) has GBA limits (88, 184) => world size (328, 344).
        // 328 < 426 => centered X margin = (426 - 328) / 2 = 49 => min_x = max_x = -49.
        // 344 >= 240 => Y clamps to [0, 104].
        let mut camera = FieldCamera::from_map_state(0, 0, (184 << 16) | 88);
        camera.clamp_to_viewport(super::WIDESCREEN_16_9_VIEWPORT);
        assert_eq!(camera.pixels(), (-49, 0));

        // Follow anywhere along X stays centered at -49 while Y still scrolls cleanly.
        for _ in 0..200 {
            camera.follow_viewport(320 << 8, 340 << 8, super::WIDESCREEN_16_9_VIEWPORT);
        }
        assert_eq!(camera.pixels(), (-49, 104));

        // Map narrower on BOTH axes (200x160 in 426x240) centers at (-113, -40).
        let both_narrow =
            super::ViewportBounds::from_world_size(200, 160, super::WIDESCREEN_16_9_VIEWPORT);
        assert!(both_narrow.is_centered_x());
        assert!(both_narrow.is_centered_y());
        assert_eq!(both_narrow.clamp_pixels(50, 50), (-113, -40));
    }

    #[test]
    fn visible_tile_range_culls_cleanly_for_gba_and_widescreen() {
        let camera = FieldCamera::from_map_state((-49) << 10, 16 << 10, 0);
        // Narrow 328x344 map = 41x43 8px tiles, centered at x=-49 in 426x240.
        assert_eq!(
            camera.visible_tile_range(super::WIDESCREEN_16_9_VIEWPORT, 8, (41, 43)),
            (0, 2, 41, 32)
        );
        // Native 240x160 at (32, 72) on 128x64 tiles => [4..34, 9..29].
        let gba_cam = snake_way(32 << 10, 72 << 10);
        assert_eq!(
            gba_cam.visible_tile_range(super::GBA_VIEWPORT, 8, (128, 64)),
            (4, 9, 34, 29)
        );
    }
}
