//! Runtime-enabled Quine compiler, catalog, Core IR, checker, emitter, and WASM splicer (ADR-0066).

pub mod catalog;
pub mod check;
pub mod emit;
pub mod ir;
pub mod splice;

pub use catalog::{
    CatalogActor, CatalogError, CatalogHandler, CatalogKind, CatalogProtocol, KindCatalog, ResolveError,
};
pub use splice::{
    RuntimeExports, RuntimeTemplate, SpliceError, SplicePlan, SplicedActor, SplicedFunction, validate_wasm,
};

use crate::diagnostic::Diagnostic;
use crate::syntax;
use std::error::Error;
use std::fmt;

/// Pre-compiled `aethereal-quine-runtime` WebAssembly shell embedded at build time for both native and browser hosts.
pub const QUINE_RUNTIME_WASM: &[u8] = include_bytes!(env!("AETHEREAL_QUINE_RUNTIME_WASM"));

/// Options controlling Quine compilation output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileOptions {
    /// Whether to emit a WASM `"name"` custom section for compiled user functions (defaults to `cfg!(debug_assertions)`).
    pub emit_names: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self { emit_names: cfg!(debug_assertions) }
    }
}

/// Output of a successful [`compile_module`] invocation.
#[derive(Debug, Clone)]
pub struct CompiledModule {
    /// Standalone WebAssembly guest module ready to load into `Guests` / `Engine`.
    pub wasm: Vec<u8>,
    /// Lowered Core IR module (retained for inspection and diagnostics).
    pub ir: ir::Module,
}

/// Failure produced by [`compile_module`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// Source failed parsing, subset validation, type checking, or ownership checking.
    Diagnostics(Vec<Diagnostic>),
    /// Lowered module failed runtime splicing or `wasmparser::Validator`.
    Splice(SpliceError),
}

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

impl Error for CompileError {}

/// Compiles a Quine Rust source module against `catalog` and splices it onto the embedded [`QUINE_RUNTIME_WASM`]
/// runtime shell, returning a validated standalone WebAssembly guest module (ADR-0066).
///
/// # Errors
///
/// Returns [`CompileError::Diagnostics`] on syntax, subset, type, ownership, or actor errors, or
/// [`CompileError::Splice`] if splicing or WASM validation fails.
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
