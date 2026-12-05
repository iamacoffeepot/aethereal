//! The engine an executor makes for itself, and the bound on each memory it runs (ADR-0064, ADR-0065).

use std::error::Error;
use std::fmt;
use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig};

/// The bytes of a WebAssembly page: what a linear memory grows by.
const PAGE_BYTES: usize = 1 << 16;

/// The most bytes a 32-bit linear memory holds.
const MOST_MEMORY_BYTES: usize = 1 << 32;

/// Where an engine takes each instance's memory and tables from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allocation {
    /// A pool of `slots` instances, memories, and tables, reserved as the engine is made: for instances made and
    /// dropped in bursts, as runs and reactions are, which then map no memory of their own.
    Pooled {
        /// How many of each the pool holds.
        slots: u32,
    },
    /// Each instance's own, mapped as it is made: for instances few and long kept, as views are, whose count nothing
    /// bounds ahead.
    OnDemand,
}

/// The most bytes a memory bounded by `limit_bytes` grows to: within a 32-bit memory, at least a page, and whole
/// pages.
pub fn memory_bound(limit_bytes: u64) -> usize {
    usize::try_from(limit_bytes).unwrap_or(usize::MAX).clamp(PAGE_BYTES, MOST_MEMORY_BYTES).next_multiple_of(PAGE_BYTES)
}

/// An engine that burns fuel, enables WebAssembly exception handling (with `wasm_gc` and `wasm_function_references`
/// disabled), keeps no wasm backtrace, and takes each instance as `allocation` says, each memory of at most
/// `most_memory_bytes`, which [`memory_bound`] made. The executor `executor` names it in its error.
///
/// Each memory reserves only what it may grow to, so a pool sized for many instances fits a host that bounds its
/// address space; bounds are checked by the code rather than elided by a 4 GiB reservation. Pooled GC heaps are
/// likewise bounded to `slots` so enabling `wasm_exceptions` does not reserve Wasmtime's default 1,000 heaps. A
/// fault's detail is the trap's message alone: it crosses mail, which a wasm backtrace outgrows.
///
/// # Errors
///
/// [`Unstarted`] when wasmtime cannot make the engine, as when the host refuses the pool its memory.
pub fn engine(executor: &'static str, most_memory_bytes: usize, allocation: Allocation) -> Result<Engine, Unstarted> {
    let strategy = match allocation {
        Allocation::Pooled { slots } => {
            let bounded_slots = slots.max(1);
            let mut pool = PoolingAllocationConfig::new();
            pool.total_core_instances(bounded_slots)
                .total_memories(bounded_slots)
                .total_tables(bounded_slots)
                .total_gc_heaps(bounded_slots)
                .max_memories_per_module(1)
                .max_tables_per_module(1)
                .max_memory_size(most_memory_bytes);
            InstanceAllocationStrategy::Pooling(pool)
        }
        Allocation::OnDemand => InstanceAllocationStrategy::OnDemand,
    };
    let mut config = Config::new();
    config
        .consume_fuel(true)
        .wasm_exceptions(true)
        .wasm_gc(false)
        .wasm_function_references(false)
        .wasm_backtrace_max_frames(None)
        .memory_reservation(u64::try_from(most_memory_bytes).unwrap_or(u64::MAX))
        .allocation_strategy(strategy);

    Engine::new(&config).map_err(|error| Unstarted { executor, why: format!("{error:#}") })
}

/// Why an executor was not made: which executor, and wasmtime's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unstarted {
    executor: &'static str,
    why: String,
}

impl fmt::Display for Unstarted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the {} executor did not start: {}", self.executor, self.why)
    }
}

impl Error for Unstarted {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::handmade::{leb, wasm_section};
    use wasmtime::{Instance, Module, Store};

    /// Encodes `items` as a WebAssembly vector (count followed by concatenated elements).
    fn vector(items: &[Vec<u8>]) -> Vec<u8> {
        [leb(items.len()), items.concat()].concat()
    }

    /// Encodes a WebAssembly name string.
    fn name(text: &str) -> Vec<u8> {
        [leb(text.len()), text.as_bytes().to_vec()].concat()
    }

