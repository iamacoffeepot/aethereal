//! Journal scan accumulator and deployed user-stage restoration planner for [`Boot`](super::Boot).

use super::super::queue::resolve_stage_pin_layer;
use super::super::release::{
    ACTIVE_REACTORS, BUNDLED_GUESTS, BuiltModule, BundledGuests, Bundles, LinkedModule, RELEASE_HEAD, Release,
};
use super::deploys::{Deploy, DeployedScreenTried, Deploys, DeploysKept};
use aethereal_bloomery_agent::ACTIVE_AGENTS;
use aethereal_bloomery_build::{BuildCompleted, BuildGraph, BuildRequested};
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_journal::{Blob, Entry, HeadMoved, HeadRef, ProjectId, Ref, Seq};
use aethereal_bloomery_llm::{ToolCallInput, ToolCallSettled};
use aethereal_bloomery_stage::{ACTIVE_STAGES, ProjectRosterChanged, ProjectRosterState};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{AgentCreated, AgentRescoped, AgentScope, BuildDeployed, StagePinLayer, StagePinned};
use aethereal_data::{Budget, Digest, FixedStr, JsonTree, JsonValue, KeyName, KindName, Plain, Str, read_json};
use aethereal_ui::{PinLayer, PinName, PinnedScreen};
use std::collections::{BTreeMap, BTreeSet};

/// Latest [`RELEASE_HEAD`] reference observed while scanning the journal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.release_head")]
pub enum ReleaseHead {
    #[default]
    Unset,
    At(Ref<Release>),
}

/// Latest [`ACTIVE_REACTORS`] target digest observed while scanning the journal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.active_reactors_head")]
pub enum ActiveReactorsHead {
    #[default]
    Unset,
    At(Digest),
}

impl ActiveReactorsHead {
    pub const fn digest(self) -> Option<Digest> {
        match self {
            Self::Unset => None,
            Self::At(digest) => Some(digest),
        }
    }
}

/// Latest [`ACTIVE_STAGES`] target digest observed while scanning the journal (Bloomery ADR-0003).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.active_stages_head")]
pub enum ActiveStagesHead {
    #[default]
    Unset,
    At(Digest),
}

impl ActiveStagesHead {
    pub const fn digest(self) -> Option<Digest> {
        match self {
            Self::Unset => None,
            Self::At(digest) => Some(digest),
        }
    }
}

/// Latest [`ACTIVE_AGENTS`] target digest observed while scanning the journal (Bloomery ADR-0005).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.active_agents_head")]
pub enum ActiveAgentsHead {
    #[default]
    Unset,
    At(Digest),
}

impl ActiveAgentsHead {
    pub const fn digest(self) -> Option<Digest> {
        match self {
            Self::Unset => None,
            Self::At(digest) => Some(digest),
        }
    }
}

/// Latest [`BUNDLED_GUESTS`] reference observed while scanning the journal (Bloomery ADR-0003).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.bundled_guests_head")]
pub enum BundledGuestsHead {
    #[default]
    Unset,
    At(Ref<BundledGuests>),
}

/// The heads of the live guests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.live_heads")]
pub struct LiveHeads {
    pub release: ReleaseHead,
    pub reactors: ActiveReactorsHead,
    pub stages: ActiveStagesHead,
    pub agents: ActiveAgentsHead,
}

/// The last launch of a binary that did not record what it installed ([`BUNDLED_GUESTS`]). It had put its own guests
/// under every key it shipped, whatever was deployed there.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.last_launch")]
pub struct LastLaunch {
    /// Its [`Booted`], or the journal's start.
    pub at: Seq,
    /// What stood live as it began.
    pub heads: LiveHeads,
    /// The deploys it then published again, whatever the sets said.
    restored: BTreeSet<Seq>,
}

impl Default for LastLaunch {
    fn default() -> Self {
        Self { at: Seq::ZERO, heads: LiveHeads::default(), restored: BTreeSet::new() }
    }
}

impl LastLaunch {
    /// Whether the deploy at `seq` was put back by it, and has not been made again since.
    fn has_put_back(&self, seq: Seq, deploy: &Deploy) -> bool {
        deploy.live_since <= self.at && !self.restored.contains(&seq)
    }
}

/// Provenance of one Sabi-built `.wasm` module recovered from [`BuildRequested`] + [`BuildCompleted`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.build_source_origin")]
pub struct BuildSourceOrigin {
    pub target: Str,
    pub tree: Ref<Tree>,
    pub graph: Ref<BuildGraph>,
}

/// Source provenance used by [`Boot`](super::Boot) to rebuild an incompatible restored stage against the current
/// `BASE_LAYER`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.rebuild_source")]
pub enum RebuildSource {
    /// Original Sabi build request that produced the deployed `.wasm` module.
    Build(BuildSourceOrigin),
    /// Fallback source tree + `crate_dir` recovered from deploy history and `submit_patch` metadata.
    CrateDir { tree: Ref<Tree>, crate_dir: Str },
}

impl RebuildSource {
    /// The crate it builds, when the build that linked its module says.
    #[must_use]
    pub const fn target(&self) -> Option<&Str> {
        match self {
            Self::Build(origin) => Some(&origin.target),
            Self::CrateDir { .. } => None,
        }
    }
}

/// Legacy pin hint extracted from historical `submit_patch` or `pin_screen` tool calls when a journal predates
/// [`StagePinned`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.legacy_pin_hint")]
pub struct LegacyPinHint {
    pub name: PinName,
    pub kind: Option<KindName>,
    pub layer: Option<PinLayer>,
    pub at: Option<u32>,
}

/// `crate_dir` and `branch` hint extracted from settled `submit_patch` tool calls for fallback source recovery and
/// upgrade port prompts.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.legacy_crate_dir_hint")]
pub struct LegacyCrateDirHint {
    pub crate_dir: Str,
    pub branch: Option<HeadRef>,
    pub stage: Option<ProjectId>,
    pub pin_name: Option<PinName>,
    pub kind: Option<KindName>,
}

/// One pin to restore onto `Screens` after its module group is published into `Library`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.restored_pin")]
pub struct RestoredPin {
    pub stage: ProjectId,
    pub name: PinName,
    pub kind: KindName,
    pub layer: PinLayer,
    pub at: Option<u32>,
}

