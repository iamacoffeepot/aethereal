//! Live reactor/view introspection and hot-deploy tools (`inspect_reactors`, `deploy_reactors`) served by
//! [`ReactorTools`].

#[cfg(test)]
mod tests;

use crate::runtime::placing::{Place, Reached};
use crate::runtime::release::{ACTIVE_REACTORS, RELEASE_HEAD, TREE_PROGRAMS_KEY};
use crate::runtime::source::linked_build;
use aethereal_actor::{Answered, Anywhere, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Heads, Journal, ReadArtifact, Ref, Seq,
};
use aethereal_bloomery_llm::ProgramBundleUpgraded;
use aethereal_bloomery_program::{ManifestError as ProgramManifestError, read_manifest, unpack};
pub use aethereal_bloomery_programs::{DeployReactors, InspectReactorsTool, ReactorsDeployed};
use aethereal_bloomery_reactor::{
    DescribeReactorBundle, DescribeViewBundle, InspectReactors, ManifestError as ReactorManifestError, QueryView,
    ReactorBundleDescribed, ReactorBundleManifest, ReactorName, ReactorRef, ReactorSet, Reactors, ReactorsSnapshot,
    View, ViewBundleDescribed, ViewBundleManifest, ViewName, ViewQueried, ViewRef, read_reactor_manifest,
    read_view_manifest, to_bare,
};
use aethereal_bloomery_views::{
    BuildQuery, BuildSnapshot, BuildView, GenesisQuery, GenesisSnapshot, GenesisView, Release,
};
use aethereal_data::{Bound, Budget, FixedStr, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Called, tools};
use std::collections::BTreeMap;

/// Maximum input bytes decoded for reactor management tool calls.
const INPUT_BYTES: usize = 4096;

/// Maximum bytes decoded for a view or reactor manifest returned by `Reactors`.
const MANIFEST_BYTES: usize = 1 << 20;

/// Configuration for [`ReactorTools`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools_config")]
pub struct ReactorToolsConfig;

/// Ask context for `Reactors::InspectReactors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.inspecting")]
pub enum Inspecting {
    /// Direct `inspect_reactors` tool call.
    ToolCall { call: u64 },
    /// Reading live `ReactorSet` ref during `deploy_reactors`.
    DeployLiveSet { call: u64 },
}

/// Ask context for `Reactors::QueryView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.querying_view")]
pub enum QueryingView {
    /// Resolving completed build `.wasm` refs from `BuildView`.
    Builds { call: u64 },
    /// Reading active `Release` ref from `GenesisView`.
    Genesis { call: u64 },
}

/// Ask context for `deploy_reactors` validating a view bundle manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.describing_views")]
pub struct DescribingViews {
    call: u64,
}

/// Ask context for `deploy_reactors` validating a reactor bundle manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.describing_reactors")]
pub struct DescribingReactors {
    call: u64,
}

/// Ask context for `deploy_reactors` reading an artifact from `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.reading_artifact")]
pub struct ReadingArtifact {
    call: u64,
    which: ArtifactSlot,
}

/// Which artifact a `Journal::ReadArtifact` fetch is loading for `deploy_reactors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.artifact_slot")]
pub enum ArtifactSlot {
    ProgramsBlob,
    ReactorSet,
    Release,
}

/// Ask context for `deploy_reactors` reading the log on to its head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.following")]
pub struct Following {
    call: u64,
}

/// Ask context for `deploy_reactors` committing its atomic `Journal::Append`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor_tools.appending")]
pub struct AppendingDeploy {
    call: u64,
}

/// In-flight state for one `deploy_reactors` call.
#[derive(Bound)]
struct PendingDeploy {
    held: Held<Called>,
    request: DeployReactors,
    views_blob: Option<Ref<Blob>>,
    reactors_blob: Option<Ref<Blob>>,
    programs_blob: Option<Ref<Blob>>,
    views_names: Vec<ViewName>,
    reactors_names: Vec<ReactorName>,
    /// Where the heads it moves point, which its batch is appended at.
    place: Place,
    /// The set and the release its batch is made from.
    live_set_ref: Option<Ref<ReactorSet>>,
    release_ref: Option<Ref<Release>>,
    current_set: Option<ReactorSet>,
    current_release: Option<Release>,
    staged_batch: Option<ReactorBatchApplied>,
}

