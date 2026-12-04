//! Quine: in-process compiler, pre-compiled WebAssembly runtime splicer, and generated kind catalog for Aethereal
//! guest modules (ADR-0066).

#![forbid(unsafe_code)]

pub mod catalog;
pub mod diagnostic;
pub mod splice;

pub use catalog::{
    CatalogActor, CatalogError, CatalogHandler, CatalogKind, CatalogProtocol, KindCatalog, ResolveError,
};
pub use diagnostic::{Diagnostic, Span};
pub use splice::{
    RuntimeExports, RuntimeTemplate, SpliceError, SplicePlan, SplicedActor, SplicedFunction, validate_wasm,
};

/// Pre-compiled `aethereal-quine-runtime` WebAssembly shell embedded at build time for both native and browser hosts.
pub const QUINE_RUNTIME_WASM: &[u8] = include_bytes!(env!("AETHEREAL_QUINE_RUNTIME_WASM"));
