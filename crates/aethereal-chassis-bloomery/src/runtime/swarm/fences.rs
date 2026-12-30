//! Role-fenced ACP session construction for [`SwarmDirector`](crate::runtime::swarm::SwarmDirector) (Bloomery
//! ADR-0006, ADR-0070).
//!
//! Maps `aethereal_bloomery_swarm::offered_tools(fence)` one-to-one into [`SessionBuilder`] program offers paired
//! with `PermissionPolicy::OfferedToolsOnly` and [`SessionStage`] scoping, so `VisualOnly` evaluators never receive
//! source tools and `ReadOnlyWatcher` slots never receive write or queue tools.

use aethereal_bloomery_acp::{SessionConfig, SessionStage, ThoughtLevel};
use aethereal_bloomery_journal::{Blob, HeadRef, Ref, StageId as WorkspaceStageId, SwarmRunId};
use aethereal_bloomery_llm::{
    AcpDriver, AgentProfileName, ModelId, SessionBuilder, SessionId, SessionOpened, Slot, SlotName, ToolName, field,
};
use aethereal_bloomery_program::Program as _;
use aethereal_bloomery_programs::{
    BuildStatusProgram, CaptureUiSandboxProgram, CommitWorkspaceInput, CommitWorkspaceProgram, InspectUiSandboxProgram,
    OpenBuildUiSandboxProgram, ReadArtifactImageProgram, RequestBuild, RequestBuildProgram, SearchTreeProgram,
    SteeredEditFileOutput, SteeredEditFileProgram, SubmitPatch, SubmitPatchOutput, SubmitPatchProgram,
    SwarmPostBoardProgram, SwarmProposeSuggestionProgram, SwarmPublishReportProgram, SwarmReadBoardProgram,
    SwarmRequestArtifactProgram, SwarmSubmitArtifactProgram, SwarmSubmitVerdictProgram, WaitForBuildProgram,
};
use aethereal_bloomery_swarm::{
    CritiqueCard, InfoFence, Node, NodeId, NodeKind, QuorumRule, SlotConfig, SwarmGraph, SwarmSlotKey, offered_tools,
};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_tree::programs::{EditFileInput, ReadFile, ReadFileInput, SearchTreeInput};
use aethereal_bloomery_views::{OWNED_BRANCH_SLOT, OwnedBranch, WORKSPACE_SLOT};
use aethereal_data::{Str, text};

/// Canonical capability identifier mapped to a live Bloomery MCP program tool name.
///
/// Fails closed (`Err`) for any unrecognized capability so fencing never silently drops or escalates tools.
fn capability_tool_name(capability: &'static str) -> Result<Option<&'static str>, Str> {
    match capability {
        "bloomery.source_read_file" => Ok(Some("read_file")),
        "bloomery.source_write_file" => Ok(Some("edit_file")),
        "bloomery.source_search_tree" => Ok(Some("search_tree")),
        "bloomery.commit_workspace" => Ok(Some("commit_workspace")),
        "bloomery.request_build" => Ok(Some("request_build")),
        "bloomery.wait_for_build" => Ok(Some("wait_for_build")),
        "bloomery.build_status" => Ok(Some("build_status")),
        "bloomery.open_build_ui_sandbox" => Ok(Some("open_build_ui_sandbox")),
        "bloomery.inspect_ui_sandbox" => Ok(Some("inspect_ui_sandbox")),
        "bloomery.capture_ui_sandbox" => Ok(Some("capture_ui_sandbox")),
        "bloomery.swarm_read_board" => Ok(Some("swarm_read_board")),
        "bloomery.swarm_post_board" => Ok(Some("swarm_post_board")),
        "bloomery.swarm_submit_artifact" => Ok(Some("swarm_submit_artifact")),
        "bloomery.swarm_submit_verdict" => Ok(Some("swarm_submit_verdict")),
        "bloomery.swarm_propose_suggestion" => Ok(Some("swarm_propose_suggestion")),
        "bloomery.swarm_publish_report" => Ok(Some("swarm_publish_report")),
        "bloomery.swarm_request_artifact" => Ok(Some("swarm_request_artifact")),
        "bloomery.enqueue_patch" => Ok(Some("submit_patch")),
        "bloomery.read_artifact_image" => Ok(Some("read_artifact_image")),
        other => Err(text!("unmapped swarm capability `{other}`")),
    }
}

/// Exact MCP [`ToolName`] strings expected on a [`SessionOpened`] built for `fence`.
#[must_use]
pub fn expected_session_tool_names(fence: InfoFence) -> Vec<&'static str> {
    let mut names = Vec::new();
    for capability in offered_tools(fence) {
        if let Ok(Some(tool_name)) = capability_tool_name(capability) {
            names.push(tool_name);
        }
    }
    names
}

