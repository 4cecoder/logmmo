//! The story harness: plays the port headless from New Game toward the end. Each frame it advances
//! whatever screen is up (menus, a cutscene, a shop, a choice, a minigame). In the field it steers
//! the player to the nearest story objective (`buus_formats::story_plan`): a talk trigger or zone
//! whose package sets a story flag that is still clear, or the exit that leads to one. It stops at
//! the first place it cannot get past, and writes what it saw. Debug builds only (`dev-tools`).
//!
//! Usage: story-harness [--assets DIR] --out DIR [--max-frames N] [--stuck-frames N]
//!                      [--objective-frames N] [--start-saga N]
//!
//! `--start-saga N` starts on the field from saga N's start state (`GameState::saga_start`, the data in
//! `assets/content/saga-starts.json`) instead of New Game. The report names the start.
//!
//! Writes DIR/report.json (the full record) and DIR/report.md (a summary). The save file is
//! DIR/save.eep and starts blank when it is missing, as a new emulator save does.
//!
//! Recovery: a walk that fails is retried once by a logged teleport to the objective (or the exit's
//! destination). A second failure skips that trigger, and the run goes on to the next objective.
//! Record faults and unknown accessors from the cutscenes are logged as blockers and the run goes on.
//! The run stops at a stuck state (no story flag, map or screen change for `--stuck-frames`), at a
//! defeat, at a return to the title, when no objective is reachable, or at the frame budget.
//!
//! Not done yet: enemies. The harness walks past them; a defeat ends the run and is reported.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;

use buus_formats::combat::CombatTables;
use buus_formats::field_path::find_path;
use buus_formats::game_state::{FlagSet, GameState};
use buus_formats::input::GameButton;
use buus_formats::interaction::{Rect, front_point};
use buus_formats::pause_menu::journal_from_flags;
use buus_formats::story_plan::{self, Hop, Objective, Route, TargetKey, TargetKind};
use buus_formats::transitions::{MapKey, inside_box};
use buus_fury_pc::headless::HeadlessGame;
use buus_fury_pc::screen::Screen;
use serde::Serialize;

const HITBOX: [i32; 2] = [16, 8];
/// Frames a walk may stand still before the next path point is given up on.
const WALK_STUCK_FRAMES: u32 = 40;
/// Frames the player holds a direction before pressing A at a talk trigger.
const FACE_FRAMES: u32 = 6;
/// Frames waited after each A press at a talk trigger.
const ENGAGE_WAIT: u32 = 30;
/// Frames a zone is given to fire once the player stands in it.
const ZONE_WAIT: u32 = 120;
/// Frames between the A presses the harness makes while it waits in a zone.
const ZONE_PRESS_PERIOD: u32 = 12;
/// Frames each candidate exit button is held at an exit.
const EXIT_WAIT: u32 = 40;
/// The directions the field's facing numbers (Down, Up, Left, Right), as GBA buttons.
const DIRECTIONS: [GameButton; 4] = [
    GameButton::Down,
    GameButton::Up,
    GameButton::Left,
    GameButton::Right,
];
/// Teleports one run may spend before it stops.
const MAX_TELEPORTS: usize = 40;
/// Kinds that count as a blocker for the report's first blocker. A teleport is recovery, not one.
const BLOCKING_KINDS: [&str; 9] = [
    "walk_failed",
    "unreachable",
    "fault",
    "stuck",
    "no_route",
    "defeat",
    "title",
    "panic",
    "tick_error",
];

#[derive(Clone, Debug, Serialize)]
struct Event {
    frame: u64,
    kind: &'static str,
    recovered: bool,
    map: [u8; 3],
    package: Option<u16>,
    target: Option<String>,
    cause: String,
}

#[derive(Serialize)]
struct Report {
    format: &'static str,
    start: String,
    outcome: String,
    frames: u64,
    final_map: [u8; 3],
    final_screen: String,
    maps_visited: Vec<[u8; 3]>,
    flags_set: Vec<u16>,
    flags_gained: Vec<u16>,
    journal_goals: Vec<u16>,
    journal_completed: Vec<u16>,
    teleports: usize,
    first_blocker: Option<Event>,
    events: Vec<Event>,
}

/// How the run ended.
enum Stop {
    Credits,
    /// The goal saga's boundary flag is set: the saga is complete (`--continue` is not built).
    SagaComplete,
    /// The blocker is in the report's events (`Harness::blocked`).
    Blocked,
    Budget,
}

/// Frames between the harness's blasts: the blast's wind-up is 40 frames (`docs/re/story-harness.md`).
const BLAST_PERIOD: u64 = 45;
/// Rows within which the harness counts the fighter as in line.
const ROW_SLACK: i32 = 4;
/// The horizontal distance the harness fires from.
const NEAR_DISTANCE: i32 = 48;
const FAR_DISTANCE: i32 = 96;
/// How far the harness backs off while its Ki regenerates.
const RETREAT_DISTANCE: i32 = 140;
/// Below this share of its HP the harness backs off instead of fighting.
const LOW_HP_PERCENT: u32 = 35;
/// The grind's stand-in objectives use keys past every real zone index.
const GRIND_KEY_BASE: usize = 10_000;
/// The longest the harness grinds before it gives up and reports the blocker.
const MAX_GRIND_FRAMES: u64 = 400_000;
/// How far a firing spot keeps from a live zone (a knockback pushes the player 18 pixels).
const ZONE_MARGIN: i32 = 32;
/// How far ahead a fight move looks for a zone it must not enter.
const ZONE_LOOKAHEAD: i32 = 4;
/// How far ahead the retreat looks for a zone it must not enter.
const RETREAT_LOOKAHEAD: i32 = 4;

/// The flag that ends saga N is `SAGA_BOUNDARY_FLAGS[N - 1]` (the save select's name flags,
/// `docs/re/save.md`). Saga 11 has no boundary (its end is the credits).
const SAGA_BOUNDARY_FLAGS: [u16; 10] = [13, 43, 54, 73, 76, 119, 121, 125, 137, 147];

/// What the player walks to: a talk trigger or zone objective, or an exit the route takes.
#[derive(Clone, Debug)]
enum Goal {
    Objective(Objective),
    Exit(Hop),
}

impl Goal {
    fn key(&self) -> TargetKey {
        match self {
            Self::Objective(objective) => objective.key,
            Self::Exit(hop) => hop.key,
        }
    }
}

