//! Plain wire codec for [`Rope`] at [`Bare`] (`Shape::String`, zero-flatten chunk streaming, ADR-0004 & ADR-0062).

use super::Rope;
use crate::plain::{read_text, write_count};
use crate::{Bare, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Shape, Writer};

impl Schema for Rope {
    const SHAPE: Shape = Shape::String;
}

impl Encode<Bare> for Rope {
    fn encode(&self, out: &mut Writer<'_, Bare>) -> Result<(), EncodeError> {
        write_count(out.bytes(), self.len())?;
        for chunk in self.chunks() {
            out.bytes().extend_from_slice(chunk.as_bytes());
        }
        Ok(())
    }
}

impl Decode<Bare> for Rope {
    fn decode(input: &mut Reader<'_, Bare>) -> Result<Self, DecodeError> {
        read_text(input).map(Self::copy_str)
    }
}

impl Plain for Rope {}

/// A `Rope` is an element at `Bare`, as `String` is (ADR-0062).
impl Element<Bare> for Rope {}
