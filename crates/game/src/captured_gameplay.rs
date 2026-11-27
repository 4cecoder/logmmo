use std::error::Error;
use std::fs;
use std::path::Path;

use bevy::prelude::{Assets, Handle, Image, Resource};

use crate::content::{AreaMap, ContentBundle};
use crate::field_camera::{FieldCamera, layer_scroll};
use crate::field_movement::update_field_movement;
use crate::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use crate::gba_render::{TextBackgroundRegisters, TextDisplayRegisters, compose_gba_frame};
use crate::input::{GameButton, GameInput};
use crate::player_movement::PlayerPosition;
use crate::resource::decode_resource;

const ACTOR_POINTER_OFFSET: usize = 0x1c34;
const ACTOR_POSITION_OFFSET: usize = 0x1a0;
const EWRAM_BASE: u32 = 0x0200_0000;
const EWRAM_SIZE: usize = 0x40000;
const OAM_BYTES: usize = 0x400;
const OBJ_VRAM_OFFSET: usize = 0x10000;
const ROM_BASE: u32 = 0x0800_0000;
const FRAME_TABLE_MAX_DIRECTIONS: usize = 4;
const FRAME_TABLE_ANIMATIONS: usize = 4;
const WALK_CYCLE_FRAME_IDS: [usize; 4] = [0, 2, 1, 2];
const WALK_CYCLE_STEP_TICKS: u8 = 6;
const PROFILE_IDLE_FRAME_TABLE_OFFSET: u32 = 0x54;
const PROFILE_WALK_FRAME_TABLE_OFFSET: u32 = 0x58;
const MAP_STATE_OFFSET: usize = 0x19a4;
const MAP_DESCRIPTOR_OFFSET: usize = 0x8c;
const MAP_COLLISION_BITMAP_OFFSET: usize = MAP_STATE_OFFSET + 0xa8;
const MAP_CAMERA_LIMITS_OFFSET: usize = MAP_STATE_OFFSET + 0x9c;
const DISPLAY_DELAY_FRAMES: usize = 2;
const SCREENBLOCK_BYTES: usize = 0x800;
const ACTOR_HITBOX_OFFSET: usize = 0x19c;
const ACTOR_WALK_STEP_OFFSET: usize = 0x238;
const FIELD_WALK_CONTROLLER_VTABLE: u32 = 0x0804_c3a8;
const COLLISION_BITMAP_BYTES: usize = 0x2000;
const IWRAM_BASE: u32 = 0x0300_0000;

#[derive(Clone)]
struct ActorFrame {
    bytes: Vec<u8>,
}

struct ActorFrameSet {
    directions: usize,
    frames: [Option<ActorFrame>; FRAME_TABLE_MAX_DIRECTIONS * FRAME_TABLE_ANIMATIONS],
}

struct StreamedMapLayer {
    component: usize,
    screenblock: usize,
    start_tile_x: usize,
    start_tile_y: usize,
    start_scroll_x: u16,
    start_scroll_y: u16,
}

struct StreamedMap {
    bundle: ContentBundle,
    map: AreaMap,
    layers: Vec<StreamedMapLayer>,
}

#[derive(Resource)]
pub struct CapturedGameplay {
    vram: Vec<u8>,
    palette: Vec<u8>,
    oam: Vec<u8>,
    registers: TextDisplayRegisters,
    image: Option<Handle<Image>>,
    /// Per-layer scroll offsets that do not move with the camera.
    layer_bases: [(i32, i32); 4],
    world_start: PlayerPosition,
    camera: FieldCamera,
    camera_start: (i32, i32),
    /// Player position and camera for the next two presented frames, oldest first. A
    /// captured frame shows scroll and OAM from two frames before its own logic ran.
    shown_states: [(PlayerPosition, FieldCamera); DISPLAY_DELAY_FRAMES],
    idle_actor_frames: Option<ActorFrameSet>,
    walk_actor_frames: Option<ActorFrameSet>,
    actor_animation: usize,
    actor_direction: u8,
    actor_graphics_offset: usize,
    actor_walking: bool,
    walk_cycle_index: usize,
    walk_cycle_ticks: u8,
    world_sprites: Vec<WorldSprite>,
    player_sprites: Vec<WorldSprite>,
    streamed_map: Option<StreamedMap>,
    collision_map: Vec<u8>,
    actor_hitbox: [u8; 2],
    actor_walk_step: i32,
    field_motion_active: bool,
    pub position: PlayerPosition,
}

impl CapturedGameplay {
    pub fn load(
        path: &Path,
        player_slot: usize,
        rom_path: Option<&Path>,
    ) -> Result<Self, Box<dyn Error>> {
        Self::load_with_content(path, player_slot, rom_path, None)
    }