/// Whether any capability under `fence` binds the session's Merkle `workspace` slot.
fn fence_uses_workspace(fence: InfoFence) -> bool {
    offered_tools(fence).iter().any(|capability| {
        matches!(
            *capability,
            "bloomery.source_read_file"
                | "bloomery.source_write_file"
                | "bloomery.source_search_tree"
                | "bloomery.commit_workspace"
                | "bloomery.request_build"
                | "bloomery.enqueue_patch"
        )
    })
}

/// Stage tool scope binding for a swarm slot under `fence`.
///
/// Only `ScopedWorker` slots bind to their isolated project's live stage tools; blind evaluators, read-only watchers,
/// and council synthesizers stay [`SessionStage::Unscoped`] so mutable stage tools never leak across the fence.
#[must_use]
pub const fn session_stage_for_fence(stage: WorkspaceStageId, fence: InfoFence) -> SessionStage {
    match (fence, stage) {
        (InfoFence::ScopedWorker, WorkspaceStageId::Project(project)) => SessionStage::Project(project),
        _ => SessionStage::Unscoped,
    }
}

/// Deterministically derives the bounded wire [`SessionId`] for a typed [`SwarmSlotKey`] at the LLM boundary.
///
/// Sanitizes disallowed bytes into `'-'` and shortens overlong keys with a deterministic FNV-1a 64-bit suffix so
/// every slot key maps cleanly within [`SessionId::MAX_BYTES`].
pub fn swarm_slot_session_id(key: &SwarmSlotKey) -> Result<SessionId, Str> {
    let raw = format!("swarm-{}-{}", key.run.raw(), key.node.as_str());
    let mut sanitized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let allowed = ch.is_ascii_alphanumeric() || ch == '-' || ch == '_';
        if allowed {
            sanitized.push(ch);
        } else {
            sanitized.push('-');
        }
    }
    let candidate = if sanitized.len() <= SessionId::MAX_BYTES {
        sanitized
    } else {
        let digest = fnv1a_64(raw.as_bytes());
        let suffix = format!("-{digest:016x}");
        let prefix_len = SessionId::MAX_BYTES.saturating_sub(suffix.len());
        let mut bounded = sanitized[..prefix_len].to_owned();
        bounded.push_str(&suffix);
        bounded
    };
    SessionId::parse(&candidate).map_err(|error| text!("invalid swarm slot session id `{candidate}`: {error}"))
}

/// Deterministic typed isolated feature branch [`HeadRef`] for a `Worker` node slot.
#[must_use]
pub fn swarm_worker_branch(key: &SwarmSlotKey) -> HeadRef {
    HeadRef::SwarmWorker { run: key.run, lane: key.node.0.clone() }
}

/// Translates explicit `model` and `effort` overrides on [`SlotConfig`] into [`SessionConfig`] messages for
/// [`AcpSessions`](aethereal_bloomery_acp::AcpSessions).
#[must_use]
pub fn slot_session_configs(slot: &SlotConfig) -> Vec<SessionConfig> {
    let mut configs = Vec::new();
    let model = slot.model.as_str().trim();
    if !model.is_empty() {
        if let Ok(model_id) = ModelId::parse(model) {
            configs.push(SessionConfig::Model(model_id));
        }
    }
    let effort = slot.effort.as_str().trim();
    let thought_level = match effort {
        "low" => Some(ThoughtLevel::Low),
        "medium" => Some(ThoughtLevel::Medium),
        "high" => Some(ThoughtLevel::High),
        _ => None,
    };
    if let Some(level) = thought_level {
        configs.push(SessionConfig::ThoughtLevel(level));
    }
    configs
}

