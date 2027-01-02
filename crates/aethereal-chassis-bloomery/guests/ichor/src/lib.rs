//! Bundled Bloomery multi-stage guest declaring all 6 Ichor file viewers via `bloomery.stages` (Bloomery ADR-0003).
//!
//! [`CharacterViewer`] (`CharacterManifest`), [`SculptViewer`] (`SculptContents`), [`PropViewer`] (`PropManifest`),
//! [`TerrainViewer`] (`TerrainManifest`), [`MaterialViewer`] (`MaterialManifest`), and [`SceneViewer`]
//! (`SceneManifest`) compile into one `.wasm` module alongside their internal helper actors (`Stage`, `Performer`,
//! `Baker`, `BakerDaemon`, `BakeWorker`), which are excluded from `bloomery.stages` by `stages!(...; helpers: ...)`.

#![forbid(unsafe_code)]
#![allow(
    long_running_const_eval,
    reason = "encoding aethereal.declared across 11 Ichor guest actors exceeds rustc default const-eval step limit"
)]

pub mod character;
mod host;
pub mod material;
pub mod prop;
pub mod scene;
pub mod sculpt;
mod state;
pub mod terrain;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use character::CharacterViewer;
pub use material::MaterialViewer;
pub use prop::PropViewer;
pub use scene::SceneViewer;
pub use sculpt::SculptViewer;
pub use terrain::TerrainViewer;

#[cfg(aethereal_guest)]
use aethereal_ichor_mesh::{BakeWorker, Baker, BakerDaemon};
#[cfg(aethereal_guest)]
use aethereal_ichor_render::{Performer, Stage as IchorStage};

/// Pre-compiled `wasm32-unknown-unknown` guest module containing all 6 Ichor asset viewers and their internal
/// render/bake helper actors and shared [`aethereal_ichor_mesh::BakerDaemon`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_ICHOR_WASM"))
}

aethereal_bloomery_stage::stages!(
    CharacterViewer,
    SculptViewer,
    PropViewer,
    TerrainViewer,
    MaterialViewer,
    SceneViewer;
    helpers: IchorStage, Performer, Baker, BakerDaemon, BakeWorker
);
