use buus_formats::field_view::{SpriteLibrary, SpritePlacement, draw_sprite_in_viewport};
use buus_formats::png::indexed_png;
use buus_formats::sprite_extract::{
    FIRST_SLOT_OFFSET, ROM_BASE, read_frame, read_profile,
};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

fn put_u32(rom: &mut [u8], offset: usize, value: u32) {
    rom[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn temp_dir(label: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "buus-formats-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create temp test dir");
    path
}

#[test]
fn multi_piece_composite_frame_decodes_king_yemma_96x64() {
    // Matches King Yemma (Profile 153) 96x64 2-piece descriptor: 64x64 left + 32x64 right.
    let mut rom = vec![0u8; 0x3000];
    let desc = 0x200;
    let res0 = 0x400;
    let res1 = 0x1500;
    put_u32(&mut rom, desc, 2);
    rom[desc + 4] = 0;
    rom[desc + 5] = (-64_i8) as u8;
    rom[desc + 6] = 96;
    rom[desc + 7] = 64;

    // Piece 0: (0, -64, 64, 64)
    rom[desc + 8] = 0;
    rom[desc + 9] = (-64_i8) as u8;
    rom[desc + 10] = 64;
    rom[desc + 11] = 64;
    put_u32(&mut rom, desc + 16, ROM_BASE + res0 as u32);

    // Piece 1: (64, -64, 32, 64)
    rom[desc + 20] = 64;
    rom[desc + 21] = (-64_i8) as u8;
    rom[desc + 22] = 32;
    rom[desc + 23] = 64;
    put_u32(&mut rom, desc + 28, ROM_BASE + res1 as u32);

    put_u32(&mut rom, res0, 0);
    put_u32(&mut rom, res0 + 4, 64 * 64);
    rom[res0 + 8..res0 + 8 + 64 * 64].fill(7);

    put_u32(&mut rom, res1, 0);
    put_u32(&mut rom, res1 + 4, 32 * 64);
    rom[res1 + 8..res1 + 8 + 32 * 64].fill(9);

    let (frame, pixels) = read_frame(&rom, ROM_BASE + desc as u32).expect("composite frame");
    assert_eq!((frame.width, frame.height, frame.piece_count), (96, 64, 2));
    assert_eq!(pixels.len(), 96 * 64);
    for row in 0..64 {
        assert!(pixels[row * 96..row * 96 + 64].iter().all(|&c| c == 7));
        assert!(pixels[row * 96 + 64..row * 96 + 96].iter().all(|&c| c == 9));
    }
}

#[test]
fn profile_slot_count_prevents_overrun_into_adjacent_profile() {
    let mut rom = vec![0u8; 0x1000];
    // Single 8x8 frame descriptor at 0x200 + raw 64-byte resource at 0x300.
    put_u32(&mut rom, 0x200, 1);
    rom[0x206] = 8;
    rom[0x207] = 8;
    put_u32(&mut rom, 0x210, ROM_BASE + 0x300);
    put_u32(&mut rom, 0x300, 0);
    put_u32(&mut rom, 0x304, 64);
    rom[0x308..0x348].fill(5);
    // Valid frame table at 0x100.
    put_u32(&mut rom, 0x100, 1);
    put_u32(&mut rom, 0x104, ROM_BASE + 0x200);

    // Profile 153 at 0x400 with slot_count = 1 (ends at 0x458), slot 0 = empty.
    let prof_a = 0x400;
    rom[prof_a] = 1;
    // Adjacent Profile 154 immediately at 0x458 with slot_count = 1, slot 0 = valid table 0x100.
    let prof_b = prof_a + FIRST_SLOT_OFFSET as usize + 4;
    rom[prof_b] = 1;
    put_u32(
        &mut rom,
        prof_b + FIRST_SLOT_OFFSET as usize,
        ROM_BASE + 0x100,
    );

    let a = read_profile(&rom, 153, ROM_BASE + prof_a as u32).expect("profile 153");
    let b = read_profile(&rom, 154, ROM_BASE + prof_b as u32).expect("profile 154");
    assert!(
        a.animations.is_empty(),
        "Profile 153 must not bleed into adjacent Profile 154"
    );
    assert_eq!(b.animations.len(), 1);
    assert_eq!(b.animations[0].slot, 0);
}

#[test]
fn king_yemma_96x64_sprite_renders_behind_desk_in_viewport() {
    let dir = temp_dir("yemma-viewport");
    fs::create_dir_all(dir.join("frames")).unwrap();
    let palette = [[0u8; 3]; 256];
    let pixels = vec![7u8; 96 * 64];
    let png = indexed_png(96, 64, &pixels, &palette, true).unwrap();
    fs::write(dir.join("frames/0859a820.png"), png).unwrap();

    let descriptor = "0200000000c0604000c04040002000c0a49c5908";
    let manifest = serde_json::json!({
        "profiles": [{
            "index": 0,
            "animations": [{
                "slot": 0,
                "table": "0x0859a860",
                "directions": [[
                    {
                        "descriptor": "0x0859a820",
                        "descriptor_bytes": descriptor,
                        "file": "frames/0859a820.png",
                        "width": 96,
                        "height": 64
                    },
                    null,
                    null,
                    null
                ]]
            }]
        }]
    });
    fs::write(
        dir.join("sprites.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let library = SpriteLibrary::load(&dir).unwrap();
    let frame = library.frame(0, 0, 0, 0).unwrap().unwrap();
    assert_eq!((frame.width, frame.height), (96, 64));
    assert_eq!(frame.offset, (0, -64));

    let mut rgba = vec![0u8; 240 * 160 * 4];
    let mut obj_palette = vec![0u8; 512];
    obj_palette[14..16].copy_from_slice(&0x7C1F_u16.to_le_bytes());
    draw_sprite_in_viewport(
        &mut rgba,
        240,
        160,
        &obj_palette,
        SpritePlacement {
            frame: &frame,
            x: 192 - 120,
            y: 280 - 180,
        },
    )
    .unwrap();

    let center = (68 * 240 + 120) * 4;
    assert_eq!(rgba[center + 3], 255);
    let outside = (10 * 240 + 10) * 4;
    assert_eq!(rgba[outside + 3], 0);

    let _ = fs::remove_dir_all(&dir);
}
