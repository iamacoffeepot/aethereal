//! What makes a `.wasm` a module the WASI executor runs: it compiles, imports only functions of preview 1, every one of
//! which its linker defines, and exports a 32-bit memory and a `_start` that takes and answers nothing (ADR-0071).

use super::cache::DiskCache;
use super::run::World;
use aethereal_data::{Str, text};
use wasmtime::{Engine, ExternType, InstancePre, Linker, Module};

/// The one module a WASI module may import from, every function of which `sabi_wasi::link` defines.
const PREVIEW_1: &str = "wasi_snapshot_preview1";
/// The export a run starts at: `() -> ()`.
pub const START: &str = "_start";
/// The export of a module's linear memory, which every call of preview 1 reads and writes.
const MEMORY: &str = "memory";

/// `wasm` compiled with `engine`, or loaded from `disk` when it holds it compiled, and linked by `linker`, ready to
/// instantiate for each run: refused, saying why, when it is no [`program`], or imports a function `linker` does not
/// define.
pub fn compile(
    engine: &Engine,
    linker: &Linker<World>,
    disk: Option<&DiskCache>,
    wasm: &[u8],
) -> Result<InstancePre<World>, Str> {
    let module = program(engine, disk, wasm)?;

    linker.instantiate_pre(&module).map_err(|error| text!("the module's imports do not link: {error}"))
}

/// `wasm` compiled with `engine`, or loaded from `disk` when it holds it compiled: refused, saying why, when it does not
/// compile, imports anything but a function of preview 1, or lacks `memory` or `_start` of their shapes. A run's module
/// is one, and so is each proc-macro program a run hands its macro host.
pub fn program(engine: &Engine, disk: Option<&DiskCache>, wasm: &[u8]) -> Result<Module, Str> {
    let module = disk
        .map_or_else(|| Module::new(engine, wasm), |disk| disk.module(engine, wasm).map(|(module, _)| module))
        .map_err(|error| text!("the module does not compile: {error}"))?;
    // A module reaches nothing but its world: anything else it imports would hand it what the host never vetted.
    for import in module.imports() {
        let of_preview = import.module() == PREVIEW_1;
        let is_function = matches!(import.ty(), ExternType::Func(_));
        let vetted = of_preview && is_function;
        if !vetted {
            return Err(text!(
                "the module imports {}::{}, which is no function of {PREVIEW_1}",
                import.module(),
                import.name()
            ));
        }
    }

    let memory = module.get_export(MEMORY);
    let is_memory = matches!(&memory, Some(ExternType::Memory(memory)) if !memory.is_64() && !memory.is_shared());
    if !is_memory {
        return Err(text!("the module exports no 32-bit unshared `{MEMORY}`"));
    }
    let start = module.get_export(START);
    let is_start =
        matches!(&start, Some(ExternType::Func(start)) if start.params().chain(start.results()).next().is_none());
    if !is_start {
        return Err(text!("the module exports no `{START}` that takes and answers nothing"));
    }

    Ok(module)
}
