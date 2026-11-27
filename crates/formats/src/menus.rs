//! Title, main menu, Start submenu and Options screens (GBA scene classes `0x0804A404` title,
//! `0x080494D8` main menu, `0x08049B00` Start submenu, `0x0804A430` Options).
//!
//! `MenuState::step` reads one frame of input and returns the outcome and the sound to play.
//! `MenuState::text` and `MenuState::value_rows` describe what to draw; the caller owns the font
//! and the renderer. Nothing here depends on Bevy.
//!
//! Sources: labels `0x08005FBE`/`0x080060A8` (fields: id, neighbours, text id, x, y, event code,
//! flag byte); label navigation `0x08005FD4`; label confirm `0x08006182`; option row adjust
//! `0x080069E6`; scene events `0x080052C4` (title and main menu), `0x0801E578` (Start submenu),
//! `0x08006512` (Options); option setters `0x080065E4`, `0x08006AB8`, `0x08006ACA`.
//! Behaviour that was not decoded is marked "assumed" in the comments and in `docs/re/scenes.md`.

use crate::input::{GameButton, GameInput};
use crate::save::{OPTION_MAX, OptionsRecord};

/// Song index started by the title enter (`0x080053CC`, song at `0x083BBB10` = table + 20 * 45).
pub const TITLE_SONG: u32 = 45;

/// Sound bank: `sfx_play` takes the entry address, and the index is `(address - base) / stride`.
const SFX_BANK_BASE: u32 = 0x0831_92A8;
const SFX_BANK_STRIDE: u32 = 12;

/// Text id of the Options page header (`FUN_08006718` takes text id 2, "Options"). It is drawn at
/// (0x78, 0x10), centred, in the large font, in the caller's colour.
pub const OPTIONS_HEADER_STRING: u16 = 2;
pub const OPTIONS_HEADER_X: i32 = 0x78;
pub const OPTIONS_HEADER_Y: i32 = 0x10;

