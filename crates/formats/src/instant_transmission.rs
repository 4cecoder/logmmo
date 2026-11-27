//! Technique 14, Instant Transmission (`docs/re/player-actions.md`, "Instant Transmission"): the aim over the
//! area's package zones while B is held, and the landing on the chosen zone.
//!
//! The technique's state function is `0x0801A23A` (the gate `0x0801A216` needs 40 Ki). Holding B starts a
//! cursor at the centre of the leader's box; the D-pad moves it with an ease toward 4 pixels a frame
//! (`v += (target - v) >> 2`, `pos += v`, in 8.8 fixed point, confirmed in the emulator). The cursor is tested
//! against each target's box every frame; a target matches once and the matches form an out list. Releasing B
//! ends the aim: with no match nothing happens, otherwise the first match is paid (`cost_table[0]`, 40 Ki) and
//! the leader lands on the target 24 frames later.
//!
//! The targets are the area's list E package zones (`0x0800742D`, `zone_triggers`) whose gate passes and whose
//! box, moved in by (15, 7) at the top left, overlaps the camera view. Their boxes are the zone records' boxes.
//! The landing is the centre of the zone's box (its far corner grown by (15, 7)), moved by (-8, +4) (confirmed
//! in the emulator for the Katchin wall, (1, 17): the Cotton Gil zone lands on (200, 228)).
//!
//! The cost table is `assets/content/instant-transmission.json` (`tools/extract_instant_transmission.py`).

use std::fmt::{self, Display, Formatter};

use serde::Deserialize;

use crate::combat::PlayerStats;
use crate::zone_triggers::{ZoneScript, ZoneTrigger};

/// Entry state function of technique 14 (Instant Transmission, `0x0801A23A`). Confirmed in the ROM.
pub const TRANSMISSION_ACTION: u32 = 0x0801_A23A;

/// The Ki the gate needs before B starts the aim (`0x0801A216`, the call with r1 = 0x28).
pub const GATE_COST: u32 = 40;

/// The affordability tiers, highest first, as the entry reads them (`0x0801A258..0x0801A29C`): a payable 600
/// is tier 3, 120 is tier 2 and 40 is tier 1. The aim's tier is the larger of this and the record's level + 1.
pub const TIER_COSTS: [(u8, u32); 3] = [(3, 600), (2, 120), (1, 40)];

/// The most targets one aim holds (the out list holds six entries, `0x34` bytes with its count).
pub const MAX_TARGETS: usize = 6;

/// The cursor's ease target, 4 pixels a frame in 8.8 fixed point.
pub const CURSOR_SPEED: i32 = 0x400;

/// The zone's box moves in by this much at the top left to form the cursor's box (`0x08012846`).
pub const ZONE_INSET: (i32, i32) = (15, 7);

/// The landing point is the centre of the zone's box with its far corner grown by this much (`0x0801BBF2`).
pub const LANDING_GROW: (i32, i32) = (15, 7);

/// The landing point's offset from that centre (`0x0801BC2C` subtracts 8 from x and adds 4 to y).
pub const LANDING_OFFSET: (i32, i32) = (-8, 4);

/// Frames from the release of B to the landing.
pub const LANDING_FRAMES: u32 = 24;

/// The cost table file, read at load time.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CostFile {
    cost_table: CostTable,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct CostTable {
    costs: Vec<u32>,
}

/// Why the cost table could not be read.
#[derive(Debug, PartialEq, Eq)]
pub struct TransmissionError(String);

impl Display for TransmissionError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "instant-transmission.json is malformed: {}", self.0)
    }
}

impl std::error::Error for TransmissionError {}

/// The payment per matched index, from `assets/content/instant-transmission.json`.
pub fn cost_table(json: &[u8]) -> Result<Vec<u32>, TransmissionError> {
    let file: CostFile =
        serde_json::from_slice(json).map_err(|error| TransmissionError(error.to_string()))?;
    if file.cost_table.costs.is_empty() {
        return Err(TransmissionError("the cost table is empty".to_owned()));
    }
    Ok(file.cost_table.costs)
}