/// One atomic module group to publish into `Library`, followed by any user stage pins it supplies.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.restored_stage_group")]
pub struct RestoredStageGroup {
    pub modules: Vec<Ref<Blob>>,
    pub pins: Vec<RestoredPin>,
    /// The screens the board pins by default that are to run its code.
    pub screens: Vec<KindName>,
    /// Source provenance matching `modules` 1:1 when every module in the group can be rebuilt against the current
    /// `BASE_LAYER`; empty when source provenance is unavailable.
    pub rebuild_sources: Vec<RebuildSource>,
    /// Source branch associated with this stage (defaults to [`HeadRef::EngineMain`] when no branch hint was recorded).
    pub branch: HeadRef,
    /// Workspace crate directory when known ahead of reading `BuildGraph` (may be empty until `BuildGraph` is read).
    pub crate_dir: Str,
}

impl RestoredStageGroup {
    /// Leaves `module` out, where another stands in for it: the group publishes its others, and pins what it did.
    pub fn leave_out(&mut self, module: Ref<Blob>) {
        let Some(at) = self.modules.iter().position(|restored| *restored == module) else {
            return;
        };
        self.modules.remove(at);
        if at < self.rebuild_sources.len() {
            self.rebuild_sources.remove(at);
        }
    }
}

/// What boot does with the journal's deployed user stages.
#[derive(Debug, Default)]
pub struct RestorePlan {
    /// Published into `Library` and pinned onto `Screens` now, in order.
    pub groups: Vec<RestoredStageGroup>,
    /// Those of archived and soft-deleted projects, left alone until their owner brings the project back.
    pub shelved: BTreeMap<ProjectId, RestoredStageGroup>,
}

/// Folded journal state collected by [`Boot`](super::Boot) in one sequential scan before seeding, refreshing, or
/// restoring deployed user stages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.journal_scan_state")]
pub struct JournalScanState {
    pub heads: LiveHeads,
    pub bundled_guests: BundledGuestsHead,
    pub last_launch: LastLaunch,
    pub deploys: Deploys,
    pub stage_pins: BTreeMap<ProjectId, StagePinned>,
    pub project_roster: BTreeMap<ProjectId, ProjectRosterState>,
    pub project_stages: Vec<ProjectId>,
    pub legacy_pin_hints: Vec<LegacyPinHint>,
    pub legacy_crate_dirs: Vec<LegacyCrateDirHint>,
    pub build_requests: BTreeMap<Seq, BuildSourceOrigin>,
    pub module_origins: BTreeMap<Ref<Blob>, BuildSourceOrigin>,
    pub module_trees: BTreeMap<Ref<Blob>, Ref<Tree>>,
    /// The module the last build of each crate of each tree linked, by the crate's name.
    pub last_builds: BTreeMap<Str, BTreeMap<Ref<Tree>, LinkedModule>>,
    /// Viewer screen and helper actor kinds that must never be recovered as standalone project stages (ADR-0007).
    pub non_stage_kinds: BTreeSet<KindName>,
}

impl JournalScanState {
    /// Folds one page of journal entries into the scan accumulator.
    pub fn apply_page(&mut self, page: &[Entry]) {
        let empty = BTreeMap::new();
        for entry in page {
            let seq = entry.seq;
            let _ = entry
                .dispatch(&empty)
                .on(|moved: HeadMoved| self.on_head_moved(moved))
                .on(|requested: BuildRequested| self.on_build_requested(seq, requested))
                .on(|completed: BuildCompleted| self.on_build_completed(&completed))
                .on(|deployed: BuildDeployed| self.on_build_deployed(seq, &deployed))
                .on(|pinned: StagePinned| self.on_stage_pinned(pinned))
                .on(|changed: ProjectRosterChanged| self.on_project_roster_changed(changed))
                .on(|created: AgentCreated| self.record_project_scope(created.scope))
                .on(|rescoped: AgentRescoped| self.record_project_scope(rescoped.scope))
                .on(|settled: ToolCallSettled| self.on_tool_settled(&settled))
                .on(|_: DeploysKept| self.deploys.keep())
                .on(|tried: DeployedScreenTried| self.deploys.tried(&tried))
                .on(|_: Booted| self.on_booted(seq));
        }
    }

    /// Marks viewer screen and helper actor kinds so legacy cold-boot recovery never turns them into phantom project
    /// stages in the sidebar (Bloomery ADR-0004).
    pub fn exclude_non_stage_kinds<I: IntoIterator<Item = KindName>>(&mut self, kinds: I) {
        self.non_stage_kinds.extend(kinds);
    }

    /// Computes the deployed user-stage module groups to publish into `Library` and pin onto `Screens` on cold
    /// restart, with the projects put away set apart. Empty on freshly seeded genesis journals.
    #[must_use]
    pub fn build_restore_plan(&self, default_screens: &[PinnedScreen]) -> RestorePlan {
        self.build_restore_plan_excluding(default_screens, &BTreeSet::new())
    }

    /// Same as [`Self::build_restore_plan`], additionally excluding `extra_non_stage_kinds` (viewer screens and their
    /// helper actors exported in `guest!(...)`, Bloomery ADR-0004).
    #[must_use]
    pub fn build_restore_plan_excluding(
        &self,
        default_screens: &[PinnedScreen],
        extra_non_stage_kinds: &BTreeSet<KindName>,
    ) -> RestorePlan {
        let mut plan = RestorePlan::default();
        for group in self.restorable_groups(default_screens, extra_non_stage_kinds) {
            let (shelved, kept): (Vec<RestoredPin>, Vec<RestoredPin>) =
                group.pins.iter().cloned().partition(|pin| self.is_put_away(pin.stage));
            if shelved.is_empty() || !kept.is_empty() {
                plan.groups.push(RestoredStageGroup { pins: kept, ..group.clone() });
            }
            for pin in shelved {
                plan.shelved.insert(pin.stage, RestoredStageGroup { pins: vec![pin], ..group.clone() });
            }
        }

        plan
    }

    /// Each project archived or soft-deleted when the journal was scanned.
    #[must_use]
    pub fn put_away_projects(&self) -> Vec<ProjectRosterChanged> {
        self.project_roster
            .iter()
            .filter(|(_, state)| **state != ProjectRosterState::Active)
            .map(|(&project, &state)| ProjectRosterChanged { project, state })
            .collect()
    }

