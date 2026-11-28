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
/// Maximum number of keyframes per animation table (slot 10 Super Saiyan transform has 11 frames).
pub const MAX_ANIMATION_FRAMES: u32 = 16;
pub const FRAMES_PER_DIRECTION: u32 = 4;
pub const DESCRIPTOR_SIZE: usize = 20;
pub const PIECE_SIZE: usize = 12;
pub const MAX_FRAME_PIECES: u32 = 16;
pub const MAX_COMPOSITE_SIDE: u8 = 128;
/// The global sprite (OBJ) palette, 256 BGR555 colours.
pub const OBJ_PALETTE: u32 = 0x0805_652C;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub descriptor: u32,
    pub descriptor_bytes: [u8; DESCRIPTOR_SIZE],
    pub width: u8,
    pub height: u8,
    pub resource: u32,
    pub piece_count: u32,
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
    /// Optional 256-byte palette index remap table referenced by header word `+0x04`.
    pub palette_remap: Option<Vec<u8>>,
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

/// Reads one frame descriptor (single-OAM or multi-OAM composite, such as King Yemma's 96x64
/// 2-piece sprite or Fat Janemba's 96x96 4-piece sprite) and returns linear 8bpp `width × height`
/// pixels.
#[must_use]
pub fn read_frame(rom: &[u8], descriptor: u32) -> Option<(Frame, Vec<u8>)> {
    let slice = rom_slice(rom, descriptor)?;
    let descriptor_bytes = *slice.first_chunk::<DESCRIPTOR_SIZE>()?;
    let raw_piece_count = u32::from_le_bytes(*descriptor_bytes.first_chunk::<4>()?);
    let piece_count = if raw_piece_count == 0 {
        1
    } else {
        raw_piece_count
    };
    if piece_count > MAX_FRAME_PIECES {
        return None;
    }
    let bbox_x = descriptor_bytes[4] as i8;
    let bbox_y = descriptor_bytes[5] as i8;
    let width = descriptor_bytes[6];
    let height = descriptor_bytes[7];
    let max_side = if piece_count == 1 {
        64
    } else {
        MAX_COMPOSITE_SIDE
    };
    if width == 0
        || height == 0
        || width % 8 != 0
        || height % 8 != 0
        || width > max_side
        || height > max_side
    {
        return None;
    }
    let resource = u32::from_le_bytes(*descriptor_bytes.get(16..)?.first_chunk::<4>()?);
    let linear = if piece_count == 1 {
        let tiles = decode_resource(rom_slice(rom, resource)?).ok()?;
        if tiles.len() != usize::from(width) * usize::from(height) {
            return None;
        }
        tiles_to_linear(&tiles, usize::from(width), usize::from(height))?
    } else {
        let needed_bytes = 8usize.checked_add(usize::try_from(piece_count).ok()? * PIECE_SIZE)?;
        let full = slice.get(..needed_bytes)?;
        let canvas_w = usize::from(width);
        let canvas_h = usize::from(height);
        let mut canvas = vec![0u8; canvas_w * canvas_h];
        for piece_index in 0..usize::try_from(piece_count).ok()? {
            let offset = 8 + piece_index * PIECE_SIZE;
            let piece = &full[offset..offset + PIECE_SIZE];
            let px = piece[0] as i8;
            let py = piece[1] as i8;
            let pw = piece[2];
            let ph = piece[3];
            if pw == 0 || ph == 0 || pw % 8 != 0 || ph % 8 != 0 || pw > 64 || ph > 64 {
                return None;
            }
            let piece_res = u32::from_le_bytes(*piece[8..12].first_chunk::<4>()?);
            let piece_tiles = decode_resource(rom_slice(rom, piece_res)?).ok()?;
            if piece_tiles.len() != usize::from(pw) * usize::from(ph) {
                return None;
            }
            let piece_linear =
                tiles_to_linear(&piece_tiles, usize::from(pw), usize::from(ph))?;
            let dx0 = i32::from(px) - i32::from(bbox_x);
            let dy0 = i32::from(py) - i32::from(bbox_y);
            let pw_usize = usize::from(pw);
            let ph_usize = usize::from(ph);
            for row in 0..ph_usize {
                let dst_y = dy0 + row as i32;
                if !(0..canvas_h as i32).contains(&dst_y) {
                    continue;
                }
                for col in 0..pw_usize {
                    let color = piece_linear[row * pw_usize + col];
                    if color == 0 {
                        continue;
                    }
                    let dst_x = dx0 + col as i32;
                    if !(0..canvas_w as i32).contains(&dst_x) {
                        continue;
                    }
                    canvas[dst_y as usize * canvas_w + dst_x as usize] = color;
                }
            }
        }
        canvas
    };
    Some((
        Frame {
            descriptor,
            descriptor_bytes,
            width,
            height,
            resource,
            piece_count,
        },
        linear,
    ))
}

