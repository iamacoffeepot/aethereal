//! The name a trusted agent profile is listed under (ADR-0070).

use aethereal_data::{
    Boundary, BoundedStr, Decode, DecodeError, Element, Encode, EncodeError, Key, Plain, Reader, Schema, Shape, Str,
    Writer,
};
use core::fmt;

/// The most bytes of a profile's name.
pub const PROFILE_NAME_BYTES: usize = 64;

/// The name an agent profile is listed under in the host's settings: one to [`PROFILE_NAME_BYTES`] bytes, each an
/// ASCII letter, a digit, `_`, or `-`, so a name read from mail or a tool's input can only ever look a profile up, and
/// never spells a path or a command.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AgentProfileName(BoundedStr<PROFILE_NAME_BYTES>);

/// Why text is not a profile's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidProfileName {
    /// It is empty.
    Empty,
    /// It is longer than [`PROFILE_NAME_BYTES`].
    TooLong,
    /// It holds this character, which a name may not.
    Character(char),
}

impl AgentProfileName {
    /// The name `text` spells.
    ///
    /// # Errors
    ///
    /// Why `text` is not a profile's name.
    pub fn parse(text: Str) -> Result<Self, InvalidProfileName> {
        check(&text)?;
        let bounded = BoundedStr::new(text).map_err(|_| InvalidProfileName::TooLong)?;

        Ok(Self(bounded))
    }

    /// The name's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Refuses `text` that is not a profile's name.
fn check(text: &str) -> Result<(), InvalidProfileName> {
    if text.is_empty() {
        return Err(InvalidProfileName::Empty);
    }
    if text.len() > PROFILE_NAME_BYTES {
        return Err(InvalidProfileName::TooLong);
    }
    let refused = text.chars().find(|character| !is_allowed(*character));
    if let Some(character) = refused {
        return Err(InvalidProfileName::Character(character));
    }

    Ok(())
}

/// Whether a profile's name may hold `character`.
const fn is_allowed(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_' || character == '-'
}

impl fmt::Display for AgentProfileName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Schema for AgentProfileName {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for AgentProfileName {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

/// Read as its text, and refused when the text is not a name, so no name past the rule is ever made from bytes.
impl<B: Boundary> Decode<B> for AgentProfileName {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let text = BoundedStr::<PROFILE_NAME_BYTES>::decode(input)?;
        if check(&text).is_err() {
            return Err(DecodeError::Refused {
                name: "AgentProfileName",
                rule: "a profile's name is 1 to 64 of A-Z, a-z, 0-9, `_`, and `-`",
            });
        }

        Ok(Self(text))
    }
}

impl Plain for AgentProfileName {}

impl<B: Boundary> Element<B> for AgentProfileName {}

// Written as its text, and ordered as that text is.
impl Key for AgentProfileName {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, text, to_bytes};

    #[test]
    fn a_name_holds_only_letters_digits_underscores_and_dashes() {
        // Catches a check that lets a path, a space, or an empty name through, so a name read from a caller could
        // spell more than a lookup; and one that refuses a dash or an underscore a host's profile is named with.
        assert!(AgentProfileName::parse(text!("agy_2-fast")).is_ok());
        assert_eq!(AgentProfileName::parse(text!("")), Err(InvalidProfileName::Empty));
        assert_eq!(AgentProfileName::parse(text!("../agy")), Err(InvalidProfileName::Character('.')));
        assert_eq!(AgentProfileName::parse(text!("a b")), Err(InvalidProfileName::Character(' ')));
        let long = Str::from_owned("a".repeat(PROFILE_NAME_BYTES + 1));
        assert_eq!(AgentProfileName::parse(long), Err(InvalidProfileName::TooLong));
    }

    #[test]
    fn bytes_of_a_name_past_the_rule_are_refused_as_they_are_read() {
        // Catches a decode that takes any string, so a name from mail or settings skips the rule `parse` keeps.
        let Ok(bytes) = to_bytes(&Str::from_static("bad/name")) else {
            panic!("a string encodes");
        };
        let decoded = from_bytes::<AgentProfileName>(&bytes, &mut Budget::new(1024));
        assert!(matches!(decoded, Err(DecodeError::Refused { .. })), "{decoded:?}");

        let Ok(good) = AgentProfileName::parse(text!("agy")) else {
            panic!("the name conforms");
        };
        let Ok(bytes) = to_bytes(&good) else {
            panic!("a name encodes");
        };
        assert_eq!(from_bytes::<AgentProfileName>(&bytes, &mut Budget::new(1024)), Ok(good));
    }
}
