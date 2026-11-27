//! Runs one script block frame by frame and dispatches accessors 31-247 (the game's commands) to a
//! host. The opcodes and the state accessors 0-30 come from `script_vm`; this module adds the
//! suspension on wait commands and the command table with its documented stack effects.

use crate::game_state::FlagSet;
use crate::script_vm::{self, Execution, GameScriptHost, Step, VmError};
use crate::shop::ShopEntry;

/// Largest stack the runner allows; scripts in the extracted packages stay far below this.
const STACK_LIMIT: usize = 256;
/// Instructions one `run_frame` call may execute before the runner gives up on a loop.
pub const DEFAULT_FRAME_STEP_LIMIT: usize = 100_000;
/// First accessor index that is a command rather than a state accessor.
const COMMAND_BASE: u8 = 31;
/// The midpoint of a 16 by 8 actor footprint from its position (`FUN_0800FDFA`'s rect, **inferred** size).
const ACTOR_FOOTPRINT_CENTRE: (i32, i32) = (8, 4);
/// The camera's offset from a focus point to its corner: the GBA screen is 240 by 160 (`FUN_08000000`'s
/// `- 0x78`, `- 0x50` in accessor 49).
const CAMERA_CENTRE_OFFSET: (i32, i32) = (120, 80);
/// Volume that `cmd_play_sfx` (accessor 31) plays at.
const SFX_DEFAULT_VOLUME: i32 = 0x40;
/// The IWRAM word accessor 246 reads (`0x08003BEA`, pool `0x08003C4C`, **confirmed**).
pub const IWRAM_WORD_246: u32 = 0x0300_1004;

/// Quarter-wave of the ROM's 256-entry 16.16 signed sine table (`0x087B6EEC`, pool `0x080008EC`,
/// **confirmed**). Accessors 179 (`0x08000750`) and 180 (`0x08000782`) index this table by
/// `angle & 0xFF` (sin) and `(angle + 64) & 0xFF` (cos).
const ROM_SIN_QUARTER: [i32; 65] = [
    0, 1608, 3215, 4821, 6423, 8022, 9616, 11204, 12785, 14359, 15923, 17479, 19024, 20557, 22078,
    23586, 25079, 26557, 28020, 29465, 30893, 32302, 33692, 35061, 36409, 37736, 39039, 40319,
    41575, 42806, 44011, 45189, 46340, 47464, 48558, 49624, 50660, 51665, 52639, 53581, 54491,
    55368, 56212, 57022, 57797, 58538, 59243, 59913, 60547, 61144, 61705, 62228, 62714, 63162,
    63571, 63943, 64276, 64571, 64826, 65043, 65220, 65358, 65457, 65516, 65536,
];

/// Exact 16.16 sine entry from ROM table `0x087B6EEC` for `angle & 0xFF`.
pub fn rom_sin_q16(angle: i32) -> i32 {
    let idx = (angle & 0xFF) as usize;
    match idx {
        0..=64 => ROM_SIN_QUARTER[idx],
        65..=127 => ROM_SIN_QUARTER[128 - idx],
        128..=192 => -ROM_SIN_QUARTER[idx - 128],
        _ => -ROM_SIN_QUARTER[256 - idx],
    }
}

/// Exact 16.16 cosine entry (`rom_sin_q16(angle + 64)`), matching accessor 180 (`0x08000782`).
pub fn rom_cos_q16(angle: i32) -> i32 {
    rom_sin_q16(angle.wrapping_add(64))
}

/// What a suspended script is waiting for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wait {
    /// Still waiting for this many more frames. `Frames(0)` resumes on the next frame.
    Frames(u32),
    /// Waiting until `ScriptHost::armed_wait_done` returns true.
    Armed,
    /// Waiting until `ScriptHost::modal_wait_done` returns true: a modal scene the command pushed
    /// (accessor 50's camera pan, accessor 58's queue) runs to its end before the script resumes.
    Modal,
    /// Waiting until `ScriptHost::save_menu_result` returns the save scene's result. The runner then
    /// pushes `result - 1`, as accessor 140 does in the original (`scene_push` return minus 1).
    SaveMenu,
    /// Waiting until `ScriptHost::menu_result` returns the selection of the modal menu accessor 167
    /// opened. The runner pushes the selection index as it is (**inferred**: the original pushes
    /// `scene_push` result minus 1, and the selection is that index).
    Menu,
}

/// Result of `ScriptRunner::run_frame`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunStatus {
    Suspended(Wait),
    Finished,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Warp {
    pub group: i32,
    pub area: i32,
    pub selector: i32,
    pub x: i32,
    pub y: i32,
    pub fade: bool,
}

/// An object spawned at a group, area and position (accessor 119, no fade).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Spawn {
    pub group: i32,
    pub area: i32,
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sfx {
    pub id: i32,
    pub volume: i32,
}

/// A host-visible effect of a command. The host decides what it means; the runner only reports it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScriptEvent {
    Warp(Warp),
    Spawn(Spawn),
    Sfx(Sfx),
    Song(i32),
    /// Accessors 181-184 start the sequence package `id` (a table index; see `crate::sequence`).
    /// The script then waits for the host to report it finished through `armed_wait_done`.
    Sequence {
        id: i32,
    },
    /// Accessor 140 (`FUN_08002720`) opens the save scene. `v` is its popped argument: nonzero
    /// sets the point-select flag of the save (`docs/re/save.md`, "How a save is reached"). The
    /// script waits until the host reports the scene's result through `ScriptHost::save_menu_result`.
    OpenSaveMenu {
        v: i32,
    },
    /// Accessors 60, 68, 71, 77, 83, 85, 96 and the queue objects 74, 90 and 93 append one command
    /// object to the list of the actor `slot`, as the script gives it (the original resolves it with
    /// `FUN_080001C6`). `values` are the object's stored fields, bottom to top: 60 and 83 store one
    /// byte, 68 stores the pair (x, y) and a value, 71 stores the actor it refers to (the top
    /// operand), 77 stores none, 85 stores four values, 74 and 90 store one value and 93 two. What
    /// the actor's list does with the object is open for 74, 90 and 93 (`docs/re/script-commands.md`).
    ActorCommand {
        accessor: u8,
        slot: i32,
        values: Vec<i32>,
    },
    /// Accessor 118: spawns the object as accessor 119 does, and starts the fade first.
    SpawnFade(Spawn),
    /// Accessor 48 (`0x08000AFC`): sends message 0x15 to the object at ROM `0x080555B4` when its
    /// flag bit is set. Which box it opens and where its string comes from are open.
    StartPendingMessage,
    /// Accessor 58 (`0x08000CE8`): runs the queue that accessor 57 fills, and the script waits until
    /// the queue's scene has ended (`scene_push`). The host decides what the queue holds.
    QueueRun,
    /// Accessor 50 (`0x08001FE4`): pushes a modal camera pan to `(x, y)` (pixels) over `count`,
    /// and the script waits until it ends (`FUN_08007858`, `FUN_08015B68`, `scene_push`).
    CameraPan {
        x: i32,
        y: i32,
        count: i32,
    },
    /// Accessor 49 (`0x31`, `0x0800201E`): modal camera pan to actor `slot`'s centre over `count`
    /// frames, emitted when the host has not pre-populated `actor_position(slot)`. The script waits
    /// until the pan ends (`Wait::Modal`).
    CameraPanToActor {
        slot: i32,
        count: i32,
    },
    /// Accessors 52 (`0x34`, `cmd_mgr_call_noargs_b`) and 69 (`0x45`, `cmd_make_0x40_obj`): actor
    /// facing / pose / visibility state control. Accessor 52 has no operands (`slot: None`);
    /// accessor 69 pops `[slot, a, b, c]`.
    ActorState {
        accessor: u8,
        slot: Option<i32>,
        values: Vec<i32>,
    },
    /// Accessor 144 (`0x90`, `cmd_spawn_slot_obj_range`): scripted arena/event trigger on `slot`
    /// with range operands `(min, max)`.
    ArenaTrigger {
        slot: i32,
        min: i32,
        max: i32,
    },
    /// Accessor 54 (`0x08000C36`): passes `value` to the method dispatcher `0x08009108` on the
    /// object at `DAT_08000E04 + 0xC`, as the method index. The object and the method are open.
    ObjectMethod {
        value: i32,
    },
    /// Accessor 120 (`0x08002404`): fades the screen to black over `frames` (the palette snapshot
    /// scene with step `v`). The script waits `frames` frames (`Wait::Frames`). Measured in the
    /// emulator: the black is reached at about the frame the script resumes (`docs/re/script-commands.md`).
    FadeOut {
        frames: i32,
    },
    /// Accessor 121 (`0x08002438`): fades the screen in from black over `frames`, and the script
    /// waits as many frames. The fade's length and start are inferred from the emulator.
    FadeIn {
        frames: i32,
    },
    /// Accessor 37 (`0x08000906`): sets bit `layer` of the display control word (`DISPCNT` bit 8 +
    /// layer, `FUN_080096AC`). The port composes no background layers, so the event is only reported.
    ShowBgLayer {
        layer: i32,
    },
    /// Accessor 38 (`0x0800091E`): clears bit `layer` of the display control word (`FUN_08009692`,
    /// the inverse of accessor 37; confirmed from the decompile). Only reported, as 37 is.
    HideBgLayer {
        layer: i32,
    },
    /// Accessor 39 (`0x08000936`): sets the BG control register of layer `layer` (`BG0CNT + 2 * layer`) to the
    /// layer's table value plus `value` (`FUN_080096C4`, **confirmed** from the decompile). Only reported: the
    /// port composes no background layers.
    BgControl {
        layer: i32,
        value: i32,
    },
    /// Accessor 138 (`0x8A`, `cmd_global_set_value`): activates list-E zone `index` on the current map
    /// (bypassing an `Activation::Never` gate, e.g. `(1, 17)` Cotton Gi activating zone 4).
    ActivateZone {
        index: i32,
    },
    /// Accessor 139 (`0x08002702`): sets the area flag word (`0x03002A58`) to 1 when the nested word
    /// `list+0xC0+0xC` (the trigger list's `+0xC0` block) is nonzero, then calls `FUN_08008AA0(area, 0)`:
    /// the area's list walk and its selector spawn block are rebuilt with the gates tested now. The
    /// port tests every trigger's gate when it is used, so the rebuild has no port effect; the flag and
    /// the nested word are not modelled. Only reported.
    RefreshArea,
    /// Accessor 47 (`0x08000AF0`, `0x080046F4`): sets bit 1 of the literal-pool manager's flag byte
    /// and inserts a new object into the root list (confirmed by disassembly; the object's fields
    /// are not modelled).
    InsertObject,
    /// Accessor 107 (`0x08001E6E`): creates an object of `kind` at `(x, y)` through `FUN_08021174`
    /// and appends it to the root list. The operands are bottom `x`, then `y`, then top `kind`
    /// (confirmed by disassembly).
    SpawnObject {
        x: i32,
        y: i32,
        kind: i32,
    },
    /// Accessor 178 (`0x08003030`): constructs an object of `kind` through `0x0802BFBC`, which takes
    /// its size and fields from a table by kind, at `(x, y)`, then appends it to the object list at
    /// the context's `+0x18`. The operands are bottom `kind`, then `x`, then top `y` (the bottom
    /// operand is the first argument of `0x0802BFBC`; the pair is the other two; inferred).
    ConstructObject {
        kind: i32,
        x: i32,
        y: i32,
    },
    /// Accessors 98, 99, 100, 102, 104 and 105 queue a command object on the object `object` (looked
    /// up by id, `FUN_08011C70`, not the actor slot lookup). `values` are the stored fields in pop
    /// order; 99 and 100 store none (100 stores the payload 1 in the object, not a pop). What the
    /// object's list does with them is open (`docs/re/script-commands.md`).
    ObjectCommand {
        accessor: u8,
        object: i32,
        values: Vec<i32>,
    },
    /// Accessors 61, 64, 65, 66, 67, 73, 78, 79 and 81 create an object with fixed fields and append
    /// it to the slot list of `slot` (the deepest operand, as for `ActorCommand`). `values` are the
    /// object's fields in pop order; what the actor does with the object is open.
    SlotObject {
        accessor: u8,
        slot: i32,
        values: Vec<i32>,
    },
    /// Accessor 53 (`0x08000BF0`): creates an object of `kind` at `(x, y)` and registers it. The
    /// operands are bottom `kind`, then `x`, then top `y`.
    SpawnAt {
        kind: i32,
        x: i32,
        y: i32,
    },
    /// Accessor 51 (`0x0800207E`): spawns the actor for `slot`, the base actor or the controller
    /// actor by the slot's profile. The actor's placement is open.
    SpawnActor {
        slot: i32,
    },
    /// Accessors 43 and 44 set the display rectangle of the two layer objects to `values` (four
    /// values, pop order) and show (`shown`) or hide them. The port composes no layers, so the event
    /// is only reported.
    LayerRect {
        shown: bool,
        values: Vec<i32>,
    },
    /// Accessors 45 and 46 (`FUN_08000A50`, `FUN_08000AA0`) set the display rectangle of the second
    /// layer object (`+0xAC`, not `+0xA8`/`+0xB0`) to `values` and show or hide it. The walk test reads
    /// `+0xA8` only, so the event is reported and does not change the walkable map (**confirmed**).
    AuxLayerRect {
        shown: bool,
        values: Vec<i32>,
    },
    /// Accessor 143 (`0x080028B0`): shows the opponent's HP bar for the object of `slot` (the bar
    /// object `0x080195A8`, built with base 0 and scale 100, so the length is
    /// `53 * counter / counter_max`). Broadcast 0x13 slides it out (`docs/re/hud.md`).
    OpponentBar {
        slot: i32,
    },
    /// Accessor 145 (`0x08002918`): broadcasts `message` with argument 0 to the object list. The
    /// script's only broadcast uses message 0x13.
    Broadcast {
        message: i32,
    },
    /// Accessor 57 (`0x08000CA6`): appends `value` (after slot resolution) to the global queue that
    /// accessor 58 runs. The queue's contents are open.
    QueueValue {
        value: i32,
    },
    /// Accessor 113 (`0x080020E4`): stores 1 in the area flag that accessor 115 tests before it
    /// unloads the area. The port has no area flag store yet, so the event is only reported.
    SetAreaFlag,
    /// Accessor 40 (`0x0800097A` -> `FUN_080096EA`): sets/clears GBA `BLDCNT` target-1 (`bit layer`,
    /// from `mask & 1`) and target-2 (`bit 8 + layer`, from `mask & 2`) for `layer`.
    BgBlendTarget {
        layer: i32,
        mask: i32,
    },
    /// Accessor 41 (`0x08003096`): dispatches vtable slot 3 on `table[index]` with `&(x, y)`.
    TableMethodCall {
        index: i32,
        x: i32,
        y: i32,
    },
    /// Accessor 42 (`0x08000958` -> `FUN_08009728`): writes GBA `BLDALPHA` coefficients (`0..=16`,
    /// converted from `0..=100` percent via `(v * 0x290) >> 12`).
    BgBlendAlpha {
        eva: i32,
        evb: i32,
    },
    /// Accessor 132 (`0x0800253C` -> `FUN_08018346`): spawns a template-table object `id` and
    /// appends it to the root object list.
    SpawnTemplateObject {
        id: i32,
    },
    /// Accessor 142 (`0x08002862`): sets the scene-reset flag, clears object/sprite lists, and
    /// switches to the reset/title scene (`0x0803D850`).
    ResetScene,
    /// Accessor 168 (`0x08002EE2` -> `FUN_0801375E`): fuses character records `first` and `second`
    /// into `target` with `mode` and `duration_frames` (`-1` if permanent, else `seconds * 60`).
    FuseCharacters {
        target: i32,
        mode: i32,
        first: i32,
        second: i32,
        duration_frames: i32,
    },
    /// Accessors 174 (`0x08002FE4`) and 175 (`0x0800300C`): enables (`Some(seconds * 60)`) or
    /// disables (`None`) the HUD countdown timer (`state[1] & 0x04`, `state + 0x4D4`).
    CountdownTimer {
        frames: Option<i32>,
    },
    /// Accessor 176 (`0x0800301A` -> `FUN_0802FCA0`): constructs the default 0x4C-byte object and
    /// appends it to the object list (`0x0801191A`).
    SpawnDefaultObject,
    /// Accessors 191/192 (`0x0800339C`/`0x080033AA`, bit `0x10`) and 196/197
    /// (`0x0800340E`/`0x0800341C`, bit `0x20`): sets or clears a bit in `state[1]`.
    GameStateFlag {
        mask: u8,
        set: bool,
    },
    /// Accessor 244 (`0x08003B94` -> `FUN_0803A84A`): constructs a 4-operand effect object at
    /// `(x, y)` with `(a, b)` and appends it to the manager list.
    SpawnEffect4 {
        x: i32,
        y: i32,
        a: i32,
        b: i32,
    },
}

