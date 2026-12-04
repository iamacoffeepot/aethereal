//! `String` as plain data (ADR-0004), crossing only where text is not mail (ADR-0062).
//!
//! A `String` crosses `Bare`, so a setting and a frame to another engine may hold one, and the crates that own the
//! other boundaries state it beside their own: an actor's state (`Within`) and the journal's records (`Journaled`).
//! It does not cross between actors, where text is a `FixedStr`, a `Str`, a `BoundedStr`, or a `Utf8` blob.

use crate::plain::{read_count, take_bytes, write_text};
use crate::{Bare, Boundary, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Shape, Writer};
use alloc::string::String;
use core::str::from_utf8;

impl Schema for String {
    const SHAPE: Shape = Shape::String;
    const RUST_TYPE: crate::RustType = crate::RustType::String;
}

impl Encode<Bare> for String {
    fn encode(&self, out: &mut Writer<'_, Bare>) -> Result<(), EncodeError> {
        write_text(out.bytes(), self)
    }
}

/// Text borrowed is written as the `String` it would be: for writing text that is not held as one, such as a file
/// read into a blob, without making a `String` of it first.
impl<B: Boundary> Encode<B> for str {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        write_text(out.bytes(), self)
    }
}

impl Decode<Bare> for String {
    fn decode(input: &mut Reader<'_, Bare>) -> Result<Self, DecodeError> {
        read_text(input).map(Self::from)
    }
}

impl Plain for String {}

/// A `String` is an element at `Bare`, as it crosses there.
impl Element<Bare> for String {}

/// Reads text written as a count, then that many bytes of UTF-8, at any boundary, borrowed from the input (ADR-0002).
///
/// The budget is charged for the text's bytes before they are taken, as the text is copied out by whoever reads it: a
/// type held as text, such as an [`ActorPath`](crate::ActorPath), and a boundary that carries a `String` (ADR-0062).
pub fn read_text<'a, B: Boundary>(input: &mut Reader<'a, B>) -> Result<&'a str, DecodeError> {
    let length = read_count(input.input())? as usize;
    input.budget().charge(length)?;
    let bytes = take_bytes(input.input(), length)?;

    from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, from_bytes, to_bytes};

    #[test]
    fn string_is_count_then_utf8() {
        // Catches a string codec that writes bytes without their count.
        assert_eq!(to_bytes(&String::from("hi")), Ok(alloc::vec![0x02, 0x00, 0x00, 0x00, b'h', b'i']));
        assert_eq!(
            from_bytes::<String>(&[0x02, 0x00, 0x00, 0x00, b'h', b'i'], &mut Budget::new(16)),
            Ok(String::from("hi"))
        );
    }

    #[test]
    fn invalid_utf8_is_refused() {
        // Catches a decoder that builds a string from unchecked bytes.
        assert_eq!(
            from_bytes::<String>(&[0x01, 0x00, 0x00, 0x00, 0xFF], &mut Budget::new(16)),
            Err(DecodeError::InvalidUtf8)
        );
    }
}
