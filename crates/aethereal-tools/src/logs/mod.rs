//! The engine's own tools: `actor_logs`, which reads what an actor logged (ADR-0044), and `read_recent`, which reads
//! what every actor logged, naming none (ADR-0053). What they take and answer is plain data; the worker that serves
//! them is the `host` feature's.

mod kinds;
#[cfg(feature = "host")]
mod worker;

pub use kinds::{ActorLog, LogEntry, LogLevel, LoggedEntry, ReadLog, ReadRecent, RecentEntry, RecentLog};
#[cfg(feature = "host")]
pub use worker::{LogsTool, LogsToolConfig, spoken_name};
