use std::error::Error;
use std::fmt::{Display, Formatter};

pub const SCREENBLOCK_SIDE_TILES: usize = 32;
pub const TILE_SIDE_PIXELS: usize = 8;
pub const MAP_SIDE_PIXELS: usize = SCREENBLOCK_SIDE_TILES * TILE_SIDE_PIXELS;
pub const VIEW_WIDTH_PIXELS: usize = 240;
pub const VIEW_HEIGHT_PIXELS: usize = 160;
pub const SCREENBLOCK_BYTES: usize = SCREENBLOCK_SIDE_TILES * SCREENBLOCK_SIDE_TILES * 2;
pub const PALETTE_BYTES: usize = 0x200;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapRenderError {
    InvalidScreenblockSize(usize),
    InvalidTileDataSize(usize),
    PaletteTooSmall(usize),
    TileIndexOutOfBounds { index: usize, count: usize },
}

impl Display for MapRenderError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidScreenblockSize(size) => write!(
                formatter,
                "screenblock has {size:#x} bytes; expected {SCREENBLOCK_BYTES:#x}"
            ),
            Self::InvalidTileDataSize(size) => write!(
                formatter,
                "tile data has {size} bytes; expected a multiple of 64"
            ),
            Self::PaletteTooSmall(size) => {
                write!(
                    formatter,
                    "palette has {size:#x} bytes; expected at least {PALETTE_BYTES:#x}"
                )
            }
            Self::TileIndexOutOfBounds { index, count } => {
                write!(
                    formatter,
                    "screenblock references tile {index}, but only {count} are loaded"
                )
            }
        }
    }
}

impl Error for MapRenderError {}

pub fn render_screenblock_rgb(
    screenblock: &[u8],
    tiles: &[u8],
    palette: &[u8],
) -> Result<Vec<u8>, MapRenderError> {
    if screenblock.len() != SCREENBLOCK_BYTES {
        return Err(MapRenderError::InvalidScreenblockSize(screenblock.len()));
    }
    if !tiles.len().is_multiple_of(64) {
        return Err(MapRenderError::InvalidTileDataSize(tiles.len()));
    }
    if palette.len() < PALETTE_BYTES {
        return Err(MapRenderError::PaletteTooSmall(palette.len()));
    }

    let tile_count = tiles.len() / 64;
    let mut pixels = vec![0; MAP_SIDE_PIXELS * MAP_SIDE_PIXELS * 3];
    for map_y in 0..SCREENBLOCK_SIDE_TILES {
        for map_x in 0..SCREENBLOCK_SIDE_TILES {
            let entry_offset = (map_y * SCREENBLOCK_SIDE_TILES + map_x) * 2;
            let entry =
                u16::from_le_bytes([screenblock[entry_offset], screenblock[entry_offset + 1]]);
            let tile_index = usize::from(entry & 0x03ff);
            if tile_index >= tile_count {
                return Err(MapRenderError::TileIndexOutOfBounds {
                    index: tile_index,
                    count: tile_count,
                });
            }
            let tile_start = tile_index * 64;
            for pixel_y in 0..TILE_SIDE_PIXELS {
                for pixel_x in 0..TILE_SIDE_PIXELS {
                    let source_x = if entry & 0x0400 != 0 {
                        TILE_SIDE_PIXELS - 1 - pixel_x
                    } else {
                        pixel_x
                    };
                    let source_y = if entry & 0x0800 != 0 {
                        TILE_SIDE_PIXELS - 1 - pixel_y
                    } else {
                        pixel_y
                    };
                    let color_index =
                        usize::from(tiles[tile_start + source_y * TILE_SIDE_PIXELS + source_x]);
                    let color_offset = color_index * 2;
                    let color =
                        u16::from_le_bytes([palette[color_offset], palette[color_offset + 1]]);
                    let output_x = map_x * TILE_SIDE_PIXELS + pixel_x;
                    let output_y = map_y * TILE_SIDE_PIXELS + pixel_y;
                    let output_offset = (output_y * MAP_SIDE_PIXELS + output_x) * 3;
                    pixels[output_offset] = ((color & 0x001f) << 3) as u8;
                    pixels[output_offset + 1] = (((color >> 5) & 0x001f) << 3) as u8;
                    pixels[output_offset + 2] = (((color >> 10) & 0x001f) << 3) as u8;
                }
            }
        }
    }
    Ok(pixels)
}

