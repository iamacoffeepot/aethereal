//! `Str`: retained immutable text, cloned and sliced without copying (ADR-0062).

mod build;
#[cfg(test)]
mod tests;

use crate::plain::{read_count, take_bytes, write_text};
use crate::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, FixedStr, Key, Plain, Reader, Schema, Shape, Writer,
};
use alloc::string::String;
use alloc::sync::Arc;
use build::Build;
use core::borrow::Borrow;
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::{Deref, Range};
use core::str::from_utf8;

/// The most bytes a [`Str`] holds inline: what a 32-byte `Str` has room for beside its variant.
const INLINE: usize = 30;

/// Immutable, `'static` UTF-8 text that clones and slices without copying (ADR-0062).
///
/// It is the text a pure view, a run of text, or a parsed document keeps past one turn. A literal is borrowed, text
/// of at most 30 bytes is held inline, and longer text is one shared `Arc<str>` that every clone and slice of it
/// points into. It is 32 bytes on a 64-bit target.
///
/// It is written as the `String` of the same text (`Shape::String`), and compares, orders, and hashes as that text
/// does, so a `HashMap<Str, _>` is looked up by `&str`.
///
/// Making one is spelled for what it costs: there is no `From<String>` nor `From<&str>`, so text copied to the heap
/// is copied in plain sight ([`Str::from_owned`], [`Str::copy_str`]).
///
/// ```compile_fail
/// use aethereal_data::Str;
///
/// let _: Str = String::new().into();
/// ```
///
/// ```compile_fail
/// use aethereal_data::Str;
///
/// let _: Str = "hi".into();
/// ```
#[derive(Clone)]
pub struct Str(Repr);

/// Where a [`Str`]'s text is.
#[derive(Clone)]
enum Repr {
    /// A literal, borrowed for the program's life.
    Static(&'static str),
    /// At most [`INLINE`] bytes, held in the value.
    Inline(FixedStr<INLINE>),
    /// The whole of a shared buffer.
    Shared(Arc<str>),
    /// The bytes `start..end` of a shared buffer, both on character boundaries.
    Sliced { buf: Arc<str>, start: u32, end: u32 },
}

impl Str {
    /// The most bytes of text a `Str` holds inline, in the value itself: text no longer than this is made, copied, and
    /// formatted without allocating (ADR-0062).
    pub const INLINE_MAX: usize = INLINE;

    /// The empty string.
    #[must_use]
    pub const fn empty() -> Self {
        Self(Repr::Static(""))
    }

    /// The literal `text`, borrowed: nothing is allocated.
    #[must_use]
    pub const fn from_static(text: &'static str) -> Self {
        Self(Repr::Static(text))
    }

    /// The text `args` formats, as `format!` writes it.
    ///
    /// Arguments with nothing to format are borrowed, and text of at most 30 bytes is written inline: neither
    /// allocates. Longer text is written to the heap and moved into one shared buffer.
    ///
    /// ```
    /// use aethereal_data::Str;
    ///
    /// let gold = 42;
    /// assert_eq!(Str::from_args(format_args!("Gold: {gold}")), "Gold: 42");
    /// ```
    ///
    /// # Panics
    ///
    /// Panics when a formatting trait returns an error of its own, as `format!` does.
    #[must_use]
    pub fn from_args(args: fmt::Arguments<'_>) -> Self {
        if let Some(text) = args.as_str() {
            return Self::from_static(text);
        }

        let mut build = Build::default();
        let written = fmt::write(&mut build, args);
        assert!(written.is_ok(), "a formatting trait implementation returned an error");
        build.finish()
    }

    /// The text of `fixed`: inline when it fits, else copied once into a shared buffer.
    #[must_use]
    pub fn from_fixed<const N: usize>(fixed: FixedStr<N>) -> Self {
        Self::copy_str(fixed.as_str())
    }

    /// The text of `text`: short text is copied inline and the `String` freed, longer text copied once into a shared
    /// buffer. For text made as a `String` at a boundary that makes one.
    #[must_use]
    pub fn from_owned(text: String) -> Self {
        let Ok(inline) = FixedStr::try_from_str(&text) else {
            return Self(Repr::Shared(Arc::from(text)));
        };

        Self(Repr::Inline(inline))
    }

    /// A copy of `text`: inline when it fits, else in one shared buffer.
    #[must_use]
    pub fn copy_str(text: &str) -> Self {
        let Ok(inline) = FixedStr::try_from_str(text) else {
            return Self(Repr::Shared(Arc::from(text)));
        };

        Self(Repr::Inline(inline))
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Repr::Static(text) => text,
            Repr::Inline(inline) => inline.as_str(),
            Repr::Shared(buf) => buf,
            Repr::Sliced { buf, start, end } => &buf[*start as usize..*end as usize],
        }
    }

    /// The bytes of the text `range` covers, sharing this string's storage.
    ///
    /// # Panics
    ///
    /// Panics when `range` is out of bounds or not on character boundaries, as indexing a `str` does.
    #[must_use]
    pub fn slice(&self, range: Range<usize>) -> Self {
        let Some(sliced) = self.try_slice(range.clone()) else {
            panic!("the range {range:?} is not on character boundaries of a string of {} bytes", self.len());
        };

        sliced
    }

    /// The bytes of the text `range` covers, sharing this string's storage, or `None` when `range` is out of bounds
    /// or not on character boundaries.
    #[must_use]
    pub fn try_slice(&self, range: Range<usize>) -> Option<Self> {
        let text = self.as_str();
        text.get(range.clone())?;
        Some(self.within(text, range.start, range.end))
    }

