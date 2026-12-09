//! The engine the WASI executor compiles and runs its modules with, apart from the one guest actors, programs, views,
//! and reactors run on (ADR-0071).

use crate::wasm::Unstarted;
use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig};

/// What the WASI executor is called, in what its host says of it.
pub const WHAT: &str = "wasi";

/// Wasmtime's default `async_stack_size` validation ceiling (2 MiB).
const DEFAULT_ASYNC_STACK_BYTES: usize = 2 << 20;

/// The most elements a pooled table holds: room above the largest table a toolchain's pass declares, Sabi's analysis
/// at 44,708 function references, for passes that grow.
const TABLE_ELEMENTS: usize = 131_072;

/// The most bytes a pooled instance's own state takes, which grows with the functions it lets escape into its table
/// or exports: room for a compiler's pass of well over a hundred thousand functions, where Wasmtime's default of 1 MiB
/// holds a few tens of thousands.
const MOST_INSTANCE_BYTES: usize = 16 << 20;

/// The address space a 32-bit memory can reach: what a memory reserves on a 64-bit host, so its loads and stores need
/// no bounds check of their own.
const MEMORY_RESERVATION_BYTES: u64 = 1 << 32;

/// An engine for WASI tools such as a compiler's passes, which burns fuel only when `metered`, caps the WebAssembly
/// call stack at `max_wasm_stack_bytes`, enables WebAssembly exception handling (with `wasm_gc` and
/// `wasm_function_references` disabled), keeps no wasm backtrace, and takes each instance's memory, of at most
/// `most_memory_bytes`, from a pool of `slots` on a 64-bit host, and maps it as it is made on a 32-bit one.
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
/// - **Pooled instances** on a 64-bit host: a tool's run makes one large instance and drops it, run after run, so
///   `slots` instances, memories, and tables are reserved once as the engine is made, each memory's slot the same
///   4 GiB reservation, and a run maps and zeroes no memory or table of its own; a slot's memory is only reset as the
///   run ends. Each instance holds one memory and one table, of at most `TABLE_ELEMENTS` elements. A 32-bit host has
///   no address space for `slots` such reservations, and maps each instance as it is made.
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
pub fn wasi_engine(
    metered: bool,
    most_memory_bytes: usize,
    max_wasm_stack_bytes: usize,
    slots: u32,
) -> Result<Engine, Unstarted> {
    let mut config = Config::new();
    config
        .consume_fuel(metered)
        .max_wasm_stack(max_wasm_stack_bytes)
        .async_stack_size(max_wasm_stack_bytes.max(DEFAULT_ASYNC_STACK_BYTES))
        .wasm_exceptions(true)
        .wasm_gc(false)
        .wasm_function_references(false)
        .wasm_backtrace_max_frames(None);

    // A 64-bit host reserves 4 GiB a memory, which elides bounds checks, and a pooled slot of that much for each run;
    // a 32-bit one has room for neither.
    if usize::BITS < 64 {
        config.memory_reservation(u64::try_from(most_memory_bytes).unwrap_or(u64::MAX));
    } else {
        let slots = slots.max(1);
        let mut pool = PoolingAllocationConfig::new();
        pool.total_core_instances(slots)
            .total_memories(slots)
            .total_tables(slots)
            .total_gc_heaps(slots)
            .max_memories_per_module(1)
            .max_tables_per_module(1)
            .table_elements(TABLE_ELEMENTS)
            .max_core_instance_size(MOST_INSTANCE_BYTES)
            .max_memory_size(most_memory_bytes);
        config
            .memory_reservation(MEMORY_RESERVATION_BYTES)
            .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    }

    Engine::new(&config).map_err(|error| Unstarted::new(WHAT, format!("{error:#}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::{Limiter, memory_bound};
    use std::fmt::Write;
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

    /// A module of one page of memory, whose `grow` grows it by `pages` and answers what `memory.grow` did, and a table
    /// of `elements` function references, each a function of its own that answers its place, which `call` calls at
    /// the place it is handed.
    fn tabled(elements: usize) -> String {
        let mut wat = format!("(module (memory 1) (table {elements} funcref) (type $place (func (result i32)))");
        wat.push_str(r#"(func (export "grow") (param $pages i32) (result i32) (memory.grow (local.get $pages)))"#);
        wat.push_str(
            r#"(func (export "call") (param $at i32) (result i32) (call_indirect (type $place) (local.get $at)))"#,
        );
        wat.push_str("(elem (i32.const 0) func");
        for place in 0..elements {
            let _ = write!(wat, " $f{place}");
        }
        wat.push(')');
        for place in 0..elements {
            let _ = write!(wat, "(func $f{place} (result i32) (i32.const {place}))");
        }
        wat.push(')');

        wat
    }

    #[test]
    fn a_pooled_engine_runs_a_compilers_table_and_its_limiter_still_bounds_memory() {
        // Catches the pool's table left at Wasmtime's default of 20,000 elements, which refuses a compiler's pass,
        // an instance's own state left at the default bound, which refuses one whose many functions escape into its
        // table, and a pooled memory growing past its run's limiter to the pool's bound. Two runs in turn take one
        // slot, so a slot is handed back as a run ends.
        let elements = 50_000;
        let engine = wasi_engine(false, memory_bound(64 << 20), 1 << 20, 1).unwrap_or_else(|error| panic!("{error}"));
        let wasm = wat::parse_str(tabled(elements)).unwrap_or_else(|error| panic!("{error}"));
        let module = Module::new(&engine, wasm).unwrap_or_else(|error| panic!("{error:#}"));
        for _ in 0..2 {
            let mut store = Store::new(&engine, Limiter::new(4 << 20));
            store.limiter(|limiter| limiter);
            let instance = Instance::new(&mut store, &module, &[]).unwrap_or_else(|error| panic!("{error:#}"));
            let grow =
                instance.get_typed_func::<i32, i32>(&mut store, "grow").unwrap_or_else(|error| panic!("{error}"));
            let call =
                instance.get_typed_func::<i32, i32>(&mut store, "call").unwrap_or_else(|error| panic!("{error}"));

            assert_eq!(call.call(&mut store, 49_999).ok(), Some(49_999), "the table's last place is called");
            assert_eq!(grow.call(&mut store, 63).ok(), Some(1), "growing to 64 pages, its 4 MiB limit, is let");
            assert_eq!(grow.call(&mut store, 1).ok(), Some(-1), "growing past its limiter is refused");
        }
    }

    #[test]
    fn an_unmetered_engine_runs_without_fuel_and_a_metered_one_runs_out() {
        // Catches fuel left compiled into an unmetered engine, whose store, given none, would trap on its first block,
        // and a metered engine that stopped burning fuel, whose runs no bound would end.
        let engine = |metered| {
            wasi_engine(metered, memory_bound(1 << 20), 1 << 20, 1).unwrap_or_else(|unstarted| panic!("{unstarted}"))
        };
        let unmetered = engine(false);
        let metered = engine(true);

        assert_eq!(counted(&unmetered, None, 1_000_000).ok(), Some(1_000_000));
        let spent = counted(&metered, Some(10_000), 1_000_000);
        assert_eq!(spent.err().and_then(|error| error.downcast_ref::<Trap>().copied()), Some(Trap::OutOfFuel));
        assert_eq!(counted(&metered, Some(100_000_000), 1_000).ok(), Some(1_000));
    }
}
