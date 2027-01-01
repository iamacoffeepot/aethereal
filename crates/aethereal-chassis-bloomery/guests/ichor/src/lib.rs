//! Bundled Bloomery multi-stage guest declaring Ichor Character and Sculpt file viewers via `bloomery.stages`
//! (Bloomery ADR-0003).
//!
//! Both [`CharacterViewer`] (`AssetBundle("character")`) and [`SculptViewer`] (`SculptContents`) are compiled into one
//! `.wasm` module alongside their internal helper actors (`Stage`, `Performer`, `Baker`, `BakerDaemon`, `BakeWorker`),
//! which are automatically excluded from `bloomery.stages` by `stages!(...; helpers: ...)`.

#![forbid(unsafe_code)]
#![allow(
    long_running_const_eval,
    reason = "encoding aethereal.declared across 7 Ichor guest actors exceeds rustc default const-eval step limit"
)]

pub mod character;
pub mod sculpt;
mod state;

pub use character::{CharacterBundle, CharacterViewer};
pub use sculpt::SculptViewer;

#[cfg(aethereal_guest)]
use aethereal_ichor_mesh::{BakeWorker, Baker, BakerDaemon};
#[cfg(aethereal_guest)]
use aethereal_ichor_render::{Performer, Stage as IchorStage};

/// Pre-compiled `wasm32-unknown-unknown` guest module containing `CharacterViewer`, `SculptViewer`, and their internal
/// Ichor render/bake helper actors and shared [`aethereal_ichor_mesh::BakerDaemon`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_ICHOR_WASM"))
}

aethereal_bloomery_stage::stages!(
    CharacterViewer,
    SculptViewer;
    helpers: IchorStage, Performer, Baker, BakerDaemon, BakeWorker
);
