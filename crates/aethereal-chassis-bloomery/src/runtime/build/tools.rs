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

use super::plan::{FallbackTree, PlanBaseline, Planned, Sources, Unread, directory, plan};
use crate::runtime::asked::Asked;
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Held, JobId, Reply, Sleep, Slept, Turn, actor, path};
use aethereal_bloomery_build::{BaseHealth, BuildRequested, SabiEvaluator, SabiOutputSlot};
use aethereal_bloomery_journal::{
    Advanced, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Follower, GetHead, HeadIs, Journal, Landed,
    Lane, Listen, ProjectId, ReadArtifact, Ref, SchemaRead, Seq,
};
use aethereal_bloomery_programs::{
    BuildQueued, BuildStatus, CheckSteeringCadence, EvaluateBuildSteering, PlanCrateGraph, PlanMode, RequestBuild,
    SteeringCadenceChecked, WaitForBuild,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_tree::{Tree, TreePath};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView, StagePinned};
use aethereal_data::{Bound, Digest, Ephemeral, Plain, Str, text, to_bytes};
use aethereal_tools::{Called, tools};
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

/// What the tools keep for an ask of `BuildView`: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.querying")]
pub struct Querying {
    call: u64,
}

/// What the tools keep for an append of a request: nothing, as their lane keeps the call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.appending")]
pub struct Appending;

/// What the tools keep for a `Journal::ReadArtifact` ask: either a plan tree/blob or a Sabi steering artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.reading")]
pub enum Reading {
    Plan { call: u64, wanted: Unread },
    SteerAnalyse { call: u64, result: Ref<Blob> },
    SteerOutput { call: u64, slot: SabiOutputSlot, digest: Digest },
}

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
pub enum WaitPhase {
    /// Still within the call's wait budget; `timeout` cancels if the build has settled.
    Checking { timeout: JobId },
    /// The wait budget elapsed; return whatever `BuildView` holds now.
    Finalizing,
}

/// How a parked `wait_for_build` call is waiting to be woken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.build_tools.wait_wake")]
pub enum WaitWake {
    /// Waiting for the journal to record the build's terminal event.
    Journal,
    /// The journal already recorded the build's end; waiting for a short `BuildView` settle delay.
    Recheck(JobId),
}

/// Where a held call stands.
#[derive(Bound)]
#[kind(name = "bloomery.build_tools.pending")]
pub enum Pending {
    /// `request_build`, asking `BuildView` for the seeded toolchain and base layer.
    Resolving { held: Held<Called>, request: RequestBuild },
    /// `build_status`, asking `BuildView`.
    Reading { held: Held<Called> },
    /// `wait_for_build`, asking `BuildView` whether `build` has settled (or for its final snapshot on timeout).
    WaitChecking { held: Held<Called>, build: Seq, phase: WaitPhase },
    /// `wait_for_build`, parked until the journal records `build` ended or `timeout` fires.
    Waiting { held: Held<Called>, build: Seq, timeout: JobId, wake: WaitWake },
    /// `plan_crate_graph`, asking `BuildView` for the prebuilt crates.
    Planning { held: Held<Called>, tree: Ref<Tree>, crate_dir: Option<TreePath>, mode: PlanMode },
    /// `plan_crate_graph`, reading the tree as the plan meets it.
    Gathering(Box<Gathering>),
    /// `evaluate_build_steering`, reading `BuildStage::Analyse` Sabi outputs from the journal.
    LoadingSteerArtifacts { held: Held<Called>, request: EvaluateBuildSteering },
}

impl Pending {
    pub const fn steer_build_seq(&self) -> Option<Seq> {
        match self {
            Self::LoadingSteerArtifacts { request, .. } => Some(request.build),
            _ => None,
        }
    }
}

/// State held while `plan_crate_graph` reads tree directories and manifests from the journal.
#[derive(Bound)]
#[kind(name = "bloomery.build_tools.gathering")]
pub struct Gathering {
    held: Held<Called>,
    tree: Ref<Tree>,
    crate_dir: Option<TreePath>,
    mode: PlanMode,
    prebuilt: Vec<Str>,
    baseline: PlanBaseline,
    base_health: BaseHealth,
    sources: Sources,
}

/// The tools `plan_crate_graph`, `request_build`, `wait_for_build`, and `build_status`, each held until `BuildView` or
/// the journal answers.
#[derive(Bound)]
#[kind(name = "bloomery.build_tools")]
pub struct BuildTools {
    /// Each call held, by number.
    pub calls: BTreeMap<u64, Pending>,
    /// The number of the next call.
    next: u64,
    /// The requests on their way into the journal, each with the call it answers once it lands, and the log's head as
    /// the journal last told it.
    lane: Lane<Held<Called>>,
    /// Journal follower tracking Sabi analysis outputs, pinned stages, and workspace steering cadence.
    pub follower: Follower,
    /// Host Sabi Cost + Attention evaluator for `check_steering_cadence` and `evaluate_build_steering`.
    pub sabi: Ephemeral<SabiEvaluator>,
    /// Pinned stage kinds folded from the journal for resolving optional build stage targets.
    pub stage_pins: Ephemeral<BTreeMap<ProjectId, StagePinned>>,
    /// Calls waiting for `follower` to fold their build's `Analyse` step before loading artifacts.
    pub analyses_awaited: Vec<u64>,
    /// Builds whose terminal event (`BuildCompleted` / `BuildFailed`) has already been observed in the journal.
    pub ended_builds: BTreeSet<Seq>,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Journal, Reactors))]