/// The phase of the walk to a goal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// Walking along the path.
    Walk,
    /// At a talk trigger: `attempt` is the facing tried, `timer` the frame within its attempt.
    Engage { attempt: u8, timer: u32 },
    /// At a zone: waiting for it to fire.
    Zone { timer: u32 },
    /// At an exit: `candidate` is the button held, `timer` the frame within it.
    Exit { candidate: u8, timer: u32 },
}

#[derive(Clone, Debug)]
struct Pursuit {
    goal: Goal,
    path: Vec<(i32, i32)>,
    avoid: BTreeSet<(i32, i32)>,
    walk_stuck: u32,
    last_position: (i32, i32),
    started: u64,
    phase: Phase,
    /// The facings the engagement tries, in order: those whose front box reaches the goal first.
    facings: [usize; 4],
}

/// The Field's route and where the harness is on it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RouteKey {
    map: MapKey,
    flags: usize,
    /// The leader's experience: a level gate (the Character Gate) opens once enough is gained, so the
    /// route is planned again after each gain.
    exp: u32,
    skipped: usize,
    generation: u64,
}

/// Frames the walk idles when no path exists while a wandering trigger is on the field: its footprint
/// moves, so the route may open (docs/re/story-harness.md, "Moving triggers").
const BLOCKED_WAIT_FRAMES: u64 = 600;

struct Harness {
    game: HeadlessGame,
    blocked_wait: u64,
    start: String,
    frame: u64,
    events: Vec<Event>,
    maps: Vec<[u8; 3]>,
    teleports: usize,
    screen: Screen,
    screen_since: u64,
    field_seen: bool,
    progress_signature: (usize, [u8; 3], Screen),
    last_progress: u64,
    stuck_frames: u64,
    objective_frames: u64,
    flags_at_start: Vec<u16>,
    route: Option<Route>,
    route_key: Option<RouteKey>,
    generation: u64,
    pursuit: Option<Pursuit>,
    skip: BTreeSet<TargetKey>,
    /// The walking talk NPCs the harness has talked to (each is talked once; `start_pursuit`).
    npc_talks: BTreeSet<TargetKey>,
    failures: BTreeMap<TargetKey, u8>,
    seen_diagnostics: usize,
    cutscene_package: Option<u16>,
    /// The package of the last cutscene that opened, and the frame it opened on (`run_pursuit`).
    cutscene_opened: Option<(u16, u64)>,
    /// The boundary flag of the goal saga (`SAGA_BOUNDARY_FLAGS`): the run stops when it is set, and only
    /// objectives that set no flag at or past it are planned.
    goal_flag: Option<u16>,
    /// The scripted fighter the harness is fighting (its list-0 entry), and the frame of its last blast.
    fight: Option<usize>,
    last_blast: u64,
    /// No story objective is reachable, so the harness fights enemies for experience (a level gate),
    /// and the frame the grind began.
    grinding: bool,
    grind_started: Option<u64>,
    /// The path to a firing spot on the fighter's row, the frame it was found and the fighter's
    /// position then.
    fight_path: Vec<(i32, i32)>,
    fight_path_at: (u64, (i32, i32)),
    /// The entry of the last fight event, so a fighter that flickers out of the list is not logged again.
    fight_logged: Option<usize>,
    /// The fighter's counter and the Ki the last frame of the fight saw: a change is progress.
    fight_seen: (u32, u16),
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = parse_args(&std::env::args().skip(1).collect::<Vec<_>>())?;
    fs::create_dir_all(&options.out)?;
    let mut game = HeadlessGame::new(&options.assets, options.out.join("save.eep"))?;
    let start = match options.start_saga {
        Some(saga) => {
            let tables = CombatTables::from_json(&fs::read(
                options.assets.join("content").join("combat.json"),
            )?)?;
            game.resume_field(GameState::saga_start(&tables, saga)?)?;
            format!("saga {saga}")
        }
        None => "new-game".to_string(),
    };
    let mut harness = Harness::new(game, options.stuck_frames, options.objective_frames, start);
    harness.goal_flag = SAGA_BOUNDARY_FLAGS
        .get(usize::from(options.start_saga.unwrap_or(1)).saturating_sub(1))
        .copied();
    let stop = harness.run(options.max_frames);
    let report = harness.report(&stop)?;
    fs::write(
        options.out.join("report.json"),
        serde_json::to_string_pretty(&report)?,
    )?;
    fs::write(options.out.join("report.md"), markdown(&report))?;
    println!(
        "story-harness: {} after {} frames; first blocker: {}",
        report.outcome,
        report.frames,
        report.first_blocker.as_ref().map_or_else(
            || "none".to_string(),
            |event| format!("{} at frame {} ({})", event.kind, event.frame, event.cause)
        )
    );
    Ok(())
}

struct Options {
    assets: PathBuf,
    out: PathBuf,
    max_frames: u64,
    stuck_frames: u64,
    objective_frames: u64,
    start_saga: Option<u8>,
}

fn parse_args(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let usage = "usage: story-harness [--assets DIR] --out DIR [--max-frames N] [--stuck-frames N] [--objective-frames N] [--start-saga N]";
    let mut assets = PathBuf::from("assets");
    let mut out = None;
    let mut max_frames = 60_000_u64;
    let mut stuck_frames = 3_600_u64;
    let mut objective_frames = 2_400_u64;
    let mut start_saga = None;
    let mut index = 0;
    while index < args.len() {
        let value = || args.get(index + 1).map(String::as_str).ok_or(usage);
        match args[index].as_str() {
            "--assets" => assets = PathBuf::from(value()?),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--max-frames" => max_frames = value()?.parse()?,
            "--stuck-frames" => stuck_frames = value()?.parse()?,
            "--objective-frames" => objective_frames = value()?.parse()?,
            "--start-saga" => start_saga = Some(value()?.parse()?),
            _ => return Err(usage.into()),
        }
        index += 2;
    }
    Ok(Options {
        assets,
        out: out.ok_or(usage)?,
        max_frames,
        stuck_frames,
        objective_frames,
        start_saga,
    })
}

/// The flags the state has set, in index order.
fn flags_set(state: &GameState) -> Vec<u16> {
    (0..FlagSet::capacity())
        .filter_map(|index| u16::try_from(index).ok())
        .filter(|&index| state.flag(index))
        .collect()
}

fn in_rect(rect: Rect, point: (i32, i32)) -> bool {
    (rect.x0..rect.x1).contains(&point.0) && (rect.y0..rect.y1).contains(&point.1)
}

