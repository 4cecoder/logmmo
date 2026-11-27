use buus_formats::resource::decode_resource;
use buus_formats::rom::Rom;
use std::error::Error;
use std::fs;
use std::path::Path;

const TILES_PER_ROW: usize = 16;
const TILE_SIDE: usize = 8;
const ATLAS_SIDE: usize = TILES_PER_ROW * TILE_SIDE;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 3 {
        return Err("usage: resource-atlas <rom.gba> <gba-address> <output.ppm>".into());
    }
    let rom = Rom::load(Path::new(&args[0]))?;
    let address = parse_address(&args[1])?;
    let offset = usize::try_from(
        address
            .checked_sub(0x0800_0000)
            .ok_or("invalid GBA address")?,
    )?;
    let resource = decode_resource(rom.bytes.get(offset..).ok_or("address outside ROM")?)?;
    let pixels = render_indexed_tiles(&resource);
    let mut ppm = format!("P6\n{ATLAS_SIDE} {ATLAS_SIDE}\n255\n").into_bytes();
    ppm.extend_from_slice(&pixels);
    fs::write(&args[2], ppm)?;
    println!(
        "wrote {} indexed 4bpp tiles to {}",
        resource.len() / 32,
        args[2]
    );
    Ok(())
}

fn parse_address(value: &str) -> Result<u32, Box<dyn Error>> {
    if let Some(hex) = value.strip_prefix("0x") {
        Ok(u32::from_str_radix(hex, 16)?)
    } else {
        Ok(value.parse()?)
    }
}

fn render_indexed_tiles(bytes: &[u8]) -> Vec<u8> {
    let mut pixels = vec![0; ATLAS_SIDE * ATLAS_SIDE * 3];
    for (byte_index, byte) in bytes.iter().copied().enumerate() {
        let tile = byte_index / 32;
        let packed_index = byte_index % 32;
        let tile_x = tile % TILES_PER_ROW * TILE_SIDE;
        let tile_y = tile / TILES_PER_ROW * TILE_SIDE;
        let pixel_base = packed_index * 2;
        for (pixel_offset, color_index) in [byte & 0x0f, byte >> 4].into_iter().enumerate() {
            let pixel = pixel_base + pixel_offset;
            let x = tile_x + pixel % TILE_SIDE;
            let y = tile_y + pixel / TILE_SIDE;
            let shade = color_index * 17;
            let index = (y * ATLAS_SIDE + x) * 3;
            pixels[index..index + 3].fill(shade);
        }
    }
    pixels
}
