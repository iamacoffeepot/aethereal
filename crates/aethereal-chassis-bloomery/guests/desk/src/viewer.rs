//! Desk-side file viewer view-models, viewer picker actions, built-in `Hex` formatting, and
//! `Settings -> File Viewers` projection (Bloomery ADR-0004).

use crate::Desk;
use crate::desk_state::SettingsTab;
use crate::items::{DeployedStageMenuItem, OpenStageTabItem};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_journal::{HeadRef, StageId};
use aethereal_bloomery_stage::{
    BinaryKindBadge, BuiltinViewer, OpenStageTab, PROBE_PIN_DEADLINE_MILLIS, PaneId, ProbeActiveViewerPin,
    ProbePinReply, ResolvedFileViewer, StageBus, StageBusCommand, StageInputKind, StageManifest, StageTabId,
    StageViewerAction, ViewerCandidate, ViewerDefaultScope, ViewerKind, ViewerMatcher, ViewerOrigin, ViewerSpec,
};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{KindKey, KindName, Plain, Str, text};
use aethereal_math::Vec2;
use core::time::Duration;

/// Maximum bytes rendered in the built-in `Hex` fallback view (64 KiB = 4,096 rows of 16 bytes) so huge
/// files remain smooth inside Desk's virtualized scroll list.
const MAX_HEX_PREVIEW_BYTES: usize = 64 * 1024;

/// Ask context correlating an in-flight [`ProbeActiveViewerPin`] with the dropped `:pin_N:` id on `Desk`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.probing_viewer_pin")]
pub struct DeskViewerPinProbe {
    pub pin_id: u32,
    pub viewer_kind: KindName,
    pub path: Str,
}

/// One row inside the viewer picker in `file_stage_header`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerMenuCandidateItem {
    pub id: u64,
    pub label: Str,
    pub active: bool,
}

/// One configured matcher-to-viewer default row in `Settings -> File Viewers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerDefaultRowItem {
    pub id: u64,
    pub scope_label: Str,
    pub matcher_label: Str,
    pub viewer_label: Str,
}

/// One registered viewer card row in `Settings -> File Viewers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredViewerRowItem {
    pub id: u64,
    pub label: Str,
    pub actor_kind: Str,
    pub origin_label: Str,
    pub matchers_label: Str,
    pub probe_pin_label: Str,
}

/// One 16-byte line rendered by the instant built-in `Hex` viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexDumpLineItem {
    pub number: u64,
    pub offset: Str,
    pub hex: Str,
    pub ascii: Str,
}

/// Formats one typed [`ViewerMatcher`] for Settings and dropdown descriptions.
#[must_use]
pub fn format_viewer_matcher(matcher: &ViewerMatcher) -> Str {
    format_viewer_matcher_with_kinds(matcher, &[], &[])
}

/// Formats one typed [`ViewerMatcher`], resolving [`ViewerMatcher::Kind`] to its human-readable [`KindName`] when
/// present in `stages` or `known_kinds`.
#[must_use]
pub fn format_viewer_matcher_with_kinds(
    matcher: &ViewerMatcher,
    stages: &[StageManifest],
    known_kinds: &[KindName],
) -> Str {
    match matcher {
        ViewerMatcher::Kind(key) => {
            for stage in stages {
                if let StageInputKind::BlobKind(name) = &stage.input {
                    if KindKey::name(name) == *key {
                        return Str::copy_str(name.as_str());
                    }
                }
            }
            for name in known_kinds {
                if KindKey::name(name) == *key {
                    return Str::copy_str(name.as_str());
                }
            }
            let b = key.plain_bytes();
            text!(
                "Kind ({:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x})",
                b[0],
                b[1],
                b[2],
                b[3],
                b[4],
                b[5],
                b[6],
                b[7]
            )
        }
        ViewerMatcher::Extension(ext) => text!("*.{}", ext.as_str()),
        ViewerMatcher::AnyEnvelope => Str::from_static("Any Envelope"),
    }
}

