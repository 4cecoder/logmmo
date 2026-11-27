const BITMAP_ROW_BYTES: usize = 0x20;
const BITMAP_WIDTH: i32 = 0x800;
const CELL_SHIFT: i32 = 3;

pub fn rect_is_fully_set(rect: [i32; 4], bitmap: &[u8]) -> bool {
    if rect[0] < 0 || rect[1] < 0 || rect[2] > BITMAP_WIDTH || rect[3] > BITMAP_WIDTH {
        return false;
    }
    let (Some(x_end), Some(y_end)) = (rect[2].checked_add(7), rect[3].checked_add(7)) else {
        return false;
    };
    let y_start = rect[1] >> CELL_SHIFT;
    let y_end = y_end >> CELL_SHIFT;
    let x_start = rect[0] >> CELL_SHIFT;
    let x_end = x_end >> CELL_SHIFT;
    for y in y_start..y_end {
        for x in x_start..x_end {
            let word_offset = y as usize * BITMAP_ROW_BYTES + (x as usize >> 5) * 4;
            let Some(word_bytes) = bitmap.get(word_offset..).and_then(<[u8]>::first_chunk::<4>)
            else {
                return false;
            };
            let word = u32::from_le_bytes(*word_bytes);
            if word & (1 << (x & 0x1f)) == 0 {
                return false;
            }
        }
    }
    true
}

/// Spiral steps tried before the search gives up. The original loops until a rect is free; the
/// bound covers every cell offset within 256 cells of the origin (the 0x800 px bitmap).
const SPIRAL_STEPS: u32 = 0x40000;

/// The nearest free rect of `size` to `origin` (`0x08009816`, the search behind accessors 203 and
/// 204). The rect is `[x0, y0, x1, y1]`. The origin itself is used when it is free. Otherwise the
/// search walks a square spiral of 8 px cells around the origin, aligned down to a cell, and takes
/// the first free rect. `None` when no rect in the spiral is free.
/// Writes `rect` into the walkable bitmap: its cells are set when `passable` and cleared otherwise
/// (`FUN_08009930`, **confirmed**: the cell range is the rect's left and top shifted down by 3, and
/// the right and bottom rounded up, with a rect edge of 0x800 or more as the bitmap's last cell).
/// Cells outside the bitmap are skipped.
pub fn write_rect(rect: [i32; 4], bitmap: &mut [u8], passable: bool) {
    let cell_range = |start: i32, end: i32| {
        let first = if start < 0 { 0 } else { start >> CELL_SHIFT };
        let last = if end < BITMAP_WIDTH {
            (end + 7) >> CELL_SHIFT
        } else {
            BITMAP_WIDTH >> CELL_SHIFT
        };
        first..last
    };
    for y in cell_range(rect[1], rect[3]) {
        for x in cell_range(rect[0], rect[2]) {
            let (Ok(row), Ok(column)) = (usize::try_from(y), usize::try_from(x)) else {
                continue;
            };
            let word_offset = row * BITMAP_ROW_BYTES + (column >> 5) * 4;
            let Some(word_bytes) = bitmap
                .get_mut(word_offset..)
                .and_then(|rest| rest.first_chunk_mut::<4>())
            else {
                continue;
            };
            let mut word = u32::from_le_bytes(*word_bytes);
            let bit = 1u32 << (column & 0x1f);
            if passable {
                word |= bit;
            } else {
                word &= !bit;
            }
            *word_bytes = word.to_le_bytes();
        }
    }
}

pub fn find_free_rect(origin: [i32; 2], size: [i32; 2], bitmap: &[u8]) -> Option<[i32; 4]> {
    let rect_at = |x: i32, y: i32| [x, y, x.saturating_add(size[0]), y.saturating_add(size[1])];
    let first = rect_at(origin[0], origin[1]);
    if rect_is_fully_set(first, bitmap) {
        return Some(first);
    }
    let base_x = origin[0] & !(CELL_SIZE - 1);
    let base_y = origin[1] & !(CELL_SIZE - 1);
    (0..SPIRAL_STEPS).find_map(|step| {
        let (dx, dy) = spiral_cell(step);
        let rect = rect_at(base_x + dx * CELL_SIZE, base_y + dy * CELL_SIZE);
        rect_is_fully_set(rect, bitmap).then_some(rect)
    })
}

