//! The script actors of the field: the command lists the cutscene's scripts append run on the
//! field's own objects and on the players, every frame, including the frames after the script has
//! ended. The cutscene screen only feeds the story events (`cutscene_screen::advance`); this module
//! applies them to the field's registry and steps the lists (`docs/re/cutscene-actors.md`).

use std::collections::BTreeMap;

use buus_formats::cutscene_actors::{
    ApplyOutcome, CommandList, PLAYER_SLOTS, SlotBinding, WALK_ANIMATION, bind_slot,
    player_of_slot, profile_of_kind, slot_of_profile,
};
use buus_formats::object_registry::{
    ActorPose, Census, FIELD_MADE_PLACEMENT, Registered, any_busy, broadcast, census, find_object,
    slot_entry, slot_positions, step_lists,
};
use buus_formats::script_effects::ScriptEffect;
use buus_formats::story::StoryEvent;

use crate::field_objects::FieldObject;
use crate::field_screen::FieldScene;

/// Fractional bits of a position (24.8).
const POSITION_SHIFT: u32 = 8;

/// A player's body for the command lists. The player's position is the field's; the list, the
/// pose and the placement are the script's, and they follow the player while no list moves it.
#[derive(Debug)]
pub(crate) struct PlayerActor {
    index: usize,
    list: CommandList,
    position: (i32, i32),
    facing: u8,
    animation: u8,
    placed: bool,
}

impl PlayerActor {
    /// The body of the player at `index` in the field's players.
    pub(crate) fn new(index: usize) -> Self {
        Self {
            index,
            list: CommandList::default(),
            position: (0, 0),
            facing: 0,
            animation: 0,
            placed: false,
        }
    }
}

impl ActorPose for PlayerActor {
    fn position(&self) -> (i32, i32) {
        self.position
    }

    fn set_position(&mut self, position: (i32, i32)) {
        self.position = position;
    }

    fn facing(&self) -> u8 {
        self.facing
    }

    fn set_facing(&mut self, facing: u8) {
        self.facing = facing.min(3);
    }

    fn animation(&self) -> u8 {
        self.animation
    }

    fn set_animation(&mut self, animation: u8) {
        self.animation = animation;
    }

    fn placed(&self) -> bool {
        self.placed
    }

    fn set_placed(&mut self) {
        self.placed = true;
    }
}

impl Registered for PlayerActor {
    fn slot(&self) -> Option<i32> {
        None
    }

    fn placement(&self) -> i32 {
        FIELD_MADE_PLACEMENT
    }

    fn character(&self) -> Option<usize> {
        Some(self.index)
    }

    fn list(&self) -> &CommandList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut CommandList {
        &mut self.list
    }
}

/// The object a script makes for `slot`: a drawn actor for a slot that names a sprite profile, and
/// an undrawn one (its position and list still run) for the others.
pub(crate) fn script_actor_for(slot: i32) -> FieldObject {
    match bind_slot(slot) {
        SlotBinding::Profile(profile) => FieldObject::script_actor(profile, slot, true),
        SlotBinding::Leader | SlotBinding::Party(_) | SlotBinding::Fixed | SlotBinding::Pool(_) => {
            FieldObject::script_actor(0, slot, false)
        }
    }
}

/// A walking NPC's footprint follows its walk (`docs/re/story-harness.md`, the door guard). The returned
/// old cells are set (walkable) when the object leaves them. The new cells are not cleared: the original's
/// bitmap stays walkable at the walk's end (**observed**, frame 16201 of the route), so the walk's
/// destination is not blocked. The footprint is the object's new 16 by 8 box.
fn follow_footprint(object: &mut FieldObject) -> Option<[i32; 4]> {
    let old = object.footprint?;
    let new = object.footprint_rect();
    if new == old {
        return None;
    }
    object.footprint = Some(new);
    Some(old)
}

