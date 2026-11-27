use std::error::Error;
use std::fmt::{Display, Formatter};

use crate::gba::{FRAME_HEIGHT, FRAME_WIDTH, gba_color_to_rgba};

const VRAM_BYTES: usize = 0x18000;
const BG_PALETTE_BYTES: usize = 0x200;
const OBJ_PALETTE_OFFSET: usize = 0x200;
const OAM_BYTES: usize = 0x400;
const SCREENBLOCK_BYTES: usize = 0x800;
const OBJ_VRAM_OFFSET: usize = 0x10000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextBackgroundRegisters {
    pub control: u16,
    pub horizontal_offset: u16,
    pub vertical_offset: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextDisplayRegisters {
    pub display_control: u16,
    pub backgrounds: [TextBackgroundRegisters; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextComposeError {
    UnsupportedDisplayMode(u8),
    VramTooSmall(usize),
    PaletteTooSmall(usize),
    ObjectPaletteTooSmall(usize),
    OamTooSmall(usize),
    InvalidFrameSize(usize),
}

impl Display for TextComposeError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedDisplayMode(mode) => {
                write!(formatter, "GBA display mode {mode} is not text mode 0")
            }
            Self::VramTooSmall(size) => {
                write!(
                    formatter,
                    "GBA VRAM has {size:#x} bytes; {VRAM_BYTES:#x} required"
                )
            }
            Self::PaletteTooSmall(size) => write!(
                formatter,
                "GBA palette RAM has {size:#x} bytes; {BG_PALETTE_BYTES:#x} required"
            ),
            Self::ObjectPaletteTooSmall(size) => write!(
                formatter,
                "GBA palette RAM has {size:#x} bytes; {:#x} required for OBJ colors",
                OBJ_PALETTE_OFFSET + BG_PALETTE_BYTES
            ),
            Self::OamTooSmall(size) => {
                write!(
                    formatter,
                    "GBA OAM has {size:#x} bytes; {OAM_BYTES:#x} required"
                )
            }
            Self::InvalidFrameSize(size) => write!(
                formatter,
                "RGBA frame has {size} bytes; {} required",
                FRAME_WIDTH * FRAME_HEIGHT * 4
            ),
        }
    }
}

impl Error for TextComposeError {}

pub fn compose_text_backgrounds(
    vram: &[u8],
    palette: &[u8],
    registers: TextDisplayRegisters,
) -> Result<Vec<u8>, TextComposeError> {
    let mode = (registers.display_control & 7) as u8;
    if mode != 0 {
        return Err(TextComposeError::UnsupportedDisplayMode(mode));
    }
    if vram.len() < VRAM_BYTES {
        return Err(TextComposeError::VramTooSmall(vram.len()));
    }
    if palette.len() < BG_PALETTE_BYTES {
        return Err(TextComposeError::PaletteTooSmall(palette.len()));
    }

    let mut pixels = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
    let backdrop = palette_color(palette, 0);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&backdrop);
    }

    for priority in (0..=3).rev() {
        for layer in (0..4).rev() {
            let background = registers.backgrounds[layer];
            if background.control & 3 == priority
                && registers.display_control & (1 << (8 + layer)) != 0
            {
                compose_one_background(vram, palette, background, &mut pixels);
            }
        }
    }
    Ok(pixels)
}

