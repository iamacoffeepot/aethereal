//! The rule a path within a tree and a symlink's target share (ADR-0068).

use super::name::{self, NameError};
use core::error::Error;
use core::fmt;

/// The most bytes a path holds.
pub(super) const MAX_BYTES: usize = 1024;

/// What a path's segments may be beside names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dots {
    /// Every segment is a name: a path within a tree.
    Refused,
    /// A segment is a name, `.`, or `..`: a symlink's target, which may walk up the tree.
    Allowed,
}

/// Whether `text` is a path: 1 to 1024 bytes, relative, of segments separated by single `/`s, each a name, or under
/// [`Dots::Allowed`] also `.` or `..`. The length is checked before any segment.
pub(super) fn check(text: &str, dots: Dots) -> Result<(), PathError> {
    if text.is_empty() {
        return Err(PathError::Empty);
    }

    if text.len() > MAX_BYTES {
        return Err(PathError::TooLong { length: text.len() });
    }

    if text.starts_with('/') {
        return Err(PathError::Absolute);
    }

    if text.ends_with('/') {
        return Err(PathError::TrailingSeparator);
    }

    for (index, segment) in text.split('/').enumerate() {
        if segment.is_empty() {
            return Err(PathError::EmptySegment { index });
        }

        let is_dots = segment == "." || segment == "..";
        if is_dots && dots == Dots::Allowed {
            continue;
        }

        name::check(segment).map_err(|error| PathError::Segment { index, error })?;
    }

    Ok(())
}

/// Why text is not a [`TreePath`](crate::TreePath) or a [`SymlinkTarget`](crate::SymlinkTarget) (ADR-0068).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathError {
    /// The text is empty.
    Empty,
    /// The text is longer than the 1024 bytes a path holds.
    TooLong {
        /// The bytes of the text.
        length: usize,
    },
    /// The text begins with `/`.
    Absolute,
    /// The text ends with `/`.
    TrailingSeparator,
    /// The text holds `//`, an empty segment.
    EmptySegment {
        /// The segment's index, counted from 0.
        index: usize,
    },
    /// A segment is not a name.
    Segment {
        /// The segment's index, counted from 0.
        index: usize,
        /// Why it is not a name.
        error: NameError,
    },
}

impl PathError {
    /// The rule the text broke, as a reader is told it.
    #[must_use]
    pub const fn rule(&self) -> &'static str {
        match self {
            Self::Empty => "a path is not empty",
            Self::TooLong { .. } => "a path is at most 1024 bytes",
            Self::Absolute => "a path is relative",
            Self::TrailingSeparator => "a path does not end with `/`",
            Self::EmptySegment { .. } => "a path holds no `//`",
            Self::Segment { error, .. } => error.rule(),
        }
    }
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a path is empty"),
            Self::TooLong { length } => write!(f, "a path of {length} bytes is longer than {MAX_BYTES}"),
            Self::Absolute => f.write_str("a path begins with `/`"),
            Self::TrailingSeparator => f.write_str("a path ends with `/`"),
            Self::EmptySegment { index } => write!(f, "segment {index} of a path is empty"),
            Self::Segment { index, error } => write!(f, "segment {index} of a path: {error}"),
        }
    }
}

impl Error for PathError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Segment { error, .. } => Some(error),
            _ => None,
        }
    }
}
