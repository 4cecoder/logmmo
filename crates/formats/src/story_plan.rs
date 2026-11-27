//! The story planner for the story harness (`crates/game/src/bin/story-harness.rs`). It answers
//! which triggers would advance the story from the current state: talk triggers, package and
//! bytecode zones, and the exits that lead to them.
//!
//! A trigger counts as progress when its package (or bytecode program) sets a story flag that the
//! state has clear. The planner finds that out with a dry run: the package runs on a copy of the
//! state through the same story host the cutscene screen uses, with the menus answered by default
//! (the first choice, the win of a minigame, a closed shop) and A pressed every few frames to
//! advance text. Gates are tested as the field tests them: a flag gate reads the state, and a bytecode
//! gate runs its program on a copy of the state (`bytecode::evaluate_activation`), as the field does.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::bytecode::{BytecodeTable, ZONE_PROGRAM_PACKAGE, evaluate_activation};
use crate::combat::CombatTables;
use crate::defeat_packages::DefeatPackages;
use crate::game_state::{FlagSet, GameState};
use crate::input::{GameButton, GameInput};
use crate::interaction::{Rect, TalkTable};
use crate::items::ItemTable;
use crate::minigame::Outcome;
use crate::sequence::{
    RecordKind, SequenceEvent, SequenceHost, SequenceRunner, SequenceSet, SequenceStatus,
};
use crate::story::{SequenceScripts, StoryEvent};
use crate::transitions::{Activation, MapKey, Trigger, TriggerTable};
use crate::zone_triggers::{ZoneScript, ZoneTable};

/// Frames a dry run may take before it is cut off. A package that is still running then counts
/// with the flags it has set so far.
pub const DRY_RUN_FRAMES: u32 = 6_000;
/// Frames between the A presses that advance text in a dry run.
const PRESS_PERIOD: u32 = 4;

/// The tables a dry run and the planner read. The game supplies them from its loaded assets.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub sequences: &'a SequenceSet,
    pub items: &'a ItemTable,
    pub combat: &'a CombatTables,
    pub talk: &'a TalkTable,
    pub zones: &'a ZoneTable,
    /// Package address to sequence id, for package zones (`zone_triggers::load_package_addresses`).
    pub zone_packages: &'a BTreeMap<u32, u16>,
    pub triggers: &'a TriggerTable,
    pub bytecode: &'a BytecodeTable,
    /// The defeat package of each scripted fighter: a run that spawns one (accessor 79) counts the
    /// flags its defeat package sets (`objectives_in_area`).
    pub defeat_packages: &'a DefeatPackages,
}

/// One actor command a run appended to an actor slot's list (`StoryEvent::ActorCommand` or
/// `StoryEvent::SlotObject`): the accessor, the slot, and the operands in pop order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActorCall {
    pub accessor: u8,
    pub slot: i32,
    pub values: Vec<i32>,
}

/// What a dry run of a package or program did, from the start state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DryRun {
    /// Story flags the run set that the start state had clear, in the order they were set.
    pub flags: Vec<u16>,
    /// Warps and spawns the run asked for.
    pub moves: usize,
    /// Where the run's last warp or spawn put the player (map and pixels), if it moved the player.
    pub moved_to: Option<(MapKey, (i32, i32))>,
    /// The actor commands the run appended, in order (walks, facings, object lists).
    pub actor_calls: Vec<ActorCall>,
    /// The flags the run tested (`SequenceScripts::flags_tested`): the branches it could take on them.
    pub flags_tested: BTreeSet<u16>,
    /// Record faults and unknown accessors the run hit, as text.
    pub faults: Vec<String>,
    /// Whether the run reached the end of its package or program within [`DRY_RUN_FRAMES`].
    pub finished: bool,
}

/// Runs `package` on a copy of `state`.
pub fn dry_run_package(context: &Context<'_>, state: &GameState, package: u16) -> DryRun {
    match SequenceRunner::new(context.sequences, package) {
        Ok(runner) => {
            let host = host_for(context, state, package);
            drive(runner, host, state)
        }
        Err(error) => DryRun {
            faults: vec![error.to_string()],
            ..DryRun::default()
        },
    }
}

/// The most flags a package's branches are enumerated over in one round (2^10 runs).
const BRANCH_FLAG_LIMIT: usize = 10;
/// The rounds of the branch search: a round's runs may test flags the round before did not.
const BRANCH_ROUNDS: usize = 3;

/// Every actor command a package can send, over the branches its flag tests open (`package_branches`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BranchSearch {
    /// The distinct actor commands of all runs, in the order the runs first made them.
    pub actor_calls: Vec<ActorCall>,
    /// The flags the search enumerated (the flags its runs tested, up to the limit).
    pub flags: Vec<u16>,
    /// How many dry runs the search made.
    pub runs: usize,
    /// Runs that did not reach the end of their package within the frame budget.
    pub unfinished: usize,
    /// True when some tested flags were left out of the enumeration (more than the limit).
    pub truncated: bool,
}

