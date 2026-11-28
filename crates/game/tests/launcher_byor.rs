use buus_formats::byor_extract::{
    ByorError, EXPECTED_GAME_CODE, EXPECTED_GAME_TITLE, EXPECTED_ROM_LEN, validate_rom_bytes,
};
use buus_formats::carver::{
    OBB_FILENAME, ObbVerifyError, VirtualFile, carve_byor_manifest, carve_rom_bundle, crc32,
    pack_rom_obb, pack_stored_obb, sha1_hex, try_carve_intro_rgba, verify_stored_obb,
};
use buus_formats::rom::{INTRO_PALETTE_ADDRESS, INTRO_PIXEL_BYTES, INTRO_RESOURCE_ADDRESS};
use buus_fury_pc::launcher_config::{AspectPreset, HudSkin, LauncherConfig, UpdateChannel};

fn synthetic_us_rom() -> Vec<u8> {
    let mut rom = vec![0u8; EXPECTED_ROM_LEN];
    rom[0xA0..0xAC].copy_from_slice(EXPECTED_GAME_TITLE);
    rom[0xAC..0xB0].copy_from_slice(EXPECTED_GAME_CODE);
    rom
}

#[test]
fn byor_validator_accepts_only_us_buus_fury_header() {
    assert!(matches!(
        validate_rom_bytes(&[0u8; 512]),
        Err(ByorError::WrongSize { actual: 512, .. })
    ));

    let rom = synthetic_us_rom();
    let ok = validate_rom_bytes(&rom).expect("valid US ROM");
    assert_eq!(ok.game_title, "DBZBUUSFURY");
    assert_eq!(ok.game_code, "BG3E");
}

#[test]
fn launcher_config_round_trips_all_multistep_settings() {
    let dir = std::env::temp_dir().join("logmmo_launcher_cfg_test");
    let path = dir.join("launcher_config.json");
    let mut cfg = LauncherConfig::default();
    cfg.onboarding_completed = true;
    cfg.aspect = AspectPreset::Widescreen16x9;
    cfg.hud_skin = HudSkin::RetinaHd;
    cfg.lcd_scanlines = true;
    cfg.update_channel = UpdateChannel::Stable;
    cfg.save(&path).expect("save config");

    let loaded = LauncherConfig::load(&path);
    assert_eq!(loaded, cfg);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pure_rust_obb_packer_writes_valid_stored_zip_archive() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(
        sha1_hex(b"abc"),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );

    let rom = synthetic_us_rom();
    let mut files = carve_byor_manifest(&rom).expect("valid US ROM");
    files.push(VirtualFile {
        rel_path: "hello.txt".to_string(),
        bytes: b"logmmo-obb".to_vec(),
    });
    let obb = pack_stored_obb(&files);
    assert!(obb.starts_with(b"PK\x03\x04"), "must start with ZIP local header");
    assert!(
        obb.windows(4).any(|w| w == b"PK\x01\x02"),
        "must contain central directory"
    );
    assert!(
        obb.windows(4).any(|w| w == b"PK\x05\x06"),
        "must contain EOCD record"
    );

    let entries = verify_stored_obb(&obb).expect("stored ZIP verification succeeds");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].rel_path, "byor_manifest.json");
    assert_eq!(entries[1].rel_path, "hello.txt");
    assert_eq!(entries[1].crc32, crc32(b"logmmo-obb"));
}

#[test]
fn rom_carver_packs_and_verifies_obb_with_intro_and_manifest() {
    let mut rom = synthetic_us_rom();
    assert_eq!(try_carve_intro_rgba(&rom).unwrap(), None);

    // Populate a valid kind-0 uncompressed title intro resource + BGR555 palette inside ROM.
    let intro_off = (INTRO_RESOURCE_ADDRESS - 0x0800_0000) as usize;
    rom[intro_off..intro_off + 4].copy_from_slice(&0u32.to_le_bytes());
    rom[intro_off + 4..intro_off + 8].copy_from_slice(&(INTRO_PIXEL_BYTES as u32).to_le_bytes());
    rom[intro_off + 8..intro_off + 8 + INTRO_PIXEL_BYTES].fill(1);

    let pal_off = (INTRO_PALETTE_ADDRESS - 0x0800_0000) as usize;
    rom[pal_off + 2..pal_off + 4].copy_from_slice(&0x001Fu16.to_le_bytes());

    let rgba = try_carve_intro_rgba(&rom)
        .expect("valid ROM")
        .expect("intro resource carved");
    assert_eq!(rgba.len(), INTRO_PIXEL_BYTES * 4);
    assert_eq!(&rgba[..4], &[248, 0, 0, 255]);

    let bundle = carve_rom_bundle(&rom).expect("bundle carved");
    assert!(bundle.iter().any(|f| f.rel_path == "byor_manifest.json"));
    assert!(bundle.iter().any(|f| f.rel_path == "title_intro.indexed"));
    assert!(bundle.iter().any(|f| f.rel_path == "title_palette.bgr555"));
    assert!(bundle.iter().any(|f| f.rel_path == "sprites/obj_palette.bgr555"));

    let obb = pack_rom_obb(&rom).expect("OBB packed");
    let verified = verify_stored_obb(&obb).expect("OBB CRC-32 & headers verified");
    assert!(verified.len() >= 4);
    assert_eq!(OBB_FILENAME, "main.10003.com.logmmo.client.obb");

    // Flipping a payload byte inside the OBB must trigger a CRC-32 verification error.
    let mut corrupted = obb.clone();
    let mid = corrupted.len() / 2;
    corrupted[mid] ^= 0xFF;
    assert!(matches!(
        verify_stored_obb(&corrupted),
        Err(ObbVerifyError::CrcMismatch { .. } | ObbVerifyError::BadCentralDirectoryHeader(_))
    ));
}
