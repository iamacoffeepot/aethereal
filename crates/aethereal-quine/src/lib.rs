//! Quine: in-process compiler, pre-compiled WebAssembly runtime splicer, and generated kind catalog for Aethereal
//! guest modules (ADR-0066).

#![forbid(unsafe_code)]

pub mod diagnostic;
pub mod syntax;

pub use diagnostic::{Diagnostic, Span};

#[cfg(feature = "runtime")]
mod compiler;

#[cfg(feature = "runtime")]
pub use compiler::{
    CatalogActor, CatalogError, CatalogHandler, CatalogKind, CatalogProtocol, CompileError, CompileOptions,
    CompiledModule, KindCatalog, QUINE_RUNTIME_WASM, ResolveError, RuntimeExports, RuntimeTemplate, SpliceError,
    SplicePlan, SplicedActor, SplicedFunction, catalog, check, compile_module, emit, ir, splice, validate_wasm,
};
