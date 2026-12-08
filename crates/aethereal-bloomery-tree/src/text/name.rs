//! `Name`: the name of one entry of a tree (ADR-0068).

use super::wire::read_bounded;
use aethereal_data::{
    Boundary, BoundedStr, Decode, DecodeError, Element, Encode, EncodeError, Key, Plain, Reader, Schema, Shape, Str,
    Writer,
};
use core::borrow::Borrow;
use core::error::Error;
use core::fmt;
use core::ops::Deref;
use unicode_normalization::is_nfc;

/// The most bytes a name holds.
pub(super) const MAX_BYTES: usize = 255;

/// The name of one entry of a [`Tree`](crate::Tree): 1 to 255 bytes of NFC-normalized UTF-8 (ADR-0068).
///
/// It holds no `/`, no NUL or other control character (C0, DEL, C1, and the line and paragraph separators), and no
/// invisible or bidirectional format character, so a name reads as it is written. It is not `.` or `..`, and not
/// `.git` in any case. Names are compared, ordered, and hashed as their exact bytes: no case folding, and no host
/// filename rule beyond these, since a tree need never be written to a host's disk to be used. Text that does not
/// conform is refused where a name is made and where one is read, never repaired.
///
/// ```
/// use aethereal_bloomery_tree::{Name, NameError};
///
/// let Ok(name) = Name::parse("README.md") else {
///     panic!("a plain file name is a name");
/// };
/// assert_eq!(&*name, "README.md");
/// assert_eq!(Name::parse("a/b"), Err(NameError::Separator { at: 1 }));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(BoundedStr<MAX_BYTES>);

impl Name {
    /// The name `text`, checked.
    pub fn parse(text: &str) -> Result<Self, NameError> {
        check(text)?;

        Ok(Self(super::wire::fitted(Str::copy_str(text))))
    }

    /// The name held in `text`, checked: nothing is copied.
    pub fn from_text(text: Str) -> Result<Self, NameError> {
        check(&text)?;

        Ok(Self(super::wire::fitted(text)))
    }

    /// The segment `text` of a path already checked, each of whose segments is a name.
    pub(crate) fn checked(text: Str) -> Self {
        Self(super::wire::fitted(text))
    }

    /// The name's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The [`Str`] the name is held in.
    #[must_use]
    pub fn into_text(self) -> Str {
        self.0.into_text()
    }
}

/// Whether `text` is a name: the one statement of the rule. The length is checked before any character, so overlong
/// text is refused as overlong whatever it holds.
pub(super) fn check(text: &str) -> Result<(), NameError> {
    if text.is_empty() {
        return Err(NameError::Empty);
    }

    if text.len() > MAX_BYTES {
        return Err(NameError::TooLong { length: text.len() });
    }

    for (at, character) in text.char_indices() {
        if character == '/' {
            return Err(NameError::Separator { at });
        }

        if is_hidden(character) {
            return Err(NameError::Hidden { at, character });
        }
    }

    // `.` and `..` would walk the tree rather than name an entry in it, and `.git` would be read as a repository's
    // own directory by every Git tool a tree is exported to.
    let is_dots = text == "." || text == "..";
    if is_dots || text.eq_ignore_ascii_case(".git") {
        return Err(NameError::Reserved);
    }

    if !is_nfc(text) {
        return Err(NameError::NotNfc);
    }

    Ok(())
}

/// Whether `character` is a control or format character a name refuses: one that is not seen as it is written, or
/// that changes how the text around it is shown.
const fn is_hidden(character: char) -> bool {
    matches!(
        character,
        // NUL and the C0 controls, DEL, and the C1 controls.
        '\u{0}'..='\u{1F}' | '\u{7F}'..='\u{9F}'
        // The line and paragraph separators.
        | '\u{2028}' | '\u{2029}'
        // Zero-width spaces and joiners, and the left-to-right and right-to-left marks.
        | '\u{200B}'..='\u{200F}'
        // Bidirectional embeddings and overrides, and their pop.
        | '\u{202A}'..='\u{202E}'
        // The word joiner and invisible operators.
        | '\u{2060}'..='\u{2064}'
        // Bidirectional isolates, and their pop.
        | '\u{2066}'..='\u{2069}'
        // The byte order mark, the soft hyphen, the Arabic letter mark, and the Mongolian vowel separator.
        | '\u{FEFF}' | '\u{00AD}' | '\u{061C}' | '\u{180E}'
    )
}

impl Deref for Name {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Name {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

// Ordered and compared as its text, so a tree's entries are looked up by `&str`.
impl Borrow<str> for Name {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why text is not a [`Name`] (ADR-0068).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// The text is empty.
    Empty,
    /// The text is longer than the 255 bytes a name holds.
    TooLong {
        /// The bytes of the text.
        length: usize,
    },
    /// The text holds a `/`, which separates the names of a path.
    Separator {
        /// The byte where it is.
        at: usize,
    },
    /// The text holds a control or format character, which is not seen as it is written.
    Hidden {
        /// The byte where it begins.
        at: usize,
        /// The character.
        character: char,
    },
    /// The text is `.`, `..`, or `.git` in any case.
    Reserved,
    /// The text is not in Unicode normalization form C, so one name could be spelled two ways.
    NotNfc,
}

impl NameError {
    /// The rule the text broke, as a reader is told it.
    #[must_use]
    pub const fn rule(&self) -> &'static str {
        match self {
            Self::Empty => "a name is not empty",
            Self::TooLong { .. } => "a name is at most 255 bytes",
            Self::Separator { .. } => "a name holds no `/`",
            Self::Hidden { .. } => "a name holds no control or format character",
            Self::Reserved => "a name is not `.`, `..`, or `.git`",
            Self::NotNfc => "a name is NFC-normalized",
        }
    }
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a name is empty"),
            Self::TooLong { length } => write!(f, "a name of {length} bytes is longer than {MAX_BYTES}"),
            Self::Separator { at } => write!(f, "a name holds `/` at byte {at}"),
            Self::Hidden { at, character } => {
                write!(f, "a name holds the control or format character {character:?} at byte {at}")
            }
            Self::Reserved => f.write_str("a name is `.`, `..`, or `.git`"),
            Self::NotNfc => f.write_str("a name is not NFC-normalized"),
        }
    }
}