    /// The text without leading and trailing whitespace, sharing this string's storage.
    #[must_use]
    pub fn trim(&self) -> Self {
        let text = self.as_str();
        let start = text.len() - text.trim_start().len();
        let end = start + text[start..].trim_end().len();
        self.within(text, start, end)
    }

    /// The text without leading whitespace, sharing this string's storage.
    #[must_use]
    pub fn trim_start(&self) -> Self {
        let text = self.as_str();
        self.within(text, text.len() - text.trim_start().len(), text.len())
    }

    /// The text without trailing whitespace, sharing this string's storage.
    #[must_use]
    pub fn trim_end(&self) -> Self {
        let text = self.as_str();
        self.within(text, 0, text.trim_end().len())
    }

    /// The text before and after the first `delimiter`, each sharing this string's storage, or `None` when the text
    /// holds no `delimiter`.
    #[must_use]
    pub fn split_once(&self, delimiter: &str) -> Option<(Self, Self)> {
        let text = self.as_str();
        let at = text.find(delimiter)?;
        Some((self.within(text, 0, at), self.within(text, at + delimiter.len(), text.len())))
    }

    /// The text with each ASCII letter lowercase.
    ///
    /// Text already lowercase is returned as it is, short text is written inline, and text in a buffer nothing else
    /// shares is changed in place: only longer text in a shared buffer is copied.
    #[must_use]
    pub fn to_ascii_lowercase(self) -> Self {
        self.map_ascii(u8::is_ascii_uppercase, str::make_ascii_lowercase)
    }

    /// The text with each ASCII letter uppercase.
    ///
    /// Text already uppercase is returned as it is, short text is written inline, and text in a buffer nothing else
    /// shares is changed in place: only longer text in a shared buffer is copied.
    #[must_use]
    pub fn to_ascii_uppercase(self) -> Self {
        self.map_ascii(u8::is_ascii_lowercase, str::make_ascii_uppercase)
    }

    /// The text with `change` applied when any byte `changes`, in the cheapest storage that holds it.
    fn map_ascii(self, changes: fn(&u8) -> bool, change: fn(&mut str)) -> Self {
        let text = self.as_str();
        if !text.as_bytes().iter().any(changes) {
            return self;
        }

        if let Ok(mut inline) = FixedStr::try_from_str(text) {
            change(inline.as_mut_str());
            return Self(Repr::Inline(inline));
        }

        let Self(repr) = self;
        let (mut buf, start, end) = match repr {
            Repr::Shared(buf) => {
                let end = buf.len();
                (buf, 0, end)
            }
            Repr::Sliced { buf, start, end } => (buf, start as usize, end as usize),
            Repr::Static(text) => (Arc::from(text), 0, text.len()),
            Repr::Inline(inline) => (Arc::from(inline.as_str()), 0, inline.len()),
        };

        if let Some(text) = Arc::get_mut(&mut buf) {
            change(&mut text[start..end]);
            return Self::window(buf, start, end);
        }

        let mut copied: Arc<str> = Arc::from(&buf[start..end]);
        if let Some(text) = Arc::get_mut(&mut copied) {
            change(text);
        }
        Self(Repr::Shared(copied))
    }

    /// The bytes `start..end` of `text`, this string's text, on character boundaries, in the storage it is in.
    fn within(&self, text: &str, start: usize, end: usize) -> Self {
        match &self.0 {
            Repr::Static(text) => Self(Repr::Static(&text[start..end])),
            Repr::Inline(_) => Self::copy_str(&text[start..end]),
            Repr::Shared(buf) => Self::window(Arc::clone(buf), start, end),
            Repr::Sliced { buf, start: base, .. } => {
                let base = *base as usize;
                Self::window(Arc::clone(buf), base + start, base + end)
            }
        }
    }

    /// The bytes `start..end` of `buf`, on character boundaries: the whole buffer, a slice of it, or a copy of a
    /// slice whose ends a `u32` does not count to.
    fn window(buf: Arc<str>, start: usize, end: usize) -> Self {
        if start == 0 && end == buf.len() {
            return Self(Repr::Shared(buf));
        }

        match (u32::try_from(start), u32::try_from(end)) {
            (Ok(start), Ok(end)) => Self(Repr::Sliced { buf, start, end }),
            _ => Self::copy_str(&buf[start..end]),
        }
    }
}

impl Default for Str {
    fn default() -> Self {
        Self::empty()
    }
}

impl Deref for Str {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Str {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for Str {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl fmt::Debug for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl PartialEq for Str {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Str {}

impl PartialEq<str> for Str {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Str {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Str {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<Str> for str {
    fn eq(&self, other: &Str) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<Str> for &str {
    fn eq(&self, other: &Str) -> bool {
        *self == other.as_str()
    }
}

impl PartialEq<Str> for String {
    fn eq(&self, other: &Str) -> bool {
        self == other.as_str()
    }
}

impl PartialOrd for Str {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Str {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for Str {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl Schema for Str {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for Str {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        write_text(out.bytes(), self.as_str())
    }
}

/// Reads a `String`'s bytes: at most 30 inline, charging nothing, and longer text into one shared buffer, charged
/// for its bytes before it is made.
impl<B: Boundary> Decode<B> for Str {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let length = read_count(input.input())? as usize;
        if length > INLINE {
            input.budget().charge(length)?;
        }

        let bytes = take_bytes(input.input(), length)?;
        let text = from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8)?;
        Ok(Self::copy_str(text))
    }
}

impl Plain for Str {}

impl<B: Boundary> Element<B> for Str {}

// Written as its text, and ordered as that text is.
impl Key for Str {}