/// The positions of the players by the slots that name them (24.8), for the link targets.
fn player_targets(players: &[PlayerActor]) -> BTreeMap<i32, (i32, i32)> {
    PLAYER_SLOTS
        .into_iter()
        .filter_map(|slot| {
            let player = players.get(player_of_slot(slot)?)?;
            player.placed.then_some((slot, player.position))
        })
        .collect()
}

impl FieldScene {
    /// Applies one story event that is a command or an object spawn. Other events are the
    /// cutscene's (warps, text, fades, sound) and come back as `Ignored`.
    pub(crate) fn apply_script_event(&mut self, event: &StoryEvent) -> ApplyOutcome {
        self.sync_players();
        match event {
            StoryEvent::ActorCommand {
                accessor: accessor @ (90 | 91),
                slot,
                values,
            } => {
                let outcome = self.command_list(*slot).append(*accessor, values);
                if let (ApplyOutcome::Used, [value]) = (outcome, values.as_slice())
                    && let Some(effect) = ScriptEffect::spawn(*slot, *value)
                {
                    self.script_effects.push(effect);
                }
                outcome
            }
            // Accessor 79 (`FUN_08001440`) appends a spawn node whose value is a list-0 index of the area; the
            // node spawns that entry at once (`FUN_08018432`, confirmed in the emulator at frame 36789).
            // When `slot` already has a placed cutscene NPC (e.g. Pikkon standing in the tournament ring),
            // spawn the boss at that actor's live coordinates so it does not appear outside the ring.
            StoryEvent::SlotObject {
                accessor: 79,
                slot,
                values,
            } => {
                let live_slot_pos = self
                    .objects
                    .iter()
                    .find(|o| o.slot == Some(*slot) && o.placed)
                    .map(FieldObject::pixels);
                let outcome = self.command_list(*slot).append(79, values);
                match values.as_slice() {
                    [index] => match usize::try_from(*index) {
                        Ok(index) => match self.spawn_area_entry(index, live_slot_pos) {
                            Ok(true) => {
                                self.slot_spawns.insert(*slot, index);
                                ApplyOutcome::Used
                            }
                            Ok(false) => outcome,
                            Err(_) => ApplyOutcome::Malformed,
                        },
                        Err(_) => ApplyOutcome::Malformed,
                    },
                    _ => outcome,
                }
            }
            // Accessor 54 (`0x36`, `ObjectMethod`): spawns list-0 entry `value` (e.g. West/South/East/Grand
            // Kais in PKG 70 on `(1, 10)` and Other World Tournament fighters in PKG 101 on `(1, 20)`).
            StoryEvent::ObjectMethod { value } => match usize::try_from(*value) {
                Ok(index) => match self.spawn_area_entry(index, None) {
                    Ok(true) => ApplyOutcome::Used,
                    Ok(false) => ApplyOutcome::Ignored,
                    Err(_) => ApplyOutcome::Malformed,
                },
                Err(_) => ApplyOutcome::Ignored,
            },
            // Accessor 60 (`0x3c`) on player slot 0 drives scripted form transitions across the
            // ROM (after `0x1d` signed-varint decode `byte >> 1`): `23` (`0x2e`) = Super Saiyan
            // (PKG 125 Satan City Bank Robbery), `18` (`0x24`) = Great Saiyaman (PKG 131),
            // `24` (`0x30`) = Revert to Base (PKG 128).
            StoryEvent::ActorCommand {
                accessor: 60,
                slot,
                values,
            } if player_of_slot(*slot) == Some(0) => {
                match values.as_slice() {
                    [23] => {
                        self.trigger_scripted_transform(Some(
                            buus_formats::techniques::TransformKind::SuperSaiyan,
                        ));
                    }
                    [18] => {
                        self.trigger_scripted_transform(Some(
                            buus_formats::techniques::TransformKind::GreatSaiyaman,
                        ));
                    }
                    [24] => {
                        self.trigger_scripted_transform(None);
                    }
                    _ => {}
                }
                self.command_list(*slot).append(60, values)
            }
            StoryEvent::ActorCommand {
                accessor,
                slot,
                values,
            }
            | StoryEvent::SlotObject {
                accessor,
                slot,
                values,
            } => self.command_list(*slot).append(*accessor, values),
            StoryEvent::ObjectCommand {
                accessor,
                object,
                values,
            } => {
                let layer_toggled = matches!(*accessor, 99 | 100)
                    && self.set_map_layer_visible(*object, *accessor == 100);
                match find_object(&self.objects, *object) {
                    Some(index) => self.objects[index].list.append_object(*accessor, values),
                    None if layer_toggled => ApplyOutcome::Used,
                    None => ApplyOutcome::Ignored,
                }
            }
            StoryEvent::SpawnActor { slot } => {
                self.command_list(*slot);
                ApplyOutcome::Used
            }
            StoryEvent::SpawnAt { kind, x, y } => {
                if let Some(profile) = profile_of_kind(*kind) {
                    self.objects.retain(|existing| {
                        !(existing.script_spawned
                            && existing.slot.is_none()
                            && existing.enemy.is_none()
                            && existing.profile == profile)
                    });
                    self.objects
                        .push(FieldObject::script_object(profile, (*x, *y)));
                }
                ApplyOutcome::Used
            }
            StoryEvent::SpawnObject { x, y, kind } => {
                // A mover starts from the leader, as the walk of its speed does (`docs/re/cutscene-actors.md`).
                let (from_x, from_y) = self.player_pixels();
                let mut mover = FieldObject::script_mover((from_x, from_y));
                mover.list.push_walk(*x, *y, *kind);
                self.objects.push(mover);
                ApplyOutcome::Used
            }
            StoryEvent::Broadcast { message } => {
                broadcast(&mut self.objects, *message);
                if *message == 0x13 {
                    self.slide_out_opponent_bar();
                }
                ApplyOutcome::Used
            }
            StoryEvent::OpponentBar { slot } => {
                if self.show_opponent_bar(*slot) {
                    ApplyOutcome::Used
                } else {
                    ApplyOutcome::Ignored
                }
            }
            StoryEvent::LayerRect { shown, values } => match values.as_slice() {
                &[x0, y0, x1, y1] => {
                    self.write_walkable_rect([x0, y0, x1, y1], *shown);
                    ApplyOutcome::Used
                }
                _ => ApplyOutcome::Malformed,
            },
            StoryEvent::ShowBgLayer { layer } => {
                if (0..4).contains(layer) {
                    self.bg_visible_mask |= 1u8 << *layer;
                }
                ApplyOutcome::Used
            }
            StoryEvent::HideBgLayer { layer } => {
                if (0..4).contains(layer) {
                    self.bg_visible_mask &= !(1u8 << *layer);
                }
                ApplyOutcome::Used
            }
            StoryEvent::ActivateZone { index } => {
                if let Ok(zone_idx) = usize::try_from(*index) {
                    self.activated_zones.insert(zone_idx);
                    ApplyOutcome::Used
                } else {
                    ApplyOutcome::Ignored
                }
            }
            StoryEvent::RefreshArea => {
                self.on_accessor_139_refresh();
                ApplyOutcome::Used
            }
            StoryEvent::CameraPanToActor { slot, count } => {
                let target_pos = if let Some(player) =
                    player_of_slot(*slot).and_then(|index| self.players.get(index))
                {
                    let (px, py) = player.position();
                    Some((px >> POSITION_SHIFT, py >> POSITION_SHIFT))
                } else {
                    self.objects
                        .iter()
                        .find(|o| o.slot == Some(*slot) && o.placed)
                        .map(FieldObject::pixels)
                };
                if let Some(pos) = target_pos {
                    self.start_camera_pan(pos, *count);
                    ApplyOutcome::Used
                } else {
                    ApplyOutcome::Ignored
                }
            }
            StoryEvent::ActorState {
                accessor: 69,
                slot: Some(slot),
                values,
            } => {
                // Accessor 69 (`0x45`, `cmd_make_0x40_obj`): on World Map landings (e.g. Hercule
                // City `0x080731F4` `[0, 32, 160, 25]`, West City `0x08073170` `[0, 416, 360, 25]`),
                // glides the player smoothly from their sky drop-in staging point down onto the
                // blue World Map Circle pad (`BUG-0042`).
                if player_of_slot(*slot).is_some() && values.len() == 3 {
                    // `values[2]` is duration in frames (e.g. `25` for a 96px descent), whereas
                    // `Command::walk_unposed` takes speed in % of 1 px/frame (`400` = 4 px/frame).
                    let glide_speed = 400;
                    self.command_list(*slot)
                        .append(73, &[values[0], values[1], glide_speed])
                } else if let Some(obj) = self.objects.iter_mut().find(|o| o.slot == Some(*slot)) {
                    if let Some(&first) = values.first() {
                        if first == 0 {
                            obj.visible = false;
                        } else if first > 0 {
                            obj.visible = true;
                        }
                    }
                    ApplyOutcome::Used
                } else {
                    ApplyOutcome::Ignored
                }
            }
            StoryEvent::ActorState { .. } | StoryEvent::ArenaTrigger { .. } => ApplyOutcome::Used,
            _ => ApplyOutcome::Ignored,
        }
    }

