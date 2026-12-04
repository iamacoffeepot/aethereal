//! What makes a bundle's `.wasm` a program module the executor runs: its manifest, and a module that imports nothing
//! and exports its memory and the three functions a run is driven through (ADR-0064, §5).

use aethereal_program::read_manifest;
use std::fmt::Display;
use wasmtime::{Engine, ExternType, FuncType, Module, ValType};

/// The export of the module's linear memory.
pub const MEMORY: &str = "memory";
/// The export that makes the inbox `len` bytes long, and answers where it lies: `(u32) -> u32`.
pub const ALLOC: &str = "aethereal_alloc";
/// The export that starts a run from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const START: &str = "aethereal_start";
/// The export that resumes a run from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const RESUME: &str = "aethereal_resume";

/// The module the bundle `wasm` compiles to with `engine`, once it is checked to be a program module: refused, saying
/// why, when its manifest does not read, it does not compile, it imports anything, or it lacks an export of the shape
/// the boundary needs.
pub fn compile(engine: &Engine, wasm: &[u8]) -> Result<Module, String> {
    read_manifest(wasm).map_err(|error| refused("its manifest does not read", error))?;
    let module = Module::new(engine, wasm).map_err(|error| refused("it does not compile", error))?;
    // A program reaches nothing but its inbox: an import would hand it something its host never vetted.
    if let Some(import) = module.imports().next() {
        return Err(format!("the bundle is not a program module: it imports {}::{}", import.module(), import.name()));
    }

    let memory = module.get_export(MEMORY);
    let is_memory = matches!(&memory, Some(ExternType::Memory(memory)) if !memory.is_64() && !memory.is_shared());
    if !is_memory {
        return Err(format!("the bundle is not a program module: it exports no 32-bit unshared `{MEMORY}`"));
    }
    function(&module, ALLOC, ValType::is_i32)?;
    function(&module, START, ValType::is_i64)?;
    function(&module, RESUME, ValType::is_i64)?;

    Ok(module)
}

/// Checks that `module` exports `name` as a function of one `i32` answering one value `is_result` holds for.
fn function(module: &Module, name: &str, is_result: fn(&ValType) -> bool) -> Result<(), String> {
    let Some(ExternType::Func(function)) = module.get_export(name) else {
        return Err(format!("the bundle is not a program module: it exports no function `{name}`"));
    };

    if !takes_one_i32(&function, is_result) {
        return Err(format!("the bundle is not a program module: its `{name}` is {function}"));
    }

    Ok(())
}

/// Whether `function` takes one `i32` and answers one value `is_result` holds for.
fn takes_one_i32(function: &FuncType, is_result: fn(&ValType) -> bool) -> bool {
    let params: Vec<ValType> = function.params().collect();
    let results: Vec<ValType> = function.results().collect();
    let takes = matches!(params.as_slice(), [param] if param.is_i32());
    let answers = matches!(results.as_slice(), [result] if is_result(result));

    takes && answers
}

/// Why a bundle is refused: `what`, for `error`.
fn refused(what: &str, error: impl Display) -> String {
    format!("the bundle is not a program module: {what}: {error}")
}
