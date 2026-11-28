use buus_formats::content::ContentBundle;
use buus_formats::png::{bgr555_palette, indexed_png};
use buus_formats::resource::decode_resource;
use buus_formats::rom::Rom;
use std::error::Error;
use std::fs;
use std::path::Path;

const WORLD_MAP_COMP2_ADDR: usize = 137_019_136 - 0x0800_0000;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        return Err("usage: extract-world-map <rom.gba> <output-world-map-ground.bin> [assets/content] [preview.png]".into());
    }
    let rom = Rom::load(Path::new(&args[0]))?;
    let w = rom.bytes[WORLD_MAP_COMP2_ADDR + 4] as usize;
    let h = rom.bytes[WORLD_MAP_COMP2_ADDR + 5] as usize;
    assert_eq!((w, h), (14, 10), "expected 14x10 World Map nine_slot_grid");
    let count = w * h;
    let mut grid = vec![0u8; w * 32 * h * 32];
    let mut max_tile = 0u8;
    for idx in 0..count {
        let ptr_off = WORLD_MAP_COMP2_ADDR + 8 + idx * 4;
        let ptr = u32::from_le_bytes(rom.bytes[ptr_off..ptr_off + 4].try_into()?) as usize;
        if ptr < 0x0800_0000 {
            continue;
        }
        let decoded = decode_resource(&rom.bytes[ptr - 0x0800_0000..])?;
        let cx = idx % w;
        let cy = idx / w;
        for ty in 0..32usize {
            for tx in 0..32usize {
                let tile = decoded.get(ty * 32 + tx).copied().unwrap_or(0);
                max_tile = max_tile.max(tile);
                let gx = cx * 32 + tx;
                let gy = cy * 32 + ty;
                grid[gy * (w * 32) + gx] = tile;
            }
        }
    }
    fs::write(&args[1], &grid)?;
    println!(
        "Extracted {}x{} World Map ground ({} bytes, max_tile={}) -> {}",
        w * 32,
        h * 32,
        grid.len(),
        max_tile,
        args[1]
    );

    if args.len() >= 4 {
        let bundle = ContentBundle::load(Path::new(&args[2]))?;
        let map = bundle.map(0, 50, 1).ok_or("missing map (0, 50, 1)")?;
        let atlas = bundle.assemble_map_tiles_cached(map)?;
        let palette = bundle.bg_palette().ok_or("missing BG palette")?;
        println!(
            "Map (0,50,1) atlas bytes={} ({} 64-byte 8bpp tiles, {} 32-byte 4bpp tiles)",
            atlas.bytes.len(),
            atlas.bytes.len() / 64,
            atlas.bytes.len() / 32
        );
        // Render 426x240 centered on Satan City (2512, 1128) assuming 8bpp 64-byte affine tiles.
        let vw = 426usize;
        let vh = 240usize;
        let cam_x = 2512i32 - (vw as i32 / 2);
        let cam_y = 1128i32 - (vh as i32 / 2);
        let mut indices = vec![0u8; vw * vh];
        for sy in 0..vh {
            let wy = cam_y + sy as i32;
            if !(0..(h * 256) as i32).contains(&wy) {
                continue;
            }
            let ty = (wy as usize) / 8;
            let py = (wy as usize) % 8;
            for sx in 0..vw {
                let wx = cam_x + sx as i32;
                if !(0..(w * 256) as i32).contains(&wx) {
                    continue;
                }
                let tx = (wx as usize) / 8;
                let px = (wx as usize) % 8;
                let tile_idx = grid[ty * (w * 32) + tx] as usize;
                let tile_off = tile_idx * 64 + py * 8 + px;
                indices[sy * vw + sx] = atlas.bytes.get(tile_off).copied().unwrap_or(0);
            }
        }
        let pal_rgb = bgr555_palette(palette);
        let png = indexed_png(vw as u32, vh as u32, &indices, &pal_rgb, false)?;
        fs::write(&args[3], png)?;
        println!("Wrote preview PNG -> {}", args[3]);
    }
    Ok(())
}