    /// The command list of `slot`: the player's for the player slots (`player_of_slot`), else an
    /// existing actor matching `slot`, else an existing live placed map NPC matching
    /// `SlotBinding::Profile(profile)` (`FUN_08011C70` reverse-order profile lookup on GBA), else
    /// a newly created script actor for `slot`.
    fn command_list(&mut self, slot: i32) -> &mut CommandList {
        if let Some(player) = player_of_slot(slot).and_then(|index| self.players.get_mut(index)) {
            return &mut player.list;
        }
        if buus_formats::object_registry::find_slot(&self.objects, slot).is_none()
            && let SlotBinding::Profile(profile) = bind_slot(slot)
            && let Some(index) = self.objects.iter().rposition(|o| {
                o.placed
                    && o.visible
                    && !o.defeated
                    && o.slot.is_none()
                    && o.profile == profile
                    && o.is_present(&self.state, &self.gates)
            })
        {
            self.objects[index].slot = Some(slot);
            // GBA `activation_raw` is a map-load spawn gate; once a live map NPC is bound into
            // a cutscene (e.g. Satan City bank robbery civilians 204/180/294 in PKG 125 & 128),
            // setting its completion flag (flag 18) mid-cutscene must not vanish it on-screen.
            self.objects[index].gate = None;
            return &mut self.objects[index].list;
        }
        &mut slot_entry(&mut self.objects, slot, script_actor_for).list
    }