pub fn compose_objects(
    vram: &[u8],
    palette: &[u8],
    oam: &[u8],
    display_control: u16,
    pixels: &mut [u8],
) -> Result<(), TextComposeError> {
    let mode = (display_control & 7) as u8;
    if mode != 0 {
        return Err(TextComposeError::UnsupportedDisplayMode(mode));
    }
    if vram.len() < VRAM_BYTES {
        return Err(TextComposeError::VramTooSmall(vram.len()));
    }
    if palette.len() < OBJ_PALETTE_OFFSET + BG_PALETTE_BYTES {
        return Err(TextComposeError::ObjectPaletteTooSmall(palette.len()));
    }
    if oam.len() < OAM_BYTES {
        return Err(TextComposeError::OamTooSmall(oam.len()));
    }
    if pixels.len() != FRAME_WIDTH * FRAME_HEIGHT * 4 {
        return Err(TextComposeError::InvalidFrameSize(pixels.len()));
    }
    if display_control & (1 << 12) == 0 {
        return Ok(());
    }

    let one_dimensional_mapping = display_control & (1 << 6) != 0;
    let mut objects = Vec::new();
    for index in 0..128 {
        let offset = index * 8;
        let attr0 = read_oam_halfword(oam, offset);
        let attr1 = read_oam_halfword(oam, offset + 2);
        let attr2 = read_oam_halfword(oam, offset + 4);
        let object_mode = ((attr0 >> 8) & 3) as u8;
        if object_mode == 2 {
            continue;
        }
        if object_mode == 3 {
            continue;
        }
        let priority = (attr2 >> 10) & 3;
        if priority != 0 {
            continue;
        }
        objects.push((index, attr0, attr1, attr2, object_mode));
    }

    for (_index, attr0, attr1, attr2, object_mode) in objects.into_iter().rev() {
        let shape = (attr0 >> 14) & 3;
        let size = ((attr1 >> 14) & 3) as usize;
        let Some((width, height)) = object_dimensions(shape, size) else {
            continue;
        };
        let is_8bpp = attr0 & (1 << 13) != 0;
        let tile_index = (attr2 & 0x03ff) as usize;
        let palette_bank = ((attr2 >> 12) & 15) as usize;
        let (x, y) = object_position(attr0, attr1, width, height);
        let affine_matrix = if object_mode == 1 {
            Some(read_affine_matrix(oam, ((attr1 >> 9) & 31) as usize))
        } else {
            None
        };
        if affine_matrix.is_some_and(|matrix| matrix != [0x100, 0, 0, 0x100]) {
            continue;
        }
        let tile_bytes = if is_8bpp { 64 } else { 32 };
        let base_address = OBJ_VRAM_OFFSET + tile_index * 32;
        let tile_stride = if one_dimensional_mapping {
            (width / 8) * tile_bytes
        } else {
            32 * tile_bytes
        };
        for source_y in 0..height {
            let target_y = y + source_y as i32;
            if !(0..FRAME_HEIGHT as i32).contains(&target_y) {
                continue;
            }
            for source_x in 0..width {
                let target_x = x + source_x as i32;
                if !(0..FRAME_WIDTH as i32).contains(&target_x) {
                    continue;
                }
                let mut sample_x = source_x;
                let mut sample_y = source_y;
                if object_mode == 0 {
                    if attr1 & (1 << 12) != 0 {
                        sample_x = width - 1 - sample_x;
                    }
                    if attr1 & (1 << 13) != 0 {
                        sample_y = height - 1 - sample_y;
                    }
                }
                let tile_address = base_address
                    + (sample_y / 8) * tile_stride
                    + (sample_x / 8) * tile_bytes
                    + (sample_y & 7) * (if is_8bpp { 8 } else { 4 })
                    + (if is_8bpp {
                        sample_x & 7
                    } else {
                        (sample_x & 7) / 2
                    });
                let Some(&packed_pixel) = vram.get(tile_address) else {
                    continue;
                };
                let color_index = if is_8bpp {
                    packed_pixel as usize
                } else if sample_x & 1 == 0 {
                    (packed_pixel & 0x0f) as usize
                } else {
                    (packed_pixel >> 4) as usize
                };
                if color_index == 0 {
                    continue;
                }
                let color_index = OBJ_PALETTE_OFFSET / 2
                    + if is_8bpp {
                        color_index
                    } else {
                        palette_bank * 16 + color_index
                    };
                let color = palette_color(palette, color_index);
                let destination = (target_y as usize * FRAME_WIDTH + target_x as usize) * 4;
                pixels[destination..destination + 4].copy_from_slice(&color);
            }
        }
    }
    Ok(())
}

