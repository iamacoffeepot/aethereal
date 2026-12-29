//! [`BuildTools`]: the engine's `plan_crate_graph`, `request_build`, and `build_status`, served over the journal and
//! `BuildView` (ADR-0071).
//!
//! `plan_crate_graph` asks `BuildView` which prebuilt crates the base layer holds, then reads the manifests of the
//! crate it is asked of, and of each path dependency it compiles from the tree, from the journal a directory or a file
//! at a time, as the planner meets each ([`plan`]), and answers the crate graph that builds the crate as a guest. It
//! writes nothing.
//!
//! `request_build` asks `BuildView` which toolchain and base layer are seeded, stages the crate graph it is handed, and
//! appends one [`BuildRequested`] of it, which the build driver follows; it answers the position of that request, which
//! names the build. `build_status` asks `BuildView` and answers its snapshot. The tools keep nothing of their own of a
//! build: what they answer is the view's, folded from the journal. A completed build's module goes live through
//! `publish_build`, a deploy of the commit it was built from, which [`SourceTools`](crate::runtime::SourceTools)
//! serves.
//!
//! ```text
//! plan_crate_graph ─ QueryView ─> BuildView ─ prebuilt_crates ─> BuildTools ─ ReadArtifact (trees, manifests) ─> Journal
//! request_build ─ QueryView ─> Reactors ─> BuildView ─ toolchain, base ─> BuildTools ─ Append ─> Journal
//! build_status  ─ QueryView ─> Reactors ─> BuildView ─ BuildSnapshot ──> BuildTools
//! Journal ─ BuildRequested ─> BuildDriver
//! ```

use super::plan::{Planned, Sources, Unread, directory, plan};
use crate::runtime::asked::Asked;
use aethereal_actor::{
    ActorRef, Answered, Anywhere, Beginning, Bytes, Fault, Held, JobId, ProtocolRef, Reply, Sleep, Slept, Turn, actor,
    path,
};
use aethereal_bloomery_build::{BuildCompleted, BuildFailed, BuildRequested};
use aethereal_bloomery_journal::{
    Advanced, Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, Journal, Listen, ReadArtifact,
    ReadEntries, Ref, Seq,
};
use aethereal_bloomery_programs::{BuildQueued, BuildStatus, PlanCrateGraph, RequestBuild, WaitForBuild};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_tree::{Tree, TreePath};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use core::fmt::Display;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};

/// The most bytes reading a tool's input may take: a crate graph, its crates' flags and environments among it.
const INPUT_BYTES: usize = 1 << 20;

/// Default wait duration for `wait_for_build` when `timeout_millis` is omitted (2 minutes).
const DEFAULT_WAIT_MILLIS: u32 = 120_000;

/// Hard ceiling for `wait_for_build` (4 minutes, safely below MCP's 5-minute call deadline).
const MAX_WAIT_MILLIS: u32 = 240_000;

/// Short settle delay when the journal already holds a build's terminal entry and `BuildView` is still folding it.
const VIEW_SETTLE_DELAY_MILLIS: u64 = 25;

/// How many entries each journal scan reads while waiting for a build to end.
const SCAN_PAGE_ENTRIES: u32 = 64;

/// What the tools keep for an ask of `BuildView`: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.querying")]
pub struct Querying {
    call: u64,
}

/// What the tools keep for an append of a request: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.appending")]
pub struct Appending {
    call: u64,
}

/// What the tools keep for a read of a directory or a file a plan needs: which call it answers, and what was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.reading")]
pub struct Reading {
    call: u64,
    wanted: Unread,
}

/// Ask context for scanning journal entries while one or more `wait_for_build` calls are parked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.scanning")]
pub struct Scanning;

/// Job context for a `wait_for_build` timer: either the call's timeout or a short view-settle recheck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.wait_timer")]
pub enum WaitTimer {
    Timeout { call: u64 },
    Recheck { call: u64 },
}

/// What the tools are made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.config")]
pub struct BuildToolsConfig;