/// Host for the runner: the state accessors (`script_vm::ScriptHost`) plus the command effects.
pub trait ScriptHost: script_vm::ScriptHost {
    fn emit(&mut self, event: ScriptEvent);

    /// Called when a flag test names `flag` (accessor 27, and the mask read of 186). The planner
    /// uses it to find the flags a package branches on (`story_plan::package_branches`).
    fn note_flag_test(&mut self, _flag: i32) {}

    /// Appends technique `technique` to character record `record` (accessor 164, `0x08002AB6` ->
    /// `FUN_08013A90`). Returns whether the record was found and updated; the default has no
    /// records, so it returns None (sends the command to `unknown`).
    fn add_technique(&mut self, _record: i32, _technique: i32) -> Option<bool> {
        None
    }

    /// Removes technique `technique` from character record `record` (accessor 165). Returns whether
    /// a record was found; the default has no records, so it returns None (sends the command to
    /// `unknown`).
    fn remove_technique(&mut self, _record: i32, _technique: i32) -> Option<bool> {
        None
    }

    /// Replaces the first technique entry equal to `old_technique` with `new_technique` in
    /// character record `record` (accessor 166, `0x08002B12` -> `FUN_08013B12`). Returns whether
    /// an entry was replaced; the default has no records, so it returns None (sends the command to
    /// `unknown`).
    fn replace_technique(
        &mut self,
        _record: i32,
        _old_technique: i32,
        _new_technique: i32,
    ) -> Option<bool> {
        None
    }

    /// Called for commands the runner does not implement. `args` are the documented pops, bottom to
    /// top. The returned values are pushed; the count must be within the documented range, which
    /// is at most `pushes` (the documented maximum).
    fn unknown(&mut self, accessor: u8, args: &[i32], pushes: usize) -> Vec<i32>;

    /// Makes `slot` the active character (command 149). Returns false if the host rejects it.
    fn set_active_character(&mut self, slot: i32) -> bool;

    /// The record flag byte (record `+0x4F8`) of a character record, if the host keeps one.
    fn character_flags(&mut self, record: i32) -> Option<&mut u8>;

    /// The game state's story flags, if the host keeps them there. Accessors 27, 29 and 30 and the
    /// mask commands 186 and 187 use this store when it is present; otherwise they use the
    /// host's script flags (`script_vm::GameScriptHost`).
    fn game_flags(&mut self) -> Option<&mut FlagSet> {
        None
    }

    /// Whether the active character holds item `item` in its equip slot (accessor 213). `None`
    /// sends the command to `unknown`. The default has no item table, so it returns None.
    fn item_equipped(&mut self, _item: i32) -> Option<bool> {
        None
    }

    /// The whole-pixel position of the actor `slot` (accessors 161 and 162 read x and y). None when
    /// the host has no such actor, which sends the command to `unknown`.
    fn actor_position(&mut self, _slot: i32) -> Option<(i32, i32)> {
        None
    }

    /// The facing byte (`*(u8*)(actor + 0x10)`) of the actor `slot` (accessor 163, `0x08002DBC`).
    fn actor_facing(&mut self, _slot: i32) -> Option<u8> {
        None
    }

    /// The number of objects accessor 55 counts for `value` (`object_registry::count_matching`).
    /// None when the host has no object census, which sends the command to `unknown`.
    fn count_objects(&mut self, _value: i32) -> Option<i32> {
        None
    }

    /// The nearest free rect of `size` for actor `slot` on the field's collision (accessors 203 and
    /// 204; `collision_bitmap::find_rect_near_actor`). `[x0, y0, x1, y1]`. None when the host has no
    /// such actor or collision, which sends the command to `unknown`.
    fn free_rect_near_actor(&mut self, _slot: i32, _size: [i32; 2]) -> Option<[i32; 4]> {
        None
    }

    /// The copies of `item` in the owned-item list, worn or in the pack (accessor 146). None sends
    /// the command to `unknown`. The default has no list, so it returns None.
    fn owned_copies(&mut self, _item: i32) -> Option<i32> {
        None
    }

    /// Adds a copy of `item` to the owned-item list (accessor 147). Returns whether the list took
    /// it; a full list refuses. None sends the command to `unknown`. The original also spawns a
    /// pickup object here; that effect is the host's and is not modelled.
    fn give_item(&mut self, _item: i32) -> Option<bool> {
        None
    }

    /// Removes one copy of `item` from the owned-item list (accessor 148). Returns whether a copy
    /// was removed. None sends the command to `unknown`.
    fn take_item(&mut self, _item: i32) -> Option<bool> {
        None
    }

    /// The press-edge word of the input object (`0x03003304`): bit n is set on the frame button n was
    /// pressed (`GameButton` numbers). Accessor 210 pushes bit 0 (A). None sends the command to
    /// `unknown`. The default has no input, so it returns None.
    fn press_edges(&mut self) -> Option<u16> {
        None
    }

    /// Polled every frame while the script waits for `Wait::Armed`. The default resumes next frame.
    fn armed_wait_done(&mut self) -> bool {
        true
    }

    /// Polled every frame while the script waits for `Wait::Modal`. The default resumes next frame.
    fn modal_wait_done(&mut self) -> bool {
        true
    }

    /// Appends an entry to the shop's list (accessor 205, `0x080035F4`). None sends the command to
    /// `unknown`. The default has no shop, so it returns None.
    fn shop_add_entry(&mut self, _entry: ShopEntry) -> Option<()> {
        None
    }

    /// Opens the shop's list screen (accessor 206, `0x08003626`). The script waits until the screen
    /// closes (`Wait::Modal`, `modal_wait_done`). None sends the command to `unknown`.
    fn shop_open(&mut self) -> Option<()> {
        None
    }

    /// The result of the save scene opened by accessor 140, once it has closed. `None` keeps the
    /// script waiting. The runner pushes `result - 1`. The default never reports, so a host that
    /// does not open the save scene leaves the script suspended.
    fn save_menu_result(&mut self) -> Option<i32> {
        None
    }

    /// The count of supply `item` (accessor 127 reads the state byte at `+2 + item`). None sends the
    /// command to `unknown`. The default has no state, so it returns None.
    fn supply_count(&mut self, _item: i32) -> Option<i32> {
        None
    }

    /// Adds one to the count of supply `item` (accessor 128 increments the same byte, saturating at 255),
    /// and returns the new count. None sends the command to `unknown`.
    fn add_supply(&mut self, _item: i32) -> Option<i32> {
        None
    }

    /// Subtracts one from the count of supply `item` with wraparound (accessor 130). None sends the command
    /// to `unknown`.
    fn decrement_supply(&mut self, _item: i32) -> Option<i32> {
        None
    }

    /// The word at IWRAM `address` (accessor 246 reads `IWRAM_WORD_246`). None sends the command to
    /// `unknown`.
    fn iwram_word(&mut self, _address: u32) -> Option<i32> {
        None
    }

    /// Whether the active character's table entry has bit 0 or bit 1 set in its flags byte
    /// (accessor 155: the entry is `0x086B82EC + character * 0x18`, the character is the `+0x14`
    /// byte of the leader's record). None sends the command to `unknown`.
    fn active_character_flags(&mut self) -> Option<bool> {
        None
    }

    /// The actor profile key of the character in record `record` (accessor 156: the halfword at
    /// `+0x0E` of that character's table entry). None sends the command to `unknown`.
    fn character_key(&mut self, _record: i32) -> Option<u16> {
        None
    }

    /// Sets the character index (`+0x14`) of record `record` to the character table entry whose
    /// profile key (`+0x0E`) equals `key` (accessor 157, `0x08002CA2` -> `FUN_08013DD6`). None
    /// sends the command to `unknown`.
    fn set_character_key(&mut self, _record: i32, _key: i32) -> Option<()> {
        None
    }

    /// Opens the modal menu accessor 167 runs with `value` (`0x08027DB0`). None sends the command to
    /// `unknown`. When it opens, the script waits (`Wait::Menu`) until `menu_result` reports the
    /// selection.
    fn open_menu(&mut self, _value: i32) -> Option<()> {
        None
    }

    /// The selection of the menu `open_menu` opened, once the player has answered. None keeps the
    /// script waiting.
    fn menu_result(&mut self) -> Option<i32> {
        None
    }

    /// The level of the current character record (accessor 200, `0x080006FE`). None sends the
    /// command to `unknown`.
    fn current_level(&mut self) -> Option<i32> {
        None
    }