/// The button that walks from `from` toward `to` along one axis (the path is four-neighbour).
/// The button that moves toward `to`, along the axis with the larger gap. Pressing the x axis for a
/// gap of one pixel while the y gap is six made the walk alternate left and right at the same cell.
fn step_bits(from: (i32, i32), to: (i32, i32)) -> u16 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let button = if dx.abs() > dy.abs() {
        if dx > 0 {
            GameButton::Right
        } else {
            GameButton::Left
        }
    } else if dy > 0 {
        GameButton::Down
    } else {
        GameButton::Up
    };
    button.mask()
}

/// A press of `button` for one frame every `period` frames, starting at frame 0 of the period.
fn pulse(age: u64, period: u64, button: GameButton) -> u16 {
    if age.is_multiple_of(period) {
        button.mask()
    } else {
        0
    }
}

/// The minigame icon value's button: 0 A, 1 B, 2 Right, 3 Left, 4 Up, 5 Down (`button_value`).
fn value_button(value: u8) -> GameButton {
    match value {
        0 => GameButton::A,
        1 => GameButton::B,
        2 => GameButton::Right,
        3 => GameButton::Left,
        4 => GameButton::Up,
        _ => GameButton::Down,
    }
}

impl Harness {
    fn new(game: HeadlessGame, stuck_frames: u64, objective_frames: u64, start: String) -> Self {
        let screen = game.screen();
        Self {
            game,
            blocked_wait: 0,
            start,
            frame: 0,
            events: Vec::new(),
            maps: Vec::new(),
            teleports: 0,
            screen,
            screen_since: 0,
            field_seen: false,
            progress_signature: (0, [0; 3], screen),
            last_progress: 0,
            stuck_frames,
            objective_frames,
            flags_at_start: Vec::new(),
            route: None,
            route_key: None,
            generation: 0,
            pursuit: None,
            skip: BTreeSet::new(),
            npc_talks: BTreeSet::new(),
            failures: BTreeMap::new(),
            seen_diagnostics: 0,
            cutscene_package: None,
            cutscene_opened: None,
            goal_flag: None,
            fight: None,
            last_blast: 0,
            grinding: false,
            grind_started: None,
            fight_path: Vec::new(),
            fight_path_at: (0, (0, 0)),
            fight_logged: None,
            fight_seen: (0, 0),
        }
    }