/// Result of inspecting a `.wasm` module for an optional Bloomery custom section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SectionInspection<T> {
    /// The module does not carry this custom section.
    Absent,
    /// The module carries this custom section and it validated cleanly.
    Present(T),
}

/// Validated `bloomery.views` bundle to merge into [`ReactorSet`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(crate) struct ValidatedViewsBundle {
    pub bundle: Ref<Blob>,
    pub names: Vec<ViewName>,
}

/// Validated `bloomery.reactors` bundle to merge into [`ReactorSet`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(crate) struct ValidatedReactorsBundle {
    pub bundle: Ref<Blob>,
    pub names: Vec<ReactorName>,
}

/// Validated view, reactor, and program bundles to merge into [`ACTIVE_REACTORS`] and [`RELEASE_HEAD`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub(crate) struct ReactorDeployUpdates {
    pub views: Vec<ValidatedViewsBundle>,
    pub reactors: Vec<ValidatedReactorsBundle>,
    pub programs: Vec<Ref<Blob>>,
}

impl ReactorDeployUpdates {
    /// Whether no view, reactor, or program bundles are scheduled for deployment.
    pub const fn is_empty(&self) -> bool {
        self.views.is_empty() && self.reactors.is_empty() && self.programs.is_empty()
    }

    /// Whether [`ACTIVE_REACTORS`] (`ReactorSet`) needs to be updated.
    pub const fn updates_reactor_set(&self) -> bool {
        !self.views.is_empty() || !self.reactors.is_empty()
    }
}

/// Existing [`Release`] at [`RELEASE_HEAD`], if one has been committed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub(crate) enum CurrentRelease {
    #[default]
    Absent,
    Present(Release),
}

/// Whether [`ACTIVE_REACTORS`] was updated by a deploy batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(crate) enum ReactorSetOutcome {
    Unchanged,
    Updated(Ref<ReactorSet>),
}

impl ReactorSetOutcome {
    const fn into_option(self) -> Option<Ref<ReactorSet>> {
        match self {
            Self::Unchanged => None,
            Self::Updated(reference) => Some(reference),
        }
    }
}

/// Whether [`RELEASE_HEAD`] was updated by a deploy batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(crate) enum ReleaseOutcome {
    Unchanged,
    Updated(Ref<Release>),
}

impl ReleaseOutcome {
    const fn into_option(self) -> Option<Ref<Release>> {
        match self {
            Self::Unchanged => None,
            Self::Updated(reference) => Some(reference),
        }
    }
}

/// What [`append_reactor_deploy_updates`] staged and appended to a [`Batch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(crate) struct ReactorBatchApplied {
    pub reactors_set: ReactorSetOutcome,
    pub release: ReleaseOutcome,
    pub programs_updated: bool,
}

/// Toolbox worker serving `inspect_reactors` and `deploy_reactors`.
#[derive(Bound)]
#[kind(name = "bloomery.reactor_tools")]
pub struct ReactorTools {
    inspections: BTreeMap<u64, Held<Called>>,
    deploys: BTreeMap<u64, PendingDeploy>,
    next: u64,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Journal, Reactors))]
