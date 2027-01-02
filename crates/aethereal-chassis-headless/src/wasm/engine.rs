//! The engines the native host's executors make for themselves, one profile for each kind of work, and the bound on
//! each memory they run (ADR-0015, ADR-0064, ADR-0065, ADR-0071):
//!
//! - **Deterministic** ([`engine`]): programs and reactions from a pool, views each on its own, burning fuel and
//!   canonicalizing NaNs, as two machines must agree on what they compute.
//! - **Throughput** ([`throughput_engine`]): WASI tools from a pool, fuel only when metered, bounds checks elided by a
//!   4 GiB reservation, as a compiler's pass is large and its output its own.
//! - **Guest** ([`guest_engine`]): actor guests, each instance its own, without exception handling.
//!
//! Every profile checks its epoch, so a store of any of them can be cancelled from another thread
//! ([`EpochCanceller`](super::EpochCanceller)); a profile's precompile compatibility hash is its own, so their modules
//! share one [`DiskCache`](super::DiskCache) without loading each other's.
//!
//! Unprofiled engines omit native OS unwind tables on non-Windows hosts (`native_unwind_info(false)`) to avoid
//! quadratic `libunwind` frame registration and deregistration on macOS when loading and dropping large modules, while
//! leaving Wasmtime's own frame-pointer traps, epoch checks, and WebAssembly exceptions intact. Windows keeps native
//! unwind tables as its ABI requires, and [`guest_engine`] keeps them whenever an external OS profiler is requested.

use crate::WorkerStack;
use std::error::Error;
use std::fmt;
use wasmtime::{
    Config, Engine, InstanceAllocationStrategy, OptLevel, PoolingAllocationConfig, ProfilingStrategy, RegallocAlgorithm,
};

/// The bytes of a WebAssembly page: what a linear memory grows by.
const PAGE_BYTES: usize = 1 << 16;

/// The most bytes a 32-bit linear memory holds.
const MOST_MEMORY_BYTES: usize = 1 << 32;

/// Wasmtime's default WebAssembly stack size (512 KiB): fits comfortably inside Rust's 2 MiB default OS thread stack.
const DEFAULT_WASM_STACK_BYTES: usize = 512 << 10;

/// WebAssembly call stack ceiling for actor guests compiled with `OptLevel::None + RegallocAlgorithm::SinglePass`:
/// unoptimized single-pass allocation emits larger stack frames for deep `view!`/Taffy layout trees (such as `Desk`
/// and complex project stages) than Wasmtime's 512 KiB default.
pub const GUEST_MAX_WASM_STACK_BYTES: usize = 8 << 20;

/// Wasmtime's default `async_stack_size` validation ceiling (2 MiB).
const DEFAULT_ASYNC_STACK_BYTES: usize = 2 << 20;

/// Host frame headroom above `max_wasm_stack_bytes` so Wasmtime traps cleanly before hitting the OS stack guard page.
const HOST_STACK_HEADROOM_BYTES: usize = 2 << 20;

/// The most elements a throughput engine's pooled table holds: room above the largest table a toolchain's pass
/// declares, Sabi's analysis at 44,708 function references, for passes that grow.
const THROUGHPUT_TABLE_ELEMENTS: usize = 131_072;

/// The most bytes a throughput engine's pooled instance's own state takes, which grows with the functions it lets
/// escape into its table or exports: room for a compiler's pass of well over a hundred thousand functions, where
/// Wasmtime's default of 1 MiB holds a few tens of thousands.
const MOST_THROUGHPUT_INSTANCE_BYTES: usize = 16 << 20;

/// The address space a 32-bit memory can reach: what a throughput engine's memory reserves on a 64-bit host, so its
/// loads and stores need no bounds check of their own.
const MEMORY_RESERVATION_BYTES: u64 = 1 << 32;

