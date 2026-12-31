//! Cheap, bounded target inspection for actor-routed file viewers (Bloomery ADR-0007 / ADR-0009).
//!
//! Inspection reads only:
//! - the 16-byte ADR-0063 framed header (`peek_kind`) and a bounded UTF-8 prefix for file blobs,
//! - a bounded `ichor.asset.json` / `asset.json` `"kind"` / `"asset_kind"` field for a bundle, opened by that file or by
//!   its directory, and
//! - the normalized file extension from `TreePath`.

use aethereal_bloomery_stage::{AssetBundleKind, FileExtension, ViewerMatcher};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Budget, JsonView, KIND_PREFIX_BYTES, KindKey, Plain, peek_kind, read_json};
use core::str;
use std::collections::BTreeSet;

/// Maximum prefix bytes inspected when sniffing whether a file blob is valid UTF-8 text vs binary.
pub const UTF8_SNIFF_BYTES: usize = 4096;

/// Maximum byte size of an `asset.json` bundle descriptor inspected for `ViewerMatcher::AssetBundle`.
pub const MAX_ASSET_JSON_BYTES: usize = 64 * 1024;

/// The descriptors an asset bundle's directory may hold, the first of them it holds being the one read.
pub const BUNDLE_DESCRIPTORS: [&str; 2] = ["ichor.asset.json", "asset.json"];

/// How much of a descriptor is read: one byte past the most it may hold, so an oversized one is refused rather than read
/// cut short.
pub const DESCRIPTOR_READ_BYTES: u64 = MAX_ASSET_JSON_BYTES as u64 + 1;

/// JSON decode budget for inspecting `asset.json` bundle headers.
const ASSET_JSON_BUDGET_BYTES: usize = 128 * 1024;

/// Result of bounded target inspection for one file blob or directory bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.inspected_target")]
pub struct InspectedTarget {
    /// Detected typed matchers ordered from most specific (`Kind`) to least specific (`Extension`).
    pub matchers: Vec<ViewerMatcher>,
    /// Whether the inspected blob prefix looks like UTF-8 text (choosing `Text` vs `Hex` fallback).
    pub is_utf8_text: bool,
}

/// Whether `path` names an asset bundle's descriptor, whichever directory it is in.
#[must_use]
pub fn is_bundle_descriptor(path: &TreePath) -> bool {
    let file_name = path.as_str().rsplit('/').next().unwrap_or_default();

    BUNDLE_DESCRIPTORS.contains(&file_name)
}

/// How many bytes of a file at `path` are read to inspect it: a bundle's descriptor whole, and of any other file its
/// first [`UTF8_SNIFF_BYTES`].
#[must_use]
pub fn inspected_bytes(path: &TreePath) -> u64 {
    if is_bundle_descriptor(path) {
        DESCRIPTOR_READ_BYTES
    } else {
        UTF8_SNIFF_BYTES as u64
    }
}

/// Inspects a file blob's bytes using only bounded header checks:
/// - checks the 16-byte ADR-0063 framed header against `known_kind_keys` (avoiding spurious matches on plain text),
/// - reads the [`AssetBundleKind`] of a bundle's descriptor (`ichor.asset.json` or `asset.json`),
/// - extracts the normalized [`FileExtension`] from `path`, and
/// - sniffs whether the first [`UTF8_SNIFF_BYTES`] bytes are valid UTF-8 text without NUL bytes.
#[must_use]
pub fn inspect_blob_bytes(path: &TreePath, bytes: &[u8], known_kind_keys: &BTreeSet<KindKey>) -> InspectedTarget {
    let mut matchers = Vec::new();
    if bytes.len() >= KIND_PREFIX_BYTES {
        if let Ok(head) = peek_kind(&bytes[..KIND_PREFIX_BYTES]) {
            if known_kind_keys.contains(&head.key) {
                matchers.push(ViewerMatcher::Kind(head.key));
            }
        }
    }
    if is_bundle_descriptor(path) {
        matchers.extend(inspect_asset_json(bytes).map(ViewerMatcher::AssetBundle));
    }
    if let Some(ext) = FileExtension::from_path(path) {
        matchers.push(ViewerMatcher::Extension(ext));
    }
    let is_utf8_text = sniff_utf8_text(bytes);
    InspectedTarget { matchers, is_utf8_text }
}

/// Inspects a bounded `asset.json` file inside a directory bundle and extracts its normalized [`AssetBundleKind`].
#[must_use]
pub fn inspect_asset_json(bytes: &[u8]) -> Option<AssetBundleKind> {
    if bytes.is_empty() || bytes.len() > MAX_ASSET_JSON_BYTES {
        return None;
    }
    let text = str::from_utf8(bytes).ok()?;
    let mut budget = Budget::new(ASSET_JSON_BUDGET_BYTES);
    let tree = read_json(text, &mut budget).ok()?;
    let root = JsonView::root(&tree);
    let raw = root.field("kind").or_else(|| root.field("asset_kind"))?.text()?;
    AssetBundleKind::parse(raw)
}

/// Builds an [`InspectedTarget`] for a directory `Tree` containing an optional `asset.json` payload.
#[must_use]
pub fn inspect_tree_bundle(asset_json_bytes: Option<&[u8]>) -> InspectedTarget {
    let mut matchers = Vec::new();
    if let Some(bytes) = asset_json_bytes {
        if let Some(bundle_kind) = inspect_asset_json(bytes) {
            matchers.push(ViewerMatcher::AssetBundle(bundle_kind));
        }
    }
    InspectedTarget { matchers, is_utf8_text: true }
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
