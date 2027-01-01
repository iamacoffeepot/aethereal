//! Nearest-ancestor `codeBranch` inheritance, strictly monotonic promotion, and last-known-good `.wasm` rollback on
//! self-edit compile failures (Bloomery ADR-0005 §2.6–2.7, ADR-0006 §2.2).

use super::roster::{AgentRoster, KnownGoodWasm};
use aethereal_bloomery_agent::CodeSource;
use aethereal_bloomery_agent::{
    AgentLifetime, AgentStatus, DataLink, InboxEntry, InboxEntryId, InboxEntryKind, Recipient,
};
use aethereal_bloomery_journal::{AgentId, Blob, HeadRef, Ref};
use aethereal_data::{Kind, KindName, Plain, Str, text};
use core::fmt;
use std::collections::BTreeSet;

/// Effective `#[agent]` Rust source branch resolved for one agent via nearest-ancestor inheritance (ADR-0005 §2.6).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.code_source")]
pub enum ResolvedCodeSource {
    /// Inherited from canonical `engine/main` (no self or ancestor `codeBranch` override).
    EngineMain,
    /// Owned by `owner` (either this persistent agent itself or its nearest persistent ancestor with a `codeBranch`).
    Branch { owner: AgentId, branch: HeadRef },
}

impl ResolvedCodeSource {
    /// Resolved journal head holding this agent's Rust code.
    #[must_use]
    pub fn head(&self) -> HeadRef {
        match self {
            Self::EngineMain => HeadRef::EngineMain,
            Self::Branch { branch, .. } => branch.clone(),
        }
    }

    /// Owning agent of the code branch, or `None` when inheriting `engine/main`.
    #[must_use]
    pub const fn owner(&self) -> Option<AgentId> {
        match self {
            Self::EngineMain => None,
            Self::Branch { owner, .. } => Some(*owner),
        }
    }
}

/// Strictly monotonic promotion target computed for one agent's local `codeBranch` (Bloomery ADR-0005 §2.6).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.promotion_target")]
pub enum PromotionTarget {
    /// Merge into the nearest persistent ancestor that owns a `codeBranch`.
    AncestorBranch { owner: AgentId, branch: HeadRef },
    /// No ancestor owns a `codeBranch`; emit a typed `Patch` to `Human`'s `Inbox` targeting `engine/main`.
    HumanInboxEngineMain,
}

impl PromotionTarget {
    /// Canonical target [`HeadRef`] that promotion merges into (or proposes a `Patch` against).
    #[must_use]
    pub fn target_head(&self) -> HeadRef {
        match self {
            Self::AncestorBranch { branch, .. } => branch.clone(),
            Self::HumanInboxEngineMain => HeadRef::EngineMain,
        }
    }
}

/// Target branch preference when requesting a `codeBranch` promotion.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.promotion_target_request")]
pub enum PromotionTargetRequest {
    /// Automatically target the nearest code-owning ancestor (or `HumanInbox` for `engine/main`).
    #[default]
    Automatic,
    /// Explicitly request promoting into this branch (validated against the monotonic ancestor invariant).
    Explicit(HeadRef),
}

/// Optional typed ADR-0063 data link attached to a self-edit compile failure report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.diagnostic_attachment")]
pub enum DiagnosticAttachment {
    /// No extra artifact link attached to the compile diagnostic.
    #[default]
    None,
    /// Typed data link attached to the `CompileError` inbox entry.
    Attached(DataLink),
}

/// Validated plan to promote `agent`'s local `codeBranch` monotonically without skipping any code-owning ancestor.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.promotion_plan")]
pub struct PromotionPlan {
    /// Agent whose local `codeBranch` is being promoted.
    pub agent: AgentId,
    /// Local `codeBranch` being promoted.
    pub source_branch: HeadRef,
    /// Required strictly monotonic promotion target.
    pub target: PromotionTarget,
}

/// Outcome of recording a self-edit compile failure against an agent's `codeBranch` (Bloomery ADR-0005 §2.7).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.compile_failure_report")]
pub struct CompileFailureReport {
    /// Agent that transitioned to [`AgentStatus::Error`].
    pub agent: AgentId,
    /// Previous last-known-good `.wasm` blob kept intact across the compile failure.
    pub retained_wasm: KnownGoodWasm,
    /// Typed [`InboxEntryKind::CompileError`] ready to append into `HumanInbox`.
    pub inbox_entry: InboxEntry,
}

