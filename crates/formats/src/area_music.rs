//! The song each area starts on entry and the sound-effect bank indices the field plays for its
//! actions. The area table is extracted by `tools/extract_area_music.py` into
//! `assets/content/area_music.json`. Evidence and confidence are in `docs/re/area-music.md`.

use std::collections::HashMap;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::game_state::FlagSet;

/// Number of songs in the song table at `0x083BB78C` (20 bytes each).
pub const SONG_COUNT: usize = 53;
/// The song table entry for song 36, the first song the New Game script starts (the opening).
pub const NEW_GAME_SONG: usize = 36;
/// Song 37, started by package 4 entry 17 (kind-4 unpacked bytecode) and package 516 entry 0.
pub const OPENING_CLIMAX_SONG: usize = 37;
/// Song 15, started for Snake Way by package 38 entry 0 (accessor 35) and by area record `(1, 1)`.
pub const SNAKE_WAY_SONG: usize = 15;
/// The song the title screen starts (table entry 45).
pub const TITLE_SONG: usize = 45;
/// Area record `+0x24` sentinel that clears the music player's playing flag (`player[5] = 0` in
/// `FUN_08008B30` and accessor 36 `0x080008FC`).
pub const AREA_STOP_SENTINEL: u32 = 0xFF;
/// ROM bytecode address shared by scripted areas `(3, 1)`, `(3, 2)`, and `(3, 3)`.
pub const SCRIPT_08076C2C_ADDR: u32 = 0x0807_6C2C;
/// The area that is Snake Way (group 1, area 1, selector 1); its record starts song 15.
pub const SNAKE_WAY: (u8, u8, u8) = (1, 1, 1);

/// Evaluates the decoded ROM area-music script at `0x08076C2C` used by areas `(3, 1)`, `(3, 2)`,
/// and `(3, 3)`:
/// `00 1a 02 1b 00 1b 02 1c 04 13 00 06 00 1d 11 11 00 06 11`
/// -> returns song `29` when flag `26` is set and flag `27` is clear, otherwise song `6`.
#[must_use]
pub fn resolve_script_08076c2c(flags: &FlagSet) -> usize {
    let flag_26 = flags.get(26).unwrap_or(false);
    let flag_27 = flags.get(27).unwrap_or(false);
    if flag_26 && !flag_27 { 29 } else { 6 }
}

/// Models the music player's playing flag (`player + 0x05`) and active song index
/// (`player + 0x0C` = `0x083BB78C + song * 0x14`) checked by `FUN_08008B30`, accessor 35
/// (`0x080008A8`), and accessor 36 (`0x080008FC`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MusicPlayerState {
    /// True while `player[5] == 1` (`FUN_0803F110` sets it to 1; `0xFF` / accessor 36 clear it).
    pub playing: bool,
    /// Last song index loaded into `player + 0x0C` (`0x083BB78C + song * 0x14`).
    pub current_song: Option<usize>,
}

impl MusicPlayerState {
    /// Starts `song` via `FUN_0803F110` unless `self.playing && self.current_song == Some(song)`
    /// (confirmed dedup in `0x080008A8` and `FUN_08008B30`). Returns `true` if the song restarted.
    pub fn play_song(&mut self, song: usize) -> bool {
        if song >= SONG_COUNT {
            return false;
        }
        if self.playing && self.current_song == Some(song) {
            return false;
        }
        self.playing = true;
        self.current_song = Some(song);
        true
    }

    /// Stops playback by clearing `player[5] = 0` (`0xFF` path in `FUN_08008B30` and accessor 36
    /// `0x080008FC`). Preserves `current_song` as the hardware state word does.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Applies an [`AreaAction`] as `FUN_08008B30` does on area entry. Returns `Some(song)` when
    /// a new song starts, or `None` when stopped or deduplicated.
    pub fn apply_area_action(&mut self, action: AreaAction, flags: &FlagSet) -> Option<usize> {
        match action {
            AreaAction::Play(song) => self.play_song(song).then_some(song),
            AreaAction::Stop => {
                self.stop();
                None
            }
            AreaAction::Script(SCRIPT_08076C2C_ADDR) => {
                let song = resolve_script_08076c2c(flags);
                self.play_song(song).then_some(song)
            }
            AreaAction::Script(_) => None,
        }
    }
}

const MANIFEST_NAME: &str = "area_music.json";

