//! `GitOid`: the name Git gives an object (ADR-0068).

use aethereal_data::{BoundedStr, Str};
use core::error::Error;
use core::fmt;

/// The hex digits of a SHA-1 object name.
const SHA1_HEX_BYTES: usize = 40;
/// The hex digits of a SHA-256 object name, the most a name holds.
const SHA256_HEX_BYTES: usize = 64;

/// The name Git gives an object: 40 lowercase hex digits of SHA-1, or 64 of SHA-256 (ADR-0068).
///
/// It lives only at the Git edge: no tree, commit, or journal event holds one. Text that is not a full object name in
/// lowercase hex is refused, never repaired, so an abbreviated name or a revision such as `HEAD` is never taken for an
/// object.
///
/// ```
/// use aethereal_mobius_tree::git::{GitOid, GitOidError};
///
/// let empty_tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// assert_eq!(GitOid::parse(empty_tree).map(|oid| oid.to_string()), Ok(empty_tree.to_owned()));
/// assert_eq!(GitOid::parse("4b825dc"), Err(GitOidError::Length { length: 7 }));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GitOid(BoundedStr<SHA256_HEX_BYTES>);

impl GitOid {
    /// The object name `text`, checked.
    pub fn parse(text: &str) -> Result<Self, GitOidError> {
        let is_sha1 = text.len() == SHA1_HEX_BYTES;
        if !is_sha1 && text.len() != SHA256_HEX_BYTES {
            return Err(GitOidError::Length { length: text.len() });
        }

        if let Some(at) = text.bytes().position(|byte| !matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(GitOidError::NotLowerHex { at });
        }

        let checked = BoundedStr::new(Str::copy_str(text));
        Ok(Self(checked.unwrap_or_else(|_| unreachable!("an object name was checked to be at most 64 bytes"))))
    }

    /// The name's hex text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl AsRef<str> for GitOid {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why text is not a [`GitOid`] (ADR-0068).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitOidError {
    /// The text is neither the 40 hex digits of SHA-1 nor the 64 of SHA-256.
    Length {
        /// The bytes of the text.
        length: usize,
    },
    /// The text holds a byte that is not a lowercase hex digit.
    NotLowerHex {
        /// The byte where it is.
        at: usize,
    },
}

impl fmt::Display for GitOidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length { length } => write!(f, "an object name of {length} bytes is neither 40 nor 64 hex digits"),
            Self::NotLowerHex { at } => write!(f, "an object name holds a byte that is not lowercase hex at {at}"),
        }
    }
}

impl Error for GitOidError {}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    #[test]
    fn only_full_sha1_and_sha256_names_are_object_names() {
        // Catches an abbreviated name or a length between the two taken as an object, so an ambiguous prefix reaches
        // `git mktree`, and an off-by-one at either length.
        assert!(GitOid::parse(&"a".repeat(40)).is_ok());
        assert!(GitOid::parse(&"0".repeat(64)).is_ok());
        for length in [0, 7, 39, 41, 63, 65] {
            assert_eq!(GitOid::parse(&"a".repeat(length)), Err(GitOidError::Length { length }));
        }
    }

    #[test]
    fn every_byte_is_a_lowercase_hex_digit() {
        // Catches uppercase hex let through, which Git reads as the same object but this edge would cache as another,
        // and a range drawn one past `f` or `9`.
        for (bad, at) in [('A', 0), ('g', 5), ('/', 39), (':', 20), ('\n', 39)] {
            let mut text: String = "0".repeat(40);
            text.replace_range(at..=at, bad.encode_utf8(&mut [0; 4]));
            assert_eq!(GitOid::parse(&text), Err(GitOidError::NotLowerHex { at }), "{bad:?}");
        }
    }
}
