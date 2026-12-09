//! [`BuildTools`]: the engine's `request_build` and `build_status`, served over the journal and `BuildView` (ADR-0071).
//!
//! `request_build` asks `BuildView` which toolchain and base layer are seeded, stages the crate graph it is handed, and
//! appends one [`BuildRequested`] of it, which the build driver follows; it answers the position of that request, which
//! names the build. `build_status` asks `BuildView` and answers its snapshot. The tools keep nothing of their own of a
//! build: what they answer is the view's, folded from the journal.
//!
//! ```text
//! request_build ─ QueryView ─> Reactors ─> BuildView ─ toolchain, base ─> BuildTools ─ Append ─> Journal
//! build_status  ─ QueryView ─> Reactors ─> BuildView ─ BuildSnapshot ──> BuildTools
//! Journal ─ BuildRequested ─> BuildDriver
//! ```

use aethereal_actor::{ActorRef, Answered, Anywhere, Bytes, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_build::BuildRequested;
use aethereal_bloomery_journal::framing::BYTES_PER_WRITTEN;
use aethereal_bloomery_journal::{Append, Appended, Batch, Cause, Journal, Seq};
use aethereal_bloomery_programs::{BuildQueued, BuildStatus, RequestBuild};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView};
use aethereal_data::{
    Bare, Bound, Budget, Decode, DecodeError, Encode, EncodeError, KindId, Plain, Reader, Str, Writer, from_bytes,
    text, to_bytes,
};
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
}

/// The tools `request_build` and `build_status`, each held until `BuildView` or the journal answers.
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
                self.hold(BuildQuery::Overview { recent: 0 }, |held| Pending::Resolving { held, request }, turn)
            }
            BuildStatus::NAME => match read::<BuildStatus>(input) {
                Ok(BuildStatus { query }) => self.hold(query, |held| Pending::Reading { held }, turn),
                Err(why) => Ok(Reply::Now(Called::Refused(why))),
            },
            other => Ok(Reply::Now(Called::Refused(text!("Bloomery's build has no tool named `{other}`")))),
        }
    }

    /// What `BuildView` answered: `build_status`'s output, or the toolchain and base layer `request_build` appends
    /// its request with.
    #[answer]
    fn queried(
        &mut self,
        (answered, Querying { call }): (Answered<ViewQueried>, Querying),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let snapshot = snapshot(answered, turn);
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
            // A call appending its request asked nothing of the view: it is left as it stands.
            requesting @ Pending::Requesting { .. } => {
                self.calls.insert(call, requesting);
            }
        }

        Ok(())
    }

    /// What became of a request's append: answered with its build once committed, made again when another writer moved
    /// the log, and refused otherwise.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending { call }): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Pending::Requesting { held, batch }) = self.calls.remove(&call) else {
            return Ok(());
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
    /// Asks `BuildView` `query`, and holds the call as `pending` makes it until the view answers.
    fn hold(
        &mut self,
        query: BuildQuery,
        pending: impl FnOnce(Held<Called>) -> Pending,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let Ok(query) = turn.put(to_bare(&query)?) else {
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
        vec![ToolSheet::json_spec::<RequestBuild>(), ToolSheet::json_spec::<BuildStatus>()]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// The snapshot `BuildView` answered, or why there is none.
fn snapshot<A>(answered: Answered<ViewQueried>, turn: &mut Turn<'_, A>) -> Result<BuildSnapshot, Str> {
    match answered {
        Answered::Yes(ViewQueried::Answer { kind_id, payload, .. }) if kind_id == KindId::of::<BuildSnapshot>() => {
            from_bare::<BuildSnapshot>(turn.read(&payload)).map_err(|error| text!("BuildView's answer: {error}"))
        }
        // A view deployed under BuildView's name from another layout of its answer is not read as this one.
        Answered::Yes(ViewQueried::Answer { .. }) => Err(text!("BuildView answered in another layout")),
        Answered::Yes(ViewQueried::Fault { detail }) => Err(text!("BuildView refused: {}", turn.read_utf8(&detail))),
        Answered::Yes(ViewQueried::NotDeployed) => Err(text!("BuildView is not deployed in the active reactor set")),
        Answered::Yes(ViewQueried::Faulted) => Err(text!("BuildView faulted")),
        Answered::No(why) => Err(text!("BuildView did not answer: {why:?}")),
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

/// The bare bytes of `value`, as a view's query crosses into its module.
fn to_bare<T: Encode<Bare>>(value: &T) -> Result<Vec<u8>, EncodeError> {
    let mut out = Writer::<Bare>::new(());
    value.encode(&mut out)?;

    Ok(out.into_bytes())
}

/// The `T` the bare bytes `bytes` hold in full, as a view's answer crosses out of its module.
fn from_bare<T: Decode<Bare>>(bytes: &[u8]) -> Result<T, DecodeError> {
    let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));
    let mut reader = Reader::<Bare>::new(bytes, &mut budget, ());
    let value = T::decode(&mut reader)?;
    let trailing = reader.input().len();
    if trailing != 0 {
        return Err(DecodeError::TrailingBytes { count: trailing });
    }

    Ok(value)
}
