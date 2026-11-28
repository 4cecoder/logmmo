//! The field's overlay graphics from the original data: the HUD (`buus_formats::hud`, the three
//! 8bpp OBJ records at (8, 8), composed from `assets/hud`), the technique projectile's frames
//! (`assets/sprites/projectiles`, drawn centred on the projectile with the frame's flips) and the
//! Kamehameha beam's pieces (`assets/sprites/beam`, body repeated from the origin to the head).

use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::Path;

use buus_formats::combat::PlayerStats;
use buus_formats::field_camera::{FieldCamera, FieldViewport};
use buus_formats::final_flash::{self, FINAL_FLASH_PIECES, FinalFlashBall};
use buus_formats::flame::{FLAME_AURA_FRAMES, FLAME_AURA_OFFSETS, FLAME_FRAMES, FlameKamehameha};
use buus_formats::hud::{GaugeReadings, HudImage, HudLayout, OpponentBarLayout};
use buus_formats::ki_beam::{BIG_BANG_PIECES, KI_BEAM_PIECES, KI_BEAM_VELOCITY, KiBeam};
use buus_formats::player_actions::{PROJECTILE_FRAMES, ProjectileFrame, TechniqueProjectile};
use buus_formats::png::{bgr555_palette, decode_indexed_png};
use buus_formats::script_effects::{self, EFFECT_FRAME_COUNTS, ScriptEffect};
use buus_formats::techniques::{
    SSJ_AURA_OFFSET, SSJ_BURST_OFFSET, TRANSFORM_PEAK_FLASH_FRAMES, TRANSFORM_REVERT_TOTAL_FRAMES,
    TransformKind, TransformPhase,
};

use crate::game_text::put_pixel;

/// One decoded projectile frame: size and RGBA pixels (alpha 0 is transparent).
struct Frame {
    width: usize,
    height: usize,
    rgba: Vec<[u8; 4]>,
}

pub struct FieldGraphics {
    hud: HudLayout,
    /// The opponent's HP bar (`assets/hud/enemy_bar.json`).
    opponent_bar: OpponentBarLayout,
    character: Vec<u8>,
    palette: Vec<u8>,
    projectile_frames: HashMap<&'static str, Frame>,
    beam_frames: HashMap<&'static str, Frame>,
    final_flash_frames: HashMap<&'static str, Frame>,
    flame_frames: HashMap<&'static str, Frame>,
    /// The tiles of the script sprite effects, by script value (`assets/sprites/script_effects`).
    script_effect_frames: Vec<Vec<Frame>>,
    /// Authentic GBA ROM 3-frame spiky golden Super Saiyan Ki aura (`0x08752D28`, 32x32).
    transform_aura_frames: Vec<Frame>,
    /// Authentic GBA ROM 7-frame swirling rising golden flame burst (`0x087520D4`, 32x32).
    transform_burst_frames: Vec<Frame>,
}

/// Decodes each named frame once from `dir` with the given colours (index 0 transparent).
fn load_frames<'a>(
    dir: &Path,
    files: impl Iterator<Item = &'a ProjectileFrame>,
    colours: &[[u8; 3]],
) -> Result<HashMap<&'static str, Frame>, Box<dyn Error>> {
    let mut frames = HashMap::new();
    for frame in files {
        if frames.contains_key(frame.file) {
            continue;
        }
        let decoded = decode_indexed_png(&fs::read(dir.join(frame.file))?)?;
        let rgba = decoded
            .pixels
            .iter()
            .map(|&index| match (index, colours.get(usize::from(index))) {
                (0, _) | (_, None) => [0, 0, 0, 0],
                (_, Some([r, g, b])) => [*r, *g, *b, 255],
            })
            .collect();
        frames.insert(
            frame.file,
            Frame {
                width: usize::try_from(decoded.width)?,
                height: usize::try_from(decoded.height)?,
                rgba,
            },
        );
    }
    Ok(frames)
}

impl FieldGraphics {
    /// Reads `assets/hud` and `assets/sprites/projectiles`.
    ///
    /// # Errors
    /// Fails when a file is missing or malformed.
    pub fn load(assets: &Path) -> Result<Self, Box<dyn Error>> {
        let hud_dir = assets.join("hud");
        let hud = HudLayout::from_json(
            &fs::read_to_string(hud_dir.join("hud.json"))?,
            &fs::read(hud_dir.join("tiles_on.bin"))?,
            &fs::read(hud_dir.join("tiles_off.bin"))?,
            &fs::read(hud_dir.join("tiles_fixed.bin"))?,
        )?;
        let opponent_bar =
            OpponentBarLayout::from_json(&fs::read_to_string(hud_dir.join("enemy_bar.json"))?)?;
        let character = fs::read(hud_dir.join("tiles_character.bin"))?;
        let palette = fs::read(hud_dir.join("palette.bgr555"))?;
        let colours = bgr555_palette(&palette);
        let projectile_frames = load_frames(
            &assets.join("sprites").join("projectiles"),
            PROJECTILE_FRAMES.iter().flatten(),
            &colours,
        )?;
        let beam_frames = load_frames(
            &assets.join("sprites").join("beam"),
            KI_BEAM_PIECES
                .iter()
                .flatten()
                .chain(BIG_BANG_PIECES.iter())
                .map(|piece| &piece.frame),
            &colours,
        )?;
        let final_flash_frames = load_frames(
            &assets.join("sprites").join("final_flash"),
            FINAL_FLASH_PIECES
                .iter()
                .flatten()
                .flatten()
                .map(|piece| &piece.frame),
            &colours,
        )?;
        let flame_frames = load_frames(
            &assets.join("sprites").join("flame"),
            FLAME_FRAMES
                .iter()
                .flatten()
                .chain(FLAME_AURA_FRAMES.iter()),
            &colours,
        )?;
        let script_effect_frames = load_script_effects(
            &assets.join("sprites").join("script_effects").join("frames"),
            &colours,
        )?;
        let aura_dir = assets.join("sprites").join("transform_aura");
        let transform_aura_frames = load_optional_sequence(&aura_dir, "ssj_aura_", 3, &colours);
        let transform_burst_frames = load_optional_sequence(&aura_dir, "ssj_burst_", 7, &colours);
        Ok(Self {
            hud,
            opponent_bar,
            character,
            palette,
            projectile_frames,
            beam_frames,
            final_flash_frames,
            flame_frames,
            script_effect_frames,
            transform_aura_frames,
            transform_burst_frames,
        })
    }

