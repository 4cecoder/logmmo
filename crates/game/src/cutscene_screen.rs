//! Cutscenes: a sequence (`buus_formats::sequence`) runs over the field, showing its text boxes,
//! and the field takes over when it ends. New Game plays the opening sequence first.
//!
//! From the original: the text panel (160 x 64 at (8, 88)) and the portrait (64 x 64 at
//! (168, 88)), from the OAM at the first opening box; the 155 portraits in `assets/portraits`.
//!
//! Script records run through `buus_formats::story::SequenceScripts` against a copy of the field's
//! game state: their warps move the field behind the text (a (0, 0) warp keeps the map's default
//! start), songs and sound effects play, and flag changes return to the field when the sequence
//! ends. The story events of a frame go to the field (`FieldScene::apply_script_event`): actor and
//! object commands (accessors 60-107 and 98-105) join the lists of the field's objects and players,
//! which the field steps every frame, also after the script ends (`script_actors`). A spawn
//! (accessor 119) puts the field on its area at its position, and a camera pan (accessor 50) moves
//! the camera. The script waits for a camera pan and for the command lists (accessor 58) while
//! they are busy. Accessor 120 fades the frame to black and accessor 121 fades it back in (`Fade`);
//! the script waits for each fade's frames. Nested packages' choices and unknown commands are not
//! acted on yet.
//!
//! Not yet from the original: the
//! panel is a plain fill (its frame tiles are not extracted); and the reveal rate, lines per page, and
//! wrap width are the placeholders in `buus_formats::dialogue`. Each box's portrait follows the
//! record's mode byte (`buus_formats::dialogue::face_for_mode`); mode 0 shows no portrait.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::Path;

use bevy::ecs::message::MessageWriter;
use bevy::prelude::{Assets, Image, Res, ResMut, Resource};
use buus_formats::bytecode::ZONE_PROGRAM_PACKAGE;
use buus_formats::choice::{ChoiceLine, ChoiceMenu};
use buus_formats::combat::CombatTables;
use buus_formats::dialogue::{
    BOX_X, BOX_Y, CLOSE_TICKS, DialogueView, OPEN_TICKS, PORTRAIT_SIZE, PORTRAIT_X, PortraitTable,
    TEXT_PANEL_HEIGHT, TEXT_PANEL_WIDTH,
};
use buus_formats::game_state::GameState;
use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use buus_formats::input::GameInput;
use buus_formats::items::ItemTable;
use buus_formats::minigame::WatchThis;
use buus_formats::party::PlayerView;
use buus_formats::png::{bgr555_palette, decode_indexed_png};
use buus_formats::rng::GameRng;
use buus_formats::sequence::{
    RecordKind, SequenceEvent, SequenceHost, SequenceRunner, SequenceSet, SequenceStatus,
};
use buus_formats::shop::{ShopEntry, ShopMenu, VISIBLE_ROWS};
use buus_formats::story::{SequenceScripts, StoryEvent};
use buus_formats::supplies::SupplyTable;
use buus_formats::text::{Font, load_string_table, measure};
use buus_formats::title_card::card_pixels;

use crate::field_screen::FieldScene;
use crate::game_text::{
    ALIGN_CENTRE, ALIGN_LEFT, GameText, draw_ascii, draw_text, fill_rect, frame_from, put_pixel,
};
use crate::gameplay::GameImage;
use crate::menu_screen::RGBA_TEXT;
use crate::minigame_screen::{MinigameArt, draw_minigame};
use crate::player_input::PlayerInput;
use crate::screen::Screen;
use crate::sfx::PlaySfx;
use crate::soundtrack::Soundtrack;

/// The sequence the game runs first: the fixed start entry (`docs/re/dialogue.md`, "Sequences").
pub const OPENING_SEQUENCE: u16 = 4;

/// The level-up package (`0x0877C9E8`, `text/sequences.json` package 3): the "Level Up!" box and the
/// learned-technique lines. The field hands it over when a kill crosses a level threshold.
pub const LEVEL_UP_SEQUENCE: u16 = 3;
/// Ticks after the New Game press (the press is tick 0) before the screen starts its fade. Confirmed
/// from the emulator: the press at frame 1060 is followed by the first dimmed frame at 1068.
pub const OPENING_FADE_TICK: u32 = 8;
/// Ticks the opening fades from the save select to black. Confirmed: the mean brightness falls
/// linearly from 31 at frame 1068 to 0 at frame 1128.
pub const OPENING_FADE_TICKS: i32 = 60;
/// Tick of the first sequence step after the New Game press. Confirmed: the first box character is
/// drawn at frame 1159, after a black hold from 1128 to 1158 (about 30 ticks).
/// The first warp's `Wait::Modal` costs one tick (`WARP_*`), so the lead-in is one tick shorter than the
/// box's tick 99 and the first box still starts at tick 99 (frame 1159).
pub const OPENING_RUN_TICK: u32 = 98;
/// A fade warp (command 114) fades the screen out over `WARP_FADE_OUT_TICKS` (measured on the second
/// warp of the opening: the battle backdrop goes from 100 to 0 between frames 1480 and 1540, the
/// lead-in's length). The first warp's fade is over black, so it is not visible.
pub const WARP_FADE_OUT_TICKS: i32 = 60;
/// Tick from the warp at which the fade up starts: the fade out, then 17 ticks of black. Measured:
/// black from frame 1230 to 1306 after the first warp, and from 1540 to 1559 after the second.
pub const WARP_BLACK_TICKS: u32 = 77;
/// Ticks of the fade up from black after a fade warp. Measured: 1307 to 1322 (16 steps), and 1560 to
/// 1575 after the second warp.
pub const WARP_FADE_IN_TICKS: i32 = 16;
/// Ticks from the warp to the next record's box (fade out, black, fade up, then about six ticks).
/// Measured: the Gohan box is first drawn at frame 1329, 99 ticks after the warp at 1230; the next
/// box after the second warp is first drawn at 1579, 99 ticks after 1480.
pub const WARP_RESUME_TICKS: u32 = 99;
pub const TEXT_INSET: i32 = 9;
pub const LINE_HEIGHT: i32 = 13;
/// `draw_text` places glyphs this far below the y it is given (measured on a rendered frame).
pub const GLYPH_DROP: i32 = 10;
/// Narration rows the frame holds (`dialogue::LINES_PER_PAGE`).
const BOX_ROWS: usize = 4;
/// Narration boxes (no portrait) are centred at the top of the screen. Measured on the Previously box
/// (emulator frame 1209): the frame spans x 40 to 199 and y 8 to 71.
const NARRATION_BOX_X: i32 = 40;
const NARRATION_BOX_Y: i32 = 8;
/// The frame's colours from the outside in (measured on the Previously box): orange, yellow, then
/// green. The original's sprite art is not extracted, so the ring uses these colours.
const BOX_RING: [[u8; 4]; 6] = [
    [168, 72, 0, 255],
    [248, 168, 0, 255],
    [248, 168, 0, 255],
    [248, 208, 0, 255],
    [0, 72, 0, 255],
    [0, 112, 0, 255],
];
/// The box's interior is black in the original (measured).
const RGBA_INTERIOR: [u8; 4] = [0, 0, 0, 255];
/// Narration rows: pitch 14 (rows at 20, 34 and 48 on the Previously box). The block is centred in the
/// frame (measured: three rows, cap top 12 below the top edge, frame 1209). `GLYPH_CAP` is the draw
/// origin's distance to the cap top on this font (measured).
const TEXT_PITCH: i32 = 14;
const GLYPH_CAP: i32 = 14;
/// Talk rows (a box with a portrait, measured on the King Kai box at frame 6000): left aligned at
/// `TALK_INSET` from the frame's left edge, cap top `TALK_CAP_TOP` below the top edge, pitch
/// `TALK_PITCH`, three rows (a fourth would pass the frame's bottom edge).
const TALK_INSET: i32 = 8;
const TALK_CAP_TOP: i32 = 6;
const TALK_PITCH: i32 = 14;
const TALK_ROWS: usize = 3;
/// The choice menu's first line sits this far below the panel's top, and its items are indented
/// this far.
const CHOICE_FIRST_LINE: i32 = 8;
const CHOICE_ITEM_INDENT: i32 = 24;
const CHOICE_CURSOR: &str = ">";
const CHOICE_CURSOR_OFFSET: i32 = 12;
/// The shop's list box (inferred placement; the original's box is not read). Its rows start where the
/// cursor sprite's rows start (`0x08031E47`, `y = 23 + 16 * row`, `x = 20`).
const SHOP_CURSOR: &str = ">";
/// Palette white: the title cards' glyph colour (`(248, 248, 248)` in the emulator frame).
const RGBA_TITLE: [u8; 4] = [248, 248, 248, 255];
const RGBA_BORDER: [u8; 4] = [200, 200, 232, 255];

/// One decoded 64 x 64 portrait as RGBA (index 0 transparent).
type Portrait = Vec<[u8; 4]>;

/// A title card the script constructed (accessor 178): the string id `kind` centred on `(x, y)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct TitleCard {
    kind: i32,
    x: i32,
    y: i32,
}

/// The screen's brightness: `level` is `CLEAR` for the frame as drawn and 0 for black. Accessor 120
/// runs the palette snapshot scene (`0x08050714`, step `FUN_080177d2`): after `c` steps the level is
/// `CLEAR - CLEAR * c / v`. Accessor 121 runs the fade-in scene (`0x08002438`, step `FUN_08017806`):
/// after `c` steps it is `CLEAR * c / v`. Both take `v` steps, the quotient is the BIOS `Div`
/// (`0x08046E5C`, truncated), and each scene ends at `c = v`. Fade-out scales the palette it saved at
/// the push (`0x080176D6`); fade-in scales the ROM palette (`0x080070CC`). Both are linear in the level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Fade {
    direction: FadeDirection,
    frames: u32,
    elapsed: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FadeDirection {
    Out,
    In,
}

impl Fade {
    const CLEAR: i32 = 0x100;

    /// No fade: the frame is drawn as it is.
    const fn clear() -> Self {
        Self {
            direction: FadeDirection::In,
            frames: 0,
            elapsed: 0,
        }
    }

    /// Accessor 120: fades to black over `frames` steps (a count of zero or less is at once).
    fn fade_out(frames: i32) -> Self {
        Self {
            direction: FadeDirection::Out,
            frames: u32::try_from(frames).unwrap_or(0),
            elapsed: 0,
        }
    }

    /// Accessor 121: fades up from black over `frames` steps (a count of zero or less is at once).
    fn fade_in(frames: i32) -> Self {
        Self {
            direction: FadeDirection::In,
            frames: u32::try_from(frames).unwrap_or(0),
            elapsed: 0,
        }
    }

    fn level(&self) -> i32 {
        let ramp = if self.elapsed >= self.frames {
            Self::CLEAR
        } else {
            let scaled = i64::from(Self::CLEAR) * i64::from(self.elapsed) / i64::from(self.frames);
            i32::try_from(scaled).unwrap_or(Self::CLEAR)
        };
        match self.direction {
            FadeDirection::Out => Self::CLEAR - ramp,
            FadeDirection::In => ramp,
        }
    }

    fn step(&mut self) {
        self.elapsed = self.elapsed.saturating_add(1).min(self.frames);
    }
}

#[derive(Resource)]
pub struct CutsceneFlow {
    /// Loaded once and kept for the life of the program; runners borrow it.
    sequences: &'static SequenceSet,
    runner: Option<SequenceRunner<'static>>,
    host: Option<SequenceScripts<'static>>,
    portraits: BTreeMap<u8, Portrait>,
    faces: PortraitTable,
    items: ItemTable,
    /// The character table accessors 155 and 156 read (`assets/content/combat.json`).
    combat: CombatTables,
    /// The string table the `%s` conversions of kind 6 lines read (`assets/text/strings.json`).
    strings: Vec<Vec<u16>>,
    /// The fade the running sequence set (accessors 120 and 121).
    fade: Fade,
    /// The kind 3 choice menu on screen. Its selection is the host's accessor 24 word.
    choice: Option<ChoiceMenu>,
    /// The supply names and descriptions the shop's list shows (`assets/content/supplies.json`).
    supplies: SupplyTable,
    /// The title cards on screen. A warp or spawn clears them, and so does the sequence's end
    /// (inferred from the emulator: the card is gone when the next area is loaded).
    cards: Vec<TitleCard>,
    /// The accessor 167 minigame on screen (`buus_formats::minigame`). The script waits for its
    /// result, which `advance` gives to the host when the minigame ends.
    minigame: Option<WatchThis>,
    /// Record faults, unknown accessors and runner errors, kept after each sequence ends, for the
    /// story harness (`diagnostics`).
    diagnostics: Vec<String>,
    /// The minigame's panel, icons and palette (`assets/minigame`).
    minigame_art: MinigameArt,
    /// The values the minigame draws. Its source is not the field's generator (the original's is a
    /// global, not read here), so its seed is the default.
    minigame_rng: GameRng,
    /// Ticks since the New Game press while the opening waits to run (`OPENING_RUN_TICK`).
    lead_in: Option<u32>,
    /// Ticks since a fade warp (command 114), while its transition holds the script.
    warp: Option<u32>,
    /// The frame the lead-in fades from: the save select the New Game press came from (the GBA dims
    /// that image, not the field). None when the field is the backdrop.
    backdrop: Option<Vec<u8>>,
    /// True until the opening's first fade warp (package 4, entry 0). The lead-in already holds the
    /// black that warp shows (the first box is at frame 1159), so that warp does not hold again.
    opening_warp_pending: bool,
    /// Saved return map & player position pushed by `accessor 113` (`SetAreaFlag`, e.g. PKG 171
    /// Sprint Records Chalkboard) and restored by `accessor 117` (`RefreshArea` / `cmd_fade_unload`,
    /// BUG-0037).
    saved_return: Option<(buus_formats::field_view::MapKey, (i32, i32))>,
}

