use buus_formats::content::ContentBundle;
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 8 {
        return Err("usage: compose-map-component <bundle-dir> <group> <area-id> <selector> <component-index> <offset-x-tiles> <offset-y-tiles> <output.bin>".into());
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
    fs::write(&args[7], &screenblock)?;
    println!(
        "wrote {} byte screen block from map ({group}, {area_id}, {selector}) component {component_index}",
        screenblock.len()
    );
    Ok(())
}