impl ReactorTools {
    fn begin(_: ReactorToolsConfig) -> Result<Self, Fault> {
        Ok(Self { inspections: BTreeMap::new(), deploys: BTreeMap::new(), next: 0 })
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn inspect_reactors(&mut self, _: InspectReactorsTool, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let id = self.next;
        self.next += 1;
        let (held, later) = turn.hold();
        turn.to(path::<Reactors>(())).ask(&InspectReactors, &Inspecting::ToolCall { call: id })?;
        self.inspections.insert(id, held);

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn deploy_reactors(&mut self, request: DeployReactors, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let mut seqs = Vec::new();
        for seq in [request.views_build, request.reactors_build, request.programs_build].into_iter().flatten() {
            let build = Seq::new(seq);
            if !seqs.contains(&build) {
                seqs.push(build);
            }
        }
        if seqs.is_empty() {
            return Ok(Reply::Now(Called::Refused(text!(
                "deploy_reactors requires at least one of `views_build`, `reactors_build`, or `programs_build`"
            ))));
        }

        let Ok(query_bytes) = to_bare(&BuildQuery::Builds(seqs)) else {
            return Ok(Reply::Now(Called::Refused(text!("could not encode BuildView query"))));
        };
        let Ok(query) = turn.put(query_bytes) else {
            return Ok(Reply::Now(Called::Refused(text!("could not store BuildView query blob"))));
        };

        let id = self.next;
        self.next += 1;
        let (held, later) = turn.hold();
        turn.to(path::<Reactors>(()))
            .ask(&QueryView { view: BuildView::NAME, query }, &QueryingView::Builds { call: id })?;
        self.deploys.insert(
            id,
            PendingDeploy {
                held,
                request,
                views_blob: None,
                reactors_blob: None,
                programs_blob: None,
                views_names: Vec::new(),
                reactors_names: Vec::new(),
                place: Place::from(Heads::new()),
                live_set_ref: None,
                release_ref: None,
                current_set: None,
                current_release: None,
                staged_batch: None,
            },
        );

        Ok(Reply::Later(later))
    }

    #[answer]
    fn inspected(
        &mut self,
        (answered, context): (Answered<ReactorsSnapshot>, Inspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            Inspecting::ToolCall { call } => {
                let Some(held) = self.inspections.remove(&call) else {
                    return Ok(());
                };
                let called = match answered {
                    Answered::Yes(snapshot) => Called::output(turn, to_bytes(&snapshot)?),
                    Answered::No(why) => Called::Refused(text!("Reactors did not answer InspectReactors: {why:?}")),
                };
                turn.answer(held, &called)?;
                Ok(())
            }
            Inspecting::DeployLiveSet { call } => self.handle_live_set_read(call, answered, turn),
        }
    }

    #[answer]
    fn view_queried(
        &mut self,
        (answered, context): (Answered<ViewQueried>, QueryingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            QueryingView::Builds { call } => self.handle_builds_queried(call, answered, turn),
            QueryingView::Genesis { call } => self.handle_genesis_queried(call, answered, turn),
        }
    }

    fn handle_builds_queried(
        &mut self,
        call: u64,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        let snapshot: BuildSnapshot = match decode_view_answer::<BuildSnapshot>(answered, turn, "BuildView") {
            Ok(snapshot) => snapshot,
            Err(why) => {
                turn.answer(pending.held, &Called::Refused(why))?;
                return Ok(());
            }
        };

        if let Some(seq) = pending.request.views_build {
            match linked_build(&snapshot, Seq::new(seq)) {
                Ok((blob, _)) => pending.views_blob = Some(blob),
                Err(why) => {
                    turn.answer(pending.held, &Called::Refused(text!("views_build #{seq}: {why}")))?;
                    return Ok(());
                }
            }
        }
        if let Some(seq) = pending.request.reactors_build {
            match linked_build(&snapshot, Seq::new(seq)) {
                Ok((blob, _)) => pending.reactors_blob = Some(blob),
                Err(why) => {
                    turn.answer(pending.held, &Called::Refused(text!("reactors_build #{seq}: {why}")))?;
                    return Ok(());
                }
            }
        }
        if let Some(seq) = pending.request.programs_build {
            match linked_build(&snapshot, Seq::new(seq)) {
                Ok((blob, _)) => pending.programs_blob = Some(blob),
                Err(why) => {
                    turn.answer(pending.held, &Called::Refused(text!("programs_build #{seq}: {why}")))?;
                    return Ok(());
                }
            }
        }

        self.deploys.insert(call, pending);
        self.advance_validation(call, turn)
    }

    #[answer]
    fn views_described(
        &mut self,
        (answered, DescribingViews { call }): (Answered<ViewBundleDescribed>, DescribingViews),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        let manifest_bytes = match answered {
            Answered::Yes(ViewBundleDescribed::Found { manifest }) => manifest,
            Answered::Yes(ViewBundleDescribed::Missing) => {
                turn.answer(pending.held, &Called::Refused(text!("views_build artifact blob missing from Journal")))?;
                return Ok(());
            }
            Answered::Yes(ViewBundleDescribed::Invalid { detail }) => {
                let reason = Str::copy_str(turn.read_utf8(&detail));
                turn.answer(pending.held, &Called::Refused(text!("invalid views bundle: {reason}")))?;
                return Ok(());
            }
            Answered::Yes(ViewBundleDescribed::Failed) => {
                turn.answer(pending.held, &Called::Refused(text!("failed to read views bundle manifest")))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(pending.held, &Called::Refused(text!("Reactors did not describe views bundle: {why:?}")))?;
                return Ok(());
            }
        };

        let mut budget = Budget::new(MANIFEST_BYTES);
        let Ok(manifest) = from_bytes::<ViewBundleManifest>(turn.read(&manifest_bytes), &mut budget) else {
            turn.answer(pending.held, &Called::Refused(text!("could not decode ViewBundleManifest")))?;
            return Ok(());
        };
        let names = match extract_view_names(manifest) {
            Ok(names) => names,
            Err(why) => {
                turn.answer(pending.held, &Called::Refused(why))?;
                return Ok(());
            }
        };
        pending.views_names = names;
        self.deploys.insert(call, pending);

        self.advance_validation(call, turn)
    }

    #[answer]
    fn reactors_described(
        &mut self,
        (answered, DescribingReactors { call }): (Answered<ReactorBundleDescribed>, DescribingReactors),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        let manifest_bytes = match answered {
            Answered::Yes(ReactorBundleDescribed::Found { manifest }) => manifest,
            Answered::Yes(ReactorBundleDescribed::Missing) => {
                turn.answer(
                    pending.held,
                    &Called::Refused(text!("reactors_build artifact blob missing from Journal")),
                )?;
                return Ok(());
            }
            Answered::Yes(ReactorBundleDescribed::Invalid { detail }) => {
                let reason = Str::copy_str(turn.read_utf8(&detail));
                turn.answer(pending.held, &Called::Refused(text!("invalid reactors bundle: {reason}")))?;
                return Ok(());
            }
            Answered::Yes(ReactorBundleDescribed::Failed) => {
                turn.answer(pending.held, &Called::Refused(text!("failed to read reactors bundle manifest")))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(
                    pending.held,
                    &Called::Refused(text!("Reactors did not describe reactors bundle: {why:?}")),
                )?;
                return Ok(());
            }
        };

        let mut budget = Budget::new(MANIFEST_BYTES);
        let Ok(manifest) = from_bytes::<ReactorBundleManifest>(turn.read(&manifest_bytes), &mut budget) else {
            turn.answer(pending.held, &Called::Refused(text!("could not decode ReactorBundleManifest")))?;
            return Ok(());
        };
        let names = match extract_reactor_names(manifest) {
            Ok(names) => names,
            Err(why) => {
                turn.answer(pending.held, &Called::Refused(why))?;
                return Ok(());
            }
        };
        pending.reactors_names = names;
        self.deploys.insert(call, pending);

        self.advance_validation(call, turn)
    }

    #[answer]
    fn artifact_read(
        &mut self,
        (answered, ReadingArtifact { call, which }): (Answered<ArtifactRead>, ReadingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        let payload = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => payload,
            Answered::Yes(ArtifactRead::Missing) => {
                turn.answer(pending.held, &Called::Refused(text!("artifact `{which:?}` missing from Journal")))?;
                return Ok(());
            }
            Answered::Yes(ArtifactRead::Failed | ArtifactRead::Corrupt) => {
                turn.answer(pending.held, &Called::Refused(text!("Journal failed reading artifact `{which:?}`")))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(pending.held, &Called::Refused(text!("Journal did not answer ReadArtifact: {why:?}")))?;
                return Ok(());
            }
        };

        match which {
            ArtifactSlot::ProgramsBlob => {
                let Ok(Blob(wasm)) = unpack::<Blob>(turn.read(&payload)) else {
                    turn.answer(pending.held, &Called::Refused(text!("could not decode programs_build Blob")))?;
                    return Ok(());
                };
                match inspect_programs_section(&wasm) {
                    Ok(SectionInspection::Present(())) => {}
                    Ok(SectionInspection::Absent) => {
                        turn.answer(
                            pending.held,
                            &Called::Refused(text!("invalid programs bundle: {}", ProgramManifestError::Missing)),
                        )?;
                        return Ok(());
                    }
                    Err(why) => {
                        turn.answer(pending.held, &Called::Refused(why))?;
                        return Ok(());
                    }
                }

                self.deploys.insert(call, pending);
                Self::start_state_read(call, turn)
            }
            ArtifactSlot::ReactorSet => {
                let Ok(set) = unpack::<ReactorSet>(turn.read(&payload)) else {
                    turn.answer(pending.held, &Called::Refused(text!("could not decode active ReactorSet")))?;
                    return Ok(());
                };
                pending.current_set = Some(set);
                let next_release = pending.release_ref;
                self.deploys.insert(call, pending);
                if let Some(release_ref) = next_release {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: release_ref.digest() },
                        &ReadingArtifact { call, which: ArtifactSlot::Release },
                    )?;
                    Ok(())
                } else {
                    self.commit(call, turn)
                }
            }
            ArtifactSlot::Release => {
                let Ok(release) = unpack::<Release>(turn.read(&payload)) else {
                    turn.answer(pending.held, &Called::Refused(text!("could not decode active Release")))?;
                    return Ok(());
                };
                let fallback_set = pending.current_set.is_none().then_some(release.reactors);
                pending.current_release = Some(release);
                self.deploys.insert(call, pending);
                if let Some(set_ref) = fallback_set {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: set_ref.digest() },
                        &ReadingArtifact { call, which: ArtifactSlot::ReactorSet },
                    )?;
                    Ok(())
                } else {
                    self.commit(call, turn)
                }
            }
        }
    }

    fn handle_live_set_read(
        &mut self,
        call: u64,
        answered: Answered<ReactorsSnapshot>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        match answered {
            // The set is the one the log held as of the barrier, and `GenesisView` is asked next, so it answers the release
            // as of where it has folded or later: the moves of both heads are read on from the earlier.
            Answered::Yes(snapshot) => {
                let genesis = snapshot.views.iter().find(|view| view.name == GenesisView::NAME);
                let reached = genesis.map_or(snapshot.barrier_seq, |view| view.reached_seq.min(snapshot.barrier_seq));
                let set = snapshot.reactor_set.map(|set| ACTIVE_REACTORS.move_to(set).into_event());
                pending.place = Place::from(Heads::known(reached, set));
            }
            Answered::No(why) => {
                turn.answer(pending.held, &Called::Refused(text!("Reactors did not answer InspectReactors: {why:?}")))?;
                return Ok(());
            }
        }
        self.deploys.insert(call, pending);

        let Ok(query_bytes) = to_bare(&GenesisQuery::Current) else {
            if let Some(pending) = self.deploys.remove(&call) {
                turn.answer(pending.held, &Called::Refused(text!("could not encode GenesisView query")))?;
            }
            return Ok(());
        };
        let Ok(query) = turn.put(query_bytes) else {
            if let Some(pending) = self.deploys.remove(&call) {
                turn.answer(pending.held, &Called::Refused(text!("could not store GenesisView query blob")))?;
            }
            return Ok(());
        };
        turn.to(path::<Reactors>(()))
            .ask(&QueryView { view: GenesisView::NAME, query }, &QueryingView::Genesis { call })?;

        Ok(())
    }

    fn handle_genesis_queried(
        &mut self,
        call: u64,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        let release = match answered {
            Answered::Yes(ViewQueried::NotDeployed) => None,
            other => match decode_view_answer::<GenesisSnapshot>(other, turn, "GenesisView") {
                Ok(snapshot) => snapshot.release,
                Err(why) => {
                    turn.answer(pending.held, &Called::Refused(why))?;
                    return Ok(());
                }
            },
        };
        let set = pending.place.get(&ACTIVE_REACTORS).map(|set| ACTIVE_REACTORS.move_to(set).into_event());
        let release = release.map(|release| RELEASE_HEAD.move_to(release).into_event());
        pending.place = Place::from(Heads::known(pending.place.position(), set.into_iter().chain(release)));

        self.follow(call, pending, turn)
    }

    /// Reads the log on from where the heads `pending` moves are known.
    fn follow(&mut self, call: u64, pending: PendingDeploy, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&pending.place.next_read(), &Following { call })?;
        self.deploys.insert(call, pending);

        Ok(())
    }

    /// The heads' moves since they were known: once none is left, the batch is made from the set and the release they
    /// point at, which are read unless the batch it made before was of the same two.
    #[answer]
    fn followed(
        &mut self,
        (answered, Following { call }): (Answered<EntriesRead>, Following),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        match pending.place.read(&answered, turn) {
            Ok(Reached::Short) => return self.follow(call, pending, turn),
            Ok(Reached::Head) => {}
            Err(why) => {
                turn.answer(pending.held, &Called::Refused(why))?;
                return Ok(());
            }
        }

        let live_set_ref = pending.place.get(&ACTIVE_REACTORS);
        let release_ref = pending.place.get(&RELEASE_HEAD);
        let is_same = pending.live_set_ref == live_set_ref && pending.release_ref == release_ref;
        if is_same && pending.staged_batch.is_some() {
            self.deploys.insert(call, pending);
            return self.commit(call, turn);
        }
        pending.live_set_ref = live_set_ref;
        pending.release_ref = release_ref;
        pending.current_set = None;
        pending.current_release = None;
        self.deploys.insert(call, pending);

        if let Some(set_ref) = live_set_ref {
            turn.to(path::<Journal>(())).ask(
                &ReadArtifact { digest: set_ref.digest() },
                &ReadingArtifact { call, which: ArtifactSlot::ReactorSet },
            )?;
            Ok(())
        } else if let Some(release_ref) = release_ref {
            turn.to(path::<Journal>(())).ask(
                &ReadArtifact { digest: release_ref.digest() },
                &ReadingArtifact { call, which: ArtifactSlot::Release },
            )?;
            Ok(())
        } else {
            self.commit(call, turn)
        }
    }

    /// Makes the batch from the set and the release read, and appends it at the entry their heads are placed at.
    fn commit(&mut self, call: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        let (batch, prepared) = match build_deploy_batch(&pending) {
            Ok(prepared) => prepared,
            Err(why) => {
                turn.answer(pending.held, &Called::Refused(why))?;
                return Ok(());
            }
        };
        let Ok(batch) = turn.put(batch) else {
            turn.answer(pending.held, &Called::Refused(text!("could not store deploy_reactors batch blob")))?;
            return Ok(());
        };
        let append = Append { expect_head: pending.place.position(), batch };
        pending.staged_batch = Some(prepared);
        self.deploys.insert(call, pending);
        turn.to(path::<Journal>(())).ask(&append, &AppendingDeploy { call })?;

        Ok(())
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, AppendingDeploy { call }): (Answered<Appended>, AppendingDeploy),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.deploys.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Appended::Committed { first, .. }) => {
                let Some(prepared) = pending.staged_batch else {
                    turn.answer(pending.held, &Called::Refused(text!("missing prepared deploy state")))?;
                    return Ok(());
                };
                let outcome = ReactorsDeployed {
                    seq: first,
                    views_updated: pending.views_names,
                    reactors_updated: pending.reactors_names,
                    programs_updated: prepared.programs_updated,
                    reactors_set: prepared.reactors_set.into_option(),
                    release: prepared.release.into_option(),
                };
                let called = Called::output(turn, to_bytes(&outcome)?);
                turn.answer(pending.held, &called)?;
            }
            Answered::Yes(Appended::HeadMoved { .. }) => match pending.place.overtaken() {
                Ok(()) => return self.follow(call, pending, turn),
                Err(why) => turn.answer(pending.held, &Called::Refused(why))?,
            },
            Answered::Yes(other) => {
                turn.answer(pending.held, &Called::Refused(text!("Journal refused deploy_reactors batch: {other:?}")))?;
            }
            Answered::No(why) => {
                turn.answer(pending.held, &Called::Refused(text!("Journal did not answer Append: {why:?}")))?;
            }
        }

        Ok(())
    }

    /// Drives sequential bundle manifest validation: views -> reactors -> programs -> live state read.
    fn advance_validation(&mut self, call: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(pending) = self.deploys.get(&call) else {
            return Ok(());
        };
        if let Some(bundle) = pending.views_blob {
            if pending.views_names.is_empty() {
                turn.to(path::<Reactors>(())).ask(&DescribeViewBundle { bundle }, &DescribingViews { call })?;
                return Ok(());
            }
        }
        if let Some(bundle) = pending.reactors_blob {
            if pending.reactors_names.is_empty() {
                turn.to(path::<Reactors>(())).ask(&DescribeReactorBundle { bundle }, &DescribingReactors { call })?;
                return Ok(());
            }
        }
        if let Some(bundle) = pending.programs_blob {
            turn.to(path::<Journal>(())).ask(
                &ReadArtifact { digest: bundle.digest() },
                &ReadingArtifact { call, which: ArtifactSlot::ProgramsBlob },
            )?;
            return Ok(());
        }

        Self::start_state_read(call, turn)
    }

    /// Reads the live `ReactorSet` ref from `Reactors` before loading current `ReactorSet` / `Release` artifacts.
    fn start_state_read(call: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Reactors>(())).ask(&InspectReactors, &Inspecting::DeployLiveSet { call })?;
        Ok(())
    }
}