    /// Draws the HUD for `stats` at its OBJ position.
    ///
    /// # Errors
    /// Fails when the HUD tiles or palette are the wrong size.
    pub fn draw_hud(&self, frame: &mut [u8], stats: &PlayerStats) -> Result<(), Box<dyn Error>> {
        let image = self.hud_image(stats)?;
        for (index, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = image.x + i32::try_from(index % image.width)?;
            let y = image.y + i32::try_from(index / image.width)?;
            put_pixel(frame, x, y, [pixel[0], pixel[1], pixel[2], pixel[3]]);
        }
        Ok(())
    }

    /// Draws the opponent's HP bar, `length` columns long, at OBJ y `y`.
    ///
    /// # Errors
    /// Fails when the palette is the wrong size.
    pub fn draw_opponent_bar(
        &self,
        frame: &mut [u8],
        length: u8,
        y: i8,
    ) -> Result<(), Box<dyn Error>> {
        let image = self.opponent_bar.render_rgba(length, y, &self.palette)?;
        for (index, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = image.x + i32::try_from(index % image.width)?;
            let y = image.y + i32::try_from(index / image.width)?;
            put_pixel(frame, x, y, [pixel[0], pixel[1], pixel[2], pixel[3]]);
        }
        Ok(())
    }

    /// The HUD for `stats` as an RGBA image at its OBJ position.
    ///
    /// # Errors
    /// Fails when the HUD tiles or palette are the wrong size.
    pub fn hud_image(&self, stats: &PlayerStats) -> Result<HudImage, Box<dyn Error>> {
        self.hud_image_with_exp(stats, 0)
    }

    /// The HUD for `stats` and `exp_segments` (`0..=72`) as an RGBA image at its OBJ position.
    ///
    /// # Errors
    /// Fails when the HUD tiles or palette are the wrong size.
    pub fn hud_image_with_exp(
        &self,
        stats: &PlayerStats,
        exp_segments: u8,
    ) -> Result<HudImage, Box<dyn Error>> {
        let bars = GaugeReadings::from_stats(stats, 0, 0).bars();
        Ok(self
            .hud
            .render_rgba(&self.character, &self.palette, &bars, exp_segments)?)
    }

    /// Draws the authentic `80x16` metallic GBA HUD at arbitrary screen coordinates `(ox, oy)`
    /// inside `viewport`, optionally compositing a carved `32x16` technique icon into its left
    /// `32x16` icon slot (matching the real GBA ROM OAM layout).
    ///
    /// # Errors
    /// Fails when the HUD tiles or palette are the wrong size.
    pub fn draw_hud_at_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        stats: &PlayerStats,
        exp_segments: u8,
        ox: i32,
        oy: i32,
        tech_icon_rgba: Option<(usize, usize, &[u8])>,
    ) -> Result<(), Box<dyn Error>> {
        let image = self.hud_image_with_exp(stats, exp_segments)?;
        for (index, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = ox + i32::try_from(index % image.width)?;
            let y = oy + i32::try_from(index / image.width)?;
            put_pixel_in_viewport(
                frame,
                viewport,
                x,
                y,
                [pixel[0], pixel[1], pixel[2], pixel[3]],
            );
        }
        if let Some((iw, ih, rgba)) = tech_icon_rgba {
            let max_w = iw.min(32);
            let max_h = ih.min(16);
            for row in 0..max_h {
                for col in 0..max_w {
                    let si = (row * iw + col) * 4;
                    if si + 3 >= rgba.len() || rgba[si + 3] == 0 {
                        continue;
                    }
                    put_pixel_in_viewport(
                        frame,
                        viewport,
                        ox + i32::try_from(col).unwrap_or(0),
                        oy + i32::try_from(row).unwrap_or(0),
                        [rgba[si], rgba[si + 1], rgba[si + 2], rgba[si + 3]],
                    );
                }
            }
        }
        Ok(())
    }

    /// Draws the authentic `64x8` metallic GBA opponent HP bar at arbitrary screen coordinates
    /// `(ox, oy)` inside `viewport`.
    ///
    /// # Errors
    /// Fails when the palette is the wrong size.
    pub fn draw_opponent_bar_at_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        length: u8,
        ox: i32,
        oy: i32,
    ) -> Result<(), Box<dyn Error>> {
        let image = self.opponent_bar.render_rgba(length, 0, &self.palette)?;
        for (index, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = ox + i32::try_from(index % image.width)?;
            let y = oy + i32::try_from(index / image.width)?;
            put_pixel_in_viewport(
                frame,
                viewport,
                x,
                y,
                [pixel[0], pixel[1], pixel[2], pixel[3]],
            );
        }
        Ok(())
    }

    /// Draws a projectile's current frame centred on its position, offset by `camera`.
    pub fn draw_projectile(
        &self,
        frame: &mut [u8],
        projectile: &TechniqueProjectile,
        camera: (i32, i32),
    ) {
        let Some(info) = projectile.frame() else {
            return;
        };
        let Some(image) = self.projectile_frames.get(info.file) else {
            return;
        };
        let (x, y) = projectile.pixel_pos();
        let width = i32::try_from(image.width).unwrap_or(0);
        let height = i32::try_from(image.height).unwrap_or(0);
        blit(
            frame,
            image,
            &info,
            x - camera.0 - width / 2,
            y - camera.1 - height / 2,
        );
    }

    /// Draws the Kamehameha beam: the body piece repeated every 32 pixels from the origin toward the
    /// head, then the head piece at the head. The head is the flying pair until it stops, then the
    /// stopped pair; the pair alternates every four beam frames. The placement is **inferred** from the
    /// piece boxes (`docs/re/player-actions.md`, "Kamehameha"), not from the game's OAM.
    pub fn draw_beam(&self, frame: &mut [u8], beam: &KiBeam, camera: (i32, i32)) {
        let facing = usize::from(beam.facing());
        let (Some(pieces), Some(&(vx, vy))) = (beam.pieces(), KI_BEAM_VELOCITY.get(facing)) else {
            return;
        };
        let (ox, oy) = beam.origin();
        let (hx, hy) = beam.head();
        let length = (hx - ox) * vx + (hy - oy) * vy;
        let body = &pieces[0];
        let mut along = 0;
        while along < length {
            if let Some(image) = self.beam_frames.get(body.frame.file) {
                let (x, y) = (ox + vx * along, oy + vy * along);
                blit(
                    frame,
                    image,
                    &body.frame,
                    x + body.offset.0 - camera.0,
                    y + body.offset.1 - camera.1,
                );
            }
            along += 32;
        }
        let anim = usize::try_from((beam.beam_frame() >> 2) & 1).unwrap_or(0);
        let head = if beam.stopped() {
            &pieces[3 + anim]
        } else {
            &pieces[1 + anim]
        };
        if let Some(image) = self.beam_frames.get(head.frame.file) {
            blit(
                frame,
                image,
                &head.frame,
                hx + head.offset.0 - camera.0,
                hy + head.offset.1 - camera.1,
            );
        }
    }
}

