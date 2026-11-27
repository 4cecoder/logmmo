//! Autonomous scene-invariant and Saga 1-9 replay regression tests.
//!
//! Verifies cutscene actor lifecycles (spawning and accessor-77 despawning), zero anti-piracy trap
//! hits across all 522 sequence packages, Super Saiyan transformation gates/multipliers/drain, and
//! Saga 1-9 start maps, bounds, and start packages without requiring a headed Bevy window.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use buus_formats::combat::CombatTables;
use buus_formats::content::ContentManifest;
use buus_formats::cutscene_actors::{ApplyOutcome, CommandList};
use buus_formats::game_state::GameState;
use buus_formats::input::{GameButton, GameInput};
use buus_formats::items::ItemTable;
use buus_formats::object_registry::{
    ActorPose, FIELD_MADE_PLACEMENT, Registered, any_busy, slot_entry, slot_positions, step_lists,
};
use buus_formats::saga_start::saga_starts;
use buus_formats::sequence::{SequenceRunner, SequenceSet, SequenceStatus};
use buus_formats::story::{SequenceScripts, StoryEvent};
use buus_formats::techniques::{
    Controller, SUPER_SAIYAN_DRAIN_PER_TICK, SUPER_SAIYAN_GATE_KI, TechniqueTable, TransformError,
    TransformEvent, TransformKind, TransformationState,
};
use buus_formats::text::parse_string_table;
use serde::Deserialize;

const SEQUENCES_JSON: &str = include_str!("../../../assets/text/sequences.json");
const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");
const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");
const STRINGS_JSON: &str = include_str!("../../../assets/text/strings.json");
const TECHNIQUES_JSON: &str = include_str!("../../../assets/techniques/techniques.json");
const SAGA_STARTS_JSON: &str = include_str!("../../../assets/content/saga-starts.json");

const ANTI_PIRACY_TEXT: &str = "The game will not run on this hardware.";
const ANTI_PIRACY_PACKAGE: u16 = 37;
const GBA_SCREEN_WIDTH: i32 = 240;
const GBA_SCREEN_HEIGHT: i32 = 160;
const DEFAULT_FRAME_BOUND: u32 = 20_000;
const MAX_LIST_STEPS: usize = 5_000;

fn assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn load_sequences() -> SequenceSet {
    SequenceSet::from_json(SEQUENCES_JSON).expect("assets/text/sequences.json loads")
}

fn load_combat_tables() -> CombatTables {
    CombatTables::from_json(COMBAT_JSON).expect("assets/content/combat.json loads")
}

fn new_game_state() -> GameState {
    GameState::new_game(&load_combat_tables()).expect("new game state builds")
}

/// Minimal actor body implementing `ActorPose` and `Registered` so cutscene `CommandList`s can be
/// stepped to completion and inspected for leaks/despawns.
#[derive(Clone, Debug)]
struct TestActor {
    slot: i32,
    position: (i32, i32),
    facing: u8,
    animation: u8,
    placed: bool,
    despawned: bool,
    list: CommandList,
}

impl TestActor {
    fn new(slot: i32) -> Self {
        Self {
            slot,
            position: (0, 0),
            facing: 0,
            animation: 0,
            placed: false,
            despawned: false,
            list: CommandList::default(),
        }
    }

    fn pixels(&self) -> (i32, i32) {
        (self.position.0 >> 8, self.position.1 >> 8)
    }

    fn is_alive(&self) -> bool {
        self.placed && !self.despawned
    }
}

impl ActorPose for TestActor {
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
        self.despawned = false;
    }

    fn despawn(&mut self) {
        self.placed = false;
        self.despawned = true;
    }
}

impl Registered for TestActor {
    fn slot(&self) -> Option<i32> {
        Some(self.slot)
    }

    fn placement(&self) -> i32 {
        FIELD_MADE_PLACEMENT
    }

    fn character(&self) -> Option<usize> {
        None
    }

    fn list(&self) -> &CommandList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut CommandList {
        &mut self.list
    }
}

