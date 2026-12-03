//! Marks as the library draws them (ADR-0061): an SVG document's text, shared from when it is written, and named by a
//! digest of it, so a screen asks the renderer for one mark of it whatever widgets show it, and compares a mark with
//! the last at the cost of a few numbers.
//!
//! ```text
//! SVG text ──> SvgSource::new, once ──> SvgSource (shared) ──> Svg { source } ──> the screen's mark: CreateMark
//! ```
//!
//! The text is read by the renderer, strictly, as the mark is made: what it cannot draw is refused there, named, and
//! the screen logs why. Nothing here reads it.

#[cfg(test)]
mod tests;

use aethereal_data::{Bare, Boundary, Decode, DecodeError, Encode, EncodeError, Plain, Reader, Schema, Shape, Writer};
use core::fmt;
use core::hash::Hasher;
use std::collections::hash_map::DefaultHasher;
use std::sync::Arc;

/// An SVG document's text: shared, so a copy costs a count, and named by a digest of it.
#[derive(Clone)]
pub struct SvgSource {
    id: SvgId,
    text: Arc<str>,
}

/// What names an SVG document's text: its length in bytes and a digest of them. Two documents of one id are drawn from
/// one mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.ui.svg_id")]
pub struct SvgId {
    pub bytes: u32,
    pub digest: u64,
}

impl SvgSource {
    /// The document `text`.
    #[must_use]
    pub fn new(text: impl Into<Arc<str>>) -> Self {
        let text = text.into();
        let mut hasher = DefaultHasher::new();
        hasher.write(text.as_bytes());
        let bytes = u32::try_from(text.len()).unwrap_or(u32::MAX);

        Self { id: SvgId { bytes, digest: hasher.finish() }, text }
    }

    /// What names it.
    #[must_use]
    pub const fn id(&self) -> SvgId {
        self.id
    }

    /// Its text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether it has no text: what a widget shows that draws nothing, and is never asked for.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// No text: a mark that draws nothing.
impl Default for SvgSource {
    fn default() -> Self {
        Self::new("")
    }
}

impl From<&str> for SvgSource {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for SvgSource {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

/// Documents of one id are the same document: the text is compared when two shared copies differ only by where they
/// are kept.
impl PartialEq for SvgSource {
    fn eq(&self, other: &Self) -> bool {
        let named = self.id == other.id;
        let shared = Arc::ptr_eq(&self.text, &other.text);

        named && (shared || self.text == other.text)
    }
}

impl fmt::Debug for SvgSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("SvgSource").field("id", &self.id).finish_non_exhaustive()
    }
}

/// A document is written as its text, and read back by taking its digest again, so a screen that holds one keeps it
/// across a move onto new code (ADR-0054).
impl Schema for SvgSource {
    const SHAPE: Shape = <String as Schema>::SHAPE;
}

impl Plain for SvgSource where String: Encode<Bare> + Decode<Bare> {}

impl<B: Boundary> Encode<B> for SvgSource
where
    String: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        String::from(&*self.text).encode(out)
    }
}

impl<B: Boundary> Decode<B> for SvgSource
where
    String: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self::new(String::decode(input)?))
    }
}
