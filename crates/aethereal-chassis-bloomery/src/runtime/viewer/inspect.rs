//! Cheap, bounded target inspection for actor-routed file viewers (Bloomery ADR-0007).
//!
//! Inspection reads only:
//! - the 16-byte ADR-0063 framed header (`peek_kind`) and a bounded UTF-8 prefix for file blobs,
//! - a bounded `asset.json` `"kind"` / `"asset_kind"` field for bundle directories, and
//! - the normalized file extension from `TreePath`.

use aethereal_bloomery_bundle::fs::parse_bloom_toml;
use aethereal_bloomery_bundle::{BloomManifest, BloomViewerMatcher};
use aethereal_bloomery_stage::{AssetBundleKind, FileExtension, ViewerMatcher, ViewerOrigin, ViewerSpec};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Budget, JsonView, KIND_PREFIX_BYTES, KindKey, KindName, Plain, Str, peek_kind, read_json, text};
use std::collections::BTreeSet;

/// Maximum prefix bytes inspected when sniffing whether a file blob is valid UTF-8 text vs binary.
pub const UTF8_SNIFF_BYTES: usize = 4096;

/// Maximum byte size of an `asset.json` bundle descriptor inspected for `ViewerMatcher::AssetBundle`.
pub const MAX_ASSET_JSON_BYTES: usize = 64 * 1024;

/// Maximum byte size of a `bloom.toml` manifest inspected for a runnable app target (Bloomery ADR-0008).
pub const MAX_BLOOM_MANIFEST_BYTES: usize = 64 * 1024;

/// Maximum JSON decode budget when reading `asset.json`.
const ASSET_JSON_BUDGET_BYTES: usize = 128 * 1024;

/// Runnable Bloomery app declared by a `bloom.toml` manifest (Bloomery ADR-0008).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.runnable_app")]
pub struct RunnableAppSpec {
    /// Entry screen actor kind declared in `bloom.toml` (`[entry] actor_kind`).
    pub actor_kind: KindName,
    /// Human-readable `"View as"` label (for example `"App (Pong)"` or `"App"`).
    pub label: Str,
}

/// Result of inspecting one file blob or bundle directory target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.inspected_target")]
pub struct InspectedTarget {
    /// Detected typed matchers ordered from most specific (`Kind` -> `AssetBundle` -> `Extension`).
    pub matchers: Vec<ViewerMatcher>,
    /// Whether the inspected bytes appear to be valid UTF-8 text (determines `BuiltinViewer::Text` vs `Hex` fallback).
    pub is_utf8_text: bool,
    /// Runnable app entry point when the target is a `bloom.toml` file or a directory containing `bloom.toml`.
    pub runnable_app: Option<RunnableAppSpec>,
}

/// Inspects a single file blob's bytes and path using bounded reads only.
///
/// A 16-byte ADR-0063 framed header is emitted as [`ViewerMatcher::Kind`] only when its 64-bit [`KindKey`] matches a
/// registered viewer matcher in `known_kind_keys`, preventing arbitrary UTF-8 source files from surfacing spurious
/// kind keys in Settings or `"View as"` menus.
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
    let runnable_app = if is_bloom_toml_path(path) {
        inspect_bloom_toml(bytes)
    } else {
        None
    };

    InspectedTarget { matchers, is_utf8_text, runnable_app }
}

/// Inspects an `asset.json` payload inside a bundle directory `Tree` and extracts its validated [`AssetBundleKind`].
#[must_use]
pub fn inspect_asset_json(bytes: &[u8]) -> Option<AssetBundleKind> {
    if bytes.is_empty() || bytes.len() > MAX_ASSET_JSON_BYTES {
        return None;
    }
    let text = core::str::from_utf8(bytes).ok()?;
    let mut budget = Budget::new(ASSET_JSON_BUDGET_BYTES);
    let tree = read_json(text, &mut budget).ok()?;
    let root = JsonView::root(&tree);
    let raw = root.field("kind").or_else(|| root.field("asset_kind"))?.text()?;
    AssetBundleKind::parse(raw)
}

/// Returns whether `path` names a `bloom.toml` manifest at the root or inside any subdirectory.
#[must_use]
pub fn is_bloom_toml_path(path: &TreePath) -> bool {
    let raw = path.as_str();
    raw == "bloom.toml" || raw.ends_with("/bloom.toml")
}

/// Inspects a bounded `bloom.toml` manifest and extracts its runnable entry screen actor (Bloomery ADR-0008).
#[must_use]
pub fn inspect_bloom_toml(bytes: &[u8]) -> Option<RunnableAppSpec> {
    if bytes.is_empty() || bytes.len() > MAX_BLOOM_MANIFEST_BYTES {
        return None;
    }
    let raw = core::str::from_utf8(bytes).ok()?;
    let manifest = parse_bloom_toml(raw).ok()?;
    let label = if manifest.title.is_empty() {
        Str::from_static("App")
    } else {
        text!("App ({})", manifest.title)
    };
    Some(RunnableAppSpec { actor_kind: manifest.entry.actor_kind, label })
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
    InspectedTarget { matchers, is_utf8_text: true, runnable_app: None }
}

/// Builds an [`InspectedTarget`] for a directory `Tree` containing a `bloom.toml` runnable app manifest.
#[must_use]
pub fn inspect_tree_bloom_app(bloom_toml_bytes: &[u8]) -> InspectedTarget {
    InspectedTarget { matchers: Vec::new(), is_utf8_text: true, runnable_app: inspect_bloom_toml(bloom_toml_bytes) }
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
    let prefix_len = bytes.len().min(UTF8_SNIFF_BYTES);
    let prefix = &bytes[..prefix_len];
    if prefix.contains(&0) {
        return false;
    }
    match core::str::from_utf8(prefix) {
        Ok(_) => true,
        Err(error) => prefix_len < bytes.len() && error.error_len().is_none(),
    }
}