pub fn compose_gba_frame(
    vram: &[u8],
    palette: &[u8],
    oam: &[u8],
    registers: TextDisplayRegisters,
) -> Result<Vec<u8>, TextComposeError> {
    let mode = (registers.display_control & 7) as u8;
    if mode != 0 {
        return Err(TextComposeError::UnsupportedDisplayMode(mode));
    }
    if vram.len() < VRAM_BYTES {
        return Err(TextComposeError::VramTooSmall(vram.len()));
    }
    if palette.len() < OBJ_PALETTE_OFFSET + BG_PALETTE_BYTES {
        return Err(TextComposeError::ObjectPaletteTooSmall(palette.len()));
    }
    if oam.len() < OAM_BYTES {
        return Err(TextComposeError::OamTooSmall(oam.len()));
    }
    let mut pixels = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
    let backdrop = palette_color(palette, 0);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&backdrop);
    }
    let mut priority_oam = oam.to_vec();
    for priority in (0..=3).rev() {
        for layer in (0..4).rev() {
            let background = registers.backgrounds[layer];
            if background.control & 3 == priority
                && registers.display_control & (1 << (8 + layer)) != 0
            {
                compose_one_background(vram, palette, background, &mut pixels);
            }
        }
        for index in 0..128 {
            let offset = index * 8;
            let attr2 = read_oam_halfword(oam, offset + 4);
            let attr0 = read_oam_halfword(oam, offset);
            let object_priority = (attr2 >> 10) & 3;
            let mode = (attr0 >> 8) & 3;
            let new_mode = if object_priority == priority { mode } else { 2 };
            let updated_attr0 = (attr0 & !(3 << 8)) | (new_mode << 8);
            priority_oam[offset..offset + 2].copy_from_slice(&updated_attr0.to_le_bytes());
            let updated_attr2 = attr2 & !(3 << 10);
            priority_oam[offset + 4..offset + 6].copy_from_slice(&updated_attr2.to_le_bytes());
        }
        compose_objects(
            vram,
            palette,
            &priority_oam,
            registers.display_control,
            &mut pixels,
        )?;
    }
    Ok(pixels)
}

fn read_oam_halfword(oam: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([oam[offset], oam[offset + 1]])
}

fn read_affine_matrix(oam: &[u8], index: usize) -> [i16; 4] {
    let mut matrix = [0; 4];
    for (coefficient, slot) in matrix.iter_mut().zip(index * 4..index * 4 + 4) {
        *coefficient = read_oam_halfword(oam, slot * 8 + 6) as i16;
    }
    matrix
}

fn object_dimensions(shape: u16, size: usize) -> Option<(usize, usize)> {
    let dimensions = match shape {
        0 => [(8, 8), (16, 16), (32, 32), (64, 64)],
        1 => [(16, 8), (32, 8), (32, 16), (64, 32)],
        2 => [(8, 16), (8, 32), (16, 32), (32, 64)],
        _ => return None,
    };
    Some(dimensions[size])
}

fn object_position(attr0: u16, attr1: u16, width: usize, height: usize) -> (i32, i32) {
    let mut x = (attr1 & 0x01ff) as i32;
    let mut y = (attr0 & 0x00ff) as i32;
    if x >= 512 - width as i32 {
        x -= 512;
    }
    if y >= 256 - height as i32 {
        y -= 256;
    }
    (x, y)
}