/// Whether a `wait_for_build` view query still has an active timeout or is the final query after timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.build_tools.wait_phase")]
enum WaitPhase {
    /// Still within the call's wait budget; `timeout` cancels if the build has settled.
    Checking { timeout: JobId },
    /// The wait budget elapsed; return whatever `BuildView` holds now.
    Finalizing,
}

/// How a parked `wait_for_build` call is waiting to be woken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.build_tools.wait_wake")]
enum WaitWake {
    /// Waiting for the journal to record the build's terminal event.
    Journal,
    /// The journal already recorded the build's end; waiting for a short `BuildView` settle delay.
    Recheck(JobId),
}

/// Where a held call stands.
#[derive(Bound)]
#[kind(name = "bloomery.build_tools.pending")]
enum Pending {
    /// `request_build`, asking `BuildView` for the seeded toolchain and base layer.
    Resolving { held: Held<Called>, request: RequestBuild },
    /// `request_build`, appending its packed batch.
    Requesting { held: Held<Called>, batch: Bytes },
    /// `build_status`, asking `BuildView`.
    Reading { held: Held<Called> },
    /// `wait_for_build`, asking `BuildView` whether `build` has settled (or for its final snapshot on timeout).
    WaitChecking { held: Held<Called>, build: Seq, phase: WaitPhase },
    /// `wait_for_build`, parked until the journal records `build` ended or `timeout` fires.
    Waiting { held: Held<Called>, build: Seq, timeout: JobId, wake: WaitWake },
    /// `plan_crate_graph`, asking `BuildView` for the prebuilt crates.
    Planning { held: Held<Called>, tree: Ref<Tree>, crate_dir: Option<TreePath> },
    /// `plan_crate_graph`, reading the tree as the plan meets it.
    Gathering(Box<Gathering>),
}

/// State held while `plan_crate_graph` reads tree directories and manifests from the journal.
#[derive(Bound)]
#[kind(name = "bloomery.build_tools.gathering")]
struct Gathering {
    held: Held<Called>,
    tree: Ref<Tree>,
    crate_dir: Option<TreePath>,
    prebuilt: Vec<Str>,
    baseline: Option<Ref<Tree>>,
    sources: Sources,
}

/// The tools `plan_crate_graph`, `request_build`, `wait_for_build`, and `build_status`, each held until `BuildView` or
/// the journal answers.
#[derive(Bound)]
#[kind(name = "bloomery.build_tools")]
pub struct BuildTools {
    /// Each call held, by number.
    calls: BTreeMap<u64, Pending>,
    /// The number of the next call.
    next: u64,
    /// The log's head as the journal last told it: an append is made against it, and made again against the head the
    /// journal answers when another writer moved it.
    head: Seq,
    /// Last journal entry inspected for terminal build events while `wait_for_build` calls are parked.
    scan_cursor: Seq,
    /// Whether a `ReadEntries` scan is currently in flight.
    scanning: bool,
    /// Builds whose terminal event (`BuildCompleted` / `BuildFailed`) has already been observed in the journal.
    ended_builds: BTreeSet<Seq>,
}

#[actor(parent = Anywhere, depends(Journal, Reactors))]
impl BuildTools {
    fn begin(_: BuildToolsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;

        Ok(Self {
            calls: BTreeMap::new(),
            next: 0,
            head: Seq::ZERO,
            scan_cursor: Seq::ZERO,
            scanning: false,
            ended_builds: BTreeSet::new(),
        })
    }

