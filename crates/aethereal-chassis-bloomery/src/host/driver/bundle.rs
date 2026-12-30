//! What makes a bundle's `.wasm` a program module the executor runs: its manifest, and a module that imports nothing
//! and exports its memory and the three functions a run is driven through (ADR-0064, §5).

use aethereal_bloomery_program::read_manifest;
use aethereal_chassis_headless::wasm::{DiskCache, Export, Origin, check, refused};
use aethereal_data::Str;
use wasmtime::{Engine, Module};

/// What a program module is called, in what its host says of it.
pub const WHAT: &str = "program";
/// The export that starts a run from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const START: &str = "aethereal_start";
/// The export that resumes a run from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const RESUME: &str = "aethereal_resume";

/// The module the bundle `wasm` compiles to with `engine`, or loads from `disk` when it holds it, once it is checked to
/// be a program module, and where it came from: refused, saying why, when its manifest does not read, it does not
/// compile, it imports anything, or it lacks an export of the shape the boundary needs.
pub fn compile(engine: &Engine, disk: Option<&DiskCache>, wasm: &[u8]) -> Result<(Module, Origin), Str> {
    read_manifest(wasm).map_err(|error| refused(WHAT, "its manifest does not read", error))?;

    check(engine, disk, wasm, WHAT, &[Export::packed(START), Export::packed(RESUME)])
}
