//! Typed blobs: a value's plain bytes behind the kind they are of (ADR-0063).
//!
//! Plain data does not describe itself (ADR-0002), so bytes that are kept say what they hold in one way everywhere:
//!
//! ```text
//! [KindKey (8 bytes, little-endian)][KindId (8 bytes, little-endian)][Plain payload bytes]
//! ```
//!
//! The key names the kind and the id its layout (ADR-0006), so a reader with only the bytes tells a blob of another
//! kind, [`FrameError::WrongKind`], from one of its own kind under another layout, [`FrameError::OutdatedLayout`].
//! [`peek_kind`] reads the head alone.
//!
//! A blob named by its content is named by [`framed_digest`], the [`Digest`] of the whole blob. The head binds the
//! kind's name and layout into it, so two kinds whose payloads happen to match are two blobs, and [`verify_framed`]
//! checks both the digest and the kind of a blob from its bytes alone.
//!
//! Use `frame` for journaled artifacts (whose [`SchemaNodes`](crate::SchemaNodes) live in a sidecar `schemas` table),
//! wire messages, and ephemeral blobs where both ends share a layout. For standalone persisted files on disk or in
//! repository branches that must survive layout evolution without an external schema table, wrap the blob in an
//! [`Envelope`](crate::Envelope) via [`to_envelope_bytes`](crate::to_envelope_bytes) and decode it via
//! [`from_envelope_bytes`](crate::from_envelope_bytes).

use crate::{Budget, DecodeError, Digest, EncodeError, Kind, KindId, KindKey, Plain, from_bytes, to_bytes};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// How many bytes a framed blob begins with before its payload: a [`KindHead`].
pub const KIND_PREFIX_BYTES: usize = 16;

/// What a framed blob says it holds: the 16 bytes it begins with, as plain data writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct KindHead {
    /// The key of the kind, which a named kind keeps whatever its layout.
    pub key: KindKey,
    /// The id of the kind at the layout the payload is written in.
    pub id: KindId,
}

impl KindHead {
    /// The head of a blob that holds a `K`.
    #[must_use]
    pub const fn of<K: Kind>() -> Self {
        Self { key: K::KEY, id: KindId::of::<K>() }
    }

    /// Whether a blob of this head is read where `expected` is.
    fn check(self, expected: Self) -> Result<(), FrameError> {
        if self.key != expected.key {
            return Err(FrameError::WrongKind { expected: expected.key, found: self.key });
        }
        if self.id != expected.id {
            return Err(FrameError::OutdatedLayout { kind: self.key, expected: expected.id, found: self.id });
        }

        Ok(())
    }
}

/// The blob that holds `payload`, the plain bytes of a value of the kind that `kind_key` and `kind_id` name.
#[must_use]
pub fn frame_bytes(kind_key: KindKey, kind_id: KindId, payload: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(KIND_PREFIX_BYTES + payload.len());
    framed.extend_from_slice(&kind_key.plain_bytes());
    framed.extend_from_slice(&kind_id.plain_bytes());
    framed.extend_from_slice(payload);

    framed
}

/// The digest that names the blob [`frame_bytes`] makes of `payload`: that of its head and payload together.
#[must_use]
pub fn framed_digest(kind_key: KindKey, kind_id: KindId, payload: &[u8]) -> Digest {
    Digest::of(&frame_bytes(kind_key, kind_id, payload))
}

/// The blob that holds `value`: its kind, then its plain bytes.
///
/// # Errors
///
/// `value` holds more than plain data can count.
pub fn to_framed_bytes<K: Plain + Kind>(value: &K) -> Result<Vec<u8>, EncodeError> {
    Ok(frame_bytes(K::KEY, KindId::of::<K>(), &to_bytes(value)?))
}

/// What the blob `framed` says it holds, its payload not looked at.
///
/// # Errors
///
/// [`FrameError::Truncated`] when the blob is shorter than its head.
pub fn peek_kind(framed: &[u8]) -> Result<KindHead, FrameError> {
    let (head, _) = split(framed)?;

    Ok(head)
}

/// The payload of the blob `framed`, once its head is that of `expected_key` and `expected_id`.
///
/// # Errors
///
/// [`FrameError::Truncated`], [`FrameError::WrongKind`], or [`FrameError::OutdatedLayout`]: the payload is not read.
pub fn unframe_bytes(framed: &[u8], expected_key: KindKey, expected_id: KindId) -> Result<&[u8], FrameError> {
    let (head, payload) = split(framed)?;
    head.check(KindHead { key: expected_key, id: expected_id })?;

    Ok(payload)
}

/// The payload of the blob `framed`, once its head is that of `K`.
///
/// # Errors
///
/// As [`unframe_bytes`].
pub fn unframe_kind<K: Kind>(framed: &[u8]) -> Result<&[u8], FrameError> {
    unframe_bytes(framed, K::KEY, KindId::of::<K>())
}