    fn run(&mut self, max_frames: u64) -> Stop {
        for _ in 0..max_frames {
            let bits = match self.decide() {
                Ok(bits) => bits,
                Err(stop) => return stop,
            };
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| self.game.tick(bits)));
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    return self.blocked("tick_error", error.to_string());
                }
                Err(_) => {
                    return self.blocked("panic", "the game panicked; see stderr".to_string());
                }
            }
            self.frame += 1;
            if let Some(flag) = self.goal_flag
                && self.game.field().live_state().flag(flag)
            {
                self.event(
                    "saga_complete",
                    true,
                    None,
                    None,
                    format!("the saga's boundary flag {flag} is set"),
                );
                return Stop::SagaComplete;
            }
            if let Some(stop) = self.observe() {
                return stop;
            }
        }
        Stop::Budget
    }

    fn blocked(&mut self, kind: &'static str, cause: String) -> Stop {
        self.event(kind, false, None, None, cause.clone());
        Stop::Blocked
    }

    fn event(
        &mut self,
        kind: &'static str,
        recovered: bool,
        package: Option<u16>,
        target: Option<TargetKey>,
        cause: String,
    ) {
        let map = self.current_map();
        self.events.push(Event {
            frame: self.frame,
            kind,
            recovered,
            map,
            package,
            target: target.map(target_name),
            cause,
        });
    }

    fn current_map(&self) -> [u8; 3] {
        let key = self.game.field().map_key();
        [key.group, key.area_id, key.selector]
    }

    /// Updates the screen, the maps, the progress clock, and logs new cutscene diagnostics. Returns
    /// a stop when the run must end here.
    fn observe(&mut self) -> Option<Stop> {
        let screen = self.game.screen();
        let screen_changed = screen != self.screen;
        if screen_changed {
            self.screen = screen;
            self.screen_since = self.frame;
        }
        if screen == Screen::Field && !self.field_seen {
            self.field_seen = true;
            self.flags_at_start = flags_set(&self.game.field().live_state());
        }
        if let (Screen::Cutscene, Some(package)) = (screen, self.game.cutscene().package()) {
            self.cutscene_package = Some(package);
            if screen_changed {
                self.cutscene_opened = Some((package, self.frame));
            }
        }
        let map = self.current_map();
        if !self.maps.contains(&map) {
            self.maps.push(map);
        }
        let signature = (
            flags_set(&self.game.field().live_state()).len(),
            map,
            screen,
        );
        if signature != self.progress_signature {
            self.progress_signature = signature;
            self.last_progress = self.frame;
        }
        let diagnostics = self.game.cutscene().diagnostics().to_vec();
        let new: Vec<String> = diagnostics[self.seen_diagnostics.min(diagnostics.len())..].to_vec();
        self.seen_diagnostics = diagnostics.len();
        for cause in new {
            let package = self.cutscene_package;
            self.event("fault", false, package, None, cause);
        }
        if self.frame.saturating_sub(self.last_progress) > self.stuck_frames {
            let mut cause = format!(
                "no story flag, map or screen change for {} frames",
                self.stuck_frames
            );
            if let Some(entry) = self.fight {
                cause.push_str(&format!(
                    " (fighting entry {entry}: counter {}, Ki {}, at {:?})",
                    self.fight_seen.0,
                    self.fight_seen.1,
                    self.game.field().player_pixels()
                ));
            }
            return Some(self.blocked("stuck", cause));
        }
        None
    }

    /// The buttons to hold this frame, from the screen.
    fn decide(&mut self) -> Result<u16, Stop> {
        let age = self.frame.saturating_sub(self.screen_since);
        match self.game.screen() {
            Screen::Field => self.field_bits(),
            Screen::Cutscene => Ok(self.cutscene_bits()),
            Screen::Menus => {
                if self.field_seen {
                    return Err(self.blocked(
                        "title",
                        "the run is back at the title (after a defeat)".to_string(),
                    ));
                }
                Ok(match age {
                    30 => GameButton::Start.mask(),
                    _ => pulse(age.saturating_sub(31), 70, GameButton::A),
                })
            }
            Screen::SaveSelect => Ok(pulse(age, 60, GameButton::A)),
            Screen::Sleep => Ok(pulse(age, 60, GameButton::A)),
            Screen::Pause => Ok(pulse(age, 30, GameButton::B)),
            Screen::Credits => Err(Stop::Credits),
        }
    }

    fn cutscene_bits(&self) -> u16 {
        let flow = self.game.cutscene();
        let age = self.frame.saturating_sub(self.screen_since);
        if let Some(sequence) = flow.minigame_sequence() {
            let index = usize::try_from((age / 12) % sequence.len() as u64).unwrap_or(0);
            let value = sequence.get(index).copied().unwrap_or(0);
            return if age.is_multiple_of(12) {
                value_button(value).mask()
            } else {
                0
            };
        }
        if flow.shop_open() {
            return pulse(age, 6, GameButton::B);
        }
        // A text box is read by its press edge on a full page only (`docs/re/dialogue.md`, text box
        // input): a press during the reveal is lost. The harness presses A for one frame every four
        // frames while the page is full, so each press is an edge and a press lands once the page fills.
        if let Some(view) = flow.dialogue() {
            return if view.closing.is_none() && view.page_full() && age.is_multiple_of(4) {
                GameButton::A.mask()
            } else {
                0
            };
        }
        pulse(age, 6, GameButton::A)
    }

    /// Finds the route, then the walk to its next goal, and returns this frame's buttons.
    fn field_bits(&mut self) -> Result<u16, Stop> {
        if self.game.field().defeat_running() {
            return Err(self.blocked(
                "defeat",
                "the player was defeated; enemies are not handled by the harness yet".to_string(),
            ));
        }
        if let Some(bits) = self.fight_bits() {
            return Ok(bits);
        }
        let field_map = self.game.field().map_key();
        let map = MapKey {
            group: field_map.group,
            area_id: field_map.area_id,
            selector: field_map.selector,
        };
        let state = self.game.field().live_state();
        let key = RouteKey {
            map,
            flags: flags_set(&state).len(),
            exp: self.game.field().player_exp(),
            skipped: self.skip.len(),
            generation: self.generation,
        };
        if self.route_key.as_ref() != Some(&key) {
            self.route_key = Some(key);
            self.route = self.plan(map, &state);
            self.pursuit = None;
            if self.route.is_some() {
                self.grinding = false;
            } else if let Some(route) = self.grind_route(map, &state) {
                if !self.grinding {
                    let exp = self.game.field().player_exp();
                    self.event(
                        "grind",
                        true,
                        None,
                        None,
                        format!(
                            "no story objective is reachable from area {}/{}; fighting enemies for experience (XP {exp})",
                            map.group, map.area_id
                        ),
                    );
                }
                self.grinding = true;
                self.grind_started.get_or_insert(self.frame);
                self.route = Some(route);
            }
            if self.route.is_none() {
                let cause = format!(
                    "no story objective is reachable from area {}/{} selector {} by exits (skipped {})",
                    map.group,
                    map.area_id,
                    map.selector,
                    self.skip.len()
                );
                self.lost_route(&state, cause)?;
                return Ok(0);
            }
        }
        if self.pursuit.is_none() {
            match self.start_pursuit()? {
                Some(pursuit) => self.pursuit = Some(pursuit),
                None => return Ok(0),
            }
        }
        self.run_pursuit()
    }

    /// Fights a scripted fighter that stands on the field (one with a defeat package, spawned by its
    /// talk): line up on its row 24 to 96 pixels to the side, face it, and fire an Energy Blast (B) every
    /// [`BLAST_PERIOD`] frames while the Ki pays for it; when it does not, back off and wait for the Ki
    /// to regenerate (+2 every 596 field frames). Returns None when no fighter stands.
    fn fight_bits(&mut self) -> Option<u16> {
        let bits = self.fight_moves()?;
        // No fight move may step into a live zone: the arrival zone of a fight re-arms once the player
        // leaves it, and walking back in would start its package (and spawn its fighter) again.
        let position = self.game.field().player_pixels();
        let step = |button: GameButton, dx: i32, dy: i32| {
            if bits & button.mask() != 0 {
                (dx, dy)
            } else {
                (0, 0)
            }
        };
        let moves = [
            step(GameButton::Left, -ZONE_LOOKAHEAD, 0),
            step(GameButton::Right, ZONE_LOOKAHEAD, 0),
            step(GameButton::Up, 0, -ZONE_LOOKAHEAD),
            step(GameButton::Down, 0, ZONE_LOOKAHEAD),
        ];
        let (dx, dy) = moves
            .iter()
            .fold((0, 0), |sum, delta| (sum.0 + delta.0, sum.1 + delta.1));
        if (dx, dy) != (0, 0)
            && !self.in_live_zone(position)
            && self.in_live_zone((position.0 + dx, position.1 + dy))
        {
            return Some(bits & GameButton::B.mask());
        }
        Some(bits)
    }

    /// The fight rule's buttons for this frame (see [`Harness::fight_bits`]).
    fn fight_moves(&mut self) -> Option<u16> {
        let field = self.game.field();
        let position = field.player_pixels();
        let fighters = if self.grinding {
            field.live_enemies()
        } else {
            field.live_fighters()
        };
        // Keep the current target while it stands; otherwise take the nearest.
        let current = self
            .fight
            .and_then(|entry| fighters.iter().find(|fighter| fighter.entry == entry));
        let Some(fighter) = current.or_else(|| {
            fighters.iter().min_by_key(|fighter| {
                (fighter.pixels.0 - position.0).abs() + (fighter.pixels.1 - position.1).abs()
            })
        }) else {
            self.fight = None;
            return None;
        };
        let (ki, _) = field.player_ki();
        let (hp, max_hp) = field.player_hp();
        let hurt = u32::from(hp) * 100 < u32::from(max_hp) * LOW_HP_PERCENT;
        let cost = field.blast_cost();
        let facing = field.player_facing();
        let (entry, target, counter) = (fighter.entry, fighter.pixels, fighter.counter);
        if self.fight != Some(entry) {
            self.fight = Some(entry);
            self.pursuit = None;
        }
        if self.fight_logged != Some(entry) {
            self.fight_logged = Some(entry);
            self.event(
                "fight",
                true,
                None,
                None,
                format!("fighting list-0 entry {entry} at {target:?} (counter {counter})"),
            );
        }
        // A fight's progress is its counter falling or the Ki coming back, which the stuck rule
        // (flags, map, screen) does not see.
        if self.fight_seen != (counter, ki) {
            if counter < self.fight_seen.0 || ki > self.fight_seen.1 {
                self.last_progress = self.frame;
            }
            self.fight_seen = (counter, ki);
        }
        let (dx, dy) = (target.0 - position.0, target.1 - position.1);
        if std::env::var_os("HARNESS_FIGHT_DEBUG").is_some() && self.frame.is_multiple_of(10) {
            eprintln!(
                "fight {} pos {position:?} target {target:?} ki {ki} hp {hp} cost {cost} facing {facing} counter {counter} all {:?}",
                self.frame,
                fighters
                    .iter()
                    .map(|fighter| (fighter.entry, fighter.pixels, fighter.counter))
                    .collect::<Vec<_>>()
            );
        }
        let toward = if dx >= 0 {
            GameButton::Right
        } else {
            GameButton::Left
        };
        let away = if dx >= 0 {
            GameButton::Left
        } else {
            GameButton::Right
        };
        if u32::from(ki) < cost || hurt {
            // Out of Ki: keep away from the fighter while the Ki comes back, but never into a zone that
            // would fire (the arrival zone that spawned the fighter re-arms and would spawn another).
            let step = if dx >= 0 {
                -RETREAT_LOOKAHEAD
            } else {
                RETREAT_LOOKAHEAD
            };
            let next = (position.0 + step, position.1);
            let blocked = self.in_live_zone(next);
            return Some(if dx.abs() < RETREAT_DISTANCE && !blocked {
                away.mask()
            } else {
                0
            });
        }
        let aligned = dy.abs() <= ROW_SLACK && (NEAR_DISTANCE..=FAR_DISTANCE).contains(&dx.abs());
        if !aligned {
            // Walk a path to a firing spot: on the fighter's row, 24 to 96 pixels to its side.
            let (found_at, found_for) = self.fight_path_at;
            let moved = (found_for.0 - target.0).abs() + (found_for.1 - target.1).abs() > 16;
            if self.fight_path.is_empty() || self.frame.saturating_sub(found_at) >= 30 || moved {
                let zones = self.live_zone_rects();
                let collision = self.game.field().collision_bitmap();
                self.fight_path =
                    find_path(collision, position, HITBOX, &BTreeSet::new(), |point| {
                        (point.1 - target.1).abs() <= ROW_SLACK
                            && (NEAR_DISTANCE..=FAR_DISTANCE).contains(&(target.0 - point.0).abs())
                            && !zones.iter().any(|&(x0, y0, x1, y1)| {
                                point.0 > x0 - ZONE_MARGIN
                                    && point.0 < x1 + ZONE_MARGIN
                                    && point.1 > y0 - ZONE_MARGIN
                                    && point.1 < y1 + ZONE_MARGIN
                            })
                    })
                    .unwrap_or_default();
                self.fight_path_at = (self.frame, target);
            }
            while self.fight_path.first().is_some_and(|node| {
                (node.0 - position.0).abs() <= 2 && (node.1 - position.1).abs() <= 2
            }) {
                self.fight_path.remove(0);
            }
            if let Some(&node) = self.fight_path.first() {
                return Some(step_bits(position, node));
            }
        }
        if dy.abs() > ROW_SLACK {
            return Some(
                if dy > 0 {
                    GameButton::Down
                } else {
                    GameButton::Up
                }
                .mask(),
            );
        }
        if dx.abs() < NEAR_DISTANCE {
            return Some(away.mask());
        }
        if dx.abs() > FAR_DISTANCE {
            return Some(toward.mask());
        }
        let wanted = if dx >= 0 { 3 } else { 2 };
        if facing != wanted {
            return Some(toward.mask());
        }
        if self.frame.saturating_sub(self.last_blast) >= BLAST_PERIOD {
            self.last_blast = self.frame;
            return Some(GameButton::B.mask());
        }
        Some(0)
    }

    /// The route to the nearest area with enemies to fight for experience: the current area while its
    /// enemies stand, else another (leaving and coming back respawns an area's enemies). Each enemy
    /// spawn is a stand-in objective at its position; the fight rule takes over once enemies stand.
    /// None when no area with enemies is reachable or the grind has run [`MAX_GRIND_FRAMES`].
    fn grind_route(&self, map: MapKey, state: &GameState) -> Option<Route> {
        if self
            .grind_started
            .is_some_and(|start| self.frame.saturating_sub(start) > MAX_GRIND_FRAMES)
        {
            return None;
        }
        let field = self.game.field();
        let context = field.story_context();
        let here = (map.group, map.area_id);
        let here_cleared = field.live_enemies().is_empty();
        story_plan::plan_with(
            context.triggers,
            map,
            &self.skip,
            |activation| story_plan::gate_passes(&context, activation, state),
            |area| story_plan::transits_in_area(&context, state, area.0, area.1),
            |area| {
                if area == here && here_cleared {
                    return Vec::new();
                }
                field
                    .enemy_spawns(area.0, area.1, state)
                    .into_iter()
                    .enumerate()
                    .map(|(index, (x, y))| Objective {
                        key: TargetKey {
                            group: area.0,
                            area_id: area.1,
                            kind: TargetKind::Zone,
                            index: GRIND_KEY_BASE + index,
                        },
                        package: None,
                        bytecode: None,
                        sets: Vec::new(),
                        bounds: Rect::new(x, y, x + 16, y + 16),
                        fight: None,
                    })
                    .collect()
            },
        )
    }

    /// The boxes of the current area's zones whose gate passes now.
    fn live_zone_rects(&self) -> Vec<(i32, i32, i32, i32)> {
        let field = self.game.field();
        let key = field.map_key();
        let context = field.story_context();
        let state = field.live_state();
        context
            .zones
            .zones(key.group, key.area_id)
            .iter()
            .filter(|zone| story_plan::gate_passes(&context, zone.activation, &state))
            .map(|zone| {
                (
                    i32::from(zone.anchor.0),
                    i32::from(zone.anchor.1),
                    i32::from(zone.box_end.0),
                    i32::from(zone.box_end.1),
                )
            })
            .collect()
    }

    /// True when `point` is inside a zone of the current area whose gate passes now.
    fn in_live_zone(&self, point: (i32, i32)) -> bool {
        let field = self.game.field();
        let key = field.map_key();
        let context = field.story_context();
        let state = field.live_state();
        context
            .zones
            .zones(key.group, key.area_id)
            .iter()
            .any(|zone| {
                zone.contains(point.0, point.1)
                    && story_plan::gate_passes(&context, zone.activation, &state)
            })
    }

    /// No objective is reachable on foot from here. The harness records the blocker and teleports
    /// to the objective whose flag is lowest (the earliest in the story), so the run can go on and
    /// find the next blocker. Stops when nothing is left or the teleport budget is spent.
    fn lost_route(&mut self, state: &GameState, cause: String) -> Result<(), Stop> {
        let target = if self.teleports < MAX_TELEPORTS {
            self.objective_anywhere(state)
        } else {
            None
        };
        let Some((objective, group, area)) = target else {
            return Err(self.blocked("no_route", cause));
        };
        self.event("no_route", false, None, None, cause);
        let position = (objective.bounds.x0, objective.bounds.y0);
        if let Err(error) = self.game.field_mut().script_warp(group, area, 0, position) {
            return Err(self.blocked("tick_error", format!("teleport failed: {error}")));
        }
        self.teleports += 1;
        self.route_key = None;
        self.generation += 1;
        self.route = None;
        self.pursuit = None;
        let cause = format!(
            "teleported to group {group} area {area} at ({}, {}) for the objective that sets flag {:?}",
            position.0, position.1, objective.sets
        );
        self.event("teleport", true, None, Some(objective.key), cause);
        Ok(())
    }

    /// The lowest-flag objective in any area, with its map (group, area).
    fn objective_anywhere(&self, state: &GameState) -> Option<(Objective, u8, u8)> {
        let field = self.game.field();
        let context = field.story_context();
        let mut best: Option<(u16, Objective, u8, u8)> = None;
        for group in 0..=u8::MAX {
            for area in 0..=u8::MAX {
                for objective in story_plan::objectives_in_area(&context, state, group, area) {
                    if self.skip.contains(&objective.key)
                        || !story_plan::within_goal(&objective, self.goal_flag)
                    {
                        continue;
                    }
                    let Some(flag) = objective.sets.iter().copied().min() else {
                        continue;
                    };
                    if best.as_ref().is_none_or(|(lowest, ..)| flag < *lowest) {
                        best = Some((flag, objective, group, area));
                    }
                }
            }
        }
        best.map(|(_, objective, group, area)| (objective, group, area))
    }

    fn plan(&self, map: MapKey, state: &GameState) -> Option<Route> {
        let field = self.game.field();
        let context = field.story_context();
        story_plan::plan_route(&context, state, map, &self.skip, self.goal_flag)
    }

    /// Picks the goal the route needs next: its first exit, or the nearest of its objectives on
    /// this area. `None` when there is nothing to walk to right now (the route is replanned).
    fn start_pursuit(&mut self) -> Result<Option<Pursuit>, Stop> {
        let Some(route) = self.route.clone() else {
            return Ok(None);
        };
        let collision = self.game.field().collision_bitmap().to_vec();
        let position = self.game.field().player_pixels();
        let candidates: Vec<Goal> = match route.hops.first() {
            Some(hop) => vec![Goal::Exit(hop.clone())],
            None => route
                .objectives
                .iter()
                .cloned()
                .map(Goal::Objective)
                .collect(),
        };
        let mut best: Option<(Vec<(i32, i32)>, Goal)> = None;
        for goal in candidates {
            let avoid = BTreeSet::new();
            let path = find_path(&collision, position, HITBOX, &avoid, |point| {
                goal_reached(&goal, point)
            });
            if let Some(path) = path
                && best
                    .as_ref()
                    .is_none_or(|(current, _)| path.len() < current.len())
            {
                best = Some((path, goal));
            }
        }
        match best {
            Some((path, goal)) => {
                self.blocked_wait = 0;
                Ok(Some(Pursuit {
                    goal,
                    path,
                    avoid: BTreeSet::new(),
                    walk_stuck: 0,
                    last_position: position,
                    started: self.frame,
                    phase: Phase::Walk,
                    facings: [0, 1, 2, 3],
                }))
            }
            None => {
                if self.game.field().has_wandering_objects()
                    && self.blocked_wait < BLOCKED_WAIT_FRAMES
                {
                    self.blocked_wait += 1;
                    return Ok(None);
                }
                self.blocked_wait = 0;
                // A walking NPC may block the way (the (1, 3) door guard): talk to him before an exit is
                // judged unwalkable.
                if let Some(pursuit) = self.npc_pursuit(position, &collision) {
                    return Ok(Some(pursuit));
                }
                // An exit whose box cannot be reached on foot from here is not a route in the original
                // either (the (1, 3) south pocket, docs/re/story-harness.md): skip it and replan.
                if let Some(hop) = route.hops.first() {
                    let key = hop.key;
                    self.skip.insert(key);
                    self.route = None;
                    self.route_key = None;
                    self.generation += 1;
                    self.event(
                        "unwalkable_exit",
                        true,
                        None,
                        Some(key),
                        format!("no walkable path to the exit from {position:?}; replanned"),
                    );
                    return Ok(None);
                }
                let goal = match route.objectives.first() {
                    Some(objective) => Goal::Objective(objective.clone()),
                    None => return Ok(None),
                };
                self.fail_walk(
                    goal,
                    format!("no walkable path to the goal (from {position:?})"),
                )?;
                Ok(None)
            }
        }
    }

    /// The first walking talk NPC of the area that the harness has not talked to, and whose front box
    /// is reachable on foot: the walk to him (its talk starts from the front box, as a talk objective).
    fn npc_pursuit(&mut self, position: (i32, i32), collision: &[u8]) -> Option<Pursuit> {
        let map = self.game.field().map_key();
        for (index, bounds, package) in self.game.field().walking_talk_triggers() {
            let key = TargetKey {
                group: map.group,
                area_id: map.area_id,
                kind: TargetKind::Talk,
                index,
            };
            if self.npc_talks.contains(&key) || self.skip.contains(&key) {
                continue;
            }
            let goal = Goal::Objective(Objective {
                key,
                package: Some(package),
                bytecode: None,
                sets: Vec::new(),
                bounds,
                fight: None,
            });
            let path = find_path(collision, position, HITBOX, &BTreeSet::new(), |point| {
                goal_reached(&goal, point)
            })?;
            self.npc_talks.insert(key);
            self.event(
                "npc_talk",
                true,
                Some(package),
                Some(key),
                format!("no exit is walkable yet; talking to the walking NPC at {bounds:?} first"),
            );
            return Some(Pursuit {
                goal,
                path,
                avoid: BTreeSet::new(),
                walk_stuck: 0,
                last_position: position,
                started: self.frame,
                phase: Phase::Walk,
                facings: [0, 1, 2, 3],
            });
        }
        None
    }

    /// One frame of the walk to the goal, or of the engagement once it is reached.
    fn run_pursuit(&mut self) -> Result<u16, Stop> {
        let Some(mut pursuit) = self.pursuit.take() else {
            return Ok(0);
        };
        let position = self.game.field().player_pixels();
        if self.frame.saturating_sub(pursuit.started) > self.objective_frames {
            let cause = format!(
                "walk did not reach the goal in {} frames (stopped at {}, {}; {} path points left; next {:?})",
                self.objective_frames,
                position.0,
                position.1,
                pursuit.path.len(),
                pursuit.path.iter().take(4).collect::<Vec<_>>()
            );
            return self.fail_walk(pursuit.goal, cause).map(|()| 0);
        }
        let bits = match pursuit.phase {
            Phase::Walk => {
                while pursuit.path.first().is_some_and(|node| {
                    (node.0 - position.0).abs() <= 2 && (node.1 - position.1).abs() <= 2
                }) {
                    pursuit.path.remove(0);
                }
                match pursuit.path.first().copied() {
                    Some(node) => {
                        if position == pursuit.last_position {
                            pursuit.walk_stuck += 1;
                        } else {
                            pursuit.walk_stuck = 0;
                            pursuit.last_position = position;
                        }
                        if pursuit.walk_stuck > WALK_STUCK_FRAMES {
                            pursuit.avoid.insert(node);
                            pursuit.walk_stuck = 0;
                            let replanned = self.replan(&pursuit.goal, position, &pursuit.avoid);
                            match replanned {
                                Some(path) => pursuit.path = path,
                                None => {
                                    let goal = pursuit.goal.clone();
                                    return self
                                        .fail_walk(goal, "the walk is blocked".to_string())
                                        .map(|()| 0);
                                }
                            }
                            self.pursuit = Some(pursuit);
                            return Ok(0);
                        }
                        step_bits(position, node)
                    }
                    None => {
                        pursuit.facings = engage_order(&pursuit.goal, position);
                        pursuit.phase = self.arrived_phase(&pursuit.goal);
                        self.pursuit = Some(pursuit);
                        return Ok(0);
                    }
                }
            }
            Phase::Engage { attempt, timer } => {
                // The talk started (its package is the goal's): the talk is the engagement. The cutscene
                // runs it; the goal is not judged by flags (a walking NPC sets none).
                if let Goal::Objective(objective) = &pursuit.goal
                    && objective.package.is_some()
                    && self.cutscene_opened.is_some_and(|(package, frame)| {
                        Some(package) == objective.package && frame >= pursuit.started
                    })
                {
                    return Ok(0);
                }
                if usize::from(attempt) >= DIRECTIONS.len() {
                    let goal = pursuit.goal.clone();
                    let cause = "the talk trigger did not start facing any way".to_string();
                    return self.fail_walk(goal, cause).map(|()| 0);
                }
                let facing = pursuit.facings[usize::from(attempt)];
                let (bits, next) = if timer < FACE_FRAMES {
                    (
                        DIRECTIONS[facing].mask(),
                        Phase::Engage {
                            attempt,
                            timer: timer + 1,
                        },
                    )
                } else if timer == FACE_FRAMES {
                    (
                        GameButton::A.mask(),
                        Phase::Engage {
                            attempt,
                            timer: timer + 1,
                        },
                    )
                } else if timer < FACE_FRAMES + 1 + ENGAGE_WAIT {
                    (
                        0,
                        Phase::Engage {
                            attempt,
                            timer: timer + 1,
                        },
                    )
                } else {
                    (
                        0,
                        Phase::Engage {
                            attempt: attempt + 1,
                            timer: 0,
                        },
                    )
                };
                pursuit.phase = next;
                bits
            }
            Phase::Zone { timer } => {
                if timer >= ZONE_WAIT {
                    let goal = pursuit.goal.clone();
                    let cause = "the zone did not fire while the player stood in it".to_string();
                    return self.fail_walk(goal, cause).map(|()| 0);
                }
                pursuit.phase = Phase::Zone { timer: timer + 1 };
                // A bytecode zone runs on an A press inside its box (confirmed in the emulator), and a
                // package zone on entry, so the harness presses A every few frames while it waits.
                if timer % ZONE_PRESS_PERIOD == 0 {
                    GameButton::A.mask()
                } else {
                    0
                }
            }
            Phase::Exit { candidate, timer } => {
                let Goal::Exit(hop) = &pursuit.goal else {
                    self.pursuit = Some(pursuit);
                    return Ok(0);
                };
                let masks = exit_masks(hop);
                if usize::from(candidate) >= masks.len() {
                    let goal = pursuit.goal.clone();
                    let cause = "the exit did not fire for any button".to_string();
                    return self.fail_walk(goal, cause).map(|()| 0);
                }
                let mask = masks[usize::from(candidate)];
                let (bits, next) = if timer < EXIT_WAIT {
                    (
                        mask,
                        Phase::Exit {
                            candidate,
                            timer: timer + 1,
                        },
                    )
                } else {
                    (
                        0,
                        Phase::Exit {
                            candidate: candidate + 1,
                            timer: 0,
                        },
                    )
                };
                pursuit.phase = next;
                bits
            }
        };
        self.pursuit = Some(pursuit);
        Ok(bits)
    }

    fn arrived_phase(&self, goal: &Goal) -> Phase {
        match goal {
            // A transit zone is a zone: the harness waits in its box for it to run.
            Goal::Exit(hop) if hop.key.kind == TargetKind::Zone => Phase::Zone { timer: 0 },
            // A talk transit is engaged from its front box, as a talk objective is.
            Goal::Exit(hop) if hop.key.kind == TargetKind::Talk => Phase::Engage {
                attempt: 0,
                timer: 0,
            },
            Goal::Exit(_) => Phase::Exit {
                candidate: 0,
                timer: 0,
            },
            Goal::Objective(objective) => match objective.key.kind {
                TargetKind::Talk => Phase::Engage {
                    attempt: 0,
                    timer: 0,
                },
                TargetKind::Zone | TargetKind::Exit => Phase::Zone { timer: 0 },
            },
        }
    }

    fn replan(
        &self,
        goal: &Goal,
        position: (i32, i32),
        avoid: &BTreeSet<(i32, i32)>,
    ) -> Option<Vec<(i32, i32)>> {
        let collision = self.game.field().collision_bitmap();
        find_path(collision, position, HITBOX, avoid, |point| {
            goal_reached(goal, point)
        })
    }

    /// A walk to `goal` failed. The first failure teleports the player to the goal's place (logged,
    /// recovered); the second skips the trigger (logged as unreachable).
    fn fail_walk(&mut self, goal: Goal, cause: String) -> Result<(), Stop> {
        let key = goal.key();
        let count = self.failures.entry(key).or_insert(0);
        *count += 1;
        let attempts = *count;
        self.event("walk_failed", false, None, Some(key), cause.clone());
        self.route = None;
        self.route_key = None;
        self.generation += 1;
        self.pursuit = None;
        if attempts >= 2 {
            self.skip.insert(key);
            self.event(
                "unreachable",
                false,
                None,
                Some(key),
                "the trigger did not fire after a teleport; skipped".to_string(),
            );
            return Ok(());
        }
        let (group, area, selector, position) = match &goal {
            Goal::Exit(hop) => (
                hop.destination.group,
                hop.destination.area_id,
                hop.destination.selector,
                hop.position,
            ),
            Goal::Objective(objective) => {
                let current = self.game.field().map_key();
                let selector = if (current.group, current.area_id) == (key.group, key.area_id) {
                    current.selector
                } else {
                    0
                };
                (
                    key.group,
                    key.area_id,
                    selector,
                    (objective.bounds.x0, objective.bounds.y0),
                )
            }
        };
        if let Err(error) = self
            .game
            .field_mut()
            .script_warp(group, area, selector, position)
        {
            return Err(self.blocked("tick_error", format!("teleport failed: {error}")));
        }
        self.teleports += 1;
        let cause = format!(
            "teleported to group {group} area {area} at ({}, {}) after the walk failed: {cause}",
            position.0, position.1
        );
        self.event("teleport", true, None, Some(key), cause);
        Ok(())
    }

    fn report(&self, stop: &Stop) -> Result<Report, Box<dyn Error>> {
        let state = self.game.field().live_state();
        let journal = journal_from_flags(&state.flags);
        let flags = flags_set(&state);
        let gained = flags
            .iter()
            .copied()
            .filter(|flag| !self.flags_at_start.contains(flag))
            .collect();
        let first_blocker = self
            .events
            .iter()
            .find(|event| BLOCKING_KINDS.contains(&event.kind))
            .cloned();
        let outcome = match stop {
            Stop::Credits => "credits",
            Stop::SagaComplete => "saga_complete",
            Stop::Blocked => "blocked",
            Stop::Budget => "budget",
        };
        Ok(Report {
            format: "story-harness-1",
            start: self.start.clone(),
            outcome: outcome.to_string(),
            frames: self.frame,
            final_map: self.current_map(),
            final_screen: format!("{:?}", self.game.screen()),
            maps_visited: self.maps.clone(),
            flags_set: flags,
            flags_gained: gained,
            journal_goals: journal.goals,
            journal_completed: journal.completed,
            teleports: self.teleports,
            first_blocker,
            events: self.events.clone(),
        })
    }
}

