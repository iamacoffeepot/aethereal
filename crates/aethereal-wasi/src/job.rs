//! One run as a job on `Runner::Io`: its store checked against its digests, its module run by the host's executor on a
//! thread of the executor's while the job awaits it, and what it left put as blobs (ADR-0018, ADR-0071).

use crate::{
    Exited, RunBounds, StagedFile, StoreEntry, StoreFile, Variable, WasiExecutor, WasiFaultReason, WasiOutcome,
    WasiRan, WasiRun,
};
use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::{Bound, Digest, Plain, Str, text};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

/// Runs `module` on `input` and `store`, handed `args` and `env`, within `bounds`, on the host's [`WasiExecutor`].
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

/// What the root keeps while a run's job is out: the number it gave the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.wasi.executing")]
pub struct Executing {
    pub number: u64,
}

impl Job for ExecuteWasi {
    type Done = WasiRan;
    // The executor runs the module on threads of its own, so the job only waits for it, holding no compute thread.
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<WasiRan, Fault> {
        let outcome = {
            let Some(executor) = job.service::<dyn WasiExecutor>() else {
                return Ok(fault(WasiFaultReason::ExecutionFailed, text!("the host serves no WASI executor")));
            };
            let store = match checked(&self.store, job) {
                Ok(store) => store,
                Err(detail) => return Ok(fault(WasiFaultReason::InvalidStore, detail)),
            };
            let module = job.read(&self.module);
            executor
                .run(WasiRun {
                    module_digest: Digest::of(module),
                    module: Arc::from(module),
                    input: Arc::from(job.read(&self.input)),
                    store,
                    args: self.args,
                    env: self.env,
                    bounds: self.bounds,
                })
                .await
        };

        let ran = match outcome {
            WasiOutcome::Exited(exited) => put(exited, job),
            WasiOutcome::Fault { reason, detail } => fault(reason, detail),
        };

        Ok(ran)
    }
}

/// The store `entries` hold, read from the job's blobs: each entry's bytes hashed and checked against its digest, and
/// one entry kept of each digest, as two entries of one digest hold the same bytes once both are checked.
fn checked(entries: &[StoreEntry], job: &Running) -> Result<Vec<StoreFile>, Str> {
    let mut store = BTreeMap::new();
    for entry in entries {
        let bytes = job.read(&entry.bytes);
        let hashed = Digest::of(bytes);
        if hashed != entry.digest {
            return Err(text!("the store entry {} holds bytes whose hash is {hashed}", entry.digest));
        }
        if let Entry::Vacant(vacant) = store.entry(hashed) {
            vacant.insert(Arc::from(bytes));
        }
    }

    Ok(store.into_iter().map(|(digest, bytes)| StoreFile { digest, bytes }).collect())
}

/// What `exited` left, each file and stream put as a blob the answer holds.
fn put(exited: Exited, job: &mut Running) -> WasiRan {
    let Exited { exit_code, result, staged, stdout, stderr } = exited;
    let result = result.map(|bytes| job.put(bytes));
    let staged =
        staged.into_iter().map(|staged| StagedFile { name: staged.name, bytes: job.put(staged.bytes) }).collect();

    WasiRan::Done { exit_code, result, staged, stdout: job.put(stdout), stderr: job.put(stderr) }
}

/// The fault of a run that did not finish for `reason`, saying `detail`.
fn fault(reason: WasiFaultReason, detail: Str) -> WasiRan {
    WasiRan::Fault { reason, detail }
}
