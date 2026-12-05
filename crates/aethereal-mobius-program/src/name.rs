//! `ProgramName`: a program's name within its bundle (ADR-0064).

use aethereal_data::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, FixedStr, Key, KeyName, Plain, Reader, Schema, Shape,
    Writer,
};
use core::error::Error;
use core::fmt;

/// The most bytes a program's name holds.
const MOST_BYTES: usize = 64;

/// A program's name within its bundle: 1 to 64 ASCII bytes, a lowercase letter or a digit, then lowercase letters,
/// digits, `.`, `_`, and `-`, as a key's name is spelled (ADR-0008, ADR-0064).
///
/// It is written as its text, and ordered as its text is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProgramName(FixedStr<MOST_BYTES>);

impl ProgramName {
    /// The name written as `name`, for a constant.
    ///
    /// # Panics
    ///
    /// Panics when `name` does not spell a program's name; in a constant that stops the build.
    ///
    /// ```rust
    /// use aethereal_mobius_program::ProgramName;
    ///
    /// const COMPILE: ProgramName = ProgramName::new("compile.rust-2");
    /// assert_eq!(COMPILE.as_str(), "compile.rust-2");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_mobius_program::ProgramName;
    ///
    /// const UPPER: ProgramName = ProgramName::new("Compile");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_mobius_program::ProgramName;
    ///
    /// const FLAG: ProgramName = ProgramName::new("-compile");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_mobius_program::ProgramName;
    ///
    /// const EMPTY: ProgramName = ProgramName::new("");
    /// ```
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        match Self::spelled(name) {
            Ok(name) => name,
            Err(ProgramNameError) => panic!(
                "a program name is 1 to 64 bytes: a lowercase letter or a digit, then lowercase letters, digits, `_`, \
                 `-`, and `.`"
            ),
        }
    }

    /// The name `text` spells.
    ///
    /// # Errors
    ///
    /// [`ProgramNameError`] when `text` does not spell a program's name.
    ///
    /// ```rust
    /// use aethereal_mobius_program::{ProgramName, ProgramNameError};
    ///
    /// assert_eq!(ProgramName::parse("render.tile"), Ok(ProgramName::new("render.tile")));
    /// assert_eq!(ProgramName::parse("render tile"), Err(ProgramNameError));
    /// ```
    pub const fn parse(text: &str) -> Result<Self, ProgramNameError> {
        Self::spelled(text)
    }

    /// The name's text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The name `text` spells, checked by the rule a key's name is.
    const fn spelled(text: &str) -> Result<Self, ProgramNameError> {
        if !KeyName::spells(text.as_bytes()) {
            return Err(ProgramNameError);
        }

        // A key's name is at most as long as a program's, so text that spells one fits.
        match FixedStr::try_from_str(text) {
            Ok(text) => Ok(Self(text)),
            Err(_) => Err(ProgramNameError),
        }
    }
}

impl fmt::Display for ProgramName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for ProgramName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ProgramName").field(&self.as_str()).finish()
    }
}

impl Schema for ProgramName {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for ProgramName {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

/// Reads the text, and refuses it when it does not spell a program's name.
impl<B: Boundary> Decode<B> for ProgramName {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let text = FixedStr::<MOST_BYTES>::decode(input)?;

        Self::parse(text.as_str()).map_err(|ProgramNameError| DecodeError::Refused {
            name: "ProgramName",
            rule: "a program name is a key name: a lowercase letter or a digit, then lowercase letters, digits, `_`, \
                   `-`, and `.`",
        })
    }
}

impl Plain for ProgramName {}

impl<B: Boundary> Element<B> for ProgramName {}

/// A set of names, or a map keyed by them, is written in the order of their text.
impl Key for ProgramName {}

/// Text that does not spell a program's name (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramNameError;

impl fmt::Display for ProgramNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a program name is 1 to 64 bytes: a lowercase letter or a digit, then lowercase letters, digits, `_`, `-`, \
             and `.`",
        )
    }
}

impl Error for ProgramNameError {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::string::String;

    /// `text` written as plain text, read back as a program's name.
    fn decoded(text: &str) -> Result<ProgramName, DecodeError> {
        let Ok(bytes) = to_bytes(&String::from(text)) else {
            panic!("text encodes");
        };
        from_bytes(&bytes, &mut Budget::new(0))
    }

    #[test]
    fn a_name_reads_back_as_written_and_a_misspelled_one_is_refused() {
        // Catches a decoder that takes text the constructor refuses, so a section or an event names a program no
        // bundle can declare, or one that refuses a name at the length limit.
        let longest = "p".repeat(64);
        let Ok(longest) = ProgramName::parse(&longest) else {
            panic!("a name of 64 bytes spells one");
        };
        assert_eq!(to_bytes(&longest).map(|bytes| from_bytes(&bytes, &mut Budget::new(0))), Ok(Ok(longest)));
        for text in ["", ".a", "-a", "A", "a b", "\u{e9}", &"p".repeat(65)] {
            assert!(matches!(decoded(text), Err(DecodeError::Refused { .. })), "`{text}`");
            assert_eq!(ProgramName::parse(text), Err(ProgramNameError), "`{text}`");
        }
    }
}
