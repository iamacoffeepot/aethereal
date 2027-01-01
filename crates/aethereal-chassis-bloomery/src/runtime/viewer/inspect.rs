//! Cheap, bounded target inspection for actor-routed file viewers (Bloomery ADR-0003 / ADR-0004).
//!
//! Inspection reads only:
//! - the 16-byte ADR-0063 framed header (or inner [`Envelope`](aethereal_data::Envelope) header via
//!   [`peek_blob_kind_key`]) and a bounded UTF-8 prefix for file blobs,
//! - the `ichor.asset.bin` binary `Envelope` manifest inside an opened bundle directory (dispatching directly off its
//!   inner `KindKey` via `ViewerMatcher::Kind`), and
//! - the normalized file extension from `TreePath`.

use aethereal_bloomery_stage::{FileExtension, ViewerMatcher, peek_blob_kind_key};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{KindKey, Plain};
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

/// Inspects a file blob's bytes using only bounded header checks:
/// - checks the 16-byte ADR-0063 framed header (or inner [`Envelope`](aethereal_data::Envelope) header) against
///   `known_kind_keys` (avoiding spurious matches on plain text),
/// - extracts the normalized [`FileExtension`] from `path`, and
/// - sniffs whether the first [`UTF8_SNIFF_BYTES`] bytes are valid UTF-8 text without NUL bytes.
#[must_use]
pub fn inspect_blob_bytes(path: &TreePath, bytes: &[u8], known_kind_keys: &BTreeSet<KindKey>) -> InspectedTarget {
    let mut matchers = Vec::new();
    if let Some(kind_key) = peek_blob_kind_key(bytes) {
        if known_kind_keys.contains(&kind_key) {
            matchers.push(ViewerMatcher::Kind(kind_key));
        }
    }
    if let Some(ext) = FileExtension::from_path(path) {
        matchers.push(ViewerMatcher::Extension(ext));
    }
    let is_utf8_text = sniff_utf8_text(bytes);
    InspectedTarget { matchers, is_utf8_text }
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
