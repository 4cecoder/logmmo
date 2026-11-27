//! The player object's state slots and the contact and hurt transitions decoded from the ROM.
//!
//! Two state pointers sit on the player object (vtable `0x0804E1B4`):
//! - `+0x14`: the field controller. `FUN_0800ED18` swaps it: the old state's slot 3 is called, the
//!   pointer is stored, and the new state's slot 0 is called. Walk, wind-up, Ki drain and the slide
//!   state are switched this way (confirmed code).
//! - `+0x224`: the message state. `FUN_08010BB8` swaps it. The contact forwarder (`0x08010CB4`,
//!   player slot `0x58`), the HP-zero forwarder (`0x08010C9C`, player slot `0x7C`) and the timed
//!   hurt state use it (confirmed code). The field walk is not at this pointer (see docs).
//!
//! Addresses are GBA addresses. Confidence labels are in docs/re/player-actions.md, "Player states".

use crate::combat::{CONTACT_DESCRIPTOR_OFFSET, ContactBox};

/// The player-class vtable (confirmed by the vtable scan of `FUN_08010BF2`, `FUN_08010CB4`).
pub const PLAYER_VTABLE: u32 = 0x0804_E1B4;
/// Offset of the field controller pointer on the player object (confirmed, `FUN_0800ED18`).
pub const FIELD_STATE_OFFSET: u32 = 0x14;
/// Offset of the message state pointer on the player object (confirmed, `FUN_08010BB8`).
pub const MESSAGE_STATE_OFFSET: u32 = 0x224;
/// Player vtable offset of the hit-apply routine `FUN_08010BF2` (confirmed).
pub const PLAYER_OFFSET_APPLY_HIT: u32 = 0x5C;
/// Player vtable offset of the contact forwarder `FUN_08010CB4` (confirmed).
pub const PLAYER_OFFSET_CONTACT: u32 = 0x58;
/// Player vtable offset of the HP-zero forwarder `FUN_08010C9C` (confirmed).
pub const PLAYER_OFFSET_HP_ZERO: u32 = 0x7C;
/// Player vtable offset of the contact query `FUN_08010DDE` (index 9, confirmed).
pub const PLAYER_OFFSET_CONTACT_QUERY: u32 = 0x24;
/// The player's contact gate word at `+0x1CC` (confirmed: `FUN_08010DDE` tests it, `FUN_08010D7C`
/// clears it). Zero means contact cannot land.
pub const CONTACT_GATE_OFFSET: u32 = 0x1CC;
/// Animation byte set on entering the hurt state (`FUN_0802E354` and `FUN_0800DE60`, confirmed).
pub const HURT_ANIM: u8 = 0x38;
/// Frames the hurt state is given (word `+4` of its object, confirmed store by `FUN_0802E354`).
/// Whether it counts down by one per frame is inferred.
pub const HURT_FRAMES: u16 = 0x96;
/// The IWRAM object the hurt state restores to (`FUN_0802E42E`, confirmed store of `0x03001C3C`).
pub const RESTORE_OBJECT: u32 = 0x0300_1C3C;
/// The IWRAM object `FUN_08010D7C` puts in the field slot while contact is disabled (confirmed).
pub const DISABLED_OBJECT: u32 = 0x0300_2B54;

/// A slot index of a state vtable. Byte offset is `4 * index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateSlot {
    /// Slot 0: the message handler (contact, `0x08010CB4`) and the entry call of `FUN_0800ED18`.
    Message,
    /// Slot 1: the HP-zero handler (`0x08010C9C`). In the walk state it is a per-frame animation
    /// tick, not a defeat response.
    Animate,
    /// Slot 2: the per-frame update (inferred from the walk update's signature).
    Update,
    /// Slot 3: the exit call of `FUN_0800ED18` (inferred from the Slide and Ki drain exits).
    Exit,
}

impl StateSlot {
    /// The byte offset of this slot in the vtable.
    pub const fn offset(self) -> u32 {
        match self {
            Self::Message => 0,
            Self::Animate => 4,
            Self::Update => 8,
            Self::Exit => 12,
        }
    }
}

/// The field and message states with a decoded vtable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateClass {
    /// Field walk, vtable `0x0804BEF0`. Its update is `0x08012DEE`.
    Walk,
    /// Technique wind-up, vtable `0x0804DC14`. Its update is `0x0801AF3C`.
    Windup,
    /// Ki hold drain (R and B), vtable `0x0804C744`. Its update is `0x08012BC6`.
    KiHoldDrain,
    /// Slide to a target point (the walk's bump), vtable `0x0804D75C`.
    Slide,
    /// Vtable `0x0804C768`. Its entry `0x08012D24` checks a technique-list entry (role open).
    TechniqueList,
    /// Timed hurt state, vtable `0x08049D74` (three slots only).
    Hurt,
}

