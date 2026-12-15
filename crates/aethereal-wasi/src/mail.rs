//! What the WASI root is asked, and what it answers (ADR-0071).

use aethereal_actor::Bytes;
use aethereal_data::{Bound, Digest, Plain, Str};

/// One file of a run's store: the bytes a module reads at `/store/<ab>/<digest>`, where `<ab>` is the first two of the
/// digest's 64 lowercase hex digits. The digest is the BLAKE3 hash of the bytes, checked before the run starts.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.wasi.store_entry")]
pub struct StoreEntry {
    /// The hash of `bytes`, which names the file.
    pub digest: Digest,
    /// What the file holds.
    pub bytes: Bytes,
}

/// What one run may use, at most what the root's settings allow: a request past any of them is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.wasi.limits")]
pub struct WasiLimits {
    /// The fuel the run burns before it faults, or none for what the root gives a run that names none.
    pub fuel: Option<u64>,
    /// The most bytes the module's linear memory grows to.
    pub memory_limit_bytes: u64,
    /// The deepest WebAssembly stack the module needs, in bytes. The host's stack is one for every run, so a smaller
    /// request runs on it, and a larger one is refused.
    pub max_wasm_stack_bytes: u64,
    /// The most bytes the files the module writes under `/out` hold together, or none for the root's own.
    pub most_output_bytes: Option<u64>,
}

/// One variable of a run's environment, which the module reads as `name=value`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.wasi.variable")]
pub struct Variable {
    /// Its name: not empty, and holding neither `=` nor a NUL.
    pub name: Str,
    /// Its value: holding no NUL.
    pub value: Str,
}

/// Runs the `wasi_snapshot_preview1` module `module` once on `input` and `store`, within `limits`, or within the
/// root's own when none are named, and answers with a [`WasiRan`].
///
/// The module sees one read-only directory, `/`, preopened: its input at `/in/input`, each store entry at
/// `/store/<ab>/<digest>`, and a writable `/out`, holding a writable `/out/staged`. It has exactly the arguments and
/// environment the request names, a clock that moves a fixed step each time it is read, random bytes from a fixed
/// seed, and no network or host files, so two runs of one request come to the same answer.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.wasi.run")]
pub struct RunWasi {
    /// The module's `.wasm` bytes.
    pub module: Bytes,
    /// What it reads at `/in/input`.
    pub input: Bytes,
    /// What it reads under `/store`. An entry named twice is one file; one whose digest is not its bytes' hash is
    /// refused.
    pub store: Vec<StoreEntry>,
    /// Its command-line arguments, `argv[0]` among them: none at all when empty. None holds a NUL.
    pub args: Vec<Str>,
    /// Its environment, in the order given: none at all when empty. No name is given twice.
    pub env: Vec<Variable>,
    /// What it may use, or none for the root's own limits.
    pub limits: Option<WasiLimits>,
}

/// Asks the WASI root to pre-compile or load `module` into its executor's cache in the background without running it.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.wasi.warm")]
pub struct WarmWasi {
    /// The module's `.wasm` bytes.
    pub module: Bytes,
}

/// A file a run left in `/out/staged`, under its name there.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.wasi.staged_file")]
pub struct StagedFile {
    /// Its name in `/out/staged`.
    pub name: Str,
    /// What it holds.
    pub bytes: Bytes,
}

/// Why a run did not finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.wasi.fault_reason")]
pub enum WasiFaultReason {
    /// The module does not compile, imports anything but a `wasi_snapshot_preview1` function, or exports no `memory`
    /// or no `_start`.
    InvalidModule,
    /// A store entry's digest is not its bytes' hash.
    InvalidStore,
    /// The limits asked for are past the root's.
    LimitsRefused,
    /// An argument or variable is one no module can be handed: it holds a NUL, a name is empty, holds `=`, or is
    /// given twice.
    InvalidInvocation,
    /// As many runs as the root runs at once are running, and as many as it holds waiting are waiting.
    Busy,
    /// The module burned its fuel.
    FuelExhausted,
    /// The module's memory would have grown past its limit.
    MemoryLimitExceeded,
    /// The module trapped.
    Trapped,
    /// Anything else: the host handed no executor, or the run's worker or its outputs failed.
    ExecutionFailed,
}

/// What a [`RunWasi`] came to.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.wasi.ran")]
pub enum WasiRan {
    /// The module returned from `_start`, with exit code 0, or called `proc_exit`, with the code it passed.
    Done {
        /// The code it exited with.
        exit_code: u32,
        /// What it left at `/out/result`, when it left a file there.
        result: Option<Bytes>,
        /// Each file it left in `/out/staged`, ordered by name.
        staged: Vec<StagedFile>,
        /// What it wrote to its standard output, cut to the root's bound on each stream.
        stdout: Bytes,
        /// What it wrote to its standard error, cut to the root's bound on each stream.
        stderr: Bytes,
    },
    /// The run did not finish.
    Fault {
        /// Why.
        reason: WasiFaultReason,
        /// What failed.
        detail: Str,
    },
}