/// Why a `codeBranch` open, resolution, promotion, or build-recording operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.code_error")]
pub enum CodeError {
    /// No agent exists with this [`AgentId`].
    UnknownAgent(AgentId),
    /// Ephemeral agents strictly inherit code branches and cannot own a local `codeBranch`.
    EphemeralCannotOwnCodeBranch(AgentId),
    /// The agent has no local `codeBranch` to promote.
    NoLocalCodeBranch(AgentId),
    /// Caller attempted to skip over a code-owning ancestor (for example straight to `engine/main`), which would cause
    /// grandchildren to regress onto the ancestor's stale branch.
    PromotionSkippedAncestor { agent: AgentId, requested_target: HeadRef, required_target: PromotionTarget },
}

impl fmt::Display for CodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAgent(id) => write!(f, "unknown agent {id}"),
            Self::EphemeralCannotOwnCodeBranch(id) => {
                write!(f, "ephemeral agent {id} inherits its ancestor codeBranch and cannot open its own")
            }
            Self::NoLocalCodeBranch(id) => write!(f, "agent {id} has no local codeBranch to promote"),
            Self::PromotionSkippedAncestor { agent, requested_target, required_target } => match required_target {
                PromotionTarget::AncestorBranch { owner, branch } => write!(
                    f,
                    "cannot promote agent {agent} directly to `{}`: nearest code-owning ancestor {owner} requires promotion to `{}`",
                    requested_target.to_ref_name(),
                    branch.to_ref_name()
                ),
                PromotionTarget::HumanInboxEngineMain => write!(
                    f,
                    "cannot promote agent {agent} to `{}`: required target is `{}`",
                    requested_target.to_ref_name(),
                    HeadRef::EngineMain.to_ref_name()
                ),
            },
        }
    }
}

/// Opens a local `codeBranch` on a [`AgentLifetime::Persistent`] agent, rejecting ephemeral agents (ADR-0005 §2.6).
pub fn open_code_branch(roster: &mut AgentRoster, agent_id: AgentId, branch: HeadRef) -> Result<(), CodeError> {
    let Some(record) = roster.get_mut(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };
    if record.lifetime != AgentLifetime::Persistent {
        return Err(CodeError::EphemeralCannotOwnCodeBranch(agent_id));
    }

    record.code_source = CodeSource::Branch(branch);
    Ok(())
}

/// Resolves the effective `#[agent]` Rust source branch for `agent_id` by walking up the nearest persistent ancestor
/// owning a `codeBranch`, falling back to `engine/main` (Bloomery ADR-0005 §2.6).
pub fn effective_code_source(roster: &AgentRoster, agent_id: AgentId) -> Result<ResolvedCodeSource, CodeError> {
    if roster.get(agent_id).is_none() {
        return Err(CodeError::UnknownAgent(agent_id));
    }

    let mut cursor = Some(agent_id);
    let mut visited = BTreeSet::new();
    while let Some(id) = cursor {
        if !visited.insert(id) {
            break;
        }
        let Some(record) = roster.get(id) else {
            break;
        };
        if record.lifetime == AgentLifetime::Persistent {
            if let CodeSource::Branch(branch) = &record.code_source {
                return Ok(ResolvedCodeSource::Branch { owner: id, branch: branch.clone() });
            }
        }
        cursor = record.lineage.parent_id();
    }

    Ok(ResolvedCodeSource::EngineMain)
}

/// Resolves the strictly monotonic promotion target for `agent_id`: the nearest persistent ancestor owning a
/// `codeBranch`, or [`PromotionTarget::HumanInboxEngineMain`] when none does (Bloomery ADR-0005 §2.6).
pub fn nearest_code_ancestor(roster: &AgentRoster, agent_id: AgentId) -> Result<PromotionTarget, CodeError> {
    let Some(record) = roster.get(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };

    let mut cursor = record.lineage.parent_id();
    let mut visited = BTreeSet::new();
    visited.insert(agent_id);

    while let Some(id) = cursor {
        if !visited.insert(id) {
            break;
        }
        let Some(ancestor) = roster.get(id) else {
            break;
        };
        if ancestor.lifetime == AgentLifetime::Persistent {
            if let CodeSource::Branch(branch) = &ancestor.code_source {
                return Ok(PromotionTarget::AncestorBranch { owner: id, branch: branch.clone() });
            }
        }
        cursor = ancestor.lineage.parent_id();
    }

    Ok(PromotionTarget::HumanInboxEngineMain)
}