impl CutsceneFlow {
    /// Reads `text/sequences.json` from `assets`.
    ///
    /// # Errors
    /// Fails when the file is missing or malformed.
    /// Returns a pre-decoded 56x56 RGBA character portrait by portrait ID (`assets/portraits/NNN.png`).
    #[must_use]
    pub fn portrait(&self, index: u8) -> Option<&[[u8; 4]]> {
        self.portraits.get(&index).map(Vec::as_slice)
    }

    pub fn load(assets: &Path) -> Result<Self, Box<dyn Error>> {
        let json = fs::read_to_string(assets.join("text").join("sequences.json"))?;
        let sequences: &'static SequenceSet = Box::leak(Box::new(SequenceSet::from_json(&json)?));
        Ok(Self {
            sequences,
            runner: None,
            fade: Fade::clear(),
            choice: None,
            cards: Vec::new(),
            minigame: None,
            minigame_art: MinigameArt::load(
                &assets.join("minigame"),
                &assets.join("sprites").join("obj_palette.bgr555"),
            )?,
            minigame_rng: GameRng::default(),
            lead_in: None,
            diagnostics: Vec::new(),
            warp: None,
            opening_warp_pending: false,
            saved_return: None,
            backdrop: None,
            host: None,
            portraits: load_portraits(&assets.join("portraits"))?,
            items: ItemTable::load(&assets.join("content").join("items.json"))?,
            combat: CombatTables::from_json(&fs::read(
                assets.join("content").join("combat.json"),
            )?)?,
            strings: load_string_table(&assets.join("text").join("strings.json"))?,
            supplies: SupplyTable::load(&assets.join("content").join("supplies.json"))?,
            faces: PortraitTable::from_json(&fs::read_to_string(
                assets.join("portraits").join("portraits.json"),
            )?)?,
        })
    }

    /// Starts `package` with a copy of the game state its scripts read and write. Returns false
    /// when the package is not in the extracted set.
    pub fn start(&mut self, package: u16, state: GameState) -> bool {
        self.start_with(package, state, false)
    }

    /// Starts a package a press or an entry started (a talk, a package zone). Its first box is made
    /// `LEAD_TICKS` after that tick (`docs/re/dialogue.md`, the lead-in), unlike the other packages
    /// `start` runs.
    pub fn start_on_entry(&mut self, package: u16, state: GameState) -> bool {
        self.start_with(package, state, true)
    }

    fn start_with(&mut self, package: u16, state: GameState, lead: bool) -> bool {
        match SequenceRunner::new(self.sequences, package) {
            Ok(mut runner) => {
                runner.set_portraits(self.faces.clone());
                // The leader's character picks the expressions modes 1 to 6 select (dialogue.md).
                runner.set_leader(PlayerView::player_one(&state).character(&state));
                if lead {
                    runner.lead_next_box();
                }
                let mut host = SequenceScripts::new(self.sequences, state, package);
                host.set_items(self.items.clone());
                host.set_combat_tables(self.combat.clone());
                host.set_strings(self.strings.clone());
                self.begin(runner, host);
                true
            }
            Err(error) => {
                eprintln!("cutscene: cannot start sequence {package}: {error}");
                false
            }
        }
    }

    /// Starts the opening sequence after the New Game press: the screen fades out, holds black, and
    /// runs the sequence at `OPENING_RUN_TICK` (`docs/re/fidelity-opening.md`). Returns false when the
    /// package is not in the extracted set.
    pub fn start_opening(&mut self, state: GameState, backdrop: Option<Vec<u8>>) -> bool {
        let started = self.start(OPENING_SEQUENCE, state);
        if started {
            self.lead_in = Some(0);
            self.opening_warp_pending = true;
            self.backdrop = backdrop;
        }
        started
    }

    /// Starts a bytecode zone's program from `state`, the zone's entry state (`bytecode::run_program`
    /// says when a program cannot run inline). It runs as a sequence record does: its text boxes,
    /// choices, shops, waits and nested packages run on this screen, and the field resumes when the
    /// program ends (`docs/re/area-spawns.md`, section 7).
    pub fn start_program(&mut self, program: Vec<u8>, state: GameState) {
        let mut runner = SequenceRunner::for_program(self.sequences);
        runner.set_portraits(self.faces.clone());
        runner.set_leader(PlayerView::player_one(&state).character(&state));
        let mut host = SequenceScripts::new(self.sequences, state, ZONE_PROGRAM_PACKAGE);
        host.set_items(self.items.clone());
        host.set_combat_tables(self.combat.clone());
        host.set_strings(self.strings.clone());
        host.start(SequenceEvent::Script {
            index: 0,
            kind: RecordKind::Bytecode,
            program,
        });
        self.begin(runner, host);
    }

    fn begin(&mut self, runner: SequenceRunner<'static>, host: SequenceScripts<'static>) {
        self.runner = Some(runner);
        self.fade = Fade::clear();
        self.choice = None;
        self.minigame = None;
        self.cards.clear();
        self.host = Some(host);
    }

    /// The text box on screen, if the running sequence or program shows one.
    pub fn dialogue(&self) -> Option<DialogueView> {
        self.runner.as_ref()?.dialogue()
    }

    /// Whether a sequence or zone program is running on this screen.
    pub fn is_running(&self) -> bool {
        self.runner.is_some()
    }

    /// The package the running sequence is in, if one runs.
    pub fn package(&self) -> Option<u16> {
        self.runner.as_ref().map(SequenceRunner::package)
    }

    /// Whether a kind 3 choice menu waits for the player.
    pub fn choice_open(&self) -> bool {
        self.choice.is_some()
    }

    /// Whether a shop's list waits for the player.
    pub fn shop_open(&self) -> bool {
        self.host.as_ref().is_some_and(|host| host.shop().is_some())
    }

    /// Whether an accessor 167 minigame waits for the player.
    pub fn minigame_open(&self) -> bool {
        self.minigame.is_some()
    }

    /// The icon values the open minigame shows, in order.
    pub fn minigame_sequence(&self) -> Option<[u8; 5]> {
        self.minigame.as_ref().map(WatchThis::sequence)
    }

    /// The diagnostics so far: runner errors, record faults and unknown accessors, in order.
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }
}

pub fn tick_cutscene(
    input: Res<PlayerInput>,
    mut flow: ResMut<CutsceneFlow>,
    mut screen: ResMut<Screen>,
    mut field: ResMut<FieldScene>,
    mut soundtrack: ResMut<Soundtrack>,
    mut sfx: MessageWriter<PlaySfx>,
) {
    let (ended, effects) = advance(&mut flow, &mut field, &input);
    play_effects(effects, &mut soundtrack, &mut sfx);
    if ended {
        *screen = Screen::Field;
    }
}

/// Plays the songs and sound effects a cutscene frame started.
pub(crate) fn play_effects(
    effects: Vec<CutsceneEffect>,
    soundtrack: &mut Soundtrack,
    sfx: &mut MessageWriter<PlaySfx>,
) {
    for effect in effects {
        match effect {
            CutsceneEffect::Song(song) => soundtrack.wanted = Some(song),
            CutsceneEffect::Sfx(id) => {
                sfx.write(PlaySfx(id));
            }
        }
    }
}

/// What a frame of the sequence asks of the rest of the game.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CutsceneEffect {
    Song(usize),
    Sfx(usize),
}

/// Runs one frame of the running sequence over the field. Returns whether the sequence ended on
/// this frame (true when no sequence runs), and the songs and sound effects it started. When it
/// ends, its game state is the field's.
pub(crate) fn advance(
    flow: &mut CutsceneFlow,
    field: &mut FieldScene,
    input: &GameInput,
) -> (bool, Vec<CutsceneEffect>) {
    let mut effects = Vec::new();
    if let Some(elapsed) = flow.lead_in {
        let tick = elapsed + 1;
        if tick == OPENING_FADE_TICK {
            flow.fade = Fade::fade_out(OPENING_FADE_TICKS);
        }
        flow.fade.step();
        if tick < OPENING_RUN_TICK {
            flow.lead_in = Some(tick);
            return (false, effects);
        }
        flow.lead_in = None;
        flow.backdrop = None;
        flow.fade = Fade::clear();
    }
    if let Some(elapsed) = flow.warp {
        let elapsed = elapsed + 1;
        if elapsed == WARP_BLACK_TICKS {
            flow.fade = Fade::fade_in(WARP_FADE_IN_TICKS);
        }
        flow.warp = (elapsed < WARP_RESUME_TICKS).then_some(elapsed);
    }
    let (Some(runner), Some(host)) = (flow.runner.as_mut(), flow.host.as_mut()) else {
        return (true, Vec::new());
    };
    host.set_object_census(field.object_census());
    let ended = if let Some(minigame) = flow.minigame.as_mut() {
        // The minigame holds the record until its result (`docs/re/gameplay-scenes.md`): the
        // presses are the new button presses of this frame, and a win or loss answers accessor 167.
        minigame.step(input.gba_current_bits() & !input.gba_previous_bits());
        if let Some(outcome) = minigame.outcome() {
            host.answer_menu(outcome.selection());
            flow.minigame = None;
        }
        false
    } else if let Some(menu) = flow.choice.as_mut() {
        // The menu holds the record: Up/Down move, A selects, and B/Escape cancels (`-1`, GBA
        // `FUN_0800AE74`) so merchanting/dialogue prompts can always be exited cleanly on PC.
        let step = menu.step_cancelable(input);
        match step.reply {
            buus_formats::choice::ChoiceReply::Stay => {
                host.set_choice_selection(menu.selected());
            }
            buus_formats::choice::ChoiceReply::Selected(index) => {
                host.set_choice_selection(index);
                host.answer_choice();
                flow.choice = None;
            }
            buus_formats::choice::ChoiceReply::Cancelled => {
                host.set_choice_word(buus_formats::choice::CHOICE_CANCELLED_WORD);
                host.answer_choice();
                flow.choice = None;
            }
        }
        if let Some(sound) = step.sound
            && let Ok(index) = usize::try_from(sound.bank_index())
        {
            effects.push(CutsceneEffect::Sfx(index));
        }
        false
    } else if host.shop().is_some() {
        // The shop's list holds the record until B closes it: the player buys and moves the cursor.
        if let Some(step) = host.shop_step(input)
            && let Some(sound) = step.sound
        {
            effects.push(CutsceneEffect::Sfx(sound));
        }
        false
    } else {
        host.set_press_edges(input.gba_current_bits() & !input.gba_previous_bits());
        // The positions and the collision are the field's as this step begins: a read in this step sees them.
        host.set_collision(field.collision_bitmap().to_vec());
        host.set_actor_positions(field.script_positions());
        host.set_transformed(field.transformation.is_transformed());
        match runner.step(input, host) {
            Ok(SequenceStatus::Running) => false,
            Ok(SequenceStatus::Finished) => true,
            Err(error) => {
                eprintln!("cutscene: {error}");
                flow.diagnostics.push(format!("runner error: {error}"));
                true
            }
        }
    };
    for event in host.take_events() {
        field.apply_script_event(&event);
        match event {
            StoryEvent::ConstructObject { kind, x, y } => {
                flow.cards.push(TitleCard { kind, x, y });
            }
            StoryEvent::Warp(warp) => {
                flow.cards.clear();
                if warp.fade && !std::mem::take(&mut flow.opening_warp_pending) {
                    // The transition fades the screen out and holds the script (`WARP_*`).
                    flow.fade = Fade::fade_out(WARP_FADE_OUT_TICKS);
                    flow.warp = Some(0);
                }
                let target = (
                    u8::try_from(warp.group),
                    u8::try_from(warp.area),
                    u8::try_from(warp.selector),
                );
                if let (Ok(group), Ok(area), Ok(selector)) = target
                    && let Err(error) = field.script_warp(group, area, selector, (warp.x, warp.y))
                {
                    eprintln!("cutscene: warp to ({group}, {area}, {selector}): {error}");
                }
            }
            StoryEvent::Spawn(spawn) => {
                flow.cards.clear();
                // Accessor 119 writes the leader's group and area and places it (inferred: the
                // live map changes at the spawn in the emulator, and the leader stands there).
                let target = (u8::try_from(spawn.group), u8::try_from(spawn.area));
                if let (Ok(group), Ok(area)) = target
                    && let Err(error) = field.script_warp(group, area, 0, (spawn.x, spawn.y))
                {
                    eprintln!("cutscene: spawn on ({group}, {area}): {error}");
                }
            }
            StoryEvent::SpawnFade(spawn) => {
                // Accessor 118 (`0x76`, `cmd_spawn_fade`): fade-warp to `(group, area)` at
                // `(x, y)` (e.g. World Map Circle takeoff PKG 130 -> PKG 515 -> World Map
                // `(0, 50, 1)` at `(2512, 1128)`, BUG-0038).
                flow.cards.clear();
                if !std::mem::take(&mut flow.opening_warp_pending) {
                    flow.fade = Fade::fade_out(WARP_FADE_OUT_TICKS);
                    flow.warp = Some(0);
                }
                let target = (u8::try_from(spawn.group), u8::try_from(spawn.area));
                if let (Ok(group), Ok(area)) = target
                    && let Err(error) = field.script_warp(group, area, 0, (spawn.x, spawn.y))
                {
                    eprintln!("cutscene: spawn_fade on ({group}, {area}): {error}");
                }
            }
            StoryEvent::SetAreaFlag => {
                // Accessor 113 (`0x71`): push current map/position so temporary cutaway screens
                // (e.g. Orange Star High Sprint Records Chalkboard PKG 171 -> `(3,24,1)`) return
                // cleanly on accessor 117 (`BUG-0037`).
                flow.saved_return = Some((field.map_key(), field.player_pixels()));
            }
            StoryEvent::RefreshArea => {
                if let Some((key, pos)) = flow.saved_return.take()
                    && let Err(error) = field.script_warp(key.group, key.area_id, key.selector, pos)
                {
                    eprintln!("cutscene: return warp to {key:?}: {error}");
                }
            }
            StoryEvent::CameraPan { x, y, count } => field.start_camera_pan((x, y), count),
            StoryEvent::InsertObject => field.set_hud(true),
            StoryEvent::StartPendingMessage => field.set_hud(false),
            StoryEvent::FadeOut { frames } => flow.fade = Fade::fade_out(frames),
            StoryEvent::FadeIn { frames } => flow.fade = Fade::fade_in(frames),
            StoryEvent::Choice { lines, .. } => flow.choice = Some(ChoiceMenu::new(&lines)),
            StoryEvent::OpenMenu { value } => {
                flow.minigame = Some(WatchThis::new(value, &mut flow.minigame_rng));
            }
            StoryEvent::Song(song) => {
                if let Ok(song) = usize::try_from(song) {
                    effects.push(CutsceneEffect::Song(song));
                }
            }
            StoryEvent::Sfx(effect) => {
                if let Ok(effect) = usize::try_from(effect.id) {
                    effects.push(CutsceneEffect::Sfx(effect));
                }
            }
            // Accessor 75 plays sound entry `value` when its command starts (`script_actors`).
            StoryEvent::SlotObject {
                accessor: 75,
                values,
                ..
            } => {
                if let [id] = values.as_slice()
                    && let Ok(id) = usize::try_from(*id)
                {
                    effects.push(CutsceneEffect::Sfx(id));
                }
            }
            _ => {}
        }
    }
    field.step_script_lists();
    field.step_transformation_animation();
    field.step_camera();
    host.set_busy(
        field.script_busy()
            || field.camera_pan_busy()
            || field.transformation_busy()
            || flow.warp.is_some(),
    );
    // The field's copy of the state follows the script as it runs, so a flag the script sets is
    // visible in the field's state at once (the lockstep reads it), not only when the sequence ends.
    field.adopt_sequence_state(host.state().clone());
    flow.fade.step();
    if !ended {
        return (false, effects);
    }
    flow.runner = None;
    flow.fade = Fade::clear();
    flow.cards.clear();
    if let Some(host) = flow.host.take() {
        for (accessor, calls) in host.unknown_accessors() {
            let args = host
                .unknown_first_args()
                .get(accessor)
                .cloned()
                .unwrap_or_default();
            flow.diagnostics.push(format!(
                "accessor {accessor} is not implemented ({calls} calls, first operands {args:?})"
            ));
        }
        for fault in host.faults() {
            flow.diagnostics.push(format!(
                "package {} entry {}: {:?}",
                fault.package, fault.index, fault.error
            ));
        }
        field.adopt_sequence_state(host.into_state());
    }
    field.clear_duplicate_cutscene_actors();
    (true, effects)
}

