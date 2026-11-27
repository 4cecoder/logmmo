use std::error::Error;
use std::fmt::{Display, Formatter};

pub const FRAME_WIDTH: usize = 240;
pub const FRAME_HEIGHT: usize = 160;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndexedFrameError {
    PaletteTooSmall(usize),
}

impl Display for IndexedFrameError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PaletteTooSmall(size) => {
                write!(formatter, "palette has {size} bytes; 512 are required")
            }
        }
    }
}

impl Error for IndexedFrameError {}

pub fn gba_color_to_rgba(color: u16) -> [u8; 4] {
    let expand = |value: u16| (value << 3) as u8;
    [
        expand(color & 0x1f),
        expand((color >> 5) & 0x1f),
        expand((color >> 10) & 0x1f),
        0xff,
    ]
}

pub fn indexed_pixels_to_rgba(pixels: &[u8], palette: &[u8]) -> Result<Vec<u8>, IndexedFrameError> {
    if palette.len() < 512 {
        return Err(IndexedFrameError::PaletteTooSmall(palette.len()));
    }
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for &index in pixels {
        let palette_offset = usize::from(index) * 2;
        let color = u16::from_le_bytes([palette[palette_offset], palette[palette_offset + 1]]);
        rgba.extend_from_slice(&gba_color_to_rgba(color));
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::{IndexedFrameError, indexed_pixels_to_rgba};

    #[test]
    fn expands_indexed_pixels_through_the_bgr555_palette() {
        let mut palette = vec![0; 512];
        palette[2..4].copy_from_slice(&0x001f_u16.to_le_bytes());
        palette[4..6].copy_from_slice(&0x03e0_u16.to_le_bytes());

        assert_eq!(
            indexed_pixels_to_rgba(&[1, 2], &palette),
            Ok(vec![248, 0, 0, 255, 0, 248, 0, 255])
        );
    }

    #[test]
    fn rejects_a_palette_shorter_than_gba_palette_ram() {
        assert_eq!(
            indexed_pixels_to_rgba(&[], &[0; 510]),
            Err(IndexedFrameError::PaletteTooSmall(510))
        );
    }
}