    /// The module the user last deployed of each crate, by the crate's name: none of a deploy rolled back, or that
    /// the [last launch](LastLaunch) to record nothing had put back.
    #[must_use]
    pub fn deployed_crates(&self) -> Bundles {
        let users = self.deploys.iter().filter(|(seq, deploy)| !self.last_launch.has_put_back(*seq, deploy));
        let modules = users.flat_map(|(_, deploy)| &deploy.modules);
        let crates = modules.filter_map(|&module| {
            let origin = self.module_origins.get(&module)?;
            let name = FixedStr::try_from(origin.target.as_str()).ok()?;
            Some((name, module))
        });

        crates.collect()
    }

    /// Where each module built in the journal stands.
    #[must_use]
    pub fn built_modules(&self) -> BTreeMap<Ref<Blob>, BuiltModule> {
        let deployed = self.deploys.iter().flat_map(|(_, deploy)| &deploy.modules);
        let standing: BTreeSet<Ref<Blob>> = deployed.map(|&module| self.as_rebuilt(module)).collect();
        let stands = |&module: &Ref<Blob>| {
            let last = self.last_build_of(module)?;
            let is_deployed = standing.contains(&last.module);
            let built = if is_deployed {
                BuiltModule::Deployed(last)
            } else {
                BuiltModule::Withdrawn
            };
            Some((module, built))
        };

        self.module_origins.keys().filter_map(stands).collect()
    }

    /// Whether one of `kinds` other than `kind` is the screen another project is pinned by.
    #[must_use]
    pub fn pins_another_of(&self, kinds: &BTreeSet<KindName>, kind: &KindName) -> bool {
        self.stage_pins.values().any(|pinned| pinned.kind != *kind && kinds.contains(&pinned.kind))
    }

    /// Every deployed module group with the pins it supplies, whichever projects are put away, in the order they went
    /// live: of two that make one kind, the later is published last and is its head.
    ///
    /// A pinned kind is published as the last deploy of it left it, whatever module it was pinned at. A deploy that
    /// pins nothing is published when it is the last one, or when a default screen is still its, and only when it
    /// [is kept](Deploys::is_kept).
    fn restorable_groups(
        &self,
        default_screens: &[PinnedScreen],
        extra_non_stage_kinds: &BTreeSet<KindName>,
    ) -> Vec<RestoredStageGroup> {
        let mut groups: Vec<RestoredStageGroup> = Vec::new();
        let mut deployed_pins: BTreeMap<Seq, Vec<RestoredPin>> = BTreeMap::new();
        let mut used_names: BTreeSet<Str> =
            default_screens.iter().map(|screen| Str::copy_str(screen.name.key().as_str())).collect();
        let mut used_projects: BTreeSet<ProjectId> = BTreeSet::new();

        for pinned in self.stage_pins.values() {
            if pinned.modules.is_empty() {
                continue;
            }
            let Some(pin) = recorded_pin(pinned) else {
                continue;
            };
            used_projects.insert(pinned.stage);
            let already_on_board =
                default_screens.iter().any(|screen| screen.name == pin.name && screen.kind == pin.kind);
            let pins = if already_on_board {
                Vec::new()
            } else {
                used_names.insert(pinned.stage.pin_label());
                vec![pin]
            };
            if let Some(deploy) = self.deploys.that_makes(&pinned.kind) {
                deployed_pins.entry(deploy).or_default().extend(pins);
            } else {
                groups.push(self.restored_group(&pinned.modules, pins, Vec::new()));
            }
        }

        for (seq, deploy) in self.deploys.iter() {
            let is_kept = self.deploys.is_kept(seq);
            let screens: Vec<KindName> = default_screens
                .iter()
                .filter(|screen| self.deploys.that_makes(&screen.kind) == Some(seq))
                .map(|screen| screen.kind.clone())
                .collect();
            let pins = match deployed_pins.remove(&seq) {
                Some(pins) => pins,
                None if !is_kept => continue,
                None if self.deploys.last() == Some(seq) => self.recover_legacy_pins(
                    &deploy.kinds,
                    default_screens,
                    extra_non_stage_kinds,
                    &mut used_names,
                    &mut used_projects,
                ),
                None if screens.is_empty() => continue,
                None => Vec::new(),
            };
            groups.push(self.restored_group(&deploy.modules, pins, screens));
        }

        groups
    }

    /// `module`, or what the crate and tree it was built from came to when they were built again, as a stage is for a
    /// newer base.
    fn as_rebuilt(&self, module: Ref<Blob>) -> Ref<Blob> {
        self.last_build_of(module).map_or(module, |last| last.module)
    }

    /// The last build of the crate and tree `module` was built from.
    fn last_build_of(&self, module: Ref<Blob>) -> Option<LinkedModule> {
        let origin = self.module_origins.get(&module)?;
        self.last_builds.get(&origin.target)?.get(&origin.tree).copied()
    }

    /// The group that publishes `modules` as last built, the code of `screens` among them, and then pins `pins`.
    pub fn restored_group(
        &self,
        modules: &[Ref<Blob>],
        pins: Vec<RestoredPin>,
        screens: Vec<KindName>,
    ) -> RestoredStageGroup {
        let modules: Vec<Ref<Blob>> = modules.iter().map(|&module| self.as_rebuilt(module)).collect();
        let rebuild_sources = self.resolve_rebuild_sources(&modules, &pins);
        let (branch, crate_dir) = self.resolve_stage_source_metadata(&pins, &rebuild_sources);

        RestoredStageGroup { modules, pins, screens, rebuild_sources, branch, crate_dir }
    }

    /// The pins of the last deploy when no project is recorded as pinned by any of its `kinds`: none for a screen the
    /// board pins by default, a viewer, or a helper actor.
    ///
    /// A pinned kind is its bundle's entry screen, so the kinds deployed beside one are its helper actors.
    fn recover_legacy_pins(
        &self,
        kinds: &[KindName],
        default_screens: &[PinnedScreen],
        extra_non_stage_kinds: &BTreeSet<KindName>,
        used_names: &mut BTreeSet<Str>,
        used_projects: &mut BTreeSet<ProjectId>,
    ) -> Vec<RestoredPin> {
        self.legacy_entry_kinds(kinds)
            .into_iter()
            .filter(|kind| !self.non_stage_kinds.contains(*kind) && !extra_non_stage_kinds.contains(*kind))
            .filter(|kind| !default_screens.iter().any(|screen| screen.kind == **kind))
            .map(|kind| self.recover_legacy_pin(kind, kinds.len() == 1, used_names, used_projects))
            .collect()
    }