/// Decodes the tiles of each script effect value, in order (`v<value>_<tile>.png`).
fn load_script_effects(dir: &Path, colours: &[[u8; 3]]) -> Result<Vec<Vec<Frame>>, Box<dyn Error>> {
    let mut values = Vec::with_capacity(EFFECT_FRAME_COUNTS.len());
    for (value, &count) in EFFECT_FRAME_COUNTS.iter().enumerate() {
        let mut tiles = Vec::with_capacity(usize::try_from(count)?);
        for tile in 0..count {
            let decoded =
                decode_indexed_png(&fs::read(dir.join(format!("v{value}_{tile:02}.png")))?)?;
            let rgba = decoded
                .pixels
                .iter()
                .map(|&index| match (index, colours.get(usize::from(index))) {
                    (0, _) | (_, None) => [0, 0, 0, 0],
                    (_, Some([r, g, b])) => [*r, *g, *b, 255],
                })
                .collect();
            tiles.push(Frame {
                width: usize::try_from(decoded.width)?,
                height: usize::try_from(decoded.height)?,
                rgba,
            });
        }
        values.push(tiles);
    }
    Ok(values)
}

impl FieldGraphics {
    /// Draws a script sprite effect (accessor 90) with its tile's top-left at `point` (world pixels,
    /// the owner's point; the placement is **inferred**). Hidden outside the screen box.
    pub fn draw_script_effect(
        &self,
        frame: &mut [u8],
        effect: &ScriptEffect,
        point: (i32, i32),
        camera: (i32, i32),
    ) {
        let Some(image) = self
            .script_effect_frames
            .get(effect.value())
            .and_then(|tiles| tiles.get(usize::try_from(effect.tile()).unwrap_or(usize::MAX)))
        else {
            return;
        };
        let (left, top) = (point.0 - camera.0, point.1 - camera.1);
        if !script_effects::on_screen(left, top) {
            return;
        }
        for (index, rgba) in image.rgba.iter().enumerate() {
            if rgba[3] == 0 {
                continue;
            }
            let column = i32::try_from(index % image.width).unwrap_or(0);
            let row = i32::try_from(index / image.width).unwrap_or(0);
            put_pixel(frame, left + column, top + row, *rgba);
        }
    }

    /// Draws the Final Flash ball: piece A and piece B of its kind and facing, each at the ball's centre less
    /// the box's left and top (`final_flash::pieces`; the placement is **inferred** from the render at
    /// `0x080372A4`). The trail that the render repeats along the facing is not drawn yet (open).
    pub fn draw_final_flash(&self, frame: &mut [u8], ball: &FinalFlashBall, camera: (i32, i32)) {
        let Some(pieces) = final_flash::pieces(ball.kind(), ball.facing()) else {
            return;
        };
        let (x, y) = ball.pixel_pos();
        for piece in pieces {
            let Some(image) = self.final_flash_frames.get(piece.frame.file) else {
                continue;
            };
            blit(
                frame,
                image,
                &piece.frame,
                x + piece.offset.0 - camera.0,
                y + piece.offset.1 - camera.1,
            );
        }
    }

    /// Draws the Flame Kamehameha: the charge aura while it shows, then each live segment at its box's
    /// top-left (`docs/re/player-actions.md`, "Flame Kamehameha"; the placement is **inferred** from the
    /// frame boxes, not from the game's OAM).
    pub fn draw_flame(&self, frame: &mut [u8], flame: &FlameKamehameha, camera: (i32, i32)) {
        if let Some(((x, y), index)) = flame.aura() {
            let info = FLAME_AURA_FRAMES.get(index);
            let image = info.and_then(|info| self.flame_frames.get(info.file));
            let offset = FLAME_AURA_OFFSETS.get(index);
            if let (Some(info), Some(image), Some(&(left, top))) = (info, image, offset) {
                blit(frame, image, info, x - left - camera.0, y - top - camera.1);
            }
        }
        for segment in flame.segments() {
            let Some(info) = FLAME_FRAMES
                .get(usize::from(segment.facing()))
                .and_then(|row| row.get(segment.animation()))
            else {
                continue;
            };
            let Some(image) = self.flame_frames.get(info.file) else {
                continue;
            };
            let hit = segment.hit_box();
            blit(frame, image, info, hit.x0 - camera.0, hit.y0 - camera.1);
        }
    }
}

/// Writes `image` with its top-left corner at (`left`, `top`) on the frame, with the frame's flips.
fn blit(frame: &mut [u8], image: &Frame, flips: &ProjectileFrame, left: i32, top: i32) {
    let width = i32::try_from(image.width).unwrap_or(0);
    let height = i32::try_from(image.height).unwrap_or(0);
    for (index, rgba) in image.rgba.iter().enumerate() {
        if rgba[3] == 0 {
            continue;
        }
        let column = i32::try_from(index % image.width).unwrap_or(0);
        let row = i32::try_from(index / image.width).unwrap_or(0);
        let column = if flips.hflip {
            width - 1 - column
        } else {
            column
        };
        let row = if flips.vflip { height - 1 - row } else { row };
        put_pixel(frame, left + column, top + row, *rgba);
    }
}

/// Writes one RGBA pixel into an arbitrary `viewport.width x viewport.height` RGBA buffer.
/// Coordinates outside `[0, viewport.width) x [0, viewport.height)` are safely ignored.
pub fn put_pixel_in_viewport(
    frame: &mut [u8],
    viewport: FieldViewport,
    x: i32,
    y: i32,
    rgba: [u8; 4],
) {
    let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
        return;
    };
    let (Ok(width), Ok(height)) = (
        usize::try_from(viewport.width),
        usize::try_from(viewport.height),
    ) else {
        return;
    };
    if x >= width || y >= height {
        return;
    }
    if let Some(pixel) = frame.as_chunks_mut::<4>().0.get_mut(y * width + x) {
        *pixel = rgba;
    }
}

/// Returns `true` if a screen-space rectangle `[left, left + width) x [top, top + height)`
/// intersects `[0, viewport.width) x [0, viewport.height)`.
#[must_use]
pub fn is_rect_visible_in_viewport(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    viewport: FieldViewport,
) -> bool {
    if width <= 0 || height <= 0 {
        return false;
    }
    let view_w = i32::try_from(viewport.width).unwrap_or(i32::MAX);
    let view_h = i32::try_from(viewport.height).unwrap_or(i32::MAX);
    left < view_w
        && top < view_h
        && left.saturating_add(width) > 0
        && top.saturating_add(height) > 0
}

