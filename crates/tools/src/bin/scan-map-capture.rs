use buus_formats::content::ContentBundle;
use buus_formats::map_chunk::MAP_CHUNK_BYTES;
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.len() != 6 {
        return Err("usage: scan-map-capture <bundle-dir> <group> <area-id> <selector> <vram.bin> <capture.txt>".into());
    }
    let group = args[1].parse::<u8>()?;
    let area_id = args[2].parse::<u8>()?;
    let selector = args[3].parse::<u8>()?;
    let vram = fs::read(&args[4])?;
    let capture = fs::read_to_string(&args[5])?;
    let controls = parse_array(&capture, "bgcnt")?;
    if controls.len() != 4 {
        return Err("capture must contain four BG control values".into());
    }
    let bundle = ContentBundle::load(Path::new(&args[0]))?;
    let map = bundle
        .map(group, area_id, selector)
        .ok_or("map not found in ROM content bundle")?;

    println!("BG screenblock candidate matches for map ({group}, {area_id}, {selector}):");
    for (bg, control) in controls.iter().enumerate() {
        let screen_base = ((control >> 8) & 0x1f) as usize;
        let screen_offset = screen_base * MAP_CHUNK_BYTES;
        let Some(target) = vram.get(screen_offset..screen_offset + MAP_CHUNK_BYTES) else {
            println!("BG{bg}: screenblock {screen_base} is outside captured VRAM");
            continue;
        };
        let mut candidates = Vec::new();
        for component in 0..4 {
            let Ok([grid_width, grid_height]) = bundle.resource_grid_dimensions(map, component)
            else {
                continue;
            };
            for y in 0..usize::from(grid_height) * 32 {
                for x in 0..usize::from(grid_width) * 32 {
                    let Ok(screenblock) = bundle.compose_resource_grid_window(map, component, x, y)
                    else {
                        continue;
                    };
                    let (target_entries, _) = target.as_chunks::<2>();
                    let (screenblock_entries, _) = screenblock.as_chunks::<2>();
                    let matches = target_entries
                        .iter()
                        .zip(screenblock_entries)
                        .filter(|(left, right)| left == right)
                        .count();
                    candidates.push((matches, component, x, y));
                }
            }
        }
        candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
        if candidates.is_empty() {
            println!("BG{bg} screenblock {screen_base}: no decoded resource-grid candidates");
            continue;
        }
        let best = candidates[0];
        let tied_best = candidates
            .iter()
            .take_while(|candidate| candidate.0 == best.0)
            .count();
        println!(
            "BG{bg} screenblock {screen_base}: best component {} at tile ({}, {}), {}/{} matching 16-bit entries, {tied_best} tied windows{}",
            best.1,
            best.2,
            best.3,
            best.0,
            MAP_CHUNK_BYTES / 2,
            if best.0 == MAP_CHUNK_BYTES / 2 {
                " [EXACT]"
            } else {
                ""
            }
        );
    }
    Ok(())
}

fn parse_array(text: &str, key: &str) -> Result<Vec<u32>, Box<dyn Error>> {
    let start = text
        .find(&format!("{key}=["))
        .ok_or_else(|| format!("capture is missing {key}"))?
        + key.len()
        + 2;
    let end = text[start..]
        .find(']')
        .map(|offset| start + offset)
        .ok_or_else(|| format!("capture has an unterminated {key} array"))?;
    text[start..end]
        .split(',')
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            let value = value.trim();
            Ok(if let Some(hex) = value.strip_prefix("0x") {
                u32::from_str_radix(hex, 16)?
            } else {
                value.parse()?
            })
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()
}