/// The free rect of `size` that accessors 203 and 204 find for an actor (`0x080034B8`, **confirmed**
/// arithmetic). The actor's rect is at `position` with `footprint` (`0x0800FDFA`, pixels). The search
/// origin is the actor's centre minus half of `size`, and the search is `find_free_rect`.
pub fn find_rect_near_actor(
    position: [i32; 2],
    footprint: [i32; 2],
    size: [i32; 2],
    bitmap: &[u8],
) -> Option<[i32; 4]> {
    let centre = [
        position[0] + footprint[0] / 2,
        position[1] + footprint[1] / 2,
    ];
    let origin = [centre[0] - size[0] / 2, centre[1] - size[1] / 2];
    find_free_rect(origin, size, bitmap)
}

const CELL_SIZE: i32 = 8;

/// The cell offset `(dx, dy)` of spiral step `n` (the branches of `0x08009816`, **confirmed**).
/// Step 0 is the origin; the steps then wind outward one ring at a time.
fn spiral_cell(n: u32) -> (i32, i32) {
    let side = integer_sqrt(n);
    let n = i64::from(n);
    let s = i64::from(side);
    let square = s * s;
    let (dx, dy) = if side % 2 == 1 {
        let half = (s + 1) >> 1;
        if square + s < n {
            (half - n + square + s, half)
        } else {
            (half, (n - square) - half + 1)
        }
    } else {
        let half = -(s >> 1);
        if square + s < n {
            (n - square - s + half, half)
        } else {
            (half, half - n + square + s)
        }
    };
    (
        i32::try_from(dx).unwrap_or(0),
        i32::try_from(dy).unwrap_or(0),
    )
}

