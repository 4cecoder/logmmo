use buus_formats::content::ContentBundle;
use buus_formats::map_render::{MAP_SIDE_PIXELS, render_screenblock_rgb};
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 8 {
        return Err("usage: render-map-component <bundle-dir> <group> <area-id> <selector> <component-index> <offset-x-tiles> <offset-y-tiles> <output.ppm>".into());
    }
    let group = args[1].parse::<u8>()?;
    let area_id = args[2].parse::<u8>()?;
    let selector = args[3].parse::<u8>()?;
    let component_index = args[4].parse::<usize>()?;
    let offset_x_tiles = args[5].parse::<u8>()?;
    let offset_y_tiles = args[6].parse::<u8>()?;
    let bundle = ContentBundle::load(Path::new(&args[0]))?;
    let map = bundle
        .map(group, area_id, selector)
        .ok_or("map not found in content bundle")?;
    let screenblock =
        bundle.compose_component_window(map, component_index, offset_x_tiles, offset_y_tiles)?;
    let atlas = bundle.assemble_map_tiles(map)?;
    let palette = bundle.bg_palette().ok_or("BG palette is not loaded")?;
    let pixels = render_screenblock_rgb(&screenblock, &atlas.bytes, palette)?;
    let mut ppm = format!("P6\n{MAP_SIDE_PIXELS} {MAP_SIDE_PIXELS}\n255\n").into_bytes();
    ppm.extend_from_slice(&pixels);
    fs::write(&args[7], ppm)?;
    println!(
        "rendered {MAP_SIDE_PIXELS}x{MAP_SIDE_PIXELS} ROM map component {component_index} from {} indexed tiles to {}",
        atlas.origins.len(),
        args[7]
    );
    Ok(())
}