/// One state vtable: the thumb addresses of its slots, as the vtable-methods table lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateVtable {
    pub class: StateClass,
    pub vtable: u32,
    pub slots: &'static [u32],
}

/// The decoded state vtables. Slot addresses are from `re/vtable-methods.txt`.
pub const STATE_VTABLES: [StateVtable; 6] = [
    StateVtable {
        class: StateClass::Walk,
        vtable: 0x0804_BEF0,
        slots: &[0x0800_DE60, 0x0801_2FC4, 0x0801_2DEE, 0x0804_F5B0],
    },
    StateVtable {
        class: StateClass::Windup,
        vtable: 0x0804_DC14,
        slots: &[0x0801_AF2E, 0x0801_AF3C, 0x0801_AFE2, 0x0801_B002],
    },
    StateVtable {
        class: StateClass::KiHoldDrain,
        vtable: 0x0804_C744,
        slots: &[0x0801_2B90, 0x0804_E4E0, 0x0801_2BC6, 0x0801_2BA2],
    },
    StateVtable {
        class: StateClass::Slide,
        vtable: 0x0804_D75C,
        slots: &[0x0801_2D64, 0x0800_DE6C, 0x0800_DF1C, 0x0801_2D78],
    },
    StateVtable {
        class: StateClass::TechniqueList,
        vtable: 0x0804_C768,
        slots: &[0x0801_2D24, 0x0800_DE6C, 0x0804_FEAC, 0x0804_F6F0],
    },
    StateVtable {
        class: StateClass::Hurt,
        vtable: 0x0804_9D74,
        slots: &[0x0801_05FA, 0x0801_070E, 0x0804_F138],
    },
];

/// The player's state as this module models it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerState {
    /// A field controller at `+0x14`.
    Field(StateClass),
    /// The timed hurt state at `+0x224`, with the frames it has left.
    Hurt { frames_left: u16 },
    /// The IWRAM object the hurt state restores to.
    Restored,
    /// The IWRAM object that disables contact (`+0x1CC` is cleared with it).
    Disabled,
}

impl PlayerState {
    /// The vtable address of this state's class, when it has one in the decoded table.
    pub fn vtable(self) -> Option<u32> {
        let class = match self {
            Self::Field(class) => class,
            Self::Hurt { .. } => StateClass::Hurt,
            Self::Restored | Self::Disabled => return None,
        };
        STATE_VTABLES
            .iter()
            .find(|entry| entry.class == class)
            .map(|entry| entry.vtable)
    }
}

/// The hurt state `FUN_0802E354` installs: anim `HURT_ANIM`, `HURT_FRAMES` frames.
pub fn hurt_begin() -> PlayerState {
    PlayerState::Hurt {
        frames_left: HURT_FRAMES,
    }
}

/// One frame of the hurt state. Returns the next state: the hurt state until its frames run out,
/// then [`PlayerState::Restored`]. The one-frame countdown is **inferred**; the restore on the
/// exit path `FUN_0802E42E` is confirmed.
pub fn hurt_tick(state: PlayerState) -> PlayerState {
    match state {
        PlayerState::Hurt { frames_left } if frames_left > 1 => PlayerState::Hurt {
            frames_left: frames_left - 1,
        },
        PlayerState::Hurt { .. } => PlayerState::Restored,
        other => other,
    }
}

/// Whether a contact message reaches the message state's slot 0 (`FUN_08010DDE`, kind 0, confirmed).
///
/// The message kind byte must be 0 or 2. The contact gate `+0x1CC` must be nonzero. The message
/// box `(x0, y0, x1, y1)` must overlap the player's box with the strict test the routine uses:
/// `msg.x0 < p.x1`, `p.x0 < msg.x1`, `msg.y0 < p.y1`, `p.y0 < msg.y1`.
/// Kinds 1 and 2 of the same query use other boxes and are not modelled here (open).
pub fn contact_reaches_message_slot(
    gate_word: u32,
    kind: u8,
    message: ContactBox,
    player: ContactBox,
) -> bool {
    gate_word != 0 && (kind == 0 || kind == 2) && message.overlaps_strict(player)
}

