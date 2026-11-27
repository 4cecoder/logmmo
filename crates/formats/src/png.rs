//! Minimal PNG writer for indexed-colour images, so extracted graphics keep their original palette
//! indexes and stay editable. Image data is stored uncompressed (deflate "stored" blocks).

use std::error::Error;
use std::fmt::{Display, Formatter};

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const MAX_STORED_BLOCK: usize = 0xFFFF;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PngError {
    EmptyImage,
    PixelCount { expected: usize, actual: usize },
    PaletteSize(usize),
    IndexOutsidePalette { index: u8, palette: usize },
}

impl Display for PngError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyImage => write!(formatter, "image has no pixels"),
            Self::PixelCount { expected, actual } => {
                write!(formatter, "expected {expected} pixels, got {actual}")
            }
            Self::PaletteSize(size) => write!(formatter, "palette has {size} colours (1..=256)"),
            Self::IndexOutsidePalette { index, palette } => {
                write!(
                    formatter,
                    "pixel index {index} is outside a {palette}-colour palette"
                )
            }
        }
    }
}

impl Error for PngError {}

/// Encodes an 8-bit indexed image. When `transparent_zero` is set, index 0 is fully transparent
/// (as colour 0 is on the GBA's sprite layer).
///
/// # Errors
/// Fails on an empty image, a pixel count that does not match the size, a palette outside
/// 1..=256 colours, or a pixel index outside the palette.
pub fn indexed_png(
    width: u32,
    height: u32,
    pixels: &[u8],
    palette: &[[u8; 3]],
    transparent_zero: bool,
) -> Result<Vec<u8>, PngError> {
    let row = usize::try_from(width).map_err(|_| PngError::EmptyImage)?;
    let rows = usize::try_from(height).map_err(|_| PngError::EmptyImage)?;
    if row == 0 || rows == 0 {
        return Err(PngError::EmptyImage);
    }
    let expected = row * rows;
    if pixels.len() != expected {
        return Err(PngError::PixelCount {
            expected,
            actual: pixels.len(),
        });
    }
    if palette.is_empty() || palette.len() > 256 {
        return Err(PngError::PaletteSize(palette.len()));
    }
    if let Some(&index) = pixels
        .iter()
        .find(|&&index| usize::from(index) >= palette.len())
    {
        return Err(PngError::IndexOutsidePalette {
            index,
            palette: palette.len(),
        });
    }

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 3, 0, 0, 0]);

    let mut raw = Vec::with_capacity(expected + rows);
    for line in pixels.chunks(row) {
        raw.push(0);
        raw.extend_from_slice(line);
    }

    let mut png = Vec::new();
    png.extend_from_slice(&SIGNATURE);
    write_chunk(&mut png, *b"IHDR", &header);
    write_chunk(&mut png, *b"PLTE", palette.as_flattened());
    if transparent_zero {
        write_chunk(&mut png, *b"tRNS", &[0]);
    }
    write_chunk(&mut png, *b"IDAT", &zlib_stored(&raw));
    write_chunk(&mut png, *b"IEND", &[]);
    Ok(png)
}

/// Converts a GBA BGR555 palette (little-endian halfwords) to 8-bit RGB.
#[must_use]
pub fn bgr555_palette(bytes: &[u8]) -> Vec<[u8; 3]> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let colour = u16::from_le_bytes(*pair);
            let expand = |value: u16| -> u8 {
                let five = u8::try_from(value & 0x1F).unwrap_or_default();
                (five << 3) | (five >> 2)
            };
            [expand(colour), expand(colour >> 5), expand(colour >> 10)]
        })
        .collect()
}

