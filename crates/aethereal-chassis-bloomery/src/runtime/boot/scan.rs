//! Journal scan accumulator and deployed user-stage restoration planner for [`Boot`](super::Boot).

use super::super::queue::resolve_stage_pin_layer;
use super::super::release::{ACTIVE_REACTORS, DEPLOYED_SOURCE, RELEASE_HEAD, Release};
use aethereal_bloomery_agent::ACTIVE_AGENTS;
use aethereal_bloomery_build::{BuildCompleted, BuildGraph, BuildRequested};
use aethereal_bloomery_journal::{Blob, Entry, HeadMoved, HeadRef, ProjectId, Ref, Seq};
use aethereal_bloomery_llm::{ToolCallInput, ToolCallSettled};
use aethereal_bloomery_stage::{ACTIVE_STAGES, ProjectRosterChanged, ProjectRosterState};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{AgentCreated, AgentRescoped, AgentScope, BuildDeployed, StagePinLayer, StagePinned};
use aethereal_data::{Budget, Digest, JsonTree, JsonValue, KeyName, KindName, Plain, Str, read_json};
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

/// Latest [`DEPLOYED_SOURCE`] commit observed while scanning the journal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.deployed_head")]
pub enum DeployedHead {
    #[default]
    Unset,
    At(Ref<Commit>),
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

/// One pin to restore onto `CorkBoard` after its module group is published into `Library`.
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
    /// Source provenance matching `modules` 1:1 when every module in the group can be rebuilt against the current
    /// `BASE_LAYER`; empty when source provenance is unavailable.
    pub rebuild_sources: Vec<RebuildSource>,
    /// Source branch associated with this stage (defaults to [`HeadRef::EngineMain`] when no branch hint was recorded).
    pub branch: HeadRef,
    /// Workspace crate directory when known ahead of reading `BuildGraph` (may be empty until `BuildGraph` is read).
    pub crate_dir: Str,
}

/// What boot does with the journal's deployed user stages.
#[derive(Debug, Default)]
pub struct RestorePlan {
    /// Published into `Library` and pinned onto `CorkBoard` now, in order.
    pub groups: Vec<RestoredStageGroup>,
    /// Those of archived and soft-deleted projects, left alone until their owner brings the project back.
    pub shelved: BTreeMap<ProjectId, RestoredStageGroup>,
}