    fn on_head_moved(&mut self, moved: HeadMoved) {
        if moved.symbol == RELEASE_HEAD.symbol() {
            if let Some(reference) = moved.to.typed::<Release>() {
                self.heads.release = ReleaseHead::At(reference);
            }
        } else if moved.symbol == BUNDLED_GUESTS.symbol() {
            self.bundled_guests = moved.to.typed().map_or(BundledGuestsHead::Unset, BundledGuestsHead::At);
        } else if moved.symbol == ACTIVE_REACTORS.symbol() {
            self.heads.reactors = ActiveReactorsHead::At(moved.to.digest());
        } else if moved.symbol == ACTIVE_STAGES.symbol() {
            self.heads.stages = ActiveStagesHead::At(moved.to.digest());
        } else if moved.symbol == ACTIVE_AGENTS.symbol() {
            self.heads.agents = ActiveAgentsHead::At(moved.to.digest());
        }
    }

    fn on_build_requested(&mut self, seq: Seq, requested: BuildRequested) {
        let BuildRequested { target, tree, graph, .. } = requested;
        self.build_requests.insert(seq, BuildSourceOrigin { target, tree, graph });
    }

    fn on_build_completed(&mut self, completed: &BuildCompleted) {
        if let Some(origin) = self.build_requests.get(&completed.build).cloned() {
            let last = LinkedModule { module: completed.wasm, built: completed.build };
            self.last_builds.entry(origin.target.clone()).or_default().insert(origin.tree, last);
            self.module_origins.insert(completed.wasm, origin);
        }
    }

    /// A deploy is live. One naming no build rolled back to the release, so nothing pinned before it is.
    fn on_build_deployed(&mut self, seq: Seq, deployed: &BuildDeployed) {
        for &module in &deployed.modules {
            self.module_trees.insert(module, deployed.tree);
        }
        if deployed.builds.is_empty() {
            self.stage_pins.clear();
        }

        self.deploys.deployed(seq, deployed);
    }

    /// A launch began. One of a binary before [`DeploysKept`] restored the last deploy alone, when it told its screens.
    fn on_booted(&mut self, seq: Seq) {
        let last = self.deploys.iter().last();
        let restored = last.filter(|(_, deploy)| !self.legacy_entry_kinds(&deploy.kinds).is_empty());
        let restored = restored.map(|(seq, _)| seq);
        if self.bundled_guests == BundledGuestsHead::Unset {
            let pinned = self.stage_pins.values().filter(|pinned| !self.is_put_away(pinned.stage));
            let pinned = pinned.filter_map(|pinned| self.deploys.that_makes(&pinned.kind));
            let restored = pinned.chain(restored).collect();
            self.last_launch = LastLaunch { at: seq, heads: self.heads, restored };
        }
        self.deploys.booted(seq, restored);
    }

    fn on_stage_pinned(&mut self, pinned: StagePinned) {
        self.stage_pins.insert(pinned.stage, pinned);
    }

    fn on_project_roster_changed(&mut self, changed: ProjectRosterChanged) {
        self.project_roster.insert(changed.project, changed.state);
    }

    fn is_put_away(&self, project: ProjectId) -> bool {
        self.project_roster.get(&project).is_some_and(|state| *state != ProjectRosterState::Active)
    }

    /// The entry screens among the `kinds` of a deploy that predates [`StagePinned`]: its only kind, or those a
    /// recorded pin names. The journal does not say which of several unnamed kinds is a screen, so none is pinned.
    fn legacy_entry_kinds<'a>(&self, kinds: &'a [KindName]) -> Vec<&'a KindName> {
        if let [only] = kinds {
            return vec![only];
        }

        kinds.iter().filter(|kind| self.legacy_pin_hints.iter().any(|hint| hint.kind.as_ref() == Some(*kind))).collect()
    }

    fn record_project_scope(&mut self, scope: AgentScope) {
        let AgentScope::Project(project) = scope else {
            return;
        };
        if !self.project_stages.contains(&project) {
            self.project_stages.push(project);
        }
    }

    fn on_tool_settled(&mut self, settled: &ToolCallSettled) {
        if settled.is_error {
            return;
        }
        let tool = settled.tool_name.as_str();
        if tool != "submit_patch" && tool != "pin_screen" {
            return;
        }
        let ToolCallInput::Recorded(raw) = &settled.input else {
            return;
        };
        let Ok(tree) = read_json(raw.as_str(), &mut Budget::for_json(raw.as_str())) else {
            return;
        };
        let JsonValue::Object(root_span) = tree.root() else {
            return;
        };
        let hint = if tool == "submit_patch" {
            tree.member(*root_span, "pin").and_then(|value| parse_pin_hint_value(&tree, value))
        } else {
            parse_pin_hint_value(&tree, tree.root())
        };
        if tool == "submit_patch" {
            let crate_dir = tree
                .member(*root_span, "crate_dir")
                .and_then(json_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(Str::copy_str);
            let branch = tree.member(*root_span, "branch").and_then(json_str).and_then(parse_head_ref_from_json);
            let stage = tree.member(*root_span, "project_id").and_then(json_u32).map(ProjectId::new);
            if crate_dir.is_some() || branch.is_some() {
                self.legacy_crate_dirs.push(LegacyCrateDirHint {
                    crate_dir: crate_dir.unwrap_or_else(Str::empty),
                    branch,
                    stage,
                    pin_name: hint.as_ref().map(|pin| pin.name.clone()),
                    kind: hint.as_ref().and_then(|pin| pin.kind.clone()),
                });
            }
        }
        if let Some(hint) = hint {
            self.legacy_pin_hints.push(hint);
        }
    }

    fn resolve_rebuild_sources(&self, modules: &[Ref<Blob>], pins: &[RestoredPin]) -> Vec<RebuildSource> {
        if modules.is_empty() {
            return Vec::new();
        }
        let mut resolved = Vec::with_capacity(modules.len());
        for &module in modules {
            if let Some(origin) = self.module_origins.get(&module) {
                resolved.push(RebuildSource::Build(origin.clone()));
            } else if modules.len() == 1 {
                let Some(&tree) = self.module_trees.get(&module) else {
                    return Vec::new();
                };
                let Some(crate_dir) = self.find_crate_dir_hint(pins) else {
                    return Vec::new();
                };
                resolved.push(RebuildSource::CrateDir { tree, crate_dir });
            } else {
                return Vec::new();
            }
        }

        resolved
    }

    fn find_crate_dir_hint(&self, pins: &[RestoredPin]) -> Option<Str> {
        self.find_submit_hint(pins).filter(|hint| !hint.crate_dir.is_empty()).map(|hint| hint.crate_dir.clone())
    }

    fn find_submit_hint(&self, pins: &[RestoredPin]) -> Option<&LegacyCrateDirHint> {
        for pin in pins {
            if let Some(found) = self.legacy_crate_dirs.iter().rev().find(|hint| {
                hint.pin_name.as_ref() == Some(&pin.name)
                    || hint.kind.as_ref() == Some(&pin.kind)
                    || hint.stage == Some(pin.stage)
            }) {
                return Some(found);
            }
        }

        None
    }

    fn resolve_stage_source_metadata(&self, pins: &[RestoredPin], sources: &[RebuildSource]) -> (HeadRef, Str) {
        let hint = self.find_submit_hint(pins);
        let branch = hint.and_then(|item| item.branch.clone()).unwrap_or(HeadRef::EngineMain);
        let crate_dir_from_sources = sources.iter().find_map(|source| match source {
            RebuildSource::CrateDir { crate_dir, .. } if !crate_dir.is_empty() => Some(crate_dir.clone()),
            _ => None,
        });
        let crate_dir = crate_dir_from_sources
            .or_else(|| hint.filter(|item| !item.crate_dir.is_empty()).map(|item| item.crate_dir.clone()))
            .unwrap_or_else(Str::empty);

        (branch, crate_dir)
    }

    fn recover_legacy_pin(
        &self,
        kind: &KindName,
        sole_kind: bool,
        used_names: &mut BTreeSet<Str>,
        used_projects: &mut BTreeSet<ProjectId>,
    ) -> RestoredPin {
        let stage = self.allocate_unused_project(used_names, used_projects);
        if let Some(hint) = self
            .legacy_pin_hints
            .iter()
            .rev()
            .find(|hint| hint.kind.as_ref() == Some(kind) || (sole_kind && hint.kind.is_none()))
        {
            let name = hint.name.clone();
            let layer = resolve_stage_pin_layer(&name, hint.layer).unwrap_or(PinLayer::Board);
            used_names.insert(Str::copy_str(name.key().as_str()));
            return RestoredPin { stage, name, kind: kind.clone(), layer, at: hint.at };
        }

        let pin_label = stage.pin_label();
        used_names.insert(pin_label.clone());
        let name = parse_pin_name(pin_label.as_str()).unwrap_or_else(|| PinName::new("project-1"));
        RestoredPin { stage, name, kind: kind.clone(), layer: PinLayer::Board, at: None }
    }

    fn allocate_unused_project(
        &self,
        used_names: &BTreeSet<Str>,
        used_projects: &mut BTreeSet<ProjectId>,
    ) -> ProjectId {
        for &project in &self.project_stages {
            if !used_projects.contains(&project) && !used_names.contains(&project.pin_label()) {
                used_projects.insert(project);
                return project;
            }
        }
        let mut ordinal = 1_u32;
        loop {
            let candidate = ProjectId::new(ordinal);
            if !used_projects.contains(&candidate) && !used_names.contains(&candidate.pin_label()) {
                used_projects.insert(candidate);
                return candidate;
            }
            ordinal = ordinal.saturating_add(1);
        }
    }
}

