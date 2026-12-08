//! `TreePath`: the path of an entry within a tree (ADR-0068).

use super::name::Name;
use super::path::{self, Dots, MAX_BYTES, PathError};
use super::wire::{fitted, read_bounded};
use aethereal_data::{
    Boundary, BoundedStr, Decode, DecodeError, Element, Encode, EncodeError, Key, Plain, Reader, Schema, Shape, Str,
    Writer,
};
use core::cmp::Ordering;
use core::fmt;
use core::ops::Deref;

/// The path of an entry within a [`Tree`](crate::Tree), from its root: 1 to 1024 bytes of names separated by single
/// `/`s, with none before the first or after the last (ADR-0068).
///
/// Every segment is a [`Name`], so a path never holds `.` or `..` and walks only down. Paths are ordered segment by
/// segment, as a walk of the tree meets them: a directory comes just before what it holds, so `a` < `a/b` < `a.txt`,
/// although `.` is below `/` as a byte. That order is the canonical order of [`diff`](crate::diff).
///
/// ```
/// use aethereal_bloomery_tree::TreePath;
///
/// let Ok(path) = TreePath::parse("src/text/name.rs") else {
///     panic!("a relative path of names is a path");
/// };
/// assert_eq!(path.segments().collect::<Vec<_>>(), ["src", "text", "name.rs"]);
/// assert_eq!(path.parent().as_deref(), Some("src/text"));
/// assert!(TreePath::parse("src/../name.rs").is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TreePath(BoundedStr<MAX_BYTES>);

impl TreePath {
    /// The path `text`, checked.
    pub fn parse(text: &str) -> Result<Self, PathError> {
        path::check(text, Dots::Refused)?;

        Ok(Self(fitted(Str::copy_str(text))))
    }

    /// The path held in `text`, checked: nothing is copied.
    pub fn from_text(text: Str) -> Result<Self, PathError> {
        path::check(&text, Dots::Refused)?;

        Ok(Self(fitted(text)))
    }

    /// The path of the entry `name` in the root.
    #[must_use]
    pub fn from_name(name: Name) -> Self {
        Self(fitted(name.into_text()))
    }

    /// The path's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The names of the path, from the root down.
    #[must_use]
    pub fn segments(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.as_str().split('/')
    }

    /// The names of the path, from the root down, each as a [`Name`].
    #[must_use]
    pub fn names(&self) -> impl DoubleEndedIterator<Item = Name> {
        self.segments().map(|segment| Name::checked(Str::copy_str(segment)))
    }

    /// The path of the directory that holds the entry: none for an entry of the root.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        let (parent, _) = self.as_str().rsplit_once('/')?;

        Some(Self(fitted(self.0.as_text().slice(0..parent.len()))))
    }

    /// The name of the entry the path ends at.
    #[must_use]
    pub fn file_name(&self) -> Name {
        let start = self.as_str().rfind('/').map_or(0, |separator| separator + 1);

        Name::checked(self.0.as_text().slice(start..self.len()))
    }

    /// The path of the entry `name` in the directory at this path.
    ///
    /// # Errors
    ///
    /// [`PathError::TooLong`] when the joined path is longer than 1024 bytes.
    pub fn join(&self, name: &Name) -> Result<Self, PathError> {
        let length = self.len() + 1 + name.len();
        if length > MAX_BYTES {
            return Err(PathError::TooLong { length });
        }

        Ok(Self(fitted(Str::from_args(format_args!("{self}/{name}")))))
    }

    /// The path of its first `depth` segments: itself when it has no more.
    pub(crate) fn ancestor(&self, depth: usize) -> Self {
        let Some(end) = depth.checked_sub(1).and_then(|skipped| self.as_str().match_indices('/').nth(skipped)) else {
            return self.clone();
        };

        Self(fitted(self.0.as_text().slice(0..end.0)))
    }

    /// Whether this path is `base` or lies beneath it: whether `base`'s segments begin this path's.
    #[must_use]
    pub fn starts_with(&self, base: &Self) -> bool {
        let mut segments = self.segments();

        base.segments().all(|segment| segments.next() == Some(segment))
    }
}

impl Ord for TreePath {
    fn cmp(&self, other: &Self) -> Ordering {
        self.segments().cmp(other.segments())
    }
}

impl PartialOrd for TreePath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Deref for TreePath {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for TreePath {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for TreePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Schema for TreePath {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for TreePath {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

/// Reads the text and checks it again, refusing what does not conform. Overlong text is refused from its count, as the
/// path's own rule, before the text is taken.
impl<B: Boundary> Decode<B> for TreePath {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let too_long = PathError::TooLong { length: MAX_BYTES + 1 }.rule();
        let text = read_bounded::<B, MAX_BYTES>(input, "TreePath", too_long)?.into_text();
        Self::from_text(text).map_err(|error| DecodeError::Refused { name: "TreePath", rule: error.rule() })
    }
}

impl Plain for TreePath {}

impl<B: Boundary> Element<B> for TreePath {}

/// Written as its text, and ordered segment by segment, as a walk of the tree meets the paths.
impl Key for TreePath {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NameError;
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use alloc::string::String;
    use alloc::vec::Vec;

