use std::error::Error;
use std::fmt::{Display, Formatter};

pub const MAP_CHUNK_SIDE: usize = 32;
pub const MAP_CHUNK_ENTRIES: usize = MAP_CHUNK_SIDE * MAP_CHUNK_SIDE;
pub const MAP_CHUNK_BYTES: usize = MAP_CHUNK_ENTRIES * 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapChunkError {
    InvalidOffset { x: u8, y: u8 },
    InvalidChunkSize { index: usize, size: usize },
}

impl Display for MapChunkError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidOffset { x, y } => write!(
                formatter,
                "map chunk offsets ({x}, {y}) must be less than {MAP_CHUNK_SIDE}"
            ),
            Self::InvalidChunkSize { index, size } => write!(
                formatter,
                "map chunk {index} has {size:#x} bytes; expected {MAP_CHUNK_BYTES:#x}"
            ),
        }
    }
}

impl Error for MapChunkError {}

pub fn compose_chunk_window(
    chunks: [&[u8]; 4],
    offset_x_tiles: u8,
    offset_y_tiles: u8,
) -> Result<Vec<u8>, MapChunkError> {
    if usize::from(offset_x_tiles) >= MAP_CHUNK_SIDE
        || usize::from(offset_y_tiles) >= MAP_CHUNK_SIDE
    {
        return Err(MapChunkError::InvalidOffset {
            x: offset_x_tiles,
            y: offset_y_tiles,
        });
    }
    for (index, chunk) in chunks.iter().enumerate() {
        if chunk.len() != MAP_CHUNK_BYTES {
            return Err(MapChunkError::InvalidChunkSize {
                index,
                size: chunk.len(),
            });
        }
    }

    let offset_x = usize::from(offset_x_tiles);
    let offset_y = usize::from(offset_y_tiles);
    let mut screenblock = vec![0; MAP_CHUNK_BYTES];
    for y in 0..MAP_CHUNK_SIDE {
        for x in 0..MAP_CHUNK_SIDE {
            let chunk_x = usize::from(x < offset_x);
            let chunk_y = usize::from(y < offset_y);
            let chunk_index = chunk_y * 2 + chunk_x;
            let entry_offset = (y * MAP_CHUNK_SIDE + x) * 2;
            screenblock[entry_offset..entry_offset + 2]
                .copy_from_slice(&chunks[chunk_index][entry_offset..entry_offset + 2]);
        }
    }
    Ok(screenblock)
}

#[cfg(test)]
mod tests {
    use super::{MAP_CHUNK_BYTES, compose_chunk_window};

    fn chunk(value: u16) -> Vec<u8> {
        value
            .to_le_bytes()
            .into_iter()
            .cycle()
            .take(MAP_CHUNK_BYTES)
            .collect()
    }

    fn entry(screenblock: &[u8], x: usize, y: usize) -> u16 {
        let offset = (y * 32 + x) * 2;
        u16::from_le_bytes([screenblock[offset], screenblock[offset + 1]])
    }

    #[test]
    fn zero_tile_offsets_copy_the_current_chunk() {
        let chunks = [chunk(10), chunk(11), chunk(12), chunk(13)];
        let output =
            compose_chunk_window([&chunks[0], &chunks[1], &chunks[2], &chunks[3]], 0, 0).unwrap();

        assert!(
            output
                .as_chunks::<2>()
                .0
                .iter()
                .all(|bytes| *bytes == [10, 0])
        );
    }

    #[test]
    fn offset_wrap_selects_the_neighboring_chunk_edges() {
        let chunks = [chunk(10), chunk(11), chunk(12), chunk(13)];
        let output =
            compose_chunk_window([&chunks[0], &chunks[1], &chunks[2], &chunks[3]], 3, 5).unwrap();

        assert_eq!(entry(&output, 3, 5), 10);
        assert_eq!(entry(&output, 2, 5), 11);
        assert_eq!(entry(&output, 3, 4), 12);
        assert_eq!(entry(&output, 2, 4), 13);
        assert_eq!(entry(&output, 31, 31), 10);
    }

    #[test]
    fn rejects_invalid_offsets_and_resource_sizes() {
        assert!(compose_chunk_window([&[0; MAP_CHUNK_BYTES]; 4], 32, 0).is_err());
        assert!(compose_chunk_window([&[0; 2]; 4], 0, 0).is_err());
    }
}
