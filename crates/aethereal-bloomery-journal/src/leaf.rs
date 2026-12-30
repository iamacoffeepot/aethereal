//! The artifacts of raw bytes and of UTF-8 text (ADR-0063).
//!
//! `Vec<u8>` and [`Str`] are plain data but not kinds, so neither has the kind id an artifact is framed with. These
//! two thin kinds are, so bytes and text are stored and cited as a [`Ref<Blob>`](crate::Ref) and a
//! [`Ref<Text>`](crate::Ref).

use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// Raw bytes, as an artifact (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.blob")]
pub struct Blob(pub Vec<u8>);

/// UTF-8 text, as an artifact (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.text")]
pub struct Text(pub Str);

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Digest, to_framed_bytes};
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn address_of_a_blob_is_pinned() {
        // Catches a change to the kind's key and id a blob is framed with, or to the hash of its framed bytes.
        // Tripwire: the address of the blob of bytes 1, 2, 3, the name of its file in every journal on disk (ADR-0063).
        let framed = to_framed_bytes(&Blob(vec![1, 2, 3])).unwrap_or_default();
        assert_eq!(Digest::of(&framed).to_string(), "267362d85134634db277f575d4e6c92cabe2a303ddb743a9db6542257f65fc2b");
    }
}