impl BuildTools {
    fn begin(_: BuildToolsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask_bare(&GetHead)?;

        Ok(Self {
            calls: BTreeMap::new(),
            next: 0,
            lane: Lane::default(),
            follower: Follower::default(),
            sabi: Ephemeral::default(),
            stage_pins: Ephemeral::default(),
            analyses_awaited: Vec::new(),
            ended_builds: BTreeSet::new(),
        })
    }

    /// Reads Bloomery's active Sabi Attention steering cadence (`per-edit`, `per-compile`, or `pre-pr`).
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn check_steering_cadence(&self, _: CheckSteeringCadence) -> SteeringCadenceChecked {
        self.steering_cadence_checked()
    }

    /// Evaluates Sabi Cost and Attention outputs from a completed build without queuing a patch.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn evaluate_build_steering(
        &mut self,
        request: EvaluateBuildSteering,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let call = self.next;
        self.next = self.next.wrapping_add(1);
        let (held, later) = turn.hold();
        let build = request.build;
        self.begin_steer_artifact_load(call, build, Pending::LoadingSteerArtifacts { held, request }, turn)?;

        Ok(Reply::Later(later))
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
                self.lane.push(batch, held);
                self.pump(turn)?;
            }
            Pending::Planning { held, tree, crate_dir, mode } => {
                let (prebuilt, baseline, base_health) = match snapshot {
                    Ok(snapshot) => {
                        let fallback_tree =
                            snapshot.base_tree.or_else(|| snapshot.deployed.map(|deployed| deployed.tree));
                        let baseline = if snapshot.base_crate_digests.is_empty() {
                            fallback_tree.map_or(PlanBaseline::None, PlanBaseline::Tree)
                        } else {
                            let crates =
                                snapshot.base_crate_digests.into_iter().map(|entry| (entry.path, entry.tree)).collect();
                            let fallback = fallback_tree.map_or(FallbackTree::None, FallbackTree::Tree);
                            PlanBaseline::CrateDigests { crates, fallback }
                        };
                        (snapshot.prebuilt_crates, baseline, snapshot.base_health)
                    }
                    Err(why) => {
                        turn.answer(held, &Called::Refused(why))?;
                        return Ok(());
                    }
                };
                let gathering = Box::new(Gathering {
                    held,
                    tree,
                    crate_dir,
                    mode,
                    prebuilt,
                    baseline,
                    base_health,
                    sources: Sources::default(),
                });
                self.plan(call, gathering, turn)?;
            }
            // A call parked waiting or reading the tree asked nothing of the view: left as-is.
            other @ (Pending::Waiting { .. } | Pending::Gathering(_) | Pending::LoadingSteerArtifacts { .. }) => {
                self.calls.insert(call, other);
            }
        }

        Ok(())
    }

    /// The journal read a directory or a file a plan needs: kept, and the plan made again.
    #[answer]
    fn read(
        &mut self,
        (answered, reading): (Answered<ArtifactRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Reading::Plan { call, wanted } = reading else {
            return self.handle_steer_artifact_read((answered, reading), turn);
        };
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

    /// What became of a request's append: answered with its build once committed, sent again when another writer moved
    /// the log, and refused otherwise.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(_) => Appended::Failed,
        };
        match self.lane.landed(appended) {
            Landed::Committed { commit: held, first } => {
                let called = Called::output(turn, to_bytes(&BuildQueued { build: first })?);
                turn.answer(held, &called)?;
            }
            Landed::Refused { commit: held, appended } => {
                let why = text!("the journal did not append the request: {appended:?}");
                turn.answer(held, &Called::Refused(why))?;
            }
            Landed::Retried | Landed::Unasked => {}
        }

        self.pump(turn)
    }

    /// The journal advanced: if any `wait_for_build` calls are parked, scan new entries for terminal build events.
    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.lane.advanced(head);
        self.follower.advanced(head);
        self.follow(turn)
    }

    #[answer]
    fn on_follow_head(&mut self, answered: Answered<HeadIs>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.head_is(&answered);
        self.handle_follow_read(read, turn)
    }

    #[answer]
    fn on_follow_entries(&mut self, answered: Answered<EntriesRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.entries_read(&answered, |entries| turn.read(entries));
        self.handle_follow_read(read, turn)
    }

    #[answer]
    fn on_follow_schema(&mut self, answered: Answered<SchemaRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.schema_read(answered);
        self.handle_follow_read(read, turn)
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

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn plan_crate_graph(&mut self, input: PlanCrateGraph, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let PlanCrateGraph { tree, crate_dir, mode } = input;
        let crate_dir = match directory(&crate_dir) {
            Ok(crate_dir) => crate_dir,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };
        let query = BuildQuery::Overview { recent: 0 };
        self.hold(&query, |held| Pending::Planning { held, tree, crate_dir, mode }, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn request_build(&mut self, request: RequestBuild, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if let Err(error) = request.graph.validate() {
            return Ok(Reply::Now(Called::Refused(text!("the graph cannot be built: {error}"))));
        }
        self.hold(&BuildQuery::Overview { recent: 0 }, |held| Pending::Resolving { held, request }, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn wait_for_build(&mut self, input: WaitForBuild, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let WaitForBuild { build, timeout_millis } = input;
        self.start_wait(build, timeout_millis, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn build_status(&mut self, input: BuildStatus, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.hold(&input.query, |held| Pending::Reading { held }, turn)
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
            &gathering.mode,
            &gathering.prebuilt,
            &gathering.baseline,
            &gathering.base_health,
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
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Reading::Plan { call, wanted })?;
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

    /// Sends the lane's next append, when one waits and none is out.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &Appending)?;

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
            self.follow(turn)?;
        }

        Ok(())
    }

    /// Moves a parked `wait_for_build` call back to `WaitChecking` and queries `BuildView` for its latest snapshot.
    pub fn recheck_waiter(&mut self, call: u64, final_check: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
