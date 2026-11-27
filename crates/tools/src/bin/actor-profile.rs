use buus_formats::actor_profile::resolve_actor_profile;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let rom_path = PathBuf::from(
        args.next()
            .ok_or("usage: actor-profile <rom.gba> <character-type> [observed-profile-address]")?,
    );
    let character_type = args
        .next()
        .ok_or("usage: actor-profile <rom.gba> <character-type> [observed-profile-address]")?
        .parse::<u8>()?;
    let expected_address = args
        .next()
        .map(|value| u32::from_str_radix(value.trim_start_matches("0x"), 16))
        .transpose()?;
    if args.next().is_some() {
        return Err(
            "usage: actor-profile <rom.gba> <character-type> [observed-profile-address]".into(),
        );
    }
    let rom = fs::read(rom_path)?;
    let profile = resolve_actor_profile(&rom, character_type)?;
    println!(
        "character_type={} profile_id={} address={:#010x}",
        profile.character_type, profile.profile_id, profile.address
    );
    if let Some(expected_address) = expected_address {
        if profile.address != expected_address {
            return Err(format!(
                "profile pointer mismatch: ROM resolves {:#010x}, expected {expected_address:#010x}",
                profile.address
            )
            .into());
        }
        println!("observed_pointer_match=true");
    }
    Ok(())
}
