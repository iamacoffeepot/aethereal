//! `BoundedStr<N>`: a [`Str`] no longer than `N` bytes, checked where it is made and where it is read (ADR-0062).

use crate::plain::{read_count, take_bytes, write_count};
use crate::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, Key, Plain, Reader, Schema, Shape, Str, TooLong,
    Writer,
};
use alloc::string::String;
use core::borrow::Borrow;
use core::cmp::Ordering;
use core::fmt;
use core::ops::Deref;
use core::str::from_utf8;

/// Text of at most `N` bytes, held as a [`Str`]: 32 bytes whatever `N` is, inline up to
/// [`Str::INLINE_MAX`] bytes, and a shared buffer past that (ADR-0062).
///
/// It is the name, token, or path whose most bytes a protocol bounds above what a [`FixedStr`](crate::FixedStr) is
/// kept compact for (`N <= 32`): a header's name, a host's name, a socket's path. Text past `N` is refused whole, never
/// cut, where it is made and where it is decoded, so a value in hand is always within its bound.
///
/// It is written as the `String` of the same text (`Shape::String`), and compares, orders, and hashes as that text
/// does. Like `Str` it has no `From<&str>` nor `From<String>`: a literal is [`bounded!`](crate::bounded) or
/// [`BoundedStr::from_static`], and runtime text is checked by [`BoundedStr::try_from_str`] or [`BoundedStr::new`].
///
/// ```
/// use aethereal_data::{BoundedStr, bounded};
///
/// type HostName = BoundedStr<255>;
///
/// const LOOPBACK: HostName = bounded!("127.0.0.1");
/// assert_eq!(LOOPBACK, "127.0.0.1");
/// assert!(BoundedStr::<4>::try_from_str("rusty").is_err());
/// ```
// Compared, ordered, and hashed as its `Str`, which is as its text: a map keyed by it is looked up by `&str`.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoundedStr<const N: usize>(Str);

impl<const N: usize> BoundedStr<N> {
    /// The most bytes this string holds.
    pub const CAPACITY: usize = N;

    /// The empty string.
    #[must_use]
    pub const fn empty() -> Self {
        Self(Str::empty())
    }

    /// The literal `text`, borrowed: nothing is allocated.
    ///
    /// # Panics
    ///
    /// Panics when `text` is longer than `N` bytes; in a constant, or through [`bounded!`](crate::bounded), that stops
    /// the build.
    ///
    /// ```compile_fail
    /// use aethereal_data::BoundedStr;
    ///
    /// const LONG: BoundedStr<4> = BoundedStr::from_static("typescript");
    /// ```
    #[must_use]
    pub const fn from_static(text: &'static str) -> Self {
        assert!(text.len() <= N, "the text is longer than the bounded string holds");
        Self(Str::from_static(text))
    }

    /// `text`, when it is no longer than `N` bytes.
    ///
    /// # Errors
    ///
    /// [`TooLong`] when `text` is longer than `N` bytes.
    pub fn new(text: Str) -> Result<Self, TooLong> {
        Self::check(&text)?;

        Ok(Self(text))
    }

    /// A copy of `text`, when it is no longer than `N` bytes: inline when it fits, else in one shared buffer.
    ///
    /// # Errors
    ///
    /// [`TooLong`] when `text` is longer than `N` bytes; nothing is copied.
    pub fn try_from_str(text: &str) -> Result<Self, TooLong> {
        Self::check(text)?;

        Ok(Self(Str::copy_str(text)))
    }