/// The exit buttons to try: the trigger's own mask first, then the four directions.
fn exit_masks(hop: &Hop) -> Vec<u16> {
    let mut masks: Vec<u16> = hop.mask.map(u16::from).into_iter().collect();
    for direction in DIRECTIONS {
        if !masks.contains(&direction.mask()) {
            masks.push(direction.mask());
        }
    }
    masks
}

/// The facings a talk engagement tries from `position`: the ones whose front box reaches the goal come
/// first, in the order of `DIRECTIONS`, so a walking NPC blocking the box is faced at once (a press
/// that moves the player away from the box would not start the talk).
fn engage_order(goal: &Goal, position: (i32, i32)) -> [usize; 4] {
    let reaches = |facing: usize| {
        let facing = u8::try_from(facing).unwrap_or(0);
        front_point(position, facing).is_some_and(|front| match goal {
            Goal::Exit(hop) => front.overlaps(Rect::new(
                i32::from(hop.anchor.0),
                i32::from(hop.anchor.1),
                i32::from(hop.box_end.0),
                i32::from(hop.box_end.1),
            )),
            Goal::Objective(objective) => front.overlaps(objective.bounds),
        })
    };
    let mut order = [0, 1, 2, 3];
    order.sort_by_key(|&facing| !reaches(facing));
    order
}