    /// Reads the call's input and asks `BuildView`, holding the call until it is answered.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input = turn.read(&call.input);
        match call.tool.as_str() {
            RequestBuild::NAME => {
                let request = match read::<RequestBuild>(input) {
                    Ok(request) => request,
                    Err(why) => return Ok(Reply::Now(Called::Refused(why))),
                };
                if let Err(error) = request.graph.validate() {
                    return Ok(Reply::Now(Called::Refused(text!("the graph cannot be built: {error}"))));
                }
                self.hold(&BuildQuery::Overview { recent: 0 }, |held| Pending::Resolving { held, request }, turn)
            }
            PlanCrateGraph::NAME => {
                let planned = read::<PlanCrateGraph>(input).and_then(|PlanCrateGraph { tree, crate_dir }| {
                    directory(&crate_dir).map(|crate_dir| (tree, crate_dir))
                });
                let (tree, crate_dir) = match planned {
                    Ok(planned) => planned,
                    Err(why) => return Ok(Reply::Now(Called::Refused(why))),
                };
                let query = BuildQuery::Overview { recent: 0 };
                self.hold(&query, |held| Pending::Planning { held, tree, crate_dir }, turn)
            }
            BuildStatus::NAME => match read::<BuildStatus>(input) {
                Ok(BuildStatus { query }) => self.hold(&query, |held| Pending::Reading { held }, turn),
                Err(why) => Ok(Reply::Now(Called::Refused(why))),
            },
            WaitForBuild::NAME => match read::<WaitForBuild>(input) {
                Ok(WaitForBuild { build, timeout_millis }) => self.start_wait(build, timeout_millis, turn),
                Err(why) => Ok(Reply::Now(Called::Refused(why))),
            },
            other => Ok(Reply::Now(Called::Refused(text!("Bloomery's build has no tool named `{other}`")))),
        }
    }

    /// What `BuildView` answered: `build_status`'s output, or the toolchain and base layer `request_build` appends its
    /// request with.
    #[answer]
    fn queried(
        &mut self,
        (answered, Querying { call }): (Answered<ViewQueried>, Querying),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let snapshot = turn.view_answer::<BuildView>(answered);
        match pending {
            Pending::Reading { held } => {
                let called = match snapshot {
                    Ok(snapshot) => Called::output(turn, to_bytes(&snapshot)?),
                    Err(why) => Called::Refused(why),
                };
                turn.answer(held, &called)?;
            }
            Pending::WaitChecking { held, build, phase } => {
                self.finish_wait_check(call, held, build, phase, snapshot, turn)?;
            }
            Pending::Resolving { held, request } => {
                let batch = match snapshot.and_then(|snapshot| requested(&snapshot, request)) {
                    Ok(batch) => batch,
                    Err(why) => {
                        turn.answer(held, &Called::Refused(why))?;
                        return Ok(());
                    }
                };
                let Ok(batch) = turn.put(batch) else {
                    turn.answer(held, &Called::Refused(text!("the engine had no room to hold the request")))?;
                    return Ok(());
                };
                self.append(call, held, batch, turn)?;
            }
            Pending::Planning { held, tree, crate_dir } => {
                let (prebuilt, baseline) = match snapshot {
                    Ok(snapshot) => {
                        let baseline = snapshot.base_tree.or_else(|| snapshot.deployed.map(|deployed| deployed.tree));
                        (snapshot.prebuilt_crates, baseline)
                    }
                    Err(why) => {
                        turn.answer(held, &Called::Refused(why))?;
                        return Ok(());
                    }
                };
                let gathering =
                    Box::new(Gathering { held, tree, crate_dir, prebuilt, baseline, sources: Sources::default() });
                self.plan(call, gathering, turn)?;
            }
            // A call appending its request, parked waiting, or reading the tree asked nothing of the view: left as-is.
            other @ (Pending::Requesting { .. } | Pending::Waiting { .. } | Pending::Gathering(_)) => {
                self.calls.insert(call, other);
            }
        }

        Ok(())
    }

    /// The journal read a directory or a file a plan needs: kept, and the plan made again.
    #[answer]
    fn read(
        &mut self,
        (answered, Reading { call, wanted }): (Answered<ArtifactRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Pending::Gathering(mut gathering)) = self.calls.remove(&call) else {
            return Ok(());
        };
        let kept = match wanted {
            Unread::Tree(reference) => turn
                .artifact::<Tree>(reference.digest(), answered)
                .map(|read| gathering.sources.keep_tree(reference, read)),
            Unread::Blob(reference) => turn
                .artifact::<Blob>(reference.digest(), answered)
                .map(|read| gathering.sources.keep_blob(reference, read)),
        };
        if let Err(why) = kept {
            turn.answer(gathering.held, &Called::Refused(text!("the tree does not read: {why}")))?;
            return Ok(());
        }

        self.plan(call, gathering, turn)
    }

    /// What became of a request's append: answered with its build once committed, made again when another writer moved
    /// the log, and refused otherwise.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending { call }): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, batch) = match self.calls.remove(&call) {
            Some(Pending::Requesting { held, batch }) => (held, batch),
            // Another stage's call is not this answer's: it is left as it stands.
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        let called = match answered {
            Answered::Yes(Appended::Committed { first, head }) => {
                self.head = self.head.max(head);
                Called::output(turn, to_bytes(&BuildQueued { build: first })?)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => {
                self.head = actual;
                return self.append(call, held, batch, turn);
            }
            refused => Called::Refused(text!("the journal did not append the request: {refused:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    /// The journal advanced: if any `wait_for_build` calls are parked, scan new entries for terminal build events.
    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.head = self.head.max(head);
        if self.has_waiters() {
            self.pump_scan(None, turn)?;
        }

        Ok(())
    }

    /// One page of journal entries scanned while waiting for builds to complete or fail.
    #[answer]
    fn scanned(
        &mut self,
        (answered, Scanning): (Answered<EntriesRead>, Scanning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.scanning = false;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return Ok(());
        };
        self.head = self.head.max(head);
        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            return Ok(());
        };
        let mut newly_ended = BTreeSet::new();
        for entry in &page {
            self.scan_cursor = self.scan_cursor.max(entry.seq);
            if let Some(build) = ended_build(entry) {
                self.ended_builds.insert(build);
                newly_ended.insert(build);
            }
        }
        if !newly_ended.is_empty() {
            let ready: Vec<u64> = self
                .calls
                .iter()
                .filter_map(|(&call, pending)| match pending {
                    Pending::Waiting { build, .. } if newly_ended.contains(build) => Some(call),
                    _ => None,
                })
                .collect();
            for call in ready {
                self.recheck_waiter(call, false, turn)?;
            }
        }
        if !page.is_empty() && self.scan_cursor < self.head && self.has_waiters() {
            self.pump_scan(None, turn)?;
        }

        Ok(())
    }

    /// A `wait_for_build` timer elapsed: either the call's timeout or a short view-settle recheck.
    #[answer]
    fn slept(
        &mut self,
        (answered, timer): (Answered<Slept>, WaitTimer),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(_)) {
            return Ok(());
        }
        match timer {
            WaitTimer::Timeout { call } => match self.calls.get_mut(&call) {
                Some(Pending::Waiting { .. }) => self.recheck_waiter(call, true, turn),
                Some(Pending::WaitChecking { phase, .. }) => {
                    *phase = WaitPhase::Finalizing;
                    Ok(())
                }
                _ => Ok(()),
            },
            WaitTimer::Recheck { call } => {
                if matches!(self.calls.get(&call), Some(Pending::Waiting { .. })) {
                    self.recheck_waiter(call, false, turn)?;
                }
                Ok(())
            }
        }
    }
}