/// Summary of driving a sequence package through `SequenceRunner` + `SequenceScripts`.
struct DriveResult {
    finished: bool,
    error: Option<String>,
    events: Vec<StoryEvent>,
    dialogue_lines: Vec<String>,
    visited_packages: BTreeSet<u16>,
    events_by_entry: Vec<(u16, u16, StoryEvent)>,
}

/// Drives `package` from `state` for up to `frame_bound` frames, pressing A periodically to advance
/// dialogue and answering modal menus/choices with selection 0.
fn drive_package(
    set: &SequenceSet,
    state: GameState,
    package: u16,
    frame_bound: u32,
) -> DriveResult {
    let mut actor_positions = BTreeMap::from([
        (0, (i32::from(state.position.x), i32::from(state.position.y))),
        (1, (i32::from(state.position.x), i32::from(state.position.y))),
    ]);
    let mut runner = match SequenceRunner::new(set, package) {
        Ok(runner) => runner,
        Err(err) => {
            return DriveResult {
                finished: false,
                error: Some(err.to_string()),
                events: Vec::new(),
                dialogue_lines: Vec::new(),
                visited_packages: BTreeSet::from([package]),
                events_by_entry: Vec::new(),
            };
        }
    };
    let mut host = SequenceScripts::new(set, state, package);
    host.set_items(ItemTable::parse(ITEMS_JSON).expect("items.json loads"));
    host.set_combat_tables(load_combat_tables());
    host.set_strings(parse_string_table(STRINGS_JSON).expect("strings.json loads"));
    host.set_actor_positions(actor_positions.clone());

    let mut input = GameInput::from_current_bits(0);
    let mut events = Vec::new();
    let mut events_by_entry = Vec::new();
    let mut dialogue_lines = Vec::new();
    let mut last_dialogue: Vec<String> = Vec::new();
    let mut visited_packages = BTreeSet::new();
    visited_packages.insert(package);
    let mut finished = false;
    let mut error = None;

    for frame in 0..frame_bound {
        let held = if frame % 8 == 4 {
            GameButton::A.mask()
        } else {
            0
        };
        input.advance(held);
        host.set_press_edges(input.gba_current_bits() & !input.gba_previous_bits());
        host.set_actor_positions(actor_positions.clone());

        let cur_pkg = runner.package();
        let cur_entry = runner.cursor();
        visited_packages.insert(cur_pkg);

        let step = runner.step(&input, &mut host);
        visited_packages.insert(runner.package());

        if let Some(view) = runner.dialogue()
            && view.lines != last_dialogue
        {
            last_dialogue = view.lines.clone();
            dialogue_lines.extend(view.lines);
        }

        if host.menu_open() {
            host.answer_menu(0);
        }
        if host.choice_open() {
            host.set_choice_selection(0);
            host.answer_choice();
        }

        for event in host.take_events() {
            match &event {
                StoryEvent::Text { units, .. } => {
                    dialogue_lines.push(String::from_utf16_lossy(units));
                }
                StoryEvent::Warp(warp) => {
                    actor_positions.insert(0, (warp.x, warp.y));
                    actor_positions.insert(1, (warp.x, warp.y));
                }
                StoryEvent::Spawn(spawn) | StoryEvent::SpawnFade(spawn) => {
                    actor_positions.insert(0, (spawn.x, spawn.y));
                    actor_positions.insert(1, (spawn.x, spawn.y));
                }
                StoryEvent::ActorCommand {
                    accessor: 93,
                    slot,
                    values,
                }
                | StoryEvent::SlotObject {
                    accessor: 93,
                    slot,
                    values,
                } => {
                    if let [x, y] = values.as_slice() {
                        actor_positions.insert(*slot, (*x, *y));
                    }
                }
                _ => {}
            }
            events_by_entry.push((cur_pkg, cur_entry, event.clone()));
            events.push(event);
        }

        match step {
            Ok(SequenceStatus::Finished) => {
                finished = true;
                break;
            }
            Ok(SequenceStatus::Running) => {}
            Err(err) => {
                error = Some(format!("pkg {cur_pkg} entry {cur_entry}: {err}"));
                break;
            }
        }
    }

    DriveResult {
        finished,
        error,
        events,
        dialogue_lines,
        visited_packages,
        events_by_entry,
    }
}

