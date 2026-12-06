//! The clock's tools, `set_pace` and `advance` (ADR-0046): the pacer asked for an agent, so it spaces what it does by
//! exact cycles. What they take and answer is the pacer's own mail; their worker is the `tools` feature's.

mod spec;
#[cfg(feature = "tools")]
mod worker;

#[cfg(feature = "tools")]
pub use worker::{Calling, PaceTool, PaceToolConfig};