/// Decodes a bare view query answer from `ViewQueried`.
fn decode_view_answer<T: Plain>(
    answered: Answered<ViewQueried>,
    turn: &Turn<'_, ReactorTools>,
    view_name: &str,
) -> Result<T, Str> {
    let payload = match answered {
        Answered::Yes(ViewQueried::Answer { payload, .. }) => payload,
        Answered::Yes(other) => return Err(text!("{view_name} query refused: {other:?}")),
        Answered::No(why) => return Err(text!("Reactors did not answer {view_name} query: {why:?}")),
    };
    unpack::<T>(turn.read(&payload)).map_err(|why| text!("could not decode {view_name} snapshot: {why}"))
}

/// Validates a decoded [`ViewBundleManifest`] and returns its declared view names.
pub(crate) fn extract_view_names(manifest: ViewBundleManifest) -> Result<Vec<ViewName>, Str> {
    if manifest.views.is_empty() {
        return Err(text!("views bundle declares no views"));
    }

    Ok(manifest.views.into_iter().map(|view| view.name).collect())
}

/// Validates a decoded [`ReactorBundleManifest`] and returns its declared reactor names.
pub(crate) fn extract_reactor_names(manifest: ReactorBundleManifest) -> Result<Vec<ReactorName>, Str> {
    if manifest.reactors.is_empty() {
        return Err(text!("reactors bundle declares no reactors"));
    }

    Ok(manifest.reactors.into_iter().map(|reactor| reactor.name).collect())
}

