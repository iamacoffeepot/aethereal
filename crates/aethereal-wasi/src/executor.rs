//! The host's WASI executor: the seam a chassis hands the root through, as a resource, where a module is compiled, laid
//! out over its files, and run to its end on the thread of the blocking turn that asked for it (ADR-0010, ADR-0071,
//! ADR-0072).

use crate::{RunBounds, SharedBytes, Variable, WasiFaultReason};
use aethereal_actor::{Cancels, Resource};
use aethereal_data::{Digest, Str};
use alloc::sync::Arc;
use core::fmt;

/// One run, as a worker of the root hands it to the executor: every byte of it already read and checked, and shared,
/// so the executor runs it with no copy. What it shares of the turn's blobs it holds no longer than the run, which the
/// turn waits on.
#[derive(Debug, Clone)]
pub struct WasiRun {
    /// The hash of `module`, which the executor keeps what it compiled of it by.
    pub module_digest: Digest,
    /// The module's `.wasm` bytes.
    pub module: SharedBytes,
    /// What the module reads at `/in/input`.
    pub input: SharedBytes,
    /// What it reads under `/store`: one file for each digest, in the digests' order.
    pub store: Vec<StoreFile>,
    /// Its command-line arguments, all of them: none when empty.
    pub args: Vec<Str>,
    /// Its environment, in the order given: none when empty.
    pub env: Vec<Variable>,
    /// What it may use.
    pub bounds: RunBounds,
}

/// A file of a run's store, read and checked: its bytes are shared with the executor, which keeps none past the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreFile {
    /// The hash of `bytes`, which names the file.
    pub digest: Digest,
    /// What it holds.
    pub bytes: SharedBytes,
}

/// A file a run left in `/out/staged`, before it is put as a blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// Its name in `/out/staged`.
    pub name: Str,
    /// What it holds.
    pub bytes: Vec<u8>,
}

/// What a run left, before its files and streams are put as blobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exited {
    /// The code it exited with: 0 for a return from `_start`, or what it passed `proc_exit`.
    pub exit_code: u32,
    /// What it left at `/out/result`, when it left a file there.
    pub result: Option<Vec<u8>>,
    /// Each file it left in `/out/staged`, ordered by name.
    pub staged: Vec<Staged>,
    /// What it wrote to its standard output, cut to its bound.
    pub stdout: Vec<u8>,
    /// What it wrote to its standard error, cut to its bound.
    pub stderr: Vec<u8>,
}

/// What a run came to, as the executor answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasiOutcome {
    /// It ran to its end.
    Exited(Exited),
    /// It did not.
    Fault {
        /// Why.
        reason: WasiFaultReason,
        /// What failed.
        detail: Str,
    },
}

/// The host's runner of WASI modules, handed to the root as a [`WasiHost`] (ADR-0010, ADR-0071): a native chassis's
/// runs them with Wasmtime, a browser's with its own WebAssembly.
///
/// It is called from a blocking turn of one of the root's workers, apart from every step, on a thread of the host's
/// blocking crew, and runs the module there to its end: compiled, or loaded, first when it is not yet (ADR-0072). A
/// run's fuel bounds how long it takes, and `cancel`, the turn's own stop, ends it sooner: the executor registers with
/// it what stops its runtime where the module stands, so a parent's interrupt or the actor's end stops the run at its
/// next loop head or call, and a run whose turn was asked to stop before it began is never begun. It refuses a module
/// that imports anything but a `wasi_snapshot_preview1` function, or exports no `memory` or `_start`, and answers each
/// call of preview 1 from the files, arguments, and environment [`WasiRun`] holds, with no host file, clock,
/// randomness, or network behind them. What the module writes holds at most the run's `most_output_bytes` together, and
/// a write past it is refused.
pub trait WasiExecutor: Send + Sync + 'static {
    /// Runs `run` to its end on this thread, or until `cancel` asks it to stop, and answers with what it came to.
    fn run(&self, run: WasiRun, cancel: Option<&dyn Cancels>) -> WasiOutcome;

    /// Compiles or loads `module` (whose hash is `module_digest`) into the executor's cache without running it.
    fn warm(&self, _module_digest: Digest, _module: SharedBytes) -> Result<(), Str> {
        Ok(())
    }
}

/// The host's [`WasiExecutor`], as a resource the chassis hands the root in its config, and the root shares with each
/// worker it stands up to run a module (ADR-0010, ADR-0071, ADR-0072). Every share runs on the one executor, and the
/// modules it keeps compiled.
pub struct WasiHost {
    executor: Arc<dyn WasiExecutor>,
}

impl Resource for WasiHost {}

impl WasiHost {
    /// The host whose runs `executor` runs.
    #[must_use]
    pub fn new(executor: Arc<dyn WasiExecutor>) -> Self {
        Self { executor }
    }

    /// Another handle on the same executor: what the root gives a worker, keeping its own.
    #[must_use]
    pub fn share(&self) -> Self {
        Self { executor: Arc::clone(&self.executor) }
    }

    /// Runs `run` on the executor, as [`WasiExecutor::run`] does.
    #[must_use]
    pub fn run(&self, run: WasiRun, cancel: Option<&dyn Cancels>) -> WasiOutcome {
        self.executor.run(run, cancel)
    }

    /// Compiles or loads `module` into the executor's cache without running it, as [`WasiExecutor::warm`] does.
    pub fn warm(&self, module_digest: Digest, module: SharedBytes) -> Result<(), Str> {
        self.executor.warm(module_digest, module)
    }
}

/// A host shows what it is: its executor is not data.
impl fmt::Debug for WasiHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WasiHost")
    }
}