/// The payload of the blob `framed`, once its digest is `digest` and its head is that of `kind_key` and `kind_id`.
///
/// The digest is checked first: bytes whose digest is right were written as they are, so a head that is short or names
/// another kind is the caller's expectation that is wrong, not the bytes.
///
/// # Errors
///
/// [`VerifyError::DigestMismatch`] when the bytes are not those `digest` names, and [`VerifyError::Frame`] as
/// [`unframe_bytes`].
pub fn verify_framed(framed: &[u8], digest: Digest, kind_key: KindKey, kind_id: KindId) -> Result<&[u8], VerifyError> {
    let actual = Digest::of(framed);
    if actual != digest {
        return Err(VerifyError::DigestMismatch { expected: digest, actual });
    }

    Ok(unframe_bytes(framed, kind_key, kind_id)?)
}

/// The value the blob `framed` holds; what it allocates is charged to `budget`.
///
/// # Errors
///
/// As [`unframe_bytes`], and [`FrameError::Decode`] when the payload is not exactly one `K`.
pub fn from_framed_bytes<K: Plain + Kind>(framed: &[u8], budget: &mut Budget) -> Result<K, FrameError> {
    let payload = unframe_kind::<K>(framed)?;

    Ok(from_bytes(payload, budget)?)
}

/// The head of `framed`, and what follows it.
fn split(framed: &[u8]) -> Result<(KindHead, &[u8]), FrameError> {
    let Some((head, payload)) = framed.split_at_checked(KIND_PREFIX_BYTES) else {
        return Err(FrameError::Truncated { length: framed.len() });
    };
    // Two integers allocate nothing.
    let head = from_bytes(head, &mut Budget::new(0))?;

    Ok((head, payload))
}

/// Why a framed blob is not read as the kind it was expected to hold (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The blob is shorter than the head it begins with.
    Truncated {
        /// The bytes there are.
        length: usize,
    },
    /// The blob holds another kind altogether. A kind that is not named is keyed by its id (ADR-0006), so another
    /// layout of one is another kind here.
    WrongKind {
        /// The kind expected.
        expected: KindKey,
        /// The kind the blob says it holds.
        found: KindKey,
    },
    /// The blob holds the kind expected, written under another layout: it is made again from its source, or read by its
    /// fields' names with the schema it was written under (ADR-0054).
    OutdatedLayout {
        /// The kind, the same on both sides.
        kind: KindKey,
        /// The kind's id at the layout expected.
        expected: KindId,
        /// The kind's id at the layout the blob was written under.
        found: KindId,
    },
    /// The payload is not exactly one value of the kind.
    Decode(DecodeError),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { length } => {
                write!(f, "typed blob: {length} bytes are shorter than the {KIND_PREFIX_BYTES}-byte head")
            }
            Self::WrongKind { expected, found } => {
                let (expected, found) = (expected.plain_bytes(), found.plain_bytes());
                write!(f, "typed blob: holds the kind {found:02x?}, not {expected:02x?}")
            }
            Self::OutdatedLayout { kind, expected, found } => {
                let (kind, expected, found) = (kind.plain_bytes(), expected.plain_bytes(), found.plain_bytes());
                write!(f, "typed blob: the kind {kind:02x?} is laid out as {found:02x?}, not {expected:02x?}")
            }
            Self::Decode(error) => write!(f, "typed blob: {error}"),
        }
    }
}

impl Error for FrameError {}

impl From<DecodeError> for FrameError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

