//! The sprite effects a script starts with accessor 90 (`docs/re/script-commands.md`, accessor 90).
//!
//! Accessor 90 queues a command whose start builds a sprite object from the table at `0x086B8124`
//! (`FUN_08016304`, start `FUN_080162CC`) and registers it with the manager. The command itself is
//! done at once. The object shows one 8x8 tile of its entry for [`EFFECT_TICKS`] frames, tile after
//! tile, and ends after `size / 64` tiles (`FUN_080163C4` counts the frames, `FUN_08016428` copies
//! the tile into VRAM and writes the OAM entry). Its position comes from the object its builder was
//! given (`FUN_080163E6` asks that object for its point each frame and hides the sprite outside the
//! screen box).
//!
//! **Confirmed**: the tile count of each entry (its decoded size), the eight frames per tile, the end
//! on the last tile, the screen box, the one-tile OAM shape. **Inferred**: the owner is the script
//! slot's body, the point is the top-left of the tile, and the effect starts at the command's frame.

/// Frames each tile is shown (`FUN_080163C4` ends the object when `count <= frames / 8`).
pub const EFFECT_TICKS: u32 = 8;

/// The tile count of the entries for script values 0 to 4 (decoded sizes 0x140, 0x100, 0xC0, 0x100
/// and 0x180 bytes, 64 bytes a tile). Value 5 is the table's end.
pub const EFFECT_FRAME_COUNTS: [u32; 5] = [5, 4, 3, 4, 6];

/// The screen box a sprite is drawn in: left and top are -7, right and bottom are 240 and 160
/// (exclusive). The original's table words at `0x086B8124 + 0x18..0x24` (**confirmed**).
pub const EFFECT_BOX: (i32, i32, i32, i32) = (-7, -7, 240, 160);

/// One live effect: the script slot it follows, the table value it shows and its frame counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptEffect {
    slot: i32,
    value: usize,
    ticks: u32,
}

impl ScriptEffect {
    /// The effect for `value` on the object of `slot`, or `None` for a value with no entry.
    pub fn spawn(slot: i32, value: i32) -> Option<Self> {
        let value = usize::try_from(value).ok()?;
        EFFECT_FRAME_COUNTS.get(value)?;
        Some(Self {
            slot,
            value,
            ticks: 0,
        })
    }

    /// The script slot whose object the effect follows.
    pub fn slot(&self) -> i32 {
        self.slot
    }

    /// The table value (the entry index) the effect shows.
    pub fn value(&self) -> usize {
        self.value
    }

    /// The tile shown now.
    pub fn tile(&self) -> u32 {
        self.ticks / EFFECT_TICKS
    }

    /// Advances one frame. Returns whether the effect is still alive.
    pub fn step(&mut self) -> bool {
        self.ticks += 1;
        self.tile() < EFFECT_FRAME_COUNTS[self.value]
    }
}

/// Whether a point (screen pixels, the tile's top-left) is inside the effect box.
pub fn on_screen(x: i32, y: i32) -> bool {
    let (left, top, right, bottom) = EFFECT_BOX;
    x >= left && x < right && y >= top && y < bottom
}

/// Sound effect id played when accessor 128 (`0x08000B1C`) starts the supply pickup celebration
/// (`FUN_0802BC70`, vtable `0x0804C83C`).
pub const SUPPLY_PICKUP_SFX_ID: u32 = 0x21C;

/// Sound effect volume passed by `FUN_0802BC70` (`sfx_play(..., 0x21C, 0x40, 0)`).
pub const SUPPLY_PICKUP_SFX_VOLUME: u32 = 0x40;

/// Player actor pose/state index triggered by `FUN_0802BC70` (`vt[0x30](player, 0x0D, 1)`).
pub const SUPPLY_PICKUP_POSE: u32 = 0x0D;

/// Duration in frames of the supply pickup celebration event (`FUN_0802BD04` returns `1` once
/// `ticks >= 0x3C`, i.e., 60 frames).
pub const SUPPLY_PICKUP_DURATION_FRAMES: u32 = 0x3C;

/// Live 20-byte supply pickup celebration event queued by accessor 128 (`0x08000B1C`, vtable
/// `0x0804C83C`, start `FUN_0802BC70`, update `FUN_0802BD04`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupplyPickupEffect {
    supply_id: i32,
    ticks: u32,
}

impl SupplyPickupEffect {
    /// Creates a pickup celebration event for `supply_id`.
    #[must_use]
    pub const fn new(supply_id: i32) -> Self {
        Self {
            supply_id,
            ticks: 0,
        }
    }

    /// Supply id stored at event `+0x0C` (`FUN_08000B1C`).
    #[must_use]
    pub const fn supply_id(&self) -> i32 {
        self.supply_id
    }

    /// Elapsed frames (`event +0x08`).
    #[must_use]
    pub const fn ticks(&self) -> u32 {
        self.ticks
    }

    /// Advances one frame (`FUN_0802BD04`). Returns `true` while still playing (`ticks < 60`),
    /// and `false` once finished (when player control is restored).
    pub fn step(&mut self) -> bool {
        self.ticks = self.ticks.saturating_add(1);
        self.ticks < SUPPLY_PICKUP_DURATION_FRAMES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_without_an_entry_spawn_nothing() {
        assert!(ScriptEffect::spawn(4, 0).is_some());
        assert!(ScriptEffect::spawn(4, 4).is_some());
        assert!(ScriptEffect::spawn(4, 5).is_none());
        assert!(ScriptEffect::spawn(4, -1).is_none());
    }

    #[test]
    fn each_tile_lasts_eight_frames_and_the_last_one_ends_the_effect() {
        let mut effect = ScriptEffect::spawn(4, 2).unwrap_or_else(|| unreachable!());
        assert_eq!(effect.tile(), 0);
        for _ in 0..7 {
            assert!(effect.step());
        }
        assert_eq!(effect.tile(), 0);
        assert!(effect.step());
        assert_eq!(effect.tile(), 1);
        // Three tiles of eight frames: the effect is alive through frame 23 and ends on frame 24.
        for _ in 0..15 {
            assert!(effect.step());
        }
        assert_eq!(effect.tile(), 2);
        assert!(!effect.step());
    }

    #[test]
    fn the_box_is_the_original_screen_box() {
        assert!(on_screen(-7, -7));
        assert!(on_screen(239, 159));
        assert!(!on_screen(240, 0));
        assert!(!on_screen(0, 160));
        assert!(!on_screen(-8, 0));
    }

    #[test]
    fn supply_pickup_effect_lasts_sixty_frames() {
        let mut pickup = SupplyPickupEffect::new(7);
        assert_eq!(pickup.supply_id(), 7);
        for _ in 0..59 {
            assert!(pickup.step());
        }
        assert_eq!(pickup.ticks(), 59);
        assert!(!pickup.step());
        assert_eq!(pickup.ticks(), SUPPLY_PICKUP_DURATION_FRAMES);
    }
}
