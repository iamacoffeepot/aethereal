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

impl Blob {
    /// How many bytes a blob whose plain bytes count `payload_bytes` holds, as a stat of its artifact says without its
    /// bytes: all but the `u32` count they are written after. None when that is fewer than any blob is written in.
    #[must_use]
    pub const fn byte_len_from_payload_bytes(payload_bytes: u64) -> Option<u64> {
        payload_bytes.checked_sub(size_of::<u32>() as u64)
    }
}

/// UTF-8 text, as an artifact (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.text")]
pub struct Text(pub Str);

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Digest, to_bytes, to_framed_bytes};
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn address_of_a_blob_is_pinned() {
        // Catches a change to the kind's key and id a blob is framed with, or to the hash of its framed bytes.
        // Tripwire: the address of the blob of bytes 1, 2, 3, the name of its file in every journal on disk (ADR-0063).
        let framed = to_framed_bytes(&Blob(vec![1, 2, 3])).unwrap_or_default();
        assert_eq!(Digest::of(&framed).to_string(), "267362d85134634db277f575d4e6c92cabe2a303ddb743a9db6542257f65fc2b");
    }

    #[test]
    fn a_blob_is_measured_from_its_payload_as_it_is_written() {
        // Catches a count written in another width than the measure takes off, so every file is stated at a wrong size.
        for count in [0_usize, 1, 255, 70_000] {
            let payload = to_bytes(&Blob(vec![7; count])).unwrap_or_default();
            assert_eq!(Blob::byte_len_from_payload_bytes(payload.len() as u64), Some(count as u64));
        }
        assert_eq!(Blob::byte_len_from_payload_bytes(3), None);
    }
}
