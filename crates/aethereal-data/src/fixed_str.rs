//! `FixedStr`: text of at most a fixed number of bytes, held inline (ADR-0062).

use crate::plain::{read_count, take_bytes, write_count};
use crate::{Boundary, Decode, DecodeError, Element, Encode, EncodeError, Key, Plain, Reader, Schema, Shape, Writer};
use alloc::string::String;
use core::borrow::Borrow;
use core::cmp::Ordering;
use core::error::Error;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::{Deref, Range};
use core::str::{from_utf8, from_utf8_mut};

/// UTF-8 text of at most `N` bytes, held inline in `N` bytes and a length: no heap, `Copy` (ADR-0062).
///
/// For short bounded names (identifiers, key names, language tags) that cross actors without a blob. Text longer than
/// `N` bytes is refused where it is made and where it is read, never cut short. It is written as the `String` of the
/// same text (`Shape::String`), and compares, orders, and hashes as that text does, so a `HashMap<FixedStr<N>, _>` is
/// looked up by `&str`.
///
/// `N` is at most 255, the most its length byte counts; a larger `N` stops the build where one is made.
///
/// ```compile_fail
/// use aethereal_data::FixedStr;
///
/// let _ = FixedStr::<256>::empty();
/// ```
#[derive(Clone, Copy)]
pub struct FixedStr<const N: usize> {
    len: u8,
    bytes: [u8; N],
}

/// Text longer than the [`FixedStr`] or [`BoundedStr`](crate::BoundedStr) made of it holds (ADR-0062).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooLong {
    length: usize,
    capacity: usize,
}

impl TooLong {
    /// Text of `length` bytes, refused by a string holding at most `capacity`.
    pub(crate) const fn new(length: usize, capacity: usize) -> Self {
        Self { length, capacity }
    }

    /// The bytes of the text refused.
    #[must_use]
    pub const fn length(&self) -> usize {
        self.length
    }

    /// The most bytes the string holds.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }
}

impl fmt::Display for TooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "text of {} bytes is longer than the {} the string holds", self.length, self.capacity)
    }
}

impl Error for TooLong {}

impl<const N: usize> FixedStr<N> {
    /// The most bytes this string holds.
    pub const CAPACITY: usize = N;

    /// The empty string.
    #[must_use]
    pub const fn empty() -> Self {
        const { assert!(N <= u8::MAX as usize, "a fixed string holds at most 255 bytes") };
        Self { len: 0, bytes: [0; N] }
    }

    /// The string holding `text`.
    ///
    /// # Errors
    ///
    /// [`TooLong`] when `text` is longer than `N` bytes.
    pub const fn try_from_str(text: &str) -> Result<Self, TooLong> {
        if text.len() > N {
            return Err(TooLong { length: text.len(), capacity: N });
        }

        let mut fixed = Self::empty();
        fixed.bytes.split_at_mut(text.len()).0.copy_from_slice(text.as_bytes());
        // `text` fits in `N` bytes, and `empty` stops the build for an `N` past `u8::MAX`.
        #[allow(clippy::cast_possible_truncation)]
        let len = text.len() as u8;
        fixed.len = len;
        Ok(fixed)
    }

    /// The string holding `text`, for a constant.
    ///
    /// # Panics
    ///
    /// Panics when `text` is longer than `N` bytes; in a constant that stops the build.
    ///
    /// ```
    /// use aethereal_data::FixedStr;
    ///
    /// const RUST: FixedStr<8> = FixedStr::from_static("rust");
    /// assert_eq!(RUST, "rust");
    /// ```
    ///
    /// ```compile_fail
    /// use aethereal_data::FixedStr;
    ///
    /// const LONG: FixedStr<4> = FixedStr::from_static("typescript");
    /// ```
    #[must_use]
    pub const fn from_static(text: &'static str) -> Self {
        match Self::try_from_str(text) {
            Ok(fixed) => fixed,
            Err(_) => panic!("the text is longer than the fixed string holds"),
        }
    }