/// Validates a `bloomery.views` custom section when present in `wasm`.
pub(crate) fn inspect_views_section(wasm: &[u8]) -> Result<SectionInspection<Vec<ViewName>>, Str> {
    match read_view_manifest(wasm) {
        Ok(manifest) => extract_view_names(manifest).map(SectionInspection::Present),
        Err(ReactorManifestError::Missing { .. }) => Ok(SectionInspection::Absent),
        Err(error) => Err(text!("invalid views bundle: {error}")),
    }
}

/// Validates a `bloomery.reactors` custom section when present in `wasm`.
pub(crate) fn inspect_reactors_section(wasm: &[u8]) -> Result<SectionInspection<Vec<ReactorName>>, Str> {
    match read_reactor_manifest(wasm) {
        Ok(manifest) => extract_reactor_names(manifest).map(SectionInspection::Present),
        Err(ReactorManifestError::Missing { .. }) => Ok(SectionInspection::Absent),
        Err(error) => Err(text!("invalid reactors bundle: {error}")),
    }
}

/// Validates a `bloomery.programs` custom section when present in `wasm`.
pub(crate) fn inspect_programs_section(wasm: &[u8]) -> Result<SectionInspection<()>, Str> {
    match read_manifest(wasm) {
        Ok(manifest) if !manifest.programs.is_empty() => Ok(SectionInspection::Present(())),
        Ok(_) => Err(text!("programs bundle declares no programs")),
        Err(ProgramManifestError::Missing) => Ok(SectionInspection::Absent),
        Err(error) => Err(text!("invalid programs bundle: {error}")),
    }
}