/// The descriptor offset inside a contact message: the resolve routine's descriptor pointer is
/// `message + 0x14` (confirmed). Re-exported for the state code's callers.
pub const CONTACT_DESCRIPTOR: u32 = CONTACT_DESCRIPTOR_OFFSET;

/// The HP-zero forwarder's target for a message-state class: the slot 1 address (confirmed
/// dispatch). What that handler does at zero HP is **open** for every class; the walk's slot 1
/// is an animation tick (`0x08012FC4`), so it is not a defeat response.
pub fn hp_zero_slot(class: StateClass) -> Option<u32> {
    STATE_VTABLES
        .iter()
        .find(|entry| entry.class == class)
        .and_then(|entry| {
            entry
                .slots
                .get(StateSlot::Animate.offset() as usize / 4)
                .copied()
        })
}

/// The frame-table index the HP-zero response sets on the player (`FUN_0801070E` calls
/// `FUN_0800ECDA` with `0x11`; the frame table is the one `anim_set_frame` reads, confirmed).
pub const DEFEAT_FRAME_INDEX: u8 = 0x11;
/// Byte `+4` of the state object the HP-zero response installs at `+0x14` (`FUN_0801070E`
/// stores 5 there; the object's vtable is `0x0804C768`, confirmed).
pub const DEFEAT_STATE_ANIM: u8 = 5;
/// The frames of the timer object `FUN_0801070E` pushes onto the world's pending list
/// (`+0x610`); the word at `+4` is 200 (confirmed store). Its expiry action is **open**.
pub const DEFEAT_TIMER_FRAMES: u16 = 200;
/// Bit of a character table flag byte that makes the HP-zero response switch the active record
/// (`FUN_0801070E` tests `(flags << 26) < 0`, which is bit 5; confirmed bit, meaning inferred).
pub const DEFEAT_SWITCH_FLAG: u8 = 0x20;

/// What the HP-zero response does for the active character (`FUN_0801070E`, confirmed code).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefeatResponse {
    /// True when the character's table flags carry [`DEFEAT_SWITCH_FLAG`]. The routine then
    /// looks up a replacement record and makes it the active one; which record is **open**.
    pub switch_record: bool,
    /// The frame-table index set on the player (always [`DEFEAT_FRAME_INDEX`]).
    pub frame_index: u8,
    /// The state object installed at `+0x14` (its byte `+4`).
    pub state_anim: u8,
    /// The pending timer's frames.
    pub timer_frames: u16,
}

/// The response for a character whose table flag byte is `flags`.
pub fn defeat_response(flags: u8) -> DefeatResponse {
    DefeatResponse {
        switch_record: flags & DEFEAT_SWITCH_FLAG != 0,
        frame_index: DEFEAT_FRAME_INDEX,
        state_anim: DEFEAT_STATE_ANIM,
        timer_frames: DEFEAT_TIMER_FRAMES,
    }
}

/// The pending timer that follows the HP-zero response. The game's action at expiry is **open**;
/// this type only counts the frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefeatTimer {
    frames_left: u16,
}

impl DefeatTimer {
    /// A timer that runs for `frames` frames.
    pub fn start(frames: u16) -> Self {
        Self {
            frames_left: frames,
        }
    }

    /// Frames left before expiry.
    pub fn frames_left(&self) -> u16 {
        self.frames_left
    }

    /// Advances one frame. Returns true on the frame the timer expires (and on every later call).
    pub fn tick(&mut self) -> bool {
        self.frames_left = self.frames_left.saturating_sub(1);
        self.frames_left == 0
    }
}

/// Frames the field runs with no fade after the timer expires, before the screen fades
/// (**inferred**: the emulator fade starts about 122 frames after the timer's 200 frames, from
/// HP 0 at frame 2401; the wait's cause is not identified).
pub const DEFEAT_HOLD_FRAMES: u16 = 120;
/// Frames of the fade to black after the hold (**likely**: a linear fade fitted to the snapshots at
/// frames 2720, 2760, 2800 and 2840 of the 2026-10 run, brightness 256, 168, 80 and 0 of 248).
pub const DEFEAT_FADE_FRAMES: u16 = 113;
/// The text the defeat box shows: the segment of dialogue entry 0 between `@^` and `@`
/// (`assets/text/dialogue.txt`). The other segment of that entry is not shown (**confirmed**).
pub const DEFEAT_BOX_TEXT: &str = "You have died!";