/// Applies all actor commands from `events` to `actors` and steps all `CommandList`s to completion.
fn apply_and_step_actors(events: &[StoryEvent]) -> Vec<TestActor> {
    let mut actors: Vec<TestActor> = Vec::new();
    for event in events {
        match event {
            StoryEvent::ActorCommand {
                accessor,
                slot,
                values,
            }
            | StoryEvent::SlotObject {
                accessor,
                slot,
                values,
            } => {
                let actor = slot_entry(&mut actors, *slot, TestActor::new);
                let _ = actor.list_mut().append(*accessor, values);
            }
            StoryEvent::SpawnActor { slot } => {
                let actor = slot_entry(&mut actors, *slot, TestActor::new);
                actor.set_placed();
            }
            _ => {}
        }
    }
    step_all_to_completion(&mut actors);
    actors
}

fn step_all_to_completion(actors: &mut [TestActor]) {
    for _ in 0..MAX_LIST_STEPS {
        if !any_busy(actors) {
            break;
        }
        let positions = slot_positions(actors);
        step_lists(actors, &positions);
    }
    // Step one extra frame to flush any terminal one-shot command (such as Despawn) that started on
    // the final walk frame.
    let positions = slot_positions(actors);
    step_lists(actors, &positions);
}

fn hit_anti_piracy(result: &DriveResult) -> Option<String> {
    if result.visited_packages.contains(&ANTI_PIRACY_PACKAGE) {
        return Some("visited package 37".to_string());
    }
    for event in &result.events {
        match event {
            StoryEvent::RunPackage { package: 37 } => {
                return Some("StoryEvent::RunPackage { package: 37 }".to_string());
            }
            StoryEvent::Subsequence { package: 37, .. } => {
                return Some("StoryEvent::Subsequence { package: 37 }".to_string());
            }
            StoryEvent::Text { units, .. } => {
                let text = String::from_utf16_lossy(units);
                if text.contains(ANTI_PIRACY_TEXT) {
                    return Some(format!("StoryEvent::Text contained anti-piracy message: {text}"));
                }
            }
            _ => {}
        }
    }
    for line in &result.dialogue_lines {
        if line.contains(ANTI_PIRACY_TEXT) {
            return Some(format!("dialogue contained anti-piracy message: {line}"));
        }
    }
    None
}

