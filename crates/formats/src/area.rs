use std::error::Error;
use std::fmt::{Display, Formatter};

pub const AREA_TABLE_ADDRESS: u32 = 0x0808_e2e0;
pub const AREA_TABLE_COUNT: usize = 0x1c4;
pub const AREA_ENTRY_SIZE: usize = 0x38;
pub const AREA_MAP_POINTERS_OFFSET: usize = 0x2c;
pub const MAP_DESCRIPTOR_SIZE: usize = 0x50;
pub const MAP_LAYER_RECORD_SIZE: usize = 0x18;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AreaKey {
    pub group: u8,
    pub id: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AreaEntry<'a> {
    pub key: AreaKey,
    pub attributes: &'a [u8; AREA_ENTRY_SIZE],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapDescriptor {
    pub address: u32,
    pub dimensions: [u16; 2],
    pub component_entries_raw: [u32; 4],
    pub layer_count: u32,
    pub layer_records: u32,
    pub layer_data: u32,
    pub auxiliary_data: u32,
    pub resource_a: u32,
    pub resource_b: u32,
    pub indexed_tile_stream: u32,
    pub tile_source_table: u32,
    pub render_mode_raw: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayerRenderFamily {
    Primary,
    Alternate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapLayerRecord {
    pub address: u32,
    pub bytes: [u8; MAP_LAYER_RECORD_SIZE],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LayerTaskSeed {
    pub source_address: u32,
    pub raw_words: [u32; 4],
    pub byte_22: u8,
    pub byte_23_enabled: bool,
    pub layer_index: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AreaError {
    AddressOutsideRom { address: u32, size: usize },
    InvalidAreaTable,
    AreaNotFound(AreaKey),
    InvalidMapSelector(u8),
}

impl Display for AreaError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AddressOutsideRom { address, size } => {
                write!(
                    formatter,
                    "GBA address {address:#010x} ({size} bytes) is outside this ROM"
                )
            }
            Self::InvalidAreaTable => write!(formatter, "area-entry table is truncated"),
            Self::AreaNotFound(key) => {
                write!(
                    formatter,
                    "area key ({}, {}) was not found",
                    key.group, key.id
                )
            }
            Self::InvalidMapSelector(selector) => {
                write!(formatter, "map selector {selector} is not one-based")
            }
        }
    }
}

impl Error for AreaError {}

pub struct AreaCatalog<'a> {
    rom: &'a [u8],
}

impl<'a> AreaCatalog<'a> {
    pub fn new(rom: &'a [u8]) -> Result<Self, AreaError> {
        let catalog = Self { rom };
        catalog
            .rom_slice(AREA_TABLE_ADDRESS, AREA_TABLE_COUNT * AREA_ENTRY_SIZE)
            .map_err(|_| AreaError::InvalidAreaTable)?;
        Ok(catalog)
    }

