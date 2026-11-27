use std::error::Error;
use std::fmt::{Display, Formatter};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResourceError {
    TruncatedDescriptor,
    UnsupportedType(u32),
    TruncatedStream,
    InvalidBackReference { distance: usize, produced: usize },
    OutputOverflow { expected: usize },
    OutputSizeMismatch { expected: usize, actual: usize },
    LiteralBeforeMode,
}

impl Display for ResourceError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TruncatedDescriptor => write!(formatter, "resource descriptor is truncated"),
            Self::UnsupportedType(kind) => write!(formatter, "unsupported resource type {kind}"),
            Self::TruncatedStream => write!(formatter, "compressed resource stream is truncated"),
            Self::InvalidBackReference { distance, produced } => write!(
                formatter,
                "resource back-reference distance {distance} exceeds {produced} output bytes"
            ),
            Self::OutputOverflow { expected } => {
                write!(
                    formatter,
                    "resource decoder exceeded its {expected}-byte output limit"
                )
            }
            Self::OutputSizeMismatch { expected, actual } => write!(
                formatter,
                "resource decoder produced {actual} bytes, expected {expected}"
            ),
            Self::LiteralBeforeMode => write!(
                formatter,
                "packed stream has a literal before it sets its literal mode"
            ),
        }
    }
}

impl Error for ResourceError {}

pub fn decode_resource(descriptor: &[u8]) -> Result<Vec<u8>, ResourceError> {
    if descriptor.len() < 8 {
        return Err(ResourceError::TruncatedDescriptor);
    }
    let kind = read_u32(descriptor, 0)?;
    let output_size = read_u32(descriptor, 4)? as usize;
    match kind {
        0 => {
            let end = 8usize
                .checked_add(output_size)
                .ok_or(ResourceError::TruncatedStream)?;
            descriptor
                .get(8..end)
                .map(ToOwned::to_owned)
                .ok_or(ResourceError::TruncatedStream)
        }
        1 | 2 => decode_packed(
            &descriptor[8..],
            output_size,
            Some((kind as u8, 0)),
            Termination::ExactSize,
        ),
        other => Err(ResourceError::UnsupportedType(other)),
    }
}