/// The aim's tier: the larger of the record's level + 1 and the best payable tier (`0x0801A23A`). Zero disables
/// the aim's matching (the controller's update returns at once).
pub fn tier(stats: &PlayerStats, level: u8) -> u8 {
    let affordable = TIER_COSTS
        .iter()
        .find(|(_, cost)| stats.can_pay_ki(*cost))
        .map_or(0, |(tier, _)| *tier);
    affordable.max(level.saturating_add(1))
}

/// One zone the cursor can select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// Position in the area's list E.
    pub index: usize,
    /// The cursor's box: left, top, right and bottom in pixels (right and bottom exclusive).
    pub inset: [i32; 4],
    /// Where the leader lands, in pixels.
    pub landing: (i32, i32),
}

impl Target {
    /// The target of one zone record.
    pub fn from_zone(index: usize, zone: &ZoneTrigger) -> Self {
        let (ax, ay) = (i32::from(zone.anchor.0), i32::from(zone.anchor.1));
        let (bx, by) = (i32::from(zone.box_end.0), i32::from(zone.box_end.1));
        Self {
            index,
            inset: [ax + ZONE_INSET.0, ay + ZONE_INSET.1, bx, by],
            landing: (
                ((ax + bx + LANDING_GROW.0) >> 1) + LANDING_OFFSET.0,
                ((ay + by + LANDING_GROW.1) >> 1) + LANDING_OFFSET.1,
            ),
        }
    }

    /// True when the point (in pixels) is inside the cursor's box.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let [x0, y0, x1, y1] = self.inset;
        (x0..x1).contains(&x) && (y0..y1).contains(&y)
    }
}

/// The targets of an area: its package zones whose gate passes and whose cursor box overlaps the camera view
/// `[x0, y0, x1, y1]`, in list E order.
pub fn targets(
    zones: &[ZoneTrigger],
    view: [i32; 4],
    passes: impl Fn(&ZoneTrigger) -> bool,
) -> Vec<Target> {
    zones
        .iter()
        .enumerate()
        .filter(|(_, zone)| matches!(zone.script, ZoneScript::Package { .. }))
        .filter(|(_, zone)| passes(zone))
        .map(|(index, zone)| Target::from_zone(index, zone))
        .filter(|target| {
            let [x0, y0, x1, y1] = target.inset;
            let [vx0, vy0, vx1, vy1] = view;
            x0 < vx1 && vx0 < x1 && y0 < vy1 && vy0 < y1
        })
        .collect()
}

/// The buttons the aim reads this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AimInput {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub b: bool,
}

/// What one aim frame reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AimStep {
    /// B is still held; the cursor moved.
    Aiming,
    /// B was released. The first match, if any, is the target (`None`: nothing happens).
    Released(Option<Target>),
}

/// The aim of one Instant Transmission: the cursor in 8.8 fixed point, its velocity and the matched targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Aim {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    tier: u8,
    matched: Vec<Target>,
}

impl Aim {
    /// Starts the aim when Ki covers the gate. The cursor starts at `start` (the leader's box centre, in pixels).
    /// `None` when Ki is below [`GATE_COST`]; a refused start changes nothing.
    pub fn start(stats: &PlayerStats, level: u8, start: (i32, i32)) -> Option<Self> {
        if !stats.can_pay_ki(GATE_COST) {
            return None;
        }
        Some(Self {
            x: start.0 << 8,
            y: start.1 << 8,
            vx: 0,
            vy: 0,
            tier: tier(stats, level),
            matched: Vec::new(),
        })
    }

    /// The cursor's point in pixels.
    pub fn cursor(&self) -> (i32, i32) {
        (self.x >> 8, self.y >> 8)
    }

    /// The targets matched so far, in match order.
    pub fn matched(&self) -> &[Target] {
        &self.matched
    }

