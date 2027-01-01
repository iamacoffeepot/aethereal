//! Cheap, bounded target inspection for actor-routed file viewers (Bloomery ADR-0003 / ADR-0004).
//!
//! Inspection reads only:
//! - the 16-byte ADR-0063 framed header (or inner [`Envelope`](aethereal_data::Envelope) header) and a bounded UTF-8
//!   prefix for file blobs,
//! - the `ichor.asset.bin` binary `Envelope` manifest inside an opened bundle directory (dispatching directly off its
//!   inner `KindKey` via `ViewerMatcher::Kind`), and
//! - the normalized file extension from `TreePath`.

use aethereal_bloomery_stage::{FileExtension, ViewerMatcher, peek_blob_kind_key};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Envelope, KIND_PREFIX_BYTES, Kind, KindId, KindKey, Plain, peek_envelope_kind, peek_kind};
use core::str;
use std::collections::BTreeSet;

/// Maximum prefix bytes inspected when sniffing whether a file blob is valid UTF-8 text vs binary, or peeking an
/// [`Envelope`](aethereal_data::Envelope) header.
pub const UTF8_SNIFF_BYTES: usize = 4096;

/// Result of bounded target inspection for one file blob or directory bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.inspected_target")]
pub struct InspectedTarget {
    /// Detected typed matchers ordered from most specific (`Kind`) to least specific (`Extension`).
    pub matchers: Vec<ViewerMatcher>,
    /// Whether the inspected blob prefix looks like UTF-8 text (choosing `Text` vs `Hex` fallback).
    pub is_utf8_text: bool,
}

/// How many bytes of a file at `path` are read to inspect it: its first [`UTF8_SNIFF_BYTES`].
#[must_use]
pub const fn inspected_bytes(_path: &TreePath) -> u64 {
    UTF8_SNIFF_BYTES as u64
}

/// Inspects a file blob's bytes using only bounded header checks:
/// - checks the 16-byte ADR-0063 framed header (or inner [`Envelope`] header) against `known_kind_keys` (avoiding
///   spurious matches on plain text),
/// - emits [`ViewerMatcher::AnyEnvelope`] for any valid self-describing [`Envelope`] blob (including bounded prefixes),
/// - extracts the normalized [`FileExtension`] from `path`, and
/// - sniffs whether the first [`UTF8_SNIFF_BYTES`] bytes are valid UTF-8 text without NUL bytes.
#[must_use]
pub fn inspect_blob_bytes(path: &TreePath, bytes: &[u8], known_kind_keys: &BTreeSet<KindKey>) -> InspectedTarget {
    let mut matchers = Vec::new();
    match inspect_blob_frame(bytes) {
        InspectedFrame::Unframed => {}
        InspectedFrame::BareKind(kind_key) => {
            if known_kind_keys.contains(&kind_key) {
                matchers.push(ViewerMatcher::Kind(kind_key));
            }
        }
        InspectedFrame::Envelope { inner_key } => {
            if known_kind_keys.contains(&inner_key) {
                matchers.push(ViewerMatcher::Kind(inner_key));
            }
            matchers.push(ViewerMatcher::AnyEnvelope);
        }
        InspectedFrame::EnvelopeTruncatedSchema => {
            matchers.push(ViewerMatcher::AnyEnvelope);
        }
    }
    if let Some(ext) = FileExtension::from_path(path) {
        matchers.push(ViewerMatcher::Extension(ext));
    }
    let is_utf8_text = sniff_utf8_text(bytes);
    InspectedTarget { matchers, is_utf8_text }
}

/// Framed header shape detected from the bounded blob prefix.
enum InspectedFrame {
    /// Not a valid ADR-0063 framed blob or envelope.
    Unframed,
    /// Bare 16-byte framed blob (such as `.sculpt`) carrying its `KindKey`.
    BareKind(KindKey),
    /// Valid self-describing [`Envelope`] whose inner 16-byte `KindHead` was decoded.
    Envelope { inner_key: KindKey },
    /// Bounded [`UTF8_SNIFF_BYTES`] prefix of a valid [`Envelope`] whose embedded schema extends past the sniff cap.
    EnvelopeTruncatedSchema,
}

/// Inspects the leading frame of a bare 16-byte framed blob, a `.sculpt` file, or an [`Envelope`]-wrapped blob
/// (ADR-0063), including when `bytes` is a bounded [`UTF8_SNIFF_BYTES`] prefix shorter than the full file.
fn inspect_blob_frame(bytes: &[u8]) -> InspectedFrame {
    let Some(prefix) = bytes.get(..KIND_PREFIX_BYTES) else {
        return InspectedFrame::Unframed;
    };
    let Ok(head) = peek_kind(prefix) else {
        return InspectedFrame::Unframed;
    };
    if head.key != Envelope::KEY {
        return InspectedFrame::BareKind(head.key);
    }
    if head.id != KindId::of::<Envelope>() {
        return InspectedFrame::Unframed;
    }
    if let Ok(inner) = peek_envelope_kind(bytes) {
        return InspectedFrame::Envelope { inner_key: inner.key };
    }
    // Larger envelopes are truncated to `UTF8_SNIFF_BYTES` during inspection; reject short malformed blobs rather than
    // mistaking them for truncated prefixes.
    if bytes.len() < UTF8_SNIFF_BYTES {
        return InspectedFrame::Unframed;
    }
    if let Some(inner_key) = peek_blob_kind_key(bytes) {
        return InspectedFrame::Envelope { inner_key };
    }
    let Some(body) = bytes.get(KIND_PREFIX_BYTES..) else {
        return InspectedFrame::Unframed;
    };
    let Some(len_bytes) = body.get(..4).and_then(|slice| <[u8; 4]>::try_from(slice).ok()) else {
        return InspectedFrame::Unframed;
    };
    let schema_length = u32::from_le_bytes(len_bytes) as usize;
    if schema_length == 0 {
        return InspectedFrame::Unframed;
    }

    InspectedFrame::EnvelopeTruncatedSchema
}

/// Builds an [`InspectedTarget`] for a directory `Tree` containing an optional binary `ichor.asset.bin` manifest
/// envelope payload, dispatching directly off its inner `KindKey` via `ViewerMatcher::Kind`.
#[must_use]
pub fn inspect_directory_manifest(
    manifest_bytes: Option<&[u8]>,
    known_kind_keys: &BTreeSet<KindKey>,
) -> InspectedTarget {
    let mut matchers = Vec::new();
    if let Some(bytes) = manifest_bytes {
        if let Some(kind_key) = peek_blob_kind_key(bytes) {
            if known_kind_keys.contains(&kind_key) {
                matchers.push(ViewerMatcher::Kind(kind_key));
            }
        }
    }
    InspectedTarget { matchers, is_utf8_text: false }
}

/// Sniffs whether `bytes` looks like UTF-8 text within the first [`UTF8_SNIFF_BYTES`] bytes (rejecting NUL bytes while
/// tolerating a valid multibyte UTF-8 sequence split right at the prefix cap).
#[must_use]
pub fn sniff_utf8_text(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(UTF8_SNIFF_BYTES)];
    if sample.contains(&0) {
        return false;
    }
    match str::from_utf8(sample) {
        Ok(_) => true,
        Err(err) => err.error_len().is_none() && sample.len() == UTF8_SNIFF_BYTES,
    }
}