/// Where the defeat sequence is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefeatPhase {
    /// The timer of [`DefeatResponse::timer_frames`]: the field runs with no player input.
    Timer,
    /// The hold before the fade. Its length is [`DEFEAT_HOLD_FRAMES`] (**inferred**).
    Hold,
    /// The fade to black over [`DEFEAT_FADE_FRAMES`].
    Fade,
    /// The box is up on the black screen and waits for the dismissing press.
    Box,
    /// The box was dismissed; the game returns to the title.
    Done,
}

/// The HP-zero sequence after a defeat: the timer, the hold, the fade, and the box. Confirmed
/// from the emulator (defeat at frame 2401; the fade and the box are visible in the snapshots):
/// the box closes on the A press. The title follows the box (**confirmed**, the title is at frame
/// 3520 after the press at 3500).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefeatSequence {
    response: DefeatResponse,
    phase: DefeatPhase,
    timer: DefeatTimer,
}

impl DefeatSequence {
    /// Starts the sequence for a defeat with `response` (see [`defeat_response`]).
    pub fn start(response: DefeatResponse) -> Self {
        Self {
            response,
            phase: DefeatPhase::Timer,
            timer: DefeatTimer::start(response.timer_frames),
        }
    }

    /// The response the defeat applied.
    pub fn response(&self) -> DefeatResponse {
        self.response
    }

    pub fn phase(&self) -> DefeatPhase {
        self.phase
    }

    /// Advances one frame. `dismiss` is the press that closes the box (A). Returns true on the
    /// frame the box is dismissed.
    pub fn tick(&mut self, dismiss: bool) -> bool {
        match self.phase {
            DefeatPhase::Timer => {
                if self.timer.tick() {
                    self.enter(DefeatPhase::Hold, DEFEAT_HOLD_FRAMES);
                }
            }
            DefeatPhase::Hold => {
                if self.timer.tick() {
                    self.enter(DefeatPhase::Fade, DEFEAT_FADE_FRAMES);
                }
            }
            DefeatPhase::Fade => {
                if self.timer.tick() {
                    self.phase = DefeatPhase::Box;
                }
            }
            DefeatPhase::Box => {
                if dismiss {
                    self.phase = DefeatPhase::Done;
                    return true;
                }
            }
            DefeatPhase::Done => {}
        }
        false
    }

    /// The screen's brightness, 256 for the frame as drawn and 0 for black. It falls in a straight
    /// line during the fade.
    pub fn brightness(&self) -> u16 {
        match self.phase {
            DefeatPhase::Timer | DefeatPhase::Hold => 256,
            DefeatPhase::Fade => {
                let total = u32::from(DEFEAT_FADE_FRAMES);
                let left = u32::from(self.timer.frames_left());
                u16::try_from(256 * left / total).unwrap_or(0)
            }
            DefeatPhase::Box | DefeatPhase::Done => 0,
        }
    }

    fn enter(&mut self, phase: DefeatPhase, frames: u16) {
        self.phase = phase;
        self.timer = DefeatTimer::start(frames);
    }
}

/// Frame mask of the contact drain `FUN_08029902`: it applies a hit when `(frame & 0x3F) == 0`
/// (confirmed from the decompile; the frame is the global word at `0x03000F94`).
pub const CONTACT_DRAIN_MASK: u32 = 0x3F;
/// The counter damage the contact drain passes to the hit-apply routine: `0x400`, one HP (confirmed).
pub const CONTACT_DRAIN_POWER: u32 = 0x400;

/// The counter damage one frame of the contact drain applies to the player, or `None` for no hit.
///
/// `in_contact` is the player's contact gate word (`+0x1CC`) being nonzero, `hp` the player's HP
/// word (the drain does nothing at zero). The drain is run by the object whose tree reaches the
/// drain leaf while the object overlaps the player (`player-damage.md`, section 9). Whether a
/// second overlapping object adds its own tick is **open**.
pub fn contact_drain_damage(in_contact: bool, hp: u16, frame: u32) -> Option<u32> {
    (in_contact && hp > 0 && (frame & CONTACT_DRAIN_MASK) == 0).then_some(CONTACT_DRAIN_POWER)
}

/// Counter units per HP: the drain's power is one HP when it is `0x400`, the same shift as the enemy
/// counter (`object_types::COUNTER_SHIFT`).
pub const CONTACT_HP_SHIFT: u32 = 10;

/// The HP the player loses this frame to the contact drain (0 for no hit). The field observed one HP per
/// tick in the emulator; the damage formula of `FUN_08010BF2` is not applied (**inferred**).
pub fn contact_drain_hp_loss(in_contact: bool, hp: u16, frame: u32) -> u16 {
    contact_drain_damage(in_contact, hp, frame)
        .and_then(|power| u16::try_from(power >> CONTACT_HP_SHIFT).ok())
        .unwrap_or(0)
}