    /// The players' bodies follow the player while no list moves them (the start of each frame,
    /// and before a script's command is appended, so a walk starts from the player).
    fn sync_players(&mut self) {
        let (player_x, player_y) = self.player_pixels();
        let pixels = (player_x << POSITION_SHIFT, player_y << POSITION_SHIFT);
        for player in &mut self.players {
            if !player.list.is_busy() {
                player.set_position(pixels);
                player.set_placed();
            }
        }
    }

    /// Runs one frame of every command list: the players' bodies first follow the player, then
    /// the objects' and the players' lists step, then a player a list moved is posed. The field
    /// calls it every frame, so the lists keep running after the script has ended.
    pub(crate) fn step_script_lists(&mut self) {
        self.anim_tick = self.anim_tick.wrapping_add(1);
        self.tick_cutscene_transient_fx();
        self.sync_players();
        let (player_x, player_y) = self.player_pixels();
        let mut targets = slot_positions(&self.objects);
        targets.extend(player_targets(&self.players));
        let starts: Vec<(i32, i32)> = self.objects.iter().map(ActorPose::position).collect();
        step_lists(&mut self.objects, &targets);
        let mut moved_footprints = Vec::new();
        for (index, (object, start)) in self.objects.iter_mut().zip(starts).enumerate() {
            if object.list.is_busy() {
                object.moving = object.position() != start;
            } else if object.slot.is_some() || object.script_spawned {
                object.moving = false;
            }
            if object.position() != start && object.footprint.is_some() {
                moved_footprints.push(index);
            }
        }
        for index in moved_footprints {
            if let Some(left) = follow_footprint(&mut self.objects[index]) {
                self.write_walkable_rect(left, true);
            }
        }
        // Remove non-enemy cutscene actors despawned by accessor 77 / 99 and free their footprints.
        let mut freed_footprints = Vec::new();
        self.objects.retain(|object| {
            if object.defeated && object.enemy.is_none() {
                if let Some(fp) = object.footprint {
                    freed_footprints.push(fp);
                }
                false
            } else {
                true
            }
        });
        for fp in freed_footprints {
            self.write_walkable_rect(fp, true);
        }
        step_lists(&mut self.players, &targets);
        self.script_effects.retain_mut(ScriptEffect::step);
        let posed = self.players.first().map(|player| {
            (
                player.position(),
                player.facing(),
                player.list.is_busy(),
                player.animation(),
            )
        });
        if let Some(((x, y), facing, busy, animation)) = posed {
            let moved = (x >> POSITION_SHIFT, y >> POSITION_SHIFT);
            if busy || moved != (player_x, player_y) {
                self.pose_player(moved, facing, busy && animation == WALK_ANIMATION);
            }
        }
    }