/// Appends [`ACTIVE_REACTORS`] (`ReactorSet`), [`RELEASE_HEAD`] (`Release`), and [`ProgramBundleUpgraded`] updates
/// for `updates` onto `batch`.
pub(crate) fn append_reactor_deploy_updates(
    batch: &mut Batch,
    updates: &ReactorDeployUpdates,
    mut current_set: ReactorSet,
    current_release: &CurrentRelease,
) -> Result<ReactorBatchApplied, Str> {
    let reactors_set = if updates.updates_reactor_set() {
        for view_bundle in &updates.views {
            for &name in &view_bundle.names {
                current_set.views.insert(name, ViewRef { bundle: view_bundle.bundle, name });
            }
        }
        for reactor_bundle in &updates.reactors {
            for &name in &reactor_bundle.names {
                let config = current_set.reactors.get(&name).and_then(|existing| existing.config);
                current_set.reactors.insert(name, ReactorRef { bundle: reactor_bundle.bundle, name, config });
            }
        }
        let set_ref = batch.stage(&current_set).map_err(|error| text!("could not stage ReactorSet: {error}"))?;
        batch
            .event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed)
            .map_err(|error| text!("could not append ACTIVE_REACTORS move: {error}"))?;
        ReactorSetOutcome::Updated(set_ref)
    } else {
        ReactorSetOutcome::Unchanged
    };

    let mut programs_updated = false;
    let release = match (current_release, updates.programs.last().copied()) {
        (CurrentRelease::Absent, Some(_)) => {
            return Err(text!("cannot deploy programs_build: no Release exists at `bloomery/release`"));
        }
        (CurrentRelease::Present(current), programs_blob) => {
            let mut next = current.clone();
            if let ReactorSetOutcome::Updated(set_ref) = reactors_set {
                next.reactors = set_ref;
            }
            if let Some(new_programs) = programs_blob {
                let Ok(key) = FixedStr::try_from(TREE_PROGRAMS_KEY) else {
                    return Err(text!("invalid program key `{TREE_PROGRAMS_KEY}`"));
                };
                let old_programs = next.programs.insert(key, new_programs);
                programs_updated = true;
                if let Some(old_ref) = old_programs {
                    if old_ref != new_programs {
                        batch
                            .event(&ProgramBundleUpgraded { from: old_ref, to: new_programs }, Cause::Seed)
                            .map_err(|error| text!("could not append ProgramBundleUpgraded: {error}"))?;
                    }
                }
            }
            if next == *current {
                ReleaseOutcome::Unchanged
            } else {
                let release_ref = batch.stage(&next).map_err(|error| text!("could not stage Release: {error}"))?;
                batch
                    .event(&RELEASE_HEAD.move_to(release_ref).into_event(), Cause::Seed)
                    .map_err(|error| text!("could not append RELEASE_HEAD move: {error}"))?;
                ReleaseOutcome::Updated(release_ref)
            }
        }
        (CurrentRelease::Absent, None) => ReleaseOutcome::Unchanged,
    };

    Ok(ReactorBatchApplied { reactors_set, release, programs_updated })
}