/// Composes the cutscene's base frame for `viewport`. A stage smaller than the viewport cannot
/// fill it (the prelude stages are exactly 240x160): composing wide would wrap BG tiles above the
/// stage and leak the off-stage fill color to its right (`ANDROID-1795908265`). Such frames compose
/// the native GBA viewport with solid black outside the 240x160 stage, anchored bottom-center like
/// the dialogue overlay. Stages that can fill the viewport keep the widescreen composition.
fn compose_cutscene_base(
    field: &FieldScene,
    viewport: buus_formats::field_camera::FieldViewport,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let (map_w, map_h) = field.stage_size_pixels();
    let stage_fills_viewport = i32::try_from(viewport.width).unwrap_or(240) <= map_w
        && i32::try_from(viewport.height).unwrap_or(160) <= map_h;
    if stage_fills_viewport {
        return field.compose_viewport(viewport).map(|(frame, _)| frame);
    }
    let (stage, _) = field.compose_viewport(buus_formats::field_camera::GBA_VIEWPORT)?;
    let vw = usize::try_from(viewport.width).unwrap_or(FRAME_WIDTH);
    let vh = usize::try_from(viewport.height).unwrap_or(FRAME_HEIGHT);
    let stage_x = vw.saturating_sub(FRAME_WIDTH) / 2;
    let stage_y = vh.saturating_sub(FRAME_HEIGHT);
    let mut masked = vec![0, 0, 0, 255].repeat(vw * vh);
    for sy in 0..FRAME_HEIGHT {
        let dy = stage_y + sy;
        if dy >= vh || stage_x + FRAME_WIDTH > vw {
            continue;
        }
        let dst = (dy * vw + stage_x) * 4;
        let src = sy * FRAME_WIDTH * 4;
        masked[dst..dst + FRAME_WIDTH * 4].copy_from_slice(&stage[src..src + FRAME_WIDTH * 4]);
    }
    Ok(masked)
}

pub fn render_cutscene(
    flow: Res<CutsceneFlow>,
    field: Res<FieldScene>,
    text: Res<GameText>,
    display: Option<Res<crate::display::DisplayViewport>>,
    image: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let mut overlay = vec![0u8; FRAME_WIDTH * FRAME_HEIGHT * 4];
    draw_title_cards(&mut overlay, &text, &flow.cards);
    if let Some(view) = flow.runner.as_ref().and_then(SequenceRunner::dialogue) {
        draw_box(&mut overlay, &text, &view);
        if box_is_full(&view)
            && let Some(pixels) = view.portrait.and_then(|index| flow.portraits.get(&index))
        {
            draw_portrait(&mut overlay, pixels);
        }
    }
    if let Some(menu) = flow.choice.as_ref() {
        draw_choice(&mut overlay, &text, menu);
    }
    if let Some(minigame) = flow.minigame.as_ref() {
        draw_minigame(&mut overlay, &text, &flow.minigame_art, minigame);
    }
    if let Some(host) = flow.host.as_ref()
        && let Some(shop) = host.shop()
    {
        draw_shop(
            &mut overlay,
            &text,
            &flow.supplies,
            &flow.items,
            shop,
            host.state(),
        );
    }

    let (mut frame, out_w, out_h) = if let Some(backdrop) = flow.backdrop.as_deref() {
        let mut base = frame_from(backdrop);
        for (dst, src) in base
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(overlay.as_chunks::<4>().0.iter())
        {
            if src[3] != 0 {
                dst.copy_from_slice(src);
            }
        }
        (base, FRAME_WIDTH as u32, FRAME_HEIGHT as u32)
    } else {
        let vp = display
            .as_deref()
            .map_or(buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT, |d| {
                d.viewport
            });
        let mut base = match compose_cutscene_base(&field, vp) {
            Ok(rendered) => rendered,
            Err(error) => {
                eprintln!("cutscene: {error}");
                return;
            }
        };
        let vw = usize::try_from(vp.width).unwrap_or(FRAME_WIDTH);
        let vh = usize::try_from(vp.height).unwrap_or(FRAME_HEIGHT);
        let off_x = vw.saturating_sub(FRAME_WIDTH) / 2;
        let off_y = vh.saturating_sub(FRAME_HEIGHT);
        for oy in 0..FRAME_HEIGHT {
            let dy = off_y + oy;
            if dy >= vh {
                continue;
            }
            for ox in 0..FRAME_WIDTH {
                let dx = off_x + ox;
                if dx >= vw {
                    continue;
                }
                let si = (oy * FRAME_WIDTH + ox) * 4;
                if overlay[si + 3] != 0 {
                    let di = (dy * vw + dx) * 4;
                    base[di..di + 4].copy_from_slice(&overlay[si..si + 4]);
                }
            }
        }
        (base, vp.width, vp.height)
    };
    dim_frame(&mut frame, flow.fade.level());
    if let Some(mut target) = images.get_mut(&image.0) {
        crate::display::write_game_image(&mut target, out_w, out_h, frame);
    }
}

/// The frame the sequence draws over: the save select the lead-in fades from, or else the field.
#[allow(dead_code)]
fn background(flow: &CutsceneFlow, field: &FieldScene) -> Result<Vec<u8>, Box<dyn Error>> {
    match flow.backdrop.as_deref() {
        Some(backdrop) => Ok(frame_from(backdrop)),
        None => field.compose(),
    }
}

/// Draws each title card's string (`text.strings`, the id is the card's kind) with the title font,
/// centred on the card's position (`buus_formats::title_card`). An unknown id draws nothing.
fn draw_title_cards(frame: &mut [u8], text: &GameText, cards: &[TitleCard]) {
    for card in cards {
        let Ok(id) = u16::try_from(card.kind) else {
            continue;
        };
        for (x, y) in card_pixels(&text.title, text.string(id), card.x, card.y) {
            put_pixel(frame, x, y, RGBA_TITLE);
        }
    }
}

/// Scales the colour of every RGBA pixel by `level / Fade::CLEAR` (black at 0). The alpha is kept.
fn dim_frame(frame: &mut [u8], level: i32) {
    if level >= Fade::CLEAR {
        return;
    }
    let level = u32::try_from(level.max(0)).unwrap_or(0);
    let clear = u32::try_from(Fade::CLEAR).unwrap_or(1);
    let (pixels, _) = frame.as_chunks_mut::<4>();
    for pixel in pixels {
        for channel in &mut pixel[..3] {
            let scaled = u32::from(*channel) * level / clear;
            *channel = u8::try_from(scaled).unwrap_or(0);
        }
    }
}

/// Reads `portraits.json`'s palette and every `NNN.png` in `directory`.
fn load_portraits(directory: &Path) -> Result<BTreeMap<u8, Portrait>, Box<dyn Error>> {
    let palette = bgr555_palette(&fs::read(directory.join("palette.bgr555"))?);
    let mut portraits = BTreeMap::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let Some(index) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|_| path.extension().is_some_and(|extension| extension == "png"))
            .and_then(|stem| stem.parse::<u8>().ok())
        else {
            continue;
        };
        let decoded = decode_indexed_png(&fs::read(&path)?)?;
        let pixels = decoded
            .pixels
            .iter()
            .map(|&value| match (value, palette.get(usize::from(value))) {
                (0, _) | (_, None) => [0, 0, 0, 0],
                (_, Some([r, g, b])) => [*r, *g, *b, 255],
            })
            .collect();
        portraits.insert(index, pixels);
    }
    Ok(portraits)
}

/// Draws a portrait at its OAM position; transparent pixels show the panel behind.
fn draw_portrait(frame: &mut [u8], pixels: &[[u8; 4]]) {
    let size = i32::from(PORTRAIT_SIZE);
    for (index, rgba) in pixels.iter().enumerate() {
        if rgba[3] == 0 {
            continue;
        }
        let index = i32::try_from(index).unwrap_or(i32::MAX);
        let x = i32::from(PORTRAIT_X) + index % size;
        let y = i32::from(BOX_Y) + index / size;
        put_pixel(frame, x, y, *rgba);
    }
}