/// Value bar x and width of the three option rows. `FUN_08006880` gets frame x 0x6D and right edge
/// 0xDD, and it sets the bar to start one pixel inside the frame and to be two pixels narrower:
/// x = 0x6D + 1 and width = 0xDD - 0x6D - 2 = 0x6E. Both were checked against a capture (the red
/// fill starts at x = 110 and a value of 6 of 8 ends at x = 191).
const VALUE_FRAME_X: i32 = 0x6E;
const VALUE_FRAME_WIDTH: i32 = 0x6E;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuScreen {
    Title,
    MainMenu,
    StartMenu,
    Options,
    /// The Options tab of the pause menu (scene `0x080498F0`, entered by `0x080147B8`). It has the
    /// same three rows as the title's Options, plus Credits and Sleep side by side.
    PauseOptions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OptionSetting {
    SoundFx,
    Music,
    TextSpeed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SoundEffect {
    /// Cursor move or value change (`0x08005FD4`, `0x080069E6`): bank entry 39.
    Move,
    /// Confirm on a menu item (`0x080052C4`, `0x0801E578`, `0x08006512`): bank entry 40.
    Confirm,
}

impl SoundEffect {
    pub const fn bank_address(self) -> u32 {
        match self {
            Self::Move => 0x0831_947C,
            Self::Confirm => 0x0831_9488,
        }
    }

    pub const fn bank_index(self) -> u32 {
        (self.bank_address() - SFX_BANK_BASE) / SFX_BANK_STRIDE
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuOutcome {
    /// Stay on this screen.
    Stay,
    /// Switch to another menu (`scene_switch` in the original).
    Enter(MenuScreen),
    /// Start submenu "Single Player" (`0x0804947C`, the save or game select screen, not ported).
    SaveGameSelect,
    /// Start submenu "Multiplayer" (`0x0804B5AC`, not identified).
    Multiplayer,
    /// The pause Options' Credits row: the Credits screen is pushed (`0x08014AC8` code 0).
    Credits,
    /// The pause Options' Sleep row: the pause closes and the sleep message opens on the field
    /// (`0x08014AC8` code 4).
    Sleep,
    /// START on the pause Options closes the pause menu (`0x08014BBC` returns 1 on START).
    Leave,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MenuStep {
    pub outcome: MenuOutcome,
    pub sound: Option<SoundEffect>,
}

impl MenuStep {
    const fn stay() -> Self {
        Self {
            outcome: MenuOutcome::Stay,
            sound: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextItem {
    pub string_id: u16,
    pub x: i32,
    pub y: i32,
    /// Alignment flag of the label (`FUN_080060A8` argument 12, copied into the text object by the
    /// label's draw method `0x08006143`). Bits 0-1 of the text state: 0 left, 1 centre.
    pub align: u8,
    /// True for the large (mixed-case) font. The title and Start labels are capitals in the capture
    /// (the small font); the Options labels and Credits are mixed case (the large font). The font
    /// choice comes from the page, which is measured, not from the label flag, which is not.
    pub large: bool,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValueRow {
    pub setting: OptionSetting,
    pub value: u8,
    pub frame_x: i32,
    pub frame_y: i32,
    pub frame_width: i32,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Target {
    Screen(MenuScreen),
    SaveGameSelect,
    Multiplayer,
    Credits,
    Sleep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Item {
    string_id: u16,
    x: i32,
    y: i32,
    align: u8,
    /// Neighbour indexes. An index past the end of the list is a dead neighbour (see `move_to`).
    up: usize,
    down: usize,
    /// Horizontal neighbours (`0x08005FD4` cases 2 and 3). `None` is the original's -1.
    left: Option<usize>,
    right: Option<usize>,
    /// Option row whose value Left and Right change (`0x080069E6`), if any.
    setting: Option<OptionSetting>,
    /// Target of confirm, if the item has an event code (`-1` in the original means none).
    target: Option<Target>,
}

const TITLE_ITEMS: [Item; 2] = [
    Item {
        string_id: 1,
        x: 0x78,
        y: 0x78,
        align: 1,
        up: 1,
        down: 1,
        left: None,
        right: None,
        setting: None,
        target: Some(Target::Screen(MenuScreen::StartMenu)),
    },
    Item {
        string_id: 2,
        x: 0x78,
        y: 0x86,
        align: 1,
        up: 0,
        // Down from Options wraps to Start (`FUN_08005228` gives the Options label down = 0; the
        // label constructor is `FUN_080060A8`). Confirmed in the emulator: Down on Options selects Start.
        down: 0,
        left: None,
        right: None,
        setting: None,
        target: Some(Target::Screen(MenuScreen::Options)),
    },
];

const START_ITEMS: [Item; 2] = [
    Item {
        string_id: 3,
        x: 0x78,
        y: 0x78,
        align: 1,
        up: 1,
        down: 1,
        left: None,
        right: None,
        setting: None,
        target: Some(Target::SaveGameSelect),
    },
    Item {
        string_id: 4,
        x: 0x78,
        y: 0x86,
        align: 1,
        up: 0,
        down: 0,
        left: None,
        right: None,
        setting: None,
        target: Some(Target::Multiplayer),
    },
];

const OPTION_ITEMS: [Item; 4] = [
    Item {
        string_id: 16,
        x: 0x10,
        y: 0x28,
        align: 0,
        up: 3,
        down: 1,
        left: None,
        right: None,
        setting: Some(OptionSetting::SoundFx),
        target: None,
    },
    Item {
        string_id: 17,
        x: 0x10,
        y: 0x3A,
        align: 0,
        up: 0,
        down: 2,
        left: None,
        right: None,
        setting: Some(OptionSetting::Music),
        target: None,
    },
    Item {
        string_id: 18,
        x: 0x10,
        y: 0x4C,
        align: 0,
        up: 1,
        down: 3,
        left: None,
        right: None,
        setting: Some(OptionSetting::TextSpeed),
        target: None,
    },
    // "Credits": the original gives its event code as -1, so confirm does nothing.
    Item {
        string_id: 20,
        x: 0x78,
        y: 0x70,
        align: 1,
        up: 2,
        down: 0,
        left: None,
        right: None,
        setting: None,
        target: None,
    },
];

/// The pause Options list (`0x080147B8`): the title's three rows, then Credits (text 20, x 0x46)
/// and Sleep (text 19, x 0xAA) on one line, linked to each other by Left and Right. Both are
/// centred at y 0x70. Their confirm events are -1 in the original, so neither has a target here.
const PAUSE_OPTION_ITEMS: [Item; 5] = [
    OPTION_ITEMS[0],
    OPTION_ITEMS[1],
    OPTION_ITEMS[2],
    Item {
        string_id: 20,
        x: 0x46,
        y: 0x70,
        align: 1,
        up: 2,
        down: 0,
        left: Some(4),
        right: Some(4),
        setting: None,
        target: Some(Target::Credits),
    },
    Item {
        string_id: 19,
        x: 0xAA,
        y: 0x70,
        align: 1,
        up: 2,
        down: 0,
        left: Some(3),
        right: Some(3),
        setting: None,
        target: Some(Target::Sleep),
    },
];

fn items(screen: MenuScreen) -> &'static [Item] {
    match screen {
        MenuScreen::Title | MenuScreen::MainMenu => &TITLE_ITEMS,
        MenuScreen::StartMenu => &START_ITEMS,
        MenuScreen::Options => &OPTION_ITEMS,
        MenuScreen::PauseOptions => &PAUSE_OPTION_ITEMS,
    }
}

fn value_frame_y(setting: OptionSetting) -> i32 {
    match setting {
        OptionSetting::SoundFx => 0x21,
        OptionSetting::Music => 0x33,
        OptionSetting::TextSpeed => 0x45,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MenuState {
    screen: MenuScreen,
    selected: usize,
    options: OptionsRecord,
}

impl MenuState {
    /// A screen with its first item selected (the original zeroes the selection on enter).
    pub fn new(screen: MenuScreen, options: OptionsRecord) -> Self {
        Self {
            screen,
            selected: 0,
            options,
        }
    }

    pub fn screen(&self) -> MenuScreen {
        self.screen
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn options(&self) -> OptionsRecord {
        self.options
    }

    /// Replaces the option values and keeps the screen and the cursor.
    pub fn set_options(&mut self, options: OptionsRecord) {
        self.options = options;
    }

    /// Song the screen starts on enter, if any. Only the title starts a song (`0x080053CC`); the
    /// caller starts it unless it is already playing.
    pub fn enter_song(&self) -> Option<u32> {
        match self.screen {
            MenuScreen::Title => Some(TITLE_SONG),
            MenuScreen::MainMenu
            | MenuScreen::StartMenu
            | MenuScreen::Options
            | MenuScreen::PauseOptions => None,
        }
    }

    pub fn value(&self, setting: OptionSetting) -> u8 {
        match setting {
            OptionSetting::SoundFx => self.options.sfx_volume,
            OptionSetting::Music => self.options.music_volume,
            OptionSetting::TextSpeed => self.options.option0,
        }
    }

    /// Advances one frame. Checks happen in the original's order: a value row takes Left and
    /// Right; otherwise the selected label takes Up and Down, and then confirm (A or Start).
    /// Presses are edge-triggered (`just_pressed`), so holding a button does not repeat.
    pub fn step(&mut self, input: &GameInput) -> MenuStep {
        let screen_items = items(self.screen);
        let Some(current) = screen_items.get(self.selected).copied() else {
            return MenuStep::stay();
        };

        if let Some(setting) = current.setting {
            let delta = if input.just_pressed(GameButton::Left) {
                Some(-1_i16)
            } else if input.just_pressed(GameButton::Right) {
                Some(1_i16)
            } else {
                None
            };
            if let Some(delta) = delta {
                return if self.adjust(setting, delta) {
                    MenuStep {
                        outcome: MenuOutcome::Stay,
                        sound: Some(SoundEffect::Move),
                    }
                } else {
                    MenuStep::stay()
                };
            }
        }

        let neighbour = if input.just_pressed(GameButton::Up) {
            Some(current.up)
        } else if input.just_pressed(GameButton::Down) {
            Some(current.down)
        } else {
            None
        };
        if let Some(index) = neighbour {
            return self.move_to(screen_items, index);
        }
        let horizontal = if input.just_pressed(GameButton::Left) {
            current.left
        } else if input.just_pressed(GameButton::Right) {
            current.right
        } else {
            None
        };
        if let Some(index) = horizontal {
            return self.move_to(screen_items, index);
        }

        if self.screen == MenuScreen::PauseOptions && input.just_pressed(GameButton::Start) {
            return MenuStep {
                outcome: MenuOutcome::Leave,
                sound: Some(SoundEffect::Confirm),
            };
        }
        if input.just_pressed(GameButton::A) || input.just_pressed(GameButton::Start) {
            return match current.target {
                Some(target) => MenuStep {
                    outcome: self.outcome_of(target),
                    sound: match target {
                        Target::Credits | Target::Sleep => None,
                        Target::Screen(_) | Target::SaveGameSelect | Target::Multiplayer => {
                            Some(SoundEffect::Confirm)
                        }
                    },
                },
                None => MenuStep::stay(),
            };
        }

        // ASSUMED: the original's B handling was not decoded. The Options "back" event (code 1)
        // goes to the main menu, and the Start submenu goes back to the title. The pause Options
        // tab is closed by the pause menu itself, so B does nothing here.
        if input.just_pressed(GameButton::B) {
            let outcome = match self.screen {
                MenuScreen::Options => MenuOutcome::Enter(MenuScreen::MainMenu),
                MenuScreen::StartMenu => MenuOutcome::Enter(MenuScreen::Title),
                MenuScreen::Title | MenuScreen::MainMenu | MenuScreen::PauseOptions => {
                    MenuOutcome::Stay
                }
            };
            return MenuStep {
                outcome,
                sound: None,
            };
        }

        MenuStep::stay()
    }

    fn move_to(&mut self, screen_items: &[Item], index: usize) -> MenuStep {
        // A dead neighbour (past the end of the list) is treated as "no move". The original would
        // select that index, which matches no item, and the screen would stop responding. This
        // differs from the original on purpose.
        if index < screen_items.len() {
            self.selected = index;
            MenuStep {
                outcome: MenuOutcome::Stay,
                sound: Some(SoundEffect::Move),
            }
        } else {
            MenuStep::stay()
        }
    }

    fn outcome_of(&self, target: Target) -> MenuOutcome {
        match target {
            Target::Screen(screen) => MenuOutcome::Enter(screen),
            Target::SaveGameSelect => MenuOutcome::SaveGameSelect,
            Target::Multiplayer => MenuOutcome::Multiplayer,
            Target::Credits => MenuOutcome::Credits,
            Target::Sleep => MenuOutcome::Sleep,
        }
    }

    /// Changes one option by `delta`, limited to `0..=OPTION_MAX`. Returns false at the limit,
    /// which plays no sound (the original checks the bound before it plays).
    fn adjust(&mut self, setting: OptionSetting, delta: i16) -> bool {
        let slot = match setting {
            OptionSetting::SoundFx => &mut self.options.sfx_volume,
            OptionSetting::Music => &mut self.options.music_volume,
            OptionSetting::TextSpeed => &mut self.options.option0,
        };
        let next = i16::from(*slot) + delta;
        if !(0..=i16::from(OPTION_MAX)).contains(&next) {
            return false;
        }
        let Ok(next) = u8::try_from(next) else {
            return false;
        };
        if next == *slot {
            return false;
        }
        *slot = next;
        true
    }

    /// Labels to draw, in list order.
    pub fn text(&self) -> Vec<TextItem> {
        items(self.screen)
            .iter()
            .enumerate()
            .map(|(index, item)| TextItem {
                string_id: item.string_id,
                x: item.x,
                y: item.y,
                align: item.align,
                large: matches!(self.screen, MenuScreen::Options | MenuScreen::PauseOptions),
                selected: index == self.selected,
            })
            .collect()
    }

    /// Option value rows (Options screen only). The frame position is from the cursor objects
    /// (`FUN_08006880`). Whether the original draws the frame only when selected is not confirmed,
    /// so `selected` is reported and the caller decides.
    pub fn value_rows(&self) -> Vec<ValueRow> {
        if !matches!(self.screen, MenuScreen::Options | MenuScreen::PauseOptions) {
            return Vec::new();
        }
        items(self.screen)
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let setting = item.setting?;
                Some(ValueRow {
                    setting,
                    value: self.value(setting),
                    frame_x: VALUE_FRAME_X,
                    frame_y: value_frame_y(setting),
                    frame_width: VALUE_FRAME_WIDTH,
                    selected: index == self.selected,
                })
            })
            .collect()
    }
}

/// Scene vtable of the single-player Select Game screen (`0x0804947C`, `vt[1] = 0x08005A5A`,
/// `vt[8] = 0x08005ABE`), entered from Start submenu code 0 (`FUN_0801E578`).
pub const SELECT_GAME_SCENE_VTABLE: u32 = 0x0804_947C;
/// Scene vtable of the Multiplayer menu (`0x0804B5AC`, `vt[1] = 0x0801E7B4`,
/// `vt[8] = 0x0801E84A`), entered from Start submenu code 1 (`FUN_0801E578`).
pub const MULTIPLAYER_MENU_VTABLE: u32 = 0x0804_B5AC;
/// Scene vtable of the multiplayer link-wait dialog (`0x0804AEBC`, `DAT_0801E9FC`), pushed by
/// `FUN_0801E84A` with mode byte `+0x11C = 2` (Dojo) or `1` (Trading Post).
pub const MULTIPLAYER_LINK_WAIT_VTABLE: u32 = 0x0804_AEBC;
/// Scene vtable of the multiplayer save-slot picker (`0x08049B2C`, `DAT_0801EA00`), entered after
/// link-wait returns `2`, with mode `+0x2F8 = 1` (Dojo) or `0` (Trading Post).
pub const MULTIPLAYER_SAVE_SELECT_VTABLE: u32 = 0x0804_9B2C;
/// Scene vtable of the title Options screen (`0x0804A430`, `vt[1] = 0x080062D8`,
/// `vt[8] = 0x08006512`).
pub const OPTIONS_SCENE_VTABLE: u32 = 0x0804_A430;
/// Scene vtable switched to by `FUN_08006512` code 1 (`DAT_080065B0` = MainMenu `0x080494D8`).
pub const OPTIONS_BACK_SCENE_VTABLE: u32 = 0x0804_94D8;

/// String table ids used by the Multiplayer menu (`FUN_0801E7B4`) and save-slot pickers
/// (`FUN_0801E578`, `FUN_0801E84A`).
pub const SELECT_GAME_HEADER_STRING: u16 = 9;
pub const NEW_GAME_EMPTY_STRING: u16 = 10;
pub const EMPTY_GAME_STRING: u16 = 13;
pub const MULTIPLAYER_DOJO_STRING: u16 = 0x5F;
pub const MULTIPLAYER_TRADING_POST_STRING: u16 = 0x4F;
pub const MULTIPLAYER_SELECT_SAVE_STRING: u16 = 0x5E;

/// Result of the title Options `vt[8]` event handler (`FUN_08006512`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OptionsEventAction {
    /// Code 0 (A-button footer widget `FUN_08013E64` at `(0x0C, 0x84)`): plays confirm SFX 40,
    /// pushes Credits (`FUN_080335BC(0, 0)` + `scene_push`), then restores the backdrop & palette.
    OpenCredits,
    /// Code 1 (B-button footer widget `FUN_08013E64` at `(w + 0x1E, 0x84)`): plays confirm SFX 40
    /// and switches (`scene_switch`) to MainMenu (`0x080494D8`).
    BackToMainMenu,
    /// Any other event code is ignored (`return 0`).
    Ignored,
}

/// Decodes `FUN_08006512` (`0x0804A430::vt[8]`) event codes `0` and `1`.
#[must_use]
pub const fn dispatch_options_event(code: i32) -> (OptionsEventAction, Option<SoundEffect>) {
    match code {
        0 => (OptionsEventAction::OpenCredits, Some(SoundEffect::Confirm)),
        1 => (
            OptionsEventAction::BackToMainMenu,
            Some(SoundEffect::Confirm),
        ),
        _ => (OptionsEventAction::Ignored, None),
    }
}

/// Save-slot picker configuration passed to `FUN_08005460(ptr, header, empty, 1)` plus `+0x2F8`
/// mode word (`FUN_0801E578` for Single Player, `FUN_0801E84A` for Multiplayer).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectGameConfig {
    pub scene_vtable: u32,
    pub header_string_id: u16,
    pub empty_string_id: u16,
    pub mode_flag: u32,
}

impl SelectGameConfig {
    /// Single-player Select Game (`FUN_0801E578` code 0 -> `0x0804947C`).
    #[must_use]
    pub const fn single_player() -> Self {
        Self {
            scene_vtable: SELECT_GAME_SCENE_VTABLE,
            header_string_id: SELECT_GAME_HEADER_STRING,
            empty_string_id: NEW_GAME_EMPTY_STRING,
            mode_flag: 0,
        }
    }

    /// Multiplayer Dojo save picker (`FUN_0801E84A` code 0 -> `0x08049B2C`, `+0x2F8 = 1`).
    #[must_use]
    pub const fn multiplayer_dojo() -> Self {
        Self {
            scene_vtable: MULTIPLAYER_SAVE_SELECT_VTABLE,
            header_string_id: MULTIPLAYER_SELECT_SAVE_STRING,
            empty_string_id: EMPTY_GAME_STRING,
            mode_flag: 1,
        }
    }

    /// Multiplayer Trading Post save picker (`FUN_0801E84A` code 1 -> `0x08049B2C`, `+0x2F8 = 0`).
    #[must_use]
    pub const fn multiplayer_trading_post() -> Self {
        Self {
            scene_vtable: MULTIPLAYER_SAVE_SELECT_VTABLE,
            header_string_id: MULTIPLAYER_SELECT_SAVE_STRING,
            empty_string_id: EMPTY_GAME_STRING,
            mode_flag: 0,
        }
    }
}

/// Selection on the Multiplayer menu (`0x0804B5AC`, `FUN_0801E7B4` / `FUN_0801E84A`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MultiplayerChoice {
    /// Item 0 (`"Dojo"`, string `0x5F` at `(0x78, 0x78)`): link-wait mode `2`, save-picker mode `1`.
    Dojo,
    /// Item 1 (`"Trading Post"`, string `0x4F` at `(0x78, 0x86)`): link-wait mode `1`, save-picker mode `0`.
    TradingPost,
}

impl MultiplayerChoice {
    /// Link-wait mode byte written to `0x0804AEBC + 0x11C` (`FUN_0801E84A`).
    #[must_use]
    pub const fn link_wait_mode(self) -> u8 {
        match self {
            Self::Dojo => 2,
            Self::TradingPost => 1,
        }
    }

    /// Save-slot picker configuration entered when link-wait returns `2`.
    #[must_use]
    pub const fn save_select_config(self) -> SelectGameConfig {
        match self {
            Self::Dojo => SelectGameConfig::multiplayer_dojo(),
            Self::TradingPost => SelectGameConfig::multiplayer_trading_post(),
        }
    }
}

/// Two-item Multiplayer submenu (`0x0804B5AC`, `FUN_0801E7B4` / `FUN_0801E84A`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MultiplayerMenuState {
    selected: usize,
}

impl MultiplayerMenuState {
    /// Currently highlighted choice (0 = Dojo, 1 = Trading Post).
    #[must_use]
    pub const fn selected_choice(&self) -> MultiplayerChoice {
        if self.selected == 0 {
            MultiplayerChoice::Dojo
        } else {
            MultiplayerChoice::TradingPost
        }
    }

    /// Returns the two centered label items (`"Dojo"` at `(0x78, 0x78)`, `"Trading Post"` at
    /// `(0x78, 0x86)`).
    #[must_use]
    pub fn text(&self) -> [TextItem; 2] {
        [
            TextItem {
                string_id: MULTIPLAYER_DOJO_STRING,
                x: 0x78,
                y: 0x78,
                align: 1,
                large: false,
                selected: self.selected == 0,
            },
            TextItem {
                string_id: MULTIPLAYER_TRADING_POST_STRING,
                x: 0x78,
                y: 0x86,
                align: 1,
                large: false,
                selected: self.selected == 1,
            },
        ]
    }

    /// Advances one frame of Multiplayer menu input: Up/Down toggles between Dojo and Trading Post
    /// with `SoundEffect::Move`; A/Start confirms with `SoundEffect::Confirm`.
    pub fn step(&mut self, input: &GameInput) -> (Option<MultiplayerChoice>, Option<SoundEffect>) {
        if input.just_pressed(GameButton::Up) || input.just_pressed(GameButton::Down) {
            self.selected = 1 - self.selected;
            return (None, Some(SoundEffect::Move));
        }
        if input.just_pressed(GameButton::A) || input.just_pressed(GameButton::Start) {
            return (Some(self.selected_choice()), Some(SoundEffect::Confirm));
        }
        (None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuOutcome, MenuScreen, MenuState, OptionSetting, SoundEffect, TITLE_SONG};
    use crate::input::{GameButton, GameInput};
    use crate::save::OptionsRecord;

    fn press(menu: &mut MenuState, button: GameButton) -> super::MenuStep {
        menu.step(&GameInput::from_current_bits(button.mask()))
    }

    fn fresh(screen: MenuScreen) -> MenuState {
        MenuState::new(screen, OptionsRecord::default())
    }

    #[test]
    fn title_items_point_at_each_other_and_down_from_options_selects_start() {
        let mut menu = fresh(MenuScreen::Title);
        assert_eq!(menu.selected(), 0);
        let step = press(&mut menu, GameButton::Up);
        assert_eq!(menu.selected(), 1);
        assert_eq!(step.sound, Some(SoundEffect::Move));
        let step = press(&mut menu, GameButton::Down);
        assert_eq!(menu.selected(), 0);
        assert_eq!(step.sound, Some(SoundEffect::Move));
        let step = press(&mut menu, GameButton::Down);
        assert_eq!(menu.selected(), 1);
        assert_eq!(step.outcome, MenuOutcome::Stay);
    }

    #[test]
    fn title_options_never_selects_a_missing_item() {
        let mut menu = fresh(MenuScreen::Title);
        for button in [
            GameButton::Down,
            GameButton::Up,
            GameButton::Down,
            GameButton::Down,
        ] {
            press(&mut menu, button);
            assert!(menu.selected() < menu.text().len());
        }
    }

    #[test]
    fn title_confirm_routes_to_start_menu_and_options() {
        let mut menu = fresh(MenuScreen::Title);
        let step = press(&mut menu, GameButton::A);
        assert_eq!(step.outcome, MenuOutcome::Enter(MenuScreen::StartMenu));
        assert_eq!(step.sound, Some(SoundEffect::Confirm));

        let mut menu = fresh(MenuScreen::Title);
        press(&mut menu, GameButton::Up);
        let step = press(&mut menu, GameButton::Start);
        assert_eq!(step.outcome, MenuOutcome::Enter(MenuScreen::Options));
    }

    #[test]
    fn main_menu_shares_the_title_items() {
        let mut menu = fresh(MenuScreen::MainMenu);
        assert_eq!(menu.text().len(), 2);
        let step = press(&mut menu, GameButton::A);
        assert_eq!(step.outcome, MenuOutcome::Enter(MenuScreen::StartMenu));
    }

    #[test]
    fn start_menu_routes_single_player_and_multiplayer() {
        let mut menu = fresh(MenuScreen::StartMenu);
        let step = press(&mut menu, GameButton::A);
        assert_eq!(step.outcome, MenuOutcome::SaveGameSelect);

        let mut menu = fresh(MenuScreen::StartMenu);
        assert_eq!(
            press(&mut menu, GameButton::Down).sound,
            Some(SoundEffect::Move)
        );
        assert_eq!(menu.selected(), 1);
        let step = press(&mut menu, GameButton::A);
        assert_eq!(step.outcome, MenuOutcome::Multiplayer);
    }

    #[test]
    fn options_items_wrap_in_both_directions() {
        let mut menu = fresh(MenuScreen::Options);
        press(&mut menu, GameButton::Up);
        assert_eq!(menu.selected(), 3);
        press(&mut menu, GameButton::Down);
        assert_eq!(menu.selected(), 0);
        press(&mut menu, GameButton::Down);
        assert_eq!(menu.selected(), 1);
        press(&mut menu, GameButton::Down);
        assert_eq!(menu.selected(), 2);
        press(&mut menu, GameButton::Down);
        assert_eq!(menu.selected(), 3);
    }

    #[test]
    fn credits_confirm_does_nothing() {
        let mut menu = fresh(MenuScreen::Options);
        for _ in 0..3 {
            press(&mut menu, GameButton::Down);
        }
        let step = press(&mut menu, GameButton::A);
        assert_eq!(step.outcome, MenuOutcome::Stay);
        assert_eq!(step.sound, None);
    }

    #[test]
    fn option_values_clamp_between_zero_and_eight() {
        let mut menu = MenuState::new(
            MenuScreen::Options,
            OptionsRecord {
                option0: 4,
                sfx_volume: 7,
                music_volume: 0,
                option3: 0,
            },
        );
        let step = press(&mut menu, GameButton::Right);
        assert_eq!(menu.value(OptionSetting::SoundFx), 8);
        assert_eq!(step.sound, Some(SoundEffect::Move));
        let step = press(&mut menu, GameButton::Right);
        assert_eq!(menu.value(OptionSetting::SoundFx), 8);
        assert_eq!(step.sound, None);

        let step = press(&mut menu, GameButton::Left);
        assert_eq!(step.sound, Some(SoundEffect::Move));
        for _ in 0..10 {
            press(&mut menu, GameButton::Left);
        }
        assert_eq!(menu.value(OptionSetting::SoundFx), 0);
    }

    #[test]
    fn music_and_text_speed_rows_adjust_their_own_bytes() {
        let mut menu = fresh(MenuScreen::Options);
        press(&mut menu, GameButton::Down);
        press(&mut menu, GameButton::Right);
        assert_eq!(menu.options().music_volume, 5);
        assert_eq!(menu.options().sfx_volume, 6);

        press(&mut menu, GameButton::Down);
        press(&mut menu, GameButton::Left);
        assert_eq!(menu.options().option0, 3);
        assert_eq!(menu.value(OptionSetting::TextSpeed), 3);
    }

    #[test]
    fn left_and_right_do_nothing_off_the_option_rows() {
        let mut menu = fresh(MenuScreen::Options);
        for _ in 0..3 {
            press(&mut menu, GameButton::Down);
        }
        let before = menu.options();
        let step = press(&mut menu, GameButton::Right);
        assert_eq!(menu.options(), before);
        assert_eq!(step.sound, None);
    }

    #[test]
    fn cancel_transitions_are_assumed_back_routes() {
        let mut options = fresh(MenuScreen::Options);
        assert_eq!(
            press(&mut options, GameButton::B).outcome,
            MenuOutcome::Enter(MenuScreen::MainMenu)
        );
        let mut start = fresh(MenuScreen::StartMenu);
        assert_eq!(
            press(&mut start, GameButton::B).outcome,
            MenuOutcome::Enter(MenuScreen::Title)
        );
        let mut title = fresh(MenuScreen::Title);
        assert_eq!(press(&mut title, GameButton::B).outcome, MenuOutcome::Stay);
    }

    #[test]
    fn held_buttons_do_not_repeat() {
        let mut menu = fresh(MenuScreen::Options);
        let mut input = GameInput::default();
        input.advance(GameButton::Down.mask());
        menu.step(&input);
        input.advance(GameButton::Down.mask());
        menu.step(&input);
        assert_eq!(menu.selected(), 1);
    }

    #[test]
    fn pause_options_link_credits_and_sleep_sideways() {
        let mut menu = fresh(MenuScreen::PauseOptions);
        for _ in 0..3 {
            press(&mut menu, GameButton::Down);
        }
        assert_eq!(menu.selected(), 3);
        press(&mut menu, GameButton::Right);
        assert_eq!(menu.selected(), 4);
        press(&mut menu, GameButton::Left);
        assert_eq!(menu.selected(), 3);
        press(&mut menu, GameButton::Left);
        assert_eq!(menu.selected(), 4);
        let text = fresh(MenuScreen::PauseOptions).text();
        assert_eq!(
            text.iter().map(|item| item.string_id).collect::<Vec<_>>(),
            [16, 17, 18, 20, 19]
        );
        assert_eq!(text[3].align, 1);
        assert_eq!(fresh(MenuScreen::PauseOptions).value_rows().len(), 3);
    }

    #[test]
    fn pause_options_values_adjust_like_the_title_options() {
        let mut menu = fresh(MenuScreen::PauseOptions);
        press(&mut menu, GameButton::Right);
        assert_eq!(menu.options().sfx_volume, 7);
        press(&mut menu, GameButton::B);
        assert_eq!(menu.selected(), 0);
    }

    #[test]
    fn sound_effects_use_their_bank_entries() {
        assert_eq!(SoundEffect::Move.bank_index(), 39);
        assert_eq!(SoundEffect::Confirm.bank_index(), 40);
    }

    #[test]
    fn only_the_title_starts_a_song() {
        assert_eq!(fresh(MenuScreen::Title).enter_song(), Some(TITLE_SONG));
        assert_eq!(TITLE_SONG, 45);
        assert_eq!(fresh(MenuScreen::Options).enter_song(), None);
    }

    #[test]
    fn options_text_and_value_rows_match_the_layout() {
        let menu = fresh(MenuScreen::Options);
        let text = menu.text();
        assert_eq!(
            text.iter().map(|item| item.string_id).collect::<Vec<_>>(),
            [16, 17, 18, 20]
        );
        assert!(text[0].selected);
        let rows = menu.value_rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].frame_x, 110);
        assert_eq!(rows[1].frame_y, 0x33);
        assert_eq!(rows[1].value, 4);
        assert_eq!(rows[2].setting, OptionSetting::TextSpeed);
        assert_eq!(rows[2].value, 4);
        assert!(fresh(MenuScreen::Title).value_rows().is_empty());
    }

    #[test]
    fn title_options_down_wraps_to_start_and_options_event_codes_match_decomp() {
        use super::{OptionsEventAction, dispatch_options_event};
        // Confirmed in FUN_08005228: Options item (index 1) has down = 0 (Start), not dead index 2.
        let mut title = fresh(MenuScreen::Title);
        press(&mut title, GameButton::Down);
        assert_eq!(title.selected(), 1);
        let step = press(&mut title, GameButton::Down);
        assert_eq!(title.selected(), 0);
        assert_eq!(step.sound, Some(SoundEffect::Move));

        assert_eq!(
            dispatch_options_event(0),
            (OptionsEventAction::OpenCredits, Some(SoundEffect::Confirm))
        );
        assert_eq!(
            dispatch_options_event(1),
            (
                OptionsEventAction::BackToMainMenu,
                Some(SoundEffect::Confirm)
            )
        );
        assert_eq!(
            dispatch_options_event(-1),
            (OptionsEventAction::Ignored, None)
        );
    }

    #[test]
    fn multiplayer_menu_and_select_game_configs_match_decomp() {
        use super::{
            MultiplayerChoice, MultiplayerMenuState, SELECT_GAME_SCENE_VTABLE, SelectGameConfig,
        };
        let sp = SelectGameConfig::single_player();
        assert_eq!(sp.scene_vtable, SELECT_GAME_SCENE_VTABLE);
        assert_eq!(sp.header_string_id, 9);
        assert_eq!(sp.empty_string_id, 10);
        assert_eq!(sp.mode_flag, 0);

        let mut mp = MultiplayerMenuState::default();
        assert_eq!(mp.selected_choice(), MultiplayerChoice::Dojo);
        assert_eq!(mp.text()[0].string_id, 95);
        assert_eq!(mp.text()[1].string_id, 79);

        let mut input = GameInput::default();
        input.advance(GameButton::Down.mask());
        let (choice, sfx) = mp.step(&input);
        assert_eq!(choice, None);
        assert_eq!(sfx, Some(SoundEffect::Move));
        assert_eq!(mp.selected_choice(), MultiplayerChoice::TradingPost);

        input.advance(0);
        input.advance(GameButton::A.mask());
        let (choice, sfx) = mp.step(&input);
        assert_eq!(choice, Some(MultiplayerChoice::TradingPost));
        assert_eq!(sfx, Some(SoundEffect::Confirm));
        assert_eq!(MultiplayerChoice::Dojo.link_wait_mode(), 2);
        assert_eq!(MultiplayerChoice::TradingPost.link_wait_mode(), 1);
        assert_eq!(MultiplayerChoice::Dojo.save_select_config().mode_flag, 1);
        assert_eq!(
            MultiplayerChoice::TradingPost
                .save_select_config()
                .mode_flag,
            0
        );
    }
}
