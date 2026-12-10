//! One run of a WASI module: its world laid out in memory over the blobs it was handed, its instance in a store of its
//! own within its fuel, when it is metered, and its memory, and what it left read back once it ends (ADR-0071).

use super::Shared;
use super::module::START;
use crate::wasm::{EpochCanceller, HaltReason, Limiter, arm_epoch, halt};
use aethereal_data::{Str, text};
use aethereal_wasi::{Exited, SharedBytes, Staged, StoreFile, Variable, WasiFaultReason, WasiOutcome, WasiRun};
use sabi_wasi::{Content, Errno, Exit, Files, MACRO_HOST_PATH, Node, Reading, Wasi, WasmtimeMacroHost};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::Arc;
use wasmtime::{InstancePre, Store};

/// What a run's store holds: the module's world, which every call of preview 1 answers from, its standard output and
/// standard error kept in it, and the bound its memory grows to.
pub struct World {
    wasi: Wasi<io::Empty, Captured, Captured>,
    limiter: Limiter,
}

/// Where `sabi_wasi::link`'s calls find the module's world in the store.
impl AsMut<Wasi<io::Empty, Captured, Captured>> for World {
    fn as_mut(&mut self) -> &mut Wasi<io::Empty, Captured, Captured> {
        &mut self.wasi
    }
}

/// Runs `run` on an instance of `module`, made by `shared`'s engine, to its end, or until `canceller` cancels it, its
/// memory at most the executor's bound whatever its bounds allow, as the engine reserves none larger, and the
/// proc-macro programs it hands its macro host held to the same bounds.
pub fn run(
    shared: &Arc<Shared>,
    module: &InstancePre<World>,
    run: &WasiRun,
    canceller: &EpochCanceller,
) -> WasiOutcome {
    let memory_limit_bytes = shared.memory_limit_bytes(run.bounds.memory_limit_bytes);
    let macro_host = match shared.macro_host(run, memory_limit_bytes) {
        Ok(macro_host) => macro_host,
        Err(detail) => return fault(WasiFaultReason::ExecutionFailed, detail),
    };
    let most_stream_bytes = usize::try_from(run.bounds.most_stream_bytes).unwrap_or(usize::MAX);
    let mut wasi = Wasi::with_streams(
        laid_out(run, macro_host),
        io::empty(),
        Captured::new(most_stream_bytes),
        Captured::new(most_stream_bytes),
    );
    wasi.set_args(&run.args);
    wasi.set_env(run.env.iter().map(|Variable { name, value }| (name, value)));
    wasi.preopen("/", Files::ROOT);
    let mut store = Store::new(shared.engine(), World { wasi, limiter: Limiter::new(memory_limit_bytes) });
    if arm_epoch(&mut store, canceller).is_err() {
        return cancelled();
    }
    store.limiter(|world| &mut world.limiter);
    // An unmetered run's engine compiled no fuel checks, and its store takes none.
    if let Some(fuel) = run.bounds.fuel
        && let Err(error) = store.set_fuel(fuel)
    {
        return fault(WasiFaultReason::ExecutionFailed, text!("the run's fuel was not set: {error}"));
    }

    let ended = module
        .instantiate(&mut store)
        .map_err(|error| failed(&store, &error, "the module did not instantiate"))
        .and_then(|instance| {
            let start = instance
                .get_typed_func::<(), ()>(&mut store, START)
                .map_err(|error| failed(&store, &error, "the module's `_start` does not type"))?;
            match start.call(&mut store, ()) {
                Ok(()) => Ok(0),
                Err(error) => match error.downcast_ref::<Exit>() {
                    Some(&Exit(status)) => Ok(status),
                    None => Err(failed(&store, &error, "the module trapped")),
                },
            }
        });
    let exit_code = match ended {
        Ok(exit_code) => exit_code,
        Err((reason, detail)) => return fault(reason, detail),
    };

    let World { wasi, .. } = store.into_data();
    let (mut files, stdout, stderr) = wasi.into_parts();
    WasiOutcome::Exited(Exited {
        exit_code,
        result: written(&mut files, "out/result"),
        staged: staged(&mut files),
        stdout: stdout.into_bytes(),
        stderr: stderr.into_bytes(),
    })
}