fn compose_one_background(
    vram: &[u8],
    palette: &[u8],
    background: TextBackgroundRegisters,
    pixels: &mut [u8],
) {
    let control = background.control;
    let is_8bpp = control & 0x80 != 0;
    let size = ((control >> 14) & 3) as usize;
    let map_width_tiles = if size & 1 != 0 { 64 } else { 32 };
    let map_height_tiles = if size & 2 != 0 { 64 } else { 32 };
    let map_base = (((control >> 8) & 31) as usize) * SCREENBLOCK_BYTES;
    let tile_base = (((control >> 2) & 3) as usize) * 0x4000;
    let horizontal_offset = (background.horizontal_offset & 0x1ff) as usize;
    let vertical_offset = (background.vertical_offset & 0x1ff) as usize;

    for y in 0..FRAME_HEIGHT {
        let source_y = (y + vertical_offset) % (map_height_tiles * 8);
        let tile_y = source_y / 8;
        for x in 0..FRAME_WIDTH {
            let source_x = (x + horizontal_offset) % (map_width_tiles * 8);
            let tile_x = source_x / 8;
            let screen = (tile_y / 32) * (map_width_tiles / 32) + tile_x / 32;
            let map_address =
                map_base + screen * SCREENBLOCK_BYTES + ((tile_y & 31) * 32 + (tile_x & 31)) * 2;
            let Some(entry_bytes) = vram.get(map_address..map_address + 2) else {
                continue;
            };
            let entry = u16::from_le_bytes([entry_bytes[0], entry_bytes[1]]);
            let tile = (entry & 0x03ff) as usize;
            let mut pixel_x = source_x & 7;
            let mut pixel_y = source_y & 7;
            if entry & 0x0400 != 0 {
                pixel_x = 7 - pixel_x;
            }
            if entry & 0x0800 != 0 {
                pixel_y = 7 - pixel_y;
            }

            let tile_address = if is_8bpp {
                tile_base + tile * 64 + pixel_y * 8 + pixel_x
            } else {
                tile_base + tile * 32 + pixel_y * 4 + pixel_x / 2
            };
            let Some(&packed_pixel) = vram.get(tile_address) else {
                continue;
            };
            let color_index = if is_8bpp {
                packed_pixel as usize
            } else {
                let nibble = if pixel_x & 1 == 0 {
                    packed_pixel & 0x0f
                } else {
                    packed_pixel >> 4
                };
                ((entry >> 12) as usize) * 16 + nibble as usize
            };
            if color_index == 0 {
                continue;
            }
            let color = palette_color(palette, color_index);
            let destination = (y * FRAME_WIDTH + x) * 4;
            pixels[destination..destination + 4].copy_from_slice(&color);
        }
    }
}

fn palette_color(palette: &[u8], index: usize) -> [u8; 4] {
    let offset = index * 2;
    let color = u16::from_le_bytes([palette[offset], palette[offset + 1]]);
    gba_color_to_rgba(color)
}

#[cfg(test)]
mod tests {
    use super::{
        TextBackgroundRegisters, TextDisplayRegisters, compose_gba_frame, compose_objects,
        compose_text_backgrounds,
    };
    use crate::gba::{FRAME_HEIGHT, FRAME_WIDTH};

    #[test]
    fn uses_palette_entry_zero_for_the_backdrop() {
        let mut palette = [0; 0x200];
        palette[0..2].copy_from_slice(&0x001f_u16.to_le_bytes());
        let frame = compose_text_backgrounds(
            &[0; 0x18000],
            &palette,
            TextDisplayRegisters {
                display_control: 0,
                backgrounds: [TextBackgroundRegisters::default(); 4],
            },
        )
        .unwrap();
        assert_eq!(frame.len(), FRAME_WIDTH * FRAME_HEIGHT * 4);
        assert_eq!(&frame[..4], &[248, 0, 0, 255]);
        assert_eq!(&frame[frame.len() - 4..], &[248, 0, 0, 255]);
    }

    #[test]
    fn draws_a_4bpp_text_background_tile() {
        let mut vram = vec![0; 0x18000];
        vram[0..32].fill(0x11);
        vram[0x800..0x802].copy_from_slice(&0_u16.to_le_bytes());
        let mut palette = [0; 0x200];
        palette[2..4].copy_from_slice(&0x03e0_u16.to_le_bytes());
        let frame = compose_text_backgrounds(
            &vram,
            &palette,
            TextDisplayRegisters {
                display_control: 1 << 8,
                backgrounds: [
                    TextBackgroundRegisters {
                        control: 1 << 8,
                        ..TextBackgroundRegisters::default()
                    },
                    TextBackgroundRegisters::default(),
                    TextBackgroundRegisters::default(),
                    TextBackgroundRegisters::default(),
                ],
            },
        )
        .unwrap();

        assert_eq!(&frame[..4], &[0, 248, 0, 255]);
    }