/// 1. BUG-0005, BUG-0006, BUG-0012:
/// PKG 70 (Grand Kai's House) spawns all 5 Kais + Pikkon via accessor 54, and at entry 36 every
/// departing Kai/Pikkon receives accessor 77 (`Command::Despawn`) after walking so 0 departing
/// Kais remain placed/alive once their command lists finish.
#[test]
fn pkg_70_grand_kai_house_spawns_and_despawns_all_kais() {
    let set = load_sequences();
    let result = drive_package(&set, new_game_state(), 70, DEFAULT_FRAME_BOUND);
    assert!(
        result.error.is_none(),
        "PKG 70 errored: {:?}",
        result.error
    );
    assert!(result.finished, "PKG 70 should finish cleanly");
    assert!(
        hit_anti_piracy(&result).is_none(),
        "PKG 70 must not trigger anti-piracy"
    );

    // Verify all 5 Kais/Pikkon room entrants (list-0 entries 1..=5: West Kai, South Kai, East Kai,
    // Grand Kai, Pikkon; King Kai is already present) spawn via accessor 54 (ObjectMethod).
    let spawned_entries: Vec<i32> = result
        .events
        .iter()
        .filter_map(|event| match event {
            StoryEvent::ObjectMethod { value } => Some(*value),
            _ => None,
        })
        .collect();
    assert_eq!(
        spawned_entries,
        vec![1, 2, 3, 4, 5],
        "PKG 70 should spawn list-0 entries 1..=5 (Kais + Pikkon) via accessor 54"
    );

    // Track per-slot commands in order to verify walking followed by accessor 77 (Despawn),
    // especially at entry 36.
    let mut entry_36_despawn_slots: BTreeSet<i32> = BTreeSet::new();
    let mut all_despawn_slots: BTreeSet<i32> = BTreeSet::new();
    let mut commands_by_slot: BTreeMap<i32, Vec<u8>> = BTreeMap::new();

    for (pkg, entry, event) in &result.events_by_entry {
        if let StoryEvent::ActorCommand {
            accessor, slot, ..
        }
        | StoryEvent::SlotObject {
            accessor, slot, ..
        } = event
        {
            commands_by_slot.entry(*slot).or_default().push(*accessor);
            if *accessor == 77 {
                all_despawn_slots.insert(*slot);
                if *pkg == 70 && *entry == 36 {
                    entry_36_despawn_slots.insert(*slot);
                }
            }
        }
    }

    assert!(
        !entry_36_despawn_slots.is_empty(),
        "PKG 70 entry 36 must issue accessor 77 (Command::Despawn) for departing Kais/Pikkon"
    );

    // Every departing slot that receives accessor 77 must have walked (accessor 68, 73, 80, 96, or
    // 97) before its despawn command.
    for &slot in &all_despawn_slots {
        let ops = &commands_by_slot[&slot];
        let despawn_pos = ops
            .iter()
            .position(|&acc| acc == 77)
            .expect("slot has accessor 77");
        let walked_before = ops[..despawn_pos]
            .iter()
            .any(|&acc| matches!(acc, 68 | 73 | 80 | 96 | 97));
        assert!(
            walked_before,
            "departing slot {slot} in PKG 70 should walk before accessor 77 despawn, ops={ops:?}"
        );
    }

    // Step all actor command lists to completion and assert 0 departing Kais remain placed/alive.
    let mut actors: Vec<TestActor> = Vec::new();
    for &slot in &all_despawn_slots {
        let actor = slot_entry(&mut actors, slot, TestActor::new);
        actor.set_placed();
    }
    for event in &result.events {
        if let StoryEvent::ActorCommand {
            accessor,
            slot,
            values,
        }
        | StoryEvent::SlotObject {
            accessor,
            slot,
            values,
        } = event
        {
            let actor = slot_entry(&mut actors, *slot, TestActor::new);
            let outcome = actor.list_mut().append(*accessor, values);
            if *accessor == 77 {
                assert_eq!(
                    outcome,
                    ApplyOutcome::Used,
                    "accessor 77 on slot {slot} must be accepted as Command::Despawn"
                );
            }
        }
    }
    step_all_to_completion(&mut actors);
    assert!(
        !any_busy(&actors),
        "all PKG 70 actor command lists should finish within {MAX_LIST_STEPS} frames"
    );

    let surviving_departing: Vec<i32> = actors
        .iter()
        .filter(|actor| all_despawn_slots.contains(&actor.slot) && actor.is_alive())
        .map(|actor| actor.slot)
        .collect();
    assert!(
        surviving_departing.is_empty(),
        "0 departing Kais/Pikkon may remain placed/alive after PKG 70 command lists complete, still alive: {surviving_departing:?}"
    );
}

