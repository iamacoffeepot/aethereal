//! The validated, bounded identifiers of sessions, tools, slots, fields, and agent profiles (ADR-0069, §3).
//!
//! Each is a [`BoundedStr`] (ADR-0062), checked where it is made and where it is read, never repaired: text that does
//! not conform is refused whole.

use aethereal_data::{
    Boundary, BoundedStr, Decode, DecodeError, Element, Encode, EncodeError, Key, Kind, KindName, Plain, Reader,
    Schema, Shape, Str, Writer,
};
use core::borrow::Borrow;
use core::error::Error;
use core::fmt;
use core::ops::Deref;

/// Why text is not an identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdError {
    /// The text is empty.
    Empty,
    /// The text is longer than the identifier holds.
    TooLong {
        /// The bytes of the text.
        length: usize,
        /// The most bytes the identifier holds.
        most: usize,
    },
    /// The text holds a character the identifier does not allow where it stands.
    Character {
        /// The byte where it begins.
        at: usize,
        /// The character.
        character: char,
    },
}

impl IdError {
    /// The rule the text broke, as a reader is told it.
    #[must_use]
    pub const fn rule(&self) -> &'static str {
        match self {
            Self::Empty => "an identifier is not empty",
            Self::TooLong { .. } => "an identifier is no longer than its bound",
            Self::Character { .. } => "an identifier holds only the characters its kind allows",
        }
    }
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("an identifier is empty"),
            Self::TooLong { length, most } => write!(f, "an identifier of {length} bytes is longer than {most}"),
            Self::Character { at, character } => {
                write!(f, "an identifier holds the character {character:?} at byte {at}, which it does not allow")
            }
        }
    }
}

impl Error for IdError {}

/// Checks that `text` is 1 to `most` bytes, and that `allowed` holds for each character and the byte it begins at. The
/// length is checked before any character, so overlong text is refused as overlong whatever it holds.
fn check(text: &str, most: usize, allowed: impl Fn(usize, char) -> bool) -> Result<(), IdError> {
    if text.is_empty() {
        return Err(IdError::Empty);
    }

    if text.len() > most {
        return Err(IdError::TooLong { length: text.len(), most });
    }

    match text.char_indices().find(|&(at, character)| !allowed(at, character)) {
        Some((at, character)) => Err(IdError::Character { at, character }),
        None => Ok(()),
    }
}

/// Whether `character` is seen as it is written and separates nothing: no ASCII control character, and no ASCII
/// whitespace.
const fn is_visible(character: char) -> bool {
    !character.is_ascii_control() && !character.is_ascii_whitespace()
}

/// Whether `character` may stand at byte `at` of a tool's name: `[A-Za-z_]` first, then `[A-Za-z0-9_-]`, the grammar
/// every provider's tool names share.
const fn is_tool_character(at: usize, character: char) -> bool {
    let is_word = character.is_ascii_alphabetic() || character == '_';
    let is_tail = character.is_ascii_digit() || character == '-';

    is_word || (at > 0 && is_tail)
}

/// Whether `character` may stand in an agent profile's name: `[A-Za-z0-9_-]`, so the name is a key into the host's
/// configuration and never a path, an option, or a command.
const fn is_profile_character(_: usize, character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_' || character == '-'
}