    /// The live script sprite effects with the point each is drawn at (world pixels: its slot's
    /// placed object or player). An effect whose slot has no placed body is not drawn.
    pub(crate) fn script_effect_points(&self) -> Vec<(ScriptEffect, (i32, i32))> {
        let positions = self.script_positions();
        self.script_effects
            .iter()
            .filter_map(|effect| Some((*effect, *positions.get(&effect.slot())?)))
            .collect()
    }

    /// Whether a script must keep waiting on the command lists (accessor 58 and the other waits).
    pub(crate) fn script_busy(&self) -> bool {
        any_busy(&self.objects) || self.players.iter().any(|player| player.list.is_busy())
    }

    /// The placed script-visible positions by slot, in whole pixels (accessors 161 and 162 read
    /// them).
    pub(crate) fn script_positions(&self) -> BTreeMap<i32, (i32, i32)> {
        // A placed object is the actor of its slot, and an object without a slot is found by its sprite
        // profile (`FUN_08011C70` matches the profile key, and the list is searched from the last object,
        // so the later object of the list wins).
        let by_profile: Vec<(i32, (i32, i32))> = self
            .objects
            .iter()
            .filter(|object| object.placed && object.slot.is_none())
            .filter_map(|object| Some((slot_of_profile(object.profile)?, object.position())))
            .collect();
        let objects = self
            .objects
            .iter()
            .filter(|object| object.placed)
            .filter_map(|object| Some((object.slot?, object.position())));
        // The leader (slot 0) is always on the field at the player's position, placed by a script or not
        // (accessor 49 and the other position reads name it).
        let players = PLAYER_SLOTS.into_iter().filter_map(|slot| {
            let player = self.players.get(player_of_slot(slot)?)?;
            if player.placed {
                Some((slot, player.position))
            } else if slot == 0 {
                let (x, y) = self.player_pixels();
                Some((0, (x << POSITION_SHIFT, y << POSITION_SHIFT)))
            } else {
                None
            }
        });
        by_profile
            .into_iter()
            .chain(objects)
            .chain(players)
            .map(|(slot, (x, y))| (slot, (x >> POSITION_SHIFT, y >> POSITION_SHIFT)))
            .collect()
    }

    /// The field's objects and players as accessor 55 counts them.
    pub(crate) fn object_census(&self) -> Vec<Census> {
        let mut all = census(&self.objects);
        all.extend(census(&self.players));
        all
    }

    /// The whole-pixel position of the object with id `id` (`FieldObject::object_id`), for the tests.
    #[cfg(test)]
    pub(crate) fn object_position(&self, id: i32) -> Option<(i32, i32)> {
        let index = find_object(&self.objects, id)?;
        Some(self.objects[index].pixels())
    }