/// The tree a run sees under `/`, read-only but for `/out`: its input at `/in/input`, each file of its store at
/// `/store/<ab>/<digest>`, `<ab>` the digest's first two hex digits, `/out` holding `/out/staged`, both empty, and
/// `macro_host` at `/macro-host`. The files the module writes hold at most `most_output_bytes` together: a write past
/// it is refused whole, with `NOSPC`, and only `/out` can be written.
fn laid_out(run: &WasiRun, macro_host: WasmtimeMacroHost) -> Files {
    let mut files = Files::with_write_limit(run.bounds.most_output_bytes);
    let input = files.place_directory(Files::ROOT, "in", false);
    files.place_artifact(input, "input", Box::new(Artifact(run.input.clone())));
    let store = files.place_directory(Files::ROOT, "store", false);
    let mut shards = BTreeMap::new();
    for StoreFile { digest, bytes } in &run.store {
        let name = text!("{digest}");
        let shard = name.slice(0..2);
        let directory = *shards.entry(shard.clone()).or_insert_with(|| files.place_directory(store, &shard, false));
        files.place_artifact(directory, &name, Box::new(Artifact(bytes.clone())));
    }
    let out = files.place_directory(Files::ROOT, "out", true);
    files.place_directory(out, "staged", true);
    files.place_device(Files::ROOT, MACRO_HOST_PATH, Box::new(macro_host));

    files
}

/// A read-only file of a run, laid out over the bytes the run shares, never a copy of them: a blob's own buffer, as
/// the turn that asked shares it, for as long as the run's world lasts, which the turn waits on (ADR-0072).
#[derive(Debug, Clone)]
struct Artifact(SharedBytes);

impl Content for Artifact {
    fn size_bytes(&self) -> u64 {
        u64::try_from(self.0.len()).unwrap_or(u64::MAX)
    }

    fn open(&self) -> Result<Box<dyn Reading>, Errno> {
        Ok(Box::new(self.clone()))
    }
}

impl Reading for Artifact {
    fn read_at(&mut self, offset: u64, into: &mut [u8]) -> Result<usize, Errno> {
        let from = usize::try_from(offset).map_or(self.0.len(), |offset| offset.min(self.0.len()));
        let read = into.len().min(self.0.len() - from);
        into[..read].copy_from_slice(&self.0[from..from + read]);

        Ok(read)
    }
}

/// The bytes of the file the run wrote at `path` under `/`, when it left one there.
fn written(files: &mut Files, path: &str) -> Option<Vec<u8>> {
    let node = files.find(Files::ROOT, path).ok()?;

    files.take_written(node)
}

/// Each file the run wrote in `/out/staged`, ordered by name: directories, and anything it did not write, are not
/// files it staged.
fn staged(files: &mut Files) -> Vec<Staged> {
    let Ok(directory) = files.find(Files::ROOT, "out/staged") else {
        return Vec::new();
    };
    let entries = match files.node(directory) {
        Node::Directory(directory) => directory.entries.clone(),
        Node::File(_) | Node::Device(_) => BTreeMap::new(),
    };

    entries
        .into_iter()
        .filter_map(|(name, node)| Some(Staged { name: Str::from_owned(name), bytes: files.take_written(node)? }))
        .collect()
}

/// Why a run whose store is `store` failed with `error` as it `what`, as the store's limiter tells it apart.
fn failed(store: &Store<World>, error: &wasmtime::Error, what: &str) -> (WasiFaultReason, Str) {
    let halted = halt(&store.data().limiter, error, HaltReason::Failed, what);
    let reason = match halted.reason {
        HaltReason::BundleInvalid => WasiFaultReason::InvalidModule,
        HaltReason::OutOfFuel => WasiFaultReason::FuelExhausted,
        HaltReason::OutOfMemory => WasiFaultReason::MemoryLimitExceeded,
        HaltReason::Trapped => WasiFaultReason::Trapped,
        HaltReason::Cancelled | HaltReason::Failed => WasiFaultReason::ExecutionFailed,
    };

    (reason, halted.detail)
}

/// The outcome of a run cancelled before it ended: no one waits on it, but its turn answers what it came to.
pub fn cancelled() -> WasiOutcome {
    fault(WasiFaultReason::ExecutionFailed, text!("the run was cancelled"))
}

/// The outcome of a run that did not finish for `reason`, saying `detail`.
fn fault(reason: WasiFaultReason, detail: Str) -> WasiOutcome {
    WasiOutcome::Fault { reason, detail }
}

/// A standard stream of a run, kept in memory up to its bound, past which what is written is let go.
pub struct Captured {
    bytes: Vec<u8>,
    most_bytes: usize,
}

impl Captured {
    const fn new(most_bytes: usize) -> Self {
        Self { bytes: Vec::new(), most_bytes }
    }

    /// What was written to it, within its bound.
    fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl Write for Captured {
    /// Keeps what fits within the bound and lets the rest go, answering that all of it was written, so a module that
    /// writes much keeps running rather than failing on a write the host chose to drop.
    fn write(&mut self, written: &[u8]) -> io::Result<usize> {
        let room = self.most_bytes.saturating_sub(self.bytes.len());
        self.bytes.extend_from_slice(&written[..written.len().min(room)]);

        Ok(written.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