/// The IWRAM object the player holds in `+0x14` while standing (vtable `0x0804C790`).
/// **Confirmed**: the watch of `+0x14` in the field run (session `port-pstates`) reads this value at rest.
pub const IDLE_OBJECT: u32 = 0x0300_2B44;
/// The IWRAM object held in `+0x14` while the held direction walks (vtable `0x0804C3A8`).
/// **Confirmed**: the value is held for the whole RIGHT and LEFT holds of the run.
pub const WALK_OBJECT: u32 = 0x0300_2B4C;
/// The IWRAM object held in `+0x14` during the talk pose. **Confirmed** by emulator: the A press at frame
/// 2500 (with a talk target in front) sets `+0x14` to this value at frame 2502, and the idle object is back at
/// frame 2517. Vtable `0x0804C35C`; its update `0x0804FEAC` is shared with the technique list.
pub const TALK_OBJECT: u32 = 0x0300_1B50;
/// Frames the talk state lasts. **Inferred** from one sample (2502 to 2517).
pub const TALK_FRAMES: u16 = 15;
/// Frames the pose lasts after an A press with nothing in front (the same object `0x03001B50`). **Measured** on
/// the Other World route (`docs/re/lockstep.md`, the stall): the pose begins on the frame after the press and
/// the idle object is back 16 frames later at 9991 to 10007, 10011 to 10027, 10031 to 10047 and 10051 to 10067.
pub const POSE_FRAMES: u16 = 16;
/// Frames the technique wind-up lasts. **Confirmed**: the heap object at `0x0202D5DC` (run of the session)
/// is held from frame 2401 to 2441, after the B press at 2400.
pub const WINDUP_FRAMES: u16 = 40;

/// The field state of the player object, as the placed objects can read it from `+0x14`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldState {
    /// Standing (`IDLE_OBJECT`).
    #[default]
    Idle,
    /// Walking with a held direction (`WALK_OBJECT`).
    Walk,
    /// The talk pose after an A press with a talk target in front (`TALK_OBJECT`), for `TALK_FRAMES`.
    Talk,
    /// The technique wind-up, a heap object (no static address), for `WINDUP_FRAMES`.
    Windup,
}

impl FieldState {
    /// The static IWRAM object this state is at in `+0x14`. The wind-up is a heap object and has none.
    pub const fn static_object(self) -> Option<u32> {
        match self {
            Self::Idle => Some(IDLE_OBJECT),
            Self::Walk => Some(WALK_OBJECT),
            Self::Talk => Some(TALK_OBJECT),
            Self::Windup => None,
        }
    }

    /// Whether the state runs for a fixed number of frames and ignores the held direction.
    pub const fn is_timed(self) -> bool {
        matches!(self, Self::Talk | Self::Windup)
    }
}

/// The player's field state machine. Only the transitions the emulator confirmed are modelled:
/// idle and walk follow the held direction; a talk (A with a target) and a wind-up (B with a technique)
/// are timed and take over until they run out, then the player is idle or walking again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldPlayer {
    state: FieldState,
    frames_left: u16,
}

impl FieldPlayer {
    /// The current state.
    pub const fn state(&self) -> FieldState {
        self.state
    }

    /// The state object `+0x14` holds, or `None` for the heap wind-up.
    pub const fn object(&self) -> Option<u32> {
        self.state.static_object()
    }

    /// The A press found a talk target: the talk pose starts (**confirmed**, one sample).
    pub fn begin_talk(&mut self) {
        self.begin(FieldState::Talk, TALK_FRAMES);
    }

    /// The A press found no talk target: the same pose runs for [`POSE_FRAMES`] (see that constant). Its
    /// alternating sound is not played.
    pub fn begin_pose(&mut self) {
        self.begin(FieldState::Talk, POSE_FRAMES);
    }

    /// The B press started a technique: the wind-up starts (**confirmed**, one sample).
    pub fn begin_windup(&mut self) {
        self.begin(FieldState::Windup, WINDUP_FRAMES);
    }

    /// Counts a timed state down by one frame. When it runs out the player is idle; the frame's walk
    /// state is then given by [`FieldPlayer::set_walking`].
    pub fn tick(&mut self) {
        if !self.state.is_timed() {
            return;
        }
        if self.frames_left > 1 {
            self.frames_left -= 1;
        } else {
            self.state = FieldState::Idle;
            self.frames_left = 0;
        }
    }