    /// Advances one frame: the cursor's ease and move, then the match test against `targets` (the zones on the
    /// view this frame). Releasing B ends the aim. The cursor has no bounds yet (the original's clamp is not
    /// decoded; see `docs/re/player-actions.md`).
    pub fn step(&mut self, input: AimInput, targets: &[Target]) -> AimStep {
        if !input.b {
            return AimStep::Released(self.matched.first().copied());
        }
        let direction = |plus: bool, minus: bool| match (plus, minus) {
            (true, false) => CURSOR_SPEED,
            (false, true) => -CURSOR_SPEED,
            _ => 0,
        };
        self.vx += (direction(input.right, input.left) - self.vx) >> 2;
        self.vy += (direction(input.down, input.up) - self.vy) >> 2;
        self.x += self.vx;
        self.y += self.vy;
        if self.tier > 0 {
            let (px, py) = self.cursor();
            for target in targets {
                if self.matched.len() == MAX_TARGETS {
                    break;
                }
                if target.contains(px, py) && !self.matched.iter().any(|m| m.index == target.index)
                {
                    self.matched.push(*target);
                }
            }
        }
        AimStep::Aiming
    }
}

/// The leader's walk to the landing point, which starts when the aim's target is paid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landing {
    frames: u32,
    destination: (i32, i32),
}

impl Landing {
    /// The landing on `target`.
    pub fn new(target: &Target) -> Self {
        Self {
            frames: 0,
            destination: target.landing,
        }
    }

