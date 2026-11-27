//! Finds every resource in a ROM image by following pointers.
//!
//! A resource is a `decode_resource` descriptor: a kind word (0 raw, 1 or 2 packed), an output size,
//! then the data. Tables in the ROM refer to resources by absolute GBA address, so every aligned word
//! that points into the ROM at a well-formed descriptor that decodes to exactly its declared size is a
//! resource. This is an analysis tool: the game itself never reads the ROM.

use std::collections::BTreeMap;

use crate::resource::decode_resource;

pub const ROM_BASE: u32 = 0x0800_0000;
const MAX_RAW_KIND: u32 = 2;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceHit {
    /// GBA address of the descriptor.
    pub address: u32,
    /// Descriptor kind: 0 raw, 1 or 2 packed.
    pub kind: u32,
    /// Decoded size in bytes.
    pub size: usize,
    /// GBA addresses of the words that point at this descriptor, ascending.
    pub references: Vec<u32>,
}

/// Scans `rom` for pointers to valid resource descriptors no larger than `max_size` decoded bytes.
/// Hits are returned in address order.
#[must_use]
pub fn scan_resources(rom: &[u8], max_size: usize) -> Vec<ResourceHit> {
    let mut references: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (index, word) in rom.as_chunks::<4>().0.iter().enumerate() {
        let value = u32::from_le_bytes(*word);
        let Some(offset) = rom_offset(value, rom.len()) else {
            continue;
        };
        if offset % 4 != 0 {
            continue;
        }
        let Some(source) = u32::try_from(index * 4)
            .ok()
            .and_then(|offset| ROM_BASE.checked_add(offset))
        else {
            continue;
        };
        references.entry(value).or_default().push(source);
    }

    references
        .into_iter()
        .filter_map(|(address, references)| {
            let offset = rom_offset(address, rom.len())?;
            let descriptor = rom.get(offset..)?;
            let (kind, size) = descriptor_header(descriptor)?;
            if kind > MAX_RAW_KIND || size == 0 || size > max_size {
                return None;
            }
            let decoded = decode_resource(descriptor).ok()?;
            (decoded.len() == size).then_some(ResourceHit {
                address,
                kind,
                size,
                references,
            })
        })
        .collect()
}

fn rom_offset(address: u32, rom_len: usize) -> Option<usize> {
    let offset = usize::try_from(address.checked_sub(ROM_BASE)?).ok()?;
    (offset < rom_len).then_some(offset)
}

fn descriptor_header(descriptor: &[u8]) -> Option<(u32, usize)> {
    let kind = u32::from_le_bytes(descriptor.get(0..4)?.try_into().ok()?);
    let size = u32::from_le_bytes(descriptor.get(4..8)?.try_into().ok()?);
    Some((kind, usize::try_from(size).ok()?))
}

#[cfg(test)]
mod tests {
    use super::{ROM_BASE, ResourceHit, scan_resources};

    fn put_u32(rom: &mut [u8], offset: usize, value: u32) {
        rom[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn finds_a_raw_resource_through_every_pointer_to_it() {
        let mut rom = vec![0xff; 0x400];
        put_u32(&mut rom, 0x200, 0);
        put_u32(&mut rom, 0x204, 16);
        rom[0x208..0x218].fill(7);
        put_u32(&mut rom, 0x010, ROM_BASE + 0x200);
        put_u32(&mut rom, 0x100, ROM_BASE + 0x200);

        assert_eq!(
            scan_resources(&rom, 0x1000),
            [ResourceHit {
                address: ROM_BASE + 0x200,
                kind: 0,
                size: 16,
                references: vec![ROM_BASE + 0x010, ROM_BASE + 0x100],
            }]
        );
    }

    #[test]
    fn rejects_unknown_kinds_oversized_truncated_and_unaligned_targets() {
        let mut rom = vec![0; 0x400];
        // Unknown kind.
        put_u32(&mut rom, 0x200, 9);
        put_u32(&mut rom, 0x204, 4);
        put_u32(&mut rom, 0x000, ROM_BASE + 0x200);
        // Larger than the size limit.
        put_u32(&mut rom, 0x220, 0);
        put_u32(&mut rom, 0x224, 0x2000);
        put_u32(&mut rom, 0x004, ROM_BASE + 0x220);
        // Raw data that runs past the end of the ROM.
        put_u32(&mut rom, 0x3f0, 0);
        put_u32(&mut rom, 0x3f4, 0x100);
        put_u32(&mut rom, 0x008, ROM_BASE + 0x3f0);
        // Unaligned target.
        put_u32(&mut rom, 0x00c, ROM_BASE + 0x302);
        // Outside the ROM.
        put_u32(&mut rom, 0x010, ROM_BASE + 0x1000);

        assert_eq!(scan_resources(&rom, 0x1000), []);
    }

    #[test]
    fn ignores_zero_sized_descriptors() {
        let mut rom = vec![0; 0x100];
        put_u32(&mut rom, 0x80, 0);
        put_u32(&mut rom, 0x84, 0);
        put_u32(&mut rom, 0x00, ROM_BASE + 0x80);

        assert_eq!(scan_resources(&rom, 0x1000), []);
    }
}
