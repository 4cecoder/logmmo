use buus_formats::png::{bgr555_palette, indexed_png};
use buus_formats::rom::Rom;
use buus_formats::sprite_extract::{OBJ_PALETTE, read_frame, read_profiles};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: extract-sprites <rom.gba> <output-dir>".into());
    }
    let rom = Rom::load(Path::new(&args[0]))?;
    let out = Path::new(&args[1]);
    fs::create_dir_all(out.join("frames"))?;

    let palette = bgr555_palette(rom.rom_slice(OBJ_PALETTE, 512)?);
    fs::write(
        out.join("obj_palette.bgr555"),
        rom.rom_slice(OBJ_PALETTE, 512)?,
    )?;
    let profiles = read_profiles(&rom.bytes);

    let mut written = BTreeSet::new();
    let mut manifest_profiles = Vec::new();
    for profile in &profiles {
        let mut animations = Vec::new();
        for animation in &profile.animations {
            let mut directions = Vec::new();
            for row in &animation.frames {
                let mut frames = Vec::new();
                for frame in row {
                    let Some(frame) = frame else {
                        frames.push(Value::Null);
                        continue;
                    };
                    let (cache_key, file) = if frame.piece_count > 1 {
                        (
                            (true, frame.descriptor),
                            format!("frames/{:08x}.png", frame.descriptor),
                        )
                    } else {
                        (
                            (false, frame.resource),
                            format!("frames/{:08x}.png", frame.resource),
                        )
                    };
                    if written.insert(cache_key) {
                        let (_, pixels) = read_frame(&rom.bytes, frame.descriptor)
                            .ok_or("frame stopped decoding between passes")?;
                        let png = indexed_png(
                            u32::from(frame.width),
                            u32::from(frame.height),
                            &pixels,
                            &palette,
                            true,
                        )?;
                        fs::write(out.join(&file), png)?;
                    }
                    frames.push(json!({
                        "file": file,
                        "width": frame.width,
                        "height": frame.height,
                        "descriptor": format!("{:#010x}", frame.descriptor),
                        "descriptor_bytes": hex(&frame.descriptor_bytes),
                    }));
                }
                directions.push(Value::Array(frames));
            }
            animations.push(json!({
                "slot": animation.slot,
                "table": format!("{:#010x}", animation.table),
                "directions": directions,
            }));
        }
        let mut entry = json!({
            "index": profile.index,
            "address": format!("{:#010x}", profile.address),
            "animations": animations,
        });
        if let Some(remap) = &profile.palette_remap {
            entry["palette_remap"] = json!(remap);
        }
        manifest_profiles.push(entry);
    }

    let animation_count: usize = profiles
        .iter()
        .map(|profile| profile.animations.len())
        .sum();
    let manifest = json!({
        "source": "Dragon Ball Z: Buu's Fury (GBA); extracted by extract-sprites",
        "palette": "obj_palette.bgr555 (global OBJ palette, also baked into each PNG; index 0 is transparent)",
        "pixel_format": "8-bit indexed PNG; descriptor_bytes keep the original 20-byte frame descriptor",
        "profiles": manifest_profiles,
    });
    fs::write(out.join("sprites.json"), serde_json::to_string(&manifest)?)?;
    println!(
        "{} profiles, {} animations, {} distinct frames -> {}",
        profiles.len(),
        animation_count,
        written.len(),
        out.display()
    );
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
