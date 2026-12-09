//! What the native host's executors of standalone modules share: an engine of their own that burns fuel, the modules
//! they compiled kept by their bundle's digest, the check that a module imports nothing and exports the boundary it is
//! driven through, and the store each instance runs in, its memory bounded and its failures told apart (ADR-0064,
//! ADR-0065).
//!
//! A program's run, a view's instance, and a reaction each cross the same boundary: the host makes the module's inbox
//! as long as what it hands in through `aethereal_alloc`, writes it there, calls an export on its length, and reads
//! back the plain bytes the export answers lie at, packed into a `u64`. What differs is which exports, and what the
//! bytes are.

mod boundary;
mod cache;
mod engine;
#[cfg(test)]
pub mod handmade;
mod module;

pub use boundary::{Boundary, Halt, HaltReason, Limiter, halt};
pub use cache::Modules;
pub use engine::{Allocation, Unstarted, engine, memory_bound, wasm_stack_bound, worker_stack};
pub use module::{Export, check, check_optional_packed, check_optional_unit, refused};