/// Decodes a packed stream that ends with its own end marker and carries no size, as compressed
/// scripts do (`script_run` at 0x08004098 unpacks them into a 0x800-byte buffer). The caller there
/// leaves the initial literal mode undefined, so a stream must set its literal mode before its
/// first literal; otherwise this returns `LiteralBeforeMode`.
///
/// # Errors
/// Fails on a malformed stream, on more than `max_size` output bytes, or on a literal before the
/// stream sets its literal mode.
pub fn decode_packed_stream(stream: &[u8], max_size: usize) -> Result<Vec<u8>, ResourceError> {
    decode_packed(stream, max_size, None, Termination::EndMarker)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Termination {
    /// Stop after exactly `output_size` bytes; an end marker must come exactly then.
    ExactSize,
    /// Stop at the end marker; `output_size` is only an upper bound.
    EndMarker,
}

fn decode_packed(
    stream: &[u8],
    output_size: usize,
    literal_mode: Option<(u8, u8)>,
    termination: Termination,
) -> Result<Vec<u8>, ResourceError> {
    let mut bits = BitReader::new(stream);
    let mut output = Vec::with_capacity(output_size);
    let mut distance_bits = 8u8;
    let mut previous_distance = 1usize;
    let mut literal_mode_known = literal_mode.is_some();
    let (mut literal_bits, mut literal_base) = literal_mode.unwrap_or((8, 0));

    while termination == Termination::EndMarker || output.len() < output_size {
        if bits.read_bit()? {
            if !literal_mode_known {
                return Err(ResourceError::LiteralBeforeMode);
            }
            let value = bits.read_bits(literal_bits)? as u8;
            push_byte(&mut output, value.wrapping_add(literal_base), output_size)?;
            continue;
        }

        if bits.read_bit()? {
            let code = read_gamma(&mut bits)?;
            if code == 2 {
                let run_length = read_gamma(&mut bits)?;
                copy_previous(&mut output, previous_distance, run_length, output_size)?;
                continue;
            }

            let code = (code as u32).wrapping_sub(3);
            let offset = bits.read_bits(distance_bits)?;
            previous_distance =
                offset.wrapping_add(code.wrapping_shl(distance_bits.into())) as usize;
            let mut run_length = read_gamma(&mut bits)?;
            if previous_distance >= 0x1_0000 {
                run_length += 3;
            } else if previous_distance >= 0x37ff {
                run_length += 2;
            } else if previous_distance >= 0x27f {
                run_length += 1;
            } else if previous_distance <= 127 {
                run_length += 4;
            }
            copy_previous(&mut output, previous_distance, run_length, output_size)?;
            continue;
        }

        if bits.read_bit()? {
            let code = bits.read_bits(4)? as usize;
            if code == 1 {
                push_byte(&mut output, 0, output_size)?;
            } else if code > 1 {
                let distance = code - 1;
                let byte = previous_byte(&output, distance)?;
                push_byte(&mut output, byte, output_size)?;
            } else {
                if bits.read_bit()? {
                    loop {
                        let block_size = 256.min(output_size - output.len());
                        for _ in 0..block_size {
                            let byte = bits.read_bits(8)? as u8;
                            push_byte(&mut output, byte, output_size)?;
                        }
                        if output.len() == output_size || !bits.read_bit()? {
                            break;
                        }
                    }
                } else {
                    literal_mode_known = true;
                    literal_base = 0;
                    if bits.read_bit()? {
                        literal_bits = 8;
                    } else {
                        literal_bits = 7;
                        literal_base = bits.read_bits(8)? as u8;
                    }
                }
            }
            continue;
        }

        {
            let distance = bits.read_bits(7)? as usize;
            if distance != 0 {
                let length = bits.read_bits(2)? as usize + 2;
                previous_distance = distance;
                copy_previous(&mut output, distance, length, output_size)?;
                continue;
            }
            let selector = bits.read_bits(2)? as u8;
            if selector == 0 {
                return match termination {
                    Termination::ExactSize => finish(output, output_size),
                    Termination::EndMarker => Ok(output),
                };
            }
            let width = selector + 3;
            distance_bits = bits.read_bits(width)? as u8;
            continue;
        }
    }

    finish(output, output_size)
}

fn finish(output: Vec<u8>, expected: usize) -> Result<Vec<u8>, ResourceError> {
    if output.len() == expected {
        Ok(output)
    } else {
        Err(ResourceError::OutputSizeMismatch {
            expected,
            actual: output.len(),
        })
    }
}

fn push_byte(output: &mut Vec<u8>, byte: u8, expected: usize) -> Result<(), ResourceError> {
    if output.len() >= expected {
        return Err(ResourceError::OutputOverflow { expected });
    }
    output.push(byte);
    Ok(())
}

fn copy_previous(
    output: &mut Vec<u8>,
    distance: usize,
    length: usize,
    expected: usize,
) -> Result<(), ResourceError> {
    if distance == 0 || distance > output.len() {
        return Err(ResourceError::InvalidBackReference {
            distance,
            produced: output.len(),
        });
    }
    for _ in 0..length.min(expected - output.len()) {
        let byte = output[output.len() - distance];
        output.push(byte);
    }
    Ok(())
}

fn previous_byte(output: &[u8], distance: usize) -> Result<u8, ResourceError> {
    if distance == 0 || distance > output.len() {
        return Err(ResourceError::InvalidBackReference {
            distance,
            produced: output.len(),
        });
    }
    Ok(output[output.len() - distance])
}

fn read_gamma(bits: &mut BitReader<'_>) -> Result<usize, ResourceError> {
    let mut value = 1usize;
    loop {
        let bit = bits.read_bit()?;
        value = value
            .checked_mul(2)
            .and_then(|value| value.checked_add(usize::from(bit)))
            .ok_or(ResourceError::TruncatedStream)?;
        if !bits.read_bit()? {
            return Ok(value);
        }
    }
}

struct BitReader<'a> {
    bytes: &'a [u8],
    word: u32,
    remaining: u8,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            word: 0,
            remaining: 0,
        }
    }

    fn read_bit(&mut self) -> Result<bool, ResourceError> {
        if self.remaining == 0 {
            let (word, rest) = self
                .bytes
                .split_first_chunk::<4>()
                .ok_or(ResourceError::TruncatedStream)?;
            self.word = u32::from_le_bytes(*word);
            self.bytes = rest;
            self.remaining = 32;
        }
        let bit = self.word & 0x8000_0000 != 0;
        self.word <<= 1;
        self.remaining -= 1;
        Ok(bit)
    }

    fn read_bits(&mut self, count: u8) -> Result<u32, ResourceError> {
        let mut value = 0;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.read_bit()?);
        }
        Ok(value)
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, ResourceError> {
    let word = bytes
        .get(offset..)
        .and_then(<[u8]>::first_chunk::<4>)
        .ok_or(ResourceError::TruncatedDescriptor)?;
    Ok(u32::from_le_bytes(*word))
}

