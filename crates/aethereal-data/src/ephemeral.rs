//! What an owner works out again rather than keep (ADR-0054): a value held beside plain state that is written as
//! nothing and read back as its default, so moving the owner onto new code, or taking its state out to seat it
//! elsewhere, drops it, and the owner works it out again. A screen's last tree and the fonts it decoded are such
//! values: neither is plain data, and both are made again by the next `Prepare`, the fonts by asking once more.

use crate::{Boundary, Decode, DecodeError, Encode, EncodeError, Plain, Reader, Schema, Shape, Writer};
use core::ops::{Deref, DerefMut};

/// `T`, held but not kept: written as nothing, and read back as `T::default()`.
#[derive(Debug, Default)]
pub struct Ephemeral<T>(T);

impl<T> Ephemeral<T> {
    /// Holds `value` until the next move drops it.
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// The value held.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> Deref for Ephemeral<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for Ephemeral<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// Nothing is written, so its shape is the empty tuple's.
impl<T> Schema for Ephemeral<T> {
    const SHAPE: Shape = Shape::Tuple { elements: &[] };
    const RUST_TYPE: crate::RustType =
        crate::RustType::Named { type_name: crate::TypeName::of::<Self>(), target: Some(crate::TypeName::of::<T>()) };
}

impl<T, B: Boundary> Encode<B> for Ephemeral<T> {
    fn encode(&self, _: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        Ok(())
    }
}

impl<T: Default, B: Boundary> Decode<B> for Ephemeral<T> {
    fn decode(_: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self(T::default()))
    }
}

impl<T: Default> Plain for Ephemeral<T> {}

#[cfg(test)]
mod tests {
    use super::Ephemeral;
    use crate::{Budget, from_bytes, to_bytes};
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn writes_nothing_and_reads_back_the_default() {
        // Catches a codec that writes the held value, or reads one back, so a move would carry what is not kept.
        let held = Ephemeral::new(vec![1_u32, 2, 3]);
        let bytes = to_bytes(&held).expect("nothing to write");
        let read = from_bytes::<Ephemeral<Vec<u32>>>(&bytes, &mut Budget::new(0)).expect("nothing to read");

        assert!(bytes.is_empty());
        assert!(read.into_inner().is_empty());
    }
}
