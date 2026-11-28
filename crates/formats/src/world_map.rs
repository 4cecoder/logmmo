//! Pure-Rust World Map `(0, 50)` flight controls and landing/banner zones (`docs/re/world-map.md`).
//!
//! In area `(0, 50)` (`world_map_enter_script = 0x08072A48`), `list_e` contains 16 hover-banner
//! entries (`factory 0x080076C5`, `vtable 0x0804B070`, slot 1 `FUN_080076B4` sending message
//! `0x17` with `obj+0x10`) paired with landing bytecode zones (`factory 0x08007387`,
//! `vtable 0x08049784`) that warp the player to the destination city/area and set visit flags
//! `398..=407`.

use serde::Deserialize;
use std::error::Error;
use std::path::Path;

/// Area `(group, area_id)` of the overworld flight map.
pub const WORLD_MAP_GROUP: u8 = 0;
pub const WORLD_MAP_AREA_ID: u8 = 50;

/// Enter script address for area `(0, 50)`.
pub const WORLD_MAP_ENTER_SCRIPT_ADDR: u32 = 0x0807_2A48;

/// List-E factory and vtable for World Map location hover banners (`FUN_080076C4` / `FUN_080076B4`).
pub const WORLD_MAP_HOVER_FACTORY: u32 = 0x0800_76C5;
pub const WORLD_MAP_HOVER_VTABLE: u32 = 0x0804_B070;

/// List-E factory for World Map landing bytecode zones.
pub const WORLD_MAP_LANDING_FACTORY: u32 = 0x0800_7387;

/// Message ID dispatched by `FUN_080076B4` when the flying player enters a hover banner box.
pub const WORLD_MAP_BANNER_MESSAGE: u16 = 0x17;

/// Story flag range marked when the player lands at discovered World Map destinations.
pub const WORLD_MAP_VISIT_FLAG_MIN: u16 = 398;
pub const WORLD_MAP_VISIT_FLAG_MAX: u16 = 407;

/// Canonical DBZ location name for a World Map `(0, 50)` hover banner `payload_id`
/// (decoded from ROM UTF-16LE pointer table `0x0806C4E8`).
/// Returns `None` for the open-sky catch-all (`payload_id == 85`) or unknown IDs.
pub const fn banner_name(payload_id: u8) -> Option<&'static str> {
    match payload_id {
        14 => Some("BARREN WASTELAND"),
        28 => Some("DIABLO DESERT"),
        30 => Some("EAST DISTRICT 439"),
        33 => Some("FUKUROU FOREST"),
        34 => Some("GIANT AIRSHIP"),
        44 => Some("HERCULE CITY"),
        51 => Some("KAMI'S LOOKOUT"),
        54 => Some("KYODAI PYRAMID"),
        59 => Some("NATADAY VILLAGE"),
        64 => Some("PAPAYA ISLAND"),
        65 => Some("PILAF'S CASTLE"),
        69 => Some("ROSHI'S ISLAND"),
        73 => Some("SOUTHWEST FOREST"),
        77 => Some("THIEVES DEN"),
        83 => Some("WEST CITY"),
        _ => None,
    }
}

/// Maximum flight altitude step used by the World Map flight controller.
pub const MAX_FLIGHT_ALTITUDE: u8 = 16;

/// Signed pixel bounding box of a World Map hover or landing zone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorldMapRect {
    pub x0: i16,
    pub y0: i16,
    pub x1: i16,
    pub y1: i16,
}

impl WorldMapRect {
    /// Decodes the packed `(x0, y0)` and `(x1, y1)` words from a `list_e` entry.
    pub const fn from_words(word_08: u32, word_0c: u32) -> Self {
        Self {
            x0: (word_08 & 0xFFFF) as u16 as i16,
            y0: ((word_08 >> 16) & 0xFFFF) as u16 as i16,
            x1: (word_0c & 0xFFFF) as u16 as i16,
            y1: ((word_0c >> 16) & 0xFFFF) as u16 as i16,
        }
    }

    /// Half-open containment test matching the GBA trigger walker (`x0 <= x < x1 && y0 <= y < y1`).
    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x0 as i32 && x < self.x1 as i32 && y >= self.y0 as i32 && y < self.y1 as i32
    }

    /// Signed area of the box (used to prefer specific city boxes over the full-map sky catch-all).
    pub const fn area(self) -> i64 {
        let w = (self.x1 as i64) - (self.x0 as i64);
        let h = (self.y1 as i64) - (self.y0 as i64);
        if w > 0 && h > 0 { w * h } else { 0 }
    }
}

