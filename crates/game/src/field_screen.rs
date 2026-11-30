//! The field: walk on an extracted map with the ported movement, collision, and camera, drawn by
//! `buus_formats::field_view`, with the area's placed objects.
//!
//! Values from the original: the walk step (352 per frame, `analysis/dynamic-trace/camera.md`), the
//! 16 × 8 hitbox (actor `+0x19C`), Snake Way's camera limits (752 × 256) and start position (where
//! the camera rests at (32, 72)), object positions and sprites (`docs/re/area-spawns.md`,
//! `docs/re/object-behavior.md`).
//!
//! Approximate or missing:
//! - Maps other than Snake Way use the data-derived layer setup (anchors at 0), start the player in
//!   the middle of the map, take camera limits from the map size minus one
//!   (`field_camera::map_limits`), and are fully walkable when the map has no collision bitmap.
//! - Objects are present while their spawn's activation passes for the story flags, tested every
//!   frame (`FieldObject::gate`). A bytecode activation keeps its object absent, because its bytes are
//!   not extracted. Each present object runs its type's behaviour tree (`field_objects`); unported
//!   nodes leave it standing.
//! - The walk cycle (frames 0, 2, 1, 2 every 6 ticks) and which input wins when two directions are
//!   held.
//! - Map exits (`buus_formats::transitions`): an edge fires while the player stands in its box and
//!   holds its direction. The box gate is inferred from the data. The switch waits `EXIT_FADE_TICKS`
//!   ticks after the trigger (the exit scene's fade, `transitions.md` section 6), and the destination
//!   is used as the player's position in pixels.
//! - Buttons (`buus_formats::player_actions::FieldButtons`): B fires the leader's selected technique
//!   when its controller is ported (only technique 7 so far: it pays its Ki and runs the 40-frame
//!   wind-up; the player is held still meanwhile, inferred). Other techniques do nothing yet. L
//!   cycles the selection; Ki regenerates on
//!   the original clock. A talks: the front box (`buus_formats::interaction`) finds an active talk
//!   trigger and its sequence runs as a cutscene. Activations test the live story flags. R + B (Ki drain)
//!   does nothing yet.
//! - Package zones (list E `0x0800742D`, `zone_triggers`): entering a zone's box while its gate passes
//!   starts its package once; the zone is armed again after the player leaves it (**confirmed** on
//!   (1, 5) zone 0 in the emulator: the walk-in calls the zone's slot 1).
//! - Bytecode zones (`0x08007387`): an A press inside the box runs the zone's program (**confirmed** on
//!   (1, 5) zone 1; the entry does not run it). A program that
//!   ends with no wait, call or presentation effect runs on the field; any other runs on the cutscene
//!   screen from the entry state and returns to the field at its end (`hand_to_cutscene`).
//! - The technique's projectile (`TechniqueProjectile`) spawns at wind-up frame 16 from the
//!   player's centre (the original spawn point `FUN_0800FF44` is approximated), flies, fades on
//!   blocked ground, and is removed off screen. It is drawn with its original frames, centred on
//!   its position (the original's exact placement is open). A hit on an object with an HP counter runs the ported damage formula with the
//!   player's POW as the Secondary-route offence (inferred mapping) and removes the object at
//!   zero; no XP is awarded (the award is script-driven and not decoded).
//! - Music: each area plays the song in its record (`buus_formats::area_music`); an area whose
//!   record stops the music or runs a script keeps the current song (inferred). The technique plays
//!   sound effect 21 when its projectile launches (traced).
//! - Game state (`buus_formats::game_state`): talk and exit activations test its story flags.
//!   New Game starts a fresh state; Continue resumes the slot's map, position, and records. The
//!   in-world save points are not decoded, so the field never writes a save yet.
//! - The HUD is composed from the original tiles and palette (`field_gfx`, matching the emulator
//!   at full HP and Ki). Stats are the new-game record (`combat.json`, template 0).

use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;

use bevy::ecs::message::MessageWriter;
use bevy::ecs::system::SystemParam;
use bevy::prelude::{Assets, Image, Res, ResMut, Resource};
use buus_formats::area_music::{AreaMusic, MusicPlayerState, field_sfx};
use buus_formats::area_spawns::{
    CONSTRUCTED_FOOTPRINT, Factory, SpawnEntry, construction_footprints, parse_area_spawns,
    parse_list_e,
};
use buus_formats::behaviour::BehaviourLibrary;
use buus_formats::bytecode::{self, BytecodeTable, ScriptGates};
use buus_formats::collision_bitmap::{rect_is_fully_set, write_rect};
use buus_formats::combat::{
    CombatTables, EnemyState, HitBox, HitDescriptor, HitResult, HitRoute, PlayerStats, RegenClock,
};
use buus_formats::content::ContentBundle;
use buus_formats::defeat_packages::DefeatPackages;
use buus_formats::enemy_hop::{EnemyHop, HOP_ENEMY_TYPE};
use buus_formats::enemy_rewards::defeat_experience;
use buus_formats::energy_punch::EnergyPunch;
use buus_formats::energy_sword::{EnergySword, SwordStep};
use buus_formats::field_camera::{CameraPan, FieldCamera, map_limits};
use buus_formats::field_movement::update_field_movement;
use buus_formats::field_view::{
    FIELD_ENTRY_MAP, FieldSetup, MapKey, SpriteFrame, SpriteLibrary, SpritePlacement, draw_sprite,
    draw_sprite_in_viewport, render_field_foreground_viewport_masked,
    render_field_frame_viewport_masked,
};
use buus_formats::final_flash::{ChargeStep, FinalFlashBall, FinalFlashCharge};
use buus_formats::flame::{FlameKamehameha, Steer};
use buus_formats::game_state::{GameState, Position};
use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use buus_formats::hud::{OpponentBarSlide, opponent_bar_length};
use buus_formats::input::{GameButton, GameInput};
use buus_formats::instant_transmission::{self, Aim, AimInput, AimStep, Landing};
use buus_formats::interaction::{self, TalkBox, TalkTable};
use buus_formats::items::ItemTable;
use buus_formats::ki_beam::{
    BANSHEE_KIND, BANSHEE_TABLES, BIG_BANG_KIND, BIG_BANG_TABLES, BeamTables, ELECTRIC_TABLES,
    KAMEHAMEHA_TABLES, KiBeam,
};
use buus_formats::object_roles::{ObjectRole, ObjectRoles};
use buus_formats::object_types::{
    CombatStats, ObjectSprites, ObjectType, load_object_sprites, load_object_types,
    spawn_profile_index,
};
use buus_formats::party;
use buus_formats::player_actions::{
    FieldAction, FieldButtons, ProjectileStep, TECHNIQUE_BLAST_HIT, TechniqueProjectile,
    TechniqueWindup, cycle_selection,
};
use buus_formats::player_movement::PlayerPosition;
use buus_formats::player_states::{DefeatSequence, FieldPlayer, FieldState, defeat_response};
use buus_formats::player_states::{KNOCKBACK_FRAMES, knockback_facing, knockback_step};
use buus_formats::rng::GameRng;
use buus_formats::save_circles::{SaveCircle, load_save_circles};
use buus_formats::save_select::SaveRequest;
use buus_formats::script_effects::{ScriptEffect, SupplyPickupEffect};
use buus_formats::sequence::SequenceSet;
use buus_formats::story::StoryEvent;
use buus_formats::story_plan::Context as StoryContext;
use buus_formats::supplies::SupplyTable;
use buus_formats::technique_doors::{TechniqueDoor, load_technique_doors};
use buus_formats::techniques::{
    AttackKind, AttackState, AttackStep, Controller, TechniqueTable, TransformAnimStep,
    TransformEvent, TransformKind, TransformPhase, TransformationState,
};
use buus_formats::transitions::{self, PlayerSample, TriggerTable, TriggerWalkState};
use buus_formats::zone_triggers::{self, ZoneTable};

use crate::cutscene_screen::{CutsceneFlow, LEVEL_UP_SEQUENCE, advance, play_effects};
use crate::defeat_screen::{self, return_to_title};
use crate::field_gfx::FieldGraphics;
use crate::field_objects::{
    FieldObject, GrabRushController, ObjectWorld, PendingHurt, PlayerView, apply_hurt,
};
use crate::game_text::GameText;
use crate::gameplay::GameImage;
use crate::menu_screen::MenuFlow;
use crate::pause_screen::{PauseFlow, open_from_field};
use crate::player_input::PlayerInput;
use crate::save_screen::SaveSelectFlow;
use crate::screen::Screen;
use crate::script_actors::script_actor_for;
use crate::sfx::PlaySfx;
use crate::soundtrack::Soundtrack;
use buus_formats::object_registry::FIELD_MADE_PLACEMENT;

/// The sprite profile drawn for a leader whose character has no profile key (characters 45 to 53,
/// whose key is 0). Goku's profile (`assets/sprites` index 107); the original's draw for those keys
/// is open.
const FALLBACK_PLAYER_PROFILE: usize = 107;

/// Frames the field's fade-in scene runs before the field scene starts. The walker that tests the zones
/// is the field scene's update (`0x08006E3C`, slot 10), so no zone is tested until the fade ends (the
/// fade is `0x080070E4`, 64 frames, **confirmed** in the emulator).
const ZONE_FADE_FRAMES: u8 = 64;

/// Ticks between an exit's trigger and the map change: the exit scene fades for 32 frames before the
/// new map is loaded. The Snake Way exit fired at emulator frame 10509 and the map changed at 10541
/// (`docs/re/lockstep.md`, the route lockstep; **confirmed** on that trace).
const EXIT_FADE_TICKS: u8 = 32;
/// Ticks the field takes no input after an exit's map change before the entry walk starts. The stairs
/// (1, 2, 1) to (1, 5, 1) measured 32 frames (`docs/re/lockstep.md`, "The fade walks"); the Snake Way exit
/// into (1, 2, 1) measured 42, which is not explained yet.
const ENTRY_LOCK_TICKS: u8 = 32;
/// Ticks of the fade walk an exit or an entry makes: 16 px in 32 ticks in the facing direction
/// (`0x08013352`, the table walk of the original's exit and entry fades).
const FADE_WALK_TICKS: u8 = 32;
/// The fade walk's step per tick, in 24.8 units (half a pixel).
const FADE_WALK_STEP: i32 = 128;
/// The object type a volley shot spawns (`FUN_0802F458`, record `0x08711274 + 0x2A0`, confirmed).
const VOLLEY_SHOT_TYPE: u16 = 24;
/// The player's contact gate `+0x1CC` is taken as set while the field has control (**inferred**).
const PLAYER_CONTACT_GATE: bool = true;
/// The animation slot a volley shot draws with. Type 24's sprite profile has the slots 23, 24 and 35 and
/// no slot 0; slot 24 is the one with four directions (**inferred**: the flying frames).
const VOLLEY_SHOT_SLOT: usize = 24;
const IDLE_SLOT: usize = 0;
const WALK_SLOT: usize = 1;
const WALK_STEP: i32 = 352;
/// Sprint speed when double-tapping a direction (2.5 px/frame in 24.8 fixed point).
const RUN_STEP: i32 = 640;
/// Sprite animation slot for sprinting (slot 2 on Z-fighter profiles).
const RUN_SLOT: usize = 2;
/// Basic A-button melee punch combo duration in frames (12 frames = 4 keyframes x 3 ticks).
const MELEE_FRAMES: u8 = 12;
/// Standard strength-based basic melee hit descriptor (`HitRoute::Primary`).
const BASIC_MELEE_HIT: HitDescriptor = HitDescriptor {
    route: HitRoute::Primary,
    skip_crit: false,
    class: 0,
    power: 0x400,
    scale: 0x400,
};
/// Maximum frames between releasing a direction and pressing it again to trigger sprint (~300ms).
const DOUBLE_TAP_WINDOW: u32 = 18;
/// Recoil/stun duration when sprinting into a wall (`sub_8012DEE` + `0x0804D75C`).
const RUN_BONK_FRAMES: u8 = 18;
/// Impact sound effect bank index played on a sprint wall-bonk.
const RUN_BONK_SFX: usize = 29;
/// Wall-bonk stun animation slot (`sub_8012DEE` calls `sub_800ECDA(a2, 9)`).
const BONK_SLOT: usize = 9;
/// Authentic GBA HP-zero defeat/collapse animation slot (`0x11` = `17`, confirmed from
/// `FUN_0801070E` -> `buus_formats::player_states::DEFEAT_FRAME_INDEX`).
const DEFEAT_SLOT: usize = buus_formats::player_states::DEFEAT_FRAME_INDEX as usize;
/// Camera screen-shake frames on sprint wall-bonk (`sub_800797C(8, 100)`).
const BONK_SHAKE_FRAMES: u8 = 8;

/// Expanding knockdown + golden-white defeat burst spawned when an enemy is defeated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DefeatBurst {
    x: i32,
    y: i32,
    profile: usize,
    facing: u8,
    frames_left: u8,
}

const DEFEAT_BURST_FRAMES: u8 = 28;
const KO_FALLBACK_SLOT: usize = 7;
/// Exact GBA Ki blast cast animation slot (`sub_8019F72`: `sub_800ECDA(a2, 3)`).
const KI_CAST_SLOT: usize = 3;
/// Visually verified in `goku_ki_slots.png`: slot 18 is Goku's cupped-hands Kamehameha charge stance.
const KAMEHAMEHA_CHARGE_SLOT: usize = 18;
/// Visually verified in `goku_ki_slots.png`: slot 19 is Goku's two-fingers-to-forehead Instant Transmission stance.
const INSTANT_TRANSMISSION_SLOT: usize = 19;
/// Visually verified in `goku_ki_slots.png`: slot 12 is Goku's both-hands-raised chest item celebration pose.
const PICKUP_CELEBRATE_SLOT: usize = 12;
/// Exact GBA ROM Super Saiyan power-up / scream stance slot (`0x0801A54C: sub_800ECDA(player, 10)`).
const TRANSFORM_SLOT: usize = 10;
/// Exact GBA ROM Super Saiyan revert / power-down animation slot (slot 11 on SSJ profiles).
const REVERT_SLOT: usize = 11;
/// GBA World Map flight poses (visually verified across all 4 directions on Gohan profile 97):
/// `13` = upright hover, `14` = prone flying toward camera (DOWN), `16` = prone horizontal
/// Superman flight (LEFT/RIGHT) & ascending flight (UP).
const FLY_HOVER_SLOT: usize = 13;
const FLY_DOWN_SLOT: usize = 14;
const FLY_PRONE_SLOT: usize = 16;
/// Power-up transformation aura burst SFX bank entry (`sfx_045.wav`).
const TRANSFORM_SFX: usize = 45;
/// Minimum pixel separation between active enemies so chasing enemies fan out instead of clumping.
const MIN_ENEMY_SEPARATION: i32 = 14;
/// Decompile-confirmed GBA melee swing whoosh bank entries (`0x083192A8 + 600 + 12 * draw`).
const MELEE_SWING_SFX: [usize; 2] = [50, 51];
/// Decompile-confirmed GBA melee hit impact bank entries (`0x083192A8 + 12 * (0x30 + draw)`).
const MELEE_IMPACT_SFX: [usize; 2] = [48, 49];
/// Crisp GBA orb/item pickup chime (`sfx_044.wav`, 161ms).
const DROP_COLLECT_SFX: usize = 44;
/// Smooth enemy walk animation cadence (ticks per step frame).
const ENEMY_WALK_TICKS: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropKind {
    Zenie,
    HpOrb,
    KiOrb,
    /// Capsule Corp Dyna-Cap (`supply 22` in `supplies.json`).
    Capsule,
    /// Consumable food supply ID from `supplies.json` (0=Miso Soup, 1=Rice Ball, 2=Chicken Leg, 3=Hamburger, 4=Onigiri, 24=Cookie).
    Food(u16),
    /// Consumable drink supply ID from `supplies.json` (10=Milk, 11=Tea, 12=Soda).
    Drink(u16),
    /// Wearable clothes / armor gear ID from `items.json` (1=Dirty Shirt, 2=Dirty Gi, 3=Dirty Armor, 5=Cotton Gi, 6=Wool Sweater, 7=Leather Jacket, 9=Clean Shirt).
    Clothes(u16),
    /// Dragon Ball 1..=7 (`supply 26..=32` in `supplies.json`).
    DragonBall(u16),
    /// Z-Fighter Exhibit / Hercule Exhibit / Story Artifact (`supply 33..=82` in `supplies.json`).
    ZArtifact(u16),
}

/// Collectible ground drop (Zenie / HP orb / Ki orb) left by a defeated enemy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GroundDrop {
    x: i32,
    y: i32,
    kind: DropKind,
    age: u16,
}

#[derive(Clone)]
struct CarvedSprite {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

#[derive(Clone, Default)]
struct CarvedRomArt {
    sprites: BTreeMap<(u16, u16), CarvedSprite>,
}

impl CarvedRomArt {
    fn load(assets: &Path) -> Self {
        let path = assets.join("sprites").join("pickups").join("carved_pack.bin");
        let Ok(bytes) = std::fs::read(&path) else {
            return Self::default();
        };
        if bytes.len() < 4 {
            return Self::default();
        }
        let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let mut off = 4usize;
        let mut sprites = BTreeMap::new();
        for _ in 0..count {
            if off + 8 > bytes.len() {
                break;
            }
            let tag = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
            let id = u16::from_le_bytes([bytes[off + 2], bytes[off + 3]]);
            let w = u16::from_le_bytes([bytes[off + 4], bytes[off + 5]]) as usize;
            let h = u16::from_le_bytes([bytes[off + 6], bytes[off + 7]]) as usize;
            off += 8;
            let len = w.saturating_mul(h).saturating_mul(4);
            if off + len > bytes.len() {
                break;
            }
            sprites.insert(
                (tag, id),
                CarvedSprite {
                    width: w,
                    height: h,
                    rgba: bytes[off..off + len].to_vec(),
                },
            );
            off += len;
        }
        Self { sprites }
    }

    fn get(&self, tag: u16, id: u16) -> Option<&CarvedSprite> {
        self.sprites.get(&(tag, id))
    }
}

fn blit_carved_rgba(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    sprite: &CarvedSprite,
    ox: i32,
    oy: i32,
) {
    for y in 0..sprite.height {
        let dy = oy + y as i32;
        if dy < 0 || dy >= vh as i32 {
            continue;
        }
        for x in 0..sprite.width {
            let dx = ox + x as i32;
            if dx < 0 || dx >= vw as i32 {
                continue;
            }
            let si = (y * sprite.width + x) * 4;
            let a = sprite.rgba[si + 3];
            if a == 0 {
                continue;
            }
            let di = (dy as usize * vw + dx as usize) * 4;
            if a == 255 {
                frame[di..di + 4].copy_from_slice(&sprite.rgba[si..si + 4]);
            } else {
                let sa = u16::from(a);
                let inv = 255 - sa;
                frame[di] = ((u16::from(sprite.rgba[si]) * sa + u16::from(frame[di]) * inv) / 255) as u8;
                frame[di + 1] = ((u16::from(sprite.rgba[si + 1]) * sa + u16::from(frame[di + 1]) * inv) / 255) as u8;
                frame[di + 2] = ((u16::from(sprite.rgba[si + 2]) * sa + u16::from(frame[di + 2]) * inv) / 255) as u8;
                frame[di + 3] = 255;
            }
        }
    }
}

/// Blits a carved RGBA sprite with a multiplicative color tint and alpha scale.
fn blit_carved_tinted_rgba(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    sprite: &CarvedSprite,
    ox: i32,
    oy: i32,
    tint: [u8; 4],
) {
    for y in 0..sprite.height {
        let dy = oy + y as i32;
        if dy < 0 || dy >= vh as i32 {
            continue;
        }
        for x in 0..sprite.width {
            let dx = ox + x as i32;
            if dx < 0 || dx >= vw as i32 {
                continue;
            }
            let si = (y * sprite.width + x) * 4;
            let src_a = sprite.rgba[si + 3];
            if src_a == 0 {
                continue;
            }
            let eff_a = (u16::from(src_a) * u16::from(tint[3])) / 255;
            if eff_a == 0 {
                continue;
            }
            let r = (u16::from(sprite.rgba[si]) * u16::from(tint[0])) / 255;
            let g = (u16::from(sprite.rgba[si + 1]) * u16::from(tint[1])) / 255;
            let b = (u16::from(sprite.rgba[si + 2]) * u16::from(tint[2])) / 255;
            let di = (dy as usize * vw + dx as usize) * 4;
            let inv = 255 - eff_a;
            frame[di] = ((r * eff_a + u16::from(frame[di]) * inv) / 255) as u8;
            frame[di + 1] = ((g * eff_a + u16::from(frame[di + 1]) * inv) / 255) as u8;
            frame[di + 2] = ((b * eff_a + u16::from(frame[di + 2]) * inv) / 255) as u8;
            frame[di + 3] = 255;
        }
    }
}

/// Alpha-blends a solid translucent rectangle into the framebuffer.
fn blend_rect_in(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    rgba: [u8; 4],
) {
    let a = u16::from(rgba[3]);
    if a == 0 || w <= 0 || h <= 0 {
        return;
    }
    let inv = 255 - a;
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = (x + w).min(vw as i32).max(0) as usize;
    let y1 = (y + h).min(vh as i32).max(0) as usize;
    for py in y0..y1 {
        let row = py * vw;
        for px in x0..x1 {
            let di = (row + px) * 4;
            frame[di] = ((u16::from(rgba[0]) * a + u16::from(frame[di]) * inv) / 255) as u8;
            frame[di + 1] = ((u16::from(rgba[1]) * a + u16::from(frame[di + 1]) * inv) / 255) as u8;
            frame[di + 2] = ((u16::from(rgba[2]) * a + u16::from(frame[di + 2]) * inv) / 255) as u8;
            frame[di + 3] = 255;
        }
    }
}

/// Neutral portrait ID in `assets/portraits/` (`expressions[0]` from `portraits.json`) for each
/// character table index `0..54`.
const CHAR_PORTRAIT_IDS: [u16; 54] = [
    57, 55, 57, 60, 60, 61, 61, 61, 61, 37, 39, 43, 43, 46, 47, 49, 51, 51, 54, 63, 66, 137, 140,
    141, 137, 140, 147, 147, 149, 149, 146, 69, 69, 69, 72, 73, 69, 72, 73, 150, 151, 34, 34, 34,
    34, 0, 9, 76, 90, 112, 113, 135, 153, 159,
];
const HITBOX: [u8; 2] = [16, 8];
/// Camera fixed point: the camera word is pixels << 10 (`field_camera`).
const CAMERA_SHIFT: u32 = 10;
/// Actor positions are 24.8 fixed point.
const POSITION_SHIFT: u32 = 8;
const SNAKE_WAY_START: (i32, i32) = (0x9000, 0x9800);
const SNAKE_WAY_CAMERA: (i32, i32) = (32, 72);
const SNAKE_WAY_LIMITS: (u32, u32) = (752, 256);
const COLLISION_BYTES: usize = 0x2000;
const WALK_CYCLE: [usize; 4] = [0, 2, 1, 2];
const WALK_CYCLE_TICKS: u8 = 6;
/// Goku's cost scale, record `+0x56` (0x10 = 1.0, read in the emulator).
const COST_SCALE: u8 = 0x10;

/// The Instant Transmission cost table (`tools/extract_instant_transmission.py`).
const TRANSMISSION_COSTS: &[u8] =
    include_bytes!("../data/instant-transmission.json");
/// The player's Primary and Secondary multipliers (`+0x1B8`, `+0x1B9`), 0x80 in the new-game record the
/// emulator read (`docs/re/combat.md`). Whether every record has this value is **open**.
const PLAYER_MULTIPLIER: u8 = 0x80;
/// Directions as the sprite banks and the game's facing byte (`+0x10`) number them: Down, Up,
/// Left, Right. Bank 3 is bank 2 with the OAM horizontal-flip bit, and bank 2's frame faces left;
/// the projectile velocities and the talk front boxes use the same numbering.
const DOWN: usize = 0;
const UP: usize = 1;
const LEFT: usize = 2;
const RIGHT: usize = 3;

/// What starting the selected technique begins: a wind-up (technique 7) or the Kamehameha beam.
enum Started {
    Windup(TechniqueWindup),
    Beam(KiBeam),
    Flame(FlameKamehameha),
    Punch(EnergyPunch),
    Sword(EnergySword),
    FinalFlash(FinalFlashCharge),
    Transmission(Aim),
    Transform(TransformKind),
    SpecialAttack(AttackState),
}

/// The push after an enemy hit: the attacker's facing, which sets the push's axis and sign
/// (`player_states::knockback_velocity`), and the frames since the hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Knockback {
    side: u8,
    age: u32,
}

/// An exit waiting out its fade: the destination, its position in pixels and the ticks left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingExit {
    key: MapKey,
    pixels: (i32, i32),
    ticks: u8,
}

/// The entry of a map an exit fired into: the field waits `lock` ticks, then walks `walk` ticks at half a
/// pixel a tick in the facing direction, and takes input after that.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct EntryFade {
    lock: u8,
    walk: u8,
}

/// A scripted fighter of the current area that is still standing (for the story harness): its list-0
/// entry, its pixel position, and its counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FighterView {
    pub entry: usize,
    pub pixels: (i32, i32),
    pub counter: u32,
}

/// The opponent's HP bar: its target (the list-0 placement accessor 79 spawned), its slide, and the
/// length it froze at when it began to slide out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpponentBar {
    pub(crate) placement: i32,
    pub(crate) slide: OpponentBarSlide,
    pub(crate) frozen: Option<u8>,
}

#[derive(Resource)]
pub struct FieldScene {
    bundle: ContentBundle,
    sprites: SpriteLibrary,
    triggers: TriggerTable,
    /// Runtime trigger-list walker (`FUN_080126D4`, `TriggerWalkState`): reverse-order half-open
    /// box test with HP-nonzero gate and accessor-139 deferred refresh tracking.
    trigger_walk: TriggerWalkState,
    talk: TalkTable,
    /// The sequence package a talk started this frame, for the cutscene screen to run.
    pub(crate) pending_talk: Option<u16>,
    /// The level crossed by the last experience award, for the cutscene screen to show the level-up package.
    pending_level_up: Option<buus_formats::combat::LevelRange>,
    /// The defeat package of each scripted fighter (`defeat-packages.json`).
    defeat_packages: DefeatPackages,
    /// The defeat package a fighter's death started this frame, for the cutscene screen to run.
    pub(crate) pending_defeat: Option<u16>,
    /// Queued defeat packages when multiple scripted fighters die on the same frame (e.g. both
    /// Satan City bank robbers killed simultaneously by Electric Kamehameha in `(3, 1, 1)`).
    pending_defeat_queue: std::collections::VecDeque<u16>,
    /// The package a struck package door starts (its type record's word `+4`, `technique_doors`); the cutscene
    /// screen takes it (`hand_to_cutscene`).
    pub(crate) pending_door_package: Option<u16>,
    /// The list-0 entry accessor 79 last spawned for each script slot, so accessor 143 can find the
    /// object of a slot.
    pub(crate) slot_spawns: BTreeMap<i32, usize>,
    pub(crate) last_slot_positions: BTreeMap<i32, (i32, i32)>,
    pub(crate) last_profile_positions: BTreeMap<u16, (i32, i32)>,
    /// The opponent's HP bar while it is on screen (accessor 143).
    pub(crate) opponent_bar: Option<OpponentBar>,
    /// The zones of every area (list E, `zone_triggers`).
    zones: ZoneTable,
    /// Package address to sequence id (`text/sequences.json`), to start a zone's package.
    zone_packages: BTreeMap<u32, u16>,
    /// The sequence set the story host reads records from, for bytecode zones and activations.
    sequences: SequenceSet,
    /// The bytecode programs of the manifest (activations of kind 4 or more, bytecode zones).
    bytecode: BytecodeTable,
    /// The results of this area's bytecode gates, for the flags they were last taken on.
    pub(crate) gates: ScriptGates,
    /// The package zone of the current area the player stands in, if any. The zone fires once per
    /// entry; it is armed again after the player leaves it.
    in_zone: Option<usize>,
    /// List-E `OneShot` (`0x080077DF`) zones that have already fired and unlinked themselves on
    /// this map visit (`FUN_0801268A`), cleared on map load/warp or accessor 139 refresh.
    unlinked_zones: std::collections::BTreeSet<usize>,
    /// List-E zones explicitly activated on this map visit by script accessor 138 (`0x8A`, e.g.
    /// `(1, 17)` Cotton Gi activating zone 4). Cleared when fired or on map load/warp/refresh.
    pub(crate) activated_zones: std::collections::BTreeSet<usize>,
    /// Frames left in the fade-in of the current area, during which no zone is tested.
    zone_fade: u8,
    /// An exit whose trigger fired and whose map change is still running its fade.
    pending_exit: Option<PendingExit>,
    /// The entry fade of the map an exit changed to, while it runs.
    entry_fade: Option<EntryFade>,
    /// The package a zone started this frame, for `tick_field` to run as a cutscene.
    pub(crate) pending_zone: Option<u16>,
    /// The bytecode of a zone program that cannot run inline (it shows text, waits, or calls a
    /// package). `tick_field` hands it to the cutscene screen from the zone's entry state, which runs
    /// it to its end and then returns to the field.
    pub(crate) pending_zone_program: Option<Vec<u8>>,
    save_circles: Vec<SaveCircle>,
    pending_save: Option<SaveRequest>,
    area_music: AreaMusic,
    music_player: MusicPlayerState,
    /// The song of the current area, for the soundtrack.
    pub(crate) song: Option<usize>,
    /// Sound effects started this frame, for the sound system.
    pub(crate) pending_sfx: Vec<usize>,
    behaviours: BehaviourLibrary,
    object_roles: ObjectRoles,
    object_types: ObjectSprites,
    object_records: Vec<ObjectType>,
    projectiles: Vec<TechniqueProjectile>,
    rng: GameRng,
    frame_count: u32,
    /// Animation tick counter incremented during both field steps and cutscene script steps so
    /// NPC walk cycles (e.g. Olibu walking up/away) animate smoothly instead of freezing mid-stride.
    pub(crate) anim_tick: u32,
    walk_phase: u8,
    combat: CombatTables,
    items: ItemTable,
    techniques: TechniqueTable,
    supplies: SupplyTable,
    graphics: FieldGraphics,
    /// Story flags, the party records, the map, and play time (`buus_formats::game_state`).
    pub(crate) state: GameState,
    /// The active record's stats as the field changes them; written back to `state` on save.
    stats: PlayerStats,
    /// The player's sub-HP accumulator (`+0x228`, 1/1024 HP), carried across frames.
    hp_remainder: i32,
    regen: RegenClock,
    windup: Option<TechniqueWindup>,
    /// The Kamehameha beam in progress (`ki_beam`); the player is held still while it is out.
    beam: Option<KiBeam>,
    /// The Flame Kamehameha in progress (`flame`); the player is held still while it is out.
    flame: Option<FlameKamehameha>,
    /// The Energy Punch in progress (`energy_punch`); the player is held still while it is out.
    punch: Option<EnergyPunch>,
    sword: Option<EnergySword>,
    /// The Instant Transmission aim while B is held (`instant_transmission::Aim`).
    transmission: Option<Aim>,
    /// The leader's landing after a paid Instant Transmission (`instant_transmission::Landing`).
    landing: Option<Landing>,
    /// The Final Flash charge in progress (`final_flash`); the player is held still while it charges.
    final_charge: Option<FinalFlashCharge>,
    /// The Final Flash ball in flight (`final_flash`).
    final_ball: Option<FinalFlashBall>,
    /// The script sprite effects accessor 90 started, drawn over the field (`script_actors`).
    pub(crate) script_effects: Vec<ScriptEffect>,
    /// Active 60-frame script supply-pickup celebration (`SupplyPickupEffect`, `FUN_0802BC70` /
    /// `FUN_0802BD04`); holds player movement while active.
    pub(crate) supply_pickup: Option<SupplyPickupEffect>,
    /// Carved original GBA ROM technique icons, supplies, equipment items, orbs, portraits & digits.
    carved_art: CarvedRomArt,
    /// Live GBA Scouter & Dragon Radar visor overlay toggled by `GameButton::Select` (`M`).
    pub(crate) scouter_active: bool,
    /// Index into sorted visible Scouter targets (cycled with `R` while Scouter is active).
    scouter_target_idx: usize,
    /// Active Super Saiyan / SSJ3 / Great Saiyaman / Fusion Dance transformation state.
    pub(crate) transformation: TransformationState,
    /// Active special attack controller (Big Bang, Burning Attack, Dragon Fist, Ghost Attack, Masenkoha, Volleyball).
    special_attack: Option<AttackState>,
    key: MapKey,
    setup: FieldSetup,
    collision: Vec<u8>,
    /// The list 1 technique doors of every area (`technique-doors.json`); the ones of the current area
    /// are solid while present (`solidify_technique_doors`).
    technique_doors: Vec<TechniqueDoor>,
    /// Whether a technique hit has struck each door open this session (its box is passable from then on).
    door_open: Vec<bool>,
    /// The field's objects: the placed ones and the ones scripts made (`script_actors`).
    pub(crate) objects: Vec<FieldObject>,
    /// The players' bodies for the command lists the scripts append (`script_actors::PlayerActor`).
    pub(crate) players: Vec<crate::script_actors::PlayerActor>,
    position: PlayerPosition,
    camera: FieldCamera,
    /// The camera pan a script started (accessor 50); while it runs the camera does not follow.
    camera_pan: Option<CameraPan>,
    controller_active: bool,
    animation: u8,
    direction: usize,
    walking: bool,
    running: bool,
    /// Remaining frames of sprint wall-bonk recoil/halt (`0` when not bonked).
    bonk_frames: u8,
    /// Remaining frames of horizontal camera shake (e.g. sprint wall-bonk `sub_800797C(8, 100)`).
    shake_frames: u8,
    /// Remaining frames of basic A-button melee punch swing (`0` when idle).
    melee_frames: u8,
    /// Active melee combo index (`0..3`, selecting animation slots `4`, `5`, `6`).
    melee_combo: u8,
    /// Direction last released (for release-to-press same-direction double-tap sprint).
    last_release_dir: Option<usize>,
    /// Frame when `last_release_dir` was released.
    last_release_frame: u32,
    /// Visual defeat bursts spawned when enemies are defeated.
    defeat_bursts: Vec<DefeatBurst>,
    /// Collectible Zenie / HP / Ki orbs dropped on the field by defeated enemies.
    ground_drops: Vec<GroundDrop>,
    last_tap_dir: Option<usize>,
    last_tap_frame: u32,
    /// The push after the last enemy hit (`player_states::knockback_step`), `None` when none is running.
    knockback: Option<Knockback>,
    /// Hits the objects delivered last step; the player takes them on the next step (one frame later, as the
    /// original's hurt slot does; `docs/re/lockstep.md`).
    pending_hurts: Vec<PendingHurt>,
    /// Post-hit invulnerability countdown (~36 frames) matching the original GBA contact cadence.
    invuln_frames: u8,
    /// World Map `(0, 50)` hover banner and landing zones.
    world_map_zones: buus_formats::world_map::WorldMapZones,
    /// World Map `(0, 50)` flight altitude state machine.
    world_map_flight: buus_formats::world_map::WorldMapFlight,
    /// The player's field state (`+0x14`): idle, walk, talk and wind-up (`player_states::FieldPlayer`).
    player_state: FieldPlayer,
    walk_index: usize,
    walk_ticks: u8,
    /// The HP-zero sequence after a defeat (`None` while the player is alive).
    defeat: Option<DefeatSequence>,
    /// Whether the HUD object is in the field's list (`hud_shown`, `set_hud`).
    hud_shown: bool,
    /// Active BG layer visibility bits `0..4` (DISPCNT, updated by accessors 37 & 38).
    pub(crate) bg_visible_mask: u8,
    /// Per-layer visibility for `map.descriptor.layers` (chests, open/closed lids, dynamic props),
    /// initialized from `(layer.field_0x16 & 0x0100) != 0` and toggled by accessors 99 (hide) & 100 (show).
    pub(crate) map_layer_visible: Vec<bool>,
}

impl FieldScene {
    /// Loads the content bundle and sprites from `assets` and places the player on Snake Way.
    ///
    /// # Errors
    /// Fails when the assets are missing or the map cannot be set up.
    /// Live hot-reload of sprites, projectiles, HUD graphics, and map content from disk
    /// while preserving exact player position, HP/Ki, flags, inventory, and active map.
    pub fn reload_assets(&mut self, assets: &Path) -> Result<(), Box<dyn Error>> {
        let bundle = ContentBundle::load(&assets.join("content"))?;
        let sprites = SpriteLibrary::load(&assets.join("sprites"))?;
        let graphics = FieldGraphics::load(assets)?;
        self.setup = FieldSetup::from_bundle(&bundle, self.key).unwrap_or(self.setup);
        self.bundle = bundle;
        self.sprites = sprites;
        self.graphics = graphics;
        Ok(())
    }

    pub fn load(assets: &Path) -> Result<Self, Box<dyn Error>> {
        Self::load_map(assets, FIELD_ENTRY_MAP)
    }

    /// Loads `key` from `assets`.
    ///
    /// # Errors
    /// Fails when the assets are missing or the map is not in the content bundle.
    pub fn load_map(assets: &Path, key: MapKey) -> Result<Self, Box<dyn Error>> {
        let bundle = ContentBundle::load(&assets.join("content"))?;
        let sprites = SpriteLibrary::load(&assets.join("sprites"))?;
        let triggers = TriggerTable::load(&assets.join("content"))?;
        let talk = TalkTable::load(&assets.join("content"))?;
        let defeat_packages = DefeatPackages::load(&assets.join("content"))?;
        let list_e = match bundle.manifest.list_e.as_ref() {
            Some(list_e) => parse_list_e(list_e)?,
            None => Vec::new(),
        };
        let zones = ZoneTable::from_list_e(&list_e);
        let zone_packages =
            zone_triggers::load_package_addresses(&assets.join("text").join("sequences.json"))?;
        let sequences = SequenceSet::from_json(&std::fs::read_to_string(
            assets.join("text").join("sequences.json"),
        )?)?;
        let bytecode = BytecodeTable::load(&assets.join("content"))?;
        let area_music = AreaMusic::load(&assets.join("content"))?;
        let song = area_music.song_for(key.group, key.area_id, key.selector);
        let manifest = std::fs::read(assets.join("content").join("rom-content.json"))?;
        let behaviours = BehaviourLibrary::from_manifest(&manifest)?;
        let technique_doors = load_technique_doors(&assets.join("content"))?;
        let door_open = vec![false; technique_doors.len()];
        let object_types = load_object_sprites(&manifest)?;
        let object_records = load_object_types(&manifest)?;
        let object_roles = ObjectRoles::from_json(&std::fs::read(
            assets.join("content").join("object-roles.json"),
        )?)?;
        let combat =
            CombatTables::from_json(&std::fs::read(assets.join("content").join("combat.json"))?)?;
        let stats = combat.new_game_record(0)?;
        let state = GameState::new_game(&combat)?;
        let (setup, collision, objects, start, camera) = enter_map(
            &bundle,
            &talk,
            &sprites,
            &object_types,
            &object_records,
            &object_roles,
            key,
            &state,
            &ScriptGates::default(),
        )?;
        let mut field = Self {
            bundle,
            sprites,
            triggers,
            trigger_walk: TriggerWalkState::default(),
            talk,
            pending_talk: None,
            pending_level_up: None,
            defeat_packages,
            pending_defeat: None,
            pending_defeat_queue: std::collections::VecDeque::new(),
            pending_door_package: None,
            slot_spawns: BTreeMap::new(),
            last_slot_positions: BTreeMap::new(),
            last_profile_positions: BTreeMap::new(),
            opponent_bar: None,
            zones,
            zone_packages,
            sequences,
            bytecode,
            gates: ScriptGates::default(),
            in_zone: None,
            unlinked_zones: std::collections::BTreeSet::new(),
            activated_zones: std::collections::BTreeSet::new(),
            zone_fade: 0,
            pending_exit: None,
            entry_fade: None,
            pending_zone: None,
            pending_zone_program: None,
            save_circles: load_save_circles(&assets.join("content"))?,
            pending_save: None,
            area_music,
            music_player: MusicPlayerState {
                playing: song.is_some(),
                current_song: song,
            },
            song,
            pending_sfx: Vec::new(),
            behaviours,
            object_roles,
            object_types,
            object_records,
            projectiles: Vec::new(),
            rng: GameRng::default(),
            frame_count: 0,
            anim_tick: 0,
            walk_phase: 0,
            combat,
            items: ItemTable::load(&assets.join("content").join("items.json"))?,
            techniques: TechniqueTable::load(&assets.join("techniques").join("techniques.json"))?,
            supplies: SupplyTable::load(&assets.join("content").join("supplies.json"))?,
            graphics: FieldGraphics::load(assets)?,
            state,
            stats,
            hp_remainder: 0,
            regen: RegenClock::default(),
            windup: None,
            beam: None,
            flame: None,
            punch: None,
            sword: None,
            transmission: None,
            landing: None,
            final_charge: None,
            final_ball: None,
            script_effects: Vec::new(),
            supply_pickup: None,
            key,
            setup,
            collision,
            objects,
            players: vec![crate::script_actors::PlayerActor::new(0)],
            position: PlayerPosition {
                x: start.0,
                y: start.1,
                altitude: 0,
                heading: 0,
            },
            camera,
            camera_pan: None,
            controller_active: false,
            animation: 0,
            direction: DOWN,
            walking: false,
            running: false,
            bonk_frames: 0,
            shake_frames: 0,
            melee_frames: 0,
            melee_combo: 0,
            last_release_dir: None,
            last_release_frame: 0,
            defeat_bursts: Vec::new(),
            ground_drops: Vec::new(),
            carved_art: CarvedRomArt::load(assets),
            scouter_active: false,
            scouter_target_idx: 0,
            transformation: TransformationState::new(),
            special_attack: None,
            last_tap_dir: None,
            last_tap_frame: 0,
            knockback: None,
            pending_hurts: Vec::new(),
            invuln_frames: 0,
            world_map_zones: buus_formats::world_map::WorldMapZones::load(&assets.join("content"))
                .unwrap_or_default(),
            world_map_flight: buus_formats::world_map::WorldMapFlight::default(),
            player_state: FieldPlayer::default(),
            walk_index: 0,
            walk_ticks: 0,
            defeat: None,
            hud_shown: true,
            bg_visible_mask: 0b1111,
            map_layer_visible: Vec::new(),
            technique_doors,
            door_open,
        };
        field.map_layer_visible = initial_map_layer_visibility(&field.bundle, key);
        field.solidify_technique_doors();
        field.run_area_script(key, false);
        Ok(field)
    }

    /// Starts a new game: a fresh state, the entry map, and full new-game stats.
    ///
    /// # Errors
    /// Fails when the combat tables have no new-game record or the entry map cannot be set up.
    pub fn new_game(&mut self) -> Result<(), Box<dyn Error>> {
        self.state = GameState::new_game(&self.combat)?;
        self.stats = self.combat.new_game_record(0)?;
        // A new game has no HUD until the opening's accessor 47 inserts it (`set_hud`).
        self.hud_shown = false;
        let start = FIELD_ENTRY_MAP;
        let pixels = (
            SNAKE_WAY_START.0 >> POSITION_SHIFT,
            SNAKE_WAY_START.1 >> POSITION_SHIFT,
        );
        self.warp(start, pixels, false)
    }

    /// Frames run in the field since it loaded, the port's stand-in for the play-time frame
    /// counter `0x03000F94`.
    pub fn frame_count(&self) -> i32 {
        i32::try_from(self.frame_count).unwrap_or(i32::MAX)
    }

    /// Sets the frame counter the drain gate reads (`0x03000F94`). The counter is not in the save: the
    /// caller gives the value the original had when the field started (a fixture records it).
    pub fn set_frame_counter(&mut self, counter: u32) {
        self.frame_count = counter;
    }

    /// A copy of the game state with the field's live values: the active record's stats, the map,
    /// and `position`.
    pub fn state_for_save(&self, position: Position) -> GameState {
        let mut state = self.state.clone();
        if let Some(record) = state.records.get_mut(usize::from(state.active_record)) {
            sync_live_stats(record, &self.stats);
        }
        state.map = transitions::MapKey {
            group: self.key.group,
            area_id: self.key.area_id,
            selector: self.key.selector,
        };
        state.position = position;
        state
    }

    /// The save request for the circle the player stepped into this frame, if any.
    pub(crate) fn take_save_request(&mut self) -> Option<SaveRequest> {
        self.pending_save.take()
    }

    /// The pause menu for the current state.
    ///
    /// # Errors
    /// Fails when the active record cannot be read.
    pub fn pause_menu(
        &self,
    ) -> Result<buus_formats::pause_menu::PauseMenu, buus_formats::pause_menu::PauseMenuError> {
        let mut state = self.state.clone();
        if let Some(record) = state.records.get_mut(usize::from(state.active_record)) {
            sync_live_stats(record, &self.stats);
        }
        let zenie = state.zenie();
        buus_formats::pause_menu::PauseMenu::new(&state, &self.combat)?
            .with_zenie(zenie)
            .with_journal(&state.flags)
            .with_equipment(&state, &self.items)
            .map(|menu| {
                let owned: Vec<u16> = state
                    .owned_ids()
                    .into_iter()
                    .filter_map(|id| u16::try_from(id).ok())
                    .collect();
                menu.with_owned_equipment(&self.items, &owned)
            })
            .map(|menu| menu.with_inventory(&state, &self.supplies))
            .map(|menu| menu.with_techniques(&self.techniques))
    }

    /// Uses the supply chosen on the pause menu's Inventory page (`use_supply`) on the active record,
    /// then copies the record's HP and Ki into the field's live stats. The script's sound is queued.
    /// The timed stat bonus of Holy Water is not applied (open, `docs/re/items.md` section 12).
    pub fn apply_supply(&mut self, menu: &mut buus_formats::pause_menu::PauseMenu) {
        let index = usize::from(self.state.active_record);
        if let Some(record) = self.state.records.get_mut(index) {
            sync_live_stats(record, &self.stats);
        }
        match menu.apply_supply_choice(&mut self.state, &self.items, &self.supplies) {
            Ok(Some(used)) => {
                if let Some(record) = self.state.records.get(index) {
                    let stats = record.stats();
                    self.stats.hp = stats.hp;
                    self.stats.max_hp = stats.max_hp;
                    self.stats.ki = stats.ki;
                    self.stats.max_ki = stats.max_ki;
                }
                if let Some(sound) = used.sound {
                    self.pending_sfx.push(usize::from(sound));
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("pause: cannot use supply: {error}"),
        }
    }

    /// Applies an item chosen on the pause menu's Equip page to the active record, and refreshes
    /// the field's working stats from it.
    pub fn apply_equip(&mut self, menu: &mut buus_formats::pause_menu::PauseMenu) {
        match menu.apply_equip_choice(&mut self.state, &self.items) {
            Ok(true) => {
                if let Some(record) = self
                    .state
                    .records
                    .get(usize::from(self.state.active_record))
                {
                    let effective = buus_formats::items::effective_stats(record, &self.items);
                    // Equipment changes STR/POW/END/SPD, not the current HP or Ki.
                    self.stats.strength = effective.strength;
                    self.stats.endurance = effective.endurance;
                    self.stats.power = effective.power;
                    self.stats.speed = effective.speed;
                }
            }
            Ok(false) => {}
            Err(error) => eprintln!("pause: cannot equip: {error}"),
        }
    }

    /// The map the field is on.
    pub fn map_key(&self) -> MapKey {
        self.key
    }

    /// The story tables and the planner's view of them, for the story harness.
    pub fn story_context(&self) -> StoryContext<'_> {
        StoryContext {
            sequences: &self.sequences,
            items: &self.items,
            combat: &self.combat,
            talk: &self.talk,
            zones: &self.zones,
            zone_packages: &self.zone_packages,
            triggers: &self.triggers,
            bytecode: &self.bytecode,
            defeat_packages: &self.defeat_packages,
        }
    }

    /// The live game state: the field's stats, map and position written into a copy.
    pub fn live_state(&self) -> GameState {
        let (x, y) = self.player_pixels();
        let position = Position {
            x: i16::try_from(x).unwrap_or(i16::MAX),
            y: i16::try_from(y).unwrap_or(i16::MAX),
        };
        self.state_for_save(position)
    }

    /// Continues `state`: its active record's stats, and its map and position.
    ///
    /// # Errors
    /// Fails when the saved map is not in the content bundle.
    pub fn resume(&mut self, state: GameState) -> Result<(), Box<dyn Error>> {
        // A saved game is always past the opening, whose end inserts the HUD (accessor 47); a
        // New Game earlier in the session may have left it hidden.
        self.hud_shown = true;
        let key = resolve_selector(
            &self.bundle,
            MapKey {
                group: state.map.group,
                area_id: state.map.area_id,
                selector: state.map.selector,
            },
        );
        let pixels = (i32::from(state.position.x), i32::from(state.position.y));
        if let Some(record) = state.records.get(usize::from(state.active_record)) {
            self.stats = buus_formats::items::effective_stats(record, &self.items);
        }
        self.state = state;
        self.warp(key, pixels, false)
    }

    /// A warp from a script: selector 0 resolves as for exits, and a position of (0, 0) keeps the
    /// map's default start (the scripts' (0, 0) warps are camera-only moves; inferred).
    ///
    /// # Errors
    /// Fails when the map is not in the content bundle.
    pub fn script_warp(
        &mut self,
        group: u8,
        area_id: u8,
        selector: u8,
        pixels: (i32, i32),
    ) -> Result<(), Box<dyn Error>> {
        let key = resolve_selector(
            &self.bundle,
            MapKey {
                group,
                area_id,
                selector,
            },
        );
        let pixels = if pixels == (0, 0) {
            let (_, _, _, start, _) = enter_map(
                &self.bundle,
                &self.talk,
                &self.sprites,
                &self.object_types,
                &self.object_records,
                &self.object_roles,
                key,
                &self.state,
                &self.gates,
            )?;
            (start.0 >> POSITION_SHIFT, start.1 >> POSITION_SHIFT)
        } else {
            pixels
        };
        self.warp(key, pixels, true)
    }

    /// Spawns list-0 entry `index` of the current area for a script (accessor 54 `0x36` for
    /// cutscene `PositionedSprite` NPCs like the Kais on `(1, 10)` and tournament fighters on
    /// `(1, 20)`, or accessor 79 `0x4F` for `FieldObject` bosses like Pikkon `[7]`/`[8]`).
    /// When `override_pos` is `Some((px, py))`, places the spawned boss at the live cutscene
    /// actor's coordinates (e.g. inside the tournament ring instead of outside at `(456, 544)`).
    pub(crate) fn spawn_area_entry(
        &mut self,
        index: usize,
        override_pos: Option<(i32, i32)>,
    ) -> Result<bool, Box<dyn Error>> {
        let Some(record) = self
            .bundle
            .manifest
            .areas
            .iter()
            .find(|area| (area.group, area.area_id) == (self.key.group, self.key.area_id))
        else {
            return Ok(false);
        };
        let spawns = parse_area_spawns(record)?;
        let Some(spawn) = spawns.spawns.get(index) else {
            return Ok(false);
        };
        if !matches!(spawn.factory, Factory::FieldObject | Factory::PositionedSprite) {
            return Ok(false);
        }
        let Some(mut object) = placed_object(
            &self.sprites,
            &self.object_types,
            &self.object_records,
            &self.object_roles,
            self.key,
            index,
            spawn,
        )?
        else {
            return Ok(false);
        };
        object.gate = None;
        object.visible = true;
        object.placed = true;
        let profile_slot = buus_formats::cutscene_actors::slot_of_profile(object.profile);
        let assigned_slot = if spawn.factory == Factory::PositionedSprite || object.enemy.is_some()
        {
            profile_slot
        } else {
            None
        };
        let profile_key = u16::try_from(object.profile).ok();
        let live_pos = override_pos
            .or_else(|| {
                let slot = assigned_slot?;
                self.objects
                    .iter()
                    .find(|o| o.slot == Some(slot) && o.placed)
                    .map(FieldObject::pixels)
                    .or_else(|| self.last_slot_positions.get(&slot).copied())
            })
            .or_else(|| {
                if spawn.factory == Factory::FieldObject && object.enemy.is_some() {
                    let npc_slot = profile_slot?;
                    self.objects
                        .iter()
                        .find(|o| {
                            o.slot == Some(npc_slot) && o.placed && o.visible && o.enemy.is_none()
                        })
                        .map(FieldObject::pixels)
                        .or_else(|| self.last_slot_positions.get(&npc_slot).copied())
                } else {
                    None
                }
            })
            .or_else(|| {
                if spawn.factory == Factory::FieldObject && object.enemy.is_some() {
                    profile_key.and_then(|p| self.last_profile_positions.get(&p).copied())
                } else {
                    None
                }
            });
        if let Some((ox, oy)) = live_pos {
            object.position = (ox << POSITION_SHIFT, oy << POSITION_SHIFT);
            if let Some(slot) = assigned_slot {
                self.last_slot_positions.insert(slot, (ox, oy));
            }
            if let Some(pk) = profile_key {
                self.last_profile_positions.insert(pk, (ox, oy));
            }
        }
        if object.enemy.is_some() {
            // Replace any NPC copy (placed or script-spawned) or previous boss phase with the active boss.
            let boss_profile = object.profile;
            self.objects.retain(|existing| {
                let is_npc_copy = existing.profile == boss_profile && existing.enemy.is_none();
                let is_same_slot_boss = assigned_slot.is_some()
                    && existing.slot == assigned_slot
                    && existing.enemy.is_some();
                !(is_npc_copy || is_same_slot_boss)
            });
        }
        if let Some(slot) = assigned_slot {
            object.slot = Some(slot);
        }
        if spawn.factory == Factory::PositionedSprite {
            object.script_spawned = true;
            // If the script already queued commands on this slot before spawning, place that actor in-place.
            if let Some(slot) = assigned_slot
                && let Some(existing) = self.objects.iter_mut().find(|o| o.slot == Some(slot))
            {
                if !existing.placed {
                    existing.position = object.position;
                }
                existing.placed = true;
                existing.visible = true;
                existing.gate = None;
                let pos = existing.pixels();
                self.last_slot_positions.insert(slot, pos);
                if let Some(pk) = profile_key {
                    self.last_profile_positions.insert(pk, pos);
                }
                return Ok(true);
            }
        }
        let final_pos = object.pixels();
        if let Some(slot) = object.slot {
            self.last_slot_positions.insert(slot, final_pos);
        }
        if let Some(pk) = profile_key {
            self.last_profile_positions.insert(pk, final_pos);
        }
        // Deduplicate: never stack multiple active copies of the same list-0 boss/enemy entry.
        // PositionedSprite entries keep FIELD_MADE_PLACEMENT (-1) and are deduplicated by slot above.
        if object.placement != FIELD_MADE_PLACEMENT {
            self.objects.retain(|existing| {
                !(existing.placement == object.placement && existing.gate.is_none())
            });
        }
        self.objects.push(object);
        Ok(true)
    }

    /// Moves the player to `key` at `pixels`, keeping the loaded bundle, sprites, and facing. When
    /// `exit_script` is set, the area being left runs its exit script first (`+0x34`); the new area's
    /// enter script (`+0x30`) runs once it is loaded. A New Game and a resumed save only enter.
    fn warp(
        &mut self,
        key: MapKey,
        pixels: (i32, i32),
        exit_script: bool,
    ) -> Result<(), Box<dyn Error>> {
        if exit_script {
            self.run_area_script(self.key, true);
        }
        self.defeat = None;
        // The bar object and the slots' spawn nodes are in the area's object list, which the load clears.
        self.opponent_bar = None;
        self.slot_spawns.clear();
        self.last_slot_positions.clear();
        self.last_profile_positions.clear();
        let (setup, collision, objects, _, mut camera) = enter_map(
            &self.bundle,
            &self.talk,
            &self.sprites,
            &self.object_types,
            &self.object_records,
            &self.object_roles,
            key,
            &self.state,
            &self.gates,
        )?;
        let x = pixels.0 << POSITION_SHIFT;
        let y = pixels.1 << POSITION_SHIFT;
        camera.follow(x, y);
        let same_area = key.group == self.key.group && key.area_id == self.key.area_id;
        self.key = key;
        self.setup = setup;
        self.collision = collision;
        self.solidify_technique_doors();
        // Carry transient cutscene actors only within the same area; never bleed script-spawned
        // NPCs/props from another area (e.g. Other World Tournament into Gohan's House).
        let carried: Vec<FieldObject> = if same_area {
            std::mem::take(&mut self.objects)
                .into_iter()
                .filter(|object| object.script_spawned && object.enemy.is_none())
                .collect()
        } else {
            Vec::new()
        };
        self.objects = objects;
        self.objects.extend(carried);
        // Reset cutscene player command lists and sync player actors to the warp destination so
        // an earlier walk (e.g. World Map Circle takeoff `acc 73`) never yanks the player back
        // to the old map's coordinates after warping (BUG-0039).
        for (idx, player) in self.players.iter_mut().enumerate() {
            *player = crate::script_actors::PlayerActor::new(idx);
            buus_formats::object_registry::ActorPose::set_position(player, (x, y));
            buus_formats::object_registry::ActorPose::set_placed(player);
        }
        self.projectiles.clear();
        self.beam = None;
        self.flame = None;
        self.punch = None;
        self.sword = None;
        self.transmission = None;
        self.landing = None;
        self.final_charge = None;
        self.final_ball = None;
        self.supply_pickup = None;
        self.defeat_bursts.clear();
        self.ground_drops.clear();
        self.shake_frames = 0;
        self.trigger_walk.on_accessor_139_refresh();
        if let Some(entry) = self.area_music.entry(key.group, key.area_id) {
            let _ = self
                .music_player
                .apply_area_action(entry.action, &self.state.flags);
            self.song = self.music_player.current_song;
        } else if let Some(song) = self.area_music.song_for_with_flags(
            key.group,
            key.area_id,
            key.selector,
            &self.state.flags,
        ) {
            self.music_player.play_song(song);
            self.song = Some(song);
        }
        self.camera = camera;
        self.camera_pan = None;
        self.in_zone = None;
        self.unlinked_zones.clear();
        self.activated_zones.clear();
        self.zone_fade = ZONE_FADE_FRAMES;
        self.position.x = x;
        self.position.y = y;
        self.walk_index = 0;
        self.walk_ticks = 0;
        self.bg_visible_mask = 0b1111;
        self.map_layer_visible = initial_map_layer_visibility(&self.bundle, key);
        self.run_area_script(key, false);
        Ok(())
    }

    /// Runs the enter (`exit` false) or exit script of area `key`, when its record has one. An inline
    /// program applies its layer rectangles and flags here. A program that waits or shows text goes
    /// to the cutscene screen, like a zone program. Warps and spawns in an area script are not
    /// applied (**open**: no area script in the walk fixtures warps).
    fn run_area_script(&mut self, key: MapKey, exit: bool) {
        let scripts = self.bytecode.area_scripts(key.group, key.area_id);
        let address = if exit { scripts.exit } else { scripts.enter };
        let Some(address) = address else {
            return;
        };
        let Some(program) = self.bytecode.program(address) else {
            eprintln!("field: area script {address:#010x} is not in the content manifest");
            return;
        };
        let run = bytecode::run_program(&self.sequences, self.state.clone(), program.bytes());
        if !run.is_inline() {
            self.pending_zone_program = Some(program.bytes().to_vec());
            return;
        }
        self.state = run.state;
        for event in run.events {
            match event {
                StoryEvent::LayerRect { shown, values } => {
                    if let &[x0, y0, x1, y1] = values.as_slice() {
                        self.write_walkable_rect([x0, y0, x1, y1], shown);
                    }
                }
                StoryEvent::Sfx(effect) => {
                    if let Ok(id) = usize::try_from(effect.id) {
                        self.pending_sfx.push(id);
                    }
                }
                StoryEvent::Song(song) => {
                    if let Ok(song) = usize::try_from(song) {
                        self.song = Some(song);
                    }
                }
                StoryEvent::ShowBgLayer { layer } if (0..4).contains(&layer) => {
                    self.bg_visible_mask |= 1u8 << layer;
                }
                StoryEvent::HideBgLayer { layer } if (0..4).contains(&layer) => {
                    self.bg_visible_mask &= !(1u8 << layer);
                }
                StoryEvent::ObjectCommand {
                    accessor: accessor @ (99 | 100),
                    object,
                    ..
                } => {
                    self.set_map_layer_visible(object, accessor == 100);
                }
                _ => {}
            }
        }
    }

    /// Starts a script's camera pan to `pixels` over `count` (accessor 50).
    pub(crate) fn start_camera_pan(&mut self, pixels: (i32, i32), count: i32) {
        self.camera_pan = Some(CameraPan::new(self.camera, pixels, count));
    }

    /// Whether a camera pan is still running. A script waits on it.
    pub(crate) fn camera_pan_busy(&self) -> bool {
        self.camera_pan.is_some()
    }

    /// Moves the camera one frame: the running pan, or else the ease toward the player.
    pub(crate) fn step_camera(&mut self) {
        match self.camera_pan.as_mut() {
            Some(pan) => {
                if !pan.step(&mut self.camera) {
                    self.camera_pan = None;
                }
            }
            None => self.camera.follow(self.position.x, self.position.y),
        }
    }

    /// The player's position in whole pixels.
    pub fn player_pixels(&self) -> (i32, i32) {
        (
            self.position.x >> POSITION_SHIFT,
            self.position.y >> POSITION_SHIFT,
        )
    }

    /// True when a wandering trigger is on the field (its footprint moves, so a blocked route may open).
    pub fn has_wandering_objects(&self) -> bool {
        self.objects
            .iter()
            .any(|object| object.wander.is_some() && object.is_present(&self.state, &self.gates))
    }

    /// The walking talk triggers of the current area: the index in the area's talk boxes (the
    /// talk `TargetKey` index), the box, and the package (`TalkTable::walking_npcs`).
    pub fn walking_talk_triggers(&self) -> Vec<(usize, interaction::Rect, u16)> {
        let key = self.key;
        self.talk
            .boxes(key.group, key.area_id)
            .iter()
            .enumerate()
            .filter(|(_, talk)| talk.resource_id.is_some() && talk.walks())
            .map(|(index, talk)| (index, talk.rect, talk.package))
            .collect()
    }

    /// The map's collision bitmap (`resource_a`, 8 px cells), which the cutscene host searches for
    /// accessors 203 and 204.
    pub fn collision_bitmap(&self) -> &[u8] {
        &self.collision
    }

    /// Writes a script's rectangle into the walkable bitmap: its cells are passable when `passable`
    /// (accessors 43 and 44; the second layer of the original is not modelled).
    pub(crate) fn write_walkable_rect(&mut self, rect: [i32; 4], passable: bool) {
        write_rect(rect, &mut self.collision, passable);
    }

    /// Poses the player as a cutscene actor: at `pixels`, facing `facing` (0 Down, 1 Up, 2 Left,
    /// 3 Right), walking or standing. The walk cycle advances as it does under the controller.
    pub(crate) fn pose_player(&mut self, pixels: (i32, i32), facing: u8, walking: bool) {
        let direction = usize::from(facing).min(RIGHT);
        if walking && self.walking && direction == self.direction {
            self.walk_ticks += 1;
            if self.walk_ticks >= WALK_CYCLE_TICKS {
                self.walk_ticks = 0;
                self.walk_index = (self.walk_index + 1) % WALK_CYCLE.len();
            }
        } else {
            self.walk_index = 0;
            self.walk_ticks = 0;
        }
        self.walking = walking;
        self.direction = direction;
        self.position.x = pixels.0 << POSITION_SHIFT;
        self.position.y = pixels.1 << POSITION_SHIFT;
    }

    /// Spawns the technique's projectile from the player's centre in the facing direction.
    fn launch_projectile(&mut self) {
        let centre = (
            (self.position.x >> POSITION_SHIFT) + i32::from(HITBOX[0]) / 2,
            (self.position.y >> POSITION_SHIFT) + i32::from(HITBOX[1]) / 2,
        );
        let facing = u8::try_from(self.direction).unwrap_or(0);
        if let Some(projectile) = TechniqueProjectile::spawn(centre, facing) {
            self.projectiles.push(projectile);
            self.pending_sfx.push(field_sfx::TECHNIQUE_FIRE);
        }
    }

    /// A volley shot at `position` (24.8): the type 24 object with its sprite and behaviour tree
    /// (`None` when the type has no sprite in the assets).
    fn volley_shot(&self, position: (i32, i32)) -> Option<FieldObject> {
        let kind = self.object_types.type_sprite(VOLLEY_SHOT_TYPE)?;
        let profile = usize::try_from(kind.profile_index?).ok()?;
        if !matches!(
            self.sprites.frame(profile, VOLLEY_SHOT_SLOT, DOWN, 0),
            Ok(Some(_))
        ) {
            return None;
        }
        let mut shot = FieldObject::new(profile, (0, 0), Some(kind.component), None);
        shot.position = position;
        shot.idle_slot = VOLLEY_SHOT_SLOT;
        shot.walk_slot = VOLLEY_SHOT_SLOT;
        Some(shot)
    }

    /// The player's combat bytes for the hit formula, as `FUN_0800E074` copies them into the object:
    /// `+0x1B0` = effective A (`+0x28`, STR), `+0x1B2` = effective B (`+0x29`, END), `+0x1B4` = effective C
    /// (`+0x2A`, POW, the defence; the emulator read `+0x1B4` as 26). The multipliers are at the new-game
    /// value `0x80` (`+0x1B8`, `+0x1B9`). Item bonuses are not applied here.
    fn player_combat_stats(&self) -> CombatStats {
        CombatStats {
            stat_0d: self.stats.strength,
            stat_0e: self.stats.endurance,
            stat_0f: self.stats.power,
            stat_10: PLAYER_MULTIPLIER,
            stat_11: PLAYER_MULTIPLIER,
        }
    }

    /// Moves the projectiles, then tests each flying one against the objects with an HP counter.
    fn step_projectiles(&mut self) {
        let (camera_x, camera_y) = self.camera.pixels();
        let view = HitBox {
            x0: camera_x,
            y0: camera_y,
            x1: camera_x + FRAME_WIDTH as i32,
            y1: camera_y + FRAME_HEIGHT as i32,
        };
        let collision = &self.collision;
        let attacker = self.attacker_stats();
        let mut projectiles = std::mem::take(&mut self.projectiles);
        let mut door_hits: Vec<(HitBox, HitDescriptor)> = Vec::new();
        projectiles.retain_mut(|projectile| {
            let step = projectile.step(
                |hit| rect_is_fully_set([hit.x0, hit.y0, hit.x1, hit.y1], collision),
                |hit| overlaps(hit, view),
            );
            match step {
                ProjectileStep::Flying => {
                    let hitbox = projectile.hitbox();
                    door_hits.push((hitbox, TECHNIQUE_BLAST_HIT));
                    if let Some(object) = self.objects.iter_mut().find(|object| {
                        object.is_present(&self.state, &self.gates)
                            && object.enemy.as_ref().is_some_and(|(enemy, _)| enemy.hp > 0)
                            && overlaps(hitbox, object.hit_box())
                    }) && let Some((enemy, target)) = object.enemy.as_mut()
                    {
                        let (_, result) = self.combat.strike_enemy(
                            &attacker,
                            0,
                            target,
                            TECHNIQUE_BLAST_HIT,
                            &mut self.rng,
                            enemy,
                        );
                        if result == HitResult::Defeated {
                            object.enemy = None;
                            object.defeated = true;
                        }
                        projectile.mark_hit();
                    }
                    true
                }
                ProjectileStep::Fading | ProjectileStep::Blocked => true,
                ProjectileStep::OutOfBounds | ProjectileStep::Expired => false,
            }
        });
        self.projectiles = projectiles;
        self.remove_defeated_objects();
        for (hit, descriptor) in door_hits {
            self.open_technique_doors(hit, descriptor);
        }
    }

    /// Opens the save menu when the player presses A inside an active save circle (factory `0x08007499`;
    /// its script, package 11, calls accessor 140 with 1, so point select is on). Walking in does not open it:
    /// the original stays on the field where the port's walk into the (1, 10) circle starts a cutscene
    /// (`docs/re/lockstep.md`, "Route lockstep, the stall", full-route table, map row at 23454). The A press
    /// rule is **inferred** from that and from the King Kai text ("Stand on it and press the A Button");
    /// it follows the A-press zones (`check_zones`).
    fn is_inside_save_circle(&self) -> bool {
        let x = self.position.x >> POSITION_SHIFT;
        let y = self.position.y >> POSITION_SHIFT;
        let cx = x + i32::from(HITBOX[0]) / 2;
        let cy = y + i32::from(HITBOX[1]) / 2;
        self.save_circles.iter().any(|circle| {
            (circle.group, circle.area_id) == (self.key.group, self.key.area_id)
                && (circle.contains(x, y) || circle.contains(cx, cy))
                && self.gates.passes(
                    transitions::Activation::from_word(circle.activation),
                    &self.state,
                )
        })
    }

    fn check_save_circle(&mut self, a_pressed: bool) {
        if !a_pressed || self.talk_target().is_some() {
            return;
        }
        let x = self.position.x >> POSITION_SHIFT;
        let y = self.position.y >> POSITION_SHIFT;
        if self.is_inside_save_circle() {
            self.pending_save = Some(SaveRequest {
                position: Position {
                    x: i16::try_from(x).unwrap_or(0),
                    y: i16::try_from(y).unwrap_or(0),
                },
                point_select: true,
            });
        }
    }

    /// Arms the package zone the player stands in. A zone that holds the player and whose gate
    /// passes starts its package once; it is armed again when the player leaves it or the zone's
    /// gate closes.
    /// Every bytecode activation address of the current area: objects, zones, talk boxes, save
    /// circles and the map triggers.
    fn script_addresses(&self) -> Vec<u32> {
        let mut words = Vec::new();
        words.extend(self.objects.iter().filter_map(|object| object.gate));
        words.extend(
            self.zones
                .zones(self.key.group, self.key.area_id)
                .iter()
                .map(|zone| zone.activation),
        );
        words.extend(
            self.talk
                .boxes(self.key.group, self.key.area_id)
                .iter()
                .map(|talk| transitions::Activation::from_word(talk.activation_word)),
        );
        words.extend(
            self.save_circles
                .iter()
                .filter(|circle| {
                    (circle.group, circle.area_id) == (self.key.group, self.key.area_id)
                })
                .map(|circle| transitions::Activation::from_word(circle.activation)),
        );
        words.extend(
            self.triggers
                .triggers_on(self.key.group, self.key.area_id, self.key.selector)
                .map(|trigger| trigger.activation),
        );
        words
            .into_iter()
            .filter_map(|activation| match activation {
                transitions::Activation::Script(address) => Some(address),
                _ => None,
            })
            .collect()
    }

    /// Re-evaluates the area's bytecode gates when the flags changed (or a new area needs one).
    fn refresh_gates(&mut self) {
        let addresses = self.script_addresses();
        self.gates
            .refresh(&self.sequences, &mut self.state, &self.bytecode, &addresses);
    }

    /// Runs a bytecode zone's program once, when the player enters it. A program that ends with no
    /// wait, call or presentation effect runs here, and its effects are applied as the field shows
    /// them (flags, warps, spawns, sound effects, songs). Any other program is left to the cutscene
    /// screen: `pending_zone_program` takes its bytes, and the field keeps its entry state, so the
    /// screen replays the program from the start (`docs/re/area-spawns.md`, section 7).
    fn run_zone_bytecode(&mut self, address: u32) {
        let Some(program) = self.bytecode.program(address) else {
            return;
        };
        let bytes = program.bytes().to_vec();
        self.run_program_bytes(&bytes);
    }

    /// Runs one program's bytes on the field (`run_zone_bytecode` and the technique doors' removal programs).
    /// An inline program applies its flags, warps, sounds and songs here; any other is handed to the cutscene
    /// screen (`pending_zone_program`).
    fn run_program_bytes(&mut self, bytes: &[u8]) {
        let run = bytecode::run_program(&self.sequences, self.state.clone(), bytes);
        if !run.is_inline() {
            // Cancel any A-button melee punch/swing that started on the same frame as an
            // interactable zone (World Map Circle pad, chest, chalkboard, NPC trigger).
            self.punch = None;
            self.sword = None;
            self.melee_frames = 0;
            self.pending_sfx.clear();
            self.pending_zone_program = Some(bytes.to_vec());
            return;
        }
        self.state = run.state;
        let mut warped = false;
        for event in run.events {
            match event {
                StoryEvent::Warp(warp) => {
                    warped |=
                        self.zone_warp(warp.group, warp.area, warp.selector, (warp.x, warp.y));
                }
                StoryEvent::Spawn(spawn) => {
                    warped |= self.zone_warp(spawn.group, spawn.area, 0, (spawn.x, spawn.y));
                }
                StoryEvent::Sfx(effect) => {
                    if let Ok(id) = usize::try_from(effect.id) {
                        self.pending_sfx.push(id);
                    }
                }
                StoryEvent::Song(song) => {
                    if let Ok(song) = usize::try_from(song) {
                        self.song = Some(song);
                    }
                }
                StoryEvent::ShowBgLayer { layer } if (0..4).contains(&layer) => {
                    self.bg_visible_mask |= 1u8 << layer;
                }
                StoryEvent::HideBgLayer { layer } if (0..4).contains(&layer) => {
                    self.bg_visible_mask &= !(1u8 << layer);
                }
                StoryEvent::ObjectCommand {
                    accessor: accessor @ (99 | 100),
                    object,
                    ..
                } => {
                    self.set_map_layer_visible(object, accessor == 100);
                }
                _ => {}
            }
        }
        if warped {
            // The player is in another area now: the next frame tests its zones afresh.
            self.in_zone = None;
        }
    }

    /// Whether the list 1 door `door` is in the current area.
    fn door_on_map(&self, door: &TechniqueDoor) -> bool {
        door.group == self.key.group && door.area_id == self.key.area_id
    }

    /// Whether door `index` stands: its activation passes and no hit has struck it open.
    fn door_present(&self, index: usize) -> bool {
        let Some(door) = self.technique_doors.get(index) else {
            return false;
        };
        let open = self.door_open.get(index).copied().unwrap_or(true);
        !open
            && door
                .activation()
                .and_then(|activation| activation.is_active(&self.state))
                == Some(true)
    }

    /// Makes the boxes of the present solid doors of this area solid (the object's footprint, `write_rect`).
    /// A door with `solid: false` leaves the walkable bitmap alone.
    fn solidify_technique_doors(&mut self) {
        for index in 0..self.technique_doors.len() {
            if !self.door_on_map(&self.technique_doors[index]) || !self.door_present(index) {
                continue;
            }
            let door = &self.technique_doors[index];
            if let (true, Some(rect)) = (door.solid, door.footprint) {
                write_rect(rect, &mut self.collision, false);
            }
        }
    }

    /// Applies a technique hit's box and descriptor to the doors of this area. A door the box strikes
    /// with a matching mask (`technique_doors::opens`) runs its removal program and its box becomes
    /// passable. A door with no decoded box is not struck.
    fn open_technique_doors(&mut self, hit: HitBox, descriptor: HitDescriptor) {
        for index in 0..self.technique_doors.len() {
            let struck = self.door_on_map(&self.technique_doors[index])
                && self.door_present(index)
                && self.technique_doors[index].struck_by(hit, descriptor);
            if !struck {
                continue;
            }
            let door = self.technique_doors[index].clone();
            if let Some(bytes) = door.program_bytes() {
                self.run_program_bytes(&bytes);
            }
            if let (true, Some(rect)) = (door.solid, door.footprint) {
                write_rect(rect, &mut self.collision, true);
            }
            if door.handler_kind == "package" {
                self.pending_door_package =
                    door.type_word4.and_then(|word| u16::try_from(word).ok());
            }
            self.door_open[index] = true;
            self.shake_frames = 10;
            self.on_accessor_139_refresh();
        }
    }

    /// Moves the field to a script's target. Returns whether the map changed. A failed warp is
    /// reported and leaves the map as it is.
    fn zone_warp(&mut self, group: i32, area: i32, selector: i32, pixels: (i32, i32)) -> bool {
        let target = (
            u8::try_from(group),
            u8::try_from(area),
            u8::try_from(selector),
        );
        let (Ok(group), Ok(area), Ok(selector)) = target else {
            eprintln!("zone: warp target ({group}, {area}, {selector}) is not a map");
            return false;
        };
        match self.script_warp(group, area, selector, pixels) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("zone: warp to ({group}, {area}, {selector}): {error}");
                false
            }
        }
    }

    /// Tests the zones of the current area. A package zone (list E `0x0800742D`) runs when the
    /// player enters its box (**confirmed** in the emulator on (1, 5) zone 0). A bytecode zone (list
    /// E `0x08007387`) runs when the player presses A inside its box, and only when no talk trigger
    /// is in front of the player (**confirmed** in the emulator on (1, 5) zone 1: A inside the box
    /// runs the program, which calls package 511). The original's test is the halfword at
    /// `0x03003304` (the A press edge), read by the walker's sub-object slot 2 (`0x080076F4`).
    fn check_zones(&mut self, a_pressed: bool) {
        if self.zone_fade > 0 {
            self.zone_fade -= 1;
            return;
        }
        // Never re-trigger area intro/package zones while a boss fight is actively running.
        if self.opponent_bar.is_some() {
            return;
        }
        let x = self.position.x >> POSITION_SHIFT;
        let y = self.position.y >> POSITION_SHIFT;
        let zones = self.zones.zones(self.key.group, self.key.area_id);
        // Script-activated zones (`accessor 138`, e.g. `(1, 17)` Cotton Gi activating zone 4)
        // fire immediately without disturbing `self.in_zone` (so the zone already underfoot does
        // not re-arm on the next frame).
        if let Some(index) = zones.iter().enumerate().find_map(|(index, zone)| {
            (!self.unlinked_zones.contains(&index)
                && self.activated_zones.contains(&index)
                && zone.package_id(&self.zone_packages).is_some()
                && zone.contains(x, y))
            .then_some(index)
        }) {
            self.pending_zone = zones[index].package_id(&self.zone_packages);
            self.activated_zones.remove(&index);
            if zones[index].handler_mode == transitions::TriggerHandlerMode::OneShot {
                self.unlinked_zones.insert(index);
            }
            return;
        }
        let inside = zones.iter().enumerate().find_map(|(index, zone)| {
            if self.unlinked_zones.contains(&index)
                || zone.handler_mode == transitions::TriggerHandlerMode::Interact
            {
                return None;
            }
            (zone.package_id(&self.zone_packages).is_some()
                && zone.contains(x, y)
                && zone.passes(&self.state, &self.gates))
                .then_some(index)
        });
        if inside != self.in_zone {
            self.in_zone = inside;
            if let Some(index) = inside {
                self.pending_zone = zones[index].package_id(&self.zone_packages);
                if zones[index].handler_mode == transitions::TriggerHandlerMode::OneShot {
                    self.unlinked_zones.insert(index);
                    // Reset `in_zone` so nested zones (e.g. `(1, 17)` zone 2 inside zone 0)
                    // can trigger cleanly once the outer OneShot unlinks itself.
                    self.in_zone = None;
                }
            }
        }
        if !a_pressed || self.talk_target().is_some() {
            return;
        }
        // A-button interact package zones (chests, chalkboards like Sprint Records `(3,11,3)`,
        // exhibits, Z-Mart shop counters) only fire on explicit A press (`BUG-0037`).
        if let Some(index) = zones.iter().enumerate().rev().find_map(|(index, zone)| {
            if self.unlinked_zones.contains(&index)
                || zone.handler_mode != transitions::TriggerHandlerMode::Interact
            {
                return None;
            }
            (zone.package_id(&self.zone_packages).is_some()
                && zone.contains(x, y)
                && zone.passes(&self.state, &self.gates))
                .then_some(index)
        }) {
            self.pending_zone = zones[index].package_id(&self.zone_packages);
            return;
        }
        // The list walker tests the objects from the last to the first, and the first that passes runs.
        let program = zones.iter().enumerate().rev().find_map(|(_index, zone)| {
            let address = zone.bytecode_address()?;
            (zone.contains(x, y)
                && zone.passes(&self.state, &self.gates)
                && self.bytecode.program(address).is_some())
            .then_some(address)
        });
        if let Some(address) = program {
            self.run_zone_bytecode(address);
        }
    }

    /// The sequence package of the talk trigger in front of the player, if any.
    fn talk_target(&self) -> Option<u16> {
        let pixels = (
            self.position.x >> POSITION_SHIFT,
            self.position.y >> POSITION_SHIFT,
        );
        let front = interaction::front_point(pixels, u8::try_from(self.direction).ok()?)?;
        let active: Vec<TalkBox> = self
            .talk
            .boxes(self.key.group, self.key.area_id)
            .iter()
            .filter(|talk| {
                // A new game has every flag clear; bytecode activations are not evaluated.
                let word = transitions::Activation::from_word(talk.activation_word);
                self.gates.passes(word, &self.state)
            })
            .cloned()
            .collect();
        interaction::find_talk_target(front, &active).map(|target| target.package)
    }

    /// The exit the player is taking this frame, if any. Runs the reverse-order half-open
    /// `TriggerWalkState` (`FUN_080126D4`) gated by `self.stats.hp > 0` and `trigger_walk.enabled`.
    fn exit_taken(&mut self, input: &GameInput) -> Option<(MapKey, transitions::Transition)> {
        let player = PlayerSample {
            x: self.position.x >> POSITION_SHIFT,
            y: self.position.y >> POSITION_SHIFT,
            cell_attribute: input.gba_current_bits(),
        };
        let triggers: Vec<transitions::Trigger> = self
            .triggers
            .triggers_on(self.key.group, self.key.area_id, self.key.selector)
            .cloned()
            .collect();
        let transition =
            self.trigger_walk
                .walk_reverse(&triggers, player, self.stats.hp > 0, |activation| {
                    self.gates.passes(activation, &self.state)
                })?;
        let key = resolve_selector(
            &self.bundle,
            MapKey {
                group: transition.map.group,
                area_id: transition.map.area_id,
                selector: transition.map.selector,
            },
        );
        Some((key, transition))
    }

    /// Direct CLI QA warp to any map and world pixel coordinate (for headed E2E visual QA).
    pub(crate) fn qa_warp(
        &mut self,
        group: u8,
        area_id: u8,
        selector: u8,
        pixels: (i32, i32),
    ) -> Result<(), String> {
        let key = MapKey {
            group,
            area_id,
            selector,
        };
        self.warp(key, pixels, false).map_err(|e| e.to_string())
    }

    /// Starts a 60-frame script supply-pickup celebration (`SupplyPickupEffect`, `FUN_0802BC70`).
    pub fn start_supply_pickup(&mut self, supply_id: i32) {
        self.supply_pickup = Some(SupplyPickupEffect::new(supply_id));
    }


    /// Removes transient cutscene-spawned actor copies (`slot.is_some()` or `script_spawned`
    /// non-enemy copies) that duplicate any active placed object on the current map (e.g. King Kai,
    /// Bubbles, Gregory on Snake Way, or `(1, 12)` fighters whose `FlagSet(7)` enemy activates).
    pub(crate) fn clear_duplicate_cutscene_actors(&mut self) {
        if self.key == FIELD_ENTRY_MAP {
            self.bg_visible_mask = 0b1111;
        }
        let placed_profiles: std::collections::BTreeSet<usize> = self
            .objects
            .iter()
            .filter(|o| {
                o.placed
                    && o.slot.is_none()
                    && !o.script_spawned
                    && o.is_present(&self.state, &self.gates)
            })
            .map(|o| o.profile)
            .collect();
        self.objects.retain(|o| {
            // Never delete a live scripted boss/enemy when clearing duplicate cutscene NPCs.
            if o.enemy.is_some() {
                return true;
            }
            !((o.slot.is_some() || o.script_spawned) && placed_profiles.contains(&o.profile))
        });
    }

    /// Returns `(total_active_objects, active_enemies, duplicate_coordinate_count)` for debug/parity HUD.
    pub fn debug_object_counts(&self) -> (usize, usize, usize) {
        let mut total = 0usize;
        let mut enemies = 0usize;
        let mut seen = std::collections::BTreeSet::new();
        let mut dups = 0usize;
        for o in &self.objects {
            if !o.is_present(&self.state, &self.gates) || !o.visible {
                continue;
            }
            total += 1;
            if o.enemy.is_some() {
                enemies += 1;
            }
            let (x, y) = o.pixels();
            if !seen.insert((o.profile, x / 8, y / 8)) {
                dups += 1;
            }
        }
        (total, enemies, dups)
    }

    /// Returns active visible enemies as `(profile, slot, placement, pixels, hp, counter_max)`.
    pub(crate) fn active_enemies_telemetry(
        &self,
    ) -> Vec<(usize, Option<i32>, i32, (i32, i32), u32, u32)> {
        self.objects
            .iter()
            .filter_map(|o| {
                if !o.is_present(&self.state, &self.gates) || !o.visible || !o.placed {
                    return None;
                }
                let (enemy, _) = o.enemy.as_ref()?;
                Some((
                    o.profile,
                    o.slot,
                    o.placement,
                    o.pixels(),
                    enemy.hp,
                    enemy.counter_max,
                ))
            })
            .collect()
    }

    /// Sets active visible enemy HP counters for deterministic QA phase transitions.
    pub(crate) fn set_active_enemy_hp(&mut self, hp: u32) -> usize {
        let mut updated = 0usize;
        for o in &mut self.objects {
            if !o.is_present(&self.state, &self.gates) || !o.visible || !o.placed {
                continue;
            }
            if let Some((enemy, _)) = o.enemy.as_mut() {
                enemy.hp = hp;
                updated += 1;
            }
        }
        updated
    }

    /// Triggers a story-scripted player transformation (`Some(kind)`) or revert (`None`) from
    /// cutscene bytecode (`accessor 60`, e.g. PKG 125 Super Saiyan, PKG 128 revert, PKG 131
    /// Great Saiyaman).
    pub(crate) fn trigger_scripted_transform(&mut self, target: Option<TransformKind>) {
        let started = match target {
            Some(kind) => self.transformation.begin_scripted_transform(kind),
            None => self.transformation.begin_scripted_revert(),
        };
        if started {
            self.pending_sfx.push(TRANSFORM_SFX);
        }
    }

    /// Advances the active Super Saiyan / SSJ3 / Great Saiyaman / Fusion transformation animation
    /// by one 60 Hz frame, triggering the peak-flash SFX and camera shake.
    pub(crate) fn step_transformation_animation(&mut self) {
        if let TransformAnimStep::PeakFlashEntered(_) = self.transformation.step_animation() {
            self.pending_sfx.push(TRANSFORM_SFX);
            self.shake_frames = self.shake_frames.max(BONK_SHAKE_FRAMES);
        }
    }

    /// Whether a transformation or revert animation is currently in progress.
    pub(crate) fn transformation_busy(&self) -> bool {
        self.transformation.is_animating()
    }

    /// Advances melee/shake/defeat-burst timers during cutscenes so a killing blow doesn't freeze
    /// mid-punch with a stuck defeat burst crosshair on screen (`BUG-0025`).
    pub(crate) fn tick_cutscene_transient_fx(&mut self) {
        if self.melee_frames > 0 {
            self.melee_frames -= 1;
        }
        if self.shake_frames > 0 {
            self.shake_frames -= 1;
        }
        self.defeat_bursts.retain_mut(|b| {
            b.frames_left = b.frames_left.saturating_sub(1);
            b.frames_left > 0
        });
    }

    /// Returns current dynamic map-layer visibility flags for debug/parity telemetry.
    pub fn debug_map_layers(&self) -> &[bool] {
        &self.map_layer_visible
    }

    /// Returns live pixel positions of dynamic map-layer objects (`object_id = 0..N`) so moving
    /// map layers like Flying Nimbus in `(2, 8, 1)` animate in lockstep with `ObjectCommand`.
    fn map_layer_positions(&self) -> Vec<Option<(i32, i32)>> {
        let mut positions = vec![None; self.map_layer_visible.len()];
        for object in &self.objects {
            if let Some(id) = object.object_id
                && let Ok(idx) = usize::try_from(id)
                && let Some(slot) = positions.get_mut(idx)
            {
                *slot = Some(object.pixels());
            }
        }
        positions
    }

    /// Rich structured diagnostics for the in-game `F2` bug reporter (leader, cutscene state,
    /// visible objects, camera/map bounds, player timers, and build info).
    pub fn debug_rich_telemetry(&self) -> serde_json::Value {
        let (cx, cy) = self.camera.pixels();
        let (map_w, map_h) = self
            .bundle
            .map(self.key.group, self.key.area_id, self.key.selector)
            .map(|m| {
                (
                    i32::from(m.descriptor.dimensions_raw[0])
                        + i32::try_from(FRAME_WIDTH).unwrap_or(240),
                    i32::from(m.descriptor.dimensions_raw[1])
                        + i32::try_from(FRAME_HEIGHT).unwrap_or(160),
                )
            })
            .unwrap_or((240, 160));
        let visible_objects: Vec<serde_json::Value> = self
            .objects
            .iter()
            .filter(|o| o.is_present(&self.state, &self.gates) && (o.visible || o.object_id.is_some()))
            .take(24)
            .map(|o| {
                let (ox, oy) = o.pixels();
                serde_json::json!({
                    "placement": o.placement,
                    "profile": o.profile,
                    "slot": o.slot,
                    "object_id": o.object_id,
                    "pos": [ox, oy],
                    "is_enemy": o.enemy.is_some(),
                    "hp": o.enemy.as_ref().map(|(e, _)| e.hp),
                    "hurt_frames": o.hurt_frames,
                })
            })
            .collect();
        serde_json::json!({
            "leader": {
                "index": self.state.leader(),
                "character_id": self.state.leader_character(),
                "name": self.leader_character_name(),
                "sprite_profile": self.player_profile(),
                "portrait_id": self.leader_portrait_id(),
                "transform_phase": format!("{:?}", self.transformation.phase()),
                "active_form": self.transformation.active_form().map(|f| format!("{f:?}")),
            },
            "active_cutscene": {
                "script_busy": self.script_busy(),
                "pending_talk": self.pending_talk,
                "pending_zone": self.pending_zone,
                "opponent_bar": self.opponent_bar.as_ref().map(|b| b.placement),
            },
            "visible_objects": visible_objects,
            "camera_and_bounds": {
                "camera": [cx, cy],
                "map_size": [map_w, map_h],
            },
            "player_timers": {
                "invuln_frames": self.invuln_frames,
                "bonk_frames": self.bonk_frames,
                "melee_frames": self.melee_frames,
                "defeat_active": self.defeat.is_some(),
                "entry_fade": self.entry_fade.is_some(),
                "supply_pickup_id": self.supply_pickup.as_ref().map(SupplyPickupEffect::supply_id),
            },
            "build": {
                "version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
            },
        })
    }

    /// Returns the active player animation `(slot, frame_index)` that `compose_viewport` renders.
    pub fn debug_player_pose(&self) -> (usize, usize) {
        self.current_player_pose()
    }

    fn current_player_pose(&self) -> (usize, usize) {
        match &self.defeat {
            Some(sequence) => (
                DEFEAT_SLOT,
                usize::from(((256u16.saturating_sub(sequence.brightness())) / 80).min(2)),
            ),
            None if self.supply_pickup.is_some() => (PICKUP_CELEBRATE_SLOT, 0),
            None if self.invuln_frames >= 28 => (BONK_SLOT, 0),
            None if matches!(self.transformation.phase(), TransformPhase::Charging { .. }) => {
                let TransformPhase::Charging { frame, .. } = self.transformation.phase() else {
                    unreachable!()
                };
                // Play all 11 ROM slot-10 keyframes (Base->SSJ on base profile, SSJ->SSJ3 on SSJ profile)
                // cleanly across the 24-frame buildup right into the peak flash.
                let idx = (usize::from(frame) * 11
                    / usize::from(buus_formats::techniques::TRANSFORM_CHARGE_FRAMES))
                .min(10);
                (TRANSFORM_SLOT, idx)
            }
            None if matches!(
                self.transformation.phase(),
                TransformPhase::PeakFlash { .. } | TransformPhase::Settle { .. }
            ) =>
            {
                // Target profile (SSJ or SSJ3) is now active; hold heroic power stance while flash settles.
                (KI_CAST_SLOT, 0)
            }
            None if matches!(self.transformation.phase(), TransformPhase::Reverting { .. }) => {
                let TransformPhase::Reverting { frame, .. } = self.transformation.phase() else {
                    unreachable!()
                };
                (REVERT_SLOT, usize::from(frame / 4).min(3))
            }
            None if self.bonk_frames > 0 => (
                BONK_SLOT,
                usize::from((RUN_BONK_FRAMES - self.bonk_frames) / 6).min(2),
            ),
            None if self.transmission.is_some() => (INSTANT_TRANSMISSION_SLOT, 0),
            None if let Some(windup) = self.windup.as_ref() => (
                KI_CAST_SLOT,
                if windup.frame() < 16 { 0 } else { 1 },
            ),
            None if let Some(beam) = self.beam.as_ref() => {
                if beam.phase() == buus_formats::ki_beam::KiBeamPhase::Charging {
                    (KAMEHAMEHA_CHARGE_SLOT, 0)
                } else {
                    (KI_CAST_SLOT, 1)
                }
            }
            None if self.flame.is_some()
                || self.final_charge.is_some()
                || self.final_ball.is_some() =>
            {
                (KI_CAST_SLOT, 1)
            }
            None if self.punch.is_some() || self.sword.is_some() => (
                4,
                usize::try_from((self.anim_tick / 3) % 4).unwrap_or(0),
            ),
            None if self.melee_frames > 0 => (
                4 + usize::from(self.melee_combo),
                usize::from((MELEE_FRAMES - self.melee_frames) / 3).min(3),
            ),
            None if self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
                && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID =>
            {
                let frame = usize::try_from((self.anim_tick / 8) % 2).unwrap_or(0);
                if !self.walking {
                    (FLY_HOVER_SLOT, frame)
                } else if self.direction == DOWN {
                    (FLY_DOWN_SLOT, frame)
                } else {
                    (FLY_PRONE_SLOT, frame)
                }
            }
            None if self.running && self.walking => (RUN_SLOT, WALK_CYCLE[self.walk_index]),
            None if self.walking => (WALK_SLOT, WALK_CYCLE[self.walk_index]),
            None => (IDLE_SLOT, 0),
        }
    }

    /// Active script supply-pickup celebration, if any.
    pub fn supply_pickup(&self) -> Option<&SupplyPickupEffect> {
        self.supply_pickup.as_ref()
    }

    /// Records an accessor 139 area refresh on the trigger-list walker (`FUN_08002702`).
    pub(crate) fn on_accessor_139_refresh(&mut self) {
        self.trigger_walk.on_accessor_139_refresh();
        self.unlinked_zones.clear();
        self.activated_zones.clear();
        self.map_layer_visible = initial_map_layer_visibility(&self.bundle, self.key);
        self.run_area_script(self.key, false);
    }

    /// The leader's currently selected Ki technique ID (`0..=23`), or `0` if none.
    pub fn active_technique_id(&self) -> u8 {
        let Some(record) = self.state.leader_record() else {
            return 0;
        };
        record
            .techniques()
            .get(usize::from(record.technique_cursor()))
            .copied()
            .unwrap_or(0)
    }

    /// Current runtime state of the reverse-order trigger walker (`FUN_080126D4`).
    pub fn trigger_walk_state(&self) -> &TriggerWalkState {
        &self.trigger_walk
    }

    /// Moves the player one tick of the fade walk, if an exit fade or an entry walk is running. The walk
    /// ignores the walls: the original's table walk writes the position directly.
    fn step_fade_walk(&mut self) {
        if self.pending_exit.is_some() {
            self.fade_walk_tick();
        } else if let Some(mut entry) = self.entry_fade {
            if entry.lock > 0 {
                entry.lock -= 1;
            } else if entry.walk > 0 {
                entry.walk -= 1;
                self.fade_walk_tick();
            }
            self.entry_fade = (entry.lock > 0 || entry.walk > 0).then_some(entry);
        }
    }

    fn fade_walk_tick(&mut self) {
        let (dx, dy) = match self.direction {
            DOWN => (0, FADE_WALK_STEP),
            UP => (0, -FADE_WALK_STEP),
            LEFT => (-FADE_WALK_STEP, 0),
            _ => (FADE_WALK_STEP, 0),
        };
        // GBA transition fade-walk advances unconditionally across map-edge thresholds (e.g.
        // Orange Star High School `(3, 10, 1)` spawns at `(194, 240)` on the bottom edge and must
        // walk up onto walkable tiles; BUG-0030) while animating the walk cycle (BUG-0019).
        self.position.x += dx;
        self.position.y += dy;
        self.walking = true;
        self.walk_ticks += 1;
        if self.walk_ticks >= WALK_CYCLE_TICKS {
            self.walk_ticks = 0;
            self.walk_index = (self.walk_index + 1) % WALK_CYCLE.len();
        }
        self.camera.follow(self.position.x, self.position.y);
    }

    /// Runs a pending exit's fade, or starts one when an exit fires this tick. The map changes on the
    /// tick the fade ends, and the new map's entry fade starts then.
    fn advance_exit(&mut self, input: &GameInput) {
        if let Some(pending) = self.pending_exit.as_mut() {
            pending.ticks = pending.ticks.saturating_sub(1);
            if pending.ticks > 0 {
                return;
            }
            let Some(exit) = self.pending_exit.take() else {
                return;
            };
            if let Err(error) = self.warp(exit.key, exit.pixels, true) {
                eprintln!("field: cannot enter {:?}: {error}", exit.key);
            } else {
                self.entry_fade = Some(EntryFade {
                    lock: ENTRY_LOCK_TICKS,
                    walk: FADE_WALK_TICKS,
                });
            }
        } else if let Some((key, transition)) = self.exit_taken(input) {
            let walk = transitions::DoorwayWalkIn::with_default_lock(transition);
            self.direction = usize::from(walk.exit_facing()).min(RIGHT);
            self.running = false;
            self.pending_exit = Some(PendingExit {
                key,
                pixels: transition.position,
                ticks: EXIT_FADE_TICKS,
            });
        }
    }

    pub(crate) fn step(&mut self, input: &GameInput) {
        self.refresh_gates();
        if self.regen.tick() {
            self.combat
                .regen_tick(std::slice::from_mut(&mut self.stats), 0);
        }
        // Advance active Super Saiyan / SSJ3 / Great Saiyaman / Fusion transformation animation.
        self.step_transformation_animation();
        // Smooth Super Saiyan / SSJ3 Ki drain & Fusion Dance countdown (auto-reverts at 0 Ki).
        if self.transformation.is_transformed()
            && !self.transformation.is_animating()
            && self.frame_count.is_multiple_of(20)
        {
            let mut ki_u32 = u32::from(self.stats.ki);
            if matches!(
                self.transformation.tick(&mut ki_u32),
                TransformEvent::Reverted(_)
            ) {
                self.pending_sfx.push(TRANSFORM_SFX);
            }
            self.stats.ki = ki_u32.min(u32::from(self.stats.max_ki)) as u16;
        }
        self.player_state.tick();
        if self.defeat.is_none()
            && self.pending_exit.is_none()
            && self.entry_fade.is_none()
        {
            if input.just_pressed(GameButton::Select) {
                self.scouter_active = !self.scouter_active;
                self.pending_sfx.push(44);
            }
            if self.scouter_active && !self.walking && input.just_pressed(GameButton::R) {
                self.scouter_target_idx = self.scouter_target_idx.wrapping_add(1);
                self.pending_sfx.push(44);
            }
        }
        let still = GameInput::default();
        let input = if self.defeat.is_some()
            || self.pending_exit.is_some()
            || self.entry_fade.is_some()
            || self.transformation.is_animating()
        {
            &still
        } else if let Some(pickup) = self.supply_pickup.as_mut() {
            if !pickup.step() {
                self.supply_pickup = None;
            }
            &still
        } else if let Some(windup) = self.windup.as_mut() {
            let frame = windup.step();
            if frame.effect {
                self.launch_projectile();
            }
            if frame.finished {
                self.windup = None;
            }
            &still
        } else if self.beam.is_some() {
            self.step_beam(input);
            &still
        } else if self.flame.is_some() {
            self.step_flame(input);
            &still
        } else if self.sword.is_some() {
            self.step_sword(input);
            &still
        } else if self.transmission.is_some() {
            self.step_transmission(input);
            &still
        } else if self.landing.is_some() {
            self.step_landing();
            &still
        } else if self.punch.is_some() {
            self.step_punch(input);
            &still
        } else if self.final_charge.is_some() || self.final_ball.is_some() {
            self.step_final_flash(input);
            &still
        } else if let Some(mut attack) = self.special_attack.take() {
            let mut ki_u32 = u32::from(self.stats.ki);
            let step = attack.step(input.held(FieldButtons::TECHNIQUE), &mut ki_u32);
            self.stats.ki = ki_u32.min(u32::from(self.stats.max_ki)) as u16;
            match step {
                AttackStep::InProgress => {
                    self.special_attack = Some(attack);
                }
                AttackStep::Launched { power_units } => {
                    self.pending_sfx.push(45);
                    for _ in 0..power_units.clamp(1, 3) {
                        self.launch_projectile();
                    }
                    self.special_attack = Some(attack);
                }
                AttackStep::Finished => {}
            }
            &still
        } else if self.player_state.state() == FieldState::Talk {
            &still
        } else {
            let on_world_map = self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
                && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID;
            if !on_world_map {
                match FieldButtons::press_action(input, FieldButtons::TECHNIQUE) {
                    Some(FieldAction::Technique) => match self.start_selected_technique() {
                        Some(Started::Windup(windup)) => {
                            self.player_state.begin_windup();
                            self.windup = Some(windup);
                        }
                        Some(Started::Beam(beam)) => {
                            self.player_state.begin_windup();
                            self.beam = Some(beam);
                        }
                        Some(Started::Flame(flame)) => {
                            self.player_state.begin_windup();
                            self.flame = Some(flame);
                        }
                        Some(Started::Sword(sword)) => {
                            self.sword = Some(sword);
                        }
                        Some(Started::Transmission(aim)) => {
                            self.transmission = Some(aim);
                        }
                        Some(Started::Punch(punch)) => {
                            self.player_state.begin_windup();
                            self.punch = Some(punch);
                        }
                        Some(Started::FinalFlash(charge)) => {
                            self.player_state.begin_windup();
                            self.final_charge = Some(charge);
                        }
                        Some(Started::Transform(kind)) => {
                            let ki_u32 = u32::from(self.stats.ki);
                            if self.transformation.begin_toggle(kind, ki_u32).is_ok() {
                                self.pending_sfx.push(TRANSFORM_SFX);
                            }
                        }
                        Some(Started::SpecialAttack(attack)) => {
                            self.player_state.begin_windup();
                            self.special_attack = Some(attack);
                        }
                        None => {}
                    },
                    Some(FieldAction::Talk | FieldAction::CycleTechnique | FieldAction::HoldDrain)
                    | None => {}
                }
                if FieldButtons::press_action(input, FieldButtons::TALK).is_some() {
                    self.pending_talk = self.talk_target();
                    if self.pending_talk.is_some() {
                        self.player_state.begin_talk();
                    } else if self.stats.hp != 0 && !self.is_inside_save_circle() {
                        // The original draws the pose's sound variant here (`FUN_0803FACC(2)`), so the draw is
                        // taken to keep the random sequence in step.
                        self.rng.next_range(2);
                        self.player_state.begin_pose();
                        self.melee_frames = MELEE_FRAMES;
                        self.melee_combo = (self.melee_combo + 1) % 3;
                        self.perform_basic_melee_strike();
                    }
                }
                if FieldButtons::press_action(input, FieldButtons::CYCLE).is_some() {
                    self.cycle_technique();
                }
            }
            // Stationary R-button Super Saiyan transform/revert shortcut (Android Flare orb + macOS R):
            if input.just_pressed(GameButton::R)
                && !input.held(FieldButtons::TECHNIQUE)
                && held_direction(input, self.direction).is_none()
                && self
                    .area_music
                    .techniques_enabled(self.key.group, self.key.area_id)
            {
                let has_ssj_unlocked = self.state.leader_record().is_some_and(|record| {
                    record.techniques().iter().any(|&tech_id| {
                        matches!(
                            self.techniques.get(tech_id).map(|entry| entry.controller()),
                            Some(Controller::Transform(TransformKind::SuperSaiyan))
                        )
                    })
                });
                let target_kind = match self.transformation.active_form() {
                    Some(TransformKind::SuperSaiyan3) => Some(TransformKind::SuperSaiyan3),
                    Some(TransformKind::SuperSaiyan) => Some(TransformKind::SuperSaiyan),
                    None if has_ssj_unlocked => Some(TransformKind::SuperSaiyan),
                    _ => None,
                };
                if let Some(kind) = target_kind {
                    let ki_u32 = u32::from(self.stats.ki);
                    if self.transformation.begin_toggle(kind, ki_u32).is_ok() {
                        self.pending_sfx.push(TRANSFORM_SFX);
                    }
                }
            }
            input
        };
        let direction = held_direction(input, self.direction);
        let was_walking = self.walking;
        if was_walking && direction.is_none() {
            self.last_release_dir = Some(self.direction);
            self.last_release_frame = self.frame_count;
        }
        let tapped_dir = [
            (GameButton::Down, DOWN),
            (GameButton::Up, UP),
            (GameButton::Left, LEFT),
            (GameButton::Right, RIGHT),
        ]
        .into_iter()
        .find_map(|(btn, dir)| input.just_pressed(btn).then_some(dir));
        if let Some(dir) = tapped_dir {
            if !was_walking
                && self.last_release_dir == Some(dir)
                && self.frame_count.saturating_sub(self.last_release_frame) <= DOUBLE_TAP_WINDOW
            {
                self.running = true;
                self.last_release_dir = None;
            }
            self.last_tap_dir = Some(dir);
            self.last_tap_frame = self.frame_count;
        }
        self.walking = direction.is_some();
        if self.walking && input.held(GameButton::R) {
            self.running = true;
        } else if !self.walking {
            self.running = false;
        }
        self.player_state.set_walking(self.walking);
        let cycle_ticks = if self.running {
            (WALK_CYCLE_TICKS / 2).max(1)
        } else {
            WALK_CYCLE_TICKS
        };
        if let Some(direction) = direction {
            if !was_walking || direction != self.direction {
                self.walk_index = 0;
                self.walk_ticks = 0;
            } else {
                self.walk_ticks += 1;
                if self.walk_ticks >= cycle_ticks {
                    self.walk_ticks = 0;
                    self.walk_index = (self.walk_index + 1) % WALK_CYCLE.len();
                }
            }
            self.direction = direction;
        }
        if self.melee_frames > 0 {
            self.melee_frames -= 1;
        }
        if self.shake_frames > 0 {
            self.shake_frames -= 1;
        }
        self.defeat_bursts.retain_mut(|b| {
            b.frames_left = b.frames_left.saturating_sub(1);
            b.frames_left > 0
        });
        let (pl_x, pl_y) = self.player_pixels();
        let mut picked_zenie = 0u32;
        let mut picked_hp = 0u16;
        let mut picked_ki = 0u16;
        let mut picked_any = false;
        self.ground_drops.retain_mut(|drop| {
            drop.age = drop.age.saturating_add(1);
            if drop.age > 600 {
                return false;
            }
            if (drop.x - pl_x).abs() <= 14 && (drop.y - pl_y).abs() <= 14 {
                picked_any = true;
                match drop.kind {
                    DropKind::Zenie => picked_zenie = picked_zenie.saturating_add(25),
                    DropKind::HpOrb => picked_hp = picked_hp.saturating_add(20),
                    DropKind::KiOrb => picked_ki = picked_ki.saturating_add(20),
                    DropKind::Capsule => {
                        let _ = self.state.add_supplies(22, 1);
                    }
                    DropKind::Food(id) | DropKind::Drink(id) => {
                        let _ = self.state.add_supplies(id, 1);
                    }
                    DropKind::Clothes(item_id) => {
                        let _ = self.state.give_item(u32::from(item_id));
                    }
                    DropKind::DragonBall(id) | DropKind::ZArtifact(id) => {
                        let _ = self.state.add_supplies(id, 1);
                    }
                }
                false
            } else {
                true
            }
        });
        if picked_any {
            if picked_zenie > 0 {
                let next = self.state.zenie().saturating_add(picked_zenie);
                self.state.set_zenie(next);
            }
            if picked_hp > 0 {
                self.stats.hp = self.stats.hp.saturating_add(picked_hp).min(self.stats.max_hp);
            }
            if picked_ki > 0 {
                self.stats.ki = self.stats.ki.saturating_add(picked_ki).min(self.stats.max_ki);
            }
            self.pending_sfx.push(DROP_COLLECT_SFX);
        }
        if self.bonk_frames > 0 {
            self.bonk_frames -= 1;
            self.running = false;
            self.walking = false;
            self.player_state.set_walking(false);
        } else if self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
            && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID
        {
            // World Map (0, 50, 1) free flight: glide smoothly across all 3584x2560 Earth
            // terrain (3 px/frame normal, 5 px/frame boosted with R/Shift) without ground-wall
            // blocking (`BUG-0039`), updating facing direction so the fighter turns into flight.
            let boost = input.held(GameButton::R);
            let speed: i32 = if boost { 5 } else { 3 } << POSITION_SHIFT;
            let mut dx = 0i32;
            let mut dy = 0i32;
            if input.held(GameButton::Left) {
                dx -= speed;
            }
            if input.held(GameButton::Right) {
                dx += speed;
            }
            if input.held(GameButton::Up) {
                dy -= speed;
            }
            if input.held(GameButton::Down) {
                dy += speed;
            }
            if dx < 0 {
                self.direction = LEFT;
            } else if dx > 0 {
                self.direction = RIGHT;
            } else if dy < 0 {
                self.direction = UP;
            } else if dy > 0 {
                self.direction = DOWN;
            }
            let min_x = 16 << POSITION_SHIFT;
            let max_x = 3568 << POSITION_SHIFT;
            let min_y = 16 << POSITION_SHIFT;
            let max_y = 2544 << POSITION_SHIFT;
            self.position.x = (self.position.x + dx).clamp(min_x, max_x);
            self.position.y = (self.position.y + dy).clamp(min_y, max_y);
            self.walking = dx != 0 || dy != 0;
            self.running = boost && self.walking;
        } else {
            let was_running = self.running;
            let was_controller_active = self.controller_active;
            let prev_pos = (self.position.x, self.position.y);
            let move_step = if self.running { RUN_STEP } else { WALK_STEP };
            self.animation = update_field_movement(
                &mut self.controller_active,
                &mut self.position,
                self.animation,
                input,
                move_step,
                HITBOX,
                &self.collision,
            );
            // Sprint wall-bonk: if running into a solid wall halted movement (ignoring the
            // initial 1-frame controller_active ramp frame), stop running, recoil slightly
            // opposite facing, and play the bonk stun + impact SFX.
            if was_running
                && was_controller_active
                && self.walking
                && (self.position.x, self.position.y) == prev_pos
            {
                self.running = false;
                self.walking = false;
                self.bonk_frames = RUN_BONK_FRAMES;
                self.shake_frames = BONK_SHAKE_FRAMES;
                self.pending_sfx.push(RUN_BONK_SFX);
                let (rx, ry) = match self.direction {
                    DOWN => (0, -2),
                    UP => (0, 2),
                    LEFT => (2, 0),
                    _ => (-2, 0),
                };
                let recoil_x = self.position.x + (rx << POSITION_SHIFT);
                let recoil_y = self.position.y + (ry << POSITION_SHIFT);
                let px = recoil_x >> POSITION_SHIFT;
                let py = recoil_y >> POSITION_SHIFT;
                if buus_formats::collision_bitmap::rect_is_fully_set(
                    [px, py, px + i32::from(HITBOX[0]), py + i32::from(HITBOX[1])],
                    &self.collision,
                ) {
                    self.position.x = recoil_x;
                    self.position.y = recoil_y;
                }
            }
        }
        self.step_fade_walk();
        self.apply_knockback();
        self.camera.follow(self.position.x, self.position.y);
        self.frame_count = self.frame_count.wrapping_add(1);
        self.anim_tick = self.anim_tick.wrapping_add(1);
        let mut players = [PlayerView {
            position: (self.position.x, self.position.y),
            profile: self.player_profile(),
            facing: u8::try_from(self.direction).unwrap_or(0),
            state: self.player_state.object(),
            contact: PLAYER_CONTACT_GATE && self.defeat.is_none(),
            moving: self.walking,
            hp: self.stats.hp,
            hp_remainder: self.hp_remainder,
            stats: self.player_combat_stats(),
        }];
        let mut spawns = Vec::new();
        let mut sounds = Vec::new();
        let mut hurts = Vec::new();
        for object in &mut self.objects {
            if !object.is_present(&self.state, &self.gates) {
                continue;
            }
            if let Some(mut wander) = object.wander.take() {
                crate::wander::step(object, &mut wander, &mut self.collision, &mut self.rng);
                object.wander = Some(wander);
            }
        }
        let mut world = ObjectWorld {
            collision: &mut self.collision,
            players: &mut players,
            sprites: &self.object_types,
            combat: &self.combat,
            rng: &mut self.rng,
            frame: self.frame_count,
            walk_phase: &mut self.walk_phase,
            spawns: &mut spawns,
            sounds: &mut sounds,
            hurts: &mut hurts,
        };
        for object in &mut self.objects {
            if object.is_present(&self.state, &self.gates) {
                object.step(&self.behaviours, &mut world);
            }
        }
        // Soft enemy-enemy separation so chasing enemies fan out instead of clumping on one pixel.
        let enemy_positions: Vec<(usize, i32, i32)> = self
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.enemy.is_some() && o.is_present(&self.state, &self.gates) && !o.defeated)
            .map(|(i, o)| {
                let (x, y) = o.pixels();
                (i, x, y)
            })
            .collect();
        for &(i, xi, yi) in &enemy_positions {
            let mut push_x = 0i32;
            let mut push_y = 0i32;
            for &(j, xj, yj) in &enemy_positions {
                if i == j {
                    continue;
                }
                let dx = xi - xj;
                let dy = yi - yj;
                if dx.abs() < MIN_ENEMY_SEPARATION && dy.abs() < MIN_ENEMY_SEPARATION {
                    if dx == 0 && dy == 0 {
                        push_x += if i < j { -1 } else { 1 };
                    } else {
                        if dx.abs() < MIN_ENEMY_SEPARATION {
                            push_x += dx.signum();
                        }
                        if dy.abs() < MIN_ENEMY_SEPARATION {
                            push_y += dy.signum();
                        }
                    }
                }
            }
            if push_x != 0 || push_y != 0 {
                let nx = xi + push_x.clamp(-1, 1);
                let ny = yi + push_y.clamp(-1, 1);
                if buus_formats::collision_bitmap::rect_is_fully_set(
                    [nx, ny, nx + 12, ny + 8],
                    &self.collision,
                ) {
                    self.objects[i].position = (nx << POSITION_SHIFT, ny << POSITION_SHIFT);
                }
            }
        }
        self.pending_sfx.extend(sounds);
        self.step_script_lists();
        self.step_opponent_bar();
        if let Some(player) = players.first() {
            self.stats.hp = player.hp;
            self.hp_remainder = player.hp_remainder;
        }
        self.invuln_frames = self.invuln_frames.saturating_sub(1);
        for hurt in std::mem::replace(&mut self.pending_hurts, hurts) {
            if self.invuln_frames > 0 && hurt.hit > 0 {
                continue;
            }
            apply_hurt(&mut self.stats.hp, &mut self.hp_remainder, hurt.hit);
            if hurt.hit > 0 {
                self.invuln_frames = 36;
            }
            if let Some(side) = hurt.push {
                // The hurt installs the facing opposite the push (`player_states::knockback_facing`).
                self.direction = usize::from(knockback_facing(side));
                self.knockback = Some(Knockback { side, age: 0 });
                self.apply_knockback();
            }
        }
        if self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
            && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID
        {
            let (px, py) = self.player_pixels();
            let over_landing = self
                .world_map_zones
                .landing_at_filtered(px, py, |act| {
                    act == 0
                        || self
                            .gates
                            .passes(buus_formats::area_spawns::Activation::Script(act), &self.state)
                })
                .is_some();
            let _ = self.world_map_flight.step(
                input.just_pressed(GameButton::A),
                input.just_pressed(GameButton::B),
                over_landing,
            );
        }
        for position in spawns {
            if let Some(shot) = self.volley_shot(position) {
                self.objects.push(shot);
            }
        }
        self.step_projectiles();
        if self.defeat.is_none() && self.stats.hp == 0 {
            self.defeat = Some(DefeatSequence::start(defeat_response(0)));
        }
        if self.defeat.is_some() {
            return;
        }
        let a_pressed = FieldButtons::press_action(input, FieldButtons::TALK).is_some();
        self.check_save_circle(a_pressed);
        self.check_zones(a_pressed);
        self.advance_exit(input);
    }

    /// Advances the defeat sequence one frame. Returns true on the frame the box is dismissed; the
    /// sequence is then cleared and the game goes to the title.
    pub(crate) fn tick_defeat(&mut self, dismiss: bool) -> bool {
        let Some(sequence) = self.defeat.as_mut() else {
            return false;
        };
        if sequence.tick(dismiss) {
            self.defeat = None;
            true
        } else {
            false
        }
    }

    /// True while the HP-zero sequence runs (the field takes no input and no pause).
    /// The scripted fighters (list-0 entries with a defeat package) of the current area that are on the
    /// field and not yet beaten.
    pub fn live_fighters(&self) -> Vec<FighterView> {
        let (group, area_id) = (self.key.group, self.key.area_id);
        self.objects
            .iter()
            .filter(|object| object.is_present(&self.state, &self.gates))
            .filter_map(|object| {
                let entry = usize::try_from(object.placement).ok()?;
                self.defeat_packages.package(group, area_id, entry)?;
                let (enemy, _) = object.enemy.as_ref()?;
                (enemy.hp > 0).then_some(FighterView {
                    entry,
                    pixels: object.pixels(),
                    counter: enemy.hp,
                })
            })
            .collect()
    }

    /// Every hostile object of the current area that is on the field and not yet beaten (the story
    /// fighters and the ordinary enemies).
    pub fn live_enemies(&self) -> Vec<FighterView> {
        self.objects
            .iter()
            .filter(|object| object.is_present(&self.state, &self.gates))
            .filter_map(|object| {
                let (enemy, _) = object.enemy.as_ref()?;
                (enemy.hp > 0).then_some(FighterView {
                    entry: usize::try_from(object.placement).unwrap_or(usize::MAX),
                    pixels: object.pixels(),
                    counter: enemy.hp,
                })
            })
            .collect()
    }

    /// The positions of the enemies area (`group`, `area_id`) spawns for `state`: its list-0 field
    /// objects whose role is an enemy, whose type has a counter, and whose activation passes (flag
    /// gates only; a bytecode gate counts as closed).
    pub fn enemy_spawns(&self, group: u8, area_id: u8, state: &GameState) -> Vec<(i32, i32)> {
        let Some(record) = self
            .bundle
            .manifest
            .areas
            .iter()
            .find(|area| (area.group, area.area_id) == (group, area_id))
        else {
            return Vec::new();
        };
        let Ok(spawns) = parse_area_spawns(record) else {
            return Vec::new();
        };
        spawns
            .spawns
            .iter()
            .filter(|spawn| spawn.factory == Factory::FieldObject)
            .filter(|spawn| buus_formats::story_plan::gate_open(spawn.activation, state))
            .filter(|spawn| self.object_roles.role_for_spawn(spawn) == ObjectRole::Enemy)
            .filter(|spawn| {
                spawn
                    .type_index()
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| self.object_records.get(index))
                    .is_some_and(ObjectType::has_counter)
            })
            .filter_map(|spawn| spawn.position())
            .map(|position| (i32::from(position.x), i32::from(position.y)))
            .collect()
    }

    /// The leader's experience.
    pub fn player_exp(&self) -> u32 {
        self.stats.exp
    }

    /// The leader's HP and maximum HP.
    pub fn player_hp(&self) -> (u16, u16) {
        (self.stats.hp, self.stats.max_hp)
    }

    /// The leader's Ki and maximum Ki.
    pub fn player_ki(&self) -> (u16, u16) {
        (self.stats.ki, self.stats.max_ki)
    }

    /// The Ki an Energy Blast costs now (`ki_fraction_cost` of the maximum, 5 at max 90).
    pub fn blast_cost(&self) -> u32 {
        buus_formats::combat::ki_fraction_cost(self.stats.max_ki)
    }

    /// The player's facing: 0 down, 1 up, 2 left, 3 right.
    pub fn player_facing(&self) -> usize {
        self.direction
    }

    /// Camera top-left pixel coordinates in world space.
    pub fn camera_pixels(&self) -> (i32, i32) {
        self.camera.pixels()
    }

    /// Active player's current level (`1..=255`).
    pub fn player_level(&self) -> u8 {
        self.combat.level_from_xp(self.stats.exp)
    }

    /// Human-readable display name of the active field leader (for HUD / Pause / Discord Rich Presence).
    pub fn leader_character_name(&self) -> &'static str {
        match self.state.leader_character() {
            Some(2) => return "Goku",
            Some(9..=18) => return "Gohan",
            Some(19..=20) => return "Vegeta",
            Some(21..=25) => return "Goten",
            Some(26..=30) => return "Trunks",
            Some(31..=38) => return "Gotenks",
            Some(39..=40) => return "Vegito",
            Some(41) => return "Hercule",
            _ => {}
        }
        if let Some(ch) = buus_formats::coop::PlayableCharacter::from_index(usize::from(
            self.state.leader(),
        )) {
            return ch.display_name();
        }
        "Z-Fighter"
    }

    /// Authentic GBA dialogue/status portrait index for the active field leader.
    pub fn leader_portrait_id(&self) -> u8 {
        let leader_char = usize::from(self.state.leader_character().unwrap_or(2));
        u8::try_from(CHAR_PORTRAIT_IDS.get(leader_char).copied().unwrap_or(57)).unwrap_or(57)
    }

    /// Returns true while the active player is transformed into Super Saiyan (SSJ or SSJ3).
    pub fn is_super_saiyan(&self) -> bool {
        matches!(
            self.transformation.active_form(),
            Some(TransformKind::SuperSaiyan | TransformKind::SuperSaiyan3)
        )
    }

    /// Switches the local field leader to `character`'s party record for LAN co-op, saving the
    /// previous leader's live stats back to `GameState` first.
    pub fn set_coop_character(&mut self, character: buus_formats::coop::PlayableCharacter) {
        let target_slot = character.record_index();
        if self.state.leader() == target_slot {
            return;
        }
        if let Some(prev) = self.state.leader_record_mut() {
            prev.set_stats(&self.stats);
        }
        if self.state.set_leader(target_slot).is_ok()
            && let Some(next) = self.state.leader_record()
        {
            self.stats = next.stats();
        }
    }

    /// Draws a remote co-op peer's Z-fighter sprite into `frame`, returning `true` if a sprite
    /// frame was rendered.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_remote_peer_sprite_in(
        &self,
        frame: &mut [u8],
        width: usize,
        height: usize,
        camera: (i32, i32),
        character: Option<buus_formats::coop::PlayableCharacter>,
        facing: u8,
        world_x: i32,
        world_y: i32,
    ) -> bool {
        let Some(character) = character else {
            return false;
        };
        let Some(obj_palette) = self.bundle.obj_palette() else {
            return false;
        };
        let profile = party::PlayerView::with_record(character.record_index())
            .sprite_profile(&self.state, &self.combat)
            .unwrap_or(FALLBACK_PLAYER_PROFILE);
        let direction = usize::from(facing % 4);
        let Ok(Some(sprite)) = self.sprites.frame(profile, IDLE_SLOT, direction, 0) else {
            return false;
        };
        draw_sprite_in_viewport(
            frame,
            width,
            height,
            obj_palette,
            SpritePlacement {
                frame: &sprite,
                x: world_x - camera.0,
                y: world_y - camera.1,
            },
        )
        .is_ok()
    }

    /// Computes a widescreen camera origin centered on the player for `viewport`.
    pub fn widescreen_camera_pixels(
        &self,
        viewport: buus_formats::field_camera::FieldViewport,
    ) -> (i32, i32) {
        let (px, py) = self.player_pixels();
        let vw = i32::try_from(viewport.width).unwrap_or(240);
        let vh = i32::try_from(viewport.height).unwrap_or(160);
        let (map_w, map_h) = self
            .bundle
            .map(self.key.group, self.key.area_id, self.key.selector)
            .map(|m| {
                (
                    i32::from(m.descriptor.dimensions_raw[0]) + i32::try_from(FRAME_WIDTH).unwrap_or(240),
                    i32::from(m.descriptor.dimensions_raw[1]) + i32::try_from(FRAME_HEIGHT).unwrap_or(160),
                )
            })
            .unwrap_or((vw, vh));
        let cx = if map_w <= vw {
            (map_w - vw) / 2
        } else {
            (px - vw / 2).clamp(0, map_w - vw)
        };
        let cy = if map_h <= vh {
            (map_h - vh) / 2
        } else {
            (py - vh / 2).clamp(0, map_h - vh)
        };
        (cx, cy)
    }

    /// The field's stage size in pixels (`map dimensions plus one GBA viewport`), matching the
    /// world size `widescreen_camera_pixels` centers on. A stage smaller than the active viewport
    /// cannot fill it, so cutscenes mask everything outside the native 240x160 frame instead
    /// (`ANDROID-1795908265`).
    pub(crate) fn stage_size_pixels(&self) -> (i32, i32) {
        self.bundle
            .map(self.key.group, self.key.area_id, self.key.selector)
            .map(|m| {
                (
                    i32::from(m.descriptor.dimensions_raw[0])
                        + i32::try_from(FRAME_WIDTH).unwrap_or(240),
                    i32::from(m.descriptor.dimensions_raw[1])
                        + i32::try_from(FRAME_HEIGHT).unwrap_or(160),
                )
            })
            .unwrap_or((
                i32::try_from(FRAME_WIDTH).unwrap_or(240),
                i32::try_from(FRAME_HEIGHT).unwrap_or(160),
            ))
    }

    /// Composes a true PC widescreen RGBA frame of size `viewport.width x viewport.height`.
    #[allow(clippy::type_complexity)]
    pub(crate) fn compose_viewport(
        &self,
        viewport: buus_formats::field_camera::FieldViewport,
    ) -> Result<(Vec<u8>, (i32, i32)), Box<dyn Error>> {
        if viewport == buus_formats::field_camera::GBA_VIEWPORT {
            return Ok((self.compose()?, self.camera.pixels()));
        }
        let vw = usize::try_from(viewport.width).unwrap_or(426);
        let vh = usize::try_from(viewport.height).unwrap_or(240);
        let mut camera = self.widescreen_camera_pixels(viewport);
        if self.shake_frames > 0 {
            let jitter = if self.shake_frames.is_multiple_of(2) { 2 } else { -2 };
            camera.0 += jitter;
        }
        let ws_setup = FieldSetup::from_bundle(&self.bundle, self.key).unwrap_or(self.setup);
        let mut frame =
            render_field_frame_viewport_masked(&self.bundle, self.key, &ws_setup, camera, viewport, self.bg_visible_mask)?;
        let obj_palette = self
            .bundle
            .obj_palette()
            .ok_or("the bundle has no OBJ palette")?;

        let (slot, frame_index) = self.current_player_pose();
        let profile = self.player_profile();
        // On World Map (0, 50, 1), GBA flight slots `13` (upright hover) and `14` (vertical
        // prone flight) store animation frames in the outer index (`0..3`) and front/back view
        // in the inner frame index (`0 = facing camera`, `1 = facing away / back view`),
        // visually verified on Gohan profile 97 (`BUG-0043`).
        let (player_slot, player_dir, player_frame) = if let Some(sequence) = self.defeat.as_ref() {
            // `DEFEAT_SLOT` (`0x11` = 17, `FUN_0801070E`) stores collapse keyframes `0..=2` in
            // the outer index and facing direction (`0..=3`) in the inner frame index.
            let step = usize::from(((256u16.saturating_sub(sequence.brightness())) / 80).min(2));
            (DEFEAT_SLOT, step, self.direction)
        } else if self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
            && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID
            && !self.transformation.is_animating()
        {
            let anim = usize::try_from((self.anim_tick / 8) % 4).unwrap_or(0);
            if !self.walking {
                (FLY_HOVER_SLOT, 0, usize::from(self.direction == UP))
            } else if self.direction == DOWN {
                (FLY_DOWN_SLOT, anim, 0)
            } else if self.direction == UP {
                (FLY_DOWN_SLOT, anim, 1)
            } else {
                (FLY_PRONE_SLOT, self.direction, anim % 2)
            }
        } else {
            (slot, self.direction, frame_index)
        };
        let player = match self
            .sprites
            .frame(profile, player_slot, player_dir, player_frame)?
        {
            Some(frame) => Some(frame),
            None if self.defeat.is_some() => match self
                .sprites
                .frame(profile, KO_FALLBACK_SLOT, self.direction, 0)?
            {
                Some(frame) => Some(frame),
                None => self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?,
            },
            None if slot == TRANSFORM_SLOT => match self
                .sprites
                .frame(profile, KAMEHAMEHA_CHARGE_SLOT, self.direction, 0)?
            {
                Some(frame) => Some(frame),
                None => self
                    .sprites
                    .frame(profile, KI_CAST_SLOT, self.direction, 0)?
                    .or(self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?),
            },
            None if slot == REVERT_SLOT => self
                .sprites
                .frame(profile, KI_CAST_SLOT, self.direction, 0)?
                .or(self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?),
            None => self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?,
        };
        let player_x = self.position.x >> POSITION_SHIFT;
        let player_y = self.position.y >> POSITION_SHIFT;
        let walk_frame = WALK_CYCLE
            [(self.anim_tick / ENEMY_WALK_TICKS) as usize % WALK_CYCLE.len()];
        let active_script_profiles: std::collections::BTreeSet<usize> = self
            .objects
            .iter()
            .filter(|object| {
                object.is_present(&self.state, &self.gates)
                    && object.visible
                    && object.placed
                    && (object.script_spawned
                        || object.slot.is_some()
                        || (object.enemy.is_some() && object.gate.is_none()))
            })
            .map(|object| object.profile)
            .collect();
        let mut sprites: Vec<(i32, i32, SpriteFrame)> = Vec::new();
        for object in self.objects.iter().filter(|object| {
            object.is_present(&self.state, &self.gates)
                && object.visible
                && object.placed
                && !(!object.script_spawned
                    && object.slot.is_none()
                    && object.enemy.is_none()
                    && active_script_profiles.contains(&object.profile))
        }) {
            let direction = usize::from(if object.enemy.is_some() {
                object.render_facing
            } else {
                object.facing
            });
            let sprite = if object.hurt_frames > 0 {
                self.sprites
                    .frame(object.profile, BONK_SLOT, direction, 0)?
                    .or(self.sprites.frame(object.profile, KO_FALLBACK_SLOT, direction, 0)?)
                    .or(self.sprites.frame(object.profile, object.idle_slot, direction, 0)?)
            } else if object.moving {
                self.sprites
                    .frame(object.profile, object.walk_slot, direction, walk_frame)?
                    .or(self.sprites.frame(object.profile, object.idle_slot, direction, 0)?)
            } else {
                self.sprites.frame(object.profile, object.idle_slot, direction, 0)?
            };
            if let Some(sprite) = sprite {
                let (mut x, y) = object.pixels();
                if object.hurt_frames > 0 && object.hurt_frames.is_multiple_of(2) {
                    x += if (object.hurt_frames / 2).is_multiple_of(2) { 1 } else { -1 };
                }
                sprites.push((x, y, sprite));
            }
        }
        let player_xray = if player_x != 0 || player_y != 0 {
            player.clone()
        } else {
            None
        };
        let blink_hide = self.invuln_frames > 0
            && self.defeat.is_none()
            && (self.invuln_frames / 3).is_multiple_of(2);
        let is_world_map = self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
            && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID;
        if is_world_map {
            let focus_x = camera.0 + (vw as i32) / 2;
            let focus_y = camera.1 + (vh as i32) / 2;
            // Draw soft pulsing landing beacons projected onto the 2.5D Earth plane for unlocked cities.
            let pulse = ((self.anim_tick / 6) % 4) as i32;
            for zone in &self.world_map_zones.landings {
                if zone.activation != 0
                    && !self.gates.passes(
                        buus_formats::area_spawns::Activation::Script(zone.activation),
                        &self.state,
                    )
                {
                    continue;
                }
                let wx = (i32::from(zone.rect.x0) + i32::from(zone.rect.x1)) / 2;
                let wy = (i32::from(zone.rect.y0) + i32::from(zone.rect.y1)) / 2;
                let Some((cx, cy, inv_depth)) =
                    buus_formats::field_view::world_map_project_25d(wx, wy, focus_x, focus_y, vw, vh)
                else {
                    continue;
                };
                if cx < -32 || cx > (vw as i32) + 32 {
                    continue;
                }
                let ring_r = (((9 + pulse) as f32) * inv_depth).round().clamp(4.0, 22.0) as i32;
                let ring_h = (ring_r / 2).max(2);
                let hovered = zone.rect.contains(player_x, player_y);
                let glow = if hovered {
                    [52, 236, 168, 108]
                } else {
                    [251, 204, 72, 76]
                };
                let rim = if hovered {
                    [110, 255, 204, 225]
                } else {
                    [255, 224, 112, 190]
                };
                blend_rect_in(&mut frame, vw, vh, cx - ring_r, cy - ring_h, ring_r * 2, ring_h * 2, glow);
                blend_rect_in(&mut frame, vw, vh, cx - ring_r, cy - ring_h, ring_r * 2, 1, rim);
                blend_rect_in(&mut frame, vw, vh, cx - ring_r, cy + ring_h, ring_r * 2, 1, rim);
                blend_rect_in(&mut frame, vw, vh, cx - 2, cy - 1, 5, 3, rim);
            }
            // Soft airborne ground shadow on the 2.5D Earth surface + Ki boost wake behind the fighter.
            if player_x != 0 || player_y != 0 {
                let (sx, sy) = buus_formats::field_view::world_map_project_25d(
                    player_x, player_y, focus_x, focus_y, vw, vh,
                )
                .map_or((player_x - camera.0, player_y - camera.1), |(x, y, _)| (x, y));
                blend_rect_in(&mut frame, vw, vh, sx - 6, sy + 2, 12, 4, [8, 16, 32, 98]);
                blend_rect_in(&mut frame, vw, vh, sx - 4, sy + 1, 8, 6, [8, 16, 32, 68]);
                if self.running {
                    let (tx, ty) = match self.direction {
                        LEFT => (12, 0),
                        RIGHT => (-12, 0),
                        UP => (0, 10),
                        _ => (0, -10),
                    };
                    let phase = (self.anim_tick % 4) as i32;
                    blend_rect_in(
                        &mut frame,
                        vw,
                        vh,
                        sx + tx - 5,
                        sy - 18 + ty - 5,
                        10 + phase,
                        10,
                        [120, 232, 255, 118],
                    );
                    blend_rect_in(
                        &mut frame,
                        vw,
                        vh,
                        sx + tx * 2 - 3,
                        sy - 18 + ty * 2 - 3,
                        7,
                        7,
                        [255, 232, 120, 78],
                    );
                }
            }
        }
        // Compute the player's final render coordinates once so both the fighter sprite AND
        // Super Saiyan Ki aura / electric arcs / foreground overlays stay 100% locked together
        // (including when hovering 18px above the 2.5D Earth surface on World Map `(0, 50, 1)`).
        let (player_draw_x, player_draw_y) = if is_world_map && (player_x != 0 || player_y != 0) {
            let focus_x = camera.0 + (vw as i32) / 2;
            let focus_y = camera.1 + (vh as i32) / 2;
            let (proj_x, proj_y) = buus_formats::field_view::world_map_project_25d(
                player_x, player_y, focus_x, focus_y, vw, vh,
            )
            .map_or((player_x - camera.0, player_y - camera.1), |(x, y, _)| (x, y));
            let bob_y = match (self.anim_tick / 10) % 4 {
                1 => -2,
                2 => -3,
                3 => -2,
                _ => -1,
            };
            (camera.0 + proj_x, camera.1 + proj_y - 18 + bob_y)
        } else {
            (player_x, player_y)
        };
        if let Some(player) = player
            && !blink_hide
            && (player_x != 0 || player_y != 0)
        {
            sprites.push((player_draw_x, player_draw_y, player));
        }
        let layer_positions = self.map_layer_positions();
        if !is_world_map {
            buus_formats::field_view::draw_map_layer_overlays_in_viewport_positioned(
                &mut frame,
                vw,
                vh,
                &self.bundle,
                self.key,
                camera,
                obj_palette,
                &self.map_layer_visible,
                &layer_positions,
            );
        }
        // Draw the authentic GBA golden Super Saiyan Ki aura behind the player sprite.
        if (player_x != 0 || player_y != 0)
            && (self.transformation.is_transformed() || self.transformation.is_animating())
        {
            self.graphics.draw_transform_aura_behind_in_viewport(
                &mut frame,
                viewport,
                self.transformation.active_form(),
                self.transformation.phase(),
                self.anim_tick,
                player_draw_x,
                player_draw_y,
                camera,
            );
        }
        sprites.sort_by_key(|(_, y, _)| *y);
        for (x, y, sprite) in sprites {
            draw_sprite_in_viewport(
                &mut frame,
                vw,
                vh,
                obj_palette,
                SpritePlacement {
                    frame: &sprite,
                    x: x - camera.0,
                    y: y - camera.1,
                },
            )?;
        }
        for projectile in &self.projectiles {
            self.graphics
                .draw_projectile_in_viewport(&mut frame, viewport, projectile, camera);
        }
        if let Some(beam) = &self.beam {
            self.graphics
                .draw_beam_in_viewport(&mut frame, viewport, beam, camera);
        }
        if let Some(flame) = &self.flame {
            self.graphics
                .draw_flame_in_viewport(&mut frame, viewport, flame, camera);
        }
        if let Some(ball) = &self.final_ball {
            self.graphics
                .draw_final_flash_in_viewport(&mut frame, viewport, ball, camera);
        }
        for drop in &self.ground_drops {
            draw_ground_drop_in_viewport(&mut frame, vw, vh, drop, camera, &self.carved_art);
        }
        // Instant Transmission carved ROM reticle (`0x087250C8`), zone lock-ons & arrival shimmer.
        if let Some(aim) = &self.transmission {
            let targets = self.transmission_targets();
            let pulse = (self.anim_tick / 4).is_multiple_of(2);
            let target_cursor = self.carved_art.get(3, 4);
            for target in &targets {
                let tx = (target.inset[0] + target.inset[2]) / 2 - camera.0;
                let ty = (target.inset[1] + target.inset[3]) / 2 - camera.1;
                let tint = if pulse {
                    [120, 244, 255, 220]
                } else {
                    [255, 224, 88, 220]
                };
                if let Some(cursor) = target_cursor {
                    blit_carved_tinted_rgba(
                        &mut frame,
                        vw,
                        vh,
                        cursor,
                        tx - (cursor.width as i32 / 2),
                        ty - (cursor.height as i32 / 2),
                        tint,
                    );
                } else {
                    crate::game_text::fill_rect_in(&mut frame, vw, vh, tx - 5, ty - 1, 11, 3, tint);
                    crate::game_text::fill_rect_in(&mut frame, vw, vh, tx - 1, ty - 5, 3, 11, tint);
                }
            }
            let (cx, cy) = aim.cursor();
            let sx = cx - camera.0;
            let sy = cy - camera.1;
            let walkable = rect_is_fully_set([cx - 8, cy - 4, cx + 8, cy + 4], &self.collision);
            let locked = !targets.is_empty()
                && targets.iter().any(|t| {
                    cx >= t.inset[0] && cx < t.inset[2] && cy >= t.inset[1] && cy < t.inset[3]
                });
            let cursor_tint = if locked {
                if pulse {
                    [255, 236, 96, 255]
                } else {
                    [152, 252, 255, 255]
                }
            } else if walkable {
                [128, 248, 255, 255]
            } else {
                [248, 84, 84, 215]
            };
            if let Some(cursor) = target_cursor {
                blit_carved_tinted_rgba(
                    &mut frame,
                    vw,
                    vh,
                    cursor,
                    sx - (cursor.width as i32 / 2),
                    sy - (cursor.height as i32 / 2),
                    cursor_tint,
                );
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 1, sy - 1, 2, 2, [248, 254, 255, 255]);
            } else {
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 8, sy - 1, 5, 2, cursor_tint);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx + 4, sy - 1, 5, 2, cursor_tint);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 1, sy - 8, 2, 5, cursor_tint);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 1, sy + 4, 2, 5, cursor_tint);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 1, sy - 1, 3, 3, [248, 254, 255, 255]);
            }
        }
        if self.landing.is_some() {
            let sx = player_x - camera.0 + 8;
            let sy = player_y - camera.1 - 8;
            let phase = (self.anim_tick % 6) as i32;
            // Multi-layered translucent cyan/white teleport arrival shimmer + afterimage fade
            blend_rect_in(&mut frame, vw, vh, sx - 11 - phase, sy - 18, 22 + phase * 2, 28, [64, 216, 255, 48]);
            blend_rect_in(&mut frame, vw, vh, sx - 7, sy - 22, 14, 34, [136, 240, 255, 96]);
            blend_rect_in(&mut frame, vw, vh, sx - 3, sy - 24, 6, 38, [236, 252, 255, 165]);
            // Animated horizontal warp speedlines & shimmer bands
            for band in -2..=2 {
                let by = sy - 6 + band * 6 + (phase & 1);
                let bw = 16 - band.abs() * 3 + (phase % 3) * 2;
                blend_rect_in(&mut frame, vw, vh, sx - bw / 2, by, bw, 1, [224, 252, 255, 185]);
            }
            if let Some(cursor) = self.carved_art.get(3, 4) {
                blit_carved_tinted_rgba(
                    &mut frame,
                    vw,
                    vh,
                    cursor,
                    sx - (cursor.width as i32 / 2),
                    sy - (cursor.height as i32 / 2),
                    [180, 252, 255, 160],
                );
            }
        }
        // Foreground Super Saiyan peak flash burst, rising Ki sparks, SSJ3 electric arcs, and revert flash.
        if (player_x != 0 || player_y != 0)
            && (self.transformation.is_transformed() || self.transformation.is_animating())
        {
            self.graphics.draw_transform_overlay_in_viewport(
                &mut frame,
                viewport,
                self.transformation.active_form(),
                self.transformation.phase(),
                self.anim_tick,
                player_draw_x,
                player_draw_y,
                camera,
            );
        }
        // Overhead item-raise celebration icon + golden sparkles when opening a chest (`BUG-0002`).
        if let Some(pickup) = self.supply_pickup.as_ref() {
            let sx = player_x - camera.0;
            let sy = player_y - camera.1 - 24;
            let drop_kind = match pickup.supply_id() {
                22 => DropKind::Capsule,
                10..=19 => DropKind::Drink(pickup.supply_id() as u16),
                26..=32 => DropKind::DragonBall(pickup.supply_id() as u16),
                33..=82 => DropKind::ZArtifact(pickup.supply_id() as u16),
                id if id >= 1000 => DropKind::Clothes((id - 1000) as u16),
                id => DropKind::Food(id.max(0) as u16),
            };
            let spark = if (self.anim_tick / 4).is_multiple_of(2) {
                [255, 252, 196, 255]
            } else {
                [255, 204, 64, 255]
            };
            crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 8, sy - 6, 2, 2, spark);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, sx + 7, sy - 5, 2, 2, spark);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 6, sy + 5, 2, 2, spark);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, sx + 6, sy + 4, 2, 2, spark);
            draw_ground_drop_in_viewport(
                &mut frame,
                vw,
                vh,
                &GroundDrop {
                    x: player_x,
                    y: player_y - 24,
                    kind: drop_kind,
                    age: (self.anim_tick & 0xFFFF) as u16,
                },
                camera,
                &self.carved_art,
            );
        }
        // Authentic level-gated character door number plaques (`BUG-0004`, e.g. `(1, 15)` cave door).
        draw_level_door_plaques_in_viewport(
            &mut frame,
            vw,
            vh,
            self.key,
            &self.state,
            camera,
            &self.carved_art,
        );
        for burst in &self.defeat_bursts {
            let elapsed = DEFEAT_BURST_FRAMES.saturating_sub(burst.frames_left);
            // Phase 1 (frames 0..18): draw enemy knockdown/defeat sprite with rapid KO flicker.
            if burst.frames_left > 10 && burst.frames_left.is_multiple_of(2) {
                let kd_frame = usize::from((elapsed / 6).min(2));
                let dir = usize::from(burst.facing).min(3);
                let sprite = self
                    .sprites
                    .frame(burst.profile, BONK_SLOT, dir, kd_frame)?
                    .or(self.sprites.frame(burst.profile, KO_FALLBACK_SLOT, dir, 0)?)
                    .or(self.sprites.frame(burst.profile, IDLE_SLOT, dir, 0)?);
                if let Some(sprite) = sprite {
                    let jitter = if burst.frames_left.is_multiple_of(4) { 1 } else { -1 };
                    let _ = draw_sprite_in_viewport(
                        &mut frame,
                        vw,
                        vh,
                        obj_palette,
                        SpritePlacement {
                            frame: &sprite,
                            x: burst.x - camera.0 + jitter,
                            y: burst.y - camera.1,
                        },
                    );
                }
            }
            // Phase 2 (last 14 frames): expanding golden-white DBZ defeat burst + sparks.
            if burst.frames_left <= 14 {
                let r = 3 + i32::from(14u8.saturating_sub(burst.frames_left));
                let sx = burst.x - camera.0;
                let sy = burst.y - camera.1 - 8;
                let col = if burst.frames_left.is_multiple_of(2) {
                    [255, 250, 210, 255]
                } else {
                    [255, 192, 56, 255]
                };
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - r, sy - 2, r * 2, 4, col);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - 2, sy - r, 4, r * 2, col);
                let d = (r * 2) / 3;
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - d, sy - d, 3, 3, col);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx + d, sy - d, 3, 3, col);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx - d, sy + d, 3, 3, col);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, sx + d, sy + d, 3, 3, col);
            }
        }
        let pre_fg_patch = player_xray.as_ref().map(|sprite| {
            snapshot_sprite_patch(
                &frame,
                vw,
                vh,
                sprite,
                player_x - camera.0,
                player_y - camera.1,
            )
        });
        let _ = render_field_foreground_viewport_masked(
            &mut frame,
            &self.bundle,
            self.key,
            &ws_setup,
            camera,
            viewport,
            self.bg_visible_mask,
        );
        if let (Some(sprite), Some(patch)) = (player_xray.as_ref(), pre_fg_patch.as_deref()) {
            apply_player_occlusion_xray(
                &mut frame,
                vw,
                vh,
                patch,
                sprite,
                player_x - camera.0,
                player_y - camera.1,
            );
        }
        // Clip off-map staging sprites/VFX (e.g. narrow 240px cutaway maps like (0,22,1) where
        // GBA scripts park the player or asteroids outside map bounds) so they never bleed into
        // the widescreen black pillarbox/letterbox margins (fixes BUG-0016 & BUG-0017).
        if let Some(map) = self
            .bundle
            .map(self.key.group, self.key.area_id, self.key.selector)
        {
            let map_w = i32::from(map.descriptor.dimensions_raw[0])
                + i32::try_from(FRAME_WIDTH).unwrap_or(240);
            let map_h = i32::from(map.descriptor.dimensions_raw[1])
                + i32::try_from(FRAME_HEIGHT).unwrap_or(160);
            let vw_i = i32::try_from(vw).unwrap_or(426);
            let vh_i = i32::try_from(vh).unwrap_or(240);
            let map_left = (-camera.0).clamp(0, vw_i);
            let map_right = (map_w - camera.0).clamp(0, vw_i);
            let map_top = (-camera.1).clamp(0, vh_i);
            let map_bottom = (map_h - camera.1).clamp(0, vh_i);
            if map_left > 0 {
                crate::game_text::fill_rect_in(&mut frame, vw, vh, 0, 0, map_left, vh_i, [0, 0, 0, 255]);
            }
            if map_right < vw_i {
                crate::game_text::fill_rect_in(
                    &mut frame,
                    vw,
                    vh,
                    map_right,
                    0,
                    vw_i - map_right,
                    vh_i,
                    [0, 0, 0, 255],
                );
            }
            if map_top > 0 {
                crate::game_text::fill_rect_in(&mut frame, vw, vh, 0, 0, vw_i, map_top, [0, 0, 0, 255]);
            }
            if map_bottom < vh_i {
                crate::game_text::fill_rect_in(
                    &mut frame,
                    vw,
                    vh,
                    0,
                    map_bottom,
                    vw_i,
                    vh_i - map_bottom,
                    [0, 0, 0, 255],
                );
            }
        }
        if self.hud_shown {
            // Compact beveled fallback HUD for direct compose_viewport callers;
            // render_field draws the full labeled remaster HUD over this region.
            let (hp, max_hp) = self.player_hp();
            let (ki, max_ki) = self.player_ki();
            let hp_w = if max_hp > 0 {
                (i32::from(hp) * 64 / i32::from(max_hp)).clamp(0, 64)
            } else {
                0
            };
            let ki_w = if max_ki > 0 {
                (i32::from(ki) * 64 / i32::from(max_ki)).clamp(0, 64)
            } else {
                0
            };
            crate::game_text::fill_rect_in(&mut frame, vw, vh, 6, 6, 70, 16, [12, 16, 24, 220]);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, 9, 9, 64, 4, [48, 24, 24, 255]);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, 9, 9, hp_w, 4, [64, 224, 96, 255]);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, 9, 15, 64, 4, [24, 32, 56, 255]);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, 9, 15, ki_w, 4, [64, 176, 248, 255]);
        }
        if self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
            && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID
        {
            let (px, py) = self.player_pixels();
            let vw_i = i32::try_from(vw).unwrap_or(426);
            let vh_i = i32::try_from(vh).unwrap_or(240);

            // Gentle drifting high-altitude parallax cloud puffs (1.2x parallax + slow breeze)
            // for atmospheric depth without visual clutter or eye strain.
            const CLOUD_SEEDS: [(i32, i32, i32, i32); 10] = [
                (180, 90, 56, 16),
                (520, 240, 72, 20),
                (920, 140, 64, 18),
                (1360, 310, 60, 16),
                (1780, 110, 78, 22),
                (2180, 270, 54, 16),
                (2600, 160, 68, 18),
                (3020, 290, 62, 18),
                (400, 440, 66, 18),
                (1520, 490, 74, 20),
            ];
            let drift_x = (self.anim_tick / 3) as i32;
            let drift_y = (self.anim_tick / 9) as i32;
            let cam_px = (camera.0 * 6) / 5;
            let cam_py = (camera.1 * 6) / 5;
            for &(cx, cy, cw, ch) in &CLOUD_SEEDS {
                let sx = (cx + drift_x - cam_px).rem_euclid(vw_i + 180) - 90;
                let sy = (cy + drift_y - cam_py).rem_euclid(vh_i + 120) - 60;
                // Soft ground shadow offset
                blend_rect_in(&mut frame, vw, vh, sx + 12, sy + 18, cw, ch / 2, [12, 28, 56, 28]);
                // Layered soft translucent cloud puff
                blend_rect_in(&mut frame, vw, vh, sx + 8, sy, cw - 16, ch, [238, 246, 255, 58]);
                blend_rect_in(&mut frame, vw, vh, sx, sy + 4, cw, ch - 6, [246, 250, 255, 48]);
                blend_rect_in(&mut frame, vw, vh, sx + 14, sy - 3, cw - 28, ch / 2, [255, 255, 255, 64]);
            }

            // Top-right Capsule Corp Earth Terrain Minimap: live downsampled Earth continents &
            // oceans from `world_map_ground.bin`, unlocked amber pins, and cyan player crosshair.
            let mw = 92i32;
            let mh = 66i32;
            let mx = vw_i - mw - 8;
            let my = 8i32;
            crate::ui_theme::blend_rect_in(&mut frame, vw, vh, mx - 2, my - 2, mw + 4, mh + 4, [6, 14, 30, 215]);
            let inner_w = (mw - 2) as usize;
            let inner_h = (mh - 2) as usize;
            if let Some(thumb) = buus_formats::field_view::render_world_map_minimap_rgba(
                &self.bundle,
                self.key,
                inner_w,
                inner_h,
            ) {
                for ry in 0..inner_h {
                    let dst_y = (my + 1) as usize + ry;
                    if dst_y >= vh {
                        continue;
                    }
                    for rx in 0..inner_w {
                        let dst_x = (mx + 1) as usize + rx;
                        if dst_x >= vw {
                            continue;
                        }
                        let src = (ry * inner_w + rx) * 4;
                        let dst = (dst_y * vw + dst_x) * 4;
                        frame[dst..dst + 4].copy_from_slice(&thumb[src..src + 4]);
                    }
                }
            } else {
                crate::ui_theme::blend_rect_in(&mut frame, vw, vh, mx, my, mw, mh, [12, 30, 62, 210]);
            }
            // Capsule Corp radar border
            let border = [96, 180, 255, 225];
            crate::game_text::fill_rect_in(&mut frame, vw, vh, mx - 1, my - 1, mw + 2, 1, border);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, mx - 1, my + mh, mw + 2, 1, border);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, mx - 1, my - 1, 1, mh + 2, border);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, mx + mw, my - 1, 1, mh + 2, border);
            // Unlocked destination pins on minimap
            for zone in &self.world_map_zones.landings {
                if zone.activation != 0
                    && !self.gates.passes(
                        buus_formats::area_spawns::Activation::Script(zone.activation),
                        &self.state,
                    )
                {
                    continue;
                }
                let cx = (i32::from(zone.rect.x0) + i32::from(zone.rect.x1)) / 2;
                let cy = (i32::from(zone.rect.y0) + i32::from(zone.rect.y1)) / 2;
                let dx = mx + 1 + (cx * (mw - 2) / 3584).clamp(0, mw - 4);
                let dy = my + 1 + (cy * (mh - 2) / 2560).clamp(0, mh - 4);
                let pin_col = if zone.rect.contains(px, py) {
                    [52, 240, 168, 255]
                } else {
                    [255, 204, 64, 255]
                };
                crate::game_text::fill_rect_in(&mut frame, vw, vh, dx - 1, dy - 1, 4, 4, [10, 16, 28, 220]);
                crate::game_text::fill_rect_in(&mut frame, vw, vh, dx, dy, 2, 2, pin_col);
            }
            // Live player crosshair on minimap
            let pdx = mx + 1 + (px * (mw - 2) / 3584).clamp(1, mw - 4);
            let pdy = my + 1 + (py * (mh - 2) / 2560).clamp(1, mh - 4);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, pdx - 3, pdy, 7, 1, [56, 248, 255, 220]);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, pdx, pdy - 3, 1, 7, [56, 248, 255, 220]);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, pdx - 1, pdy - 1, 3, 3, [255, 255, 255, 255]);
        }
        if self.opponent_bar.is_some() {
            let bar_len = i32::from(self.opponent_bar_length()).clamp(0, 64);
            let bx = i32::try_from(vw).unwrap_or(426) - 76;
            crate::game_text::fill_rect_in(&mut frame, vw, vh, bx, 6, 70, 10, [12, 16, 24, 210]);
            crate::game_text::fill_rect_in(&mut frame, vw, vh, bx + 3, 9, 64, 4, [48, 20, 20, 255]);
            crate::game_text::fill_rect_in(
                &mut frame,
                vw,
                vh,
                bx + 3,
                9,
                bar_len,
                4,
                [232, 64, 64, 255],
            );
        }
        Ok((frame, camera))
    }

    pub fn defeat_running(&self) -> bool {
        self.defeat.is_some()
    }

    /// Toggles visibility of a dynamic map layer overlay (`map.descriptor.layers[index]`) for
    /// script accessors 99 (hide) and 100 (show). Returns true if `index` named a valid layer.
    pub(crate) fn set_map_layer_visible(&mut self, index: i32, visible: bool) -> bool {
        if let Ok(idx) = usize::try_from(index)
            && let Some(slot) = self.map_layer_visible.get_mut(idx)
        {
            *slot = visible;
            return true;
        }
        false
    }

    /// Shows or hides the HUD. The original draws it from a tile object that accessor 47 inserts
    /// and accessor 48 removes (`docs/re/hud.md`, "When the HUD is shown").
    pub(crate) fn set_hud(&mut self, shown: bool) {
        self.hud_shown = shown;
    }

    #[cfg(test)]
    pub(crate) fn hud_shown(&self) -> bool {
        self.hud_shown
    }

    /// The sprite profile the field draws for the leader: the leader's character profile
    /// (`party::PlayerView`) mapped through the active visual transformation form (e.g. Goku
    /// `107` -> SSJ `109` -> SSJ3 `111`), or the fallback when the character has none.
    pub(crate) fn player_profile(&self) -> usize {
        let base = party::PlayerView::player_one(&self.state)
            .sprite_profile(&self.state, &self.combat)
            .unwrap_or(FALLBACK_PLAYER_PROFILE);
        match self.transformation.visual_form() {
            Some(form) => party::transformed_sprite_profile(base, form),
            None => base,
        }
    }

    /// Starts the leader's selected technique: its list entry at the cursor (`+0x15`). Only an entry
    /// whose controller is ported fires; the Ki is paid from the field's live stats (technique 7 pays at
    /// once, technique 15 pays nothing and drains while B is held). `None` when the list is empty, the
    /// entry is not ported, or Ki is short.
    fn start_selected_technique(&mut self) -> Option<Started> {
        // Every technique gate returns 0 while the area's word (`0x03001988`) is 0 (`FUN_08008B30`).
        if !self
            .area_music
            .techniques_enabled(self.key.group, self.key.area_id)
        {
            return None;
        }
        let view = party::PlayerView::player_one(&self.state);
        let record = view.record(&self.state)?;
        let number = *record
            .techniques()
            .get(usize::from(record.technique_cursor()))?;
        match self.techniques.get(number)?.controller() {
            Controller::StraightBlast => {
                TechniqueWindup::start(&mut self.stats, COST_SCALE).map(Started::Windup)
            }
            Controller::KiBeam => self.start_ki_beam(&KAMEHAMEHA_TABLES, None),
            Controller::ElectricBeam => self.start_ki_beam(&ELECTRIC_TABLES, None),
            Controller::BigBangBeam => self.start_ki_beam(&BIG_BANG_TABLES, Some(BIG_BANG_KIND)),
            Controller::BansheeBeam => self.start_ki_beam(&BANSHEE_TABLES, Some(BANSHEE_KIND)),
            Controller::FlameKamehameha => self.start_flame(),
            Controller::EnergyPunch => self.start_punch(),
            Controller::EnergySword => self.start_sword(),
            Controller::FinalFlash => self.start_final_flash(),
            Controller::InstantTransmission => self.start_transmission(),
            Controller::Transform(kind) => Some(Started::Transform(kind)),
            Controller::BigBangOrb => self.start_special_attack(AttackKind::BigBangOrb),
            Controller::BurningAttack => self.start_special_attack(AttackKind::BurningAttack),
            Controller::DragonFist => self.start_special_attack(AttackKind::DragonFist),
            Controller::KamikazeGhost => self.start_special_attack(AttackKind::KamikazeGhost),
            Controller::Masenkoha => self.start_special_attack(AttackKind::Masenkoha),
            Controller::UltraVolleyball => self.start_special_attack(AttackKind::UltraVolleyball),
            Controller::Unported { .. } => None,
        }
    }

    fn start_special_attack(&mut self, kind: AttackKind) -> Option<Started> {
        let mut ki_u32 = u32::from(self.stats.ki);
        let attack = AttackState::try_start(kind, 0, &mut ki_u32)?;
        self.stats.ki = ki_u32.min(u32::from(self.stats.max_ki)) as u16;
        Some(Started::SpecialAttack(attack))
    }

    /// Starts the Flame Kamehameha for the leader's kind (`record.technique_pair`) and facing
    /// (`flame::FlameKamehameha::start`). It pays nothing at the gate.
    fn start_flame(&self) -> Option<Started> {
        let view = party::PlayerView::player_one(&self.state);
        let record = view.record(&self.state)?;
        let kind = record.technique_pair()?;
        let facing = u8::try_from(self.direction).ok()?;
        FlameKamehameha::start(&self.stats, kind, facing, self.player_pixels(), COST_SCALE)
            .map(Started::Flame)
    }

    /// Advances the Flame Kamehameha one frame: the charge, the Ki drain and the segments, whose boxes
    /// strike the enemies (`flame::FlameKamehameha::step`). The steer is the D-pad.
    fn step_flame(&mut self, input: &GameInput) {
        let Some(mut flame) = self.flame.take() else {
            return;
        };
        let steer = Steer {
            left: input.held(GameButton::Left),
            right: input.held(GameButton::Right),
            up: input.held(GameButton::Up),
            down: input.held(GameButton::Down),
        };
        let b_held = input.held(FieldButtons::TECHNIQUE);
        let attacker = self.attacker_stats();
        let objects = &mut self.objects;
        let state = &self.state;
        let gates = &self.gates;
        let combat = &self.combat;
        let rng = &mut self.rng;
        let step = flame.step(
            &mut self.stats,
            b_held,
            steer,
            COST_SCALE,
            |hit, descriptor| {
                strike_field_objects(
                    objects, state, gates, combat, &attacker, rng, hit, descriptor,
                )
            },
        );
        self.remove_defeated_objects();
        if !step.finished {
            self.flame = Some(flame);
        }
    }

    /// Starts the Energy Punch for the leader's kind (`record.technique_pair`). It pays the entry cost
    /// (`energy_punch::EnergyPunch::start`).
    fn start_punch(&mut self) -> Option<Started> {
        let view = party::PlayerView::player_one(&self.state);
        let record = view.record(&self.state)?;
        let kind = record.technique_pair()?;
        EnergyPunch::start(&mut self.stats, kind, COST_SCALE).map(Started::Punch)
    }

    /// Advances the Energy Punch one frame: its box strikes the enemies in front while B is held
    /// (`energy_punch::EnergyPunch::step`).
    /// Executes a basic A-button melee punch strike in front of the player, damaging any enemy
    /// overlapping the front melee hitbox and removing defeated enemies.
    fn perform_basic_melee_strike(&mut self) {
        let (px, py) = self.player_pixels();
        let hit = match self.direction {
            DOWN => HitBox {
                x0: px - 12,
                y0: py,
                x1: px + 12,
                y1: py + 26,
            },
            UP => HitBox {
                x0: px - 12,
                y0: py - 26,
                x1: px + 12,
                y1: py,
            },
            LEFT => HitBox {
                x0: px - 26,
                y0: py - 12,
                x1: px,
                y1: py + 12,
            },
            _ => HitBox {
                x0: px,
                y0: py - 12,
                x1: px + 26,
                y1: py + 12,
            },
        };
        let attacker = self.attacker_stats();
        let objects = &mut self.objects;
        let state = &self.state;
        let gates = &self.gates;
        let combat = &self.combat;
        let rng = &mut self.rng;
        let struck = strike_field_objects(
            objects,
            state,
            gates,
            combat,
            &attacker,
            rng,
            hit,
            BASIC_MELEE_HIT,
        );
        let combo_idx = usize::from(self.melee_combo & 1);
        self.pending_sfx.push(if struck {
            MELEE_IMPACT_SFX[combo_idx]
        } else {
            MELEE_SWING_SFX[combo_idx]
        });
        self.remove_defeated_objects();
    }

    fn step_punch(&mut self, input: &GameInput) {
        let Some(mut punch) = self.punch.take() else {
            return;
        };
        let b_held = input.held(FieldButtons::TECHNIQUE);
        let Ok(facing) = u8::try_from(self.direction) else {
            return;
        };
        let attacker = self.attacker_stats();
        let player = self.player_pixels();
        let objects = &mut self.objects;
        let state = &self.state;
        let gates = &self.gates;
        let combat = &self.combat;
        let rng = &mut self.rng;
        let step = punch.step(b_held, facing, player, |hit, descriptor| {
            strike_field_objects(
                objects, state, gates, combat, &attacker, rng, hit, descriptor,
            )
        });
        self.remove_defeated_objects();
        if !step.finished {
            self.punch = Some(punch);
        }
    }

    /// The camera's view in pixels: `[x0, y0, x1, y1]`.
    fn camera_view(&self) -> [i32; 4] {
        let (camera_x, camera_y) = self.camera.pixels();
        [
            camera_x,
            camera_y,
            camera_x + FRAME_WIDTH as i32,
            camera_y + FRAME_HEIGHT as i32,
        ]
    }

    /// Starts the Instant Transmission aim: the cursor at the leader's box centre, over the area's package
    /// zones on the view (`instant_transmission::targets`). The gate is 40 Ki (`Aim::start`); nothing is paid yet.
    fn start_transmission(&self) -> Option<Started> {
        let view = party::PlayerView::player_one(&self.state);
        let record = view.record(&self.state)?;
        let level = record.technique_pair()?;
        // The leader's box is 16 wide and 16 tall, from (x, y - 16) to (x + 16, y); its centre is the start.
        let (x, y) = self.player_pixels();
        Aim::start(&self.stats, level, (x + 8, y - 8)).map(Started::Transmission)
    }

    /// The zones the cursor can select this frame: the area's package zones whose gate passes and that overlap
    /// the camera view (`instant_transmission::targets`). Read each frame, since the camera eases.
    fn transmission_targets(&self) -> Vec<instant_transmission::Target> {
        let zones = self.zones.zones(self.key.group, self.key.area_id);
        instant_transmission::targets(zones, self.camera_view(), |zone| {
            zone.passes(&self.state, &self.gates)
        })
    }

    /// Advances the Instant Transmission aim one frame. Releasing B pays the first matched target's cost and
    /// starts the landing; with no match nothing is paid and nothing happens.
    fn step_transmission(&mut self, input: &GameInput) {
        let Some(mut aim) = self.transmission.take() else {
            return;
        };
        let aim_input = AimInput {
            up: input.held(GameButton::Up),
            down: input.held(GameButton::Down),
            left: input.held(GameButton::Left),
            right: input.held(GameButton::Right),
            b: input.held(FieldButtons::TECHNIQUE),
        };
        let targets = self.transmission_targets();
        match aim.step(aim_input, &targets) {
            AimStep::Aiming => self.transmission = Some(aim),
            AimStep::Released(None) => {
                // Walkable short-range Instant Transmission blink fallback so IT works anywhere!
                let (cx, cy) = aim.cursor();
                let rect = [cx - 8, cy - 4, cx + 8, cy + 4];
                if rect_is_fully_set(rect, &self.collision) && self.stats.can_pay_ki(instant_transmission::GATE_COST) {
                    self.stats.pay_ki(instant_transmission::GATE_COST);
                    let synthetic = instant_transmission::Target {
                        index: 0,
                        inset: rect,
                        landing: (cx - 8, cy + 4),
                    };
                    self.landing = Some(Landing::new(&synthetic));
                    self.pending_sfx.push(field_sfx::TECHNIQUE_FIRE);
                }
            }
            AimStep::Released(Some(target)) => {
                let cost = instant_transmission::cost_table(TRANSMISSION_COSTS)
                    .ok()
                    .and_then(|costs| costs.first().copied());
                if let Some(cost) = cost {
                    self.stats.pay_ki(cost);
                    self.landing = Some(Landing::new(&target));
                    self.pending_sfx.push(field_sfx::TECHNIQUE_FIRE);
                }
            }
        }
    }

    /// Advances the landing one frame; on the landing frame the leader stands on the target's point.
    fn step_landing(&mut self) {
        let Some(mut landing) = self.landing.take() else {
            return;
        };
        match landing.step() {
            Some((x, y)) => {
                self.position.x = x << POSITION_SHIFT;
                self.position.y = y << POSITION_SHIFT;
                self.camera.follow(self.position.x, self.position.y);
            }
            None => self.landing = Some(landing),
        }
    }

    /// Starts the Energy Sword when Ki covers its gate. The entry pays nothing (`energy_sword::EnergySword::start`).
    fn start_sword(&self) -> Option<Started> {
        EnergySword::start(&self.stats, COST_SCALE).map(Started::Sword)
    }

    /// Advances the Energy Sword one frame: the charge drain while B is held, then the release exit or the
    /// active phase (`energy_sword::EnergySword::step`). The active phase strikes nothing yet (open).
    fn step_sword(&mut self, input: &GameInput) {
        let Some(mut sword) = self.sword.take() else {
            return;
        };
        let Ok(facing) = u8::try_from(self.direction) else {
            return;
        };
        let attacker = self.attacker_stats();
        let player = self.player_pixels();
        let objects = &mut self.objects;
        let state = &self.state;
        let gates = &self.gates;
        let combat = &self.combat;
        let rng = &mut self.rng;
        let step: SwordStep = sword.step(
            &mut self.stats,
            input.held(FieldButtons::TECHNIQUE),
            COST_SCALE,
            facing,
            player,
            |hit, descriptor| {
                strike_field_objects(
                    objects, state, gates, combat, &attacker, rng, hit, descriptor,
                )
            },
        );
        self.remove_defeated_objects();
        if !step.finished {
            self.sword = Some(sword);
        }
    }

    /// Starts the Final Flash charge at the player's point, facing the player's direction
    /// (`final_flash::FinalFlashCharge::start`). It pays nothing at the gate (inferred, see `final_flash`).
    fn start_final_flash(&self) -> Option<Started> {
        let view = party::PlayerView::player_one(&self.state);
        let record = view.record(&self.state)?;
        let kind = record.technique_pair()?;
        let facing = u8::try_from(self.direction).ok()?;
        FinalFlashCharge::start(self.player_pixels(), facing, kind).map(Started::FinalFlash)
    }

    /// Advances the Final Flash one frame: the charge (the spawn reads B), then the ball, whose box strikes
    /// the enemies (`final_flash::FinalFlashBall::step`).
    fn step_final_flash(&mut self, input: &GameInput) {
        let b_held = input.held(FieldButtons::TECHNIQUE);
        if let Some(mut charge) = self.final_charge.take() {
            match charge.step(b_held) {
                ChargeStep::Charging => self.final_charge = Some(charge),
                ChargeStep::Cancelled => {}
                ChargeStep::Fire(ball) => self.final_ball = Some(ball),
            }
            return;
        }
        let Some(mut ball) = self.final_ball.take() else {
            return;
        };
        let attacker = self.attacker_stats();
        let objects = &mut self.objects;
        let state = &self.state;
        let gates = &self.gates;
        let combat = &self.combat;
        let rng = &mut self.rng;
        let finished = ball.step(|hit, descriptor| {
            strike_field_objects(
                objects, state, gates, combat, &attacker, rng, hit, descriptor,
            )
        });
        self.objects.retain(|object| !object.defeated);
        if !finished {
            self.final_ball = Some(ball);
        }
    }

    /// Starts a Ki beam whose controller reads `tables`, for `kind` or else the leader's kind
    /// (`record.technique_pair`), and the facing (`ki_beam::KiBeam::start_with`). The entry payment of
    /// the tables is taken from the live Ki.
    fn start_ki_beam(&mut self, tables: &'static BeamTables, kind: Option<u8>) -> Option<Started> {
        let kind = match kind {
            Some(kind) => kind,
            None => {
                let view = party::PlayerView::player_one(&self.state);
                view.record(&self.state)?.technique_pair()?
            }
        };
        let facing = u8::try_from(self.direction).ok()?;
        let origin = self.player_pixels();
        KiBeam::start_with(tables, &mut self.stats, kind, facing, origin, COST_SCALE)
            .map(Started::Beam)
    }

    /// Advances the Kamehameha beam one frame: the Ki drain, the head's growth and the hits of its boxes
    /// on the enemies (`ki_beam::KiBeam::step`). The beam ends when it has retracted.
    fn step_beam(&mut self, input: &GameInput) {
        let Some(mut beam) = self.beam.take() else {
            return;
        };
        let b_held = input.held(FieldButtons::TECHNIQUE);
        let (camera_x, camera_y) = self.camera.pixels();
        let view = HitBox {
            x0: camera_x,
            y0: camera_y,
            x1: camera_x + FRAME_WIDTH as i32,
            y1: camera_y + FRAME_HEIGHT as i32,
        };
        let attacker = self.attacker_stats();
        let collision = &self.collision;
        let objects = &mut self.objects;
        let state = &self.state;
        let gates = &self.gates;
        let combat = &self.combat;
        let rng = &mut self.rng;
        let mut door_hits: Vec<(HitBox, HitDescriptor)> = Vec::new();
        let step = beam.step(
            &mut self.stats,
            b_held,
            COST_SCALE,
            |hit| rect_is_fully_set([hit.x0, hit.y0, hit.x1, hit.y1], collision),
            |hit| overlaps(hit, view),
            |hit, descriptor| {
                door_hits.push((hit, descriptor));
                strike_field_objects(
                    objects, state, gates, combat, &attacker, rng, hit, descriptor,
                )
            },
        );
        self.remove_defeated_objects();
        for (hit, descriptor) in door_hits {
            self.open_technique_doors(hit, descriptor);
        }
        if !step.finished {
            self.beam = Some(beam);
        }
    }

    /// Moves the player by this frame's knockback step and ends the push after its last frame.
    fn apply_knockback(&mut self) {
        let Some(push) = self.knockback.as_mut() else {
            return;
        };
        // The push stops at a wall (**inferred**: the measured run had no wall in the way; the original
        // pushes through its movement controller, `docs/re/player-damage.md` section 13). Without the
        // test a push could leave the player inside a wall, unable to walk.
        let (dx, dy) = knockback_step(push.age, push.side);
        let pushed = PlayerPosition {
            x: self.position.x + dx,
            y: self.position.y + dy,
            ..self.position
        };
        if buus_formats::field_movement::can_place(pushed, HITBOX, &self.collision) {
            self.position = pushed;
        }
        push.age += 1;
        if push.age >= KNOCKBACK_FRAMES {
            self.knockback = None;
        }
    }

    /// Shows the opponent's HP bar for the object accessor 79 spawned for `slot` (accessor 143,
    /// `0x080028B0`, which builds the bar object `0x080195A8` with the slot's object as its target).
    /// Returns false when the slot has no spawned object.
    pub(crate) fn show_opponent_bar(&mut self, slot: i32) -> bool {
        let Some(&entry) = self.slot_spawns.get(&slot) else {
            return false;
        };
        let Ok(placement) = i32::try_from(entry) else {
            return false;
        };
        self.opponent_bar = Some(OpponentBar {
            placement,
            slide: OpponentBarSlide::sliding_in(),
            frozen: None,
        });
        true
    }

    /// Message 0x13 (accessor 145's broadcast): the bar keeps its length, drops its target and slides
    /// out (`0x0801971E`).
    pub(crate) fn slide_out_opponent_bar(&mut self) {
        let length = self.opponent_bar_length();
        if let Some(bar) = self.opponent_bar.as_mut() {
            bar.frozen = Some(length);
            bar.slide.slide_out();
        }
    }

    /// One frame of the bar's slide (`0x08019628`); it is gone once it has slid above the screen.
    fn step_opponent_bar(&mut self) {
        if let Some(bar) = self.opponent_bar.as_mut()
            && !bar.slide.step()
        {
            self.opponent_bar = None;
        }
    }

    /// The bar's length: frozen after a slide-out, else 53 columns of the target's counter
    /// (`0x0804F874`). A target that is gone or beaten draws an empty bar (the base length is 0).
    pub(crate) fn opponent_bar_length(&self) -> u8 {
        let Some(bar) = self.opponent_bar.as_ref() else {
            return 0;
        };
        if let Some(length) = bar.frozen {
            return length;
        }
        self.objects
            .iter()
            .filter(|object| object.placement == bar.placement)
            .find_map(|object| object.enemy.as_ref())
            .map_or(0, |(enemy, _)| {
                opponent_bar_length(enemy.hp, enemy.counter_max)
            })
    }

    /// Removes the defeated objects. The leader gains the experience each one pays
    /// (`FieldObject::experience`), in one `gain_experience` call per frame. A scripted fighter's
    /// death also starts its defeat package (the closure at entry `+0x14`, `0x0800424E`, called from the
    /// defeat path at `0x0800F682` on the frame of the kill, **confirmed** for the cave fighter of (1, 15):
    /// package 90 starts at frame 65742 with the XP, and sets flag 10 when its box is closed).
    fn remove_defeated_objects(&mut self) {
        let gained = self
            .objects
            .iter()
            .filter(|object| object.defeated)
            .fold(0u32, |sum, object| sum.saturating_add(object.experience));
        let (group, area_id) = (self.key.group, self.key.area_id);
        let mut bursts = Vec::new();
        let mut drops = Vec::new();
        for object in self.objects.iter_mut().filter(|object| object.defeated) {
            let (ox, oy) = object.pixels();
            if let Some(slot) = object.slot {
                self.last_slot_positions.insert(slot, (ox, oy));
            }
            if let Ok(pk) = u16::try_from(object.profile) {
                self.last_profile_positions.insert(pk, (ox, oy));
            }
            bursts.push(DefeatBurst {
                x: ox,
                y: oy,
                profile: object.profile,
                facing: object.facing,
                frames_left: DEFEAT_BURST_FRAMES,
            });
            let Some(package) = usize::try_from(object.placement)
                .ok()
                .and_then(|index| self.defeat_packages.package(group, area_id, index))
            else {
                const FOOD_POOL: [u16; 6] = [0, 1, 2, 3, 4, 24]; // Miso Soup, Rice Ball, Chicken Leg, Hamburger, Onigiri, Cookie
                const DRINK_POOL: [u16; 3] = [10, 11, 12]; // Milk, Tea, Soda
                const CLOTHES_POOL: [u16; 7] = [1, 2, 3, 5, 6, 7, 9]; // Dirty Shirt/Gi/Armor, Cotton Gi, Wool Sweater, Leather Jacket, Clean Shirt
                let kind = match self.rng.next_range(10) {
                    0 => DropKind::HpOrb,
                    1 => DropKind::KiOrb,
                    2 | 3 => DropKind::Food(FOOD_POOL[self.rng.next_range(FOOD_POOL.len() as u32) as usize]),
                    4 | 5 => DropKind::Drink(DRINK_POOL[self.rng.next_range(DRINK_POOL.len() as u32) as usize]),
                    6 => DropKind::Capsule,
                    7 => DropKind::Clothes(CLOTHES_POOL[self.rng.next_range(CLOTHES_POOL.len() as u32) as usize]),
                    _ => DropKind::Zenie,
                };
                drops.push(GroundDrop {
                    x: ox,
                    y: oy,
                    kind,
                    age: 0,
                });
                continue;
            };
            // The original keeps the dead fighter in the world list (count 5 after the cave kill) for
            // Bosses whose defeat package contains post-fight dialogue (e.g. Olibu PKG 90)
            // stand down so they remain visible to speak; scripted thugs whose defeat package
            // only sets a kill-counter flag (e.g. Satan City bank robbers PKG 126 & 127)
            // despawn in their defeat burst so they don't stand frozen covering the cutscene
            // (BUG-0034 & BUG-0035).
            let has_defeat_dialogue = self.sequences.sequence(package).is_some_and(|seq| {
                seq.records().any(|record| {
                    matches!(
                        record.kind,
                        buus_formats::sequence::RecordKind::Text
                            | buus_formats::sequence::RecordKind::PoolText
                            | buus_formats::sequence::RecordKind::FormattedText
                            | buus_formats::sequence::RecordKind::FormattedPoolText
                            | buus_formats::sequence::RecordKind::Choice
                    )
                })
            });
            if has_defeat_dialogue {
                object.stand_down();
            } else {
                object.visible = false;
                object.defeated = true;
            }
            if self.pending_defeat.is_none() {
                self.pending_defeat = Some(package);
            } else {
                self.pending_defeat_queue.push_back(package);
            }
        }
        if !bursts.is_empty() {
            self.pending_sfx.push(28);
            self.defeat_bursts.extend(bursts);
        }
        self.ground_drops.extend(drops);
        self.objects.retain(|object| !object.defeated);
        if let Some(range) = self.award_experience(gained) {
            self.pending_level_up = Some(range);
        }
    }

    /// Adds `amount` experience to the leader's live record (`0x080043D8`, the record at
    /// `0x03001068`, the leader). Only the leader is paid on this path (**confirmed** for the one kill
    /// run). Returns the level range when the amount crossed a level.
    fn award_experience(&mut self, amount: u32) -> Option<buus_formats::combat::LevelRange> {
        if amount == 0 {
            return None;
        }
        let index = self.state.leader_character()?;
        let character = *self.combat.character(index)?;
        let before_str = self.stats.strength;
        let before_pow = self.stats.power;
        let before_end = self.stats.endurance;
        let before_spd = self.stats.speed;
        let leveled = self
            .combat
            .gain_experience(&mut self.stats, character, amount, &mut self.rng);
        if leveled.is_some() {
            // Authentic Buu's Fury level-up: refill HP & Ki to the new maximums.
            self.stats.hp = self.stats.max_hp;
            self.stats.ki = self.stats.max_ki;
        }
        if let Some(record) = self
            .state
            .records
            .get_mut(usize::from(self.state.active_record))
        {
            let mut base = record.stats();
            base.hp = self.stats.hp;
            base.max_hp = self.stats.max_hp;
            base.ki = self.stats.ki;
            base.max_ki = self.stats.max_ki;
            base.exp = self.stats.exp;
            base.stat_points = self.stats.stat_points;
            base.strength = base
                .strength
                .saturating_add(self.stats.strength.saturating_sub(before_str));
            base.power = base
                .power
                .saturating_add(self.stats.power.saturating_sub(before_pow));
            base.endurance = base
                .endurance
                .saturating_add(self.stats.endurance.saturating_sub(before_end));
            base.speed = base
                .speed
                .saturating_add(self.stats.speed.saturating_sub(before_spd));
            record.set_stats(&base);
        }
        leveled
    }

    /// The state the cutscene screen runs from: the field's state with the active record's live values
    /// (HP, Ki, experience) written in, so a sequence reads the current stats.
    pub(crate) fn state_for_cutscene(&self) -> GameState {
        let mut state = self.state.clone();
        if let Some(record) = state.records.get_mut(usize::from(state.active_record)) {
            sync_live_stats(record, &self.stats);
        }
        state
    }

    /// The attacker's combat bytes for the technique hits: STR, END and POW, the multipliers zero (as
    /// the projectile's hits use them).
    fn attacker_stats(&self) -> CombatStats {
        let strength = self
            .transformation
            .apply_multiplier(u32::from(self.stats.strength))
            .min(u32::from(u8::MAX)) as u8;
        let power = self
            .transformation
            .apply_multiplier(u32::from(self.stats.power))
            .min(u32::from(u8::MAX)) as u8;
        CombatStats {
            stat_0d: strength,
            stat_0e: self.stats.endurance,
            stat_0f: power,
            stat_10: 0,
            stat_11: 0,
        }
    }

    /// Cycles the leader's selected technique over its own list (`+0x15`, L press).
    fn cycle_technique(&mut self) {
        let view = party::PlayerView::player_one(&self.state);
        let count = u8::try_from(view.techniques(&self.state).len()).unwrap_or(u8::MAX);
        let index = view.record_index();
        if let Some(record) = self.state.records.get_mut(usize::from(index)) {
            let prev = record.technique_cursor();
            let next = cycle_selection(prev, count);
            record.set_technique_cursor(next);
            if next != prev {
                self.pending_sfx.push(44);
            }
        }
    }

    /// Takes the state a sequence ended with (`cutscene_screen::advance`). When the sequence changed
    /// the leader (accessor 149), the field's live stats move to the new leader's record: the old
    /// leader's live values are written back to its record first.
    pub(crate) fn adopt_sequence_state(&mut self, mut state: GameState) {
        let previous = self.state.leader();
        if state.leader() != previous {
            if let Some(record) = state.records.get_mut(usize::from(previous)) {
                sync_live_stats(record, &self.stats);
            }
            if let Some(record) = state.leader_record() {
                self.stats = buus_formats::items::effective_stats(record, &self.items);
            }
            // Clear any active transformation (e.g. Goku SSJ) when story switches leaders (Goku -> Gohan).
            self.transformation = TransformationState::default();
        }
        // Trigger overhead item-raise celebration (`BUG-0002` + Z-Artifacts) when a chest/script grants a new supply, Dragon Ball, Exhibit/Artifact, or gear item.
        if self.supply_pickup.is_none() {
            let gained_supply = (0u16..83).find(|&id| {
                state.supply_count(id).unwrap_or(0) > self.state.supply_count(id).unwrap_or(0)
            });
            if let Some(id) = gained_supply {
                self.start_supply_pickup(i32::from(id));
            } else if state.owned_ids().len() > self.state.owned_ids().len() {
                let item_id = state.owned_ids().last().copied().unwrap_or(5);
                self.start_supply_pickup(1000 + item_id as i32);
            }
        }
        self.state = state;
    }

    /// The field frame: the area, then the objects and the script actors, y-sorted with the player.
    pub(crate) fn compose(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        let (slot, frame_index) = self.current_player_pose();
        let profile = self.player_profile();
        // On World Map (0, 50, 1), GBA flight slots `13` (upright hover) and `14` (vertical
        // prone flight) store animation frames in the outer index (`0..3`) and front/back view
        // in the inner frame index (`0 = facing camera`, `1 = facing away / back view`),
        // visually verified on Gohan profile 97 (`BUG-0043`).
        let (player_slot, player_dir, player_frame) = if let Some(sequence) = self.defeat.as_ref() {
            // `DEFEAT_SLOT` (`0x11` = 17, `FUN_0801070E`) stores collapse keyframes `0..=2` in
            // the outer index and facing direction (`0..=3`) in the inner frame index.
            let step = usize::from(((256u16.saturating_sub(sequence.brightness())) / 80).min(2));
            (DEFEAT_SLOT, step, self.direction)
        } else if self.key.group == buus_formats::world_map::WORLD_MAP_GROUP
            && self.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID
            && !self.transformation.is_animating()
        {
            let anim = usize::try_from((self.anim_tick / 8) % 4).unwrap_or(0);
            if !self.walking {
                (FLY_HOVER_SLOT, 0, usize::from(self.direction == UP))
            } else if self.direction == DOWN {
                (FLY_DOWN_SLOT, anim, 0)
            } else if self.direction == UP {
                (FLY_DOWN_SLOT, anim, 1)
            } else {
                (FLY_PRONE_SLOT, self.direction, anim % 2)
            }
        } else {
            (slot, self.direction, frame_index)
        };
        let player = match self
            .sprites
            .frame(profile, player_slot, player_dir, player_frame)?
        {
            Some(frame) => Some(frame),
            None if self.defeat.is_some() => match self
                .sprites
                .frame(profile, KO_FALLBACK_SLOT, self.direction, 0)?
            {
                Some(frame) => Some(frame),
                None => self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?,
            },
            None if slot == TRANSFORM_SLOT => match self
                .sprites
                .frame(profile, KAMEHAMEHA_CHARGE_SLOT, self.direction, 0)?
            {
                Some(frame) => Some(frame),
                None => self
                    .sprites
                    .frame(profile, KI_CAST_SLOT, self.direction, 0)?
                    .or(self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?),
            },
            None if slot == REVERT_SLOT => self
                .sprites
                .frame(profile, KI_CAST_SLOT, self.direction, 0)?
                .or(self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?),
            None => self.sprites.frame(profile, IDLE_SLOT, self.direction, 0)?,
        };
        let camera = self.camera.pixels();
        let setup = FieldSetup::from_bundle(&self.bundle, self.key).unwrap_or(self.setup);
        let mut frame = render_field_frame_viewport_masked(
            &self.bundle,
            self.key,
            &setup,
            camera,
            buus_formats::field_camera::GBA_VIEWPORT,
            self.bg_visible_mask,
        )?;
        let obj_palette = self
            .bundle
            .obj_palette()
            .ok_or("the bundle has no OBJ palette")?;

        let player_x = self.position.x >> POSITION_SHIFT;
        let player_y = self.position.y >> POSITION_SHIFT;
        let walk_frame = WALK_CYCLE
            [(self.anim_tick / u32::from(WALK_CYCLE_TICKS)) as usize % WALK_CYCLE.len()];
        let active_script_profiles: std::collections::BTreeSet<usize> = self
            .objects
            .iter()
            .filter(|object| {
                object.is_present(&self.state, &self.gates)
                    && object.visible
                    && object.placed
                    && (object.script_spawned
                        || object.slot.is_some()
                        || (object.enemy.is_some() && object.gate.is_none()))
            })
            .map(|object| object.profile)
            .collect();
        let mut sprites: Vec<(i32, i32, SpriteFrame)> = Vec::new();
        for object in self.objects.iter().filter(|object| {
            object.is_present(&self.state, &self.gates)
                && object.visible
                && object.placed
                && !(!object.script_spawned
                    && object.slot.is_none()
                    && object.enemy.is_none()
                    && active_script_profiles.contains(&object.profile))
        }) {
            let direction = usize::from(if object.enemy.is_some() {
                object.render_facing
            } else {
                object.facing
            });
            let walking = if object.moving {
                self.sprites
                    .frame(object.profile, object.walk_slot, direction, walk_frame)?
            } else {
                None
            };
            let frame = match walking {
                Some(frame) => Some(frame),
                None => self
                    .sprites
                    .frame(object.profile, object.idle_slot, direction, 0)?,
            };
            if let Some(frame) = frame {
                let (x, y) = object.pixels();
                sprites.push((x, y, frame));
            }
        }
        let blink_hide = self.invuln_frames > 0
            && self.defeat.is_none()
            && (self.invuln_frames / 3).is_multiple_of(2);
        if let Some(player) = player
            && !blink_hide
            && (player_x != 0 || player_y != 0)
        {
            sprites.push((player_x, player_y, player));
        }
        // Farther (higher on screen) first, so nearer sprites overlap them.
        let layer_positions = self.map_layer_positions();
        buus_formats::field_view::draw_map_layer_overlays_in_viewport_positioned(
            &mut frame,
            buus_formats::gba::FRAME_WIDTH,
            buus_formats::gba::FRAME_HEIGHT,
            &self.bundle,
            self.key,
            camera,
            obj_palette,
            &self.map_layer_visible,
            &layer_positions,
        );
        // Draw the authentic GBA golden Super Saiyan Ki aura behind the player sprite.
        if (player_x != 0 || player_y != 0)
            && (self.transformation.is_transformed() || self.transformation.is_animating())
        {
            self.graphics.draw_transform_aura_behind_in_viewport(
                &mut frame,
                buus_formats::field_camera::GBA_VIEWPORT,
                self.transformation.active_form(),
                self.transformation.phase(),
                self.anim_tick,
                player_x,
                player_y,
                camera,
            );
        }
        sprites.sort_by_key(|(_, y, _)| *y);
        for (x, y, sprite) in sprites {
            draw_sprite(
                &mut frame,
                obj_palette,
                SpritePlacement {
                    frame: &sprite,
                    x: x - camera.0,
                    y: y - camera.1,
                },
            )?;
        }
        if (player_x != 0 || player_y != 0)
            && (self.transformation.is_transformed() || self.transformation.is_animating())
        {
            self.graphics.draw_transform_overlay_in_viewport(
                &mut frame,
                buus_formats::field_camera::GBA_VIEWPORT,
                self.transformation.active_form(),
                self.transformation.phase(),
                self.anim_tick,
                player_x,
                player_y,
                camera,
            );
        }
        for projectile in &self.projectiles {
            self.graphics
                .draw_projectile(&mut frame, projectile, camera);
        }
        if let Some(beam) = &self.beam {
            self.graphics.draw_beam(&mut frame, beam, camera);
        }
        if let Some(flame) = &self.flame {
            self.graphics.draw_flame(&mut frame, flame, camera);
        }
        if let Some(ball) = &self.final_ball {
            self.graphics.draw_final_flash(&mut frame, ball, camera);
        }
        for (effect, point) in self.script_effect_points() {
            self.graphics
                .draw_script_effect(&mut frame, &effect, point, camera);
        }
        if self.hud_shown {
            self.graphics.draw_hud(&mut frame, &self.stats)?;
        }
        if let Some(bar) = &self.opponent_bar {
            self.graphics
                .draw_opponent_bar(&mut frame, self.opponent_bar_length(), bar.slide.y)?;
        }
        Ok(frame)
    }
}

/// Writes what play changes into a record: current and maximum HP and Ki, and experience. The
/// field's working stats include equipment bonuses, so STR/POW/END/SPD are left as the record's
/// base values.
fn sync_live_stats(record: &mut buus_formats::game_state::PlayerRecord, live: &PlayerStats) {
    let mut stats = record.stats();
    stats.hp = live.hp;
    stats.max_hp = live.max_hp;
    stats.ki = live.ki;
    stats.max_ki = live.max_ki;
    stats.exp = live.exp;
    stats.stat_points = live.stat_points;
    record.set_stats(&stats);
}

/// Strict overlap, as the game's box tests use.
fn overlaps(a: HitBox, b: HitBox) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Applies one technique box to the hostile objects it overlaps, with `descriptor`: each living enemy
/// takes the hit (`CombatTables::strike_enemy`), and a defeated one is removed. Returns whether any
/// enemy was hit.
#[allow(clippy::too_many_arguments)]
fn strike_field_objects(
    objects: &mut [FieldObject],
    state: &GameState,
    gates: &ScriptGates,
    combat: &CombatTables,
    attacker: &CombatStats,
    rng: &mut GameRng,
    hit: HitBox,
    descriptor: HitDescriptor,
) -> bool {
    let mut any = false;
    for object in objects.iter_mut() {
        if !object.is_present(state, gates) || !overlaps(hit, object.hit_box()) {
            continue;
        }
        let Some((enemy, target)) = object.enemy.as_mut() else {
            continue;
        };
        if enemy.hp == 0 {
            continue;
        }
        let (_, result) = combat.strike_enemy(attacker, 0, target, descriptor, rng, enemy);
        any = true;
        if result == HitResult::Defeated {
            object.enemy = None;
            object.defeated = true;
        } else if descriptor == BASIC_MELEE_HIT {
            // Apply universal melee hit-flinch stun & directional knockback away from the hit center.
            let hit_cx = (hit.x0 + hit.x1) / 2;
            let hit_cy = (hit.y0 + hit.y1) / 2;
            let (ox, oy) = object.pixels();
            let dx = (ox + 8) - hit_cx;
            let dy = (oy + 4) - hit_cy;
            let (kx, ky) = if dx.abs() >= dy.abs() {
                (if dx < 0 { -640 } else { 640 }, 0)
            } else {
                (0, if dy < 0 { -640 } else { 640 })
            };
            object.apply_hit_flinch(kx, ky);
        } else {
            // Beam / projectile hits briefly flinch without knocking targets out of multi-hit beams.
            object.hurt_frames = object.hurt_frames.max(6);
        }
    }
    any
}

/// The map-dependent state for entering `key`: layer setup, collision bitmap, placed objects, the
/// default start (24.8 fixed point), and the camera.
type MapEntry = (
    FieldSetup,
    Vec<u8>,
    Vec<FieldObject>,
    (i32, i32),
    FieldCamera,
);

#[allow(clippy::too_many_arguments)]
fn enter_map(
    bundle: &ContentBundle,
    talk: &TalkTable,
    sprites: &SpriteLibrary,
    object_types: &ObjectSprites,
    object_records: &[ObjectType],
    object_roles: &ObjectRoles,
    key: MapKey,
    state: &GameState,
    gates: &ScriptGates,
) -> Result<MapEntry, Box<dyn Error>> {
    let map = bundle
        .map(key.group, key.area_id, key.selector)
        .ok_or("the map is not in assets/content")?;
    let mut collision = bundle
        .collision_bitmap(map)
        .map_or_else(|| vec![0xFF; COLLISION_BYTES], <[u8]>::to_vec);
    for rect in construction_rects(bundle, key, state, gates)? {
        write_rect(rect, &mut collision, false);
    }
    let walkers = walking_npc_objects(talk, key);
    for footprint in walkers
        .iter()
        .filter(|object| object.is_present(state, gates))
        .filter_map(|object| object.footprint)
    {
        write_rect(footprint, &mut collision, false);
    }
    let measured = FieldSetup::measured(key);
    let (setup, start, camera) = if let Some(setup) = measured {
        let camera = FieldCamera::from_map_state(
            SNAKE_WAY_CAMERA.0 << CAMERA_SHIFT,
            SNAKE_WAY_CAMERA.1 << CAMERA_SHIFT,
            (SNAKE_WAY_LIMITS.1 << 16) | SNAKE_WAY_LIMITS.0,
        );
        (setup, SNAKE_WAY_START, camera)
    } else {
        let setup = FieldSetup::from_bundle(bundle, key)?;
        let [width, height] = map.descriptor.dimensions_raw;
        let (limit_x, limit_y) = map_limits(map.descriptor.dimensions_raw);
        let start = (
            i32::from(width / 2) << POSITION_SHIFT,
            i32::from(height / 2) << POSITION_SHIFT,
        );
        let mut camera = FieldCamera {
            x: 0,
            y: 0,
            limit_x,
            limit_y,
        };
        camera.follow(start.0, start.1);
        (setup, start, camera)
    };
    let mut objects = load_objects(
        bundle,
        sprites,
        object_types,
        object_records,
        object_roles,
        key,
        &walker_entries(talk, key),
    )?;
    objects.extend(map_layer_objects(bundle, key));
    objects.extend(walkers);
    Ok((setup, collision, objects, start, camera))
}

/// The map's layer objects of a render-mode-0 map: one per layer record, with the record's index as
/// its object id (`FieldObject::map_layer`). The original builds them with `0x0800D15A` and
/// `0x0800D09E` for every record the count at descriptor +0x24 names (`FUN_08009420`, **confirmed**
/// for the branch and the record words; the objects are not drawn at their moved positions yet).
fn map_layer_objects(bundle: &ContentBundle, key: MapKey) -> Vec<FieldObject> {
    let Some(map) = bundle.map(key.group, key.area_id, key.selector) else {
        return Vec::new();
    };
    if map.descriptor.render_mode_raw != 0 {
        return Vec::new();
    }
    map.descriptor
        .layers
        .iter()
        .enumerate()
        .filter_map(|(index, layer)| {
            let id = i32::try_from(index).ok()?;
            let rect = layer
                .rect_words
                .map(|word| i32::try_from(word).unwrap_or(0));
            Some(FieldObject::map_layer(id, rect))
        })
        .collect()
}

/// The walking talk NPCs of `key` (`TalkTable::walking_npcs`): each is the actor of its trigger's
/// resource slot, placed at the trigger's box with the box as its solid footprint (the cells the
/// original blocks at load, `docs/re/story-harness.md`). The talk package walks it away later. The
/// trigger's activation gates the object (`FieldObject::is_present`), as the constructor's clear does.
fn walking_npc_objects(talk: &TalkTable, key: MapKey) -> Vec<FieldObject> {
    talk.walking_npcs(key.group, key.area_id)
        .into_iter()
        .filter_map(|trigger| {
            let slot = i32::from(trigger.resource_id?);
            let rect = trigger.rect;
            let mut object = script_actor_for(slot);
            object.position = (rect.x0 << POSITION_SHIFT, rect.y0 << POSITION_SHIFT);
            object.placed = true;
            object.script_spawned = false;
            object.footprint = Some([rect.x0, rect.y0, rect.x1, rect.y1]);
            object.gate = Some(transitions::Activation::from_word(trigger.activation_word));
            Some(object)
        })
        .collect()
}

/// Selector 0 means the area's default map. `FUN_080089A0` resolves it to selector 1 when the area
/// record's `+0x28` is 0 (`docs/re/field-flow.md`); the record's other case is not read, so when
/// the bundle has no selector 1 the area's lowest extracted selector is used (inferred).
fn resolve_selector(bundle: &ContentBundle, key: MapKey) -> MapKey {
    if key.selector != 0 || bundle.map(key.group, key.area_id, 0).is_some() {
        return key;
    }
    let lowest = bundle
        .manifest
        .maps
        .iter()
        .filter(|map| (map.group, map.area_id) == (key.group, key.area_id))
        .map(|map| map.selector)
        .min();
    let selector = if bundle.map(key.group, key.area_id, 1).is_some() {
        1
    } else {
        lowest.unwrap_or(0)
    };
    MapKey { selector, ..key }
}

/// The area's placed objects, each with its gate (`FieldObject::gate`) so the field shows it only
/// while the gate passes, with its sprite and the behaviour component of its type (record +0x08).
/// The rects the area's list 0 clears when it builds its parameter objects (`construction_footprints`).
fn construction_rects(
    bundle: &ContentBundle,
    key: MapKey,
    state: &GameState,
    gates: &ScriptGates,
) -> Result<Vec<[i32; 4]>, Box<dyn Error>> {
    let Some(record) = bundle
        .manifest
        .areas
        .iter()
        .find(|area| (area.group, area.area_id) == (key.group, key.area_id))
    else {
        return Ok(Vec::new());
    };
    let spawns = parse_area_spawns(record)?;
    Ok(construction_footprints(&spawns.spawns, |activation| {
        gates.passes(activation, state)
    }))
}

/// The list 0 entries of `key` that are walking talk NPCs. Each is built once, by
/// `walking_npc_objects` (the slot-bound actor), not again as a parameter object.
fn walker_entries(talk: &TalkTable, key: MapKey) -> Vec<usize> {
    talk.walking_npcs(key.group, key.area_id)
        .iter()
        .map(|trigger| trigger.list_index)
        .collect()
}

fn load_objects(
    bundle: &ContentBundle,
    sprites: &SpriteLibrary,
    object_types: &ObjectSprites,
    object_records: &[ObjectType],
    object_roles: &ObjectRoles,
    key: MapKey,
    walker_entries: &[usize],
) -> Result<Vec<FieldObject>, Box<dyn Error>> {
    let Some(record) = bundle
        .manifest
        .areas
        .iter()
        .find(|area| (area.group, area.area_id) == (key.group, key.area_id))
    else {
        return Ok(Vec::new());
    };
    let spawns = parse_area_spawns(record)?;
    let mut objects = Vec::new();
    for (index, spawn) in spawns.spawns.iter().enumerate() {
        if spawn.factory == Factory::ParamObject && walker_entries.contains(&index) {
            continue;
        }
        if let Some(object) = placed_object(
            sprites,
            object_types,
            object_records,
            object_roles,
            key,
            index,
            spawn,
        )? {
            objects.push(object);
        }
    }
    Ok(objects)
}

/// The field object of list-0 entry `index` of `key`, built as the area load builds it. `None` when the entry
/// has no position, profile or sprite. The object keeps the entry's activation word as its gate.
fn placed_object(
    sprites: &SpriteLibrary,
    object_types: &ObjectSprites,
    object_records: &[ObjectType],
    object_roles: &ObjectRoles,
    key: MapKey,
    index: usize,
    spawn: &SpawnEntry,
) -> Result<Option<FieldObject>, Box<dyn Error>> {
    // A parameter object is built at its construction position (`construction_position`).
    let (Some(position), Some(profile)) = (
        spawn.position().or_else(|| spawn.construction_position()),
        spawn_profile_index(spawn),
    ) else {
        return Ok(None);
    };
    let profile = usize::try_from(profile)?;
    if sprites.frame(profile, IDLE_SLOT, DOWN, 0)?.is_none() {
        return Ok(None);
    }
    let type_index = spawn
        .type_index()
        .and_then(|index| u16::try_from(index).ok());
    let component = type_index
        .and_then(|index| object_types.type_sprite(index))
        .map(|kind| kind.component);
    let role = object_roles.role_for_spawn(spawn);
    let enemy = type_index
        .and_then(|index| object_records.get(usize::from(index)))
        .filter(|record| {
            matches!(role, ObjectRole::Enemy | ObjectRole::Unknown) && record.has_counter()
        })
        .and_then(|record| {
            EnemyState::spawn(record.counter_max).map(|state| (state, record.stats))
        });
    // Type 8 enemies run the class controller (`enemy_hop`) instead of a behaviour tree.
    let hop_enemy = type_index == Some(HOP_ENEMY_TYPE) && enemy.is_some();
    let experience = match (enemy.is_some(), type_index) {
        (true, Some(index)) => object_records
            .get(usize::from(index))
            .map_or(0, |record| defeat_experience(record.header)),
        _ => 0,
    };
    let mut object = FieldObject::new(
        profile,
        (i32::from(position.x), i32::from(position.y)),
        if hop_enemy { None } else { component },
        enemy,
    );
    object.experience = experience;
    object.stats = type_index
        .and_then(|index| object_records.get(usize::from(index)))
        .map(|record| record.stats)
        .unwrap_or_default();
    object.hop = hop_enemy.then(|| EnemyHop::new(object.position.0, object.position.1, 0, 0));
    object.grab_rush =
        (spawn.is_grab_rush_host() && object.enemy.is_some()).then(GrabRushController::new);
    object.gate = Some(spawn.activation);
    if spawn.factory == Factory::ParamObject {
        // The constructor clears the object's rect (`construction_footprints`), and the wander
        // (if the trigger moves) keeps that rect as its footprint.
        object.footprint = spawn.construction_position().map(|position| {
            let x = i32::from(position.x);
            let y = i32::from(position.y);
            [
                x,
                y,
                x + CONSTRUCTED_FOOTPRINT[0],
                y + CONSTRUCTED_FOOTPRINT[1],
            ]
        });
        object.wander = crate::wander::parameters(key, index).map(crate::wander::Wander::new);
    }
    // The field object factory passes the entry's list index, which the constructor stores as
    // the placement id (`FUN_0800F68C` into `FUN_0800FD74`, **confirmed**). The other factories'
    // ids are open and stay field-made.
    if spawn.factory == Factory::FieldObject {
        object.placement = i32::try_from(index).unwrap_or(FIELD_MADE_PLACEMENT);
    }
    Ok(Some(object))
}

/// The direction to face: a newly pressed direction wins, then the current one if still held, then
/// vertical before horizontal.
fn held_direction(input: &GameInput, current: usize) -> Option<usize> {
    let candidates = [
        (GameButton::Up, UP),
        (GameButton::Down, DOWN),
        (GameButton::Right, RIGHT),
        (GameButton::Left, LEFT),
    ];
    candidates
        .iter()
        .find(|(button, _)| input.just_pressed(*button))
        .or_else(|| {
            candidates
                .iter()
                .find(|(button, direction)| *direction == current && input.held(*button))
        })
        .or_else(|| candidates.iter().find(|(button, _)| input.held(*button)))
        .map(|(_, direction)| *direction)
}

/// The screens the field can hand over to.
#[derive(SystemParam)]
pub struct FieldExits<'w> {
    cutscene: ResMut<'w, CutsceneFlow>,
    pause: ResMut<'w, PauseFlow>,
    save: ResMut<'w, SaveSelectFlow>,
}

pub fn tick_field(
    input: Res<PlayerInput>,
    keys: Option<Res<bevy::prelude::ButtonInput<bevy::prelude::KeyCode>>>,
    mut prev_hotkeys: bevy::prelude::Local<(bool, bool)>,
    mut field: ResMut<FieldScene>,
    mut exits: FieldExits,
    mut menus: ResMut<MenuFlow>,
    mut screen: ResMut<Screen>,
    mut soundtrack: ResMut<Soundtrack>,
    mut sfx: MessageWriter<PlaySfx>,
) {
    let i_down = keys
        .as_deref()
        .is_some_and(|k| k.pressed(bevy::prelude::KeyCode::KeyI));
    let c_down = keys
        .as_deref()
        .is_some_and(|k| k.pressed(bevy::prelude::KeyCode::KeyC));
    let i_edge = i_down && !prev_hotkeys.0;
    let c_edge = c_down && !prev_hotkeys.1;
    *prev_hotkeys = (i_down, c_down);
    if field.tick_defeat(input.just_pressed(GameButton::A)) {
        return_to_title(&mut menus, &mut screen);
        return;
    }
    let hotkey_tab = if i_edge {
        Some(buus_formats::pause_menu::PauseTab::Inventory)
    } else if c_edge {
        Some(buus_formats::pause_menu::PauseTab::Status)
    } else {
        None
    };
    if !field.defeat_running()
        && (input.just_pressed(GameButton::Start) || hotkey_tab.is_some())
        && open_from_field(&field, &mut exits.pause, menus.options())
    {
        if let Some(tab) = hotkey_tab {
            exits.pause.set_tab(tab);
        }
        sfx.write(PlaySfx(
            buus_formats::menus::SoundEffect::Confirm.bank_index() as usize,
        ));
        *screen = Screen::Pause;
        return;
    }
    field.step(&input);
    if let Some(request) = field.take_save_request() {
        exits.save.open_save_mode(request);
        *screen = Screen::SaveSelect;
        return;
    }
    if field.song.is_some() {
        soundtrack.wanted = field.song;
    }
    for effect in field.pending_sfx.drain(..) {
        sfx.write(PlaySfx(effect));
    }
    if hand_to_cutscene(&mut field, &mut exits.cutscene) {
        // The original runs the handed-over record in the frame of the press (a zone's bytecode is
        // called from the walker's frame, `docs/re/area-spawns.md`, section 7): its first step runs now.
        let (ended, effects) = advance(&mut exits.cutscene, &mut field, &input);
        play_effects(effects, &mut soundtrack, &mut sfx);
        *screen = if ended {
            Screen::Field
        } else {
            Screen::Cutscene
        };
    }
}

/// Hands the field's pending talk, package zone or zone program to the cutscene screen, from the
/// field's current state. Returns whether the cutscene opened.
fn hand_to_cutscene(field: &mut FieldScene, cutscene: &mut CutsceneFlow) -> bool {
    if let Some(package) = field
        .pending_talk
        .take()
        .or_else(|| field.pending_zone.take())
    {
        return cutscene.start_on_entry(package, field.state_for_cutscene());
    }
    if let Some(package) = field
        .pending_defeat
        .take()
        .or_else(|| field.pending_defeat_queue.pop_front())
    {
        if field.pending_defeat.is_none() {
            field.pending_defeat = field.pending_defeat_queue.pop_front();
        }
        return cutscene.start(package, field.state_for_cutscene());
    }
    if let Some(package) = field.pending_door_package.take() {
        return cutscene.start(package, field.state_for_cutscene());
    }
    if let Some(program) = field.pending_zone_program.take() {
        cutscene.start_program(program, field.state_for_cutscene());
        return true;
    }
    if field.pending_level_up.take().is_some() {
        return cutscene.start(LEVEL_UP_SEQUENCE, field.state_for_cutscene());
    }
    false
}

/// Computes the leader's current EXP bar segments (`0..=72`) for the authentic metallic GBA HUD.
fn hud_exp_segments(field: &FieldScene) -> u8 {
    let level = field.combat.level_from_xp(field.stats.exp);
    let cur_floor = field.combat.xp_for_level(level).unwrap_or(0);
    let next_floor = field
        .combat
        .xp_for_level(level.saturating_add(1))
        .unwrap_or(cur_floor);
    if next_floor <= cur_floor {
        return 72;
    }
    let gained = field.stats.exp.saturating_sub(cur_floor);
    let span = next_floor - cur_floor;
    u8::try_from((u64::from(gained) * 72 / u64::from(span)).min(72)).unwrap_or(0)
}

/// Renders the unified hybrid Original-GBA + Widescreen Field HUD (`BUG-0010`), authentic GBA
/// opponent bar, and live Scouter & Dragon Radar overlay when toggled via `Select` (`M`).
pub(crate) fn draw_remaster_hud(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    field: &FieldScene,
    camera: (i32, i32),
    text: &GameText,
) {
    use crate::game_text::{ALIGN_LEFT, draw_ascii_in, fill_rect_in};
    let viewport = buus_formats::field_camera::FieldViewport {
        width: u32::try_from(vw).unwrap_or(426),
        height: u32::try_from(vh).unwrap_or(240),
    };

    // 0. Live Scouter CRT visor tint + target lock-on + Dragon Radar (drawn behind the crisp HUD)
    if field.scouter_active {
        draw_scouter_and_radar_in_viewport(frame, vw, vh, field, camera, text);
    }

    let (hp, max_hp) = field.player_hp();
    let (ki, max_ki) = field.player_ki();
    let zenie = field.state.zenie();
    let tech_id = field.active_technique_id();

    // 1. Real Character Portrait Badge (leftmost, 28x28 gold-bezel frame at (5, 5))
    let (px, py) = (5, 5);
    fill_rect_in(frame, vw, vh, px, py, 28, 28, [224, 172, 44, 255]);
    fill_rect_in(frame, vw, vh, px + 1, py + 1, 26, 26, [12, 18, 36, 240]);
    fill_rect_in(frame, vw, vh, px + 2, py + 2, 24, 1, [72, 108, 176, 255]);
    let leader_char = usize::from(field.state.leader_character().unwrap_or(2));
    let portrait_id = CHAR_PORTRAIT_IDS.get(leader_char).copied().unwrap_or(57);
    if let Some(portrait) = field.carved_art.get(6, portrait_id).or_else(|| field.carved_art.get(6, 57)) {
        blit_carved_rgba(frame, vw, vh, portrait, px + 2, py + 2);
    } else {
        // Clean dark-gold silhouette fallback when carved_pack.bin is absent
        fill_rect_in(frame, vw, vh, px + 8, py + 6, 12, 10, [48, 72, 124, 255]);
        fill_rect_in(frame, vw, vh, px + 5, py + 17, 18, 9, [48, 72, 124, 255]);
    }

    // 2. Authentic Metallic 80x16 GBA HUD Frame at (35, 5) with live 32x16 carved technique icon
    let hud_x = px + 30;
    let hud_y = py;
    let exp_segs = hud_exp_segments(field);
    let tech_icon = if tech_id != 0 {
        field
            .carved_art
            .get(0, u16::from(tech_id))
            .map(|s| (s.width, s.height, s.rgba.as_slice()))
    } else {
        None
    };
    let _ = field.graphics.draw_hud_at_in_viewport(
        frame,
        viewport,
        &field.stats,
        exp_segs,
        hud_x,
        hud_y,
        tech_icon,
    );

    // Compact technique-name / level glass pill directly right of the 80x16 metallic HUD
    let pill_x = hud_x + 81;
    let pill_w = 56;
    blend_rect_in(frame, vw, vh, pill_x, hud_y, pill_w, 16, [10, 16, 32, 210]);
    fill_rect_in(frame, vw, vh, pill_x, hud_y, pill_w, 1, [212, 164, 44, 235]);
    fill_rect_in(frame, vw, vh, pill_x, hud_y + 15, pill_w, 1, [92, 116, 164, 210]);
    if tech_id != 0 {
        let (label, _accent, core) = technique_hud_style(tech_id);
        let short_label = if label.len() > 9 { &label[..9] } else { label };
        draw_ascii_in(
            frame,
            vw,
            vh,
            &text.small,
            short_label,
            pill_x + 3,
            hud_y - 13,
            ALIGN_LEFT,
            core,
        );
    } else {
        let level = field.combat.level_from_xp(field.stats.exp);
        let lv_txt = format!("LV {level}");
        draw_ascii_in(
            frame,
            vw,
            vh,
            &text.small,
            &lv_txt,
            pill_x + 4,
            hud_y - 13,
            ALIGN_LEFT,
            [255, 226, 112, 255],
        );
    }

    // Flashing carved 32x16 HUD STAT badge when unspent stat points are available
    if field.stats.stat_points > 0 {
        let stat_frame = u16::from((field.anim_tick / 12).is_multiple_of(2));
        if let Some(stat_icon) = field.carved_art.get(4, stat_frame) {
            blit_carved_rgba(frame, vw, vh, stat_icon, pill_x + pill_w + 3, hud_y);
        }
    }

    // 3. Compact Translucent Widescreen Stat Strip tucked cleanly underneath (aligns with portrait bottom)
    let strip_x = hud_x;
    let strip_y = hud_y + 17;
    let strip_w = 137;
    let strip_h = 11;
    blend_rect_in(frame, vw, vh, strip_x, strip_y, strip_w, strip_h, [10, 14, 28, 205]);
    fill_rect_in(frame, vw, vh, strip_x, strip_y + strip_h - 1, strip_w, 1, [212, 164, 44, 225]);
    let hp_col = if hp * 4 <= max_hp {
        [255, 116, 104, 255]
    } else {
        [168, 252, 184, 255]
    };
    let hp_txt = format!("{hp}/{max_hp}");
    let ki_txt = format!("{ki}/{max_ki}");
    let z_txt = format!("{zenie}");
    draw_ascii_in(frame, vw, vh, &text.small, &hp_txt, strip_x + 3, strip_y - 16, ALIGN_LEFT, hp_col);
    draw_ascii_in(
        frame,
        vw,
        vh,
        &text.small,
        &ki_txt,
        strip_x + 49,
        strip_y - 16,
        ALIGN_LEFT,
        [156, 228, 255, 255],
    );
    let coin_x = strip_x + 93;
    if let Some(coin) = field.carved_art.get(3, 3) {
        blit_carved_rgba(frame, vw, vh, coin, coin_x, strip_y + 1);
    }
    draw_ascii_in(
        frame,
        vw,
        vh,
        &text.small,
        &z_txt,
        coin_x + 10,
        strip_y - 16,
        ALIGN_LEFT,
        [252, 220, 88, 255],
    );

    // 4. Authentic Metallic GBA Boss / Enemy HP Bar (top-right)
    if field.opponent_bar.is_some() {
        let bar_len = field.opponent_bar_length();
        let bx = i32::try_from(vw).unwrap_or(426) - 96;
        let by = 5;
        blend_rect_in(frame, vw, vh, bx, by, 91, 14, [16, 10, 18, 215]);
        fill_rect_in(frame, vw, vh, bx, by, 91, 1, [224, 172, 44, 240]);
        fill_rect_in(frame, vw, vh, bx, by + 13, 91, 1, [224, 172, 44, 200]);
        draw_ascii_in(frame, vw, vh, &text.small, "FOE", bx + 4, by - 14, ALIGN_LEFT, [255, 208, 104, 255]);
        let _ = field
            .graphics
            .draw_opponent_bar_at_in_viewport(frame, viewport, bar_len, bx + 24, by + 3);
    }
}

/// Renders the live GBA Scouter CRT green scanline visor, carved target lock-on cursor,
/// power-level readout card, and Dragon Radar widget when `field.scouter_active` is true.
fn draw_scouter_and_radar_in_viewport(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    field: &FieldScene,
    camera: (i32, i32),
    text: &GameText,
) {
    use crate::game_text::{ALIGN_LEFT, draw_ascii_in, fill_rect_in};
    let vw_i = i32::try_from(vw).unwrap_or(426);
    let vh_i = i32::try_from(vh).unwrap_or(240);

    // 1. Subtle authentic CRT green scanline visor tint across viewport
    for y in 0..vh {
        let (r, g, b, a) = if y % 2 == 0 {
            (10u16, 44u16, 18u16, 30u16)
        } else {
            (20u16, 92u16, 36u16, 16u16)
        };
        let inv = 255 - a;
        let row = y * vw;
        for x in 0..vw {
            let di = (row + x) * 4;
            frame[di] = ((r * a + u16::from(frame[di]) * inv) / 255) as u8;
            frame[di + 1] = ((g * a + u16::from(frame[di + 1]) * inv) / 255) as u8;
            frame[di + 2] = ((b * a + u16::from(frame[di + 2]) * inv) / 255) as u8;
        }
    }

    // Crisp green visor corner framing brackets
    let brk = [88, 240, 120, 190];
    fill_rect_in(frame, vw, vh, 2, 2, 10, 1, brk);
    fill_rect_in(frame, vw, vh, 2, 2, 1, 10, brk);
    fill_rect_in(frame, vw, vh, vw_i - 12, 2, 10, 1, brk);
    fill_rect_in(frame, vw, vh, vw_i - 3, 2, 1, 10, brk);
    fill_rect_in(frame, vw, vh, 2, vh_i - 3, 10, 1, brk);
    fill_rect_in(frame, vw, vh, 2, vh_i - 12, 1, 10, brk);
    fill_rect_in(frame, vw, vh, vw_i - 12, vh_i - 3, 10, 1, brk);
    fill_rect_in(frame, vw, vh, vw_i - 3, vh_i - 12, 1, 10, brk);

    // 2. Collect visible enemies (priority) or NPCs in viewport and lock carved target_cursor
    let (px, py) = field.player_pixels();
    let mut candidates: Vec<(bool, i32, i32, i32, usize)> = field
        .objects
        .iter()
        .enumerate()
        .filter(|(_, o)| o.visible && o.placed && !o.defeated)
        .filter_map(|(idx, o)| {
            let (ox, oy) = o.pixels();
            let sx = ox - camera.0;
            let sy = oy - camera.1;
            if sx < -16 || sx > vw_i + 16 || sy < -16 || sy > vh_i + 16 {
                return None;
            }
            let dist_sq = (ox - px).saturating_mul(ox - px) + (oy - py).saturating_mul(oy - py);
            Some((o.enemy.is_some(), dist_sq, sx, sy, idx))
        })
        .collect();
    // Sort enemies first, then closest to player
    candidates.sort_by_key(|&(is_enemy, dist_sq, _, _, _)| (!is_enemy, dist_sq));

    let locked = if candidates.is_empty() {
        None
    } else {
        let pick = candidates[field.scouter_target_idx % candidates.len()];
        let (_, _, sx, sy, obj_idx) = pick;
        let pulse = (field.anim_tick / 5).is_multiple_of(2);
        let lock_tint = if pulse {
            [112, 255, 136, 255]
        } else {
            [255, 232, 88, 255]
        };
        if let Some(cursor) = field.carved_art.get(3, 4) {
            blit_carved_tinted_rgba(
                frame,
                vw,
                vh,
                cursor,
                sx - (cursor.width as i32 / 2),
                sy - (cursor.height as i32 / 2) - 8,
                lock_tint,
            );
        }
        Some((obj_idx, sx, sy))
    };

    // 3. Sleek Scouter Readout Card (top-right, below opponent bar if present)
    let card_w = 114;
    let card_h = 46;
    let cx = vw_i - card_w - 5;
    let cy = if field.opponent_bar.is_some() { 22 } else { 5 };
    blend_rect_in(frame, vw, vh, cx, cy, card_w, card_h, [6, 26, 12, 224]);
    fill_rect_in(frame, vw, vh, cx, cy, card_w, 1, [224, 176, 48, 240]);
    fill_rect_in(frame, vw, vh, cx, cy + card_h - 1, card_w, 1, [88, 224, 120, 210]);
    fill_rect_in(frame, vw, vh, cx, cy, 1, card_h, [88, 224, 120, 180]);
    fill_rect_in(frame, vw, vh, cx + card_w - 1, cy, 1, card_h, [88, 224, 120, 180]);

    let green_hi = [168, 255, 184, 255];
    let green_mid = [104, 236, 136, 255];
    let gold_hi = [255, 228, 108, 255];

    if let Some((obj_idx, _, _)) = locked {
        let obj = &field.objects[obj_idx];
        let (ox, oy) = obj.pixels();
        let dist = (((ox - px) as f32).hypot((oy - py) as f32)) as i32;
        if let Some((enemy, cstats)) = &obj.enemy {
            let is_boss = enemy.counter_max >= 500 || obj.experience >= 150;
            let header = if is_boss { "SCOUTER: BOSS" } else { "SCOUTER: FOE" };
            let power_level = enemy
                .counter_max
                .saturating_mul(38)
                .saturating_add(u32::from(cstats.stat_0d).saturating_mul(110))
                .saturating_add(u32::from(cstats.stat_0e).saturating_mul(95))
                .saturating_add(u32::from(cstats.stat_0f).saturating_mul(75))
                .max(120);
            let est_lv = ((enemy.counter_max / 35) + 1).clamp(1, 200);
            let pwr_txt = format!("PWR:{power_level}");
            let hp_txt = format!("HP:{}/{}", enemy.hp, enemy.counter_max);
            let meta_txt = format!("LV:{est_lv} DST:{dist}");
            draw_ascii_in(frame, vw, vh, &text.small, header, cx + 4, cy - 15, ALIGN_LEFT, gold_hi);
            draw_ascii_in(frame, vw, vh, &text.small, &pwr_txt, cx + 4, cy - 5, ALIGN_LEFT, green_hi);
            draw_ascii_in(frame, vw, vh, &text.small, &hp_txt, cx + 4, cy + 5, ALIGN_LEFT, green_mid);
            draw_ascii_in(frame, vw, vh, &text.small, &meta_txt, cx + 4, cy + 15, ALIGN_LEFT, green_mid);
        } else {
            let pwr_txt = "PWR: 5".to_string();
            let meta_txt = format!("STATUS:NPC DST:{dist}");
            draw_ascii_in(frame, vw, vh, &text.small, "SCOUTER: NPC", cx + 4, cy - 15, ALIGN_LEFT, gold_hi);
            draw_ascii_in(frame, vw, vh, &text.small, &pwr_txt, cx + 4, cy - 5, ALIGN_LEFT, green_hi);
            draw_ascii_in(frame, vw, vh, &text.small, &meta_txt, cx + 4, cy + 5, ALIGN_LEFT, green_mid);
            draw_ascii_in(frame, vw, vh, &text.small, "R:NEXT  M:OFF", cx + 4, cy + 15, ALIGN_LEFT, [144, 212, 160, 255]);
        }
    } else {
        draw_ascii_in(frame, vw, vh, &text.small, "SCOUTER: SCAN", cx + 4, cy - 15, ALIGN_LEFT, gold_hi);
        draw_ascii_in(frame, vw, vh, &text.small, "NO SIGNAL", cx + 4, cy - 3, ALIGN_LEFT, green_mid);
        draw_ascii_in(frame, vw, vh, &text.small, "M:CLOSE", cx + 4, cy + 12, ALIGN_LEFT, [144, 212, 160, 255]);
    }

    // 4. Compact Dragon Radar Widget (bottom-left, 48x48 green grid with gold bezel)
    let r_size = 48;
    let rx = 6;
    let ry = vh_i - r_size - 6;
    let rcx = rx + r_size / 2;
    let rcy = ry + r_size / 2;
    blend_rect_in(frame, vw, vh, rx, ry, r_size, r_size, [6, 30, 14, 224]);
    // Gold outer bezel
    fill_rect_in(frame, vw, vh, rx, ry, r_size, 1, [224, 176, 48, 240]);
    fill_rect_in(frame, vw, vh, rx, ry + r_size - 1, r_size, 1, [224, 176, 48, 240]);
    fill_rect_in(frame, vw, vh, rx, ry, 1, r_size, [224, 176, 48, 240]);
    fill_rect_in(frame, vw, vh, rx + r_size - 1, ry, 1, r_size, [224, 176, 48, 240]);
    // Green radar grid lines (8px intervals)
    let grid_col = [36, 112, 56, 170];
    for step in (8..r_size).step_by(8) {
        blend_rect_in(frame, vw, vh, rx + step, ry + 1, 1, r_size - 2, grid_col);
        blend_rect_in(frame, vw, vh, rx + 1, ry + step, r_size - 2, 1, grid_col);
    }
    // Crosshair axes
    blend_rect_in(frame, vw, vh, rcx, ry + 1, 1, r_size - 2, [72, 184, 96, 190]);
    blend_rect_in(frame, vw, vh, rx + 1, rcy, r_size - 2, 1, [72, 184, 96, 190]);

    let blip_pulse = (field.anim_tick / 6).is_multiple_of(2);
    let plot_blip = |frame: &mut [u8], wx: i32, wy: i32, col: [u8; 4]| {
        // Scale 10 world pixels -> 1 radar pixel (220px world radius)
        let dx = ((wx - px) / 10).clamp(-(r_size / 2 - 3), r_size / 2 - 3);
        let dy = ((wy - py) / 10).clamp(-(r_size / 2 - 3), r_size / 2 - 3);
        fill_rect_in(frame, vw, vh, rcx + dx - 1, rcy + dy - 1, 2, 2, col);
    };

    // Golden blips: save circles & ground drops
    let gold_blip = if blip_pulse {
        [255, 232, 72, 255]
    } else {
        [236, 172, 32, 255]
    };
    for circle in &field.save_circles {
        if circle.group == field.key.group && circle.area_id == field.key.area_id {
            let sx = (circle.rect[0] + circle.rect[2]) / 2;
            let sy = (circle.rect[1] + circle.rect[3]) / 2;
            plot_blip(frame, sx, sy, gold_blip);
        }
    }
    for drop in &field.ground_drops {
        plot_blip(frame, drop.x, drop.y, gold_blip);
    }
    // Red blips for enemies, cyan blips for NPCs
    for obj in &field.objects {
        if !obj.visible || !obj.placed || obj.defeated {
            continue;
        }
        let (ox, oy) = obj.pixels();
        let col = if obj.enemy.is_some() {
            [255, 76, 76, 255]
        } else {
            [96, 224, 255, 255]
        };
        plot_blip(frame, ox, oy, col);
    }
    // Player center marker (bright white/cyan 3x3 cross)
    fill_rect_in(frame, vw, vh, rcx - 1, rcy - 1, 3, 3, [240, 255, 248, 255]);
}

/// Short HUD label, border accent, and bright core color for each GBA technique (`0..=23`).
fn technique_hud_style(tech_id: u8) -> (&'static str, [u8; 4], [u8; 4]) {
    match tech_id {
        1 => ("BANSHEE", [232, 92, 240, 255], [255, 196, 255, 255]),
        2 => ("BIG BANG", [96, 176, 255, 255], [210, 242, 255, 255]),
        3 => ("BB KAME", [156, 128, 255, 255], [232, 224, 255, 255]),
        4 => ("BURNING", [255, 124, 48, 255], [255, 220, 152, 255]),
        5 => ("DRGN FIST", [255, 196, 48, 255], [255, 244, 168, 255]),
        6 => ("ELEC KAME", [255, 212, 64, 255], [244, 255, 180, 255]),
        7 => ("KI BLAST", [248, 196, 48, 255], [255, 242, 160, 255]),
        8 => ("NRG PUNCH", [255, 152, 56, 255], [255, 228, 160, 255]),
        9 => ("NRG SWORD", [112, 232, 255, 255], [228, 252, 255, 255]),
        10 => ("FINAL FLSH", [255, 216, 48, 255], [255, 250, 184, 255]),
        11 => ("FLM KAME", [255, 88, 48, 255], [255, 208, 148, 255]),
        12 => ("FUSION", [255, 168, 88, 255], [255, 236, 196, 255]),
        13 => ("GHOST ATK", [216, 236, 255, 255], [255, 255, 255, 255]),
        14 => ("INST TRANS", [56, 240, 220, 255], [208, 255, 248, 255]),
        15 => ("KAMEHAMEHA", [56, 196, 255, 255], [216, 248, 255, 255]),
        16 => ("KAMEKAMEHA", [88, 212, 255, 255], [224, 250, 255, 255]),
        17 => ("MASENKOHA", [255, 208, 56, 255], [255, 246, 176, 255]),
        18 | 19 => ("SAIYAMAN", [72, 216, 112, 255], [208, 255, 216, 255]),
        20 | 21 | 22 => ("SUPER SIYN", [255, 216, 48, 255], [255, 252, 184, 255]),
        23 => ("VOLLEYBALL", [240, 128, 255, 255], [255, 220, 255, 255]),
        _ => ("TECHNIQUE", [160, 196, 240, 255], [224, 240, 255, 255]),
    }
}


/// Draws the Capsule Corp top-center World Map location banner & flight prompt on `(0, 50, 1)`.
fn draw_world_map_banner(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    field: &FieldScene,
    text: &GameText,
) {
    let (px, py) = field.player_pixels();
    let vw_i = i32::try_from(vw).unwrap_or(426);
    let banner = field.world_map_zones.banner_at_filtered(px, py, |act| {
        act == 0
            || field
                .gates
                .passes(buus_formats::area_spawns::Activation::Script(act), &field.state)
    });
    let location_name = banner.and_then(|b| buus_formats::world_map::banner_name(b.payload_id));
    let can_land = field
        .world_map_zones
        .landing_at_filtered(px, py, |act| {
            act == 0
                || field
                    .gates
                    .passes(buus_formats::area_spawns::Activation::Script(act), &field.state)
        })
        .is_some();

    let (title, subtitle, bg_col, border_col, title_col, sub_col) = match (location_name, can_land) {
        (Some(name), true) => (
            name,
            "PRESS A TO LAND",
            [8, 36, 26, 220],
            [52, 224, 158, 255],
            [248, 254, 252, 255],
            [110, 255, 200, 255],
        ),
        (Some(name), false) => (
            name,
            "FLY CLOSER TO LAND",
            [12, 24, 46, 212],
            [96, 176, 255, 235],
            [244, 248, 255, 255],
            [168, 212, 255, 255],
        ),
        (None, true) => (
            "LANDING ZONE",
            "PRESS A TO LAND",
            [8, 36, 26, 220],
            [52, 224, 158, 255],
            [248, 254, 252, 255],
            [110, 255, 200, 255],
        ),
        (None, false) => (
            "EARTH OVERWORLD",
            "SHIFT: BOOST FLIGHT",
            [10, 18, 36, 192],
            [88, 152, 232, 210],
            [224, 236, 255, 255],
            [156, 192, 238, 255],
        ),
    };

    let bw = 136i32;
    let bh = 24i32;
    let bx = (vw_i - bw) / 2;
    let by = 8i32;
    crate::ui_theme::blend_rect_in(frame, vw, vh, bx, by, bw, bh, bg_col);
    crate::game_text::fill_rect_in(frame, vw, vh, bx, by, bw, 1, border_col);
    crate::game_text::fill_rect_in(frame, vw, vh, bx, by + bh - 1, bw, 1, border_col);
    crate::game_text::fill_rect_in(frame, vw, vh, bx, by, 2, bh, border_col);
    crate::game_text::fill_rect_in(frame, vw, vh, bx + bw - 2, by, 2, bh, border_col);
    // `text.small` glyph cap top is 16px below `y`.
    crate::game_text::draw_ascii_in(
        frame,
        vw,
        vh,
        &text.small,
        title,
        bx + bw / 2,
        by + 3 - 16,
        crate::game_text::ALIGN_CENTRE,
        title_col,
    );
    crate::game_text::draw_ascii_in(
        frame,
        vw,
        vh,
        &text.small,
        subtitle,
        bx + bw / 2,
        by + 13 - 16,
        crate::game_text::ALIGN_CENTRE,
        sub_col,
    );
}

pub fn render_field(
    field: Res<FieldScene>,
    text: Res<GameText>,
    coop: Option<Res<crate::net_coop::NetCoop>>,
    display: Option<Res<crate::display::DisplayViewport>>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let viewport = display.map_or(buus_formats::field_camera::GBA_VIEWPORT, |d| d.viewport);
    let vw = usize::try_from(viewport.width).unwrap_or(240);
    let vh = usize::try_from(viewport.height).unwrap_or(160);
    match field.compose_viewport(viewport) {
        Ok((mut frame, camera)) => {
            if viewport != buus_formats::field_camera::GBA_VIEWPORT && field.hud_shown {
                draw_remaster_hud(&mut frame, vw, vh, &field, camera, &text);
            }
            if field.key.group == buus_formats::world_map::WORLD_MAP_GROUP
                && field.key.area_id == buus_formats::world_map::WORLD_MAP_AREA_ID
            {
                draw_world_map_banner(&mut frame, vw, vh, &field, &text);
            }
            if let Some(coop) = coop.as_deref() {
                crate::net_coop::draw_coop_overlay(&mut frame, vw, vh, camera, &field, coop, &text);
            }
            if let Some(sequence) = field.defeat.as_ref() {
                if viewport == buus_formats::field_camera::GBA_VIEWPORT {
                    defeat_screen::draw(&mut frame, sequence, &text);
                } else {
                    defeat_screen::draw_in_viewport(&mut frame, vw, vh, sequence, &text);
                }
            }
            if let Some(mut target) = images.get_mut(&image.0) {
                crate::display::write_game_image(
                    &mut target,
                    viewport.width,
                    viewport.height,
                    frame,
                );
            }
        }
        Err(error) => eprintln!("field: {error}"),
    }
}

/// Renders a ground drop using the carved original GBA ROM sprite when available (with a soft
/// ground shadow and gentle bob), falling back to shaded pixel art.
fn draw_ground_drop_in_viewport(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    drop: &GroundDrop,
    camera: (i32, i32),
    carved: &CarvedRomArt,
) {
    let bob = if (drop.age / 10).is_multiple_of(2) { 0 } else { -1 };
    let sx = drop.x - camera.0;
    let sy = drop.y - camera.1 + bob;
    // Soft ground shadow
    crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, drop.y - camera.1 + 5, 9, 2, [10, 14, 24, 220]);
    let carved_key = match drop.kind {
        DropKind::Zenie => (3, 0),
        DropKind::HpOrb => (3, 1),
        DropKind::KiOrb => (3, 2),
        DropKind::Capsule => (1, 22),
        DropKind::Food(id)
        | DropKind::Drink(id)
        | DropKind::DragonBall(id)
        | DropKind::ZArtifact(id) => (1, id),
        DropKind::Clothes(id) => (2, id),
    };
    if let Some(sprite) = carved.get(carved_key.0, carved_key.1) {
        let ox = sx - (sprite.width as i32 / 2);
        let oy = sy - (sprite.height as i32 / 2);
        blit_carved_rgba(frame, vw, vh, sprite, ox, oy);
        return;
    }
    let outline = [20, 22, 34, 255];
    match drop.kind {
        DropKind::Zenie => {
            // Rounded golden Zenie coin with animated gleam
            let shine = (drop.age / 8).is_multiple_of(2);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 4, 7, 9, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 3, 9, 7, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 3, 7, 7, [212, 148, 20, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 5, 5, [248, 208, 48, 255]);
            let glint = if shine { [255, 252, 210, 255] } else { [248, 224, 104, 255] };
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 2, 2, 2, glint);
        }
        DropKind::HpOrb => {
            // Faceted emerald HP orb
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 4, 7, 9, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 3, 9, 7, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 3, 7, 7, [24, 144, 60, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 5, 5, [64, 228, 104, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 2, 2, 2, [216, 255, 224, 255]);
        }
        DropKind::KiOrb => {
            // Faceted electric-cyan Ki orb
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 4, 7, 9, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 3, 9, 7, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 3, 7, 7, [24, 108, 216, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 5, 5, [72, 196, 255, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 2, 2, 2, [224, 248, 255, 255]);
        }
        DropKind::Capsule => {
            // Capsule Corp Dyna-Cap (red/white pill capsule with dark band)
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 3, 9, 6, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 2, 4, 4, [232, 56, 48, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 1, sy - 2, 3, 4, [244, 248, 255, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx, sy - 2, 1, 4, [48, 56, 76, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 2, 2, 1, [255, 168, 152, 255]);
        }
        DropKind::Food(2) => {
            // Golden roasted Chicken Leg drumstick with white bone
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 4, 7, 6, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 1, sy, 4, 3, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 3, 5, 4, [196, 112, 36, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 3, 2, [242, 168, 72, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 1, sy + 1, 3, 1, [248, 244, 232, 255]);
        }
        DropKind::Food(_) => {
            // Pixel-art Onigiri / Rice Ball / Meal food supply
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 2, 9, 6, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 4, 7, 8, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 2, 7, 5, [244, 236, 220, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 5, 5, [255, 250, 242, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy + 1, 5, 3, [28, 68, 42, 255]);
        }
        DropKind::Drink(12) => {
            // Red/silver Soda Can with metallic rim
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 4, 7, 9, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 5, 1, [212, 224, 236, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 2, 5, 6, [224, 48, 56, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy, 5, 2, [248, 250, 255, 255]);
        }
        DropKind::Drink(_) => {
            // Pixel-art milk/tea bottle drink supply
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 5, 5, 2, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 3, 7, 7, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 1, sy - 4, 3, 2, [228, 64, 56, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 2, 5, 5, [88, 192, 248, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 1, sy - 1, 2, 3, [224, 248, 255, 255]);
        }
        DropKind::Clothes(_) => {
            // Folded Martial Arts Gi / Clothes equipment drop (orange/blue tunic)
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 5, sy - 4, 11, 8, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 3, 9, 6, [236, 128, 32, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 5, 2, [40, 88, 200, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy + 1, 9, 1, [40, 88, 200, 255]);
        }
        DropKind::DragonBall(_) => {
            // Glowing orange Dragon Ball with bright specular highlight & crimson star
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 5, 9, 11, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 5, sy - 4, 11, 9, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 4, 9, 9, [244, 140, 20, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 3, sy - 3, 7, 7, [255, 184, 36, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 3, 2, 2, [255, 248, 200, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 1, sy - 1, 3, 3, [216, 36, 28, 255]);
        }
        DropKind::ZArtifact(id) => {
            // Z-Fighter Exhibit (68..=82) / Hercule Exhibit (43..=67) / Story Artifact crate with gold trim & Z emblem
            let is_z_exhibit = id >= 68;
            let body = if is_z_exhibit { [196, 132, 36, 255] } else { [168, 96, 52, 255] };
            let trim = if is_z_exhibit { [255, 216, 68, 255] } else { [224, 192, 112, 255] };
            let emblem = if is_z_exhibit { [232, 44, 36, 255] } else { [250, 240, 196, 255] };
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 6, sy - 6, 13, 13, outline);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 5, sy - 5, 11, 11, trim);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 4, sy - 4, 9, 9, body);
            // Crisp Z emblem in center
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy - 2, 5, 1, emblem);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 1, sy - 1, 1, 1, emblem);
            crate::game_text::fill_rect_in(frame, vw, vh, sx, sy, 1, 1, emblem);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 1, sy + 1, 1, 1, emblem);
            crate::game_text::fill_rect_in(frame, vw, vh, sx - 2, sy + 2, 5, 1, emblem);
        }
    }
}

/// Draws crisp golden/bronze GBA level-requirement plaques on closed character/level doors (`BUG-0004`),
/// using the carved gold GBA ROM font door digit sprites (`assets/sprites/doors/digit_0..9.png`).
fn draw_level_door_plaques_in_viewport(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    key: MapKey,
    state: &GameState,
    camera: (i32, i32),
    carved: &CarvedRomArt,
) {
    // (group, area_id, world_x, world_y, level_digits, open_flag_opt)
    const LEVEL_DOORS: &[(u8, u8, i32, i32, &str, Option<u16>)] = &[
        // Grand Kai's Woods (1, 15) wooden cave door (Level 65 Goku door)
        (1, 15, 256, 110, "65", Some(10)),
    ];
    for &(g, a, wx, wy, digits, open_flag) in LEVEL_DOORS {
        if key.group != g || key.area_id != a {
            continue;
        }
        if open_flag.is_some_and(|f| state.flag(f)) {
            continue;
        }
        let digit_sprites: Vec<Option<&CarvedSprite>> = digits
            .chars()
            .map(|ch| ch.to_digit(10).and_then(|d| carved.get(5, d as u16)))
            .collect();
        let all_carved = !digit_sprites.is_empty() && digit_sprites.iter().all(Option::is_some);
        if all_carved {
            let total_w: i32 = digit_sprites
                .iter()
                .filter_map(|s| s.map(|sp| sp.width as i32))
                .sum::<i32>()
                - (digit_sprites.len() as i32 - 1).max(0);
            let pw = (total_w + 8).max(20);
            let ph = 14;
            let sx = wx - camera.0 - pw / 2;
            let sy = wy - camera.1 - ph / 2;
            crate::game_text::fill_rect_in(frame, vw, vh, sx, sy, pw, ph, [44, 28, 12, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 1, sy + 1, pw - 2, ph - 2, [224, 168, 48, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 2, sy + 2, pw - 4, ph - 4, [34, 22, 16, 255]);
            let mut dx = sx + (pw - total_w) / 2;
            for sp in digit_sprites.into_iter().flatten() {
                let dy = sy + (ph - sp.height as i32) / 2;
                blit_carved_rgba(frame, vw, vh, sp, dx, dy);
                dx += sp.width as i32 - 1;
            }
        } else {
            let sx = wx - camera.0 - 9;
            let sy = wy - camera.1 - 6;
            crate::game_text::fill_rect_in(frame, vw, vh, sx, sy, 18, 12, [44, 28, 12, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 1, sy + 1, 16, 10, [224, 168, 48, 255]);
            crate::game_text::fill_rect_in(frame, vw, vh, sx + 2, sy + 2, 14, 8, [34, 22, 16, 255]);
            for (i, ch) in digits.chars().enumerate() {
                draw_mini_digit(frame, vw, vh, sx + 4 + (i as i32 * 5), sy + 3, ch, [255, 232, 112, 255]);
            }
        }
    }
}

fn draw_mini_digit(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    ox: i32,
    oy: i32,
    ch: char,
    color: [u8; 4],
) {
    let rows: [u8; 5] = match ch {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b001, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        _ => [0; 5],
    };
    for (r, bits) in rows.iter().enumerate() {
        for c in 0..3 {
            if (bits >> (2 - c)) & 1 != 0 {
                crate::game_text::fill_rect_in(frame, vw, vh, ox + c, oy + r as i32, 1, 1, color);
            }
        }
    }
}

/// Computes initial visibility for each dynamic overlay in `map.descriptor.layers`:
/// bit 8 of `field_0x16` (`0x0100`) marks layers visible on map load (e.g. closed chests),
/// while bit 8 == 0 marks initially hidden layers (e.g. open chests revealed by accessor 100).
fn initial_map_layer_visibility(bundle: &ContentBundle, key: MapKey) -> Vec<bool> {
    bundle
        .map(key.group, key.area_id, key.selector)
        .map(|map| {
            map.descriptor
                .layers
                .iter()
                .map(|layer| (layer.field_0x16 & 0x0100) != 0)
                .collect()
        })
        .unwrap_or_default()
}

/// Captures the small RGBA bounding box of `sprite` from `frame` right before foreground layers
/// (`priority < 2`, such as the Snake Head interior, archways, and tree canopies) are composited.
fn snapshot_sprite_patch(
    frame: &[u8],
    vw: usize,
    vh: usize,
    sprite: &SpriteFrame,
    screen_x: i32,
    screen_y: i32,
) -> Vec<u8> {
    let mut patch = vec![0u8; sprite.width * sprite.height * 4];
    let left = screen_x + sprite.offset.0;
    let top = screen_y + sprite.offset.1;
    for row in 0..sprite.height {
        let y = top + row as i32;
        if !(0..vh as i32).contains(&y) {
            continue;
        }
        for col in 0..sprite.width {
            let x = left + col as i32;
            if !(0..vw as i32).contains(&x) {
                continue;
            }
            let src = (y as usize * vw + x as usize) * 4;
            let dst = (row * sprite.width + col) * 4;
            patch[dst..dst + 4].copy_from_slice(&frame[src..src + 4]);
        }
    }
    patch
}

/// Subtly blends Goku's sprite (~27% player + ~73% foreground) ONLY on pixels where a foreground
/// overhang (like Snake Head or a tree canopy) overwrote the player sprite. Non-occluded pixels
/// remain 100% untouched.
fn apply_player_occlusion_xray(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    pre_fg_patch: &[u8],
    sprite: &SpriteFrame,
    screen_x: i32,
    screen_y: i32,
) {
    const FG_WEIGHT: u16 = 188; // ~73% foreground
    const PLAYER_WEIGHT: u16 = 68; // ~27% subtle player visibility
    let left = screen_x + sprite.offset.0;
    let top = screen_y + sprite.offset.1;
    for row in 0..sprite.height {
        let y = top + row as i32;
        if !(0..vh as i32).contains(&y) {
            continue;
        }
        for col in 0..sprite.width {
            if sprite.pixels[row * sprite.width + col] == 0 {
                continue;
            }
            let x = left + col as i32;
            if !(0..vw as i32).contains(&x) {
                continue;
            }
            let dst = (y as usize * vw + x as usize) * 4;
            let src = (row * sprite.width + col) * 4;
            if frame[dst] != pre_fg_patch[src]
                || frame[dst + 1] != pre_fg_patch[src + 1]
                || frame[dst + 2] != pre_fg_patch[src + 2]
            {
                frame[dst] =
                    ((u16::from(frame[dst]) * FG_WEIGHT + u16::from(pre_fg_patch[src]) * PLAYER_WEIGHT) >> 8) as u8;
                frame[dst + 1] = ((u16::from(frame[dst + 1]) * FG_WEIGHT
                    + u16::from(pre_fg_patch[src + 1]) * PLAYER_WEIGHT)
                    >> 8) as u8;
                frame[dst + 2] = ((u16::from(frame[dst + 2]) * FG_WEIGHT
                    + u16::from(pre_fg_patch[src + 2]) * PLAYER_WEIGHT)
                    >> 8) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DOWN, FieldScene, LEFT, RIGHT, SNAKE_WAY_START, UP, WALK_STEP};
    use crate::cutscene_screen::{CutsceneFlow, LEVEL_UP_SEQUENCE};
    use crate::field_objects::{FieldObject, PendingHurt};
    use buus_formats::area_spawns::Activation;
    use buus_formats::content::ContentBundle;
    use buus_formats::cutscene_actors::ApplyOutcome;
    use buus_formats::enemy_rewards::defeat_experience;
    use buus_formats::field_view::MapKey;
    use buus_formats::input::{GameButton, GameInput};
    use buus_formats::object_roles::ObjectRole;
    use buus_formats::player_actions::TechniqueProjectile;
    use buus_formats::player_states::KNOCKBACK_FRAMES;
    use buus_formats::story::StoryEvent;
    use std::path::{Path, PathBuf};

    use super::hand_to_cutscene;

    fn assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    }

    fn scene() -> FieldScene {
        FieldScene::load(&assets()).expect("assets/content and assets/sprites are extracted")
    }

    #[test]
    fn accessor_79_spawns_the_fighter_of_the_cave_mouth_as_a_present_enemy() {
        let key = MapKey {
            group: 1,
            area_id: 15,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("(1, 15) loads");
        let before = field.objects.len();
        let event = StoryEvent::SlotObject {
            accessor: 79,
            slot: 0,
            values: vec![1],
        };
        assert_eq!(field.apply_script_event(&event), ApplyOutcome::Used);
        assert_eq!(field.objects.len(), before + 1, "one object is spawned");
        let fighter = field.objects.last().expect("the spawned object");
        assert_eq!(
            fighter.pixels(),
            (136, 120),
            "list entry 1 stands at (136, 120)"
        );
        assert_eq!(fighter.placement, 1, "the placement id is the entry index");
        assert_eq!(
            fighter.gate, None,
            "a script spawn ignores the activation word 1"
        );
        assert_eq!(
            fighter.enemy.as_ref().map(|(state, _)| state.hp),
            Some(565 << 10),
            "the counter starts at counter_max << 10"
        );
        assert_eq!(fighter.experience, 400, "the type word 0x190 is the reward");
    }

    /// The cave fighter's death starts its defeat package, 90 ("You win! I give up!"), which sets
    /// flag 10 (emulator: package 90 starts on the kill frame 65742 from `0x0800424E`).
    #[test]
    fn the_cave_fighters_death_starts_its_defeat_package() {
        let key = MapKey {
            group: 1,
            area_id: 15,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("(1, 15) loads");
        assert!(field.spawn_area_entry(1, None).expect("entry 1 spawns"));
        let fighter = field.objects.last_mut().expect("the spawned fighter");
        fighter.enemy = None;
        fighter.defeated = true;
        let count = field.objects.len();
        field.remove_defeated_objects();
        assert_eq!(field.pending_defeat, Some(90));
        assert_eq!(
            field.objects.len(),
            count,
            "the dead fighter stays in the world"
        );
        let fighter = field.objects.last().expect("the dead fighter");
        assert!(
            fighter.enemy.is_none() && fighter.experience == 0,
            "paid once, not hostile"
        );
        let mut cutscene = CutsceneFlow::load(&assets()).expect("cutscene assets load");
        assert!(hand_to_cutscene(&mut field, &mut cutscene));
        assert_eq!(cutscene.package(), Some(90));
        assert_eq!(field.pending_defeat, None, "the package starts once");
    }

    /// Accessor 143 shows the opponent bar for the fighter accessor 79 spawned in the same slot (the cave
    /// fight: the talk script spawns entry 1 and calls 143 on frame 63892 of the route). The bar slides
    /// in from y -8 to 8, follows the counter in 53 columns, and broadcast 0x13 freezes it and slides it
    /// out.
    #[test]
    fn accessor_143_shows_the_opponent_bar_for_the_slot_accessor_79_spawned() {
        let key = MapKey {
            group: 1,
            area_id: 15,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("(1, 15) loads");
        let slot = 206;
        let spawn = StoryEvent::SlotObject {
            accessor: 79,
            slot,
            values: vec![1],
        };
        assert_eq!(field.apply_script_event(&spawn), ApplyOutcome::Used);
        assert_eq!(
            field.apply_script_event(&StoryEvent::OpponentBar { slot: 7 }),
            ApplyOutcome::Ignored,
            "a slot with no spawn shows no bar"
        );
        assert_eq!(
            field.apply_script_event(&StoryEvent::OpponentBar { slot }),
            ApplyOutcome::Used
        );
        assert_eq!(field.opponent_bar_length(), 53, "full counter, full bar");
        for _ in 0..17 {
            field.step_opponent_bar();
        }
        let bar = field.opponent_bar.expect("the bar is shown");
        assert_eq!((bar.slide.y, bar.slide.speed), (8, 0), "at rest at y 8");

        let fighter = field
            .objects
            .iter_mut()
            .find(|object| object.placement == 1)
            .expect("the fighter");
        if let Some((enemy, _)) = fighter.enemy.as_mut() {
            enemy.hp = 422 << 10;
        }
        assert_eq!(
            field.opponent_bar_length(),
            39,
            "the measured 39 px at counter 422"
        );

        field.apply_script_event(&StoryEvent::Broadcast { message: 0x13 });
        let fighter = field
            .objects
            .iter_mut()
            .find(|object| object.placement == 1)
            .expect("the fighter");
        if let Some((enemy, _)) = fighter.enemy.as_mut() {
            enemy.hp = 0;
        }
        assert_eq!(
            field.opponent_bar_length(),
            39,
            "the length is frozen while it slides out"
        );
        let frames = (0..40)
            .take_while(|_| {
                field.step_opponent_bar();
                field.opponent_bar.is_some()
            })
            .count();
        assert_eq!(frames, 16, "it slides from 8 to -8 and is gone");
    }

    /// The planner counts the flags of a spawned fighter's defeat package: at (1, 15) with flags 1 to 9,
    /// the golden fighter's talk spawns entry 1 (accessor 79), whose package 90 sets flag 10, so the talk
    /// is an objective that needs the fight.
    #[test]
    fn the_planner_counts_the_cave_fighters_defeat_flag_as_a_fight_objective() {
        let key = MapKey {
            group: 1,
            area_id: 15,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("(1, 15) loads");
        for flag in [1, 2, 3, 6, 7, 8, 9] {
            field.state.set_flag(flag).expect("story flag");
        }
        let state = field.live_state();
        let objectives =
            buus_formats::story_plan::objectives_in_area(&field.story_context(), &state, 1, 15);
        let fight = objectives
            .iter()
            .find(|objective| objective.fight.is_some())
            .unwrap_or_else(|| panic!("a fight objective: {objectives:?}"));
        assert_eq!(fight.fight, Some(1));
        assert!(fight.sets.contains(&10), "{:?}", fight.sets);
    }

    /// An ordinary enemy has no defeat package.
    #[test]
    fn an_ordinary_enemys_death_starts_no_package() {
        let mut field = scene();
        let mut enemy = FieldObject::new(0, (48, 120), None, None);
        enemy.defeated = true;
        field.objects.push(enemy);
        field.remove_defeated_objects();
        assert_eq!(field.pending_defeat, None);
    }

    #[test]
    fn a_defeated_enemy_pays_its_record_byte_to_the_leader() {
        let mut field = scene();
        let before = field.stats.exp;
        let mut enemy = FieldObject::new(0, (48, 120), None, None);
        enemy.experience = defeat_experience(field.object_records[8].header);
        enemy.defeated = true;
        field.objects.push(enemy);
        field.remove_defeated_objects();
        assert_eq!(
            field.stats.exp,
            before + 75,
            "the confirmed 75 EXP of type 8"
        );
        assert!(field.objects.iter().all(|object| !object.defeated));
    }

    #[test]
    fn a_kill_that_crosses_a_level_threshold_raises_the_level_and_hands_over_the_level_up_package()
    {
        let mut field = scene();
        let level = field.combat.level_from_xp(field.stats.exp);
        let next = field
            .combat
            .xp_for_level(level + 1)
            .expect("the table has the next level");
        field.stats.exp = next - 1;
        let mut enemy = FieldObject::new(0, (48, 120), None, None);
        enemy.experience = defeat_experience(field.object_records[8].header);
        enemy.defeated = true;
        field.objects.push(enemy);
        field.remove_defeated_objects();
        assert_eq!(
            field.combat.level_from_xp(field.stats.exp),
            level + 1,
            "the 75 EXP of the kill crosses the threshold"
        );
        let mut flow = CutsceneFlow::load(&assets()).expect("cutscene assets load");
        assert!(
            hand_to_cutscene(&mut field, &mut flow),
            "the level-up package starts on the field's handover"
        );
        assert_eq!(flow.package(), Some(LEVEL_UP_SEQUENCE));
    }

    /// The level-up box: the level-up package draws the leader's name and the new level, one line
    /// per package entry. Level 60 is the new game's leader (`docs/re/combat.md`).
    #[test]
    fn a_level_up_box_names_the_leader_and_shows_the_new_level() {
        const FRAME_BOUND: u32 = 5_000;
        let mut field = scene();
        let level = field.combat.level_from_xp(field.stats.exp);
        let next = field
            .combat
            .xp_for_level(level + 1)
            .expect("the table has the next level");
        field.stats.exp = next - 1;
        let mut enemy = FieldObject::new(0, (48, 120), None, None);
        enemy.experience = defeat_experience(field.object_records[8].header);
        enemy.defeated = true;
        field.objects.push(enemy);
        field.remove_defeated_objects();
        let mut flow = CutsceneFlow::load(&assets()).expect("cutscene assets load");
        assert!(hand_to_cutscene(&mut field, &mut flow));
        let idle = GameInput::default();
        let mut first_box = None;
        for _ in 0..FRAME_BOUND {
            crate::cutscene_screen::advance(&mut flow, &mut field, &idle);
            if let Some(view) = flow.dialogue() {
                first_box = Some(view.lines);
                break;
            }
        }
        assert_eq!(
            first_box,
            Some(vec![format!("Goku has reached level {}!", level + 1)]),
            "the first box of the level-up package"
        );
    }

    /// The role table the field loads: type 10 is the talk-verified npc (the emulator talk test, area 15/32), and
    /// type 21 attacks in the emulator, so it stays an enemy (`docs/re/enemy-census.md`, Role verification).
    #[test]
    fn the_field_roles_make_type_10_an_npc_and_keep_the_attacking_type_21_an_enemy() {
        let field = scene();
        assert_eq!(
            field.object_roles.type_role(10).map(|row| row.role),
            Some(ObjectRole::Npc)
        );
        assert_eq!(
            field.object_roles.type_role(21).map(|row| row.role),
            Some(ObjectRole::Enemy)
        );
    }

    #[test]
    fn a_kill_that_stays_below_the_threshold_opens_no_box() {
        let mut field = scene();
        let mut enemy = FieldObject::new(0, (48, 120), None, None);
        enemy.experience = defeat_experience(field.object_records[8].header);
        enemy.defeated = true;
        field.objects.push(enemy);
        field.remove_defeated_objects();
        let mut flow = CutsceneFlow::load(&assets()).expect("cutscene assets load");
        assert!(!hand_to_cutscene(&mut field, &mut flow));
        assert!(!flow.is_running());
    }

    #[test]
    fn the_second_confirmed_kill_pays_type_15s_record_byte() {
        // Area (2, 12): the emulator killed a type 15 enemy with four energy blasts; the XP word went
        // from 0x898 to 0x8DE (+70, `docs/re/combat.md`).
        let field = scene();
        assert_eq!(defeat_experience(field.object_records[15].header), 70);
        assert_eq!(defeat_experience(field.object_records[8].header), 75);
    }

    #[test]
    fn an_enemy_without_a_reward_adds_no_experience() {
        let mut field = scene();
        let before = field.stats.exp;
        let mut enemy = FieldObject::new(0, (48, 120), None, None);
        enemy.defeated = true;
        field.objects.push(enemy);
        field.remove_defeated_objects();
        assert_eq!(field.stats.exp, before);
    }

    #[test]
    fn the_field_draws_the_leaders_character_profile() {
        let mut field = scene();
        assert_eq!(
            field.player_profile(),
            107,
            "Goku, character 2, is profile 107"
        );
        field.state.set_leader(1).expect("record 1 exists");
        assert_eq!(field.player_profile(), 97, "character 10 is profile 97");
        field.state.set_leader(0).expect("record 0 exists");
        assert_eq!(field.player_profile(), 107);
    }

    #[test]
    fn l_cycles_the_leaders_own_technique_list() {
        let mut field = scene();
        let count = field.state.records[0].techniques().len();
        assert_eq!(count, 4, "Goku's template list is 7, 20, 15, 14");
        let mut seen = Vec::new();
        for _ in 0..=count {
            field.cycle_technique();
            seen.push(field.state.records[0].technique_cursor());
        }
        assert_eq!(seen, [1, 2, 3, 0, 1]);
        field.state.set_leader(1).expect("record 1 exists");
        field.cycle_technique();
        assert_eq!(field.state.records[1].technique_cursor(), 1);
        assert_eq!(
            field.state.records[0].technique_cursor(),
            1,
            "record 0 is unchanged"
        );
    }

    #[test]
    fn a_sequence_that_switches_the_leader_hands_the_stats_to_the_new_leader() {
        let mut field = scene();
        field.stats.hp = 10;
        let mut next = field.state.clone();
        next.set_leader(1).expect("record 1 exists");
        field.adopt_sequence_state(next);
        assert_eq!(field.state.leader(), 1);
        assert_eq!(
            field.state.records[0].stats().hp,
            10,
            "the old leader keeps its live HP"
        );
        let expected = buus_formats::items::effective_stats(&field.state.records[1], &field.items);
        assert_eq!(field.stats.max_hp, expected.max_hp);
        assert_eq!(field.stats.hp, expected.hp);
    }

    #[test]
    fn a_sequence_that_keeps_the_leader_keeps_the_live_stats() {
        let mut field = scene();
        field.stats.hp = 42;
        let next = field.state.clone();
        field.adopt_sequence_state(next);
        assert_eq!(field.stats.hp, 42);
    }

    #[test]
    fn renders_the_field_with_the_player() {
        let frame = scene().compose().expect("the field renders");
        assert_eq!(frame.len(), 240 * 160 * 4);
        assert!(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] != [0, 0, 0])
        );
    }

    #[test]
    fn the_hud_matches_the_original_at_full_hp_and_ki() {
        let field = scene();
        let frame = field.compose().expect("the field renders");
        let hud = field
            .graphics
            .hud_image(&field.stats)
            .expect("the HUD renders");
        let reference = std::fs::read(assets().join("hud").join("reference_full_hp_ki.rgb"))
            .expect("the HUD reference is extracted");
        let (width, height) = (80, 16);
        assert_eq!(reference.len(), width * height * 3);
        let mut checked = 0;
        for row in 0..height {
            for column in 0..width {
                if hud.rgba[(row * width + column) * 4 + 3] == 0 {
                    continue;
                }
                let expected = &reference[(row * width + column) * 3..][..3];
                let at = ((8 + row) * 240 + 8 + column) * 4;
                assert_eq!(&frame[at..at + 3], expected, "HUD pixel ({column}, {row})");
                checked += 1;
            }
        }
        assert!(checked > 1000, "{checked} HUD pixels checked");
    }

    /// `FUN_0800E1D0` is the update of the base controller: one tick every 596 field frames (`0x6E` a
    /// frame against `0x10000`), +2 Ki at max 90 (`0x7AE`). Confirmed in the emulator (save at (1, 11) and
    /// (1, 15) with Ki 50: +2 after 596 field frames at (1, 11); at (1, 15) the calls stop while the gate's text
    /// box is open and the count resumes when B closes it, so the tick comes after 596 frames in total).
    #[test]
    fn ki_regenerates_two_every_596_field_frames() {
        let mut field = scene();
        field.stats.ki = 50;
        field.stats.max_ki = 90;
        let input = GameInput::default();
        for _ in 0..595 {
            field.step(&input);
        }
        assert_eq!(field.stats.ki, 50, "no tick before the 596th frame");
        field.step(&input);
        assert_eq!(field.stats.ki, 52, "the 596th frame gives +2 Ki");
    }

    #[test]
    fn b_fires_the_technique_for_five_ki_and_holds_the_player_for_the_windup() {
        let mut field = scene();
        let start_ki = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert_eq!(start_ki - field.stats.ki, 5, "technique 7 costs 5 of 90 Ki");
        let before = field.position;
        input.advance(GameButton::Up.mask());
        for _ in 0..40 {
            field.step(&input);
            input.advance(GameButton::Up.mask());
        }
        assert_eq!(field.position.y, before.y, "held still during the wind-up");
        assert!(field.windup.is_none(), "the wind-up ends after 40 frames");
        for _ in 0..3 {
            field.step(&input);
        }
        assert!(field.position.y < before.y, "walks again afterwards");
    }

    #[test]
    fn b_pays_no_ki_in_an_area_whose_technique_word_is_zero() {
        let key = MapKey {
            group: 1,
            area_id: 3,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("(1, 3, 1) loads");
        let start_ki = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert_eq!(field.stats.ki, start_ki, "the gate reads 0 on (1, 3, 1)");
        assert!(field.windup.is_none());
    }

    #[test]
    fn b_with_an_unported_selection_pays_no_ki_and_starts_no_windup() {
        let mut field = scene();
        assert_eq!(field.state.records[0].techniques().get(2), Some(&15));
        field.state.records[0].set_technique_cursor(2);
        let start_ki = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert_eq!(field.stats.ki, start_ki, "technique 15 is not ported yet");
        assert!(field.windup.is_none());
    }

    #[test]
    fn holding_b_with_flame_kamehameha_charges_then_streams_and_damages_the_enemy_in_front() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[11])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let target = field
            .objects
            .iter()
            .position(|object| object.enemy.is_some())
            .expect("a hostile object with a counter");
        let (tx, ty) = field.objects[target].pixels();
        field.position.x = (tx - 24) << 8;
        field.position.y = ty << 8;
        field.direction = super::RIGHT;
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(field.flame.is_some(), "technique 11 starts the flame");
        assert_eq!(field.stats.ki, ki_before, "the gate pays nothing");
        for _ in 0..30 {
            field.step(&input);
        }
        assert!(field.flame.is_some(), "the flame streams after the charge");
        assert!(field.stats.ki < ki_before, "the stream drains Ki");
        let hp_after = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        assert!(
            hp_after < hp_before || field.objects[target].enemy.is_none(),
            "the flame damages the enemy in front"
        );
        input.advance(0);
        for _ in 0..10 {
            field.step(&input);
        }
        assert!(field.flame.is_none(), "the flame ends after the release");
    }

    #[test]
    fn holding_b_with_energy_punch_pays_25_and_strikes_the_enemy_in_front() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[8])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let target = field
            .objects
            .iter()
            .position(|object| object.enemy.is_some())
            .expect("a hostile object with a counter");
        let (tx, ty) = field.objects[target].pixels();
        field.position.x = (tx - 16) << 8;
        field.position.y = ty << 8;
        field.direction = super::RIGHT;
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(field.punch.is_some(), "technique 8 starts the punch");
        assert_eq!(field.stats.ki, ki_before - 25, "the entry pays 25");
        for _ in 0..12 {
            field.step(&input);
        }
        let hp_after = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        assert!(
            hp_after < hp_before || field.objects[target].enemy.is_none(),
            "the punch box damages the enemy in front"
        );
        input.advance(0);
        for _ in 0..10 {
            field.step(&input);
        }
        assert!(field.punch.is_none(), "the punch ends after the release");
    }

    #[test]
    fn holding_b_through_the_final_flash_charge_fires_a_ball_that_damages_the_enemy_in_front() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[10])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let target = field
            .objects
            .iter()
            .position(|object| object.enemy.is_some())
            .expect("a hostile object with a counter");
        let (tx, ty) = field.objects[target].pixels();
        field.position.x = (tx - 24) << 8;
        field.position.y = ty << 8;
        field.direction = super::RIGHT;
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(
            field.final_charge.is_some(),
            "technique 10 starts the charge"
        );
        let mut fired = false;
        for _ in 0..(buus_formats::final_flash::CHARGE_FRAMES + 2) {
            field.step(&input);
            fired |= field.final_ball.is_some();
        }
        assert!(fired, "holding B to the spawn frame fires the ball");
        assert_eq!(
            field.stats.ki, ki_before,
            "the charge and the ball pay no Ki (inferred)"
        );
        for _ in 0..40 {
            field.step(&input);
        }
        let hp_after = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        assert!(
            hp_after < hp_before || field.objects[target].enemy.is_none(),
            "the ball damages the enemy in front"
        );
    }

    #[test]
    fn releasing_b_before_the_final_flash_spawn_fires_no_ball() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[10])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        input.advance(0);
        for _ in 0..40 {
            field.step(&input);
        }
        assert!(field.final_charge.is_none() && field.final_ball.is_none());
    }

    #[test]
    fn holding_b_with_kamekameha_starts_the_same_beam_and_damages_the_enemy_in_front() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[16])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let target = field
            .objects
            .iter()
            .position(|object| object.enemy.is_some())
            .expect("a hostile object with a counter");
        let (tx, ty) = field.objects[target].pixels();
        field.position.x = (tx - 40) << 8;
        field.position.y = ty << 8;
        field.direction = super::RIGHT;
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(field.beam.is_some(), "technique 16 starts the Ki beam");
        for _ in 0..120 {
            field.step(&input);
            if field.beam.is_none() {
                break;
            }
        }
        assert!(field.stats.ki < ki_before, "technique 16 drains Ki");
        let hp_after = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        assert!(
            hp_after < hp_before || field.objects[target].enemy.is_none(),
            "the beam damages the enemy in front"
        );
    }

    #[test]
    fn holding_b_with_electric_kamehameha_starts_the_beam_and_damages_the_enemy_in_front() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[6])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let target = field
            .objects
            .iter()
            .position(|object| object.enemy.is_some())
            .expect("a hostile object with a counter");
        let (tx, ty) = field.objects[target].pixels();
        field.position.x = (tx - 40) << 8;
        field.position.y = ty << 8;
        field.direction = super::RIGHT;
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(field.beam.is_some(), "technique 6 starts the Ki beam");
        for _ in 0..120 {
            field.step(&input);
            if field.beam.is_none() {
                break;
            }
        }
        assert!(field.stats.ki < ki_before, "technique 6 drains Ki");
        let hp_after = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        assert!(
            hp_after < hp_before || field.objects[target].enemy.is_none(),
            "the beam damages the enemy in front"
        );
    }

    /// The Katchin wall's field on (1, 17) with technique 14 selected, the leader at (200, 299) and Ki 90.
    fn katchin_wall_with_instant_transmission() -> FieldScene {
        let key = MapKey {
            group: 1,
            area_id: 17,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("(1, 17, 1) loads");
        field.state.records[0]
            .set_techniques(&[7, 15, 14])
            .expect("the list fits");
        field.state.records[0].set_technique_cursor(2);
        field.stats.ki = 90;
        field.position.x = 200 << super::POSITION_SHIFT;
        field.position.y = 299 << super::POSITION_SHIFT;
        settle_camera(&mut field);
        field
    }

    /// Runs the camera's ease toward the player for long enough to rest (the original's camera is
    /// at its target once the walk has stopped, as the emulator shows).
    fn settle_camera(field: &mut FieldScene) {
        for _ in 0..600 {
            field.camera.follow(field.position.x, field.position.y);
        }
    }

    /// The camera's whole-pixel position once it rests with the player at `position` on `key`. The
    /// ease starts from the far corner, so it approaches from above as the oracle's trace does
    /// (`docs/re/map-layers.md`, section 5). Approaching from below stops one pixel short with the
    /// port's floor rounding, which is open.
    fn settled_camera_pixels(key: MapKey, position: (i32, i32)) -> (i32, i32) {
        let mut field = FieldScene::load_map(&assets(), key).expect("the map loads");
        field.position.x = position.0 << super::POSITION_SHIFT;
        field.position.y = position.1 << super::POSITION_SHIFT;
        field.camera.x = field.camera.limit_x << 10;
        field.camera.y = field.camera.limit_y << 10;
        settle_camera(&mut field);
        field.camera.pixels()
    }

    /// The camera rests where the original's does on each checked map. The values are the emulator's
    /// camera word (`gba-oracle --watch 0x030019A4`, placed saves with the player at the position):
    /// the Katchin spot (1, 17, 1) (200, 299) rests at (88, 219), and the clamps are the last pixel
    /// of the map (`map_limits`): (160, 240) at the far corner and 0 at the near one.
    #[test]
    fn the_camera_rests_where_the_original_camera_rests_on_each_checked_map() {
        let katchin = MapKey {
            group: 1,
            area_id: 17,
            selector: 1,
        };
        assert_eq!(settled_camera_pixels(katchin, (200, 299)), (88, 219));
        assert_eq!(settled_camera_pixels(katchin, (200, 40)), (88, 0));
        assert_eq!(settled_camera_pixels(katchin, (300, 100)), (160, 20));
        assert_eq!(settled_camera_pixels(katchin, (400, 400)), (160, 240));
        assert_eq!(settled_camera_pixels(katchin, (30, 400)), (0, 240));
        let snake_way = MapKey {
            group: 1,
            area_id: 1,
            selector: 1,
        };
        assert_eq!(settled_camera_pixels(snake_way, (700, 300)), (588, 220));
        assert_eq!(settled_camera_pixels(snake_way, (900, 600)), (752, 256));
        let hercule = MapKey {
            group: 3,
            area_id: 1,
            selector: 1,
        };
        assert_eq!(settled_camera_pixels(hercule, (600, 200)), (400, 80));
        let twelve = MapKey {
            group: 1,
            area_id: 12,
            selector: 1,
        };
        assert_eq!(settled_camera_pixels(twelve, (300, 300)), (88, 184));
    }

    #[test]
    fn holding_b_with_up_on_the_katchin_wall_lands_on_the_cotton_gil_and_pays_40_ki() {
        let mut field = katchin_wall_with_instant_transmission();
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert_eq!(field.stats.ki, 90, "nothing is paid while B is held");
        for _ in 0..19 {
            input.advance(GameButton::B.mask() | GameButton::Up.mask());
            field.step(&input);
        }
        assert_eq!(
            field.stats.ki, 90,
            "the cursor pays nothing while B is held"
        );
        input.advance(0);
        field.step(&input);
        assert_eq!(
            field.stats.ki, 50,
            "the first target costs 40 Ki on release"
        );
        for _ in 0..24 {
            field.step(&input);
        }
        assert_eq!(
            field.player_pixels(),
            (200, 228),
            "the Cotton Gil's landing point"
        );
    }

    #[test]
    fn releasing_b_with_no_target_under_the_cursor_pays_nothing_and_does_not_move() {
        let mut field = katchin_wall_with_instant_transmission();
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        input.advance(0);
        field.step(&input);
        assert_eq!(field.stats.ki, 90, "no target, no payment");
        for _ in 0..30 {
            field.step(&input);
        }
        assert_eq!(field.player_pixels(), (200, 299), "no landing");
        assert!(field.landing.is_none() && field.transmission.is_none());
    }

    #[test]
    fn holding_b_with_kamehameha_drains_ki_per_frame_and_damages_the_enemy_in_front() {
        // Area (21, 8, 1): the type 6 volley objects are the enemies. The emulator run in
        // docs/re/player-actions.md ("Kamehameha") drained Ki and took HP off the enemy in front.
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        let cursor = field.state.records[0]
            .techniques()
            .iter()
            .position(|&number| number == 15)
            .expect("the new game's list holds technique 15");
        field.state.records[0].set_technique_cursor(u8::try_from(cursor).expect("a short list"));
        assert_eq!(
            field
                .techniques
                .get(15)
                .map(|technique| technique.controller()),
            Some(buus_formats::techniques::Controller::KiBeam)
        );
        let target = field
            .objects
            .iter()
            .position(|object| object.enemy.is_some())
            .expect("a hostile object with a counter");
        let (tx, ty) = field.objects[target].pixels();
        field.position.x = (tx - 40) << 8;
        field.position.y = ty << 8;
        field.direction = super::RIGHT;
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert_eq!(field.stats.ki, ki_before, "the gate pays nothing");
        assert!(field.beam.is_some(), "the beam starts");
        let mut drained = Vec::new();
        for _ in 0..120 {
            let before = field.stats.ki;
            field.step(&input);
            drained.push(before - field.stats.ki);
            if field.beam.is_none() {
                break;
            }
        }
        let total: u16 = drained.iter().sum();
        assert!(total > 0, "Ki drains while B is held");
        assert!(
            field.stats.ki < ki_before,
            "the drain is taken from the live Ki"
        );
        let hp_after = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        assert!(
            hp_after < hp_before || field.objects[target].enemy.is_none(),
            "the beam damages the enemy in front"
        );
        input.advance(0);
        for _ in 0..100 {
            field.step(&input);
        }
        assert!(
            field.beam.is_none(),
            "the beam retracts and ends after the release"
        );
    }

    #[test]
    fn holding_b_with_big_bang_kamehameha_spends_ki_and_damages_the_type_six_enemy() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[3])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let target = field
            .objects
            .iter()
            .enumerate()
            .filter(|(_, object)| object.enemy.is_some())
            .min_by_key(|(_, object)| {
                let (x, y) = object.pixels();
                (x - 176).abs() + (y - 128).abs()
            })
            .map(|(index, _)| index)
            .expect("a hostile object with a counter");
        assert_eq!(
            field.objects[target].pixels(),
            (176, 128),
            "the type-6 placement at (176, 128)"
        );
        field.position.x = 136 << 8;
        field.position.y = 128 << 8;
        field.direction = super::RIGHT;
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(field.beam.is_some(), "technique 3 starts the beam");
        assert_eq!(field.stats.ki, ki_before - 2, "the entry pays 2 Ki");
        for _ in 1..buus_formats::ki_beam::CHARGE_FRAMES {
            field.step(&input);
        }
        assert_eq!(field.stats.ki, ki_before - 2, "no drain before frame 0x18");
        for _ in 0..120 {
            field.step(&input);
            if field.beam.is_none() {
                break;
            }
        }
        assert!(
            field.stats.ki < ki_before - 2,
            "the beam drains Ki while B is held"
        );
        let hp_after = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        assert!(
            hp_after < hp_before || field.objects[target].enemy.is_none(),
            "the beam damages the type-6 enemy"
        );
        input.advance(0);
        for _ in 0..100 {
            field.step(&input);
        }
        assert!(field.beam.is_none(), "the beam ends after the release");
    }

    #[test]
    fn tapping_b_with_big_bang_kamehameha_makes_no_beam() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[3])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        input.advance(0);
        for _ in 0..40 {
            field.step(&input);
        }
        assert!(
            field.beam.is_none(),
            "a tap ends at frame 0x18 with no beam"
        );
    }

    #[test]
    fn holding_b_with_banshee_blast_spends_ki_and_starts_the_kind_3_beam() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[1])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        field.stats.ki = 300;
        field.position.x = 136 << 8;
        field.position.y = 128 << 8;
        field.direction = super::RIGHT;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(field.beam.is_some(), "technique 1 starts the beam");
        assert_eq!(field.stats.ki, 300, "the entry pays nothing");
        for _ in 1..buus_formats::ki_beam::CHARGE_FRAMES {
            field.step(&input);
        }
        assert_eq!(field.stats.ki, 300, "no drain before frame 0x18");
        for _ in 0..30 {
            field.step(&input);
        }
        assert!(
            field.stats.ki < 300,
            "the held beam drains Ki from frame 0x18"
        );
        input.advance(0);
        for _ in 0..100 {
            field.step(&input);
        }
        assert!(field.beam.is_none(), "the beam ends after the release");
    }

    #[test]
    fn tapping_b_with_banshee_blast_makes_no_beam_and_pays_nothing() {
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.state.records[0]
            .set_techniques(&[1])
            .expect("a one-entry list fits the record");
        field.state.records[0].set_technique_cursor(0);
        field.stats.ki = 300;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        input.advance(0);
        for _ in 0..40 {
            field.step(&input);
        }
        assert!(
            field.beam.is_none(),
            "a tap ends at frame 0x18 with no beam"
        );
        assert_eq!(field.stats.ki, 300, "a tap pays nothing");
    }

    #[test]
    fn a_facing_the_snake_way_talk_trigger_starts_its_sequence() {
        let mut field = scene();
        let trigger = field
            .talk
            .boxes(field.key.group, field.key.area_id)
            .iter()
            .find(|talk| talk.package == 41)
            .expect("Snake Way has the package 41 trigger")
            .rect;
        // Facing down, the front box spans 24 px below the player: stand just above the trigger.
        field.position.x = trigger.x0 << 8;
        field.position.y = (trigger.y0 - 12) << 8;
        field.direction = super::DOWN;
        let mut input = GameInput::default();
        input.advance(GameButton::A.mask());
        field.step(&input);
        assert_eq!(field.pending_talk, Some(41));
        field.pending_talk = None;
        field.direction = super::UP;
        input.advance(0);
        input.advance(GameButton::A.mask());
        field.step(&input);
        assert_eq!(field.pending_talk, None, "facing away finds nothing");
    }

    #[test]
    fn an_a_press_with_nothing_in_front_poses_and_ignores_b_until_it_ends() {
        use buus_formats::player_states::FieldState;
        let mut field = scene();
        assert!(
            field.talk_target().is_none(),
            "the start has no talk target"
        );
        let ki_before = field.stats.ki;
        let mut input = GameInput::default();
        input.advance(GameButton::A.mask());
        field.step(&input);
        assert_eq!(field.pending_talk, None);
        assert_eq!(field.player_state.state(), FieldState::Talk);
        for _ in 0..4 {
            input.advance(0);
            field.step(&input);
        }
        input.advance(0);
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert_eq!(field.stats.ki, ki_before, "B during the pose spends no Ki");
        for _ in 0..10 {
            input.advance(0);
            field.step(&input);
        }
        assert_eq!(
            field.player_state.state(),
            FieldState::Talk,
            "15 steps after the press"
        );
        input.advance(0);
        field.step(&input);
        assert_eq!(
            field.player_state.state(),
            FieldState::Idle,
            "idle on the 16th"
        );
    }

    #[test]
    fn the_technique_projectile_launches_at_frame_16_and_flies_in_the_facing_direction() {
        let mut field = scene();
        field.direction = super::RIGHT;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        input.advance(0);
        for _ in 0..15 {
            field.step(&input);
        }
        assert!(field.projectiles.is_empty(), "not yet launched");
        field.step(&input);
        assert_eq!(field.projectiles.len(), 1, "launched on wind-up frame 16");
        let start = field.projectiles[0].pixel_pos();
        field.step(&input);
        if let Some(projectile) = field.projectiles.first() {
            assert!(projectile.pixel_pos().0 > start.0, "moves right");
        }
    }

    #[test]
    fn snake_way_road_end_leads_to_area_two_from_x_968() {
        let key = MapKey {
            group: 1,
            area_id: 1,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 1, 1) loads");
        field.position.y = 160 << super::POSITION_SHIFT;
        let east = GameInput::from_current_bits(GameButton::Right.mask());
        field.position.x = 967 << super::POSITION_SHIFT;
        assert_eq!(field.exit_taken(&east), None, "967 is before the box");
        field.position.x = 968 << super::POSITION_SHIFT;
        let (next, spawn) = field
            .exit_taken(&east)
            .expect("968 takes the road's east end (spawn-block edge box x 968..977)");
        assert_eq!(
            next,
            MapKey {
                group: 1,
                area_id: 2,
                selector: 1
            }
        );
        assert_eq!(spawn.position, (16, 156));
    }

    #[test]
    fn snake_way_has_no_hostile_objects() {
        let key = MapKey {
            group: 1,
            area_id: 1,
            selector: 1,
        };
        let field = FieldScene::load_map(&assets(), key).expect("map (1, 1, 1) loads");
        assert!(
            field.objects.iter().all(|object| object.enemy.is_none()),
            "no volley in Snake Way, so no object is an enemy"
        );
    }

    #[test]
    fn a_projectile_on_a_hostile_object_damages_it() {
        // Area (21, 8) places two volley objects (type 6), the only hostile placements found.
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        let target = field
            .objects
            .iter()
            .position(|object| object.enemy.is_some())
            .expect("a hostile object with a counter");
        let (tx, ty) = field.objects[target].pixels();
        let hp_before = field.objects[target].enemy.map(|(enemy, _)| enemy.hp);
        let mut hit = false;
        for _ in 0..200 {
            if field.objects[target].enemy.map(|(enemy, _)| enemy.hp) != hp_before {
                hit = true;
                break;
            }
            let projectile = TechniqueProjectile::spawn((tx, ty), 3).expect("facing right exists");
            field.projectiles = vec![projectile];
            field.step_projectiles();
        }
        assert!(hit, "a projectile on the target changes its HP");
    }

    #[test]
    fn walking_away_from_a_volley_shot_ends_the_drain_in_area_21_8() {
        // The emulator (session 9): a shot that touched the player drained one HP per 64 frames until the
        // player walked; the drain stopped about 9 frames into the walk, and standing still kept it going.
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.pose_player((136, 128), 0, false);
        let start = field.stats.hp;
        let mut ticks = 0;
        while field.stats.hp == start && ticks < 1200 {
            field.step(&GameInput::default());
            ticks += 1;
        }
        assert!(
            field.stats.hp < start,
            "a shot drains the player while it stands"
        );
        let left = GameInput::from_current_bits(GameButton::Left.mask());
        for _ in 0..30 {
            field.step(&left);
        }
        let after_walk = field.stats.hp;
        for _ in 0..100 {
            field.step(&GameInput::default());
        }
        assert_eq!(
            field.stats.hp, after_walk,
            "the attached shot is removed once the player has walked away"
        );
    }

    #[test]
    fn a_field_at_zero_hp_runs_the_defeat_sequence_to_the_title() {
        use buus_formats::player_states::DefeatPhase;
        let mut field = scene();
        field.stats.hp = 0;
        field.step(&GameInput::default());
        assert!(field.defeat_running(), "zero HP starts the defeat sequence");
        let mut ticks = 0;
        while field
            .defeat
            .as_ref()
            .is_some_and(|s| s.phase() != DefeatPhase::Box)
        {
            assert!(
                !field.tick_defeat(false),
                "the box is not dismissed by timing alone"
            );
            ticks += 1;
            assert!(ticks < 1000, "the box comes up");
        }
        assert_eq!(ticks, 200 + 120 + 113, "timer, hold, then fade");
        assert!(!field.tick_defeat(false), "the box waits for the press");
        assert!(field.tick_defeat(true), "A dismisses the box");
        assert!(!field.defeat_running());
    }

    #[test]
    fn a_volley_shot_drains_the_player_in_area_21_8() {
        // Area (21, 8) places two volley objects (type 6). The first shot spawns after 120 frames and
        // chases the player; once it overlaps, the contact drain takes one HP every 64 frames.
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (21, 8, 1) loads");
        field.pose_player((136, 128), 0, false);
        let start = field.stats.hp;
        let input = GameInput::default();
        let mut lowest = start;
        for _ in 0..600 {
            field.step(&input);
            lowest = lowest.min(field.stats.hp);
        }
        assert!(
            lowest < start,
            "the shot drains HP within 600 frames (start {start}, lowest {lowest})"
        );
        assert!(
            lowest > 0,
            "one shot does not defeat the player in 600 frames"
        );
    }

    #[test]
    fn a_tier_node_enemy_hurts_the_player_in_area_15_10() {
        // Area (15, 10) places types 88, 101, 106 and 100, which run the tier node (`0x0802A288`) in the
        // census (contact receiver called from `0x0802A1D1`, 229 hits). The player stands at the census start.
        // The original (emulator, `make-save` at (64, 64)): the enemy at (88, 48) faces left and hits 5 frames
        // after it appears (frames 2001 to 2006), then 16 or 17 HP per hit. The HP changes on the frame after the
        // attack (the attack at 2006, the HP at 2007; golden `tier-hit-push-15-10`). The port's enemy stands at the
        // same spot, faces left, and its attack lands on the player's step after it (the sixth step), 16 or 17 HP.
        let key = MapKey {
            group: 15,
            area_id: 10,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (15, 10, 1) loads");
        field.pose_player((64, 64), 0, false);
        let start = field.stats.hp;
        let input = GameInput::default();
        let mut hits = Vec::new();
        let mut last = start;
        for step in 0..600_u32 {
            field.step(&input);
            if field.stats.hp < last {
                hits.push((step, last - field.stats.hp));
                last = field.stats.hp;
            }
        }
        let &(first_step, first_loss) = hits
            .first()
            .expect("a tier-node enemy hits the player within 600 frames");
        assert_eq!(first_step, 5, "the first hit lands on the sixth step");
        assert!(
            (16..=17).contains(&first_loss),
            "the first hit costs 16 or 17 HP, cost {first_loss}"
        );
    }

    #[test]
    fn a_tier_node_enemy_attacks_at_most_once_every_36_frames_in_area_15_10() {
        // The tier node's cycle (`docs/re/player-damage.md`, section 14): one attack per cycle of 16 attack ticks and
        // a wait, so two hits are 36 or more frames apart (the original's enters at the cave fight are 36 frames
        // apart at the shortest, 37 in the steady run). The port has no invulnerability timer, so the spacing is
        // the tree's cycle alone.
        let key = MapKey {
            group: 15,
            area_id: 10,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (15, 10, 1) loads");
        field.pose_player((64, 64), 0, false);
        let input = GameInput::default();
        let mut hit_steps = Vec::new();
        let mut last = field.stats.hp;
        for step in 0..1200_u32 {
            field.step(&input);
            if field.stats.hp < last {
                hit_steps.push(step);
                last = field.stats.hp;
            }
        }
        assert!(
            hit_steps.len() >= 3,
            "the enemy hits at least three times in 1200 frames: {hit_steps:?}"
        );
        for pair in hit_steps.windows(2) {
            assert!(
                pair[1] - pair[0] >= 36,
                "two hits {} frames apart (steps {} and {})",
                pair[1] - pair[0],
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn a_tier_hit_pushes_the_player_eighteen_pixels_away_over_the_push() {
        // The original (emulator, area (15, 10), state trace): the hit at frame 2007 leaves the player at x 64,
        // and the push takes it to x 46 by frame 2029, one 0.75 px step on each frame of the push
        // (`KNOCKBACK_SPEED`, `KNOCKBACK_FRAMES`). The first step is on the hit frame.
        let key = MapKey {
            group: 15,
            area_id: 10,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (15, 10, 1) loads");
        field.pose_player((64, 64), 0, false);
        let input = GameInput::default();
        let mut before_hit = None;
        for _ in 0..600_u32 {
            let before = field.stats.hp;
            let x = field.position.x >> 8;
            field.step(&input);
            if field.stats.hp < before {
                before_hit = Some(x);
                break;
            }
        }
        let before_hit = before_hit.expect("the tier-node enemy hits within 600 frames");
        let mut after_hit = 0;
        while field.knockback.is_some() && after_hit < 2 * KNOCKBACK_FRAMES {
            field.step(&input);
            after_hit += 1;
        }
        assert_eq!(
            before_hit - (field.position.x >> 8),
            18,
            "the push moves the player 18 pixels, leftwards"
        );
        assert_eq!(
            after_hit,
            KNOCKBACK_FRAMES - 1,
            "the push ends after its last frame"
        );
    }

    #[test]
    fn the_push_runs_the_way_the_attacker_faces_and_turns_the_player_the_other_way() {
        // The original (`0x0800DF1C` and the hurt's facing rule `0x080107FC`, `docs/re/player-damage.md` section
        // 15): the attacker's facing `side` pushes the player 18 pixels along its own direction, and the hurt
        // turns the player to `side ^ 1`. Rows: side, the offset after the push, the installed facing.
        let key = MapKey {
            group: 15,
            area_id: 10,
            selector: 1,
        };
        let rows: [(u8, (i32, i32), usize); 4] = [
            (0, (0, 18), UP),
            (1, (0, -18), DOWN),
            (2, (-18, 0), RIGHT),
            (3, (18, 0), LEFT),
        ];
        for (side, (dx, dy), facing) in rows {
            let mut field = FieldScene::load_map(&assets(), key).expect("map (15, 10, 1) loads");
            field.pose_player((64, 64), 0, false);
            let start = (field.position.x >> 8, field.position.y >> 8);
            field.pending_hurts.push(PendingHurt {
                hit: 0,
                push: Some(side),
            });
            // The hit frame applies the first push step and installs the facing; the rest are applied directly so
            // that no enemy in the room hits the player during the push.
            field.step(&GameInput::default());
            assert_eq!(
                field.direction, facing,
                "side {side} installs facing {facing}"
            );
            for _ in 1..KNOCKBACK_FRAMES {
                field.apply_knockback();
            }
            assert_eq!(
                (
                    (field.position.x >> 8) - start.0,
                    (field.position.y >> 8) - start.1
                ),
                (dx, dy),
                "side {side} pushes the player along its facing"
            );
            assert!(field.knockback.is_none(), "the push is over");
        }
    }

    #[test]
    fn holding_up_walks_north_by_the_original_step() {
        let mut field = scene();
        let up = GameInput::from_current_bits(GameButton::Up.mask());
        for _ in 0..3 {
            field.step(&up);
        }
        assert!(field.walking);
        assert!(field.position.y < SNAKE_WAY_START.1, "the player moved up");
        assert_eq!((SNAKE_WAY_START.1 - field.position.y) % WALK_STEP, 0);
    }

    #[test]
    fn holding_right_in_the_east_exit_box_enters_the_next_map() {
        // Area (8, 22): its Right edge box is x 337..376, y 185..224, to (8, 24, 0) at (16, 136);
        // selector 0 resolves to the area's map 1.
        let key = MapKey {
            group: 8,
            area_id: 22,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (8, 22, 1) loads");
        field.position.x = 350 << 8;
        field.position.y = 200 << 8;
        field.step(&GameInput::from_current_bits(GameButton::Left.mask()));
        assert_eq!(field.key, key, "the wrong direction does not fire");
        field.position.x = 350 << 8;
        field.position.y = 200 << 8;
        let right = GameInput::from_current_bits(GameButton::Right.mask());
        field.step(&right);
        assert_eq!(field.key, key, "the trigger starts the exit's fade first");
        for _ in 0..super::EXIT_FADE_TICKS - 1 {
            field.step(&right);
            assert_eq!(field.key, key, "the map changes only when the fade ends");
        }
        field.step(&right);
        assert_eq!(
            field.key,
            MapKey {
                group: 8,
                area_id: 24,
                selector: 1,
            }
        );
        assert_eq!((field.position.x >> 8, field.position.y >> 8), (16, 136));
        field.compose().expect("the new map renders");
        let expected = field.area_music.song_for(8, 24, 1);
        if expected.is_some() {
            assert_eq!(field.song, expected, "the new area's song is wanted");
        }
    }

    #[test]
    fn an_exit_fades_at_half_a_pixel_a_tick_then_the_entry_waits_and_walks_the_same_way() {
        // The same box as the test above: the fade walks 16 px right in 32 ticks (no input), the new map
        // is entered at (16, 136), and it waits 32 ticks before it walks 16 px right at the same pace.
        let key = MapKey {
            group: 8,
            area_id: 22,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (8, 22, 1) loads");
        field.position.x = 350 << 8;
        field.position.y = 200 << 8;
        let right = GameInput::from_current_bits(GameButton::Right.mask());
        field.step(&right);
        let start = field.position.x;
        for tick in 1..super::EXIT_FADE_TICKS {
            field.step(&GameInput::default());
            assert_eq!(
                field.position.x,
                start + i32::from(tick) * super::FADE_WALK_STEP,
                "the fade walks half a pixel a tick"
            );
        }
        assert_eq!(field.key, key);
        field.step(&right);
        assert_eq!(
            field.key,
            MapKey {
                group: 8,
                area_id: 24,
                selector: 1,
            }
        );
        assert_eq!((field.position.x >> 8, field.position.y >> 8), (16, 136));
        for _ in 0..super::ENTRY_LOCK_TICKS {
            field.step(&right);
        }
        assert_eq!(
            (field.position.x >> 8, field.position.y >> 8),
            (16, 136),
            "the entry waits"
        );
        for _ in 0..super::FADE_WALK_TICKS {
            field.step(&right);
        }
        assert_eq!(
            (field.position.x >> 8, field.position.y >> 8),
            (32, 136),
            "then walks 16 px"
        );
        field.step(&right);
        field.step(&right);
        assert!(
            field.position.x > 32 << 8,
            "and takes input again after the walk"
        );
    }

    #[test]
    fn continue_resumes_the_saved_map_position_and_flags() {
        let mut field = scene();
        let mut saved = field.state.clone();
        saved.map = buus_formats::transitions::MapKey {
            group: 8,
            area_id: 22,
            selector: 1,
        };
        saved.position = buus_formats::game_state::Position { x: 200, y: 180 };
        saved.set_flag(2).expect("flag 2 exists");
        let mut image = vec![0; buus_formats::save::SAVE_SIZE];
        saved.save_to(&mut image, 1).expect("slot 1 is written");
        let loaded = buus_formats::game_state::GameState::load_from(&image, 1)
            .expect("slot 1 reads")
            .expect("slot 1 holds a game");
        field.resume(loaded).expect("the saved map loads");
        assert_eq!(
            (field.key.group, field.key.area_id, field.key.selector),
            (8, 22, 1)
        );
        assert_eq!((field.position.x >> 8, field.position.y >> 8), (200, 180));
        assert!(field.state.flag(2), "the saved flag is set");
    }

    #[test]
    fn an_a_press_inside_a_save_circle_opens_the_save_menu_once_per_press() {
        // The (1, 10) circle is the box [256, 320, 296, 360). Walking in does not open it on the original
        // (`docs/re/lockstep.md`, "Route lockstep, the stall"); an A press inside it does (the rule is inferred).
        let key = MapKey {
            group: 1,
            area_id: 10,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 10, 1) loads");
        let idle = GameInput::default();
        let press = GameInput::from_current_bits(GameButton::A.mask());
        let mut held = GameInput::default();
        held.advance(GameButton::A.mask());
        held.advance(GameButton::A.mask());
        field.position.x = 270 << 8;
        field.position.y = 330 << 8;
        field.step(&idle);
        assert!(
            field.take_save_request().is_none(),
            "walking into the circle does not ask to save"
        );
        field.step(&held);
        assert!(
            field.take_save_request().is_none(),
            "a held A is not a press"
        );
        field.step(&press);
        let request = field
            .take_save_request()
            .expect("an A press inside the circle asks to save");
        assert!(request.point_select);
        field.position.x = 200 << 8;
        field.step(&press);
        assert!(
            field.take_save_request().is_none(),
            "outside the circle an A press does nothing here"
        );
        // The press starts a pose (no talk target) that takes the input for 16 frames.
        for _ in 0..20 {
            field.step(&idle);
        }
        field.position.x = 270 << 8;
        field.step(&press);
        assert!(
            field.take_save_request().is_some(),
            "a new press inside asks again"
        );
    }

    /// Map (12, 7, 1): zone 1 is a bytecode zone (list E factory `0x08007387`, always active) whose
    /// program sets flag 268 (accessor 29). Entering does not run it; an A press inside the box does.
    #[test]
    fn a_bytecode_zone_runs_its_program_on_an_a_press_inside_the_box() {
        let key = MapKey {
            group: 12,
            area_id: 7,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (12, 7, 1) loads");
        let inside = (200 << 8, 100 << 8);
        let outside = (0, 100 << 8);
        assert!(!field.state.flag(268), "the flag is clear before entry");
        field.position.x = inside.0;
        field.position.y = inside.1;
        field.check_zones(false);
        assert!(!field.state.flag(268), "entering the zone does not run it");
        field.check_zones(true);
        assert!(field.state.flag(268), "an A press inside the zone runs it");
        field
            .state
            .clear_flag(268)
            .expect("flag 268 is in the store");
        field.position.x = outside.0;
        field.check_zones(true);
        assert!(
            !field.state.flag(268),
            "an A press outside the zone does nothing"
        );
        field.position.x = inside.0;
        field.check_zones(true);
        assert!(
            field.state.flag(268),
            "pressing A again inside runs it again"
        );
    }

    /// Map (11, 16, 1): its zone (list E `0x08007387`, record `0x080831BC`) runs `0x080831A8`. The
    /// program starts package 371 ("You found the Iron Armor!"), then sets flag 204
    /// (`docs/re/area-spawns.md`, section 7). It cannot run inline: the field hands it to the cutscene
    /// screen, the text box shows, A ends it, and the field resumes with flag 204 set.
    #[test]
    fn a_zone_that_shows_dialogue_runs_on_the_cutscene_screen_and_resumes_the_field() {
        let key = MapKey {
            group: 11,
            area_id: 16,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (11, 16, 1) loads");
        let zone = field.zones.zones(11, 16)[0].clone();
        let centre_x = (i32::from(zone.anchor.0) + i32::from(zone.box_end.0)) / 2;
        let centre_y = (i32::from(zone.anchor.1) + i32::from(zone.box_end.1)) / 2;
        field.position.x = centre_x << super::POSITION_SHIFT;
        field.position.y = centre_y << super::POSITION_SHIFT;
        assert!(!field.state.flag(204), "the flag is clear before entry");
        field.check_zones(true);
        assert!(
            field.pending_zone_program.is_some(),
            "the program waits for the cutscene screen"
        );
        assert!(
            !field.state.flag(204),
            "the field has not applied the program"
        );

        let mut flow = crate::cutscene_screen::CutsceneFlow::load(&assets())
            .expect("the cutscene assets load");
        assert!(super::hand_to_cutscene(&mut field, &mut flow));
        assert!(flow.is_running(), "the cutscene screen runs the program");
        assert!(field.pending_zone_program.is_none());

        let mut shown = false;
        let mut ended = false;
        let mut input = GameInput::default();
        for frame in 0..100_000_u32 {
            let held = if frame % 2 == 0 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            shown |= flow.dialogue().is_some();
            let (done, _) = crate::cutscene_screen::advance(&mut flow, &mut field, &input);
            if done {
                ended = true;
                break;
            }
        }
        assert!(shown, "the program's text box was on screen");
        assert!(ended, "A ends the program and the cutscene");
        assert!(!flow.is_running());
        assert!(
            field.state.flag(204),
            "the program's later effect is applied"
        );
    }

    /// Runs every pending field script on the cutscene screen, A pressed every other frame, and
    /// returns the text boxes shown in order.
    fn run_pending_scripts(field: &mut FieldScene) -> Vec<Vec<String>> {
        let mut flow = crate::cutscene_screen::CutsceneFlow::load(&assets())
            .expect("the cutscene assets load");
        let mut boxes: Vec<Vec<String>> = Vec::new();
        while super::hand_to_cutscene(field, &mut flow) {
            let mut input = GameInput::default();
            for frame in 0..20_000_u32 {
                input.advance(if frame % 2 == 0 {
                    GameButton::A.mask()
                } else {
                    0
                });
                if let Some(view) = flow.dialogue()
                    && boxes.last() != Some(&view.lines)
                {
                    boxes.push(view.lines.clone());
                }
                if crate::cutscene_screen::advance(&mut flow, field, &input).0 {
                    break;
                }
            }
        }
        boxes
    }

    /// The Character Gate of (1, 15) (zone 2, program `0x080759CA`): A runs package 517 with context
    /// (character 0, level 65, 0); entry 0 compares accessor 21 (the active record) with word 0 and
    /// accessor 200 (the level) with word 1. When it passes, the program sets flag 157 and moves the
    /// gate's footprints (accessors 43, 45).
    fn press_a_at_the_character_gate(experience: u32) -> (FieldScene, Vec<Vec<String>>, usize) {
        let key = MapKey {
            group: 1,
            area_id: 15,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 15, 1) loads");
        run_pending_scripts(&mut field);
        for flag in [1, 2, 3, 6, 7, 8, 9, 10] {
            field.state.set_flag(flag).expect("story flag");
        }
        field.stats.exp = experience;
        field.refresh_gates();
        let zone = field
            .zones
            .zones(1, 15)
            .iter()
            .find(|zone| zone.bytecode_address() == Some(0x0807_59CA))
            .expect("the gate zone")
            .clone();
        field.position.x =
            ((i32::from(zone.anchor.0) + i32::from(zone.box_end.0)) / 2) << super::POSITION_SHIFT;
        field.position.y =
            ((i32::from(zone.anchor.1) + i32::from(zone.box_end.1)) / 2) << super::POSITION_SHIFT;
        let before = field.collision.clone();
        field.check_zones(true);
        let boxes = run_pending_scripts(&mut field);
        let changed = before
            .iter()
            .zip(&field.collision)
            .filter(|(old, new)| old != new)
            .count();
        (field, boxes, changed)
    }

    #[test]
    fn the_character_gate_opens_for_goku_at_level_65() {
        let (field, boxes, changed) = press_a_at_the_character_gate(7400);
        assert!(field.state.flag(157), "the gate's flag is set");
        assert!(changed > 0, "the gate's footprint moves");
        assert!(
            !boxes.iter().flatten().any(|line| line.contains("gate!")),
            "no refusal: {boxes:?}"
        );
    }

    #[test]
    fn the_character_gate_refuses_goku_below_level_65() {
        let (field, boxes, changed) = press_a_at_the_character_gate(2825);
        assert!(!field.state.flag(157));
        assert_eq!(changed, 0);
        assert!(
            boxes
                .iter()
                .flatten()
                .any(|line| line == "Goku needs to be at a higher Level to open this gate!"),
            "{boxes:?}"
        );
    }

    #[test]
    fn snake_way_plays_song_15() {
        assert_eq!(scene().song, Some(15));
    }

    /// Some map's placed objects move under their behaviour trees within ten seconds.
    #[test]
    fn placed_objects_move_under_their_behaviour_trees() {
        let bundle = ContentBundle::load(&assets().join("content")).expect("content bundle");
        let idle = GameInput::default();
        let mut moved_maps = Vec::new();
        for map in &bundle.manifest.maps {
            let key = MapKey {
                group: map.group,
                area_id: map.area_id,
                selector: map.selector,
            };
            let Ok(mut scene) = FieldScene::load_map(&assets(), key) else {
                continue;
            };
            if scene.objects.is_empty() {
                continue;
            }
            let start: Vec<(i32, i32)> = scene.objects.iter().map(|o| o.position).collect();
            for _ in 0..600 {
                scene.step(&idle);
            }
            let moved = scene
                .objects
                .iter()
                .zip(&start)
                .filter(|(object, before)| object.position != **before)
                .count();
            if moved > 0 {
                moved_maps.push((key, moved, scene.objects.len()));
            }
            if moved_maps.len() >= 3 {
                break;
            }
        }
        eprintln!("maps with moving objects: {moved_maps:?}");
        assert!(!moved_maps.is_empty(), "no placed object moved on any map");
    }

    /// Finds maps that render and have placed objects. With FIELD_OBJECT_MAPS set, prints them and
    /// writes the first frame to that path as a PPM.
    #[test]
    fn some_maps_with_placed_objects_render() {
        let bundle = ContentBundle::load(&assets().join("content")).expect("content bundle");
        let mut found = Vec::new();
        for map in &bundle.manifest.maps {
            let key = MapKey {
                group: map.group,
                area_id: map.area_id,
                selector: map.selector,
            };
            let Ok(scene) = FieldScene::load_map(&assets(), key) else {
                continue;
            };
            if scene.objects.is_empty() {
                continue;
            }
            if let Ok(frame) = scene.compose() {
                found.push((key, scene.objects.len(), frame));
            }
            if found.len() >= 5 {
                break;
            }
        }
        assert!(!found.is_empty(), "at least one map with objects renders");
        if let Some(path) = std::env::var_os("FIELD_OBJECT_MAPS") {
            for (key, count, _) in &found {
                eprintln!("FIELD_OBJECT_MAPS {key:?}: {count} objects");
            }
            let mut ppm = b"P6 240 160 255\n".to_vec();
            ppm.extend(
                found[0]
                    .2
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]),
            );
            std::fs::write(path, ppm).expect("write the frame");
        }
    }

    #[test]
    fn a_story_flag_shows_an_object_and_gates_a_zone_script() {
        // Map (1, 12, 1): an object that shows once flag 7 is set, and a package zone that runs
        // only while flag 7 is clear.
        let key = MapKey {
            group: 1,
            area_id: 12,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 12, 1) loads");
        let idle = GameInput::default();
        let object = field
            .objects
            .iter()
            .position(|object| object.gate == Some(Activation::FlagSet(7)))
            .expect("the flag-7 object is placed");
        assert!(
            !field.objects[object].is_present(&field.state, &field.gates),
            "hidden while flag 7 is clear"
        );
        let zone = field.zones.zones(1, 12)[0].clone();
        let package = zone
            .package_id(&field.zone_packages)
            .expect("the zone's package is a sequence");
        assert_eq!(zone.activation, Activation::FlagClear(7));

        // Walking into the OneShot (`0x080077DF`) box runs its package once and unlinks itself;
        // standing in it or re-entering on the same map visit does not run it again (`FUN_0801268A`).
        field.position.x = 10 << 8;
        field.position.y = 120 << 8;
        field.step(&idle);
        assert_eq!(field.pending_zone.take(), Some(package));
        field.step(&idle);
        assert_eq!(
            field.pending_zone, None,
            "standing in the zone does not fire again"
        );
        field.position.x = 200 << 8;
        field.step(&idle);
        field.position.x = 10 << 8;
        field.step(&idle);
        assert_eq!(
            field.pending_zone, None,
            "OneShot zone remains unlinked on the same map visit"
        );

        // Refreshing the area (`accessor 139` / map reload) re-links the OneShot zone while flag 7 is clear.
        field.position.x = 200 << 8;
        field.step(&idle);
        field.on_accessor_139_refresh();
        field.position.x = 10 << 8;
        field.step(&idle);
        assert_eq!(
            field.pending_zone.take(),
            Some(package),
            "re-entering after area refresh fires it again while flag 7 is clear"
        );

        // A script sets flag 7: the object shows, and the zone no longer runs even after refresh.
        field.state.set_flag(7).expect("flag 7 exists");
        assert!(
            field.objects[object].is_present(&field.state, &field.gates),
            "shown once flag 7 is set"
        );
        field.position.x = 200 << 8;
        field.step(&idle);
        field.on_accessor_139_refresh();
        field.position.x = 10 << 8;
        field.step(&idle);
        assert_eq!(
            field.pending_zone, None,
            "the zone's gate closed with flag 7"
        );
    }

    #[test]
    fn katchin_chamber_oneshot_unlinks_unlocks_it_and_activates_cotton_gi_exit() {
        let key = MapKey {
            group: 1,
            area_id: 17,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 17, 1) loads");
        let idle = GameInput::default();

        // 1. Entering zone 0 (`(129, 353)..(263, 384)`, OneShot) fires Package 96 once and unlinks it.
        field.position.x = 196 << 8;
        field.position.y = 360 << 8;
        field.step(&idle);
        assert_eq!(
            field.pending_zone.take(),
            Some(96),
            "zone 0 fires Package 96 ('Great job on blowing the door open...')"
        );

        // Walking out of zone 0 and back in does NOT repeat Package 96.
        field.position.y = 320 << 8;
        field.step(&idle);
        field.position.y = 360 << 8;
        field.step(&idle);
        assert_eq!(
            field.pending_zone, None,
            "OneShot zone 0 must not repeat after unlinking"
        );

        // 2. Walking south into zone 2 (`(137, 369)..(256, 384)`) now reaches Package 98
        // ('What if I use my Instant Transmission technique?') instead of being shadowed by zone 0.
        field.position.y = 374 << 8;
        field.step(&idle);
        assert_eq!(
            field.pending_zone.take(),
            Some(98),
            "zone 2 fires Package 98 to teach Instant Transmission"
        );

        // 3. Grabbing the Cotton Gi (Package 99) runs accessor 138(4) -> ActivateZone { index: 4 },
        // activating zone 4 (Package 100 -> Package 70) even though its static gate is Never (1).
        field.position.x = 200 << 8;
        field.position.y = 228 << 8;
        field.step(&idle);
        let _ = field.pending_zone.take(); // zone 1 (Cotton Gi, Package 99)
        field.apply_script_event(&buus_formats::story::StoryEvent::ActivateZone { index: 4 });
        field.step(&idle);
        assert_eq!(
            field.pending_zone.take(),
            Some(100),
            "accessor 138(4) activates zone 4 (Package 100 'Amazing, Goku!')"
        );
        field.step(&idle);
        assert_eq!(
            field.pending_zone, None,
            "activated Repeat zone 4 consumes its activation and does not loop"
        );
    }

    #[test]
    fn active_technique_cycles_on_l_and_updates_active_technique_id() {
        let key = MapKey {
            group: 1,
            area_id: 17,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 17, 1) loads");
        field.state.records[0]
            .set_techniques(&[7, 15, 14])
            .expect("techniques fit");
        field.state.records[0].set_technique_cursor(0);
        assert_eq!(field.active_technique_id(), 7);

        let mut press_l = GameInput::default();
        press_l.advance(buus_formats::input::GameButton::L.mask());
        field.step(&press_l);
        assert_eq!(field.active_technique_id(), 15, "L cycles to Kamehameha");

        let mut release = GameInput::default();
        release.advance(0);
        field.step(&release);

        let mut press_l2 = GameInput::default();
        press_l2.advance(buus_formats::input::GameButton::L.mask());
        field.step(&press_l2);
        assert_eq!(
            field.active_technique_id(),
            14,
            "L cycles to Instant Transmission"
        );
        assert!(
            field.pending_sfx.contains(&44),
            "cycling techniques emits switch SFX"
        );
    }

    #[test]
    fn holding_r_sprints_while_moving_and_stops_when_released() {
        let key = MapKey {
            group: 1,
            area_id: 17,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 17, 1) loads");
        field.position.x = 180 << 8;
        field.position.y = 300 << 8;
        let run_right = GameInput::from_current_bits(
            buus_formats::input::GameButton::Right.mask()
                | buus_formats::input::GameButton::R.mask(),
        );
        field.step(&run_right);
        assert!(field.running, "holding R while moving enables sprint");

        let idle = GameInput::default();
        field.step(&idle);
        assert!(!field.running, "releasing movement stops sprint");
    }

    #[test]
    fn chest_pickup_triggers_overhead_celebration_pose() {
        let key = MapKey {
            group: 1,
            area_id: 11,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 11, 1) loads");
        let mut after = field.state.clone();
        let _ = after.add_supplies(22, 1); // Capsule from chest
        field.adopt_sequence_state(after);
        assert!(
            field.supply_pickup().is_some(),
            "gaining a chest supply triggers SupplyPickupEffect"
        );
        assert_eq!(
            field.debug_player_pose(),
            (super::PICKUP_CELEBRATE_SLOT, 0),
            "player poses with both hands raised (slot 12) during chest pickup celebration"
        );
    }

    #[test]
    fn instant_transmission_uses_slot_19_forehead_pose_not_kamehameha() {
        let mut field = katchin_wall_with_instant_transmission();
        let hold_b = GameInput::from_current_bits(buus_formats::input::GameButton::B.mask());
        field.step(&hold_b);
        assert!(field.transmission.is_some(), "Instant Transmission aim started");
        assert_eq!(
            field.debug_player_pose(),
            (super::INSTANT_TRANSMISSION_SLOT, 0),
            "Instant Transmission must use slot 19 (forehead focus), never Kamehameha slot 18"
        );
    }

    #[test]
    fn ground_drops_include_capsules_soda_chicken_and_clothes_gear() {
        let key = MapKey {
            group: 1,
            area_id: 11,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 11, 1) loads");
        let (px, py) = field.player_pixels();
        field.ground_drops.push(super::GroundDrop {
            x: px,
            y: py,
            kind: super::DropKind::Capsule,
            age: 0,
        });
        field.ground_drops.push(super::GroundDrop {
            x: px,
            y: py,
            kind: super::DropKind::Food(2), // Chicken Leg
            age: 0,
        });
        field.ground_drops.push(super::GroundDrop {
            x: px,
            y: py,
            kind: super::DropKind::Drink(12), // Soda
            age: 0,
        });
        field.ground_drops.push(super::GroundDrop {
            x: px,
            y: py,
            kind: super::DropKind::Clothes(5), // Cotton Gi
            age: 0,
        });
        let items_before = field.state.owned_ids().len();
        field.step(&GameInput::default());
        assert!(field.state.supply_count(22).unwrap_or(0) >= 1, "Capsule collected");
        assert!(field.state.supply_count(2).unwrap_or(0) >= 1, "Chicken Leg collected");
        assert!(field.state.supply_count(12).unwrap_or(0) >= 1, "Soda collected");
        assert!(
            field.state.owned_ids().len() > items_before,
            "Clothes gear collected into Equip inventory"
        );
    }

    #[test]
    fn accessor_54_spawns_kais_on_1_10_and_fighters_on_1_20() {
        let key = MapKey {
            group: 1,
            area_id: 10,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 10, 1) loads");
        for idx in 1..=5 {
            field.apply_script_event(&buus_formats::story::StoryEvent::ObjectMethod { value: idx });
        }
        let active_profiles: Vec<usize> = field
            .objects
            .iter()
            .filter(|o| o.is_present(&field.state, &field.gates) && o.visible && o.placed)
            .map(|o| o.profile)
            .collect();
        // Resource IDs [292, 250, 81, 224, 131] map to sprite profiles (id - 10):
        // West Kai (282), South Kai (240), East Kai (71), Pikkon (214), Grand Kai (121).
        for (resource_id, expected_profile) in [
            (292, 282),
            (250, 240),
            (81, 71),
            (224, 214),
            (131, 121),
        ] {
            assert!(
                active_profiles.contains(&expected_profile),
                "accessor 54 should spawn Kai/actor profile {expected_profile} (resource {resource_id}) on (1, 10); got {active_profiles:?}"
            );
            assert!(
                field
                    .objects
                    .iter()
                    .any(|o| o.slot == Some(resource_id) && o.profile == expected_profile && o.visible && o.placed),
                "accessor 54 should bind script slot {resource_id} to profile {expected_profile} on (1, 10)"
            );
        }

        // Area (1, 20): Other World Tournament fighters (entries 0..=6) spawn visibly via accessor 54.
        let arena_key = MapKey {
            group: 1,
            area_id: 20,
            selector: 1,
        };
        let mut arena = FieldScene::load_map(&assets(), arena_key).expect("map (1, 20, 1) loads");
        for idx in 0..=6 {
            arena.apply_script_event(&buus_formats::story::StoryEvent::ObjectMethod { value: idx });
        }
        let arena_profiles: Vec<usize> = arena
            .objects
            .iter()
            .filter(|o| o.is_present(&arena.state, &arena.gates) && o.visible && o.placed)
            .map(|o| o.profile)
            .collect();
        for (resource_id, expected_profile) in [
            (206, 196),
            (60, 50),
            (58, 48),
            (91, 81),
            (182, 172),
            (23, 13),
            (224, 214),
        ] {
            assert!(
                arena_profiles.contains(&expected_profile),
                "accessor 54 should spawn tournament fighter profile {expected_profile} (resource {resource_id}) on (1, 20); got {arena_profiles:?}"
            );
            assert!(
                arena
                    .objects
                    .iter()
                    .any(|o| o.slot == Some(resource_id) && o.profile == expected_profile && o.visible && o.placed),
                "accessor 54 should bind script slot {resource_id} to profile {expected_profile} on (1, 20)"
            );
        }
    }

    #[test]
    fn accessor_79_spawns_pikkon_boss_at_ring_npc_position_not_outside_ring() {
        let key = MapKey {
            group: 1,
            area_id: 20,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (1, 20, 1) loads");
        // Spawn Pikkon NPC (list-0 entry 6, resource 224 -> profile 214, slot 224) and move him inside the ring.
        field.apply_script_event(&buus_formats::story::StoryEvent::ObjectMethod { value: 6 });
        let pikkon_profile = 214;
        let pikkon_slot = buus_formats::cutscene_actors::slot_of_profile(pikkon_profile)
            .expect("Pikkon script slot");
        assert_eq!(pikkon_slot, 224);
        let npc = field
            .objects
            .iter_mut()
            .find(|o| o.slot == Some(pikkon_slot) && o.profile == pikkon_profile)
            .expect("Pikkon NPC spawned by accessor 54");
        npc.position = (376 << 8, 384 << 8);
        npc.placed = true;
        // Now swap into Pikkon Boss (list-0 entry 7) via accessor 79.
        field.apply_script_event(&buus_formats::story::StoryEvent::SlotObject {
            accessor: 79,
            slot: pikkon_slot,
            values: vec![7],
        });
        let boss = field
            .objects
            .iter()
            .find(|o| {
                o.is_present(&field.state, &field.gates)
                    && o.enemy.is_some()
                    && o.profile == pikkon_profile
            })
            .expect("Pikkon boss spawned");
        assert_eq!(
            boss.pixels(),
            (376, 384),
            "Pikkon boss must spawn at NPC's live in-ring position instead of (456, 544) outside the ring"
        );
        assert!(
            !field
                .objects
                .iter()
                .any(|o| o.slot.is_some() && o.profile == pikkon_profile && o.enemy.is_none()),
            "cutscene NPC copy of Pikkon should be replaced when boss spawns"
        );
    }
}

/// The (1, 3) door guard (talk trigger 2, package 55, actor slot 304), `docs/re/story-harness.md`.
#[cfg(test)]
mod guard_tests {
    use super::{FieldScene, RIGHT, hand_to_cutscene};
    use crate::cutscene_screen::{CutsceneFlow, advance};
    use buus_formats::area_spawns::{Factory, parse_area_spawns};
    use buus_formats::collision_bitmap::rect_is_fully_set;
    use buus_formats::field_view::MapKey;
    use buus_formats::input::{GameButton, GameInput};
    use std::path::Path;

    const OFFICE: MapKey = MapKey {
        group: 1,
        area_id: 3,
        selector: 1,
    };
    const AREA_15_1: MapKey = MapKey {
        group: 15,
        area_id: 1,
        selector: 1,
    };
    const NORTH_ROOM: MapKey = MapKey {
        group: 1,
        area_id: 4,
        selector: 1,
    };

    fn assets() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    }

    /// The guard's cells, as the original blocks them while he stands in the doorway.
    const DOORWAY: [i32; 4] = [112, 240, 128, 248];

    fn press(field: &mut FieldScene, input: &mut GameInput, mask: u16) {
        input.advance(mask);
        field.step(input);
    }

    /// Talks to the guard from the front of his box and runs his package to its end. A pulses
    /// advance the text and B closes a finished box, as the route does.
    fn talk_through(field: &mut FieldScene, flow: &mut CutsceneFlow) -> usize {
        let mut input = GameInput::default();
        press(field, &mut input, GameButton::A.mask());
        assert!(
            hand_to_cutscene(field, flow),
            "the guard's talk opens the cutscene"
        );
        for frame in 0..6_000 {
            let held = match frame % 16 {
                4 => GameButton::A.mask(),
                12 => GameButton::B.mask(),
                _ => 0,
            };
            input.advance(held);
            let (done, _) = advance(flow, field, &input);
            if done {
                return frame;
            }
        }
        panic!("the guard's text ends");
    }

    #[test]
    fn the_guard_is_an_actor_in_the_doorway_until_he_is_talked_to() {
        let field = FieldScene::load_map(&assets(), OFFICE).expect("the office loads");
        assert_eq!(field.script_actor_position(304), Some((112, 240)));
        assert!(
            !rect_is_fully_set(DOORWAY, field.collision_bitmap()),
            "the doorway is blocked"
        );
    }

    /// The guard is one drawn actor: the trigger's own object is the only one at the doorway (the
    /// parameter object of list 0 and the walking NPC are not both drawn there).
    #[test]
    fn the_guard_is_one_drawn_actor() {
        let field = FieldScene::load_map(&assets(), OFFICE).expect("the office loads");
        let doorway = (112 << 8, 240 << 8);
        let drawn = field
            .objects
            .iter()
            .filter(|object| object.visible && object.placed && object.position == doorway)
            .count();
        assert_eq!(drawn, 1, "one drawn object at the doorway");
    }

    /// A walking talk NPC is its list 0 parameter object: the trigger's list index names the spawn
    /// whose resource id is the trigger's slot (the door guard, and area (15, 1)'s NPC).
    #[test]
    fn a_walker_is_its_parameter_object_entry() {
        for (key, entry, slot) in [(OFFICE, 2, 304), (AREA_15_1, 0, 69)] {
            let field = FieldScene::load_map(&assets(), key).expect("the area loads");
            let record = field
                .bundle
                .manifest
                .areas
                .iter()
                .find(|area| (area.group, area.area_id) == (key.group, key.area_id))
                .expect("the area is in the manifest");
            let spawns = parse_area_spawns(record).expect("the spawns parse");
            let spawn = &spawns.spawns[entry];
            assert_eq!(spawn.factory, Factory::ParamObject);
            assert_eq!(spawn.resource_id(), Some(slot));
        }
    }

    /// The walking NPCs come from `talk-walkers.json`, not a list: area (15, 1)'s NPC (talk trigger 0,
    /// package 431, slot 69, walks at the start) is solid and slot-bound at its box.
    #[test]
    fn a_derived_walker_is_solid_and_slot_bound_at_its_box() {
        let field = FieldScene::load_map(&assets(), AREA_15_1).expect("area (15, 1) loads");
        assert_eq!(field.script_actor_position(69), Some((272, 128)));
        assert!(
            !rect_is_fully_set([272, 128, 288, 136], field.collision_bitmap()),
            "the NPC's box is blocked"
        );
    }

    /// An open text box holds the field: while the guard's text runs, the d-pad does not move the
    /// player, and the box stays open until it is closed (the screen routes the input to the cutscene).
    #[test]
    fn an_open_text_box_holds_the_d_pad() {
        let assets = assets();
        let mut field = FieldScene::load_map(&assets, OFFICE).expect("the office loads");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        field.state.set_flag(2).expect("flag 2 is in the table");
        field.position.x = 90 << 8;
        field.position.y = 240 << 8;
        field.direction = RIGHT;
        let mut input = GameInput::default();
        press(&mut field, &mut input, GameButton::A.mask());
        assert!(
            hand_to_cutscene(&mut field, &mut flow),
            "the talk opens the box"
        );
        let start = field.player_pixels();
        let mut held = GameInput::default();
        for _ in 0..60 {
            held.advance(GameButton::Left.mask());
            let (done, _) = advance(&mut flow, &mut field, &held);
            assert!(!done, "an open box does not close on the d-pad");
        }
        assert_eq!(
            field.player_pixels(),
            start,
            "the field does not move under the box"
        );
    }

    #[test]
    fn talking_to_the_guard_clears_the_doorway_and_the_exit_fires() {
        let assets = assets();
        let mut field = FieldScene::load_map(&assets, OFFICE).expect("the office loads");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        // Flag 2 is set by the office scene before the guard talks (the route, frame 13000).
        field.state.set_flag(2).expect("flag 2 is in the table");
        // The route's stance: the player at (90, 240), facing the guard on the right.
        field.position.x = 90 << 8;
        field.position.y = 240 << 8;
        field.direction = RIGHT;
        let mut input = GameInput::default();
        press(&mut field, &mut input, 0);
        let frames = talk_through(&mut field, &mut flow);
        assert!(frames < 5_000);
        // The walk runs on the field's frames after the text (the list is busy until it arrives).
        let idle = GameInput::default();
        for _ in 0..600 {
            if !field.script_busy() {
                break;
            }
            field.step(&idle);
        }
        assert!(!field.script_busy(), "the guard's walk finishes");
        assert_eq!(
            field.script_actor_position(304),
            Some((87, 240)),
            "package 55 walks the guard to (87, 240)"
        );
        assert!(
            rect_is_fully_set(DOORWAY, field.collision_bitmap()),
            "the doorway cells are walkable once he has left"
        );
        // RIGHT to x 116, then UP through the door (x 104 to 121) into (1, 4, 1).
        let mut input = GameInput::default();
        for _ in 0..400 {
            if field.player_pixels().0 >= 116 {
                break;
            }
            press(&mut field, &mut input, GameButton::Right.mask());
        }
        assert!(field.player_pixels().0 >= 116, "RIGHT reaches x 116");
        for _ in 0..400 {
            if field.map_key() == NORTH_ROOM {
                break;
            }
            press(&mut field, &mut input, GameButton::Up.mask());
        }
        assert_eq!(field.map_key(), NORTH_ROOM, "the door leads to (1, 4, 1)");
    }

    /// The (1, 16) Kamehameha door's box (`docs/re/story-harness.md`, emulator frame 2961).
    const KAMEHAMEHA_DOOR_BOX: [i32; 4] = [104, 120, 144, 136];

    fn cave_of_the_ancients() -> FieldScene {
        let key = MapKey {
            group: 1,
            area_id: 16,
            selector: 1,
        };
        FieldScene::load_map(&assets(), key).expect("map (1, 16) loads")
    }

    #[test]
    fn the_kamehameha_door_blocks_the_walk_while_its_flag_is_clear() {
        let field = cave_of_the_ancients();
        assert!(
            !rect_is_fully_set(KAMEHAMEHA_DOOR_BOX, field.collision_bitmap()),
            "the door's box is solid with flag 11 clear"
        );
    }

    #[test]
    fn a_kamehameha_hit_opens_the_door_and_sets_flag_11() {
        let mut field = cave_of_the_ancients();
        let kamehameha = super::HitDescriptor {
            route: buus_formats::combat::HitRoute::Secondary,
            skip_crit: false,
            class: buus_formats::ki_beam::BEAM_CLASS_BASE,
            power: 0x400,
            scale: 41,
        };
        let hit = super::HitBox {
            x0: 130,
            y0: 112,
            x1: 142,
            y1: 138,
        };
        field.open_technique_doors(hit, kamehameha);
        assert!(field.state.flag(11), "the removal program sets flag 11");
        assert!(
            rect_is_fully_set(KAMEHAMEHA_DOOR_BOX, field.collision_bitmap()),
            "the door's box is passable once it is open"
        );
    }

    #[test]
    fn an_energy_blast_hit_does_not_open_the_kamehameha_door() {
        let mut field = cave_of_the_ancients();
        let hit = super::HitBox {
            x0: 130,
            y0: 112,
            x1: 142,
            y1: 138,
        };
        field.open_technique_doors(hit, super::TECHNIQUE_BLAST_HIT);
        assert!(!field.state.flag(11), "the Energy Blast is class 4, not 5");
        assert!(
            !rect_is_fully_set(KAMEHAMEHA_DOOR_BOX, field.collision_bitmap()),
            "the door still blocks the walk"
        );
    }

    #[test]
    fn a_kamehameha_beam_fired_at_the_door_opens_it() {
        let mut field = cave_of_the_ancients();
        let cursor = field.state.records[0]
            .techniques()
            .iter()
            .position(|&number| number == 15)
            .expect("the new game's list holds technique 15");
        field.state.records[0].set_technique_cursor(u8::try_from(cursor).expect("a short list"));
        field.position.x = 128 << super::POSITION_SHIFT;
        field.position.y = 148 << super::POSITION_SHIFT;
        field.direction = super::UP;
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        for _ in 0..200 {
            if field.state.flag(11) {
                break;
            }
            field.step(&input);
        }
        assert!(field.state.flag(11), "the held beam opens the door");
    }

    #[test]
    fn a_struck_package_door_starts_its_package_on_the_cutscene_screen() {
        // The (11, 1) door at [209, 64, 239, 80] runs package 80 (its type word +4) when an Energy Blast opens it.
        let key = MapKey {
            group: 11,
            area_id: 1,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (11, 1) loads");
        field.open_technique_doors(
            super::HitBox {
                x0: 215,
                y0: 66,
                x1: 225,
                y1: 76,
            },
            super::TECHNIQUE_BLAST_HIT,
        );
        assert_eq!(field.pending_door_package, Some(80));
        assert!(
            rect_is_fully_set([209, 64, 239, 80], field.collision_bitmap()),
            "the door is open"
        );
        let mut cutscene = CutsceneFlow::load(&assets()).expect("cutscene assets load");
        assert!(hand_to_cutscene(&mut field, &mut cutscene));
        assert_eq!(cutscene.package(), Some(80));
        assert_eq!(field.pending_door_package, None, "the package starts once");
    }

    #[test]
    fn a_solid_door_of_another_area_blocks_the_walk_until_a_secondary_hit_opens_it() {
        // The list 1 door of (11, 2) at [369, 48, 399, 64]: an always-present door (activation 0) with
        // mask 0x0002, so any Secondary hit (the Energy Blast) shares bit 1 with it.
        let key = MapKey {
            group: 11,
            area_id: 2,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("map (11, 2) loads");
        let rect = [369, 48, 399, 64];
        assert!(
            !rect_is_fully_set(rect, field.collision_bitmap()),
            "the door's box blocks the walk on the area load"
        );
        field.open_technique_doors(
            super::HitBox {
                x0: 370,
                y0: 50,
                x1: 380,
                y1: 60,
            },
            super::TECHNIQUE_BLAST_HIT,
        );
        assert!(
            rect_is_fully_set(rect, field.collision_bitmap()),
            "an Energy Blast opens the door and its box is passable"
        );
    }

    /// The (8, 1) door at [233, 88, 263, 104] (mask 3, always present): its removal program is `push 497; read 200
    /// (the level); push -1; read 216`, which runs package 497 with the level as word 0. The emulator run
    /// (`docs/re/story-harness.md`, "Level doors") opened it at level 1 and at level 65 with no box and no flag.
    #[test]
    fn a_level_door_opens_below_and_above_its_level_and_hands_its_program_over() {
        for experience in [0_u32, 7400] {
            let key = MapKey {
                group: 8,
                area_id: 1,
                selector: 1,
            };
            let mut field = FieldScene::load_map(&assets(), key).expect("map (8, 1) loads");
            field.state.records[0].set_experience(experience);
            assert_eq!(field.state.records[0].experience(), experience);
            field.open_technique_doors(
                super::HitBox {
                    x0: 240,
                    y0: 92,
                    x1: 250,
                    y1: 100,
                },
                super::HitDescriptor {
                    route: buus_formats::combat::HitRoute::Secondary,
                    skip_crit: false,
                    class: buus_formats::ki_beam::BEAM_CLASS_BASE,
                    power: 0x400,
                    scale: 41,
                },
            );
            assert!(
                rect_is_fully_set([233, 88, 263, 104], field.collision_bitmap()),
                "the door opens at experience {experience}"
            );
            assert!(
                !field.state.flag(11),
                "no flag is set by the removal of this door"
            );
            assert!(
                field.pending_zone_program.is_some(),
                "the program runs on the cutscene screen (package 497 is a call)"
            );
        }
    }

    #[test]
    fn supply_pickup_effect_holds_player_for_sixty_frames_then_restores_control() {
        let Ok(mut field) = FieldScene::load_map(&assets(), OFFICE) else {
            panic!("the office loads");
        };
        let start_pos = field.player_pixels();
        field.start_supply_pickup(7);
        assert_eq!(
            field
                .supply_pickup()
                .map(buus_formats::script_effects::SupplyPickupEffect::supply_id),
            Some(7)
        );
        let move_right = GameInput::from_current_bits(GameButton::Right.mask());
        for _ in 0..59 {
            field.step(&move_right);
            assert!(field.supply_pickup().is_some());
            assert_eq!(field.player_pixels(), start_pos);
        }
        // Frame 60 finishes the pickup effect.
        field.step(&move_right);
        assert!(field.supply_pickup().is_none());
    }

    #[test]
    fn trigger_walk_state_tracks_frame_counter_and_accessor_139_refresh() {
        let Ok(mut field) = FieldScene::load_map(&assets(), OFFICE) else {
            panic!("the office loads");
        };
        let before_gen = field.trigger_walk_state().generation;
        let before_frames = field.trigger_walk_state().frame_counter;
        let still = GameInput::default();
        field.step(&still);
        assert!(
            field.trigger_walk_state().frame_counter > before_frames,
            "stepping the field advances TriggerWalkState::frame_counter"
        );
        field.on_accessor_139_refresh();
        assert_eq!(field.trigger_walk_state().generation, before_gen + 1);
        assert_eq!(field.trigger_walk_state().frame_counter, 1);
    }

    #[test]
    fn basic_a_button_punch_damages_enemy_in_front_of_goku() {
        use crate::field_screen::{POSITION_SHIFT, RIGHT};
        use buus_formats::cutscene_actors::ApplyOutcome;
        use buus_formats::story::StoryEvent;
        let key = MapKey {
            group: 1,
            area_id: 15,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets(), key).expect("(1, 15) loads");
        let spawn = StoryEvent::SlotObject {
            accessor: 79,
            slot: 0,
            values: vec![1],
        };
        assert_eq!(field.apply_script_event(&spawn), ApplyOutcome::Used);
        let enemy_pos = field
            .objects
            .iter()
            .find(|o| o.enemy.is_some() && o.gate.is_none())
            .expect("spawned boss enemy")
            .pixels();
        let before_hp = field
            .objects
            .iter()
            .find(|o| o.enemy.is_some() && o.gate.is_none())
            .and_then(|o| o.enemy.as_ref().map(|(e, _)| e.hp))
            .expect("boss hp");
        // Stand immediately left of the boss facing right and press A to punch.
        field.position.x = (enemy_pos.0 - 12) << POSITION_SHIFT;
        field.position.y = enemy_pos.1 << POSITION_SHIFT;
        field.direction = RIGHT;
        let mut input = GameInput::default();
        input.advance(GameButton::A.mask());
        field.step(&input);
        assert!(field.melee_frames > 0, "A press starts melee swing");
        let after_hp = field
            .objects
            .iter()
            .find(|o| o.enemy.is_some() && o.gate.is_none())
            .and_then(|o| o.enemy.as_ref().map(|(e, _)| e.hp))
            .unwrap_or(0);
        assert!(
            after_hp < before_hp,
            "basic A-button melee punch must damage enemy in front of Goku ({before_hp} -> {after_hp})"
        );
    }

    #[test]
    fn double_tap_same_direction_starts_sprint_and_wall_bonk_shakes() {
        let mut field = FieldScene::load(&assets()).expect("snake way loads");
        let mut input = GameInput::default();
        // Tap 1: hold Up 4 frames along open Snake Way road
        for _ in 0..4 {
            input.advance(GameButton::Up.mask());
            field.step(&input);
        }
        assert!(!field.running, "single tap must not sprint");
        // Release Up for 3 frames
        for _ in 0..3 {
            input.advance(0);
            field.step(&input);
        }
        // Tap 2: press & hold Up again within DOUBLE_TAP_WINDOW -> sprint!
        input.advance(GameButton::Up.mask());
        field.step(&input);
        assert!(
            field.running,
            "double-tapping the SAME direction (tap-release-tap) must start sprinting"
        );
        // Now sprint Right until hitting Snake Way's edge -> triggers wall-bonk + shake!
        for _ in 0..3 {
            input.advance(0);
            field.step(&input);
        }
        input.advance(GameButton::Right.mask());
        field.step(&input);
        input.advance(0);
        field.step(&input);
        let mut bonked = false;
        for _ in 0..80 {
            input.advance(GameButton::Right.mask());
            field.step(&input);
            if field.bonk_frames > 0 && field.shake_frames > 0 {
                bonked = true;
                break;
            }
        }
        assert!(
            bonked,
            "sprinting into a solid wall must trigger bonk stun and camera shake"
        );
    }

    #[test]
    fn woods_fighters_have_distinct_palette_remapped_pixels() {
        let sprites = buus_formats::field_view::SpriteLibrary::load(&assets().join("sprites"))
            .expect("sprites load");
        let p199 = sprites.frame(199, 0, 0, 0).expect("199").expect("frame 199").pixels;
        let p201 = sprites.frame(201, 0, 0, 0).expect("201").expect("frame 201").pixels;
        let p203 = sprites.frame(203, 0, 0, 0).expect("203").expect("frame 203").pixels;
        let p205 = sprites.frame(205, 0, 0, 0).expect("205").expect("frame 205").pixels;
        assert_ne!(p199, p201, "Woods fighter 201 must differ from 199 via palette_remap");
        assert_ne!(p199, p203, "Woods fighter 203 must differ from 199 via palette_remap");
        assert_ne!(p201, p205, "Woods fighter 205 must differ from 201 via palette_remap");
    }

    #[test]
    fn grand_kai_woods_60fps_frame_budget() {
        let mut field = FieldScene::load_map(
            &assets(),
            MapKey {
                group: 1,
                area_id: 11,
                selector: 1,
            },
        )
        .expect("woods loads");
        let vp = buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT;
        let mut input = GameInput::default();
        // Warm up sprite & tile atlas caches (2 frames)
        for _ in 0..2 {
            input.advance(GameButton::Right.mask());
            field.step(&input);
            let _ = field.compose_viewport(vp).expect("warmup compose");
        }
        let start = std::time::Instant::now();
        let frames = 30u32;
        for _ in 0..frames {
            input.advance(GameButton::Right.mask());
            field.step(&input);
            let _ = field.compose_viewport(vp).expect("timed compose");
        }
        let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
        assert!(
            avg_ms < 5.0,
            "Grand Kai's Woods 16:9 frame time ({avg_ms:.2} ms/frame) exceeded 5.0 ms 60fps budget"
        );
    }

    #[test]
    fn sustained_600_frame_run_has_constant_frame_time_and_no_object_leak() {
        let mut field = FieldScene::load_map(
            &assets(),
            MapKey {
                group: 1,
                area_id: 11,
                selector: 1,
            },
        )
        .expect("woods loads");
        let vp = buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT;
        let initial_objects = field.objects.len();
        let mut input = GameInput::default();
        // Warm up caches
        for _ in 0..4 {
            input.advance(GameButton::Right.mask());
            field.step(&input);
            let _ = field.compose_viewport(vp).expect("warmup");
        }
        let mut first_100_ms = 0.0f64;
        let mut last_100_ms = 0.0f64;
        for frame in 0..600u32 {
            // Walk back and forth, punch, and fire Ki blasts across 600 sustained frames
            let dir = if (frame / 60).is_multiple_of(2) {
                GameButton::Right.mask()
            } else {
                GameButton::Left.mask()
            };
            let action = if frame.is_multiple_of(45) {
                GameButton::A.mask()
            } else if frame.is_multiple_of(70) {
                GameButton::B.mask()
            } else {
                0
            };
            input.advance(dir | action);
            let t0 = std::time::Instant::now();
            field.step(&input);
            let _ = field.compose_viewport(vp).expect("compose");
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            if frame < 100 {
                first_100_ms += dt;
            } else if frame >= 500 {
                last_100_ms += dt;
            }
        }
        let first_avg = first_100_ms / 100.0;
        let last_avg = last_100_ms / 100.0;
        assert_eq!(
            field.objects.len(),
            initial_objects,
            "600 frames of play must not leak or duplicate field objects ({initial_objects} -> {})",
            field.objects.len()
        );
        assert!(
            field.projectiles.len() <= 8,
            "projectiles must stay bounded, got {}",
            field.projectiles.len()
        );
        assert!(
            last_avg < 5.0,
            "sustained frame time ({last_avg:.2} ms/frame) exceeded 5.0 ms budget"
        );
        assert!(
            last_avg <= (first_avg * 1.8).max(1.0),
            "exponential slowdown detected: first 100 avg {first_avg:.2} ms -> last 100 avg {last_avg:.2} ms"
        );
    }

    #[test]
    fn player_occlusion_xray_subtly_blends_only_foreground_covered_pixels() {
        let vw = 8usize;
        let vh = 8usize;
        let sprite = buus_formats::field_view::SpriteFrame {
            width: 2,
            height: 2,
            offset: (0, 0),
            pixels: vec![1, 1, 0, 1],
        };
        let mut frame = vec![0u8; vw * vh * 4];
        // Pre-foreground: Goku orange gi [240, 120, 20, 255] at (2,2), (3,2), (3,3)
        for &(x, y) in &[(2usize, 2usize), (3, 2), (3, 3)] {
            let i = (y * vw + x) * 4;
            frame[i..i + 4].copy_from_slice(&[240, 120, 20, 255]);
        }
        let patch = super::snapshot_sprite_patch(&frame, vw, vh, &sprite, 2, 2);
        // Simulate Snake Head foreground covering ONLY (2,2), leaving (3,2) open
        let fg_idx = (2 * vw + 2) * 4;
        frame[fg_idx..fg_idx + 4].copy_from_slice(&[200, 200, 220, 255]);

        super::apply_player_occlusion_xray(&mut frame, vw, vh, &patch, &sprite, 2, 2);

        // Occluded pixel (2,2) blends subtly (~73% Snake Head + ~27% Goku)
        assert_ne!(&frame[fg_idx..fg_idx + 3], &[200, 200, 220]);
        assert!(frame[fg_idx] > 200 && frame[fg_idx] < 240);
        // Open pixel (3,2) is 100% untouched Goku color
        let open_idx = (2 * vw + 3) * 4;
        assert_eq!(&frame[open_idx..open_idx + 4], &[240, 120, 20, 255]);
    }

    #[test]
    fn map_1_11_renders_closed_chests_and_swaps_to_open_chests_on_accessors_99_100() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let key = MapKey {
            group: 1,
            area_id: 11,
            selector: 1,
        };
        let mut field = FieldScene::load_map(&assets, key).expect("map (1, 11) loads");
        // Initially: layers 1 and 3 (closed chests) visible; layers 0 and 2 (open chests) hidden.
        assert_eq!(field.map_layer_visible, vec![false, true, false, true]);

        // Place Goku near the Armbands chest at (416, 312) and compose viewport.
        field.position.x = 400 << super::POSITION_SHIFT;
        field.position.y = 320 << super::POSITION_SHIFT;
        field.camera.follow(field.position.x, field.position.y);
        let vp = buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT;
        let (closed_frame, cam) = field.compose_viewport(vp).expect("compose closed");

        // Now simulate opening the Armbands chest: accessor 99(3) hides closed, 100(2) shows open.
        field.set_map_layer_visible(3, false);
        field.set_map_layer_visible(2, true);
        let (open_frame, cam2) = field.compose_viewport(vp).expect("compose open");
        assert_eq!(cam, cam2);
        assert_ne!(
            closed_frame, open_frame,
            "swapping closed chest (layer 3) to open chest (layer 2) must change rendered pixels"
        );

        // Verify area_enter script (0x080753d0) restores open chest when flag 4 is set on re-entry.
        field.state.flags.set(4).expect("set flag 4");
        field.warp(key, (400, 320), false).expect("re-enter map (1, 11)");
        assert_eq!(
            field.map_layer_visible,
            vec![false, true, true, false],
            "flag 4 on re-entry must keep Armbands chest open (layer 2 visible, layer 3 hidden)"
        );
    }

    #[test]
    fn melee_strike_plays_authentic_sfx_and_flinches_and_knocks_back_enemy() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = FieldScene::load(&assets).expect("field loads");
        field.direction = super::RIGHT;
        let (px, py) = field.player_pixels();
        // Empty punch swing -> authentic GBA punch whoosh (50 or 51), NEVER click (4)
        field.objects.clear();
        field.pending_sfx.clear();
        field.perform_basic_melee_strike();
        let swing_sfx = std::mem::take(&mut field.pending_sfx);
        assert!(
            swing_sfx.contains(&50) || swing_sfx.contains(&51),
            "empty punch must play GBA punch whoosh 50/51, got {swing_sfx:?}"
        );

        // Place an enemy right in front of Goku and punch it
        let mut foe = super::FieldObject::new(
            107,
            (px + 12, py),
            None,
            Some((
                buus_formats::combat::EnemyState::spawn(5000).expect("spawn"),
                buus_formats::object_types::CombatStats::default(),
            )),
        );
        foe.visible = true;
        field.objects.push(foe);
        field.perform_basic_melee_strike();
        let hit_sfx = std::mem::take(&mut field.pending_sfx);
        assert!(
            hit_sfx.contains(&48) || hit_sfx.contains(&49),
            "connected melee hit must play GBA impact 48/49, got {hit_sfx:?}"
        );
        assert!(
            field.objects[0].hurt_frames > 0,
            "struck enemy must enter hurt_frames flinch stun"
        );
        assert!(
            field.objects[0].knockback_vel.0 > 0,
            "struck enemy to Goku's right must receive rightward knockback velocity"
        );

        // Food supply ground drop adds to inventory and plays crisp pickup chime (44)
        let before_food = field.state.supply_count(1).unwrap_or(0);
        field.ground_drops.push(super::GroundDrop {
            x: px,
            y: py,
            kind: super::DropKind::Food(1),
            age: 0,
        });
        field.step(&GameInput::from_current_bits(0));
        assert_eq!(field.state.supply_count(1), Some(before_food + 1));
        assert!(field.pending_sfx.contains(&44));
    }

    #[test]
    fn scouter_toggles_on_select_and_renders_visor_and_radar() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = FieldScene::load(&assets).expect("field loads");
        let text = crate::game_text::GameText::load(&assets).expect("text loads");
        assert!(!field.scouter_active);

        // Edge-press Select (M) toggles Scouter on and plays UI beep SFX
        let mut input = GameInput::default();
        input.advance(GameButton::Select.mask());
        field.pending_sfx.clear();
        field.step(&input);
        assert!(field.scouter_active, "Select edge-press must enable Scouter");
        assert!(field.pending_sfx.contains(&44), "Scouter toggle must emit UI beep SFX");

        // Place a visible enemy nearby and render 426x240 widescreen frame with Scouter active
        let (px, py) = field.player_pixels();
        let mut foe = super::FieldObject::new(
            107,
            (px + 32, py),
            None,
            Some((
                buus_formats::combat::EnemyState::spawn(1200).expect("spawn"),
                buus_formats::object_types::CombatStats::default(),
            )),
        );
        foe.visible = true;
        foe.placed = true;
        field.objects.push(foe);

        let vp = buus_formats::field_camera::FieldViewport {
            width: 426,
            height: 240,
        };
        let (mut frame_scouter, cam) = field.compose_viewport(vp).expect("compose scouter");
        super::draw_remaster_hud(&mut frame_scouter, 426, 240, &field, cam, &text);

        // Toggle Scouter back off and compare visor pixels
        input.advance(0);
        field.step(&input);
        input.advance(GameButton::Select.mask());
        field.step(&input);
        assert!(!field.scouter_active, "Second Select press must disable Scouter");

        let (mut frame_normal, cam2) = field.compose_viewport(vp).expect("compose normal");
        super::draw_remaster_hud(&mut frame_normal, 426, 240, &field, cam2, &text);
        assert_ne!(
            frame_scouter, frame_normal,
            "Scouter green scanline visor + readout + radar must visibly alter the widescreen frame"
        );
    }

    #[test]
    fn instant_transmission_uses_carved_target_cursor_asset() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = FieldScene::load(&assets).expect("field loads");
        if let Some(rec) = field.state.leader_record_mut() {
            let _ = rec.set_techniques(&[14]);
        }
        field.stats.ki = field.stats.max_ki.max(100);
        assert!(
            field.carved_art.get(3, 4).is_some(),
            "carved_pack.bin must contain carved target_cursor (tag 3, id 4)"
        );
        assert!(
            field.carved_art.get(5, 6).is_some() && field.carved_art.get(5, 5).is_some(),
            "carved_pack.bin must contain carved gold GBA door digits 0..9 (tag 5)"
        );
        let mut input = GameInput::default();
        input.advance(GameButton::B.mask());
        field.step(&input);
        assert!(
            field.transmission.is_some(),
            "Holding B with Instant Transmission selected must enter aim mode"
        );
        let vp = buus_formats::field_camera::FieldViewport {
            width: 426,
            height: 240,
        };
        let (frame, _cam) = field.compose_viewport(vp).expect("compose IT aim");
        assert_eq!(frame.len(), 426 * 240 * 4);
    }

    #[test]
    fn unified_hud_renders_cleanly_in_widescreen_viewport() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = FieldScene::load(&assets).expect("field loads");
        let text = crate::game_text::GameText::load(&assets).expect("text loads");
        assert!(
            field.carved_art.get(6, 57).is_some(),
            "carved_pack.bin must include Goku 24x24 portrait (tag 6, id 57)"
        );
        assert!(
            field.carved_art.get(3, 3).is_some(),
            "carved_pack.bin must include carved zenie_coin (tag 3, id 3)"
        );
        assert!(
            field.carved_art.get(4, 0).is_some() && field.carved_art.get(4, 1).is_some(),
            "carved_pack.bin must include carved hud_stat_0 & hud_stat_1 badges (tag 4)"
        );
        field.stats.stat_points = 3;
        let vp = buus_formats::field_camera::FieldViewport {
            width: 426,
            height: 240,
        };
        let (mut frame, cam) = field.compose_viewport(vp).expect("compose widescreen");
        super::draw_remaster_hud(&mut frame, 426, 240, &field, cam, &text);
        // Verify portrait bezel gold top-left corner at (5, 5)
        let idx = (5 * 426 + 5) * 4;
        assert_eq!(&frame[idx..idx + 4], &[224, 172, 44, 255]);
    }

    #[test]
    fn ssj_transformation_phase_state_machine_and_profile_mapping() {
        use buus_formats::party::transformed_sprite_profile;
        use buus_formats::techniques::{
            SUPER_SAIYAN_GATE_KI, TRANSFORM_CHARGE_FRAMES, TRANSFORM_PEAK_FLASH_FRAMES,
            TRANSFORM_REVERT_SWAP_FRAME, TRANSFORM_REVERT_TOTAL_FRAMES, TRANSFORM_SETTLE_FRAMES,
            TransformAnimStep, TransformEvent, TransformKind, TransformPhase, TransformationState,
        };

        // 1. ROM-verified Saiyan sprite profile swaps (Base -> SSJ -> SSJ3).
        assert_eq!(transformed_sprite_profile(107, TransformKind::SuperSaiyan), 109);
        assert_eq!(transformed_sprite_profile(107, TransformKind::SuperSaiyan3), 111);
        assert_eq!(transformed_sprite_profile(97, TransformKind::SuperSaiyan), 103);
        assert_eq!(transformed_sprite_profile(269, TransformKind::SuperSaiyan), 272);
        assert_eq!(transformed_sprite_profile(113, TransformKind::SuperSaiyan), 114);
        assert_eq!(transformed_sprite_profile(259, TransformKind::SuperSaiyan), 260);

        // 2. Full phase state machine: Idle -> Charging -> PeakFlash/FormSwap -> Settle -> Active -> Revert.
        let mut form = TransformationState::new();
        assert_eq!(form.phase(), TransformPhase::Idle);
        assert!(!form.is_animating());
        assert_eq!(form.visual_form(), None);

        assert_eq!(
            form.begin_toggle(TransformKind::SuperSaiyan, SUPER_SAIYAN_GATE_KI),
            Ok(TransformEvent::Transformed(TransformKind::SuperSaiyan))
        );
        assert!(form.is_animating());
        assert_eq!(form.visual_form(), None);

        for _ in 0..(TRANSFORM_CHARGE_FRAMES - 1) {
            assert_eq!(form.step_animation(), TransformAnimStep::InProgress);
            assert_eq!(form.visual_form(), None);
        }
        assert_eq!(
            form.step_animation(),
            TransformAnimStep::PeakFlashEntered(TransformKind::SuperSaiyan)
        );
        assert_eq!(form.visual_form(), Some(TransformKind::SuperSaiyan));

        for _ in 0..(TRANSFORM_PEAK_FLASH_FRAMES + TRANSFORM_SETTLE_FRAMES - 1) {
            assert_eq!(form.step_animation(), TransformAnimStep::InProgress);
        }
        assert_eq!(
            form.step_animation(),
            TransformAnimStep::Finished(TransformKind::SuperSaiyan)
        );
        assert_eq!(form.phase(), TransformPhase::Idle);
        assert!(!form.is_animating());
        assert_eq!(form.active_form(), Some(TransformKind::SuperSaiyan));

        // 3. Clean manual revert back to Base form.
        assert_eq!(
            form.begin_toggle(TransformKind::SuperSaiyan, 0),
            Ok(TransformEvent::Reverted(TransformKind::SuperSaiyan))
        );
        assert!(form.is_animating());
        for _ in 0..TRANSFORM_REVERT_SWAP_FRAME {
            assert_eq!(form.visual_form(), Some(TransformKind::SuperSaiyan));
            assert_eq!(form.step_animation(), TransformAnimStep::InProgress);
        }
        assert_eq!(form.visual_form(), None);
        for _ in TRANSFORM_REVERT_SWAP_FRAME..(TRANSFORM_REVERT_TOTAL_FRAMES - 1) {
            assert_eq!(form.step_animation(), TransformAnimStep::InProgress);
        }
        assert_eq!(
            form.step_animation(),
            TransformAnimStep::RevertFinished(TransformKind::SuperSaiyan)
        );
        assert_eq!(form.phase(), TransformPhase::Idle);
        assert!(!form.is_transformed());
    }

    #[test]
    fn olibu_boss_survives_clear_duplicate_cutscene_actors_and_replaces_npc() {
        // Regression test for BUG-0015: scripted bosses with `slot: Some(...)` must NEVER be
        // deleted by `clear_duplicate_cutscene_actors()` when an NPC shares the same profile.
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        if !crate::launcher_byor::assets_are_ready(&assets) {
            return;
        }
        let mut field = FieldScene::load_map(
            &assets,
            MapKey {
                group: 1,
                area_id: 15,
                selector: 1,
            },
        )
        .expect("area (1, 15, 1) loads");
        assert!(
            field.spawn_area_entry(1, None).expect("Olibu boss spawns"),
            "list-0 entry 1 (Olibu boss) must spawn"
        );
        field.clear_duplicate_cutscene_actors();
        let (_, enemies, _) = field.debug_object_counts();
        assert_eq!(
            enemies, 1,
            "Olibu boss must remain active and hittable after clear_duplicate_cutscene_actors"
        );
        assert!(
            field
                .objects
                .iter()
                .filter(|o| o.enemy.is_none() && o.profile == 206)
                .count()
                == 0,
            "Olibu non-enemy NPC copy must be replaced when Olibu boss spawns"
        );
    }

    #[test]
    fn z_artifact_pickup_triggers_overhead_celebration_and_renders() {
        // Regression test: Z-Fighter Exhibits (supply IDs 68..=82) and Dragon Balls (26..=32)
        // must trigger overhead `supply_pickup` celebration and draw visible non-zero pixels.
        let mut frame = vec![0u8; 64 * 64 * 4];
        let empty_art = super::CarvedRomArt::default();
        super::draw_ground_drop_in_viewport(
            &mut frame,
            64,
            64,
            &super::GroundDrop {
                x: 32,
                y: 32,
                kind: super::DropKind::ZArtifact(68),
                age: 0,
            },
            (0, 0),
            &empty_art,
        );
        assert!(
            frame.chunks_exact(4).any(|px| px[3] == 255 && px[0] > 180),
            "Z-Artifact crate must render visible golden/crimson pixels even without carved sprite"
        );
        let mut db_frame = vec![0u8; 64 * 64 * 4];
        super::draw_ground_drop_in_viewport(
            &mut db_frame,
            64,
            64,
            &super::GroundDrop {
                x: 32,
                y: 32,
                kind: super::DropKind::DragonBall(32),
                age: 0,
            },
            (0, 0),
            &empty_art,
        );
        assert!(
            db_frame.chunks_exact(4).any(|px| px[3] == 255 && px[0] > 200),
            "Dragon Ball #7 must render visible orange/gold pixels"
        );
    }
}
