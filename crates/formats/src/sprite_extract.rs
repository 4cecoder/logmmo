//! Walks the character sprite data in a ROM image (analysis-side; the game reads the output).
//!
//! Character types index a table of 297 profile pointers (`PROFILE_POINTER_TABLE`). From `+0x54`,
//! a profile holds animation slots: pointers to frame tables (`+0x54` idle and `+0x58` walk are
//! confirmed by captures; later slots are other actions). A frame table is a direction count
//! (1–4) followed by, per direction, 4 frame descriptor pointers. A 20-byte descriptor has the
//! width at `+6`, the height at `+7`, and the pixel resource at `+16`; the resource decodes to
//! `width × height` bytes of 8bpp 8×8 tiles.

use crate::resource::decode_resource;

pub const ROM_BASE: u32 = 0x0800_0000;
pub const PROFILE_POINTER_TABLE: u32 = 0x086B_6BDC;
pub const PROFILE_COUNT: usize = 297;
pub const FIRST_SLOT_OFFSET: u32 = 0x54;
pub const SLOT_COUNT: u32 = 48;
pub const MAX_DIRECTIONS: u32 = 4;
pub const FRAMES_PER_DIRECTION: u32 = 4;
pub const DESCRIPTOR_SIZE: usize = 20;
/// The global sprite (OBJ) palette, 256 BGR555 colours.
pub const OBJ_PALETTE: u32 = 0x0805_652C;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub descriptor: u32,
    pub descriptor_bytes: [u8; DESCRIPTOR_SIZE],
    pub width: u8,
    pub height: u8,
    pub resource: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Animation {
    pub slot: u32,
    pub table: u32,
    /// `frames[direction][frame]`; `None` where the table has no valid frame.
    pub frames: Vec<[Option<Frame>; FRAMES_PER_DIRECTION as usize]>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub index: usize,
    pub address: u32,
    pub animations: Vec<Animation>,
}

pub fn read_u32(rom: &[u8], address: u32) -> Option<u32> {
    let offset = usize::try_from(address.checked_sub(ROM_BASE)?).ok()?;
    let word = rom.get(offset..)?.first_chunk::<4>()?;
    Some(u32::from_le_bytes(*word))
}

fn rom_slice(rom: &[u8], address: u32) -> Option<&[u8]> {
    let offset = usize::try_from(address.checked_sub(ROM_BASE)?).ok()?;
    rom.get(offset..)
}

/// Reads one frame descriptor and checks that its resource decodes to exactly `width × height`
/// bytes of whole 8×8 tiles.
#[must_use]
pub fn read_frame(rom: &[u8], descriptor: u32) -> Option<(Frame, Vec<u8>)> {
    let descriptor_bytes = *rom_slice(rom, descriptor)?.first_chunk::<DESCRIPTOR_SIZE>()?;
    let width = descriptor_bytes[6];
    let height = descriptor_bytes[7];
    if width == 0 || height == 0 || width % 8 != 0 || height % 8 != 0 || width > 64 || height > 64 {
        return None;
    }
    let resource = u32::from_le_bytes(*descriptor_bytes.get(16..)?.first_chunk::<4>()?);
    let pixels = decode_resource(rom_slice(rom, resource)?).ok()?;
    if pixels.len() != usize::from(width) * usize::from(height) {
        return None;
    }
    Some((
        Frame {
            descriptor,
            descriptor_bytes,
            width,
            height,
            resource,
        },
        pixels,
    ))
}

/// Reads a frame table, returning `None` unless the direction count is valid and at least one
/// frame decodes.
#[must_use]
pub fn read_animation(rom: &[u8], slot: u32, table: u32) -> Option<Animation> {
    let directions = read_u32(rom, table)?;
    if !(1..=MAX_DIRECTIONS).contains(&directions) {
        return None;
    }
    let mut frames = Vec::new();
    let mut any = false;
    for direction in 0..directions {
        let row = std::array::from_fn(|frame| {
            let frame = u32::try_from(frame).ok()?;
            let entry = table.checked_add(4 + direction * 16 + frame * 4)?;
            let (descriptor, _) = read_frame(rom, read_u32(rom, entry)?)?;
            Some(descriptor)
        });
        any |= row.iter().any(Option::is_some);
        frames.push(row);
    }
    any.then_some(Animation {
        slot,
        table,
        frames,
    })
}