/// Formats one [`ViewerKind`] into its human-readable label using registered `specs` when available.
#[must_use]
pub fn format_viewer_kind(kind: &ViewerKind, specs: &[ViewerSpec]) -> Str {
    match kind {
        ViewerKind::Builtin(builtin) => Str::from_static(builtin.label()),
        ViewerKind::Actor(actor_kind) => specs
            .iter()
            .find(|spec| spec.actor_kind == *actor_kind)
            .map_or_else(|| Str::copy_str(actor_kind.as_str()), |spec| spec.label.clone()),
    }
}

/// Formats a [`ViewerDefaultScope`] badge (`Studio` or `Project #N`).
#[must_use]
pub fn format_viewer_scope(scope: ViewerDefaultScope) -> Str {
    match scope {
        ViewerDefaultScope::Studio => Str::from_static("Studio"),
        ViewerDefaultScope::Project(project) => text!("Project #{}", project.number()),
    }
}

/// Builds 16-byte hex + ASCII rows from loaded file lines for the instant built-in `Hex` view.
#[must_use]
pub fn format_hex_dump_lines(lines: &[Str]) -> Vec<HexDumpLineItem> {
    let mut raw = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if raw.len() >= MAX_HEX_PREVIEW_BYTES {
            break;
        }
        let remaining = MAX_HEX_PREVIEW_BYTES.saturating_sub(raw.len());
        let bytes = line.as_str().as_bytes();
        let take = bytes.len().min(remaining);
        raw.extend_from_slice(&bytes[..take]);
        if idx + 1 < lines.len() && raw.len() < MAX_HEX_PREVIEW_BYTES {
            raw.push(b'\n');
        }
    }

    if raw.is_empty() {
        return vec![HexDumpLineItem {
            number: 0,
            offset: Str::from_static("00000000"),
            hex: Str::from_static("(empty)"),
            ascii: Str::empty(),
        }];
    }

    let mut rows = Vec::with_capacity(raw.len().div_ceil(16));
    for (row_idx, chunk) in raw.chunks(16).enumerate() {
        let offset_val = row_idx.saturating_mul(16);
        let mut hex_buf = String::with_capacity(49);
        let mut ascii_buf = String::with_capacity(16);
        for i in 0..16 {
            if i == 8 {
                hex_buf.push(' ');
            }
            if let Some(&byte) = chunk.get(i) {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                hex_buf.push(char::from(HEX[usize::from(byte >> 4)]));
                hex_buf.push(char::from(HEX[usize::from(byte & 0x0f)]));
                hex_buf.push(' ');
                let ch = if (0x20..=0x7e).contains(&byte) {
                    char::from(byte)
                } else {
                    '.'
                };
                ascii_buf.push(ch);
            } else {
                hex_buf.push_str("   ");
            }
        }
        rows.push(HexDumpLineItem {
            number: u64::try_from(row_idx).unwrap_or(u64::MAX),
            offset: text!("{offset_val:08x}"),
            hex: Str::copy_str(hex_buf.trim_end()),
            ascii: Str::copy_str(&ascii_buf),
        });
    }
    rows
}

fn default_builtin_candidates() -> Vec<ViewerCandidate> {
    vec![
        ViewerCandidate {
            kind: ViewerKind::Builtin(BuiltinViewer::Text),
            label: Str::from_static(BuiltinViewer::Text.label()),
            supports_probe_pin: false,
        },
        ViewerCandidate {
            kind: ViewerKind::Builtin(BuiltinViewer::Hex),
            label: Str::from_static(BuiltinViewer::Hex.label()),
            supports_probe_pin: false,
        },
    ]
}