    /// Sets walk or idle from the held direction. A timed state is not changed by it.
    pub fn set_walking(&mut self, walking: bool) {
        if self.state.is_timed() {
            return;
        }
        self.state = if walking {
            FieldState::Walk
        } else {
            FieldState::Idle
        };
    }

    fn begin(&mut self, state: FieldState, frames: u16) {
        self.state = state;
        self.frames_left = frames;
    }
}

/// Frames the player is pushed after an accepted enemy hit (**measured**: the emulator's first hit in area
/// (15, 10) moved the player on 23 of the 24 frames after the hit's frame, 18 pixels in all, from the state
/// trace; the rounding of the whole-pixel trace is the only uncertainty).
pub const KNOCKBACK_FRAMES: u32 = 24;
/// The push per frame in 8.8 units (192 = 0.75 pixel). **Measured**: with this speed the 8.8 position
/// reproduces every whole-pixel step of the first hit's window.
pub const KNOCKBACK_SPEED: i32 = 192;

/// The push vector of one frame in 8.8 units for a hit whose attacker faces `side` (the tier enter's facing,
/// which the message carries as the descriptor's byte 0). **Confirmed** from the original's push routine
/// `0x0800DF1C`, which moves the player by `pos - table[facing ^ 1]` on each push frame (the table at
/// `0x080725C0` holds `(0, 192)` down, `(0, -192)` up, `(-192, 0)` left and `(192, 0)` right for facings 0 to 3),
/// and the hurt's facing rule `0x080107FC`, which installs `facing ^ 1` on the player. So the push runs the way
/// the attacker faces: a player below a downward attacker is pushed down, and the axis is the one the tier
/// enter chose (the larger of the two centre distances, ties vertical).
pub fn knockback_velocity(side: u8) -> (i32, i32) {
    match side & 3 {
        0 => (0, KNOCKBACK_SPEED),
        1 => (0, -KNOCKBACK_SPEED),
        2 => (-KNOCKBACK_SPEED, 0),
        _ => (KNOCKBACK_SPEED, 0),
    }
}

/// The facing the hurt installs on the player (`0x080107FC` stores `side ^ 1` at the player's `+0x10`, confirmed
/// by the write trace of the cave-mouth hit at frame 2511).
pub fn knockback_facing(side: u8) -> u8 {
    (side ^ 1) & 3
}

