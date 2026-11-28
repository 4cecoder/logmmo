//! Thin 5-function JNI bridge exposing the headless O(1) Buu's Fury simulation engine
//! (`FieldScene`, `CutsceneFlow`, `MenuFlow`, `SaveSelectFlow`, `PauseFlow`, `CreditsFlow`,
//! `SleepFlow`, and 3D Dynamic EQ audio mastering) to Android Kotlin + Jetpack Compose + Material 3.

use std::error::Error;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use bevy::asset::{Assets, RenderAssetUsages};
use bevy::ecs::message::Messages;
use bevy::ecs::schedule::{IntoScheduleConfigs, Schedule};
use bevy::image::Image;
use bevy::input::ButtonInput;
use bevy::input::keyboard::KeyCode;
use bevy::prelude::{Handle, World};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use buus_fury_pc::credits_screen::{CreditsFlow, render_credits, tick_credits};
use buus_fury_pc::cutscene_screen::{CutsceneFlow, render_cutscene, tick_cutscene};
use buus_fury_pc::display::{DisplayViewport, sync_non_field_image_size};
use buus_fury_pc::field_screen::{FieldScene, render_field, tick_field};
use buus_fury_pc::game_text::GameText;
use buus_fury_pc::gameplay::GameImage;
use buus_fury_pc::gba::{FRAME_HEIGHT, FRAME_WIDTH, indexed_pixels_to_rgba};
use buus_fury_pc::menu_screen::{MenuFlow, render_menus, tick_menus};
use buus_fury_pc::net_coop::{NetCoop, tick_net_coop};
use buus_fury_pc::pause_screen::{PauseArt, PauseFlow, render_pause, tick_pause};
use buus_fury_pc::player_input::PlayerInput;
use buus_fury_pc::qa_control::{QaControlServer, QaInputOverride, tick_qa_control};
use buus_fury_pc::save::load_options;
use buus_fury_pc::save_screen::{
    SaveSelectFlow, SaveStore, render_save_select, tick_save_select,
};
use buus_fury_pc::screen::{
    Screen, on_credits, on_cutscene, on_field, on_menus, on_pause, on_save_select, on_sleep,
};
use buus_fury_pc::sfx::{PlaySfx, SfxLevel};
use buus_fury_pc::sleep_screen::{SleepFlow, render_sleep, tick_sleep};
use buus_fury_pc::soundtrack::{Soundtrack, TITLE_SONG, render_song};

use jni::JNIEnv;
use jni::objects::{JByteArray, JByteBuffer, JClass, JIntArray, JString};
use jni::sys::{jboolean, jbyteArray, jint, jlong};

fn load_intro_rgba(assets_dir: &std::path::Path) -> Vec<u8> {
    match (
        std::fs::read(assets_dir.join("title_intro.indexed")),
        std::fs::read(assets_dir.join("title_palette.bgr555")),
    ) {
        (Ok(px), Ok(pal)) => indexed_pixels_to_rgba(&px, &pal)
            .unwrap_or_else(|_| vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4]),
        _ => vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
    }
}

/// Satisfies `android-activity`'s undefined `android_main` reference when loaded via
/// `System.loadLibrary("buus_android")` from our Kotlin + Jetpack Compose Activity.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn android_main(_app: *mut std::ffi::c_void) {}

fn build_sim_schedule() -> Schedule {
    let mut schedule = Schedule::default();
    schedule.add_systems(
        (
            tick_qa_control,
            sync_non_field_image_size,
            (tick_menus, render_menus).chain().run_if(on_menus),
            (tick_save_select, render_save_select)
                .chain()
                .run_if(on_save_select),
            (tick_cutscene, render_cutscene).chain().run_if(on_cutscene),
            (tick_field, tick_net_coop, render_field)
                .chain()
                .run_if(on_field),
            (tick_pause, render_pause).chain().run_if(on_pause),
            (tick_credits, render_credits).chain().run_if(on_credits),
            (tick_sleep, render_sleep).chain().run_if(on_sleep),
        )
            .chain(),
    );
    schedule
}

/// Pure-Rust headless engine instance owned by Kotlin via an opaque handle (`jlong`).
pub struct AndroidEngine {
    assets_dir: PathBuf,
    world: World,
    schedule: Schedule,
    frame: Handle<Image>,
    last_song: Option<usize>,
    last_music_vol: u8,
    pending_sfx: Vec<i32>,
}