/// Computes the clamped visible tile bounds `(tx0, ty0, tx1, ty1)` for an arbitrary widescreen
/// [`FieldViewport`] at whole-pixel `camera` scroll.
#[must_use]
pub fn visible_tile_bounds(
    camera: (i32, i32),
    viewport: FieldViewport,
    tile_size: i32,
    map_tiles: (i32, i32),
) -> (i32, i32, i32, i32) {
    let cam = FieldCamera {
        x: camera.0 << 10,
        y: camera.1 << 10,
        limit_x: 0,
        limit_y: 0,
    };
    cam.visible_tile_range(viewport, tile_size, map_tiles)
}

fn blit_in_viewport(
    frame: &mut [u8],
    viewport: FieldViewport,
    image: &Frame,
    flips: &ProjectileFrame,
    left: i32,
    top: i32,
) {
    let width = i32::try_from(image.width).unwrap_or(0);
    let height = i32::try_from(image.height).unwrap_or(0);
    if !is_rect_visible_in_viewport(left, top, width, height, viewport) {
        return;
    }
    for (index, rgba) in image.rgba.iter().enumerate() {
        if rgba[3] == 0 {
            continue;
        }
        let column = i32::try_from(index % image.width).unwrap_or(0);
        let row = i32::try_from(index / image.width).unwrap_or(0);
        let column = if flips.hflip {
            width - 1 - column
        } else {
            column
        };
        let row = if flips.vflip { height - 1 - row } else { row };
        put_pixel_in_viewport(frame, viewport, left + column, top + row, *rgba);
    }
}