pub fn render_screenblock_viewport_rgb(
    screenblock: &[u8],
    tiles: &[u8],
    palette: &[u8],
    scroll_x: usize,
    scroll_y: usize,
) -> Result<Vec<u8>, MapRenderError> {
    let map = render_screenblock_rgb(screenblock, tiles, palette)?;
    let scroll_x = scroll_x.min(MAP_SIDE_PIXELS - VIEW_WIDTH_PIXELS);
    let scroll_y = scroll_y.min(MAP_SIDE_PIXELS - VIEW_HEIGHT_PIXELS);
    let mut viewport = vec![0; VIEW_WIDTH_PIXELS * VIEW_HEIGHT_PIXELS * 3];
    for y in 0..VIEW_HEIGHT_PIXELS {
        for x in 0..VIEW_WIDTH_PIXELS {
            let source_x = x + scroll_x;
            let source_y = y + scroll_y;
            let source = (source_y * MAP_SIDE_PIXELS + source_x) * 3;
            let destination = (y * VIEW_WIDTH_PIXELS + x) * 3;
            viewport[destination..destination + 3].copy_from_slice(&map[source..source + 3]);
        }
    }
    Ok(viewport)
}

pub fn render_circular_screenblock_viewport_rgb(
    screenblock: &[u8],
    tiles: &[u8],
    palette: &[u8],
    scroll_x: usize,
    scroll_y: usize,
) -> Result<Vec<u8>, MapRenderError> {
    let map = render_screenblock_rgb(screenblock, tiles, palette)?;
    let mut viewport = vec![0; VIEW_WIDTH_PIXELS * VIEW_HEIGHT_PIXELS * 3];
    for y in 0..VIEW_HEIGHT_PIXELS {
        for x in 0..VIEW_WIDTH_PIXELS {
            let source_x = (x + scroll_x) % MAP_SIDE_PIXELS;
            let source_y = (y + scroll_y) % MAP_SIDE_PIXELS;
            let source = (source_y * MAP_SIDE_PIXELS + source_x) * 3;
            let destination = (y * VIEW_WIDTH_PIXELS + x) * 3;
            viewport[destination..destination + 3].copy_from_slice(&map[source..source + 3]);
        }
    }
    Ok(viewport)
}

