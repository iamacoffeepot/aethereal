//! What makes a bundle's `.wasm` a module an executor runs: it compiles, imports nothing, and exports its memory and
//! each function its boundary is driven through, of its shape (ADR-0064, §5, ADR-0065, §5).

use super::disk_cache::{DiskCache, Origin, compile};
use aethereal_data::{Str, text};
use std::fmt::Display;
use wasmtime::{Engine, ExternType, FuncType, Module, ValType};

/// The export of a module's linear memory.
pub const MEMORY: &str = "memory";
/// The export that makes the inbox `len` bytes long, and answers where it lies: `(u32) -> u32`.
pub const ALLOC: &str = "aethereal_alloc";

/// What a function a module exports answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answers {
    /// An address: `i32`.
    Address,
    /// Where its reply lies, packed: `i64`.
    Packed,
}

/// A function a module exports, besides its memory and `aethereal_alloc`, taking the inbox's length, an `i32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Export {
    /// Its name.
    pub name: &'static str,
    /// What it answers.
    pub answers: Answers,
}

impl Export {
    /// The export `name`, answering where its reply lies.
    #[must_use]
    pub const fn packed(name: &'static str) -> Self {
        Self { name, answers: Answers::Packed }
    }
}

/// The module the bundle `wasm` compiles to with `engine`, or loads from `disk` when the executor was given one that
/// holds it, once it is checked to be a `what` module, exporting `exports`, and where it came from: refused, saying
/// why, when it does not compile, it imports anything, or it lacks an export of the shape the boundary needs.
pub fn check(
    engine: &Engine,
    disk: Option<&DiskCache>,
    wasm: &[u8],
    what: &str,
    exports: &[Export],
) -> Result<(Module, Origin), Str> {
    let (module, origin) = compile(engine, disk, wasm).map_err(|error| refused(what, "it does not compile", error))?;
    // A module reaches nothing but its inbox: an import would hand it something its host never vetted.
    if let Some(import) = module.imports().next() {
        return Err(text!("the bundle is not a {what} module: it imports {}::{}", import.module(), import.name()));
    }

    let memory = module.get_export(MEMORY);
    let is_memory = matches!(&memory, Some(ExternType::Memory(memory)) if !memory.is_64() && !memory.is_shared());
    if !is_memory {
        return Err(text!("the bundle is not a {what} module: it exports no 32-bit unshared `{MEMORY}`"));
    }
    function(&module, what, Export { name: ALLOC, answers: Answers::Address })?;
    for export in exports {
        function(&module, what, *export)?;
    }

    Ok((module, origin))
}

/// Checks that `module` exports `export` as a function of one `i32` answering what it says.
fn function(module: &Module, what: &str, export: Export) -> Result<(), Str> {
    let name = export.name;
    let Some(ExternType::Func(function)) = module.get_export(name) else {
        return Err(text!("the bundle is not a {what} module: it exports no function `{name}`"));
    };

    if !takes_one_i32(&function, export.answers) {
        return Err(text!("the bundle is not a {what} module: its `{name}` is {function}"));
    }

    Ok(())
}

/// Checks that if `module` exports `name`, it is a function of one `i32` answering a packed `i64`.
pub fn check_optional_packed(module: &Module, what: &str, name: &str) -> Result<(), Str> {
    let Some(export) = module.get_export(name) else {
        return Ok(());
    };
    let ExternType::Func(function) = export else {
        return Err(text!("the bundle is not a {what} module: its `{name}` is not a function"));
    };
    if !takes_one_i32(&function, Answers::Packed) {
        return Err(text!("the bundle is not a {what} module: its `{name}` is {function}"));
    }

    Ok(())
}

/// Checks that if `module` exports `name`, it is a function of zero parameters answering a packed `i64`.
pub fn check_optional_unit(module: &Module, what: &str, name: &str) -> Result<(), Str> {
    let Some(export) = module.get_export(name) else {
        return Ok(());
    };
    let ExternType::Func(function) = export else {
        return Err(text!("the bundle is not a {what} module: its `{name}` is not a function"));
    };
    let results: Vec<ValType> = function.results().collect();
    let valid = function.params().next().is_none() && matches!(results.as_slice(), [result] if result.is_i64());
    if !valid {
        return Err(text!("the bundle is not a {what} module: its `{name}` is {function}"));
    }

    Ok(())
}

/// Whether `function` takes one `i32` and answers one value of the type `answers` says.
fn takes_one_i32(function: &FuncType, answers: Answers) -> bool {
    let params: Vec<ValType> = function.params().collect();
    let results: Vec<ValType> = function.results().collect();
    let takes = matches!(params.as_slice(), [param] if param.is_i32());
    let is_result = match answers {
        Answers::Address => ValType::is_i32,
        Answers::Packed => ValType::is_i64,
    };
    let answers = matches!(results.as_slice(), [result] if is_result(result));

    takes && answers
}

/// Why a bundle is refused as a `what` module: `why`, for `error`.
pub fn refused(what: &str, why: &str, error: impl Display) -> Str {
    text!("the bundle is not a {what} module: {why}: {error}")
}
