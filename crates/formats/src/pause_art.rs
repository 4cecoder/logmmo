//! Pause menu sprites cut from the extracted page images (`assets/ui/pause/*.png`, indexed PNGs of
//! the captured BG layer, see `docs/re/pause-menu.md` Graphics). The icons (the shoulder tabs, the
//! footer buttons, the goal star and the equip cursor) are cut from the pages at the positions the
//! page draws them. Their pixels are the page's own: the caller draws them over the page's panel,
//! and the palette index of the page's background is transparent.

use crate::png::{DecodedIndexedPng, PngDecodeError, decode_indexed_png};

/// A cut-out sprite: RGBA pixels, row by row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sprite {
    pub width: usize,
    pub height: usize,
    /// `width * height * 4` bytes; the alpha is 0 where the page's background index is.
    pub rgba: Vec<u8>,
}

/// A rectangle of a page image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

#[derive(Debug)]
pub enum PauseArtError {
    Png(PngDecodeError),
    /// The PNG has no palette chunk.
    NoPalette,
    /// The rectangle is not inside the page.
    OutOfPage,
}

impl std::fmt::Display for PauseArtError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Png(error) => write!(formatter, "pause art: {error}"),
            Self::NoPalette => write!(formatter, "pause art: the page has no palette"),
            Self::OutOfPage => write!(formatter, "pause art: the rectangle is outside the page"),
        }
    }
}

impl std::error::Error for PauseArtError {}

/// A decoded page: its palette and indexed pixels.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Page {
    pub width: usize,
    pub height: usize,
    pub palette: Vec<[u8; 3]>,
    pub indices: Vec<u8>,
}

/// Loads an icon PNG (`assets/ui/pause/icons`, written by `tools/extract_pause_icons.py`): its
/// index 0 is the transparent colour.
///
/// # Errors
/// Fails when the PNG does not decode or has no palette.
pub fn decode_icon(bytes: &[u8]) -> Result<Sprite, PauseArtError> {
    let page = decode_page(bytes)?;
    let whole = PageRect {
        x: 0,
        y: 0,
        width: page.width,
        height: page.height,
    };
    page.cut(whole, 0)
}

/// Reads the palette (`PLTE`) and the indexed pixels of a page PNG.
///
/// # Errors
/// Fails when the PNG does not decode or has no palette.
pub fn decode_page(bytes: &[u8]) -> Result<Page, PauseArtError> {
    let decoded: DecodedIndexedPng = decode_indexed_png(bytes).map_err(PauseArtError::Png)?;
    let palette = palette_chunk(bytes).ok_or(PauseArtError::NoPalette)?;
    Ok(Page {
        width: usize::try_from(decoded.width).unwrap_or(0),
        height: usize::try_from(decoded.height).unwrap_or(0),
        palette,
        indices: decoded.pixels,
    })
}

impl Page {
    /// Cuts `rect` out of the page. The background index (`background`) is transparent.
    ///
    /// # Errors
    /// Fails when the rectangle is not inside the page.
    pub fn cut(&self, rect: PageRect, background: u8) -> Result<Sprite, PauseArtError> {
        if rect.x + rect.width > self.width || rect.y + rect.height > self.height {
            return Err(PauseArtError::OutOfPage);
        }
        let mut rgba = Vec::with_capacity(rect.width * rect.height * 4);
        for row in rect.y..rect.y + rect.height {
            for column in rect.x..rect.x + rect.width {
                let index = self.indices[row * self.width + column];
                if index == background {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    let [red, green, blue] = self
                        .palette
                        .get(usize::from(index))
                        .copied()
                        .unwrap_or([0, 0, 0]);
                    rgba.extend_from_slice(&[red, green, blue, 255]);
                }
            }
        }
        Ok(Sprite {
            width: rect.width,
            height: rect.height,
            rgba,
        })
    }
}

/// The entries of the first `PLTE` chunk, or `None` when there is none.
fn palette_chunk(bytes: &[u8]) -> Option<Vec<[u8; 3]>> {
    let mut cursor = bytes.get(8..)?;
    while cursor.len() >= 12 {
        let length =
            usize::try_from(u32::from_be_bytes(cursor.get(0..4)?.try_into().ok()?)).ok()?;
        let kind = cursor.get(4..8)?;
        let data = cursor.get(8..8 + length)?;
        if kind == b"PLTE" {
            return Some(data.as_chunks::<3>().0.to_vec());
        }
        cursor = cursor.get(12 + length..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{PageRect, decode_page};

    fn tiny_page() -> Vec<u8> {
        let palette = [[0, 0, 0], [255, 0, 0], [0, 255, 0]];
        let pixels = [0, 1, 2, 0];
        crate::png::indexed_png(2, 2, &pixels, &palette, false).expect("the test page encodes")
    }

    #[test]
    fn a_cut_maps_palette_indices_and_makes_the_background_transparent() {
        let page = decode_page(&tiny_page()).expect("the page decodes");
        let sprite = page
            .cut(
                PageRect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                0,
            )
            .expect("the cut is inside the page");
        assert_eq!(&sprite.rgba[0..4], &[0, 0, 0, 0]);
        assert_eq!(&sprite.rgba[4..8], &[255, 0, 0, 255]);
        assert_eq!(&sprite.rgba[8..12], &[0, 255, 0, 255]);
    }

    #[test]
    fn a_cut_outside_the_page_is_an_error() {
        let page = decode_page(&tiny_page()).expect("the page decodes");
        let outside = PageRect {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        };
        assert!(page.cut(outside, 0).is_err());
    }
}
