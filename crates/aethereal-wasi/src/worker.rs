//! One run on a worker of the root: a blocking child that checks the run's store against its digests, runs its module
//! on the host's executor on the thread its turn runs on, puts what the run left as blobs, answers, and closes
//! (ADR-0071, ADR-0072).

use crate::{
    Exited, RunBounds, SharedBytes, StagedFile, StoreEntry, StoreFile, Variable, WarmWasi, Wasi, WasiFaultReason,
    WasiHost, WasiOutcome, WasiRan, WasiRun,
};
use aethereal_actor::{Beginning, BlockingTurn, Bytes, Fault, Given, Handle, Level, actor};
use aethereal_data::{Bound, Plain, Str, text};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

/// Asks a worker to run `module` on `input` and `store`, handed `args` and `env`, within `bounds`, on the host's
/// executor.
#[derive(Debug, Bound)]
#[kind(name = "aether.wasi.execute")]
pub struct ExecuteWasi {
    pub module: Bytes,
    pub input: Bytes,
    pub store: Vec<StoreEntry>,
    pub args: Vec<Str>,
    pub env: Vec<Variable>,
    pub bounds: RunBounds,
}

/// What the root keeps while a run is out with its worker: the number it gave the run, which keys the worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.wasi.executing")]
pub struct Executing {
    pub number: u64,
}

/// What a worker is made from: its share of the host's executor.
#[derive(Bound)]
#[kind(name = "aether.wasi.worker_config")]
pub struct WasiWorkerConfig {
    pub host: Given<WasiHost>,
}

/// A worker of the root: one run, as a blocking child keyed by the number the root gave the run, that holds its share
/// of the host's executor and closes once it has answered (ADR-0072). Its turn runs the module on a thread of the
/// host's blocking crew, deep enough for the run's WebAssembly stack, and the root's interrupt, or the worker's end,
/// stops the run where it stands.
#[derive(Bound)]
#[kind(name = "aether.wasi.worker")]
pub struct WasiWorker {
    host: Handle<WasiHost>,
}

#[actor(blocking, parent = Wasi, key = u64)]
impl WasiWorker {
    fn begin(config: WasiWorkerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { host: turn.take(config.host)? })
    }

    /// Runs the module to its end, or until the root asks it to stop, and answers with what it left.
    #[request]
    fn execute(&mut self, run: ExecuteWasi, turn: &mut BlockingTurn<'_, Self>) -> Result<WasiRan, Fault> {
        turn.close();
        let ExecuteWasi { module, input, store, args, env, bounds } = run;
        let store = match checked(&store, turn) {
            Ok(store) => store,
            Err(detail) => return Ok(fault(WasiFaultReason::InvalidStore, detail)),
        };
        // A module a turn already hashed, as a driver that runs one program many times hashes it once, is not hashed
        // again for each run.
        let module_digest = turn.hash(&module);
        let run = WasiRun {
            module_digest,
            module: shared(&module, turn),
            input: shared(&input, turn),
            store,
            args,
            env,
            bounds,
        };
        let outcome = turn.resource(&self.host)?.run(run, turn.cancel_hook());
        let ran = match outcome {
            WasiOutcome::Exited(exited) => put(exited, turn),
            WasiOutcome::Fault { reason, detail } => fault(reason, detail),
        };

        Ok(ran)
    }

    /// Pre-compiles or loads `module` into the host's executor cache on this blocking thread and closes.
    #[tell]
    fn warm(&mut self, WarmWasi { module }: WarmWasi, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        let digest = turn.hash(&module);
        if let Err(detail) = turn.resource(&self.host)?.warm(digest, shared(&module, turn)) {
            turn.log(Level::Warn, format_args!("WASI module warm for {digest} failed: {detail}"));
        }

        Ok(())
    }
}

/// The store `entries` hold, shared from the turn's blobs: each entry's bytes checked against its digest, by the hash
/// the engine kept of its blob when a turn computed one and by hashing them otherwise, and one entry kept of each
/// digest, as two entries of one digest hold the same bytes once both are checked.
fn checked(entries: &[StoreEntry], turn: &mut BlockingTurn<'_, WasiWorker>) -> Result<Vec<StoreFile>, Str> {
    let mut store = BTreeMap::new();
    for entry in entries {
        let hashed = turn.hash(&entry.bytes);
        if hashed != entry.digest {
            return Err(text!("the store entry {} holds bytes whose hash is {hashed}", entry.digest));
        }
        if let Entry::Vacant(vacant) = store.entry(hashed) {
            vacant.insert(shared(&entry.bytes, turn));
        }
    }

    Ok(store.into_iter().map(|(digest, bytes)| StoreFile { digest, bytes }).collect())
}

/// The bytes of `blob`, shared from the engine's buffer of it, which the run holds no longer than the turn waits on
/// it, or copied when the turn holds none to share.
fn shared(blob: &Bytes, turn: &BlockingTurn<'_, WasiWorker>) -> SharedBytes {
    turn.read_shared(blob).map_or_else(|| SharedBytes::from(turn.read(blob)), SharedBytes::from)
}

/// What `exited` left, each file and stream put as a blob the answer holds: a run whose outputs do not fit in the
/// engine's blobs failed.
fn put(exited: Exited, turn: &mut BlockingTurn<'_, WasiWorker>) -> WasiRan {
    put_all(exited, turn).unwrap_or_else(|detail| fault(WasiFaultReason::ExecutionFailed, detail))
}

/// What `exited` left, each file and stream put as a blob.
///
/// # Errors
///
/// Why one did not fit in the engine's blobs.
fn put_all(exited: Exited, turn: &mut BlockingTurn<'_, WasiWorker>) -> Result<WasiRan, Str> {
    let Exited { exit_code, result, staged, stdout, stderr } = exited;
    let result = result.map(|bytes| blob(turn, bytes)).transpose()?;
    let staged = staged
        .into_iter()
        .map(|staged| Ok(StagedFile { name: staged.name, bytes: blob(turn, staged.bytes)? }))
        .collect::<Result<_, Str>>()?;

    Ok(WasiRan::Done { exit_code, result, staged, stdout: blob(turn, stdout)?, stderr: blob(turn, stderr)? })
}

/// `bytes`, put as a blob.
///
/// # Errors
///
/// Why they did not fit in the engine's blobs.
fn blob(turn: &mut BlockingTurn<'_, WasiWorker>, bytes: Vec<u8>) -> Result<Bytes, Str> {
    turn.put(bytes).map_err(|refused| text!("what the run left did not fit in the engine's blobs: {refused:?}"))
}

/// The fault of a run that did not finish for `reason`, saying `detail`.
const fn fault(reason: WasiFaultReason, detail: Str) -> WasiRan {
    WasiRan::Fault { reason, detail }
}
