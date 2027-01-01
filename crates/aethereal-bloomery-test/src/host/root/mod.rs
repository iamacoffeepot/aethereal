//! [`TestRunner`] singleton root: pooled blocking test execution with per-caller round-robin fair scheduling, per-test
//! timeouts, run-level deadline cancellation isolation, and live in-memory [`TestProgressEvent`] streaming.

#[cfg(test)]
mod tests;

use crate::{
    ExecuteList, ExecuteTest, IgnorePolicy, ListTests, ListTestsResult, RunFinishReason, RunTests, RunTestsResult,
    SubscribeTests, TestCaseOutcome, TestCaseRecord, TestHost, TestItemMeta, TestLimits, TestList, TestProgressEvent,
    TestReport, TestRunnerBounds, TestWorker, TestWorkerConfig, WorkerListOutcome,
};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Due, Ended, ErasedActorRef, Fault, Given, Guard, Handle, Held, Level, Reply,
    Spawn, Speaks, Subscribers, Time, Turn, Unanswered, actor, path, protocol,
};
use aethereal_bloomery_journal::{ArtifactRead, BYTES_PER_WRITTEN, Blob, Journal, ReadArtifact, Ref};
use aethereal_data::{Bound, Budget, Digest, KindId, Plain, Str, from_bytes, text};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;

/// Capability protocol granting [`ListTests`] and [`RunTests`] execution on [`TestRunner`].
#[protocol(
    ListTests(answers = ListTestsResult),
    RunTests(answers = RunTestsResult),
)]
pub struct TestExecution;

/// Whether a [`TestHost`] executor resource was handed to [`TestRunner`] at startup.
#[derive(Bound)]
#[kind(name = "bloomery.test.host_binding")]
pub enum TestHostBinding {
    /// No executor was handed in; all execution requests fail cleanly.
    None,
    /// Bound host executor shared across spawned [`TestWorker`] children.
    Bound(Given<TestHost>),
}

/// Configuration handed to [`TestRunner`] when beginning.
#[derive(Bound)]
#[kind(name = "bloomery.test.runner_config")]
pub struct TestRunnerConfig {
    /// Validated concurrency, timeout, memory, and module cache bounds.
    pub bounds: TestRunnerBounds,
    /// Host executor resource binding.
    pub host: TestHostBinding,
}

/// Ask context for `Journal::ReadArtifact` while loading a compiled test `.wasm` blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.fetching_artifact")]
pub struct FetchingArtifact {
    wasm: Ref<Blob>,
}

/// Ask context for `TestWorker::ExecuteList` while discovering a module's tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.listing_module")]
pub struct ListingModule {
    wasm: Ref<Blob>,
    item_id: u64,
}

/// Ask context for `TestWorker::ExecuteTest` while executing one single test case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.running_test")]
pub struct RunningTest {
    item_id: u64,
}

/// Stored executor handle inside [`TestRunner`].
#[derive(Bound)]
enum HostHandle {
    Unbound,
    Bound(Handle<TestHost>),
}

/// Queued `RunTests` call waiting for its `.wasm` blob and manifest to finish loading.
#[derive(Bound)]
struct PendingRun {
    caller: ErasedActorRef,
    request: RunTests,
    limits: TestLimits,
    held: Held<RunTestsResult>,
    started_at: Time,
}

/// Cache and discovery lifecycle for one compiled test module digest.
#[derive(Bound)]
enum ModuleEntry {
    Loading {
        pending_lists: Vec<Held<ListTestsResult>>,
        pending_runs: Vec<PendingRun>,
    },
    Listing {
        wasm: Bytes,
        worker: ActorRef<TestWorker>,
        pending_lists: Vec<Held<ListTestsResult>>,
        pending_runs: Vec<PendingRun>,
    },
    Ready {
        wasm: Bytes,
        manifest: Vec<TestItemMeta>,
    },
}

/// Slot holding one test case's result inside an [`ActiveRun`].
#[derive(Bound)]
enum CaseSlot {
    Pending,
    Done(TestCaseRecord),
}

/// Per-caller queue entry inside [`TestRunner`]'s round-robin scheduling ring.
#[derive(Bound)]
struct CallerBucket {
    caller: ErasedActorRef,
    runs: VecDeque<u64>,
}