    /// The text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        let (text, _) = self.bytes.split_at(self.len as usize);
        // Every constructor writes the whole of a `str`, and case changes keep it UTF-8, so this never fails.
        match from_utf8(text) {
            Ok(text) => text,
            Err(_) => "",
        }
    }

    /// The text's UTF-8 bytes, read without checking them again: comparing, ordering, and writing the string read
    /// these, so only what needs a `str` pays to see one.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        self.bytes.split_at(self.len as usize).0
    }

    /// Whether the text is `other` but for the case of ASCII letters, as [`str::eq_ignore_ascii_case`] answers.
    #[must_use]
    pub fn eq_ignore_ascii_case(&self, other: &str) -> bool {
        self.as_bytes().eq_ignore_ascii_case(other.as_bytes())
    }

    /// The bytes of the text.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Whether the text is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The most bytes this string holds, `N`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Appends `text`, or leaves the string as it was when the whole of `text` does not fit.
    ///
    /// # Errors
    ///
    /// [`TooLong`] when the text with `text` after it is longer than `N` bytes.
    pub fn try_push_str(&mut self, text: &str) -> Result<(), TooLong> {
        let start = self.len();
        let end = start + text.len();
        let Ok(len) = u8::try_from(end) else {
            return Err(TooLong { length: end, capacity: N });
        };
        let Some(room) = self.bytes.get_mut(start..end) else {
            return Err(TooLong { length: end, capacity: N });
        };

        room.copy_from_slice(text.as_bytes());
        self.len = len;
        Ok(())
    }

    /// The text, to change in place.
    #[must_use]
    pub fn as_mut_str(&mut self) -> &mut str {
        let len = self.len();
        // As in `as_str`, the bytes are always UTF-8.
        from_utf8_mut(&mut self.bytes[..len]).unwrap_or_default()
    }

    /// Changes each ASCII letter to lowercase in place, leaving other characters as they are.
    pub fn make_ascii_lowercase(&mut self) {
        // An ASCII byte is never part of a multi-byte character, so changing one keeps the bytes UTF-8.
        self.bytes[..usize::from(self.len)].make_ascii_lowercase();
    }

    /// Changes each ASCII letter to uppercase in place, leaving other characters as they are.
    pub fn make_ascii_uppercase(&mut self) {
        // As in `make_ascii_lowercase`, the bytes stay UTF-8.
        self.bytes[..usize::from(self.len)].make_ascii_uppercase();
    }

    /// A copy of the bytes `range` covers, or `None` when `range` is out of bounds, not on character boundaries, or
    /// longer than `M` bytes. The bytes are UTF-8 already, so only the two ends are checked, never the text between.
    pub(crate) fn get<const M: usize>(&self, range: Range<usize>) -> Option<FixedStr<M>> {
        let bytes = self.as_bytes();
        let piece = bytes.get(range.clone())?;
        let starts_on_boundary = is_char_boundary(bytes, range.start);
        let ends_on_boundary = is_char_boundary(bytes, range.end);

        if !(starts_on_boundary && ends_on_boundary) {
            return None;
        }

        let len = u8::try_from(piece.len()).ok()?;

        let mut fixed = FixedStr::<M>::empty();
        fixed.bytes.get_mut(..piece.len())?.copy_from_slice(piece);
        fixed.len = len;
        Some(fixed)
    }
}

/// Whether `at` is on a character boundary of the UTF-8 `bytes`: at either end, or before a byte that is not a
/// continuation byte (`0b10xx_xxxx`), as `str::is_char_boundary` answers.
fn is_char_boundary(bytes: &[u8], at: usize) -> bool {
    bytes.get(at).is_none_or(|byte| !matches!(byte, 0x80..=0xBF))
}

impl<const N: usize> Default for FixedStr<N> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<const N: usize> TryFrom<&str> for FixedStr<N> {
    type Error = TooLong;

    fn try_from(text: &str) -> Result<Self, TooLong> {
        Self::try_from_str(text)
    }
}

impl<const N: usize> Deref for FixedStr<N> {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> AsRef<str> for FixedStr<N> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> Borrow<str> for FixedStr<N> {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> fmt::Display for FixedStr<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

/// Formats into the string, as [`FixedStr::try_push_str`] appends: a piece that does not fit whole fails the write, so
/// `write!` past the capacity is an error, never text cut short. The pieces written before the one refused stay, and a
/// caller that is refused drops the string.
impl<const N: usize> fmt::Write for FixedStr<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.try_push_str(text).map_err(|_| fmt::Error)
    }
}