/// Why a framed blob is not the one its digest and kind were expected to name (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    /// The bytes' digest is not the one expected: they were changed, or are another blob's.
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
                write!(f, "typed blob: digest is {actual}, expected {expected}")
            }
            Self::Frame(error) => error.fmt(f),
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

    #[derive(Debug, PartialEq, Eq, Plain)]
    #[kind(name = "test.frame.note")]
    struct Note {
        pitch: u32,
        tags: Vec<u8>,
    }

    /// `Note` before it had tags.
    #[derive(Debug, PartialEq, Eq, Plain)]
    #[kind(name = "test.frame.note")]
    struct OlderNote {
        pitch: u32,
    }

    /// A `Note` in all but its name.
    #[derive(Debug, PartialEq, Eq, Plain)]
    #[kind(name = "test.frame.rest")]
    struct Rest {
        pitch: u32,
        tags: Vec<u8>,
    }

    fn note() -> Note {
        Note { pitch: 7, tags: Vec::from([1, 2]) }
    }

    #[test]
    fn a_blob_is_the_key_then_the_id_then_the_payload() -> Result<(), FrameError> {
        // Catches the two halves of the head swapped, which reads back all the same, and a head of another width.
        // Tripwire: every artifact's address and every kept file is fixed by this layout (ADR-0063).
        let framed = to_framed_bytes(&note()).unwrap_or_default();
        let expected =
            [&Note::KEY.plain_bytes()[..], &KindId::of::<Note>().plain_bytes(), &[7, 0, 0, 0], &[2, 0, 0, 0], &[1, 2]];
        assert_eq!(framed, expected.concat());

        assert_eq!(peek_kind(&framed)?, KindHead::of::<Note>());
        assert_eq!(unframe_kind::<Note>(&framed)?, &framed[KIND_PREFIX_BYTES..]);
        assert_eq!(from_framed_bytes::<Note>(&framed, &mut Budget::new(1024))?, note());

        Ok(())
    }

    #[test]
    fn another_kind_is_told_from_another_layout_of_the_same_one() {
        // Catches the id compared before the key, which takes every other kind for an outdated layout, and a kind whose
        // layout happens to match read as the one expected.
        let framed = to_framed_bytes(&note()).unwrap_or_default();
        let rest = from_framed_bytes::<Rest>(&framed, &mut Budget::new(1024));
        assert_eq!(rest, Err(FrameError::WrongKind { expected: Rest::KEY, found: Note::KEY }));

        let older = from_framed_bytes::<OlderNote>(&framed, &mut Budget::new(1024));
        let outdated = FrameError::OutdatedLayout {
            kind: Note::KEY,
            expected: KindId::of::<OlderNote>(),
            found: KindId::of::<Note>(),
        };
        assert_eq!(older, Err(outdated));
    }

    #[test]
    fn a_blob_cut_within_its_head_is_truncated_and_past_it_does_not_decode() {
        // Catches a head read past the end of a short blob, and a cut payload reported as another kind.
        let framed = to_framed_bytes(&note()).unwrap_or_default();
        for length in 0..KIND_PREFIX_BYTES {
            let truncated = FrameError::Truncated { length };
            assert_eq!(peek_kind(&framed[..length]), Err(truncated));
            assert_eq!(unframe_kind::<Note>(&framed[..length]), Err(truncated));
        }

        for length in KIND_PREFIX_BYTES..framed.len() {
            assert_eq!(peek_kind(&framed[..length]), Ok(KindHead::of::<Note>()));
            let cut = from_framed_bytes::<Note>(&framed[..length], &mut Budget::new(1024));
            assert_eq!(cut, Err(FrameError::Decode(DecodeError::UnexpectedEnd)), "cut to {length} bytes");
        }
    }

    #[test]
    fn a_payload_is_read_within_the_budget_it_is_given() {
        // Catches a decode under a budget of its own, which a hostile count then spends.
        let framed = to_framed_bytes(&note()).unwrap_or_default();
        let read = from_framed_bytes::<Note>(&framed, &mut Budget::new(1));
        assert_eq!(read, Err(FrameError::Decode(DecodeError::BudgetExceeded { requested: 2, remaining: 1 })));
    }

    #[test]
    fn a_digest_names_the_kind_with_the_payload() {
        // Catches a digest of the payload alone, under which two kinds of one layout share a name, and one that is not
        // the digest of the blob as it is kept.
        let payload = to_bytes(&note()).unwrap_or_default();
        let digest = framed_digest(Note::KEY, KindId::of::<Note>(), &payload);
        assert_eq!(digest, Digest::of(&to_framed_bytes(&note()).unwrap_or_default()));
        assert_ne!(digest, framed_digest(Rest::KEY, KindId::of::<Rest>(), &payload));
    }

    #[test]
    fn verify_returns_the_payload_of_the_expected_blob() {
        // Catches a verifier that hands back the head with the payload, or refuses bytes that are right.
        let framed = to_framed_bytes(&OlderNote { pitch: 7 }).unwrap_or_default();
        let verified = verify_framed(&framed, Digest::of(&framed), OlderNote::KEY, KindId::of::<OlderNote>());
        assert_eq!(verified, Ok(&[7, 0, 0, 0][..]));
    }

    #[test]
    fn verify_refuses_changed_bytes_before_it_reads_their_head() {
        // Catches a verifier that trusts the head without hashing what follows it, and one that reads the head first
        // and reports damage to it as another kind.
        let framed = to_framed_bytes(&note()).unwrap_or_default();
        let digest = Digest::of(&framed);
        for position in [0, KIND_PREFIX_BYTES] {
            let mut changed = framed.clone();
            changed[position] ^= 1;
            let mismatch = VerifyError::DigestMismatch { expected: digest, actual: Digest::of(&changed) };
            assert_eq!(verify_framed(&changed, digest, Note::KEY, KindId::of::<Note>()), Err(mismatch));
        }
    }

    #[test]
    fn verify_refuses_another_kind_and_another_layout_of_the_same_one() {
        // Catches a verifier that checks the digest and never the kind the caller expects to read the payload as, or
        // that checks its key and id against each other's place.
        let framed = to_framed_bytes(&note()).unwrap_or_default();
        let digest = Digest::of(&framed);
        let wrong = FrameError::WrongKind { expected: Rest::KEY, found: Note::KEY };
        assert_eq!(verify_framed(&framed, digest, Rest::KEY, KindId::of::<Rest>()), Err(VerifyError::Frame(wrong)));

        let outdated = FrameError::OutdatedLayout {
            kind: Note::KEY,
            expected: KindId::of::<OlderNote>(),
            found: KindId::of::<Note>(),
        };
        let older = verify_framed(&framed, digest, OlderNote::KEY, KindId::of::<OlderNote>());
        assert_eq!(older, Err(VerifyError::Frame(outdated)));
    }
}