    /// Advances one frame. Returns the destination in pixels on the frame the leader lands.
    pub fn step(&mut self) -> Option<(i32, i32)> {
        self.frames += 1;
        (self.frames == LANDING_FRAMES).then_some(self.destination)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::PlayerStats;
    use crate::transitions::Activation;

    /// The Cotton Gil zone of (1, 17): list E entry 1, box (185, 209) to (216, 232), gate flag 12 clear.
    fn cotton_gil_zone() -> ZoneTrigger {
        ZoneTrigger {
            index: 1,
            record_address: 0x0807_5B2C,
            activation: Activation::from_word(0x0002_000C),
            anchor: (185, 209),
            box_end: (216, 232),
            handler_mode: crate::transitions::TriggerHandlerMode::Unknown(0x0802_266F),
            script: ZoneScript::Package {
                address: 0x0802_266F,
            },
        }
    }

    fn stats(ki: u16) -> PlayerStats {
        PlayerStats {
            hp: 135,
            max_hp: 135,
            ki,
            max_ki: 90,
            exp: 7400,
            strength: 0,
            endurance: 0,
            power: 0,
            speed: 0,
            stat_points: 0,
        }
    }

    const KATCHIN_VIEW: [i32; 4] = [88, 218, 328, 378];

    #[test]
    fn the_cotton_gil_zone_lands_on_200_228_with_the_inset_box() {
        let target = Target::from_zone(1, &cotton_gil_zone());
        assert_eq!(target.inset, [200, 216, 216, 232]);
        assert_eq!(target.landing, (200, 228));
        assert!(target.contains(208, 224));
        assert!(target.contains(200, 216));
        assert!(!target.contains(216, 224), "the far edge is exclusive");
        assert!(!target.contains(208, 232));
        assert!(!target.contains(199, 224));
    }

    #[test]
    fn the_zone_is_a_target_on_the_camera_view_and_not_elsewhere() {
        let zones = [cotton_gil_zone()];
        let found = targets(&zones, KATCHIN_VIEW, |_| true);
        assert_eq!(found.len(), 1);
        assert!(targets(&zones, [400, 0, 500, 100], |_| true).is_empty());
        assert!(
            targets(&zones, KATCHIN_VIEW, |_| false).is_empty(),
            "a closed gate is no target"
        );
    }

    #[test]
    fn only_package_zones_are_targets() {
        let mut bytecode = cotton_gil_zone();
        bytecode.script = ZoneScript::Bytecode {
            address: 0x0800_776D,
        };
        assert!(targets(&[bytecode], KATCHIN_VIEW, |_| true).is_empty());
    }

    #[test]
    fn the_tier_is_the_larger_of_level_plus_one_and_the_payable_tier() {
        assert_eq!(tier(&stats(90), 0), 1);
        assert_eq!(tier(&stats(90), 2), 3);
        assert_eq!(tier(&stats(130), 0), 2);
        assert_eq!(tier(&stats(700), 0), 3);
        assert_eq!(
            tier(&stats(39), 0),
            1,
            "level + 1 keeps the aim on below the gate"
        );
    }

    #[test]
    fn the_gate_needs_40_ki_and_the_cursor_starts_at_the_given_point() {
        assert!(Aim::start(&stats(39), 0, (208, 291)).is_none());
        let aim = Aim::start(&stats(40), 0, (208, 291)).expect("40 Ki opens the gate");
        assert_eq!(aim.cursor(), (208, 291));
    }

    #[test]
    fn holding_up_eases_the_cursor_toward_four_pixels_a_frame() {
        let mut aim = Aim::start(&stats(90), 0, (208, 291)).expect("gate");
        let up = AimInput {
            up: true,
            b: true,
            ..AimInput::default()
        };
        let mut ys = Vec::new();
        for _ in 0..5 {
            assert_eq!(aim.step(up, &[]), AimStep::Aiming);
            ys.push(aim.cursor().1);
        }
        assert_eq!(
            ys,
            [290, 288, 285, 283, 280],
            "the emulator's cursor (3323 to 3327)"
        );
    }

    #[test]
    fn a_target_matches_once_while_b_is_held_and_release_picks_the_first() {
        let target = Target::from_zone(1, &cotton_gil_zone());
        let mut aim = Aim::start(&stats(90), 0, (208, 291)).expect("gate");
        let targets = [target];
        let up = AimInput {
            up: true,
            b: true,
            ..AimInput::default()
        };
        let mut frames = 0;
        while aim.matched().is_empty() && frames < 40 {
            aim.step(up, &targets);
            frames += 1;
        }
        assert!(frames < 19, "the cursor reaches the box in {frames} frames");
        aim.step(up, &targets);
        assert_eq!(aim.matched().len(), 1, "matched once");
        let released = AimInput::default();
        assert_eq!(
            aim.step(released, &targets),
            AimStep::Released(Some(target))
        );
    }

    #[test]
    fn releasing_b_with_no_match_ends_the_aim_with_nothing() {
        let mut aim = Aim::start(&stats(90), 0, (208, 291)).expect("gate");
        let up = AimInput {
            up: true,
            b: true,
            ..AimInput::default()
        };
        for _ in 0..30 {
            aim.step(up, &[]);
        }
        assert_eq!(aim.step(AimInput::default(), &[]), AimStep::Released(None));
    }

    #[test]
    fn the_landing_arrives_after_24_frames() {
        let target = Target::from_zone(1, &cotton_gil_zone());
        let mut landing = Landing::new(&target);
        for _ in 1..LANDING_FRAMES {
            assert_eq!(landing.step(), None);
        }
        assert_eq!(landing.step(), Some((200, 228)));
    }

    #[test]
    fn the_cost_table_reads_the_extracted_json() {
        let json = br#"{"format":"instant-transmission-1","cost_table":{"address":"0x0871e0a4","costs":[40,80,480]}}"#;
        assert_eq!(cost_table(json), Ok(vec![40, 80, 480]));
        assert!(cost_table(b"{}").is_err());
        assert!(cost_table(br#"{"cost_table":{"costs":[]}}"#).is_err());
    }

    #[test]
    fn the_shipped_cost_table_starts_at_40() {
        let json = include_bytes!("../../../assets/content/instant-transmission.json");
        assert_eq!(cost_table(json).expect("the asset parses")[0], GATE_COST);
    }
}
