//! [`BuildTools`]: the engine's `request_build`, `build_status`, and `publish_build`, served over the journal,
//! `BuildView`, and the library (ADR-0054, ADR-0071).
//!
//! `request_build` asks `BuildView` which toolchain and base layer are seeded, stages the crate graph it is handed, and
//! appends one [`BuildRequested`] of it, which the build driver follows; it answers the position of that request, which
//! names the build. `build_status` asks `BuildView` and answers its snapshot. `publish_build` asks `BuildView` for the
//! module a completed build linked, reads its blob from the journal, and asks the library to publish it as one
//! group ([`PublishBytes`]): the head of every kind it makes, onto which the live actors of those kinds move. A build's
//! module stays in the journal, named by its digest, so publishing an earlier build is a rollback to it. The tools keep
//! nothing of their own of a build: what they answer is the view's, folded from the journal, and the library's.
//!
//! ```text
//! request_build ─ QueryView ─> Reactors ─> BuildView ─ toolchain, base ─> BuildTools ─ Append ─> Journal
//! build_status  ─ QueryView ─> Reactors ─> BuildView ─ BuildSnapshot ──> BuildTools
//! publish_build ─ QueryView ─> Reactors ─> BuildView ─ wasm ─> BuildTools ─ ReadArtifact ─> Journal
//!                                          BuildTools ─ PublishBytes ─> Library ─ BytesPublished ─> BuildTools
//! Journal ─ BuildRequested ─> BuildDriver
//! ```