/// Constructs the atomic journal `Batch` merging updated views, reactors, and/or programs into `ACTIVE_REACTORS`
/// and `RELEASE_HEAD`: its bytes, and what it updates.
fn build_deploy_batch(pending: &PendingDeploy) -> Result<(Vec<u8>, ReactorBatchApplied), Str> {
    let mut updates = ReactorDeployUpdates::default();
    if let Some(bundle) = pending.views_blob {
        updates.views.push(ValidatedViewsBundle { bundle, names: pending.views_names.clone() });
    }
    if let Some(bundle) = pending.reactors_blob {
        updates.reactors.push(ValidatedReactorsBundle { bundle, names: pending.reactors_names.clone() });
    }
    if let Some(bundle) = pending.programs_blob {
        updates.programs.push(bundle);
    }
    let current_release = match &pending.current_release {
        Some(release) => CurrentRelease::Present(release.clone()),
        None => CurrentRelease::Absent,
    };

    let mut batch = Batch::new();
    let applied = append_reactor_deploy_updates(
        &mut batch,
        &updates,
        pending.current_set.clone().unwrap_or_default(),
        &current_release,
    )?;
    let batch_bytes = to_bytes(&batch).map_err(|error| text!("could not encode deploy_reactors batch: {error}"))?;

    Ok((batch_bytes, applied))
}