/// One `0x080076C5` hover banner trigger on area `(0, 50)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorldMapBannerZone {
    pub index: usize,
    pub rect: WorldMapRect,
    /// Payload byte (`record +0x10`) sent with message `0x17` to display the location label.
    pub payload_id: u8,
    /// Raw activation word (`0` = always active, otherwise flag or bytecode address).
    pub activation: u32,
}

/// One `0x08007387` landing bytecode zone on area `(0, 50)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorldMapLandingZone {
    pub index: usize,
    pub rect: WorldMapRect,
    pub activation: u32,
}

/// All hover banners and landing zones extracted for World Map `(0, 50)`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WorldMapZones {
    pub banners: Vec<WorldMapBannerZone>,
    pub landings: Vec<WorldMapLandingZone>,
}

#[derive(Deserialize)]
struct ManifestRoot {
    list_e: ListERoot,
}

#[derive(Deserialize)]
struct ListERoot {
    areas: Vec<ListEArea>,
}

#[derive(Deserialize)]
struct ListEArea {
    group: u8,
    area_id: u8,
    entries: Vec<ListEEntry>,
}

#[derive(Deserialize)]
struct ListEEntry {
    index: usize,
    factory: String,
    activation: u32,
    word_08: u32,
    word_0c: u32,
    byte_10: u8,
}

fn parse_hex_u32(s: &str) -> Option<u32> {
    let trimmed = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    u32::from_str_radix(trimmed, 16).ok()
}

impl WorldMapZones {
    /// Loads World Map `(0, 50)` hover banners and landing zones from `rom-content.json`.
    ///
    /// # Errors
    /// Fails if `rom-content.json` cannot be read or parsed.
    pub fn load(content_root: &Path) -> Result<Self, Box<dyn Error>> {
        let bytes = std::fs::read(content_root.join("rom-content.json"))?;
        Self::from_manifest_bytes(&bytes)
    }

