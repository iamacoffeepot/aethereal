//! An artifact's framed bytes and its address (ADR-0063).
//!
//! An artifact is stored as its kind's id, the 8 bytes plain data writes it as, then its plain payload:
//!
//! ```text
//! [KindId::of::<K>().plain_bytes() (8 bytes)][Plain payload bytes]
//! ```
//!
//! and is named by the [`Digest`] of those framed bytes. The prefix binds the kind's name and layout into the digest,
//! so two kinds whose payloads happen to match are two artifacts, and a reader with only the bytes checks both the
//! digest and the kind.

use aethereal_data::{Digest, EncodeError, Kind, KindId, Plain, to_bytes};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// The bytes of the kind id an artifact's framed bytes begin with.
pub const PREFIX_BYTES: usize = 8;

/// How many bytes a value read back from its plain bytes may allocate for each byte it is written in: a value in memory
/// is larger than its bytes by a bounded factor (a count of 4 bytes stands for a vector of 24, an erased reference of 48
/// is one of 48), and no factor of the journal's types reaches this. A batch's reader and a program's are budgeted by
/// it (ADR-0063, ADR-0064).
pub const BYTES_PER_WRITTEN: usize = 16;

/// The framed bytes of the payload `payload` of the kind `kind_id`: the id's 8 bytes, then the payload.
#[must_use]
pub fn frame(kind_id: KindId, payload: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(PREFIX_BYTES + payload.len());
    framed.extend_from_slice(&kind_id.plain_bytes());
    framed.extend_from_slice(payload);
    framed
}

/// The address of the payload `payload` of the kind `kind_id`: the digest of its framed bytes.
#[must_use]
pub fn address(kind_id: KindId, payload: &[u8]) -> Digest {
    Digest::of(&frame(kind_id, payload))
}

/// The framed bytes of `value`: its kind's id, then its plain bytes.
pub fn frame_value<K: Plain + Kind>(value: &K) -> Result<Vec<u8>, EncodeError> {
    Ok(frame(KindId::of::<K>(), &to_bytes(value)?))
}

/// The payload of `framed`, once its digest is `digest` and it begins with `kind_id`'s bytes.
///
/// The digest is checked first: bytes whose digest is right were written as they are, so a prefix that is short or
/// names another kind is the caller's expectation that is wrong, not the bytes.
pub fn verify(framed: &[u8], digest: Digest, kind_id: KindId) -> Result<&[u8], FrameError> {
    let actual = Digest::of(framed);
    if actual != digest {
        return Err(FrameError::DigestMismatch { expected: digest, actual });
    }

    let Some((prefix, payload)) = framed.split_first_chunk::<PREFIX_BYTES>() else {
        return Err(FrameError::Truncated { length: framed.len() });
    };

    if *prefix != kind_id.plain_bytes() {
        return Err(FrameError::KindMismatch { expected: kind_id, actual: *prefix });
    }

    Ok(payload)
}

/// Why framed bytes are not the artifact they were expected to be (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The bytes' digest is not the one expected: they were changed, or are another artifact's.
    DigestMismatch {
        /// The digest expected.
        expected: Digest,
        /// The digest of the bytes.
        actual: Digest,
    },
    /// The bytes are shorter than the kind id they begin with.
    Truncated {
        /// The bytes there are.
        length: usize,
    },
    /// The bytes begin with another kind's id.
    KindMismatch {
        /// The kind expected.
        expected: KindId,
        /// The 8 bytes the bytes begin with.
        actual: [u8; PREFIX_BYTES],
    },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DigestMismatch { expected, actual } => {
                write!(f, "artifact digest is {actual}, expected {expected}")
            }
            Self::Truncated { length } => {
                write!(f, "artifact of {length} bytes is shorter than its {PREFIX_BYTES}-byte kind id")
            }
            Self::KindMismatch { expected, actual } => {
                write!(f, "artifact kind id is {actual:02x?}, expected {:02x?}", expected.plain_bytes())
            }
        }
    }
}

impl Error for FrameError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Blob;
    use crate::samples::{Count, Tally};
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn framed_bytes_are_the_kind_id_then_the_payload() {
        // Catches a prefix of another width or byte order, or the payload written before it.
        // Tripwire: an artifact's bytes on disk and its address are fixed by this layout (ADR-0063).
        let framed = frame_value(&Count { value: 7 }).unwrap_or_default();
        let mut expected = KindId::of::<Count>().plain_bytes().to_vec();
        expected.extend_from_slice(&[7, 0, 0, 0]);
        assert_eq!(framed, expected);
    }

    #[test]
    fn address_is_pinned() {
        // Catches a change to the kind id an artifact is framed with, or to the hash of its framed bytes.
        // Tripwire: the address of the blob of bytes 1, 2, 3, the name of its file in every journal on disk (ADR-0063).
        let framed = frame_value(&Blob(vec![1, 2, 3])).unwrap_or_default();
        assert_eq!(Digest::of(&framed).to_string(), "cc94d79a2fa648315f885a79eca46576bb318bd11990ec1e28db9c4481061315");
    }

    #[test]
    fn same_payload_of_two_kinds_is_two_artifacts() {
        // Catches an address of the payload alone, under which two kinds of one layout share an artifact.
        let count = frame_value(&Count { value: 7 }).unwrap_or_default();
        let tally = frame_value(&Tally { value: 7 }).unwrap_or_default();
        assert_ne!(Digest::of(&count), Digest::of(&tally));
    }

    #[test]
    fn verify_returns_the_payload_of_the_expected_artifact() {
        // Catches a verifier that hands back the prefix with the payload, or refuses bytes that are right.
        let framed = frame_value(&Count { value: 7 }).unwrap_or_default();
        assert_eq!(verify(&framed, Digest::of(&framed), KindId::of::<Count>()), Ok(&[7, 0, 0, 0][..]));
    }

    #[test]
    fn verify_refuses_tampered_bytes() {
        // Catches a verifier that trusts the prefix without hashing what follows it.
        let framed = frame_value(&Count { value: 7 }).unwrap_or_default();
        let digest = Digest::of(&framed);
        let mut tampered = framed;
        tampered[PREFIX_BYTES] = 8;
        assert_eq!(
            verify(&tampered, digest, KindId::of::<Count>()),
            Err(FrameError::DigestMismatch { expected: digest, actual: Digest::of(&tampered) })
        );
    }

    #[test]
    fn verify_refuses_another_kind() {
        // Catches a verifier that checks the digest and never the kind the caller expects to read the payload as.
        let framed = frame_value(&Tally { value: 7 }).unwrap_or_default();
        assert_eq!(
            verify(&framed, Digest::of(&framed), KindId::of::<Count>()),
            Err(FrameError::KindMismatch {
                expected: KindId::of::<Count>(),
                actual: KindId::of::<Tally>().plain_bytes()
            })
        );
    }

    #[test]
    fn verify_refuses_bytes_shorter_than_the_prefix() {
        // Catches a verifier that slices past the end of bytes too short to hold a kind id.
        let short = [1, 2, 3];
        assert_eq!(verify(&short, Digest::of(&short), KindId::of::<Count>()), Err(FrameError::Truncated { length: 3 }));
    }
}