/// An 8-bit indexed PNG decoded back to its colour indexes, one byte per pixel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedIndexedPng {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Why [`decode_indexed_png`] rejected its input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PngDecodeError {
    BadSignature,
    Truncated,
    BadChecksum([u8; 4]),
    Malformed(&'static str),
    Unsupported(&'static str),
}

impl Display for PngDecodeError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSignature => write!(formatter, "not a PNG file"),
            Self::Truncated => write!(formatter, "PNG data ends early"),
            Self::BadChecksum(kind) => write!(
                formatter,
                "PNG {} chunk fails its CRC",
                String::from_utf8_lossy(kind)
            ),
            Self::Malformed(reason) => write!(formatter, "malformed PNG: {reason}"),
            Self::Unsupported(feature) => write!(formatter, "unsupported PNG feature: {feature}"),
        }
    }
}

impl Error for PngDecodeError {}

/// Decodes the form that [`indexed_png`] writes: 8-bit indexed colour, no interlacing, filter
/// type 0 on every row, and a zlib stream made only of stored (uncompressed) deflate blocks.
/// Palette and transparency chunks are skipped; the caller already owns the palette.
///
/// # Errors
/// Fails on a bad signature, a truncated stream, a failed chunk CRC or Adler-32 check, a
/// malformed header or stream, or any PNG feature outside the writer's form (compressed blocks,
/// other bit depths, interlacing, non-zero row filters).
pub fn decode_indexed_png(bytes: &[u8]) -> Result<DecodedIndexedPng, PngDecodeError> {
    let mut cursor = bytes
        .strip_prefix(&SIGNATURE)
        .ok_or(PngDecodeError::BadSignature)?;
    let mut header: Option<(u32, u32)> = None;
    let mut zlib = Vec::new();
    loop {
        let length = usize::try_from(be_u32(cursor)?)
            .map_err(|_| PngDecodeError::Malformed("chunk length"))?;
        let chunk = cursor.get(4..).ok_or(PngDecodeError::Truncated)?;
        let kind: [u8; 4] = *chunk.first_chunk::<4>().ok_or(PngDecodeError::Truncated)?;
        let body = chunk.get(4..4 + length).ok_or(PngDecodeError::Truncated)?;
        let stored_crc = be_u32(chunk.get(4 + length..).ok_or(PngDecodeError::Truncated)?)?;
        let covered = chunk.get(..4 + length).ok_or(PngDecodeError::Truncated)?;
        if crc32(covered) != stored_crc {
            return Err(PngDecodeError::BadChecksum(kind));
        }
        cursor = chunk
            .get(4 + length + 4..)
            .ok_or(PngDecodeError::Truncated)?;
        match &kind {
            b"IHDR" => header = Some(parse_header(body)?),
            b"IDAT" => zlib.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
    }
    let (width, height) = header.ok_or(PngDecodeError::Malformed("missing IHDR"))?;
    let raw = inflate_stored(&zlib)?;
    let row = usize::try_from(width).map_err(|_| PngDecodeError::Malformed("width"))?;
    let rows = usize::try_from(height).map_err(|_| PngDecodeError::Malformed("height"))?;
    if raw.len() != rows * (row + 1) {
        return Err(PngDecodeError::Malformed("scanline data size"));
    }
    let mut pixels = Vec::with_capacity(row * rows);
    for line in raw.chunks_exact(row + 1) {
        if line[0] != 0 {
            return Err(PngDecodeError::Unsupported("row filter other than none"));
        }
        pixels.extend_from_slice(&line[1..]);
    }
    Ok(DecodedIndexedPng {
        width,
        height,
        pixels,
    })
}

fn parse_header(body: &[u8]) -> Result<(u32, u32), PngDecodeError> {
    if body.len() != 13 {
        return Err(PngDecodeError::Malformed("IHDR length"));
    }
    let width = be_u32(body)?;
    let height = be_u32(&body[4..])?;
    if width == 0 || height == 0 {
        return Err(PngDecodeError::Malformed("empty image"));
    }
    if body[8..13] != [8, 3, 0, 0, 0] {
        return Err(PngDecodeError::Unsupported(
            "only 8-bit indexed, non-interlaced images",
        ));
    }
    Ok((width, height))
}

fn be_u32(bytes: &[u8]) -> Result<u32, PngDecodeError> {
    bytes
        .first_chunk::<4>()
        .map(|four| u32::from_be_bytes(*four))
        .ok_or(PngDecodeError::Truncated)
}

fn inflate_stored(zlib: &[u8]) -> Result<Vec<u8>, PngDecodeError> {
    let [cmf, flg, rest @ ..] = zlib else {
        return Err(PngDecodeError::Truncated);
    };
    if cmf & 0x0f != 8 {
        return Err(PngDecodeError::Unsupported(
            "zlib method other than deflate",
        ));
    }
    if (u16::from(*cmf) << 8 | u16::from(*flg)) % 31 != 0 {
        return Err(PngDecodeError::Malformed("zlib header check"));
    }
    if flg & 0x20 != 0 {
        return Err(PngDecodeError::Unsupported("zlib preset dictionary"));
    }
    let mut out = Vec::new();
    let mut position = 0;
    loop {
        let header = *rest.get(position).ok_or(PngDecodeError::Truncated)?;
        if (header >> 1) & 3 != 0 {
            return Err(PngDecodeError::Unsupported("compressed deflate block"));
        }
        let length_bytes = rest
            .get(position + 1..position + 5)
            .ok_or(PngDecodeError::Truncated)?;
        let length = u16::from_le_bytes([length_bytes[0], length_bytes[1]]);
        let complement = u16::from_le_bytes([length_bytes[2], length_bytes[3]]);
        if complement != !length {
            return Err(PngDecodeError::Malformed("stored block length"));
        }
        let start = position + 5;
        let block = rest
            .get(start..start + usize::from(length))
            .ok_or(PngDecodeError::Truncated)?;
        out.extend_from_slice(block);
        position = start + usize::from(length);
        if header & 1 != 0 {
            break;
        }
    }
    let adler = be_u32(rest.get(position..).ok_or(PngDecodeError::Truncated)?)?;
    if adler != adler32(&out) {
        return Err(PngDecodeError::Malformed("Adler-32 checksum"));
    }
    Ok(out)
}

fn write_chunk(png: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
    png.extend_from_slice(&length.to_be_bytes());
    let start = png.len();
    png.extend_from_slice(&kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = if data.is_empty() {
        vec![&[]]
    } else {
        data.chunks(MAX_STORED_BLOCK).collect()
    };
    let last = blocks.len() - 1;
    for (index, block) in blocks.iter().enumerate() {
        out.push(u8::from(index == last));
        let length = u16::try_from(block.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % MODULUS;
        b = (b + a) % MODULUS;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::{
        DecodedIndexedPng, PngDecodeError, PngError, adler32, bgr555_palette, crc32,
        decode_indexed_png, indexed_png, write_chunk,
    };

    #[test]
    fn checksums_match_published_check_values() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn writes_signature_header_and_chunk_order() {
        let png =
            indexed_png(2, 1, &[0, 1], &[[0, 0, 0], [255, 255, 255]], true).expect("valid image");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..20], &2u32.to_be_bytes());
        assert_eq!(&png[20..24], &1u32.to_be_bytes());
        assert_eq!(&png[24..26], &[8, 3]);
        let kinds: Vec<&[u8]> = png
            .windows(4)
            .filter(|window| matches!(*window, b"PLTE" | b"tRNS" | b"IDAT" | b"IEND"))
            .collect();
        assert_eq!(kinds, [b"PLTE", b"tRNS", b"IDAT", b"IEND"]);
    }

    #[test]
    fn rejects_bad_sizes_and_indexes() {
        assert_eq!(
            indexed_png(0, 1, &[], &[[0; 3]], false),
            Err(PngError::EmptyImage)
        );
        assert_eq!(
            indexed_png(2, 2, &[0; 3], &[[0; 3]], false),
            Err(PngError::PixelCount {
                expected: 4,
                actual: 3
            })
        );
        assert_eq!(
            indexed_png(1, 1, &[2], &[[0; 3], [1; 3]], false),
            Err(PngError::IndexOutsidePalette {
                index: 2,
                palette: 2
            })
        );
    }

    #[test]
    fn expands_bgr555_to_full_range_rgb() {
        assert_eq!(
            bgr555_palette(&[0xFF, 0x7F, 0x1F, 0x00, 0x00, 0x7C]),
            [[255, 255, 255], [255, 0, 0], [0, 0, 255]]
        );
    }

    fn sample_palette() -> Vec<[u8; 3]> {
        (0..=255).map(|value| [value, value, value]).collect()
    }

    fn patterned(width: u32, height: u32) -> Vec<u8> {
        (0..width * height)
            .map(|index| (index % 251) as u8)
            .collect()
    }

    #[test]
    fn decodes_what_indexed_png_writes() {
        let pixels = patterned(16, 9);
        let png = indexed_png(16, 9, &pixels, &sample_palette(), true).unwrap();

        assert_eq!(
            decode_indexed_png(&png),
            Ok(DecodedIndexedPng {
                width: 16,
                height: 9,
                pixels,
            })
        );
    }

    #[test]
    fn decodes_images_split_across_several_stored_blocks() {
        let pixels = patterned(300, 300);
        let png = indexed_png(300, 300, &pixels, &sample_palette(), false).unwrap();

        let decoded = decode_indexed_png(&png).unwrap();

        assert_eq!((decoded.width, decoded.height), (300, 300));
        assert_eq!(decoded.pixels, pixels);
    }

    #[test]
    fn rejects_a_chunk_whose_crc_does_not_match() {
        let mut png = indexed_png(4, 4, &patterned(4, 4), &sample_palette(), true).unwrap();
        let data_byte = png.len() - 30;
        png[data_byte] ^= 0x40;

        assert!(matches!(
            decode_indexed_png(&png),
            Err(PngDecodeError::BadChecksum(_))
        ));
    }

    #[test]
    fn rejects_bytes_that_are_not_png() {
        assert_eq!(
            decode_indexed_png(b"GIF89a"),
            Err(PngDecodeError::BadSignature)
        );
        let png = indexed_png(2, 2, &[0, 1, 2, 3], &sample_palette(), false).unwrap();
        assert_eq!(
            decode_indexed_png(&png[..png.len() - 5]),
            Err(PngDecodeError::Truncated)
        );
    }

    #[test]
    fn rejects_compressed_and_non_indexed_images() {
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        write_chunk(&mut png, *b"IHDR", &ihdr);
        write_chunk(
            &mut png,
            *b"IDAT",
            &[0x78, 0x01, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01],
        );
        write_chunk(&mut png, *b"IEND", &[]);
        assert!(matches!(
            decode_indexed_png(&png),
            Err(PngDecodeError::Unsupported(_))
        ));

        ihdr[8..13].copy_from_slice(&[8, 3, 0, 0, 0]);
        let mut indexed = b"\x89PNG\r\n\x1a\n".to_vec();
        write_chunk(&mut indexed, *b"IHDR", &ihdr);
        write_chunk(
            &mut indexed,
            *b"IDAT",
            &[0x78, 0x01, 0x03, 0x00, 0x00, 0xFF],
        );
        write_chunk(&mut indexed, *b"IEND", &[]);
        assert!(matches!(
            decode_indexed_png(&indexed),
            Err(PngDecodeError::Unsupported(_))
        ));
    }

    #[test]
    fn rejects_a_row_filter_other_than_none() {
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 3, 0, 0, 0]);
        let raw = [1, 7];
        let mut idat = vec![0x78, 0x01, 0x01];
        idat.extend_from_slice(&(raw.len() as u16).to_le_bytes());
        idat.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
        idat.extend_from_slice(&raw);
        idat.extend_from_slice(&adler32(&raw).to_be_bytes());
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        write_chunk(&mut png, *b"IHDR", &ihdr);
        write_chunk(&mut png, *b"IDAT", &idat);
        write_chunk(&mut png, *b"IEND", &[]);

        assert!(matches!(
            decode_indexed_png(&png),
            Err(PngDecodeError::Unsupported(_))
        ));
    }
}
