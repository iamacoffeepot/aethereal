//! Quine: in-process compiler, pre-compiled WebAssembly runtime splicer, and generated kind catalog for Aethereal
//! guest modules (ADR-0066).

#![forbid(unsafe_code)]

#[cfg(feature = "runtime")]
pub mod catalog;
#[cfg(feature = "runtime")]
pub mod check;
pub mod diagnostic;
#[cfg(feature = "runtime")]
pub mod emit;
#[cfg(feature = "runtime")]
pub mod ir;
#[cfg(feature = "runtime")]
pub mod splice;
pub mod syntax;

#[cfg(feature = "runtime")]
pub use catalog::{
    CatalogActor, CatalogError, CatalogHandler, CatalogKind, CatalogProtocol, KindCatalog, ResolveError,
};
pub use diagnostic::{Diagnostic, Span};
#[cfg(feature = "runtime")]
pub use splice::{
    RuntimeExports, RuntimeTemplate, SpliceError, SplicePlan, SplicedActor, SplicedFunction, validate_wasm,
};

/// Pre-compiled `aethereal-quine-runtime` WebAssembly shell embedded at build time for both native and browser hosts.
#[cfg(feature = "runtime")]
pub const QUINE_RUNTIME_WASM: &[u8] = include_bytes!(env!("AETHEREAL_QUINE_RUNTIME_WASM"));

/// Options controlling Quine compilation output.
#[cfg(feature = "runtime")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileOptions {
    /// Whether to emit a WASM `"name"` custom section for compiled user functions (defaults to `cfg!(debug_assertions)`).
    pub emit_names: bool,
}

#[cfg(feature = "runtime")]
impl Default for CompileOptions {
    fn default() -> Self {
        Self { emit_names: cfg!(debug_assertions) }
    }
}

/// Output of a successful [`compile_module`] invocation.
#[cfg(feature = "runtime")]
#[derive(Debug, Clone)]
pub struct CompiledModule {
    /// Standalone WebAssembly guest module ready to load into `Guests` / `Engine`.
    pub wasm: Vec<u8>,
    /// Lowered Core IR module (retained for inspection and diagnostics).
    pub ir: ir::Module,
}

/// Failure produced by [`compile_module`].
#[cfg(feature = "runtime")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// Source failed parsing, subset validation, type checking, or ownership checking.
    Diagnostics(Vec<Diagnostic>),
    /// Lowered module failed runtime splicing or `wasmparser::Validator`.
    Splice(SpliceError),
}

#[cfg(feature = "runtime")]
use std::error::Error;
#[cfg(feature = "runtime")]
use std::fmt;

#[cfg(feature = "runtime")]
impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Diagnostics(diags) => {
                for (i, diag) in diags.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "{}:{}: {}", diag.span.line, diag.span.column, diag.message)?;
                }
                Ok(())
            }
            Self::Splice(err) => write!(f, "{err}"),
        }
    }
}

#[cfg(feature = "runtime")]
impl Error for CompileError {}

/// Compiles a Quine Rust source module against `catalog` and splices it onto the embedded [`QUINE_RUNTIME_WASM`]
/// runtime shell, returning a validated standalone WebAssembly guest module (ADR-0066).
///
/// # Errors
///
/// Returns [`CompileError::Diagnostics`] on syntax, subset, type, ownership, or actor errors, or
/// [`CompileError::Splice`] if splicing or WASM validation fails.
#[cfg(feature = "runtime")]
pub fn compile_module(
    source: &str,
    catalog: &KindCatalog,
    options: &CompileOptions,
) -> Result<CompiledModule, CompileError> {
    let file = syntax::parse_and_validate_str(source).map_err(CompileError::Diagnostics)?;
    let ir = check::check_module(source, &file, catalog).map_err(CompileError::Diagnostics)?;
    let template = RuntimeTemplate::parse(QUINE_RUNTIME_WASM).map_err(CompileError::Splice)?;
    let wasm = emit::emit_module(&ir, &template, options.emit_names).map_err(CompileError::Splice)?;
    Ok(CompiledModule { wasm, ir })
}