impl FieldGraphics {
    /// Draws the HUD for `stats` into an arbitrary `viewport`-sized RGBA frame buffer.
    ///
    /// # Errors
    /// Fails when the HUD tiles or palette are the wrong size.
    pub fn draw_hud_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        stats: &PlayerStats,
    ) -> Result<(), Box<dyn Error>> {
        let image = self.hud_image(stats)?;
        for (index, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = image.x + i32::try_from(index % image.width)?;
            let y = image.y + i32::try_from(index / image.width)?;
            put_pixel_in_viewport(
                frame,
                viewport,
                x,
                y,
                [pixel[0], pixel[1], pixel[2], pixel[3]],
            );
        }
        Ok(())
    }

    /// Draws the opponent's HP bar into an arbitrary `viewport`-sized RGBA frame buffer.
    ///
    /// # Errors
    /// Fails when the palette is the wrong size.
    pub fn draw_opponent_bar_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        length: u8,
        y: i8,
    ) -> Result<(), Box<dyn Error>> {
        let image = self.opponent_bar.render_rgba(length, y, &self.palette)?;
        for (index, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = image.x + i32::try_from(index % image.width)?;
            let y = image.y + i32::try_from(index / image.width)?;
            put_pixel_in_viewport(
                frame,
                viewport,
                x,
                y,
                [pixel[0], pixel[1], pixel[2], pixel[3]],
            );
        }
        Ok(())
    }

    /// Draws a projectile into an arbitrary `viewport`-sized RGBA frame buffer with viewport culling.
    pub fn draw_projectile_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        projectile: &TechniqueProjectile,
        camera: (i32, i32),
    ) {
        let Some(info) = projectile.frame() else {
            return;
        };
        let Some(image) = self.projectile_frames.get(info.file) else {
            return;
        };
        let (x, y) = projectile.pixel_pos();
        let width = i32::try_from(image.width).unwrap_or(0);
        let height = i32::try_from(image.height).unwrap_or(0);
        blit_in_viewport(
            frame,
            viewport,
            image,
            &info,
            x - camera.0 - width / 2,
            y - camera.1 - height / 2,
        );
    }

    /// Draws a Kamehameha/Big Bang beam into an arbitrary `viewport`-sized RGBA frame buffer.
    pub fn draw_beam_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        beam: &KiBeam,
        camera: (i32, i32),
    ) {
        let facing = usize::from(beam.facing());
        let (Some(pieces), Some(&(vx, vy))) = (beam.pieces(), KI_BEAM_VELOCITY.get(facing)) else {
            return;
        };
        let (ox, oy) = beam.origin();
        // Hand anchor slightly closer to Goku's palms than the GBA hitbox origin so the orb & beam
        // never look detached from his hands.
        let palm_pull = match facing {
            0 => (0, -8),  // Down
            1 => (0, 6),   // Up
            2 => (10, 0),  // Left
            _ => (-10, 0), // Right
        };
        let palm_sx = ox + palm_pull.0 - camera.0;
        let palm_sy = oy + palm_pull.1 - camera.1;

        // Phase 1: 24-frame Kamehameha charge sphere + orbiting sparks in Goku's cupped hands.
        if beam.phase() == buus_formats::ki_beam::KiBeamPhase::Charging {
            let cf = i32::from(beam.charge_frame());
            let radius = 3 + (cf * 6 / i32::from(buus_formats::ki_beam::CHARGE_FRAMES)).clamp(0, 6);
            let pulse = if (cf / 2) % 2 == 0 { 1 } else { 0 };
            draw_ki_orb_in_viewport(frame, viewport, palm_sx, palm_sy, radius + pulse);
            let spark_r = radius + 4;
            let phase = cf & 3;
            let sparks = match phase {
                0 => [(spark_r, 0), (-spark_r, 0), (0, spark_r), (0, -spark_r)],
                1 => [
                    (spark_r - 2, spark_r - 2),
                    (-(spark_r - 2), -(spark_r - 2)),
                    (spark_r - 2, -(spark_r - 2)),
                    (-(spark_r - 2), spark_r - 2),
                ],
                2 => [(spark_r - 1, 2), (-(spark_r - 1), -2), (-2, spark_r - 1), (2, -(spark_r - 1))],
                _ => [(spark_r - 1, -2), (-(spark_r - 1), 2), (2, spark_r - 1), (-2, -(spark_r - 1))],
            };
            for (dx, dy) in sparks {
                put_glow_pixel(frame, viewport, palm_sx + dx, palm_sy + dy, [224, 248, 255, 255]);
            }
            return;
        }

        // Phase 2: Firing / Retracting — bridge palm flare into zero-overshoot beam shaft + head.
        let (hx, hy) = beam.head();
        let length = ((hx - ox) * vx + (hy - oy) * vy).max(0);
        let body = &pieces[0];

        if let Some(image) = self.beam_frames.get(body.frame.file)
            && length > 0
        {
            // Draw full 32px segments strictly within `0..length`.
            let mut along = 0;
            while along + 32 <= length {
                let (x, y) = (ox + vx * along, oy + vy * along);
                blit_in_viewport(
                    frame,
                    viewport,
                    image,
                    &body.frame,
                    x + body.offset.0 - camera.0,
                    y + body.offset.1 - camera.1,
                );
                along += 32;
            }
            // Final remainder segment: never overshoot past the beam head!
            if along < length {
                if length >= 32 {
                    let final_along = length - 32;
                    let (x, y) = (ox + vx * final_along, oy + vy * final_along);
                    blit_in_viewport(
                        frame,
                        viewport,
                        image,
                        &body.frame,
                        x + body.offset.0 - camera.0,
                        y + body.offset.1 - camera.1,
                    );
                } else {
                    blit_clipped_beam_segment(
                        frame,
                        viewport,
                        image,
                        &body.frame,
                        ox + body.offset.0 - camera.0,
                        oy + body.offset.1 - camera.1,
                        facing,
                        length,
                    );
                }
            }
        }

        // Glowing palm origin flare bridging Goku's outstretched hands to the beam start.
        let flare_r = 6 + i32::try_from((beam.beam_frame() >> 1) & 1).unwrap_or(0);
        draw_ki_orb_in_viewport(frame, viewport, palm_sx, palm_sy, flare_r);

        let anim = usize::try_from((beam.beam_frame() >> 2) & 1).unwrap_or(0);
        let head = if beam.stopped() {
            &pieces[3 + anim]
        } else {
            &pieces[1 + anim]
        };
        if let Some(image) = self.beam_frames.get(head.frame.file) {
            blit_in_viewport(
                frame,
                viewport,
                image,
                &head.frame,
                hx + head.offset.0 - camera.0,
                hy + head.offset.1 - camera.1,
            );
        }
        if beam.stopped() {
            let impact_r = 7 + i32::try_from((beam.beam_frame() >> 1) & 1).unwrap_or(0);
            draw_ki_orb_in_viewport(frame, viewport, hx - camera.0, hy - camera.1, impact_r);
        }
    }

    /// Draws a script sprite effect into an arbitrary `viewport`-sized RGBA frame buffer,
    /// culling against `viewport` rather than hardcoded 240x160 GBA bounds.
    pub fn draw_script_effect_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        effect: &ScriptEffect,
        point: (i32, i32),
        camera: (i32, i32),
    ) {
        let Some(image) = self
            .script_effect_frames
            .get(effect.value())
            .and_then(|tiles| tiles.get(usize::try_from(effect.tile()).unwrap_or(usize::MAX)))
        else {
            return;
        };
        let width = i32::try_from(image.width).unwrap_or(0);
        let height = i32::try_from(image.height).unwrap_or(0);
        let (left, top) = (point.0 - camera.0, point.1 - camera.1);
        if !is_rect_visible_in_viewport(left, top, width, height, viewport) {
            return;
        }
        for (index, rgba) in image.rgba.iter().enumerate() {
            if rgba[3] == 0 {
                continue;
            }
            let column = i32::try_from(index % image.width).unwrap_or(0);
            let row = i32::try_from(index / image.width).unwrap_or(0);
            put_pixel_in_viewport(frame, viewport, left + column, top + row, *rgba);
        }
    }

    /// Draws the Final Flash ball into an arbitrary `viewport`-sized RGBA frame buffer.
    pub fn draw_final_flash_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        ball: &FinalFlashBall,
        camera: (i32, i32),
    ) {
        let Some(pieces) = final_flash::pieces(ball.kind(), ball.facing()) else {
            return;
        };
        let (x, y) = ball.pixel_pos();
        for piece in pieces {
            let Some(image) = self.final_flash_frames.get(piece.frame.file) else {
                continue;
            };
            blit_in_viewport(
                frame,
                viewport,
                image,
                &piece.frame,
                x + piece.offset.0 - camera.0,
                y + piece.offset.1 - camera.1,
            );
        }
    }

    /// Draws the Flame Kamehameha into an arbitrary `viewport`-sized RGBA frame buffer.
    pub fn draw_flame_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        flame: &FlameKamehameha,
        camera: (i32, i32),
    ) {
        if let Some(((x, y), index)) = flame.aura() {
            let info = FLAME_AURA_FRAMES.get(index);
            let image = info.and_then(|info| self.flame_frames.get(info.file));
            let offset = FLAME_AURA_OFFSETS.get(index);
            if let (Some(info), Some(image), Some(&(left, top))) = (info, image, offset) {
                blit_in_viewport(
                    frame,
                    viewport,
                    image,
                    info,
                    x - left - camera.0,
                    y - top - camera.1,
                );
            }
        }
        for segment in flame.segments() {
            let Some(info) = FLAME_FRAMES
                .get(usize::from(segment.facing()))
                .and_then(|row| row.get(segment.animation()))
            else {
                continue;
            };
            let Some(image) = self.flame_frames.get(info.file) else {
                continue;
            };
            let hit = segment.hit_box();
            blit_in_viewport(
                frame,
                viewport,
                image,
                info,
                hit.x0 - camera.0,
                hit.y0 - camera.1,
            );
        }
    }

    /// Draws the authentic GBA golden Super Saiyan Ki aura behind the player sprite.
    ///
    /// Uses the ROM-extracted 32x32 spiky golden aura (`0x08752D28`) and 7-frame swirling rising
    /// golden flame burst (`0x087520D4`) when present in `assets/sprites/transform_aura/`, with a
    /// crisp pixel-art flame silhouette fallback when running against older carved asset dirs.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_transform_aura_behind_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        active_form: Option<TransformKind>,
        phase: TransformPhase,
        anim_tick: u32,
        player_x: i32,
        player_y: i32,
        camera: (i32, i32),
    ) {
        let sx = player_x - camera.0 + 8;
        // Player sprites have `offset_y = -24` with height 32, so feet sit at `player_y + 6`.
        let sy = player_y - camera.1 + 6;
        let aura_idx = ((anim_tick / 3) as usize) % 3;

        match phase {
            TransformPhase::Charging {
                target,
                frame: f,
                ..
            } => {
                // Rising 7-frame swirling golden flame pillar (`0x087520D4`) + flaring spiky aura.
                let burst_idx = (usize::from(f) * 7 / 24).min(6);
                let alpha = (140u16 + (f * 115 / 24)).min(255) as u8;
                let tint = transform_aura_tint(target);
                if let Some(img) = self.transform_aura_frames.get(aura_idx) {
                    blit_frame_tinted_alpha_in_viewport(
                        frame,
                        viewport,
                        img,
                        sx - SSJ_AURA_OFFSET.0,
                        sy - SSJ_AURA_OFFSET.1,
                        tint,
                        alpha,
                    );
                } else {
                    draw_fallback_spiky_aura(frame, viewport, sx, sy, aura_idx, tint, alpha);
                }
                if let Some(burst) = self.transform_burst_frames.get(burst_idx) {
                    blit_frame_tinted_alpha_in_viewport(
                        frame,
                        viewport,
                        burst,
                        sx - SSJ_BURST_OFFSET.0,
                        sy - SSJ_BURST_OFFSET.1,
                        tint,
                        alpha,
                    );
                }
            }
            TransformPhase::PeakFlash { target, frame: f } => {
                let tint = transform_aura_tint(target);
                if let Some(img) = self.transform_aura_frames.get(aura_idx) {
                    blit_frame_tinted_alpha_in_viewport(
                        frame,
                        viewport,
                        img,
                        sx - SSJ_AURA_OFFSET.0,
                        sy - SSJ_AURA_OFFSET.1,
                        tint,
                        255,
                    );
                } else {
                    draw_fallback_spiky_aura(frame, viewport, sx, sy, aura_idx, tint, 255);
                }
                let burst_idx = (3 + (usize::from(f) / 3)).min(6);
                if let Some(burst) = self.transform_burst_frames.get(burst_idx) {
                    blit_frame_tinted_alpha_in_viewport(
                        frame,
                        viewport,
                        burst,
                        sx - SSJ_BURST_OFFSET.0,
                        sy - SSJ_BURST_OFFSET.1,
                        [255, 255, 224],
                        230,
                    );
                }
            }
            TransformPhase::Settle { target, frame: f } => {
                let tint = transform_aura_tint(target);
                let alpha = 240u8.saturating_sub((f as u8).saturating_mul(10));
                if let Some(img) = self.transform_aura_frames.get(aura_idx) {
                    blit_frame_tinted_alpha_in_viewport(
                        frame,
                        viewport,
                        img,
                        sx - SSJ_AURA_OFFSET.0,
                        sy - SSJ_AURA_OFFSET.1,
                        tint,
                        alpha,
                    );
                } else {
                    draw_fallback_spiky_aura(frame, viewport, sx, sy, aura_idx, tint, alpha);
                }
            }
            TransformPhase::Reverting { from, frame: f } => {
                let remaining = TRANSFORM_REVERT_TOTAL_FRAMES.saturating_sub(f);
                let alpha = ((u32::from(remaining) * 180) / u32::from(TRANSFORM_REVERT_TOTAL_FRAMES))
                    .min(180) as u8;
                let tint = transform_aura_tint(from);
                if alpha > 8 {
                    if let Some(img) = self.transform_aura_frames.get(aura_idx) {
                        blit_frame_tinted_alpha_in_viewport(
                            frame,
                            viewport,
                            img,
                            sx - SSJ_AURA_OFFSET.0,
                            sy - SSJ_AURA_OFFSET.1,
                            tint,
                            alpha,
                        );
                    } else {
                        draw_fallback_spiky_aura(frame, viewport, sx, sy, aura_idx, tint, alpha);
                    }
                }
            }
            TransformPhase::Idle => {
                let Some(form) = active_form else {
                    return;
                };
                // Subtle pulsing SSJ aura behind the character while transformed.
                let pulse = (anim_tick / 4).is_multiple_of(2);
                let alpha = match form {
                    TransformKind::SuperSaiyan => if pulse { 148 } else { 112 },
                    TransformKind::SuperSaiyan3 => if pulse { 188 } else { 144 },
                    TransformKind::FusionDance => if pulse { 156 } else { 116 },
                    TransformKind::GreatSaiyaman => if pulse { 92 } else { 64 },
                };
                let tint = transform_aura_tint(form);
                if let Some(img) = self.transform_aura_frames.get(aura_idx) {
                    blit_frame_tinted_alpha_in_viewport(
                        frame,
                        viewport,
                        img,
                        sx - SSJ_AURA_OFFSET.0,
                        sy - SSJ_AURA_OFFSET.1,
                        tint,
                        alpha,
                    );
                } else {
                    draw_fallback_spiky_aura(frame, viewport, sx, sy, aura_idx, tint, alpha);
                }
            }
        }
    }

    /// Draws foreground Super Saiyan transformation VFX (peak golden-white flash burst, rising
    /// Ki sparks, SSJ3 electric lightning arcs, and revert flash fade) in front of the player.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_transform_overlay_in_viewport(
        &self,
        frame: &mut [u8],
        viewport: FieldViewport,
        active_form: Option<TransformKind>,
        phase: TransformPhase,
        anim_tick: u32,
        player_x: i32,
        player_y: i32,
        camera: (i32, i32),
    ) {
        let sx = player_x - camera.0 + 8;
        // Center of the 32px-tall player sprite (`top = player_y - 24`, `feet = player_y + 6`).
        let sy = player_y - camera.1 - 8;

        match phase {
            TransformPhase::Charging { frame: f, .. } => {
                // Rising golden Ki sparks building up around the character.
                let rise = (i32::from(f) * 2) % 24;
                blend_px(frame, viewport, sx - 11, sy + 8 - rise, [255, 248, 168, 220]);
                blend_px(frame, viewport, sx - 11, sy + 9 - rise, [255, 212, 48, 180]);
                blend_px(frame, viewport, sx + 10, sy + 12 - ((rise + 9) % 24), [255, 248, 168, 220]);
                blend_px(frame, viewport, sx + 10, sy + 13 - ((rise + 9) % 24), [255, 212, 48, 180]);
                // Pre-peak inner golden glow as charge approaches frame 24.
                if f >= 16 {
                    let a = (((f - 16) * 140) / 8).min(140) as u8;
                    draw_soft_disc(frame, viewport, sx, sy, 14, [255, 244, 156, a]);
                }
            }
            TransformPhase::PeakFlash { target, frame: f } => {
                // Blinding golden-white flash burst that peaks at frame 0..3 and smoothly dissipates.
                let rem = TRANSFORM_PEAK_FLASH_FRAMES.saturating_sub(f);
                let flash_alpha =
                    ((u32::from(rem) * 220) / u32::from(TRANSFORM_PEAK_FLASH_FRAMES)).min(220)
                        as u8;
                let radius = 14 + i32::from(f) * 2;
                let core_color = match target {
                    TransformKind::SuperSaiyan3 => [232, 248, 255, flash_alpha],
                    TransformKind::GreatSaiyaman => [216, 255, 228, flash_alpha],
                    _ => [255, 252, 208, flash_alpha],
                };
                draw_soft_disc(frame, viewport, sx, sy, radius, core_color);
                // Crisp lightning burst rays radiating out on peak frames.
                if f < 8 {
                    let bolt = [255, 255, 240, 235];
                    for step in 6..18 {
                        let jitter = if (step + i32::from(f)) % 3 == 0 { 1 } else { 0 };
                        blend_px(frame, viewport, sx - step, sy - step / 2 + jitter, bolt);
                        blend_px(frame, viewport, sx + step, sy - step / 2 - jitter, bolt);
                        blend_px(frame, viewport, sx - step + jitter, sy + step / 3, bolt);
                        blend_px(frame, viewport, sx + step - jitter, sy + step / 3, bolt);
                    }
                }
            }
            TransformPhase::Settle { .. } => {
                let spark_y = sy + 6 - ((anim_tick as i32 * 2) % 18);
                blend_px(frame, viewport, sx - 10, spark_y, [255, 252, 196, 210]);
                blend_px(frame, viewport, sx + 9, spark_y + 4, [255, 252, 196, 210]);
            }
            TransformPhase::Reverting { frame: f, .. } => {
                // Clean golden-white flash peaking at swap frame 8, then fading to Base.
                let dist = (i32::from(f) - 8).abs();
                let a = (170 - dist * 18).clamp(0, 170) as u8;
                if a > 0 {
                    draw_soft_disc(frame, viewport, sx, sy, 14 - dist / 2, [255, 250, 216, a]);
                }
            }
            TransformPhase::Idle => {
                let Some(form) = active_form else {
                    return;
                };
                // Subtle rising Ki sparks (plus electric arcs for SSJ3).
                let spark_y = sy + 6 - ((anim_tick as i32 * 2) % 18);
                let spark = match form {
                    TransformKind::GreatSaiyaman => [196, 255, 216, 180],
                    _ => [255, 250, 176, 196],
                };
                blend_px(frame, viewport, sx - 10, spark_y, spark);
                blend_px(frame, viewport, sx + 9, spark_y + 5, spark);
                if form == TransformKind::SuperSaiyan3 && (anim_tick / 3).is_multiple_of(2) {
                    let arc = [184, 244, 255, 230];
                    for dx in 0..5 {
                        let dy = if dx % 2 == 0 { 0 } else { 1 };
                        blend_px(frame, viewport, sx - 13 + dx, sy - 4 + dy, arc);
                        blend_px(frame, viewport, sx + 8 + dx, sy + 2 - dy, arc);
                    }
                }
            }
        }
    }
}