/// How the project `pinned` names is pinned on the board, unless its label names no pin.
fn recorded_pin(pinned: &StagePinned) -> Option<RestoredPin> {
    let name = parse_pin_name(pinned.stage.pin_label().as_str())?;
    let layer = resolve_stage_pin_layer(&name, Some(from_stage_pin_layer(pinned.layer))).unwrap_or(PinLayer::Board);

    Some(RestoredPin { stage: pinned.stage, name, kind: pinned.kind.clone(), layer, at: pinned.at })
}

fn parse_pin_name(raw: &str) -> Option<PinName> {
    KeyName::parse(raw).map(PinName::of)
}

const fn from_stage_pin_layer(layer: StagePinLayer) -> PinLayer {
    match layer {
        StagePinLayer::Back => PinLayer::Back,
        StagePinLayer::Board => PinLayer::Board,
        StagePinLayer::Top => PinLayer::Top,
    }
}

fn parse_pin_hint_value(tree: &JsonTree<'_>, value: &JsonValue<'_>) -> Option<LegacyPinHint> {
    let JsonValue::Object(span) = value else {
        return None;
    };
    let name_str = json_str(tree.member(*span, "name")?)?;
    let name = parse_pin_name(name_str)?;
    let kind = tree.member(*span, "kind").and_then(json_str).and_then(KindName::parse);
    let layer = tree.member(*span, "layer").and_then(json_str).and_then(parse_pin_layer);
    let at = tree.member(*span, "at").and_then(json_u32);

    Some(LegacyPinHint { name, kind, layer, at })
}

fn json_str<'a>(value: &'a JsonValue<'_>) -> Option<&'a str> {
    match value {
        JsonValue::String(text) => Some(text.as_str()),
        _ => None,
    }
}

fn json_u32(value: &JsonValue<'_>) -> Option<u32> {
    match value {
        JsonValue::Number(raw) => raw.parse::<u32>().ok(),
        _ => None,
    }
}

fn parse_pin_layer(raw: &str) -> Option<PinLayer> {
    if raw.eq_ignore_ascii_case("back") {
        Some(PinLayer::Back)
    } else if raw.eq_ignore_ascii_case("board") {
        Some(PinLayer::Board)
    } else if raw.eq_ignore_ascii_case("top") {
        Some(PinLayer::Top)
    } else {
        None
    }
}

fn parse_head_ref_from_json(raw: &str) -> Option<HeadRef> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed {
        "engine/main" => Some(HeadRef::EngineMain),
        "engine/deployed" => Some(HeadRef::EngineDeployed),
        "engine/upstream" => Some(HeadRef::EngineUpstream),
        other => Some(HeadRef::Branch(Str::copy_str(other.strip_prefix("branch/").unwrap_or(other)))),
    }
}

#[cfg(test)]
mod tests {
    use super::super::deploys::TrialOutcome;
    use super::*;
    use aethereal_bloomery_journal::ErasedRef;
    use aethereal_bloomery_tree::Commit;
    use aethereal_data::{ActorPath, Kind, KindId};
    use core::slice;

    fn reference<K: Kind>(tag: &str) -> Ref<K> {
        ErasedRef::from_parts(K::KEY, KindId::of::<K>(), Digest::of(tag.as_bytes())).typed::<K>().expect("typed ref")
    }