    fn path(text: &str) -> TreePath {
        let Ok(path) = TreePath::parse(text) else {
            panic!("{text:?} is a path");
        };
        path
    }

    fn name(text: &str) -> Name {
        let Ok(name) = Name::parse(text) else {
            panic!("{text:?} is a name");
        };
        name
    }

    #[test]
    fn the_length_limit_is_1024_bytes_and_each_segment_is_a_name() {
        // Catches an off-by-one at 1024, a segment let past the 255 bytes of a name because the whole path fits, and
        // a segment's own rule skipped.
        let base = ["a".repeat(255), "b".repeat(255), "c".repeat(255), "d".repeat(254)].join("/");
        assert_eq!(base.len(), 1022);
        assert!(TreePath::parse(&[base.as_str(), "e"].join("/")).is_ok());
        assert_eq!(TreePath::parse(&[base.as_str(), "ef"].join("/")), Err(PathError::TooLong { length: 1025 }));
        let segment = PathError::Segment { index: 1, error: NameError::TooLong { length: 256 } };
        assert_eq!(TreePath::parse(&["a", &"b".repeat(256)].join("/")), Err(segment));
        let segment = PathError::Segment { index: 2, error: NameError::Reserved };
        assert_eq!(TreePath::parse("a/b/.GIT/c"), Err(segment));
    }

    #[test]
    fn separators_must_join_names() {
        // Catches a leading, trailing, or doubled `/` let through, so one entry has two spellings, and a path that
        // walks up out of its tree.
        assert_eq!(TreePath::parse(""), Err(PathError::Empty));
        assert_eq!(TreePath::parse("/a"), Err(PathError::Absolute));
        assert_eq!(TreePath::parse("a/"), Err(PathError::TrailingSeparator));
        assert_eq!(TreePath::parse("a//b"), Err(PathError::EmptySegment { index: 1 }));
        let dots = |index| Err(PathError::Segment { index, error: NameError::Reserved });
        assert_eq!(TreePath::parse("a/../b"), dots(1));
        assert_eq!(TreePath::parse("./a"), dots(0));
    }

    #[test]
    fn parent_file_name_and_join_take_the_path_apart_and_back() {
        // Catches a split at the first `/` rather than the last, and a join that loses or doubles the separator.
        let nested = path("a/bc/d.txt");
        assert_eq!(nested.parent(), Some(path("a/bc")));
        assert_eq!(nested.file_name(), name("d.txt"));
        assert_eq!(path("top").parent(), None);
        assert_eq!(path("top").file_name(), name("top"));
        assert_eq!(path("a/bc").join(&name("d.txt")), Ok(nested));
        assert_eq!(TreePath::from_name(name("top")), path("top"));
    }

    #[test]
    fn join_refuses_a_path_past_the_limit() {
        // Catches a join that builds a path no parse would make.
        let base = path(&["a".repeat(255), "b".repeat(255), "c".repeat(255), "d".repeat(254)].join("/"));
        assert_eq!(base.join(&name("e")).map(|joined| joined.len()), Ok(1024));
        assert_eq!(base.join(&name("ef")), Err(PathError::TooLong { length: 1025 }));
    }

    #[test]
    fn starts_with_compares_whole_segments() {
        // Catches a prefix test on bytes, so `ab` is taken to lie beneath `a` and a move of `a` into `ab` is refused.
        assert!(path("a/b").starts_with(&path("a")));
        assert!(path("a").starts_with(&path("a")));
        assert!(!path("ab").starts_with(&path("a")));
        assert!(!path("a").starts_with(&path("a/b")));
    }

    #[test]
    fn paths_order_as_a_walk_of_the_tree_meets_them() {
        // Catches paths ordered as bytes, where `a.txt` falls between `a` and `a/b` and a diff's changes beneath a
        // directory are split around a sibling.
        let mut paths = [path("a.txt"), path("a/b"), path("a"), path("a/b/c"), path("b")];
        paths.sort();
        let texts: Vec<&str> = paths.iter().map(TreePath::as_str).collect();
        assert_eq!(texts, ["a", "a/b", "a/b/c", "a.txt", "b"]);
    }

    #[test]
    fn decode_refuses_what_parse_refuses() {
        // Catches a decoder that trusts the bytes, so a path read back walks up its tree or names an entry no
        // constructor would.
        let decoded = |text: &str| {
            let bytes = to_bytes(&String::from(text)).unwrap_or_default();
            from_bytes::<TreePath>(&bytes, &mut Budget::new(4096))
        };
        let refused = |error: PathError| Err(DecodeError::Refused { name: "TreePath", rule: error.rule() });
        assert_eq!(decoded("a//b"), refused(PathError::EmptySegment { index: 1 }));
        assert_eq!(decoded("a/.."), refused(PathError::Segment { index: 1, error: NameError::Reserved }));
        assert_eq!(decoded(&"a".repeat(1025)), refused(PathError::TooLong { length: 1025 }));
        assert_eq!(decoded("a/b"), Ok(path("a/b")));
    }
}