    /// A minimal module using the standardized WebAssembly exception-handling proposal (`tag` + `try_table` + `throw`)
    /// that throws `42` and catches it to return `42`.
    fn throwing_module() -> Vec<u8> {
        // type 0: (i32) -> (), type 1: () -> (i32)
        let types = vector(&[vec![0x60, 1, 0x7f, 0], vec![0x60, 0, 1, 0x7f]]);
        let functions = vector(&[vec![1]]);
        // Tag section (id 13): 1 exception tag (attribute 0x00) with type index 0.
        let tags = vector(&[vec![0x00, 0x00]]);
        let exports = vector(&[[name("run"), vec![0, 0]].concat()]);
        // block (result i32) { try_table (catch 0 0) { i32.const 42; throw 0 }; i32.const 0 }
        let body = vec![
            0x00, // 0 locals
            0x02, 0x7f, // block (result i32)
            0x1f, 0x40, // try_table (void)
            0x01, 0x00, 0x00, 0x00, // 1 catch clause: catch tag 0 -> label 0
            0x41, 42, // i32.const 42
            0x08, 0x00, // throw 0
            0x0b, // end try_table
            0x41, 0x00, // i32.const 0
            0x0b, // end block
            0x0b, // end func
        ];
        let bodies = vector(&[[leb(body.len()), body].concat()]);

        [
            b"\0asm\x01\0\0\0".to_vec(),
            wasm_section(1, &types),
            wasm_section(3, &functions),
            wasm_section(13, &tags),
            wasm_section(7, &exports),
            wasm_section(10, &bodies),
        ]
        .concat()
    }

    /// A minimal module declaring a `wasm_gc` empty struct type (`0x5f, 0x00`) in its type section.
    fn gc_struct_module() -> Vec<u8> {
        let types = vector(&[vec![0x5f, 0x00]]);

        [b"\0asm\x01\0\0\0".to_vec(), wasm_section(1, &types)].concat()
    }

    /// A minimal module using a typed function reference parameter (`(ref 0)` = `0x64, 0x00`).
    fn function_reference_module() -> Vec<u8> {
        let types = vector(&[vec![0x60, 0, 0], vec![0x60, 1, 0x64, 0x00, 0]]);

        [b"\0asm\x01\0\0\0".to_vec(), wasm_section(1, &types)].concat()
    }

    #[test]
    fn wasm_exceptions_throw_and_catch_succeeds_in_pooled_and_on_demand_engines() {
        // Catches `wasm_exceptions` not enabled or pooled `total_gc_heaps` failing to allocate an exception object.
        let wasm = throwing_module();
        for allocation in [Allocation::Pooled { slots: 1 }, Allocation::OnDemand] {
            let Ok(eng) = engine("test", memory_bound(1 << 20), allocation) else {
                panic!("engine starts for {allocation:?}");
            };
            let Ok(module) = Module::new(&eng, &wasm) else {
                panic!("exception module compiles for {allocation:?}");
            };
            let mut store = Store::new(&eng, ());
            assert!(store.set_fuel(1_000_000).is_ok());
            let Ok(instance) = Instance::new(&mut store, &module, &[]) else {
                panic!("exception module instantiates for {allocation:?}");
            };
            let Ok(run) = instance.get_typed_func::<(), i32>(&mut store, "run") else {
                panic!("run exported");
            };
            let Ok(answer) = run.call(&mut store, ()) else {
                panic!("caught exception returns cleanly for {allocation:?}");
            };
            assert_eq!(answer, 42);
        }
    }

    #[test]
    fn wasm_gc_and_function_references_remain_disabled() {
        // Catches Cargo's `gc` feature silently enabling `wasm_gc` or `wasm_function_references` on Mobius engines.
        let Ok(eng) = engine("test", memory_bound(1 << 20), Allocation::OnDemand) else {
            panic!("engine starts");
        };
        assert!(Module::new(&eng, gc_struct_module()).is_err(), "wasm_gc struct module must be rejected");
        assert!(
            Module::new(&eng, function_reference_module()).is_err(),
            "wasm_function_references module must be rejected"
        );
    }
}
