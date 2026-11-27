//! Walking paths over the field's collision bitmap, for the story harness. A breadth-first search
//! on a 4 px grid of the player's top-left corner. A position is walkable when its hitbox rectangle
//! is fully set in the bitmap, the test `field_movement` makes when it moves the player.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::collision_bitmap::rect_is_fully_set;

/// The search grid in pixels. Walls are on the 8 px cells, so every wall edge is on the grid.
pub const GRID: i32 = 4;
/// Positions the search may record before it gives up.
pub const NODE_LIMIT: usize = 400_000;

const NEIGHBOURS: [(i32, i32); 4] = [(GRID, 0), (-GRID, 0), (0, GRID), (0, -GRID)];

/// Whether the player's hitbox at `position` (pixels) lies on walkable cells.
pub fn walkable(collision: &[u8], position: (i32, i32), hitbox: [i32; 2]) -> bool {
    rect_is_fully_set(
        [
            position.0,
            position.1,
            position.0 + hitbox[0],
            position.1 + hitbox[1],
        ],
        collision,
    )
}

/// The grid point nearest `position`, rounding halves up.
pub fn snap(position: (i32, i32)) -> (i32, i32) {
    (round_to_grid(position.0), round_to_grid(position.1))
}

fn round_to_grid(value: i32) -> i32 {
    (value + GRID / 2).div_euclid(GRID) * GRID
}

/// The shortest walk from `start` to a grid point where `goal` holds. The walk begins at the grid
/// point nearest `start` (the caller walks from `start` to it first) and ends at the goal, so the
/// returned points are in order and the last one is the goal. Points in `avoid` are not entered.
/// `None` when no goal is reachable within [`NODE_LIMIT`] points.
pub fn find_path(
    collision: &[u8],
    start: (i32, i32),
    hitbox: [i32; 2],
    avoid: &BTreeSet<(i32, i32)>,
    goal: impl Fn((i32, i32)) -> bool,
) -> Option<Vec<(i32, i32)>> {
    let origin = snap(start);
    let mut parent: BTreeMap<(i32, i32), (i32, i32)> = BTreeMap::new();
    parent.insert(origin, origin);
    let mut queue = VecDeque::from([origin]);
    while let Some(node) = queue.pop_front() {
        if goal(node) {
            return Some(path_to(&parent, origin, node));
        }
        for (dx, dy) in NEIGHBOURS {
            let next = (node.0 + dx, node.1 + dy);
            if parent.contains_key(&next)
                || avoid.contains(&next)
                || !walkable(collision, next, hitbox)
            {
                continue;
            }
            if parent.len() >= NODE_LIMIT {
                return None;
            }
            parent.insert(next, node);
            queue.push_back(next);
        }
    }
    None
}

fn path_to(
    parent: &BTreeMap<(i32, i32), (i32, i32)>,
    origin: (i32, i32),
    goal: (i32, i32),
) -> Vec<(i32, i32)> {
    let mut path = vec![goal];
    let mut node = goal;
    while node != origin {
        let Some(&previous) = parent.get(&node) else {
            break;
        };
        node = previous;
        path.push(node);
    }
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision_bitmap::write_rect;

    const HITBOX: [i32; 2] = [16, 8];

    /// Clears the walkable cells of `rect` (`[x0, y0, x1, y1]`), for a wall.
    fn wall(bitmap: &mut [u8], rect: [i32; 4]) {
        write_rect(rect, bitmap, false);
    }

    fn open_field() -> Vec<u8> {
        vec![0xFF; 0x2000]
    }

    #[test]
    fn a_straight_walk_reaches_the_goal_on_the_grid() {
        let field = open_field();
        let path = find_path(&field, (40, 40), HITBOX, &BTreeSet::new(), |node| {
            node == (56, 40)
        })
        .expect("open ground is walkable");
        assert_eq!(path.first(), Some(&(40, 40)));
        assert_eq!(path.last(), Some(&(56, 40)));
        assert_eq!(path.len(), 5, "four grid steps of 4 px");
    }

    #[test]
    fn the_walk_goes_around_a_wall() {
        let mut field = open_field();
        wall(&mut field, [40, 24, 56, 80]);
        let goal = |node: (i32, i32)| node == (72, 40);
        let path = find_path(&field, (16, 40), HITBOX, &BTreeSet::new(), goal)
            .expect("a way round the wall exists");
        let straight = 14;
        assert!(
            path.len() > straight,
            "the detour is longer than the straight walk"
        );
        for node in &path {
            assert!(
                walkable(&field, *node, HITBOX),
                "{node:?} is on walkable cells"
            );
        }
    }

    #[test]
    fn a_sealed_goal_is_not_found() {
        let mut field = open_field();
        wall(&mut field, [60, 0, 64, 2048]);
        let path = find_path(&field, (16, 40), HITBOX, &BTreeSet::new(), |node| {
            node.0 >= 100
        });
        assert!(path.is_none());
    }

    #[test]
    fn avoided_points_are_not_entered() {
        let field = open_field();
        let avoid: BTreeSet<(i32, i32)> = [(44, 40)].into_iter().collect();
        let path = find_path(&field, (40, 40), HITBOX, &avoid, |node| node == (48, 40))
            .expect("the goal is reachable around the avoided point");
        assert!(!path.contains(&(44, 40)));
    }

    #[test]
    fn a_start_inside_the_goal_is_its_own_path() {
        let field = open_field();
        let path = find_path(&field, (40, 40), HITBOX, &BTreeSet::new(), |node| {
            node == (40, 40)
        })
        .expect("the start is the goal");
        assert_eq!(path, vec![(40, 40)]);
    }

    #[test]
    fn snapping_rounds_to_the_nearest_grid_point() {
        assert_eq!(snap((41, 43)), (40, 44));
        assert_eq!(snap((-3, 0)), (-4, 0));
    }
}
