use std::collections::HashMap;
use std::error::Error;
use std::fmt::{Display, Formatter};

pub const TILE_BYTES: usize = 64;
pub const RESOURCE_WINDOW_BYTES: usize = 0x4000;
/// 8bpp tiles in character memory: screenblock 28 (0xE000) is the first byte past tile 895.
pub const CHARACTER_TILE_LIMIT: usize = 0xE000 / TILE_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TileSource<'a> {
    pub selector: u8,
    pub decoded_bytes: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TileOrigin {
    pub selector: u8,
    pub source_tile: u8,
    pub atlas_tile: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexedTileAtlas {
    pub bytes: Vec<u8>,
    pub origins: Vec<TileOrigin>,
}

impl IndexedTileAtlas {
    /// Writes whole tiles at `first_tile`, after the assembled tiles, the way the original's
    /// shared tile uploads land in character memory. Tiles between the current end and
    /// `first_tile` are zero (transparent); tiles already present are overwritten.
    ///
    /// `origins` keeps describing only the indexed tiles; placed tiles have no index source.
    ///
    /// # Errors
    /// Fails when `bytes` is not a whole number of tiles, or when the tiles would end past the
    /// character tile limit.
    pub fn place_tiles(
        &mut self,
        first_tile: usize,
        bytes: &[u8],
    ) -> Result<(), TileAssemblyError> {
        if bytes.is_empty() || !bytes.len().is_multiple_of(TILE_BYTES) {
            return Err(TileAssemblyError::InvalidTileBytes {
                length: bytes.len(),
            });
        }
        let end_tile = first_tile + bytes.len() / TILE_BYTES;
        if end_tile > CHARACTER_TILE_LIMIT {
            return Err(TileAssemblyError::TilesPastLimit {
                first_tile,
                end_tile,
            });
        }
        let start = first_tile * TILE_BYTES;
        if self.bytes.len() < start {
            self.bytes.resize(start, 0);
        }
        let end = end_tile * TILE_BYTES;
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.bytes[start..end].copy_from_slice(bytes);
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TileAssemblyError {
    MissingIndexStream(u32),
    MissingSharedTiles(u32),
    SharedTileSize {
        address: u32,
        expected: usize,
        actual: usize,
    },
    InvalidTileBytes {
        length: usize,
    },
    TilesPastLimit {
        first_tile: usize,
        end_tile: usize,
    },
    DuplicateSelector(u8),
    MissingSelector(u8),
    SourceTileOutOfBounds {
        selector: u8,
        offset: usize,
        length: usize,
    },
}

impl Display for TileAssemblyError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingIndexStream(address) => {
                write!(
                    formatter,
                    "indexed tile stream {address:#010x} is not loaded"
                )
            }
            Self::MissingSharedTiles(address) => write!(
                formatter,
                "shared tile frame {address:#010x} is not in the content bundle"
            ),
            Self::SharedTileSize {
                address,
                expected,
                actual,
            } => write!(
                formatter,
                "shared tile frame {address:#010x} has {actual:#x} bytes; expected {expected:#x}"
            ),
            Self::InvalidTileBytes { length } => write!(
                formatter,
                "tile data of {length:#x} bytes is not a whole number of 64-byte tiles"
            ),
            Self::TilesPastLimit {
                first_tile,
                end_tile,
            } => write!(
                formatter,
                "tiles {first_tile}..{end_tile} end past the character tile limit {CHARACTER_TILE_LIMIT}"
            ),
            Self::DuplicateSelector(selector) => {
                write!(
                    formatter,
                    "tile resource selector {selector:#04x} is duplicated"
                )
            }
            Self::MissingSelector(selector) => {
                write!(
                    formatter,
                    "tile resource selector {selector:#04x} is missing"
                )
            }
            Self::SourceTileOutOfBounds {
                selector,
                offset,
                length,
            } => write!(
                formatter,
                "tile selector {selector:#04x} needs bytes {offset:#x}..{:#x}, source has {length:#x}",
                offset + TILE_BYTES
            ),
        }
    }
}

impl Error for TileAssemblyError {}