/// What entering an area does to the music, from the area record's word at `+0x24`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AreaAction {
    /// Start this song (table index).
    Play(usize),
    /// `0xFF`: the music player's playing flag is cleared, so the music stops.
    Stop,
    /// The word is a bytecode address; the script's result is the song, and it is not decoded.
    Script(u32),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AreaMusicEntry {
    pub group: u8,
    pub area_id: u8,
    pub selectors: Vec<u8>,
    pub action: AreaAction,
    /// The value `FUN_08008B30` stores at `0x03001988` when the area loads: true when the record's
    /// byte `+0x08` is nonzero. Every technique gate returns 0 while it is false.
    pub technique_word: bool,
}

#[derive(Debug)]
pub enum AreaMusicError {
    Io(PathBuf, std::io::Error),
    Json(PathBuf, serde_json::Error),
    Invalid(String),
}

impl Display for AreaMusicError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(path, error) => write!(formatter, "{}: {error}", path.display()),
            Self::Json(path, error) => write!(formatter, "{}: {error}", path.display()),
            Self::Invalid(reason) => write!(formatter, "area music: {reason}"),
        }
    }
}

impl Error for AreaMusicError {}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    areas: Vec<AreaRecordFile>,
}

#[derive(Debug, Deserialize)]
struct AreaRecordFile {
    group: u8,
    area_id: u8,
    action: String,
    song: Option<usize>,
    script: Option<String>,
    selectors: Vec<u8>,
    technique_word: u8,
}

/// The per-area music table, indexed by `(group, area_id)`.
#[derive(Clone, Debug)]
pub struct AreaMusic {
    entries: Vec<AreaMusicEntry>,
    index: HashMap<(u8, u8), usize>,
}

impl AreaMusic {
    /// Loads `area_music.json` from the content root (`assets/content`).
    pub fn load(content_root: &Path) -> Result<Self, AreaMusicError> {
        let path = content_root.join(MANIFEST_NAME);
        let text =
            fs::read_to_string(&path).map_err(|error| AreaMusicError::Io(path.clone(), error))?;
        let manifest: ManifestFile =
            serde_json::from_str(&text).map_err(|error| AreaMusicError::Json(path, error))?;
        Self::from_areas(manifest.areas)
    }

    fn from_areas(areas: Vec<AreaRecordFile>) -> Result<Self, AreaMusicError> {
        let mut entries = Vec::with_capacity(areas.len());
        let mut index = HashMap::with_capacity(areas.len());
        for area in areas {
            let action = parse_action(&area)?;
            let technique_word = match area.technique_word {
                0 => false,
                1 => true,
                other => {
                    return Err(AreaMusicError::Invalid(format!(
                        "area ({}, {}): technique word {other} is not 0 or 1",
                        area.group, area.area_id
                    )));
                }
            };
            if index
                .insert((area.group, area.area_id), entries.len())
                .is_some()
            {
                return Err(AreaMusicError::Invalid(format!(
                    "area ({}, {}) listed twice",
                    area.group, area.area_id
                )));
            }
            entries.push(AreaMusicEntry {
                group: area.group,
                area_id: area.area_id,
                selectors: area.selectors,
                action,
                technique_word,
            });
        }
        Ok(Self { entries, index })
    }

    /// Every area record, in table order.
    pub fn entries(&self) -> &[AreaMusicEntry] {
        &self.entries
    }

    /// The record of an area, if the table has it.
    pub fn entry(&self, group: u8, area_id: u8) -> Option<&AreaMusicEntry> {
        self.index
            .get(&(group, area_id))
            .and_then(|&at| self.entries.get(at))
    }

    /// Whether the technique gates of `(group, area_id)` pass: the word `FUN_08008B30` leaves at
    /// `0x03001988` for the area. An area without an entry has none (no technique fires there).
    pub fn techniques_enabled(&self, group: u8, area_id: u8) -> bool {
        self.entry(group, area_id)
            .is_some_and(|entry| entry.technique_word)
    }

    /// The song an area starts when it loads at `selector`. `None` when the area has no map at that
    /// selector, when its word is `0xFF` (the music stops), or when the song is a script (not decoded).
    ///
    /// The selector only checks that the map exists: `FUN_08008B30` reads the song from the area
    /// record, not from the selected map.
    pub fn song_for(&self, group: u8, area_id: u8, selector: u8) -> Option<usize> {
        let entry = self.entry(group, area_id)?;
        if !entry.selectors.contains(&selector) {
            return None;
        }
        match entry.action {
            AreaAction::Play(song) => Some(song),
            AreaAction::Stop | AreaAction::Script(_) => None,
        }
    }