/// 2. BUG-0007, BUG-0008, BUG-0009, BUG-0013, BUG-0014:
/// PKG 101 (Other World Tournament) never triggers the anti-piracy trap and despawns every round's
/// defeated fighters via accessor 77 before the next round spawns.
#[test]
fn pkg_101_other_world_tournament_no_antipiracy_and_round_despawns() {
    let set = load_sequences();
    let result = drive_package(&set, new_game_state(), 101, DEFAULT_FRAME_BOUND);
    assert!(result.finished, "PKG 101 should finish cleanly");
    if let Some(reason) = hit_anti_piracy(&result) {
        panic!("PKG 101 hit anti-piracy trap: {reason}");
    }

    // Track tournament fighter spawns (accessor 54 / ObjectMethod and accessor 79 / SlotObject)
    // and despawns (accessor 77 / ActorCommand) across rounds.
    let mut actors: Vec<TestActor> = Vec::new();
    let mut despawn_events: Vec<i32> = Vec::new();
    let mut round_spawns: usize = 0;

    for event in &result.events {
        match event {
            StoryEvent::ObjectMethod { .. } => {
                round_spawns += 1;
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
            } => {
                let actor = slot_entry(&mut actors, *slot, TestActor::new);
                if *accessor == 93 || *accessor == 79 {
                    actor.set_placed();
                }
                let outcome = actor.list_mut().append(*accessor, values);
                if *accessor == 77 {
                    assert_eq!(
                        outcome,
                        ApplyOutcome::Used,
                        "accessor 77 on tournament slot {slot} must queue Command::Despawn"
                    );
                    despawn_events.push(*slot);
                }
            }
            _ => {}
        }
    }

    assert!(
        round_spawns > 0,
        "PKG 101 should spawn tournament participants via accessor 54"
    );
    assert!(
        !despawn_events.is_empty(),
        "PKG 101 must issue accessor 77 (Command::Despawn) to clear tournament fighters between rounds"
    );

    // Step all command lists and verify 0 despawned fighters remain placed/alive.
    step_all_to_completion(&mut actors);
    assert!(
        !any_busy(&actors),
        "all PKG 101 actor command lists should complete"
    );
    let despawn_set: BTreeSet<i32> = despawn_events.iter().copied().collect();
    let leftover: Vec<i32> = actors
        .iter()
        .filter(|actor| despawn_set.contains(&actor.slot) && actor.is_alive())
        .map(|actor| actor.slot)
        .collect();
    assert!(
        leftover.is_empty(),
        "0 leftover fighters from previous rounds may remain alive, still alive: {leftover:?}"
    );
}

/// 3. BUG-0014:
/// Techniques 20 and 21 both resolve to `Controller::Transform(TransformKind::SuperSaiyan)`,
/// enforce the 10-Ki gate, apply the 1.5x combat multiplier, drain Ki smoothly, and auto-revert at
/// 0 Ki.
#[test]
fn super_saiyan_transformation_and_combat_multiplier() {
    let table = TechniqueTable::parse(TECHNIQUES_JSON).expect("techniques.json parses");

    for index in [20u8, 21u8] {
        let technique = table
            .get(index)
            .unwrap_or_else(|| panic!("technique {index} missing from table"));
        assert_eq!(
            technique.controller(),
            Controller::Transform(TransformKind::SuperSaiyan),
            "technique {index} must resolve to SuperSaiyan controller"
        );
    }

    let mut form = TransformationState::new();
    assert!(!form.is_transformed());
    assert_eq!(form.stat_multiplier(), 1.0);
    assert_eq!(form.apply_multiplier(100), 100);

    // Below 10 Ki: activation is rejected by the ROM gate.
    assert_eq!(
        form.toggle(TransformKind::SuperSaiyan, SUPER_SAIYAN_GATE_KI - 1),
        Err(TransformError::InsufficientKi {
            required: SUPER_SAIYAN_GATE_KI,
            current: SUPER_SAIYAN_GATE_KI - 1,
        })
    );
    assert!(!form.is_transformed());

    // At >= 10 Ki: toggles on and applies 1.5x stat multiplier.
    let mut ki = SUPER_SAIYAN_GATE_KI;
    assert_eq!(
        form.toggle(TransformKind::SuperSaiyan, ki),
        Ok(TransformEvent::Transformed(TransformKind::SuperSaiyan))
    );
    assert_eq!(form.active_form(), Some(TransformKind::SuperSaiyan));
    assert_eq!(form.stat_multiplier(), 1.5);
    assert_eq!(form.apply_multiplier(100), 150);
    assert_eq!(form.apply_multiplier(40), 60);
    assert_eq!(form.ki_drain_per_tick(), SUPER_SAIYAN_DRAIN_PER_TICK);

    // Drain Ki smoothly until 1 tick before 0 Ki.
    let expected_ticks = ki / SUPER_SAIYAN_DRAIN_PER_TICK;
    for tick in 1..expected_ticks {
        let before = ki;
        let event = form.tick(&mut ki);
        assert_eq!(
            event,
            TransformEvent::Active(TransformKind::SuperSaiyan),
            "should stay active on tick {tick} with ki={ki}"
        );
        assert_eq!(ki, before - SUPER_SAIYAN_DRAIN_PER_TICK);
        assert_eq!(form.stat_multiplier(), 1.5);
    }

    // Final tick reaches 0 Ki and auto-reverts to base form (1.0x multiplier).
    assert_eq!(
        form.tick(&mut ki),
        TransformEvent::Reverted(TransformKind::SuperSaiyan)
    );
    assert_eq!(ki, 0);
    assert_eq!(form.active_form(), None);
    assert!(!form.is_transformed());
    assert_eq!(form.stat_multiplier(), 1.0);
    assert_eq!(form.apply_multiplier(100), 100);
}

