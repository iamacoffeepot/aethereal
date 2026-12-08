//! `GitOid` and `ObjectKind`: the name Git gives an object, and the four kinds of object it names (ADR-0068).

use super::object::ObjectHeader;
use super::sha1::{DIGEST_BYTES, Sha1};
use aethereal_data::Plain;
use core::error::Error;
use core::fmt;
use core::str::from_utf8;

/// The lowercase hexadecimal digits, each at its value.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
/// The digits of an object name written out.
pub const HEX_LENGTH: usize = DIGEST_BYTES * 2;

/// The name of a Git object: the SHA-1 digest of its framed bytes, `"<kind> <length>\0<body>"` (ADR-0068).
///
/// It is written as its 40 lowercase hexadecimal digits, and ordered as its bytes are, and crosses mail as its 20 raw
/// bytes.
///
/// ```
/// use aethereal_bloomery_tree::git::{GitOid, ObjectKind};
///
/// let oid = GitOid::hash_object(ObjectKind::Blob, b"");
/// assert_eq!(oid.to_string(), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
/// assert_eq!(GitOid::parse_hex("e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"), Ok(oid));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
pub struct GitOid([u8; DIGEST_BYTES]);

impl GitOid {
    /// The name of all zeros, which Git writes for a reference that does not exist.
    pub const ZERO: Self = Self([0; DIGEST_BYTES]);

    /// The name whose raw bytes are `bytes`.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; DIGEST_BYTES]) -> Self {
        Self(bytes)
    }

    /// The raw bytes of the name.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; DIGEST_BYTES] {
        &self.0
    }

    /// The name `text` spells: exactly 40 lowercase hexadecimal digits, as Git writes one.
    pub fn parse_hex(text: &str) -> Result<Self, GitOidError> {
        if text.len() != HEX_LENGTH {
            return Err(GitOidError::Length { length_bytes: text.len() });
        }

        let mut bytes = [0; DIGEST_BYTES];
        for (index, (byte, pair)) in bytes.iter_mut().zip(text.as_bytes().chunks_exact(2)).enumerate() {
            let at = index * 2;
            let high = digit_value(pair[0]).ok_or(GitOidError::NotLowercaseHex { at })?;
            let low = digit_value(pair[1]).ok_or(GitOidError::NotLowercaseHex { at: at + 1 })?;
            *byte = high << 4 | low;
        }
        Ok(Self(bytes))
    }

    /// The name Git gives an object of `kind` whose body is `body`: the SHA-1 digest of `"<kind> <length>\0<body>"`.
    #[must_use]
    pub fn hash_object(kind: ObjectKind, body: &[u8]) -> Self {
        let mut sha1 = Sha1::new();
        sha1.update(ObjectHeader::new(kind, body.len()).as_bytes());
        sha1.update(body);
        Self(sha1.finalize())
    }
}

/// The value of one lowercase hexadecimal digit: none when `byte` is not one.
const fn digit_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// The 40 lowercase hexadecimal digits of the name, written as one piece.
impl fmt::Display for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut digits = [0; HEX_LENGTH];
        for (pair, byte) in digits.chunks_exact_mut(2).zip(self.0) {
            pair[0] = HEX_DIGITS[usize::from(byte >> 4)];
            pair[1] = HEX_DIGITS[usize::from(byte & 0xF)];
        }
        let text = from_utf8(&digits).map_err(|_| fmt::Error)?;
        f.write_str(text)
    }
}

impl fmt::Debug for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GitOid({self})")
    }
}

/// Why text is not a [`GitOid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitOidError {
    /// The text is not 40 bytes long.
    Length {
        /// The bytes of the text.
        length_bytes: usize,
    },
    /// The text holds a byte that is not a lowercase hexadecimal digit.
    NotLowercaseHex {
        /// The byte where it is.
        at: usize,
    },
}

impl fmt::Display for GitOidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length { length_bytes } => write!(f, "an object name of {length_bytes} bytes is not {HEX_LENGTH}"),
            Self::NotLowercaseHex { at } => write!(f, "an object name holds a non-lowercase-hex byte at {at}"),
        }
    }
}

impl Error for GitOidError {}

/// The kind of a Git object, as its framing names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectKind {
    /// File contents.
    Blob,
    /// A directory listing.
    Tree,
    /// A revision.
    Commit,
    /// An annotated tag.
    Tag,
}

impl ObjectKind {
    /// The word Git frames the kind with.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Commit => "commit",
            Self::Tag => "tag",
        }
    }

    /// The kind `word` names: none when it names none.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "blob" => Some(Self::Blob),
            "tree" => Some(Self::Tree),
            "commit" => Some(Self::Commit),
            "tag" => Some(Self::Tag),
            _ => None,
        }
    }
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn blobs_hash_to_the_names_git_gives_them() {
        // Tripwire: `git hash-object` of the empty file and of `hello world\n`. Catches a header with the wrong kind
        // word, the length in another base or with padding, a missing NUL, or the body hashed without its header.
        assert_eq!(GitOid::hash_object(ObjectKind::Blob, b"").to_string(), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
        assert_eq!(
            GitOid::hash_object(ObjectKind::Blob, b"hello world\n").to_string(),
            "3b18e512dba79e4c8300dd08aeb37f8e728b8dad"
        );
        assert_eq!(GitOid::hash_object(ObjectKind::Tree, b"").to_string(), "4b825dc642cb6eb9a060e54bf8d69288fbee4904");
    }

    #[test]
    fn hex_round_trips_and_only_40_lowercase_digits_parse() {
        // Catches a parser that accepts uppercase (two spellings of one name), a short or long string, or reports the
        // wrong byte of a bad digit, and a formatter that swaps the two digits of a byte.
        let text = "0123456789abcdef00ff102030405060708090a0";
        let Ok(oid) = GitOid::parse_hex(text) else {
            panic!("{text} is a name");
        };
        assert_eq!(oid.to_string(), text);
        assert_eq!(oid.as_bytes()[..2], [0x01, 0x23]);
        assert_eq!(GitOid::parse_hex(&text[1..]), Err(GitOidError::Length { length_bytes: 39 }));
        assert_eq!(GitOid::parse_hex(&[text, "0"].concat()), Err(GitOidError::Length { length_bytes: 41 }));
        assert_eq!(
            GitOid::parse_hex("0123456789ABCDEF00ff102030405060708090a0"),
            Err(GitOidError::NotLowercaseHex { at: 10 })
        );
        assert_eq!(
            GitOid::parse_hex("0123456789abcdef00ff102030405060708090ag"),
            Err(GitOidError::NotLowercaseHex { at: 39 })
        );
        assert_eq!(GitOid::ZERO.to_string(), "0".repeat(HEX_LENGTH));
    }

    #[test]
    fn every_kind_parses_back_from_its_word() {
        // Catches a kind written with one word and parsed with another, so a framed object reads back as another
        // kind or not at all.
        for kind in [ObjectKind::Blob, ObjectKind::Tree, ObjectKind::Commit, ObjectKind::Tag] {
            assert_eq!(ObjectKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(ObjectKind::parse("Blob"), None);
    }
}