    /// A deploy of a tree named `version`, whose one module, of the same name, makes `kinds`.
    fn deploy(version: &str, kinds: &[&'static str]) -> BuildDeployed {
        BuildDeployed {
            commit: reference::<Commit>(version),
            tree: reference::<Tree>(version),
            builds: vec![Seq::new(4)],
            modules: vec![reference::<Blob>(version)],
            publish: 1,
            kinds: kinds.iter().copied().map(KindName::new).collect(),
            promoted: true,
        }
    }

    /// The scan of a journal that deployed `kinds` as one module before [`StagePinned`] was recorded.
    fn legacy_deploy(kinds: &[&'static str]) -> JournalScanState {
        let mut scan = JournalScanState::default();
        scan.on_build_deployed(Seq::new(5), &deploy("module", kinds));

        scan
    }

    /// The desk, as the board pins it by default.
    fn desk_pin() -> PinnedScreen {
        PinnedScreen {
            name: PinName::new("desk"),
            kind: KindName::new("bloomery.desk"),
            layer: PinLayer::Top,
            actor: ActorPath::new("screens/desk"),
        }
    }

    /// A pin of `project` by `kind`, at the module named `version`.
    fn pin(project: u32, kind: &'static str, version: &str) -> StagePinned {
        StagePinned {
            stage: ProjectId::new(project),
            kind: KindName::new(kind),
            layer: StagePinLayer::Board,
            at: None,
            modules: vec![reference::<Blob>(version)],
        }
    }

    /// The scan told of the build at `build` of the tree named `version`, which linked the module named `module`.
    fn built(scan: &mut JournalScanState, build: u64, version: &str, module: &str) {
        built_as(scan, build, "screen", version, module);
    }

    /// As [`built`], of the crate `target`.
    fn built_as(scan: &mut JournalScanState, build: u64, target: &'static str, version: &str, module: &str) {
        let (build, target) = (Seq::new(build), Str::from_static(target));
        let (toolchain, base, graph) = (reference("toolchain"), reference("base"), reference("graph"));
        let tree = reference::<Tree>(version);
        scan.on_build_requested(build, BuildRequested { target: target.clone(), tree, toolchain, base, graph });
        let (wasm, diagnostics) = (reference::<Blob>(module), Str::empty());
        scan.on_build_completed(&BuildCompleted { build, target, wasm, diagnostics, cached_steps: 0, ran_steps: 1 });
    }

    /// The modules of each group `scan` restores, in order, and the projects it pins with them.
    fn restored(scan: &JournalScanState) -> Vec<(Vec<Ref<Blob>>, Vec<u32>)> {
        let plan = scan.build_restore_plan(&[]);

        plan.groups
            .into_iter()
            .map(|group| (group.modules, group.pins.iter().map(|pin| pin.stage.0).collect()))
            .collect()
    }

    fn pinned_kinds(plan: &RestorePlan) -> Vec<&str> {
        plan.groups.iter().flat_map(|group| &group.pins).map(|pin| pin.kind.as_str()).collect()
    }

    #[test]
    fn a_pinned_kind_is_restored_as_its_last_deploy_left_it() {
        // Catches a restart publishing the module a project was pinned at over one deployed since, of its own kind or
        // through another project, or the modules of two deploys in the order of the projects they are pinned in.
        let (left, right, shared) = ("bloomery.left", "bloomery.right", "bloomery.shared");
        let mut scan = JournalScanState::default();
        scan.on_build_deployed(Seq::new(10), &deploy("first", &[left]));
        scan.on_stage_pinned(pin(1, left, "first"));
        scan.on_build_deployed(Seq::new(20), &deploy("second", &[left]));
        scan.on_stage_pinned(pin(2, left, "second"));
        scan.on_build_deployed(Seq::new(30), &deploy("third", &[left, shared]));
        assert_eq!(restored(&scan), [(vec![reference("third")], vec![1, 2])]);

        scan.on_build_deployed(Seq::new(40), &deploy("fourth", &[right, shared]));
        scan.on_stage_pinned(pin(3, right, "fourth"));
        scan.on_build_deployed(Seq::new(50), &deploy("fifth", &[left, shared]));
        assert_eq!(restored(&scan), [(vec![reference("fourth")], vec![3]), (vec![reference("fifth")], vec![1, 2])]);
    }

    #[test]
    fn a_rebuild_stands_for_the_deploy_it_rebuilt_and_for_none_after_it() {
        // Catches a stage rebuilt for a newer base restored from its stale module again, and rebuilt at every launch, and
        // the rebuild an earlier launch made of a version since deployed over, and pinned, taken for the live one.
        let kind = "bloomery.pong";
        let mut scan = JournalScanState::default();
        built(&mut scan, 1, "first", "first");
        scan.on_build_deployed(Seq::new(10), &deploy("first", &[kind]));
        scan.on_stage_pinned(pin(1, kind, "first"));
        built(&mut scan, 11, "second", "second");
        scan.on_build_deployed(Seq::new(20), &deploy("second", &[kind]));
        built(&mut scan, 21, "first", "first rebuilt");
        scan.on_stage_pinned(pin(1, kind, "first rebuilt"));
        assert_eq!(restored(&scan), [(vec![reference("second")], vec![1])]);

        built(&mut scan, 31, "second", "second rebuilt");
        assert_eq!(restored(&scan), [(vec![reference("second rebuilt")], vec![1])]);
    }

    #[test]
    fn a_deploy_that_pins_nothing_is_restored_while_it_is_the_last_or_makes_a_default_screen() {
        // Catches a deployed edit of the desk, or of any bundle of several kinds, lost at a restart as no project is
        // pinned by it, and a bundle of the release published again after a rollback to it.
        let desk = desk_pin();
        let modules = |scan: &JournalScanState| -> Vec<Vec<Ref<Blob>>> {
            scan.build_restore_plan(slice::from_ref(&desk)).groups.into_iter().map(|group| group.modules).collect()
        };
        let mut scan = JournalScanState::default();
        scan.on_build_deployed(Seq::new(10), &deploy("desk", &["bloomery.desk", "bloomery.desk.helper"]));
        scan.on_build_deployed(Seq::new(20), &deploy("agents", &["bloomery.human", "bloomery.medic"]));
        scan.on_build_deployed(Seq::new(30), &deploy("viewers", &["ichor.viewer", "ichor.baker"]));
        assert_eq!(modules(&scan), [vec![reference("desk")], vec![reference("viewers")]]);

        scan.on_build_deployed(
            Seq::new(40),
            &BuildDeployed { builds: Vec::new(), ..deploy("release", &["bloomery.desk"]) },
        );
        assert_eq!(modules(&scan), Vec::<Vec<Ref<Blob>>>::new());
    }

    #[test]
    fn a_deploy_an_earlier_launch_put_back_stays_put_back() {
        // Catches the first launch to keep deploys bringing back a desk from long before, which no launch since had
        // restored; one that leaves what was live in the last, or was deployed since; and a project's own screen held
        // to the module its pin names as they are.
        let desk = desk_pin();
        let modules = |scan: &JournalScanState| -> Vec<Vec<Ref<Blob>>> {
            scan.build_restore_plan(slice::from_ref(&desk)).groups.into_iter().map(|group| group.modules).collect()
        };
        let pong = "bloomery.pong";
        let mut scan = JournalScanState::default();
        scan.on_build_deployed(Seq::new(10), &deploy("pong 1", &[pong]));
        scan.on_stage_pinned(pin(1, pong, "pong 1"));
        scan.on_build_deployed(Seq::new(20), &deploy("pong 2", &[pong]));
        scan.on_build_deployed(Seq::new(30), &deploy("desk 1", &["bloomery.desk"]));
        scan.on_build_deployed(Seq::new(40), &deploy("viewers", &["ichor.viewer", "ichor.baker"]));
        scan.on_booted(Seq::new(50));
        assert_eq!(modules(&scan), [vec![reference("pong 2")]], "that launch restored neither of the others");

        let mut since = scan.clone();
        since.on_build_deployed(Seq::new(60), &deploy("desk 2", &["bloomery.desk"]));
        for launch in [70, 80] {
            assert_eq!(modules(&since), [vec![reference("pong 2")], vec![reference("desk 2")]]);
            since.deploys.keep();
            since.on_booted(Seq::new(launch));
        }

        let mut last = JournalScanState::default();
        last.on_build_deployed(Seq::new(30), &deploy("desk 1", &["bloomery.desk"]));
        last.on_booted(Seq::new(50));
        assert_eq!(modules(&last), [vec![reference("desk 1")]], "that launch had restored the last deploy");
    }

    #[test]
    fn a_crate_is_the_user_s_as_last_deployed_unless_that_was_put_back_or_rolled_back() {
        // Catches the first launch to record its guests bringing back a stage or an agent from long before, which a
        // launch since had put back; one that loses what that launch left live, or what was deployed since; a later
        // launch taking them for put back; and a preview left, or a rebuild, not told from the deploy it came of.
        let crates = |scan: &JournalScanState| -> Vec<(Str, Ref<Blob>)> {
            let deployed = scan.deployed_crates().into_iter();
            deployed.map(|(name, module)| (Str::copy_str(name.as_str()), module)).collect()
        };
        let at = |name: &'static str, module: &str| (Str::from_static(name), reference::<Blob>(module));
        let deployed = |scan: &mut JournalScanState, seq: u64, target: &'static str, version: &str| {
            built_as(scan, seq, target, version, version);
            let builds = vec![Seq::new(seq)];
            scan.on_build_deployed(Seq::new(seq + 1), &BuildDeployed { builds, ..deploy(version, &[target]) });
        };
        let mut scan = JournalScanState::default();
        deployed(&mut scan, 10, "agents", "agents 1");
        deployed(&mut scan, 20, "pong", "pong 1");
        scan.on_stage_pinned(pin(1, "pong", "pong 1"));
        deployed(&mut scan, 30, "sandbox", "sandbox 1");
        deployed(&mut scan, 40, "arcade", "arcade 1");
        assert_eq!(crates(&scan).len(), 4, "no launch has put any back");

        scan.on_booted(Seq::new(50));
        let live = [at("arcade", "arcade 1"), at("pong", "pong 1")];
        assert_eq!(crates(&scan), live, "the last deploy and a pinned one were published again, and no other");

        deployed(&mut scan, 60, "sandbox", "sandbox 2");
        scan.bundled_guests = BundledGuestsHead::At(reference("guests"));
        scan.on_booted(Seq::new(70));
        let live = [at("arcade", "arcade 1"), at("pong", "pong 1"), at("sandbox", "sandbox 2")];
        assert_eq!(crates(&scan), live, "a launch that records its guests puts none back");

        deployed(&mut scan, 80, "pong", "preview");
        assert_eq!(crates(&scan)[1], at("pong", "preview"));
        let sandbox = BuildDeployed { builds: vec![Seq::new(60)], ..deploy("sandbox 2", &["sandbox"]) };
        scan.on_build_deployed(Seq::new(90), &sandbox);
        assert_eq!(crates(&scan), live, "the preview is left");
        built_as(&mut scan, 100, "sandbox", "sandbox 2", "sandbox 2 again");
        let last = LinkedModule { module: reference("sandbox 2 again"), built: Seq::new(100) };
        let modules = scan.built_modules();
        assert_eq!(modules[&reference("sandbox 2")], BuiltModule::Deployed(last));
        assert_eq!(modules[&reference("preview")], BuiltModule::Withdrawn);
    }

    #[test]
    fn a_desk_that_does_not_last_is_left_and_one_cut_short_is_tried_once_more() {
        // Catches a deployed desk that faults restored at every launch, one good desk lost to a single quit before it
        // stood or a single fault after it had, two such launches with a good one between them counted as in a row, and
        // the shipped desk's fault held against a deploy no launch had restored.
        use TrialOutcome::{Begun, Faulted, Ready, Unpublished};
        let desk = desk_pin();
        let restores = |scan: &JournalScanState| !scan.build_restore_plan(slice::from_ref(&desk)).groups.is_empty();
        let told = |scan: &JournalScanState| !scan.deploys.newly_left().is_empty();
        let tried = |outcome| DeployedScreenTried { kind: desk.kind.clone(), outcome };
        // What each session after the deploy tried of it, the one that deployed it first, and whether it is restored
        // then.
        let cases: [(&[&[TrialOutcome]], bool); 20] = [
            (&[&[]], true),
            (&[&[Ready]], true),
            (&[&[Faulted]], false),
            (&[&[Ready, Faulted]], true),
            (&[&[Ready, Faulted], &[Begun, Ready, Faulted]], false),
            (&[&[], &[Begun, Ready]], true),
            (&[&[], &[Begun, Faulted]], false),
            (&[&[], &[Begun]], true),
            (&[&[], &[Begun], &[Begun]], false),
            (&[&[], &[Begun, Ready, Faulted]], true),
            (&[&[], &[Begun, Ready, Faulted], &[Begun]], false),
            (&[&[], &[Begun], &[Begun, Ready, Faulted]], false),
            (&[&[], &[Begun], &[Begun, Faulted]], false),
            (&[&[], &[Begun], &[Begun, Ready], &[Begun]], true),
            (&[&[], &[Begun], &[Begun, Ready], &[Begun], &[Begun]], false),
            // Not run by a launch: one of a module the library refused, and one of the shipped desk.
            (&[&[], &[Begun, Unpublished], &[Begun]], true),
            (&[&[], &[Begun], &[Begun, Unpublished], &[Begun]], false),
            (&[&[], &[Faulted], &[Faulted]], true),
            (&[&[], &[Begun], &[Faulted], &[Begun]], false),
            // Published again by one launch, as when it is rebuilt.
            (&[&[], &[Begun, Begun]], true),
        ];
        for (sessions, stands) in cases {
            let mut scan = JournalScanState::default();
            scan.deploys.keep();
            scan.on_build_deployed(Seq::new(10), &deploy("desk 1", &["bloomery.desk"]));
            for (session, outcomes) in (0_u64..).zip(sessions) {
                if session > 0 {
                    assert!(restores(&scan), "{sessions:?} is left before launch {session}");
                    scan.on_booted(Seq::new(10 + session));
                }
                for &outcome in *outcomes {
                    scan.deploys.tried(&tried(outcome));
                }
            }
            assert_eq!(restores(&scan), stands, "{sessions:?}");
            assert_eq!(told(&scan), !stands, "{sessions:?}");

            scan.on_booted(Seq::new(30));
            assert_eq!(restores(&scan), stands, "{sessions:?} holds at the launch after");
            assert!(!told(&scan), "{sessions:?} is told once");

            let mut again = scan.clone();
            again.on_build_deployed(Seq::new(40), &deploy("desk 1", &["bloomery.desk"]));
            assert!(restores(&again), "{sessions:?}: the same build deployed again is given a new trial");

            scan.on_build_deployed(Seq::new(40), &deploy("desk 2", &["bloomery.desk"]));
            assert!(restores(&scan), "{sessions:?}: a new build is not judged by the one before it");
        }
    }

    #[test]
    fn a_preview_left_is_not_restored() {
        // Catches a discarded preview live again after a restart, as its deploy is the last to have made its kinds.
        let (pong, arcade) = ("bloomery.pong", "bloomery.arcade");
        let mut scan = JournalScanState::default();
        scan.on_build_deployed(Seq::new(10), &deploy("pong", &[pong]));
        scan.on_stage_pinned(pin(1, pong, "pong"));
        scan.on_build_deployed(Seq::new(20), &deploy("arcade", &[arcade]));
        scan.on_stage_pinned(pin(2, arcade, "arcade"));
        scan.on_build_deployed(Seq::new(30), &deploy("preview", &[pong]));
        scan.on_build_deployed(Seq::new(40), &deploy("arcade", &[arcade]));

        assert_eq!(restored(&scan), [(vec![reference("pong")], vec![1]), (vec![reference("arcade")], vec![2])]);
    }

    #[test]
    fn a_legacy_bundle_pins_only_the_kind_a_recorded_pin_names() {
        // Catches the fallback for journals that predate `StagePinned` guessing a project for every kind of a
        // multi-actor bundle, or losing the one its deploy named.
        let mut scan = legacy_deploy(&["bloomery.viewer", "ichor.mesh.baker", "ichor.render.stage"]);
        assert!(pinned_kinds(&scan.build_restore_plan(&[])).is_empty(), "nothing says which kind is the screen");

        scan.legacy_pin_hints.push(LegacyPinHint {
            name: PinName::new("project-1"),
            kind: Some(KindName::new("bloomery.viewer")),
            layer: None,
            at: None,
        });
        assert_eq!(pinned_kinds(&scan.build_restore_plan(&[])), ["bloomery.viewer"]);
    }

    #[test]
    fn a_group_shared_by_projects_shelves_only_the_one_put_away() {
        // Catches an archived project taking its bundle's other project down with it, or being pinned alongside it.
        let mut scan = legacy_deploy(&["bloomery.left", "bloomery.right"]);
        for (name, kind) in [("project-1", "bloomery.left"), ("project-2", "bloomery.right")] {
            scan.legacy_pin_hints.push(LegacyPinHint {
                name: PinName::new(name),
                kind: Some(KindName::new(kind)),
                layer: None,
                at: None,
            });
        }
        scan.project_roster.insert(ProjectId::new(1), ProjectRosterState::Archived);

        let plan = scan.build_restore_plan(&[]);
        assert_eq!(pinned_kinds(&plan), ["bloomery.right"]);
        assert_eq!(plan.shelved.keys().copied().collect::<Vec<_>>(), [ProjectId::new(1)]);
        assert_eq!(plan.shelved[&ProjectId::new(1)].pins[0].kind.as_str(), "bloomery.left");
    }

    #[test]
    fn build_restore_plan_excludes_viewer_and_helper_kinds_from_legacy_recovery() {
        // Catches single-actor viewer bundles or hinted viewer screens being recovered as phantom projects in the
        // sidebar even when present in `deployed.kinds`.
        let mut viewer_only = legacy_deploy(&["ichor.viewer.character"]);
        viewer_only.exclude_non_stage_kinds([KindName::new("ichor.viewer.character")]);
        assert!(pinned_kinds(&viewer_only.build_restore_plan(&[])).is_empty());

        let mut mixed = legacy_deploy(&["bloomery.pong", "ichor.viewer.character", "ichor.render.stage"]);
        for (name, kind) in [("project-1", "bloomery.pong"), ("viewer-0", "ichor.viewer.character")] {
            mixed.legacy_pin_hints.push(LegacyPinHint {
                name: PinName::new(name),
                kind: Some(KindName::new(kind)),
                layer: None,
                at: None,
            });
        }
        mixed.exclude_non_stage_kinds([KindName::new("ichor.viewer.character"), KindName::new("ichor.render.stage")]);

        let plan = mixed.build_restore_plan(&[]);
        assert_eq!(pinned_kinds(&plan), ["bloomery.pong"]);

        let extra = BTreeSet::from([KindName::new("bloomery.pong")]);
        assert!(pinned_kinds(&mixed.build_restore_plan_excluding(&[], &extra)).is_empty());
    }
}
