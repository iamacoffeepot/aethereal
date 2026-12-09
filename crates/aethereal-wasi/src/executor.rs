//! The host's WASI executor: the seam a chassis serves the root's jobs through, where a module is compiled, laid out
//! over its files, and run to its end on a thread of the host's, which the job waits on without holding one of its own
//! (ADR-0034, ADR-0071).

use crate::{RunBounds, SharedBytes, Variable, WasiFaultReason};
use aethereal_data::{Digest, Str};
use std::future::Future;
use std::pin::Pin;

/// One run, as the root's job hands it to the executor: every byte of it already read and checked, and shared, so the
/// executor hands it whole to the thread it runs on with no copy. What it shares of the job's blobs it holds no
/// longer than the run, which the job awaits.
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

/// A run under way, as [`WasiExecutor::run`] answers it: resolves to what the run came to once it ends.
pub type WasiRunning<'a> = Pin<Box<dyn Future<Output = WasiOutcome> + Send + 'a>>;

/// The host's runner of WASI modules, served to the root's jobs (ADR-0034, ADR-0071): a native chassis's runs them with
/// Wasmtime, a browser's with its own WebAssembly.
///
/// It is called from a job that waits (`Runner::Io`), apart from every step, and answers a future the job awaits: the
/// executor compiles and runs the module on threads of its own, and wakes the job once the run ends, so a run never
/// holds a thread the host computes jobs on. A run's fuel bounds how long it takes. It refuses a module that imports anything but a `wasi_snapshot_preview1` function, or exports no `memory`
/// or `_start`, and answers each call of preview 1 from the files, arguments, and environment [`WasiRun`] holds, with
/// no host file, clock, randomness, or network behind them. What the module writes holds at most the run's
/// `most_output_bytes` together, and a write past it is refused.
pub trait WasiExecutor: Send + Sync + 'static {
    /// Runs `run` to its end, and answers with what it came to.
    fn run(&self, run: WasiRun) -> WasiRunning<'_>;
}
