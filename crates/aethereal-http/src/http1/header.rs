//! A header of a request or a response (RFC 9110 §5).

use aethereal_data::{BoundedStr, Plain, Str, TooLong};

/// The most bytes of a header's name: a header named past it is refused where it is read or made, never cut short.
/// Names are tokens chosen by the protocols that send them, the longest registered under 40 bytes, so a name past this
/// is one no peer is owed (ADR-0062).
pub const HEADER_NAME_BYTES: usize = 64;

/// A header's name: a `Str` of at most [`HEADER_NAME_BYTES`], inline up to 30, as every registered name is (ADR-0062).
pub type HeaderName = BoundedStr<HEADER_NAME_BYTES>;

/// One header: its name, lowercased in a request, and its value. Both are `Str`s, so a header is 64 bytes, and one
/// whose value is at most 30 bytes, as most are, holds no heap text (ADR-0062).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.header")]
pub struct Header {
    pub name: HeaderName,
    pub value: Str,
}

impl Header {
    /// The header `name: value`.
    #[must_use]
    pub const fn new(name: HeaderName, value: Str) -> Self {
        Self { name, value }
    }

    /// The header `name: value`, its name one only known as the program runs.
    ///
    /// # Errors
    ///
    /// [`TooLong`] when `name` is longer than [`HEADER_NAME_BYTES`].
    pub fn named(name: &str, value: Str) -> Result<Self, TooLong> {
        Ok(Self::new(HeaderName::try_from_str(name)?, value))
    }
}