impl<const N: usize> fmt::Debug for FixedStr<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

// Equal UTF-8 bytes are equal text, so comparing reads the bytes and never checks them again.
impl<const N: usize> PartialEq for FixedStr<N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> Eq for FixedStr<N> {}

impl<const N: usize> PartialEq<str> for FixedStr<N> {
    fn eq(&self, other: &str) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> PartialEq<&str> for FixedStr<N> {
    fn eq(&self, other: &&str) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> PartialEq<String> for FixedStr<N> {
    fn eq(&self, other: &String) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> PartialEq<FixedStr<N>> for str {
    fn eq(&self, other: &FixedStr<N>) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> PartialEq<FixedStr<N>> for &str {
    fn eq(&self, other: &FixedStr<N>) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> PartialEq<FixedStr<N>> for String {
    fn eq(&self, other: &FixedStr<N>) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> PartialOrd for FixedStr<N> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// UTF-8 orders its bytes as the characters they encode, which is how `str` orders, so ordering reads the bytes.
impl<const N: usize> Ord for FixedStr<N> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

// Hashed through `str`, not its bytes: what `str` feeds a hasher past its bytes is std's to choose, and a hash that
// differs from it misses every lookup by `&str`.
impl<const N: usize> Hash for FixedStr<N> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl<const N: usize> Schema for FixedStr<N> {
    const SHAPE: Shape = Shape::String;
    const RUST_TYPE: crate::RustType = crate::RustType::FixedStr { max_bytes: N };
}

impl<B: Boundary, const N: usize> Encode<B> for FixedStr<N> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        let out = out.bytes();
        write_count(out, self.len())?;
        out.extend_from_slice(self.as_bytes());
        Ok(())
    }
}

/// Reads a `String`'s bytes into the string, refusing more than `N` before taking them. Nothing is allocated, so
/// nothing is charged: the value is inline in whatever holds it, which is charged for it.
impl<B: Boundary, const N: usize> Decode<B> for FixedStr<N> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let length = read_count(input.input())? as usize;
        if length > N {
            return Err(DecodeError::Refused { name: "FixedStr", rule: "text longer than the string holds" });
        }

        let bytes = take_bytes(input.input(), length)?;
        let text = from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8)?;
        Self::try_from_str(text)
            .map_err(|_| DecodeError::Refused { name: "FixedStr", rule: "text longer than the string holds" })
    }
}

impl<const N: usize> Plain for FixedStr<N> {}

impl<B: Boundary, const N: usize> Element<B> for FixedStr<N> {}

// Written as its text, and ordered as that text is.
impl<const N: usize> Key for FixedStr<N> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, from_bytes, to_bytes};
    use alloc::collections::BTreeSet;
    use alloc::string::{String, ToString};
    use core::hash::BuildHasher;
    use std::collections::HashMap;
    use std::hash::RandomState;

    #[test]
    fn text_past_the_capacity_is_refused_whole() {
        // Catches a constructor that truncates instead of refusing, and an off-by-one at the capacity.
        assert_eq!(FixedStr::<4>::try_from_str("rust").map(|fixed| fixed.to_string()), Ok(String::from("rust")));
        assert_eq!(FixedStr::<4>::try_from_str("rusty"), Err(TooLong { length: 5, capacity: 4 }));
        // Four bytes of `é` and `é` fit; a fifth byte does not, though it is two characters and a half.
        assert_eq!(FixedStr::<4>::try_from_str("éé").map(|fixed| fixed.len()), Ok(4));
        assert!(FixedStr::<3>::try_from_str("éé").is_err());
        assert_eq!(FixedStr::<255>::try_from_str(&"a".repeat(255)).map(|fixed| fixed.len()), Ok(255));
    }

    #[test]
    fn a_write_past_the_capacity_fails_and_one_within_it_formats() {
        // Catches a formatted write that cuts its text short at the capacity instead of failing.
        use core::fmt::Write as _;

        let mut fixed = FixedStr::<8>::empty();
        assert_eq!(write!(fixed, "{}:{}", "ab", 80), Ok(()));
        assert_eq!(fixed, "ab:80");
        assert!(write!(fixed, "{}", 1234).is_err());
    }

    #[test]
    fn compares_orders_and_hashes_as_its_text() {
        // Catches comparisons that read the unused bytes or the length before the text, and a hash that differs
        // from `str`'s so a map lookup by `&str` misses.
        let short = FixedStr::<8>::from_static("ab");
        let long = FixedStr::<8>::from_static("b");
        assert!(short < long);
        assert_eq!(short, "ab");
        assert_eq!("ab", short);

        let state = RandomState::new();
        assert_eq!(state.hash_one(short), state.hash_one("ab"));

        let mut map = HashMap::new();
        map.insert(short, 1);
        assert_eq!(map.get("ab"), Some(&1));

        let set: BTreeSet<FixedStr<8>> = ["c", "a", "b"].into_iter().filter_map(|text| text.try_into().ok()).collect();
        assert_eq!(set.iter().map(FixedStr::as_str).collect::<String>(), "abc");
    }

    #[test]
    fn case_changes_keep_the_text_utf8() {
        // Catches a case change that touches bytes past the length or inside a multi-byte character.
        let mut fixed = FixedStr::<16>::from_static("Größe Ü");
        fixed.make_ascii_lowercase();
        assert_eq!(fixed, "größe Ü");
        fixed.make_ascii_uppercase();
        assert_eq!(fixed, "GRößE Ü");
    }

    #[test]
    fn is_written_as_the_string_of_its_text() {
        // Catches a codec that writes the whole array, or the length as one byte, instead of a `String`'s bytes.
        let fixed = FixedStr::<16>::from_static("hi");
        assert_eq!(to_bytes(&fixed), to_bytes(&String::from("hi")));

        let bytes = to_bytes(&String::from("rust")).unwrap_or_default();
        assert_eq!(from_bytes::<FixedStr<4>>(&bytes, &mut Budget::new(0)), Ok(FixedStr::from_static("rust")));
        assert_eq!(
            from_bytes::<FixedStr<3>>(&bytes, &mut Budget::new(0)),
            Err(DecodeError::Refused { name: "FixedStr", rule: "text longer than the string holds" })
        );
        assert_eq!(
            from_bytes::<FixedStr<4>>(&[0x01, 0x00, 0x00, 0x00, 0xFF], &mut Budget::new(0)),
            Err(DecodeError::InvalidUtf8)
        );
    }

    #[test]
    fn a_count_past_the_capacity_is_refused_before_its_bytes_are_read() {
        // Catches a decoder that trusts the count and reports the input as cut short instead of the text as long.
        let count_only = [0xFF, 0xFF, 0xFF, 0xFF];
        assert_eq!(
            from_bytes::<FixedStr<8>>(&count_only, &mut Budget::new(0)),
            Err(DecodeError::Refused { name: "FixedStr", rule: "text longer than the string holds" })
        );
    }

    #[cfg(feature = "json")]
    #[test]
    fn json_text_is_that_of_a_string() {
        // Catches a shape other than `String`'s, and JSON text past the capacity read as anything but a refusal.
        use crate::{SchemaNodes, from_json, to_json};

        let schema = SchemaNodes::of(&<FixedStr<8> as Schema>::SHAPE);
        let bytes = to_bytes(&FixedStr::<8>::from_static("en-GB")).unwrap_or_default();
        let json = to_json(&schema, &bytes, &mut Budget::new(1024)).unwrap_or_default();
        assert_eq!(json, r#""en-GB""#);

        let back = from_json(&schema, &json, &mut Budget::new(1024)).unwrap_or_default();
        assert_eq!(from_bytes::<FixedStr<8>>(&back, &mut Budget::new(0)), Ok(FixedStr::from_static("en-GB")));

        let long = from_json(&schema, r#""en-GB-oxendict""#, &mut Budget::new(1024)).unwrap_or_default();
        assert!(from_bytes::<FixedStr<8>>(&long, &mut Budget::new(0)).is_err());
    }
}