impl Desk {
    /// Resolves a Merkle head ref name (from `Journal::ReadBranches`) to its typed [`HeadRef`] using known engine,
    /// project, and agent heads before falling back to an explicit user [`HeadRef::Branch`].
    #[must_use]
    pub fn head_ref_for_file_branch(&self, branch: &str, stage: StageId) -> HeadRef {
        let trimmed = branch.trim();
        if trimmed.is_empty() {
            return match stage {
                StageId::Void => HeadRef::EngineMain,
                StageId::Project(project) => HeadRef::Project(project),
            };
        }
        if trimmed == HeadRef::EngineMain.to_ref_name().as_str() {
            return HeadRef::EngineMain;
        }
        if trimmed == HeadRef::EngineDeployed.to_ref_name().as_str() {
            return HeadRef::EngineDeployed;
        }
        if trimmed == HeadRef::EngineUpstream.to_ref_name().as_str() {
            return HeadRef::EngineUpstream;
        }
        if let StageId::Project(project) = stage {
            let candidate = HeadRef::Project(project);
            if trimmed == candidate.to_ref_name().as_str() {
                return candidate;
            }
        }
        for project_info in &self.stage_hub.stages {
            if let StageId::Project(project) = project_info.id {
                let candidate = HeadRef::Project(project);
                if trimmed == candidate.to_ref_name().as_str() {
                    return candidate;
                }
            }
        }
        for agent in &self.stage_hub.agents {
            if trimmed == agent.branch.to_ref_name().as_str() {
                return agent.branch.clone();
            }
        }
        HeadRef::Branch(Str::copy_str(trimmed.strip_prefix("branch/").unwrap_or(trimmed)))
    }

    /// Returns the host-resolved viewer state matching the currently focused open file tab, if any: a diff tab has none,
    /// as a viewer shows the file and not the change to it.
    #[must_use]
    pub fn active_resolved_file_viewer(&self) -> Option<&ResolvedFileViewer> {
        let active_target = self.stage_hub.viewer.active_target.as_ref()?;
        let active_tab = self.active_open_file_tab().filter(|tab| !tab.diff_mode.is_diff())?;
        if active_target.stage == self.active_stage_id() && active_target.path.as_str() == active_tab.path.as_str() {
            Some(active_target)
        } else {
            None
        }
    }

    /// Currently active [`ViewerKind`] for the focused file tab (defaults to built-in `Text` while host resolution is
    /// pending or unavailable).
    #[must_use]
    pub fn active_file_viewer_kind(&self) -> ViewerKind {
        self.active_resolved_file_viewer()
            .map_or(ViewerKind::Builtin(BuiltinViewer::Text), |resolved| resolved.selected.clone())
    }

    /// Whether the active center file tab is currently rendered by a live `Screens` `Board`-layer viewer actor
    /// underneath Desk's header bar and Markup Canvas.
    #[must_use]
    pub fn is_actor_file_viewer_active(&self) -> bool {
        self.is_file_lens_active() && !self.active_file_viewer_kind().is_builtin()
    }

    /// Whether the active center file tab is currently rendered in Desk's built-in `Hex` view.
    #[must_use]
    pub fn is_hex_file_viewer_active(&self) -> bool {
        self.is_file_lens_active() && self.active_file_viewer_kind() == ViewerKind::Builtin(BuiltinViewer::Hex)
    }

    /// Whether `FileStage` should render its built-in `Hex` scroll view.
    #[must_use]
    pub fn show_file_hex_view(&self) -> bool {
        self.file_has_open_file() && self.is_hex_file_viewer_active()
    }

    /// Name of the active viewer, shown beside a chevron on the quiet hairline viewer picker in `file_stage_header`.
    #[must_use]
    pub fn file_viewer_button_label(&self) -> Str {
        let selected = self.active_file_viewer_kind();
        let candidate = self
            .active_resolved_file_viewer()
            .and_then(|resolved| resolved.candidates.iter().find(|candidate| candidate.kind == selected));
        candidate.map_or_else(
            || format_viewer_kind(&selected, &self.stage_hub.viewer.registered),
            |candidate| candidate.label.clone(),
        )
    }