#[cfg(test)]
mod tests {
    use super::{ResourceError, Termination, decode_packed, decode_packed_stream, decode_resource};

    struct BitWriter {
        bits: Vec<bool>,
    }

    impl BitWriter {
        fn new() -> Self {
            Self { bits: Vec::new() }
        }

        fn push(&mut self, value: u32, width: usize) {
            for bit in (0..width).rev() {
                self.bits.push(value & (1 << bit) != 0);
            }
        }

        fn gamma(&mut self, value: usize) {
            let encoded = format!("{value:b}");
            let payload = encoded.as_bytes().iter().skip(1);
            let count = payload.len();
            for (index, bit) in payload.enumerate() {
                self.push(u32::from(*bit == b'1'), 1);
                self.push(u32::from(index + 1 < count), 1);
            }
        }

        fn finish(mut self) -> Vec<u8> {
            while !self.bits.len().is_multiple_of(32) {
                self.bits.push(false);
            }
            self.bits
                .as_chunks::<32>()
                .0
                .iter()
                .flat_map(|word| {
                    let value = word
                        .iter()
                        .fold(0u32, |value, bit| (value << 1) | u32::from(*bit));
                    value.to_le_bytes()
                })
                .collect()
        }
    }

    #[test]
    fn decodes_uncompressed_resource() {
        let resource = [0, 0, 0, 0, 3, 0, 0, 0, 0x12, 0x34, 0x56];
        assert_eq!(decode_resource(&resource), Ok(vec![0x12, 0x34, 0x56]));
    }

    #[test]
    fn rejects_uncompressed_resource_with_truncated_payload() {
        let resource = [0, 0, 0, 0, 3, 0, 0, 0, 0x12];
        assert_eq!(
            decode_resource(&resource),
            Err(ResourceError::TruncatedStream)
        );
    }

    #[test]
    fn rejects_unknown_resource_type() {
        let resource = [9, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            decode_resource(&resource),
            Err(ResourceError::UnsupportedType(9))
        );
    }

    #[test]
    fn single_byte_copy_does_not_add_the_literal_base() {
        let mut bits = BitWriter::new();
        bits.push(0, 2);
        bits.push(1, 1);
        bits.push(0, 4);
        bits.push(0, 1);
        bits.push(0, 1);
        bits.push(0x20, 8);
        bits.push(1, 1);
        bits.push(2, 7);
        bits.push(0, 2);
        bits.push(1, 1);
        bits.push(2, 4);

        assert_eq!(
            decode_packed(&bits.finish(), 2, Some((1, 0)), Termination::ExactSize),
            Ok(vec![0x22, 0x22])
        );
    }