/// Draws the choice menu in the text panel's place: the prompt lines, then the items with a cursor
/// at the selected one. The panel's bottom edge is the dialogue panel's, and it grows upwards with
/// the rows. Line pitch and indent are the builder's (`docs/re/shops.md`); the panel's size, the
/// cursor glyph and the wrap are inferred (the original's sprite and box rectangle are not read).
fn draw_choice(frame: &mut [u8], text: &GameText, menu: &ChoiceMenu) {
    let (x, width) = (i32::from(BOX_X), i32::from(TEXT_PANEL_WIDTH));
    let wrap_width = u32::try_from(width - 2 * TEXT_INSET).unwrap_or(0);
    let indent = u32::try_from(CHOICE_ITEM_INDENT).unwrap_or(0);
    // Each row: its text, whether it is indented (an item), and the item it starts, if any.
    let mut rows: Vec<(String, bool, Option<usize>)> = Vec::new();
    let mut item_index = 0_usize;
    for line in menu.lines() {
        let (units, item) = match line {
            ChoiceLine::Text(units) => (units, false),
            ChoiceLine::Item(units) => (units, true),
        };
        let shown: String = String::from_utf16_lossy(units)
            .chars()
            .filter(|character| !character.is_control())
            .collect();
        let starts = if item {
            let index = item_index;
            item_index += 1;
            Some(index)
        } else {
            None
        };
        let row_width = if item {
            wrap_width.saturating_sub(indent)
        } else {
            wrap_width
        };
        let wrapped = wrap(&text.large, &shown, row_width);
        for (position, row) in wrapped.into_iter().enumerate() {
            rows.push((row, item, if position == 0 { starts } else { None }));
        }
    }
    let row_count = i32::try_from(rows.len()).unwrap_or(i32::MAX);
    let bottom = i32::from(BOX_Y) + i32::from(TEXT_PANEL_HEIGHT);
    let height = (CHOICE_FIRST_LINE + row_count * LINE_HEIGHT + CHOICE_FIRST_LINE).min(bottom);
    let top = bottom - height;
    fill_rect(frame, x, top, width, height, RGBA_BORDER);
    crate::ui_theme::blend_rect_in(
        frame,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        x + 1,
        top + 1,
        width - 2,
        height - 2,
        [10, 18, 44, 212],
    );
    for (row, (line, item, starts)) in rows.iter().enumerate() {
        let row_top = top + CHOICE_FIRST_LINE + i32::try_from(row).unwrap_or(0) * LINE_HEIGHT;
        // `draw_ascii` places capital glyph tops `GLYPH_CAP` (14 px) below the origin y.
        let glyph_y = row_top - GLYPH_CAP + 1;
        let left = if *item {
            x + CHOICE_ITEM_INDENT
        } else {
            x + TEXT_INSET
        };
        let is_selected = *starts == Some(menu.selected());
        if is_selected {
            fill_rect(
                frame,
                x + 4,
                row_top - 1,
                width - 8,
                LINE_HEIGHT,
                [48, 72, 148, 255],
            );
            draw_ascii(
                frame,
                &text.large,
                CHOICE_CURSOR,
                left - CHOICE_CURSOR_OFFSET,
                glyph_y,
                ALIGN_LEFT,
                [255, 224, 64, 255],
            );
        }
        draw_ascii(
            frame,
            &text.large,
            line,
            left,
            glyph_y,
            ALIGN_LEFT,
            if is_selected {
                [255, 240, 128, 255]
            } else {
                RGBA_TEXT
            },
        );
    }
}

/// Draws the shop's list (`docs/re/shops.md`, section 7): a header with zenie and the quantity, then
/// up to three rows from the window's top, the cursor's row marked. The description of the selected
/// entry fills the text panel. Positions and the header are inferred (the original's box and sprite
/// are not read); the rows follow the cursor sprite's `y = 23 + 16 * row`, `x = 20`.
fn draw_shop(
    frame: &mut [u8],
    text: &GameText,
    supplies: &SupplyTable,
    items: &ItemTable,
    shop: &ShopMenu,
    state: &GameState,
) {
    // Translucent Capsule Corp glass stacked two-card merchant layout (BUG-0031 / BUG-0033):
    // Upper item-list card: x=8..232 (w=224), y=4..88 (h=84)
    // Lower description/stats card: x=8..232 (w=224), y=92..156 (h=64)
    // Note: `text.large` places cap tops `GLYPH_CAP` (14px) below origin y; `text.small` places
    // glyph tops `SMALL_GLYPH_CAP` (16px) below origin y.
    const CARD_X: i32 = 8;
    const CARD_W: i32 = 224;
    const LIST_Y: i32 = 4;
    const LIST_H: i32 = 84;
    const HEADER_DIVIDER_Y: i32 = 19;
    const ROW_START_Y: i32 = 23;
    const ROW_PITCH: i32 = 20;
    const ROW_HIGHLIGHT_H: i32 = 16;
    const PRICE_RIGHT_X: i32 = CARD_X + CARD_W - 8;
    const SMALL_GLYPH_CAP: i32 = 16;
    const GLASS_BG: [u8; 4] = [10, 18, 44, 212];
    const GLASS_BORDER: [u8; 4] = [136, 176, 238, 255];
    const DIVIDER_COLOR: [u8; 4] = [76, 112, 184, 210];
    const ROW_ACTIVE_BG: [u8; 4] = [56, 118, 224, 172];
    const GOLD_ACCENT: [u8; 4] = [255, 224, 112, 255];
    const CYAN_ACCENT: [u8; 4] = [144, 224, 255, 255];

    let zenie = state.zenie();
    fill_rect(frame, CARD_X, LIST_Y, CARD_W, 1, GLASS_BORDER);
    fill_rect(frame, CARD_X, LIST_Y + LIST_H - 1, CARD_W, 1, GLASS_BORDER);
    fill_rect(frame, CARD_X, LIST_Y, 1, LIST_H, GLASS_BORDER);
    fill_rect(frame, CARD_X + CARD_W - 1, LIST_Y, 1, LIST_H, GLASS_BORDER);
    crate::ui_theme::blend_rect_in(
        frame,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        CARD_X + 1,
        LIST_Y + 1,
        CARD_W - 2,
        LIST_H - 2,
        GLASS_BG,
    );
    crate::ui_theme::blend_rect_in(
        frame,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        CARD_X + 4,
        HEADER_DIVIDER_Y,
        CARD_W - 8,
        1,
        DIVIDER_COLOR,
    );

    // Header bar: visual top at y=9 (strictly above divider y=19).
    let header_draw_y = (LIST_Y + 5) - SMALL_GLYPH_CAP;
    draw_ascii(
        frame,
        &text.small,
        &format!("ZENIE {zenie}"),
        CARD_X + 8,
        header_draw_y,
        ALIGN_LEFT,
        GOLD_ACCENT,
    );
    let right_hdr = format!("x{}  ESC:BACK", shop.quantity());
    let right_hdr_units: Vec<u16> = right_hdr.encode_utf16().collect();
    let right_hdr_w = i32::try_from(measure(&text.small, &right_hdr_units)).unwrap_or(0);
    draw_ascii(
        frame,
        &text.small,
        &right_hdr,
        PRICE_RIGHT_X - right_hdr_w,
        header_draw_y,
        ALIGN_LEFT,
        CYAN_ACCENT,
    );

    let entries = shop.entries();
    let top = shop.top();
    for row in 0..VISIBLE_ROWS {
        let index = top + row;
        let Some(entry) = entries.get(index) else {
            break;
        };
        let row_y = ROW_START_Y + i32::try_from(row).unwrap_or(0) * ROW_PITCH;
        let selected = index == shop.cursor();
        if selected {
            crate::ui_theme::blend_rect_in(
                frame,
                FRAME_WIDTH,
                FRAME_HEIGHT,
                CARD_X + 4,
                row_y,
                CARD_W - 8,
                ROW_HIGHLIGHT_H,
                ROW_ACTIVE_BG,
            );
            fill_rect(frame, CARD_X + 4, row_y, 2, ROW_HIGHLIGHT_H, GOLD_ACCENT);
        }
        // Visual cap top sits at `row_y + 2` (centered inside the 16px highlight band,
        // matching `draw_choice`'s `row_top - GLYPH_CAP + 1`).
        let glyph_y = (row_y + 2) - GLYPH_CAP + 1;
        if selected {
            draw_ascii(
                frame,
                &text.large,
                SHOP_CURSOR,
                CARD_X + 9,
                glyph_y,
                ALIGN_LEFT,
                GOLD_ACCENT,
            );
        }
        if let Some(units) = entry_name(entry, supplies, items).map(|id| text.string(id)) {
            draw_text(
                frame,
                &text.large,
                units,
                CARD_X + 21,
                glyph_y,
                ALIGN_LEFT,
                RGBA_TEXT,
            );
        }
        let price = entry.price.to_string();
        let price_units: Vec<u16> = price.encode_utf16().collect();
        let width = i32::try_from(measure(&text.large, &price_units)).unwrap_or(0);
        draw_text(
            frame,
            &text.large,
            &price_units,
            PRICE_RIGHT_X - width,
            glyph_y,
            ALIGN_LEFT,
            if selected { GOLD_ACCENT } else { RGBA_TEXT },
        );
    }

    if let Some(entry) = shop.selected() {
        let stat_line = buus_formats::shop::preview_equipment_stats(state, items, entry).map(
            |preview| {
                format!(
                    "STR {:+}   POW {:+}   END {:+}",
                    i32::from(preview.preview_str) - i32::from(preview.baseline_str),
                    i32::from(preview.preview_pow) - i32::from(preview.baseline_pow),
                    i32::from(preview.preview_end) - i32::from(preview.baseline_end),
                )
            },
        );
        draw_shop_description(frame, text, supplies, items, entry, stat_line.as_deref());
    }
}

/// The string id of an entry's name, from the supply table (group 0) or the item table (group 1).
fn entry_name(entry: &ShopEntry, supplies: &SupplyTable, items: &ItemTable) -> Option<u16> {
    let id = u16::try_from(entry.item).ok()?;
    match entry.group {
        0 => supplies.supply(id).map(|supply| supply.name_id),
        1 => items.item(id).map(|item| item.name_id),
        _ => None,
    }
}

/// The string id of an entry's description, as `entry_name` finds the name.
fn entry_description(entry: &ShopEntry, supplies: &SupplyTable, items: &ItemTable) -> Option<u16> {
    let id = u16::try_from(entry.item).ok()?;
    match entry.group {
        0 => supplies.supply(id).map(|supply| supply.description_id),
        1 => items.item(id).map(|item| item.description_id),
        _ => None,
    }
}

/// Draws the selected entry's stats + description in a translucent bottom card (`y=92..156`,
/// `w=224`), word-wrapped strictly inside interior padding with zero border overflow.
fn draw_shop_description(
    frame: &mut [u8],
    text: &GameText,
    supplies: &SupplyTable,
    items: &ItemTable,
    entry: &ShopEntry,
    stat_line: Option<&str>,
) {
    const DESC_X: i32 = 8;
    const DESC_Y: i32 = 92;
    const DESC_W: i32 = 224;
    const DESC_H: i32 = 64;
    const PAD_X: i32 = 8;
    const SMALL_LINE_H: i32 = 10;
    const SMALL_GLYPH_CAP: i32 = 16;
    const GLASS_BG: [u8; 4] = [10, 18, 44, 212];
    const GLASS_BORDER: [u8; 4] = [136, 176, 238, 255];
    const DIVIDER_COLOR: [u8; 4] = [76, 112, 184, 210];
    const CYAN_ACCENT: [u8; 4] = [144, 224, 255, 255];

    fill_rect(frame, DESC_X, DESC_Y, DESC_W, 1, GLASS_BORDER);
    fill_rect(frame, DESC_X, DESC_Y + DESC_H - 1, DESC_W, 1, GLASS_BORDER);
    fill_rect(frame, DESC_X, DESC_Y, 1, DESC_H, GLASS_BORDER);
    fill_rect(frame, DESC_X + DESC_W - 1, DESC_Y, 1, DESC_H, GLASS_BORDER);
    crate::ui_theme::blend_rect_in(
        frame,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        DESC_X + 1,
        DESC_Y + 1,
        DESC_W - 2,
        DESC_H - 2,
        GLASS_BG,
    );

    let mut body_top = DESC_Y + 6;
    if let Some(stats) = stat_line {
        draw_ascii(
            frame,
            &text.small,
            stats,
            DESC_X + PAD_X,
            body_top - SMALL_GLYPH_CAP,
            ALIGN_LEFT,
            CYAN_ACCENT,
        );
        crate::ui_theme::blend_rect_in(
            frame,
            FRAME_WIDTH,
            FRAME_HEIGHT,
            DESC_X + 4,
            body_top + 10,
            DESC_W - 8,
            1,
            DIVIDER_COLOR,
        );
        body_top += 14;
    }

    let Some(id) = entry_description(entry, supplies, items) else {
        return;
    };
    let units = text.string(id);
    let shown: String = String::from_utf16_lossy(units)
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let wrap_width = u32::try_from(DESC_W - 2 * PAD_X).unwrap_or(0);
    let max_rows = usize::try_from(((DESC_Y + DESC_H - 6) - body_top) / SMALL_LINE_H).unwrap_or(0);
    for (row, line) in wrap(&text.small, &shown, wrap_width)
        .iter()
        .take(max_rows)
        .enumerate()
    {
        let visual_top = body_top + i32::try_from(row).unwrap_or(0) * SMALL_LINE_H;
        draw_ascii(
            frame,
            &text.small,
            line,
            DESC_X + PAD_X,
            visual_top - SMALL_GLYPH_CAP,
            ALIGN_LEFT,
            RGBA_TEXT,
        );
    }
}