use aethereal_actor::{ActorRef, Answered, Anywhere, Bytes, Fault, Held, Level, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_build::{BuildRequested, BuildStatus as Standing};
use aethereal_bloomery_journal::{Append, Appended, ArtifactRead, Batch, Blob, Cause, Journal, ReadArtifact, Ref, Seq};
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_programs::{BuildPublished, BuildQueued, BuildStatus, PublishBuild, RequestBuild};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, from_bare, to_bare};
use aethereal_bloomery_views::{BuildEntry, BuildQuery, BuildSnapshot, BuildView};
use aethereal_data::{Bound, Budget, KindId, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_library::{BytesPublished, Holder, Library, MadeModule, PublishBytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use core::fmt::{Display, Write as _};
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

/// What the tools keep for a read of a build's module: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.fetching")]
pub struct Fetching {
    call: u64,
}

/// What the tools keep for a publish of a build's module: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.publishing")]
pub struct Publishing {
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
    /// `publish_build`, asking `BuildView` how `build` stands.
    Locating { held: Held<Called>, build: Seq },
    /// `publish_build`, reading the module `wasm` that `build` linked from the journal.
    Fetching { held: Held<Called>, build: Seq, wasm: Ref<Blob> },
    /// `publish_build`, asking the library to publish the module.
    Publishing { held: Held<Called>, build: Seq, wasm: Ref<Blob> },
}

/// The tools `request_build`, `build_status`, and `publish_build`, each held until `BuildView`, the journal, or the
/// library answers.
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

#[actor(parent = Anywhere, depends(Journal, Reactors, Library))]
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
            PublishBuild::NAME => match read::<PublishBuild>(input) {
                Ok(PublishBuild { build }) => {
                    self.hold(BuildQuery::Build(build), |held| Pending::Locating { held, build }, turn)
                }
                Err(why) => Ok(Reply::Now(Called::Refused(why))),
            },
            other => Ok(Reply::Now(Called::Refused(text!("Bloomery's build has no tool named `{other}`")))),
        }
    }

    /// What `BuildView` answered: `build_status`'s output, the toolchain and base layer `request_build` appends its
    /// request with, or the module `publish_build` reads, once its build completed.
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
            Pending::Locating { held, build } => {
                let wasm = match snapshot.and_then(|snapshot| linked(&snapshot, build)) {
                    Ok(wasm) => wasm,
                    Err(why) => {
                        turn.answer(held, &Called::Refused(why))?;
                        return Ok(());
                    }
                };
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: wasm.digest() }, &Fetching { call })?;
                self.calls.insert(call, Pending::Fetching { held, build, wasm });
            }
            // A call appending its request, or reading or publishing a module, asked nothing of the view: it is left
            // as it stands.
            other @ (Pending::Requesting { .. } | Pending::Fetching { .. } | Pending::Publishing { .. }) => {
                self.calls.insert(call, other);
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

    /// The journal read a build's module: it is asked of the library as a group of one, or the call refused when the
    /// journal keeps no blob of it.
    #[answer]
    fn fetched(
        &mut self,
        (answered, Fetching { call }): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, build, wasm) = match self.calls.remove(&call) {
            Some(Pending::Fetching { held, build, wasm }) => (held, build, wasm),
            // Another stage's call is not this answer's: it is left as it stands.
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        let module = match module(answered, wasm, turn) {
            Ok(module) => module,
            Err(why) => {
                turn.answer(held, &Called::Refused(text!("build {}'s module: {why}", build.value())))?;
                return Ok(());
            }
        };
        let Ok(module) = turn.put(module) else {
            turn.answer(held, &Called::Refused(text!("the engine had no room to hold the module")))?;
            return Ok(());
        };
        turn.to(path::<Library>(())).ask(&PublishBytes { modules: vec![module] }, &Publishing { call })?;
        self.calls.insert(call, Pending::Publishing { held, build, wasm });

        Ok(())
    }

    /// The library published a build's module, or refused it: answered with the kinds it made the head of, or why.
    #[answer]
    fn published(
        &mut self,
        (answered, Publishing { call }): (Answered<BytesPublished>, Publishing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, build, wasm) = match self.calls.remove(&call) {
            Some(Pending::Publishing { held, build, wasm }) => (held, build, wasm),
            // Another stage's call is not this answer's: it is left as it stands.
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        let called = match published(answered, turn) {
            Ok((publish, kinds)) => {
                let published = BuildPublished { build, wasm, publish, kinds };
                turn.log(Level::Info, format_args!("build published build={} publish={publish}", build.value()));
                Called::output(turn, to_bytes(&published)?)
            }
            Err(why) => Called::Refused(text!("the library did not publish build {}'s module: {why}", build.value())),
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
        vec![
            ToolSheet::json_spec::<RequestBuild>(),
            ToolSheet::json_spec::<BuildStatus>(),
            ToolSheet::json_spec::<PublishBuild>(),
        ]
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

/// The module `build` linked, as `snapshot`, `BuildView`'s answer of it alone, tells: or why there is none to publish.
pub(super) fn linked(snapshot: &BuildSnapshot, build: Seq) -> Result<Ref<Blob>, Str> {
    let number = build.value();
    if snapshot.active.as_ref().is_some_and(|entry| entry.build == build) {
        return Err(text!("build {number} is still running: publish it once `build_status` shows it completed"));
    }
    if snapshot.queued.iter().any(|entry| entry.build == build) {
        return Err(text!("build {number} is queued: publish it once `build_status` shows it completed"));
    }
    let Some(BuildEntry { record, .. }) = snapshot.ended.iter().find(|entry| entry.build == build) else {
        return Err(text!("no build was requested at {number}"));
    };

    match &record.status {
        Standing::Completed { wasm, .. } => Ok(*wasm),
        Standing::Failed { failed_crate, detail, .. } => Err(text!(
            "build {number} failed on `{failed_crate}`, so it linked no module: {detail}; `build_status` holds its \
             diagnostics"
        )),
        Standing::Running => Err(text!("build {number} is still running")),
    }
}

/// The bytes of the blob `wasm`, as the journal's answer, `answered`, reads: or why it is none.
fn module<A>(answered: Answered<ArtifactRead>, wasm: Ref<Blob>, turn: &mut Turn<'_, A>) -> Result<Vec<u8>, Str> {
    let digest = wasm.digest();
    let (kind_id, payload) = match answered {
        Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) => (kind_id, payload),
        Answered::Yes(ArtifactRead::Missing) => return Err(text!("the journal keeps no blob {digest}")),
        Answered::Yes(ArtifactRead::Corrupt) => return Err(text!("the journal's blob {digest} is corrupt")),
        Answered::Yes(ArtifactRead::Failed) => return Err(text!("the journal could not read the blob {digest}")),
        Answered::No(why) => return Err(text!("the journal did not answer a read of {digest}: {why:?}")),
    };

    // A reference names a blob only as it was written: an artifact of another kind under its digest is no module.
    if kind_id != KindId::of::<Blob>() {
        return Err(text!("the journal's artifact {digest} is no blob"));
    }
    let Blob(module) = unpack::<Blob>(turn.read(&payload))
        .map_err(|error| text!("the journal's blob {digest} does not read: {error}"))?;

    Ok(module)
}

/// The number of the publish the library answered, and each kind the module, the group's one, made the head of: or
/// why it was not published, each holder named when live actors kept it from being.
fn published<A>(answered: Answered<BytesPublished>, turn: &mut Turn<'_, A>) -> Result<(u64, Vec<KindName>), Str> {
    let published = match answered {
        Answered::Yes(published) => published,
        Answered::No(why) => return Err(text!("the library did not answer: {why:?}")),
    };

    match published {
        BytesPublished::Published { publish, made } => {
            let made = unpack::<Vec<MadeModule>>(turn.read(&made))
                .map_err(|error| text!("what it made does not read: {error}"))?;
            let kinds = made.into_iter().flat_map(|MadeModule { kinds, .. }| kinds).collect();
            Ok((publish, kinds))
        }
        BytesPublished::Unfit { .. } => Err(text!("it is no module this engine runs; the library's log says why")),
        BytesPublished::MakesNothing { .. } => Err(text!("it makes no actor kind")),
        BytesPublished::Twice { kind } => Err(text!("it makes the kind `{kind}` twice")),
        BytesPublished::Dependents { holders } => {
            let holders = unpack::<Vec<Holder>>(turn.read(&holders))
                .map_err(|error| text!("the actors that kept it do not read: {error}"))?;
            Err(dependents(&holders))
        }
        BytesPublished::Refused => Err(text!("the engine refused it; the library's log says why")),
        BytesPublished::Nothing => Err(text!("no module was sent")),
        BytesPublished::Unopened => Err(text!("the library is still publishing `Code` as the program starts")),
    }
}

/// Why `holders` kept a module from being published, each named with the kinds it relies on that the module drops.
fn dependents(holders: &[Holder]) -> Str {
    let mut why = String::from("live actors outside it rely on kinds it drops:");
    for Holder { path, kinds } in holders {
        let _ = write!(why, " `{path}` on {kinds:?};");
    }
    why.push_str(" publish a module that keeps those kinds, or end those actors first");

    Str::from_owned(why)
}