impl BuildTools {
    /// Makes the plan `gathering` holds from what it has read: answered with its graph or its refusal, or held while the
    /// journal reads what it needs next.
    fn plan(&mut self, call: u64, gathering: Box<Gathering>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let planned = plan(
            &gathering.sources,
            gathering.tree,
            gathering.crate_dir.as_ref(),
            &gathering.prebuilt,
            gathering.baseline,
        );
        match planned {
            Planned::Graph(graph) => {
                let called = Called::output(turn, to_bytes(&graph)?);
                turn.answer(gathering.held, &called)?;
            }
            Planned::Refused(why) => turn.answer(gathering.held, &Called::Refused(why))?,
            Planned::Read(wanted) => {
                let digest = match wanted {
                    Unread::Tree(reference) => reference.digest(),
                    Unread::Blob(reference) => reference.digest(),
                };
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Reading { call, wanted })?;
                self.calls.insert(call, Pending::Gathering(gathering));
            }
        }

        Ok(())
    }

    /// Asks `BuildView` `query`, and holds the call as `pending` makes it until the view answers.
    fn hold(
        &mut self,
        query: &BuildQuery,
        pending: impl FnOnce(Held<Called>) -> Pending,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let Ok(query) = turn.put(to_bare(query)?) else {
            return Ok(Reply::Now(Called::Refused(text!("the engine had no room to hold the query"))));
        };
        let call = self.next;
        self.next += 1;
        turn.to(path::<Reactors>(())).ask(&QueryView { view: BuildView::NAME, query }, &Querying { call })?;
        let (held, later) = turn.hold();
        self.calls.insert(call, pending(held));

        Ok(Reply::Later(later))
    }

    /// Appends the request `batch` for the call `call` against the head last told, holding `held` until it is.
    fn append(&mut self, call: u64, held: Held<Called>, batch: Bytes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Journal>(()))
            .ask(&Append { expect_head: self.head, batch: batch.clone() }, &Appending { call })?;
        self.calls.insert(call, Pending::Requesting { held, batch });

        Ok(())
    }

    /// Begins a `wait_for_build` call: arms its timeout job and checks `BuildView` immediately so an already-finished
    /// build returns with zero wait.
    fn start_wait(
        &mut self,
        build: Seq,
        timeout_millis: Option<u32>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let wait_millis = timeout_millis.unwrap_or(DEFAULT_WAIT_MILLIS).clamp(1, MAX_WAIT_MILLIS);
        let Ok(query) = turn.put(to_bare(&BuildQuery::Build(build))?) else {
            return Ok(Reply::Now(Called::Refused(text!("the engine had no room to hold the query"))));
        };
        let call = self.next;
        self.next += 1;
        let until = turn.now() + Duration::from_millis(u64::from(wait_millis));
        let Ok(timeout_job) = turn.run(&Sleep { until }, &WaitTimer::Timeout { call }) else {
            return Ok(Reply::Now(Called::Refused(text!("the engine could not arm the build wait timeout"))));
        };
        turn.to(path::<Reactors>(())).ask(&QueryView { view: BuildView::NAME, query }, &Querying { call })?;
        let (held, later) = turn.hold();
        self.calls
            .insert(call, Pending::WaitChecking { held, build, phase: WaitPhase::Checking { timeout: timeout_job } });

        Ok(Reply::Later(later))
    }

    /// Processes a `BuildView` snapshot for a `wait_for_build` check: answers immediately once settled or timed out,
    /// otherwise parks the call until the journal records its end or its deadline fires.
    fn finish_wait_check(
        &mut self,
        call: u64,
        held: Held<Called>,
        build: Seq,
        phase: WaitPhase,
        snapshot: Result<BuildSnapshot, Str>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(why) => {
                if let WaitPhase::Checking { timeout } = phase {
                    turn.cancel(timeout);
                }
                turn.answer(held, &Called::Refused(why))?;
                return Ok(());
            }
        };
        let is_settled = !snapshot.ended.is_empty() || (snapshot.active.is_none() && snapshot.queued.is_empty());
        let timeout = match phase {
            WaitPhase::Finalizing => {
                let called = Called::output(turn, to_bytes(&snapshot)?);
                turn.answer(held, &called)?;
                return Ok(());
            }
            WaitPhase::Checking { timeout } if is_settled => {
                turn.cancel(timeout);
                let called = Called::output(turn, to_bytes(&snapshot)?);
                turn.answer(held, &called)?;
                return Ok(());
            }
            WaitPhase::Checking { timeout } => timeout,
        };
        let wake = if self.ended_builds.contains(&build) {
            let until = turn.now() + Duration::from_millis(VIEW_SETTLE_DELAY_MILLIS);
            turn.run(&Sleep { until }, &WaitTimer::Recheck { call }).map_or(WaitWake::Journal, WaitWake::Recheck)
        } else {
            WaitWake::Journal
        };
        self.calls.insert(call, Pending::Waiting { held, build, timeout, wake });
        if !self.ended_builds.contains(&build) {
            self.pump_scan(Some(build), turn)?;
        }

        Ok(())
    }

    /// Moves a parked `wait_for_build` call back to `WaitChecking` and queries `BuildView` for its latest snapshot.
    fn recheck_waiter(&mut self, call: u64, final_check: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Pending::Waiting { held, build, timeout, wake }) = self.calls.remove(&call) else {
            return Ok(());
        };
        if let WaitWake::Recheck(job) = wake {
            turn.cancel(job);
        }
        let Ok(query) = turn.put(to_bare(&BuildQuery::Build(build))?) else {
            if !final_check {
                turn.cancel(timeout);
            }
            turn.answer(held, &Called::Refused(text!("the engine had no room to hold the query")))?;
            return Ok(());
        };
        turn.to(path::<Reactors>(())).ask(&QueryView { view: BuildView::NAME, query }, &Querying { call })?;
        let phase = if final_check {
            WaitPhase::Finalizing
        } else {
            WaitPhase::Checking { timeout }
        };
        self.calls.insert(call, Pending::WaitChecking { held, build, phase });

        Ok(())
    }

    /// Whether any `wait_for_build` call is currently parked waiting for a build to end.
    fn has_waiters(&self) -> bool {
        self.calls.values().any(|pending| matches!(pending, Pending::Waiting { .. }))
    }

    /// Starts one journal page scan from `scan_cursor` (rewinding to `min_since` when a waiter joins for an earlier
    /// build) if no scan is already in flight.
    fn pump_scan(&mut self, min_since: Option<Seq>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(since) = min_since {
            if self.scan_cursor == Seq::ZERO || since < self.scan_cursor {
                self.scan_cursor = since;
            }
        }
        if self.scanning {
            return Ok(());
        }
        self.scanning = true;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: self.scan_cursor, limit: SCAN_PAGE_ENTRIES }, &Scanning)?;

        Ok(())
    }
}

