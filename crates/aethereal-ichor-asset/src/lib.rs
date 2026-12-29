//! Ichor's assets, kept as bundles of files (ICDR-0009).
//!
//! A bundle is a directory with an [`AssetManifest`] in it, written as JSON under the name [`MANIFEST_FILE`], and the
//! files that its [`AssetSlots`] name. A slot's file is a typed blob of `aethereal-data` and begins with the kind of
//! what it holds ([`encode_slot`]), so one written for another layout is told from one of another kind and from a
//! damaged one ([`decode_slot`]), and is made again from its source.
//!
//! [`load_character`] reads a bundle out of any [`AssetSource`] into the `Character` that a stage is asked to enter.
//!
//! The `bloomery` feature keeps bundles in Bloomery trees (ADR-0068): `write_bundle` writes one, `TreeAssetSource`
//! reads one, and `discover_assets` finds every one beneath a root, through the branches it links.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod bundle;
mod error;
mod manifest;
#[cfg(test)]
mod samples;
mod slot;
#[cfg(feature = "bloomery")]
mod tree;

pub use bundle::{AssetSource, load_character, load_manifest};
pub use error::{AssetError, CharacterSlot};
pub use manifest::{
    AssetId, AssetKind, AssetManifest, AssetSlots, MANIFEST_FILE, RigFamily, decode_manifest_json, encode_manifest_json,
};
pub use slot::{MOST_SLOT_BYTES, Materials, decode_slot, encode_slot};
#[cfg(feature = "bloomery")]
pub use tree::{AssetQuery, BundleFile, DiscoveredAsset, TreeAssetSource, discover_assets, write_bundle};
