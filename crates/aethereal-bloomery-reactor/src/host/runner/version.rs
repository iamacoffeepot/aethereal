//! A version's way through its runner: one-time compiling on a blocking [`ViewBundleCompiler`], snapshot lookup on
//! `Runner::Io`, paged reads of the log and cited artifacts on sync [`ViewRunner`], and all WebAssembly execution
//! (opening, restoring, folding, resuming, batched querying, and snapshotting) on a private blocking [`ViewWorker`]
//! (ADR-0065, §6, ADR-0072).

use super::{
    CompilingView, FetchingView, FetchingViewSchema, FoldEntries, FoldingView, LoadingViewSnapshot, NextTurn, OpenView,
    OpeningView, Order, PagingView, QueryBatch, QueryingView, Read, ResumeArtifacts, ResumeSchema, Role,
    SavingSnapshot, SavingViewSnapshot, Slot, SnapshotStoreState, SnapshotSupport, SnapshottingView, Stage,
    TakeSnapshot, Told, Version, ViewRunner, ViewWorker, ViewWorkerConfig, WorkerFold, WorkerOpened, WorkerQueried,
    WorkerQueryOutcome, WorkerSnapshot,
};
use crate::host::compiler::{CompileViewBundle, ViewBundleCompiled, ViewBundleCompiler, ViewBundleCompilerConfig};
use crate::host::executor::ViewBundleCode;
use crate::host::mail::{Deploy, ViewQueried};
use crate::host::settings::ViewSnapshots;
use crate::host::snapshot::{
    LoadViewSnapshot, SaveViewSnapshot, ViewSnapshotLoaded, ViewSnapshotSaved, entry_fingerprint,
};
use crate::host::unpack;
use crate::{ViewFaultReason, matches_subscriptions};
use aethereal_actor::{ActorRef, Answered, Bytes, Fault, Handle, Level, Spawn, Turn, path};
use aethereal_bloomery_journal::{
    ArtifactRead, EntriesRead, Entry, ErasedRef, Journal, ReadArtifact, ReadEntries, ReadSchema, SchemaRead, Seq,
};
use aethereal_data::{Digest, KindId, Str, text, to_bytes};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

/// Maximum concurrent `Journal::ReadArtifact` asks a single view keeps in flight during one fold read round.
const MOST_INFLIGHT_READS: u32 = 64;

/// Maximum number of queued queries dispatched to a [`ViewWorker`] in one [`QueryBatch`] turn.
const MOST_QUERY_BATCH: usize = 64;

impl ViewRunner {
    /// The root deployed `deploy`: nothing when it is the version warming; the version warming let go when it is the
    /// one serving, which was rolled back to; and otherwise opened to warm, in place of any warming. The target moves
    /// on to the deployment's pin, which a version warming with none serving folds up to before it serves.
    pub(super) fn deployed(&mut self, deploy: Deploy, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.target = self.target.max(deploy.target);

        if let Slot::Held(warming) = &self.warming
            && warming.view == deploy.view
        {
            return Ok(());
        }

        let _ = self.release(Role::Warming, turn)?;
        self.swap = Order::Unordered;

        if let Slot::Held(live) = &self.live
            && live.view == deploy.view
            && !matches!(live.stage, Stage::Faulted)
        {
            return Ok(());
        }

        let generation = self.next;
        self.next += 1;
        let digest = deploy.view.bundle.digest();
        self.warming = Slot::Held(Box::new(Version {
            view: deploy.view,
            subscribes: deploy.subscribes,
            generation,
            at: Seq::ZERO,
            initial_target: self.target,
            stage: Stage::Faulted,
            warmed: Told::No,
            snapshot_at: Seq::ZERO,
            snapshot_support: SnapshotSupport::Unknown,
            saving_snapshot: SavingSnapshot::Idle,
        }));

        self.compile(generation, digest, deploy.wasm, turn)
    }

