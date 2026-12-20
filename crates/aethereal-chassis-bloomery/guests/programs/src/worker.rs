//! Background worker orchestration tools offered to Main (`spawn_worker`, `list_workers`).

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Spawns a non-blocking background worker in its own isolated ACP session and feature branch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.spawn_worker")]
pub struct SpawnWorker {
    /// Short 4-10 word title shown on the Workers card (e.g. `Polish Review screen markdown`).
    #[flag(position)]
    pub intent: Str,
    /// Self-contained task instructions for the background worker, including target files and acceptance criteria.
    #[flag(position)]
    pub prompt: Str,
    /// Optional stage tag (`desk`, `pong`, `sandbox`, `scratchpad`, or `workspace`). Defaults to `workspace`.
    #[flag(short = 's')]
    pub stage: Option<Str>,
    /// Optional worker kind: `code` (edit + build + `submit_patch`), `optimize` (sandbox audit + fix + `submit_patch`),
    /// or `audit` (read-only inspection/report). Defaults to `code`.
    #[flag(short = 'k')]
    pub kind: Option<Str>,
}

/// Immediate handle returned by `spawn_worker` once the worker is queued for background execution.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.worker_spawned")]
pub struct WorkerSpawned {
    pub worker_id: u64,
    pub session: Str,
    pub branch: Str,
    pub stage: Str,
    pub kind: Str,
    pub intent: Str,
}

impl ToolSpec for SpawnWorker {
    const NAME: &'static str = "spawn_worker";
    const DOC: &'static str = "Dispatches an isolated non-blocking background worker in its own ACP session and                                feature branch (`branch/desk-worker-<id>`) and returns immediately so Main stays                                responsive. Use kind `code` for edits/features, `optimize` for offscreen UiSandbox                                audits + fixes, or `audit` for read-only inspection reports.";
    type Input = Self;
    type Output = WorkerSpawned;
}

/// Lists active and recently completed background workers with their current phase, recent tool steps, and summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.list_workers")]
pub struct ListWorkers {}

/// Snapshot of one tracked worker returned by `list_workers`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.worker_snapshot")]
pub struct WorkerSnapshot {
    pub id: u64,
    pub session: Str,
    pub branch: Str,
    pub stage: Str,
    pub kind: Str,
    pub intent: Str,
    pub phase: Str,
    pub detail: Str,
    pub stream_preview: Str,
    pub recent_steps: Vec<Str>,
    pub elapsed_seconds: u32,
}

/// Response payload of `list_workers`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.worker_snapshot_list")]
pub struct WorkerSnapshotList {
    pub workers: Vec<WorkerSnapshot>,
}

impl ToolSpec for ListWorkers {
    const NAME: &'static str = "list_workers";
    const DOC: &'static str = "Lists all active and recently completed background workers with their phase, branch,                                recent tool steps, and summary preview.";
    type Input = Self;
    type Output = WorkerSnapshotList;
}

/// Program wrapper forwarding `spawn_worker` to host `QueueBridge`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpawnWorkerProgram;

impl Program for SpawnWorkerProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.worker.spawn");
    const DOC: &'static str = SpawnWorker::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SpawnWorker;
    type Result = WorkerSpawned;

    async fn run(&self, input: &SpawnWorker, env: &mut Env<Self::Mode>) -> Result<WorkerSpawned, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `list_workers` to host `QueueBridge`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListWorkersProgram;

impl Program for ListWorkersProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.worker.list");
    const DOC: &'static str = ListWorkers::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListWorkers;
    type Result = WorkerSnapshotList;

    async fn run(&self, input: &ListWorkers, env: &mut Env<Self::Mode>) -> Result<WorkerSnapshotList, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
