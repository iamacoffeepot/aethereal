//! The WASI capability (ADR-0071): one root, [`Wasi`], which runs `wasi_snapshot_preview1` modules over
//! content-addressed inputs and answers with what they leave.
//!
//! A module is a blob, run statelessly on one input and a store of blobs named by their digests, with no host file,
//! clock, randomness, or network: what it reads is laid out in memory, its clock and random bytes are fixed
//! sequences, and what it writes to `/out` and its standard streams comes back as blobs. Each [`RunWasi`] runs on a
//! [`WasiWorker`], a blocking child of the root, on the [`WasiExecutor`] the chassis hands the root as a [`WasiHost`],
//! so this crate names no WebAssembly runtime: a native chassis hands one over Wasmtime, a browser's would hand one
//! over its own.
//!
//! The `host` feature is the root's bootstrap on a host, [`begin_wasi`]; without it the crate is the root and its mail
//! alone, as a guest that asks the root builds it.

extern crate alloc;

#[cfg(feature = "host")]
mod bootstrap;
mod executor;
mod invocation;
mod mail;
mod root;
mod settings;
mod shared;
mod worker;

#[cfg(feature = "host")]
pub use bootstrap::begin_wasi;
pub use executor::{Exited, Staged, StoreFile, WasiExecutor, WasiHost, WasiOutcome, WasiRun};
pub use mail::{RunWasi, StagedFile, StoreEntry, Variable, WarmWasi, WasiFaultReason, WasiLimits, WasiRan};
pub use root::{Wasi, WasiConfig};
pub use settings::{RunBounds, Unfit, WasiBounds, WasiSettings};
pub use shared::SharedBytes;
pub use worker::{ExecuteWasi, Executing, WasiWorker, WasiWorkerConfig};