impl Tool for BuildTools {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json_spec::<PlanCrateGraph>(),
            ToolSheet::json_spec::<RequestBuild>(),
            ToolSheet::json_spec::<WaitForBuild>(),
            ToolSheet::json_spec::<BuildStatus>(),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// The packed batch requesting `request` with the toolchain and base layer `snapshot` names as seeded.
fn requested(snapshot: &BuildSnapshot, request: RequestBuild) -> Result<Vec<u8>, Str> {
    let Some(toolchain) = snapshot.toolchain else {
        return Err(text!("no Sabi toolchain is seeded: start Bloomery with `--sabi.toolchain-dir`"));
    };
    let Some(base) = snapshot.base else {
        return Err(text!(
            "no base layer is seeded: start Bloomery with `--sabi.toolchain-dir` or `--sabi.sysroot-bundle`"
        ));
    };
    let RequestBuild { tree, graph } = request;
    let mut batch = Batch::new();
    let target = graph.target.clone();
    let graph = batch.stage(&graph).map_err(unstaged)?;
    let requested = BuildRequested { target, tree, toolchain, base, graph };
    batch.event(&requested, Cause::Seed).map_err(unstaged)?;

    to_bytes(&batch).map_err(unstaged)
}

/// Why a request did not stage, as text.
fn unstaged(error: impl Display) -> Str {
    text!("the request does not stage: {error}")
}

/// Decodes `bytes` as the input of the tool `T`, or a refusal naming it.
fn read<T: ToolSpec<Input = T> + Plain>(bytes: &[u8]) -> Result<T, Str> {
    from_bytes::<T>(bytes, &mut Budget::new(INPUT_BYTES)).map_err(|fault| text!("the input of `{}`: {fault}", T::NAME))
}

/// The build whose terminal event (`BuildCompleted` or `BuildFailed`) `entry` records, when it records one.
fn ended_build(entry: &Entry) -> Option<Seq> {
    let empty = BTreeMap::new();
    entry
        .dispatch(&empty)
        .on(|completed: BuildCompleted| completed.build)
        .on(|failed: BuildFailed| failed.build)
        .finish()
        .into_handled()
}