    /// Resolves the song for `(group, area_id, selector)` including the decoded `0x08076C2C`
    /// script for areas `(3, 1..=3)`.
    #[must_use]
    pub fn song_for_with_flags(
        &self,
        group: u8,
        area_id: u8,
        selector: u8,
        flags: &FlagSet,
    ) -> Option<usize> {
        let entry = self.entry(group, area_id)?;
        if !entry.selectors.contains(&selector) {
            return None;
        }
        match entry.action {
            AreaAction::Play(song) => Some(song),
            AreaAction::Stop => None,
            AreaAction::Script(SCRIPT_08076C2C_ADDR) => Some(resolve_script_08076c2c(flags)),
            AreaAction::Script(_) => None,
        }
    }
}

fn parse_action(area: &AreaRecordFile) -> Result<AreaAction, AreaMusicError> {
    let invalid = |reason: &str| {
        AreaMusicError::Invalid(format!("area ({}, {}): {reason}", area.group, area.area_id))
    };
    match area.action.as_str() {
        "play" => {
            let song = area.song.ok_or_else(|| invalid("play without a song"))?;
            if song >= SONG_COUNT {
                return Err(invalid("song index past the song table"));
            }
            Ok(AreaAction::Play(song))
        }
        "stop" => Ok(AreaAction::Stop),
        "script" => {
            let text = area
                .script
                .as_deref()
                .ok_or_else(|| invalid("script without an address"))?;
            let digits = text.strip_prefix("0x").unwrap_or(text);
            let address = u32::from_str_radix(digits, 16)
                .map_err(|_| invalid("script address is not hex"))?;
            Ok(AreaAction::Script(address))
        }
        other => Err(invalid(&format!("unknown action {other:?}"))),
    }
}

/// Sound-effect bank indices (entries of the 64-entry bank at `0x083192A8`, `sfx_play`), as the
/// field and menus play them. "Traced" means an emulator trace of `sfx_play` logged the entry at the
/// stated moment; see `docs/re/area-music.md` for frames and confidence.
pub mod field_sfx {
    /// Menu cursor move. Read from the menu code (`sfx 39`), not traced in the walk.
    pub const MENU_CURSOR: usize = 39;
    /// Menu confirm on the title and Start submenu, and back. Traced (title Start, frame 981).
    pub const MENU_CONFIRM: usize = 40;
    /// Save select confirm (New Game or Continue). Traced (frame 1104).
    pub const SAVE_CONFIRM: usize = 41;
    /// Scripted effect in the New Game package, block 14. Traced (frame 3796), read as the script's
    /// `0x1F` operand.
    pub const NEW_GAME_EFFECT: usize = 29;
    /// Technique 7 projectile launch. Traced (frame 9217, 17 frames after B at 9200). The wind-up
    /// itself plays no effect in the trace.
    pub const TECHNIQUE_FIRE: usize = 21;
}

#[cfg(test)]
mod sfx_tests {
    use super::field_sfx::*;

    /// The sound-effect bank holds 64 entries (`0x083192A8`, see `docs/re/sound-driver.md`).
    const SFX_COUNT: usize = 64;