    #[test]
    fn composites_captured_identity_affine_8bpp_obj_with_obj_palette() {
        let mut vram = vec![0; 0x18000];
        vram[0x17000..0x18000].fill(1);
        let mut palette = vec![0; 0x400];
        palette[0x202..0x204].copy_from_slice(&0x03e0_u16.to_le_bytes());
        let mut oam = vec![0; 0x400];
        write_oam(&mut oam, 0, 0x2108, 0xc028, 0x0380, 0x0100);
        write_oam(&mut oam, 1, 0x0200, 0, 0, 0);
        write_oam(&mut oam, 2, 0x0200, 0, 0, 0);
        write_oam(&mut oam, 3, 0x0200, 0, 0, 0x0100);
        let mut frame = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
        for pixel in frame.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }

        compose_objects(&vram, &palette, &oam, 0x1040, &mut frame).unwrap();

        let first = 0;
        let inside = (8 * FRAME_WIDTH + 40) * 4;
        let last = (71 * FRAME_WIDTH + 103) * 4;
        assert_eq!(&frame[first..first + 4], &[0, 0, 0, 255]);
        assert_eq!(&frame[inside..inside + 4], &[0, 248, 0, 255]);
        assert_eq!(&frame[last..last + 4], &[0, 248, 0, 255]);
    }

    #[test]
    fn composites_4bpp_obj_palette_bank_and_transparency() {
        let mut vram = vec![0; 0x18000];
        vram[0x10020..0x10040].fill(0x21);
        vram[0x10020 + 3] = 0;
        let mut palette = vec![0; 0x400];
        palette[0x242..0x244].copy_from_slice(&0x001f_u16.to_le_bytes());
        palette[0x244..0x246].copy_from_slice(&0x03e0_u16.to_le_bytes());
        let mut oam = vec![0; 0x400];
        write_oam(&mut oam, 0, 2, 1, 1 | (2 << 12), 0);
        let mut frame = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
        for pixel in frame.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }

        compose_objects(&vram, &palette, &oam, 0x1040, &mut frame).unwrap();

        let first = (2 * FRAME_WIDTH + 1) * 4;
        let second = first + 4;
        let transparent = (2 * FRAME_WIDTH + 8) * 4;
        assert_eq!(&frame[first..first + 4], &[248, 0, 0, 255]);
        assert_eq!(&frame[second..second + 4], &[0, 248, 0, 255]);
        assert_eq!(&frame[transparent..transparent + 4], &[0, 0, 0, 255]);
    }

    #[test]
    fn full_frame_compositor_draws_low_priority_actor_over_backdrop() {
        let mut vram = vec![0; 0x18000];
        vram[0x10000..0x10040].fill(1);
        let mut palette = vec![0; 0x400];
        palette[0x202..0x204].copy_from_slice(&0x03e0_u16.to_le_bytes());
        let mut oam = vec![0; 0x400];
        write_oam(&mut oam, 0, 0x2000, 0, 0x0c00, 0);
        for slot in 1..128 {
            write_oam(&mut oam, slot, 0x0200, 0, 0, 0);
        }

        let frame = compose_gba_frame(
            &vram,
            &palette,
            &oam,
            TextDisplayRegisters {
                display_control: 1 << 12 | 1 << 6,
                backgrounds: [TextBackgroundRegisters::default(); 4],
            },
        )
        .unwrap();

        let inside = 0;
        assert_eq!(&frame[inside..inside + 4], &[0, 248, 0, 255]);
    }

    fn write_oam(oam: &mut [u8], index: usize, attr0: u16, attr1: u16, attr2: u16, attr3: u16) {
        let offset = index * 8;
        oam[offset..offset + 2].copy_from_slice(&attr0.to_le_bytes());
        oam[offset + 2..offset + 4].copy_from_slice(&attr1.to_le_bytes());
        oam[offset + 4..offset + 6].copy_from_slice(&attr2.to_le_bytes());
        oam[offset + 6..offset + 8].copy_from_slice(&attr3.to_le_bytes());
    }
}
