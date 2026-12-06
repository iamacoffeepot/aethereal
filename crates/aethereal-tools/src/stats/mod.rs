//! The engine's own tool `engine_stats`, which reads the engine's memory against its limits, and the largest guests
//! and longest backlogs by path (ADR-0053). What it takes and answers is plain data; the worker that serves it is the
//! `host` feature's.

mod kinds;
#[cfg(feature = "host")]
mod worker;

pub use kinds::{BacklogFigure, EngineFigures, GuestFigure, Meter, ProcessMemory, ReadEngineStats};
#[cfg(feature = "host")]
pub use worker::{EngineStatsTool, EngineStatsToolConfig};