/// Active test batch currently queued or running across one or more [`TestWorker`] children.
#[derive(Bound)]
struct ActiveRun {
    run_id: u64,
    caller: ErasedActorRef,
    wasm_ref: Ref<Blob>,
    wasm: Bytes,
    limits: TestLimits,
    held: Held<RunTestsResult>,
    started_at: Time,
    queued: VecDeque<(u32, TestItemMeta)>,
    results: Vec<CaseSlot>,
    completed: u32,
    total: u32,
    in_flight_items: Vec<u64>,
}

/// One in-flight [`TestWorker`] executing a single test case.
#[derive(Bound)]
struct RunningItem {
    run_id: u64,
    pos: u32,
    meta: TestItemMeta,
    worker: ActorRef<TestWorker>,
    started_at: Time,
}

/// Singleton root executing compiled Bloomery WASM test modules across pooled blocking [`TestWorker`] children.
///
/// Active callers are scheduled with per-caller round-robin fairness: whenever `in_flight() < most_concurrent_tests`,
/// the runner pops 1 test from the front caller in `caller_ring`, spawns a `TestWorker` for it, and rotates that caller
/// to the back of the ring so short batches interleave immediately rather than starving behind large batches.
#[derive(Bound)]
#[kind(name = "bloomery.test.runner")]
pub struct TestRunner {
    bounds: TestRunnerBounds,
    host: HostHandle,
    subscribers: Subscribers<(TestProgressEvent,)>,
    modules: BTreeMap<Digest, ModuleEntry>,
    module_lru: VecDeque<Digest>,
    runs: BTreeMap<u64, ActiveRun>,
    caller_ring: VecDeque<CallerBucket>,
    running: BTreeMap<u64, RunningItem>,
    draining: BTreeMap<u64, ActorRef<TestWorker>>,
    next_run: u64,
    next_item: u64,
}

#[actor(depends(Journal), spawns(TestWorker))]
impl TestRunner {
    fn begin(config: TestRunnerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let host = match config.host {
            TestHostBinding::None => HostHandle::Unbound,
            TestHostBinding::Bound(given) => HostHandle::Bound(turn.take(given)?),
        };

        Ok(Self {
            bounds: config.bounds,
            host,
            subscribers: Subscribers::new(),
            modules: BTreeMap::new(),
            module_lru: VecDeque::new(),
            runs: BTreeMap::new(),
            caller_ring: VecDeque::new(),
            running: BTreeMap::new(),
            draining: BTreeMap::new(),
            next_run: 1,
            next_item: 1,
        })
    }

    /// Discovers every test exported by `request.wasm`, caching both the blob and manifest by digest.
    #[request]
    fn list_tests(&mut self, request: ListTests, turn: &mut Turn<'_, Self>) -> Result<Reply<ListTestsResult>, Fault> {
        if matches!(self.host, HostHandle::Unbound) {
            return Ok(Reply::Now(ListTestsResult::Fault { detail: unhosted_detail() }));
        }

        let digest = request.wasm.digest();
        match self.modules.get_mut(&digest) {
            Some(ModuleEntry::Ready { manifest, .. }) => {
                let list = TestList { wasm: request.wasm, tests: manifest.clone() };
                Ok(Reply::Now(ListTestsResult::Listed(list)))
            }
            Some(ModuleEntry::Loading { pending_lists, .. } | ModuleEntry::Listing { pending_lists, .. }) => {
                let (held, later) = turn.hold();
                pending_lists.push(held);
                Ok(Reply::Later(later))
            }
            None => {
                let (held, later) = turn.hold();
                self.start_module_load(request.wasm, vec![held], Vec::new(), turn)?;
                Ok(Reply::Later(later))
            }
        }
    }