/// The box's eighths of full size at this tick: the box grows from its centre over `OPEN_TICKS`, and
/// after a close it shrinks by one eighth a tick, following the close counter (`docs/re/dialogue.md`).
fn box_eighths(view: &DialogueView) -> i32 {
    match view.closing {
        Some(elapsed) => i32::from(CLOSE_TICKS.saturating_sub(elapsed)).min(i32::from(OPEN_TICKS)),
        None => i32::from(view.open_ticks.min(OPEN_TICKS)),
    }
}

/// Whether the box is at full size (the portrait is drawn only then).
pub fn box_is_full(view: &DialogueView) -> bool {
    box_eighths(view) == i32::from(OPEN_TICKS)
}

/// Draws the frame and the revealed part of the page. A narration box (no portrait) is centred at the
/// top of the screen, its text centred and its block centred vertically. A box with a portrait sits
/// lower, with the portrait beside it, and its text is left aligned (measured, `docs/re/dialogue.md`).
/// The frame is scaled about its centre by `box_eighths`, and the text is clipped to the scaled frame.
pub fn draw_box(frame: &mut [u8], text: &GameText, view: &DialogueView) {
    let eighths = box_eighths(view);
    if eighths <= 0 {
        return;
    }
    let talk = view.portrait.is_some();
    let (left, top) = if talk {
        (i32::from(BOX_X), i32::from(BOX_Y))
    } else {
        (NARRATION_BOX_X, NARRATION_BOX_Y)
    };
    let (width, height) = (i32::from(TEXT_PANEL_WIDTH), i32::from(TEXT_PANEL_HEIGHT));
    let scaled = scale_rect((left, top, width, height), eighths);
    fill_ring(frame, scaled);
    if talk {
        let portrait = (i32::from(PORTRAIT_X), top, i32::from(PORTRAIT_SIZE), height);
        fill_ring(frame, scale_rect(portrait, eighths));
    }
    let wrap_width = u32::try_from(width - 2 * TEXT_INSET).unwrap_or(0);
    let mut remaining = view.revealed;
    let mut rows = Vec::new();
    for line in &view.lines {
        let shown: String = line.chars().take(remaining).collect();
        remaining = remaining.saturating_sub(line.chars().count());
        rows.extend(wrap(&text.large, &shown, wrap_width));
        if remaining == 0 {
            break;
        }
    }
    let capacity = if talk { TALK_ROWS } else { BOX_ROWS };
    let visible: Vec<String> = rows[rows.len().saturating_sub(capacity)..].to_vec();
    let (align, pen_x, pitch, cap_top) = if talk {
        (
            ALIGN_LEFT,
            left + TALK_INSET,
            TALK_PITCH,
            top + TALK_CAP_TOP,
        )
    } else {
        // The block of rows (cap of the first to the baseline of the last) is centred vertically.
        let rows_i32 = i32::try_from(visible.len()).unwrap_or(0);
        let block = (rows_i32 - 1).max(0) * TEXT_PITCH + TEXT_PANEL_BLOCK_HEIGHT;
        (
            ALIGN_CENTRE,
            left + width / 2,
            TEXT_PITCH,
            top + (height - block + 1) / 2,
        )
    };
    draw_clipped_lines(
        frame,
        &text.large,
        &visible,
        TextRows {
            align,
            pen_x,
            first_y: cap_top - GLYPH_CAP,
            pitch,
        },
        scaled,
    );
}

/// A cap-to-descender row height (the glyph rows of a line, measured: 13).
const TEXT_PANEL_BLOCK_HEIGHT: i32 = 13;

/// Where the rows of a box's text go: the alignment, the pen's x, the draw origin of the first row,
/// and the pitch between rows.
#[derive(Clone, Copy)]
struct TextRows {
    align: u8,
    pen_x: i32,
    first_y: i32,
    pitch: i32,
}

/// The rectangle `(x, y, width, height)` scaled by `eighths / 8` about its centre.
fn scale_rect(rect: (i32, i32, i32, i32), eighths: i32) -> (i32, i32, i32, i32) {
    let (x, y, width, height) = rect;
    let (w, h) = (width * eighths / 8, height * eighths / 8);
    (x + (width - w) / 2, y + (height - h) / 2, w, h)
}

/// Fills a scaled frame: the interior black, then the ring from the outside in (`BOX_RING`).
fn fill_ring(frame: &mut [u8], rect: (i32, i32, i32, i32)) {
    let (x, y, width, height) = rect;
    fill_rect(frame, x, y, width, height, RGBA_INTERIOR);
    for (depth, colour) in BOX_RING.iter().enumerate() {
        let d = i32::try_from(depth).unwrap_or(i32::MAX);
        let (w, h) = (width - 2 * d, height - 2 * d);
        if w <= 0 || h <= 0 {
            break;
        }
        fill_rect(frame, x + d, y + d, w, 1, *colour);
        fill_rect(frame, x + d, y + d + h - 1, w, 1, *colour);
        fill_rect(frame, x + d, y + d, 1, h, *colour);
        fill_rect(frame, x + d + w - 1, y + d, 1, h, *colour);
    }
}

/// Draws `lines` as `rows` describes, and keeps only the pixels inside `clip` (`x, y, width, height`).
/// The glyphs are drawn into a layer first, so the clip is exact.
fn draw_clipped_lines(
    frame: &mut [u8],
    font: &Font,
    lines: &[String],
    rows: TextRows,
    clip: (i32, i32, i32, i32),
) {
    let mut layer = vec![0_u8; frame.len()];
    for (row, line) in lines.iter().enumerate() {
        let row = i32::try_from(row).unwrap_or(0);
        draw_ascii(
            &mut layer,
            font,
            line,
            rows.pen_x,
            rows.first_y + row * rows.pitch,
            rows.align,
            RGBA_TEXT,
        );
    }
    let (x0, y0, width, height) = clip;
    let (x1, y1) = (x0 + width, y0 + height);
    for y in y0.max(0)..y1.min(i32::try_from(FRAME_HEIGHT).unwrap_or(0)) {
        for x in x0.max(0)..x1.min(i32::try_from(FRAME_WIDTH).unwrap_or(0)) {
            let index =
                usize::try_from(y).unwrap_or(0) * FRAME_WIDTH + usize::try_from(x).unwrap_or(0);
            let Some(source) = layer.as_chunks::<4>().0.get(index).copied() else {
                continue;
            };
            if source[3] != 0
                && let Some(pixel) = frame.as_chunks_mut::<4>().0.get_mut(index)
            {
                *pixel = source;
            }
        }
    }
}

/// Splits `line` into rows no wider than `width` pixels, breaking at spaces (a word wider than
/// the row is left on its own row).
pub fn wrap(font: &Font, line: &str, width: u32) -> Vec<String> {
    let mut rows = Vec::new();
    let mut row = String::new();
    for word in line.split(' ') {
        let candidate = if row.is_empty() {
            word.to_owned()
        } else {
            format!("{row} {word}")
        };
        let units: Vec<u16> = candidate.encode_utf16().collect();
        if measure(font, &units) > width && !row.is_empty() {
            rows.push(std::mem::replace(&mut row, word.to_owned()));
        } else {
            row = candidate;
        }
    }
    rows.push(row);
    rows
}

#[cfg(test)]
mod tests {
    use super::{
        CutsceneFlow, Fade, OPENING_FADE_TICK, OPENING_FADE_TICKS, OPENING_SEQUENCE, advance,
        compose_cutscene_base, dim_frame, draw_choice, draw_shop, wrap,
    };
    use crate::field_screen::FieldScene;
    use crate::game_text::GameText;
    use crate::menu_screen::RGBA_TEXT;
    use buus_formats::choice::{ChoiceMenu, split_lines};
    use buus_formats::combat::CombatTables;
    use buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT;
    use buus_formats::field_view::{FIELD_ENTRY_MAP, MapKey};
    use buus_formats::game_state::GameState;
    use buus_formats::gba::{FRAME_HEIGHT, FRAME_WIDTH};
    use buus_formats::input::{GameButton, GameInput};
    use buus_formats::items::ItemTable;
    use buus_formats::minigame::{TITLE_TURN, WatchThis};
    use buus_formats::rng::GameRng;
    use buus_formats::script_runner::ScriptHost;
    use buus_formats::sequence::SequenceStatus;
    use buus_formats::shop::{ShopEntry, ShopMenu};
    use buus_formats::story::StoryEvent;
    use buus_formats::supplies::SupplyTable;
    use std::path::Path;