/// Builds a concise, fence-appropriate system prompt for `node` inside `graph`.
///
/// Visual evaluators receive their checklist and calibration anchor without source-slice hints; workers receive their
/// isolated branch and locked oracle list; watchers receive read-only hygiene instructions.
#[must_use]
pub fn build_slot_system_prompt(
    run_id: SwarmRunId,
    goal: &Str,
    node: &Node,
    graph: &SwarmGraph,
    branch: Option<&HeadRef>,
) -> Str {
    let mut oracles = Vec::new();
    for item in &graph.nodes {
        if let NodeKind::Oracle { oracles: refs } = &item.kind {
            for reference in refs {
                oracles.push(reference.label.as_str());
            }
        }
    }
    let oracle_summary = if oracles.is_empty() {
        String::from("none")
    } else {
        oracles.join(", ")
    };

    match &node.kind {
        NodeKind::Worker { target_slice, .. } => {
            let branch_note = branch.map_or_else(|| Str::from_static("isolated-branch"), HeadRef::to_ref_name);
            let mount_summary = if graph.pinned_mounts.is_empty() {
                String::from("none")
            } else {
                graph
                    .pinned_mounts
                    .iter()
                    .map(|m| format!("{} (from {}, read-only)", m.mount_path.as_str(), m.source_project))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            text!(
                "You are Swarm Worker `{}` (`{}`) for run `{run_id}`. Goal: {}. Target slice: `{}`. Isolated branch: `{}`. \
                 Oracles: {}. Pinned cross-project mounts: {}. Use only offered Bloomery MCP tools; call \
                 `swarm_submit_artifact` when your turn is ready or `swarm_request_artifact` for cross-project inputs.",
                node.id.as_str(),
                node.title.as_str(),
                goal.as_str(),
                target_slice.as_str(),
                branch_note.as_str(),
                oracle_summary,
                mount_summary
            )
        }
        NodeKind::ExpertGate { card, slot } => {
            build_expert_gate_prompt(run_id, goal, &node.id, card, slot.fence, &oracle_summary)
        }
        NodeKind::Watcher { card, .. } => {
            let checklist = card.checklist.iter().map(Str::as_str).collect::<Vec<_>>().join("; ");
            text!(
                "You are read-only Watcher `{}` (`{}`) for run `{run_id}`. Checklist: {}. Calibration: {}. Emit concrete \
                 deduplicated improvements with `swarm_propose_suggestion`; never mutate code.",
                node.id.as_str(),
                card.title.as_str(),
                checklist,
                card.calibration_anchor.as_str()
            )
        }
        NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => {
            text!("Swarm slot `{}` for run `{run_id}`", node.id.as_str())
        }
    }
}

fn build_expert_gate_prompt(
    run_id: SwarmRunId,
    goal: &Str,
    node_id: &NodeId,
    card: &CritiqueCard,
    fence: InfoFence,
    oracle_summary: &str,
) -> Str {
    let run_num = run_id.raw();
    let checklist = card.checklist.iter().map(Str::as_str).collect::<Vec<_>>().join("; ");
    if fence == InfoFence::CouncilSynthesizer {
        return text!(
            "You are Council Synthesizer `{}` (`{}`) for run `{run_id}`. Goal: {}. Checklist: {}. Calibration: {}. \
             Oracles: {}. First call `swarm_read_board` with `run_id = {run_num}` to review prior lens findings, \
             then when finished call `swarm_publish_report(run_id = {run_num}, node_id = \"{}\", title, body)`.",
            node_id.as_str(),
            card.title.as_str(),
            goal.as_str(),
            checklist,
            card.calibration_anchor.as_str(),
            oracle_summary,
            node_id.as_str()
        );
    }
    if card.quorum == QuorumRule::DiagnosticAnalysisOnly {
        return text!(
            "You are read-only Diagnostic Expert Gate `{}` (`{}`) for run `{run_id}`. Goal: {}. Checklist: {}. \
             Calibration: {}. Oracles: {}. Never mutate code. When finished, call \
             `swarm_submit_verdict(run_id = {run_num}, gate_id = \"{}\", judge_id = \"{}\", kind = Analysis, summary, must_fix, do_not_regress)`.",
            node_id.as_str(),
            card.title.as_str(),
            goal.as_str(),
            checklist,
            card.calibration_anchor.as_str(),
            oracle_summary,
            node_id.as_str(),
            node_id.as_str()
        );
    }
    if fence == InfoFence::VisualOnly {
        return text!(
            "You are a blind Visual Gate evaluator (`{}`) for run `{run_id}`. Evaluate only the rendered visual \
             artifacts using offered visual tools. Checklist: {}. Calibration: {}. Oracles: {}. When finished, \
             call `swarm_submit_verdict(run_id = {run_num}, gate_id = \"{}\", judge_id = \"{}\", kind = Pass | Rework | TasteFork, summary, must_fix, do_not_regress)`.",
            node_id.as_str(),
            checklist,
            card.calibration_anchor.as_str(),
            oracle_summary,
            node_id.as_str(),
            node_id.as_str()
        );
    }
    text!(
        "You are Expert Gate `{}` (`{}`) for run `{run_id}`. Goal: {}. Checklist: {}. Calibration: {}. \
         Oracles: {}. When finished, call `swarm_submit_verdict(run_id = {run_num}, gate_id = \"{}\", judge_id = \"{}\", kind = Pass | Rework | TasteFork, summary, must_fix, do_not_regress)`.",
        node_id.as_str(),
        card.title.as_str(),
        goal.as_str(),
        checklist,
        card.calibration_anchor.as_str(),
        oracle_summary,
        node_id.as_str(),
        node_id.as_str()
    )
}

/// Builds a role-fenced [`SessionOpened`] event for an ACP swarm slot offering strictly the programs authorized by
/// `aethereal_bloomery_swarm::offered_tools(fence)`.
#[allow(clippy::too_many_arguments, reason = "swarm session builder accepts typed journal refs and slot config")]
pub fn build_swarm_session_opened(
    session: SessionId,
    profile: AgentProfileName,
    slot: &SlotConfig,
    programs: Ref<Blob>,
    tree: Ref<Tree>,
    owned_branch: Ref<OwnedBranch>,
    branch: Option<&str>,
    system_prompt: Str,
) -> Result<SessionOpened, Str> {
    let mut builder = SessionBuilder::acp(session, profile, system_prompt);
    let model = slot.model.as_str().trim();
    if !model.is_empty() {
        builder.model(Str::copy_str(model));
    }

    let (workspace, owned_branch_slot) = if fence_uses_workspace(slot.fence) {
        let workspace_slot =
            SlotName::parse(WORKSPACE_SLOT).map_err(|error| text!("invalid workspace slot name: {error:?}"))?;
        let ws_handle =
            builder.slot(workspace_slot, tree).map_err(|error| text!("failed to declare workspace slot: {error:?}"))?;
        let owned_slot =
            SlotName::parse(OWNED_BRANCH_SLOT).map_err(|error| text!("invalid owned branch slot name: {error:?}"))?;
        let owned_handle = builder
            .slot(owned_slot, owned_branch)
            .map_err(|error| text!("failed to declare owned branch slot: {error:?}"))?;
        (Some(ws_handle), Some(owned_handle))
    } else {
        (None, None)
    };

    for capability in offered_tools(slot.fence) {
        let Some(tool_name_str) = capability_tool_name(capability)? else {
            continue;
        };
        let name =
            ToolName::parse(tool_name_str).map_err(|error| text!("invalid tool name `{tool_name_str}`: {error:?}"))?;
        offer_capability(
            &mut builder,
            capability,
            name,
            programs,
            workspace.as_ref(),
            owned_branch_slot.as_ref(),
            branch,
        )?;
    }

    Ok(builder.build())
}

fn offer_capability(
    builder: &mut SessionBuilder<AcpDriver>,
    capability: &'static str,
    name: ToolName,
    programs: Ref<Blob>,
    workspace: Option<&Slot<Tree>>,
    owned_branch_slot: Option<&Slot<OwnedBranch>>,
    branch: Option<&str>,
) -> Result<(), Str> {
    match capability {
        "bloomery.source_read_file"
        | "bloomery.source_write_file"
        | "bloomery.source_search_tree"
        | "bloomery.commit_workspace"
        | "bloomery.request_build"
        | "bloomery.enqueue_patch" => {
            let Some(slot_ref) = workspace else {
                return Err(text!("workspace slot missing for `{capability}`"));
            };
            offer_workspace_capability(builder, capability, name, programs, slot_ref, owned_branch_slot, branch)
        }
        "bloomery.wait_for_build" => {
            builder
                .offer::<WaitForBuildProgram>(name, programs)
                .map_err(|error| text!("failed to offer wait_for_build: {error:?}"))?;
            Ok(())
        }
        "bloomery.build_status" => {
            builder
                .offer::<BuildStatusProgram>(name, programs)
                .map_err(|error| text!("failed to offer build_status: {error:?}"))?;
            Ok(())
        }
        "bloomery.open_build_ui_sandbox" => {
            builder
                .offer::<OpenBuildUiSandboxProgram>(name, programs)
                .map_err(|error| text!("failed to offer open_build_ui_sandbox: {error:?}"))?;
            Ok(())
        }
        "bloomery.inspect_ui_sandbox" => {
            builder
                .offer::<InspectUiSandboxProgram>(name, programs)
                .map_err(|error| text!("failed to offer inspect_ui_sandbox: {error:?}"))?;
            Ok(())
        }
        "bloomery.capture_ui_sandbox" => {
            builder
                .offer::<CaptureUiSandboxProgram>(name, programs)
                .map_err(|error| text!("failed to offer capture_ui_sandbox: {error:?}"))?;
            Ok(())
        }
        "bloomery.read_artifact_image" => {
            builder
                .offer::<ReadArtifactImageProgram>(name, programs)
                .map_err(|error| text!("failed to offer read_artifact_image: {error:?}"))?;
            Ok(())
        }
        "bloomery.swarm_read_board" => {
            builder
                .offer::<SwarmReadBoardProgram>(name, programs)
                .map_err(|error| text!("failed to offer swarm_read_board: {error:?}"))?;
            Ok(())
        }
        "bloomery.swarm_post_board" => {
            builder
                .offer::<SwarmPostBoardProgram>(name, programs)
                .map_err(|error| text!("failed to offer swarm_post_board: {error:?}"))?;
            Ok(())
        }
        "bloomery.swarm_submit_artifact" => {
            builder
                .offer::<SwarmSubmitArtifactProgram>(name, programs)
                .map_err(|error| text!("failed to offer swarm_submit_artifact: {error:?}"))?;
            Ok(())
        }
        "bloomery.swarm_submit_verdict" => {
            builder
                .offer::<SwarmSubmitVerdictProgram>(name, programs)
                .map_err(|error| text!("failed to offer swarm_submit_verdict: {error:?}"))?;
            Ok(())
        }
        "bloomery.swarm_propose_suggestion" => {
            builder
                .offer::<SwarmProposeSuggestionProgram>(name, programs)
                .map_err(|error| text!("failed to offer swarm_propose_suggestion: {error:?}"))?;
            Ok(())
        }
        "bloomery.swarm_publish_report" => {
            builder
                .offer::<SwarmPublishReportProgram>(name, programs)
                .map_err(|error| text!("failed to offer swarm_publish_report: {error:?}"))?;
            Ok(())
        }
        "bloomery.swarm_request_artifact" => {
            builder
                .offer::<SwarmRequestArtifactProgram>(name, programs)
                .map_err(|error| text!("failed to offer swarm_request_artifact: {error:?}"))?;
            Ok(())
        }
        other => Err(text!("unhandled swarm capability `{other}`")),
    }
}

fn offer_workspace_capability(
    builder: &mut SessionBuilder<AcpDriver>,
    capability: &'static str,
    name: ToolName,
    programs: Ref<Blob>,
    slot_ref: &Slot<Tree>,
    owned_branch_slot: Option<&Slot<OwnedBranch>>,
    branch: Option<&str>,
) -> Result<(), Str> {
    match capability {
        "bloomery.source_read_file" => {
            builder
                .offer::<ReadFile>(name, programs)
                .map_err(|error| text!("failed to offer read_file: {error:?}"))?
                .bind_input(field!(ReadFileInput::tree), slot_ref)
                .map_err(|error| text!("failed to bind read_file input: {error:?}"))?;
            Ok(())
        }
        "bloomery.source_write_file" => {
            builder
                .offer::<SteeredEditFileProgram>(name, programs)
                .map_err(|error| text!("failed to offer edit_file: {error:?}"))?
                .bind_input(field!(EditFileInput::tree), slot_ref)
                .map_err(|error| text!("failed to bind edit_file input: {error:?}"))?
                .bind_output(field!(SteeredEditFileOutput::new_tree), slot_ref)
                .map_err(|error| text!("failed to bind edit_file output: {error:?}"))?;
            Ok(())
        }
        "bloomery.source_search_tree" => {
            builder
                .offer::<SearchTreeProgram>(name, programs)
                .map_err(|error| text!("failed to offer search_tree: {error:?}"))?
                .bind_input(field!(SearchTreeInput::tree), slot_ref)
                .map_err(|error| text!("failed to bind search_tree input: {error:?}"))?;
            Ok(())
        }
        "bloomery.commit_workspace" => {
            let mut offered = builder
                .offer::<CommitWorkspaceProgram>(name, programs)
                .map_err(|error| text!("failed to offer commit_workspace: {error:?}"))?;
            if let Some(branch_name) = branch {
                offered.description(text!(
                    "{} Your isolated swarm branch is `{branch_name}`.",
                    CommitWorkspaceProgram::DOC
                ));
            }
            let owned_slot = owned_branch_slot
                .ok_or_else(|| Str::from_static("commit_workspace capability requires a owned_branch_slot slot"))?;
            offered
                .bind_input(field!(CommitWorkspaceInput::tree), slot_ref)
                .map_err(|error| text!("failed to bind commit_workspace input: {error:?}"))?
                .bind_input(field!(CommitWorkspaceInput::owned_branch), owned_slot)
                .map_err(|error| text!("failed to bind commit_workspace owned_branch: {error:?}"))?;
            Ok(())
        }
        "bloomery.request_build" => {
            builder
                .offer::<RequestBuildProgram>(name, programs)
                .map_err(|error| text!("failed to offer request_build: {error:?}"))?
                .bind_input(field!(RequestBuild::tree), slot_ref)
                .map_err(|error| text!("failed to bind request_build input: {error:?}"))?;
            Ok(())
        }
        "bloomery.enqueue_patch" => {
            let mut offered = builder
                .offer::<SubmitPatchProgram>(name, programs)
                .map_err(|error| text!("failed to offer submit_patch: {error:?}"))?;
            if let Some(branch_name) = branch {
                offered
                    .description(text!("{} Your isolated swarm branch is `{branch_name}`.", SubmitPatchProgram::DOC));
            }
            let owned_slot = owned_branch_slot
                .ok_or_else(|| Str::from_static("submit_patch capability requires a owned_branch_slot slot"))?;
            offered
                .bind_input(field!(SubmitPatch::tree), slot_ref)
                .map_err(|error| text!("failed to bind submit_patch input: {error:?}"))?
                .bind_input(field!(SubmitPatch::owned_branch), owned_slot)
                .map_err(|error| text!("failed to bind submit_patch owned_branch: {error:?}"))?
                .bind_output(field!(SubmitPatchOutput::new_tree), slot_ref)
                .map_err(|error| text!("failed to bind submit_patch output: {error:?}"))?;
            Ok(())
        }
        other => Err(text!("unhandled workspace swarm capability `{other}`")),
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