    /// Schedules one or more indexed tests from `request.wasm` with per-caller round-robin fair scheduling.
    #[request]
    fn run_tests(&mut self, request: RunTests, turn: &mut Turn<'_, Self>) -> Result<Reply<RunTestsResult>, Fault> {
        if matches!(self.host, HostHandle::Unbound) {
            return Ok(Reply::Now(RunTestsResult::Fault { detail: unhosted_detail() }));
        }

        let limits = match self.bounds.resolve(request.timeout_millis, request.memory_limit_bytes) {
            Ok(limits) => limits,
            Err(detail) => return Ok(Reply::Now(RunTestsResult::Fault { detail })),
        };
        if request.tests.is_empty() {
            return Ok(Reply::Now(RunTestsResult::Completed(TestReport {
                wasm: request.wasm,
                cases: Vec::new(),
                total_duration_millis: 0,
            })));
        }

        let caller = *turn.from();
        let started_at = turn.now();
        let digest = request.wasm.digest();
        let (held, later) = turn.hold();
        let pending = PendingRun { caller, request, limits, held, started_at };

        match self.modules.get_mut(&digest) {
            Some(ModuleEntry::Ready { wasm, manifest }) => {
                let wasm = wasm.clone();
                let manifest = manifest.clone();

                self.admit_run(pending, &wasm, &manifest, turn)?;
                self.pump(turn)?;
                Ok(Reply::Later(later))
            }
            Some(ModuleEntry::Loading { pending_runs, .. } | ModuleEntry::Listing { pending_runs, .. }) => {
                pending_runs.push(pending);
                Ok(Reply::Later(later))
            }
            None => {
                let wasm_ref = pending.request.wasm;

                self.start_module_load(wasm_ref, Vec::new(), vec![pending], turn)?;
                Ok(Reply::Later(later))
            }
        }
    }

    /// Registers the sender to receive live in-memory [`TestProgressEvent`] updates.
    #[tell]
    fn subscribe_tests(
        &mut self,
        _: SubscribeTests,
        turn: &mut Turn<'_, Self, Speaks<(TestProgressEvent,)>>,
    ) -> Result<(), Fault> {
        let subscriber = *turn.from();
        let _ = self.subscribers.subscribe(turn, subscriber);

        Ok(())
    }

    #[answer]
    fn artifact_read(
        &mut self,
        (answered, FetchingArtifact { wasm }): (Answered<ArtifactRead>, FetchingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let digest = wasm.digest();
        let Some(ModuleEntry::Loading { pending_lists, pending_runs }) = self.modules.remove(&digest) else {
            return Ok(());
        };

        let decoded = match answered {
            Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) if kind_id == KindId::of::<Blob>() => {
                let raw = turn.read(&payload);
                let budget_bytes = raw.len().saturating_mul(BYTES_PER_WRITTEN).max(1024);
                match from_bytes::<Blob>(raw, &mut Budget::new(budget_bytes)) {
                    Ok(Blob(bytes)) => turn
                        .put(bytes)
                        .map_err(|refused| text!("the engine had no room to hold the test module blob: {refused:?}")),
                    Err(error) => Err(text!("failed to decode test module Blob from journal: {error}")),
                }
            }
            Answered::Yes(ArtifactRead::Found { .. } | ArtifactRead::Missing) => {
                Err(text!("test module blob {digest} was not found in journal"))
            }
            Answered::Yes(ArtifactRead::Corrupt) => Err(text!("test module blob {digest} is corrupt in journal")),
            Answered::Yes(ArtifactRead::Failed) => Err(text!("journal failed to read test module blob {digest}")),
            Answered::No(why) => Err(text!("journal did not answer read for test module {digest}: {why:?}")),
        };

        let wasm_blob = match decoded {
            Ok(blob) => blob,
            Err(detail) => {
                fail_pending(pending_lists, pending_runs, &detail, turn)?;
                return Ok(());
            }
        };

        let item_id = self.take_item_id();
        let worker = match self.spawn_worker(item_id, turn) {
            Ok(worker) => worker,
            Err(detail) => {
                fail_pending(pending_lists, pending_runs, &detail, turn)?;
                return Ok(());
            }
        };

        let limits = self.bounds.list_limits();
        let list_due = Due::Before(turn.now() + Duration::from_millis(u64::from(limits.timeout_millis)));
        turn.to(worker)
            .within(list_due)
            .ask(&ExecuteList { wasm: wasm_blob.clone(), limits }, &ListingModule { wasm, item_id })?;
        self.modules.insert(digest, ModuleEntry::Listing { wasm: wasm_blob, worker, pending_lists, pending_runs });

        Ok(())
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, ListingModule { wasm, item_id }): (Answered<WorkerListOutcome>, ListingModule),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let digest = wasm.digest();
        let (wasm_blob, worker, pending_lists, pending_runs) = match self.modules.remove(&digest) {
            Some(ModuleEntry::Listing { wasm, worker, pending_lists, pending_runs }) => {
                (wasm, worker, pending_lists, pending_runs)
            }
            _ => return Ok(()),
        };

