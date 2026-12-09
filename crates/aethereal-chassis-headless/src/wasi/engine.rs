//! The engine the WASI executor compiles and runs its modules with, apart from the one guest actors, programs, views,
//! and reactors run on (ADR-0071).

use crate::wasm::Unstarted;
use wasmtime::{Config, Engine};

/// What the WASI executor is called, in what its host says of it.
pub const WHAT: &str = "wasi";

/// Wasmtime's default `async_stack_size` validation ceiling (2 MiB).
const DEFAULT_ASYNC_STACK_BYTES: usize = 2 << 20;

/// An engine for WASI tools such as a compiler's passes, which burns fuel only when `metered`, caps the WebAssembly
/// call stack at `max_wasm_stack_bytes`, enables WebAssembly exception handling (with `wasm_gc` and
/// `wasm_function_references` disabled), keeps no wasm backtrace, and maps each instance's memory as it is made, each
/// of at most `most_memory_bytes`.
///
/// It is not the shared [`engine`](crate::wasm::engine), which is sized for many small pooled guests whose outputs
/// must agree across machines, because a tool's run differs on each count:
///
/// - **Fuel** is compiled into every block only when `metered`: an unmetered root's runs are bounded by their memory,
///   stack, and output alone, and pay for no fuel check.
/// - **Bounds checks** are elided by Wasmtime's own reservation on a 64-bit host: each memory reserves the 4 GiB a
///   32-bit memory can address, with its guard region, as address space rather than memory, so a load or store needs
///   no check of its own; the run's `Limiter` still refuses a growth past its bound. A 32-bit host, whose address
///   space a 4 GiB reservation would not fit, reserves only `most_memory_bytes` and checks in code.
/// - **No NaN canonicalization and no deterministic relaxed SIMD**: what a tool writes is its own computation, not a
///   state two machines must agree on bit for bit, and Sabi's own runner compiles its passes without them.
///
/// A fault's detail is the trap's message alone: it crosses mail, which a wasm backtrace outgrows. Each configuration
/// has a precompile compatibility hash of its own, so a module kept compiled by a metered engine is never loaded by an
/// unmetered one.
///
/// # Errors
///
/// [`Unstarted`] when wasmtime cannot make the engine.
pub fn wasi_engine(metered: bool, most_memory_bytes: usize, max_wasm_stack_bytes: usize) -> Result<Engine, Unstarted> {
    let mut config = Config::new();
    config
        .consume_fuel(metered)
        .max_wasm_stack(max_wasm_stack_bytes)
        .async_stack_size(max_wasm_stack_bytes.max(DEFAULT_ASYNC_STACK_BYTES))
        .wasm_exceptions(true)
        .wasm_gc(false)
        .wasm_function_references(false)
        .wasm_backtrace_max_frames(None);

    // A 64-bit host keeps Wasmtime's 4 GiB reservation, which elides bounds checks; a 32-bit one has no room for it.
    if usize::BITS < 64 {
        config.memory_reservation(u64::try_from(most_memory_bytes).unwrap_or(u64::MAX));
    }

    Engine::new(&config).map_err(|error| Unstarted::new(WHAT, format!("{error:#}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::memory_bound;
    use wasmtime::{Instance, Module, Store, Trap};

    /// A module whose `count` loops `n` times and answers `n`.
    const COUNTING: &str = r#"(module
      (func (export "count") (param $n i32) (result i32) (local $i i32)
        (block $done
          (loop $again
            (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $again)))
        (local.get $i)))"#;

    /// What `count(n)` comes to on `engine`, given `fuel` when it names some.
    fn counted(engine: &Engine, fuel: Option<u64>, n: i32) -> wasmtime::Result<i32> {
        let module = Module::new(engine, wat::parse_str(COUNTING)?)?;
        let mut store = Store::new(engine, ());
        if let Some(fuel) = fuel {
            store.set_fuel(fuel)?;
        }
        let instance = Instance::new(&mut store, &module, &[])?;

        instance.get_typed_func::<i32, i32>(&mut store, "count")?.call(&mut store, n)
    }

    #[test]
    fn an_unmetered_engine_runs_without_fuel_and_a_metered_one_runs_out() {
        // Catches fuel left compiled into an unmetered engine, whose store, given none, would trap on its first block,
        // and a metered engine that stopped burning fuel, whose runs no bound would end.
        let engine = |metered| {
            wasi_engine(metered, memory_bound(1 << 20), 1 << 20).unwrap_or_else(|unstarted| panic!("{unstarted}"))
        };
        let unmetered = engine(false);
        let metered = engine(true);

        assert_eq!(counted(&unmetered, None, 1_000_000).ok(), Some(1_000_000));
        let spent = counted(&metered, Some(10_000), 1_000_000);
        assert_eq!(spent.err().and_then(|error| error.downcast_ref::<Trap>().copied()), Some(Trap::OutOfFuel));
        assert_eq!(counted(&metered, Some(100_000_000), 1_000).ok(), Some(1_000));
    }
}