/// Validates and constructs a [`PromotionPlan`] for `agent_id`'s local `codeBranch`.
///
/// Rejects any `requested_target` that skips a code-owning parent (for example attempting to jump straight to
/// `engine/main` while an ancestor holds an active `codeBranch`).
pub fn plan_code_promotion(
    roster: &AgentRoster,
    agent_id: AgentId,
    requested_target: &PromotionTargetRequest,
) -> Result<PromotionPlan, CodeError> {
    let Some(record) = roster.get(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };
    let CodeSource::Branch(source_branch) = record.code_source.clone() else {
        return Err(CodeError::NoLocalCodeBranch(agent_id));
    };

    let target = nearest_code_ancestor(roster, agent_id)?;
    let required_head = target.target_head();
    if let PromotionTargetRequest::Explicit(requested) = requested_target {
        if requested != &required_head {
            return Err(CodeError::PromotionSkippedAncestor {
                agent: agent_id,
                requested_target: requested.clone(),
                required_target: target,
            });
        }
    }

    Ok(PromotionPlan { agent: agent_id, source_branch, target })
}

/// Clears `agent_id`'s local `codeBranch` override after its promotion has merged into its target, returning the
/// cleared branch head so `agent_id` and its descendants now cleanly inherit from the ancestor (or `engine/main`).
pub fn complete_code_promotion(roster: &mut AgentRoster, agent_id: AgentId) -> Result<HeadRef, CodeError> {
    let Some(record) = roster.get_mut(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };
    let CodeSource::Branch(cleared) = core::mem::replace(&mut record.code_source, CodeSource::Inherit) else {
        return Err(CodeError::NoLocalCodeBranch(agent_id));
    };

    Ok(cleared)
}

/// Clears `agent_id`'s local `codeBranch` override so it inherits its nearest code-owning ancestor or `engine/main`
/// (Bloomery ADR-0005 §2.6).
pub fn reset_code_branch(roster: &mut AgentRoster, agent_id: AgentId) -> Result<(), CodeError> {
    let Some(record) = roster.get_mut(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };
    record.code_source = CodeSource::Inherit;
    Ok(())
}

/// Records a newly compiled valid `.wasm` blob as `agent_id`'s last-known-good binary.
pub fn record_good_wasm(roster: &mut AgentRoster, agent_id: AgentId, wasm: Ref<Blob>) -> Result<(), CodeError> {
    let Some(record) = roster.get_mut(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };
    record.last_known_good_wasm = KnownGoodWasm::Verified(wasm);
    if record.status == AgentStatus::Error {
        record.status = AgentStatus::Resting;
        record.status_detail = Str::empty();
    }

    Ok(())
}

/// Handles a failed self-edit Sabi compilation on `agent_id`'s `codeBranch` (Bloomery ADR-0005 §2.7, ADR-0006 §2.2).
///
/// Retains `agent_id`'s previous `last_known_good_wasm` untouched, transitions strictly `agent_id` (never siblings or
/// parents) to [`AgentStatus::Error`], and produces a typed [`InboxEntryKind::CompileError`] for `HumanInbox`.
pub fn record_compile_failure(
    roster: &mut AgentRoster,
    agent_id: AgentId,
    source_branch: &HeadRef,
    diagnostic: Str,
    created_at_millis: u64,
    entry_id: InboxEntryId,
    attachment: DiagnosticAttachment,
) -> Result<CompileFailureReport, CodeError> {
    let Some(record) = roster.get_mut(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };

    let retained_wasm = record.last_known_good_wasm;
    let label = record.label.clone();
    record.status = AgentStatus::Error;
    record.status_detail = diagnostic.clone();

    let title = text!("Compile error in {label} ({})", source_branch.to_ref_name());
    let mut attachments = Vec::new();
    if let DiagnosticAttachment::Attached(link) = attachment {
        attachments.push(link);
    }

    let inbox_entry = InboxEntry {
        id: entry_id,
        kind: InboxEntryKind::CompileError,
        sender: Recipient::Agent(agent_id),
        title,
        body: diagnostic,
        attachments,
        created_at_millis,
        read: false,
        resolved: false,
    };

    Ok(CompileFailureReport { agent: agent_id, retained_wasm, inbox_entry })
}