/// Folded journal state collected by [`Boot`](super::Boot) in one sequential scan before seeding, refreshing, or
/// restoring deployed user stages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.journal_scan_state")]
pub struct JournalScanState {
    pub release_head: ReleaseHead,
    pub active_reactors: ActiveReactorsHead,
    pub active_stages: ActiveStagesHead,
    pub active_agents: ActiveAgentsHead,
    pub deployed_head: DeployedHead,
    pub deploys_by_commit: BTreeMap<Ref<Commit>, BuildDeployed>,
    pub stage_pins: BTreeMap<ProjectId, StagePinned>,
    pub project_roster: BTreeMap<ProjectId, ProjectRosterState>,
    pub project_stages: Vec<ProjectId>,
    pub legacy_pin_hints: Vec<LegacyPinHint>,
    pub legacy_crate_dirs: Vec<LegacyCrateDirHint>,
    pub build_requests: BTreeMap<Seq, BuildSourceOrigin>,
    pub module_origins: BTreeMap<Ref<Blob>, BuildSourceOrigin>,
    pub module_trees: BTreeMap<Ref<Blob>, Ref<Tree>>,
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
                .on(|deployed: BuildDeployed| self.on_build_deployed(deployed))
                .on(|pinned: StagePinned| self.on_stage_pinned(pinned))
                .on(|changed: ProjectRosterChanged| self.on_project_roster_changed(changed))
                .on(|created: AgentCreated| self.record_project_scope(created.scope))
                .on(|rescoped: AgentRescoped| self.record_project_scope(rescoped.scope))
                .on(|settled: ToolCallSettled| self.on_tool_settled(&settled));
        }
    }

    /// Marks viewer screen and helper actor kinds so legacy cold-boot recovery never turns them into phantom project
    /// stages in the sidebar (Bloomery ADR-0004).
    pub fn exclude_non_stage_kinds<I: IntoIterator<Item = KindName>>(&mut self, kinds: I) {
        self.non_stage_kinds.extend(kinds);
    }

    /// Computes the deployed user-stage module groups to publish into `Library` and pin onto `CorkBoard` on cold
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

    /// Whether one of `kinds` other than `kind` is the screen another project is pinned by.
    #[must_use]
    pub fn pins_another_of(&self, kinds: &BTreeSet<KindName>, kind: &KindName) -> bool {
        self.stage_pins.values().any(|pinned| pinned.kind != *kind && kinds.contains(&pinned.kind))
    }

    /// Every deployed module group with the pins it supplies, whichever projects are put away.
    fn restorable_groups(
        &self,
        default_screens: &[PinnedScreen],
        extra_non_stage_kinds: &BTreeSet<KindName>,
    ) -> Vec<RestoredStageGroup> {
        let mut groups: Vec<RestoredStageGroup> = Vec::new();
        let mut covered_kinds: BTreeSet<KindName> = BTreeSet::new();
        let mut used_names: BTreeSet<Str> =
            default_screens.iter().map(|screen| Str::copy_str(screen.name.key().as_str())).collect();
        let mut used_projects: BTreeSet<ProjectId> = BTreeSet::new();

        for pinned in self.stage_pins.values() {
            if pinned.modules.is_empty() {
                continue;
            }
            let pin_label = pinned.stage.pin_label();
            let Some(pin_name) = parse_pin_name(pin_label.as_str()) else {
                continue;
            };
            let requested_layer = from_stage_pin_layer(pinned.layer);
            let layer = resolve_stage_pin_layer(&pin_name, Some(requested_layer)).unwrap_or(PinLayer::Board);
            let already_on_board =
                default_screens.iter().any(|screen| screen.name == pin_name && screen.kind == pinned.kind);
            used_projects.insert(pinned.stage);
            let pins = if already_on_board {
                Vec::new()
            } else {
                used_names.insert(pin_label);
                vec![RestoredPin {
                    stage: pinned.stage,
                    name: pin_name,
                    kind: pinned.kind.clone(),
                    layer,
                    at: pinned.at,
                }]
            };
            let rebuild_sources = self.resolve_rebuild_sources(&pinned.modules, &pins);
            let (branch, crate_dir) = self.resolve_stage_source_metadata(&pins, &rebuild_sources);
            covered_kinds.insert(pinned.kind.clone());
            groups.push(RestoredStageGroup {
                modules: pinned.modules.clone(),
                pins,
                rebuild_sources,
                branch,
                crate_dir,
            });
        }

        let DeployedHead::At(deployed_commit) = self.deployed_head else {
            return groups;
        };
        let Some(deployed) = self.deploys_by_commit.get(&deployed_commit) else {
            return groups;
        };
        if deployed.builds.is_empty() || deployed.modules.is_empty() {
            return groups;
        }

        // A pinned kind is its bundle's entry screen, so the kinds deployed beside it are its helper actors.
        if deployed.kinds.iter().any(|kind| covered_kinds.contains(kind)) {
            return groups;
        }

        let entry_kinds: Vec<&KindName> = self
            .legacy_entry_kinds(&deployed.kinds)
            .into_iter()
            .filter(|kind| !self.non_stage_kinds.contains(*kind) && !extra_non_stage_kinds.contains(*kind))
            .collect();
        if entry_kinds.is_empty() {
            return groups;
        }

        let mut pins = Vec::new();
        for kind in entry_kinds {
            if default_screens.iter().any(|screen| &screen.kind == kind) {
                continue;
            }
            let pin = self.recover_legacy_pin(kind, deployed.kinds.len() == 1, &mut used_names, &mut used_projects);
            pins.push(pin);
        }

        let rebuild_sources = self.resolve_rebuild_sources(&deployed.modules, &pins);
        let (branch, crate_dir) = self.resolve_stage_source_metadata(&pins, &rebuild_sources);
        groups.push(RestoredStageGroup { modules: deployed.modules.clone(), pins, rebuild_sources, branch, crate_dir });
        groups
    }

    fn on_head_moved(&mut self, moved: HeadMoved) {
        if moved.symbol == RELEASE_HEAD.symbol() {
            if let Some(reference) = moved.to.typed::<Release>() {
                self.release_head = ReleaseHead::At(reference);
            }
        } else if moved.symbol == ACTIVE_REACTORS.symbol() {
            self.active_reactors = ActiveReactorsHead::At(moved.to.digest());
        } else if moved.symbol == ACTIVE_STAGES.symbol() {
            self.active_stages = ActiveStagesHead::At(moved.to.digest());
        } else if moved.symbol == ACTIVE_AGENTS.symbol() {
            self.active_agents = ActiveAgentsHead::At(moved.to.digest());
        } else if moved.symbol == DEPLOYED_SOURCE.symbol() {
            if let Some(commit) = moved.to.typed::<Commit>() {
                self.deployed_head = DeployedHead::At(commit);
            }
        }
    }

    fn on_build_requested(&mut self, seq: Seq, requested: BuildRequested) {
        self.build_requests
            .insert(seq, BuildSourceOrigin { target: requested.target, tree: requested.tree, graph: requested.graph });
    }

    fn on_build_completed(&mut self, completed: &BuildCompleted) {
        if let Some(origin) = self.build_requests.get(&completed.build).cloned() {
            self.module_origins.insert(completed.wasm, origin);
        }
    }

    fn on_build_deployed(&mut self, deployed: BuildDeployed) {
        if deployed.builds.is_empty() {
            self.stage_pins.clear();
        }
        for &module in &deployed.modules {
            self.module_trees.insert(module, deployed.tree);
        }
        self.deploys_by_commit.insert(deployed.commit, deployed);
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
    use super::*;
    use aethereal_bloomery_journal::ErasedRef;
    use aethereal_data::{Kind, KindId};

    fn reference<K: Kind>(tag: &str) -> Ref<K> {
        ErasedRef::from_parts(K::KEY, KindId::of::<K>(), Digest::of(tag.as_bytes())).typed::<K>().expect("typed ref")
    }

    /// The scan of a journal that deployed `kinds` as one module before [`StagePinned`] was recorded.
    fn legacy_deploy(kinds: &[&'static str]) -> JournalScanState {
        let commit = reference::<Commit>("commit");
        let deployed = BuildDeployed {
            commit,
            tree: reference::<Tree>("tree"),
            builds: vec![Seq::new(4)],
            modules: vec![reference::<Blob>("module")],
            publish: 1,
            kinds: kinds.iter().copied().map(KindName::new).collect(),
            promoted: true,
        };

        JournalScanState {
            deployed_head: DeployedHead::At(commit),
            deploys_by_commit: BTreeMap::from([(commit, deployed)]),
            ..JournalScanState::default()
        }
    }

    fn pinned_kinds(plan: &RestorePlan) -> Vec<&str> {
        plan.groups.iter().flat_map(|group| &group.pins).map(|pin| pin.kind.as_str()).collect()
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
        assert!(viewer_only.build_restore_plan(&[]).groups.is_empty());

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
        let empty_plan = mixed.build_restore_plan_excluding(&[], &extra);
        assert!(empty_plan.groups.is_empty());
    }
}
