//! Dynamic shared user-space WASM daemon supervision, protocols, and management tools (ADR-0075, ADR-0076).
//!
//! [`Daemons`] is a singleton kernel root (`parent = Top`, `key = ()`) that supervises published replaceable guest
//! actors declaring `#[actor(parent = Daemons, replaceable)]` (or `key = K, replaceable`) and speaking [`Supervised`].
//! Without the default `host` feature, this crate builds `no_std` over `alloc` so WASM guests can depend on it to
//! declare daemons, handle [`Stop`], and address ambient [`DaemonsQuery`] at `path::<Daemons>(())` without linking any
//! host supervisor runtime.
//!
//! Control operations ([`DaemonsControl`]) are capability-gated behind a private child actor whose
//! `ProtocolRef<DaemonsControl>` is returned by `Daemons`'s `Bootstrap` implementation.

#![no_std]

extern crate alloc;
#[cfg(feature = "host")]
extern crate std;

#[cfg(feature = "host")]
mod bootstrap;
mod protocol;
mod root;
mod spec;
mod state;
#[cfg(feature = "host")]
mod supervisor;
#[cfg(feature = "host")]
mod tools;

pub use protocol::{
    BatchRefused, BatchResult, ConfigureDaemon, DaemonConfigured, DaemonEvent, DaemonList, DaemonRestarted,
    DaemonStarted, DaemonStopped, DaemonsControl, DaemonsQuery, ListDaemons, RestartDaemon, RestartDaemonInput,
    RestartRefused, RestartResult, StartBatch, StartDaemon, StartDaemonInput, StartRefused, StartResult, Stop,
    StopDaemon, StopDaemonInput, StopRefused, StopResult, SubscribeDaemons, Supervised, UnsubscribeDaemons,
    acknowledge_stop,
};
pub use root::Daemons;
pub use spec::{
    CodeStatus, DEFAULT_STOP_GRACE_NANOS, DaemonEntry, DaemonId, DaemonPreset, DaemonSpec, DaemonState,
    DaemonsSettings, DependencyRestart, HolderSummary, RestartPolicy, StopMode,
};
#[cfg(feature = "host")]
pub use tools::{DaemonsTools, DaemonsToolsConfig};
