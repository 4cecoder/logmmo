use buus_formats::resource::decode_resource;
use buus_formats::rom::Rom;
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 || args.len().is_multiple_of(2) {
        return Err("usage: decode-resource <rom.gba> <gba-address> <output.bin> [<gba-address> <output.bin> ...]".into());
    }
    let rom = Rom::load(Path::new(&args[0]))?;
    let mut failures = Vec::new();
    for resource_args in args[1..].as_chunks::<2>().0 {
        let result = (|| -> Result<usize, Box<dyn Error>> {
            let address = parse_address(&resource_args[0])?;
            let offset = usize::try_from(
                address
                    .checked_sub(0x0800_0000)
                    .ok_or("invalid GBA address")?,
            )?;
            let decoded = decode_resource(rom.bytes.get(offset..).ok_or("address outside ROM")?)?;
            fs::write(&resource_args[1], &decoded)?;
            println!(
                "decoded {} bytes from {address:#010x} to {}",
                decoded.len(),
                resource_args[1]
            );
            Ok(decoded.len())
        })();
        if let Err(error) = result {
            eprintln!("failed to decode {}: {error}", resource_args[0]);
            failures.push(resource_args[0].clone());
        }
    }
    if !failures.is_empty() {
        return Err(format!("failed to decode {} resource(s)", failures.len()).into());
    }
    Ok(())
}

fn parse_address(value: &str) -> Result<u32, Box<dyn Error>> {
    if let Some(hex) = value.strip_prefix("0x") {
        Ok(u32::from_str_radix(hex, 16)?)
    } else {
        Ok(value.parse()?)
    }
}
