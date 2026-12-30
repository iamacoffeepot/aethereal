//! Procedural macro for `aethereal-bloomery-stage` (Bloomery ADR-0009):
//!
//! `#[stage(...)]` placed directly above `#[actor(...)]` on a stage actor's `impl` block:
//! - Injects `aethereal_bloomery_stage::stage` into `#[actor(..., with(...))]` automatically.
//! - Extracts `#[stage]`-tagged methods into `impl Stage for Self` (defaulting `type Input = ()` and
//!   `const SUPPORTS_PROBE_PIN = false`).
//! - Emits `aethereal_bloomery_stage::stages!(Self)` (or `stages!(Self; helpers: ...)`) unless `bundle = false` is set
//!   for multi-stage crates that declare a single crate-root `stages!(StageA, StageB; helpers: ...)`.

mod stage;

use proc_macro::TokenStream;
use syn::{ItemImpl, parse_macro_input};

/// Unifies a Bloomery [`Stage`](https://docs.rs) declaration with its `#[actor(...)]` block.
///
/// Arguments:
/// - `label = "..."` (required): static display label embedded in `bloomery.stages`.
/// - `input = Type` (optional, defaults to `()`): typed `Stage::Input` (`()`, any `Kind`, `AssetBundle<T>`, or `Extension<T>`).
/// - `probe_pin` (optional): sets `const SUPPORTS_PROBE_PIN: bool = true;`.
/// - `helpers(HelperA, HelperB)` (optional): internal helper actors exported alongside this stage in `guest!(...)`
///   without appearing in `bloomery.stages`.
/// - `bundle = false` (optional): omit the crate-level `stages!(...)` emission (for multi-stage `.wasm` crates that
///   call `stages!(StageA, StageB; helpers: ...)` once at crate root).
/// - `crate = path` (optional): override the `aethereal_bloomery_stage` crate path (used in internal tests).
#[proc_macro_attribute]
pub fn stage(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as stage::StageArgs);
    let item = parse_macro_input!(item as ItemImpl);
    stage::expand(args, item).unwrap_or_else(syn::Error::into_compile_error).into()
}