    /// Ordered candidate list for the viewer picker menu.
    #[must_use]
    pub fn file_view_as_candidates(&self) -> Vec<ViewerMenuCandidateItem> {
        let selected = self.active_file_viewer_kind();
        let source: Vec<ViewerCandidate> = self
            .active_resolved_file_viewer()
            .filter(|resolved| !resolved.candidates.is_empty())
            .map_or_else(default_builtin_candidates, |resolved| resolved.candidates.clone());
        source
            .into_iter()
            .enumerate()
            .map(|(index, candidate)| {
                let active = candidate.kind == selected;
                let id = u64::try_from(index).unwrap_or(u64::MAX);
                ViewerMenuCandidateItem { id, label: candidate.label, active }
            })
            .collect()
    }

    /// Most specific detected [`ViewerMatcher`] for the active file (used by the `"Default for …"` actions).
    #[must_use]
    fn primary_active_file_matcher(&self) -> Option<ViewerMatcher> {
        self.active_resolved_file_viewer().and_then(|resolved| resolved.detected_matchers.first().cloned())
    }

    /// Whether `"Default for project"` should be shown in the viewer picker footer.
    #[must_use]
    pub fn can_set_project_viewer_default(&self) -> bool {
        self.active_stage_id().project().is_some() && self.primary_active_file_matcher().is_some()
    }

    /// Whether `"Default for Studio"` should be shown in the viewer picker footer.
    #[must_use]
    pub fn can_set_studio_viewer_default(&self) -> bool {
        self.primary_active_file_matcher().is_some()
    }

    /// Whether the active file viewer surfaced a calm fallback notice (for example after a viewer actor faulted or was
    /// refused by `Screens`).
    #[must_use]
    pub fn has_file_viewer_fault_notice(&self) -> bool {
        self.active_resolved_file_viewer().and_then(|resolved| resolved.fault_notice.as_ref()).is_some()
    }

    /// Fallback notice text for the active file viewer.
    #[must_use]
    pub fn file_viewer_fault_notice(&self) -> Str {
        self.active_resolved_file_viewer().and_then(|resolved| resolved.fault_notice.clone()).unwrap_or_default()
    }

    /// Projected 16-byte rows for the built-in `Hex` file viewer.
    #[must_use]
    pub fn file_hex_line_items(&self) -> Vec<HexDumpLineItem> {
        if !self.show_file_hex_view() {
            return Vec::new();
        }
        let lines = self.active_open_file_tab().map_or(self.file_open_lines.as_slice(), |tab| tab.lines.as_slice());
        format_hex_dump_lines(lines)
    }

