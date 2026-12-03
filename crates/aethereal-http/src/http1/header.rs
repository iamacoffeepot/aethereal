//! A header of a request or a response (RFC 9110 §5).

use aethereal_data::{FixedStr, Plain, TooLong};

/// The most bytes of a header's name: a header named past it is refused where it is read or made, never cut short.
/// Names are tokens chosen by the protocols that send them, the longest registered under 40 bytes, so a name past this
/// is one no peer is owed (ADR-0062).
pub const HEADER_NAME_BYTES: usize = 64;

/// A header's name, held inline (ADR-0062).
pub type HeaderName = FixedStr<HEADER_NAME_BYTES>;

/// One header: its name, lowercased in a request, and its value.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.header")]
pub struct Header {
    pub name: HeaderName,
    pub value: String,
}

impl Header {
    /// The header `name: value`.
    #[must_use]
    pub fn new(name: HeaderName, value: &str) -> Self {
        Self { name, value: String::from(value) }
    }

    /// The header `name: value`, its name one only known as the program runs.
    ///
    /// # Errors
    ///
    /// [`TooLong`] when `name` is longer than [`HEADER_NAME_BYTES`].
    pub fn named(name: &str, value: &str) -> Result<Self, TooLong> {
        Ok(Self::new(HeaderName::try_from_str(name)?, value))
    }
}