        let manifest = match answered {
            Answered::Yes(WorkerListOutcome::Listed(manifest)) => manifest,
            Answered::Yes(WorkerListOutcome::Fault { detail }) => {
                fail_pending(pending_lists, pending_runs, &detail, turn)?;
                return Ok(());
            }
            Answered::No(Unanswered::Expired) => {
                turn.watch(worker);
                turn.interrupt(worker)?;
                self.draining.insert(item_id, worker);
                fail_pending(pending_lists, pending_runs, &text!("listing tests in {digest} timed out"), turn)?;
                return Ok(());
            }
            Answered::No(why) => {
                let detail = text!("test list worker did not answer for {digest}: {why:?}");

                fail_pending(pending_lists, pending_runs, &detail, turn)?;
                return Ok(());
            }
        };

        self.cache_ready_module(digest, wasm_blob.clone(), manifest.clone());
        let list = TestList { wasm, tests: manifest.clone() };
        for held in pending_lists {
            if !is_expired(held.due(), turn.now()) {
                turn.answer(held, &ListTestsResult::Listed(list.clone()))?;
            }
        }
        for pending in pending_runs {
            self.admit_run(pending, &wasm_blob, &manifest, turn)?;
        }

        self.pump(turn)
    }

    #[answer]
    fn executed(
        &mut self,
        (answered, RunningTest { item_id }): (Answered<TestCaseRecord>, RunningTest),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(item) = self.running.remove(&item_id) else {
            return Ok(());
        };

        let elapsed_millis = duration_millis(turn.now().saturating_duration_since(item.started_at));
        let Some(run) = self.runs.get(&item.run_id) else {
            if matches!(answered, Answered::No(Unanswered::Expired)) {
                turn.watch(item.worker);
                turn.interrupt(item.worker)?;
                self.draining.insert(item_id, item.worker);
                return Ok(());
            }
            return self.pump(turn);
        };

        if matches!(answered, Answered::No(Unanswered::Expired)) {
            turn.watch(item.worker);
            turn.interrupt(item.worker)?;
            self.draining.insert(item_id, item.worker);

            if is_expired(run.held.due(), turn.now()) {
                self.cancel_run(item.run_id, turn)?;
                return Ok(());
            }

            let record = TestCaseRecord {
                name: item.meta.name,
                source_file: item.meta.source_file,
                source_line: item.meta.source_line,
                duration_millis: elapsed_millis,
                outcome: TestCaseOutcome::TimedOut,
            };

            self.record_case_result(item.run_id, item_id, item.pos, record, turn)?;
            return Ok(());
        }

        let record = match answered {
            Answered::Yes(mut record) => {
                record.duration_millis = elapsed_millis;
                record
            }
            Answered::No(why) => TestCaseRecord {
                name: item.meta.name,
                source_file: item.meta.source_file,
                source_line: item.meta.source_line,
                duration_millis: elapsed_millis,
                outcome: TestCaseOutcome::Failed { message: text!("test worker did not answer: {why:?}") },
            },
        };

        self.record_case_result(item.run_id, item_id, item.pos, record, turn)?;

        self.pump(turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(&ended);
        let gone = ended.actor().id();
        let before = self.draining.len();
        self.draining.retain(|_, worker| worker.id() != gone);
        if self.draining.len() != before {
            self.pump(turn)?;
        }

        Ok(())
    }
}

impl TestRunner {
    fn take_run_id(&mut self) -> u64 {
        let id = self.next_run;
        self.next_run += 1;

        id
    }

    fn take_item_id(&mut self) -> u64 {
        let id = self.next_item;
        self.next_item += 1;

        id
    }

    /// Number of test workers currently occupying a host concurrency slot (active plus interrupted workers unwinding).
    fn in_flight(&self) -> usize {
        self.running.len().saturating_add(self.draining.len())
    }

    fn start_module_load(
        &mut self,
        wasm: Ref<Blob>,
        pending_lists: Vec<Held<ListTestsResult>>,
        pending_runs: Vec<PendingRun>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let digest = wasm.digest();
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &FetchingArtifact { wasm })?;
        self.modules.insert(digest, ModuleEntry::Loading { pending_lists, pending_runs });