/// The floor of the square root (`0x0803FAF6`).
fn integer_sqrt(n: u32) -> u32 {
    let value = u64::from(n);
    let mut root = (value as f64).sqrt() as u64;
    while root * root > value {
        root -= 1;
    }
    while (root + 1) * (root + 1) <= value {
        root += 1;
    }
    u32::try_from(root).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{
        BITMAP_ROW_BYTES, find_free_rect, find_rect_near_actor, integer_sqrt, rect_is_fully_set,
        spiral_cell, write_rect,
    };

    fn set_cell(bitmap: &mut [u8], x: usize, y: usize) {
        let word_offset = y * 0x20 + (x >> 5) * 4;
        let mut word = u32::from_le_bytes(bitmap[word_offset..word_offset + 4].try_into().unwrap());
        word |= 1 << (x & 0x1f);
        bitmap[word_offset..word_offset + 4].copy_from_slice(&word.to_le_bytes());
    }

    #[test]
    fn write_rect_sets_and_clears_the_rect_cells() {
        let mut bitmap = vec![0u8; BITMAP_ROW_BYTES * 256];
        let rect = [8, 8, 40, 24];
        write_rect(rect, &mut bitmap, true);
        assert!(rect_is_fully_set(rect, &bitmap));
        assert!(!rect_is_fully_set([0, 0, 8, 8], &bitmap));
        write_rect(rect, &mut bitmap, false);
        assert!(!rect_is_fully_set(rect, &bitmap));
    }

    #[test]
    fn write_rect_skips_cells_outside_the_bitmap() {
        let mut bitmap = vec![0u8; BITMAP_ROW_BYTES];
        write_rect([-16, -16, 0x900, 0x900], &mut bitmap, true);
        assert!(bitmap.iter().all(|&byte| byte == 0xFF));
    }

    #[test]
    fn requires_every_overlapped_eight_pixel_cell_to_be_set() {
        let mut bitmap = vec![0; 0x20000];
        for y in 1..2 {
            for x in 1..2 {
                set_cell(&mut bitmap, x, y);
            }
        }

        assert!(rect_is_fully_set([8, 8, 16, 16], &bitmap));
        assert!(!rect_is_fully_set([7, 7, 9, 9], &bitmap));
        assert!(!rect_is_fully_set([8, 8, 17, 16], &bitmap));
    }

    #[test]
    fn rejects_out_of_bounds_rectangles_and_short_bitmaps() {
        let bitmap = vec![0xff; 16];

        assert!(!rect_is_fully_set([-1, 0, 8, 8], &bitmap));
        assert!(!rect_is_fully_set([0, 0, 0x801, 8], &bitmap));
        assert!(!rect_is_fully_set([8, 8, 16, 16], &bitmap));
        assert!(rect_is_fully_set([0x800, 0x800, 0x800, 0x800], &bitmap));
    }

    /// A real area's collision bitmap (group 4, area 1, selector 1; `resource_a` at `0x0826A2D4`).
    /// About 94% of its cells are blocked. Expected rects come from an independent reference of
    /// the decompiled search (`0x08009816`), not from this code.
    const REAL_MAP: &[u8] = include_bytes!("../../../assets/content/resources/0826a2d4.bin");

    #[test]
    fn spiral_visits_the_rings_in_the_decompiled_order() {
        let cells: Vec<(i32, i32)> = (0..12).map(spiral_cell).collect();
        assert_eq!(
            cells,
            vec![
                (0, 0),
                (1, 0),
                (1, 1),
                (0, 1),
                (-1, 1),
                (-1, 0),
                (-1, -1),
                (0, -1),
                (1, -1),
                (2, -1),
                (2, 0),
                (2, 1),
            ]
        );
    }

    #[test]
    fn spiral_never_repeats_a_cell() {
        let mut seen = std::collections::BTreeSet::new();
        for step in 0..4096 {
            assert!(seen.insert(spiral_cell(step)), "step {step} repeats a cell");
        }
    }

    #[test]
    fn integer_sqrt_is_the_floor_of_the_root() {
        for n in (0..20_000_u32).chain([u32::MAX, 0x40000, 0x3FFFF]) {
            let root = u64::from(integer_sqrt(n));
            assert!(root * root <= u64::from(n), "root too large for {n}");
            assert!(
                (root + 1) * (root + 1) > u64::from(n),
                "root too small for {n}"
            );
        }
    }

    #[test]
    fn a_free_origin_is_returned_as_is() {
        assert_eq!(
            find_free_rect([64, 64], [16, 8], REAL_MAP),
            Some([64, 64, 80, 72])
        );
    }

    #[test]
    fn a_blocked_origin_moves_to_the_nearest_free_rect() {
        assert_eq!(
            find_free_rect([0, 0], [16, 8], REAL_MAP),
            Some([64, 64, 80, 72])
        );
        assert_eq!(
            find_free_rect([200, 120], [16, 8], REAL_MAP),
            Some([240, 104, 256, 112])
        );
        assert_eq!(
            find_free_rect([300, 300], [16, 8], REAL_MAP),
            Some([312, 312, 328, 320])
        );
    }

    #[test]
    fn the_found_rect_is_free_and_every_earlier_step_is_not() {
        let origin = [200, 120];
        let size = [16, 8];
        let found = find_free_rect(origin, size, REAL_MAP).expect("a free rect exists");
        assert!(rect_is_fully_set(found, REAL_MAP));
        let base = [origin[0] & !7, origin[1] & !7];
        let mut hits = 0;
        for step in 0..83 {
            let (dx, dy) = spiral_cell(step);
            let x = base[0] + dx * 8;
            let y = base[1] + dy * 8;
            if rect_is_fully_set([x, y, x + size[0], y + size[1]], REAL_MAP) {
                hits += 1;
            }
        }
        assert_eq!(hits, 0, "no free rect may come before the found one");
    }

    #[test]
    fn the_actor_search_starts_at_its_centre_minus_half_the_size() {
        // Centre (208, 124), minus (8, 4): the origin is (200, 120), the blocked case above.
        assert_eq!(
            find_rect_near_actor([200, 120], [16, 8], [16, 8], REAL_MAP),
            Some([240, 104, 256, 112])
        );
        // A 16 x 8 actor one cell to the right has its centre at (216, 124): origin (208, 120).
        assert_eq!(
            find_rect_near_actor([208, 120], [16, 8], [16, 8], REAL_MAP),
            find_free_rect([208, 120], [16, 8], REAL_MAP)
        );
    }

    #[test]
    fn a_map_with_no_free_rect_gives_none() {
        let blocked = vec![0_u8; REAL_MAP.len()];
        assert_eq!(find_free_rect([200, 120], [16, 8], &blocked), None);
    }
}