    /// The whole-pixel position of the actor bound to `slot`, placed or not, for the tests.
    #[cfg(test)]
    pub(crate) fn script_actor_position(&self, slot: i32) -> Option<(i32, i32)> {
        let (x, y) = slot_positions(&self.objects)
            .get(&slot)
            .copied()
            .or_else(|| player_targets(&self.players).get(&slot).copied())?;
        Some((x >> POSITION_SHIFT, y >> POSITION_SHIFT))
    }

    /// The profiles of the drawn script actors, for the tests: the visible placed objects with a
    /// slot.
    #[cfg(test)]
    pub(crate) fn drawn_script_profiles(&self) -> Vec<usize> {
        self.objects
            .iter()
            .filter(|object| object.slot.is_some() && object.visible && object.placed)
            .map(|object| object.profile)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buus_formats::collision_bitmap::rect_is_fully_set;
    use buus_formats::field_view::MapKey;
    use buus_formats::object_registry::count_matching;
    use buus_formats::story::StoryEvent;
    use std::path::Path;

    fn field() -> FieldScene {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        FieldScene::load(&assets).expect("the field loads")
    }

    /// Area (21, 8, 1), which places several objects (`field_screen`'s volley tests use it).
    fn area_with_objects() -> FieldScene {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let key = MapKey {
            group: 21,
            area_id: 8,
            selector: 1,
        };
        FieldScene::load_map(&assets, key).expect("map (21, 8, 1) loads")
    }

    fn command(accessor: u8, slot: i32, values: &[i32]) -> StoryEvent {
        StoryEvent::ActorCommand {
            accessor,
            slot,
            values: values.to_vec(),
        }
    }

    /// Accessor 55's code 7 counts the placement it names: `-(v + 1)` for the value `v`.
    #[test]
    fn accessor_55_counts_the_objects_with_the_placement_it_names() {
        let field = area_with_objects();
        let census = field.object_census();
        let placements: Vec<i32> = census
            .iter()
            .map(|object| object.placement)
            .filter(|placement| *placement >= 0)
            .collect();
        assert!(!placements.is_empty(), "the area has placed objects");
        let first = placements[0];
        let value = -(first + 1);
        assert_eq!(
            count_matching(&census, value),
            placements.iter().filter(|p| **p == first).count(),
            "the placement {first} is counted by value {value}"
        );
        assert_eq!(count_matching(&census, -1_000_000), 0);
    }

    /// The placement ids are the spawn entries' list indices: each placed object has its own.
    #[test]
    fn placed_objects_carry_distinct_spawn_indices() {
        let field = area_with_objects();
        let mut placements: Vec<i32> = field
            .objects
            .iter()
            .filter(|object| !object.script_spawned && object.placement >= 0)
            .map(|object| object.placement)
            .collect();
        let count = placements.len();
        placements.sort_unstable();
        placements.dedup();
        assert!(count > 0);
        assert_eq!(placements.len(), count, "no two objects share an index");
    }

    /// The office, map (1, 3, 1): its map layer objects 0 to 2 are the objects package 48 moves.
    fn office() -> FieldScene {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let key = MapKey {
            group: 1,
            area_id: 3,
            selector: 1,
        };
        FieldScene::load_map(&assets, key).expect("map (1, 3, 1) loads")
    }

    /// Accessors 98 to 105 queue on the object whose id they name (`+0x14`), and an id that names
    /// none queues nothing. The office's layers 0 to 2 are the ids (`office`).
    #[test]
    fn object_commands_queue_on_the_object_with_their_id() {
        let mut field = office();
        assert_eq!(field.object_position(0), Some((280, 264)));
        assert_eq!(field.object_position(1), Some((182, 264)));
        assert_eq!(field.object_position(2), Some((224, 312)));
        assert_eq!(
            field.apply_script_event(&StoryEvent::ObjectCommand {
                accessor: 102,
                object: 0,
                values: vec![280, 248, 166],
            }),
            ApplyOutcome::Used
        );
        assert_eq!(
            field.apply_script_event(&StoryEvent::ObjectCommand {
                accessor: 99,
                object: 77,
                values: Vec::new(),
            }),
            ApplyOutcome::Ignored
        );
        assert!(field.script_busy(), "the walk keeps the layer's list busy");
    }

    /// Package 48 (zone 0 of (1, 3, 1), `docs/re/story-harness.md`): each layer walks to its target,
    /// waits 7 frames, and walks back to its start. The three walks and the waits run on the
    /// layers' own lists, and the layers end at their starts.
    #[test]
    fn package_48_moves_the_three_office_layers_out_and_back() {
        let mut field = office();
        let layers = [
            (0, (280, 248), (280, 264)),
            (1, (182, 248), (182, 264)),
            (2, (224, 296), (224, 312)),
        ];
        for (id, target, home) in layers {
            for event in [
                StoryEvent::ObjectCommand {
                    accessor: 102,
                    object: id,
                    values: vec![target.0, target.1, 166],
                },
                StoryEvent::ObjectCommand {
                    accessor: 104,
                    object: id,
                    values: vec![7],
                },
                StoryEvent::ObjectCommand {
                    accessor: 102,
                    object: id,
                    values: vec![home.0, home.1, 133],
                },
            ] {
                assert_eq!(field.apply_script_event(&event), ApplyOutcome::Used);
            }
        }
        let mut reached = [false; 3];
        let mut frames = 0;
        while field.script_busy() && frames < 200 {
            field.step_script_lists();
            frames += 1;
            for (reached, (id, target, _)) in reached.iter_mut().zip(layers) {
                if field.object_position(id) == Some(target) {
                    *reached = true;
                }
            }
        }
        assert!(!field.script_busy(), "the lists finish");
        assert!(
            reached.iter().all(|reached| *reached),
            "each layer reaches its target"
        );
        for (id, _, home) in layers {
            assert_eq!(
                field.object_position(id),
                Some(home),
                "layer {id} is back home"
            );
        }
    }

    /// Broadcast 0x13 reaches no object: the decoded classes have no receiver for it.
    #[test]
    fn broadcast_reaches_no_decoded_object() {
        let mut field = field();
        let before = field.object_census();
        assert_eq!(
            field.apply_script_event(&StoryEvent::Broadcast { message: 0x13 }),
            ApplyOutcome::Used
        );
        assert_eq!(field.object_census(), before);
        assert!(!FieldObject::script_actor(0, 3, true).receive(0x13));
    }

    /// The lists run on the field's frames alone, so a walk finishes after the script has ended.
    #[test]
    fn a_walk_finishes_on_the_field_frames_without_a_script() {
        let mut field = field();
        let start = field.player_pixels();
        let target = (start.0 + 24, start.1);
        field.apply_script_event(&command(68, 41, &[target.0, target.1, 100]));
        let mut frames = 0;
        while field.script_busy() && frames < 500 {
            field.step_script_lists();
            frames += 1;
        }
        assert!(frames > 1, "the walk takes frames");
        assert_eq!(field.script_actor_position(41), Some(target));
    }

    /// A mover (accessor 107) walks from the leader to its target and is not drawn.
    #[test]
    fn a_mover_walks_from_the_leader_and_is_not_drawn() {
        let mut field = field();
        let start = field.player_pixels();
        let target = (start.0 + 20, start.1 + 10);
        assert_eq!(
            field.apply_script_event(&StoryEvent::SpawnObject {
                x: target.0,
                y: target.1,
                kind: 100,
            }),
            ApplyOutcome::Used
        );
        while field.script_busy() {
            field.step_script_lists();
        }
        let mover = field
            .objects
            .iter()
            .find(|object| !object.visible && object.script_spawned)
            .expect("the mover exists");
        assert_eq!(mover.pixels(), target);
    }

    /// Accessor 90 starts the effect of its value on the slot's body: it follows the body, and it ends
    /// after the value's tiles, eight frames each (three tiles for value 2: 24 frames). Accessor 91
    /// starts the same effect (its builder is `FUN_080162E6`, which passes no command).
    #[test]
    fn accessor_90_starts_an_effect_that_follows_its_body_and_ends() {
        let mut field = field();
        assert_eq!(
            field.apply_script_event(&command(93, 2, &[40, 50])),
            ApplyOutcome::Used
        );
        assert_eq!(
            field.apply_script_event(&command(90, 2, &[2])),
            ApplyOutcome::Used
        );
        assert_eq!(field.script_effects.len(), 1);
        field.step_script_lists();
        let points = field.script_effect_points();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].1, (40, 50));
        let mut frames = 1;
        while !field.script_effects.is_empty() && frames < 100 {
            field.step_script_lists();
            frames += 1;
        }
        assert!(field.script_effects.is_empty());
        assert_eq!(frames, 24);
    }

    /// Accessor 91 starts the same effect as 90 for its value.
    #[test]
    fn accessor_91_starts_the_same_effect() {
        let mut field = field();
        assert_eq!(
            field.apply_script_event(&command(93, 2, &[40, 50])),
            ApplyOutcome::Used
        );
        assert_eq!(
            field.apply_script_event(&command(91, 2, &[1])),
            ApplyOutcome::Used
        );
        field.step_script_lists();
        assert_eq!(field.script_effects.len(), 1);
        assert_eq!(field.script_effects[0].value(), 1);
        assert_eq!(field.script_effect_points()[0].1, (40, 50));
    }

    /// An effect with a value that has no entry is not started, and the command is malformed for a
    /// missing value.
    #[test]
    fn accessor_90_with_no_entry_starts_nothing() {
        let mut field = field();
        assert_eq!(
            field.apply_script_event(&command(90, 2, &[5])),
            ApplyOutcome::Used
        );
        assert!(field.script_effects.is_empty());
        assert_eq!(
            field.apply_script_event(&command(90, 2, &[])),
            ApplyOutcome::Malformed
        );
    }

    /// Accessors 43 and 44 set or clear the walkable cells of their rectangle, so a script opens or
    /// closes a passage on the field's map.
    #[test]
    fn layer_rects_open_and_close_the_walkable_cells() {
        let mut field = field();
        let rect = [0, 0, 64, 64];
        assert_eq!(
            field.apply_script_event(&StoryEvent::LayerRect {
                shown: false,
                values: rect.to_vec(),
            }),
            ApplyOutcome::Used
        );
        assert!(!rect_is_fully_set(rect, field.collision_bitmap()));
        assert_eq!(
            field.apply_script_event(&StoryEvent::LayerRect {
                shown: true,
                values: rect.to_vec(),
            }),
            ApplyOutcome::Used
        );
        assert!(rect_is_fully_set(rect, field.collision_bitmap()));
        assert_eq!(
            field.apply_script_event(&StoryEvent::LayerRect {
                shown: true,
                values: vec![0, 0, 64],
            }),
            ApplyOutcome::Malformed
        );
    }

    /// Accessor 53 with a sprite kind makes a placed, drawn object with that profile.
    #[test]
    fn a_spawn_with_a_profile_kind_makes_a_drawn_object() {
        let mut field = field();
        assert_eq!(
            field.apply_script_event(&StoryEvent::SpawnAt {
                kind: 161,
                x: 40,
                y: 60,
            }),
            ApplyOutcome::Used
        );
        let made = field
            .objects
            .iter()
            .find(|object| object.script_spawned && object.profile == 151)
            .expect("the object has profile 151");
        assert!(made.visible && made.placed);
        assert_eq!(made.pixels(), (40, 60));
    }

    #[test]
    fn a_player_slot_routes_to_the_player_body_and_no_object() {
        let mut field = field();
        field.apply_script_event(&command(68, 1, &[10, 10, 100]));
        assert!(field.objects.iter().all(|object| object.slot != Some(1)));
        assert!(field.players[0].list.is_busy());
        assert_eq!(player_of_slot(1), Some(0));
    }
}
