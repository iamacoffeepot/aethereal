//! An artifact's framed bytes and its address (ADR-0063).
//!
//! An artifact is stored as a typed blob of `aethereal-data`, [`frame_bytes`], its kind's key and id and then its plain
//! payload:
//!
//! ```text
//! [KindKey (8 bytes)][KindId (8 bytes)][Plain payload bytes]
//! ```
//!
//! and is named by the [`Digest`] of those framed bytes. The prefix binds the kind's name and layout into the digest,
//! so two kinds whose payloads happen to match are two artifacts, and a reader with only the bytes checks both the
//! digest and the kind.

use aethereal_data::{
    Digest, EncodeError, FrameError, Kind, KindId, KindKey, Plain, frame_bytes, to_framed_bytes, unframe_bytes,
};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// The bytes of the kind's key and id an artifact's framed bytes begin with.
pub const PREFIX_BYTES: usize = aethereal_data::KIND_PREFIX_BYTES;

/// How many bytes a value read back from its plain bytes may allocate for each byte it is written in: a value in memory
/// is larger than its bytes by a bounded factor (a count of 4 bytes stands for a vector of 24, an erased reference of 48
/// is one of 48), and no factor of the journal's types reaches this. A batch's reader and a program's are budgeted by
/// it (ADR-0063, ADR-0064).
pub const BYTES_PER_WRITTEN: usize = 16;

/// The framed bytes of the payload `payload` of the kind `kind_key` and `kind_id` name.
#[must_use]
pub fn frame(kind_key: KindKey, kind_id: KindId, payload: &[u8]) -> Vec<u8> {
    frame_bytes(kind_key, kind_id, payload)
}

/// The address of the payload `payload` of the kind `kind_key` and `kind_id` name: the digest of its framed bytes.
#[must_use]
pub fn address(kind_key: KindKey, kind_id: KindId, payload: &[u8]) -> Digest {
    Digest::of(&frame(kind_key, kind_id, payload))
}

/// The framed bytes of `value`: its kind's key and id, then its plain bytes.
pub fn frame_value<K: Plain + Kind>(value: &K) -> Result<Vec<u8>, EncodeError> {
    to_framed_bytes(value)
}

/// The payload of `framed`, once its digest is `digest` and it begins with `kind_key` and `kind_id`.
///
/// The digest is checked first: bytes whose digest is right were written as they are, so a prefix that is short or
/// names another kind is the caller's expectation that is wrong, not the bytes.
pub fn verify(framed: &[u8], digest: Digest, kind_key: KindKey, kind_id: KindId) -> Result<&[u8], VerifyError> {
    let actual = Digest::of(framed);
    if actual != digest {
        return Err(VerifyError::DigestMismatch { expected: digest, actual });
    }

    Ok(unframe_bytes(framed, kind_key, kind_id)?)
}

/// Why framed bytes are not the artifact they were expected to be (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    /// The bytes' digest is not the one expected: they were changed, or are another artifact's.
    DigestMismatch {
        /// The digest expected.
        expected: Digest,
        /// The digest of the bytes.
        actual: Digest,
    },
    /// The bytes are those the digest names, and are not framed as the kind expected.
    Frame(FrameError),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DigestMismatch { expected, actual } => {
                write!(f, "artifact digest is {actual}, expected {expected}")
            }
            Self::Frame(error) => write!(f, "artifact is not of the kind expected: {error}"),
        }
    }
}

impl Error for VerifyError {}

impl From<FrameError> for VerifyError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Blob;
    use crate::samples::{Count, CountWide, Tally};
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn address_is_pinned() {
        // Catches a change to the kind's key and id an artifact is framed with, or to the hash of its framed bytes.
        // Tripwire: the address of the blob of bytes 1, 2, 3, the name of its file in every journal on disk (ADR-0063).
        let framed = frame_value(&Blob(vec![1, 2, 3])).unwrap_or_default();
        assert_eq!(Digest::of(&framed).to_string(), "267362d85134634db277f575d4e6c92cabe2a303ddb743a9db6542257f65fc2b");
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
        assert_eq!(verify(&framed, Digest::of(&framed), Count::KEY, KindId::of::<Count>()), Ok(&[7, 0, 0, 0][..]));
    }

    #[test]
    fn verify_refuses_tampered_bytes() {
        // Catches a verifier that trusts the prefix without hashing what follows it.
        let framed = frame_value(&Count { value: 7 }).unwrap_or_default();
        let digest = Digest::of(&framed);
        let mut tampered = framed;
        tampered[PREFIX_BYTES] = 8;
        assert_eq!(
            verify(&tampered, digest, Count::KEY, KindId::of::<Count>()),
            Err(VerifyError::DigestMismatch { expected: digest, actual: Digest::of(&tampered) })
        );
    }

    #[test]
    fn verify_refuses_another_kind_and_another_layout_of_the_same_one() {
        // Catches a verifier that checks the digest and never the kind the caller expects to read the payload as, or
        // that checks its key and id against each other's place.
        let framed = frame_value(&Tally { value: 7 }).unwrap_or_default();
        assert_eq!(
            verify(&framed, Digest::of(&framed), Count::KEY, KindId::of::<Count>()),
            Err(VerifyError::Frame(FrameError::WrongKind { expected: Count::KEY, found: Tally::KEY }))
        );

        let framed = frame_value(&CountWide { value: 7, extra: 0 }).unwrap_or_default();
        let outdated = FrameError::OutdatedLayout {
            kind: Count::KEY,
            expected: KindId::of::<Count>(),
            found: KindId::of::<CountWide>(),
        };
        assert_eq!(
            verify(&framed, Digest::of(&framed), Count::KEY, KindId::of::<Count>()),
            Err(VerifyError::Frame(outdated))
        );
    }
}