        Ok(())
    }

    fn cache_ready_module(&mut self, digest: Digest, wasm: Bytes, manifest: Vec<TestItemMeta>) {
        self.modules.insert(digest, ModuleEntry::Ready { wasm, manifest });
        self.module_lru.retain(|existing| *existing != digest);
        self.module_lru.push_back(digest);

        let limit = usize::try_from(self.bounds.most_compiled_modules).unwrap_or(usize::MAX).max(1);
        while self.module_lru.len() > limit {
            let Some(oldest) = self.module_lru.pop_front() else {
                break;
            };
            if matches!(self.modules.get(&oldest), Some(ModuleEntry::Ready { .. })) {
                self.modules.remove(&oldest);
            }
        }
    }

    fn spawn_worker(&self, item_id: u64, turn: &mut Turn<'_, Self>) -> Result<ActorRef<TestWorker>, Str> {
        let HostHandle::Bound(host) = &self.host else {
            return Err(unhosted_detail());
        };
        let share = turn.resource(host).map_err(|error| text!("failed to borrow TestHost: {error:?}"))?.share();
        let kept = turn.keep(share).map_err(|error| text!("failed to keep TestHost share: {error:?}"))?;
        let given = turn.give(kept).map_err(|error| text!("failed to transfer TestHost share: {error:?}"))?;

        turn.spawn::<TestWorker>(&item_id, TestWorkerConfig { host: given })
            .map_err(|refused| text!("test worker was refused: {refused:?}"))
    }

    fn admit_run(
        &mut self,
        pending: PendingRun,
        wasm_blob: &Bytes,
        manifest: &[TestItemMeta],
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if is_expired(pending.held.due(), turn.now()) {
            turn.log(Level::Info, format_args!("test run caller stopped waiting before admission"));
            return Ok(());
        }

        for &index in &pending.request.tests {
            if usize::try_from(index).is_ok_and(|idx| idx >= manifest.len()) {
                let detail = text!("test index {index} out of bounds ({} tests in module)", manifest.len());

                turn.answer(pending.held, &RunTestsResult::Fault { detail })?;
                return Ok(());
            }
        }

        let total = u32::try_from(pending.request.tests.len()).unwrap_or(u32::MAX);
        let run_id = self.take_run_id();
        self.emit_progress(&TestProgressEvent::Started { run_id, wasm: pending.request.wasm, total }, turn)?;

        let mut results = Vec::with_capacity(pending.request.tests.len());
        let mut queued = VecDeque::new();
        let mut completed = 0u32;

        for (pos, &index) in pending.request.tests.iter().enumerate() {
            let meta = &manifest[index as usize];
            if pending.request.ignore_policy == IgnorePolicy::SkipIgnored && meta.ignore.is_ignored() {
                let record = TestCaseRecord {
                    name: meta.name.clone(),
                    source_file: meta.source_file.clone(),
                    source_line: meta.source_line,
                    duration_millis: 0,
                    outcome: TestCaseOutcome::Ignored { reason: meta.ignore.reason() },
                };

                results.push(CaseSlot::Done(record));
                completed = completed.saturating_add(1);
                self.emit_progress(&TestProgressEvent::Progress { run_id, completed, total }, turn)?;
            } else {
                results.push(CaseSlot::Pending);
                queued.push_back((u32::try_from(pos).unwrap_or(u32::MAX), meta.clone()));
            }
        }

        if queued.is_empty() {
            let cases = collect_results(results);
            let total_duration_millis = duration_millis(turn.now().saturating_duration_since(pending.started_at));
            self.emit_progress(
                &TestProgressEvent::Finished { run_id, completed, total, reason: RunFinishReason::Completed },
                turn,
            )?;
            let report = TestReport { wasm: pending.request.wasm, cases, total_duration_millis };

            turn.answer(pending.held, &RunTestsResult::Completed(report))?;
            return Ok(());
        }

        let caller = pending.caller;
        let active = ActiveRun {
            run_id,
            caller,
            wasm_ref: pending.request.wasm,
            wasm: wasm_blob.clone(),
            limits: pending.limits,
            held: pending.held,
            started_at: pending.started_at,
            queued,
            results,
            completed,
            total,
            in_flight_items: Vec::new(),
        };
        self.runs.insert(run_id, active);

        if let Some(bucket) = self.caller_ring.iter_mut().find(|bucket| bucket.caller == caller) {
            bucket.runs.push_back(run_id);
        } else {
            let mut runs = VecDeque::new();
            runs.push_back(run_id);
            self.caller_ring.push_back(CallerBucket { caller, runs });
        }

        Ok(())
    }

    /// Dispatches waiting tests across active callers using per-caller round-robin fair scheduling.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = usize::try_from(self.bounds.most_concurrent_tests).unwrap_or(usize::MAX);
        while self.in_flight() < most {
            let Some(mut bucket) = self.caller_ring.pop_front() else {
                return Ok(());
            };

            let dispatched = self.pop_one_from_bucket(&mut bucket, turn)?;
            if !bucket.runs.is_empty() {
                self.caller_ring.push_back(bucket);
            }

            if let Some((run_id, pos, meta)) = dispatched {
                self.spawn_test_item(run_id, pos, meta, turn)?;
            }
        }

        Ok(())
    }

    /// Pops at most one queued test from `bucket`, cancelling any run whose deadline has already expired.
    fn pop_one_from_bucket(
        &mut self,
        bucket: &mut CallerBucket,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Option<(u64, u32, TestItemMeta)>, Fault> {
        loop {
            let Some(run_id) = bucket.runs.front().copied() else {
                return Ok(None);
            };

            let status = match self.runs.get(&run_id) {
                None => RunQueueStatus::Gone,
                Some(run) if is_expired(run.held.due(), turn.now()) => RunQueueStatus::Expired,
                Some(run) if run.queued.is_empty() => RunQueueStatus::Empty,
                Some(_) => RunQueueStatus::Ready,
            };

            match status {
                RunQueueStatus::Gone | RunQueueStatus::Empty => {
                    bucket.runs.pop_front();
                }
                RunQueueStatus::Expired => {
                    bucket.runs.pop_front();
                    self.cancel_run(run_id, turn)?;
                }
                RunQueueStatus::Ready => {
                    let next_item = self.runs.get_mut(&run_id).and_then(|run| run.queued.pop_front());
                    let became_empty = self.runs.get(&run_id).is_none_or(|run| run.queued.is_empty());
                    if became_empty {
                        bucket.runs.pop_front();
                    }
                    if let Some((pos, meta)) = next_item {
                        return Ok(Some((run_id, pos, meta)));
                    }
                }
            }
        }
    }

    fn spawn_test_item(
        &mut self,
        run_id: u64,
        pos: u32,
        meta: TestItemMeta,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (wasm, limits, run_due) = match self.runs.get(&run_id) {
            Some(run) => (run.wasm.clone(), run.limits, run.held.due()),
            None => return Ok(()),
        };

        let item_id = self.take_item_id();
        let worker = match self.spawn_worker(item_id, turn) {
            Ok(worker) => worker,
            Err(detail) => {
                let record = TestCaseRecord {
                    name: meta.name,
                    source_file: meta.source_file,
                    source_line: meta.source_line,
                    duration_millis: 0,
                    outcome: TestCaseOutcome::Failed { message: detail },
                };

                self.record_case_result(run_id, item_id, pos, record, turn)?;
                return Ok(());
            }
        };

        let test_due = Due::Before(turn.now() + Duration::from_millis(u64::from(limits.timeout_millis)));
        let ask_due = earlier_due(test_due, run_due);
        turn.to(worker)
            .within(ask_due)
            .ask(&ExecuteTest { wasm, item: meta.clone(), limits }, &RunningTest { item_id })?;

        self.running.insert(item_id, RunningItem { run_id, pos, meta, worker, started_at: turn.now() });
        if let Some(run) = self.runs.get_mut(&run_id) {
            run.in_flight_items.push(item_id);
        }

        Ok(())
    }

    fn record_case_result(
        &mut self,
        run_id: u64,
        item_id: u64,
        pos: u32,
        record: TestCaseRecord,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let finished_info = {
            let Some(run) = self.runs.get_mut(&run_id) else {
                return Ok(());
            };
            run.in_flight_items.retain(|&id| id != item_id);
            if let Some(slot) = run.results.get_mut(pos as usize) {
                *slot = CaseSlot::Done(record);
            }
            run.completed = run.completed.saturating_add(1);
            (run.completed, run.total, run.completed >= run.total)
        };

        self.emit_progress(
            &TestProgressEvent::Progress { run_id, completed: finished_info.0, total: finished_info.1 },
            turn,
        )?;

        if finished_info.2 {
            let Some(run) = self.runs.remove(&run_id) else {
                return Ok(());
            };
            self.prune_run_from_caller(run.caller, run_id);
            let total_duration_millis = duration_millis(turn.now().saturating_duration_since(run.started_at));
            self.emit_progress(
                &TestProgressEvent::Finished {
                    run_id,
                    completed: run.completed,
                    total: run.total,
                    reason: RunFinishReason::Completed,
                },
                turn,
            )?;
            let report = TestReport { wasm: run.wasm_ref, cases: collect_results(run.results), total_duration_millis };
            if !is_expired(run.held.due(), turn.now()) {
                turn.answer(run.held, &RunTestsResult::Completed(report))?;
            }
        }

        Ok(())
    }

    /// Drops `run_id`'s remaining queued tests and interrupts only its in-flight workers without disturbing other runs.
    fn cancel_run(&mut self, run_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(run) = self.runs.remove(&run_id) else {
            return Ok(());
        };
        self.prune_run_from_caller(run.caller, run_id);

        for item_id in run.in_flight_items {
            if let Some(in_flight) = self.running.remove(&item_id) {
                turn.watch(in_flight.worker);
                turn.interrupt(in_flight.worker)?;
                self.draining.insert(item_id, in_flight.worker);
            }
        }

        self.emit_progress(
            &TestProgressEvent::Finished {
                run_id,
                completed: run.completed,
                total: run.total,
                reason: RunFinishReason::Cancelled,
            },
            turn,
        )?;

        Ok(())
    }

    fn prune_run_from_caller(&mut self, caller: ErasedActorRef, run_id: u64) {
        for bucket in &mut self.caller_ring {
            if bucket.caller == caller {
                bucket.runs.retain(|&id| id != run_id);
            }
        }
        self.caller_ring.retain(|bucket| !bucket.runs.is_empty());
    }

    fn emit_progress<G: Guard<Self>>(
        &self,
        event: &TestProgressEvent,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<(), Fault> {
        turn.to(&self.subscribers).send(event)?;

        Ok(())
    }
}

enum RunQueueStatus {
    Gone,
    Expired,
    Empty,
    Ready,
}

fn collect_results(slots: Vec<CaseSlot>) -> Vec<TestCaseRecord> {
    slots
        .into_iter()
        .filter_map(|slot| match slot {
            CaseSlot::Done(record) => Some(record),
            CaseSlot::Pending => None,
        })
        .collect()
}

fn fail_pending(
    pending_lists: Vec<Held<ListTestsResult>>,
    pending_runs: Vec<PendingRun>,
    detail: &Str,
    turn: &mut Turn<'_, TestRunner>,
) -> Result<(), Fault> {
    let now = turn.now();
    for held in pending_lists {
        if !is_expired(held.due(), now) {
            turn.answer(held, &ListTestsResult::Fault { detail: detail.clone() })?;
        }
    }
    for pending in pending_runs {
        if !is_expired(pending.held.due(), now) {
            turn.answer(pending.held, &RunTestsResult::Fault { detail: detail.clone() })?;
        }
    }

    Ok(())
}

fn is_expired(due: Due, now: Time) -> bool {
    matches!(due, Due::Before(deadline) if deadline <= now)
}

fn earlier_due(first: Due, second: Due) -> Due {
    match (first, second) {
        (Due::Before(a), Due::Before(b)) => Due::Before(a.min(b)),
        (Due::Before(a), Due::Never) | (Due::Never, Due::Before(a)) => Due::Before(a),
        (Due::Never, Due::Never) => Due::Never,
    }
}

fn duration_millis(duration: Duration) -> u32 {
    u32::try_from(duration.as_millis()).unwrap_or(u32::MAX)
}

fn unhosted_detail() -> Str {
    Str::from_static("the host handed TestRunner no TestExecutor")
}
