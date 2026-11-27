use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::resource::{ResourceError, decode_resource};

const HEADER_START: usize = 0xa0;
const HEADER_END: usize = 0xb0;

pub struct Rom {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub title: String,
    pub game_code: String,
}

pub const DEFAULT_ROM_PATH: &str = "targets/dragon_ball_z_buus_fury.gba";
pub const INTRO_RESOURCE_ADDRESS: u32 = 0x0805_5620;
pub const INTRO_PALETTE_ADDRESS: u32 = 0x0805_652c;
pub const INTRO_PIXEL_BYTES: usize = 240 * 160;

impl Rom {
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = fs::read(path)?;
        if bytes.len() < HEADER_END {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "file is too short to contain a GBA cartridge header",
            ));
        }

        let title = header_string(&bytes[HEADER_START..HEADER_START + 12]);
        let game_code = header_string(&bytes[HEADER_START + 12..HEADER_END]);

        Ok(Self {
            path: path.to_owned(),
            bytes,
            title,
            game_code,
        })
    }

    pub fn read_resource(&self, address: u32) -> Result<Vec<u8>, ResourceReadError> {
        let descriptor = self.rom_slice(address, 8)?;
        let size_word = descriptor
            .last_chunk::<4>()
            .ok_or(ResourceReadError::OutOfBounds { address, size: 8 })?;
        let output_size = u32::from_le_bytes(*size_word) as usize;
        let descriptor_size =
            8usize
                .checked_add(output_size)
                .ok_or(ResourceReadError::OutOfBounds {
                    address,
                    size: usize::MAX,
                })?;
        decode_resource(self.rom_slice(address, descriptor_size)?)
            .map_err(ResourceReadError::Decode)
    }

    pub fn rom_slice(&self, address: u32, size: usize) -> Result<&[u8], ResourceReadError> {
        let offset = address
            .checked_sub(0x0800_0000)
            .ok_or(ResourceReadError::OutOfBounds { address, size })? as usize;
        let end = offset
            .checked_add(size)
            .ok_or(ResourceReadError::OutOfBounds { address, size })?;
        self.bytes
            .get(offset..end)
            .ok_or(ResourceReadError::OutOfBounds { address, size })
    }

    pub fn intro_rgba(&self) -> Result<Vec<u8>, IntroAssetError> {
        let pixels = self.read_resource(INTRO_RESOURCE_ADDRESS)?;
        if pixels.len() != INTRO_PIXEL_BYTES {
            return Err(IntroAssetError::PixelSize(pixels.len()));
        }
        let palette = self.rom_slice(INTRO_PALETTE_ADDRESS, 512)?;
        crate::gba::indexed_pixels_to_rgba(&pixels, palette).map_err(IntroAssetError::Palette)
    }
}

#[derive(Debug)]
pub enum ResourceReadError {
    OutOfBounds { address: u32, size: usize },
    Decode(ResourceError),
}

impl std::fmt::Display for ResourceReadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfBounds { address, size } => write!(
                formatter,
                "ROM range {address:#010x}+{size:#x} is out of bounds"
            ),
            Self::Decode(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for ResourceReadError {}

impl From<ResourceReadError> for IntroAssetError {
    fn from(error: ResourceReadError) -> Self {
        Self::Resource(error)
    }
}

#[derive(Debug)]
pub enum IntroAssetError {
    Resource(ResourceReadError),
    PixelSize(usize),
    Palette(crate::gba::IndexedFrameError),
}

impl std::fmt::Display for IntroAssetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resource(error) => std::fmt::Display::fmt(error, formatter),
            Self::PixelSize(size) => write!(
                formatter,
                "intro resource contains {size} pixels, expected {INTRO_PIXEL_BYTES}"
            ),
            Self::Palette(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for IntroAssetError {}

fn header_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}