    /// Whether `text` fits.
    const fn check(text: &str) -> Result<(), TooLong> {
        if text.len() > N {
            return Err(TooLong::new(text.len(), N));
        }

        Ok(())
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The text, as the [`Str`] it is held in.
    #[must_use]
    pub const fn as_text(&self) -> &Str {
        &self.0
    }

    /// The [`Str`] the text is held in.
    #[must_use]
    pub fn into_text(self) -> Str {
        self.0
    }

    /// The text with ASCII letters lowercased: itself when it has none uppercase, and allocating only when it is held
    /// in a shared buffer that another value also holds (ADR-0062: `Str::to_ascii_lowercase`). Its length is kept, so
    /// it stays within `N`.
    #[must_use]
    pub fn to_ascii_lowercase(self) -> Self {
        Self(self.0.to_ascii_lowercase())
    }
}

impl<const N: usize> Deref for BoundedStr<N> {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> AsRef<str> for BoundedStr<N> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> Borrow<str> for BoundedStr<N> {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> fmt::Display for BoundedStr<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl<const N: usize> fmt::Debug for BoundedStr<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl<const N: usize> PartialEq<str> for BoundedStr<N> {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl<const N: usize> PartialEq<&str> for BoundedStr<N> {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl<const N: usize> PartialEq<String> for BoundedStr<N> {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl<const N: usize> PartialEq<Str> for BoundedStr<N> {
    fn eq(&self, other: &Str) -> bool {
        self.0 == *other
    }
}

impl<const N: usize> PartialEq<BoundedStr<N>> for str {
    fn eq(&self, other: &BoundedStr<N>) -> bool {
        self == other.as_str()
    }
}

impl<const N: usize> PartialEq<BoundedStr<N>> for &str {
    fn eq(&self, other: &BoundedStr<N>) -> bool {
        *self == other.as_str()
    }
}

impl<const N: usize> PartialEq<BoundedStr<N>> for String {
    fn eq(&self, other: &BoundedStr<N>) -> bool {
        self.as_str() == other.as_str()
    }
}

impl<const N: usize> PartialOrd<str> for BoundedStr<N> {
    fn partial_cmp(&self, other: &str) -> Option<Ordering> {
        Some(self.as_str().cmp(other))
    }
}

impl<const N: usize> Schema for BoundedStr<N> {
    const SHAPE: Shape = Shape::String;
    const RUST_TYPE: crate::RustType = crate::RustType::BoundedStr { max_bytes: N };
}

impl<B: Boundary, const N: usize> Encode<B> for BoundedStr<N> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        let text = self.0.as_bytes();
        let out = out.bytes();
        write_count(out, text.len())?;
        out.extend_from_slice(text);
        Ok(())
    }
}

/// Reads a `String`'s bytes, refusing more than `N` before taking them: at most [`Str::INLINE_MAX`] inline, charging
/// nothing, and longer text into one shared buffer, charged for its bytes before it is made.
impl<B: Boundary, const N: usize> Decode<B> for BoundedStr<N> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let length = read_count(input.input())? as usize;
        if length > N {
            return Err(DecodeError::Refused { name: "BoundedStr", rule: "text longer than the string holds" });
        }
        if length > Str::INLINE_MAX {
            input.budget().charge(length)?;
        }

        let bytes = take_bytes(input.input(), length)?;
        let text = from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8)?;
        Ok(Self(Str::copy_str(text)))
    }
}

impl<const N: usize> Plain for BoundedStr<N> {}

impl<B: Boundary, const N: usize> Element<B> for BoundedStr<N> {}

// Written as its text, and ordered as that text is.
impl<const N: usize> Key for BoundedStr<N> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, from_bytes, to_bytes};

    #[test]
    fn text_past_the_bound_is_refused_whole_where_it_is_made_and_where_it_is_read() {
        // Catches a bound checked only where a value is made, so a peer's mail carries a name past it in; a bound cut
        // to fit instead of refused; and an off-by-one at the bound, past the 30 bytes a `Str` holds inline.
        let longest = "a".repeat(40);
        let past = "a".repeat(41);

        assert_eq!(BoundedStr::<40>::try_from_str(&longest).map(|text| text.len()), Ok(40));
        assert_eq!(BoundedStr::<40>::try_from_str(&past), Err(TooLong::new(41, 40)));
        assert_eq!(BoundedStr::<40>::new(Str::copy_str(&past)), Err(TooLong::new(41, 40)));

        let Ok(written) = to_bytes(&Str::copy_str(&past)) else {
            panic!("text encodes");
        };
        let read = from_bytes::<BoundedStr<40>>(&written, &mut Budget::new(1 << 10));
        assert!(matches!(read, Err(DecodeError::Refused { .. })), "{read:?}");
        let Ok(written) = to_bytes(&Str::copy_str(&longest)) else {
            panic!("text encodes");
        };
        let Ok(read) = from_bytes::<BoundedStr<40>>(&written, &mut Budget::new(1 << 10)) else {
            panic!("the longest text is read");
        };
        assert_eq!(read, longest);
    }

    #[test]
    fn text_past_what_is_held_inline_is_charged_before_it_is_read() {
        // Catches a decode that copies a long name out before charging the budget, so mail of many long names holds
        // more than its budget allowed.
        let Ok(written) = to_bytes(&Str::copy_str(&"a".repeat(40))) else {
            panic!("text encodes");
        };

        assert!(from_bytes::<BoundedStr<64>>(&written, &mut Budget::new(39)).is_err(), "the bytes are charged");
        assert!(from_bytes::<BoundedStr<64>>(&written, &mut Budget::new(40)).is_ok(), "the bytes fit the budget");
    }
}
