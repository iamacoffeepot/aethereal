//! Portable single-project `.bloom` bundles for Bloomery (Bloomery ADR-0001).
//!
//! A `.bloom` file packs one Bloomery project into a single zlib-compressed ADR-0002 archive with an 8-byte magic
//! prefix (`BLMBNDL\x01`). By default it is [`BundleMode::Hybrid`]: it carries both the compiled `wasm32` guest module
//! (for instant execution in Wasmtime) and a [`TreeArchive`](aethereal_bloomery_tree::archive::TreeArchive) of the
//! project's editable source tree (for importing onto a journal branch and modifying with Sabi). [`BundleMode::PlayOnly`]
//! and [`BundleMode::SourceOnly`] are also supported.
//!
//! The core manifest, inspection vocabulary, and `pack_bloom`/`unpack_bloom` wire codec are `no_std` + `alloc` so both
//! native hosts and `wasm32` UI guests share the exact same `Plain` types. Enable the `inspect` feature on native hosts
//! to statically validate `.wasm` binaries and audit their compiler-generated `aethereal.declared` capabilities before
//! running a single instruction, and enable `fs` for `bloom.toml` and directory pack/unpack helpers.

#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;
#[cfg(any(test, feature = "fs"))]
extern crate std;

mod archive;
#[cfg(feature = "fs")]
pub mod fs;
mod inspect;
mod manifest;
#[cfg(test)]
mod tests;
mod tools;

pub use archive::{BloomBundle, BundleError, DEFAULT_MAX_BLOOM_BYTES, MAGIC, pack_bloom, unpack_bloom};
pub use inspect::{BloomInspection, CapabilityTier, DeclaredActor, DeclaredCapability};
#[cfg(feature = "inspect")]
pub use inspect::{InspectError, REQUIRED_GUEST_EXPORTS, inspect_bloom, inspect_wasm};
pub use manifest::{
    BloomEntry, BloomLayer, BloomManifest, BloomVersion, BloomViewerEntry, BloomViewerMatcher, BundleMode,
    CURRENT_FORMAT_VERSION, MAX_THUMBNAIL_SVG_BYTES, MAX_VIEWER_HELPERS, MAX_VIEWER_MATCHERS, MAX_VIEWERS,
    ManifestError, validate_crate_dir, validate_slug,
};
pub use tools::{ExportBloom, ExportBloomOutcome, ImportBloom, ImportBloomOutcome, InspectBloom};