/// Reads every profile and its valid animation slots.
#[must_use]
pub fn read_profiles(rom: &[u8]) -> Vec<Profile> {
    (0..PROFILE_COUNT)
        .filter_map(|index| {
            let pointer = PROFILE_POINTER_TABLE.checked_add(u32::try_from(index * 4).ok()?)?;
            let address = read_u32(rom, pointer)?;
            let animations = (0..SLOT_COUNT)
                .filter_map(|slot| {
                    let table = read_u32(rom, address.checked_add(FIRST_SLOT_OFFSET + slot * 4)?)?;
                    read_animation(rom, slot, table)
                })
                .collect();
            Some(Profile {
                index,
                address,
                animations,
            })
        })
        .collect()
}

/// Converts 8bpp 8×8 tiles in row-major tile order into linear rows of pixels.
#[must_use]
pub fn tiles_to_linear(tiles: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    if !width.is_multiple_of(8) || !height.is_multiple_of(8) || tiles.len() != width * height {
        return None;
    }
    let tiles_across = width / 8;
    let mut linear = vec![0; width * height];
    for (tile_index, tile) in tiles.as_chunks::<64>().0.iter().enumerate() {
        let tile_x = (tile_index % tiles_across) * 8;
        let tile_y = (tile_index / tiles_across) * 8;
        for (row_index, row) in tile.as_chunks::<8>().0.iter().enumerate() {
            let start = (tile_y + row_index) * width + tile_x;
            linear.get_mut(start..start + 8)?.copy_from_slice(row);
        }
    }
    Some(linear)
}

#[cfg(test)]
mod tests {
    use super::{ROM_BASE, read_animation, read_frame, tiles_to_linear};

    fn put_u32(rom: &mut [u8], offset: usize, value: u32) {
        rom[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn rom_with_frame() -> Vec<u8> {
        let mut rom = vec![0; 0x1000];
        // Descriptor at 0x200: 8x8, resource at 0x300.
        rom[0x206] = 8;
        rom[0x207] = 8;
        put_u32(&mut rom, 0x210, ROM_BASE + 0x300);
        // Raw resource: kind 0, 64 bytes of colour 5.
        put_u32(&mut rom, 0x300, 0);
        put_u32(&mut rom, 0x304, 64);
        rom[0x308..0x348].fill(5);
        rom
    }

    #[test]
    fn reads_a_frame_whose_resource_matches_its_size() {
        let rom = rom_with_frame();
        let (frame, pixels) = read_frame(&rom, ROM_BASE + 0x200).expect("valid frame");
        assert_eq!(
            (frame.width, frame.height, frame.resource),
            (8, 8, ROM_BASE + 0x300)
        );
        assert_eq!(pixels, vec![5; 64]);
    }

    #[test]
    fn rejects_frames_with_bad_sizes() {
        let mut rom = rom_with_frame();
        rom[0x206] = 12;
        assert!(read_frame(&rom, ROM_BASE + 0x200).is_none());
        rom[0x206] = 16;
        assert!(
            read_frame(&rom, ROM_BASE + 0x200).is_none(),
            "64 bytes is not 16x8"
        );
    }

    #[test]
    fn reads_a_frame_table_and_skips_empty_slots() {
        let mut rom = rom_with_frame();
        put_u32(&mut rom, 0x100, 2);
        put_u32(&mut rom, 0x104, ROM_BASE + 0x200);
        put_u32(&mut rom, 0x104 + 16 + 8, ROM_BASE + 0x200);
        let animation = read_animation(&rom, 0, ROM_BASE + 0x100).expect("one valid frame");
        assert_eq!(animation.frames.len(), 2);
        assert!(animation.frames[0][0].is_some());
        assert!(animation.frames[0][1].is_none());
        assert!(animation.frames[1][2].is_some());
        put_u32(&mut rom, 0x100, 5);
        assert!(read_animation(&rom, 0, ROM_BASE + 0x100).is_none());
    }

    #[test]
    fn untiles_row_major_tiles() {
        // Two tiles across: tile 0 is all 1s, tile 1 is all 2s.
        let mut tiles = vec![1; 64];
        tiles.extend(vec![2; 64]);
        let linear = tiles_to_linear(&tiles, 16, 8).expect("whole tiles");
        assert_eq!(&linear[..8], &[1; 8]);
        assert_eq!(&linear[8..16], &[2; 8]);
        assert!(tiles_to_linear(&tiles, 12, 8).is_none());
    }
}