fn load_optional_sequence(
    dir: &Path,
    prefix: &str,
    count: usize,
    colours: &[[u8; 3]],
) -> Vec<Frame> {
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let path = dir.join(format!("{prefix}{idx}.png"));
        let Ok(bytes) = fs::read(&path) else {
            return Vec::new();
        };
        let Ok(decoded) = decode_indexed_png(&bytes) else {
            return Vec::new();
        };
        let rgba = decoded
            .pixels
            .iter()
            .map(|&index| match (index, colours.get(usize::from(index))) {
                (0, _) | (_, None) => [0, 0, 0, 0],
                (_, Some([r, g, b])) => [*r, *g, *b, 255],
            })
            .collect();
        out.push(Frame {
            width: decoded.width as usize,
            height: decoded.height as usize,
            rgba,
        });
    }
    out
}

const fn transform_aura_tint(kind: TransformKind) -> [u8; 3] {
    match kind {
        TransformKind::SuperSaiyan => [255, 255, 255],
        TransformKind::SuperSaiyan3 => [255, 255, 235],
        TransformKind::GreatSaiyaman => [140, 255, 176],
        TransformKind::FusionDance => [255, 232, 168],
    }
}

fn blend_px(frame: &mut [u8], viewport: FieldViewport, x: i32, y: i32, rgba: [u8; 4]) {
    let vw = viewport.width as i32;
    let vh = viewport.height as i32;
    if !(0..vw).contains(&x) || !(0..vh).contains(&y) || rgba[3] == 0 {
        return;
    }
    let dst = (y as usize * viewport.width as usize + x as usize) * 4;
    let a = u16::from(rgba[3]);
    let inv = 255 - a;
    for ch in 0..3 {
        frame[dst + ch] = ((u16::from(rgba[ch]) * a + u16::from(frame[dst + ch]) * inv) / 255) as u8;
    }
    frame[dst + 3] = 255;
}