    pub fn find(&self, key: AreaKey) -> Result<AreaEntry<'a>, AreaError> {
        let table = self.rom_slice(AREA_TABLE_ADDRESS, AREA_TABLE_COUNT * AREA_ENTRY_SIZE)?;
        for entry in table.as_chunks::<AREA_ENTRY_SIZE>().0 {
            if entry[0] == key.group && entry[1] == key.id {
                return Ok(AreaEntry {
                    key,
                    attributes: entry,
                });
            }
        }
        Err(AreaError::AreaNotFound(key))
    }

    pub fn map_descriptor(
        &self,
        area: AreaEntry<'_>,
        selector: u8,
    ) -> Result<MapDescriptor, AreaError> {
        if selector == 0 {
            return Err(AreaError::InvalidMapSelector(selector));
        }
        let pointer_table = read_u32(area.attributes, AREA_MAP_POINTERS_OFFSET)?;
        let pointer_address = pointer_table
            .checked_add((selector as u32 - 1) * 4)
            .ok_or(AreaError::InvalidMapSelector(selector))?;
        let descriptor_address = read_u32(self.rom_slice(pointer_address, 4)?, 0)?;
        let descriptor = self.rom_slice(descriptor_address, MAP_DESCRIPTOR_SIZE)?;
        Ok(MapDescriptor {
            address: descriptor_address,
            dimensions: [read_u16(descriptor, 8)?, read_u16(descriptor, 10)?],
            component_entries_raw: [
                read_u32(descriptor, 0x14)?,
                read_u32(descriptor, 0x18)?,
                read_u32(descriptor, 0x1c)?,
                read_u32(descriptor, 0x20)?,
            ],
            layer_count: read_u32(descriptor, 0x24)?,
            layer_records: read_u32(descriptor, 0x28)?,
            layer_data: read_u32(descriptor, 0x2c)?,
            auxiliary_data: read_u32(descriptor, 0x30)?,
            resource_a: read_u32(descriptor, 0x34)?,
            resource_b: read_u32(descriptor, 0x38)?,
            indexed_tile_stream: read_u32(descriptor, 0x48)?,
            tile_source_table: read_u32(descriptor, 0x4c)?,
            render_mode_raw: read_u32(descriptor, 0x3c)?,
        })
    }

    pub fn map_layers(&self, descriptor: MapDescriptor) -> Result<Vec<MapLayerRecord>, AreaError> {
        let count = usize::try_from(descriptor.layer_count)
            .map_err(|_| AreaError::InvalidMapSelector(u8::MAX))?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let data = self.rom_slice(
            descriptor.layer_records,
            count.saturating_mul(MAP_LAYER_RECORD_SIZE),
        )?;
        data.as_chunks::<MAP_LAYER_RECORD_SIZE>()
            .0
            .iter()
            .enumerate()
            .map(|(index, bytes)| {
                let address = descriptor
                    .layer_records
                    .checked_add((index * MAP_LAYER_RECORD_SIZE) as u32)
                    .ok_or(AreaError::InvalidMapSelector(u8::MAX))?;
                let bytes = bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| AreaError::InvalidAreaTable)?;
                Ok(MapLayerRecord { address, bytes })
            })
            .collect()
    }

    pub fn rom_slice(&self, address: u32, size: usize) -> Result<&'a [u8], AreaError> {
        let Some(offset) = address.checked_sub(0x0800_0000) else {
            return Err(AreaError::AddressOutsideRom { address, size });
        };
        let start = offset as usize;
        let end = start
            .checked_add(size)
            .ok_or(AreaError::AddressOutsideRom { address, size })?;
        self.rom
            .get(start..end)
            .ok_or(AreaError::AddressOutsideRom { address, size })
    }
}

impl AreaEntry<'_> {
    pub fn entry_type_byte(&self) -> u8 {
        self.attributes[2]
    }

    pub fn tail_pointer_30(&self) -> u32 {
        // Words of a fixed-size entry: word 12 is 0x30 and word 13 is 0x34.
        u32::from_le_bytes(self.attributes.as_chunks::<4>().0[12])
    }

    pub fn tail_pointer_34(&self) -> u32 {
        u32::from_le_bytes(self.attributes.as_chunks::<4>().0[13])
    }
}

impl MapLayerRecord {
    pub fn task_seed(&self, layer_index: u16) -> LayerTaskSeed {
        let words = self.bytes.as_chunks::<4>().0;
        let raw_words = std::array::from_fn(|index| u32::from_le_bytes(words[index]));
        LayerTaskSeed {
            source_address: self.address,
            raw_words,
            byte_22: self.bytes[22],
            byte_23_enabled: self.bytes[23] != 0,
            layer_index,
        }
    }
}

impl MapDescriptor {
    pub fn layer_render_family(&self) -> LayerRenderFamily {
        if self.render_mode_raw != 0 {
            LayerRenderFamily::Primary
        } else {
            LayerRenderFamily::Alternate
        }
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, AreaError> {
    let Some(value) = bytes.get(offset..offset + 2) else {
        return Err(AreaError::InvalidAreaTable);
    };
    Ok(u16::from_le_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, AreaError> {
    let Some(value) = bytes.get(offset..offset + 4) else {
        return Err(AreaError::InvalidAreaTable);
    };
    Ok(u32::from_le_bytes(
        value.try_into().map_err(|_| AreaError::InvalidAreaTable)?,
    ))
}
