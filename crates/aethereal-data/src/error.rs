//! Encode and decode failures for plain data (ADR-0004).

use crate::SchemaFault;
use core::error::Error;
use core::fmt;

/// A plain-data encode failure (ADR-0004).
///
/// Encoding fails when a collection holds more elements than a count can state, or a value that moves with its bytes
/// is written where nothing carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    /// A collection holds more elements than a count can state.
    CountOverflow {
        /// The element count that did not fit in a `u32` count.
        count: usize,
    },
    /// A value that moves with the bytes it is written into was written where nothing carries it on.
    NotCarried {
        /// What the value is, for error messages.
        name: &'static str,
    },
    /// A request already answered was answered again (ADR-0017).
    Answered,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CountOverflow { count } => write!(f, "plain data: collection of {count} exceeds the count ceiling"),
            Self::NotCarried { name } => write!(f, "plain data: a {name} is written where nothing carries it on"),
            Self::Answered => write!(f, "a request already answered is answered again"),
        }
    }
}

impl Error for EncodeError {}

/// A plain-data decode failure (ADR-0002, ADR-0004).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// Input ended in the middle of a value.
    UnexpectedEnd,
    /// Input had bytes left over after the value.
    TrailingBytes {
        /// The number of bytes left over after the value.
        count: usize,
    },
    /// A boolean byte was neither `0` nor `1`.
    InvalidBoolean(u8),
    /// An option marker byte was neither `0` nor `1`.
    InvalidOption(u8),
    /// String bytes were not valid UTF-8.
    InvalidUtf8,
    /// Text decoded as a kind name does not conform (ADR-0006).
    InvalidKindName,
    /// Text decoded as a key name does not conform (ADR-0008).
    InvalidKeyName,
    /// Text decoded as an actor path does not conform or is too deep (ADR-0008).
    InvalidActorPath,
    /// Text decoded as a file's path does not conform (ADR-0032).
    InvalidFilePath,
    /// A value of its shape that its type's own decoder refuses, by a rule the type adds to its shape (ADR-0004): a
    /// type outside this crate refuses with this, naming itself.
    Refused {
        /// The type that refused it, for error messages.
        name: &'static str,
        /// The rule the value broke, as a reader is told it.
        rule: &'static str,
    },
    /// Text decoded as a JSON value is not one (ADR-0038).
    InvalidJson,
    /// An enum selector names no variant.
    InvalidSelector {
        /// The enum's name, for error messages.
        name: &'static str,
        /// The selector that named no variant.
        selector: u32,
    },
    /// A `char` code point was not a Unicode scalar value.
    InvalidChar(u32),
    /// A `NonZero` integer decoded from zero.
    Zero,
    /// A `Duration` held one billion nanoseconds or more.
    InvalidNanos(u32),
    /// An integer outside the range its type holds.
    OutOfRange {
        /// The integer read.
        value: u64,
        /// The least the type holds.
        least: u64,
        /// The most the type holds.
        most: u64,
    },
    /// A map key or set element that is not greater than the one before it.
    KeyOrder,
    /// A flat schema node breaks the flat form.
    InvalidSchema {
        /// The index of the offending node, or `0` when there is none.
        node: u32,
        /// Why the node is refused.
        fault: SchemaFault,
    },
    /// A reference named something the bytes it was read from hold none of.
    Unheld,
    /// Bytes read by their fields' names hold a value whose schema is not a struct, so it has no fields to name
    /// (ADR-0054).
    NotAStruct,
    /// Bytes read by their variant's name and its fields' names hold a value whose schema is not an enum, so it has no
    /// variant to name (ADR-0054).
    NotAnEnum,
    /// A decode would allocate past its budget.
    BudgetExceeded {
        /// The bytes the decode asked to allocate.
        requested: usize,
        /// The bytes the budget still held.
        remaining: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd => f.write_str("plain data: unexpected end of input"),
            Self::TrailingBytes { count } => write!(f, "plain data: {count} trailing bytes after value"),
            Self::InvalidBoolean(byte) => write!(f, "plain data: invalid boolean byte {byte}"),
            Self::InvalidOption(byte) => write!(f, "plain data: invalid option byte {byte}"),
            Self::InvalidUtf8 => f.write_str("plain data: string is not valid UTF-8"),
            Self::InvalidKindName => f.write_str("plain data: kind name does not conform"),
            Self::InvalidKeyName => f.write_str("plain data: key name does not conform"),
            Self::InvalidActorPath => f.write_str("plain data: actor path does not conform"),
            Self::InvalidFilePath => f.write_str("plain data: file path does not conform"),
            Self::Refused { name, rule } => write!(f, "plain data: not a {name}: {rule}"),
            Self::InvalidJson => f.write_str("plain data: text is not one JSON value"),
            Self::InvalidSelector { name, selector } => {
                write!(f, "plain data: invalid selector {selector} for enum {name}")
            }
            Self::InvalidChar(value) => write!(f, "plain data: invalid char code point {value}"),
            Self::Zero => f.write_str("plain data: zero for a non-zero integer"),
            Self::InvalidNanos(value) => write!(f, "plain data: invalid nanos {value}"),
            Self::OutOfRange { value, least, most } => {
                write!(f, "plain data: {value} is outside {least} to {most}")
            }
            Self::KeyOrder => f.write_str("plain data: map keys out of order"),
            Self::InvalidSchema { node, fault } => {
                write!(f, "plain data: invalid schema at node {node}: {fault}")
            }
            Self::Unheld => f.write_str("plain data: a reference names what its bytes hold none of"),
            Self::NotAStruct => f.write_str("plain data: a value read by its fields' names is not a struct"),
            Self::NotAnEnum => f.write_str("plain data: a value read by its variant's name is not an enum"),
            Self::BudgetExceeded { requested, remaining } => {
                write!(f, "plain data: budget exceeded: requested {requested}, remaining {remaining}")
            }
        }
    }
}

impl Error for DecodeError {}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn count_overflow_names_the_count() {
        let message = EncodeError::CountOverflow { count: 7 }.to_string();
        assert_eq!(message, "plain data: collection of 7 exceeds the count ceiling");
    }

    #[test]
    fn selector_names_the_enum_and_selector() {
        let message = DecodeError::InvalidSelector { name: "Result", selector: 2 }.to_string();
        assert_eq!(message, "plain data: invalid selector 2 for enum Result");
    }

    #[test]
    fn budget_names_request_and_remainder() {
        let error = DecodeError::BudgetExceeded { requested: 9, remaining: 4 };
        let message = error.to_string();
        assert_eq!(message, "plain data: budget exceeded: requested 9, remaining 4");
    }
}