/// Pooled linear-memory slots reserved per concurrent instance on engines with `wasm_exceptions(true)`: one for the
/// module's own linear memory (`max_memories_per_module(1)`) and one for the store's lazy WebAssembly exception GC
/// heap (`MemoryKind::GcHeap`), which Wasmtime allocates out of the same `MemoryPool`.
const MEMORIES_PER_EXCEPTION_SLOT: u32 = 2;

/// Whether an engine's code checks its epoch, so a store of it can be cancelled from another thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Epochs {
    /// It checks: each of its stores must be armed as it is made (`arm_epoch` or `ride_epochs`), or it traps at its
    /// first check.
    Interrupt,
    /// It does not: for stores made by code the host does not own, which cannot arm them, as Sabi's macro host's are.
    Unchecked,
}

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
#[must_use]
pub fn memory_bound(limit_bytes: u64) -> usize {
    usize::try_from(limit_bytes).unwrap_or(usize::MAX).clamp(PAGE_BYTES, MOST_MEMORY_BYTES).next_multiple_of(PAGE_BYTES)
}

/// The WebAssembly stack limit in bytes, clamped to at least 1 byte.
#[must_use]
pub fn wasm_stack_bound(limit_bytes: u64) -> usize {
    usize::try_from(limit_bytes).unwrap_or(usize::MAX).max(1)
}

/// The OS worker stack sizing needed to run a WebAssembly stack of `max_wasm_stack_bytes` without hitting the OS guard
/// page before Wasmtime traps.
#[must_use]
pub fn worker_stack(max_wasm_stack_bytes: u64) -> WorkerStack {
    let bound = wasm_stack_bound(max_wasm_stack_bytes);
    if bound <= DEFAULT_WASM_STACK_BYTES {
        WorkerStack::Default
    } else {
        WorkerStack::Sized(bound.saturating_add(HOST_STACK_HEADROOM_BYTES))
    }
}

/// Whether an engine targeting `windows` with `profiler` emits native OS unwind tables (`.eh_frame` on Unix, SEH
/// tables on Windows).
///
/// Windows requires native unwind tables as part of its ABI, and Wasmtime refuses `native_unwind_info(false)` on
/// Windows. External OS profilers also use native unwind tables to walk WebAssembly frames. Elsewhere, omitting them
/// avoids quadratic `libunwind` frame registration and deregistration on macOS when loading and dropping large
/// modules, while preserving Wasmtime's own frame-pointer traps, epoch interruption, and WebAssembly exceptions.
const fn needs_native_unwind_info(windows: bool, profiler: ProfilingStrategy) -> bool {
    windows || !matches!(profiler, ProfilingStrategy::None)
}

/// A deterministic engine: one that burns fuel, canonicalizes floating-point NaNs and relaxed SIMD for
/// cross-architecture determinism, checks its epoch, caps the WebAssembly call stack at `max_wasm_stack_bytes`, enables WebAssembly exception handling (with `wasm_gc`
/// and `wasm_function_references` disabled), keeps no wasm backtrace, and takes each instance as `allocation` says,
/// each memory of at most `most_memory_bytes`, which [`memory_bound`] made. The executor `executor` names it in its
/// error.
///
/// Each memory reserves only what it may grow to, so a pool sized for many instances fits a host that bounds its
/// address space; bounds are checked by the code rather than elided by a 4 GiB reservation. Pooled GC heaps are
/// likewise bounded to `slots` so enabling `wasm_exceptions` does not reserve Wasmtime's default 1,000 heaps. A
/// fault's detail is the trap's message alone: it crosses mail, which a wasm backtrace outgrows. Native OS unwind
/// tables are omitted on non-Windows hosts so dropping compiled modules does not pay quadratic `libunwind`
/// deregistration on macOS.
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
                .total_memories(bounded_slots.saturating_mul(MEMORIES_PER_EXCEPTION_SLOT))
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
        .epoch_interruption(true)
        .cranelift_nan_canonicalization(true)
        .relaxed_simd_deterministic(true)
        .max_wasm_stack(max_wasm_stack_bytes)
        .async_stack_size(max_wasm_stack_bytes.max(DEFAULT_ASYNC_STACK_BYTES))
        .wasm_exceptions(true)
        .wasm_gc(false)
        .wasm_function_references(false)
        .wasm_backtrace_max_frames(None)
        .native_unwind_info(needs_native_unwind_info(cfg!(windows), ProfilingStrategy::None))
        .memory_reservation(u64::try_from(most_memory_bytes).unwrap_or(u64::MAX))
        .allocation_strategy(strategy);

    Engine::new(&config).map_err(|error| Unstarted::new(executor, format!("{error:#}")))
}