pub fn assemble_indexed_tiles(
    index_stream: &[u8],
    sources: &[TileSource<'_>],
) -> Result<IndexedTileAtlas, TileAssemblyError> {
    let mut source_by_selector = HashMap::with_capacity(sources.len());
    for source in sources {
        if source_by_selector
            .insert(source.selector, source.decoded_bytes)
            .is_some()
        {
            return Err(TileAssemblyError::DuplicateSelector(source.selector));
        }
    }

    let mut indices = index_stream
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| u16::from_le_bytes(*bytes))
        .collect::<Vec<_>>();
    for position in 1..indices.len() {
        indices[position] = indices[position]
            .wrapping_add(indices[position - 1])
            .wrapping_add(1);
    }

    let mut atlas = IndexedTileAtlas {
        bytes: Vec::with_capacity(indices.len() * TILE_BYTES),
        origins: Vec::with_capacity(indices.len()),
    };
    for index in indices {
        let selector = (index >> 8) as u8;
        let source = source_by_selector
            .get(&selector)
            .ok_or(TileAssemblyError::MissingSelector(selector))?;
        let offset = ((index as usize) << 6) & (RESOURCE_WINDOW_BYTES - 1);
        let end = offset + TILE_BYTES;
        let Some(tile) = source.get(offset..end) else {
            return Err(TileAssemblyError::SourceTileOutOfBounds {
                selector,
                offset,
                length: source.len(),
            });
        };
        let atlas_tile = atlas.origins.len();
        atlas.bytes.extend_from_slice(tile);
        atlas.origins.push(TileOrigin {
            selector,
            source_tile: index as u8,
            atlas_tile,
        });
    }
    Ok(atlas)
}

#[cfg(test)]
mod tests {
    use super::{CHARACTER_TILE_LIMIT, TileAssemblyError, TileSource, assemble_indexed_tiles};

    #[test]
    fn applies_wrapping_delta_and_selects_source_tiles() {
        let first_tile = vec![0x11; 64];
        let second_tile = vec![0x22; 64];
        let mut source = first_tile.clone();
        source.extend_from_slice(&second_tile);
        let stream = [0, 0, 0, 0];
        let atlas = assemble_indexed_tiles(
            &stream,
            &[TileSource {
                selector: 0,
                decoded_bytes: &source,
            }],
        )
        .unwrap();
        assert_eq!(atlas.bytes, [first_tile, second_tile].concat());
        assert_eq!(atlas.origins.len(), 2);
        assert_eq!(atlas.origins[1].source_tile, 1);
    }

    #[test]
    fn places_tiles_after_the_atlas_at_their_index_with_zero_gaps() {
        let mut atlas = assemble_indexed_tiles(
            &[0, 0],
            &[TileSource {
                selector: 0,
                decoded_bytes: &[0x11; 64],
            }],
        )
        .unwrap();
        atlas.place_tiles(3, &[0x22; 128]).unwrap();
        assert_eq!(atlas.bytes.len(), 5 * 64);
        assert_eq!(&atlas.bytes[..64], &[0x11; 64][..]);
        assert_eq!(&atlas.bytes[64..192], &[0; 128][..]);
        assert_eq!(&atlas.bytes[192..], &[0x22; 128][..]);
        assert_eq!(atlas.origins.len(), 1);
    }

    #[test]
    fn placed_tiles_overwrite_assembled_tiles_at_the_same_index() {
        let mut atlas = assemble_indexed_tiles(
            &[0, 0],
            &[TileSource {
                selector: 0,
                decoded_bytes: &[0x11; 128],
            }],
        )
        .unwrap();
        atlas.place_tiles(1, &[0x33; 64]).unwrap();
        assert_eq!(atlas.bytes.len(), 128);
        assert_eq!(&atlas.bytes[..64], &[0x11; 64][..]);
        assert_eq!(&atlas.bytes[64..], &[0x33; 64][..]);
    }

    #[test]
    fn rejects_placed_tiles_that_are_not_whole_or_pass_the_character_limit() {
        let mut atlas = assemble_indexed_tiles(&[], &[]).unwrap();
        assert_eq!(
            atlas.place_tiles(0, &[0; 63]),
            Err(TileAssemblyError::InvalidTileBytes { length: 63 })
        );
        assert_eq!(
            atlas.place_tiles(CHARACTER_TILE_LIMIT, &[0; 64]),
            Err(TileAssemblyError::TilesPastLimit {
                first_tile: CHARACTER_TILE_LIMIT,
                end_tile: CHARACTER_TILE_LIMIT + 1,
            })
        );
    }

    #[test]
    fn reports_missing_source_selector() {
        let error = assemble_indexed_tiles(&[1, 1], &[]).unwrap_err();
        assert_eq!(error, TileAssemblyError::MissingSelector(1));
    }

    #[test]
    fn reports_short_selected_source() {
        let error = assemble_indexed_tiles(
            &[0, 0],
            &[TileSource {
                selector: 0,
                decoded_bytes: &[0; 63],
            }],
        )
        .unwrap_err();
        assert!(matches!(
            error,
            TileAssemblyError::SourceTileOutOfBounds { .. }
        ));
    }
}
