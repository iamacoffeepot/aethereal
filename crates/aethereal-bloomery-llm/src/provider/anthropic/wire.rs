//! JSON as the Messages API reads it: the sampling parameters held in thousandths written as the decimals they stand
//! for, with no float between.

use core::fmt;

/// Thousandths, written as the decimal they stand for with no trailing zero and no float between: `700` is `0.7`, `25`
/// is `0.025`, `1000` is `1`.
pub(super) struct Millis(pub(super) u32);

impl fmt::Display for Millis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0 / 1000;
        let mut fraction = self.0 % 1000;
        write!(f, "{whole}")?;
        if fraction == 0 {
            return Ok(());
        }

        // The fraction's three digits, its trailing zeros dropped and its leading ones kept.
        let mut digits = 3;
        while fraction.is_multiple_of(10) {
            fraction /= 10;
            digits -= 1;
        }
        write!(f, ".{fraction:0digits$}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn thousandths_are_written_as_their_shortest_decimal() {
        // Catches a fraction written without its leading zeros (`0.25` for `25`), trailing zeros kept, a whole number
        // written with a point, and a carry lost past one.
        let millis = |millis: u32| Millis(millis).to_string();
        assert_eq!(millis(700), "0.7");
        assert_eq!(millis(25), "0.025");
        assert_eq!(millis(250), "0.25");
        assert_eq!(millis(1000), "1");
        assert_eq!(millis(0), "0");
        assert_eq!(millis(1500), "1.5");
        assert_eq!(millis(1001), "1.001");
        assert_eq!(millis(u32::MAX), "4294967.295");
    }
}
