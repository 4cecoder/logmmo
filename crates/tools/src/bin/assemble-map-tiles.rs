use buus_formats::content::ContentBundle;
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 5 {
        return Err(
            "usage: assemble-map-tiles <bundle-dir> <group> <area-id> <selector> <output.bin>"
                .into(),
        );
    }

    let group = args[1].parse::<u8>()?;
    let area_id = args[2].parse::<u8>()?;
    let selector = args[3].parse::<u8>()?;
    let bundle = ContentBundle::load(Path::new(&args[0]))?;
    let map = bundle
        .map(group, area_id, selector)
        .ok_or("map not found in content bundle")?;
    let atlas = bundle.assemble_map_tiles(map)?;
    fs::write(&args[4], &atlas.bytes)?;
    println!(
        "assembled {} indexed tiles ({} bytes) to {}",
        atlas.origins.len(),
        atlas.bytes.len(),
        args[4]
    );
    Ok(())
}