    pub fn load_with_content(
        path: &Path,
        player_slot: usize,
        rom_path: Option<&Path>,
        content_bundle_path: Option<&Path>,
    ) -> Result<Self, Box<dyn Error>> {
        if player_slot >= 128 {
            return Err(format!("actor OAM slot {player_slot} must be below 128").into());
        }
        let capture_text = fs::read_to_string(path.join("capture.txt"))?;
        let display_control = parse_hex(&capture_text, "dispcnt")?;
        let bg_control = parse_array(&capture_text, "bgcnt")?;
        let hofs = parse_array(&capture_text, "bg_hofs")?;
        let vofs = parse_array(&capture_text, "bg_vofs")?;
        if bg_control.len() != 4 || hofs.len() != 4 || vofs.len() != 4 {
            return Err("capture must contain four BG controls and scroll registers".into());
        }
        let registers = TextDisplayRegisters {
            display_control: display_control as u16,
            backgrounds: std::array::from_fn(|index| TextBackgroundRegisters {
                control: bg_control[index] as u16,
                horizontal_offset: hofs[index] as u16,
                vertical_offset: vofs[index] as u16,
            }),
        };
        let vram = fs::read(path.join("vram.bin"))?;
        let palette = fs::read(path.join("palette.bin"))?;
        let oam = fs::read(path.join("oam.bin"))?;
        let ewram = fs::read(path.join("ewram.bin"))?;
        let iwram = fs::read(path.join("iwram.bin"))?;
        if oam.len() != OAM_BYTES {
            return Err(format!("OAM has {} bytes; expected {OAM_BYTES}", oam.len()).into());
        }
        let actor_pointer = read_u32(&iwram, ACTOR_POINTER_OFFSET)?;
        let actor_offset = actor_pointer
            .checked_sub(EWRAM_BASE)
            .filter(|offset| (*offset as usize) + ACTOR_WALK_STEP_OFFSET + 4 <= EWRAM_SIZE)
            .ok_or("captured active-actor pointer is outside EWRAM")?
            as usize;
        let collision_address = read_u32(&iwram, MAP_COLLISION_BITMAP_OFFSET)?;
        let collision_offset = collision_address
            .checked_sub(EWRAM_BASE)
            .filter(|offset| (*offset as usize) + COLLISION_BITMAP_BYTES <= ewram.len())
            .ok_or("captured map collision bitmap is outside EWRAM")?
            as usize;
        let collision_map =
            ewram[collision_offset..collision_offset + COLLISION_BITMAP_BYTES].to_vec();
        let world_start = PlayerPosition {
            x: read_i32(&ewram, actor_offset + ACTOR_POSITION_OFFSET)?,
            y: read_i32(&ewram, actor_offset + ACTOR_POSITION_OFFSET + 4)?,
            altitude: read_i32(&ewram, actor_offset + ACTOR_POSITION_OFFSET + 8)?,
            heading: read_i32(&ewram, actor_offset + ACTOR_POSITION_OFFSET + 12)?,
        };
        let streamed_map = content_bundle_path
            .map(|bundle_path| load_streamed_map(&vram, &registers, &iwram, bundle_path))
            .transpose()?;
        let oam_offset = player_slot * 8;
        let attr0 = read_u16(&oam, oam_offset)?;
        let attr1 = read_u16(&oam, oam_offset + 2)?;
        let attr2 = read_u16(&oam, oam_offset + 4)?;
        if attr0 & 0x0200 != 0 || (attr0 >> 8) & 3 == 2 {
            return Err(format!("OAM slot {player_slot} is disabled or a window object").into());
        }
        let actor_animation = (ewram[actor_offset + 0x10] as usize).min(FRAME_TABLE_ANIMATIONS - 1);
        let actor_direction = ewram[actor_offset + 0x11] & 3;
        let actor_hitbox = [
            ewram[actor_offset + ACTOR_HITBOX_OFFSET],
            ewram[actor_offset + ACTOR_HITBOX_OFFSET + 1],
        ];
        if actor_hitbox.contains(&0) {
            return Err("captured actor collision hitbox has a zero dimension".into());
        }
        let actor_walk_step = read_i32(&ewram, actor_offset + ACTOR_WALK_STEP_OFFSET)?;
        let controller_pointer = read_u32(&ewram, actor_offset + 0x14)?;
        let field_motion_active = runtime_object_vtable(controller_pointer, &ewram, &iwram)
            == Some(FIELD_WALK_CONTROLLER_VTABLE);
        let actor_graphics_offset = OBJ_VRAM_OFFSET + (attr2 as usize & 0x03ff) * 32;
        let (player_sprites, world_sprites) = find_world_sprites(&oam, player_slot);
        let camera = FieldCamera::from_map_state(
            read_i32(&iwram, MAP_STATE_OFFSET)?,
            read_i32(&iwram, MAP_STATE_OFFSET + 4)?,
            read_u32(&iwram, MAP_CAMERA_LIMITS_OFFSET)?,
        );
        let camera_start = camera.pixels();
        let layer_bases = std::array::from_fn(|index| {
            let background = registers.backgrounds[index];
            let (dx, dy) = layer_scroll(index, camera_start);
            (
                i32::from(background.horizontal_offset) - dx,
                i32::from(background.vertical_offset) - dy,
            )
        });
        let actor_frame_sets = rom_path
            .map(|rom_path| {
                let rom = fs::read(rom_path)?;
                let frame_table = read_u32(&ewram, actor_offset + 0x50)?;
                let profile = read_u32(&ewram, actor_offset + 0x58)?;
                let idle_frame_table = rom_u32(
                    &rom,
                    profile
                        .checked_add(PROFILE_IDLE_FRAME_TABLE_OFFSET)
                        .ok_or("actor profile idle frame-table address overflow")?,
                )
                .unwrap_or(frame_table);
                let walk_frame_table = rom_u32(
                    &rom,
                    profile
                        .checked_add(PROFILE_WALK_FRAME_TABLE_OFFSET)
                        .ok_or("actor profile walk frame-table address overflow")?,
                )
                .unwrap_or(frame_table);
                let idle_frames = load_actor_frames(
                    &rom,
                    idle_frame_table,
                    attr0,
                    attr1,
                    attr2,
                    display_control as u16,
                )?;
                let walk_frames = if walk_frame_table == idle_frame_table {
                    None
                } else {
                    Some(load_actor_frames(
                        &rom,
                        walk_frame_table,
                        attr0,
                        attr1,
                        attr2,
                        display_control as u16,
                    )?)
                };
                Ok::<_, Box<dyn Error>>((Some(idle_frames), walk_frames))
            })
            .transpose()?
            .unwrap_or((None, None));
        Ok(Self {
            vram,
            palette,
            oam,
            registers,
            layer_bases,
            image: None,
            world_start,
            camera,
            camera_start,
            shown_states: [(world_start, camera); DISPLAY_DELAY_FRAMES],
            idle_actor_frames: actor_frame_sets.0,
            walk_actor_frames: actor_frame_sets.1,
            actor_animation,
            actor_direction,
            actor_graphics_offset,
            actor_walking: false,
            walk_cycle_index: 0,
            walk_cycle_ticks: 0,
            world_sprites,
            player_sprites,
            streamed_map,
            collision_map,
            actor_hitbox,
            actor_walk_step,
            field_motion_active,
            position: world_start,
        })
    }

