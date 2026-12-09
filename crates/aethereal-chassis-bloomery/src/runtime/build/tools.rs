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
use aethereal_actor::{ActorRef, Answered, Anywhere, Bytes, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_build::BuildRequested;
use aethereal_bloomery_journal::{Append, Appended, ArtifactRead, Batch, Blob, Cause, Journal, ReadArtifact, Ref, Seq};
use aethereal_bloomery_programs::{BuildQueued, BuildStatus, PlanCrateGraph, RequestBuild};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_tree::{Tree, TreePath};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use core::fmt::Display;
use std::collections::BTreeMap;

/// The most bytes reading a tool's input may take: a crate graph, its crates' flags and environments among it.
const INPUT_BYTES: usize = 1 << 20;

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

/// What the tools are made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.config")]
pub struct BuildToolsConfig;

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
    /// `plan_crate_graph`, asking `BuildView` for the prebuilt crates.
    Planning { held: Held<Called>, tree: Ref<Tree>, crate_dir: Option<TreePath> },
    /// `plan_crate_graph`, reading the tree as the plan meets it.
    Gathering { held: Held<Called>, tree: Ref<Tree>, crate_dir: Option<TreePath>, prebuilt: Vec<Str>, sources: Sources },
}

/// The tools `plan_crate_graph`, `request_build`, and `build_status`, each held until `BuildView` or the journal
/// answers.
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
}

#[actor(parent = Anywhere, depends(Journal, Reactors))]
impl BuildTools {
    fn begin(_: BuildToolsConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0, head: Seq::ZERO })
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
                let prebuilt = match snapshot {
                    Ok(snapshot) => snapshot.prebuilt_crates,
                    Err(why) => {
                        turn.answer(held, &Called::Refused(why))?;
                        return Ok(());
                    }
                };
                let gathering = Pending::Gathering { held, tree, crate_dir, prebuilt, sources: Sources::default() };
                self.plan(call, gathering, turn)?;
            }
            // A call appending its request or reading the tree asked nothing of the view: it is left as it stands.
            other @ (Pending::Requesting { .. } | Pending::Gathering { .. }) => {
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
        let Some(Pending::Gathering { held, tree, crate_dir, prebuilt, mut sources }) = self.calls.remove(&call) else {
            return Ok(());
        };
        let kept = match wanted {
            Unread::Tree(reference) => {
                turn.artifact::<Tree>(reference.digest(), answered).map(|read| sources.keep_tree(reference, read))
            }
            Unread::Blob(reference) => {
                turn.artifact::<Blob>(reference.digest(), answered).map(|read| sources.keep_blob(reference, read))
            }
        };
        if let Err(why) = kept {
            turn.answer(held, &Called::Refused(text!("the tree does not read: {why}")))?;
            return Ok(());
        }

        self.plan(call, Pending::Gathering { held, tree, crate_dir, prebuilt, sources }, turn)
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
}

impl BuildTools {
    /// Makes the plan `gathering` holds from what it has read: answered with its graph or its refusal, or held while the
    /// journal reads what it needs next.
    fn plan(&mut self, call: u64, gathering: Pending, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Pending::Gathering { held, tree, crate_dir, prebuilt, sources } = gathering else {
            return Ok(());
        };
        match plan(&sources, tree, crate_dir.as_ref(), &prebuilt) {
            Planned::Graph(graph) => {
                let called = Called::output(turn, to_bytes(&graph)?);
                turn.answer(held, &called)?;
            }
            Planned::Refused(why) => turn.answer(held, &Called::Refused(why))?,
            Planned::Read(wanted) => {
                let digest = match wanted {
                    Unread::Tree(reference) => reference.digest(),
                    Unread::Blob(reference) => reference.digest(),
                };
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Reading { call, wanted })?;
                self.calls.insert(call, Pending::Gathering { held, tree, crate_dir, prebuilt, sources });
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
}

impl Tool for BuildTools {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json_spec::<PlanCrateGraph>(),
            ToolSheet::json_spec::<RequestBuild>(),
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