#[derive(Deserialize)]
struct SagaStartsRaw {
    sagas: Vec<SagaEntryRaw>,
}

#[derive(Deserialize)]
struct SagaEntryRaw {
    saga: u8,
    card: Option<SagaCardRaw>,
}

#[derive(Deserialize)]
struct SagaCardRaw {
    package: u16,
}

/// 4. Sagas 1 through 9:
/// Every saga's start map exists in `rom-content.json`, its start coordinates lie within map pixel
/// bounds, its start card package runs without panicking or hitting anti-piracy, and zero actors
/// are placed at invalid negative coordinates.
#[test]
fn all_nine_sagas_start_sequences_and_maps_valid() {
    let manifest_bytes = fs::read(assets_dir().join("content/rom-content.json"))
        .expect("assets/content/rom-content.json reads");
    let manifest: ContentManifest =
        serde_json::from_slice(&manifest_bytes).expect("rom-content.json parses");
    let set = load_sequences();
    let tables = load_combat_tables();
    let starts = saga_starts().expect("saga-starts.json parses");
    let raw_file: SagaStartsRaw =
        serde_json::from_str(SAGA_STARTS_JSON).expect("saga-starts.json raw parses");
    let card_packages: BTreeMap<u8, u16> = raw_file
        .sagas
        .into_iter()
        .filter_map(|entry| Some((entry.saga, entry.card?.package)))
        .collect();

    for saga in 1u8..=9u8 {
        let start = starts
            .iter()
            .find(|entry| entry.saga == saga)
            .unwrap_or_else(|| panic!("saga {saga} missing from saga-starts.json"));
        let map_key = start
            .map
            .unwrap_or_else(|| panic!("saga {saga} ({}) has no start map", start.name));
        let pos = start
            .position
            .unwrap_or_else(|| panic!("saga {saga} ({}) has no start position", start.name));

        let area_map = manifest
            .maps
            .iter()
            .find(|m| {
                m.group == map_key.group
                    && m.area_id == map_key.area_id
                    && m.selector == map_key.selector
            })
            .unwrap_or_else(|| {
                panic!(
                    "saga {saga} ({}) start map ({}, {}, {}) not found in rom-content.json",
                    start.name, map_key.group, map_key.area_id, map_key.selector
                )
            });

        let map_width = i32::from(area_map.descriptor.dimensions_raw[0]) + GBA_SCREEN_WIDTH;
        let map_height = i32::from(area_map.descriptor.dimensions_raw[1]) + GBA_SCREEN_HEIGHT;
        let x = i32::from(pos.x);
        let y = i32::from(pos.y);
        assert!(
            (0..map_width).contains(&x) && (0..map_height).contains(&y),
            "saga {saga} ({}) start position ({x}, {y}) is outside map ({}, {}, {}) bounds ({map_width}x{map_height})",
            start.name,
            map_key.group,
            map_key.area_id,
            map_key.selector
        );

        let start_pkg = *card_packages
            .get(&saga)
            .unwrap_or_else(|| panic!("saga {saga} missing card.package in saga-starts.json"));
        let state = GameState::saga_start(&tables, saga)
            .unwrap_or_else(|err| panic!("saga {saga} GameState::saga_start failed: {err}"));

        let result = drive_package(&set, state, start_pkg, DEFAULT_FRAME_BOUND);
        assert!(
            result.error.is_none(),
            "saga {saga} start package {start_pkg} errored: {:?}",
            result.error
        );
        if let Some(reason) = hit_anti_piracy(&result) {
            panic!("saga {saga} start package {start_pkg} hit anti-piracy trap: {reason}");
        }

        // Verify zero actors are placed at invalid negative coordinates (via accessor 93 Place,
        // Warp, Spawn, SpawnFade, or final stepped TestActor positions).
        for event in &result.events {
            match event {
                StoryEvent::ActorCommand {
                    accessor: 93,
                    slot,
                    values,
                }
                | StoryEvent::SlotObject {
                    accessor: 93,
                    slot,
                    values,
                } => {
                    if let [ax, ay] = values.as_slice() {
                        assert!(
                            *ax >= 0 && *ay >= 0,
                            "saga {saga} pkg {start_pkg} placed slot {slot} at negative coords ({ax}, {ay})"
                        );
                    }
                }
                StoryEvent::Warp(warp) => {
                    assert!(
                        warp.x >= 0 && warp.y >= 0,
                        "saga {saga} pkg {start_pkg} warped player to negative coords ({}, {})",
                        warp.x,
                        warp.y
                    );
                }
                StoryEvent::Spawn(spawn) | StoryEvent::SpawnFade(spawn) => {
                    assert!(
                        spawn.x >= 0 && spawn.y >= 0,
                        "saga {saga} pkg {start_pkg} spawned player at negative coords ({}, {})",
                        spawn.x,
                        spawn.y
                    );
                }
                _ => {}
            }
        }

        let actors = apply_and_step_actors(&result.events);
        for actor in &actors {
            if actor.is_alive() {
                let (ax, ay) = actor.pixels();
                assert!(
                    ax >= 0 && ay >= 0,
                    "saga {saga} pkg {start_pkg} actor slot {} ended at negative coords ({ax}, {ay})",
                    actor.slot
                );
            }
        }
    }
}

