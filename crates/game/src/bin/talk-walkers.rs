//! Derives the talk NPCs' own-slot actor commands from the talk packages, and reports which NPCs walk.
//!
//! Every talk trigger with a sprite slot (resource id 10 and up) names its NPC's actor slot. Its
//! package runs as a dry run from New Game, once per assignment of the flags its runs test
//! (`story_plan::package_branches`: the story host, menus answered by default, A pressed to advance
//! text), and each actor command it appends to that slot is recorded. A trigger whose package sends a moving accessor (`interaction::MOVING_ACCESSORS`) to
//! its own slot walks its NPC; the original does the same (`docs/re/story-harness.md`).
//!
//! Usage: talk-walkers [--assets DIR] [--write] [--package ID]
//!
//! Without `--write` the report is printed. With `--write` the derived triggers are written to
//! `DIR/content/talk-walkers.json`, which `TalkTable::load` reads. `--package ID` prints every actor
//! command and fault of one package's dry run instead, for checking a single NPC.

use buus_formats::combat::CombatTables;
use buus_formats::game_state::GameState;
use buus_formats::interaction::{
    MANIFEST_NAME, MOVING_ACCESSORS, OwnCommand, TalkTable, WALKERS_NAME, WalkerRecord, WalkersFile,
};
use buus_formats::story_plan::{self, ActorCall};
use buus_fury_pc::field_screen::FieldScene;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

const USAGE: &str = "usage: talk-walkers [--assets DIR] [--write] [--package ID]";

/// The lowest resource id that names a sprite profile (and so an NPC's own slot).
const NPC_SLOT_MIN: u16 = 10;

const FORMAT: &str = "talk-walkers-1";
const SOURCE: &str = "story_plan::package_branches from New Game (each branch of the flag tests); actor commands whose slot is the trigger's resource id";

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = parse_args(&args)?;
    let content = options.assets.join("content");
    let talk = TalkTable::from_json(&fs::read_to_string(content.join(MANIFEST_NAME))?)?;
    let combat = CombatTables::from_json(&fs::read(content.join("combat.json"))?)?;
    let state = GameState::new_game(&combat)?;
    let field = FieldScene::load(&options.assets)?;
    let context = field.story_context();
    if let Some(package) = options.package {
        return print_package(&context, &state, &talk, package);
    }

    let mut candidates = 0usize;
    let mut unfinished = Vec::new();
    let mut records = Vec::new();
    for ((group, area_id), trigger) in talk.all_boxes() {
        let Some(resource_id) = trigger.resource_id.filter(|id| *id >= NPC_SLOT_MIN) else {
            continue;
        };
        candidates += 1;
        let search = story_plan::package_branches(&context, &state, trigger.package);
        if search.unfinished > 0 || search.truncated {
            unfinished.push((
                group,
                area_id,
                trigger.package,
                search.unfinished,
                search.truncated,
            ));
        }
        let own: Vec<OwnCommand> = search
            .actor_calls
            .iter()
            .filter(|call| call.slot == i32::from(resource_id))
            .map(own_command)
            .collect();
        if own.is_empty() {
            continue;
        }
        records.push(WalkerRecord {
            group,
            area_id,
            list_index: trigger.list_index,
            package: trigger.package,
            resource_id,
            commands: own,
        });
    }

    let walkers: Vec<&WalkerRecord> = records
        .iter()
        .filter(|record| {
            record
                .commands
                .iter()
                .any(|command| MOVING_ACCESSORS.contains(&command.accessor))
        })
        .collect();
    println!("talk NPCs (resource id >= {NPC_SLOT_MIN}): {candidates}");
    println!(
        "packages that send an actor command to their own slot: {}",
        records.len()
    );
    println!(
        "walking NPCs (a moving accessor to their own slot): {}",
        walkers.len()
    );
    println!(
        "packages with unfinished runs or truncated branch search: {}",
        unfinished.len()
    );
    for record in &walkers {
        let accessors: Vec<String> = record
            .commands
            .iter()
            .map(|command| command.accessor.to_string())
            .collect();
        println!(
            "walk area ({}, {}) list {} package {} slot {}: accessors {}",
            record.group,
            record.area_id,
            record.list_index,
            record.package,
            record.resource_id,
            accessors.join(" ")
        );
    }
    for (group, area_id, package, runs, truncated) in &unfinished {
        println!(
            "check: area ({group}, {area_id}) package {package}: {runs} unfinished runs, truncated {truncated}"
        );
    }

    if options.write {
        let file = WalkersFile {
            format: FORMAT.to_string(),
            source: SOURCE.to_string(),
            triggers: records,
        };
        let mut text = serde_json::to_string_pretty(&file)?;
        text.push('\n');
        fs::write(content.join(WALKERS_NAME), text)?;
        println!("wrote {}", content.join(WALKERS_NAME).display());
    }
    Ok(())
}

fn print_package(
    context: &story_plan::Context<'_>,
    state: &GameState,
    talk: &TalkTable,
    package: u16,
) -> Result<(), Box<dyn Error>> {
    let search = story_plan::package_branches(context, state, package);
    println!(
        "package {package}: {} runs over flags {:?}, unfinished {}, truncated {}",
        search.runs, search.flags, search.unfinished, search.truncated
    );
    for ((group, area_id), trigger) in talk
        .all_boxes()
        .filter(|(_, trigger)| trigger.package == package)
    {
        println!(
            "talk box area ({group}, {area_id}) list {} resource {:?} rect {:?}",
            trigger.list_index, trigger.resource_id, trigger.rect
        );
    }
    for call in &search.actor_calls {
        println!(
            "actor {} slot {} values {:?}",
            call.accessor, call.slot, call.values
        );
    }
    Ok(())
}

fn own_command(call: &ActorCall) -> OwnCommand {
    OwnCommand {
        accessor: call.accessor,
        values: call.values.clone(),
    }
}

struct Options {
    assets: PathBuf,
    write: bool,
    package: Option<u16>,
}

fn parse_args(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let mut options = Options {
        assets: PathBuf::from("assets"),
        write: false,
        package: None,
    };
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--assets" => {
                let value = rest.next().ok_or("--assets needs a directory")?;
                options.assets = PathBuf::from(value);
            }
            "--write" => options.write = true,
            "--package" => {
                let value = rest.next().ok_or("--package needs an id")?;
                options.package = Some(value.parse()?);
            }
            other => return Err(format!("unknown argument {other:?}\n{USAGE}").into()),
        }
    }
    Ok(options)
}