    pub fn set_image(&mut self, image: Handle<Image>) {
        self.image = Some(image);
    }

    pub fn image(&self) -> Option<&Handle<Image>> {
        self.image.as_ref()
    }

    pub fn tick(&mut self, input: &GameInput) -> Result<Vec<u8>, Box<dyn Error>> {
        let next_direction = movement_direction(input, self.actor_direction);
        let was_walking = self.actor_walking;
        let previous_direction = self.actor_direction;
        let movement_animation = update_field_movement(
            &mut self.field_motion_active,
            &mut self.position,
            self.actor_animation as u8,
            input,
            self.actor_walk_step,
            self.actor_hitbox,
            &self.collision_map,
        );
        self.actor_walking = next_direction.is_some();
        if let Some(direction) = next_direction {
            self.actor_direction = direction;
            if !was_walking || direction != previous_direction {
                self.walk_cycle_index = 0;
                self.walk_cycle_ticks = 0;
                self.actor_animation = WALK_CYCLE_FRAME_IDS[0];
            } else {
                self.walk_cycle_ticks += 1;
                if self.walk_cycle_ticks >= WALK_CYCLE_STEP_TICKS {
                    self.walk_cycle_ticks = 0;
                    self.walk_cycle_index =
                        (self.walk_cycle_index + 1) % WALK_CYCLE_FRAME_IDS.len();
                    self.actor_animation = WALK_CYCLE_FRAME_IDS[self.walk_cycle_index];
                }
            }
        } else if was_walking {
            self.walk_cycle_index = 0;
            self.walk_cycle_ticks = 0;
            self.actor_animation = 0;
        } else if movement_animation < FRAME_TABLE_ANIMATIONS as u8 {
            self.actor_animation = usize::from(movement_animation);
        }
        self.update_actor_frame();
        self.camera.follow(self.position.x, self.position.y);
        let (shown_position, shown_camera) = self.shown_states[0];
        self.shown_states.rotate_left(1);
        self.shown_states[DISPLAY_DELAY_FRAMES - 1] = (self.position, self.camera);
        let camera = shown_camera.pixels();
        let camera_dx = camera.0 - self.camera_start.0;
        let camera_dy = camera.1 - self.camera_start.1;
        let player_dx = (shown_position.x >> 8) - (self.world_start.x >> 8);
        let player_dy = (shown_position.y >> 8) - (self.world_start.y >> 8);
        for sprite in &self.world_sprites {
            sprite.place(&mut self.oam, -camera_dx, -camera_dy);
        }
        for sprite in &self.player_sprites {
            sprite.place(&mut self.oam, player_dx - camera_dx, player_dy - camera_dy);
        }
        self.registers.backgrounds = std::array::from_fn(|index| {
            let (dx, dy) = layer_scroll(index, camera);
            let (base_x, base_y) = self.layer_bases[index];
            TextBackgroundRegisters {
                horizontal_offset: (base_x + dx).rem_euclid(0x200) as u16,
                vertical_offset: (base_y + dy).rem_euclid(0x200) as u16,
                ..self.registers.backgrounds[index]
            }
        });
        if let Some(streamed_map) = &self.streamed_map {
            refresh_streamed_map(&mut self.vram, self.registers, streamed_map)?;
        }
        Ok(compose_gba_frame(
            &self.vram,
            &self.palette,
            &self.oam,
            self.registers,
        )?)
    }

    fn update_actor_frame(&mut self) {
        let animation = self.actor_animation;
        let idle_directions = self
            .idle_actor_frames
            .as_ref()
            .map_or(0, |frames| frames.directions);
        let frames = if self.actor_walking || usize::from(self.actor_direction) >= idle_directions {
            self.walk_actor_frames
                .as_ref()
                .or(self.idle_actor_frames.as_ref())
        } else {
            self.idle_actor_frames.as_ref()
        };
        if animation < FRAME_TABLE_ANIMATIONS
            && let Some(frames) = frames
        {
            if self.actor_direction as usize >= frames.directions {
                return;
            }
            let index = self.actor_direction as usize * FRAME_TABLE_ANIMATIONS + animation;
            if let Some(frame) = &frames.frames[index] {
                let end = self.actor_graphics_offset + frame.bytes.len();
                if let Some(destination) = self.vram.get_mut(self.actor_graphics_offset..end) {
                    destination.copy_from_slice(&frame.bytes);
                }
            }
        }
    }
}

fn movement_direction(input: &GameInput, current_direction: u8) -> Option<u8> {
    let vertical_direction = if input.held(GameButton::Up) {
        Some(1)
    } else if input.held(GameButton::Down) {
        Some(0)
    } else {
        None
    };
    let horizontal_direction = if input.held(GameButton::Left) {
        Some(3)
    } else if input.held(GameButton::Right) {
        Some(2)
    } else {
        None
    };
    let newly_pressed = [
        (GameButton::Up, 1, vertical_direction),
        (GameButton::Right, 2, horizontal_direction),
        (GameButton::Down, 0, vertical_direction),
        (GameButton::Left, 3, horizontal_direction),
    ]
    .into_iter()
    .find_map(|(button, direction, effective_direction)| {
        (input.just_pressed(button) && effective_direction == Some(direction)).then_some(direction)
    });
    newly_pressed
        .or_else(|| {
            [vertical_direction, horizontal_direction]
                .into_iter()
                .flatten()
                .find(|&direction| direction == current_direction)
        })
        .or(vertical_direction)
        .or(horizontal_direction)
}