    /// Parses World Map `(0, 50)` zones from raw `rom-content.json` bytes.
    ///
    /// # Errors
    /// Fails on malformed JSON.
    pub fn from_manifest_bytes(bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
        let root: ManifestRoot = serde_json::from_slice(bytes)?;
        let mut out = Self::default();
        if let Some(area) = root
            .list_e
            .areas
            .into_iter()
            .find(|a| a.group == WORLD_MAP_GROUP && a.area_id == WORLD_MAP_AREA_ID)
        {
            for entry in area.entries {
                let Some(factory) = parse_hex_u32(&entry.factory) else {
                    continue;
                };
                let rect = WorldMapRect::from_words(entry.word_08, entry.word_0c);
                if factory == WORLD_MAP_HOVER_FACTORY {
                    out.banners.push(WorldMapBannerZone {
                        index: entry.index,
                        rect,
                        payload_id: entry.byte_10,
                        activation: entry.activation,
                    });
                } else if factory == WORLD_MAP_LANDING_FACTORY {
                    out.landings.push(WorldMapLandingZone {
                        index: entry.index,
                        rect,
                        activation: entry.activation,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Returns the most specific active banner zone containing `(x, y)` (smallest area wins so
    /// city icons take precedence over the full-map open-sky catch-all zone).
    pub fn banner_at(&self, x: i32, y: i32) -> Option<&WorldMapBannerZone> {
        self.banner_at_filtered(x, y, |_| true)
    }

    /// Returns the most specific banner zone containing `(x, y)` whose activation predicate passes.
    pub fn banner_at_filtered<F>(&self, x: i32, y: i32, mut is_open: F) -> Option<&WorldMapBannerZone>
    where
        F: FnMut(u32) -> bool,
    {
        self.banners
            .iter()
            .filter(|z| z.rect.contains(x, y) && is_open(z.activation))
            .min_by_key(|z| z.rect.area())
    }

    /// Returns the first landing zone containing `(x, y)`, if any.
    pub fn landing_at(&self, x: i32, y: i32) -> Option<&WorldMapLandingZone> {
        self.landing_at_filtered(x, y, |_| true)
    }

    /// Returns the first landing zone containing `(x, y)` whose activation predicate passes.
    pub fn landing_at_filtered<F>(
        &self,
        x: i32,
        y: i32,
        mut is_open: F,
    ) -> Option<&WorldMapLandingZone>
    where
        F: FnMut(u32) -> bool,
    {
        self.landings
            .iter()
            .find(|z| z.rect.contains(x, y) && is_open(z.activation))
    }
}

/// Flight altitude state on the World Map (`B` ascend, `A` descend/land).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FlightPhase {
    #[default]
    Grounded,
    Ascending,
    Cruising,
    Descending,
}

/// Action emitted by [`WorldMapFlight::step`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlightOutcome {
    Idle,
    Flying,
    LandRequested,
}

/// Pure-Rust World Map flight state machine (`B` to ascend/take off, `A` to descend/land).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorldMapFlight {
    pub phase: FlightPhase,
    pub altitude: u8,
}

impl WorldMapFlight {
    /// Advances flight altitude by one frame given GBA `A` (descend/land) and `B` (ascend) edges.
    pub fn step(&mut self, press_a: bool, press_b: bool, over_landing_zone: bool) -> FlightOutcome {
        match self.phase {
            FlightPhase::Grounded => {
                if press_b {
                    self.phase = FlightPhase::Ascending;
                    self.altitude = self.altitude.saturating_add(1).min(MAX_FLIGHT_ALTITUDE);
                    FlightOutcome::Flying
                } else {
                    FlightOutcome::Idle
                }
            }
            FlightPhase::Ascending => {
                if self.altitude < MAX_FLIGHT_ALTITUDE {
                    self.altitude = self.altitude.saturating_add(1);
                }
                if self.altitude >= MAX_FLIGHT_ALTITUDE {
                    self.phase = FlightPhase::Cruising;
                }
                FlightOutcome::Flying
            }
            FlightPhase::Cruising => {
                if press_a && over_landing_zone {
                    self.phase = FlightPhase::Descending;
                }
                FlightOutcome::Flying
            }
            FlightPhase::Descending => {
                if self.altitude > 0 {
                    self.altitude = self.altitude.saturating_sub(1);
                }
                if self.altitude == 0 {
                    self.phase = FlightPhase::Grounded;
                    return FlightOutcome::LandRequested;
                }
                FlightOutcome::Flying
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn content_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content")
    }

    #[test]
    fn world_map_zones_parse_all_16_hover_banners_and_landings() {
        let zones = WorldMapZones::load(&content_dir()).expect("rom-content.json loads");
        assert_eq!(zones.banners.len(), 16, "16 0x080076C5 hover zones");
        assert!(!zones.landings.is_empty(), "landing zones present");

        // Specific city icon takes precedence over the open-sky catch-all (payload 85).
        let city = zones.banner_at(2650, 1500).expect("city banner");
        assert_eq!(city.payload_id, 30);

        // Open sky falls back to the catch-all banner (payload 85).
        let sky = zones.banner_at(10, 10).expect("open sky banner");
        assert_eq!(sky.payload_id, 85);
    }

    #[test]
    fn flight_ascends_on_b_and_lands_on_a_over_landing_zone() {
        let mut flight = WorldMapFlight::default();
        assert_eq!(flight.step(false, false, false), FlightOutcome::Idle);
        assert_eq!(flight.step(false, true, false), FlightOutcome::Flying);
        for _ in 0..MAX_FLIGHT_ALTITUDE {
            let _ = flight.step(false, false, false);
        }
        assert_eq!(flight.phase, FlightPhase::Cruising);

        // Pressing A away from a landing zone keeps flying.
        assert_eq!(flight.step(true, false, false), FlightOutcome::Flying);
        assert_eq!(flight.phase, FlightPhase::Cruising);

        // Pressing A over a landing zone descends to ground and requests landing.
        assert_eq!(flight.step(true, false, true), FlightOutcome::Flying);
        assert_eq!(flight.phase, FlightPhase::Descending);
        let mut outcome = FlightOutcome::Flying;
        for _ in 0..=MAX_FLIGHT_ALTITUDE {
            outcome = flight.step(false, false, true);
            if outcome == FlightOutcome::LandRequested {
                break;
            }
        }
        assert_eq!(outcome, FlightOutcome::LandRequested);
        assert_eq!(flight.phase, FlightPhase::Grounded);
    }
}