impl Error for NameError {}

impl Schema for Name {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for Name {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

/// Reads the text and checks it again, refusing what does not conform. Overlong text is refused from its count, as the
/// name's own rule, before the text is taken.
impl<B: Boundary> Decode<B> for Name {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let too_long = NameError::TooLong { length: MAX_BYTES + 1 }.rule();
        let text = read_bounded::<B, MAX_BYTES>(input, "Name", too_long)?.into_text();
        Self::from_text(text).map_err(|error| DecodeError::Refused { name: "Name", rule: error.rule() })
    }
}

impl Plain for Name {}

impl<B: Boundary> Element<B> for Name {}

/// Written as its text, and ordered as that text is.
impl Key for Name {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::string::String;

    /// `text` read back as a name from the bytes of the same text written as a string.
    fn decoded(text: &str) -> Result<Name, DecodeError> {
        let bytes = to_bytes(&String::from(text)).unwrap_or_default();
        from_bytes::<Name>(&bytes, &mut Budget::new(1024))
    }

    #[test]
    fn the_length_limit_is_255_bytes_and_is_checked_first() {
        // Catches an off-by-one at 255, a limit counted in characters rather than bytes, and a scan that reports a
        // character past the limit rather than the length.
        assert!(Name::parse(&"a".repeat(255)).is_ok());
        assert_eq!(Name::parse(&"a".repeat(256)), Err(NameError::TooLong { length: 256 }));
        assert_eq!(Name::parse(&"\u{e9}".repeat(128)), Err(NameError::TooLong { length: 256 }));
        assert_eq!(Name::parse(&"/".repeat(256)), Err(NameError::TooLong { length: 256 }));
        assert_eq!(Name::parse(""), Err(NameError::Empty));
    }

    #[test]
    fn separators_controls_and_format_characters_are_refused() {
        // Catches a range that misses an end (NUL, `0x1F`, DEL, `0x9F`), a list missing a bidi override or a
        // zero-width character, and a check of the ends of the text alone.
        assert_eq!(Name::parse("a/b"), Err(NameError::Separator { at: 1 }));
        for character in [
            '\u{0}', '\u{1}', '\u{1F}', '\u{7F}', '\u{80}', '\u{9F}', '\u{2028}', '\u{2029}', '\u{200B}', '\u{200F}',
            '\u{202A}', '\u{202E}', '\u{2060}', '\u{2064}', '\u{2066}', '\u{2069}', '\u{FEFF}', '\u{AD}', '\u{61C}',
            '\u{180E}',
        ] {
            let text: String = ['a', character, 'b'].into_iter().collect();
            assert_eq!(Name::parse(&text), Err(NameError::Hidden { at: 1, character }), "{character:?}");
        }
    }

    #[test]
    fn visible_neighbours_of_refused_characters_are_names() {
        // Catches a range drawn one past its end, so space, `~`, a non-breaking space, or a letter beside a refused
        // block is refused too.
        for text in ["a b", "~", "\u{A0}", "\u{A1}", "\u{2027}", "\u{202F}", "\u{2065}", "\u{206A}", "caf\u{e9}"] {
            assert!(Name::parse(text).is_ok(), "{text:?}");
        }
    }

    #[test]
    fn dot_names_and_git_in_any_case_are_reserved_but_their_neighbours_are_not() {
        // Catches `.git` compared case-sensitively, so `.GIT` reaches a Git export as the repository's own directory,
        // and a reserved check that matches by prefix or suffix, refusing ordinary dotfiles.
        for text in [".", "..", ".git", ".GIT", ".Git"] {
            assert_eq!(Name::parse(text), Err(NameError::Reserved), "{text:?}");
        }
        for text in ["...", ".gitignore", "a.git", ".gi", ".github", "git"] {
            assert!(Name::parse(text).is_ok(), "{text:?}");
        }
    }

    #[test]
    fn only_the_composed_spelling_is_a_name() {
        // Catches a missing NFC check, so `é` composed and `e` with a combining accent are two entries that read as
        // one.
        assert!(Name::parse("caf\u{e9}").is_ok());
        assert_eq!(Name::parse("cafe\u{301}"), Err(NameError::NotNfc));
    }

    #[test]
    fn decode_refuses_what_parse_refuses() {
        // Catches a decoder that trusts the bytes, so a name read back holds what no constructor would make, and an
        // overlong name refused by the bounded string's rule rather than the name's.
        let refused = |error: NameError| Err(DecodeError::Refused { name: "Name", rule: error.rule() });
        assert_eq!(decoded(""), refused(NameError::Empty));
        assert_eq!(decoded(&"a".repeat(256)), refused(NameError::TooLong { length: 256 }));
        assert_eq!(decoded("a/b"), refused(NameError::Separator { at: 1 }));
        assert_eq!(decoded("a\u{202E}b"), refused(NameError::Hidden { at: 1, character: '\u{202E}' }));
        assert_eq!(decoded(".Git"), refused(NameError::Reserved));
        assert_eq!(decoded("cafe\u{301}"), refused(NameError::NotNfc));
        assert_eq!(decoded("caf\u{e9}").as_deref(), Ok("caf\u{e9}"));
    }
}