/// A throughput engine, for WASI tools such as a compiler's passes, which checks its epoch as `epochs` says, burns fuel
/// only when `metered`, caps the WebAssembly call stack at `max_wasm_stack_bytes`, enables WebAssembly exception
/// handling (with `wasm_gc` and `wasm_function_references` disabled), keeps no wasm backtrace, and takes each
/// instance's memory, of at most `most_memory_bytes`, from a pool of `slots` on a 64-bit host, and maps it as it is
/// made on a 32-bit one. The executor `executor` names it in its error.
///
/// It is not the deterministic [`engine`], which is sized for many small pooled guests whose outputs must agree across
/// machines, because a tool's run differs on each count:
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
///   run ends. Each instance holds one memory and one table, of at most `THROUGHPUT_TABLE_ELEMENTS` elements. A
///   32-bit host has no address space for `slots` such reservations, and maps each instance as it is made.
/// - **No NaN canonicalization and no deterministic relaxed SIMD**: what a tool writes is its own computation, not a
///   state two machines must agree on bit for bit, and Sabi's own runner compiles its passes without them.
///
/// A fault's detail is the trap's message alone: it crosses mail, which a wasm backtrace outgrows. Native OS unwind
/// tables are omitted on non-Windows hosts to avoid quadratic `libunwind` frame registration and deregistration on
/// macOS for large WASI and compiler modules. Each configuration
/// has a precompile compatibility hash of its own, so a module kept compiled by a metered engine is never loaded by an
/// unmetered one, nor one of an engine that checks its epoch by one that does not.
///
/// # Errors
///
/// [`Unstarted`] when wasmtime cannot make the engine.
pub fn throughput_engine(
    executor: &'static str,
    epochs: Epochs,
    metered: bool,
    most_memory_bytes: usize,
    max_wasm_stack_bytes: usize,
    slots: u32,
) -> Result<Engine, Unstarted> {
    let mut config = Config::new();
    config
        .consume_fuel(metered)
        .epoch_interruption(epochs == Epochs::Interrupt)
        .max_wasm_stack(max_wasm_stack_bytes)
        .async_stack_size(max_wasm_stack_bytes.max(DEFAULT_ASYNC_STACK_BYTES))
        .wasm_exceptions(true)
        .wasm_gc(false)
        .wasm_function_references(false)
        .wasm_backtrace_max_frames(None)
        .native_unwind_info(needs_native_unwind_info(cfg!(windows), ProfilingStrategy::None));

    // A 64-bit host reserves 4 GiB a memory, which elides bounds checks, and a pooled slot of that much for each run;
    // a 32-bit one has room for neither.
    if usize::BITS < 64 {
        config.memory_reservation(u64::try_from(most_memory_bytes).unwrap_or(u64::MAX));
    } else {
        let slots = slots.max(1);
        let mut pool = PoolingAllocationConfig::new();
        pool.total_core_instances(slots)
            .total_memories(slots.saturating_mul(MEMORIES_PER_EXCEPTION_SLOT))
            .total_tables(slots)
            .total_gc_heaps(slots)
            .max_memories_per_module(1)
            .max_tables_per_module(1)
            .table_elements(THROUGHPUT_TABLE_ELEMENTS)
            .max_core_instance_size(MOST_THROUGHPUT_INSTANCE_BYTES)
            .max_memory_size(most_memory_bytes);
        config
            .memory_reservation(MEMORY_RESERVATION_BYTES)
            .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    }

    Engine::new(&config).map_err(|error| Unstarted::new(executor, format!("{error:#}")))
}

