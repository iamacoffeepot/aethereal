//! `DirectoryPath`: a directory of a tree as a tool call names it, the root among them.

use crate::TreePath;
use aethereal_data::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Shape, Str, Writer,
};

/// A directory of a tree, written as its path: empty text is the tree's root, which a [`TreePath`] cannot name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryPath {
    /// The tree's root.
    Root,
    /// The directory at a path from the root.
    At(TreePath),
}

impl DirectoryPath {
    /// The path from the root: none for the root itself.
    #[must_use]
    pub const fn path(&self) -> Option<&TreePath> {
        match self {
            Self::Root => None,
            Self::At(path) => Some(path),
        }
    }
}

impl Schema for DirectoryPath {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for DirectoryPath {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        match self {
            Self::Root => Str::default().encode(out),
            Self::At(path) => path.encode(out),
        }
    }
}

/// Reads empty text as the root, and any other as a [`TreePath`], refused as one.
impl<B: Boundary> Decode<B> for DirectoryPath {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let text = Str::decode(input)?;
        if text.is_empty() {
            return Ok(Self::Root);
        }

        TreePath::from_text(text)
            .map(Self::At)
            .map_err(|error| DecodeError::Refused { name: "TreePath", rule: error.rule() })
    }
}

impl Plain for DirectoryPath {}

impl<B: Boundary> Element<B> for DirectoryPath {}
