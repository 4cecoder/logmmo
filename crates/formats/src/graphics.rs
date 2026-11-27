use std::error::Error;
use std::fmt::{Display, Formatter};

pub const BG_MAP_SIDE: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackgroundMap {
    tiles: [u16; BG_MAP_SIDE * BG_MAP_SIDE],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidMapRect {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

impl BackgroundMap {
    pub fn new() -> Self {
        Self {
            tiles: [0; BG_MAP_SIDE * BG_MAP_SIDE],
        }
    }

    pub fn tiles(&self) -> &[u16; BG_MAP_SIDE * BG_MAP_SIDE] {
        &self.tiles
    }

    pub fn fill_sequential(
        &mut self,
        left: usize,
        top: usize,
        right: usize,
        bottom: usize,
        first_tile: u16,
    ) -> Result<(), InvalidMapRect> {
        if left > right || top > bottom || right > BG_MAP_SIDE || bottom > BG_MAP_SIDE {
            return Err(InvalidMapRect {
                left,
                top,
                right,
                bottom,
            });
        }

        let mut tile = first_tile;
        for y in top..bottom {
            for x in left..right {
                self.tiles[y * BG_MAP_SIDE + x] = tile;
                tile = tile.wrapping_add(1);
            }
        }
        Ok(())
    }
}

impl Default for BackgroundMap {
    fn default() -> Self {
        Self::new()
    }
}

impl Display for InvalidMapRect {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "invalid GBA map rectangle ({}, {})..({}, {})",
            self.left, self.top, self.right, self.bottom
        )
    }
}

impl Error for InvalidMapRect {}