    #[test]
    fn the_opening_sequence_shows_text_and_ends_when_a_is_pressed() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow =
            CutsceneFlow::load(&assets).expect("assets/text/sequences.json is extracted");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        assert!(flow.start(OPENING_SEQUENCE, state));
        let flow = &mut flow;
        let runner = flow.runner.as_mut().expect("the runner started");
        let host = flow.host.as_mut().expect("the script host started");
        let mut warps = 0;
        let mut input = GameInput::default();
        let mut boxes = 0;
        let mut shown_listen = false;
        let mut last = None;
        for frame in 0..100_000 {
            let held = if frame % 2 == 0 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            let status = runner.step(&input, host).expect("the sequence runs");
            for event in host.take_events() {
                if let buus_formats::story::StoryEvent::Warp(_) = event {
                    warps += 1;
                }
            }
            if let Some(view) = runner.dialogue()
                && last.as_ref() != Some(&(view.lines.clone(), view.page))
            {
                boxes += 1;
                shown_listen |= view
                    .lines
                    .iter()
                    .any(|line| line.contains("Listen, King Kai"));
                if view
                    .lines
                    .iter()
                    .any(|line| line.contains("Listen, King Kai"))
                {
                    assert_eq!(view.portrait, Some(57), "Goku says the Listen line");
                }
                if view
                    .lines
                    .iter()
                    .any(|line| line.starts_with("How many times"))
                {
                    assert_eq!(view.portrait, Some(87), "King Kai answers");
                }
                last = Some((view.lines.clone(), view.page));
            }
            if status == SequenceStatus::Finished {
                break;
            }
        }
        assert!(runner.is_finished(), "the opening sequence ends");
        assert!(boxes > 0, "text boxes were shown");
        assert!(shown_listen, "the Listen, King Kai line is in the opening");
        assert!(
            warps >= 5,
            "the opening's scripts warp between areas: {warps}"
        );
    }

    fn flow_portrait(assets: &Path) -> Vec<[u8; 4]> {
        let flow = CutsceneFlow::load(assets).expect("cutscene assets load");
        flow.portraits
            .get(&57)
            .cloned()
            .expect("the Goku portrait is extracted")
    }

    #[test]
    fn a_stage_smaller_than_the_viewport_masks_black_outside_the_gba_frame() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        // The prelude stages are exactly 240x160, so any map whose stage cannot fill 426x240
        // exercises the same masked path as the prologue narrative cutscenes
        // (`ANDROID-1795908265`).
        let key = MapKey {
            group: 1,
            area_id: 15,
            selector: 1,
        };
        let field = FieldScene::load_map(&assets, key).expect("map (1, 15) loads");
        let (map_w, map_h) = field.stage_size_pixels();
        assert!(
            map_w < i32::try_from(WIDESCREEN_16_9_VIEWPORT.width).unwrap_or(426)
                || map_h < i32::try_from(WIDESCREEN_16_9_VIEWPORT.height).unwrap_or(240),
            "map (1, 15) must be smaller than the 16:9 viewport for this test: {map_w}x{map_h}"
        );
        let frame = compose_cutscene_base(&field, WIDESCREEN_16_9_VIEWPORT)
            .expect("the masked base composes");
        let vw = usize::try_from(WIDESCREEN_16_9_VIEWPORT.width).expect("the width fits");
        let vh = usize::try_from(WIDESCREEN_16_9_VIEWPORT.height).expect("the height fits");
        assert_eq!(frame.len(), vw * vh * 4, "the output keeps the viewport size");
        let pixels = frame.as_chunks::<4>().0;
        // Every sampled pixel outside the stage (top band and side bars) is solid black.
        for (x, y) in [
            (0usize, 0usize),
            (vw - 1, 0),
            (0, 1),
            (vw - 1, 1),
            (0, (vh - FRAME_HEIGHT) / 2),
            (vw - 1, (vh - FRAME_HEIGHT) / 2),
        ] {
            assert_eq!(
                pixels[y * vw + x],
                [0u8, 0, 0, 255],
                "the pixel ({x}, {y}) outside the stage is solid black"
            );
        }
        // The stage sits bottom-center and pastes the native GBA composition unchanged.
        let (stage, _) = field
            .compose_viewport(buus_formats::field_camera::GBA_VIEWPORT)
            .expect("the GBA frame composes");
        let stage_pixels = stage.as_chunks::<4>().0;
        let stage_x = (vw - FRAME_WIDTH) / 2;
        let stage_y = vh - FRAME_HEIGHT;
        let mut sampled_rows = 0;
        for sy in (0..FRAME_HEIGHT).step_by(7) {
            for sx in (0..FRAME_WIDTH).step_by(11) {
                assert_eq!(
                    pixels[(stage_y + sy) * vw + stage_x + sx],
                    stage_pixels[sy * FRAME_WIDTH + sx],
                    "the stage pixel ({sx}, {sy}) is pasted unchanged"
                );
            }
            sampled_rows += 1;
        }
        assert!(sampled_rows > 20, "the stage comparison covered rows");
    }

    #[test]
    fn long_lines_wrap_inside_the_panel() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("fonts are extracted");
        let line = "Listen, King Kai, can't you run any faster? We're not making very good time!";
        let rows = wrap(&text.large, line, 148);
        assert!(rows.len() >= 2, "{rows:?}");
        assert_eq!(rows.join(" "), line);
    }

    /// With CUTSCENE_PPM set, writes the field with a full Listen box to that path.
    #[test]
    fn dumps_a_cutscene_frame_on_request() {
        let Some(path) = std::env::var_os("CUTSCENE_PPM") else {
            return;
        };
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("fonts are extracted");
        let field = crate::field_screen::FieldScene::load(&assets).expect("the field loads");
        let mut frame = field.compose().expect("the field renders");
        let line = "Listen, King Kai, can't you run any faster? We're not making very good time!";
        let units: Vec<u16> = line.encode_utf16().collect();
        let mut dialogue = buus_formats::dialogue::DialogueBox::new(&units, None);
        dialogue.set_portrait(Some(57));
        dialogue.step(&GameInput::from_current_bits(GameButton::A.mask()));
        super::draw_box(&mut frame, &text, &dialogue.view());
        let portrait = flow_portrait(&assets);
        super::draw_portrait(&mut frame, &portrait);
        let mut ppm = b"P6 240 160 255\n".to_vec();
        ppm.extend(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]]),
        );
        std::fs::write(path, ppm).expect("write the frame");
    }

    /// The opening's first title card ("Chapter 1", kind 1450 at (120, 65)) is on screen while the
    /// script runs, and its glyphs are drawn where the emulator frame has them: the left edge at
    /// x = 73 and the glyph rows from y = 59 (`buus_formats::title_card`).
    /// The white text bands of a frame as `(first row, left ink column)`, one per band of rows.
    fn white_rows(frame: &[u8]) -> Vec<(usize, usize)> {
        let pixels = frame.as_chunks::<4>().0;
        let mut bands: Vec<(usize, usize, usize)> = Vec::new();
        let mut previous_row: Option<usize> = None;
        for y in 0..FRAME_HEIGHT {
            let left =
                (0..FRAME_WIDTH).find(|&x| pixels[y * FRAME_WIDTH + x][..3] == [248, 248, 248]);
            let Some(left) = left else {
                previous_row = None;
                continue;
            };
            if previous_row.is_some() {
                if let Some(band) = bands.last_mut() {
                    band.2 = band.2.min(left);
                }
            } else {
                bands.push((y, y, left));
            }
            previous_row = Some(y);
        }
        bands
            .into_iter()
            .map(|(top, _, left)| (top, left))
            .collect()
    }

    fn drawn_box(view: &super::DialogueView) -> Vec<u8> {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("the fonts and strings load");
        let mut frame = vec![0_u8; FRAME_WIDTH * FRAME_HEIGHT * 4];
        for pixel in frame.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        super::draw_box(&mut frame, &text, view);
        frame
    }

    /// The Previously box (narration, no portrait): the rows are centred, the first cap top is at
    /// y 20 and the first row's ink starts at x 60 (frame 1209 of the emulator).
    #[test]
    fn a_narration_box_centres_its_rows_in_the_frame_at_the_top() {
        let units: Vec<u16> = "Previously in DRAGON BALL Z: LEGACY OF GOKU 2..."
            .encode_utf16()
            .collect();
        let mut dialogue = buus_formats::dialogue::DialogueBox::new(&units, None);
        let idle = GameInput::default();
        for _ in 0..200 {
            dialogue.step(&idle);
        }
        let view = dialogue.view();
        let frame = drawn_box(&view);
        let rows = white_rows(&frame);
        assert_eq!(rows.first().map(|row| row.0), Some(20), "{rows:?}");
        assert_eq!(rows.first().map(|row| row.1), Some(60), "{rows:?}");
        assert_eq!(rows.len(), 3, "the page wraps to three rows: {rows:?}");
    }

    /// The King Kai box (a portrait): the rows are left aligned at x 11, the first cap top is at
    /// y 90 and the pitch is 17 (frame 5910 of the emulator, the box at y 88).
    #[test]
    fn a_talk_box_with_a_portrait_lays_its_rows_left_aligned_at_the_bottom() {
        let units: Vec<u16> =
            "Listen, King Kai, can't you run any faster? We're not making very good time!"
                .encode_utf16()
                .collect();
        let mut dialogue = buus_formats::dialogue::DialogueBox::new(&units, None);
        dialogue.set_portrait(Some(57));
        let idle = GameInput::default();
        for _ in 0..200 {
            dialogue.step(&idle);
        }
        let view = dialogue.view();
        let frame = drawn_box(&view);
        let rows = white_rows(&frame);
        assert_eq!(rows.first().map(|row| row.0), Some(94), "{rows:?}");
        assert!(rows.iter().all(|row| row.1 == 16), "{rows:?}");
        assert_eq!(rows.len(), 3, "the talk box wraps to three rows: {rows:?}");
    }

    /// The New Game fade dims the save select it came from, not the field (the GBA dims that image).
    #[test]
    fn the_lead_in_fades_from_the_save_select_frame_it_came_from() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let field = FieldScene::load(&assets).expect("the field loads");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        let save_select = vec![200_u8; FRAME_WIDTH * FRAME_HEIGHT * 4];
        assert!(flow.start_opening(state, Some(save_select.clone())));
        let background = super::background(&flow, &field).expect("the backdrop");
        assert_eq!(background.len(), save_select.len());
        assert!(background.iter().zip(&save_select).all(|(a, b)| a == b));
        flow.backdrop = None;
        assert_ne!(
            super::background(&flow, &field).expect("the field"),
            save_select
        );
    }

    #[test]
    fn the_opening_title_card_draws_its_text() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let text = GameText::load(&assets).expect("fonts and strings are extracted");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        assert!(flow.start(OPENING_SEQUENCE, state));
        let mut input = GameInput::default();
        let mut shown = None;
        for frame in 0..100_000 {
            let held = if frame % 8 == 4 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            let (done, _) = advance(&mut flow, &mut field, &input);
            if !flow.cards.is_empty() {
                shown = Some(flow.cards.clone());
                break;
            }
            if done {
                break;
            }
        }
        let cards = shown.expect("the opening constructs a title card");
        assert_eq!(
            cards.first(),
            Some(&super::TitleCard {
                kind: 1450,
                x: 120,
                y: 65
            }),
            "the first card is Chapter 1"
        );
        let mut frame = vec![0_u8; FRAME_WIDTH * FRAME_HEIGHT * 4];
        super::draw_title_cards(&mut frame, &text, &cards);
        let lit: Vec<(usize, usize)> = frame
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, pixel)| **pixel == super::RGBA_TITLE)
            .map(|(index, _)| (index % FRAME_WIDTH, index / FRAME_WIDTH))
            .collect();
        let line_one: Vec<&(usize, usize)> =
            lit.iter().filter(|(_, y)| (59..75).contains(y)).collect();
        assert!(
            line_one.len() > 200,
            "Chapter 1 is drawn: {}",
            line_one.len()
        );
        assert_eq!(line_one.iter().map(|(x, _)| *x).min(), Some(73));
        assert!(
            lit.iter().all(|(_, y)| *y >= 59),
            "nothing is drawn above the card's glyph rows"
        );
    }

    /// The New Game press starts the opening's fade at tick 8 and runs the sequence at tick 99: the
    /// first box is not drawn before that, and the fade reaches black at tick 67 (sixty steps from
    /// tick 8; `docs/re/fidelity-opening.md`, from emulator frames 1060 to 1159).
    #[test]
    fn the_opening_fades_out_after_new_game_and_runs_its_first_box_at_tick_99() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        assert!(flow.start_opening(state, None));
        let idle = GameInput::default();
        let mut first_box = None;
        let mut level_at_black = None;
        // The first box is at tick 99 (frame 1159): the sequence runs at `OPENING_RUN_TICK` and its
        // first warp takes one tick to resolve.
        const FIRST_BOX_TICK: u32 = 99;
        for tick in 1..=FIRST_BOX_TICK {
            advance(&mut flow, &mut field, &idle);
            if tick == OPENING_FADE_TICK + u32::try_from(OPENING_FADE_TICKS).unwrap_or(0) - 1 {
                level_at_black = Some(flow.fade.level());
            }
            if first_box.is_none() && flow.dialogue().is_some() {
                first_box = Some(tick);
            }
        }
        assert_eq!(first_box, Some(FIRST_BOX_TICK));
        assert_eq!(level_at_black, Some(0));
    }

    /// The flag the zone package 39 sets (entry 1, bytecode) is in the field's state while the sequence
    /// still runs, the tick the script runs it: the lockstep reads the field's flags, and the original
    /// sets the flag between the two boxes, not when the sequence ends (`docs/re/lockstep.md`).
    #[test]
    fn a_flag_the_script_sets_is_in_the_field_state_before_the_sequence_ends() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        /// Package 39: the Snake Way zone's line and its flag bytecode (`docs/re/story-harness.md`).
        const SNAKE_WAY_ZONE_PACKAGE: u16 = 39;
        assert!(!field.live_state().flag(1));
        assert!(flow.start_on_entry(SNAKE_WAY_ZONE_PACKAGE, state));
        let idle = GameInput::default();
        let press = GameInput::from_current_bits(buus_formats::dialogue::ADVANCE_BUTTON.mask());
        let mut set_while_running = false;
        for tick in 0..400 {
            let input = if tick == 200 { &press } else { &idle };
            advance(&mut flow, &mut field, input);
            if flow.is_running() && field.live_state().flag(1) {
                set_while_running = true;
                break;
            }
        }
        assert!(set_while_running);
    }

    /// The opening runs to its end by its scripts: the spawn puts the field on Snake Way, the walks
    /// take the leader to (80, 192) and then (144, 152), and the field is under control at the end.
    #[test]
    fn the_opening_ends_on_snake_way_with_the_player_under_control() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        assert!(flow.start(OPENING_SEQUENCE, state));
        let mut input = GameInput::default();
        let mut ended = false;
        let mut visited = Vec::new();
        for frame in 0..100_000 {
            let held = if frame % 8 == 4 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            let (done, _) = advance(&mut flow, &mut field, &input);
            visited.push(field.player_pixels());
            if done {
                ended = true;
                break;
            }
        }
        assert!(ended, "the opening ends");
        assert_eq!(
            field.map_key(),
            FIELD_ENTRY_MAP,
            "the scripts put the field on Snake Way"
        );
        assert!(
            visited.contains(&(8, 167)),
            "the spawn stands the leader at (8, 167)"
        );
        assert!(
            visited.contains(&(80, 192)),
            "the first walk arrives at (80, 192)"
        );
        assert_eq!(
            field.player_pixels(),
            (144, 152),
            "the last walk ends at (144, 152)"
        );
        assert!(!field.camera_pan_busy(), "no camera pan is left running");
        assert!(!field.script_busy(), "no actor command is left running");
        let start = field.player_pixels();
        let mut moved = false;
        for button in [
            GameButton::Right,
            GameButton::Left,
            GameButton::Up,
            GameButton::Down,
        ] {
            for _ in 0..60 {
                input.advance(button.mask());
                field.step(&input);
            }
            moved |= field.player_pixels() != start;
        }
        assert!(moved, "the player moves under the controller on Snake Way");
    }

    /// The opening hides the HUD until accessor 47 inserts it at its end (`docs/re/hud.md`, "When
    /// the HUD is shown"): the trace has accessor 48 first and accessor 47 on the last walk.
    #[test]
    fn the_opening_shows_the_hud_only_after_accessor_47_at_its_end() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        field.new_game().expect("a new game starts");
        assert!(!field.hud_shown(), "a new game starts without the HUD");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        assert!(flow.start(OPENING_SEQUENCE, state));
        let mut input = GameInput::default();
        let mut first_shown = None;
        for frame in 0..100_000 {
            let held = if frame % 8 == 4 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            let (done, _) = advance(&mut flow, &mut field, &input);
            if field.hud_shown() && first_shown.is_none() {
                first_shown = Some(field.player_pixels());
            }
            if done {
                break;
            }
        }
        assert_eq!(
            first_shown,
            Some((144, 152)),
            "the HUD appears when the opening's last walk ends"
        );
        assert!(
            field.hud_shown(),
            "the field keeps the HUD after the opening"
        );
    }

    #[test]
    fn a_hidden_hud_leaves_the_field_frame_without_its_bars() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let shown = field.compose().expect("the field renders");
        field.set_hud(false);
        let hidden = field.compose().expect("the field renders without the HUD");
        assert_ne!(shown, hidden, "the HUD changes the frame while shown");
        let differing = shown
            .as_chunks::<4>()
            .0
            .iter()
            .zip(hidden.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing > 0 && differing < 4096,
            "the HUD covers the top-left only: {differing}"
        );
    }

    /// Package 194 walks actor slot 41 in one list with timed waits between the walks (accessor 74
    /// values 60, 30 and 45, `docs/re/cutscene-actors.md`). The actor stands still for the 60
    /// frames of its first wait, and ends at the last walk's target (144, 176). The script ends
    /// while its list still walks (package 194 has no queue wait); the field keeps the list running.
    #[test]
    fn a_wait_holds_its_actor_list_before_the_next_walk() {
        const WAIT_PACKAGE: u16 = 194;
        const WAITING_SLOT: i32 = 41;
        const FIRST_WAIT: i32 = 60;
        const AFTER_FIRST_WAIT: (i32, i32) = (208, 184);
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        assert!(flow.start(WAIT_PACKAGE, state));
        let mut input = GameInput::default();
        let mut positions = Vec::new();
        let mut ended = false;
        for frame in 0..20_000 {
            let held = if frame % 8 == 4 {
                GameButton::A.mask()
            } else {
                0
            };
            input.advance(held);
            let (done, _) = advance(&mut flow, &mut field, &input);
            positions.push(field.script_actor_position(WAITING_SLOT));
            if done {
                ended = true;
                break;
            }
        }
        assert!(ended, "package 194 ends");
        // The script has ended; the field's frames keep the list running until it is idle.
        for _ in 0..2_000 {
            if !field.script_busy() {
                break;
            }
            field.step_script_lists();
            positions.push(field.script_actor_position(WAITING_SLOT));
        }
        let arrived = positions
            .iter()
            .position(|pos| *pos == Some(AFTER_FIRST_WAIT))
            .expect("the actor reaches the point before its first wait");
        let moved_again = positions[arrived..]
            .iter()
            .position(|pos| *pos != Some(AFTER_FIRST_WAIT))
            .expect("the actor leaves that point after the wait");
        assert!(
            moved_again >= FIRST_WAIT as usize,
            "the wait of {FIRST_WAIT} frames holds the list ({moved_again} frames)"
        );
        assert_eq!(
            positions.last().copied().flatten(),
            Some((144, 176)),
            "the list's last walk ends at (144, 176)"
        );
    }

    #[test]
    fn a_walk_command_on_the_leader_slot_walks_the_player_to_its_target() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let start = field.player_pixels();
        let target = (start.0 + 40, start.1);
        field.apply_script_event(&StoryEvent::ActorCommand {
            accessor: 68,
            slot: 0,
            values: vec![target.0, target.1, 100],
        });
        let mut moved = false;
        for _ in 0..200 {
            field.step_script_lists();
            moved |= field.player_pixels() != start && field.player_pixels() != target;
        }
        assert!(moved, "the player passes between start and target");
        assert_eq!(field.player_pixels(), target);
    }

    fn levels_after_steps(mut fade: Fade, steps: usize) -> Vec<i32> {
        let mut levels = Vec::new();
        for _ in 0..=steps {
            levels.push(fade.level());
            fade.step();
        }
        levels
    }

    #[test]
    fn a_fade_out_takes_v_steps_and_reaches_black_at_the_last() {
        let levels = levels_after_steps(Fade::fade_out(100), 100);
        assert_eq!(levels[0], Fade::CLEAR);
        assert_eq!(levels[1], 254);
        assert_eq!(levels[50], 128);
        assert_eq!(levels[99], 3);
        assert_eq!(levels[100], 0);
        assert_eq!(
            Fade::fade_out(100).level(),
            Fade::CLEAR,
            "the first frame is not dimmed"
        );
    }

    #[test]
    fn a_fade_in_takes_v_steps_from_black_to_full_brightness() {
        let levels = levels_after_steps(Fade::fade_in(100), 100);
        assert_eq!(levels[0], 0);
        assert_eq!(levels[1], 2);
        assert_eq!(levels[50], 128);
        assert_eq!(levels[100], Fade::CLEAR);
    }

    #[test]
    fn the_two_fades_mirror_each_other_step_by_step() {
        for frames in [1, 4, 7, 30, 100] {
            let out = levels_after_steps(Fade::fade_out(frames), frames as usize);
            let back = levels_after_steps(Fade::fade_in(frames), frames as usize);
            for (down, up) in out.iter().zip(&back) {
                assert_eq!(down + up, Fade::CLEAR, "frames {frames}");
            }
        }
    }

    #[test]
    fn a_fade_of_no_frames_is_at_once_and_clear_is_full_brightness() {
        assert_eq!(Fade::fade_out(0).level(), 0);
        assert_eq!(Fade::fade_in(-3).level(), Fade::CLEAR);
        assert_eq!(Fade::clear().level(), Fade::CLEAR);
    }

    #[test]
    fn a_dimmed_frame_scales_its_colours_by_the_level() {
        let mut frame = vec![200_u8, 100, 50, 255, 10, 20, 30, 0];
        dim_frame(&mut frame, 0x80);
        assert_eq!(frame, vec![100, 50, 25, 255, 5, 10, 15, 0]);
        dim_frame(&mut frame, Fade::CLEAR);
        assert_eq!(frame, vec![100, 50, 25, 255, 5, 10, 15, 0]);
        dim_frame(&mut frame, 0);
        assert_eq!(frame, vec![0, 0, 0, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn a_placed_profile_actor_is_drawn_and_the_player_slots_are_not() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        for (accessor, slot, values) in [
            (93, 161, vec![82, 192]),
            (93, 9, vec![20, 20]),
            (93, 1, vec![30, 30]),
        ] {
            field.apply_script_event(&StoryEvent::ActorCommand {
                accessor,
                slot,
                values,
            });
        }
        field.step_script_lists();
        field.step_script_lists();
        assert_eq!(
            field.drawn_script_profiles(),
            vec![151],
            "only slot 161 has a profile and is not a player"
        );
        assert_eq!(field.script_actor_position(161), Some((82, 192)));
    }

    /// The shop's first menu (package 28, entry 1), as the record's text splits into lines.
    fn shop_menu() -> ChoiceMenu {
        let text = "Welcome to the Hercule City Z-Mart! How can I help you?\n\n-Buy\n-Sell\n\n-End";
        let units: Vec<u16> = text.encode_utf16().collect();
        ChoiceMenu::new(&split_lines(&units))
    }

    #[test]
    fn a_choice_box_draws_its_prompt_and_items_and_follows_the_cursor() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("assets/fonts are extracted");
        let draw = |menu: &ChoiceMenu| {
            let mut frame = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
            draw_choice(&mut frame, &text, menu);
            frame
        };
        let mut menu = shop_menu();
        let first = draw(&menu);
        let text_pixels = first
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == RGBA_TEXT)
            .count();
        assert!(
            text_pixels > 200,
            "the prompt and the three items are drawn: {text_pixels} pixels"
        );
        menu.step(&pressed(GameButton::Down));
        let moved = draw(&menu);
        assert_ne!(first, moved, "the cursor moved to Sell, so the box changed");
    }

    #[test]
    fn long_choice_prompt_aligns_highlight_and_never_overflows_box() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("assets/fonts are extracted");
        let prompt = "I admire your enthusiasm. However, many of these fighters have been training for hundreds, even thousands of years. Are you sure you're ready?\n-Yes\n-No";
        let units: Vec<u16> = prompt.encode_utf16().collect();
        let mut menu = ChoiceMenu::new(&split_lines(&units));
        menu.step(&pressed(GameButton::Down)); // Select "No" (bottom row)

        let mut frame = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
        draw_choice(&mut frame, &text, &menu);

        let bottom = usize::from(super::BOX_Y) + usize::from(super::TEXT_PANEL_HEIGHT);
        let highlight_rgba = [48, 72, 148, 255];
        let selected_text_rgba = [255, 240, 128, 255];

        let mut hl_min_y = usize::MAX;
        let mut hl_max_y = 0;
        let mut sel_min_y = usize::MAX;
        let mut sel_max_y = 0;

        for y in 0..FRAME_HEIGHT {
            for x in 0..FRAME_WIDTH {
                let idx = (y * FRAME_WIDTH + x) * 4;
                let px = [frame[idx], frame[idx + 1], frame[idx + 2], frame[idx + 3]];
                if px == highlight_rgba {
                    hl_min_y = hl_min_y.min(y);
                    hl_max_y = hl_max_y.max(y);
                } else if px == selected_text_rgba {
                    sel_min_y = sel_min_y.min(y);
                    sel_max_y = sel_max_y.max(y);
                }
            }
        }

        assert!(hl_min_y <= sel_min_y, "highlight top {hl_min_y} must cover selected text top {sel_min_y}");
        assert!(hl_max_y >= sel_max_y, "highlight bottom {hl_max_y} must cover selected text bottom {sel_max_y}");
        assert!(sel_max_y < bottom - 1, "selected text bottom {sel_max_y} must stay inside panel bottom {bottom}");
    }

    /// An input frame where `button` was just pressed.
    fn pressed(button: GameButton) -> GameInput {
        let mut input = GameInput::from_current_bits(0);
        input.advance(button.mask());
        input
    }

    /// A shop list of one supply and one equipment piece, opened at the shop's Items list.
    fn shop_entries() -> Vec<ShopEntry> {
        vec![
            ShopEntry {
                group: 0,
                item: 0,
                price: 100,
                stock: 0,
            },
            ShopEntry {
                group: 1,
                item: 5,
                price: 100,
                stock: 0,
            },
        ]
    }

    #[test]
    fn a_shop_list_draws_its_rows_and_follows_the_cursor() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let text = GameText::load(&assets).expect("assets/fonts are extracted");
        let supplies = SupplyTable::load(&assets.join("content").join("supplies.json"))
            .expect("supplies.json loads");
        let items =
            ItemTable::load(&assets.join("content").join("items.json")).expect("items.json loads");
        let tables = CombatTables::from_json(include_bytes!("../../../assets/content/combat.json"))
            .expect("combat.json loads");
        let mut state = GameState::new_game(&tables).expect("new game builds");
        let mut shop = ShopMenu::new(shop_entries());
        let draw = |shop: &ShopMenu, state: &GameState| {
            let mut frame = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];
            draw_shop(&mut frame, &text, &supplies, &items, shop, state);
            frame
        };
        let first = draw(&shop, &state);
        let text_pixels = first
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == RGBA_TEXT)
            .count();
        assert!(
            text_pixels > 300,
            "the header, two rows and the description are drawn: {text_pixels} pixels"
        );
        shop.step(&mut state, &pressed(GameButton::Down));
        let moved = draw(&shop, &state);
        assert_ne!(first, moved, "the cursor moved to the equipment row");

        // BUG-0033: verify translucent glass blending AND zero text pixels leaking into the
        // 4px gap (y=88..92) between the upper item card and lower description card.
        let mut glass_frame = vec![200u8; FRAME_WIDTH * FRAME_HEIGHT * 4];
        draw_shop(&mut glass_frame, &text, &supplies, &items, &shop, &state);
        let sample_off = (12 * FRAME_WIDTH + 120) * 4;
        assert!(
            glass_frame[sample_off] > 20 && glass_frame[sample_off] < 100,
            "shop card interior must blend translucently with underlying scene: {:?}",
            &glass_frame[sample_off..sample_off + 4]
        );
        for y in 88..92 {
            for x in 0..FRAME_WIDTH {
                let off = (y * FRAME_WIDTH + x) * 4;
                assert_eq!(
                    &glass_frame[off..off + 4],
                    &[200, 200, 200, 200],
                    "no shop text/highlight may overflow into the y=88..92 card gap at ({x},{y})"
                );
            }
        }
    }

    /// The minigame's buttons for values 0 to 5: A, B, Right, Left, Up, Down (`minigame.rs`).
    const MINIGAME_BUTTONS: [GameButton; 6] = [
        GameButton::A,
        GameButton::B,
        GameButton::Right,
        GameButton::Left,
        GameButton::Up,
        GameButton::Down,
    ];

    /// Runs the accessor 167 minigame through the cutscene screen with the right or a wrong answer,
    /// and returns the selection the script was given (1 win, 0 loss).
    fn play_minigame(correct: bool) -> Option<i32> {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene assets load");
        let mut field = FieldScene::load(&assets).expect("the field loads");
        let tables = CombatTables::from_json(
            &std::fs::read(assets.join("content").join("combat.json")).expect("combat.json"),
        )
        .expect("combat tables load");
        let state = GameState::new_game(&tables).expect("a new game state");
        assert!(flow.start(OPENING_SEQUENCE, state));
        flow.minigame = Some(WatchThis::new(2, &mut GameRng::from_state(0x1234, 0x5678)));
        let sequence = flow
            .minigame
            .as_ref()
            .map(WatchThis::sequence)
            .expect("the minigame is on screen");
        let answer: Vec<u16> = sequence
            .iter()
            .map(|value| {
                let shown = if correct { *value } else { (value + 1) % 6 };
                MINIGAME_BUTTONS[usize::from(shown)].mask()
            })
            .collect();
        let mut input = GameInput::default();
        let mut next = 0_usize;
        let mut held = 0_u16;
        for _ in 0..5_000 {
            let ready = flow
                .minigame
                .as_ref()
                .is_some_and(|game| game.view().title == Some(TITLE_TURN));
            held = if held != 0 {
                0
            } else if ready && next < answer.len() {
                next += 1;
                answer[next - 1]
            } else {
                0
            };
            let was_open = flow.minigame.is_some();
            input.advance(held);
            advance(&mut flow, &mut field, &input);
            if was_open && flow.minigame.is_none() {
                return flow.host.as_mut().and_then(|host| host.menu_result());
            }
        }
        None
    }

    /// The minigame's answers reach the script: the right sequence gives selection 1 (the fused
    /// win), a wrong one gives 0 (retry).
    #[test]
    fn the_minigame_answer_decides_the_script_result() {
        assert_eq!(play_minigame(true), Some(1), "the right answer wins");
        assert_eq!(play_minigame(false), Some(0), "a wrong answer loses");
    }

    #[test]
    fn pkg_128_bank_robbers_cutscene_completes_without_freezing() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        if !crate::launcher_byor::assets_are_ready(&assets) {
            return;
        }
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene flow loads");
        let mut field = FieldScene::load_map(
            &assets,
            buus_formats::field_view::MapKey {
                group: 3,
                area_id: 1,
                selector: 1,
            },
        )
        .expect("map (3,1,1) loads");
        let mut state = field.live_state().clone();
        let _ = state.flags.set(16);
        let _ = state.flags.set(17);
        assert!(flow.start(128, state), "PKG 128 starts");
        let mut input = GameInput::default();
        let mut ended = false;
        for frame in 0..4000 {
            let bits = if frame % 4 == 0 {
                buus_formats::input::GameButton::A.mask()
            } else {
                0
            };
            input.advance(bits);
            let (done, _) = advance(&mut flow, &mut field, &input);
            if done {
                ended = true;
                break;
            }
        }
        assert!(
            ended,
            "PKG 128 froze! dialogue={} diag={:?} map={:?} script_busy={} camera_pan_busy={} warp={:?}",
            flow.runner.as_ref().is_some_and(|r| r.dialogue().is_some()),
            flow.diagnostics,
            field.map_key(),
            field.script_busy(),
            field.camera_pan_busy(),
            flow.warp,
        );
    }

    /// BUG-0026: Satan City Bank Robbery intro (PKG 125) must transform Gohan into Super Saiyan
    /// via `accessor 60 (slot=0, 0x2e)` without freezing, and PKG 128 must revert him back to base
    /// Gohan via `accessor 60 (slot=0, 0x30)`.
    #[test]
    fn pkg_125_bank_robbery_intro_transforms_gohan_ssj_and_pkg_128_reverts() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        if !crate::launcher_byor::assets_are_ready(&assets) {
            return;
        }
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene flow loads");
        let mut field = FieldScene::load_map(
            &assets,
            buus_formats::field_view::MapKey {
                group: 3,
                area_id: 1,
                selector: 1,
            },
        )
        .expect("map (3,1,1) loads");
        // Set Gohan (leader record 1, character_id 10, base profile 97) as active leader.
        let mut state = field.live_state().clone();
        let _ = state.set_leader(1);
        field.adopt_sequence_state(state.clone());
        assert_eq!(field.transformation.active_form(), None);

        assert!(flow.start(125, state), "PKG 125 starts");
        let mut input = GameInput::default();
        let mut ended = false;
        let mut saw_animating = false;
        for frame in 0..4000 {
            let bits = if frame % 4 == 0 {
                buus_formats::input::GameButton::A.mask()
            } else {
                0
            };
            input.advance(bits);
            let (done, _) = advance(&mut flow, &mut field, &input);
            if field.transformation_busy() {
                saw_animating = true;
            }
            if done {
                ended = true;
                break;
            }
        }
        assert!(ended, "PKG 125 must complete without freezing; diag={:?}", flow.diagnostics);
        assert!(
            saw_animating,
            "PKG 125 must play the Super Saiyan transformation animation; diag={:?} active={:?} phase={:?}",
            flow.diagnostics,
            field.transformation.active_form(),
            field.transformation.phase(),
        );
        assert_eq!(
            field.transformation.active_form(),
            Some(buus_formats::techniques::TransformKind::SuperSaiyan),
            "Gohan must remain Super Saiyan after PKG 125"
        );
        assert!(
            !field.transformation_busy(),
            "transformation animation must finish before combat starts"
        );
        // BUG-0027: PKG 125 must bind and walk the real map civilians (204, 180, 294) down to y=232
        // (and despawn 205 & 181), rather than spawning duplicates at (0,0) and losing them in PKG 128.
        assert_eq!(field.script_actor_position(204), Some((392, 232)));
        assert_eq!(field.script_actor_position(180), Some((352, 232)));
        assert_eq!(field.script_actor_position(294), Some((424, 232)));
        assert_eq!(field.script_actor_position(205), None);
        assert_eq!(field.script_actor_position(181), None);

        // Simulate returning to field after PKG 125 (where clear_duplicate_cutscene_actors runs).
        field.clear_duplicate_cutscene_actors();
        assert_eq!(
            field.script_actor_position(204),
            Some((392, 232)),
            "bound crowd NPC 204 must survive clear_duplicate_cutscene_actors"
        );

        // Now run PKG 128 (after defeating both robbers) and verify:
        // 1. Gohan reverts to base form.
        // 2. All three civilians (204, 180, 294) stay present after flag 18 is set and walk back to
        //    the bank entrance for the "Who was that Gold Fighter?" crowd cutscene.
        // 3. Videl (slot 286) spawns and enters the scene.
        let mut state_after = field.live_state().clone();
        let _ = state_after.flags.set(16);
        let _ = state_after.flags.set(17);
        assert!(flow.start(128, state_after), "PKG 128 starts");
        let mut reverted_ended = false;
        let mut saw_all_three_civilians_at_bank = false;
        let mut saw_videl = false;
        for frame in 0..4000 {
            let bits = if frame % 4 == 0 {
                buus_formats::input::GameButton::A.mask()
            } else {
                0
            };
            input.advance(bits);
            let (done, _) = advance(&mut flow, &mut field, &input);
            if field.script_actor_position(204) == Some((392, 144))
                && field.script_actor_position(180) == Some((352, 160))
                && field.script_actor_position(294) == Some((424, 152))
            {
                saw_all_three_civilians_at_bank = true;
            }
            if field.script_actor_position(286).is_some() {
                saw_videl = true;
            }
            if done {
                reverted_ended = true;
                break;
            }
        }
        assert!(reverted_ended, "PKG 128 must complete without freezing");
        assert!(
            saw_all_three_civilians_at_bank,
            "all 3 bank civilians (204, 180, 294) must walk back to the bank during PKG 128"
        );
        assert!(saw_videl, "Videl (slot 286) must spawn during PKG 128");
        assert_eq!(
            field.transformation.active_form(),
            None,
            "Gohan must revert to base form during PKG 128"
        );
    }

    /// BUG-0037: Viewing the Sprint Records chalkboard (PKG 171) pushes the classroom map via
    /// accessor 113, warps to `(3, 24, 1)`, shows the records, and returns cleanly to `(3, 11, 1)`
    /// via accessor 117 instead of stranding Gohan on the chalkboard.
    #[test]
    fn pkg_171_sprint_records_chalkboard_returns_to_origin_map() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        if !crate::launcher_byor::assets_are_ready(&assets) {
            return;
        }
        let origin = buus_formats::field_view::MapKey {
            group: 3,
            area_id: 11,
            selector: 1,
        };
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene flow loads");
        let mut field = FieldScene::load_map(&assets, origin).expect("map (3,11,1) loads");
        let state = field.live_state().clone();
        assert!(flow.start(171, state), "PKG 171 starts");
        let mut input = GameInput::default();
        let mut saw_chalkboard = false;
        let mut ended = false;
        for frame in 0..2000 {
            let bits = if frame % 4 == 0 {
                buus_formats::input::GameButton::A.mask()
            } else {
                0
            };
            input.advance(bits);
            let (done, _) = advance(&mut flow, &mut field, &input);
            if field.map_key().area_id == 24 {
                saw_chalkboard = true;
            }
            if done {
                ended = true;
                break;
            }
        }
        assert!(ended, "PKG 171 must finish cleanly");
        assert!(saw_chalkboard, "PKG 171 must warp to chalkboard (3,24,1)");
        assert_eq!(
            field.map_key(),
            origin,
            "accessor 117 must return Gohan from (3,24,1) back to (3,11,1)"
        );
    }

    /// BUG-0038: World Map Circle takeoff (PKG 130 -> PKG 515) emits `StoryEvent::SpawnFade`
    /// (`accessor 118` / `0x76`) to warp Gohan onto World Map `(0, 50, 1)` at `(2512, 1128)`.
    #[test]
    fn pkg_130_world_map_circle_warps_to_world_map_0_50_1() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        if !crate::launcher_byor::assets_are_ready(&assets) {
            return;
        }
        let origin = buus_formats::field_view::MapKey {
            group: 3,
            area_id: 1,
            selector: 1,
        };
        let mut flow = CutsceneFlow::load(&assets).expect("cutscene flow loads");
        let mut field = FieldScene::load_map(&assets, origin).expect("map (3,1,1) loads");
        let state = field.live_state().clone();
        assert!(flow.start(130, state), "PKG 130 starts");
        let mut input = GameInput::default();
        let mut ended = false;
        for frame in 0..2000 {
            let bits = if frame % 4 == 0 {
                buus_formats::input::GameButton::A.mask()
            } else {
                0
            };
            input.advance(bits);
            let (done, _) = advance(&mut flow, &mut field, &input);
            if done {
                ended = true;
                break;
            }
        }
        assert!(ended, "PKG 130 takeoff must finish cleanly");
        assert_eq!(
            field.map_key(),
            buus_formats::field_view::MapKey {
                group: 0,
                area_id: 50,
                selector: 1,
            },
            "accessor 118 SpawnFade must warp Gohan to World Map (0, 50, 1)"
        );
        // Verify World Map Earth terrain renders across the full 16:9 viewport (no black void).
        let wm_frame = field
            .compose_viewport(buus_formats::field_camera::WIDESCREEN_16_9_VIEWPORT)
            .expect("World Map 16:9 frame renders");
        let non_black = wm_frame
            .0
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
            .count();
        assert!(
            non_black > 426 * 240 / 2,
            "World Map (0,50,1) must render real 8bpp Earth terrain, not black void (got {non_black} non-black px)"
        );
        // Drain the World Map enter script and clear post-warp zone_fade (64 frames) while flying.
        let _ = field.pending_zone_program.take();
        let mut idle_input = GameInput::default();
        for _ in 0..70 {
            idle_input.advance(0);
            field.step(&idle_input);
        }
        // E2E fly to West City landing zone (1193..1312, 1113..1296) and press A to land!
        field.pose_player((1240, 1180), 0, false);
        let mut a_input = GameInput::default();
        a_input.advance(buus_formats::input::GameButton::A.mask());
        field.step(&a_input);
        if let Some(land_prog) = field.pending_zone_program.take() {
            flow.start_program(land_prog, field.state_for_cutscene());
            let mut landed = false;
            for frame in 0..1000 {
                let bits = if frame % 4 == 0 {
                    buus_formats::input::GameButton::A.mask()
                } else {
                    0
                };
                input.advance(bits);
                let (done, _) = advance(&mut flow, &mut field, &input);
                if done {
                    landed = true;
                    break;
                }
            }
            assert!(landed, "West City landing sequence must complete cleanly");
        }
        assert_eq!(
            field.map_key(),
            buus_formats::field_view::MapKey {
                group: 4,
                area_id: 1,
                selector: 1,
            },
            "Landing at West City from World Map must warp Gohan into West City (4, 1, 1); diag={:?}",
            flow.diagnostics,
        );
        assert!(
            field.live_state().flags.get(398).unwrap_or(false),
            "West City visit flag 398 must be set on landing"
        );
        // BUG-0042: verify accessor 69 (0x45) glides Gohan smoothly down from the sky staging
        // point (416, 264) onto West City's World Map pad (416, 360).
        for _ in 0..80 {
            idle_input.advance(0);
            field.step(&idle_input);
        }
        assert_eq!(
            field.player_pixels(),
            (416, 360),
            "BUG-0042: Gohan must glide down onto West City's World Map pad (416, 360)"
        );
    }
}
