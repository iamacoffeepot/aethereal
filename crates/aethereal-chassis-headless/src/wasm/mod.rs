//! What the native host's executors of WebAssembly share: the engine profile each makes for itself, the disk cache of
//! the modules every one of them compiled, and the epoch a store of any of them is cancelled through; and, for the
//! executors of standalone modules, the modules they compiled kept by their bundle's digest, the check that a module
//! imports nothing and exports the boundary it is driven through, and the store each instance runs in, its memory
//! bounded and its failures told apart (ADR-0015, ADR-0064, ADR-0065, ADR-0071).
//!
//! A program's run, a view's instance, and a reaction each cross the same boundary: the host makes the module's inbox
//! as long as what it hands in through `aethereal_alloc`, writes it there, calls an export on its length, and reads
//! back the plain bytes the export answers lie at, packed into a `u64`. What differs is which exports, and what the
//! bytes are.

mod boundary;
mod cache;
mod disk_cache;
mod engine;
mod epoch;
#[cfg(any(test, feature = "harness"))]
pub mod handmade;
mod module;

pub use boundary::{Boundary, Halt, HaltReason, Limiter, halt};
pub use cache::Modules;
#[cfg(any(test, feature = "harness"))]
pub use disk_cache::Scratch;
pub use disk_cache::{DiskCache, MOST_CACHED_MODULES, Origin, compile, default_wasm_cache_dir};
pub use engine::{
    Allocation, Epochs, GUEST_MAX_WASM_STACK_BYTES, Unstarted, engine, guest_engine, memory_bound, throughput_engine,
    wasm_stack_bound, worker_stack,
};
pub use epoch::{Cancelled, EpochCanceller, arm_epoch, ride_epochs};
pub use module::{Export, check, check_optional_packed, check_optional_unit, refused};