pub fn max_screenblock_scroll_tiles(screenblock: &[u8]) -> Result<(u8, u8), MapRenderError> {
    if screenblock.len() != SCREENBLOCK_BYTES {
        return Err(MapRenderError::InvalidScreenblockSize(screenblock.len()));
    }
    let mut max_x = None;
    let mut max_y = None;
    for (index, bytes) in screenblock.as_chunks::<2>().0.iter().enumerate() {
        if u16::from_le_bytes(*bytes) == 0 {
            continue;
        }
        let x = index % SCREENBLOCK_SIDE_TILES;
        let y = index / SCREENBLOCK_SIDE_TILES;
        max_x = Some(max_x.map_or(x, |current: usize| current.max(x)));
        max_y = Some(max_y.map_or(y, |current: usize| current.max(y)));
    }
    let Some((max_x, max_y)) = max_x.zip(max_y) else {
        return Ok((0, 0));
    };
    let content_width = (max_x + 1) * TILE_SIDE_PIXELS;
    let content_height = (max_y + 1) * TILE_SIDE_PIXELS;
    Ok((
        content_width.saturating_sub(VIEW_WIDTH_PIXELS) as u8 / TILE_SIDE_PIXELS as u8,
        content_height.saturating_sub(VIEW_HEIGHT_PIXELS) as u8 / TILE_SIDE_PIXELS as u8,
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        MAP_SIDE_PIXELS, MapRenderError, SCREENBLOCK_BYTES, VIEW_HEIGHT_PIXELS, VIEW_WIDTH_PIXELS,
        max_screenblock_scroll_tiles, render_circular_screenblock_viewport_rgb,
        render_screenblock_rgb, render_screenblock_viewport_rgb,
    };

    #[test]
    fn renders_8bpp_tiles_with_screenblock_flip_flags_and_palette() {
        let mut screenblock = vec![0; SCREENBLOCK_BYTES];
        screenblock[0..2].copy_from_slice(&0x0401_u16.to_le_bytes());
        let mut tiles = vec![0; 2 * 64];
        for (index, pixel) in tiles[64..].iter_mut().enumerate() {
            *pixel = (index + 1) as u8;
        }
        let mut palette = vec![0; 512];
        palette[8 * 2..8 * 2 + 2].copy_from_slice(&0x001f_u16.to_le_bytes());

        let pixels = render_screenblock_rgb(&screenblock, &tiles, &palette).unwrap();

        assert_eq!(pixels.len(), MAP_SIDE_PIXELS * MAP_SIDE_PIXELS * 3);
        assert_eq!(&pixels[0..3], &[248, 0, 0]);
    }

    #[test]
    fn rejects_screenblock_tiles_that_are_not_loaded() {
        let mut screenblock = vec![0; SCREENBLOCK_BYTES];
        screenblock[0..2].copy_from_slice(&1_u16.to_le_bytes());

        assert_eq!(
            render_screenblock_rgb(&screenblock, &[0; 64], &[0; 512]),
            Err(MapRenderError::TileIndexOutOfBounds { index: 1, count: 1 })
        );
    }

    #[test]
    fn renders_the_gba_viewport_at_a_pixel_scroll_offset() {
        let mut screenblock = vec![0; SCREENBLOCK_BYTES];
        for y in 0..32 {
            let offset = (y * 32 + 1) * 2;
            screenblock[offset..offset + 2].copy_from_slice(&1_u16.to_le_bytes());
        }
        let mut tiles = vec![0; 2 * 64];
        tiles[64..].fill(1);
        let mut palette = vec![0; 512];
        palette[2..4].copy_from_slice(&0x001f_u16.to_le_bytes());

        let viewport =
            render_screenblock_viewport_rgb(&screenblock, &tiles, &palette, 8, 0).unwrap();

        assert_eq!(viewport.len(), VIEW_WIDTH_PIXELS * VIEW_HEIGHT_PIXELS * 3);
        assert_eq!(&viewport[0..3], &[248, 0, 0]);
        assert_eq!(MAP_SIDE_PIXELS, 256);
    }

    #[test]
    fn clamps_viewport_scroll_to_the_loaded_screenblock_without_wrapping() {
        let mut screenblock = vec![0; SCREENBLOCK_BYTES];
        let tile_entry = (12 * 32 + 2) * 2;
        screenblock[tile_entry..tile_entry + 2].copy_from_slice(&2_u16.to_le_bytes());
        let mut tiles = vec![0; 3 * 64];
        tiles[2 * 64..].fill(1);
        let mut palette = vec![0; 512];
        palette[2..4].copy_from_slice(&0x001f_u16.to_le_bytes());

        let viewport =
            render_screenblock_viewport_rgb(&screenblock, &tiles, &palette, 255, 255).unwrap();

        assert_eq!(viewport.len(), VIEW_WIDTH_PIXELS * VIEW_HEIGHT_PIXELS * 3);
        assert_eq!(&viewport[0..3], &[248, 0, 0]);
    }

    #[test]
    fn circular_viewport_wraps_at_the_screenblock_edge() {
        let mut screenblock = vec![0; SCREENBLOCK_BYTES];
        let edge_tile = 31 * 2;
        screenblock[edge_tile..edge_tile + 2].copy_from_slice(&1_u16.to_le_bytes());
        let mut tiles = vec![0; 2 * 64];
        tiles[64..].fill(1);
        let mut palette = vec![0; 512];
        palette[2..4].copy_from_slice(&0x001f_u16.to_le_bytes());

        let viewport =
            render_circular_screenblock_viewport_rgb(&screenblock, &tiles, &palette, 31 * 8, 0)
                .unwrap();

        assert_eq!(&viewport[0..3], &[248, 0, 0]);
        let next_tile_pixel = 8 * 3;
        assert_eq!(&viewport[next_tile_pixel..next_tile_pixel + 3], &[0, 0, 0]);
    }

    #[test]
    fn computes_zero_scroll_for_a_viewport_sized_map() {
        let mut screenblock = vec![0; SCREENBLOCK_BYTES];
        for y in 0..20 {
            for x in 0..30 {
                let offset = (y * 32 + x) * 2;
                screenblock[offset..offset + 2].copy_from_slice(&1_u16.to_le_bytes());
            }
        }

        assert_eq!(max_screenblock_scroll_tiles(&screenblock), Ok((0, 0)));
    }
}