fn load_streamed_map(
    vram: &[u8],
    registers: &TextDisplayRegisters,
    iwram: &[u8],
    bundle_path: &Path,
) -> Result<StreamedMap, Box<dyn Error>> {
    let descriptor_address = read_u32(iwram, MAP_STATE_OFFSET + MAP_DESCRIPTOR_OFFSET)?;
    let bundle = ContentBundle::load(bundle_path)?;
    let map = bundle
        .map_by_descriptor(descriptor_address)
        .cloned()
        .ok_or_else(|| {
            format!("content bundle has no map descriptor at {descriptor_address:#010x}")
        })?;
    let mut layers = Vec::with_capacity(4);
    for component in 0..4 {
        let [grid_width, grid_height] = bundle.resource_grid_dimensions(&map, component)?;
        let control = registers.backgrounds[component].control;
        let screenblock = usize::from((control >> 8) & 0x1f);
        let screen_offset = screenblock * SCREENBLOCK_BYTES;
        let target = vram
            .get(screen_offset..screen_offset + SCREENBLOCK_BYTES)
            .ok_or("captured BG screenblock is outside VRAM")?;
        let mut match_offset = None;
        'offsets: for y in 0..usize::from(grid_height) * 32 {
            for x in 0..usize::from(grid_width) * 32 {
                let window = bundle.compose_resource_grid_window(&map, component, x, y)?;
                if window == target {
                    match_offset = Some((x, y));
                    break 'offsets;
                }
            }
        }
        let (start_tile_x, start_tile_y) = match_offset.ok_or_else(|| {
            format!("captured BG{component} screenblock does not match any ROM map grid window")
        })?;
        let background = registers.backgrounds[component];
        layers.push(StreamedMapLayer {
            component,
            screenblock,
            start_tile_x,
            start_tile_y,
            start_scroll_x: background.horizontal_offset,
            start_scroll_y: background.vertical_offset,
        });
        eprintln!(
            "ROM map link: BG{component} screenblock {screenblock}, component {component}, exact grid window at ({start_tile_x}, {start_tile_y})"
        );
    }
    eprintln!(
        "ROM map linked: ({}, {}, {}) descriptor {descriptor_address:#010x}; grid windows stream with BG scroll",
        map.group, map.area_id, map.selector
    );
    Ok(StreamedMap {
        bundle,
        map,
        layers,
    })
}

fn refresh_streamed_map(
    vram: &mut [u8],
    registers: TextDisplayRegisters,
    streamed_map: &StreamedMap,
) -> Result<(), Box<dyn Error>> {
    for layer in &streamed_map.layers {
        let background = registers.backgrounds[layer.component];
        let [grid_width, grid_height] = streamed_map
            .bundle
            .resource_grid_dimensions(&streamed_map.map, layer.component)?;
        let max_tile_x = usize::from(grid_width) * 32 - 1;
        let max_tile_y = usize::from(grid_height) * 32 - 1;
        let tile_x = scroll_window_tile(
            layer.start_tile_x,
            scroll_register_delta(background.horizontal_offset, layer.start_scroll_x),
            max_tile_x,
        );
        let tile_y = scroll_window_tile(
            layer.start_tile_y,
            scroll_register_delta(background.vertical_offset, layer.start_scroll_y),
            max_tile_y,
        );
        let window = streamed_map.bundle.compose_resource_grid_window(
            &streamed_map.map,
            layer.component,
            tile_x,
            tile_y,
        )?;
        let screen_offset = layer.screenblock * SCREENBLOCK_BYTES;
        let destination = vram
            .get_mut(screen_offset..screen_offset + SCREENBLOCK_BYTES)
            .ok_or("streamed BG screenblock is outside VRAM")?;
        destination.copy_from_slice(&window);
    }
    Ok(())
}

fn scroll_register_delta(current: u16, start: u16) -> i32 {
    i32::from(current.wrapping_sub(start) as i16)
}

fn scroll_window_tile(start_tile: usize, scroll_delta: i32, max_tile: usize) -> usize {
    (start_tile as i32 + scroll_delta.div_euclid(8)).clamp(0, max_tile as i32) as usize
}

fn runtime_object_vtable(pointer: u32, ewram: &[u8], iwram: &[u8]) -> Option<u32> {
    let ewram_offset = pointer
        .checked_sub(EWRAM_BASE)
        .map(|offset| offset as usize);
    if let Some(offset) = ewram_offset.filter(|offset| *offset + 4 <= ewram.len()) {
        return read_u32(ewram, offset).ok();
    }
    let iwram_offset = pointer
        .checked_sub(IWRAM_BASE)
        .map(|offset| offset as usize);
    iwram_offset
        .filter(|offset| *offset + 4 <= iwram.len())
        .and_then(|offset| read_u32(iwram, offset).ok())
}

fn load_actor_frames(
    rom: &[u8],
    frame_table: u32,
    attr0: u16,
    attr1: u16,
    attr2: u16,
    display_control: u16,
) -> Result<ActorFrameSet, Box<dyn Error>> {
    if attr0 & 0x2000 == 0 || display_control & 0x40 == 0 {
        return Err("ROM actor frames currently require a 1D-mapped 8bpp OBJ".into());
    }
    let Some((object_width, object_height)) = object_dimensions(attr0, attr1) else {
        return Err("actor OAM object has an invalid shape".into());
    };
    let graphics_size = object_width * object_height;
    let directions = rom_u32(rom, frame_table)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| (1..=FRAME_TABLE_MAX_DIRECTIONS).contains(count))
        .ok_or("actor frame table has an invalid direction count")?;
    let mut frames = std::array::from_fn(|_| None);
    for direction in 0..directions {
        for animation in 0..FRAME_TABLE_ANIMATIONS {
            let entry_address =
                frame_table.checked_add((direction * 0x10 + animation * 4 + 4) as u32);
            let Some(descriptor_address) = entry_address.and_then(|address| rom_u32(rom, address))
            else {
                continue;
            };
            let Some(descriptor) = rom_slice(rom, descriptor_address, 20) else {
                continue;
            };
            let width = descriptor[6] as usize;
            let height = descriptor[7] as usize;
            if width != object_width || height != object_height {
                continue;
            }
            let Some(resource_address) = rom_u32(rom, descriptor_address + 16) else {
                continue;
            };
            let Some(resource_header) = rom_slice(rom, resource_address, 8) else {
                continue;
            };
            let resource_size = read_u32(resource_header, 4)? as usize;
            if resource_size != graphics_size {
                continue;
            }
            let Some(resource_offset) = resource_address
                .checked_sub(ROM_BASE)
                .map(|value| value as usize)
            else {
                continue;
            };
            let Some(resource) = rom.get(resource_offset..) else {
                continue;
            };
            let Ok(bytes) = decode_resource(resource) else {
                continue;
            };
            let tile_base = (attr2 as usize & 0x03ff) * 32;
            let vram_size = OBJ_VRAM_OFFSET + tile_base + bytes.len();
            if vram_size > 0x18000 {
                continue;
            }
            frames[direction * FRAME_TABLE_ANIMATIONS + animation] = Some(ActorFrame { bytes });
        }
    }
    Ok(ActorFrameSet { directions, frames })
}