    #[test]
    fn zero_single_byte_phrase_is_zero_even_with_literal_base() {
        let mut bits = BitWriter::new();
        bits.push(0, 2);
        bits.push(1, 1);
        bits.push(0, 4);
        bits.push(0, 1);
        bits.push(0, 1);
        bits.push(0x20, 8);
        bits.push(1, 1);
        bits.push(2, 7);
        bits.push(0, 2);
        bits.push(1, 1);
        bits.push(1, 4);

        assert_eq!(
            decode_packed(&bits.finish(), 2, Some((1, 0)), Termination::ExactSize),
            Ok(vec![0x22, 0])
        );
    }

    #[test]
    fn literal_block_reads_each_byte_instead_of_repeating_one_byte() {
        let mut bits = BitWriter::new();
        bits.push(0, 2);
        bits.push(1, 1);
        bits.push(0, 4);
        bits.push(1, 1);
        for value in 0..256u32 {
            bits.push(value, 8);
        }

        assert_eq!(
            decode_packed(&bits.finish(), 256, Some((1, 0)), Termination::ExactSize),
            Ok((0..=255).collect())
        );
    }

    #[test]
    fn long_match_at_64_kibibytes_uses_the_long_distance_length_rule() {
        let mut bits = BitWriter::new();
        bits.push(0, 2);
        bits.push(1, 1);
        bits.push(0, 4);
        bits.push(1, 1);
        for block in 0..256 {
            for value in 0..256u32 {
                bits.push((value + block) & 0xff, 8);
            }
            bits.push(u32::from(block != 255), 1);
        }
        bits.push(0, 1);
        bits.push(1, 1);
        bits.gamma(259);
        bits.push(0, 8);
        bits.gamma(1);

        let decoded =
            decode_packed(&bits.finish(), 65_540, Some((1, 0)), Termination::ExactSize).unwrap();
        assert_eq!(&decoded[..4], &decoded[65_536..]);
    }

    /// Mode set to 8-bit literals: not literal, not match, 4-bit code 0, no raw block, 8 bits.
    fn set_eight_bit_literals(bits: &mut BitWriter) {
        bits.push(0, 2);
        bits.push(1, 1);
        bits.push(0, 4);
        bits.push(0, 1);
        bits.push(1, 1);
    }

    /// End marker: not literal, not match, not 4-bit code, distance 0, selector 0.
    fn end_marker(bits: &mut BitWriter) {
        bits.push(0, 3);
        bits.push(0, 7);
        bits.push(0, 2);
    }

    #[test]
    fn stream_mode_stops_at_the_end_marker() {
        let mut bits = BitWriter::new();
        set_eight_bit_literals(&mut bits);
        bits.push(1, 1);
        bits.push(0x41, 8);
        bits.push(1, 1);
        bits.push(0x42, 8);
        end_marker(&mut bits);
        assert_eq!(
            decode_packed_stream(&bits.finish(), 0x800),
            Ok(vec![0x41, 0x42])
        );
    }

    #[test]
    fn stream_mode_rejects_a_literal_before_the_literal_mode_is_set() {
        let mut bits = BitWriter::new();
        bits.push(1, 1);
        bits.push(0x41, 8);
        end_marker(&mut bits);
        assert_eq!(
            decode_packed_stream(&bits.finish(), 0x800),
            Err(ResourceError::LiteralBeforeMode)
        );
    }

    #[test]
    fn stream_mode_fails_past_its_size_limit() {
        let mut bits = BitWriter::new();
        set_eight_bit_literals(&mut bits);
        for value in 0..3 {
            bits.push(1, 1);
            bits.push(value, 8);
        }
        end_marker(&mut bits);
        assert_eq!(
            decode_packed_stream(&bits.finish(), 2),
            Err(ResourceError::OutputOverflow { expected: 2 })
        );
    }
}
