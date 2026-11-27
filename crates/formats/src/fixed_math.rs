//! Signed 32-bit division of the ARM helper at `0x08046E5C` (reached through the Thumb thunk
//! `0x08046E58`). The helper takes the divisor in r0 and the dividend in r1, and returns the quotient
//! in r0 and the remainder in r1 (a 64-bit result). Its routine is a shift-and-subtract division on the
//! magnitudes, with the quotient negated when the operands' signs differ and the remainder taking the
//! dividend's sign: C `a / b` and `a % b` (**confirmed** from the disassembly; floor division on the
//! magnitudes is **inferred** from the algorithm and checked by the tests below).
//!
//! The walk, slide and chase code uses it to scale a step to a speed: `speed * d / major`.
//! A zero divisor takes an error path in the ROM that is not decoded, so this returns `None`.

/// Quotient and remainder of `dividend / divisor` with C truncation semantics, as `0x08046E5C` returns
/// them. `None` when the divisor is zero (the ROM's error path is not decoded).
pub fn div_rem(dividend: i32, divisor: i32) -> Option<(i32, i32)> {
    if divisor == 0 {
        return None;
    }
    let dividend_magnitude = dividend.unsigned_abs();
    let divisor_magnitude = divisor.unsigned_abs();
    let quotient = dividend_magnitude / divisor_magnitude;
    let remainder = dividend_magnitude % divisor_magnitude;
    let quotient = if (dividend < 0) != (divisor < 0) {
        (quotient as i32).wrapping_neg()
    } else {
        quotient as i32
    };
    let remainder = if dividend < 0 {
        (remainder as i32).wrapping_neg()
    } else {
        remainder as i32
    };
    Some((quotient, remainder))
}

#[cfg(test)]
mod tests {
    use super::div_rem;

    #[test]
    fn small_values_match_hand_computed_quotients() {
        assert_eq!(div_rem(7, 2), Some((3, 1)));
        assert_eq!(div_rem(100, 7), Some((14, 2)));
        assert_eq!(div_rem(0, 5), Some((0, 0)));
        assert_eq!(div_rem(3, 5), Some((0, 3)));
    }

    #[test]
    fn signs_follow_c_truncation() {
        assert_eq!(div_rem(-7, 2), Some((-3, -1)));
        assert_eq!(div_rem(7, -2), Some((-3, 1)));
        assert_eq!(div_rem(-7, -2), Some((3, -1)));
    }

    #[test]
    fn scaling_a_step_to_the_speed() {
        // speed 256 (1 px per frame in 24.8), dx = 3 px, major = 4 px: the x step is 0.75 px.
        assert_eq!(div_rem(256 * 3 * 256, 4 * 256), Some((192, 0)));
        // the same step with dx = -3 px gives -192.
        assert_eq!(div_rem(256 * -3 * 256, 4 * 256), Some((-192, 0)));
    }

    #[test]
    fn extreme_values_wrap_only_where_c_does() {
        assert_eq!(div_rem(i32::MIN, 2), Some((i32::MIN / 2, 0)));
        assert_eq!(div_rem(i32::MIN, -1), Some((i32::MIN, 0)));
        assert_eq!(div_rem(i32::MAX, 0x10000), Some((0x7FFF, 0xFFFF)));
    }

    #[test]
    fn zero_divisor_is_not_decoded() {
        assert_eq!(div_rem(5, 0), None);
    }

    #[test]
    fn agrees_with_integer_division_on_a_lcg_sample() {
        let mut state: u32 = 0x1234_5678;
        for _ in 0..20_000 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let dividend = state as i32;
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let divisor = (state >> 8) as i32 | 1;
            let expected_quotient = dividend.wrapping_div(divisor);
            let expected_remainder = dividend.wrapping_rem(divisor);
            assert_eq!(
                div_rem(dividend, divisor),
                Some((expected_quotient, expected_remainder)),
                "dividend {dividend} divisor {divisor}"
            );
        }
    }
}