/// Runs `package` from `state` once per assignment of the flags it tests, so a branch that a flag
/// test opens is run too. The first run uses `state` as it is; each later round enumerates the
/// flags the earlier runs tested (up to [`BRANCH_FLAG_LIMIT`] of them). The actor commands of
/// every run are returned together (`BranchSearch::actor_calls`).
pub fn package_branches(context: &Context<'_>, state: &GameState, package: u16) -> BranchSearch {
    let mut search = BranchSearch::default();
    for _ in 0..BRANCH_ROUNDS {
        let mut tested = BTreeSet::new();
        let enumerated = search.flags.len().min(BRANCH_FLAG_LIMIT);
        for mask in 0..(1_usize << enumerated) {
            let mut start = state.clone();
            for (bit, flag) in search.flags.iter().take(enumerated).enumerate() {
                let set = mask >> bit & 1 == 1;
                let assigned = if set {
                    start.set_flag(*flag)
                } else {
                    start.clear_flag(*flag)
                };
                if assigned.is_err() {
                    search.truncated = true;
                }
            }
            let run = dry_run_package(context, &start, package);
            search.runs += 1;
            if !run.finished {
                search.unfinished += 1;
            }
            tested.extend(run.flags_tested.iter().copied());
            for call in run.actor_calls {
                if !search.actor_calls.contains(&call) {
                    search.actor_calls.push(call);
                }
            }
        }
        let new: Vec<u16> = tested
            .into_iter()
            .filter(|flag| !search.flags.contains(flag))
            .collect();
        if new.is_empty() {
            break;
        }
        search.flags.extend(new);
    }
    search.truncated |= search.flags.len() > BRANCH_FLAG_LIMIT;
    search
}

/// Runs a bytecode zone's `program` on a copy of `state`, as the cutscene screen runs a program.
pub fn dry_run_program(context: &Context<'_>, state: &GameState, program: &[u8]) -> DryRun {
    let runner = SequenceRunner::for_program(context.sequences);
    let mut host = host_for(context, state, ZONE_PROGRAM_PACKAGE);
    host.start(SequenceEvent::Script {
        index: 0,
        kind: RecordKind::Bytecode,
        program: program.to_vec(),
    });
    drive(runner, host, state)
}

fn host_for<'a>(context: &Context<'a>, state: &GameState, package: u16) -> SequenceScripts<'a> {
    let mut host = SequenceScripts::new(context.sequences, state.clone(), package);
    host.set_items(context.items.clone());
    host.set_combat_tables(context.combat.clone());
    host
}

fn drive(
    mut runner: SequenceRunner<'_>,
    mut host: SequenceScripts<'_>,
    start: &GameState,
) -> DryRun {
    let mut run = DryRun::default();
    let mut input = GameInput::default();
    let mut shop_input = GameInput::default();
    for frame in 0..DRY_RUN_FRAMES {
        let a = if frame % PRESS_PERIOD == 0 {
            GameButton::A.mask()
        } else {
            0
        };
        let b = if frame % PRESS_PERIOD == 0 {
            GameButton::B.mask()
        } else {
            0
        };
        input.advance(a);
        shop_input.advance(b);
        host.set_busy(false);
        host.set_press_edges(input.gba_current_bits() & !input.gba_previous_bits());
        if host.choice_open() {
            host.answer_choice();
        }
        if host.menu_open() {
            host.answer_menu(Outcome::Win.selection());
        }
        let status = if host.shop().is_some() {
            host.shop_step(&shop_input);
            Ok(SequenceStatus::Running)
        } else {
            runner.step(&input, &mut host)
        };
        for event in host.take_events() {
            match event {
                StoryEvent::Flag { flag, set: true } => {
                    if !start.flag(flag) && !run.flags.contains(&flag) {
                        run.flags.push(flag);
                    }
                }
                StoryEvent::Warp(warp) => {
                    run.moves += 1;
                    if let (Ok(group), Ok(area_id), Ok(selector)) = (
                        u8::try_from(warp.group),
                        u8::try_from(warp.area),
                        u8::try_from(warp.selector),
                    ) {
                        run.moved_to = Some((
                            MapKey {
                                group,
                                area_id,
                                selector,
                            },
                            (warp.x, warp.y),
                        ));
                    }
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
                } => run.actor_calls.push(ActorCall {
                    accessor,
                    slot,
                    values,
                }),
                StoryEvent::Spawn(spawn) => {
                    run.moves += 1;
                    // A spawn takes the leader to its area's selector 0 (`field_screen::zone_warp`).
                    if let (Ok(group), Ok(area_id)) =
                        (u8::try_from(spawn.group), u8::try_from(spawn.area))
                    {
                        run.moved_to = Some((
                            MapKey {
                                group,
                                area_id,
                                selector: 0,
                            },
                            (spawn.x, spawn.y),
                        ));
                    }
                }
                _ => {}
            }
        }
        match status {
            Ok(SequenceStatus::Running) => {}
            Ok(SequenceStatus::Finished) => {
                run.finished = true;
                break;
            }
            Err(error) => {
                run.faults.push(error.to_string());
                break;
            }
        }
    }
    // The host reports a flag only with the next event it pushes, so a flag the last command set
    // is read from the final state.
    for index in 0..FlagSet::capacity() {
        let Ok(flag) = u16::try_from(index) else {
            break;
        };
        if host.state().flag(flag) && !start.flag(flag) && !run.flags.contains(&flag) {
            run.flags.push(flag);
        }
    }
    run.flags_tested = host.flags_tested().clone();
    for (accessor, calls) in host.unknown_accessors() {
        run.faults.push(format!(
            "accessor {accessor} is not implemented ({calls} calls)"
        ));
    }
    for fault in host.faults() {
        run.faults.push(format!(
            "package {} entry {}: {:?}",
            fault.package, fault.index, fault.error
        ));
    }
    run
}

