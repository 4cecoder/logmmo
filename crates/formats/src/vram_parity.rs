use std::error::Error;
use std::fmt::{Display, Formatter};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VramParityError {
    RegionOutsideCapture {
        offset: usize,
        expected_size: usize,
        capture_size: usize,
    },
    Mismatch {
        offset: usize,
        expected: u8,
        actual: u8,
    },
}

impl Display for VramParityError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RegionOutsideCapture {
                offset,
                expected_size,
                capture_size,
            } => write!(
                formatter,
                "VRAM region {offset:#x}..{:#x} exceeds capture size {capture_size:#x}",
                offset + expected_size
            ),
            Self::Mismatch {
                offset,
                expected,
                actual,
            } => write!(
                formatter,
                "VRAM differs at {offset:#x}: expected {expected:#04x}, captured {actual:#04x}"
            ),
        }
    }
}

impl Error for VramParityError {}

pub fn verify_vram_region(
    capture: &[u8],
    offset: usize,
    expected: &[u8],
) -> Result<(), VramParityError> {
    let end = offset.saturating_add(expected.len());
    let Some(actual) = capture.get(offset..end) else {
        return Err(VramParityError::RegionOutsideCapture {
            offset,
            expected_size: expected.len(),
            capture_size: capture.len(),
        });
    };
    if let Some((relative, (&expected, &actual))) = expected
        .iter()
        .zip(actual)
        .enumerate()
        .find(|(_, (expected, actual))| expected != actual)
    {
        return Err(VramParityError::Mismatch {
            offset: offset + relative,
            expected,
            actual,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{VramParityError, verify_vram_region};

    #[test]
    fn confirms_exact_capture_region_parity() {
        assert_eq!(verify_vram_region(&[0, 1, 2, 3], 1, &[1, 2]), Ok(()));
    }

    #[test]
    fn reports_the_first_changed_capture_byte() {
        assert_eq!(
            verify_vram_region(&[0, 1, 7, 3], 1, &[1, 2]),
            Err(VramParityError::Mismatch {
                offset: 2,
                expected: 2,
                actual: 7,
            })
        );
    }

    #[test]
    fn rejects_regions_beyond_the_capture() {
        assert_eq!(
            verify_vram_region(&[0, 1], 1, &[1, 2]),
            Err(VramParityError::RegionOutsideCapture {
                offset: 1,
                expected_size: 2,
                capture_size: 2,
            })
        );
    }
}