/// Whether a grid point is a place the goal is done from: inside an exit's box, inside a zone's box,
/// or a point from which a talk trigger's front box overlaps it.
fn goal_reached(goal: &Goal, point: (i32, i32)) -> bool {
    match goal {
        Goal::Exit(hop) if hop.key.kind == TargetKind::Talk => {
            (0..DIRECTIONS.len()).any(|facing| {
                let facing = u8::try_from(facing).unwrap_or(0);
                let rect = Rect::new(
                    i32::from(hop.anchor.0),
                    i32::from(hop.anchor.1),
                    i32::from(hop.box_end.0),
                    i32::from(hop.box_end.1),
                );
                front_point(point, facing).is_some_and(|front| front.overlaps(rect))
            })
        }
        Goal::Exit(hop) => inside_box(hop.anchor, hop.box_end, point.0, point.1),
        Goal::Objective(objective) => match objective.key.kind {
            TargetKind::Zone => in_rect(objective.bounds, point),
            TargetKind::Talk | TargetKind::Exit => (0..DIRECTIONS.len()).any(|facing| {
                let facing = u8::try_from(facing).unwrap_or(0);
                front_point(point, facing).is_some_and(|front| front.overlaps(objective.bounds))
            }),
        },
    }
}

fn target_name(key: TargetKey) -> String {
    format!(
        "group {} area {} {:?} {}",
        key.group, key.area_id, key.kind, key.index
    )
}