/// Whether a flag gate passes for `state`. A bytecode gate is not a flag gate; use [`gate_passes`].
pub fn gate_open(activation: Activation, state: &GameState) -> bool {
    activation.is_active(state).unwrap_or(true)
}

/// Whether a gate passes for `state` as the field tests it. A bytecode gate runs its program on a
/// copy of `state` (the field keeps the result for the flags it was taken on, `ScriptGates`); a
/// bytecode address with no program, or a program that fails, is inactive.
pub fn gate_passes(context: &Context<'_>, activation: Activation, state: &GameState) -> bool {
    match activation {
        Activation::Script(address) => context.bytecode.program(address).is_some_and(|program| {
            let mut copy = state.clone();
            evaluate_activation(context.sequences, &mut copy, program.bytes()).unwrap_or(false)
        }),
        other => gate_open(other, state),
    }
}

/// The kind of a target the planner names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum TargetKind {
    /// A talk trigger, by its index in the area's talk boxes.
    Talk,
    /// A zone, by its index in the area's list E zones.
    Zone,
    /// An exit, by its index in the area's transition triggers.
    Exit,
}

/// Names one trigger of one area.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TargetKey {
    pub group: u8,
    pub area_id: u8,
    pub kind: TargetKind,
    pub index: usize,
}

/// A talk trigger or zone that would advance the story now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Objective {
    pub key: TargetKey,
    /// The sequence package the trigger starts, for a talk trigger or a package zone.
    pub package: Option<u16>,
    /// The bytecode address of a bytecode zone.
    pub bytecode: Option<u32>,
    /// The new story flags the dry run sets, in order.
    pub sets: Vec<u16>,
    /// The talk box (talk triggers) or the zone's box in pixels. A zone's far corner is exclusive.
    pub bounds: Rect,
    /// The list-0 entry of a scripted fighter the run spawns (accessor 79) whose defeat package sets
    /// some of `sets`: the player must beat it after the trigger runs.
    pub fight: Option<usize>,
}

/// An exit the route takes: stand in its box while holding `mask` (the GBA key bits that fire it).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hop {
    pub from: (u8, u8),
    pub key: TargetKey,
    pub anchor: (u16, u16),
    pub box_end: (u16, u16),
    pub mask: Option<u8>,
    pub destination: MapKey,
    /// The destination position in pixels, signed (the field warps to it).
    pub position: (i32, i32),
}

/// The exits to take, in order, to reach an area with an objective, and that area's objectives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Route {
    pub hops: Vec<Hop>,
    pub objectives: Vec<Objective>,
}

