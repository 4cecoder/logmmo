use buus_formats::byor_extract::{
    ByorError, EXPECTED_GAME_CODE, EXPECTED_GAME_TITLE, EXPECTED_ROM_LEN, validate_rom_bytes,
};
use buus_formats::carver::{VirtualFile, carve_byor_manifest, crc32, pack_stored_obb};
use buus_fury_pc::launcher_config::{AspectPreset, HudSkin, LauncherConfig, UpdateChannel};

#[test]
fn byor_validator_accepts_only_us_buus_fury_header() {
    assert!(matches!(
        validate_rom_bytes(&[0u8; 512]),
        Err(ByorError::WrongSize { actual: 512, .. })
    ));

    let mut rom = vec![0u8; EXPECTED_ROM_LEN];
    rom[0xA0..0xAC].copy_from_slice(EXPECTED_GAME_TITLE);
    rom[0xAC..0xB0].copy_from_slice(EXPECTED_GAME_CODE);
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

    let mut rom = vec![0u8; EXPECTED_ROM_LEN];
    rom[0xA0..0xAC].copy_from_slice(EXPECTED_GAME_TITLE);
    rom[0xAC..0xB0].copy_from_slice(EXPECTED_GAME_CODE);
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
}