fn markdown(report: &Report) -> String {
    let mut text = String::new();
    text.push_str("# Story harness report\n\n");
    text.push_str(&format!("- Start: {}.\n", report.start));
    text.push_str(&format!(
        "- Outcome: {} after {} frames (final map {:?}, screen {}).\n",
        report.outcome, report.frames, report.final_map, report.final_screen
    ));
    match &report.first_blocker {
        Some(event) => text.push_str(&format!(
            "- First blocker: {} at frame {} on map {:?}: {}.\n",
            event.kind, event.frame, event.map, event.cause
        )),
        None => text.push_str("- First blocker: none.\n"),
    }
    text.push_str(&format!(
        "- Flags set: {} ({} gained in the run).\n",
        report.flags_set.len(),
        report.flags_gained.len()
    ));
    text.push_str(&format!(
        "- Journal: goals {:?}, completed {:?}.\n",
        report.journal_goals, report.journal_completed
    ));
    text.push_str(&format!("- Teleports: {}.\n", report.teleports));
    text.push_str(&format!(
        "- Maps visited: {}.\n\n",
        report.maps_visited.len()
    ));
    text.push_str("## Events\n\n");
    for event in &report.events {
        text.push_str(&format!(
            "- frame {} `{}`{} map {:?}{}: {}\n",
            event.frame,
            event.kind,
            if event.recovered { " (recovered)" } else { "" },
            event.map,
            event
                .target
                .as_ref()
                .map_or_else(String::new, |target| format!(" [{target}]")),
            event.cause
        ));
    }
    text
}
