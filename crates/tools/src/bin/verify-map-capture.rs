use buus_formats::content::ContentBundle;
use buus_formats::map_chunk::MAP_CHUNK_BYTES;
use buus_formats::vram_parity::verify_vram_region;
use std::error::Error;
use std::fs;
use std::path::Path;

const COMPONENT_MAP_BASE: usize = 0xe000;

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.len() != 6 && args.len() != 8 {
        return Err("usage: verify-map-capture <bundle-dir> <group> <area-id> <selector> <component-index> <vram.bin> [offset-x-tiles offset-y-tiles]".into());
    }
    let group = args[1].parse::<u8>()?;
    let area_id = args[2].parse::<u8>()?;
    let selector = args[3].parse::<u8>()?;
    let component = args[4].parse::<usize>()?;
    let offset_x = args.get(6).map_or(Ok(0), |value| value.parse::<u8>())?;
    let offset_y = args.get(7).map_or(Ok(0), |value| value.parse::<u8>())?;
    let bundle = ContentBundle::load(Path::new(&args[0]))?;
    let map = bundle
        .map(group, area_id, selector)
        .ok_or("map not found in ROM content bundle")?;
    let atlas = bundle.assemble_map_tiles(map)?;
    let screenblock = bundle.compose_component_window(map, component, offset_x, offset_y)?;
    if screenblock.len() != MAP_CHUNK_BYTES {
        return Err("composed screenblock has an unexpected size".into());
    }
    let capture = fs::read(&args[5])?;
    let screenblock_offset = COMPONENT_MAP_BASE + component * MAP_CHUNK_BYTES;
    verify_vram_region(&capture, 0, &atlas.bytes)?;
    verify_vram_region(&capture, screenblock_offset, &screenblock)?;
    println!(
        "exact VRAM parity: {} atlas bytes at 0x06000000; {} screenblock bytes at {:#010x}",
        atlas.bytes.len(),
        screenblock.len(),
        0x0600_0000 + screenblock_offset as u32
    );
    Ok(())
}
