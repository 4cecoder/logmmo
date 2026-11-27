use std::error::Error;
use std::fmt::{Display, Formatter};

pub const CHARACTER_TABLE_ADDRESS: u32 = 0x086b_82ec;
pub const CHARACTER_TABLE_ENTRY_SIZE: usize = 24;
pub const CHARACTER_TABLE_PROFILE_ID_OFFSET: usize = 14;
pub const PROFILE_POINTER_TABLE_ADDRESS: u32 = 0x086b_6bdc;
pub const PROFILE_ID_BASE: u16 = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActorProfile {
    pub character_type: u8,
    pub profile_id: u16,
    pub address: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActorProfileError {
    AddressOutsideRom { address: u32, size: usize },
    ProfileIdBeforeBase(u16),
}

impl Display for ActorProfileError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AddressOutsideRom { address, size } => write!(
                formatter,
                "GBA address {address:#010x} ({size} bytes) is outside this ROM"
            ),
            Self::ProfileIdBeforeBase(id) => {
                write!(
                    formatter,
                    "actor profile ID {id} precedes table base {PROFILE_ID_BASE}"
                )
            }
        }
    }
}

impl Error for ActorProfileError {}

pub fn resolve_actor_profile(
    rom: &[u8],
    character_type: u8,
) -> Result<ActorProfile, ActorProfileError> {
    let entry_address = CHARACTER_TABLE_ADDRESS
        .checked_add(u32::from(character_type) * CHARACTER_TABLE_ENTRY_SIZE as u32)
        .ok_or(ActorProfileError::AddressOutsideRom {
            address: CHARACTER_TABLE_ADDRESS,
            size: CHARACTER_TABLE_ENTRY_SIZE,
        })?;
    let entry_offset = rom_offset(rom, entry_address, CHARACTER_TABLE_ENTRY_SIZE)?;
    let profile_id = u16::from_le_bytes(read_array(
        rom,
        entry_offset + CHARACTER_TABLE_PROFILE_ID_OFFSET,
        entry_address,
    )?);
    let profile_index = profile_id
        .checked_sub(PROFILE_ID_BASE)
        .ok_or(ActorProfileError::ProfileIdBeforeBase(profile_id))?;
    let pointer_address = PROFILE_POINTER_TABLE_ADDRESS
        .checked_add(u32::from(profile_index) * 4)
        .ok_or(ActorProfileError::AddressOutsideRom {
            address: PROFILE_POINTER_TABLE_ADDRESS,
            size: 4,
        })?;
    let pointer_offset = rom_offset(rom, pointer_address, 4)?;
    let address = u32::from_le_bytes(read_array(rom, pointer_offset, pointer_address)?);
    rom_offset(rom, address, 1)?;
    Ok(ActorProfile {
        character_type,
        profile_id,
        address,
    })
}

fn read_array<const N: usize>(
    rom: &[u8],
    offset: usize,
    address: u32,
) -> Result<[u8; N], ActorProfileError> {
    rom.get(offset..)
        .and_then(<[u8]>::first_chunk::<N>)
        .copied()
        .ok_or(ActorProfileError::AddressOutsideRom { address, size: N })
}

fn rom_offset(rom: &[u8], address: u32, size: usize) -> Result<usize, ActorProfileError> {
    let offset = address
        .checked_sub(0x0800_0000)
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or(ActorProfileError::AddressOutsideRom { address, size })?;
    let end = offset
        .checked_add(size)
        .ok_or(ActorProfileError::AddressOutsideRom { address, size })?;
    if end > rom.len() {
        return Err(ActorProfileError::AddressOutsideRom { address, size });
    }
    Ok(offset)
}
