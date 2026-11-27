use buus_formats::content::ContentBundle;
use std::error::Error;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 1 {
        return Err("usage: content-info <content-bundle-directory>".into());
    }
    let bundle = ContentBundle::load(Path::new(&args[0]))?;
    let decoded_bytes = bundle
        .manifest
        .resources
        .iter()
        .filter(|resource| bundle.resource(resource.address).is_some())
        .map(|resource| resource.decoded_size.unwrap_or(resource.output_size))
        .sum::<usize>();
    println!("rom={}", bundle.manifest.rom.file_name);
    println!("area_maps={}", bundle.manifest.maps.len());
    println!("areas={}", bundle.manifest.areas.len());
    println!(
        "area_object_records={}",
        bundle
            .manifest
            .areas
            .iter()
            .flat_map(|area| &area.lists)
            .map(|list| list.entries.len())
            .sum::<usize>()
    );
    println!("resources={}", bundle.manifest.resources.len());
    println!("loaded_resources={}", bundle.loaded_resource_count());
    println!(
        "bg_palette_bytes={}",
        bundle.bg_palette().map_or(0, <[u8]>::len)
    );
    println!(
        "obj_palette_bytes={}",
        bundle.obj_palette().map_or(0, <[u8]>::len)
    );
    println!("decoded_bytes={decoded_bytes}");
    Ok(())
}