/// Settles the story flags that the triggers of `groups` set, from `start`: every objective of
/// every area of those groups runs (its flags are set on the state), and the groups are scanned
/// again until no objective sets a flag. The result is the state a player who has done every
/// trigger of those groups would have, as far as their gates and dry runs read it.
pub fn settle_flags(context: &Context<'_>, start: &GameState, groups: &[u8]) -> GameState {
    let mut state = start.clone();
    loop {
        let mut changed = false;
        for &group in groups {
            for area_id in 0..=u8::MAX {
                for objective in objectives_in_area(context, &state, group, area_id) {
                    for flag in objective.sets {
                        if !state.flag(flag) && state.set_flag(flag).is_ok() {
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            return state;
        }
    }
}

/// The flags a trigger's run sets, with those of the defeat package of a scripted fighter the run
/// spawns (accessor 79 with a list-0 index, `0x08001440`; the closure at entry `+0x14` starts the
/// package on the kill frame, `docs/re/combat.md` "Defeat packages"), and that fighter's entry when its
/// package adds a flag.
fn with_defeat_flags(
    context: &Context<'_>,
    state: &GameState,
    group: u8,
    area_id: u8,
    run: &DryRun,
) -> (Vec<u16>, Option<usize>) {
    let mut sets = run.flags.clone();
    let mut after = state.clone();
    for &flag in &run.flags {
        if after.set_flag(flag).is_err() {
            return (sets, None);
        }
    }
    for call in &run.actor_calls {
        let (79, [value]) = (call.accessor, call.values.as_slice()) else {
            continue;
        };
        let Ok(entry) = usize::try_from(*value) else {
            continue;
        };
        let Some(package) = context.defeat_packages.package(group, area_id, entry) else {
            continue;
        };
        let defeat = dry_run_package(context, &after, package);
        let added: Vec<u16> = defeat
            .flags
            .into_iter()
            .filter(|flag| !sets.contains(flag))
            .collect();
        if added.is_empty() {
            continue;
        }
        sets.extend(added);
        return (sets, Some(entry));
    }
    (sets, None)
}

/// The talk and zone triggers of one area that would advance the story now, in list order.
pub fn objectives_in_area(
    context: &Context<'_>,
    state: &GameState,
    group: u8,
    area_id: u8,
) -> Vec<Objective> {
    let mut found = Vec::new();
    for (index, talk) in context.talk.boxes(group, area_id).iter().enumerate() {
        if !gate_passes(context, Activation::from_word(talk.activation_word), state) {
            continue;
        }
        let run = dry_run_package(context, state, talk.package);
        let (sets, fight) = with_defeat_flags(context, state, group, area_id, &run);
        if sets.is_empty() {
            continue;
        }
        found.push(Objective {
            key: TargetKey {
                group,
                area_id,
                kind: TargetKind::Talk,
                index,
            },
            package: Some(talk.package),
            bytecode: None,
            sets,
            bounds: talk.rect,
            fight,
        });
    }
    for (index, zone) in context.zones.zones(group, area_id).iter().enumerate() {
        if !gate_passes(context, zone.activation, state) {
            continue;
        }
        let (package, bytecode, run) = match zone.script {
            ZoneScript::Package { .. } => {
                let Some(package) = zone.package_id(context.zone_packages) else {
                    continue;
                };
                (
                    Some(package),
                    None,
                    dry_run_package(context, state, package),
                )
            }
            ZoneScript::Bytecode { address } => {
                let Some(program) = context.bytecode.program(address) else {
                    continue;
                };
                (
                    None,
                    Some(address),
                    dry_run_program(context, state, program.bytes()),
                )
            }
        };
        let (sets, fight) = with_defeat_flags(context, state, group, area_id, &run);
        if sets.is_empty() {
            continue;
        }
        found.push(Objective {
            key: TargetKey {
                group,
                area_id,
                kind: TargetKind::Zone,
                index,
            },
            package,
            bytecode,
            sets,
            fight,
            bounds: Rect::new(
                i32::from(zone.anchor.0.cast_signed()),
                i32::from(zone.anchor.1.cast_signed()),
                i32::from(zone.box_end.0.cast_signed()),
                i32::from(zone.box_end.1.cast_signed()),
            ),
        });
    }
    found
}

/// The shortest route from `start` (a map: area and selector) to an area with an objective that is not
/// in `skip`, over the exits of the current map whose gates pass and whose targets are not in `skip`.
/// Maps are searched breadth first, so the route has the fewest exits. `None` when no reachable area has one.
pub fn plan_route(
    context: &Context<'_>,
    state: &GameState,
    start: MapKey,
    skip: &BTreeSet<TargetKey>,
    goal: Option<u16>,
) -> Option<Route> {
    plan_with(
        context.triggers,
        start,
        skip,
        |activation| gate_passes(context, activation, state),
        |area| transits_in_area(context, state, area.0, area.1),
        |area| {
            objectives_in_area(context, state, area.0, area.1)
                .into_iter()
                .filter(|objective| within_goal(objective, goal))
                .collect()
        },
    )
}

/// Whether an objective belongs to the goal's saga: it sets no flag at or past the goal flag (the saga's
/// boundary, the flag that ends the saga). `None` allows every objective.
pub fn within_goal(objective: &Objective, goal: Option<u16>) -> bool {
    goal.is_none_or(|goal| objective.sets.iter().all(|flag| *flag < goal))
}

/// `plan_route` with the objectives of each area supplied by `objectives_of`.
pub fn plan_with(
    triggers: &TriggerTable,
    start: MapKey,
    skip: &BTreeSet<TargetKey>,
    gate: impl Fn(Activation) -> bool,
    mut transits_of: impl FnMut((u8, u8)) -> Vec<Hop>,
    mut objectives_of: impl FnMut((u8, u8)) -> Vec<Objective>,
) -> Option<Route> {
    let mut seen = BTreeSet::from([start]);
    let mut queue: VecDeque<(MapKey, Vec<Hop>)> = VecDeque::from([(start, Vec::new())]);
    while let Some((map, hops)) = queue.pop_front() {
        let area = (map.group, map.area_id);
        let objectives: Vec<Objective> = objectives_of(area)
            .into_iter()
            .filter(|objective| !skip.contains(&objective.key))
            .collect();
        if !objectives.is_empty() {
            return Some(Route { hops, objectives });
        }
        for (index, trigger) in triggers.triggers(area.0, area.1).iter().enumerate() {
            if trigger
                .selector
                .is_some_and(|selector| selector != map.selector)
            {
                continue;
            }
            let key = TargetKey {
                group: area.0,
                area_id: area.1,
                kind: TargetKind::Exit,
                index,
            };
            if skip.contains(&key) || !gate(trigger.activation) {
                continue;
            }
            let next = resolved_map(trigger.destination.map);
            if !seen.insert(next) {
                continue;
            }
            let mut next_hops = hops.clone();
            next_hops.push(hop(area, key, trigger));
            queue.push_back((next, next_hops));
        }
        for transit in transits_of(area) {
            if skip.contains(&transit.key) {
                continue;
            }
            let next = resolved_map(transit.destination);
            if !seen.insert(next) {
                continue;
            }
            let mut next_hops = hops.clone();
            next_hops.push(transit);
            queue.push_back((next, next_hops));
        }
    }
    None
}

/// The map a destination names once selector 0 is resolved. Selector 0 is the area's default map, which
/// `FUN_080089A0` resolves to selector 1 (`field_screen::resolve_selector`). Every area with a map has a
/// selector 1 and no area has a selector 0 map (confirmed from `rom-content.json`), so 0 is 1.
fn resolved_map(map: MapKey) -> MapKey {
    MapKey {
        selector: if map.selector == 0 { 1 } else { map.selector },
        ..map
    }
}

/// The zones of one area that move the player without setting a flag: a package or bytecode zone
/// whose gate passes and whose run warps or spawns the leader (a transit, `Hop` with a zone key). The
/// hop's box is the zone's box, it has no mask (the zone runs on entry or on an A press), and its
/// destination is the last move the run made. Zones that set a flag are objectives instead.
pub fn transits_in_area(
    context: &Context<'_>,
    state: &GameState,
    group: u8,
    area_id: u8,
) -> Vec<Hop> {
    let mut found = Vec::new();
    for (index, zone) in context.zones.zones(group, area_id).iter().enumerate() {
        if !gate_passes(context, zone.activation, state) {
            continue;
        }
        let run = match zone.script {
            ZoneScript::Package { .. } => {
                let Some(package) = zone.package_id(context.zone_packages) else {
                    continue;
                };
                dry_run_package(context, state, package)
            }
            ZoneScript::Bytecode { address } => {
                let Some(program) = context.bytecode.program(address) else {
                    continue;
                };
                dry_run_program(context, state, program.bytes())
            }
        };
        if !run.flags.is_empty() {
            continue;
        }
        let Some((destination, position)) = run.moved_to else {
            continue;
        };
        found.push(Hop {
            from: (group, area_id),
            key: TargetKey {
                group,
                area_id,
                kind: TargetKind::Zone,
                index,
            },
            anchor: zone.anchor,
            box_end: zone.box_end,
            mask: None,
            destination,
            position,
        });
    }
    // A talk trigger whose package moves the player and sets no flag is a transit too: the harness
    // stands in its front box and presses A. Its rectangle is the hop's box (`Hop::anchor`, `box_end`).
    for (index, talk) in context.talk.boxes(group, area_id).iter().enumerate() {
        if !gate_passes(context, Activation::from_word(talk.activation_word), state) {
            continue;
        }
        let run = dry_run_package(context, state, talk.package);
        if !run.flags.is_empty() {
            continue;
        }
        let Some((destination, position)) = run.moved_to else {
            continue;
        };
        let corner =
            |x: i32, y: i32| (u16::try_from(x).unwrap_or(0), u16::try_from(y).unwrap_or(0));
        found.push(Hop {
            from: (group, area_id),
            key: TargetKey {
                group,
                area_id,
                kind: TargetKind::Talk,
                index,
            },
            anchor: corner(talk.rect.x0, talk.rect.y0),
            box_end: corner(talk.rect.x1, talk.rect.y1),
            mask: None,
            destination,
            position,
        });
    }
    found
}

fn hop(from: (u8, u8), key: TargetKey, trigger: &Trigger) -> Hop {
    Hop {
        from,
        key,
        anchor: trigger.anchor,
        box_end: trigger.box_end,
        mask: trigger.mask,
        destination: resolved_map(trigger.destination.map),
        position: (
            i32::from(trigger.destination.x.cast_signed()),
            i32::from(trigger.destination.y.cast_signed()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zone_triggers::ZoneTrigger;

    /// Tables from the extracted content (`assets`). The tests never read the ROM.
    const MANIFEST: &[u8] = include_bytes!("../../../assets/content/rom-content.json");
    const SEQUENCES: &str = include_str!("../../../assets/text/sequences.json");
    const COMBAT_JSON: &[u8] = include_bytes!("../../../assets/content/combat.json");
    const ITEMS_JSON: &str = include_str!("../../../assets/content/items.json");
    const TALK_JSON: &str = include_str!("../../../assets/content/talk.json");

    fn new_game() -> GameState {
        let combat = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        GameState::new_game(&combat).expect("new game builds")
    }

    fn map_key(group: u8, area_id: u8, selector: u8) -> MapKey {
        MapKey {
            group,
            area_id,
            selector,
        }
    }

    #[test]
    fn exits_of_another_selector_are_not_planned() {
        let triggers = TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads");
        let state = new_game();
        let target = (4_u8, 1_u8);
        let plan_from = |selector: u8| {
            plan_with(
                &triggers,
                map_key(4, 20, selector),
                &BTreeSet::new(),
                |activation| gate_open(activation, &state),
                |_| Vec::new(),
                |area| {
                    if area == target {
                        vec![objective(target.0, target.1, 0)]
                    } else {
                        Vec::new()
                    }
                },
            )
        };
        assert_eq!(
            plan_from(1),
            None,
            "area (4, 20) has its exits on selector 2 only"
        );
        let route = plan_from(2).expect("selector 2 of (4, 20) has the exit to (4, 1)");
        assert_eq!(route.hops.len(), 1);
        assert_eq!(route.hops[0].destination.area_id, target.1);
    }

    fn objective(group: u8, area_id: u8, index: usize) -> Objective {
        Objective {
            key: TargetKey {
                group,
                area_id,
                kind: TargetKind::Talk,
                index,
            },
            package: Some(1),
            bytecode: None,
            sets: vec![9],
            bounds: Rect::new(0, 0, 16, 8),
            fight: None,
        }
    }

    #[test]
    fn the_route_is_empty_when_the_start_area_has_an_objective() {
        let triggers = TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads");
        let state = new_game();
        let route = plan_with(
            &triggers,
            map_key(0, 1, 1),
            &BTreeSet::new(),
            |activation| gate_open(activation, &state),
            |_| Vec::new(),
            |area| {
                if area == (0, 1) {
                    vec![objective(0, 1, 0)]
                } else {
                    Vec::new()
                }
            },
        )
        .expect("the start area has the objective");
        assert!(route.hops.is_empty());
        assert_eq!(route.objectives.len(), 1);
    }

    #[test]
    fn the_route_takes_the_first_exit_to_an_area_with_an_objective() {
        let triggers = TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads");
        let state = new_game();
        let start = (0_u8, 91_u8);
        let first = triggers
            .triggers(start.0, start.1)
            .iter()
            .find(|trigger| {
                gate_open(trigger.activation, &state) && trigger.selector.is_none_or(|s| s == 1)
            })
            .expect("area (0, 91) has an open exit on selector 1");
        let target = (first.destination.map.group, first.destination.map.area_id);
        let route = plan_with(
            &triggers,
            map_key(start.0, start.1, 1),
            &BTreeSet::new(),
            |activation| gate_open(activation, &state),
            |_| Vec::new(),
            |area| {
                if area == target {
                    vec![objective(target.0, target.1, 0)]
                } else {
                    Vec::new()
                }
            },
        )
        .expect("the destination of an open exit has the objective");
        assert_eq!(route.hops.len(), 1);
        assert_eq!(route.hops[0].from, start);
        assert_eq!(route.hops[0].destination.area_id, target.1);
    }

    #[test]
    fn skipped_targets_are_not_planned() {
        let triggers = TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads");
        let state = new_game();
        let skip: BTreeSet<TargetKey> = [objective(0, 1, 0).key].into_iter().collect();
        let route = plan_with(
            &triggers,
            map_key(0, 1, 1),
            &skip,
            |activation| gate_open(activation, &state),
            |_| Vec::new(),
            |area| {
                if area == (0, 1) {
                    vec![objective(0, 1, 0)]
                } else {
                    Vec::new()
                }
            },
        );
        assert!(
            route.is_none(),
            "the only objective is skipped and no exit leads to another"
        );
    }

    #[test]
    fn the_talk_table_of_the_extracted_content_loads_with_packages() {
        let talk = TalkTable::from_json(TALK_JSON).expect("talk.json loads");
        assert!(!talk.is_empty());
        let boxes = talk.boxes(0, 91);
        assert!(boxes.iter().all(|talk| talk.package > 0));
    }

    #[test]
    fn the_zone_package_sets_its_flag_on_the_final_state() {
        let sequences = SequenceSet::from_json(SEQUENCES).expect("sequences.json loads");
        let items = ItemTable::parse(ITEMS_JSON).expect("items.json loads");
        let combat = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let talk = TalkTable::from_json(TALK_JSON).expect("talk.json loads");
        let manifest: crate::content::ContentManifest =
            serde_json::from_slice(MANIFEST).expect("manifest parses");
        let list_e = crate::area_spawns::parse_list_e(manifest.list_e.as_ref().expect("list E"))
            .expect("list E parses");
        let zones = ZoneTable::from_list_e(&list_e);
        let zone_packages =
            crate::zone_triggers::package_addresses(SEQUENCES.as_bytes()).expect("packages");
        let triggers = TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads");
        let bytecode = BytecodeTable::from_manifest_bytes(MANIFEST).expect("bytecode loads");
        let context = Context {
            sequences: &sequences,
            items: &items,
            combat: &combat,
            talk: &talk,
            zones: &zones,
            zone_packages: &zone_packages,
            triggers: &triggers,
            bytecode: &bytecode,
            defeat_packages: &DefeatPackages::default(),
        };
        let state = new_game();
        let run = dry_run_package(&context, &state, 39);
        assert_eq!(
            run.flags,
            vec![1],
            "package 39 sets flag 1 as its last command"
        );
        assert!(run.finished);
        let snake_way = objectives_in_area(&context, &state, 1, 1);
        assert_eq!(snake_way.len(), 1);
        assert_eq!(snake_way[0].key.kind, TargetKind::Zone);
        let zone_objectives = objectives_in_area(&context, &state, 1, 3);
        assert!(
            zone_objectives
                .iter()
                .any(|objective| objective.sets == vec![2]),
            "area (1, 3) has a zone that sets flag 2"
        );
        let snake_way_exits: Vec<_> = triggers.triggers_on(1, 1, 1).collect();
        assert_eq!(
            snake_way_exits.len(),
            1,
            "Snake Way's only exit is its spawn-block edge (record 0x0829B478)"
        );
        assert_eq!(snake_way_exits[0].record_address, 0x0829_B478);
    }

    /// The (1, 3) door guard's package 55 tests flags 2, 3 and 125. The New Game run takes the refusal
    /// line and never walks him; the branch search runs the branch that walks him (accessor 96, slot 304).
    #[test]
    fn the_branch_search_finds_the_door_guard_walk_that_a_new_game_run_misses() {
        let tables = PlannerTables::load();
        let context = tables.context();
        let state = new_game();
        let run = dry_run_package(&context, &state, 55);
        assert!(
            run.actor_calls.is_empty(),
            "the New Game run is the refusal line"
        );
        assert_eq!(
            run.flags_tested.iter().copied().collect::<Vec<_>>(),
            vec![2, 3, 125]
        );
        let search = package_branches(&context, &state, 55);
        assert!(!search.truncated);
        assert_eq!(search.flags, vec![2, 3, 125]);
        assert!(
            search
                .actor_calls
                .iter()
                .any(|call| call.accessor == 96 && call.slot == 304),
            "{:?}",
            search.actor_calls
        );
    }

    #[test]
    fn a_package_that_only_shows_text_sets_no_flags() {
        let sequences = SequenceSet::from_json(SEQUENCES).expect("sequences.json loads");
        let items = ItemTable::parse(ITEMS_JSON).expect("items.json loads");
        let combat = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let talk = TalkTable::from_json(TALK_JSON).expect("talk.json loads");
        let zones = ZoneTable::default();
        let zone_packages = BTreeMap::new();
        let triggers = TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads");
        let bytecode = BytecodeTable::from_manifest_bytes(MANIFEST).expect("bytecode loads");
        let context = Context {
            sequences: &sequences,
            items: &items,
            combat: &combat,
            talk: &talk,
            zones: &zones,
            zone_packages: &zone_packages,
            triggers: &triggers,
            bytecode: &bytecode,
            defeat_packages: &DefeatPackages::default(),
        };
        let state = new_game();
        let run = dry_run_package(&context, &state, 0xFFFF);
        assert!(run.flags.is_empty());
        assert!(
            !run.faults.is_empty(),
            "a package that is not in the set is a fault"
        );
    }

    #[test]
    fn a_bytecode_gate_is_evaluated_and_closed_zones_are_no_objective() {
        let sequences = SequenceSet::from_json(SEQUENCES).expect("sequences.json loads");
        let items = ItemTable::parse(ITEMS_JSON).expect("items.json loads");
        let combat = CombatTables::from_json(COMBAT_JSON).expect("combat.json loads");
        let talk = TalkTable::from_json(TALK_JSON).expect("talk.json loads");
        let manifest: crate::content::ContentManifest =
            serde_json::from_slice(MANIFEST).expect("manifest parses");
        let list_e = crate::area_spawns::parse_list_e(manifest.list_e.as_ref().expect("list E"))
            .expect("list E parses");
        let zones = ZoneTable::from_list_e(&list_e);
        let zone_packages =
            crate::zone_triggers::package_addresses(SEQUENCES.as_bytes()).expect("packages");
        let triggers = TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads");
        let bytecode = BytecodeTable::from_manifest_bytes(MANIFEST).expect("bytecode loads");
        let context = Context {
            sequences: &sequences,
            items: &items,
            combat: &combat,
            talk: &talk,
            zones: &zones,
            zone_packages: &zone_packages,
            triggers: &triggers,
            bytecode: &bytecode,
            defeat_packages: &DefeatPackages::default(),
        };
        // Zone (1, 5) zone 0 has the gate program 0x080751F8: flag 115 set and flag 121 clear
        // (`push 115, accessor 27, push 121, accessor 28, and`). Flag 115 is set only by package 439.
        let gate = Activation::Script(0x0807_51F8);
        let state = new_game();
        assert!(!gate_passes(&context, gate, &state), "flag 115 is clear");
        let mut with_115 = new_game();
        with_115.set_flag(115).expect("flag 115 is in the store");
        assert!(gate_passes(&context, gate, &with_115));
        assert!(
            !objectives_in_area(&context, &state, 1, 5)
                .iter()
                .any(|objective| objective.key.kind == TargetKind::Zone && objective.key.index == 0),
            "a zone whose gate is closed is not an objective"
        );
    }

    /// The planner's tables, owned, so a test can borrow a [`Context`] from them.
    struct PlannerTables {
        sequences: SequenceSet,
        items: ItemTable,
        combat: CombatTables,
        talk: TalkTable,
        zones: ZoneTable,
        zone_packages: BTreeMap<u32, u16>,
        triggers: TriggerTable,
        bytecode: BytecodeTable,
        defeat_packages: DefeatPackages,
    }

    impl PlannerTables {
        fn load() -> Self {
            let manifest: crate::content::ContentManifest =
                serde_json::from_slice(MANIFEST).expect("manifest parses");
            let list_e =
                crate::area_spawns::parse_list_e(manifest.list_e.as_ref().expect("list E"))
                    .expect("list E parses");
            Self {
                sequences: SequenceSet::from_json(SEQUENCES).expect("sequences.json loads"),
                items: ItemTable::parse(ITEMS_JSON).expect("items.json loads"),
                combat: CombatTables::from_json(COMBAT_JSON).expect("combat.json loads"),
                talk: TalkTable::from_json(TALK_JSON).expect("talk.json loads"),
                zones: ZoneTable::from_list_e(&list_e),
                zone_packages: crate::zone_triggers::package_addresses(SEQUENCES.as_bytes())
                    .expect("package addresses"),
                triggers: TriggerTable::from_manifest_bytes(MANIFEST).expect("manifest loads"),
                bytecode: BytecodeTable::from_manifest_bytes(MANIFEST).expect("bytecode loads"),
                defeat_packages: DefeatPackages::default(),
            }
        }

        fn context(&self) -> Context<'_> {
            Context {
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

        /// The zone of one area whose package is `package`.
        fn package_zone(&self, group: u8, area_id: u8, package: u16) -> &ZoneTrigger {
            self.zones
                .zones(group, area_id)
                .iter()
                .find(|zone| zone.package_id(&self.zone_packages) == Some(package))
                .expect("the area has a zone for the package")
        }
    }

    #[test]
    fn the_east_district_lunch_zone_sets_flag_14_and_opens_the_nimbus_zone() {
        let tables = PlannerTables::load();
        let context = tables.context();
        let start = GameState::saga_start(&tables.combat, 2).expect("saga 2 starts");

        let lunch = tables.package_zone(2, 8, 110);
        assert!(gate_passes(&context, lunch.activation, &start));
        let lunch_run = dry_run_package(&context, &start, 110);
        assert_eq!(lunch_run.flags, vec![14], "the lunch sets flag 14");

        let nimbus = tables.package_zone(2, 8, 111);
        assert!(
            !gate_passes(&context, nimbus.activation, &start),
            "the Nimbus zone waits for the lunch"
        );
        let mut after_lunch = start.clone();
        after_lunch.set_flag(14).expect("flag 14 is in the state");
        assert!(gate_passes(&context, nimbus.activation, &after_lunch));
        let ride = dry_run_package(&context, &after_lunch, 111);
        assert_eq!(ride.flags, vec![15], "the ride sets flag 15 (the school)");
        assert_eq!(
            ride.moved_to.map(|(map, _)| (map.group, map.area_id)),
            Some((3, 1)),
            "the ride lands in Hercule City"
        );
    }

    #[test]
    fn the_world_map_landings_fly_to_towns_and_set_one_visit_flag_each() {
        let tables = PlannerTables::load();
        let context = tables.context();
        let start = GameState::saga_start(&tables.combat, 2).expect("saga 2 starts");

        let mut visits = BTreeSet::new();
        let mut landings = Vec::new();
        for zone in tables.zones.zones(0, 50) {
            let ZoneScript::Bytecode { address } = zone.script else {
                continue;
            };
            let Some(program) = tables.bytecode.program(address) else {
                continue;
            };
            let run = dry_run_program(&context, &start, program.bytes());
            let Some((map, _)) = run.moved_to else {
                continue;
            };
            visits.extend(run.flags.iter().copied());
            landings.push((map.group, map.area_id, run.flags));
        }
        assert!(
            landings.contains(&(4, 1, vec![398])),
            "West City is a landing that sets flag 398, got {landings:?}"
        );
        assert!(
            landings.contains(&(14, 1, vec![407])),
            "the Kyodai Pyramid landing sets flag 407, got {landings:?}"
        );
        assert_eq!(
            visits.into_iter().collect::<Vec<_>>(),
            (398..=407).collect::<Vec<u16>>(),
            "the landings set the visit flags 398 to 407 and no others"
        );
    }

    #[test]
    fn the_saga_one_flags_settle_from_group_one() {
        let tables = PlannerTables::load();
        let context = tables.context();
        let start = GameState::new_game(&tables.combat).expect("new game");
        let settled = settle_flags(&context, &start, &[1]);
        let set: Vec<u16> = (0..=15u16).filter(|flag| settled.flag(*flag)).collect();
        assert_eq!(set, vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn the_saga_two_start_has_every_flag_that_saga_one_sets() {
        let tables = PlannerTables::load();
        let context = tables.context();
        let start = GameState::saga_start(&tables.combat, 2).expect("saga 2 starts");
        let settled = settle_flags(&context, &start, &[1]);
        assert_eq!(
            (0..=511u16)
                .filter(|flag| settled.flag(*flag))
                .collect::<Vec<_>>(),
            (0..=511u16)
                .filter(|flag| start.flag(*flag))
                .collect::<Vec<_>>(),
            "settling group 1 from the saga 2 start sets no new flag"
        );
        for area_id in 0..=u8::MAX {
            assert!(
                objectives_in_area(&context, &start, 1, area_id).is_empty(),
                "no saga 1 objective is open from the saga 2 start (area (1, {area_id}))"
            );
        }
    }
}
