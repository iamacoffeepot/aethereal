//! `Arc<[T]>` as plain data: a shared slice is its elements, written as the `Vec<T>` that holds them is, so sharing a
//! field's buffer changes neither its bytes nor its kind's id (ADR-0004).
//!
//! It crosses where a `Vec<T>` crosses: a shared byte slice, like a byte vector, crosses no boundary between actors.

use crate::plain::{charge_count, read_count, write_count};
use crate::{Bare, Boundary, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Shape, Writer};
use alloc::sync::Arc;

impl<T: Schema> Schema for Arc<[T]> {
    const SHAPE: Shape = T::SEQUENCE;
}

impl<B: Boundary, T: Encode<B> + Element<B>> Encode<B> for Arc<[T]> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        write_count(out.bytes(), self.len())?;
        T::encode_each(self, out)
    }
}

impl<B: Boundary, T: Decode<B> + Element<B>> Decode<B> for Arc<[T]> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let count = read_count(input.input())?;
        let length = charge_count::<T>(input.budget(), count)?;
        Ok(T::decode_each(input, length)?.into())
    }
}

impl<T: Plain + Element<Bare>> Plain for Arc<[T]> {}

impl<B: Boundary, T> Element<B> for Arc<[T]> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, KindId, from_bytes, to_bytes};
    use alloc::vec::Vec;

    #[derive(Debug, PartialEq, Plain)]
    #[kind(name = "aethereal.test.framed")]
    struct Owned {
        framed: Vec<u8>,
    }

    #[derive(Debug, PartialEq, Plain)]
    #[kind(name = "aethereal.test.framed")]
    struct Shared {
        framed: Arc<[u8]>,
    }

    #[test]
    fn a_shared_slice_is_written_and_read_as_its_vector() {
        // Catches a shared slice written with a marker or count of its own, so a field moved from a vector to a shared
        // slice would read none of the bytes kept before it moved.
        let owned = Owned { framed: alloc::vec![1, 2, 3] };
        let shared = Shared { framed: Arc::from([1, 2, 3].as_slice()) };
        let bytes = to_bytes(&owned);
        assert_eq!(to_bytes(&shared), bytes);
        let bytes = bytes.expect("the vector encodes");
        assert_eq!(from_bytes::<Shared>(&bytes, &mut Budget::new(64)), Ok(shared));
    }

    #[test]
    fn a_shared_slice_changes_no_kind_id() {
        // Tripwire: sharing a byte field's buffer leaves the layout, and so the kind id, as it was: still `Bytes`
        // (ADR-0004).
        assert_eq!(<Arc<[u8]> as Schema>::SHAPE, Shape::Bytes);
        assert_eq!(KindId::of::<Shared>(), KindId::of::<Owned>());
    }
}