/// The 8.8 offset of one knockback frame along each axis, or zero once the push is over. `age` counts the
/// frames since the hit (0 on the frame after it).
pub fn knockback_step(age: u32, side: u8) -> (i32, i32) {
    if age < KNOCKBACK_FRAMES {
        knockback_velocity(side)
    } else {
        (0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player_box() -> ContactBox {
        ContactBox {
            x0: 100,
            y0: 100,
            x1: 116,
            y1: 116,
        }
    }

    #[test]
    fn slot_offsets_are_word_indices() {
        assert_eq!(StateSlot::Message.offset(), 0);
        assert_eq!(StateSlot::Animate.offset(), 4);
        assert_eq!(StateSlot::Update.offset(), 8);
        assert_eq!(StateSlot::Exit.offset(), 12);
    }

    #[test]
    fn walk_vtable_matches_decoded_slots() {
        let walk = STATE_VTABLES
            .iter()
            .find(|entry| entry.class == StateClass::Walk);
        let Some(walk) = walk else {
            panic!("walk entry missing");
        };
        assert_eq!(walk.vtable, 0x0804_BEF0);
        assert_eq!(walk.slots[0], 0x0800_DE60);
        assert_eq!(walk.slots[2], 0x0801_2DEE);
        assert_eq!(hp_zero_slot(StateClass::Walk), Some(0x0801_2FC4));
    }

    #[test]
    fn every_class_has_a_unique_vtable() {
        for (i, a) in STATE_VTABLES.iter().enumerate() {
            for b in STATE_VTABLES.iter().skip(i + 1) {
                assert_ne!(a.vtable, b.vtable);
                assert_ne!(a.class, b.class);
            }
        }
    }

    #[test]
    fn field_states_report_their_vtable() {
        assert_eq!(
            PlayerState::Field(StateClass::Walk).vtable(),
            Some(0x0804_BEF0)
        );
        assert_eq!(
            PlayerState::Hurt { frames_left: 3 }.vtable(),
            Some(0x0804_9D74)
        );
        assert_eq!(PlayerState::Restored.vtable(), None);
        assert_eq!(PlayerState::Disabled.vtable(), None);
    }

    #[test]
    fn hurt_lasts_its_frames_then_restores() {
        let mut state = hurt_begin();
        assert_eq!(state, PlayerState::Hurt { frames_left: 0x96 });
        for _ in 0..(HURT_FRAMES - 1) {
            state = hurt_tick(state);
            assert!(matches!(state, PlayerState::Hurt { .. }));
        }
        assert_eq!(hurt_tick(state), PlayerState::Restored);
        assert_eq!(hurt_tick(PlayerState::Restored), PlayerState::Restored);
    }

    #[test]
    fn contact_needs_gate_kind_and_overlap() {
        let hit = ContactBox {
            x0: 110,
            y0: 110,
            x1: 130,
            y1: 130,
        };
        assert!(contact_reaches_message_slot(1, 0, hit, player_box()));
        assert!(contact_reaches_message_slot(1, 2, hit, player_box()));
        assert!(!contact_reaches_message_slot(0, 0, hit, player_box()));
        assert!(!contact_reaches_message_slot(1, 1, hit, player_box()));
        let far = ContactBox {
            x0: 116,
            y0: 100,
            x1: 130,
            y1: 116,
        };
        assert!(!contact_reaches_message_slot(1, 0, far, player_box()));
    }

    #[test]
    fn contact_descriptor_sits_at_message_plus_0x14() {
        assert_eq!(CONTACT_DESCRIPTOR, 0x14);
    }

    #[test]
    fn defeat_response_switches_record_only_with_flag_bit_five() {
        assert!(!defeat_response(0x10).switch_record);
        assert!(defeat_response(0x20).switch_record);
        assert!(defeat_response(0x30).switch_record);
        let response = defeat_response(0x00);
        assert_eq!(response.frame_index, 0x11);
        assert_eq!(response.state_anim, 5);
        assert_eq!(response.timer_frames, 200);
    }

    #[test]
    fn defeat_timer_expires_after_its_frames_and_stays_expired() {
        let mut timer = DefeatTimer::start(3);
        assert!(!timer.tick());
        assert!(!timer.tick());
        assert_eq!(timer.frames_left(), 1);
        assert!(timer.tick());
        assert!(timer.tick());
        assert_eq!(timer.frames_left(), 0);
    }

    #[test]
    fn defeat_sequence_runs_timer_hold_fade_then_waits_for_the_press() {
        let mut sequence = DefeatSequence::start(defeat_response(0));
        assert_eq!(sequence.phase(), DefeatPhase::Timer);
        for _ in 0..199 {
            assert!(!sequence.tick(false));
        }
        assert_eq!(sequence.phase(), DefeatPhase::Timer);
        sequence.tick(false);
        assert_eq!(sequence.phase(), DefeatPhase::Hold);
        for _ in 0..DEFEAT_HOLD_FRAMES {
            sequence.tick(false);
        }
        assert_eq!(sequence.phase(), DefeatPhase::Fade);
        assert_eq!(sequence.brightness(), 256);
        for _ in 0..DEFEAT_FADE_FRAMES / 2 {
            sequence.tick(false);
        }
        let mid = sequence.brightness();
        assert!(mid > 0 && mid < 256, "the fade is partway: {mid}");
        for _ in 0..DEFEAT_FADE_FRAMES - DEFEAT_FADE_FRAMES / 2 {
            sequence.tick(false);
        }
        assert_eq!(sequence.phase(), DefeatPhase::Box);
        assert_eq!(sequence.brightness(), 0);
        assert!(
            !sequence.tick(false),
            "the box is not dismissed without the press"
        );
        assert_eq!(sequence.phase(), DefeatPhase::Box);
        assert!(sequence.tick(true), "the press dismisses the box");
        assert_eq!(sequence.phase(), DefeatPhase::Done);
        assert!(!sequence.tick(true), "the sequence finishes once");
    }

    #[test]
    fn defeat_sequence_timing_follows_the_response_timer() {
        let response = DefeatResponse {
            timer_frames: 2,
            ..defeat_response(0)
        };
        let mut sequence = DefeatSequence::start(response);
        assert!(!sequence.tick(false));
        assert_eq!(sequence.phase(), DefeatPhase::Timer);
        assert!(!sequence.tick(false));
        assert_eq!(sequence.phase(), DefeatPhase::Hold);
        assert_eq!(sequence.response(), response);
    }

    #[test]
    fn contact_drain_loses_one_hp_per_hit_and_none_otherwise() {
        assert_eq!(contact_drain_hp_loss(true, 135, 0x40), 1);
        assert_eq!(contact_drain_hp_loss(true, 135, 0x41), 0);
        assert_eq!(contact_drain_hp_loss(false, 135, 0x40), 0);
        assert_eq!(contact_drain_hp_loss(true, 0, 0x40), 0);
    }

    #[test]
    fn contact_drain_hits_one_hp_every_64_frames_only_in_contact_with_hp() {
        let cases = [
            (true, 135, 0x40, Some(0x400)),
            (true, 135, 0x80, Some(0x400)),
            (true, 135, 0x41, None),
            (true, 135, 0x20, None),
            (false, 135, 0x40, None),
            (true, 0, 0x40, None),
        ];
        for (in_contact, hp, frame, expected) in cases {
            assert_eq!(
                contact_drain_damage(in_contact, hp, frame),
                expected,
                "contact {in_contact} hp {hp} frame {frame:#x}"
            );
        }
    }

    #[test]
    fn confirmed_state_objects_are_distinct_iwram_words() {
        let objects = [IDLE_OBJECT, WALK_OBJECT, TALK_OBJECT];
        for (i, a) in objects.iter().enumerate() {
            assert_eq!(a % 4, 0, "{a:#010x} is word aligned");
            assert!((0x0300_0000..0x0300_8000).contains(a), "{a:#010x} is IWRAM");
            for b in objects.iter().skip(i + 1) {
                assert_ne!(a, b);
            }
        }
        assert_eq!(FieldState::Talk.static_object(), Some(0x0300_1B50));
        assert_eq!(FieldState::Idle.static_object(), Some(0x0300_2B44));
        assert_eq!(FieldState::Walk.static_object(), Some(0x0300_2B4C));
        assert_eq!(FieldState::Windup.static_object(), None);
    }

    #[test]
    fn a_fresh_player_stands_still() {
        let player = FieldPlayer::default();
        assert_eq!(player.state(), FieldState::Idle);
        assert_eq!(player.object(), Some(IDLE_OBJECT));
    }

    #[test]
    fn held_direction_switches_between_idle_and_walk() {
        let mut player = FieldPlayer::default();
        player.set_walking(true);
        assert_eq!(player.state(), FieldState::Walk);
        assert_eq!(player.object(), Some(WALK_OBJECT));
        player.set_walking(false);
        assert_eq!(player.state(), FieldState::Idle);
    }

    #[test]
    fn talk_lasts_its_frames_then_the_player_is_idle_or_walking() {
        let mut player = FieldPlayer::default();
        player.begin_talk();
        assert_eq!(player.object(), Some(TALK_OBJECT));
        for _ in 0..(TALK_FRAMES - 1) {
            player.tick();
            player.set_walking(true);
            assert_eq!(player.state(), FieldState::Talk, "held during the talk");
        }
        player.tick();
        player.set_walking(true);
        assert_eq!(
            player.state(),
            FieldState::Walk,
            "the talk ends on the walk"
        );
    }

    #[test]
    fn a_pose_without_a_target_lasts_sixteen_frames_then_the_player_is_idle() {
        let mut player = FieldPlayer::default();
        player.begin_pose();
        assert_eq!(player.object(), Some(TALK_OBJECT));
        for _ in 0..(POSE_FRAMES - 1) {
            player.tick();
            assert_eq!(player.state(), FieldState::Talk, "held during the pose");
        }
        player.tick();
        assert_eq!(player.state(), FieldState::Idle, "the pose ends after 16");
    }

    #[test]
    fn talk_ends_idle_when_no_direction_is_held() {
        let mut player = FieldPlayer::default();
        player.begin_talk();
        for _ in 0..TALK_FRAMES {
            player.tick();
            player.set_walking(false);
        }
        assert_eq!(player.state(), FieldState::Idle);
    }

    #[test]
    fn windup_is_a_heap_state_for_its_frames() {
        let mut player = FieldPlayer::default();
        player.begin_windup();
        assert_eq!(player.state(), FieldState::Windup);
        assert_eq!(player.object(), None);
        for _ in 0..WINDUP_FRAMES {
            player.tick();
        }
        assert_eq!(player.state(), FieldState::Idle);
    }

    #[test]
    fn beginning_a_talk_again_restarts_its_frames() {
        let mut player = FieldPlayer::default();
        player.begin_talk();
        player.tick();
        player.begin_talk();
        assert_eq!(player.state(), FieldState::Talk);
    }
}
