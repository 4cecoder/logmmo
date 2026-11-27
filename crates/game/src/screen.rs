//! Which screen is showing. Each screen's systems run only while it is active.

use bevy::prelude::{Res, Resource};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub enum Screen {
    /// Title, main menu, Start submenu, and Options (`menu_screen`).
    #[default]
    Menus,
    /// Save select (`save_screen`).
    SaveSelect,
    /// A sequence's text over the field (`cutscene_screen`).
    Cutscene,
    /// The field (`field_screen`).
    Field,
    /// The pause menu over the field (`pause_screen`).
    Pause,
    /// The Credits, pushed from the pause Options (`credits_screen`).
    Credits,
    /// The sleep message over the frozen field, from the pause Options' Sleep row
    /// (`sleep_screen`).
    Sleep,
}

pub fn on_menus(screen: Res<Screen>) -> bool {
    *screen == Screen::Menus
}

pub fn on_save_select(screen: Res<Screen>) -> bool {
    *screen == Screen::SaveSelect
}

pub fn on_cutscene(screen: Res<Screen>) -> bool {
    *screen == Screen::Cutscene
}

pub fn on_pause(screen: Res<Screen>) -> bool {
    *screen == Screen::Pause
}

pub fn on_credits(screen: Res<Screen>) -> bool {
    *screen == Screen::Credits
}

pub fn on_sleep(screen: Res<Screen>) -> bool {
    *screen == Screen::Sleep
}

pub fn on_field(screen: Res<Screen>) -> bool {
    *screen == Screen::Field
}