fn blit_frame_tinted_alpha_in_viewport(
    frame: &mut [u8],
    viewport: FieldViewport,
    image: &Frame,
    left: i32,
    top: i32,
    tint: [u8; 3],
    alpha_scale: u8,
) {
    if alpha_scale == 0 {
        return;
    }
    for row in 0..image.height {
        let y = top + row as i32;
        for col in 0..image.width {
            let px = image.rgba[row * image.width + col];
            if px[3] == 0 {
                continue;
            }
            let r = ((u16::from(px[0]) * u16::from(tint[0])) / 255) as u8;
            let g = ((u16::from(px[1]) * u16::from(tint[1])) / 255) as u8;
            let b = ((u16::from(px[2]) * u16::from(tint[2])) / 255) as u8;
            let a = ((u16::from(px[3]) * u16::from(alpha_scale)) / 255) as u8;
            blend_px(frame, viewport, left + col as i32, y, [r, g, b, a]);
        }
    }
}

fn draw_soft_disc(
    frame: &mut [u8],
    viewport: FieldViewport,
    cx: i32,
    cy: i32,
    radius: i32,
    rgba: [u8; 4],
) {
    if radius <= 0 || rgba[3] == 0 {
        return;
    }
    let r2 = radius * radius;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d2 = dx * dx + dy * dy;
            if d2 > r2 {
                continue;
            }
            let falloff = ((r2 - d2) * i32::from(rgba[3])) / r2;
            blend_px(frame, viewport, cx + dx, cy + dy, [rgba[0], rgba[1], rgba[2], falloff as u8]);
        }
    }
}

/// Crisp pixel-art spiky golden flame silhouette fallback when `sprites/transform_aura/` PNGs
/// are not present in an older carved `assets/` directory.
fn draw_fallback_spiky_aura(
    frame: &mut [u8],
    viewport: FieldViewport,
    sx: i32,
    sy: i32,
    variant: usize,
    tint: [u8; 3],
    alpha: u8,
) {
    let outer = [
        ((255u16 * u16::from(tint[0])) / 255) as u8,
        ((204u16 * u16::from(tint[1])) / 255) as u8,
        ((32u16 * u16::from(tint[2])) / 255) as u8,
        alpha,
    ];
    let inner = [
        ((255u16 * u16::from(tint[0])) / 255) as u8,
        ((248u16 * u16::from(tint[1])) / 255) as u8,
        ((176u16 * u16::from(tint[2])) / 255) as u8,
        alpha,
    ];
    for dy in -28..=0 {
        // Tapered flame silhouette with spiky flickering peaks along the outer edge.
        let t = (dy + 28) as f32 / 28.0; // 0 at top tip, 1 at feet
        let base_half = (13.0 * (1.0 - (1.0 - t) * (1.0 - t) * 0.85)) as i32;
        let spike = if ((dy + variant as i32 * 3).rem_euclid(5)) == 0 { 2 } else { 0 };
        let half = (base_half + spike).max(1);
        for dx in -half..=half {
            let edge = half - dx.abs();
            if edge <= 2 {
                blend_px(frame, viewport, sx + dx, sy + dy, outer);
            } else if edge <= 4 {
                blend_px(frame, viewport, sx + dx, sy + dy, inner);
            }
        }
    }
}