    /// Compiles the bundle `wasm`, whose digest is `digest`, of the version `generation` warming, on a compiler of its
    /// own apart from the steps, which answers once it has: the version fails at once on a host that compiles no view
    /// bundle, or when the compiler is refused its seat (ADR-0072).
    fn compile(
        &mut self,
        generation: u64,
        digest: Digest,
        wasm: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(compiler) = &self.compiler else {
            let detail = text!("the host serves no view executor");
            return self.fault(Role::Warming, ViewFaultReason::Failed, Seq::ZERO, detail, turn);
        };
        let share = turn.resource(compiler)?.share();
        let kept = turn.keep(share)?;
        let given = turn.give(kept)?;
        let key = self.compilers;
        self.compilers += 1;
        let child = match turn.spawn::<ViewBundleCompiler>(&key, ViewBundleCompilerConfig { compiler: given }) {
            Ok(child) => child,
            Err(refused) => {
                let detail = text!("the view bundle's compiler was refused: {refused:?}");
                return self.fault(Role::Warming, ViewFaultReason::Failed, Seq::ZERO, detail, turn);
            }
        };
        let compile = CompileViewBundle {
            bundle_digest: digest,
            bundle_wasm: wasm,
            most_fault_detail_bytes: self.view.most_fault_detail_bytes,
        };
        turn.to(child).ask(&compile, &CompilingView { generation })?;
        if let Some(version) = self.slot(Role::Warming) {
            version.stage = Stage::Compiling { compiler: child };
        }

        Ok(())
    }

    /// Runs the work the version `role` names is free for, once its [`ViewWorker`] is idle.
    ///
    /// For the serving version, when both queued queries and unfaulted catch-up entries wait, strictly alternates one
    /// bounded [`QueryBatch`] and one catch-up page so continuous queries never starve catch-up and large catch-ups
    /// never starve queries.
    pub(super) fn work(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let target = self.reach();
        let Some((is_idle, at)) =
            self.slot(role).map(|version| (matches!(version.stage, Stage::Idle { .. }), version.at))
        else {
            return Ok(());
        };
        if !is_idle {
            return Ok(());
        }

        let needs_fold = at < target;
        if role == Role::Live {
            let has_queries = !self.queries.is_empty();
            match (has_queries, needs_fold, self.next_turn) {
                (true, false, _) | (true, true, NextTurn::Query) => {
                    self.next_turn = NextTurn::Fold;
                    return self.dispatch_queries(turn);
                }
                (true, true, NextTurn::Fold) | (false, true, _) => {
                    self.next_turn = NextTurn::Query;
                    return self.page(role, turn);
                }
                (false, false, _) => return Ok(()),
            }
        }

        if needs_fold {
            return self.page(role, turn);
        }

        Ok(())
    }

    /// Dispatches up to [`MOST_QUERY_BATCH`] queued queries to the serving version's idle [`ViewWorker`].
    fn dispatch_queries(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Slot::Held(version) = &mut self.live else {
            return Ok(());
        };
        let Stage::Idle { .. } = version.stage else {
            return Ok(());
        };
        let Stage::Idle { worker } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };
        let generation = version.generation;

        let batch_len = self.queries.len().min(MOST_QUERY_BATCH);
        let mut inflight = Vec::with_capacity(batch_len);
        let mut queries = Vec::with_capacity(batch_len);
        for _ in 0..batch_len {
            if let Some(waiting) = self.queries.pop_front() {
                queries.push(waiting.query.clone());
                inflight.push(waiting);
            }
        }

        turn.to(worker).ask(&QueryBatch { queries }, &QueryingView { generation })?;
        if let Slot::Held(version) = &mut self.live {
            version.stage = Stage::Querying { worker, inflight };
        }

