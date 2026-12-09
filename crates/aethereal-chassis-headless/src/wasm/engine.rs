//! The engine an executor makes for itself, and the bound on each memory it runs (ADR-0064, ADR-0065).

use crate::WorkerStack;
use std::error::Error;
use std::fmt;
use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig};

/// The bytes of a WebAssembly page: what a linear memory grows by.
const PAGE_BYTES: usize = 1 << 16;

/// The most bytes a 32-bit linear memory holds.
const MOST_MEMORY_BYTES: usize = 1 << 32;

/// Wasmtime's default WebAssembly stack size (512 KiB): fits comfortably inside Rust's 2 MiB default OS thread stack.
const DEFAULT_WASM_STACK_BYTES: usize = 512 << 10;

/// Wasmtime's default `async_stack_size` validation ceiling (2 MiB).
const DEFAULT_ASYNC_STACK_BYTES: usize = 2 << 20;

/// Host frame headroom above `max_wasm_stack_bytes` so Wasmtime traps cleanly before hitting the OS stack guard page.
const HOST_STACK_HEADROOM_BYTES: usize = 2 << 20;

/// Where an engine takes each instance's memory and tables from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allocation {
    /// A pool of `slots` instances, memories, and tables, reserved as the engine is made: for instances made and
    /// dropped in bursts, as runs and reactions are, which then map no memory of their own.
    Pooled {
        /// How many of each the pool holds.
        slots: u32,
        /// The most elements each pooled table holds.
        table_elements: usize,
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

/// The WebAssembly stack limit in bytes, clamped to at least 1 byte.
pub fn wasm_stack_bound(limit_bytes: u64) -> usize {
    usize::try_from(limit_bytes).unwrap_or(usize::MAX).max(1)
}

/// The OS worker stack sizing needed to run a WebAssembly stack of `max_wasm_stack_bytes` without hitting the OS guard
/// page before Wasmtime traps.
pub fn worker_stack(max_wasm_stack_bytes: u64) -> WorkerStack {
    let bound = wasm_stack_bound(max_wasm_stack_bytes);
    if bound <= DEFAULT_WASM_STACK_BYTES {
        WorkerStack::Default
    } else {
        WorkerStack::Sized(bound.saturating_add(HOST_STACK_HEADROOM_BYTES))
    }
}

/// An engine that burns fuel, canonicalizes floating-point NaNs and relaxed SIMD for cross-architecture determinism,
/// caps the WebAssembly call stack at `max_wasm_stack_bytes`, enables WebAssembly exception handling (with `wasm_gc`
/// and `wasm_function_references` disabled), keeps no wasm backtrace, and takes each instance as `allocation` says,
/// each memory of at most `most_memory_bytes`, which [`memory_bound`] made. The executor `executor` names it in its
/// error.
///
/// Each memory reserves only what it may grow to, so a pool sized for many instances fits a host that bounds its
/// address space; bounds are checked by the code rather than elided by a 4 GiB reservation. Pooled GC heaps are
/// likewise bounded to `slots` so enabling `wasm_exceptions` does not reserve Wasmtime's default 1,000 heaps. A
/// fault's detail is the trap's message alone: it crosses mail, which a wasm backtrace outgrows.
///
/// # Errors
///
/// [`Unstarted`] when wasmtime cannot make the engine, as when the host refuses the pool its memory.
pub fn engine(
    executor: &'static str,
    most_memory_bytes: usize,
    max_wasm_stack_bytes: usize,
    allocation: Allocation,
) -> Result<Engine, Unstarted> {
    let strategy = match allocation {
        Allocation::Pooled { slots, table_elements } => {
            let bounded_slots = slots.max(1);
            let mut pool = PoolingAllocationConfig::new();
            pool.total_core_instances(bounded_slots)
                .total_memories(bounded_slots)
                .total_tables(bounded_slots)
                .total_gc_heaps(bounded_slots)
                .table_elements(table_elements)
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
        .cranelift_nan_canonicalization(true)
        .relaxed_simd_deterministic(true)
        .max_wasm_stack(max_wasm_stack_bytes)
        .async_stack_size(max_wasm_stack_bytes.max(DEFAULT_ASYNC_STACK_BYTES))
        .wasm_exceptions(true)
        .wasm_gc(false)
        .wasm_function_references(false)
        .wasm_backtrace_max_frames(None)
        .memory_reservation(u64::try_from(most_memory_bytes).unwrap_or(u64::MAX))
        .allocation_strategy(strategy);

    Engine::new(&config).map_err(|error| Unstarted::new(executor, format!("{error:#}")))
}

/// Why an executor was not made: which executor, and wasmtime's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unstarted {
    executor: &'static str,
    why: String,
}

impl Unstarted {
    /// Why the executor `executor` was not made, in `why`, wasmtime's own words.
    #[must_use]
    pub const fn new(executor: &'static str, why: String) -> Self {
        Self { executor, why }
    }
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
    use std::thread;
    use wasmtime::{Instance, Module, Store, Trap};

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
        let types = vector(&[vec![0x60, 1, 0x7f, 0], vec![0x60, 0, 1, 0x7f]]);
        let functions = vector(&[vec![1]]);
        let tags = vector(&[vec![0x00, 0x00]]);
        let exports = vector(&[[name("run"), vec![0, 0]].concat()]);
        let body = vec![
            0x00, 0x02, 0x7f, 0x1f, 0x40, 0x01, 0x00, 0x00, 0x00, 0x41, 42, 0x08, 0x00, 0x0b, 0x41, 0x00, 0x0b, 0x0b,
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

    /// A minimal module exporting `add_f64: (f64, f64) -> f64` and `add_f32: (f32, f32) -> f32`.
    fn nan_module() -> Vec<u8> {
        let types = vector(&[vec![0x60, 2, 0x7c, 0x7c, 1, 0x7c], vec![0x60, 2, 0x7d, 0x7d, 1, 0x7d]]);
        let functions = vector(&[vec![0], vec![1]]);
        let exports = vector(&[[name("add_f64"), vec![0, 0]].concat(), [name("add_f32"), vec![0, 1]].concat()]);
        let add_f64 = vec![0, 0x20, 0, 0x20, 1, 0xa0, 0x0b];
        let add_f32 = vec![0, 0x20, 0, 0x20, 1, 0x92, 0x0b];
        let bodies = vector(&[[leb(add_f64.len()), add_f64].concat(), [leb(add_f32.len()), add_f32].concat()]);

        [
            b"\0asm\x01\0\0\0".to_vec(),
            wasm_section(1, &types),
            wasm_section(3, &functions),
            wasm_section(7, &exports),
            wasm_section(10, &bodies),
        ]
        .concat()
    }

    /// A minimal module declaring a single `funcref` table with `elements` initial entries.
    fn table_module(elements: usize) -> Vec<u8> {
        let mut table = vec![1, 0x70, 0x00];
        table.extend(leb(elements));

        [b"\0asm\x01\0\0\0".to_vec(), wasm_section(4, &table)].concat()
    }

    /// A minimal module exporting `recurse: (i32) -> i32` that spills 8 `i64` values per frame across the recursive
    /// call so each frame consumes at least 80 bytes of stack and cannot be tail-call optimized.
    fn recursive_module() -> Vec<u8> {
        let types = vector(&[vec![0x60, 1, 0x7f, 1, 0x7f]]);
        let functions = vector(&[vec![0]]);
        let exports = vector(&[[name("recurse"), vec![0, 0]].concat()]);
        let mut body = vec![
            1, 1, 0x7f, // 1 local of type i32 (index 1)
            0x20, 0,    // local.get 0
            0x45, // i32.eqz
            0x04, 0x40, // if void
            0x41, 0,    // i32.const 0
            0x0f, // return
            0x0b, // end
        ];
        for offset in 0..8u8 {
            body.extend([0x20, 0, 0xad, 0x42, offset, 0x7c]);
        }
        body.extend([0x20, 0, 0x41, 1, 0x6b, 0x10, 0, 0x21, 1]);
        body.extend([0x7c; 7]); // 7x i64.add
        body.extend([0xa7, 0x20, 1, 0x6a, 0x0b]);
        let bodies = vector(&[[leb(body.len()), body].concat()]);

        [
            b"\0asm\x01\0\0\0".to_vec(),
            wasm_section(1, &types),
            wasm_section(3, &functions),
            wasm_section(7, &exports),
            wasm_section(10, &bodies),
        ]
        .concat()
    }

    #[test]
    fn wasm_exceptions_throw_and_catch_succeeds_in_pooled_and_on_demand_engines() {
        // Catches `wasm_exceptions` not enabled or pooled `total_gc_heaps` failing to allocate an exception object.
        let wasm = throwing_module();
        for allocation in [Allocation::Pooled { slots: 1, table_elements: 65_536 }, Allocation::OnDemand] {
            let Ok(eng) = engine("test", memory_bound(1 << 20), DEFAULT_WASM_STACK_BYTES, allocation) else {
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
        // Catches Cargo's `gc` feature silently enabling `wasm_gc` or `wasm_function_references` on Bloomery engines.
        let Ok(eng) = engine("test", memory_bound(1 << 20), DEFAULT_WASM_STACK_BYTES, Allocation::OnDemand) else {
            panic!("engine starts");
        };
        assert!(Module::new(&eng, gc_struct_module()).is_err(), "wasm_gc struct module must be rejected");
        assert!(
            Module::new(&eng, function_reference_module()).is_err(),
            "wasm_function_references module must be rejected"
        );
    }

    #[test]
    fn nan_operations_produce_canonical_bit_patterns() {
        // Catches missing `cranelift_nan_canonicalization(true)`, which lets x86_64 and ARM64 preserve distinct NaN
        // payload bits and diverge Pure program output digests across architectures.
        let Ok(eng) = engine("test", memory_bound(1 << 20), DEFAULT_WASM_STACK_BYTES, Allocation::OnDemand) else {
            panic!("engine starts");
        };
        let Ok(module) = Module::new(&eng, nan_module()) else {
            panic!("nan module compiles");
        };
        let mut store = Store::new(&eng, ());
        assert!(store.set_fuel(1_000_000).is_ok());
        let Ok(instance) = Instance::new(&mut store, &module, &[]) else {
            panic!("nan module instantiates");
        };
        let Ok(add_f64) = instance.get_typed_func::<(f64, f64), f64>(&mut store, "add_f64") else {
            panic!("add_f64 exported");
        };
        let Ok(add_f32) = instance.get_typed_func::<(f32, f32), f32>(&mut store, "add_f32") else {
            panic!("add_f32 exported");
        };

        let payload_f64 = f64::from_bits(0x7ff8_0000_0000_0042);
        let Ok(out_f64) = add_f64.call(&mut store, (payload_f64, 0.0)) else {
            panic!("add_f64 runs");
        };
        assert_eq!(out_f64.to_bits(), 0x7ff8_0000_0000_0000);

        let payload_f32 = f32::from_bits(0x7fc0_0042);
        let Ok(out_f32) = add_f32.call(&mut store, (payload_f32, 0.0)) else {
            panic!("add_f32 runs");
        };
        assert_eq!(out_f32.to_bits(), 0x7fc0_0000);
    }

    #[test]
    fn pooled_table_elements_allows_large_tables_and_enforces_configured_cap() {
        // Catches Wasmtime's default 20,000-element pooling cap rejecting large modules, or `table_elements` not
        // being wired to `PoolingAllocationConfig::table_elements`.
        let wasm = table_module(25_000);

        let Ok(large) = engine(
            "test",
            memory_bound(1 << 20),
            DEFAULT_WASM_STACK_BYTES,
            Allocation::Pooled { slots: 1, table_elements: 65_536 },
        ) else {
            panic!("large-table engine starts");
        };
        let module = match Module::new(&large, &wasm) {
            Ok(module) => module,
            Err(err) => panic!("table module compiles: {err:#}"),
        };
        let mut store = Store::new(&large, ());
        assert!(Instance::new(&mut store, &module, &[]).is_ok(), "25,000-element table fits in 65,536-element pool");

        let Ok(small) = engine(
            "test",
            memory_bound(1 << 20),
            DEFAULT_WASM_STACK_BYTES,
            Allocation::Pooled { slots: 1, table_elements: 1_024 },
        ) else {
            panic!("small-table engine starts");
        };
        assert!(Module::new(&small, &wasm).is_err(), "25,000-element table is refused by 1,024-element pool");
    }

    #[test]
    fn raised_wasm_stack_runs_deep_recursion_and_traps_at_configured_limit() {
        // Catches `max_wasm_stack` not being applied or failing Wasmtime's `async_stack_size` validation past 2 MiB.
        let wasm = recursive_module();

        let Ok(default_eng) = engine("test", memory_bound(1 << 20), DEFAULT_WASM_STACK_BYTES, Allocation::OnDemand)
        else {
            panic!("default-stack engine starts");
        };
        let Ok(module) = Module::new(&default_eng, &wasm) else {
            panic!("recursive module compiles");
        };
        let mut store = Store::new(&default_eng, ());
        assert!(store.set_fuel(100_000_000).is_ok());
        let Ok(instance) = Instance::new(&mut store, &module, &[]) else {
            panic!("recursive module instantiates");
        };
        let Ok(recurse) = instance.get_typed_func::<i32, i32>(&mut store, "recurse") else {
            panic!("recurse exported");
        };
        let Err(err) = recurse.call(&mut store, 30_000) else {
            panic!("30,000 frames must exhaust a 512 KiB stack");
        };
        assert_eq!(err.downcast_ref::<Trap>(), Some(&Trap::StackOverflow));

        let stack_bytes = match worker_stack(4 << 20) {
            WorkerStack::Sized(bytes) => bytes,
            WorkerStack::Default => panic!("4 MiB wasm stack must request a sized OS thread"),
        };
        #[allow(clippy::disallowed_methods, reason = "test spawns an explicitly sized thread to verify stack headroom")]
        let handle = thread::Builder::new().stack_size(stack_bytes).spawn(move || {
            let Ok(raised) = engine("test", memory_bound(1 << 20), 4 << 20, Allocation::OnDemand) else {
                panic!("4 MiB stack engine starts");
            };
            let Ok(module) = Module::new(&raised, &wasm) else {
                panic!("recursive module compiles");
            };
            let mut store = Store::new(&raised, ());
            assert!(store.set_fuel(100_000_000).is_ok());
            let Ok(instance) = Instance::new(&mut store, &module, &[]) else {
                panic!("recursive module instantiates");
            };
            let Ok(recurse) = instance.get_typed_func::<i32, i32>(&mut store, "recurse") else {
                panic!("recurse exported");
            };
            assert!(recurse.call(&mut store, 30_000).is_ok(), "30,000 frames succeed with 4 MiB wasm stack");
            let Err(err) = recurse.call(&mut store, 250_000) else {
                panic!("250,000 frames must exhaust a 4 MiB stack");
            };
            assert_eq!(err.downcast_ref::<Trap>(), Some(&Trap::StackOverflow));
        });
        let Ok(handle) = handle else {
            panic!("sized test thread spawns");
        };
        assert!(handle.join().is_ok());
    }
}