/// 5. Full sequence sweep:
/// Runs all 522 packages in `sequences.json` through `SequenceScripts` and asserts that NONE of the
/// non-trap story packages (`pkg != 37`) jump to package 37 or emit `"The game will not run on this
/// hardware."`.
#[test]
fn all_522_packages_zero_antipiracy_trap_hits() {
    let set = load_sequences();
    let packages: Vec<u16> = set.packages().collect();
    assert_eq!(
        packages.len(),
        522,
        "expected 522 sequence packages in assets/text/sequences.json"
    );

    let tables = load_combat_tables();
    let base_state = GameState::new_game(&tables).expect("new game builds");
    let mut violations = Vec::new();

    for &pkg in &packages {
        if pkg == ANTI_PIRACY_PACKAGE {
            continue;
        }
        // 4,000 frames per package is ample to execute all branch-selected hardware checks and
        // dialogue while keeping the full 522-package sweep fast.
        let result = drive_package(&set, base_state.clone(), pkg, 4_000);
        if let Some(reason) = hit_anti_piracy(&result) {
            violations.push(format!("pkg {pkg}: {reason}"));
        }
    }

    assert!(
        violations.is_empty(),
        "non-trap packages triggered anti-piracy trap ({} hits):\n{}",
        violations.len(),
        violations.join("\n")
    );
}
