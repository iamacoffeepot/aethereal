//! `SymlinkTarget`: where a symbolic link points (ADR-0068).

use super::path::{self, Dots, MAX_BYTES, PathError};
use super::wire::{fitted, read_bounded};
use aethereal_data::{
    Boundary, BoundedStr, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Shape, Str, Writer,
};
use core::fmt;
use core::ops::Deref;

/// Where a symbolic link points, relative to the directory that holds it: 1 to 1024 bytes of segments separated by
/// single `/`s, with none before the first or after the last (ADR-0068).
///
/// A segment is a [`Name`](crate::Name), `.`, or `..`, so a link may point up its tree but never at an absolute host
/// path. It is held inline in its [`Node`](crate::Node), so a link never shares its identity with a file of the same
/// bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymlinkTarget(BoundedStr<MAX_BYTES>);

impl SymlinkTarget {
    /// The target `text`, checked.
    pub fn parse(text: &str) -> Result<Self, PathError> {
        path::check(text, Dots::Allowed)?;

        Ok(Self(fitted(Str::copy_str(text))))
    }

    /// The target held in `text`, checked: nothing is copied.
    pub fn from_text(text: Str) -> Result<Self, PathError> {
        path::check(&text, Dots::Allowed)?;

        Ok(Self(fitted(text)))
    }

    /// The target's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Deref for SymlinkTarget {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for SymlinkTarget {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for SymlinkTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Schema for SymlinkTarget {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for SymlinkTarget {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

/// Reads the text and checks it again, refusing what does not conform. Overlong text is refused from its count, as the
/// target's own rule, before the text is taken.
impl<B: Boundary> Decode<B> for SymlinkTarget {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let too_long = PathError::TooLong { length: MAX_BYTES + 1 }.rule();
        let text = read_bounded::<B, MAX_BYTES>(input, "SymlinkTarget", too_long)?.into_text();
        Self::from_text(text).map_err(|error| DecodeError::Refused { name: "SymlinkTarget", rule: error.rule() })
    }
}

impl Plain for SymlinkTarget {}

impl<B: Boundary> Element<B> for SymlinkTarget {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NameError;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::string::String;

    #[test]
    fn a_target_may_walk_up_but_not_leave_the_tree_by_an_absolute_path() {
        // Catches the path rule applied whole, refusing `..`, or loosened whole, letting in an absolute host path, an
        // empty segment, or a segment that is not a name.
        for text in ["../lib/a.so", "./a", "..", ".", "a/../../b"] {
            assert!(SymlinkTarget::parse(text).is_ok(), "{text:?}");
        }
        assert_eq!(SymlinkTarget::parse("/etc/passwd"), Err(PathError::Absolute));
        assert_eq!(SymlinkTarget::parse("a//b"), Err(PathError::EmptySegment { index: 1 }));
        assert_eq!(SymlinkTarget::parse("../a/"), Err(PathError::TrailingSeparator));
        let segment = |index, error| Err(PathError::Segment { index, error });
        assert_eq!(SymlinkTarget::parse("../..."), Ok(SymlinkTarget(fitted(Str::from_static("../...")))));
        assert_eq!(SymlinkTarget::parse("../.git"), segment(1, NameError::Reserved));
        assert_eq!(SymlinkTarget::parse("a\u{202E}b"), segment(0, NameError::Hidden { at: 1, character: '\u{202E}' }));
    }

    #[test]
    fn decode_refuses_what_parse_refuses() {
        // Catches a decoder that trusts the bytes, so a link read back points at an absolute host path.
        let decoded = |text: &str| {
            let bytes = to_bytes(&String::from(text)).unwrap_or_default();
            from_bytes::<SymlinkTarget>(&bytes, &mut Budget::new(4096))
        };
        let refused = |error: PathError| Err(DecodeError::Refused { name: "SymlinkTarget", rule: error.rule() });
        assert_eq!(decoded("/etc/passwd"), refused(PathError::Absolute));
        assert_eq!(decoded(&".".repeat(1025)), refused(PathError::TooLong { length: 1025 }));
        assert_eq!(decoded("../a").as_deref(), Ok("../a"));
    }
}
