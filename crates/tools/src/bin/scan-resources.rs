use buus_formats::resource_scan::scan_resources;
use buus_formats::rom::Rom;
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const DEFAULT_MAX_SIZE: usize = 0x4_0000;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 && args.len() != 3 {
        return Err("usage: scan-resources <rom.gba> <output.csv> [max-decoded-bytes]".into());
    }
    let max_size = match args.get(2) {
        Some(value) => value.parse()?,
        None => DEFAULT_MAX_SIZE,
    };
    let rom = Rom::load(Path::new(&args[0]))?;
    let hits = scan_resources(&rom.bytes, max_size);

    let mut csv = String::from("address,kind,size,references,first_reference\n");
    for hit in &hits {
        let first = hit.references.first().copied().unwrap_or_default();
        writeln!(
            csv,
            "{:#010x},{},{},{},{first:#010x}",
            hit.address,
            hit.kind,
            hit.size,
            hit.references.len()
        )?;
    }
    fs::write(&args[1], csv)?;
    let raw = hits.iter().filter(|hit| hit.kind == 0).count();
    println!(
        "{} resources ({} raw, {} packed), {} decoded bytes -> {}",
        hits.len(),
        raw,
        hits.len() - raw,
        hits.iter().map(|hit| hit.size).sum::<usize>(),
        args[1]
    );
    Ok(())
}
