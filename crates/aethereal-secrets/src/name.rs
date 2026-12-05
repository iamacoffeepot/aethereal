//! What a secret is called (ADR-0067, §1).

use crate::SecretError;
use aethereal_data::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, FixedStr, KeyName, Kind, KindName, Plain, Reader,
    Schema, Shape, Writer,
};
use core::fmt;

/// The most bytes a secret's name holds.
pub const SECRET_NAME_BYTES: usize = 64;

/// The refusal of text that is not a secret's name, with the rule it breaks.
const REFUSED: DecodeError = DecodeError::Refused {
    name: "SecretName",
    rule: "a secret's name is 1 to 64 bytes of `/`-separated segments, each a key's name: a lowercase letter or a \
           digit, then lowercase letters, digits, `_`, `-`, and `.`",
};

/// The name a secret is kept and asked for under: 1 to 64 bytes of `/`-separated segments, each spelling a key's name
/// ([`KeyName::spells`]), such as `anthropic/api-key`, `github/pat`, or `sessions/claude`. It has no empty segment, so
/// no leading, trailing, or doubled `/`. A name that does not conform is refused where it is made and where it is read,
/// so one read from mail holds what one made does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SecretName(FixedStr<SECRET_NAME_BYTES>);

impl SecretName {
    /// The name `text` spells.
    ///
    /// # Errors
    ///
    /// [`SecretError::Invalid`] when `text` does not conform.
    pub fn new(text: &str) -> Result<Self, SecretError> {
        let fixed = FixedStr::try_from_str(text).map_err(|_| SecretError::Invalid)?;

        Self::checked(fixed).ok_or(SecretError::Invalid)
    }

    /// `fixed`, when it spells a name.
    fn checked(fixed: FixedStr<SECRET_NAME_BYTES>) -> Option<Self> {
        spells(fixed.as_bytes()).then_some(Self(fixed))
    }

    /// The name's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Whether `bytes` spell a secret's name: the one statement of the rule.
fn spells(bytes: &[u8]) -> bool {
    let has_text = !bytes.is_empty();
    let fits = bytes.len() <= SECRET_NAME_BYTES;
    let segmented = bytes.split(|&byte| byte == b'/').all(KeyName::spells);

    has_text && fits && segmented
}

impl TryFrom<&str> for SecretName {
    type Error = SecretError;

    fn try_from(text: &str) -> Result<Self, SecretError> {
        Self::new(text)
    }
}

impl fmt::Display for SecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Schema for SecretName {
    const SHAPE: Shape = Shape::String;
}

impl Kind for SecretName {
    const NAME: KindName = KindName::new("aether.secrets.name");
}

impl<B: Boundary> Encode<B> for SecretName {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

impl<B: Boundary> Decode<B> for SecretName {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        // Text past the most a name holds is refused, as any name that breaks the rule is.
        let fixed = FixedStr::<SECRET_NAME_BYTES>::decode(input).map_err(|error| match error {
            DecodeError::Refused { .. } => REFUSED,
            other => other,
        })?;

        Self::checked(fixed).ok_or(REFUSED)
    }
}

impl Plain for SecretName {}

impl<B: Boundary> Element<B> for SecretName {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};

    /// `text` written as a string and read back as a name.
    fn decoded(text: &str) -> Result<SecretName, DecodeError> {
        let Ok(bytes) = to_bytes(&String::from(text)) else {
            panic!("a string is written");
        };

        from_bytes(&bytes, &mut Budget::new(1 << 10))
    }

    #[test]
    fn a_conforming_name_is_made_and_read_alike() {
        // Catches a rule that refuses a nested or single-segment name, one a byte short at its length, and a decoder
        // that disagrees with `new`.
        let longest = "k".repeat(SECRET_NAME_BYTES);
        let nested = format!("{}/{}", "a".repeat(31), "b".repeat(32));
        for good in ["anthropic/api-key", "github/pat", "sessions/claude", "a", "a/b/c", "x.y_z-0/9", &longest, &nested]
        {
            assert_eq!(SecretName::new(good).map(|name| String::from(name.as_str())), Ok(String::from(good)));
            assert_eq!(decoded(good).map(|name| String::from(name.as_str())), Ok(String::from(good)), "`{good}`");
        }
    }

    #[test]
    fn a_name_that_does_not_conform_is_refused_where_it_is_made_and_read() {
        // Catches a check made only where a name is made, so a name read from mail could hold an empty segment, an
        // uppercase letter, a space, or a byte past the limit; and a split that lets a leading, trailing, or doubled
        // `/` through as an empty segment.
        let too_long = "k".repeat(SECRET_NAME_BYTES + 1);
        for bad in ["", "/", "/a", "a/", "a//b", "A/b", "a b", "a/-b", "a/.b", "a:b", "\u{e9}", too_long.as_str()] {
            assert_eq!(SecretName::new(bad), Err(SecretError::Invalid), "`{bad}`");
            assert_eq!(decoded(bad), Err(REFUSED), "`{bad}`");
        }
    }
}
