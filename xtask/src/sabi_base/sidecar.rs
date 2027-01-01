//! `<bundle>.sources.toml` rendering for `cargo xtask pack-sabi-base`, delegating TOML formatting to the shared
//! `aethereal_bloomery_build::sidecar` seam (ADR-0071).

use crate::failure::Failure;
use aethereal_actor::GUEST_ABI_HASH;
pub use aethereal_bloomery_build::sidecar::{AbiStamp, BaseSidecar, SidecarAbi, SidecarRecipe, render_sidecar};
use aethereal_data::Str;
use std::collections::BTreeMap;

/// The guest ABI stamp of the workspace this `xtask` binary was built from.
pub const WORKSPACE_ABI: AbiStamp = AbiStamp { guest_abi_hash: GUEST_ABI_HASH };

/// Renders the sidecar's text: `[abi]`, `[crates]` when any workspace crate was fingerprinted, and optional `[repack]`.
pub fn render(
    abi: AbiStamp,
    crate_digests: &BTreeMap<String, String>,
    recipe: SidecarRecipe,
) -> Result<String, Failure> {
    let crates = crate_digests.iter().map(|(path, digest)| (Str::copy_str(path), Str::copy_str(digest))).collect();
    let sidecar = BaseSidecar { abi: SidecarAbi::Recorded(abi), crates, recipe };

    render_sidecar(&sidecar).map_err(|error| Failure::new(error.as_str()))
}
