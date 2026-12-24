//! Journal scan accumulator and deployed user-stage restoration planner for [`Boot`](super::Boot).

use super::super::queue::resolve_stage_pin_layer;
use super::super::release::{ACTIVE_REACTORS, DEPLOYED_SOURCE, RELEASE_HEAD, Release};
use aethereal_bloomery_journal::{Blob, Entry, HeadMoved, Ref};
use aethereal_bloomery_llm::{ToolCallInput, ToolCallSettled};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_views::{AgentCreated, AgentRescoped, AgentScope, BuildDeployed, StagePinLayer, StagePinned};
use aethereal_data::{Budget, Digest, JsonTree, JsonValue, KeyName, KindName, Plain, Str, read_json, text};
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

/// Latest [`DEPLOYED_SOURCE`] commit observed while scanning the journal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.deployed_head")]
pub enum DeployedHead {
    #[default]
    Unset,
    At(Ref<Commit>),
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

/// One pin to restore onto `CorkBoard` after its module group is published into `Library`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.restored_pin")]
pub struct RestoredPin {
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
}

/// Folded journal state collected by [`Boot`](super::Boot) in one sequential scan before seeding, refreshing, or
/// restoring deployed user stages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.journal_scan_state")]
pub struct JournalScanState {
    pub release_head: ReleaseHead,
    pub active_reactors: ActiveReactorsHead,
    pub deployed_head: DeployedHead,
    pub deploys_by_commit: BTreeMap<Ref<Commit>, BuildDeployed>,
    pub stage_pins: BTreeMap<Str, StagePinned>,
    pub project_stages: Vec<Str>,
    pub legacy_pin_hints: Vec<LegacyPinHint>,
}

impl JournalScanState {
    /// Folds one page of journal entries into the scan accumulator.
    pub fn apply_page(&mut self, page: &[Entry]) {
        let empty = BTreeMap::new();
        for entry in page {
            let _ = entry
                .dispatch(&empty)
                .on(|moved: HeadMoved| self.on_head_moved(moved))
                .on(|deployed: BuildDeployed| self.on_build_deployed(deployed))
                .on(|pinned: StagePinned| self.on_stage_pinned(pinned))
                .on(|created: AgentCreated| self.record_project_scope(&created.scope))
                .on(|rescoped: AgentRescoped| self.record_project_scope(&rescoped.scope))
                .on(|settled: ToolCallSettled| self.on_tool_settled(&settled));
        }
    }

    /// Computes the ordered list of deployed user-stage module groups to publish into `Library` and pin onto
    /// `CorkBoard` on cold restart. Returns an empty list on freshly seeded genesis journals.
    #[must_use]
    pub fn build_restore_plan(&self, default_screens: &[PinnedScreen]) -> Vec<RestoredStageGroup> {
        let mut groups: Vec<RestoredStageGroup> = Vec::new();
        let mut covered_kinds: BTreeSet<KindName> = BTreeSet::new();
        let mut used_names: BTreeSet<Str> =
            default_screens.iter().map(|screen| Str::copy_str(screen.name.key().as_str())).collect();

        for pinned in self.stage_pins.values() {
            if pinned.modules.is_empty() {
                continue;
            }
            let Some(pin_name) = parse_pin_name(pinned.name.as_str()) else {
                continue;
            };
            let requested_layer = from_stage_pin_layer(pinned.layer);
            let layer = resolve_stage_pin_layer(&pin_name, Some(requested_layer)).unwrap_or(PinLayer::Board);
            let already_on_board =
                default_screens.iter().any(|screen| screen.name == pin_name && screen.kind == pinned.kind);
            let pins = if already_on_board {
                Vec::new()
            } else {
                used_names.insert(Str::copy_str(pin_name.key().as_str()));
                vec![RestoredPin { name: pin_name, kind: pinned.kind.clone(), layer, at: pinned.at }]
            };
            covered_kinds.insert(pinned.kind.clone());
            groups.push(RestoredStageGroup { modules: pinned.modules.clone(), pins });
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

        let uncovered_kinds: Vec<KindName> =
            deployed.kinds.iter().filter(|kind| !covered_kinds.contains(*kind)).cloned().collect();
        if uncovered_kinds.is_empty() {
            return groups;
        }

        let mut pins = Vec::new();
        for kind in &uncovered_kinds {
            if default_screens.iter().any(|screen| &screen.kind == kind) {
                continue;
            }
            let pin = self.recover_legacy_pin(kind, uncovered_kinds.len() == 1, &mut used_names);
            pins.push(pin);
        }

        groups.push(RestoredStageGroup { modules: deployed.modules.clone(), pins });
        groups
    }

    fn on_head_moved(&mut self, moved: HeadMoved) {
        if moved.symbol == RELEASE_HEAD.symbol() {
            if let Some(reference) = moved.to.typed::<Release>() {
                self.release_head = ReleaseHead::At(reference);
            }
        } else if moved.symbol == ACTIVE_REACTORS.symbol() {
            self.active_reactors = ActiveReactorsHead::At(moved.to.digest());
        } else if moved.symbol == DEPLOYED_SOURCE.symbol() {
            if let Some(commit) = moved.to.typed::<Commit>() {
                self.deployed_head = DeployedHead::At(commit);
            }
        }
    }

    fn on_build_deployed(&mut self, deployed: BuildDeployed) {
        if deployed.builds.is_empty() {
            self.stage_pins.clear();
        }
        self.deploys_by_commit.insert(deployed.commit, deployed);
    }

    fn on_stage_pinned(&mut self, pinned: StagePinned) {
        self.stage_pins.insert(pinned.name.clone(), pinned);
    }

    fn record_project_scope(&mut self, scope: &AgentScope) {
        let AgentScope::Project(project) = scope else {
            return;
        };
        if project.is_empty() || project.as_str() == "void" {
            return;
        }
        if !self.project_stages.iter().any(|existing| existing == project) {
            self.project_stages.push(project.clone());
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
        if let Some(hint) = hint {
            self.legacy_pin_hints.push(hint);
        }
    }

    fn recover_legacy_pin(&self, kind: &KindName, sole_kind: bool, used_names: &mut BTreeSet<Str>) -> RestoredPin {
        if let Some(hint) = self
            .legacy_pin_hints
            .iter()
            .rev()
            .find(|hint| hint.kind.as_ref() == Some(kind) || (sole_kind && hint.kind.is_none()))
        {
            let name = hint.name.clone();
            let layer = resolve_stage_pin_layer(&name, hint.layer).unwrap_or(PinLayer::Board);
            used_names.insert(Str::copy_str(name.key().as_str()));
            return RestoredPin { name, kind: kind.clone(), layer, at: hint.at };
        }

        if let Some(project) = self.project_stages.iter().find(|stage| !used_names.contains(*stage)) {
            if let Some(name) = parse_pin_name(project.as_str()) {
                used_names.insert(project.clone());
                return RestoredPin { name, kind: kind.clone(), layer: PinLayer::Board, at: None };
            }
        }

        let mut ordinal = 1_u32;
        loop {
            let candidate = text!("stage-{ordinal}");
            if used_names.insert(candidate.clone()) {
                let name = parse_pin_name(candidate.as_str()).unwrap_or_else(|| PinName::new("stage-1"));
                return RestoredPin { name, kind: kind.clone(), layer: PinLayer::Board, at: None };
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
