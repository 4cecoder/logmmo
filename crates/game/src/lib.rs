//! The Bevy side of the Buu's Fury port. Pure formats and logic live in `buus_formats` and are
//! re-exported here so game code can keep using `crate::content`, `crate::input`, and so on.

// ROM readers (`rom`, `resource_scan`, `sprite_extract`) are for the tools crate and are not
// re-exported to the game.
pub use buus_formats::{
    actor_profile, area, area_spawns, collision_bitmap, content, coop, credits, field_camera,
    field_movement, field_view, gba, gba_render, graphics, input, item_selection, map_chunk,
    map_render, menus, music, player_movement, png, resource, rng, save, save_select, script_vm,
    sleep, text, tile_assembler, ui, vram_parity, wav,
};

// Reads emulator captures and the ROM: development builds only (`--features dev-tools`).
pub mod bug_report;
#[cfg(feature = "dev-tools")]
pub mod captured_gameplay;
pub mod credits_screen;
pub mod cutscene_screen;
pub mod defeat_screen;
pub mod display;
pub mod field_gfx;
pub mod field_objects;
pub mod field_screen;
pub mod game_text;
pub mod gameplay;
#[cfg(feature = "dev-tools")]
pub mod headless;
pub mod hot_reload;
pub mod launcher_byor;
pub mod launcher_config;
pub mod menu_screen;
pub mod minigame_screen;
pub mod net_coop;
pub mod online_coop;
pub mod pause_screen;
pub mod player_input;
pub mod qa_control;
pub mod save_screen;
pub mod screen;
pub mod script_actors;
pub mod sfx;
pub mod sleep_screen;
pub mod soundtrack;
#[cfg(feature = "dev-tools")]
pub mod state_trace;
pub mod ui_theme;
pub mod updater;
pub mod wander;
