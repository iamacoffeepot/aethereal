//! The bytes a decode may still allocate (ADR-0002).

use crate::DecodeError;

/// The budget each byte of a JSON text is read under: a value read is charged a member's size, and the densest text
/// holds a value in every two bytes.
#[cfg(feature = "json")]
const JSON_BUDGET_PER_BYTE: usize = 64;

/// The least budget a JSON text is read under, so a short text of short strings reads.
#[cfg(feature = "json")]
const LEAST_JSON_BUDGET_BYTES: usize = 1 << 12;

/// The bytes a decode may still allocate (ADR-0002: a count is not trusted).
#[derive(Debug, PartialEq, Eq)]
pub struct Budget {
    remaining: usize,
}

impl Budget {
    /// A budget that may allocate up to `bytes` bytes.
    #[must_use]
    pub const fn new(bytes: usize) -> Self {
        Self { remaining: bytes }
    }

    /// The budget the JSON text `text` is read under: enough for any text of its length, and so bounded by it.
    #[cfg(feature = "json")]
    #[must_use]
    pub const fn for_json(text: &str) -> Self {
        let bytes = text.len().saturating_mul(JSON_BUDGET_PER_BYTE);
        let least = if bytes < LEAST_JSON_BUDGET_BYTES {
            LEAST_JSON_BUDGET_BYTES
        } else {
            bytes
        };

        Self::new(least)
    }

    /// The bytes the budget still holds.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.remaining
    }

    /// Takes `bytes` from the budget, refusing when it does not hold that many.
    pub(crate) fn charge(&mut self, bytes: usize) -> Result<(), DecodeError> {
        let fits = bytes <= self.remaining;
        if fits {
            self.remaining -= bytes;
            Ok(())
        } else {
            Err(DecodeError::BudgetExceeded { requested: bytes, remaining: self.remaining })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_refuses_past_the_remainder() {
        // Catches a budget that subtracts past zero and keeps decoding.
        let mut budget = Budget::new(4);
        assert_eq!(budget.charge(5), Err(DecodeError::BudgetExceeded { requested: 5, remaining: 4 }));
        assert_eq!(budget.remaining(), 4);
    }

    #[cfg(feature = "json")]
    #[test]
    fn a_json_budget_reads_the_densest_text_of_its_length() {
        // Catches a budget per byte too small for a text of one-byte values, which a reader would refuse as spent, and
        // a short text given no floor.
        let densest = alloc::format!("[{}0]", "0,".repeat(4096));
        assert!(crate::read_json(&densest, &mut Budget::for_json(&densest)).is_ok());
        let nested = alloc::format!("{}{}", "[".repeat(64), "]".repeat(64));
        assert!(crate::read_json(&nested, &mut Budget::for_json(&nested)).is_ok());
        assert!(crate::read_json("{\"a\":\"b\"}", &mut Budget::for_json("{\"a\":\"b\"}")).is_ok());
    }
}
