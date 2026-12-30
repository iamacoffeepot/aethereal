//! Cheap, bounded target inspection for actor-routed file viewers (Bloomery ADR-0007 / ADR-0009).
//!
//! Inspection reads only:
//! - the 16-byte ADR-0063 framed header (`peek_kind`) and a bounded UTF-8 prefix for file blobs,
//! - a bounded `asset.json` `"kind"` / `"asset_kind"` field for bundle directories, and
//! - the normalized file extension from `TreePath`.

use aethereal_bloomery_bundle::{BloomManifest, BloomViewerMatcher};
use aethereal_bloomery_stage::{AssetBundleKind, FileExtension, ViewerMatcher, ViewerOrigin, ViewerSpec};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Budget, JsonView, KIND_PREFIX_BYTES, KindKey, Plain, peek_kind, read_json};
use core::str;
use std::collections::BTreeSet;

/// Maximum prefix bytes inspected when sniffing whether a file blob is valid UTF-8 text vs binary.
pub const UTF8_SNIFF_BYTES: usize = 4096;

/// Maximum byte size of an `asset.json` bundle descriptor inspected for `ViewerMatcher::AssetBundle`.
pub const MAX_ASSET_JSON_BYTES: usize = 64 * 1024;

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

/// Inspects a file blob's bytes using only bounded header checks:
/// - checks the 16-byte ADR-0063 framed header against `known_kind_keys` (avoiding spurious matches on plain text),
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

/// Converts a `.bloom` manifest's `[[viewers]]` entries into typed [`ViewerSpec`] registrations for `origin`.
#[must_use]
pub fn specs_from_manifest(manifest: &BloomManifest, origin: ViewerOrigin) -> Vec<ViewerSpec> {
    let mut specs = Vec::with_capacity(manifest.viewers.len());
    for entry in &manifest.viewers {
        let mut matchers = Vec::with_capacity(entry.matchers.len());
        for raw in &entry.matchers {
            match raw {
                BloomViewerMatcher::Kind(kind_name) => {
                    matchers.push(ViewerMatcher::Kind(KindKey::name(kind_name)));
                }
                BloomViewerMatcher::AssetBundle(bundle) => {
                    if let Some(parsed) = AssetBundleKind::parse(bundle.as_str()) {
                        matchers.push(ViewerMatcher::AssetBundle(parsed));
                    }
                }
                BloomViewerMatcher::Extension(ext) => {
                    if let Some(parsed) = FileExtension::parse(ext.as_str()) {
                        matchers.push(ViewerMatcher::Extension(parsed));
                    }
                }
            }
        }
        if !matchers.is_empty() {
            specs.push(ViewerSpec {
                actor_kind: entry.actor_kind.clone(),
                label: entry.label.clone(),
                matchers,
                supports_probe_pin: entry.supports_probe_pin,
                origin,
            });
        }
    }
    specs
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
