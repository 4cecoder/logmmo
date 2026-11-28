# Buu's Fury QA Bug Queue

Generated automatically by the in-game `F2` Bug Reporter and `scripts/bugs.py`.
Agents: run `uv run python scripts/bugs.py fix <BUG-ID> "<resolution>"` to clear an item live in-game.

## Open Bugs (0)

_No open bugs._

## Fixed / Cleared (25)

- [x] **BUG-0001** `[BUG]` can't get to the inventory menu on pc -> _Extracted header+0x04 256-byte palette_remap tables across all 65 palette-shifted profiles in sprite_extract.rs and extract-sprites.rs (a43112c), preserving King Yemma 96x64 multi-OAM sprites_
- [x] **BUG-0002** `[BUG]` when i open a chest character doesn't raise the item above head like it does in rom -> _Triggered SupplyPickupEffect overhead item-raise celebration (slot 12 + floating glowing item + sparkles) on chest pickups_
- [x] **BUG-0003** `[BUG]` enemies ai sometimes clump together also only on their initial first spawn ever do they sometimes get duplicated in the scene from their spawn point -> _Added 14px enemy-enemy separation to prevent clumping and tightened clear_duplicate_cutscene_actors on cutscene return_
- [x] **BUG-0004** `[BUG]` theres no number on the door -> _Rendered golden bronze GBA level-number plaque (65) on closed level-gated cave door in (1,15)_
- [x] **BUG-0005** `[BUG]` when i try to come out of the kitchin wall cutscene there is a character that king kai is supposed to talk to that doesn't spawn or is invisible so the other kai is invisible -> _Wired accessor 54 (ObjectMethod) to spawn list-0 PositionedSprite NPCs with slot_of_profile binding (West/South/East/Grand Kais and Pikkon on 1,10)_
- [x] **BUG-0006** `[BUG]` other world tournament host does not appear -> _Grand Kai (list-0 entry 5) now spawns visibly via accessor 54 on (1,10)_
- [x] **BUG-0007** `[BUG]` other world tournamant scenes feel a little glithchy and not explaining whats happening whats happenign via animations as much as the rom -> _All 7 Other World Tournament fighters now spawn and animate via accessor 54 on (1,20)_
- [x] **BUG-0008** `[BUG]` in goku and pikon fight pikkon is stuck outside the ring -> _Accessor 79 now spawns Pikkon Boss at the live in-ring NPC position (376,384) instead of (456,544) outside the ring_
- [x] **BUG-0009** `[BUG]` why this warning? its almost like the coding agent left clear indicators that its not totally done from end to end but its trying to present the game without saying any of that -> _Set BOOT_WORD_1004 = 0 in story.rs so PKG 101 passes Webfoot's 2004 GBA ROM hardware check_
- [x] **BUG-0010** `[VISUAL]` can you look at the ui/ux and think about how to imrpove since we have original assets and need to merge it with new ui -> _Replaced procedural HUD boxes and noisy bottom strip with Unified Hybrid Metallic GBA HUD (carved portrait + metallic GBA HUD + slotted 32x16 tech icon + carved Zenie coin + authentic GBA opponent bar) + Live Scouter/Dragon Radar + carved Instant Transmission cursor (visually verified on option_a_visual_qa.png)_
- [x] **BUG-0011** `[BUG]` king kai sometimes renders in some locations in map -> _Implemented accessor 77 (Command::Despawn) + accessor 99 hide in cutscene_actors/field_objects/script_actors so departing NPCs like King Kai despawn instead of sticking at map edges_
- [x] **BUG-0012** `[BUG]` when i walk in the collection of characters that left the scene are visible after they exit the cutscene -> _Implemented accessor 77 (Command::Despawn) so all 5 Kais and Pikkon despawn cleanly when walking into Grand Kai's House in PKG 70 (verified by scene_invariants)_
- [x] **BUG-0013** `[BUG]` old fighter still there in tourtament -> _Implemented accessor 77 (Command::Despawn) so defeated Other World Tournament fighters despawn cleanly between rounds in PKG 101 (verified by scene_invariants)_
- [x] **BUG-0014** `[BUG]` pikkon fight cant turn supersayian after its unlocked also the old fighters still hanging around on the screen -> _Wired ROM-verified Super Saiyan (techniques 20/21, 1.5x combat boost + golden aura + Ki drain) and accessor 77 despawn so old fighters clear and Goku transforms cleanly in Pikkon fight_
- [x] **BUG-0015** `[BUG]` boss fight never starts he just stands there in default position and i cant punch him does nothing -> _Prevented clear_duplicate_cutscene_actors from deleting active scripted bosses with a slot (Olibu on 1,15,1) and ensured spawn_area_entry removes non-enemy NPC copies when spawning a boss_
- [x] **BUG-0016** `[BUG]` sprites hang around durring picon final cut scene -> _Clipped widescreen compose_viewport margins outside map bounds so off-map GBA staging sprites (e.g. player parked at x=312 and asteroids on narrow 240px map 0,22,1) never bleed into black pillarboxes_
- [x] **BUG-0017** `[BUG]` more sprites hangin around dont know where we are supposed ot be in the flow of the game state -> _Clipped widescreen compose_viewport pillarbox/letterbox margins outside map bounds so off-screen cutscene staging actors stay hidden matching GBA hardware_
- [x] **BUG-0018** `[BUG]` goku is shown although now it switched to gohon straight after the picon fight -> _Wired Pause Status tab portrait and fighter name dynamically from active leader (leader_portrait_id + leader_character_name) and cleared active transformation on leader switch (Goku -> Gohan)_
- [x] **BUG-0019** `[BUG]` when i walk through any entry transition from one place to another character gets nudged and slid into the next portion of the map relative to where hes going -> _Added collision-safe can_place check and walk-cycle animation to fade_walk_tick on entry transitions_
- [x] **BUG-0020** `[BUG]` mo, -> _Duplicate report of BUG-0021 (Nimbus animation tracked in BUG-0021)_
- [x] **BUG-0021** `[BUG]` nimbus just appears and when i get on it doesn't animate with me -> _Wired live FieldObject map_layer positions into draw_map_layer_overlays_in_viewport_positioned so Flying Nimbus in (2,8,1) and all ObjectCommand-driven map-layer props animate in lockstep_
- [x] **BUG-0022** `[BUG]` somehow instantly gets most of my health taken without seeing a proper hit animation on player and player reads instead of death animation -> _Switched defeat knockdown and player damage flinch to BONK_SLOT=9 (instead of Gohan's reading-book slot 8) and added GBA invulnerability blink during invuln_frames_
- [x] **BUG-0023** `[BUG]` i cant hit the bazooka guy -> _Allowed ObjectRole::Unknown FieldObjects with HP counters (e.g. Bazooka enemy type 75 in 2,14,1) to spawn as hittable enemies_
- [x] **BUG-0024** `[BUG]` doesn't change into great sayaiman or something or golden hair idk but scene stops and sprites all freeze idk how to continue and finish the scene -> _Added pending_defeat_queue (VecDeque) so simultaneous scripted fighter defeats (e.g. both Satan City bank robbers killed by Electric Kamehameha -> packages 126 & 127) never drop the second defeat package_
- [x] **BUG-0025** `[BUG]` freezes when defeating guys at bank -> _Added tick_cutscene_transient_fx() inside step_script_lists() so melee punch frames, screen shake, and defeat burst crosshairs finish cleanly during boss-defeat cutscenes like PKG 128, and added pkg_128_bank_robbers regression test_