fn object_dimensions(attr0: u16, attr1: u16) -> Option<(usize, usize)> {
    let shape = (attr0 >> 14) as usize;
    let size = ((attr1 >> 14) & 3) as usize;
    let dimensions = [
        [(8, 8), (16, 16), (32, 32), (64, 64)],
        [(16, 8), (32, 8), (32, 16), (64, 32)],
        [(8, 16), (8, 32), (16, 32), (32, 64)],
    ];
    dimensions.get(shape).map(|row| row[size])
}

/// A captured OAM entry that moves with the field: its slot, captured screen
/// position and size, and captured `attr0` (restored when it comes back on screen).
#[derive(Clone, Copy)]
struct WorldSprite {
    slot: usize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    attr0: u16,
}

impl WorldSprite {
    /// Moves the sprite by `(dx, dy)` from its captured position, hiding it
    /// while it is fully off screen as the game's OAM builder does.
    fn place(&self, oam: &mut [u8], dx: i32, dy: i32) {
        let x = self.x + dx;
        let y = self.y + dy;
        let visible = x > -self.width
            && x < FRAME_WIDTH as i32
            && y > -self.height
            && y < FRAME_HEIGHT as i32;
        let attr0 = if visible {
            self.attr0
        } else {
            self.attr0 | 0x0200
        };
        let offset = self.slot * 8;
        if let Some(bytes) = oam.get_mut(offset..offset + 2) {
            bytes.copy_from_slice(&attr0.to_le_bytes());
        }
        set_object_position(oam, self.slot, x, y);
    }
}

/// Splits the visible objects on the player's priority into the player's
/// overlapping sprite group and every other world sprite (NPCs, shadows).
fn find_world_sprites(oam: &[u8], player_slot: usize) -> (Vec<WorldSprite>, Vec<WorldSprite>) {
    let objects = (0..128)
        .filter_map(|slot| visible_object(oam, slot))
        .collect::<Vec<_>>();
    let Some(player) = objects
        .iter()
        .find(|object| object.0 == player_slot)
        .copied()
    else {
        return (Vec::new(), Vec::new());
    };
    let mut attached = vec![player_slot];
    loop {
        let before = attached.len();
        for object in &objects {
            if object.5 != player.5 || attached.contains(&object.0) {
                continue;
            }
            if objects
                .iter()
                .any(|candidate| attached.contains(&candidate.0) && overlaps(object, candidate))
            {
                attached.push(object.0);
            }
        }
        if attached.len() == before {
            break;
        }
    }
    let sprite = |object: &(usize, i32, i32, usize, usize, u16)| WorldSprite {
        slot: object.0,
        x: object.1,
        y: object.2,
        width: object.3 as i32,
        height: object.4 as i32,
        attr0: read_u16(oam, object.0 * 8).unwrap_or(0),
    };
    let (player_group, world): (Vec<_>, Vec<_>) = objects
        .iter()
        .filter(|object| object.5 == player.5)
        .partition(|object| attached.contains(&object.0));
    (
        player_group.into_iter().map(sprite).collect(),
        world.into_iter().map(sprite).collect(),
    )
}

fn visible_object(oam: &[u8], slot: usize) -> Option<(usize, i32, i32, usize, usize, u16)> {
    let offset = slot.checked_mul(8)?;
    let attr0 = read_u16(oam, offset).ok()?;
    let attr1 = read_u16(oam, offset + 2).ok()?;
    let attr2 = read_u16(oam, offset + 4).ok()?;
    if attr0 & 0x0200 != 0 || (attr0 >> 8) & 3 >= 2 {
        return None;
    }
    let (width, height) = object_dimensions(attr0, attr1)?;
    let mut x = (attr1 & 0x01ff) as i32;
    let mut y = (attr0 & 0xff) as i32;
    if x >= 512 - width as i32 {
        x -= 512;
    }
    if y >= 256 - height as i32 {
        y -= 256;
    }
    Some((slot, x, y, width, height, (attr2 >> 10) & 3))
}

fn overlaps(
    first: &(usize, i32, i32, usize, usize, u16),
    second: &(usize, i32, i32, usize, usize, u16),
) -> bool {
    let first_width = first.3 as i32;
    let second_width = second.3 as i32;
    let first_height = first.4 as i32;
    let second_height = second.4 as i32;
    first.1 < second.1 + second_width
        && second.1 < first.1 + first_width
        && first.2 < second.2 + second_height
        && second.2 < first.2 + first_height
}

fn set_object_position(oam: &mut [u8], slot: usize, x: i32, y: i32) {
    let offset = slot * 8;
    let attr0 = u16::from_le_bytes([oam[offset], oam[offset + 1]]);
    let attr1 = u16::from_le_bytes([oam[offset + 2], oam[offset + 3]]);
    let attr0 = (attr0 & !0xff) | y.rem_euclid(256) as u16;
    let attr1 = (attr1 & !0x01ff) | x.rem_euclid(512) as u16;
    oam[offset..offset + 2].copy_from_slice(&attr0.to_le_bytes());
    oam[offset + 2..offset + 4].copy_from_slice(&attr1.to_le_bytes());
}

fn rom_slice(rom: &[u8], address: u32, size: usize) -> Option<&[u8]> {
    let offset = address.checked_sub(ROM_BASE)? as usize;
    rom.get(offset..offset.checked_add(size)?)
}

