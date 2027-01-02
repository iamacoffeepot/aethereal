//! Ichor's assets, kept as bundles of files (ICDR-0009).
//!
//! A bundle is a directory with a self-describing binary [`aethereal_data::Envelope`] manifest under the name
//! [`MANIFEST_FILE`] (`ichor.asset.bin`) and the slot files its [`AssetSlots`] name. Each asset category has its own
//! top-level manifest [`Kind`](aethereal_data::Kind) ([`CharacterManifest`], [`PropManifest`], [`RigManifest`],
//! [`MotionManifest`], [`MaterialManifest`], [`SceneManifest`], [`TerrainManifest`]), so viewers and stages dispatch
//! directly off the binary `Envelope` `KindKey` header with zero JSON sniffing.
//!
//! Both manifests and slots use `aethereal-data`'s self-describing [`aethereal_data::Envelope`] ([`encode_manifest`],
//! [`encode_slot`], ADR-0063): compatible prior layouts migrate automatically through [`aethereal_data::Migrate`]
//! ([`decode_manifest`], [`decode_slot`]), any manifest or slot renders to JSON from its embedded schema alone
//! ([`manifest_to_json`], [`slot_to_json`], [`slot_to_json_pretty`]), and an unmigratable layout is told from one of
//! another kind and from a damaged file.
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

pub use bundle::{
    AssetSource, LoadedMaterials, LoadedProp, LoadedScene, LoadedTerrain, SceneSubject, SceneTerrain, form_for_sculpts,
    load_character, load_manifest, load_materials, load_prop, load_scene, load_terrain, prop_from_sculpt,
    read_manifest, sculpt_bounds, terrain_bounds,
};
pub use error::{AssetError, CharacterSlot};
pub use manifest::{
    AssetId, AssetKind, AssetManifest, AssetSlots, BakedSlot, CharacterManifest, KNOWN_KIND_NAMES, MANIFEST_FILE,
    MaterialManifest, MotionManifest, PropManifest, RigBinding, RigFamily, RigManifest, SceneManifest, SlotFile,
    TerrainManifest, decode_manifest, encode_manifest, manifest_to_json,
};
pub use slot::{MOST_SLOT_BYTES, Materials, decode_slot, encode_slot, slot_to_json, slot_to_json_pretty};
#[cfg(feature = "bloomery")]
pub use tree::{
    AssetKindFilter, AssetQuery, BundleFile, DiscoveredAsset, RigFamilyFilter, TagFilter, TreeAssetSource,
    discover_assets, write_bundle,
};