fn put_glow_pixel(frame: &mut [u8], viewport: FieldViewport, x: i32, y: i32, rgba: [u8; 4]) {
    put_pixel_in_viewport(frame, viewport, x, y, rgba);
}

/// Draws a layered cyan-white Kamehameha energy sphere centered at `(cx, cy)`.
fn draw_ki_orb_in_viewport(
    frame: &mut [u8],
    viewport: FieldViewport,
    cx: i32,
    cy: i32,
    radius: i32,
) {
    let r2 = radius * radius;
    let mid_r2 = (radius * 2 / 3) * (radius * 2 / 3);
    let core_r2 = (radius / 3).max(1) * (radius / 3).max(1);
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d2 = dx * dx + dy * dy;
            if d2 > r2 {
                continue;
            }
            let col = if d2 <= core_r2 {
                [248, 254, 255, 255]
            } else if d2 <= mid_r2 {
                [128, 224, 255, 255]
            } else {
                [48, 152, 248, 255]
            };
            put_pixel_in_viewport(frame, viewport, cx + dx, cy + dy, col);
        }
    }
}

/// Blits a Kamehameha body segment clipped strictly to `max_len` pixels along its travel axis so
/// short beams (`length < 32`) never overshoot past the beam head.
#[allow(clippy::too_many_arguments)]
fn blit_clipped_beam_segment(
    frame: &mut [u8],
    viewport: FieldViewport,
    image: &Frame,
    info: &ProjectileFrame,
    left: i32,
    top: i32,
    facing: usize,
    max_len: i32,
) {
    let vw = i32::try_from(viewport.width).unwrap_or(0);
    let vh = i32::try_from(viewport.height).unwrap_or(0);
    let limit = max_len.clamp(0, 32) as usize;
    for row in 0..image.height {
        let keep_row = match facing {
            0 => row < limit,                      // Down: keep top `limit` rows
            1 => row + limit >= image.height,      // Up: keep bottom `limit` rows
            _ => true,
        };
        if !keep_row {
            continue;
        }
        let src_row = if info.vflip {
            image.height - 1 - row
        } else {
            row
        };
        let y = top + i32::try_from(row).unwrap_or(0);
        if !(0..vh).contains(&y) {
            continue;
        }
        for col in 0..image.width {
            let keep_col = match facing {
                2 => col + limit >= image.width, // Left: keep right `limit` cols
                3 => col < limit,                // Right: keep left `limit` cols
                _ => true,
            };
            if !keep_col {
                continue;
            }
            let src_col = if info.hflip {
                image.width - 1 - col
            } else {
                col
            };
            let pixel = image.rgba[src_row * image.width + src_col];
            if pixel[3] == 0 {
                continue;
            }
            let x = left + i32::try_from(col).unwrap_or(0);
            if !(0..vw).contains(&x) {
                continue;
            }
            let dst = (y as usize * viewport.width as usize + x as usize) * 4;
            frame[dst..dst + 4].copy_from_slice(&pixel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buus_formats::field_camera::{GBA_VIEWPORT, WIDESCREEN_16_9_VIEWPORT};

    #[test]
    fn put_pixel_in_viewport_writes_across_full_widescreen_buffer() {
        let vp = WIDESCREEN_16_9_VIEWPORT;
        let mut frame = vec![0_u8; (vp.width * vp.height * 4) as usize];
        put_pixel_in_viewport(&mut frame, vp, 400, 220, [10, 20, 30, 255]);
        let idx = (220 * vp.width as usize + 400) * 4;
        assert_eq!(&frame[idx..idx + 4], &[10, 20, 30, 255]);
        // Out of bounds is safely ignored.
        put_pixel_in_viewport(&mut frame, vp, -1, 0, [255, 0, 0, 255]);
        put_pixel_in_viewport(&mut frame, vp, 426, 240, [255, 0, 0, 255]);
    }

    #[test]
    fn viewport_culling_and_tile_bounds_cover_widescreen_and_gba() {
        assert!(is_rect_visible_in_viewport(
            410,
            220,
            32,
            32,
            WIDESCREEN_16_9_VIEWPORT
        ));
        assert!(!is_rect_visible_in_viewport(410, 220, 32, 32, GBA_VIEWPORT));
        assert!(!is_rect_visible_in_viewport(
            -32,
            0,
            32,
            32,
            WIDESCREEN_16_9_VIEWPORT
        ));
        assert_eq!(
            visible_tile_bounds((16, 8), WIDESCREEN_16_9_VIEWPORT, 8, (128, 64)),
            (2, 1, 56, 31)
        );
    }

    #[test]
    fn kamehameha_beam_never_overshoots_head_and_draws_charge_orb() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let gfx = FieldGraphics::load(&assets).expect("field graphics load");
        let vp = WIDESCREEN_16_9_VIEWPORT;
        let mut stats = buus_formats::combat::PlayerStats {
            hp: 135,
            max_hp: 135,
            ki: 90,
            max_ki: 90,
            strength: 20,
            power: 20,
            endurance: 20,
            speed: 20,
            exp: 0,
            stat_points: 0,
        };
        // Facing right (3) at (100, 100)
        let mut beam = KiBeam::start(&mut stats, 0, 3, (100, 100), 16).expect("beam starts");
        let mut charge_buf = vec![0u8; (vp.width * vp.height * 4) as usize];
        gfx.draw_beam_in_viewport(&mut charge_buf, vp, &beam, (0, 0));
        assert!(
            charge_buf.iter().any(|&b| b != 0),
            "Kamehameha must draw a glowing charge orb during CHARGE_FRAMES"
        );

        // Advance past 24 charge frames + 4 firing frames (extension = 12px, non-multiple of 32)
        for _ in 0..28 {
            beam.step(&mut stats, true, 16, |_| true, |_| true, |_, _| false);
        }
        assert_eq!(beam.extension(), 15);
        let (hx, _) = beam.head();
        let mut fire_buf = vec![0u8; (vp.width * vp.height * 4) as usize];
        gfx.draw_beam_in_viewport(&mut fire_buf, vp, &beam, (0, 0));
        // Head sprite is 16px wide starting at hx -> max valid x is hx + 15.
        // Old unclipped 32px body drew out to ox + 31 = hx + 19!
        let mut max_drawn_x = 0usize;
        for y in 0..vp.height as usize {
            for x in 0..vp.width as usize {
                if fire_buf[(y * vp.width as usize + x) * 4 + 3] != 0 {
                    max_drawn_x = max_drawn_x.max(x);
                }
            }
        }
        assert!(
            max_drawn_x <= (hx + 15) as usize,
            "beam body overshot past head tip: max_x={max_drawn_x}, head_right={}",
            hx + 15
        );
    }
}