    /// Notifies host `ViewerBridge` that the currently focused open file tab is active in `PaneId::PRIMARY`.
    pub fn notify_viewer_open_active_file(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(tab) = self.active_open_file_tab().cloned() else {
            return Ok(());
        };
        if tab.diff_mode.is_diff() {
            return self.notify_viewer_deactivate(turn);
        }
        let Ok(path) = TreePath::parse(tab.path.as_str()) else {
            return Ok(());
        };
        let stage = self.active_stage_id();
        let head = self.head_ref_for_file_branch(tab.branch.as_str(), stage);
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::OpenFile { pane: PaneId::PRIMARY, stage, head, path }),
            turn,
        )
    }

    /// Notifies host `ViewerBridge` that one open file tab was closed so unused warm viewer slots unpin cleanly.
    pub fn notify_viewer_close_file(
        &mut self,
        stage: StageId,
        raw_path: &str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(path) = TreePath::parse(raw_path) else {
            return Ok(());
        };
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::CloseFile { pane: PaneId::PRIMARY, stage, path }),
            turn,
        )
    }

    /// Suspends the active file viewer in `PaneId::PRIMARY` (for example when switching back to the `Stage` tab).
    pub fn notify_viewer_deactivate(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::DeactivatePane { pane: PaneId::PRIMARY }),
            turn,
        )
    }

    /// When an actor file viewer with `supports_probe_pin` is active and `viewport_point` lies inside its viewport
    /// rectangle, asks `StageBus` -> `ViewerBridge` -> active viewer actor for semantic
    /// [`PinContext`](aethereal_bloomery_stage::PinContext) with a bounded deadline so the already-dropped `:pin_N:`
    /// enriches in-place without stalling the UI.
    pub fn maybe_probe_active_viewer_pin(
        &mut self,
        pin_id: u32,
        viewport_point: Vec2,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.is_sandbox() || !self.is_actor_file_viewer_active() {
            return Ok(());
        }
        let Some(resolved) = self.active_resolved_file_viewer() else {
            return Ok(());
        };
        let Some(viewer_kind) = resolved.selected.actor_kind().cloned() else {
            return Ok(());
        };
        let supports_probe_pin = resolved
            .candidates
            .iter()
            .find(|candidate| candidate.kind == resolved.selected)
            .is_some_and(|candidate| candidate.supports_probe_pin);
        if !supports_probe_pin {
            return Ok(());
        }
        let Some(rect) = self.stage_well_rect_ui() else {
            return Ok(());
        };
        if viewport_point.x < rect.x
            || viewport_point.y < rect.y
            || viewport_point.x > rect.x + rect.width
            || viewport_point.y > rect.y + rect.height
        {
            return Ok(());
        }
        let local_point = Vec2::new(viewport_point.x - rect.x, viewport_point.y - rect.y);
        let file_path = Str::copy_str(resolved.path.as_str());
        let outer_deadline_millis = u64::from(PROBE_PIN_DEADLINE_MILLIS).saturating_add(50);
        let due = turn.now() + Duration::from_millis(outer_deadline_millis);
        turn.to(path::<StageBus>(())).within(due).ask(
            &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: local_point },
            &DeskViewerPinProbe { pin_id, viewer_kind, path: file_path },
        )?;
        Ok(())
    }

    /// Applies an answered [`ProbePinReply`] to the matching composer pin, silently keeping the plain 2D pin on empty
    /// hits, deadlines, or deleted drafts.
    pub fn on_viewer_pin_probed(&mut self, answered: Answered<ProbePinReply>, ctx: DeskViewerPinProbe) {
        if let Answered::Yes(ProbePinReply { context: Some(context) }) = answered {
            let _ = self.enrich_viewer_pin(ctx.pin_id, ctx.viewer_kind, ctx.path, &context);
        }
    }

    /// Whether `Settings -> File Viewers` is the active Settings modal tab.
    #[must_use]
    pub const fn is_settings_tab_file_viewers(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::FileViewers)
    }

    /// Whether at least one per-project or Studio default viewer association is configured.
    #[must_use]
    pub fn has_viewer_defaults(&self) -> bool {
        !self.stage_hub.viewer.defaults.is_empty()
    }

    /// Whether at least one custom actor viewer is registered.
    #[must_use]
    pub fn has_registered_viewers(&self) -> bool {
        !self.stage_hub.viewer.registered.is_empty()
    }

    /// Count badge shown beside `File Viewers` in the Settings nav rail when custom viewers are registered.
    #[must_use]
    pub fn settings_viewer_count_label(&self) -> Str {
        text!("{}", self.stage_hub.viewer.registered.len())
    }

    /// Binary kind badge resolved for the active open file tab (from its decoded blob header or cached tree probe).
    #[must_use]
    pub fn active_file_binary_kind(&self) -> BinaryKindBadge {
        let Some(tab) = self.active_open_file_tab() else {
            return BinaryKindBadge::None;
        };
        if tab.binary_kind.is_present() {
            return tab.binary_kind.clone();
        }
        if let Some(resolved) = self.active_resolved_file_viewer() {
            for matcher in &resolved.detected_matchers {
                if let ViewerMatcher::Kind(key) = matcher {
                    for stage in &self.stage_hub.viewer.stages {
                        if let StageInputKind::BlobKind(name) = &stage.input {
                            if KindKey::name(name) == *key {
                                return BinaryKindBadge::Named(name.clone());
                            }
                        }
                    }
                    for name in &self.stage_hub.viewer.known_kinds {
                        if KindKey::name(name) == *key {
                            return BinaryKindBadge::Named(name.clone());
                        }
                    }
                }
            }
        }
        BinaryKindBadge::None
    }

    /// Whether the active open file tab has a binary kind badge to show in `file_stage_header`.
    #[must_use]
    pub fn show_active_file_binary_kind(&self) -> bool {
        self.active_file_binary_kind().is_present()
    }

    /// Human-readable binary kind badge text for `file_stage_header`.
    #[must_use]
    pub fn active_file_binary_kind_label(&self) -> Str {
        self.active_file_binary_kind().label().map_or_else(Str::empty, Str::copy_str)
    }

    /// Projected configured defaults table rows for `Settings -> File Viewers`.
    #[must_use]
    pub fn viewer_default_rows(&self) -> Vec<ViewerDefaultRowItem> {
        let specs = &self.stage_hub.viewer.registered;
        let stages = &self.stage_hub.viewer.stages;
        let known_kinds = &self.stage_hub.viewer.known_kinds;
        self.stage_hub
            .viewer
            .defaults
            .iter()
            .enumerate()
            .map(|(index, entry)| ViewerDefaultRowItem {
                id: u64::try_from(index).unwrap_or(u64::MAX),
                scope_label: format_viewer_scope(entry.scope),
                matcher_label: format_viewer_matcher_with_kinds(&entry.matcher, stages, known_kinds),
                viewer_label: format_viewer_kind(&entry.viewer, specs),
            })
            .collect()
    }

    /// Projected registered actor viewers for `Settings -> File Viewers`.
    #[must_use]
    pub fn registered_viewer_rows(&self) -> Vec<RegisteredViewerRowItem> {
        let stages = &self.stage_hub.viewer.stages;
        let known_kinds = &self.stage_hub.viewer.known_kinds;
        self.stage_hub
            .viewer
            .registered
            .iter()
            .enumerate()
            .map(|(index, spec)| {
                let origin_label = match spec.origin {
                    ViewerOrigin::Studio => Str::from_static("Studio"),
                    ViewerOrigin::Project(project) => text!("Project #{}", project.number()),
                };
                let matchers_joined: Vec<String> = spec
                    .matchers
                    .iter()
                    .map(|matcher| {
                        String::from(format_viewer_matcher_with_kinds(matcher, stages, known_kinds).as_str())
                    })
                    .collect();
                let probe_pin_label = if spec.supports_probe_pin {
                    Str::from_static("Semantic :pin_N:")
                } else {
                    Str::from_static("2D :pin_N:")
                };
                RegisteredViewerRowItem {
                    id: u64::try_from(index).unwrap_or(u64::MAX),
                    label: spec.label.clone(),
                    actor_kind: Str::copy_str(spec.actor_kind.as_str()),
                    origin_label,
                    matchers_label: Str::copy_str(&matchers_joined.join(" · ")),
                    probe_pin_label,
                }
            })
            .collect()
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Handles choosing one candidate row from the viewer picker.
    pub fn select_file_viewer_candidate(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(tab) = self.active_open_file_tab().cloned() else {
            return Ok(());
        };
        let Ok(path) = TreePath::parse(tab.path.as_str()) else {
            return Ok(());
        };
        let candidates: Vec<ViewerCandidate> = self
            .active_resolved_file_viewer()
            .filter(|resolved| !resolved.candidates.is_empty())
            .map_or_else(default_builtin_candidates, |resolved| resolved.candidates.clone());
        let Some(chosen) = candidates.get(idx) else {
            return Ok(());
        };
        let stage = self.active_stage_id();
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::SelectViewer {
                pane: PaneId::PRIMARY,
                stage,
                path,
                viewer: chosen.kind.clone(),
            }),
            turn,
        )
    }

    /// Sets the currently active file viewer as the per-project default for this file's primary matcher.
    pub fn set_active_viewer_project_default(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(project) = self.active_stage_id().project() else {
            return Ok(());
        };
        let Some(matcher) = self.primary_active_file_matcher() else {
            return Ok(());
        };
        let viewer = self.active_file_viewer_kind();
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::SetDefault {
                scope: ViewerDefaultScope::Project(project),
                matcher,
                viewer,
            }),
            turn,
        )
    }

    /// Sets the currently active file viewer as the Studio-wide default for this file's primary matcher.
    pub fn set_active_viewer_studio_default(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(matcher) = self.primary_active_file_matcher() else {
            return Ok(());
        };
        let viewer = self.active_file_viewer_kind();
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::SetDefault {
                scope: ViewerDefaultScope::Studio,
                matcher,
                viewer,
            }),
            turn,
        )
    }

    /// Switches the Settings modal to the `File Viewers` tab.
    pub fn select_settings_tab_file_viewers(&mut self) {
        self.settings_tab = SettingsTab::FileViewers;
    }

    /// Clears the default viewer association at `index` inside `Settings -> File Viewers`.
    pub fn clear_viewer_default_at(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(entry) = self.stage_hub.viewer.defaults.get(idx).cloned() else {
            return Ok(());
        };
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::ClearDefault { scope: entry.scope, matcher: entry.matcher }),
            turn,
        )
    }

    /// Dismisses the active file viewer's fallback notice banner locally.
    pub fn dismiss_file_viewer_fault_notice(&mut self) {
        if let Some(active) = self.stage_hub.viewer.active_target.as_mut() {
            active.fault_notice = None;
        }
    }

    /// Whether at least one deployed standalone Stage (`type Input = ()`) is available in `ACTIVE_STAGES`.
    #[must_use]
    pub fn has_deployed_standalone_stages(&self) -> bool {
        self.stage_hub.viewer.standalone_stages().next().is_some()
    }

    /// Deployed standalone Stages projected into the `Stages` launcher dropdown menu (Bloomery ADR-0003).
    #[must_use]
    pub fn deployed_standalone_stage_items(&self) -> Vec<DeployedStageMenuItem> {
        self.stage_hub
            .viewer
            .standalone_stages()
            .enumerate()
            .map(|(index, manifest)| DeployedStageMenuItem { id: index as u64, label: manifest.label.clone() })
            .collect()
    }

    /// Whether any standalone Stage tab owned by the active project is currently open in the center tab strip.
    #[must_use]
    pub fn has_open_stage_tabs(&self) -> bool {
        let active_project = self.active_stage_id();
        self.stage_hub.viewer.open_stages.iter().any(|tab| tab.project == active_project)
    }

    /// Open closable standalone Stage tabs owned by the active project, projected into `LensStrip` and disambiguating
    /// repeated instances (`"Pong"`, `"Pong 2"`, etc.).
    #[must_use]
    pub fn open_stage_tab_items(&self) -> Vec<OpenStageTabItem> {
        let active_project = self.active_stage_id();
        self.disambiguated_stage_tabs_for_project(active_project)
            .into_iter()
            .map(|(tab_id, label)| {
                let active = self.active_lens == crate::items::StageLens::StageTab(tab_id);
                OpenStageTabItem { id: tab_id.0, label, active }
            })
            .collect()
    }

    /// Returns the currently focused standalone Stage tab metadata, when `StageLens::StageTab` is active.
    #[must_use]
    pub fn active_standalone_stage_tab(&self) -> Option<&OpenStageTab> {
        let crate::items::StageLens::StageTab(tab_id) = self.active_lens else {
            return None;
        };
        let active_project = self.active_stage_id();
        self.stage_hub.viewer.open_stages.iter().find(|tab| tab.tab_id == tab_id && tab.project == active_project)
    }

    /// Launches a new independent instance of the standalone Stage at `index` inside the active project.
    pub fn launch_standalone_stage(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let project = self.active_stage_id();
        self.launch_standalone_stage_in_project(project, index, turn)
    }

    /// Launches a new independent instance of the standalone Stage at `index` scoped strictly to `project`.
    pub fn launch_standalone_stage_in_project(
        &mut self,
        project: StageId,
        index: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(manifest) = self.stage_hub.viewer.standalone_stages().nth(idx).cloned() else {
            return Ok(());
        };
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::OpenStage {
                pane: PaneId::PRIMARY,
                project,
                actor_kind: manifest.actor_kind,
            }),
            turn,
        )?;
        if self.is_sandbox() {
            if let Some(tab_id) = self.stage_hub.viewer.active_stage_tab {
                if self.stage_hub.viewer.open_stages.iter().any(|t| t.tab_id == tab_id && t.project == project) {
                    self.set_active_lens(crate::items::StageLens::StageTab(tab_id), turn)?;
                }
            }
        }
        Ok(())
    }

    /// Focuses an already-open standalone Stage tab by its `StageTabId.0`.
    pub fn select_stage_tab(&mut self, turn: &mut Turn<'_, Self>, raw_id: u64) -> Result<(), Fault> {
        let tab_id = StageTabId(raw_id);
        let Some(owner) = self.stage_hub.viewer.open_stages.iter().find(|tab| tab.tab_id == tab_id).map(|t| t.project)
        else {
            return Ok(());
        };
        if self.active_stage_id() != owner {
            self.select_stage(owner, turn)?;
        }
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::SelectStageTab { pane: PaneId::PRIMARY, tab_id }),
            turn,
        )?;
        self.set_active_lens(crate::items::StageLens::StageTab(tab_id), turn)
    }

    /// Closes an open standalone Stage tab by its `StageTabId.0`, unpinning its actor instance immediately.
    pub fn close_stage_tab(&mut self, turn: &mut Turn<'_, Self>, raw_id: u64) -> Result<(), Fault> {
        let tab_id = StageTabId(raw_id);
        let active_project = self.active_stage_id();
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::CloseStageTab { pane: PaneId::PRIMARY, tab_id }),
            turn,
        )?;
        if self.active_lens == crate::items::StageLens::StageTab(tab_id) {
            let next = self
                .stage_hub
                .viewer
                .open_stages
                .iter()
                .rev()
                .find(|tab| tab.tab_id != tab_id && tab.project == active_project)
                .map_or_else(|| self.fallback_lens_after_close(), |tab| crate::items::StageLens::StageTab(tab.tab_id));
            if let crate::items::StageLens::StageTab(next_id) = next {
                self.send_stage_command(
                    &StageBusCommand::Viewer(StageViewerAction::SelectStageTab {
                        pane: PaneId::PRIMARY,
                        tab_id: next_id,
                    }),
                    turn,
                )?;
            }
            self.set_active_lens(next, turn)?;
        }
        Ok(())
    }

    /// Reconciles `Desk::active_lens` when host `ViewerBridge` opens or closes a standalone Stage tab.
    pub fn reconcile_standalone_stage_tabs(
        &mut self,
        prev_active_stage_tab: Option<StageTabId>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let active_project = self.active_stage_id();
        let next_active = self.stage_hub.viewer.active_stage_tab;
        if let Some(tab_id) = next_active {
            let owned_by_active = self
                .stage_hub
                .viewer
                .open_stages
                .iter()
                .any(|tab| tab.tab_id == tab_id && tab.project == active_project);
            if owned_by_active
                && next_active != prev_active_stage_tab
                && self.active_lens != crate::items::StageLens::StageTab(tab_id)
            {
                self.set_active_lens(crate::items::StageLens::StageTab(tab_id), turn)?;
                return Ok(());
            }
        }
        if let crate::items::StageLens::StageTab(tab_id) = self.active_lens {
            let still_valid = self
                .stage_hub
                .viewer
                .open_stages
                .iter()
                .any(|tab| tab.tab_id == tab_id && tab.project == active_project);
            if !still_valid {
                let fallback = self.fallback_lens_after_close();
                self.set_active_lens(fallback, turn)?;
            }
        }
        Ok(())
    }
}