/// A guest engine, for actor guests: it checks its epoch, maps each instance as it is made, uses Cranelift's fast
/// compile profile (`OptLevel::None` with `RegallocAlgorithm::SinglePass`) so hot-reloaded guest modules compile in
/// a fraction of the time while `throughput_engine` keeps full `OptLevel::Speed` for Sabi compiler passes, and
/// disables exception handling and the GC infrastructure and proposals Cargo's `gc` feature enables. It names its
/// code to `profiler` and omits native OS unwind tables on non-Windows hosts whenever `profiler` is
/// [`ProfilingStrategy::None`], keeping them when an external OS profiler is requested or when targeting Windows.
///
/// # Errors
///
/// Why wasmtime could not make the engine.
pub fn guest_engine(profiler: ProfilingStrategy) -> wasmtime::Result<Engine> {
    let mut config = Config::new();
    config
        .epoch_interruption(true)
        .max_wasm_stack(GUEST_MAX_WASM_STACK_BYTES)
        .async_stack_size(GUEST_MAX_WASM_STACK_BYTES.max(DEFAULT_ASYNC_STACK_BYTES))
        .wasm_exceptions(false)
        .wasm_gc(false)
        .wasm_function_references(false)
        .gc_support(false)
        .cranelift_opt_level(OptLevel::None)
        .cranelift_regalloc_algorithm(RegallocAlgorithm::SinglePass)
        .native_unwind_info(needs_native_unwind_info(cfg!(windows), profiler))
        .profiler(profiler);

    Engine::new(&config)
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
    use crate::wasm::Limiter;
    use crate::wasm::epoch::ride_epochs;
    use crate::wasm::handmade::{leb, wasm_section};
    #[cfg(unix)]
    use std::collections::hash_map::DefaultHasher;
    use std::fmt::Write;
    #[cfg(unix)]
    use std::hash::{Hash, Hasher};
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
            ride_epochs(&mut store);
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
        ride_epochs(&mut store);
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
        ride_epochs(&mut store);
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
        ride_epochs(&mut store);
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
            ride_epochs(&mut store);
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
        let mut store = Store::new(engine, ());
        ride_epochs(&mut store);
        if let Some(fuel) = fuel {
            store.set_fuel(fuel)?;
        }

        counted_with(engine, &mut store, n)
    }

    /// What `count(n)` comes to on `engine` in `store`, as it was armed.
    fn counted_with(engine: &Engine, store: &mut Store<()>, n: i32) -> wasmtime::Result<i32> {
        let module = Module::new(engine, wat::parse_str(COUNTING)?)?;
        let instance = Instance::new(&mut *store, &module, &[])?;

        instance.get_typed_func::<i32, i32>(&mut *store, "count")?.call(store, n)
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
        let engine = throughput_engine("test", Epochs::Interrupt, false, memory_bound(64 << 20), 1 << 20, 1)
            .unwrap_or_else(|error| panic!("{error}"));
        let wasm = wat::parse_str(tabled(elements)).unwrap_or_else(|error| panic!("{error}"));
        let module = Module::new(&engine, wasm).unwrap_or_else(|error| panic!("{error:#}"));
        for _ in 0..2 {
            let mut store = Store::new(&engine, Limiter::new(4 << 20));
            ride_epochs(&mut store);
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
            throughput_engine("test", Epochs::Interrupt, metered, memory_bound(1 << 20), 1 << 20, 1)
                .unwrap_or_else(|unstarted| panic!("{unstarted}"))
        };
        let unmetered = engine(false);
        let metered = engine(true);

        assert_eq!(counted(&unmetered, None, 1_000_000).ok(), Some(1_000_000));
        let spent = counted(&metered, Some(10_000), 1_000_000);
        assert_eq!(spent.err().and_then(|error| error.downcast_ref::<Trap>().copied()), Some(Trap::OutOfFuel));
        assert_eq!(counted(&metered, Some(100_000_000), 1_000).ok(), Some(1_000));
    }

    #[test]
    fn every_profile_but_the_unchecked_checks_its_epoch() {
        // Catches a profile left without epoch checks, whose stores no cancel stops, and the macro host's unchecked
        // engine made to check, where Sabi's unarmed stores would trap at their first check (ADR-0071).
        let checked = [
            engine("test", memory_bound(1 << 20), DEFAULT_WASM_STACK_BYTES, Allocation::OnDemand),
            engine(
                "test",
                memory_bound(1 << 20),
                DEFAULT_WASM_STACK_BYTES,
                Allocation::Pooled { slots: 1, table_elements: 1_024 },
            ),
            throughput_engine("test", Epochs::Interrupt, false, memory_bound(1 << 20), 1 << 20, 1),
            guest_engine(ProfilingStrategy::None).map_err(|error| Unstarted::new("test", format!("{error:#}"))),
        ];
        for engine in checked {
            let engine = engine.unwrap_or_else(|unstarted| panic!("{unstarted}"));
            let mut store = Store::new(&engine, ());
            // A profile that burns no fuel refuses it, and runs as unbounded by fuel as it would.
            let _ = store.set_fuel(1_000_000);
            let unarmed = counted_with(&engine, &mut store, 10);
            assert_eq!(unarmed.err().and_then(|error| error.downcast_ref::<Trap>().copied()), Some(Trap::Interrupt));
        }

        let unchecked = throughput_engine("test", Epochs::Unchecked, false, memory_bound(1 << 20), 1 << 20, 1)
            .unwrap_or_else(|unstarted| panic!("{unstarted}"));
        unchecked.increment_epoch();
        let mut store = Store::new(&unchecked, ());
        assert_eq!(counted_with(&unchecked, &mut store, 10).ok(), Some(10));
    }

    /// A minimal module exporting `trap: () -> ()` that executes `unreachable`.
    const TRAPPING: &str = r#"(module (func (export "trap") unreachable))"#;

    /// The precompile compatibility digest of `engine`.
    #[cfg(unix)]
    fn precompile_hash(engine: &Engine) -> u64 {
        let mut hasher = DefaultHasher::new();
        engine.precompile_compatibility_hash().hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn native_unwind_info_policy_omits_unprofiled_non_windows_and_keeps_windows_and_profilers() {
        // Catches disabling native unwind info on Windows (where Wasmtime rejects `native_unwind_info(false)`),
        // leaving it on for unprofiled Unix engines (reintroducing quadratic `libunwind` deregistration on macOS),
        // or stripping it when an external OS profiler is requested.
        let profilers = [
            ProfilingStrategy::PerfMap,
            ProfilingStrategy::JitDump,
            ProfilingStrategy::VTune,
            ProfilingStrategy::Pulley,
        ];

        assert!(!needs_native_unwind_info(false, ProfilingStrategy::None));
        assert!(needs_native_unwind_info(true, ProfilingStrategy::None));
        for profiler in profilers {
            assert!(needs_native_unwind_info(false, profiler));
            assert!(needs_native_unwind_info(true, profiler));
        }
    }

    #[test]
    fn unprofiled_engines_disable_native_unwind_info_while_profiled_guest_keeps_it() {
        // Catches any engine profile regressing to Wasmtime's default `native_unwind_info(true)` on non-Windows
        // hosts, or `guest_engine` failing to keep native unwind tables enabled (with its own precompile compatibility
        // hash) when an external profiler is requested.
        let deterministic = engine("test", memory_bound(1 << 20), DEFAULT_WASM_STACK_BYTES, Allocation::OnDemand)
            .unwrap_or_else(|unstarted| panic!("{unstarted}"));
        let throughput = throughput_engine("test", Epochs::Interrupt, false, memory_bound(1 << 20), 1 << 20, 1)
            .unwrap_or_else(|unstarted| panic!("{unstarted}"));
        let guest_unprofiled = guest_engine(ProfilingStrategy::None).unwrap_or_else(|error| panic!("{error:#}"));

        let expected = Some(cfg!(windows));
        assert_eq!(deterministic.get_native_unwind_info(), expected);
        assert_eq!(throughput.get_native_unwind_info(), expected);
        assert_eq!(guest_unprofiled.get_native_unwind_info(), expected);

        #[cfg(unix)]
        {
            let guest_profiled = guest_engine(ProfilingStrategy::PerfMap).unwrap_or_else(|error| panic!("{error:#}"));
            assert_eq!(guest_profiled.get_native_unwind_info(), Some(true));
            assert_ne!(precompile_hash(&guest_unprofiled), precompile_hash(&guest_profiled));
        }
    }

    #[test]
    fn unprofiled_engines_handle_traps_exceptions_and_epochs_without_native_unwind_info() {
        // Catches omitting native OS unwind tables breaking Wasmtime's own trap handling, WebAssembly exception
        // handling in deterministic or throughput engines, or epoch interruption in any unprofiled engine.
        let trap_wasm = wat::parse_str(TRAPPING).unwrap_or_else(|error| panic!("{error}"));
        let deterministic = engine("test", memory_bound(1 << 20), DEFAULT_WASM_STACK_BYTES, Allocation::OnDemand)
            .unwrap_or_else(|unstarted| panic!("{unstarted}"));
        let throughput = throughput_engine("test", Epochs::Interrupt, false, memory_bound(1 << 20), 1 << 20, 1)
            .unwrap_or_else(|unstarted| panic!("{unstarted}"));
        let guest = guest_engine(ProfilingStrategy::None).unwrap_or_else(|error| panic!("{error:#}"));

        for eng in [&deterministic, &throughput, &guest] {
            let module = Module::new(eng, &trap_wasm).unwrap_or_else(|error| panic!("{error:#}"));
            let mut store = Store::new(eng, ());
            ride_epochs(&mut store);
            let _ = store.set_fuel(1_000_000);
            let instance = Instance::new(&mut store, &module, &[]).unwrap_or_else(|error| panic!("{error:#}"));
            let trap =
                instance.get_typed_func::<(), ()>(&mut store, "trap").unwrap_or_else(|error| panic!("{error:#}"));
            let Err(err) = trap.call(&mut store, ()) else {
                panic!("unreachable must trap");
            };
            assert_eq!(err.downcast_ref::<Trap>(), Some(&Trap::UnreachableCodeReached));
        }

        let exc_module = Module::new(&throughput, throwing_module()).unwrap_or_else(|error| panic!("{error:#}"));
        let mut exc_store = Store::new(&throughput, ());
        ride_epochs(&mut exc_store);
        let exc_instance = Instance::new(&mut exc_store, &exc_module, &[]).unwrap_or_else(|error| panic!("{error:#}"));
        let run =
            exc_instance.get_typed_func::<(), i32>(&mut exc_store, "run").unwrap_or_else(|error| panic!("{error:#}"));
        assert_eq!(run.call(&mut exc_store, ()).ok(), Some(42));

        let mut interrupted = Store::new(&guest, ());
        interrupted.set_epoch_deadline(1);
        guest.increment_epoch();
        let Err(err) = counted_with(&guest, &mut interrupted, 10) else {
            panic!("advanced epoch must interrupt");
        };
        assert_eq!(err.downcast_ref::<Trap>(), Some(&Trap::Interrupt));
    }

    /// A minimal module declaring both a 1-page linear memory and a WebAssembly exception (`tag` + `try_table` +
    /// `throw`) so instantiating and calling `run` allocates both a linear memory slot and a lazy GC heap memory slot.
    fn throwing_memory_module() -> Vec<u8> {
        let types = vector(&[vec![0x60, 1, 0x7f, 0], vec![0x60, 0, 1, 0x7f]]);
        let functions = vector(&[vec![1]]);
        let memories = vector(&[vec![0x00, 0x01]]);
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
            wasm_section(5, &memories),
            wasm_section(13, &tags),
            wasm_section(7, &exports),
            wasm_section(10, &bodies),
        ]
        .concat()
    }

    #[test]
    fn pooled_engines_allow_full_concurrency_when_instances_use_linear_memory_and_exceptions() {
        // Catches `total_memories(slots)` exhausting memory stripe 0 when `slots` concurrent instances each hold a
        // linear memory and allocate a lazy GC heap for WebAssembly exceptions (as parallel Sabi `analyse` + `emit`
        // runs do).
        let slots: u32 = 4;
        let wasm = throwing_memory_module();
        let throughput = throughput_engine("test", Epochs::Interrupt, false, memory_bound(1 << 20), 1 << 20, slots)
            .unwrap_or_else(|unstarted| panic!("{unstarted}"));
        let deterministic = engine(
            "test",
            memory_bound(1 << 20),
            DEFAULT_WASM_STACK_BYTES,
            Allocation::Pooled { slots, table_elements: 1_024 },
        )
        .unwrap_or_else(|unstarted| panic!("{unstarted}"));

        for (label, eng, metered) in [("throughput", &throughput, false), ("deterministic", &deterministic, true)] {
            let module = Module::new(eng, &wasm).unwrap_or_else(|error| panic!("{label} compiles: {error:#}"));
            let mut live = Vec::with_capacity(usize::try_from(slots).unwrap_or(4));
            for slot in 0..slots {
                let mut store = Store::new(eng, ());
                ride_epochs(&mut store);
                if metered {
                    assert!(store.set_fuel(1_000_000).is_ok());
                }
                let instance = Instance::new(&mut store, &module, &[])
                    .unwrap_or_else(|error| panic!("{label} slot {slot} instantiates: {error:#}"));
                let run = instance
                    .get_typed_func::<(), i32>(&mut store, "run")
                    .unwrap_or_else(|error| panic!("{label} slot {slot} exports run: {error:#}"));
                let answer = run
                    .call(&mut store, ())
                    .unwrap_or_else(|error| panic!("{label} slot {slot} catches exception: {error:#}"));
                assert_eq!(answer, 42);
                live.push((store, instance));
            }
            assert_eq!(live.len(), usize::try_from(slots).unwrap_or(4));
        }
    }

    #[test]
    fn guest_engine_supports_stack_frames_above_512_kib_under_single_pass_regalloc() {
        // Catches `guest_engine` leaving Wasmtime's 512 KiB default `max_wasm_stack`, which caused large `SinglePass`
        // guest screens (such as `bloomery.desk` inside an offscreen `Environment`) to trap with stack exhaustion.
        let wasm = recursive_module();
        let stack_bytes = match worker_stack(GUEST_MAX_WASM_STACK_BYTES as u64) {
            WorkerStack::Sized(bytes) => bytes,
            WorkerStack::Default => panic!("guest wasm stack must exceed default 512 KiB"),
        };
        #[allow(clippy::disallowed_methods, reason = "test spawns an explicitly sized thread to verify stack headroom")]
        let handle = thread::Builder::new().stack_size(stack_bytes).spawn(move || {
            let eng = guest_engine(ProfilingStrategy::None).unwrap_or_else(|error| panic!("guest_engine: {error:#}"));
            let module = Module::new(&eng, &wasm).unwrap_or_else(|error| panic!("compile recursive module: {error:#}"));
            let mut store = Store::new(&eng, ());
            ride_epochs(&mut store);
            let instance =
                Instance::new(&mut store, &module, &[]).unwrap_or_else(|error| panic!("instantiate: {error:#}"));
            let recurse = instance
                .get_typed_func::<i32, i32>(&mut store, "recurse")
                .unwrap_or_else(|error| panic!("recurse export: {error:#}"));
            assert!(
                recurse.call(&mut store, 30_000).is_ok(),
                "30,000 recursive frames (exceeding 512 KiB) must succeed under guest_engine"
            );
        });
        let Ok(handle) = handle else {
            panic!("sized test thread spawns");
        };
        assert!(handle.join().is_ok());
    }
}
