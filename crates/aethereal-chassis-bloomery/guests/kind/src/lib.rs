//! Universal read-only File Viewer stage for any self-describing ADR-0063
//! [`Envelope`](aethereal_data::Envelope) file (Bloomery ADR-0003, ADR-0004).
//!
//! [`KindViewer`] declares `input = AnyEnvelope` so specialized domain viewers (such as `SculptViewer`) remain higher
//! priority while `KindViewer` serves as both the default viewer for every other `Envelope` file (`materials.bin`,
//! `likeness.bin`, `form.bin`, `rig.bin`, and custom game data) and an alternate inspector for specialized envelopes,
//! offering read-only `[Tree | Code | JSON]` views.

#![forbid(unsafe_code)]
#![allow(
    long_running_const_eval,
    reason = "encoding aethereal.declared for KindViewer exceeds rustc default const-eval step limit"
)]

pub mod model;
mod styles;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod viewer;

pub use viewer::KindViewer;

/// Pre-compiled `wasm32-unknown-unknown` guest module containing [`KindViewer`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_KIND_WASM"))
}