/// Reads a frame table, returning `None` unless the direction count is valid and at least one
/// frame decodes.
#[must_use]
pub fn read_animation(rom: &[u8], slot: u32, table: u32) -> Option<Animation> {
    let directions = read_u32(rom, table)?;
    if !(1..=MAX_ANIMATION_FRAMES).contains(&directions) {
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

/// Reads one profile at `address`, clamping its animation slot scan to the exact slot count stored
/// in header byte `+0x00` so it never reads past the end of the profile into the adjacent profile
/// (e.g. Profile 153 King Yemma bleeding into Profile 154 Pirate Robot).
#[must_use]
pub fn read_profile(rom: &[u8], index: usize, address: u32) -> Option<Profile> {
    let slot_count = u32::from(*rom_slice(rom, address)?.first()?).min(SLOT_COUNT);
    let palette_remap = read_u32(rom, address.checked_add(4)?)
        .filter(|&ptr| ptr >= ROM_BASE)
        .and_then(|ptr| rom_slice(rom, ptr)?.get(..256).map(<[u8]>::to_vec));
    let animations = (0..slot_count)
        .filter_map(|slot| {
            let table = read_u32(rom, address.checked_add(FIRST_SLOT_OFFSET + slot * 4)?)?;
            read_animation(rom, slot, table)
        })
        .collect();
    Some(Profile {
        index,
        address,
        animations,
        palette_remap,
    })
}

/// Reads every profile and its valid animation slots.
#[must_use]
pub fn read_profiles(rom: &[u8]) -> Vec<Profile> {
    (0..PROFILE_COUNT)
        .filter_map(|index| {
            let pointer = PROFILE_POINTER_TABLE.checked_add(u32::try_from(index * 4).ok()?)?;
            let address = read_u32(rom, pointer)?;
            read_profile(rom, index, address)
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
    use super::{
        FIRST_SLOT_OFFSET, MAX_ANIMATION_FRAMES, ROM_BASE, read_animation, read_frame,
        read_profile, tiles_to_linear,
    };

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
        // The transform slot's table is keyframe-major (slot 10 has 11 rows), so counts above the
        // 4 facing directions are valid up to [`MAX_ANIMATION_FRAMES`].
        let animation = read_animation(&rom, 0, ROM_BASE + 0x100).expect("5 keyframe rows");
        assert_eq!(animation.frames.len(), 5);
        assert!(animation.frames[0][0].is_some());
        assert!(animation.frames[1][2].is_some());
        assert!(animation.frames[4].iter().all(Option::is_none));
        put_u32(&mut rom, 0x100, MAX_ANIMATION_FRAMES + 1);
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

    #[test]
    fn reads_multi_piece_composite_frame_like_king_yemma() {
        // Matches King Yemma (Profile 153) 96x64 2-piece descriptor: 64x64 left + 32x64 right.
        let mut rom = vec![0; 0x3000];
        let desc = 0x200;
        let res0 = 0x400;
        let res1 = 0x1500;
        // Header: piece_count = 2, bbox = (0, -64, 96, 64).
        put_u32(&mut rom, desc, 2);
        rom[desc + 4] = 0;
        rom[desc + 5] = (-64_i8) as u8;
        rom[desc + 6] = 96;
        rom[desc + 7] = 64;
        // Piece 0 at +8: (0, -64, 64, 64), resource res0.
        rom[desc + 8] = 0;
        rom[desc + 9] = (-64_i8) as u8;
        rom[desc + 10] = 64;
        rom[desc + 11] = 64;
        put_u32(&mut rom, desc + 16, ROM_BASE + res0 as u32);
        // Piece 1 at +20: (64, -64, 32, 64), resource res1.
        rom[desc + 20] = 64;
        rom[desc + 21] = (-64_i8) as u8;
        rom[desc + 22] = 32;
        rom[desc + 23] = 64;
        put_u32(&mut rom, desc + 28, ROM_BASE + res1 as u32);

        // Raw resources (kind = 0).
        put_u32(&mut rom, res0, 0);
        put_u32(&mut rom, res0 + 4, 64 * 64);
        rom[res0 + 8..res0 + 8 + 64 * 64].fill(7);

        put_u32(&mut rom, res1, 0);
        put_u32(&mut rom, res1 + 4, 32 * 64);
        rom[res1 + 8..res1 + 8 + 32 * 64].fill(9);

        let (frame, pixels) = read_frame(&rom, ROM_BASE + desc as u32).expect("composite frame");
        assert_eq!((frame.width, frame.height, frame.piece_count), (96, 64, 2));
        assert_eq!(pixels.len(), 96 * 64);
        for row in 0..64 {
            assert!(pixels[row * 96..row * 96 + 64].iter().all(|&c| c == 7));
            assert!(pixels[row * 96 + 64..row * 96 + 96].iter().all(|&c| c == 9));
        }
    }

    #[test]
    fn profile_slot_count_prevents_overrun_into_adjacent_profile() {
        let mut rom = rom_with_frame();
        // Valid frame table at 0x100.
        put_u32(&mut rom, 0x100, 1);
        put_u32(&mut rom, 0x104, ROM_BASE + 0x200);

        // Profile A at 0x400 with slot_count = 1 (ends at 0x458), slot 0 = empty (0).
        let prof_a = 0x400;
        rom[prof_a] = 1;
        // Adjacent Profile B immediately at 0x458 with slot_count = 1, slot 0 = valid table 0x100.
        let prof_b = prof_a + FIRST_SLOT_OFFSET as usize + 4;
        rom[prof_b] = 1;
        put_u32(
            &mut rom,
            prof_b + FIRST_SLOT_OFFSET as usize,
            ROM_BASE + 0x100,
        );

        let a = read_profile(&rom, 153, ROM_BASE + prof_a as u32).expect("profile A");
        let b = read_profile(&rom, 154, ROM_BASE + prof_b as u32).expect("profile B");
        assert!(
            a.animations.is_empty(),
            "Profile A must not bleed into Profile B's slot table"
        );
        assert_eq!(b.animations.len(), 1);
        assert_eq!(b.animations[0].slot, 0);
    }
}