impl AndroidEngine {
    pub fn new(assets_dir: PathBuf, save_path: PathBuf) -> Result<Self, Box<dyn Error>> {
        let intro = load_intro_rgba(&assets_dir);
        let save = SaveStore::open(save_path);
        let options = load_options(&save.image).unwrap_or_default();
        let mut images = Assets::<Image>::default();
        let frame = images.add(Image::new(
            Extent3d {
                width: FRAME_WIDTH as u32,
                height: FRAME_HEIGHT as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        ));

        let mut world = World::new();
        world.insert_resource(images);
        world.insert_resource(GameImage(frame.clone()));
        world.insert_resource(QaControlServer::default());
        world.insert_resource(QaInputOverride::default());
        world.insert_resource(DisplayViewport::default());
        world.insert_resource(NetCoop::offline());
        world.insert_resource(Soundtrack::new(
            assets_dir.clone(),
            Some(TITLE_SONG),
            options.music_volume,
        ));
        world.insert_resource(SfxLevel::from_option(options.sfx_volume));
        world.insert_resource(GameText::load(&assets_dir)?);
        world.insert_resource(MenuFlow::new(intro, options));
        world.insert_resource(save);
        world.insert_resource(SaveSelectFlow::default());
        world.insert_resource(FieldScene::load(&assets_dir)?);
        world.insert_resource(CutsceneFlow::load(&assets_dir)?);
        world.insert_resource(PauseFlow::default());
        world.insert_resource(PauseArt::load(&assets_dir)?);
        world.insert_resource(CreditsFlow::default());
        world.insert_resource(SleepFlow::default());
        world.insert_resource(Screen::default());
        world.insert_resource(PlayerInput::default());
        world.insert_resource(ButtonInput::<KeyCode>::default());
        world.init_resource::<Messages<PlaySfx>>();
        world.init_resource::<Messages<bevy::app::AppExit>>();

        Ok(Self {
            assets_dir,
            world,
            schedule: build_sim_schedule(),
            frame,
            last_song: None,
            last_music_vol: options.music_volume,
            pending_sfx: Vec::with_capacity(16),
        })
    }

    /// Steps one 60 Hz frame with `input_bits` and writes RGBA pixels into `out_buf`.
    /// Returns `(width, height)` of the rendered frame.
    pub fn step_into(&mut self, input_bits: u16, out_buf: &mut [u8]) -> (u32, u32) {
        self.world
            .resource_mut::<PlayerInput>()
            .0
            .advance(input_bits);
        self.schedule.run(&mut self.world);

        self.pending_sfx.clear();
        {
            let mut sfx_msgs = self.world.resource_mut::<Messages<PlaySfx>>();
            for PlaySfx(id) in sfx_msgs.drain() {
                if let Ok(id32) = i32::try_from(id) {
                    self.pending_sfx.push(id32);
                }
            }
        }
        self.world
            .resource_mut::<Messages<bevy::app::AppExit>>()
            .clear();

        let images = self.world.resource::<Assets<Image>>();
        if let Some(img) = images.get(&self.frame)
            && let Some(data) = img.data.as_deref()
        {
            let w = img.texture_descriptor.size.width;
            let h = img.texture_descriptor.size.height;
            let n = data.len().min(out_buf.len());
            out_buf[..n].copy_from_slice(&data[..n]);
            return (w, h);
        }
        (0, 0)
    }

    /// If the wanted music track changed, renders & masters it through our 3D Dynamic EQ DSP
    /// and returns the stereo WAV bytes. Returns `None` if unchanged or silent.
    pub fn take_music_wav(&mut self) -> Option<Vec<u8>> {
        let wanted = self.world.resource::<Soundtrack>().wanted;
        if wanted == self.last_song {
            return None;
        }
        self.last_song = wanted;
        let song = wanted?;
        render_song(&self.assets_dir, song, self.last_music_vol).ok()
    }

    pub fn take_sfx(&mut self) -> Vec<i32> {
        std::mem::take(&mut self.pending_sfx)
    }

    /// Returns the active screen mode for Android UI orchestration:
    /// `0` = Field / Title / SaveSelect (show native controls),
    /// `1` = Pause Menu (auto-hide combat controls for full direct-touch menu),
    /// `2` = Cutscene / Dialogue.
    pub fn screen_mode(&self) -> i32 {
        match *self.world.resource::<Screen>() {
            Screen::Pause => 1,
            Screen::Cutscene => 2,
            _ => 0,
        }
    }

    /// Dispatches a direct touch-screen tap in `426x240` widescreen game coordinates.
    pub fn handle_tap(&mut self, gx: i32, gy: i32) -> bool {
        if *self.world.resource::<Screen>() != Screen::Pause {
            return false;
        }
        let outcome = {
            let mut pause = self.world.resource_mut::<PauseFlow>();
            let Some(menu) = pause.menu_mut() else {
                return false;
            };
            let on_options = menu.tab() == buus_formats::pause_menu::PauseTab::Options;
            let before = menu.options();
            let outcome = buus_fury_pc::pause_screen::handle_pause_tap(menu, gx, gy);
            let sounds = menu.take_sounds();
            let after = menu.options();
            let leaving_options =
                on_options && menu.tab() != buus_formats::pause_menu::PauseTab::Options;
            let pending_supply = menu.pending_supply();
            let pending_equip = menu.pending_equip();
            (
                outcome,
                sounds,
                before,
                after,
                leaving_options,
                pending_supply.is_some() || pending_equip.is_some(),
            )
        };
        let (outcome, sounds, before, after, leaving_options, has_field_action) = outcome;
        let had_sounds = !sounds.is_empty();
        for bank in sounds {
            self.pending_sfx.push(bank as i32);
        }
        if has_field_action {
            let mut pause = self.world.remove_resource::<PauseFlow>();
            if let Some(menu) = pause.as_mut().and_then(PauseFlow::menu_mut) {
                let mut field = self.world.resource_mut::<FieldScene>();
                field.apply_equip(menu);
                field.apply_supply(menu);
            }
            if let Some(p) = pause {
                self.world.insert_resource(p);
            }
        }
        if after != before {
            let mut levels = self.world.remove_resource::<SfxLevel>();
            let mut soundtrack = self.world.remove_resource::<Soundtrack>();
            if let (Some(l), Some(s)) = (levels.as_mut(), soundtrack.as_mut()) {
                buus_fury_pc::menu_screen::apply_volumes(after, l, s);
            }
            if let Some(l) = levels {
                self.world.insert_resource(l);
            }
            if let Some(s) = soundtrack {
                self.world.insert_resource(s);
            }
        }
        let leaves_pause = matches!(
            outcome,
            buus_formats::pause_menu::PauseOutcome::Close
                | buus_formats::pause_menu::PauseOutcome::Sleep
        );
        if leaving_options || leaves_pause {
            let mut menus = self.world.remove_resource::<MenuFlow>();
            let mut store = self.world.remove_resource::<SaveStore>();
            if let (Some(m), Some(s)) = (menus.as_mut(), store.as_mut()) {
                m.save_options(after, s);
            }
            if let Some(m) = menus {
                self.world.insert_resource(m);
            }
            if let Some(s) = store {
                self.world.insert_resource(s);
            }
        }
        match outcome {
            buus_formats::pause_menu::PauseOutcome::Close => {
                self.world.resource_mut::<PauseFlow>().close();
                *self.world.resource_mut::<Screen>() = Screen::Field;
                return true;
            }
            buus_formats::pause_menu::PauseOutcome::Credits => {
                self.world.resource_mut::<CreditsFlow>().open();
                *self.world.resource_mut::<Screen>() = Screen::Credits;
                return true;
            }
            buus_formats::pause_menu::PauseOutcome::Sleep => {
                self.world.resource_mut::<PauseFlow>().close();
                self.world.resource_mut::<SleepFlow>().open();
                *self.world.resource_mut::<Screen>() = Screen::Sleep;
                return true;
            }
            buus_formats::pause_menu::PauseOutcome::Stay => {}
        }
        had_sounds || after != before || has_field_action
    }

    /// Returns the leader's currently selected Ki technique ID (`0..=23`), or `0` when not on Field.
    pub fn active_technique(&self) -> i32 {
        if *self.world.resource::<Screen>() != Screen::Field {
            return 0;
        }
        i32::from(self.world.resource::<FieldScene>().active_technique_id())
    }
}

/// Global handle slot (thread-safe, avoids raw pointer lifetime issues across JNI calls).
static ENGINE: Mutex<Option<AndroidEngine>> = Mutex::new(None);
static LAST_INIT_ERROR: Mutex<String> = Mutex::new(String::new());
static CARVE_PROGRESS_MILLI: AtomicU32 = AtomicU32::new(0);
static CARVE_STATUS_MSG: Mutex<String> = Mutex::new(String::new());

fn set_carve_progress(frac: f32, status: &str) {
    let milli = (frac.clamp(0.0, 1.0) * 1000.0).round() as u32;
    CARVE_PROGRESS_MILLI.store(milli, Ordering::Relaxed);
    if let Ok(mut guard) = CARVE_STATUS_MSG.lock() {
        guard.clear();
        guard.push_str(status);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeLastInitError<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    let msg = LAST_INIT_ERROR
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    env.new_string(msg).unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_MainActivity_nativeCarveProgress(
    _env: JNIEnv,
    _class: JClass,
) -> jni::sys::jfloat {
    (CARVE_PROGRESS_MILLI.load(Ordering::Relaxed) as f32) / 1000.0
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_MainActivity_nativeCarveStatus<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    let msg = CARVE_STATUS_MSG
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    env.new_string(msg).unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeInit(
    mut env: JNIEnv,
    _class: JClass,
    assets_dir: JString,
    save_path: JString,
) -> jlong {
    let Ok(assets) = env.get_string(&assets_dir).map(|s| PathBuf::from(String::from(s))) else {
        return 0;
    };
    let Ok(save) = env.get_string(&save_path).map(|s| PathBuf::from(String::from(s))) else {
        return 0;
    };
    match AndroidEngine::new(assets, save) {
        Ok(engine) => {
            if let Ok(mut err) = LAST_INIT_ERROR.lock() {
                err.clear();
            }
            if let Ok(mut guard) = ENGINE.lock() {
                *guard = Some(engine);
                return 1;
            }
            0
        }
        Err(err) => {
            let msg = format!("{err}");
            eprintln!("[buus-android] nativeInit failed: {msg}");
            if let Ok(mut guard) = LAST_INIT_ERROR.lock() {
                *guard = msg;
            }
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeStep(
    env: JNIEnv,
    _class: JClass,
    _handle: jlong,
    input_bits: jint,
    frame_out: JByteBuffer,
) -> jlong {
    let Ok(ptr) = env.get_direct_buffer_address(&frame_out) else {
        return 0;
    };
    let Ok(cap) = env.get_direct_buffer_capacity(&frame_out) else {
        return 0;
    };
    if ptr.is_null() || cap == 0 {
        return 0;
    }
    // SAFETY: `frame_out` is a valid direct ByteBuffer owned by Kotlin for the duration of this JNI call.
    let slice = unsafe { std::slice::from_raw_parts_mut(ptr, cap) };
    let Ok(mut guard) = ENGINE.lock() else {
        return 0;
    };
    let Some(engine) = guard.as_mut() else {
        return 0;
    };
    let (w, h) = engine.step_into((input_bits & 0xFFFF) as u16, slice);
    ((i64::from(w)) << 16) | i64::from(h)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeTakeMusicWav(
    env: JNIEnv,
    _class: JClass,
    _handle: jlong,
) -> jbyteArray {
    let wav = {
        let Ok(mut guard) = ENGINE.lock() else {
            return std::ptr::null_mut();
        };
        guard.as_mut().and_then(AndroidEngine::take_music_wav)
    };
    match wav {
        Some(bytes) => env
            .byte_array_from_slice(&bytes)
            .map(|a| a.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeDrainSfx<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    _handle: jlong,
) -> JIntArray<'local> {
    let sfx = {
        let Ok(mut guard) = ENGINE.lock() else {
            return JIntArray::default();
        };
        guard
            .as_mut()
            .map(AndroidEngine::take_sfx)
            .unwrap_or_default()
    };
    let Ok(arr) = env.new_int_array(sfx.len() as i32) else {
        return JIntArray::default();
    };
    let _ = env.set_int_array_region(&arr, 0, &sfx);
    arr
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeScreenMode(
    _env: JNIEnv,
    _class: JClass,
    _handle: jlong,
) -> jint {
    let Ok(guard) = ENGINE.lock() else {
        return 0;
    };
    guard.as_ref().map_or(0, AndroidEngine::screen_mode)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeActiveTechnique(
    _env: JNIEnv,
    _class: JClass,
    _handle: jlong,
) -> jint {
    let Ok(guard) = ENGINE.lock() else {
        return 0;
    };
    guard.as_ref().map_or(0, AndroidEngine::active_technique)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeRemasterOptions(
    _env: JNIEnv,
    _class: JClass,
    _handle: jlong,
) -> jint {
    buus_fury_pc::pause_screen::remaster_options_bitmask()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeTakeUpdateRequest(
    _env: JNIEnv,
    _class: JClass,
    _handle: jlong,
) -> jboolean {
    u8::from(buus_fury_pc::updater::take_update_request())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeSetDiscordLinked(
    _env: JNIEnv,
    _class: JClass,
    linked: jboolean,
) {
    buus_fury_pc::net_coop::set_discord_linked(linked != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeTakeCoopAuthRequest(
    _env: JNIEnv,
    _class: JClass,
    _handle: jlong,
) -> jboolean {
    u8::from(buus_fury_pc::net_coop::take_coop_auth_request())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeTap(
    _env: JNIEnv,
    _class: JClass,
    _handle: jlong,
    gx: jint,
    gy: jint,
) -> jboolean {
    let Ok(mut guard) = ENGINE.lock() else {
        return 0;
    };
    let handled = guard
        .as_mut()
        .is_some_and(|engine| engine.handle_tap(gx, gy));
    u8::from(handled)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_BuusNativeBridge_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    _handle: jlong,
) {
    if let Ok(mut guard) = ENGINE.lock() {
        *guard = None;
    }
}

/// Validates a US Buu's Fury `.gba` ROM in memory, carves assets into a verified stored-ZIP
/// Android `.obb` archive, and writes it atomically to `out_obb_path`.
pub fn pack_gba_rom_to_obb(
    rom_bytes: &[u8],
    out_obb_path: &std::path::Path,
) -> Result<String, String> {
    let info = buus_formats::byor_extract::validate_rom_bytes(rom_bytes).map_err(|err| {
        match err {
            buus_formats::byor_extract::ByorError::WrongSize { actual, expected } => format!(
                "That file is {:.1} MB, but a US Buu's Fury .gba cartridge must be {:.0} MB.",
                actual as f64 / (1024.0 * 1024.0),
                expected as f64 / (1024.0 * 1024.0),
            ),
            buus_formats::byor_extract::ByorError::UnsupportedRom { title, code } => format!(
                "That looks like '{}' ({}), not Dragon Ball Z: Buu's Fury (US).",
                if title.is_empty() {
                    "an unknown ROM"
                } else {
                    &title
                },
                if code.is_empty() { "unknown" } else { &code },
            ),
            buus_formats::byor_extract::ByorError::Io(msg) => msg,
        }
    })?;

    set_carve_progress(0.02, "Validating GBA cartridge...");
    let obb_bytes = buus_formats::carver::pack_rom_obb_with_progress(
        rom_bytes,
        &mut |frac, msg| set_carve_progress(frac, msg),
    )
    .map_err(|err| format!("Could not pack cartridge assets: {err}"))?;

    set_carve_progress(0.98, "Verifying packed OBB checksums...");
    buus_formats::carver::verify_stored_obb(&obb_bytes)
        .map_err(|err| format!("Packed cartridge archive failed verification: {err}"))?;

    if let Some(parent) = out_obb_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("Could not create app data folder: {err}"))?;
    }

    let tmp_path = out_obb_path.with_extension("obb.part");
    std::fs::write(&tmp_path, &obb_bytes)
        .map_err(|err| format!("Could not write cartridge data: {err}"))?;
    if let Err(err) = std::fs::rename(&tmp_path, out_obb_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("Could not finalize cartridge data: {err}"));
    }

    Ok(info.game_title)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_buusfury_remaster_MainActivity_nativePackGbaRomToObb<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    rom_bytes: JByteArray<'local>,
    out_obb_path: JString<'local>,
) -> JString<'local> {
    let response = (|| -> Result<String, String> {
        let bytes = env
            .convert_byte_array(&rom_bytes)
            .map_err(|err| format!("Could not read cartridge bytes: {err}"))?;
        let out_path = env
            .get_string(&out_obb_path)
            .map(|s| PathBuf::from(String::from(s)))
            .map_err(|err| format!("Invalid output path: {err}"))?;
        pack_gba_rom_to_obb(&bytes, &out_path)
    })();

    let text = match response {
        Ok(title) => format!("OK:{title}"),
        Err(msg) => format!("ERR:{msg}"),
    };
    env.new_string(text).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_gba_rom_to_obb_validates_and_writes_verified_stored_zip() {
        let out_path = std::env::temp_dir().join("buus_android_jni_pack_test.obb");
        let _ = std::fs::remove_file(&out_path);

        let err_small = pack_gba_rom_to_obb(&[0u8; 1024], &out_path).unwrap_err();
        assert!(err_small.contains("8 MB"), "unexpected error: {err_small}");

        let mut rom = vec![0u8; buus_formats::byor_extract::EXPECTED_ROM_LEN];
        rom[0xA0..0xAC].copy_from_slice(b"OTHERGAME\0\0\0");
        rom[0xAC..0xB0].copy_from_slice(b"XXXX");
        let err_wrong = pack_gba_rom_to_obb(&rom, &out_path).unwrap_err();
        assert!(
            err_wrong.contains("OTHERGAME"),
            "unexpected error: {err_wrong}"
        );

        rom[0xA0..0xAC].copy_from_slice(buus_formats::byor_extract::EXPECTED_GAME_TITLE);
        rom[0xAC..0xB0].copy_from_slice(buus_formats::byor_extract::EXPECTED_GAME_CODE);
        let title = pack_gba_rom_to_obb(&rom, &out_path).expect("packs valid US header ROM");
        assert_eq!(title, "DBZBUUSFURY");

        let written = std::fs::read(&out_path).expect("OBB file written");
        let entries =
            buus_formats::carver::verify_stored_obb(&written).expect("written OBB verifies cleanly");
        assert!(
            entries.iter().any(|e| e.rel_path == "byor_manifest.json"),
            "OBB must include byor_manifest.json"
        );
        let _ = std::fs::remove_file(&out_path);
    }

    #[test]
    fn android_engine_boots_steps_and_renders_widescreen_title_and_audio() {
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut engine = AndroidEngine::new(
            assets,
            PathBuf::from("/tmp/buus_android_unit_test.eep"),
        )
        .expect("android engine initializes");
        let mut buf = vec![0u8; 426 * 240 * 4];
        let (w, h) = engine.step_into(0, &mut buf);
        assert_eq!((w, h), (426, 240), "Title screen must render 16:9 widescreen");
        assert!(buf.iter().any(|&b| b != 0), "Frame buffer must contain rendered pixels");
        let wav = engine.take_music_wav().expect("Title song WAV must render on first call");
        assert!(wav.starts_with(b"RIFF"), "Mastered audio must be a valid WAV");
        assert!(engine.take_music_wav().is_none(), "Unchanged song must return None");
    }

    #[test]
    fn pure_rust_carved_rom_boots_android_engine_end_to_end() {
        let rom_path = PathBuf::from("/Users/fource/bytecats/_zig-rust/gb/dbz.gba");
        if !rom_path.is_file() {
            return; // CI has no ROM (strict BYOR)
        }
        let rom_bytes = std::fs::read(&rom_path).expect("read local US ROM");
        let carved = buus_formats::carver::carve_rom_bundle(&rom_bytes)
            .expect("carve full pure-Rust asset bundle from raw .gba");
        assert!(
            carved.len() > 10_000,
            "expected full asset bundle (>10k files), got {}",
            carved.len()
        );

        let out_dir = std::env::temp_dir().join("logmmo_e2e_pure_carved_assets");
        let _ = std::fs::remove_dir_all(&out_dir);
        for vf in &carved {
            let full = out_dir.join(&vf.rel_path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("create asset dir");
            }
            std::fs::write(&full, &vf.bytes).expect("write carved asset");
        }

        let mut engine = AndroidEngine::new(
            out_dir.clone(),
            std::env::temp_dir().join("logmmo_e2e_pure_carved_save.eep"),
        )
        .expect("AndroidEngine MUST boot 100% from pure-Rust carved .gba assets");
        let mut buf = vec![0u8; 426 * 240 * 4];
        let (w, h) = engine.step_into(0, &mut buf);
        assert_eq!((w, h), (426, 240), "Title screen must render 16:9 widescreen");
        assert!(buf.iter().any(|&b| b != 0), "Frame buffer must contain rendered pixels");
        let wav = engine.take_music_wav().expect("Title song WAV must render from carved audio");
        assert!(wav.starts_with(b"RIFF"), "Mastered audio must be a valid WAV");
        let _ = std::fs::remove_dir_all(&out_dir);
    }
}