/// Writes an identifier: a [`BoundedStr`] of `$most` bytes whose every character `$allowed` admits.
macro_rules! identifier {
    ($(#[$meta:meta])* $name:ident, $most:literal, $allowed:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(BoundedStr<$most>);

        impl $name {
            /// The most bytes it holds.
            pub const MAX_BYTES: usize = $most;

            /// The identifier `text`, checked.
            ///
            /// # Errors
            ///
            /// The first rule `text` breaks.
            pub fn parse(text: &str) -> Result<Self, IdError> {
                Self::from_text(Str::copy_str(text))
            }

            /// The identifier held in `text`, checked: nothing is copied.
            ///
            /// # Errors
            ///
            /// The first rule `text` breaks.
            pub fn from_text(text: Str) -> Result<Self, IdError> {
                check(&text, $most, $allowed)?;
                let length = text.len();
                let bounded = BoundedStr::new(text).map_err(|_| IdError::TooLong { length, most: $most })?;

                Ok(Self(bounded))
            }

            /// Its text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }

            /// The [`Str`] it is held in.
            #[must_use]
            pub fn into_text(self) -> Str {
                self.0.into_text()
            }
        }

        impl Deref for $name {
            type Target = str;

            fn deref(&self) -> &str {
                self.as_str()
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        // Ordered and compared as its text, so a map keyed by it is looked up by `&str`.
        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Schema for $name {
            const SHAPE: Shape = Shape::String;
        }

        impl<B: Boundary> Encode<B> for $name {
            fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
                self.0.encode(out)
            }
        }

        /// Reads the text and checks it again, refusing what does not conform.
        impl<B: Boundary> Decode<B> for $name {
            fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
                let text = BoundedStr::<$most>::decode(input)?.into_text();
                Self::from_text(text).map_err(|error| DecodeError::Refused { name: stringify!($name), rule: error.rule() })
            }
        }

        impl Plain for $name {}

        impl<B: Boundary> Element<B> for $name {}

        /// Written as its text, and ordered as that text is.
        impl Key for $name {}
    };
}

identifier!(
    /// A session's identifier: 1 to 64 bytes of UTF-8, with no ASCII control character or whitespace (ADR-0069).
    SessionId,
    64,
    |_, character| is_visible(character)
);

identifier!(
    /// The name a tool is offered to a model under: 1 to 64 ASCII bytes of `[A-Za-z_][A-Za-z0-9_-]*`, the grammar
    /// every provider's tool names share (ADR-0069).
    ToolName,
    64,
    is_tool_character
);

identifier!(
    /// A session slot's name, such as `workspace`: 1 to 64 bytes of UTF-8, with no ASCII control character or whitespace
    /// (ADR-0069).
    SlotName,
    64,
    |_, character| is_visible(character)
);

identifier!(
    /// A struct field's name, as a schema's `FieldNode` holds it: 1 to 128 bytes of UTF-8, with no ASCII control
    /// character (ADR-0069).
    FieldName,
    128,
    |_, character: char| !character.is_ascii_control()
);

identifier!(
    /// The logical name of an external agent profile the host configures, such as `claude` or `agy`: 1 to 64 ASCII
    /// bytes of `[A-Za-z0-9_-]` (ADR-0069). A session names the profile, and the host alone knows what it runs, so a
    /// session written by a guest can choose among the agents the host allows, never name a path or a command.
    AgentProfileName,
    64,
    is_profile_character
);

/// A kind of its own, so a guest's configuration or query can hold a profile's name as a value: keyed by its id, as
/// every hand-written kind is.
impl Kind for AgentProfileName {
    const NAME: KindName = KindName::new("bloomery.llm.agent_profile_name");
}

identifier!(
    /// An external ACP provider's own session identifier, 1 to 256 visible non-whitespace bytes.
    ExternalSessionId,
    256,
    |_, character| is_visible(character)
);

impl Kind for ExternalSessionId {
    const NAME: KindName = KindName::new("bloomery.llm.external_session_id");
}

identifier!(
    /// A provider-advertised model identifier, 1 to 128 visible non-whitespace bytes.
    ModelId,
    128,
    |_, character| is_visible(character)
);

impl Kind for ModelId {
    const NAME: KindName = KindName::new("bloomery.llm.model_id");
}

identifier!(
    /// A provider-advertised mode identifier, 1 to 128 visible non-whitespace bytes.
    ModeId,
    128,
    |_, character| is_visible(character)
);

impl Kind for ModeId {
    const NAME: KindName = KindName::new("bloomery.llm.mode_id");
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::string::String;

    /// `text` read back as a `T` from the bytes of the same text written as a string.
    fn decoded<T: Plain>(text: &str) -> Result<T, DecodeError> {
        let bytes = to_bytes(&String::from(text)).unwrap_or_default();
        from_bytes::<T>(&bytes, &mut Budget::new(1024))
    }

    #[test]
    fn lengths_are_bounded_in_bytes_and_checked_first() {
        // Catches an off-by-one at a bound, a bound counted in characters, and a scan that reports a character past
        // the bound rather than the length.
        assert!(SessionId::parse(&"a".repeat(64)).is_ok());
        assert_eq!(SessionId::parse(&"a".repeat(65)), Err(IdError::TooLong { length: 65, most: 64 }));
        assert_eq!(SlotName::parse(&"\u{e9}".repeat(33)), Err(IdError::TooLong { length: 66, most: 64 }));
        assert!(FieldName::parse(&"a".repeat(128)).is_ok());
        assert_eq!(FieldName::parse(&"\n".repeat(129)), Err(IdError::TooLong { length: 129, most: 128 }));
        assert_eq!(ToolName::parse(""), Err(IdError::Empty));
        assert_eq!(SlotName::parse(""), Err(IdError::Empty));
    }

    #[test]
    fn tool_names_follow_the_provider_grammar() {
        // Catches a digit or hyphen allowed first, a dot or non-ASCII letter allowed anywhere, and a check of the
        // first character alone.
        for text in ["read_file", "_x", "A-1", "z9"] {
            assert!(ToolName::parse(text).is_ok(), "{text:?}");
        }
        assert_eq!(ToolName::parse("1x"), Err(IdError::Character { at: 0, character: '1' }));
        assert_eq!(ToolName::parse("-x"), Err(IdError::Character { at: 0, character: '-' }));
        assert_eq!(ToolName::parse("a.b"), Err(IdError::Character { at: 1, character: '.' }));
        assert_eq!(ToolName::parse("caf\u{e9}"), Err(IdError::Character { at: 3, character: '\u{e9}' }));
    }

    #[test]
    fn slots_and_sessions_refuse_controls_and_whitespace_but_fields_allow_spaces() {
        // Catches whitespace let into a slot's or session's name, where it would read as two, and a field name held to
        // the stricter rule, so a schema's field with a space could never be bound.
        assert_eq!(SlotName::parse("a b"), Err(IdError::Character { at: 1, character: ' ' }));
        assert_eq!(SessionId::parse("a\tb"), Err(IdError::Character { at: 1, character: '\t' }));
        assert_eq!(FieldName::parse("a\u{7f}"), Err(IdError::Character { at: 1, character: '\u{7f}' }));
        assert!(FieldName::parse("a b").is_ok());
        assert!(SlotName::parse("w\u{f6}rkspace").is_ok());
    }

    #[test]
    fn agent_profiles_are_plain_keys_never_paths_or_commands() {
        // Catches a path's separator or dot, a shell's space or metacharacter, or non-ASCII text that looks like an
        // allowed name let into a profile's name, which the host only ever looks up.
        for text in ["claude", "agy", "Claude-Code_2", "-", "9"] {
            assert!(AgentProfileName::parse(text).is_ok(), "{text:?}");
        }
        assert_eq!(AgentProfileName::parse("../bin"), Err(IdError::Character { at: 0, character: '.' }));
        assert_eq!(AgentProfileName::parse("/usr/bin/sh"), Err(IdError::Character { at: 0, character: '/' }));
        assert_eq!(AgentProfileName::parse("claude --yolo"), Err(IdError::Character { at: 6, character: ' ' }));
        assert_eq!(AgentProfileName::parse("a;rm"), Err(IdError::Character { at: 1, character: ';' }));
        assert_eq!(AgentProfileName::parse("cl\u{e1}ude"), Err(IdError::Character { at: 2, character: '\u{e1}' }));
        assert_eq!(AgentProfileName::parse(""), Err(IdError::Empty));
        assert_eq!(AgentProfileName::parse(&"a".repeat(65)), Err(IdError::TooLong { length: 65, most: 64 }));
        let refused = DecodeError::Refused {
            name: "AgentProfileName",
            rule: IdError::Character { at: 0, character: '/' }.rule(),
        };
        assert_eq!(decoded::<AgentProfileName>("/bin/sh"), Err(refused));
    }

    #[test]
    fn decode_refuses_what_parse_refuses() {
        // Catches a decoder that trusts the bytes, so an identifier read back holds what no constructor would make.
        let refused = |name, error: IdError| DecodeError::Refused { name, rule: error.rule() };
        assert_eq!(decoded::<ToolName>("9"), Err(refused("ToolName", IdError::Character { at: 0, character: '9' })));
        assert_eq!(decoded::<SlotName>(""), Err(refused("SlotName", IdError::Empty)));
        assert_eq!(
            decoded::<SessionId>("a b"),
            Err(refused("SessionId", IdError::Character { at: 1, character: ' ' }))
        );
        assert_eq!(
            decoded::<FieldName>("a\0"),
            Err(refused("FieldName", IdError::Character { at: 1, character: '\0' }))
        );
        assert_eq!(decoded::<ToolName>("read_file").as_deref(), Ok("read_file"));
    }
}