        Ok(())
    }

    /// Handles the completion of a bounded [`QueryBatch`] on a [`ViewWorker`].
    pub(super) fn handle_worker_queried(
        &mut self,
        generation: u64,
        answered: Answered<WorkerQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Querying { .. } = version.stage else {
            return Ok(());
        };
        let at = version.at;
        let Stage::Querying { worker, mut inflight } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        let WorkerQueried { replies, outcome } = match answered {
            Answered::Yes(queried) => queried,
            Answered::No(why) => {
                for waiting in inflight.into_iter().rev() {
                    self.queries.push_front(waiting);
                }
                let detail = text!("the view worker ended during queries: {why:?}");
                return self.fault(role, ViewFaultReason::Failed, at, detail, turn);
            }
        };

        let done = replies.len().min(inflight.len());
        for (waiting, reply) in inflight.drain(..done).zip(replies) {
            turn.answer(waiting.held, &reply)?;
        }

        match outcome {
            WorkerQueryOutcome::Complete => {
                for waiting in inflight {
                    turn.answer(waiting.held, &ViewQueried::Faulted)?;
                }
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            WorkerQueryOutcome::Fault { reason, detail } => {
                let detail = Str::copy_str(turn.read_utf8(&detail));
                // The query at index `done` halted the module: answer it `Faulted`, then re-queue any unrun tail so a
                // warming version (if present) still answers them or `fault()` answers them `Faulted`.
                let mut rest = inflight.into_iter();
                if let Some(halting) = rest.next() {
                    turn.answer(halting.held, &ViewQueried::Faulted)?;
                }
                for waiting in rest.rev() {
                    self.queries.push_front(waiting);
                }
                self.fault(role, reason, at, detail, turn)
            }
        }
    }

    /// Asks the journal for the next page of the log for the version `role` names, idle, from where it has folded to.
    fn page(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let limit = self.view.catchup_batch_size;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Idle { .. } = version.stage else {
            return Ok(());
        };
        let Stage::Idle { worker } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };
        let since = version.at;
        let generation = version.generation;
        version.stage = Stage::Paging { worker };
        turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit }, &PagingView { generation })?;

        Ok(())
    }

    /// Spawns a private blocking [`ViewWorker`] for `role` and sends [`OpenView`] with optional verified `snapshot`.
    fn spawn_worker(
        &mut self,
        role: Role,
        code: Handle<ViewBundleCode>,
        snapshot: Option<(Seq, Bytes)>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(generation) = self.slot(role).map(|version| version.generation) else {
            let _ = turn.give(code)?;
            return Ok(());
        };
        let given = turn.give(code)?;
        let config = ViewWorkerConfig {
            name: self.name,
            fuel_per_call: self.view.fuel_limit,
            memory_limit_bytes: self.view.memory_limit_bytes,
            most_fault_detail_bytes: self.view.most_fault_detail_bytes,
            code: given,
        };
        let worker = match turn.spawn::<ViewWorker>(&generation, config) {
            Ok(worker) => worker,
            Err(refused) => {
                let detail = text!("the view worker was refused: {refused:?}");
                return self.fault(role, ViewFaultReason::Failed, Seq::ZERO, detail, turn);
            }
        };
        let (snapshot_at, snapshot_bytes) = match snapshot {
            Some((at_seq, bytes)) => (Some(at_seq), Some(bytes)),
            None => (None, None),
        };
        turn.to(worker).ask(&OpenView { snapshot: snapshot_bytes }, &OpeningView { generation })?;
        if let Some(version) = self.slot(role) {
            version.stage = Stage::Opening { worker, snapshot_at };
        }

        Ok(())
    }

    /// Handles the [`WorkerOpened`] reply after [`ViewWorker`] instantiates the module (and optionally restores a
    /// snapshot) on the blocking crew.
    pub(super) fn handle_worker_opened(
        &mut self,
        generation: u64,
        answered: Answered<WorkerOpened>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let name = self.name;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Opening { .. } = version.stage else {
            return Ok(());
        };
        let Stage::Opening { worker, snapshot_at } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        match answered {
            Answered::Yes(WorkerOpened::Ready) => {
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            Answered::Yes(WorkerOpened::Restored) => {
                let restored_at = snapshot_at.unwrap_or(Seq::ZERO);
                if let Some(version) = self.slot(role) {
                    version.at = restored_at;
                    version.snapshot_at = restored_at;
                    version.snapshot_support = SnapshotSupport::Supported;
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            Answered::Yes(WorkerOpened::FreshAfterRestoreFailed { detail }) => {
                let detail = Str::copy_str(turn.read_utf8(&detail));
                let seq = snapshot_at.unwrap_or(Seq::ZERO);
                turn.log(
                    Level::Warn,
                    format_args!(
                        "view {name} snapshot restore at seq {} failed ({detail}); replaying from start",
                        seq.value()
                    ),
                );
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            Answered::Yes(WorkerOpened::Fault { reason, detail }) => {
                let detail = Str::copy_str(turn.read_utf8(&detail));
                self.fault(role, reason, Seq::ZERO, detail, turn)
            }
            Answered::No(why) => {
                let detail = text!("the view worker did not open: {why:?}");
                self.fault(role, ViewFaultReason::Failed, Seq::ZERO, detail, turn)
            }
        }
    }

    /// The version `generation`'s one-time bundle compilation on its compiler was answered: probes the host
    /// snapshot store when snapshots are enabled and entries exist, or spawns its [`ViewWorker`] directly at `Seq::ZERO`.
    pub(super) fn compiled_view(
        &mut self,
        generation: u64,
        answered: Answered<ViewBundleCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(ViewBundleCompiled::Ready { code }) => {
                let code = turn.take(code)?;
                let reach = self.reach();
                let ViewSnapshots::Enabled { most_bytes, .. } = self.view.snapshots else {
                    return self.spawn_worker(role, code, None, turn);
                };
                if self.snapshot_store == SnapshotStoreState::Absent || reach == Seq::ZERO {
                    return self.spawn_worker(role, code, None, turn);
                }
                let Some(view) = self.slot(role).map(|version| version.view) else {
                    let _ = turn.give(code)?;
                    return Ok(());
                };
                let load = LoadViewSnapshot {
                    view,
                    at_most_seq: reach,
                    most_bytes,
                    most_fault_detail_bytes: self.view.most_fault_detail_bytes,
                };
                turn.run(&load, &LoadingViewSnapshot { generation })?;
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::LoadingSnapshot { code };
                } else {
                    let _ = turn.give(code)?;
                }
                Ok(())
            }
            Answered::Yes(ViewBundleCompiled::Fault { reason, detail }) => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                self.fault(role, reason, Seq::ZERO, detail, turn)
            }
            Answered::No(why) => {
                let detail = text!("the view bundle did not compile: {why:?}");
                self.fault(role, ViewFaultReason::Failed, Seq::ZERO, detail, turn)
            }
        }
    }

    /// The snapshot load job for `generation` finished: verifies the snapshot's entry fingerprint against the journal
    /// when found, or falls back cleanly to opening at `Seq::ZERO`.
    pub(super) fn handle_snapshot_loaded(
        &mut self,
        generation: u64,
        answered: Answered<ViewSnapshotLoaded>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let reach = self.reach();
        let name = self.name;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::LoadingSnapshot { .. } = version.stage else {
            return Ok(());
        };
        let Stage::LoadingSnapshot { code } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        let (at_seq, entry_digest, bytes) = match answered {
            Answered::Yes(ViewSnapshotLoaded::Found { at_seq, entry_digest, bytes }) => {
                self.snapshot_store = SnapshotStoreState::Available;
                (at_seq, entry_digest, bytes)
            }
            Answered::Yes(ViewSnapshotLoaded::NotFound) => {
                self.snapshot_store = SnapshotStoreState::Available;
                return self.spawn_worker(role, code, None, turn);
            }
            Answered::Yes(ViewSnapshotLoaded::NoStore) => {
                self.snapshot_store = SnapshotStoreState::Absent;
                return self.spawn_worker(role, code, None, turn);
            }
            Answered::Yes(ViewSnapshotLoaded::Failed { detail }) => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                turn.log(
                    Level::Warn,
                    format_args!("view {name} snapshot load failed ({detail}); replaying from start"),
                );
                return self.spawn_worker(role, code, None, turn);
            }
            Answered::No(why) => {
                turn.log(
                    Level::Warn,
                    format_args!("view {name} snapshot load unanswered ({why:?}); replaying from start"),
                );
                return self.spawn_worker(role, code, None, turn);
            }
        };

        let Some(since) = at_seq.value().checked_sub(1).map(Seq::new) else {
            return self.spawn_worker(role, code, None, turn);
        };
        if at_seq > reach {
            return self.spawn_worker(role, code, None, turn);
        }

        turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit: 1 }, &PagingView { generation })?;
        if let Some(version) = self.slot(role) {
            version.stage = Stage::VerifyingSnapshot { code, at_seq, entry_digest, bytes };
        } else {
            let _ = turn.give(code)?;
        }

        Ok(())
    }

    /// Whether `generation` is currently awaiting its snapshot verification read from the journal.
    pub(super) fn is_verifying_snapshot(&self, generation: u64) -> bool {
        let Some(role) = self.role(generation) else {
            return false;
        };
        let slot = match role {
            Role::Live => &self.live,
            Role::Warming => &self.warming,
        };
        matches!(slot, Slot::Held(version) if matches!(version.stage, Stage::VerifyingSnapshot { .. }))
    }

    /// The journal read verifying a loaded snapshot's entry at `at_seq` returned: spawns [`ViewWorker`] with the
    /// verified snapshot if the entry fingerprint matches, or falls back to opening fresh at `Seq::ZERO`.
    pub(super) fn handle_snapshot_verified(
        &mut self,
        generation: u64,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let reach = self.reach();
        let name = self.name;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::VerifyingSnapshot { .. } = version.stage else {
            return Ok(());
        };
        let Stage::VerifyingSnapshot { code, at_seq, entry_digest, bytes } =
            mem::replace(&mut version.stage, Stage::Faulted)
        else {
            return Ok(());
        };

        let verified = match answered {
            Answered::Yes(EntriesRead::Read { entries, .. }) => {
                unpack::<Vec<Entry>>(turn.read(&entries)).is_ok_and(|entries| {
                    entries
                        .first()
                        .is_some_and(|entry| entry.seq == at_seq && entry_fingerprint(entry) == Some(entry_digest))
                })
            }
            Answered::Yes(EntriesRead::Failed) | Answered::No(_) => false,
        };
        if !verified || at_seq > reach {
            turn.log(
                Level::Warn,
                format_args!(
                    "view {name} snapshot at seq {} failed journal verification; replaying from start",
                    at_seq.value()
                ),
            );
            return self.spawn_worker(role, code, None, turn);
        }

        self.spawn_worker(role, code, Some((at_seq, bytes)), turn)
    }

    /// A background snapshot persistence job finished.
    pub(super) fn handle_snapshot_saved(
        &mut self,
        generation: u64,
        answered: Answered<ViewSnapshotSaved>,
        turn: &mut Turn<'_, Self>,
    ) {
        let name = self.name;
        if let Some(role) = self.role(generation)
            && let Some(version) = self.slot(role)
        {
            version.saving_snapshot = SavingSnapshot::Idle;
        }
        match answered {
            Answered::Yes(ViewSnapshotSaved::Saved) => {}
            Answered::Yes(ViewSnapshotSaved::NoStore) => {
                self.snapshot_store = SnapshotStoreState::Absent;
            }
            Answered::Yes(ViewSnapshotSaved::Failed { detail }) => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                turn.log(Level::Warn, format_args!("view {name} snapshot save failed: {detail}"));
            }
            Answered::No(why) => {
                turn.log(Level::Warn, format_args!("view {name} snapshot save unanswered: {why:?}"));
            }
        }
    }

    /// The page of the log read for the version `generation` came back: sends subscribed entries to its [`ViewWorker`]
    /// to fold off the step barrier, or advances directly when none of the page's entries match `SUBSCRIBES`.
    pub(super) fn page_read(
        &mut self,
        generation: u64,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let target = self.reach();
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Paging { .. } = version.stage else {
            return Ok(());
        };
        let page = match answered {
            Answered::Yes(EntriesRead::Read { entries, .. }) => {
                let Ok(page) = unpack::<Vec<Entry>>(turn.read(&entries)) else {
                    let at = version.at;
                    return self.fault(
                        role,
                        ViewFaultReason::Failed,
                        at,
                        text!("a page of the log could not be read"),
                        turn,
                    );
                };
                page
            }
            Answered::Yes(EntriesRead::Failed) => {
                let at = version.at;
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    text!("the journal could not read a page of the log"),
                    turn,
                );
            }
            Answered::No(why) => {
                let at = version.at;
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    text!("the journal did not answer a page read: {why:?}"),
                    turn,
                );
            }
        };

        let within: Vec<Entry> = page.into_iter().filter(|entry| entry.seq <= target).collect();
        let Some((through, through_digest)) = within.last().map(|entry| (entry.seq, entry_fingerprint(entry))) else {
            let at = version.at;
            return self.fault(
                role,
                ViewFaultReason::Failed,
                at,
                text!("the log ends before the entry it was told to reach"),
                turn,
            );
        };
        let Stage::Paging { worker } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        // Entries of kinds the view does not fold never cross into its worker or module.
        let matching: Vec<Entry> =
            within.into_iter().filter(|entry| matches_subscriptions(entry, &version.subscribes)).collect();
        if matching.is_empty() {
            return self.finish_fold(role, worker, through, through_digest, turn);
        }

        let Ok(encoded) = to_bytes(&matching) else {
            return self.fault(
                role,
                ViewFaultReason::Failed,
                through,
                text!("the matched log page could not be encoded"),
                turn,
            );
        };
        let Ok(entries) = turn.put(encoded) else {
            return self.fault(
                role,
                ViewFaultReason::Failed,
                through,
                text!("the matched log page could not be buffered"),
                turn,
            );
        };
        turn.to(worker).ask(&FoldEntries { entries }, &FoldingView { generation })?;
        if let Some(version) = self.slot(role) {
            version.stage = Stage::Folding { worker, through, through_digest };
        }

        Ok(())
    }

    /// Handles a [`WorkerFold`] reply from [`ViewWorker`] after [`FoldEntries`] or [`ResumeArtifacts`].
    pub(super) fn handle_worker_folded(
        &mut self,
        generation: u64,
        answered: Answered<WorkerFold>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Folding { .. } = version.stage else {
            return Ok(());
        };
        let at = version.at;
        let Stage::Folding { worker, through, through_digest } = mem::replace(&mut version.stage, Stage::Faulted)
        else {
            return Ok(());
        };

        let folded = match answered {
            Answered::Yes(folded) => folded,
            Answered::No(why) => {
                let detail = text!("the view worker ended while folding: {why:?}");
                return self.fault(role, ViewFaultReason::Failed, at, detail, turn);
            }
        };

        match folded {
            WorkerFold::Done => self.finish_fold(role, worker, through, through_digest, turn),
            WorkerFold::Read(targets) => {
                self.start_artifact_reads(role, worker, through, through_digest, targets, turn)
            }
            WorkerFold::ReadSchema(kind_id) => {
                self.start_schema_read(role, worker, through, through_digest, kind_id, turn)
            }
            WorkerFold::Fault { reason, entry, detail } => {
                let detail = Str::copy_str(turn.read_utf8(&detail));
                self.fault(role, reason, entry, detail, turn)
            }
        }
    }

    /// Fans out cited artifact reads to [`Journal`] before resuming the [`ViewWorker`].
    fn start_artifact_reads(
        &mut self,
        role: Role,
        worker: ActorRef<ViewWorker>,
        through: Seq,
        through_digest: Option<Digest>,
        targets: Vec<ErasedRef>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some((generation, at)) = self.slot(role).map(|version| (version.generation, version.at)) else {
            return Ok(());
        };
        let Ok(total) = u32::try_from(targets.len()) else {
            return self.fault(
                role,
                ViewFaultReason::Failed,
                at,
                text!("the view asked to read too many artifacts"),
                turn,
            );
        };
        let initial = total.min(MOST_INFLIGHT_READS);
        for index in 0..initial {
            let target = targets[usize::try_from(index).unwrap_or(usize::MAX)];
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: target.digest() }, &FetchingView { generation, index })?;
        }
        let slots = targets.iter().map(|_| Read::Waiting).collect();
        if let Some(version) = self.slot(role) {
            version.stage =
                Stage::Reading { worker, through, through_digest, targets, slots, next_ask: initial, remaining: total };
        }

        Ok(())
    }

    /// Advances `role` to `through`, triggers a [`TakeSnapshot`] turn on [`ViewWorker`] when due, or returns the
    /// version to `Stage::Idle`.
    fn finish_fold(
        &mut self,
        role: Role,
        worker: ActorRef<ViewWorker>,
        through: Seq,
        through_digest: Option<Digest>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let snapshots = self.view.snapshots;
        let store_absent = self.snapshot_store == SnapshotStoreState::Absent;

        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        version.at = through;

        let ViewSnapshots::Enabled { every_entries, most_bytes } = snapshots else {
            version.stage = Stage::Idle { worker };
            return Ok(());
        };
        let should_capture = !store_absent
            && version.snapshot_support != SnapshotSupport::Unavailable
            && version.saving_snapshot == SavingSnapshot::Idle
            && through.value().saturating_sub(version.snapshot_at.value()) >= u64::from(every_entries);
        let Some(entry_digest) = through_digest.filter(|_| should_capture) else {
            version.stage = Stage::Idle { worker };
            return Ok(());
        };

        let generation = version.generation;
        version.stage = Stage::Snapshotting { worker, through, entry_digest };
        turn.to(worker).ask(&TakeSnapshot { most_bytes }, &SnapshottingView { generation })?;

        Ok(())
    }

    /// Handles the [`WorkerSnapshot`] reply from [`ViewWorker`], launching `SaveViewSnapshot` on `Runner::Io` when a
    /// snapshot was captured within `most_bytes`.
    pub(super) fn handle_worker_snapshotted(
        &mut self,
        generation: u64,
        answered: Answered<WorkerSnapshot>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let name = self.name;
        let most_detail = self.view.most_fault_detail_bytes;
        let most_bytes = match self.view.snapshots {
            ViewSnapshots::Enabled { most_bytes, .. } => most_bytes,
            ViewSnapshots::Disabled => 0,
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Snapshotting { .. } = version.stage else {
            return Ok(());
        };
        let view = version.view;
        let Stage::Snapshotting { worker, through, entry_digest } = mem::replace(&mut version.stage, Stage::Faulted)
        else {
            return Ok(());
        };

        let captured = match answered {
            Answered::Yes(captured) => captured,
            Answered::No(why) => {
                let detail = text!("the view worker ended while snapshotting: {why:?}");
                return self.fault(role, ViewFaultReason::Failed, through, detail, turn);
            }
        };

        match captured {
            WorkerSnapshot::Snapshot { bytes } => {
                let save = SaveViewSnapshot {
                    view,
                    at_seq: through,
                    entry_digest,
                    bytes,
                    most_fault_detail_bytes: most_detail,
                };
                turn.run(&save, &SavingViewSnapshot { generation })?;
                if let Some(version) = self.slot(role) {
                    version.snapshot_support = SnapshotSupport::Supported;
                    version.snapshot_at = through;
                    version.saving_snapshot = SavingSnapshot::InFlight;
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            WorkerSnapshot::Oversized { size_bytes } => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "view {name} snapshot at seq {} ({size_bytes} bytes) exceeded most_view_snapshot_bytes ({most_bytes}); skipped",
                        through.value()
                    ),
                );
                if let Some(version) = self.slot(role) {
                    version.snapshot_support = SnapshotSupport::Supported;
                    version.snapshot_at = through;
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            WorkerSnapshot::Unbuffered => {
                turn.log(Level::Warn, format_args!("view {name} snapshot could not be buffered; skipped"));
                if let Some(version) = self.slot(role) {
                    version.snapshot_support = SnapshotSupport::Supported;
                    version.snapshot_at = through;
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            WorkerSnapshot::Unavailable => {
                if let Some(version) = self.slot(role) {
                    version.snapshot_support = SnapshotSupport::Unavailable;
                    version.stage = Stage::Idle { worker };
                }
                Ok(())
            }
            WorkerSnapshot::Fault { reason, detail } => {
                let detail = Str::copy_str(turn.read_utf8(&detail));
                self.fault(role, reason, through, detail, turn)
            }
        }
    }

    /// Reads one stored schema from [`Journal`] before resuming the [`ViewWorker`].
    fn start_schema_read(
        &mut self,
        role: Role,
        worker: ActorRef<ViewWorker>,
        through: Seq,
        through_digest: Option<Digest>,
        kind_id: KindId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(generation) = self.slot(role).map(|version| version.generation) else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&ReadSchema { kind_id }, &FetchingViewSchema { generation })?;
        if let Some(version) = self.slot(role) {
            version.stage = Stage::ReadingSchema { worker, through, through_digest };
        }
        Ok(())
    }

    /// The schema read for version `generation`'s fold was answered.
    pub fn schema_read(
        &mut self,
        generation: u64,
        answered: Answered<SchemaRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let stage = mem::replace(&mut version.stage, Stage::Faulted);
        let Stage::ReadingSchema { worker, through, through_digest } = stage else {
            return Ok(());
        };
        let schema = match answered {
            Answered::Yes(SchemaRead::Found(found)) => Some(found.schema),
            Answered::Yes(SchemaRead::Missing | SchemaRead::Failed) | Answered::No(_) => None,
        };
        turn.to(worker).ask(&ResumeSchema { schema }, &FoldingView { generation })?;
        version.stage = Stage::Folding { worker, through, through_digest };
        Ok(())
    }

    /// The `index`th read of the round of the version `generation`'s fold was answered: an artifact of another kind
    /// than the one asked for reads as none.
    pub(super) fn artifact_read(
        &mut self,
        generation: u64,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let at = version.at;
        let Stage::Reading { targets, slots, next_ask, remaining, .. } = &mut version.stage else {
            return Ok(());
        };
        let Some(pos) = usize::try_from(index).ok() else {
            return Ok(());
        };
        let (Some(&target), Some(slot)) = (targets.get(pos), slots.get_mut(pos)) else {
            return Ok(());
        };
        let resolved = match answered {
            Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload })
                if kind_key == target.kind_key() && kind_id == target.kind_id() =>
            {
                Read::Found(payload)
            }
            Answered::Yes(ArtifactRead::Found { .. } | ArtifactRead::Missing) => Read::Missing,
            // What the journal failed to read is not what it lacks: the fold is not handed an answer it would not
            // get again.
            Answered::Yes(ArtifactRead::Corrupt) => {
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    text!("an artifact the view read is corrupt"),
                    turn,
                );
            }
            Answered::Yes(ArtifactRead::Failed) => {
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    text!("an artifact the view read could not be read"),
                    turn,
                );
            }
            Answered::No(why) => {
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    text!("the journal did not answer an artifact read: {why:?}"),
                    turn,
                );
            }
        };
        if matches!(slot, Read::Waiting) {
            *slot = resolved;
            *remaining = remaining.saturating_sub(1);
        }
        if let Some(next_target) = usize::try_from(*next_ask).ok().and_then(|pos| targets.get(pos).copied()) {
            let ask_index = *next_ask;
            *next_ask = next_ask.saturating_add(1);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: next_target.digest() }, &FetchingView { generation, index: ask_index })?;
        }

        self.resume_when_read(role, turn)
    }

    /// Resumes the fold on the version's [`ViewWorker`] once every artifact read of its round is answered.
    fn resume_when_read(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Reading { remaining, .. } = &version.stage else {
            return Ok(());
        };
        if *remaining > 0 {
            return Ok(());
        }

        let generation = version.generation;
        let Stage::Reading { worker, through, through_digest, slots, .. } =
            mem::replace(&mut version.stage, Stage::Faulted)
        else {
            return Ok(());
        };
        let artifacts = slots
            .into_iter()
            .map(|slot| match slot {
                Read::Found(payload) => Some(payload),
                Read::Missing | Read::Waiting => None,
            })
            .collect();
        turn.to(worker).ask(&ResumeArtifacts { artifacts }, &FoldingView { generation })?;
        if let Some(version) = self.slot(role) {
            version.stage = Stage::Folding { worker, through, through_digest };
        }

        Ok(())
    }
}
