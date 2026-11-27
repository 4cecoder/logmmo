use buus_formats::area::{AreaCatalog, AreaKey};
use buus_formats::resource::decode_resource;
use buus_formats::rom::Rom;
use std::error::Error;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 4 {
        return Err("usage: inspect-area <rom.gba> <group> <id> <selector>".into());
    }

    let rom = Rom::load(Path::new(&args[0]))?;
    let catalog = AreaCatalog::new(&rom.bytes)?;
    let key = AreaKey {
        group: args[1].parse()?,
        id: args[2].parse()?,
    };
    let selector = args[3].parse()?;
    let entry = catalog.find(key)?;
    let map = catalog.map_descriptor(entry, selector)?;
    let layers = catalog.map_layers(map)?;

    println!(
        "area=({}, {}) type={:#04x}",
        key.group,
        key.id,
        entry.entry_type_byte()
    );
    println!("map_descriptor={:#010x}", map.address);
    println!("descriptor_dimensions={:?}", map.dimensions);
    println!("layer_count={}", map.layer_count);
    println!("layer_records={:#010x}", map.layer_records);
    println!("layer_data={:#010x}", map.layer_data);
    println!("render_mode_raw={:#010x}", map.render_mode_raw);
    println!("layer_render_family={:?}", map.layer_render_family());
    println!("auxiliary_data={:#010x}", map.auxiliary_data);
    for (index, layer) in layers.iter().enumerate() {
        println!(
            "layer[{index}]={:#010x} rect_words={:?} resource_ref={:#010x} tile_offset={} field_0x16={:#06x} raw={}",
            layer.address,
            [
                read_u32(&layer.bytes, 0)?,
                read_u32(&layer.bytes, 4)?,
                read_u32(&layer.bytes, 8)?,
                read_u32(&layer.bytes, 12)?,
            ],
            read_u32(&layer.bytes, 16)?,
            read_u16(&layer.bytes, 20)?,
            read_u16(&layer.bytes, 22)?,
            hex(&layer.bytes)
        );
    }
    for (name, address) in [
        ("layer_data", map.layer_data),
        ("resource_a", map.resource_a),
        ("resource_b", map.resource_b),
    ] {
        if address < 0x0800_0000 {
            println!("{name}_resource=non_rom_value:{address:#010x}");
            continue;
        }
        let offset = (address - 0x0800_0000) as usize;
        let packed = rom.bytes.get(offset..).ok_or("resource is outside ROM")?;
        let kind = read_u32(packed, 0)?;
        let declared_size = read_u32(packed, 4)?;
        let decoded = decode_resource(packed)?;
        println!(
            "{name}_resource={address:#010x} type={kind} declared_size={declared_size} decoded_size={}",
            decoded.len()
        );
    }
    println!("resource_a={:#010x}", map.resource_a);
    println!("resource_b={:#010x}", map.resource_b);
    Ok(())
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, &'static str> {
    bytes
        .get(offset..)
        .and_then(<[u8]>::first_chunk::<4>)
        .map(|word| u32::from_le_bytes(*word))
        .ok_or("u32 read past the end of the data")
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, &'static str> {
    bytes
        .get(offset..)
        .and_then(<[u8]>::first_chunk::<2>)
        .map(|half| u16::from_le_bytes(*half))
        .ok_or("u16 read past the end of the data")
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}
