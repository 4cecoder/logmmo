# Buu's Fury PC Widescreen Remaster - Live Bug Tracker

## Fixed & Verified (2026-11-26)
1. **Exact GBA BG Layer Transform (`sub_8007E84` / `sub_8007F2E`):** Extracted `parallax_x`, `parallax_y`, `offset_x`, `offset_y` from all 1,536 `resource_grid` headers in the ROM into `assets/content/rom-content.json`. Fixed split teal car on Grand Kai's Planet `(1, 10, 1)`, shifted layers on Snake Head `(1, 2, 1)`, and misaligned cutscene backgrounds.
2. **Cutscene Background Missing Ground / Parallax Drift:** Switched `FieldScene::compose()` to `render_field_frame_viewport_masked` with exact ROM layer transforms and `bg_visible_mask`.
3. **Widescreen Ki Projectiles & Beams Invisible:** Wired `draw_projectile_in_viewport`, `draw_beam_in_viewport`, `draw_flame_in_viewport`, `draw_final_flash_in_viewport` into `FieldScene::compose_viewport`.
4. **Widescreen Punch / Attack Animation:** Wired `self.animation` attack slot into `FieldScene::compose_viewport`.
5. **Duplicate Boss Spawning on Area Re-entry:** Stopped `enter_map` from carrying `script_spawned` enemies across area transitions.
6. **Duplicate Cutscene Walk-in Placeholders:** Suppressed static list-0 NPC placeholders while a `script_spawned` / `slot`-bound actor with the same profile is active.
7. **Pirate Robot on King Yemma's Desk:** Reverted invalid slot-0 fallback that spawned `profile 153` on `(1, 3, 1)`.
8. **Dialogue Choice Selection Visibility:** Added high-contrast highlight bar and bright gold cursor (`>`) in `cutscene_screen.rs`.
9. **Double-tap Sprint Release Requirement:** Added `!self.walking` check so holding a direction never false-triggers sprint.
10. **Cutscene NPC Ice-Skating (Olibu Walk-Up / Walk-Away):** Added `FieldScene::anim_tick` ticked in both `step()` and `step_script_lists()` so cutscene NPC walk cycles animate cleanly instead of freezing on one mid-stride frame, and cleared `object.moving = false` when a script walk finishes.

## Open Bugs (Active Hitlist)
1. **Snake Way `(1, 1, 1)` Missing `L1` (Walkable Road) & `L2` (Clouds):** Investigate why `bg_visible_mask` or layer rendering hides `L1`/`L2` after the opening cutscene.
2. **Basic Ki Blast Sprite Split:** Basic Ki blast renders as two horizontal halves in `field_gfx.rs` / `assets/techniques`.
3. **King Yemma Missing Behind Desk in `(1, 3, 1)`:** Verify whether King Yemma is rendered via `obj_layer` `[182, 264, 214, 296]` or a `tilemap_controller` / separate sprite table.
4. **16:9 Widescreen Cutscenes & Unified Custom HUD:** Upgrade `cutscene_screen.rs` from `240x160` (`field.compose()`) to native 16:9 `426x240` (`compose_viewport`) with centered dialogue/portrait so cutscenes never zoom in or revert to the old GBA HUD gauge.
13. **1:1 GBA RAM Probe Differential Testing (`gba-oracle`):** Compare live GBA IWRAM/EWRAM memory probes (`0x030019a4` camera/map state, `0x03002a60` choice, player/enemy structs, flags, `DISPCNT`, `BG0..3 HOFS/VOFS`) against our Rust engine across all 14 routes on `beasty`.
14. **Enemy Death Animation & Item/Zenie/Orb Drops:** Wired 16-frame golden defeat burst + pickupable Zenie/HP/Ki orbs in `field_screen.rs`.
15. **Split-Binary Hot-Reload Architecture:** Split Bevy shell host from hot-reloadable gameplay `cdylib` (`libbuus_logic.dylib`) + live asset/JSON watcher so gameplay & UI fixes reload in ~1-2s without restarting the game window.
5. **NPC Walk-Away Sliding & Room-Transition Sliding:** Play full walk cycle on script-moved NPCs (`object.moving` flag during `script_actors` walks) and finish wiring `DoorwayWalkIn` (`ExitFade`/`EntryLock`/`EntryFade`) so room transitions animate cleanly instead of sliding.
6. **Per-Profile Sprite Palette Swaps (Grand Kai Woods Fighters):** Confirmed in ROM: area `(1, 11)` spawns 4 distinct `resource_id`s (`209`, `211`, `213`, `215` -> profiles `199`, `201`, `203`, `205`) that all share `frames/085e592c.png` with different per-profile palette-remap tables in the ROM profile header. Extract and apply per-profile palette remaps in `field_view.rs`.
7. **Basic `A`-Button Melee Punch Combo Missing:** Pressing `A` with no talk target only calls `player_state.begin_pose()` with zero punch animation slot (`4`/`5`/`6`), zero front melee hitbox, and zero enemy damage/knockback/SFX (`self.punch` is only the Energy Punch Ki technique). Wire full basic melee combo + hit feedback + unit tests.
8. **41 Static/Scrolling `0x0800897B` BG Layers:** Implement `sub_80088E6` single-screenblock layer rendering in `field_view.rs`.
9. **Exact GBA Sprint & Wall-Bonk (`sub_8012DEE` decoded in IDA Pro 9.4):**
   - Sprint holds initial direction mask (`a2[280]`), allows perpendicular diagonal steering while held, plays `slot 2`.
   - Wall collision (`sub_80097EA == 0`) triggers 8-frame screen shake (`sub_800797C(8, 100)`), **animation `slot 9`** (3-frame wall-bonk stun), bonk recoil state (`0x0804D75C`), and bonk SFX (`0x0831956C`).
   - Wire exact double-tap detection (same direction, release-to-press window ~15f) + `slot 9` bonk + screen shake.
10. **BG Foreground Layer Z-Order (Tree Canopies / Overhangs):** Split BG rendering in `field_view.rs` into behind-OBJ layers (`priority >= 2`) and foreground over-OBJ layers (`priority < 2`, e.g. tree canopies and doorways) so Goku walks *behind* tree tops instead of over them.
11. **Global Cutscene Placeholder Hiding (`0x080111A9`):** Audit `accessor 76`/`78` and `ObjectCommand` hide/delete opcodes against `gba-oracle` so all static placeholder markers hide on the exact frame the real cutscene actor walks into position across every map.
12. **Custom Modern PC UI/UX & Art Pass:** Replace all placeholder rectangles with custom-designed remaster UI art:
    - Custom Field HUD (beveled metallic/DBZ frame, active Z-fighter mini-portrait, HP/Ki/XP bars with subtle sheen, active technique icon + keybind badge, stylized Boss HP bar with name plate).
    - Custom Dialogue & Choice UI (crisp custom 9-slice frame, animated cursor, portrait bezel, clean 16:9 widescreen placement).
    - Custom Title Screen, Save Select, Pause Menu, Audio/Display Settings, and LAN Co-op Party Lobby UI.
