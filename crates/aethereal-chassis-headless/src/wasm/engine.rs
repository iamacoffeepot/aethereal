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

/// An engine that burns fuel, keeps no wasm backtrace, and takes each instance as `allocation` says, each memory of
/// at most `most_memory_bytes`, which [`memory_bound`] made. The executor `executor` names it in its error.
///
/// Each memory reserves only what it may grow to, so a pool sized for many instances fits a host that bounds its
/// address space; bounds are checked by the code rather than elided by a 4 GiB reservation. A fault's detail is the
/// trap's message alone: it crosses mail, which a wasm backtrace outgrows.
///
/// # Errors
///
/// [`Unstarted`] when wasmtime cannot make the engine, as when the host refuses the pool its memory.
pub fn engine(executor: &'static str, most_memory_bytes: usize, allocation: Allocation) -> Result<Engine, Unstarted> {
    let strategy = match allocation {
        Allocation::Pooled { slots } => {
            let mut pool = PoolingAllocationConfig::new();
            pool.total_core_instances(slots.max(1))
                .total_memories(slots.max(1))
                .total_tables(slots.max(1))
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