/// Structured self-identity metadata grounding an agent's ACP prompt in its exact Rust crate, source file, and
/// `codeBranch` (Bloomery ADR-0005 §2.8).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.self_identity")]
pub struct AgentSelfIdentity {
    /// Durable numeric colony identifier for this agent.
    pub agent_id: AgentId,
    /// Qualified Aethereal actor kind name of this agent's archetype.
    pub archetype: KindName,
    /// Workspace-relative crate directory holding this agent's `Cargo.toml`.
    pub crate_dir: Str,
    /// Workspace-relative Rust source file implementing this agent's `#[agent]` actor.
    pub source_file: Str,
    /// Effective `codeBranch` (or working branch) where self-edits compile and hot-swap.
    pub code_branch: HeadRef,
}

impl AgentSelfIdentity {
    /// Formats the canonical `[Self: ...]` prompt header injected alongside `CORE_SYSTEM_PROMPT`.
    #[must_use]
    pub fn format_prompt_header(&self) -> Str {
        text!(
            "[Self: agent_id={}, archetype={}, crate={}, file={}, code_branch={}]",
            self.agent_id.raw(),
            self.archetype,
            self.crate_dir,
            self.source_file,
            self.code_branch,
        )
    }
}

/// Resolves built-in `(archetype_kind, crate_dir, source_file)` metadata from an archetype `KindName` or display label.
#[must_use]
pub fn resolve_builtin_agent_source(archetype_or_label: &str) -> (KindName, &'static str, &'static str) {
    let trimmed = archetype_or_label.trim();
    if trimmed == aethereal_bloomery_agents::BuildMedic::NAME.as_str()
        || trimmed.eq_ignore_ascii_case("BuildMedic")
        || trimmed.eq_ignore_ascii_case("Build Medic")
    {
        (
            aethereal_bloomery_agents::BuildMedic::NAME,
            aethereal_bloomery_agents::STARTER_AGENTS_CRATE_DIR,
            aethereal_bloomery_agents::BUILD_MEDIC_SOURCE_PATH,
        )
    } else if trimmed == aethereal_bloomery_agents::HumanActor::NAME.as_str()
        || trimmed == "bloomery.agents.human_actor"
        || trimmed.eq_ignore_ascii_case("HumanActor")
        || trimmed.eq_ignore_ascii_case("Human")
    {
        (
            aethereal_bloomery_agents::HumanActor::NAME,
            aethereal_bloomery_agents::STARTER_AGENTS_CRATE_DIR,
            aethereal_bloomery_agents::HUMAN_ACTOR_SOURCE_PATH,
        )
    } else {
        (
            aethereal_bloomery_agents::DefaultAgent::NAME,
            aethereal_bloomery_agents::STARTER_AGENTS_CRATE_DIR,
            aethereal_bloomery_agents::DEFAULT_AGENT_SOURCE_PATH,
        )
    }
}

/// Computes the canonical [`AgentSelfIdentity`] for `agent_id` from `roster`, falling back to its isolated `app_branch`
/// when no explicit `codeBranch` override is open yet.
pub fn agent_self_identity(roster: &AgentRoster, agent_id: AgentId) -> Result<AgentSelfIdentity, CodeError> {
    let Some(record) = roster.get(agent_id) else {
        return Err(CodeError::UnknownAgent(agent_id));
    };
    let (resolved_kind, crate_dir, source_file) = resolve_builtin_agent_source(record.archetype.as_str());
    let archetype = if record.archetype == aethereal_bloomery_agent::DefaultAgent::NAME {
        resolved_kind
    } else {
        record.archetype.clone()
    };
    let code_branch = match effective_code_source(roster, agent_id)? {
        ResolvedCodeSource::Branch { branch, .. } => branch,
        ResolvedCodeSource::EngineMain => record.app_branch.clone(),
    };
    Ok(AgentSelfIdentity {
        agent_id,
        archetype,
        crate_dir: Str::from_static(crate_dir),
        source_file: Str::from_static(source_file),
        code_branch,
    })
}

/// Formats a structured `[Self: ...]` prompt header directly from `(agent_id, archetype_or_label, code_branch)`.
#[must_use]
pub fn format_self_identity_header(agent_id: AgentId, archetype_or_label: &str, code_branch: &HeadRef) -> Str {
    let (archetype, crate_dir, source_file) = resolve_builtin_agent_source(archetype_or_label);
    AgentSelfIdentity {
        agent_id,
        archetype,
        crate_dir: Str::from_static(crate_dir),
        source_file: Str::from_static(source_file),
        code_branch: code_branch.clone(),
    }
    .format_prompt_header()
}