    /// The byte accessor 234 reads for technique `technique` of record `record`
    /// (`0x0800393C`, `FUN_08013BCC`). None sends the command to `unknown`.
    fn technique_level(&mut self, _record: i32, _technique: i32) -> Option<i32> {
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommandFault {
    StackUnderflow {
        accessor: u8,
        pops: usize,
        depth: usize,
    },
    PushCount {
        accessor: u8,
        minimum: usize,
        maximum: usize,
        actual: usize,
    },
    Rejected {
        accessor: u8,
        args: Vec<i32>,
    },
    NoCharacterRecord {
        accessor: u8,
        record: i32,
    },
    Flag {
        accessor: u8,
        flag: i32,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunnerError {
    Vm(VmError),
    Command(CommandFault),
}

/// Documented stack effect of accessors 31-247, indexed by `accessor - 31`:
/// `(pops, minimum pushes, maximum pushes)`. Generated from `docs/re/script-commands.md`. Only
/// accessor 140 (`0x8C`) pushes conditionally (0 or 1).
const COMMAND_STACK: [(usize, usize, usize); 217] = [
    (1, 0, 0), // 0x1f cmd_play_sfx
    (2, 0, 0), // 0x20 cmd_play_sfx_vol
    (1, 0, 0), // 0x21 cmd_play_sfx_entry
    (0, 0, 0), // 0x22 cmd_sound_call_noargs
    (1, 0, 0), // 0x23 cmd_play_song
    (0, 0, 0), // 0x24 cmd_clear_sound_flag
    (1, 0, 0), // 0x25 cmd_obj_call_1
    (1, 0, 0), // 0x26 cmd_obj_call_1b
    (2, 0, 0), // 0x27 cmd_obj_call_2
    (2, 0, 0), // 0x28 cmd_obj_call_2b
    (3, 0, 0), // 0x29 cmd_table_method_call
    (2, 0, 0), // 0x2a cmd_obj_call_2c
    (4, 0, 0), // 0x2b cmd_set_rect_show
    (4, 0, 0), // 0x2c cmd_set_rect_hide
    (4, 0, 0), // 0x2d cmd_set_rect_show_one
    (4, 0, 0), // 0x2e cmd_set_rect_hide_one
    (0, 0, 0), // 0x2f cmd_mgr_call_noargs
    (0, 0, 0), // 0x30 cmd_start_pending_message
    (2, 0, 0), // 0x31 cmd_open_panel_var
    (3, 0, 0), // 0x32 cmd_open_panel_3
    (1, 0, 0), // 0x33 cmd_spawn_actor_slot
    (0, 0, 0), // 0x34 cmd_mgr_call_noargs_b
    (3, 0, 0), // 0x35 cmd_spawn_actor_at
    (1, 0, 0), // 0x36 cmd_obj_call_1c
    (1, 1, 1), // 0x37 cmd_resolve_handle
    (0, 0, 0), // 0x38 cmd_arm_wait
    (1, 0, 0), // 0x39 cmd_queue_value
    (0, 0, 0), // 0x3a cmd_run_queue
    (3, 0, 0), // 0x3b cmd_spawn_pair_slot
    (2, 0, 0), // 0x3c cmd_spawn_actor_byte
    (2, 0, 0), // 0x3d cmd_spawn_actor_byte_b
    (3, 0, 0), // 0x3e cmd_spawn_pair_slot_b
    (1, 0, 0), // 0x3f cmd_spawn_fixed_slot
    (3, 0, 0), // 0x40 cmd_spawn_pair_slot_c
    (3, 0, 0), // 0x41 cmd_spawn_triple_slot
    (4, 0, 0), // 0x42 cmd_spawn_quad_slot
    (1, 0, 0), // 0x43 cmd_spawn_fixed_slot_b
    (4, 0, 0), // 0x44 cmd_make_sprite_pair
    (4, 0, 0), // 0x45 cmd_make_0x40_obj
    (3, 0, 0), // 0x46 cmd_spawn_pair_slot_d
    (2, 0, 0), // 0x47 cmd_link_two_actors
    (3, 0, 0), // 0x48 cmd_spawn_pair_slot_e
    (4, 0, 0), // 0x49 cmd_spawn_quad_slot_b
    (2, 0, 0), // 0x4a cmd_spawn_value_slot
    (2, 0, 0), // 0x4b cmd_spawn_value_slot_b
    (5, 0, 0), // 0x4c cmd_make_0x24_obj
    (1, 0, 0), // 0x4d cmd_spawn_fixed_slot_c
    (2, 0, 0), // 0x4e cmd_spawn_value_slot_c
    (2, 0, 0), // 0x4f cmd_spawn_value_slot_d
    (4, 0, 0), // 0x50 cmd_make_sprite_pair_b
    (3, 0, 0), // 0x51 cmd_spawn_byte_word_slot
    (5, 0, 0), // 0x52 cmd_pack_bytes_call
    (2, 0, 0), // 0x53 cmd_spawn_byte_slot
    (2, 0, 0), // 0x54 cmd_spawn_word_slot
    (5, 0, 0), // 0x55 cmd_actor_queue_5
    (2, 0, 0), // 0x56 cmd_actor_queue_byte
    (3, 0, 0), // 0x57 cmd_actor_queue_3
    (2, 0, 0), // 0x58 cmd_actor_queue_word
    (7, 0, 0), // 0x59 cmd_actor_queue_7
    (2, 0, 0), // 0x5a cmd_actor_queue_flag
    (2, 0, 0), // 0x5b cmd_actor_queue_value
    (3, 0, 0), // 0x5c cmd_actor_queue_pair
    (3, 0, 0), // 0x5d cmd_actor_queue_pair_b
    (3, 0, 0), // 0x5e cmd_actor_queue_pair_c
    (4, 0, 0), // 0x5f cmd_actor_pair_op
    (3, 0, 0), // 0x60 cmd_actor_move_100
    (4, 0, 0), // 0x61 cmd_actor_move_t
    (2, 0, 0), // 0x62 cmd_obj_set_flag
    (1, 0, 0), // 0x63 cmd_obj_queue_empty
    (1, 0, 0), // 0x64 cmd_obj_queue_one
    (3, 0, 0), // 0x65 cmd_obj_queue_pair
    (4, 0, 0), // 0x66 cmd_obj_queue_triple
    (3, 0, 0), // 0x67 cmd_obj_queue_pair_b
    (2, 0, 0), // 0x68 cmd_obj_set_value
    (3, 0, 0), // 0x69 cmd_obj_queue_pair_c
    (2, 0, 0), // 0x6a cmd_root_actor_value
    (3, 0, 0), // 0x6b cmd_spawn_obj_xy
    (1, 0, 0), // 0x6c cmd_root_value_a
    (1, 0, 0), // 0x6d cmd_root_value_b
    (1, 0, 0), // 0x6e cmd_root_value_c
    (2, 0, 0), // 0x6f cmd_root_pair_a
    (3, 0, 0), // 0x70 cmd_root_triple
    (0, 0, 0), // 0x71 cmd_set_area_flag
    (5, 0, 0), // 0x72 cmd_warp_fade
    (5, 0, 0), // 0x73 cmd_warp_nofade
    (5, 0, 0), // 0x74 cmd_warp_snapshot_b
    (0, 0, 0), // 0x75 cmd_fade_unload
    (5, 0, 0), // 0x76 cmd_spawn_fade
    (5, 0, 0), // 0x77 cmd_spawn_nofade
    (1, 0, 0), // 0x78 cmd_fade_screen
    (1, 0, 0), // 0x79 cmd_timed_wait_a
    (1, 0, 0), // 0x7a cmd_modal_panel
    (1, 0, 0), // 0x7b cmd_modal_wait_b
    (1, 0, 0), // 0x7c cmd_modal_wait_c
    (1, 0, 0), // 0x7d cmd_modal_wait_d
    (1, 0, 0), // 0x7e cmd_modal_count
    (1, 1, 1), // 0x7f cmd_read_entity_byte
    (1, 0, 0), // 0x80 cmd_entity_inc_event
    (2, 0, 0), // 0x81 cmd_entity_add_byte
    (1, 0, 0), // 0x82 cmd_entity_dec_byte
    (2, 0, 0), // 0x83 cmd_entity_sub_byte
    (1, 0, 0), // 0x84 cmd_unknown_132
    (1, 0, 0), // 0x85 cmd_spawn_slot_v
    (1, 0, 0), // 0x86 cmd_spawn_slot_neg
    (3, 0, 0), // 0x87 cmd_unknown_135
    (1, 0, 0), // 0x88 cmd_timed_wait
    (0, 0, 0), // 0x89 cmd_scene_empty
    (1, 0, 0), // 0x8a cmd_global_set_value
    (0, 0, 0), // 0x8b cmd_flag_then_call
    (1, 0, 1), // 0x8c cmd_open_scene_flag
    (0, 0, 0), // 0x8d cmd_open_char_select
    (0, 0, 0), // 0x8e cmd_reset_scene
    (1, 0, 0), // 0x8f cmd_spawn_slot_obj
    (3, 0, 0), // 0x90 cmd_spawn_slot_obj_range
    (0, 0, 0), // 0x91 cmd_broadcast_msg_13
    (1, 1, 1), // 0x92 cmd_roster_contains
    (1, 0, 0), // 0x93 cmd_roster_add
    (1, 0, 0), // 0x94 cmd_roster_remove
    (1, 0, 0), // 0x95 cmd_set_active_char
    (1, 1, 1), // 0x96 cmd_char_flag0_get
    (1, 0, 0), // 0x97 cmd_char_flag0_set
    (1, 0, 0), // 0x98 cmd_char_flag0_clear
    (1, 0, 0), // 0x99 cmd_char_flag1_set
    (1, 0, 0), // 0x9a cmd_char_flag1_clear
    (0, 1, 1), // 0x9b cmd_active_char_flags_test
    (1, 1, 1), // 0x9c cmd_char_key_get
    (2, 0, 0), // 0x9d cmd_char_key_set
    (2, 0, 0), // 0x9e cmd_spawn_obj_pair_a
    (2, 0, 0), // 0x9f cmd_spawn_obj_pair_b
    (4, 0, 0), // 0xa0 cmd_spawn_obj_quad
    (1, 1, 1), // 0xa1 cmd_actor_get_x
    (1, 1, 1), // 0xa2 cmd_actor_get_y
    (1, 1, 1), // 0xa3 cmd_actor_get_byte10
    (2, 0, 0), // 0xa4 cmd_char_list_add
    (2, 0, 0), // 0xa5 cmd_char_list_remove
    (3, 0, 0), // 0xa6 cmd_char_list_replace
    (1, 0, 1), // 0xa7 cmd_run_choice_menu
    (5, 0, 0), // 0xa8 cmd_char_fuse
    (3, 0, 0), // 0xa9 cmd_actor_move_pair
    (1, 0, 0), // 0xaa cmd_actor_move_value
    (0, 0, 0), // 0xab cmd_header_check
    (2, 0, 0), // 0xac cmd_broadcast_msg_1b
    (0, 0, 0), // 0xad cmd_call_8008afe
    (1, 0, 0), // 0xae cmd_set_timer_seconds
    (0, 0, 0), // 0xaf cmd_clear_timer_flag
    (0, 0, 0), // 0xb0 cmd_spawn_obj_default
    (0, 0, 0), // 0xb1 cmd_broadcast_msg_1c
    (3, 0, 0), // 0xb2 cmd_spawn_obj_kind_at
    (2, 1, 1), // 0xb3 cmd_mul_sin
    (2, 1, 1), // 0xb4 cmd_mul_cos
    (1, 0, 0), // 0xb5 cmd_run_script_pkg
    (2, 0, 0), // 0xb6 cmd_run_script_pkg_arg1
    (3, 0, 0), // 0xb7 cmd_run_script_pkg_arg2
    (4, 0, 0), // 0xb8 cmd_run_script_pkg_arg3
    (5, 0, 0), // 0xb9 cmd_run_script_pkg_arg3b
    (2, 1, 1), // 0xba cmd_flags_mask_get
    (3, 0, 0), // 0xbb cmd_flags_mask_set
    (0, 0, 0), // 0xbc cmd_spawn_obj_type1
    (0, 0, 0), // 0xbd cmd_broadcast_msg_1c
    (0, 0, 0), // 0xbe cmd_counter_clear
    (0, 0, 0), // 0xbf cmd_flag10_set
    (0, 0, 0), // 0xc0 cmd_flag10_clear
    (0, 1, 1), // 0xc1 cmd_counter_get
    (1, 0, 0), // 0xc2 cmd_add_exp_active
    (0, 1, 1), // 0xc3 cmd_get_exp
    (0, 0, 0), // 0xc4 cmd_set_flag_20
    (0, 0, 0), // 0xc5 cmd_clear_flag_20
    (0, 0, 0), // 0xc6 cmd_run_fixed_wait_scene
    (1, 1, 1), // 0xc7 cmd_run_scene_arg
    (0, 1, 1), // 0xc8 cmd_get_level
    (0, 0, 0), // 0xc9 cmd_broadcast_msg_1f
    (0, 0, 0), // 0xca cmd_refresh_party_stats
    (3, 1, 1), // 0xcb cmd_get_object_rect_query
    (3, 1, 1), // 0xcc cmd_get_object_rect_word
    (4, 0, 0), // 0xcd cmd_call_08031808
    (0, 0, 0), // 0xce cmd_screen_setup_seq
    (1, 0, 0), // 0xcf cmd_screen_setup_seq_arg
    (1, 0, 0), // 0xd0 cmd_set_active_slot
    (0, 0, 0), // 0xd1 cmd_unknown_209
    (0, 1, 1), // 0xd2 cmd_get_ctx_flag_bit0
    (1, 1, 1), // 0xd3 cmd_get_record_table_u32
    (0, 0, 0), // 0xd4 cmd_tailcall_0803FA38
    (1, 1, 1), // 0xd5 cmd_has_item_check
    (1, 0, 0), // 0xd6 cmd_run_script_id
    (2, 0, 0), // 0xd7 cmd_set_global_run_script
    (3, 0, 0), // 0xd8 cmd_set_global2_run_script
    (1, 0, 0), // 0xd9 cmd_call_0803643c
    (2, 0, 0), // 0xda cmd_broadcast_msg_23
    (1, 0, 0), // 0xdb cmd_set_bool_word_c
    (2, 0, 0), // 0xdc cmd_set_obj_timer_pos
    (0, 1, 1), // 0xdd cmd_get_party_exp_sum
    (1, 1, 1), // 0xde cmd_get_table_u32
    (1, 0, 0), // 0xdf cmd_add_scaled_u16_10
    (1, 0, 0), // 0xe0 cmd_add_scaled_u16_8
    (1, 0, 0), // 0xe1 cmd_add_v_to_two_words
    (1, 0, 0), // 0xe2 cmd_add_v_word_18
    (1, 0, 0), // 0xe3 cmd_add_v_word_24
    (1, 0, 0), // 0xe4 cmd_add_v_word_14
    (0, 0, 0), // 0xe5 cmd_halve_u16_ctx_c
    (0, 0, 0), // 0xe6 cmd_halve_u8_ctx_1
    (0, 0, 0), // 0xe7 cmd_halve_u8_ctx_2
    (0, 0, 0), // 0xe8 cmd_decay_u16_e
    (3, 0, 0), // 0xe9 cmd_set_record_pair
    (2, 1, 1), // 0xea cmd_get_record_pair_byte
    (0, 0, 0), // 0xeb cmd_set_flag_40
    (3, 1, 1), // 0xec cmd_path_query_pair
    (1, 1, 1), // 0xed cmd_get_char_u16_2c
    (2, 0, 0), // 0xee cmd_add_char_u16_2c
    (0, 0, 0), // 0xef cmd_msg27_wait_scene
    (2, 0, 0), // 0xf0 cmd_set_obj_field_1a8
    (2, 0, 0), // 0xf1 cmd_call_08004544
    (5, 0, 0), // 0xf2 cmd_timed_fx_or_record_add
    (2, 0, 0), // 0xf3 cmd_set_char_level
    (4, 0, 0), // 0xf4 cmd_spawn_obj_4args
    (1, 0, 0), // 0xf5 cmd_add_u8_counter
    (0, 1, 1), // 0xf6 cmd_get_global_word
    (1, 0, 0), // 0xf7 cmd_set_timer_seconds
];

fn command_stack(accessor: u8) -> Option<(usize, usize, usize)> {
    let index = usize::from(accessor.checked_sub(COMMAND_BASE)?);
    COMMAND_STACK.get(index).copied()
}

fn frames(value: i32) -> u32 {
    value.max(0) as u32
}

/// Adapts a `ScriptHost` to the opcode interpreter: state accessors pass through, command accessors
/// run here, and a wait command records the wait for `ScriptRunner` to act on after the step.
struct Dispatch<'a, H: ScriptHost + ?Sized> {
    host: &'a mut H,
    wait: Option<Wait>,
    fault: Option<CommandFault>,
}

impl<H: ScriptHost + ?Sized> Dispatch<'_, H> {
    fn command(&mut self, accessor: u8, stack: &mut Vec<i32>) -> bool {
        let Some((pops, minimum, maximum)) = command_stack(accessor) else {
            return false;
        };
        if stack.len() < pops {
            self.fault = Some(CommandFault::StackUnderflow {
                accessor,
                pops,
                depth: stack.len(),
            });
            return false;
        }
        let args = stack.split_off(stack.len() - pops);
        let results = match self.run(accessor, &args, maximum) {
            Ok(results) => results,
            Err(fault) => {
                self.fault = Some(fault);
                return false;
            }
        };
        if results.len() < minimum || results.len() > maximum {
            self.fault = Some(CommandFault::PushCount {
                accessor,
                minimum,
                maximum,
                actual: results.len(),
            });
            return false;
        }
        stack.extend(results);
        true
    }

    fn run(&mut self, accessor: u8, args: &[i32], pushes: usize) -> Result<Vec<i32>, CommandFault> {
        match (accessor, args) {
            (31 | 33, &[id]) => {
                self.sfx(id, SFX_DEFAULT_VOLUME);
                Ok(Vec::new())
            }
            (36, &[]) => Ok(Vec::new()),
            (37, &[layer]) => {
                self.host.emit(ScriptEvent::ShowBgLayer { layer });
                Ok(Vec::new())
            }
            (38, &[layer]) => {
                self.host.emit(ScriptEvent::HideBgLayer { layer });
                Ok(Vec::new())
            }
            (138, &[index]) => {
                self.host.emit(ScriptEvent::ActivateZone { index });
                Ok(Vec::new())
            }
            (139, &[]) => {
                self.host.emit(ScriptEvent::RefreshArea);
                Ok(Vec::new())
            }
            (39, &[layer, value]) => {
                self.host.emit(ScriptEvent::BgControl { layer, value });
                Ok(Vec::new())
            }
            // Accessor 40 (`0x0800097A` -> `FUN_080096EA`): GBA `BLDCNT` target-1/target-2 bits.
            (40, &[layer, mask]) => {
                self.host.emit(ScriptEvent::BgBlendTarget { layer, mask });
                Ok(Vec::new())
            }
            // Accessor 41 (`0x08003096`): vtable slot 3 dispatch on `table[index]` with `&(x, y)`.
            (41, &[index, x, y]) => {
                self.host.emit(ScriptEvent::TableMethodCall { index, x, y });
                Ok(Vec::new())
            }
            // Accessor 42 (`0x08000958` -> `FUN_08009728`): GBA `BLDALPHA` (0..100% -> 0..16).
            (42, &[eva_pct, evb_pct]) => {
                let eva = eva_pct.wrapping_mul(0x290) >> 12;
                let evb = evb_pct.wrapping_mul(0x290) >> 12;
                self.host.emit(ScriptEvent::BgBlendAlpha { eva, evb });
                Ok(Vec::new())
            }
            // Accessor 128 (`0x08000B1C`): adds one to supply `item` (the byte accessor 127 reads). Its
            // queued pickup event (on the actor at `DAT_08000B7C`) is not modelled.
            (128, &[item]) => match self.host.add_supply(item) {
                Some(_) => Ok(Vec::new()),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            // Accessor 130 (`0x08000BB2`): subtracts one from supply `item`, wrapping at zero.
            (130, &[item]) => match self.host.decrement_supply(item) {
                Some(_) => Ok(Vec::new()),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (32, &[id, volume]) => {
                self.sfx(id, volume);
                Ok(Vec::new())
            }
            (35, &[song]) => {
                self.host.emit(ScriptEvent::Song(song));
                Ok(Vec::new())
            }
            (114, &[group, area, selector, x, y]) => {
                self.host.emit(ScriptEvent::Warp(Warp {
                    group,
                    area,
                    selector,
                    x,
                    y,
                    fade: true,
                }));
                // The transition scene holds the script until it ends (`script-commands.md`, 114).
                self.wait = Some(Wait::Modal);
                Ok(Vec::new())
            }
            (115, &[group, area, selector, x, y]) => {
                self.host.emit(ScriptEvent::Warp(Warp {
                    group,
                    area,
                    selector,
                    x,
                    y,
                    fade: false,
                }));
                Ok(Vec::new())
            }
            (119, &[group, area, _unused, x, y]) => {
                self.host
                    .emit(ScriptEvent::Spawn(Spawn { group, area, x, y }));
                Ok(Vec::new())
            }
            (56, &[]) => {
                self.wait = Some(Wait::Armed);
                Ok(Vec::new())
            }
            (50, &[x, y, count]) => {
                self.host.emit(ScriptEvent::CameraPan { x, y, count });
                self.wait = Some(Wait::Modal);
                Ok(Vec::new())
            }
            // Accessor 49 (`0x0800201E`): pops the value (the top operand) and the slot. The camera
            // pans to the actor's centre less (120, 80), over `value` frames, as accessor 50 does: the
            // centre is the actor rect's midpoint (`FUN_0800FDFA`, the footprint is 16 by 8 for every
            // actor, **inferred**). When the host has not pre-populated the actor's position, emit
            // `CameraPanToActor` so the game layer can resolve the slot directly.
            (49, &[slot, count]) => {
                match self.host.actor_position(slot) {
                    Some((x, y)) => {
                        let (centre_x, centre_y) =
                            (x + ACTOR_FOOTPRINT_CENTRE.0, y + ACTOR_FOOTPRINT_CENTRE.1);
                        self.host.emit(ScriptEvent::CameraPan {
                            x: centre_x - CAMERA_CENTRE_OFFSET.0,
                            y: centre_y - CAMERA_CENTRE_OFFSET.1,
                            count,
                        });
                    }
                    None => {
                        self.host
                            .emit(ScriptEvent::CameraPanToActor { slot, count });
                    }
                }
                self.wait = Some(Wait::Modal);
                Ok(Vec::new())
            }
            // Accessor 52 (`0x34`, `cmd_mgr_call_noargs_b`): actor manager state/visibility commit.
            (52, &[]) => {
                self.host.emit(ScriptEvent::ActorState {
                    accessor: 52,
                    slot: None,
                    values: Vec::new(),
                });
                Ok(Vec::new())
            }
            // Accessor 69 (`0x45`, `cmd_make_0x40_obj`): actor facing / pose / state control.
            (69, &[slot, a, b, c]) => {
                self.host.emit(ScriptEvent::ActorState {
                    accessor: 69,
                    slot: Some(slot),
                    values: vec![a, b, c],
                });
                Ok(Vec::new())
            }
            // Accessor 144 (`0x90`, `cmd_spawn_slot_obj_range`): scripted arena/event trigger.
            (144, &[slot, min, max]) => {
                self.host
                    .emit(ScriptEvent::ArenaTrigger { slot, min, max });
                Ok(Vec::new())
            }
            // Accessor 117 (`FUN_080022b4`, `cmd_fade_unload`): 16-frame fade out to black, unload
            // current area (`FUN_080091b8`), and push a 16-frame fade-in scene. Unblocks Saga 9.
            (117, &[]) => {
                self.host.emit(ScriptEvent::FadeOut { frames: 16 });
                self.host.emit(ScriptEvent::RefreshArea);
                self.host.emit(ScriptEvent::FadeIn { frames: 16 });
                Ok(Vec::new())
            }
            (120, &[frames_value]) => {
                self.host.emit(ScriptEvent::FadeOut {
                    frames: frames_value,
                });
                self.wait = Some(Wait::Frames(frames(frames_value)));
                Ok(Vec::new())
            }
            (121, &[frames_value]) => {
                self.host.emit(ScriptEvent::FadeIn {
                    frames: frames_value,
                });
                self.wait = Some(Wait::Frames(frames(frames_value)));
                Ok(Vec::new())
            }
            (122 | 123 | 136, &[frames_value]) => {
                self.wait = Some(Wait::Frames(frames(frames_value)));
                Ok(Vec::new())
            }
            // Accessor 126 (`0x080024BE`, `cmd_modal_count`): pushes a 12-byte white-flash scene
            // (vtable `0x0804A9D8`) with `half = max(v, 2)` at `+8`. Each frame (`0x08017888`)
            // increments `+4`, blends all palettes toward white (`0x080070DA`) up to `half` and
            // back down to 0, and finishes when `+4 >= half * 2` (`2 * max(v, 2)` frames).
            (126, &[frames_value]) => {
                let half = frames(frames_value.max(2));
                self.wait = Some(Wait::Frames(half.saturating_mul(2)));
                Ok(Vec::new())
            }
            (164, &[record, technique]) => match self.host.add_technique(record, technique) {
                Some(_) => Ok(Vec::new()),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (165, &[record, technique]) => match self.host.remove_technique(record, technique) {
                Some(_) => Ok(Vec::new()),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (166, &[record, old_technique, new_technique]) => {
                match self
                    .host
                    .replace_technique(record, old_technique, new_technique)
                {
                    Some(_) => Ok(Vec::new()),
                    None => Ok(self.host.unknown(accessor, args, pushes)),
                }
            }
            (200, &[]) => match self.host.current_level() {
                Some(level) => Ok(vec![level]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (234, &[record, technique]) => match self.host.technique_level(record, technique) {
                Some(level) => Ok(vec![level]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (149, &[slot]) => {
                if self.host.set_active_character(slot) {
                    Ok(Vec::new())
                } else {
                    Err(CommandFault::Rejected {
                        accessor,
                        args: vec![slot],
                    })
                }
            }
            // Accessor 150 (`0x08002B4A`): reads bit 0 of character record `record`'s status byte
            // (`+0x4F8`), the inverse of accessors 151/152.
            (150, &[record]) => {
                let flags = self
                    .host
                    .character_flags(record)
                    .ok_or(CommandFault::NoCharacterRecord { accessor, record })?;
                Ok(vec![i32::from(*flags & 0x01)])
            }
            (151..=154, &[record]) => {
                let (bit, set) = match accessor {
                    151 => (0x01_u8, true),
                    152 => (0x01_u8, false),
                    153 => (0x02_u8, true),
                    _ => (0x02_u8, false),
                };
                let flags = self
                    .host
                    .character_flags(record)
                    .ok_or(CommandFault::NoCharacterRecord { accessor, record })?;
                if set {
                    *flags |= bit;
                } else {
                    *flags &= !bit;
                }
                Ok(Vec::new())
            }
            (140, &[v]) => {
                self.host.emit(ScriptEvent::OpenSaveMenu { v });
                self.wait = Some(Wait::SaveMenu);
                Ok(Vec::new())
            }
            (181, &[package]) => self.start_sequence(accessor, package, &[], &[]),
            (182, &[package, word0]) => self.start_sequence(accessor, package, &[word0], &[4]),
            (183, &[package, word0, word1]) => {
                self.start_sequence(accessor, package, &[word0, word1], &[4, 5])
            }
            (184, &[package, word0, word1, word2]) => {
                self.start_sequence(accessor, package, &[word0, word1, word2], &[4, 5, 6])
            }
            (185, &[package, word0, word1, word2, word3]) => self.start_sequence(
                accessor,
                package,
                &[word0, word1, word2, word3],
                &[4, 5, 6, 7],
            ),
            // Accessor 214 (`0x08003226`): runs package `id` (`script_run(table[id])`) and waits for it.
            (214, &[package]) => self.start_sequence(accessor, package, &[], &[]),
            // Accessor 215 (`0x0800324A`): stores the top operand in context word 0 (the first word
            // accessor 4 reads), then runs package `id` (the second operand) and waits for it.
            (215, &[package, value]) => self.start_sequence(accessor, package, &[value], &[4]),
            // Accessor 216 (`0x0800327E`): stores the second operand in context word 0 and the top operand in word
            // 1 (accessors 4 and 5), then runs package `id` (the third operand) and waits for it. The door removals
            // of the Kamehameha family run package 497 this way with the level (`docs/re/story-harness.md`).
            (216, &[package, second, top]) => {
                self.start_sequence(accessor, package, &[second, top], &[4, 5])
            }
            (48, &[]) => {
                self.host.emit(ScriptEvent::StartPendingMessage);
                Ok(Vec::new())
            }
            (54, &[value]) => {
                self.host.emit(ScriptEvent::ObjectMethod { value });
                Ok(Vec::new())
            }
            (58, &[]) => {
                self.host.emit(ScriptEvent::QueueRun);
                self.wait = Some(Wait::Modal);
                Ok(Vec::new())
            }
            (60 | 83, &[slot, byte]) => Ok(self.actor_command(accessor, slot, vec![byte])),
            (74 | 90, &[slot, value]) => Ok(self.actor_command(accessor, slot, vec![value])),
            (93, &[slot, a, b]) => Ok(self.actor_command(accessor, slot, vec![a, b])),
            (96, &[slot, x, y]) => Ok(self.actor_command(accessor, slot, vec![x, y])),
            (68, &[slot, x, y, value]) => Ok(self.actor_command(accessor, slot, vec![x, y, value])),
            (71, &[slot, actor]) => Ok(self.actor_command(accessor, slot, vec![actor])),
            (77, &[slot]) => Ok(self.actor_command(accessor, slot, Vec::new())),
            // Pops the four key bytes (top first, so the args are `[slot, d, c, b, a]`), takes the
            // nearest table entry's value (`key_table`), and queues it on the slot.
            (82, &[slot, d, c, b, a]) => match [d, c, b, a].map(u8::try_from) {
                [Ok(d), Ok(c), Ok(b), Ok(a)] => {
                    let value = crate::key_table::nearest_value([d, c, b, a]);
                    Ok(self.actor_command(accessor, slot, vec![value as i32]))
                }
                _ => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (76, &[slot, r, g, b, frames_value]) => Ok(self.actor_command(
                accessor,
                slot,
                vec![r, g, b, frames_value.max(2)],
            )),
            (85, &[slot, a, b, c, d]) => Ok(self.actor_command(accessor, slot, vec![a, b, c, d])),
            (86, &[slot, byte]) => Ok(self.actor_command(accessor, slot, vec![byte])),
            (118, &[group, area, _unused, x, y]) => {
                self.host
                    .emit(ScriptEvent::SpawnFade(Spawn { group, area, x, y }));
                Ok(Vec::new())
            }
            (87, &[slot, a, b]) => Ok(self.actor_command(accessor, slot, vec![a, b])),
            (89, &[slot, a, b, c, d, e, f]) => {
                Ok(self.actor_command(accessor, slot, vec![a, b, c, d, e, f]))
            }
            (91, &[slot, value]) => Ok(self.actor_command(accessor, slot, vec![value])),
            (92, &[slot, a, b]) => Ok(self.actor_command(accessor, slot, vec![a, b])),
            (95, &[slot, x, target, y]) => {
                Ok(self.actor_command(accessor, slot, vec![x, target, y]))
            }
            (97, &[slot, x, y, t]) => Ok(self.actor_command(accessor, slot, vec![x, y, t])),
            (98, &[object, flag]) => {
                Ok(self.object_command(accessor, object, vec![i32::from(flag != 0)]))
            }
            (99 | 100, &[object]) => Ok(self.object_command(accessor, object, Vec::new())),
            (101 | 103 | 105, &[object, a, b]) => {
                Ok(self.object_command(accessor, object, vec![a, b]))
            }
            (102, &[object, a, b, c]) => Ok(self.object_command(accessor, object, vec![a, b, c])),
            (104, &[object, value]) => Ok(self.object_command(accessor, object, vec![value])),
            (61, &[slot, byte]) => Ok(self.slot_object(accessor, slot, vec![byte])),
            (59 | 62 | 64 | 65 | 70 | 72, &[slot, a, b]) => {
                Ok(self.slot_object(accessor, slot, vec![a, b]))
            }
            (63 | 67, &[slot]) => Ok(self.slot_object(accessor, slot, Vec::new())),
            (66 | 73, &[slot, a, b, c]) => Ok(self.slot_object(accessor, slot, vec![a, b, c])),
            (75 | 78 | 79, &[slot, value]) => Ok(self.slot_object(accessor, slot, vec![value])),
            (80, &[slot, x, y, value]) => Ok(self.actor_command(accessor, slot, vec![x, y, value])),
            (81, &[slot, byte, word]) => Ok(self.slot_object(accessor, slot, vec![byte, word])),
            (53, &[kind, x, y]) => {
                self.host.emit(ScriptEvent::SpawnAt { kind, x, y });
                Ok(Vec::new())
            }
            (51, &[slot]) => {
                self.host.emit(ScriptEvent::SpawnActor { slot });
                Ok(Vec::new())
            }
            (45 | 46, &[a, b, c, d]) => {
                self.host.emit(ScriptEvent::AuxLayerRect {
                    shown: accessor == 45,
                    values: vec![a, b, c, d],
                });
                Ok(Vec::new())
            }
            (43 | 44, &[a, b, c, d]) => {
                self.host.emit(ScriptEvent::LayerRect {
                    shown: accessor == 43,
                    values: vec![a, b, c, d],
                });
                Ok(Vec::new())
            }
            (143, &[slot]) => {
                self.host.emit(ScriptEvent::OpponentBar { slot });
                Ok(Vec::new())
            }
            (145, &[]) => {
                self.host.emit(ScriptEvent::Broadcast { message: 0x13 });
                Ok(Vec::new())
            }
            (57, &[value]) => {
                self.host.emit(ScriptEvent::QueueValue { value });
                Ok(Vec::new())
            }
            (113, &[]) => {
                self.host.emit(ScriptEvent::SetAreaFlag);
                Ok(Vec::new())
            }
            (47, &[]) => {
                self.host.emit(ScriptEvent::InsertObject);
                Ok(Vec::new())
            }
            (107, &[x, y, kind]) => {
                self.host.emit(ScriptEvent::SpawnObject { x, y, kind });
                Ok(Vec::new())
            }
            (178, &[kind, x, y]) => {
                self.host.emit(ScriptEvent::ConstructObject { kind, x, y });
                Ok(Vec::new())
            }
            (205, &[group, item, price, stock]) => {
                let entry = ShopEntry {
                    group,
                    item,
                    price,
                    stock,
                };
                match self.host.shop_add_entry(entry) {
                    Some(()) => Ok(Vec::new()),
                    None => Ok(self.host.unknown(accessor, args, pushes)),
                }
            }
            (206, &[]) => match self.host.shop_open() {
                Some(()) => {
                    self.wait = Some(Wait::Modal);
                    Ok(Vec::new())
                }
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (127, &[item]) => match self.host.supply_count(item) {
                Some(count) => Ok(vec![count]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (246, &[]) => match self.host.iwram_word(IWRAM_WORD_246) {
                Some(word) => Ok(vec![word]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (155, &[]) => match self.host.active_character_flags() {
                Some(set) => Ok(vec![i32::from(set)]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (156, &[record]) => match self.host.character_key(record) {
                Some(key) => Ok(vec![i32::from(key)]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (157, &[record, key]) => match self.host.set_character_key(record, key) {
                Some(()) => Ok(Vec::new()),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (167, &[value]) => match self.host.open_menu(value) {
                Some(()) => {
                    self.wait = Some(Wait::Menu);
                    Ok(Vec::new())
                }
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (210, &[]) => match self.host.press_edges() {
                Some(edges) => Ok(vec![i32::from(edges & 1)]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (161 | 162, &[slot]) => {
                let (x, y) = self.host.actor_position(slot).unwrap_or((0, 0));
                Ok(vec![if accessor == 161 { x } else { y }])
            }
            // Accessor 163 (`0x08002DBC`): reads `*(u8*)(actor + 0x10)` (actor facing byte).
            (163, &[slot]) => {
                let facing = self.host.actor_facing(slot).unwrap_or(0);
                Ok(vec![i32::from(facing)])
            }
            // Accessor 132 (`0x0800253C` -> `FUN_08018346`): spawns template-table object `id`.
            (132, &[id]) => {
                self.host.emit(ScriptEvent::SpawnTemplateObject { id });
                Ok(Vec::new())
            }
            // Accessor 142 (`0x08002862`): resets scene and returns to title/reset scene.
            (142, &[]) => {
                self.host.emit(ScriptEvent::ResetScene);
                Ok(Vec::new())
            }
            // Accessor 168 (`0x08002EE2` -> `FUN_0801375E`): character fusion with timer.
            (168, &[target, mode, second, first, seconds]) => {
                let duration_frames = if seconds == -1 {
                    -1
                } else {
                    seconds.wrapping_mul(60)
                };
                self.host.emit(ScriptEvent::FuseCharacters {
                    target,
                    mode,
                    first,
                    second,
                    duration_frames,
                });
                Ok(Vec::new())
            }
            // Accessor 174 (`0x08002FE4`): sets bit 0x04 of `state[1]` and `state+0x4D4 = seconds * 60`.
            (174, &[seconds]) => {
                self.host.emit(ScriptEvent::CountdownTimer {
                    frames: Some(seconds.wrapping_mul(60)),
                });
                Ok(Vec::new())
            }
            // Accessor 175 (`0x0800300C`): clears bit 0x04 of `state[1]`.
            (175, &[]) => {
                self.host
                    .emit(ScriptEvent::CountdownTimer { frames: None });
                Ok(Vec::new())
            }
            // Accessor 176 (`0x0800301A` -> `FUN_0802FCA0`): constructs default 0x4C object.
            (176, &[]) => {
                self.host.emit(ScriptEvent::SpawnDefaultObject);
                Ok(Vec::new())
            }
            // Accessors 177 and 189 (both `0x0800337C`): broadcast message 0x1C with arg 0.
            (177 | 189, &[]) => {
                self.host.emit(ScriptEvent::Broadcast { message: 0x1C });
                Ok(Vec::new())
            }
            // Accessor 179 (`0x08000750`): `(SIN_TABLE[angle & 0xFF] * scale) >> 16`.
            (179, &[scale, angle]) => Ok(vec![rom_sin_q16(angle).wrapping_mul(scale) >> 16]),
            // Accessor 180 (`0x08000782`): `(SIN_TABLE[(angle + 64) & 0xFF] * scale) >> 16`.
            (180, &[scale, angle]) => Ok(vec![rom_cos_q16(angle).wrapping_mul(scale) >> 16]),
            // Accessors 191/192 (`0x0800339C`/`0x080033AA`): set/clear bit 0x10 of `state[1]`.
            (191 | 192, &[]) => {
                self.host.emit(ScriptEvent::GameStateFlag {
                    mask: 0x10,
                    set: accessor == 191,
                });
                Ok(Vec::new())
            }
            // Accessors 196/197 (`0x0800340E`/`0x0800341C`): set/clear bit 0x20 of `state[1]`.
            (196 | 197, &[]) => {
                self.host.emit(ScriptEvent::GameStateFlag {
                    mask: 0x20,
                    set: accessor == 196,
                });
                Ok(Vec::new())
            }
            // Accessor 239 (`0x08003070`): broadcasts message 0x27 with arg 0 and pushes modal wait scene.
            (239, &[]) => {
                self.host.emit(ScriptEvent::Broadcast { message: 0x27 });
                self.wait = Some(Wait::Modal);
                Ok(Vec::new())
            }
            // Accessor 244 (`0x08003B94` -> `FUN_0803A84A`): 4-arg effect object spawn.
            (244, &[x, y, a, b]) => {
                self.host.emit(ScriptEvent::SpawnEffect4 { x, y, a, b });
                Ok(Vec::new())
            }
            // Pops the value; pushes the number of objects it matches (`cmd_resolve_handle`).
            (55, &[value]) => {
                let count = self.host.count_objects(value).unwrap_or(0);
                Ok(vec![count])
            }
            // Pops the slot, then the rect's width and height (the deeper pops first; the top is
            // the height). Pushes the found rect's x0 (203) or y0 (204, inferred word). Falls back
            // to the actor's own coordinate (or origin) when collision/actor data is unavailable
            // so boss/cutscene spawn loops do not stall.
            (203 | 204, &[slot, width, height]) => {
                let rect = self
                    .host
                    .free_rect_near_actor(slot, [width, height])
                    .unwrap_or_else(|| {
                        let (x, y) = self.host.actor_position(slot).unwrap_or((0, 0));
                        [
                            x,
                            y,
                            x.saturating_add(width.max(0)),
                            y.saturating_add(height.max(0)),
                        ]
                    });
                Ok(vec![if accessor == 203 { rect[0] } else { rect[1] }])
            }
            (213, &[item]) => match self.host.item_equipped(item) {
                Some(equipped) => Ok(vec![i32::from(equipped)]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (146, &[item]) => match self.host.owned_copies(item) {
                Some(copies) => Ok(vec![copies]),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (147, &[item]) => match self.host.give_item(item) {
                Some(_) => Ok(Vec::new()),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (148, &[item]) => match self.host.take_item(item) {
                Some(_) => Ok(Vec::new()),
                None => Ok(self.host.unknown(accessor, args, pushes)),
            },
            (186, &[base, count]) => {
                let mut mask = 0_i32;
                for bit in 0..count.clamp(0, 32) {
                    let flag = base.wrapping_add(bit);
                    let is_set = self.flag_op(accessor, 27, flag)?;
                    if is_set != 0 {
                        mask |= 1_i32 << bit;
                    }
                }
                Ok(vec![mask])
            }
            (187, &[base, count, mask]) => {
                let mut mask = mask.max(0);
                let shift = (count & 0xff) as u32;
                let limit = if shift >= 32 { 0 } else { 1_i32 << shift };
                if limit <= mask {
                    mask = limit.wrapping_sub(1);
                }
                for index in 0..count {
                    let method = if mask & 1 != 0 { 29 } else { 30 };
                    self.flag_op(accessor, method, base.wrapping_add(index))?;
                    mask >>= 1;
                }
                Ok(Vec::new())
            }
            _ => {
                let results = self.host.unknown(accessor, args, pushes);
                Ok(results)
            }
        }
    }

    /// Accessors 181-185 (`0x080030DA`, `0x080030F8`, `0x08003126`, `0x08003164`, `0x080031C8`).
    /// The context words go to the state accessors 4 to 7, which read the sequence context block
    /// `*0x03001030` (confirmed: the disassembly stores word 0 at `+0`, word 1 at `+4`, word 2 at `+8`
    /// and word 3 at `+0xC`; accessors 4-7 read `+0`, `+4`, `+8`, `+0xC`). The context is shared with
    /// the package the script starts, which the host runs (`ScriptEvent::Sequence`).
    fn start_sequence(
        &mut self,
        accessor: u8,
        package: i32,
        words: &[i32],
        indexes: &[u8],
    ) -> Result<Vec<i32>, CommandFault> {
        for (&index, &word) in indexes.iter().zip(words) {
            if !script_vm::ScriptHost::write_accessor(self.host, index, word) {
                return Err(CommandFault::Rejected {
                    accessor,
                    args: vec![package],
                });
            }
        }
        self.host.emit(ScriptEvent::Sequence { id: package });
        self.wait = Some(Wait::Armed);
        Ok(Vec::new())
    }

    fn actor_command(&mut self, accessor: u8, slot: i32, values: Vec<i32>) -> Vec<i32> {
        self.host.emit(ScriptEvent::ActorCommand {
            accessor,
            slot,
            values,
        });
        Vec::new()
    }

    fn object_command(&mut self, accessor: u8, object: i32, values: Vec<i32>) -> Vec<i32> {
        self.host.emit(ScriptEvent::ObjectCommand {
            accessor,
            object,
            values,
        });
        Vec::new()
    }

    fn slot_object(&mut self, accessor: u8, slot: i32, values: Vec<i32>) -> Vec<i32> {
        self.host.emit(ScriptEvent::SlotObject {
            accessor,
            slot,
            values,
        });
        Vec::new()
    }

    fn sfx(&mut self, id: i32, volume: i32) {
        self.host.emit(ScriptEvent::Sfx(Sfx { id, volume }));
    }

    /// Runs a flag accessor (27 test, 29 set, 30 clear) through the state host.
    fn flag_op(&mut self, accessor: u8, method: u8, flag: i32) -> Result<i32, CommandFault> {
        if method == 27 {
            self.host.note_flag_test(flag);
        }
        if let Some(flags) = self.host.game_flags() {
            return flags
                .apply(method, flag)
                .ok_or(CommandFault::Flag { accessor, flag });
        }
        let mut stack = vec![flag];
        if !script_vm::ScriptHost::read_accessor(self.host, method, &mut stack) {
            return Err(CommandFault::Flag { accessor, flag });
        }
        Ok(stack.last().copied().unwrap_or(0))
    }
}

impl<H: ScriptHost + ?Sized> script_vm::ScriptHost for Dispatch<'_, H> {
    fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
        if index < COMMAND_BASE {
            return script_vm::ScriptHost::read_accessor(self.host, index, stack);
        }
        self.command(index, stack)
    }

    fn write_accessor(&mut self, index: u8, value: i32) -> bool {
        script_vm::ScriptHost::write_accessor(self.host, index, value)
    }
}

/// Executes one script block. Call `run_frame` once per frame until it returns `Finished`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptRunner<'a> {
    program: &'a [u8],
    execution: Execution,
    wait: Option<Wait>,
    finished: bool,
    frame_step_limit: usize,
}

/// A runner's state without its program. A host that keeps the program beside the state resumes
/// the runner each frame with `ScriptRunner::resume` and takes the state back with `into_state`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerState {
    execution: Execution,
    wait: Option<Wait>,
    finished: bool,
    frame_step_limit: usize,
}

impl Default for RunnerState {
    fn default() -> Self {
        Self {
            execution: Execution::default(),
            wait: None,
            finished: false,
            frame_step_limit: DEFAULT_FRAME_STEP_LIMIT,
        }
    }
}

impl<'a> ScriptRunner<'a> {
    pub fn new(program: &'a [u8]) -> Self {
        Self::with_frame_step_limit(program, DEFAULT_FRAME_STEP_LIMIT)
    }

    /// Continues a runner from a state taken with `into_state`, over the same program bytes.
    pub fn resume(program: &'a [u8], state: RunnerState) -> Self {
        Self {
            program,
            execution: state.execution,
            wait: state.wait,
            finished: state.finished,
            frame_step_limit: state.frame_step_limit,
        }
    }

    /// The runner's state, without the program. Pair with `resume`.
    pub fn into_state(self) -> RunnerState {
        RunnerState {
            execution: self.execution,
            wait: self.wait,
            finished: self.finished,
            frame_step_limit: self.frame_step_limit,
        }
    }

    pub fn with_frame_step_limit(program: &'a [u8], frame_step_limit: usize) -> Self {
        Self {
            program,
            execution: Execution::default(),
            wait: None,
            finished: false,
            frame_step_limit,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn wait(&self) -> Option<Wait> {
        self.wait
    }

    /// The program counter, value stack and loop counters as they are between opcodes.
    pub fn execution(&self) -> &Execution {
        &self.execution
    }

    /// Runs the script for one frame. Returns `Suspended` when it hits a wait (the rest of the frame
    /// is skipped) and `Finished` after the `end` opcode. A finished runner keeps returning
    /// `Finished`.
    /// Pushes the value a suspended command produced when its wait ended, then clears the wait.
    fn push_wait_result(&mut self, value: i32) -> Result<(), RunnerError> {
        if self.execution.stack.len() >= STACK_LIMIT {
            return Err(RunnerError::Vm(VmError::StackOverflow {
                maximum: STACK_LIMIT,
            }));
        }
        self.execution.stack.push(value);
        self.wait = None;
        Ok(())
    }

    pub fn run_frame<H: ScriptHost + ?Sized>(
        &mut self,
        host: &mut H,
    ) -> Result<RunStatus, RunnerError> {
        if self.finished {
            return Ok(RunStatus::Finished);
        }
        match self.wait {
            Some(Wait::Frames(remaining)) if remaining > 0 => {
                let next = Wait::Frames(remaining - 1);
                self.wait = Some(next);
                return Ok(RunStatus::Suspended(next));
            }
            Some(Wait::Armed) => {
                if !host.armed_wait_done() {
                    return Ok(RunStatus::Suspended(Wait::Armed));
                }
                self.wait = None;
            }
            Some(Wait::Modal) => {
                if !host.modal_wait_done() {
                    return Ok(RunStatus::Suspended(Wait::Modal));
                }
                self.wait = None;
            }
            Some(Wait::SaveMenu) => {
                let Some(result) = host.save_menu_result() else {
                    return Ok(RunStatus::Suspended(Wait::SaveMenu));
                };
                self.push_wait_result(result.wrapping_sub(1))?;
            }
            Some(Wait::Menu) => {
                let Some(selection) = host.menu_result() else {
                    return Ok(RunStatus::Suspended(Wait::Menu));
                };
                self.push_wait_result(selection)?;
            }
            Some(Wait::Frames(_)) => self.wait = None,
            None => {}
        }

        let frame_start = self.execution.instructions;
        loop {
            if self.execution.instructions - frame_start >= self.frame_step_limit {
                return Err(RunnerError::Vm(VmError::StepLimitExceeded {
                    maximum: self.frame_step_limit,
                }));
            }
            let mut dispatch = Dispatch {
                host: &mut *host,
                wait: None,
                fault: None,
            };
            let step = match script_vm::step(
                &mut self.execution,
                self.program,
                &mut dispatch,
                STACK_LIMIT,
            ) {
                Ok(step) => step,
                Err(error) => {
                    return Err(match dispatch.fault.take() {
                        Some(fault) => RunnerError::Command(fault),
                        None => RunnerError::Vm(error),
                    });
                }
            };
            if let Some(wait) = dispatch.wait.take() {
                self.wait = Some(wait);
                return Ok(RunStatus::Suspended(wait));
            }
            if step == Step::End {
                self.finished = true;
                return Ok(RunStatus::Finished);
            }
        }
    }
}

/// A host that records what the script does and answers unknown commands with zeros. It holds a
/// default state: nine character records and 512 flag bits (the real flag RAM size is open).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DefaultHost {
    pub state: GameScriptHost,
    pub events: Vec<ScriptEvent>,
    pub unknown_calls: Vec<UnknownCall>,
    /// How many polls of `armed_wait_done` report "not yet" before it reports done.
    pub armed_polls: u32,
    /// How many polls `modal_wait_done` answers "not done" before it answers done.
    pub modal_polls: u32,
    /// The save scene result that `save_menu_result` returns once (taken on the first poll).
    pub save_result: Option<i32>,
    /// The answer `item_equipped` gives (accessor 213). None sends the command to `unknown`.
    pub item_equipped: Option<bool>,
    /// The supplies accessor 128 added one to, in order.
    pub supply_adds: Vec<i32>,
    /// The supplies accessor 130 subtracted one from, in order.
    pub supply_takes: Vec<i32>,
    /// The actors the host knows, by slot, as whole-pixel positions (accessors 161 and 162).
    pub actor_positions: std::collections::BTreeMap<i32, (i32, i32)>,
    /// The selection `menu_result` gives once after a menu opens (accessor 167). None keeps the
    /// menu open, so the script waits.
    pub menu_answer: Option<i32>,
    /// The rect `free_rect_near_actor` answers with (accessors 203 and 204). None sends them to
    /// `unknown`.
    pub free_rect: Option<[i32; 4]>,
    /// The count accessor 55 answers (`count_objects`). None sends it to `unknown`.
    pub object_count: Option<i32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnknownCall {
    pub accessor: u8,
    pub args: Vec<i32>,
}

impl Default for DefaultHost {
    fn default() -> Self {
        Self {
            state: GameScriptHost {
                script_flags: vec![0; 64],
                character_records: vec![script_vm::CharacterScriptRecord::default(); 9],
                character_modes: vec![0],
                ..GameScriptHost::default()
            },
            events: Vec::new(),
            unknown_calls: Vec::new(),
            armed_polls: 0,
            modal_polls: 0,
            save_result: None,
            item_equipped: None,
            supply_adds: Vec::new(),
            supply_takes: Vec::new(),
            actor_positions: std::collections::BTreeMap::new(),
            menu_answer: None,
            free_rect: None,
            object_count: None,
        }
    }
}

impl script_vm::ScriptHost for DefaultHost {
    fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
        script_vm::ScriptHost::read_accessor(&mut self.state, index, stack)
    }

    fn write_accessor(&mut self, index: u8, value: i32) -> bool {
        script_vm::ScriptHost::write_accessor(&mut self.state, index, value)
    }
}

impl ScriptHost for DefaultHost {
    fn emit(&mut self, event: ScriptEvent) {
        self.events.push(event);
    }

    fn item_equipped(&mut self, _item: i32) -> Option<bool> {
        self.item_equipped
    }

    fn actor_position(&mut self, slot: i32) -> Option<(i32, i32)> {
        self.actor_positions.get(&slot).copied()
    }

    fn free_rect_near_actor(&mut self, _slot: i32, _size: [i32; 2]) -> Option<[i32; 4]> {
        self.free_rect
    }

    fn count_objects(&mut self, _value: i32) -> Option<i32> {
        self.object_count
    }

    fn add_supply(&mut self, item: i32) -> Option<i32> {
        self.supply_adds.push(item);
        Some(1)
    }

    fn decrement_supply(&mut self, item: i32) -> Option<i32> {
        self.supply_takes.push(item);
        Some(0)
    }

    fn unknown(&mut self, accessor: u8, args: &[i32], pushes: usize) -> Vec<i32> {
        self.unknown_calls.push(UnknownCall {
            accessor,
            args: args.to_vec(),
        });
        vec![0; pushes]
    }

    fn set_active_character(&mut self, slot: i32) -> bool {
        match u8::try_from(slot) {
            Ok(slot) => {
                self.state.variables.global_3001068 = slot;
                true
            }
            Err(_) => false,
        }
    }

    fn save_menu_result(&mut self) -> Option<i32> {
        self.save_result.take()
    }

    fn open_menu(&mut self, _value: i32) -> Option<()> {
        Some(())
    }

    fn menu_result(&mut self) -> Option<i32> {
        self.menu_answer.take()
    }

    fn armed_wait_done(&mut self) -> bool {
        if self.armed_polls > 0 {
            self.armed_polls -= 1;
            false
        } else {
            true
        }
    }

    fn modal_wait_done(&mut self) -> bool {
        if self.modal_polls > 0 {
            self.modal_polls -= 1;
            false
        } else {
            true
        }
    }

    fn character_flags(&mut self, record: i32) -> Option<&mut u8> {
        usize::try_from(record)
            .ok()
            .and_then(|index| self.state.character_records.get_mut(index))
            .map(|character| &mut character.flags)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;

    const BLOCK_WARP: &[u8] = include_bytes!("../../../assets/scripts/blocks/001_bytecode.bin");
    const BLOCK_WARP_FADE_SONG: &[u8] =
        include_bytes!("../../../assets/scripts/blocks/004_bytecode.bin");
    const BLOCK_SFX: &[u8] = include_bytes!("../../../assets/scripts/blocks/091_bytecode.bin");
    const BLOCK_ARM_WAIT: &[u8] = include_bytes!("../../../assets/scripts/blocks/214_bytecode.bin");
    const BLOCK_RUN_PACKAGE: &[u8] =
        include_bytes!("../../../assets/scripts/blocks/513_bytecode.bin");

    /// Calls `run_frame` until the script finishes and returns how many calls came after the first.
    fn frames_after_first(runner: &mut ScriptRunner<'_>, host: &mut DefaultHost) -> usize {
        for frame in 1..=100_000 {
            match runner.run_frame(host) {
                Ok(RunStatus::Finished) => return frame,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        panic!("script did not finish");
    }

    #[test]
    fn block_001_fades_out_warps_without_fade_then_fades_in() {
        // Accessor 48, fade out for 16 frames (120), warp (115), fade in for 16 frames (121).
        let mut runner = ScriptRunner::new(BLOCK_WARP);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Frames(16)))
        );
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::StartPendingMessage,
                ScriptEvent::FadeOut { frames: 16 },
            ]
        );
        let total = frames_after_first(&mut runner, &mut host);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::StartPendingMessage,
                ScriptEvent::FadeOut { frames: 16 },
                ScriptEvent::Warp(Warp {
                    group: 0,
                    area: 2,
                    selector: 0,
                    x: 0,
                    y: 0,
                    fade: false,
                }),
                ScriptEvent::FadeIn { frames: 16 },
            ]
        );
        assert_eq!(total, 34);
        assert!(host.unknown_calls.is_empty());
        assert!(runner.is_finished());
    }

    #[test]
    fn block_004_warps_with_fade_and_plays_song() {
        let mut runner = ScriptRunner::new(BLOCK_WARP_FADE_SONG);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::StartPendingMessage,
                ScriptEvent::Warp(Warp {
                    group: 0,
                    area: 2,
                    selector: 0,
                    x: 0,
                    y: 0,
                    fade: true,
                }),
                ScriptEvent::Song(36),
            ]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn block_091_plays_sfx_at_default_volume() {
        let mut runner = ScriptRunner::new(BLOCK_SFX);
        let mut host = DefaultHost::default();
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(
            host.events,
            vec![ScriptEvent::Sfx(Sfx {
                id: 42,
                volume: 0x40,
            })]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn block_214_arm_wait_resumes_after_host_reports_done() {
        let mut runner = ScriptRunner::new(BLOCK_ARM_WAIT);
        let mut host = DefaultHost {
            armed_polls: 3,
            ..DefaultHost::default()
        };
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Armed))
        );
        assert_eq!(host.events, vec![ScriptEvent::StartPendingMessage]);
        // Accessor 58 holds the script for one frame more than the arm wait: its queue scene
        // (`scene_push`) runs at least one frame before the script resumes (inferred).
        assert_eq!(frames_after_first(&mut runner, &mut host), 5);
        assert!(host.unknown_calls.is_empty());
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::StartPendingMessage,
                ScriptEvent::ActorCommand {
                    accessor: 96,
                    slot: 0,
                    values: vec![312, 368],
                },
                ScriptEvent::ActorCommand {
                    accessor: 71,
                    slot: 193,
                    values: vec![0],
                },
                ScriptEvent::QueueRun,
                ScriptEvent::ActorCommand {
                    accessor: 60,
                    slot: 166,
                    values: vec![12],
                },
            ]
        );
    }

    #[test]
    fn block_513_fades_out_starts_the_sequence_then_fades_in() {
        // Fade out for 10 frames (120), start package 514 (181), then fade in for 10 frames (121).
        let mut runner = ScriptRunner::new(BLOCK_RUN_PACKAGE);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Frames(10)))
        );
        assert_eq!(host.events, vec![ScriptEvent::FadeOut { frames: 10 }]);
        let total = frames_after_first(&mut runner, &mut host);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::FadeOut { frames: 10 },
                ScriptEvent::Sequence { id: 514 },
                ScriptEvent::FadeIn { frames: 10 },
            ]
        );
        assert_eq!(total, 23);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn sequence_accessors_wait_for_the_host_and_report_the_bottom_operand() {
        let program = [0x00, 4, 0x00, 1, 0x00, 2, 0x02, 0xb7, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost {
            armed_polls: 2,
            ..DefaultHost::default()
        };
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Armed))
        );
        assert_eq!(host.events, vec![ScriptEvent::Sequence { id: 4 }]);
        assert_eq!(frames_after_first(&mut runner, &mut host), 3);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn flag_mask_set_and_get_round_trip() {
        let program = [
            0x00, 3, 0x00, 4, 0x00, 5, 0x02, 0xbb, 0x00, 3, 0x00, 4, 0x02, 0xba, 0x11,
        ];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(host.state.script_flags[0], 0b0010_1000);
        assert_eq!(runner.execution().stack, vec![5]);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn character_flags_set_and_clear_record_bits() {
        let program = [0x00, 0, 0x02, 0x97, 0x00, 0, 0x02, 0x99, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(host.state.character_records[0].flags, 0b11);
    }

    #[test]
    fn command_with_missing_operands_is_a_stack_underflow_fault() {
        let program = [0x02, 0x1f, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Err(RunnerError::Command(CommandFault::StackUnderflow {
                accessor: 0x1f,
                pops: 1,
                depth: 0,
            }))
        );
    }

    #[test]
    fn unknown_command_result_count_is_checked() {
        struct WrongCount(DefaultHost);
        impl script_vm::ScriptHost for WrongCount {
            fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
                script_vm::ScriptHost::read_accessor(&mut self.0, index, stack)
            }
            fn write_accessor(&mut self, index: u8, value: i32) -> bool {
                script_vm::ScriptHost::write_accessor(&mut self.0, index, value)
            }
        }
        impl ScriptHost for WrongCount {
            fn emit(&mut self, event: ScriptEvent) {
                self.0.emit(event);
            }
            fn unknown(&mut self, _accessor: u8, _args: &[i32], _pushes: usize) -> Vec<i32> {
                vec![1, 2]
            }
            fn set_active_character(&mut self, slot: i32) -> bool {
                self.0.set_active_character(slot)
            }
            fn character_flags(&mut self, record: i32) -> Option<&mut u8> {
                self.0.character_flags(record)
            }
        }
        let program = [0x00, 1, 0x00, 2, 0x00, 3, 0x00, 4, 0x02, 0x22, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = WrongCount(DefaultHost::default());
        assert_eq!(
            runner.run_frame(&mut host),
            Err(RunnerError::Command(CommandFault::PushCount {
                accessor: 0x22,
                minimum: 0,
                maximum: 0,
                actual: 2,
            }))
        );
    }

    #[test]
    fn every_decoded_block_runs_to_end_or_suspends_without_stack_underflow() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/scripts");
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(root.join("scripts.json")).expect("manifest readable"),
        )
        .expect("manifest parses");
        let packages = manifest["packages"].as_array().expect("packages array");

        let mut blocks = 0_usize;
        let mut outcomes: BTreeMap<String, usize> = BTreeMap::new();
        let mut underflows = Vec::new();
        for package in packages {
            let block_type = package["type"].as_u64();
            if !matches!(block_type, Some(0) | Some(4)) || package["decoded"] != true {
                continue;
            }
            let file = package["file"].as_str().expect("block file");
            let program = fs::read(root.join(file)).expect("block readable");
            blocks += 1;

            let mut runner = ScriptRunner::new(&program);
            let mut host = DefaultHost::default();
            let mut outcome = String::from("suspended past 1000 frames");
            for _ in 0..1000 {
                match runner.run_frame(&mut host) {
                    Ok(RunStatus::Finished) => {
                        outcome = String::from("finished");
                        break;
                    }
                    Ok(RunStatus::Suspended(_)) => {}
                    Err(error) => {
                        outcome = format!("{error:?}");
                        if outcome.contains("StackUnderflow") {
                            underflows.push(file.to_string());
                        }
                        break;
                    }
                }
            }
            let key = outcome;
            *outcomes.entry(key).or_insert(0) += 1;
        }

        eprintln!("decoded type-0/4 blocks: {blocks}");
        for (outcome, count) in &outcomes {
            eprintln!("  {count:4}  {outcome}");
        }
        assert!(
            blocks > 300,
            "expected the 377 decoded blocks, found {blocks}"
        );
        assert!(underflows.is_empty(), "stack underflow in {underflows:?}");
    }

    /// Runs a program with the default host until it finishes, and returns the host.
    fn run_program(program: &[u8]) -> DefaultHost {
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost::default();
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        host
    }

    #[test]
    fn accessor_120_fades_out_and_the_script_waits_its_frames() {
        // Push 3 frames, call accessor 120, then end: the script resumes after three frames.
        let program = [0x00, 3, 0x02, 120, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Frames(3)))
        );
        assert_eq!(host.events, vec![ScriptEvent::FadeOut { frames: 3 }]);
        assert_eq!(frames_after_first(&mut runner, &mut host), 4);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_121_fades_in_and_the_script_waits_its_frames() {
        let program = [0x00, 7, 0x02, 121, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Frames(7)))
        );
        assert_eq!(host.events, vec![ScriptEvent::FadeIn { frames: 7 }]);
        assert_eq!(frames_after_first(&mut runner, &mut host), 8);
    }

    #[test]
    fn accessors_122_and_123_wait_their_value_without_an_event() {
        for accessor in [122_u8, 123] {
            let program = [0x00, 10, 0x02, accessor, 0x11];
            let mut runner = ScriptRunner::new(&program);
            let mut host = DefaultHost::default();
            assert_eq!(
                runner.run_frame(&mut host),
                Ok(RunStatus::Suspended(Wait::Frames(10)))
            );
            assert!(host.events.is_empty());
            assert!(host.unknown_calls.is_empty());
        }
    }

    #[test]
    fn accessor_36_is_a_no_op_and_33_plays_its_sound_like_31() {
        let host = run_program(&[0x02, 36, 0x00, 29, 0x02, 33, 0x00, 29, 0x02, 31, 0x11]);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::Sfx(Sfx {
                    id: 29,
                    volume: SFX_DEFAULT_VOLUME,
                }),
                ScriptEvent::Sfx(Sfx {
                    id: 29,
                    volume: SFX_DEFAULT_VOLUME,
                }),
            ]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_37_reports_the_background_layer() {
        let host = run_program(&[0x00, 2, 0x02, 37, 0x11]);
        assert_eq!(host.events, vec![ScriptEvent::ShowBgLayer { layer: 2 }]);
    }

    #[test]
    fn accessors_39_and_128_report_the_bg_control_and_add_one_supply() {
        let host = run_program(&[0x00, 2, 0x00, 5, 0x02, 39, 0x00, 7, 0x02, 128, 0x11]);
        assert_eq!(
            host.events,
            vec![ScriptEvent::BgControl { layer: 2, value: 5 }]
        );
        assert_eq!(host.supply_adds, vec![7]);
        let host = run_program(&[0x00, 9, 0x02, 130, 0x11]);
        assert_eq!(host.supply_takes, vec![9]);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_139_refreshes_the_area_and_is_not_unknown() {
        let host = run_program(&[0x02, 0x8b, 0x11]);
        assert_eq!(host.events, vec![ScriptEvent::RefreshArea]);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_38_hides_the_background_layer_and_is_not_unknown() {
        let host = run_program(&[0x00, 1, 0x02, 38, 0x11]);
        assert_eq!(host.events, vec![ScriptEvent::HideBgLayer { layer: 1 }]);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn spawn_and_queue_accessors_59_72_75_and_80_take_their_slot_first() {
        let host = run_program(&[
            0x00, 4, 0x00, 1, 0x00, 2, 0x02, 59, //
            0x00, 4, 0x00, 5, 0x00, 6, 0x02, 72, //
            0x00, 4, 0x00, 7, 0x02, 75, //
            0x00, 4, 0x00, 1, 0x00, 2, 0x00, 3, 0x02, 80, //
            0x11,
        ]);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::SlotObject {
                    accessor: 59,
                    slot: 4,
                    values: vec![1, 2],
                },
                ScriptEvent::SlotObject {
                    accessor: 72,
                    slot: 4,
                    values: vec![5, 6],
                },
                ScriptEvent::SlotObject {
                    accessor: 75,
                    slot: 4,
                    values: vec![7],
                },
                ScriptEvent::ActorCommand {
                    accessor: 80,
                    slot: 4,
                    values: vec![1, 2, 3],
                },
            ]
        );
    }

    #[test]
    fn accessor_55_pops_its_value_and_pushes_the_count() {
        let program: &[u8] = &[0x00, 7, 0x02, 55, 0x02, 57, 0x11];
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost {
            object_count: Some(3),
            ..DefaultHost::default()
        };
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        assert_eq!(host.events, vec![ScriptEvent::QueueValue { value: 3 }]);
        assert!(host.unknown_calls.is_empty());

        // When no census is provided, accessor 55 defaults cleanly to 0 without unknown.
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost::default();
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        assert_eq!(host.events, vec![ScriptEvent::QueueValue { value: 0 }]);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_49_pans_the_camera_to_the_actor_centre_for_the_value() {
        // Slot 4, value 60: the centre of the actor at (10, 20) is (18, 24); the pan goes to (-102, -56).
        let program: &[u8] = &[0x00, 4, 0x00, 60, 0x02, 49, 0x11];
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost::default();
        host.actor_positions.insert(4, (10, 20));
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        assert_eq!(
            host.events,
            vec![ScriptEvent::CameraPan {
                x: -102,
                y: -56,
                count: 60,
            }]
        );
        assert!(host.unknown_calls.is_empty());

        // Slot 9 has no pre-populated position: emits CameraPanToActor and suspends modally.
        let mut runner = ScriptRunner::new(&[0x00, 9, 0x00, 60, 0x02, 49, 0x11]);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(
            host.events,
            vec![ScriptEvent::CameraPanToActor { slot: 9, count: 60 }]
        );
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessors_161_and_162_push_the_actor_position_or_default_to_zero() {
        let program: &[u8] = &[
            0x00, 4, 0x02, 161, 0x02, 57, //
            0x00, 4, 0x02, 162, 0x02, 57, //
            0x00, 9, 0x02, 161, 0x02, 57, //
            0x00, 9, 0x02, 162, 0x02, 57, //
            0x11,
        ];
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost::default();
        host.actor_positions.insert(4, (10, 20));
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::QueueValue { value: 10 },
                ScriptEvent::QueueValue { value: 20 },
                ScriptEvent::QueueValue { value: 0 },
                ScriptEvent::QueueValue { value: 0 },
            ]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessors_203_and_204_push_the_free_rect_x_and_y_or_fallback_to_actor_position() {
        let program: &[u8] = &[
            0x00, 4, 0x00, 16, 0x00, 8, 0x02, 203, 0x02, 57, //
            0x00, 4, 0x00, 16, 0x00, 8, 0x02, 204, 0x02, 57, //
            0x11,
        ];
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost {
            free_rect: Some([240, 104, 256, 112]),
            ..DefaultHost::default()
        };
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::QueueValue { value: 240 },
                ScriptEvent::QueueValue { value: 104 },
            ]
        );
        assert!(host.unknown_calls.is_empty());

        // Without a collision rect, fall back cleanly to the actor's own coordinate.
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost::default();
        host.actor_positions.insert(4, (48, 72));
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::QueueValue { value: 48 },
                ScriptEvent::QueueValue { value: 72 },
            ]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessors_52_69_and_144_emit_actor_state_and_arena_trigger_events() {
        let host = run_program(&[
            0x02, 52, // accessor 52 (0x34): no args
            0x00, 4, 0x00, 10, 0x00, 20, 0x00, 30, 0x02, 69, // accessor 69 (0x45): [slot, a, b, c]
            0x00, 98, 0x00, 20, 0x00, 100, 0x02, 144, // accessor 144 (0x90): [slot, min, max]
            0x11,
        ]);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::ActorState {
                    accessor: 52,
                    slot: None,
                    values: Vec::new(),
                },
                ScriptEvent::ActorState {
                    accessor: 69,
                    slot: Some(4),
                    values: vec![10, 20, 30],
                },
                ScriptEvent::ArenaTrigger {
                    slot: 98,
                    min: 20,
                    max: 100,
                },
            ]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_82_queues_the_nearest_key_value_on_the_slot() {
        let host = run_program(&[
            0x00, 4, 0x00, 0, 0x00, 0, 0x00, 0, 0x00, 0x40, 0x02, 82, 0x11,
        ]);
        assert_eq!(
            host.events,
            vec![ScriptEvent::ActorCommand {
                accessor: 82,
                slot: 4,
                values: vec![0x0805_692C],
            }]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn queue_spawn_and_layer_accessors_report_their_operands_in_pop_order() {
        let host = run_program(&[
            0x00, 4, 0x00, 1, 0x00, 2, 0x02, 87, //
            0x00, 4, 0x00, 1, 0x00, 2, 0x00, 3, 0x00, 4, 0x00, 5, 0x00, 6, 0x02, 89, //
            0x00, 4, 0x00, 10, 0x00, 7, 0x00, 20, 0x02, 95, //
            0x00, 4, 0x00, 5, 0x00, 6, 0x00, 7, 0x02, 97, //
            0x00, 3, 0x00, 9, 0x02, 98, //
            0x00, 3, 0x02, 99, //
            0x00, 3, 0x00, 1, 0x00, 2, 0x00, 3, 0x02, 102, //
            0x00, 4, 0x00, 9, 0x02, 61, //
            0x00, 4, 0x00, 1, 0x00, 2, 0x02, 81, //
            0x00, 5, 0x00, 6, 0x00, 7, 0x02, 53, //
            0x00, 2, 0x02, 51, //
            0x00, 1, 0x00, 2, 0x00, 3, 0x00, 4, 0x02, 43, //
            0x00, 1, 0x00, 2, 0x00, 3, 0x00, 4, 0x02, 44, //
            0x02, 145, //
            0x00, 8, 0x02, 57, //
            0x02, 113, //
            0x11,
        ]);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::ActorCommand {
                    accessor: 87,
                    slot: 4,
                    values: vec![1, 2]
                },
                ScriptEvent::ActorCommand {
                    accessor: 89,
                    slot: 4,
                    values: vec![1, 2, 3, 4, 5, 6]
                },
                ScriptEvent::ActorCommand {
                    accessor: 95,
                    slot: 4,
                    values: vec![10, 7, 20]
                },
                ScriptEvent::ActorCommand {
                    accessor: 97,
                    slot: 4,
                    values: vec![5, 6, 7]
                },
                ScriptEvent::ObjectCommand {
                    accessor: 98,
                    object: 3,
                    values: vec![1],
                },
                ScriptEvent::ObjectCommand {
                    accessor: 99,
                    object: 3,
                    values: Vec::new(),
                },
                ScriptEvent::ObjectCommand {
                    accessor: 102,
                    object: 3,
                    values: vec![1, 2, 3],
                },
                ScriptEvent::SlotObject {
                    accessor: 61,
                    slot: 4,
                    values: vec![9],
                },
                ScriptEvent::SlotObject {
                    accessor: 81,
                    slot: 4,
                    values: vec![1, 2],
                },
                ScriptEvent::SpawnAt {
                    kind: 5,
                    x: 6,
                    y: 7,
                },
                ScriptEvent::SpawnActor { slot: 2 },
                ScriptEvent::LayerRect {
                    shown: true,
                    values: vec![1, 2, 3, 4],
                },
                ScriptEvent::LayerRect {
                    shown: false,
                    values: vec![1, 2, 3, 4],
                },
                ScriptEvent::Broadcast { message: 0x13 },
                ScriptEvent::QueueValue { value: 8 },
                ScriptEvent::SetAreaFlag,
            ]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessors_74_90_and_93_queue_their_objects_on_the_slot_list() {
        let host = run_program(&[
            0x00, 4, 0x00, 30, 0x02, 74, //
            0x00, 4, 0x00, 2, 0x02, 90, //
            0x00, 4, 0x00, 5, 0x00, 6, 0x02, 93, //
            0x11,
        ]);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::ActorCommand {
                    accessor: 74,
                    slot: 4,
                    values: vec![30],
                },
                ScriptEvent::ActorCommand {
                    accessor: 90,
                    slot: 4,
                    values: vec![2],
                },
                ScriptEvent::ActorCommand {
                    accessor: 93,
                    slot: 4,
                    values: vec![5, 6],
                },
            ]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_165_without_a_record_host_goes_to_unknown() {
        let program = [0x00, 0, 0x00, 20, 0x02, 165, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(
            host.unknown_calls,
            vec![UnknownCall {
                accessor: 165,
                args: vec![0, 20],
            }]
        );
    }

    #[test]
    fn accessor_126_waits_twice_max_of_value_and_two_frames() {
        // Saga 9 frame 6382: push 20; accessor 126; end -> waits 2 * max(20, 2) = 40 frames.
        let program = [0x00, 20, 0x02, 126, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Frames(40)))
        );
        assert!(host.events.is_empty());
        assert!(host.unknown_calls.is_empty());

        // Values below 2 clamp half to 2 -> waits 4 frames.
        let clamped_program = [0x00, 1, 0x02, 126, 0x11];
        let mut runner = ScriptRunner::new(&clamped_program);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Frames(4)))
        );
        assert!(host.events.is_empty());
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessors_157_and_166_dispatch_to_host_and_fallback_when_unhandled() {
        struct RecordHost {
            inner: DefaultHost,
            key_sets: Vec<(i32, i32)>,
            replacements: Vec<(i32, i32, i32)>,
        }

        impl script_vm::ScriptHost for RecordHost {
            fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
                self.inner.read_accessor(index, stack)
            }

            fn write_accessor(&mut self, index: u8, value: i32) -> bool {
                self.inner.write_accessor(index, value)
            }
        }

        impl ScriptHost for RecordHost {
            fn emit(&mut self, event: ScriptEvent) {
                self.inner.emit(event);
            }

            fn unknown(&mut self, accessor: u8, args: &[i32], pushes: usize) -> Vec<i32> {
                self.inner.unknown(accessor, args, pushes)
            }

            fn set_active_character(&mut self, slot: i32) -> bool {
                self.inner.set_active_character(slot)
            }

            fn character_flags(&mut self, record: i32) -> Option<&mut u8> {
                self.inner.character_flags(record)
            }

            fn set_character_key(&mut self, record: i32, key: i32) -> Option<()> {
                self.key_sets.push((record, key));
                Some(())
            }

            fn replace_technique(
                &mut self,
                record: i32,
                old_technique: i32,
                new_technique: i32,
            ) -> Option<bool> {
                self.replacements
                    .push((record, old_technique, new_technique));
                Some(true)
            }
        }

        // Saga 8 frame 4282:
        // push 1, push 107, accessor 157; push 1, push 21, push 20, accessor 166; end.
        let program = [
            0x00, 1, 0x00, 107, 0x02, 157, 0x00, 1, 0x00, 21, 0x00, 20, 0x02, 166, 0x11,
        ];
        let mut runner = ScriptRunner::new(&program);
        let mut host = RecordHost {
            inner: DefaultHost::default(),
            key_sets: Vec::new(),
            replacements: Vec::new(),
        };
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(host.key_sets, vec![(1, 107)]);
        assert_eq!(host.replacements, vec![(1, 21, 20)]);
        assert!(host.inner.unknown_calls.is_empty());
        assert!(runner.execution().stack.is_empty());

        // Without a record/combat host, both fall back to unknown with exact operand order.
        let mut runner = ScriptRunner::new(&program);
        let mut default_host = DefaultHost::default();
        assert_eq!(runner.run_frame(&mut default_host), Ok(RunStatus::Finished));
        assert_eq!(
            default_host.unknown_calls,
            vec![
                UnknownCall {
                    accessor: 157,
                    args: vec![1, 107],
                },
                UnknownCall {
                    accessor: 166,
                    args: vec![1, 21, 20],
                },
            ]
        );
    }
}

#[cfg(test)]
mod save_menu_tests {
    use super::*;

    const BLOCK_SAVE_NO_POINT: &[u8] =
        include_bytes!("../../../assets/scripts/blocks/012_bytecode.bin");

    #[test]
    fn accessor_140_emits_open_save_menu_and_waits_for_the_result() {
        // push 1; accessor 140; end
        let program = [0x00, 0x01, 0x02, 0x8c, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::SaveMenu))
        );
        assert_eq!(host.events, vec![ScriptEvent::OpenSaveMenu { v: 1 }]);
        assert!(host.unknown_calls.is_empty());
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::SaveMenu))
        );
        host.save_result = Some(SAVE_MENU_CANCEL_RESULT_FOR_TEST);
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(runner.execution().stack, vec![0]);
    }

    #[test]
    fn block_012_branches_on_the_save_result_as_the_original_does() {
        // Block 12 pushes v = 0, calls accessor 140, and ends with 2 only when the result is nonzero.
        let mut runner = ScriptRunner::new(BLOCK_SAVE_NO_POINT);
        let mut host = DefaultHost::default();
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::SaveMenu))
        );
        assert_eq!(host.events, vec![ScriptEvent::OpenSaveMenu { v: 0 }]);
        host.save_result = Some(SAVE_MENU_CANCEL_RESULT_FOR_TEST);
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert!(runner.execution().stack.is_empty());

        let mut runner = ScriptRunner::new(BLOCK_SAVE_NO_POINT);
        let mut host = DefaultHost::default();
        runner.run_frame(&mut host).ok();
        host.save_result = Some(2);
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(runner.execution().stack, vec![2]);
    }

    const SAVE_MENU_CANCEL_RESULT_FOR_TEST: i32 = crate::save_select::SAVE_MENU_CANCEL_RESULT;
    /// The extracted sequences. A record's program is the bytes the sequence runner would run: the
    /// bytecode of a kind 0 record, or the unpacked stream of a kind 4 record.
    const SEQUENCES_JSON: &str = include_str!("../../../assets/text/sequences.json");

    fn record_program(package: u16, index: u16) -> Vec<u8> {
        let set = crate::sequence::SequenceSet::from_json(SEQUENCES_JSON).expect("sequences load");
        let Some(crate::sequence::Entry::Record(record)) = set
            .sequence(package)
            .and_then(|sequence| sequence.entry(index))
        else {
            panic!("package {package} has no record {index}");
        };
        match record.kind {
            crate::sequence::RecordKind::Bytecode => record.program().to_vec(),
            crate::sequence::RecordKind::Packed => {
                crate::resource::decode_packed_stream(record.program(), 0x800)
                    .expect("packed record unpacks")
            }
            other => panic!("package {package} record {index} is kind {other:?}"),
        }
    }

    /// Runs a record for up to 2,000 frames with a default host and returns the host. A fault
    /// ends the run early; the tests check the events the record produced before it.
    fn run_record(package: u16, index: u16) -> DefaultHost {
        let program = record_program(package, index);
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) | Err(_) => break,
                Ok(RunStatus::Suspended(_)) => {}
            }
        }
        host
    }

    fn actor_command(accessor: u8, slot: i32, values: &[i32]) -> ScriptEvent {
        ScriptEvent::ActorCommand {
            accessor,
            slot,
            values: values.to_vec(),
        }
    }

    /// Runs a synthetic program to its end, with the default host. Waits resolve at once.
    fn run_program(program: &[u8]) -> DefaultHost {
        let mut runner = ScriptRunner::new(program);
        let mut host = DefaultHost::default();
        for _ in 0..2_000 {
            match runner.run_frame(&mut host) {
                Ok(RunStatus::Finished) => break,
                Ok(RunStatus::Suspended(_)) => {}
                Err(error) => panic!("script failed: {error:?}"),
            }
        }
        host
    }

    #[test]
    fn accessor_213_answers_from_the_host_and_branches_on_it() {
        // Push item 5, read accessor 213, branch past the sfx command when the answer is 0.
        let program = [
            0x00, 5, 0x02, 0xD5, 0x13, 0x00, 0x06, 0x00, 7, 0x02, 0x1F, 0x11,
        ];

        let mut host = DefaultHost {
            item_equipped: Some(true),
            ..DefaultHost::default()
        };
        let mut runner = ScriptRunner::new(&program);
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert!(host.unknown_calls.is_empty());
        assert_eq!(
            host.events,
            vec![ScriptEvent::Sfx(Sfx {
                id: 7,
                volume: SFX_DEFAULT_VOLUME
            })]
        );

        let mut host = DefaultHost {
            item_equipped: Some(false),
            ..DefaultHost::default()
        };
        let mut runner = ScriptRunner::new(&program);
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert!(host.events.is_empty());
    }

    #[test]
    fn accessor_47_inserts_an_object_without_operands() {
        let host = run_program(&[0x02, 0x2F, 0x11]);
        assert_eq!(host.events, vec![ScriptEvent::InsertObject]);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_107_spawns_an_object_from_bottom_x_then_y_then_kind() {
        // Push x 10, y 0, kind 80, then read accessor 107.
        let host = run_program(&[0x00, 10, 0x00, 0, 0x00, 80, 0x02, 0x6B, 0x11]);
        assert_eq!(
            host.events,
            vec![ScriptEvent::SpawnObject {
                x: 10,
                y: 0,
                kind: 80,
            }]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_178_constructs_an_object_from_bottom_kind_then_x_then_y() {
        // Push kind 1, x 20, y 30, then read accessor 178.
        let host = run_program(&[0x00, 1, 0x00, 20, 0x00, 30, 0x02, 0xB2, 0x11]);
        assert_eq!(
            host.events,
            vec![ScriptEvent::ConstructObject {
                kind: 1,
                x: 20,
                y: 30,
            }]
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_213_without_an_item_table_goes_to_unknown() {
        let program = [0x00, 5, 0x02, 0xD5, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(
            host.unknown_calls,
            vec![UnknownCall {
                accessor: 0xD5,
                args: vec![5],
            }]
        );
    }

    #[test]
    fn accessor_185_pops_five_values_and_stores_four_context_words() {
        // Package 485, record 1 pushes (502, 123, 269, 126, 32) and calls 185: 502 is the package,
        // and 123, 269, 126, 32 are context words 0, 1, 2, 3 (the disassembly at 0x080031C8).
        let host = run_record(485, 1);
        assert!(
            host.events.contains(&ScriptEvent::Sequence { id: 502 }),
            "{:?}",
            host.events
        );
        assert_eq!(&host.state.variables.locals, &[123, 269, 126, 32]);
        assert!(
            host.unknown_calls.iter().all(|call| call.accessor != 185),
            "{:?}",
            host.unknown_calls
        );
    }

    #[test]
    fn accessors_183_and_184_store_their_context_words_in_order() {
        // Push the package and the context words, then call the accessor. The deepest operand is the
        // package; the top operand is the last word.
        let host = run_program(&[0x00, 9, 0x00, 1, 0x00, 2, 0x02, 0xb7, 0x11]);
        assert_eq!(&host.state.variables.locals[..2], &[1, 2]);
        assert!(host.events.contains(&ScriptEvent::Sequence { id: 9 }));
        let host = run_program(&[0x00, 7, 0x00, 4, 0x00, 5, 0x00, 6, 0x02, 0xb8, 0x11]);
        assert_eq!(&host.state.variables.locals[..3], &[4, 5, 6]);
        assert!(host.events.contains(&ScriptEvent::Sequence { id: 7 }));
    }

    #[test]
    fn accessors_214_and_215_run_a_package_and_store_the_value_in_word_0() {
        // Package 511 is a varint push (0x87 0x7e encodes 511).
        let host = run_program(&[0x01, 0x87, 0x7e, 0x00, 3, 0x02, 0xd7, 0x11]);
        assert_eq!(host.state.variables.locals[0], 3);
        assert!(host.events.contains(&ScriptEvent::Sequence { id: 511 }));
        assert!(host.unknown_calls.is_empty());
        let host = run_program(&[0x01, 0x87, 0x7e, 0x02, 0xd6, 0x11]);
        assert_eq!(host.state.variables.locals[0], 0, "214 stores no value");
        assert!(host.events.contains(&ScriptEvent::Sequence { id: 511 }));
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_216_runs_a_package_with_the_second_operand_in_word_0_and_the_top_in_word_1() {
        // The door's program `push_varints [497, 70, -2]; read 216`: package 497, second operand 70, top -2.
        let host = run_program(&[0x1d, 3, 0x87, 0x62, 0x81, 0x0c, 0x05, 0x02, 0xd8, 0x11]);
        assert_eq!(host.state.variables.locals[0], 70);
        assert_eq!(host.state.variables.locals[1], -2);
        assert!(host.events.contains(&ScriptEvent::Sequence { id: 497 }));
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_80_pops_the_slot_the_pair_and_the_value() {
        // Package 25, record 31 (packed) calls 80 with (slot 42, pair 216 and 180, value 200).
        let host = run_record(25, 31);
        assert!(
            host.events.contains(&ScriptEvent::ActorCommand {
                accessor: 80,
                slot: 42,
                values: vec![216, 180, 200],
            }),
            "{:?}",
            host.events
        );
        assert!(
            !host.unknown_calls.iter().any(|call| call.accessor == 80),
            "{:?}",
            host.unknown_calls
        );
    }

    #[test]
    fn accessor_60_and_83_store_one_byte_on_the_slot_list() {
        // Package 3, record 0 calls 60 with (slot 0, 12) and 83 with (slot 0, 3) and (0, 0).
        let host = run_record(3, 0);
        assert!(
            host.events.contains(&actor_command(60, 0, &[12])),
            "{:?}",
            host.events
        );
        assert!(
            host.events.contains(&actor_command(83, 0, &[3])),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn accessor_68_pops_the_slot_and_the_pair_and_the_value() {
        // Package 19, record 7 calls 68 with four operands; the slot is the deepest one.
        let host = run_record(19, 7);
        assert!(
            host.events
                .iter()
                .any(|event| matches!(event, ScriptEvent::ActorCommand { accessor: 68, values, .. } if values == &[120, 35, 100])),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn accessor_96_queues_a_walk_on_the_slot_below_its_two_values() {
        // Push slot 9, x 200, y 100, then call accessor 96: no wait, and the event carries x and y.
        let program = [0x00, 9, 0x00, 200, 0x00, 100, 0x02, 96, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost::default();
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert_eq!(host.events, vec![actor_command(96, 9, &[200, 100])]);
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_50_pushes_a_camera_pan_and_the_script_waits_for_it() {
        // Push x 32, y 0 and count 1, then call accessor 50: the script waits until the host
        // reports the pan done, which the test host does after two polls.
        let program = [0x00, 32, 0x00, 0, 0x00, 1, 0x02, 50, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost {
            modal_polls: 2,
            ..DefaultHost::default()
        };
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(
            host.events,
            vec![ScriptEvent::CameraPan {
                x: 32,
                y: 0,
                count: 1,
            }]
        );
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_58_runs_the_queue_and_the_script_waits_for_it() {
        // Call accessor 58 (no operands), then end: the queue's scene holds the script.
        let program = [0x02, 58, 0x11];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost {
            modal_polls: 1,
            ..DefaultHost::default()
        };
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(host.events, vec![ScriptEvent::QueueRun]);
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
    }

    #[test]
    fn accessor_71_links_the_top_actor_to_the_slot_below() {
        // Package 16, record 3 calls 71 with (112, 279): slot 112 owns the object, 279 is stored.
        let host = run_record(16, 3);
        assert!(
            host.events.contains(&actor_command(71, 112, &[279])),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn accessor_77_adds_a_fixed_object_to_the_slot_list() {
        // Package 17, record 28 calls 77 with slot 194.
        let host = run_record(17, 28);
        assert!(
            host.events.contains(&actor_command(77, 194, &[])),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn accessors_45_and_46_show_and_hide_the_second_layer_rect() {
        let host = run_program(&[
            0x00, 1, 0x00, 2, 0x00, 3, 0x00, 4, 0x02, 46, //
            0x00, 1, 0x00, 2, 0x00, 3, 0x00, 4, 0x02, 45, 0x11,
        ]);
        assert!(
            host.events.contains(&ScriptEvent::AuxLayerRect {
                shown: false,
                values: vec![1, 2, 3, 4],
            }),
            "{:?}",
            host.events
        );
        assert!(
            host.events.contains(&ScriptEvent::AuxLayerRect {
                shown: true,
                values: vec![1, 2, 3, 4],
            }),
            "{:?}",
            host.events
        );
        assert!(host.unknown_calls.is_empty());
    }

    #[test]
    fn accessor_85_stores_four_values_and_the_slot_is_the_deepest_operand() {
        // Package 18, record 0 calls 85 with slot 158 and the values 0, 0, 0, 0.
        let host = run_record(18, 0);
        assert!(
            host.events.contains(&actor_command(85, 158, &[0, 0, 0, 0])),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn accessor_118_spawns_with_a_fade_from_the_group_area_and_position() {
        // Package 26, record 0 calls 118 with group 0, area 21, unused 1, x 320, y 0.
        let host = run_record(26, 0);
        assert!(
            host.events.contains(&ScriptEvent::SpawnFade(Spawn {
                group: 0,
                area: 21,
                x: 320,
                y: 0,
            })),
            "{:?}",
            host.events
        );
    }

    #[test]
    fn accessors_48_54_and_58_report_their_effects_without_pushing() {
        assert!(
            run_record(1, 0)
                .events
                .contains(&ScriptEvent::StartPendingMessage)
        );
        assert!(run_record(17, 0).events.contains(&ScriptEvent::QueueRun));
        assert!(
            run_record(57, 0)
                .events
                .contains(&ScriptEvent::ObjectMethod { value: 10 })
        );
    }

    #[test]
    fn accessors_179_and_180_match_rom_sine_table() {
        // 179(100, 64) == 100, 179(100, 192) == -100, 180(100, 0) == 100, 180(100, 128) == -100
        assert_eq!(rom_sin_q16(0), 0);
        assert_eq!(rom_sin_q16(64), 65_536);
        assert_eq!(rom_sin_q16(128), 0);
        assert_eq!(rom_sin_q16(192), -65_536);
        assert_eq!(rom_sin_q16(1), 1608);
        assert_eq!(rom_cos_q16(0), 65_536);

        // push 100, push 64, acc 179 -> queue 57; push 100, push 128, acc 180 -> queue 57; end
        let host = run_program(&[
            0x00, 100, 0x00, 64, 0x02, 179, 0x02, 57, //
            0x00, 100, 0x00, 128, 0x02, 180, 0x02, 57, //
            0x11,
        ]);
        assert!(host.unknown_calls.is_empty());
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::QueueValue { value: 100 },
                ScriptEvent::QueueValue { value: -100 },
            ]
        );
    }

    #[test]
    fn newly_decoded_accessors_emit_rom_verified_events_and_waits() {
        // 40(1, 3), 41(2, 10, 20), 42(50, 100), 132(7), 142(), 168(0, 1, 2, 3, 10),
        // 174(30), 175(), 176(), 177(), 189(), 191(), 192(), 196(), 197(), 244(1, 2, 3, 4),
        // 62(5, 1, 2), 63(5), 70(5, 2, 12), 76(5, 31, 0, 0, 1), 86(5, 4), 101(9, 10, 20), 103(9, 30, 40)
        let host = run_program(&[
            0x00, 1, 0x00, 3, 0x02, 40, //
            0x00, 2, 0x00, 10, 0x00, 20, 0x02, 41, //
            0x00, 50, 0x00, 100, 0x02, 42, //
            0x00, 7, 0x02, 132, //
            0x02, 142, //
            0x00, 0, 0x00, 1, 0x00, 2, 0x00, 3, 0x00, 10, 0x02, 168, //
            0x00, 30, 0x02, 174, //
            0x02, 175, //
            0x02, 176, //
            0x02, 177, //
            0x02, 189, //
            0x02, 191, //
            0x02, 192, //
            0x02, 196, //
            0x02, 197, //
            0x00, 1, 0x00, 2, 0x00, 3, 0x00, 4, 0x02, 244, //
            0x00, 5, 0x00, 1, 0x00, 2, 0x02, 62, //
            0x00, 5, 0x02, 63, //
            0x00, 5, 0x00, 2, 0x00, 12, 0x02, 70, //
            0x00, 5, 0x00, 31, 0x00, 0, 0x00, 0, 0x00, 1, 0x02, 76, //
            0x00, 5, 0x00, 4, 0x02, 86, //
            0x00, 9, 0x00, 10, 0x00, 20, 0x02, 101, //
            0x00, 9, 0x00, 30, 0x00, 40, 0x02, 103, //
            0x11,
        ]);
        assert!(host.unknown_calls.is_empty(), "{:?}", host.unknown_calls);
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::BgBlendTarget { layer: 1, mask: 3 },
                ScriptEvent::TableMethodCall {
                    index: 2,
                    x: 10,
                    y: 20,
                },
                ScriptEvent::BgBlendAlpha { eva: 8, evb: 16 },
                ScriptEvent::SpawnTemplateObject { id: 7 },
                ScriptEvent::ResetScene,
                ScriptEvent::FuseCharacters {
                    target: 0,
                    mode: 1,
                    first: 3,
                    second: 2,
                    duration_frames: 600,
                },
                ScriptEvent::CountdownTimer { frames: Some(1800) },
                ScriptEvent::CountdownTimer { frames: None },
                ScriptEvent::SpawnDefaultObject,
                ScriptEvent::Broadcast { message: 0x1C },
                ScriptEvent::Broadcast { message: 0x1C },
                ScriptEvent::GameStateFlag {
                    mask: 0x10,
                    set: true,
                },
                ScriptEvent::GameStateFlag {
                    mask: 0x10,
                    set: false,
                },
                ScriptEvent::GameStateFlag {
                    mask: 0x20,
                    set: true,
                },
                ScriptEvent::GameStateFlag {
                    mask: 0x20,
                    set: false,
                },
                ScriptEvent::SpawnEffect4 {
                    x: 1,
                    y: 2,
                    a: 3,
                    b: 4,
                },
                ScriptEvent::SlotObject {
                    accessor: 62,
                    slot: 5,
                    values: vec![1, 2],
                },
                ScriptEvent::SlotObject {
                    accessor: 63,
                    slot: 5,
                    values: Vec::new(),
                },
                ScriptEvent::SlotObject {
                    accessor: 70,
                    slot: 5,
                    values: vec![2, 12],
                },
                ScriptEvent::ActorCommand {
                    accessor: 76,
                    slot: 5,
                    values: vec![31, 0, 0, 2],
                },
                ScriptEvent::ActorCommand {
                    accessor: 86,
                    slot: 5,
                    values: vec![4],
                },
                ScriptEvent::ObjectCommand {
                    accessor: 101,
                    object: 9,
                    values: vec![10, 20],
                },
                ScriptEvent::ObjectCommand {
                    accessor: 103,
                    object: 9,
                    values: vec![30, 40],
                },
            ]
        );
    }

    #[test]
    fn accessor_150_reads_character_flag_bit_0_and_239_waits_modal() {
        // Set bit 0 on record 2 (acc 151), read it (acc 150 -> queue 57), clear it (acc 152),
        // read it again (acc 150 -> queue 57), then run acc 239 (Broadcast 0x27 + Wait::Modal).
        let program = [
            0x00, 2, 0x02, 151, //
            0x00, 2, 0x02, 150, 0x02, 57, //
            0x00, 2, 0x02, 152, //
            0x00, 2, 0x02, 150, 0x02, 57, //
            0x02, 239, 0x11,
        ];
        let mut runner = ScriptRunner::new(&program);
        let mut host = DefaultHost {
            modal_polls: 1,
            ..DefaultHost::default()
        };
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(
            runner.run_frame(&mut host),
            Ok(RunStatus::Suspended(Wait::Modal))
        );
        assert_eq!(runner.run_frame(&mut host), Ok(RunStatus::Finished));
        assert!(host.unknown_calls.is_empty());
        assert_eq!(
            host.events,
            vec![
                ScriptEvent::QueueValue { value: 1 },
                ScriptEvent::QueueValue { value: 0 },
                ScriptEvent::Broadcast { message: 0x27 },
            ]
        );
    }
}