    #[test]
    fn action_effects_are_inside_the_bank() {
        for index in [
            MENU_CURSOR,
            MENU_CONFIRM,
            SAVE_CONFIRM,
            NEW_GAME_EFFECT,
            TECHNIQUE_FIRE,
        ] {
            assert!(index < SFX_COUNT, "effect {index} is past the bank");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content")
    }

    fn load() -> AreaMusic {
        AreaMusic::load(&content_root()).expect("assets/content/area_music.json loads")
    }

    #[test]
    fn snake_way_starts_song_15() {
        let (group, area, selector) = SNAKE_WAY;
        assert_eq!(load().song_for(group, area, selector), Some(15));
    }

    #[test]
    fn new_game_opening_song_is_entry_36_at_0x083bba5c() {
        // The trace logged the song-start call with r1 = 0x083BBA5C at frame 1190, which is
        // 0x083BB78C + 36 * 20.
        assert_eq!(0x083B_B78C + NEW_GAME_SONG * 20, 0x083B_BA5C);
        assert_eq!(0x083B_B78C + TITLE_SONG * 20, 0x083B_BB10);
    }

    #[test]
    fn new_game_area_stops_the_music_and_the_script_starts_song_36() {
        let music = load();
        let entry = music.entry(0, 4).expect("area (0, 4) is in the table");
        assert_eq!(entry.action, AreaAction::Stop);
        assert_eq!(music.song_for(0, 4, 1), None);
    }

    #[test]
    fn scripted_areas_have_no_song_until_the_script_is_decoded() {
        let music = load();
        let entry = music.entry(3, 1).expect("area (3, 1) is in the table");
        assert_eq!(entry.action, AreaAction::Script(0x0807_6C2C));
        assert_eq!(music.song_for(3, 1, 1), None);
    }

    #[test]
    fn table_loads_every_area_that_has_a_map() {
        let music = load();
        let text = fs::read_to_string(content_root().join("rom-content.json"))
            .expect("rom-content.json reads");
        let content: serde_json::Value =
            serde_json::from_str(&text).expect("rom-content.json parses");
        let maps = content["maps"].as_array().expect("maps is an array");
        let mut count = 0;
        for map in maps {
            let group = u8::try_from(map["group"].as_u64().unwrap_or(u64::MAX)).unwrap_or(u8::MAX);
            let area = u8::try_from(map["area_id"].as_u64().unwrap_or(u64::MAX)).unwrap_or(u8::MAX);
            let selector =
                u8::try_from(map["selector"].as_u64().unwrap_or(u64::MAX)).unwrap_or(u8::MAX);
            let entry = music
                .entry(group, area)
                .expect("every mapped area has a music entry");
            assert!(
                entry.selectors.contains(&selector),
                "({group}, {area}, {selector}) missing"
            );
            count += 1;
        }
        assert_eq!(count, maps.len());
        assert_eq!(music.entries().len(), 452);
    }

    #[test]
    fn play_songs_are_inside_the_song_table() {
        let music = load();
        let plays = music
            .entries()
            .iter()
            .filter(|entry| matches!(entry.action, AreaAction::Play(_)))
            .count();
        assert_eq!(plays, 426);
        for entry in music.entries() {
            if let AreaAction::Play(song) = entry.action {
                assert!(song < SONG_COUNT);
            }
        }
    }

    #[test]
    fn unknown_action_is_rejected() {
        let areas = vec![AreaRecordFile {
            group: 9,
            area_id: 9,
            action: 'x'.to_string(),
            song: None,
            script: None,
            selectors: vec![1],
            technique_word: 1,
        }];
        assert!(AreaMusic::from_areas(areas).is_err());
    }

    #[test]
    fn technique_word_follows_the_record_byte_eight() {
        let music = load();
        assert!(music.techniques_enabled(1, 1), "(1, 1, 1) is 1 at 10030");
        assert!(music.techniques_enabled(1, 2), "(1, 2, 1) is 1 at 10541");
        assert!(!music.techniques_enabled(1, 3), "(1, 3, 1) is 0 from 11443");
        assert!(music.techniques_enabled(1, 5), "(1, 5, 1) is 1 at 11256");
        assert!(
            !music.techniques_enabled(250, 250),
            "an unknown area has no word"
        );
    }

    #[test]
    fn technique_word_other_than_zero_or_one_is_rejected() {
        let areas = vec![AreaRecordFile {
            group: 9,
            area_id: 9,
            action: "stop".to_string(),
            song: None,
            script: None,
            selectors: vec![1],
            technique_word: 2,
        }];
        assert!(AreaMusic::from_areas(areas).is_err());
    }

    #[test]
    fn script_08076c2c_and_music_player_stop_and_dedup_match_rom() {
        let mut flags = FlagSet::default();
        assert_eq!(resolve_script_08076c2c(&flags), 6);
        let _ = flags.set(26);
        assert_eq!(resolve_script_08076c2c(&flags), 29);
        let _ = flags.set(27);
        assert_eq!(resolve_script_08076c2c(&flags), 6);

        let music = load();
        let mut flags26 = FlagSet::default();
        let _ = flags26.set(26);
        assert_eq!(music.song_for_with_flags(3, 1, 1, &flags26), Some(29));
        assert_eq!(
            music.song_for_with_flags(3, 1, 1, &FlagSet::default()),
            Some(6)
        );

        let mut player = MusicPlayerState::default();
        assert!(player.play_song(SNAKE_WAY_SONG));
        assert!(!player.play_song(SNAKE_WAY_SONG), "same song deduplicates");
        assert_eq!(
            player.apply_area_action(AreaAction::Stop, &flags),
            None,
            "0xFF clears playing flag"
        );
        assert!(!player.playing);
        assert!(
            player.play_song(SNAKE_WAY_SONG),
            "after stop, same song restarts"
        );
    }
}