fn rom_u32(rom: &[u8], address: u32) -> Option<u32> {
    let bytes = rom_slice(rom, address, 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn parse_hex(text: &str, key: &str) -> Result<u32, Box<dyn Error>> {
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .ok_or_else(|| format!("capture is missing {key}"))?;
    Ok(u32::from_str_radix(value.trim_start_matches("0x"), 16)?)
}

fn parse_array(text: &str, key: &str) -> Result<Vec<u32>, Box<dyn Error>> {
    let start = text
        .find(&format!("{key}=["))
        .ok_or_else(|| format!("capture is missing {key}"))?
        + key.len()
        + 2;
    let end = text[start..]
        .find(']')
        .map(|offset| start + offset)
        .ok_or_else(|| format!("capture has an unterminated {key} array"))?;
    text[start..end]
        .split(',')
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            let value = value.trim();
            if let Some(hex) = value.strip_prefix("0x") {
                Ok(u32::from_str_radix(hex, 16)?)
            } else {
                Ok(value.parse()?)
            }
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, Box<dyn Error>> {
    let pair = bytes
        .get(offset..offset + 2)
        .ok_or("capture memory read is out of bounds")?;
    Ok(u16::from_le_bytes([pair[0], pair[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, Box<dyn Error>> {
    let word = bytes
        .get(offset..offset + 4)
        .ok_or("capture memory read is out of bounds")?;
    Ok(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, Box<dyn Error>> {
    Ok(read_u32(bytes, offset)? as i32)
}

pub fn update_captured_image(
    input: &GameInput,
    scene: &mut CapturedGameplay,
    images: &mut Assets<Image>,
) {
    let Ok(frame) = scene.tick(input) else {
        return;
    };
    if let Some(mut image) = scene.image().and_then(|handle| images.get_mut(handle)) {
        image.data = Some(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ACTOR_HITBOX_OFFSET, ACTOR_WALK_STEP_OFFSET, COLLISION_BITMAP_BYTES, CapturedGameplay,
        MAP_CAMERA_LIMITS_OFFSET, MAP_COLLISION_BITMAP_OFFSET, MAP_STATE_OFFSET, ROM_BASE,
        parse_array, scroll_register_delta, scroll_window_tile,
    };
    use crate::input::{GameButton, GameInput};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_multiline_register_arrays_with_hex_and_decimal_values() {
        let values = parse_array("bgcnt=[\n 0x1c82,\n 3,\n]", "bgcnt").unwrap();
        assert_eq!(values, [0x1c82, 3]);
    }

    #[test]
    fn advances_grid_windows_at_signed_eight_pixel_scroll_boundaries() {
        assert_eq!(scroll_window_tile(3, 79, 127), 12);
        assert_eq!(scroll_window_tile(13, -6, 63), 12);
        assert_eq!(scroll_window_tile(3, -17, 127), 0);
        assert_eq!(scroll_window_tile(11, 2000, 127), 127);
        assert_eq!(scroll_register_delta(56, 72), -16);
        assert_eq!(scroll_register_delta(0x0008, 0xfff8), 16);
    }

    #[test]
    fn loads_capture_memory_and_renders_selected_actor_oam_slot() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("buus-capture-{unique}"));
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("capture.txt"),
            "dispcnt=0x1040\nbgcnt=[0,0,0,0]\nbg_hofs=[0,0,0,0]\nbg_vofs=[0,0,0,0]\n",
        )
        .unwrap();
        let mut vram = vec![0; 0x18000];
        vram[0x17300..0x17700].fill(1);
        vram[0x17b40..0x17c80].fill(3);
        fs::write(root.join("vram.bin"), vram).unwrap();
        let mut palette = vec![0; 0x400];
        palette[0x202..0x204].copy_from_slice(&0x03e0_u16.to_le_bytes());
        palette[0x204..0x206].copy_from_slice(&0x001f_u16.to_le_bytes());
        fs::write(root.join("palette.bin"), palette).unwrap();
        let mut oam = vec![0; 0x400];
        for slot in 0..128 {
            let offset = slot * 8;
            oam[offset..offset + 2].copy_from_slice(&0x0200_u16.to_le_bytes());
        }
        let offset = 11 * 8;
        oam[offset..offset + 2].copy_from_slice(&0x2038_u16.to_le_bytes());
        oam[offset + 2..offset + 4].copy_from_slice(&0x8068_u16.to_le_bytes());
        oam[offset + 4..offset + 6].copy_from_slice(&(0x0c00_u16 | 920).to_le_bytes());
        for (slot, attr0, attr1, tile) in [
            (8, 0xa04f_u16, 0x801e_u16, 954_u16),
            (9, 0x2068_u16, 0x0022_u16, 952_u16),
            (10, 0x6034_u16, 0x0070_u16, 988_u16),
            (12, 0x4050_u16, 0x0070_u16, 986_u16),
        ] {
            let offset = slot * 8;
            oam[offset..offset + 2].copy_from_slice(&attr0.to_le_bytes());
            oam[offset + 2..offset + 4].copy_from_slice(&attr1.to_le_bytes());
            oam[offset + 4..offset + 6].copy_from_slice(&(0x0c00_u16 | tile).to_le_bytes());
        }
        fs::write(root.join("oam.bin"), oam).unwrap();
        let mut ewram = vec![0; 0x40000];
        ewram[0x100 + 0x1a0..0x100 + 0x1a4].copy_from_slice(&0x9000_u32.to_le_bytes());
        ewram[0x100 + 0x1a4..0x100 + 0x1a8].copy_from_slice(&0x9800_u32.to_le_bytes());
        ewram[0x100 + ACTOR_HITBOX_OFFSET..0x100 + ACTOR_HITBOX_OFFSET + 2]
            .copy_from_slice(&[16, 8]);
        ewram[0x100 + ACTOR_WALK_STEP_OFFSET..0x100 + ACTOR_WALK_STEP_OFFSET + 4]
            .copy_from_slice(&352_i32.to_le_bytes());
        ewram[0x100 + 0x14..0x100 + 0x18].copy_from_slice(&0x0300_0400_u32.to_le_bytes());
        ewram[0x1000..0x1000 + COLLISION_BITMAP_BYTES].fill(0xff);
        ewram[0x110] = 2;
        ewram[0x111] = 1;
        ewram[0x150..0x154].copy_from_slice(&(ROM_BASE + 0x100).to_le_bytes());
        fs::write(root.join("ewram.bin"), ewram).unwrap();
        let mut iwram = vec![0; 0x8000];
        iwram[0x1c34..0x1c38].copy_from_slice(&0x0200_0100_u32.to_le_bytes());
        iwram[MAP_COLLISION_BITMAP_OFFSET..MAP_COLLISION_BITMAP_OFFSET + 4]
            .copy_from_slice(&0x0200_1000_u32.to_le_bytes());
        iwram[0x400..0x404].copy_from_slice(&0x0804_c790_u32.to_le_bytes());
        // Camera settled on the player at (144, 152) px: (144 - 112, 152 - 80), limits 752x256.
        iwram[MAP_STATE_OFFSET..MAP_STATE_OFFSET + 4]
            .copy_from_slice(&(32_i32 << 10).to_le_bytes());
        iwram[MAP_STATE_OFFSET + 4..MAP_STATE_OFFSET + 8]
            .copy_from_slice(&(72_i32 << 10).to_le_bytes());
        iwram[MAP_CAMERA_LIMITS_OFFSET..MAP_CAMERA_LIMITS_OFFSET + 4]
            .copy_from_slice(&0x0100_02f0_u32.to_le_bytes());
        fs::write(root.join("iwram.bin"), iwram).unwrap();
        let rom_path = root.join("actor.gba");
        let mut rom = vec![0; 0x1000];
        // Frame table header: direction count (4 for the walk table, per REVERSE_NOTES).
        rom[0x100..0x104].copy_from_slice(&4_u32.to_le_bytes());
        let idle_descriptor = ROM_BASE + 0x200;
        let moving_descriptor = ROM_BASE + 0x220;
        rom[0x100 + 16 + 2 * 4 + 4..0x100 + 16 + 2 * 4 + 8]
            .copy_from_slice(&idle_descriptor.to_le_bytes());
        rom[0x100 + 16 + 4 + 4..0x100 + 16 + 4 + 8]
            .copy_from_slice(&moving_descriptor.to_le_bytes());
        // Direction 1, animation 0 is the first walk pose: the walk cycle order
        // 0, 2, 1, 2 starts at animation 0 when movement begins. The real walk table
        // populates all four animations for direction 1 (see REVERSE_NOTES), so this
        // fixture gives animation 0 the same walk resource as animation 1 (color 2).
        rom[0x100 + 16 + 4..0x100 + 16 + 8].copy_from_slice(&moving_descriptor.to_le_bytes());
        for (descriptor_offset, resource_address) in
            [(0x200, ROM_BASE + 0x300), (0x220, ROM_BASE + 0x800)]
        {
            rom[descriptor_offset] = 1;
            rom[descriptor_offset + 6] = 32;
            rom[descriptor_offset + 7] = 32;
            rom[descriptor_offset + 16..descriptor_offset + 20]
                .copy_from_slice(&resource_address.to_le_bytes());
        }
        for (resource_offset, color) in [(0x300, 1), (0x800, 2)] {
            rom[resource_offset..resource_offset + 4].copy_from_slice(&0_u32.to_le_bytes());
            rom[resource_offset + 4..resource_offset + 8].copy_from_slice(&1024_u32.to_le_bytes());
            rom[resource_offset + 8..resource_offset + 1032].fill(color);
        }
        fs::write(&rom_path, rom).unwrap();

        let mut scene = CapturedGameplay::load(&root, 11, Some(&rom_path)).unwrap();
        let attachment_tiles = scene.vram[0x17b40..0x17c80].to_vec();
        let frame = scene.tick(&GameInput::default()).unwrap();
        let pixel = (56 * 240 + 104) * 4;
        assert_eq!(&frame[pixel..pixel + 4], &[0, 248, 0, 255]);
        assert_eq!(frame.len(), 240 * 160 * 4);

        let up = GameInput::from_current_bits(GameButton::Up.mask());
        scene.tick(&up).unwrap();
        assert_eq!(scene.position.y, 0x9800);
        let moved = scene.tick(&up).unwrap();
        assert_eq!(scene.position.y, 0x9800 - 352);
        let actor_pixel = (56 * 240 + 104) * 4;
        assert_eq!(&moved[actor_pixel..actor_pixel + 4], &[248, 0, 0, 255]);
        // A frame shows the state from two ticks earlier, so the first step is not on screen yet.
        assert_eq!(scene.oam[11 * 8], 56);
        assert_eq!(scene.registers.backgrounds[0].vertical_offset, 0);

        scene.tick(&up).unwrap();
        assert_eq!(scene.oam[11 * 8], 56);
        scene.tick(&up).unwrap();
        // Camera Y eased from 72 toward 70 px: 73_728 + ((-2048 * 9) >> 7) = 73_584 (71 px).
        assert_eq!(scene.registers.backgrounds[0].vertical_offset, 0x1ff);
        assert_eq!(scene.registers.backgrounds[1].vertical_offset, 0x1ff);
        assert_eq!(scene.registers.backgrounds[2].vertical_offset, 0);
        assert_eq!(scene.registers.backgrounds[3].vertical_offset, 0);
        // NPCs move opposite the camera; the player group moves 2 px up and 1 px back.
        assert_eq!(scene.oam[8 * 8], 80);
        assert_eq!(scene.oam[9 * 8], 105);
        assert_eq!(scene.oam[10 * 8], 51);
        assert_eq!(scene.oam[11 * 8], 55);
        assert_eq!(scene.oam[12 * 8], 79);
        assert_eq!(scene.vram[0x17b40..0x17c80], attachment_tiles);
        assert_ne!(moved, frame);

        fs::remove_dir_all(root).unwrap();
    }

    fn write_frame_table(rom: &mut [u8], table: usize, descriptors: usize, resource: usize) {
        rom[table..table + 4].copy_from_slice(&4_u32.to_le_bytes());
        for direction in 0..4 {
            for animation in 0..4 {
                let descriptor = descriptors + (direction * 4 + animation) * 0x20;
                let entry = table + direction * 0x10 + animation * 4 + 4;
                rom[entry..entry + 4]
                    .copy_from_slice(&(ROM_BASE + descriptor as u32).to_le_bytes());
                rom[descriptor + 6] = 32;
                rom[descriptor + 7] = 32;
                rom[descriptor + 16..descriptor + 20]
                    .copy_from_slice(&(ROM_BASE + resource as u32).to_le_bytes());
            }
        }
    }

    fn write_solid_resource(rom: &mut [u8], resource: usize, color: u8) {
        rom[resource + 4..resource + 8].copy_from_slice(&1024_u32.to_le_bytes());
        rom[resource + 8..resource + 1032].fill(color);
    }

    #[test]
    fn selects_idle_frame_table_when_stationary_and_walk_frame_table_when_walking() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("buus-frame-table-{unique}"));
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("capture.txt"),
            "dispcnt=0x1040\nbgcnt=[0,0,0,0]\nbg_hofs=[0,0,0,0]\nbg_vofs=[0,0,0,0]\n",
        )
        .unwrap();
        fs::write(root.join("vram.bin"), vec![0; 0x18000]).unwrap();
        fs::write(root.join("palette.bin"), vec![0; 0x400]).unwrap();
        let mut oam = vec![0; 0x400];
        for slot in 0..128 {
            let offset = slot * 8;
            oam[offset..offset + 2].copy_from_slice(&0x0200_u16.to_le_bytes());
        }
        let offset = 11 * 8;
        oam[offset..offset + 2].copy_from_slice(&0x2038_u16.to_le_bytes());
        oam[offset + 2..offset + 4].copy_from_slice(&0x8068_u16.to_le_bytes());
        oam[offset + 4..offset + 6].copy_from_slice(&(0x0c00_u16 | 920).to_le_bytes());
        fs::write(root.join("oam.bin"), oam).unwrap();
        let mut ewram = vec![0; 0x40000];
        ewram[0x100 + 0x1a0..0x100 + 0x1a4].copy_from_slice(&0x9000_u32.to_le_bytes());
        ewram[0x100 + 0x1a4..0x100 + 0x1a8].copy_from_slice(&0x9800_u32.to_le_bytes());
        ewram[0x100 + ACTOR_HITBOX_OFFSET..0x100 + ACTOR_HITBOX_OFFSET + 2]
            .copy_from_slice(&[16, 8]);
        ewram[0x100 + ACTOR_WALK_STEP_OFFSET..0x100 + ACTOR_WALK_STEP_OFFSET + 4]
            .copy_from_slice(&352_i32.to_le_bytes());
        ewram[0x100 + 0x14..0x100 + 0x18].copy_from_slice(&0x0300_0400_u32.to_le_bytes());
        ewram[0x100 + 0x58..0x100 + 0x5c].copy_from_slice(&(ROM_BASE + 0x900).to_le_bytes());
        ewram[0x1000..0x1000 + COLLISION_BITMAP_BYTES].fill(0xff);
        ewram[0x110] = 2;
        ewram[0x111] = 1;
        ewram[0x150..0x154].copy_from_slice(&(ROM_BASE + 0x100).to_le_bytes());
        fs::write(root.join("ewram.bin"), ewram).unwrap();
        let mut iwram = vec![0; 0x8000];
        iwram[0x1c34..0x1c38].copy_from_slice(&0x0200_0100_u32.to_le_bytes());
        iwram[MAP_COLLISION_BITMAP_OFFSET..MAP_COLLISION_BITMAP_OFFSET + 4]
            .copy_from_slice(&0x0200_1000_u32.to_le_bytes());
        iwram[0x400..0x404].copy_from_slice(&0x0804_c790_u32.to_le_bytes());
        fs::write(root.join("iwram.bin"), iwram).unwrap();

        // Profile at ROM+0x900: +0x54 points at the idle table (solid color 1),
        // +0x58 at the walk table (solid color 2). Both cover all directions and animations.
        let rom_path = root.join("actor.gba");
        let mut rom = vec![0; 0x2000];
        rom[0x900 + 0x54..0x900 + 0x58].copy_from_slice(&(ROM_BASE + 0x100).to_le_bytes());
        rom[0x900 + 0x58..0x900 + 0x5c].copy_from_slice(&(ROM_BASE + 0x200).to_le_bytes());
        write_frame_table(&mut rom, 0x100, 0x400, 0x1000);
        write_solid_resource(&mut rom, 0x1000, 1);
        write_frame_table(&mut rom, 0x200, 0x600, 0x1800);
        write_solid_resource(&mut rom, 0x1800, 2);
        fs::write(&rom_path, rom).unwrap();

        let mut scene = CapturedGameplay::load(&root, 11, Some(&rom_path)).unwrap();
        let actor_tile = 0x17300..0x17700;
        assert!(scene.vram[actor_tile.clone()].iter().all(|&byte| byte == 0));

        scene.tick(&GameInput::default()).unwrap();
        assert!(scene.vram[actor_tile.clone()].iter().all(|&byte| byte == 1));

        let up = GameInput::from_current_bits(GameButton::Up.mask());
        scene.tick(&up).unwrap();
        assert!(scene.vram[actor_tile.clone()].iter().all(|&byte| byte == 2));
        scene.tick(&up).unwrap();
        assert!(scene.vram[actor_tile.clone()].iter().all(|&byte| byte == 2));

        scene.tick(&GameInput::default()).unwrap();
        assert!(scene.vram[actor_tile].iter().all(|&byte| byte == 1));

        fs::remove_dir_all(root).unwrap();
    }
}
