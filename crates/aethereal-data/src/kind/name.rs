//! A kind's name (ADR-0006).

use crate::plain::{read_text, write_text};
use crate::{Boundary, Decode, DecodeError, Element, Encode, EncodeError, Kind, Plain, Reader, Schema, Shape, Writer};
use alloc::borrow::Cow;
use alloc::string::String;
use core::error::Error;
use core::fmt;
use core::marker::PhantomData;

/// A kind's name: segments separated by `.` (ADR-0006).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KindName(Cow<'static, str>);

impl KindName {
    /// The name written as `name`, for a constant.
    ///
    /// # Panics
    ///
    /// Panics when `name` does not conform; in a constant that stops the build.
    ///
    /// ```rust
    /// use aethereal_data::KindName;
    ///
    /// const NAME: KindName = KindName::new("aether.audio.note_on");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_data::KindName;
    ///
    /// const NAME: KindName = KindName::new("aether.Audio");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_data::KindName;
    ///
    /// const NAME: KindName = KindName::new("aether..audio");
    /// ```
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        assert!(
            conforms(name.as_bytes()),
            "a kind name is segments of lowercase letters, digits, and `_`, separated by `.`"
        );

        Self(Cow::Borrowed(name))
    }

    /// The name of the kind `K`, held by reference, for a writer that runs in a constant: there `K::NAME` is a value
    /// it would have to drop, which a constant cannot.
    ///
    /// ```rust
    /// use aethereal_data::{KindName, Plain};
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.audio.note_on")]
    /// struct NoteOn {
    ///     pitch: u8,
    /// }
    ///
    /// const TEXT: &str = KindName::of::<NoteOn>().as_str();
    /// assert_eq!(TEXT, "aether.audio.note_on");
    /// ```
    #[must_use]
    pub const fn of<K: Kind + ?Sized>() -> &'static Self {
        Held::<K>::NAME
    }

    /// Parses `name` at runtime, checking the same conformance rules as [`Self::new`] (ADR-0006, ADR-0066).
    ///
    /// # Errors
    ///
    /// [`InvalidKindName`] when `name` does not conform to ADR-0006's segment syntax.
    pub fn parse(name: &str) -> Result<Self, InvalidKindName> {
        if conforms(name.as_bytes()) {
            Ok(Self(Cow::Owned(String::from(name))))
        } else {
            Err(InvalidKindName)
        }
    }

    /// The name's text, for a writer that runs in a constant.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.text()
    }

    /// Whether `bytes` spell a kind's name, for text that holds a name among other parts (ADR-0008).
    pub(crate) const fn spells(bytes: &[u8]) -> bool {
        conforms(bytes)
    }

    /// The name `text` spells, for a caller that has already put `text` through [`Self::spells`].
    pub(crate) fn from_conforming(text: &str) -> Self {
        Self(Cow::Owned(String::from(text)))
    }

    /// The name's UTF-8 bytes, as an id hashes them.
    pub(super) const fn bytes(&self) -> &[u8] {
        self.text().as_bytes()
    }

    /// The name's text.
    pub(crate) const fn text(&self) -> &str {
        match &self.0 {
            Cow::Borrowed(text) => text,
            Cow::Owned(text) => text.as_str(),
        }
    }
}

/// `K`'s name held by reference, so a constant can read it without dropping it.
struct Held<K: ?Sized>(PhantomData<K>);

impl<K: Kind + ?Sized> Held<K> {
    const NAME: &'static KindName = &K::NAME;
}

/// Whether `bytes` are one or more segments separated by `.`, each a lowercase
/// letter followed by lowercase letters, digits, and `_`.
const fn conforms(bytes: &[u8]) -> bool {
    let mut in_segment = false;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        let is_letter = byte.is_ascii_lowercase();
        let is_tail = is_letter || byte.is_ascii_digit() || byte == b'_';
        let begins = !in_segment && is_letter;
        let continues = in_segment && is_tail;
        let closes = in_segment && byte == b'.';
        let allowed = begins || continues || closes;
        if !allowed {
            return false;
        }
        in_segment = begins || continues;
        index += 1;
    }

    in_segment
}

impl fmt::Display for KindName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl Schema for KindName {
    const SHAPE: Shape = Shape::String;
    const RUST_TYPE: crate::RustType = crate::RustType::KindName;
}

impl<B: Boundary> Encode<B> for KindName {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        write_text(out.bytes(), self.text())
    }
}

impl<B: Boundary> Decode<B> for KindName {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let text = read_text(input)?;
        let is_name = conforms(text.as_bytes());
        if is_name {
            Ok(Self(Cow::Owned(text.into())))
        } else {
            Err(DecodeError::InvalidKindName)
        }
    }
}

impl Plain for KindName {}

impl<B: Boundary> Element<B> for KindName {}

/// A string passed to [`KindName::parse`] did not conform to ADR-0006's kind name syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidKindName;

impl fmt::Display for InvalidKindName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("kind name does not conform to lowercase dotted segment syntax")
    }
}

impl Error for InvalidKindName {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, from_bytes, to_bytes};
    use alloc::string::ToString;

    #[test]
    fn conforming_names_decode_and_print() {
        // Catches a decoder or printer that disagrees with `conforms`.
        for name in ["a", "aether.audio.note_on", "a1.b_2"] {
            let text = String::from(name);
            let Ok(bytes) = to_bytes(&text) else {
                panic!("a name encodes as a string");
            };
            let back = from_bytes::<KindName>(&bytes, &mut Budget::new(64));
            let Ok(decoded) = back else {
                panic!("a conforming name decodes");
            };
            assert_eq!(decoded.to_string(), text);
        }
    }

    #[test]
    fn nonconforming_names_are_refused() {
        // Catches a decoder that accepts text outside the name rule.
        for name in [".", "a.", ".a", "a..b", "A", "a.B", "1a", "a.1", "_a", "a-b", "a b", "\u{e9}", ""] {
            let text = String::from(name);
            let Ok(bytes) = to_bytes(&text) else {
                panic!("a name encodes as a string");
            };
            let refused = from_bytes::<KindName>(&bytes, &mut Budget::new(64));
            assert_eq!(refused, Err(DecodeError::InvalidKindName));
        }
    }

    #[test]
    fn decoded_name_equals_constant_name() {
        // Catches derived comparisons that tell borrowed text from owned text.
        const CONSTANT: KindName = KindName::new("aether.audio.note_on");
        let text = String::from("aether.audio.note_on");
        let Ok(bytes) = to_bytes(&text) else {
            panic!("a name encodes as a string");
        };
        let back = from_bytes::<KindName>(&bytes, &mut Budget::new(64));
        assert_eq!(back, Ok(CONSTANT));
    }

    #[test]
    fn name_bytes_equal_string_bytes() {
        // Catches an encoder that writes what a string decoder would not read.
        assert_eq!(to_bytes(&KindName::new("a.b")), to_bytes(&String::from("a.b")));
    }

    #[test]
    fn parse_matches_decode_acceptance_and_rejection() {
        // Catches a runtime parser that accepts nonconforming names or differs from `KindName::new`.
        for name in ["a", "aether.audio.note_on", "a1.b_2"] {
            assert_eq!(KindName::parse(name), Ok(KindName::from_conforming(name)));
        }
        assert_eq!(KindName::parse("aether.audio.note_on"), Ok(KindName::new("aether.audio.note_on")));
        for bad in [".", "a.", ".a", "a..b", "A", "a.B", "1a", "_a", "a-b", ""] {
            assert_eq!(KindName::parse(bad), Err(InvalidKindName), "the name `{bad}`");
        }
    }
}
