//! Programmable first-class `Human` mailbox actor (`#[agent]`, Bloomery ADR-0006 §2.1).
//!
//! [`HumanActor`] owns the single authoritative durable [`HumanInbox`], classifies incoming [`AgentMail`], [`Patch`],
//! compile errors, and circuit-breaker alerts at `0` LLM tokens, applies optional deterministic auto-triage rules, and
//! exposes typed `aethereal-tools` actions (`list_inbox`, `mark_resolved`, `set_auto_triage`) plus the typed
//! [`HumanMailbox`] host projection protocol.

use aethereal_actor::{Anywhere, Beginning, Fault, Portability, Reply, Turn, Upgrades, actor, protocol};
use aethereal_bloomery_agent::{
    AgentControl, AgentIdentity, AgentMail, AgentStateRestore, AgentStatus, DataLink, DataLinkPatch, HeadRef,
    HumanInbox, InboxEntry, InboxEntryId, InboxEntryKind, MailPayload, MergeStatus, Patch, PatchProposal,
    PatchTestSummary, PatchVerificationOutcome, PatchVerified, TurnDone, agent, colony_human_path, colony_supervisor,
    format_relative_path, is_human_actor_path,
};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{ActorPath, Plain, Str, text};
use aethereal_tools::{ToolError, ToolSpec, tools};

pub use aethereal_bloomery_agent::AutoTriagePolicy;

/// Programmable `0`-token policy governing how [`HumanActor`] responds to failed or attention-blocked
/// [`PatchProposal`] verification results (Bloomery ADR-0006 §2.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.patch_policy")]
pub enum PatchPolicy {
    /// Default: bounce compile errors and blocking Sabi Attention defects straight back to the sending agent via
    /// colony mail at `0` LLM tokens without cluttering `HumanInbox`; enqueue only verified patches.
    #[default]
    BounceFailuresToSender,
    /// Bounce diagnostics back to the sending agent AND record a `CompileError` entry in `HumanInbox`.
    BounceAndRecord,
    /// Record a `CompileError` entry in `HumanInbox` without mailing the sending agent.
    RecordOnly,
}

/// One in-flight [`PatchProposal`] waiting for host verification results ([`PatchVerified`]).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.pending_patch_verification")]
pub struct PendingPatchVerification {
    /// Correlation identifier passed to `agent::verify_patch`.
    pub request_id: u64,
    /// Logical [`ActorPath`] of the authoring agent that sent the proposal.
    pub sender: ActorPath,
    /// Original typed proposal (retained for extra evidence links and fallback summary).
    pub proposal: PatchProposal,
    /// Timestamp when the proposal mail arrived in milliseconds.
    pub received_at_millis: u64,
}

/// Startup configuration for [`HumanActor`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.human_config")]
pub struct HumanActorConfig {
    /// Initial deterministic triage policy applied to incoming entries.
    pub auto_triage: AutoTriagePolicy,
    /// Initial deterministic patch verification failure policy (`BounceFailuresToSender` by default).
    pub patch_policy: PatchPolicy,
}

/// Typed system notification recording a failed self-edit build diagnostic in [`HumanActor`]'s mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.record_compile_error")]
pub struct RecordCompileError {
    /// Logical [`ActorPath`] of the agent whose `codeBranch` failed to compile.
    pub sender: ActorPath,
    /// Branch holding the broken source edit.
    pub branch: HeadRef,
    /// Source file path referenced by the diagnostic.
    pub file_path: Str,
    /// Concise compiler diagnostic summary.
    pub diagnostic: Str,
    /// Event timestamp in milliseconds.
    pub occurred_at_millis: u64,
}

/// Typed system notification recording an autonomous turn circuit-breaker halt in [`HumanActor`]'s mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.record_circuit_breaker")]
pub struct RecordCircuitBreaker {
    /// Logical [`ActorPath`] of the agent whose subtree tripped the circuit breaker.
    pub sender: ActorPath,
    /// Human-readable reason the subtree was paused.
    pub reason: Str,
    /// Number of consecutive autonomous turns reached before halting.
    pub autonomous_turns: u32,
    /// Event timestamp in milliseconds.
    pub occurred_at_millis: u64,
}

/// Typed notification recording a reviewable [`Patch`] directly in [`HumanActor`]'s mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.record_patch_entry")]
pub struct RecordPatchEntry {
    /// Logical [`ActorPath`] of the authoring agent that submitted the patch.
    pub sender: ActorPath,
    /// Optional content-addressed [`Patch`] reference (`DataLinkPatch::None` when unstaged).
    pub patch_ref: DataLinkPatch,
    /// Content-addressed unified diff blob for the patch.
    pub diff_blob: Ref<Blob>,
    /// Short patch headline shown in the inbox list.
    pub title: Str,
    /// Concise patch summary shown beneath the headline.
    pub summary: Str,
    /// Submission timestamp in milliseconds.
    pub occurred_at_millis: u64,
}

/// Marks one entry in [`HumanActor`]'s mailbox as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.mark_human_inbox_read")]
pub struct MarkHumanInboxRead {
    /// Identifier of the inbox entry to mark read.
    pub entry_id: InboxEntryId,
}

/// Marks one entry in [`HumanActor`]'s mailbox as read and resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.resolve_human_inbox_entry")]
pub struct ResolveHumanInboxEntry {
    /// Identifier of the inbox entry to resolve.
    pub entry_id: InboxEntryId,
}

/// Marks any [`InboxEntryKind::Patch`] entry matching `diff_blob` as read and resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.resolve_human_inbox_patch")]
pub struct ResolveHumanInboxPatch {
    /// Unified diff blob digest identifying the resolved patch.
    pub diff_blob: Ref<Blob>,
}

/// Updates [`HumanActor`]'s deterministic `0`-token auto-triage policy directly from Desk / host actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_human_auto_triage")]
pub struct SetHumanAutoTriage {
    /// New deterministic auto-triage policy to apply to future incoming items.
    pub policy: AutoTriagePolicy,
}

/// Updates [`HumanActor`]'s deterministic `0`-token patch verification failure policy from Desk / host actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_human_patch_policy")]
pub struct SetHumanPatchPolicy {
    /// New patch verification failure policy.
    pub policy: PatchPolicy,
}

/// Ask message reading a snapshot of [`HumanActor`]'s current [`HumanInbox`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.read_human_inbox")]
pub struct ReadHumanActorInbox;

/// Typed protocol spoken by live [`HumanActor`] for host mailbox reads, Desk actions, and system alerts.
#[protocol(
    AgentMail,
    AgentControl,
    AgentIdentity,
    PatchVerified,
    AgentStateRestore,
    ReadHumanActorInbox(answers = HumanInbox),
    MarkHumanInboxRead,
    ResolveHumanInboxEntry,
    ResolveHumanInboxPatch,
    SetHumanAutoTriage,
    SetHumanPatchPolicy,
    RecordCompileError,
    RecordCircuitBreaker,
    RecordPatchEntry,
)]
pub struct HumanMailbox;

/// Input payload for [`HumanActor`]'s `list_inbox` tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.list_inbox_in")]
#[tool(name = "list_inbox", output = ListInboxOut)]
pub struct ListInboxIn {
    /// Include already-resolved items alongside pending items when `true`.
    pub include_resolved: bool,
}

/// Output payload returned by [`HumanActor`]'s `list_inbox` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.list_inbox_out")]
pub struct ListInboxOut {
    /// Count of unresolved entries currently waiting in the mailbox.
    pub pending_count: u32,
    /// Count of unread, unresolved entries currently waiting in the mailbox.
    pub unread_count: u32,
    /// Entries matching the requested visibility filter.
    pub entries: Vec<InboxEntry>,
}

/// Input payload for [`HumanActor`]'s `mark_resolved` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.mark_resolved_in")]
#[tool(name = "mark_resolved", output = MarkResolvedOut)]
pub struct MarkResolvedIn {
    /// Identifier of the inbox entry to mark read and resolved.
    pub entry_id: InboxEntryId,
}

/// Output payload returned by [`HumanActor`]'s `mark_resolved` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.mark_resolved_out")]
pub struct MarkResolvedOut {
    /// Whether an entry with `entry_id` existed and was resolved.
    pub resolved: bool,
    /// Remaining count of unresolved entries in the mailbox.
    pub pending_count: u32,
}

/// Input payload for [`HumanActor`]'s `set_auto_triage` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_auto_triage_in")]
#[tool(name = "set_auto_triage", output = SetAutoTriageOut)]
pub struct SetAutoTriageIn {
    /// New deterministic auto-triage policy to apply to future incoming items.
    pub policy: AutoTriagePolicy,
}

/// Output payload returned by [`HumanActor`]'s `set_auto_triage` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_auto_triage_out")]
pub struct SetAutoTriageOut {
    /// Policy active before the update.
    pub previous: AutoTriagePolicy,
    /// Policy active after the update.
    pub current: AutoTriagePolicy,
}

/// Input payload for [`HumanActor`]'s `set_patch_policy` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_patch_policy_in")]
#[tool(name = "set_patch_policy", output = SetPatchPolicyOut)]
pub struct SetPatchPolicyIn {
    /// New deterministic patch failure handling policy (`BounceFailuresToSender`, `BounceAndRecord`, or `RecordOnly`).
    pub policy: PatchPolicy,
}

/// Output payload returned by [`HumanActor`]'s `set_patch_policy` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_patch_policy_out")]
pub struct SetPatchPolicyOut {
    /// Policy active before the update.
    pub previous: PatchPolicy,
    /// Policy active after the update.
    pub current: PatchPolicy,
}

/// Programmable first-class `Human` mailbox actor (Bloomery ADR-0006 §2.1).
///
/// Inspectable and editable directly as ordinary Rust actor code; deterministic `0`-token rules run inside `on_mail`
/// and typed record handlers while patches and alerts remain explicitly human-gated.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agents.human")]
pub struct HumanActor {
    inbox: HumanInbox,
    #[upgrade(default = InboxEntryId::new(1))]
    next_entry_id: InboxEntryId,
    auto_triage: AutoTriagePolicy,
    #[upgrade(default = PatchPolicy::BounceFailuresToSender)]
    patch_policy: PatchPolicy,
    #[upgrade(default = 1)]
    next_verify_request_id: u64,
    #[upgrade(default = Vec::new())]
    pending_verifications: Vec<PendingPatchVerification>,
    paused: bool,
}

impl HumanActor {
    fn allocate_id(&mut self) -> InboxEntryId {
        let id = self.next_entry_id;
        self.next_entry_id = id.next();
        id
    }

    fn allocate_verify_request_id(&mut self) -> u64 {
        let id = self.next_verify_request_id;
        self.next_verify_request_id = id.saturating_add(1);
        id
    }

    fn take_pending_verification(&mut self, request_id: u64) -> Option<PendingPatchVerification> {
        let pos = self.pending_verifications.iter().position(|item| item.request_id == request_id)?;
        Some(self.pending_verifications.swap_remove(pos))
    }

    fn pending_count_u32(&self) -> u32 {
        u32::try_from(self.inbox.pending_count()).unwrap_or(u32::MAX)
    }

    fn unread_count_u32(&self) -> u32 {
        u32::try_from(self.inbox.unread_count()).unwrap_or(u32::MAX)
    }

    fn publish_mailbox_status(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.paused {
            return agent::report_status(turn, AgentStatus::Paused, Str::from_static("mailbox paused"));
        }
        let pending = self.pending_count_u32();
        if pending > 0 {
            agent::report_status(turn, AgentStatus::NeedsYou, text!("{pending} pending in inbox"))
        } else {
            agent::report_status(turn, AgentStatus::Resting, Str::from_static("inbox clear"))
        }
    }

    fn append_entry(&mut self, mut entry: InboxEntry) -> InboxEntryId {
        let plain_message = entry.kind == InboxEntryKind::Message && entry.attachments.is_empty();
        match self.auto_triage {
            AutoTriagePolicy::Manual => {}
            AutoTriagePolicy::AutoReadMessages if plain_message => {
                entry.read = true;
            }
            AutoTriagePolicy::AutoResolvePlainMessages if plain_message => {
                entry.read = true;
                entry.resolved = true;
            }
            AutoTriagePolicy::AutoReadMessages | AutoTriagePolicy::AutoResolvePlainMessages => {}
        }
        let id = entry.id;
        self.inbox.push(entry);
        id
    }
}

fn classify_mail_kind(mail: &AgentMail) -> InboxEntryKind {
    if mail.attachments.iter().any(|link| link.patch.is_patch()) {
        return InboxEntryKind::Patch;
    }
    if let Some(first) = mail.attachments.first() {
        return InboxEntryKind::Artifact(first.kind_key);
    }
    InboxEntryKind::Message
}

fn mail_title(kind: InboxEntryKind, mail: &AgentMail) -> Str {
    match kind {
        InboxEntryKind::Patch => mail
            .attachments
            .iter()
            .find(|link| link.patch.is_patch() && !link.label.is_empty())
            .map_or_else(|| Str::from_static("Patch ready for review"), |link| link.label.clone()),
        InboxEntryKind::Artifact(_) => mail
            .attachments
            .first()
            .filter(|link| !link.label.is_empty())
            .map_or_else(|| Str::from_static("Artifact delivered"), |link| link.label.clone()),
        InboxEntryKind::Message => {
            if is_human_actor_path(&mail.sender) {
                Str::from_static("Note to self")
            } else {
                let supervisor = colony_supervisor(&mail.sender);
                let relative = format_relative_path(&supervisor, &mail.sender);
                text!("Message from {relative}")
            }
        }
        InboxEntryKind::CompileError => Str::from_static("Compile error"),
        InboxEntryKind::CircuitBreaker => Str::from_static("Circuit breaker triggered"),
    }
}

#[aethereal_bloomery_agent::agent(
    label = "Human",
    prompt = "First-class human operator mailbox actor holding reviewable patches, escalations, and diagnostics.",
    bundle = false
)]
#[tools]
#[actor(parent = Anywhere)]
impl HumanActor {
    fn begin(config: HumanActorConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent::begin(turn)?;
        agent::offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self {
            inbox: HumanInbox::new(),
            next_entry_id: InboxEntryId::new(1),
            auto_triage: config.auto_triage,
            patch_policy: config.patch_policy,
            next_verify_request_id: 1,
            pending_verifications: Vec::new(),
            paused: false,
        })
    }

    /// Lists entries currently stored in `Human`'s mailbox, optionally including resolved items.
    #[agent(shared)]
    #[tool(spec)]
    fn list_inbox(&mut self, input: ListInboxIn) -> ListInboxOut {
        let entries =
            self.inbox.entries.iter().filter(|entry| input.include_resolved || !entry.resolved).cloned().collect();
        ListInboxOut { pending_count: self.pending_count_u32(), unread_count: self.unread_count_u32(), entries }
    }

    /// Marks one inbox entry as read and resolved by its typed [`InboxEntryId`].
    #[agent(shared)]
    #[tool(spec)]
    fn mark_resolved(
        &mut self,
        input: MarkResolvedIn,
        turn: &mut Turn<'_, Self>,
    ) -> Result<MarkResolvedOut, ToolError> {
        let resolved = self.inbox.resolve(input.entry_id);
        if resolved {
            self.publish_mailbox_status(turn)?;
        }
        Ok(MarkResolvedOut { resolved, pending_count: self.pending_count_u32() })
    }

    /// Updates [`HumanActor`]'s deterministic `0`-token auto-triage policy for incoming items.
    #[agent(shared)]
    #[tool(spec)]
    fn set_auto_triage(
        &mut self,
        input: SetAutoTriageIn,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SetAutoTriageOut, ToolError> {
        let previous = self.auto_triage;
        self.auto_triage = input.policy;
        self.publish_mailbox_status(turn)?;
        Ok(SetAutoTriageOut { previous, current: self.auto_triage })
    }

    /// Marks one inbox entry as read in `Human`'s authoritative mailbox.
    #[tell]
    fn mark_inbox_read(&mut self, cmd: MarkHumanInboxRead, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.inbox.mark_read(cmd.entry_id) {
            self.publish_mailbox_status(turn)?;
        }
        Ok(())
    }

    /// Marks one inbox entry as read and resolved in `Human`'s authoritative mailbox.
    #[tell]
    fn resolve_inbox_entry(&mut self, cmd: ResolveHumanInboxEntry, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.inbox.resolve(cmd.entry_id) {
            self.publish_mailbox_status(turn)?;
        }
        Ok(())
    }

    /// Resolves any pending patch entry in `Human`'s mailbox whose attached diff matches `cmd.diff_blob`.
    #[tell]
    fn resolve_inbox_patch(&mut self, cmd: ResolveHumanInboxPatch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut changed = false;
        for entry in &mut self.inbox.entries {
            let matches_patch = entry.kind == InboxEntryKind::Patch
                && entry.attachments.iter().any(|link| link.is_kind::<Patch>() && link.blob == cmd.diff_blob);
            if matches_patch && !entry.resolved {
                entry.read = true;
                entry.resolved = true;
                changed = true;
            }
        }
        if changed {
            self.publish_mailbox_status(turn)?;
        }
        Ok(())
    }

    /// Updates [`HumanActor`]'s deterministic `0`-token auto-triage policy from Desk / host actions.
    /// Updates `Human`'s deterministic `0`-token patch verification failure policy.
    #[agent(shared)]
    #[tool(spec)]
    fn set_patch_policy(&mut self, input: SetPatchPolicyIn) -> SetPatchPolicyOut {
        let previous = self.patch_policy;
        self.patch_policy = input.policy;
        SetPatchPolicyOut { previous, current: self.patch_policy }
    }

    #[tell]
    fn set_human_auto_triage(&mut self, cmd: SetHumanAutoTriage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.auto_triage = cmd.policy;
        self.publish_mailbox_status(turn)
    }

    /// Updates [`HumanActor`]'s deterministic `0`-token patch verification failure policy from Desk / host actions.
    #[tell]
    fn set_human_patch_policy(&mut self, cmd: SetHumanPatchPolicy, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.patch_policy = cmd.policy;
        self.publish_mailbox_status(turn)
    }

    /// Records a failed self-edit build diagnostic directly into `Human`'s mailbox.
    #[tell]
    fn record_compile_error(&mut self, notice: RecordCompileError, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let id = self.allocate_id();
        let title = text!("Compile error in {}", notice.file_path);
        let body = text!("{}: {}", notice.branch, notice.diagnostic);
        self.append_entry(InboxEntry {
            id,
            kind: InboxEntryKind::CompileError,
            sender: notice.sender,
            title,
            body,
            attachments: Vec::new(),
            created_at_millis: notice.occurred_at_millis,
            read: false,
            resolved: false,
        });
        self.publish_mailbox_status(turn)
    }

    /// Records an autonomous turn circuit-breaker alert directly into `Human`'s mailbox.
    #[tell]
    fn record_circuit_breaker(&mut self, notice: RecordCircuitBreaker, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let id = self.allocate_id();
        let title = text!("Circuit breaker after {} turns", notice.autonomous_turns);
        self.append_entry(InboxEntry {
            id,
            kind: InboxEntryKind::CircuitBreaker,
            sender: notice.sender,
            title,
            body: notice.reason,
            attachments: Vec::new(),
            created_at_millis: notice.occurred_at_millis,
            read: false,
            resolved: false,
        });
        self.publish_mailbox_status(turn)
    }

    /// Records a typed reviewable [`Patch`] directly into `Human`'s mailbox.
    #[tell]
    fn record_patch_entry(&mut self, notice: RecordPatchEntry, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let id = self.allocate_id();
        let link = match notice.patch_ref {
            DataLinkPatch::Patch(patch_ref) => DataLink::for_patch(patch_ref, notice.diff_blob, notice.title.clone()),
            DataLinkPatch::None => DataLink::for_kind::<Patch>(notice.diff_blob, notice.title.clone()),
        };
        self.append_entry(InboxEntry {
            id,
            kind: InboxEntryKind::Patch,
            sender: notice.sender,
            title: notice.title,
            body: notice.summary,
            attachments: vec![link],
            created_at_millis: notice.occurred_at_millis,
            read: false,
            resolved: false,
        });
        self.publish_mailbox_status(turn)
    }

    /// Returns a snapshot of `Human`'s complete [`HumanInbox`].
    #[request]
    fn read_inbox(&mut self, _: ReadHumanActorInbox) -> Result<Reply<HumanInbox>, Fault> {
        Ok(Reply::Now(self.inbox.clone()))
    }

    #[agent]
    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let MailPayload::PatchProposal(proposal) = mail.payload {
            let proposal = *proposal;
            let request_id = self.allocate_verify_request_id();
            self.pending_verifications.push(PendingPatchVerification {
                request_id,
                sender: mail.sender.clone(),
                proposal: proposal.clone(),
                received_at_millis: mail.sent_at_millis,
            });
            agent::verify_patch(turn, request_id, mail.sender, proposal)?;
            return agent::report_status(turn, AgentStatus::Reflex, Str::from_static("verifying patch proposal"));
        }

        let kind = classify_mail_kind(&mail);
        let title = mail_title(kind, &mail);
        let id = self.allocate_id();
        self.append_entry(InboxEntry {
            id,
            kind,
            sender: mail.sender,
            title,
            body: mail.body,
            attachments: mail.attachments,
            created_at_millis: mail.sent_at_millis,
            read: false,
            resolved: false,
        });
        self.publish_mailbox_status(turn)
    }

    #[agent]
    fn on_patch_verified(&mut self, verified: PatchVerified, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let pending = self.take_pending_verification(verified.request_id);
        let extra_evidence = pending.as_ref().map_or_else(Vec::new, |item| item.proposal.evidence.clone());
        let sender = verified.sender;

        match verified.outcome {
            PatchVerificationOutcome::Verified {
                patch_ref,
                patch,
                verification_summary,
                open_hotspots,
                discharged_count,
                merge_status,
                test_summary,
                verified_at_millis,
                ..
            } => {
                let id = self.allocate_id();
                let title = if patch.summary.is_empty() {
                    text!("Patch {} from {}", patch.patch_id, patch.source_branch)
                } else {
                    patch.summary.clone()
                };
                let merge_note = match merge_status {
                    MergeStatus::Clean => "Clean merge",
                    MergeStatus::Overlaps => "Merge overlaps",
                    MergeStatus::Unknown | MergeStatus::Checking => "Merge not checked",
                };
                let body = if open_hotspots > 0 || discharged_count > 0 {
                    text!(
                        "{verification_summary} ({merge_note}; {open_hotspots} hotspot(s), {discharged_count} discharged)"
                    )
                } else if verification_summary.is_empty() {
                    match test_summary {
                        PatchTestSummary::Passed { passed, ignored: 0 } => text!(
                            "{merge_note} from `{}` into `{}` ({passed} test(s) passed).",
                            patch.source_branch,
                            patch.target_branch
                        ),
                        PatchTestSummary::Passed { passed, ignored } => text!(
                            "{merge_note} from `{}` into `{}` ({passed} test(s) passed, {ignored} ignored).",
                            patch.source_branch,
                            patch.target_branch
                        ),
                        PatchTestSummary::NoTests | PatchTestSummary::Skipped { .. } => {
                            text!("{merge_note} from `{}` into `{}`.", patch.source_branch, patch.target_branch)
                        }
                    }
                } else {
                    text!("{verification_summary} ({merge_note})")
                };
                let primary_link = match patch_ref {
                    DataLinkPatch::Patch(reference) => DataLink::for_patch(reference, patch.diff_blob, title.clone()),
                    DataLinkPatch::None => DataLink::for_kind::<Patch>(patch.diff_blob, title.clone()),
                };
                let mut attachments = Vec::with_capacity(1 + extra_evidence.len());
                attachments.push(primary_link);
                attachments.extend(extra_evidence);
                self.append_entry(InboxEntry {
                    id,
                    kind: InboxEntryKind::Patch,
                    sender,
                    title,
                    body,
                    attachments,
                    created_at_millis: verified_at_millis,
                    read: false,
                    resolved: false,
                });
                self.publish_mailbox_status(turn)
            }
            PatchVerificationOutcome::CompileFailed { branch, crate_target, diagnostic, occurred_at_millis } => {
                let bounce_body = text!(
                    "Patch verification failed on `{branch}` ({crate_target}):
{diagnostic}

Fix the build and resend via `send_patch`."
                );
                match self.patch_policy {
                    PatchPolicy::BounceFailuresToSender => {
                        let reply =
                            AgentMail::new(colony_human_path(turn.path()), bounce_body).at_millis(occurred_at_millis);
                        agent::send_mail(turn, sender, reply)?;
                        agent::report_status(
                            turn,
                            AgentStatus::Reflex,
                            Str::from_static("bounced failed patch to sender"),
                        )
                    }
                    PatchPolicy::BounceAndRecord => {
                        let reply =
                            AgentMail::new(colony_human_path(turn.path()), bounce_body).at_millis(occurred_at_millis);
                        agent::send_mail(turn, sender.clone(), reply)?;
                        let id = self.allocate_id();
                        self.append_entry(InboxEntry {
                            id,
                            kind: InboxEntryKind::CompileError,
                            sender,
                            title: text!("Patch compile failed ({crate_target})"),
                            body: text!("{branch}: {diagnostic}"),
                            attachments: Vec::new(),
                            created_at_millis: occurred_at_millis,
                            read: false,
                            resolved: false,
                        });
                        self.publish_mailbox_status(turn)
                    }
                    PatchPolicy::RecordOnly => {
                        let id = self.allocate_id();
                        self.append_entry(InboxEntry {
                            id,
                            kind: InboxEntryKind::CompileError,
                            sender,
                            title: text!("Patch compile failed ({crate_target})"),
                            body: text!("{branch}: {diagnostic}"),
                            attachments: Vec::new(),
                            created_at_millis: occurred_at_millis,
                            read: false,
                            resolved: false,
                        });
                        self.publish_mailbox_status(turn)
                    }
                }
            }
            PatchVerificationOutcome::TestsFailed {
                branch,
                crate_dir,
                passed,
                failed,
                diagnostic,
                occurred_at_millis,
            } => {
                let bounce_body = if failed > 0 {
                    text!(
                        "WASM unit tests failed on `{branch}` ({crate_dir}: {passed} passed, {failed} failed):
{diagnostic}

Fix the failing tests and resend via `send_patch`."
                    )
                } else {
                    text!(
                        "WASM unit tests failed to build on `{branch}` ({crate_dir}):
{diagnostic}

Fix the test build and resend via `send_patch`."
                    )
                };
                let entry_title = if failed > 0 {
                    text!("Patch tests failed ({crate_dir}: {failed} failed)")
                } else {
                    text!("Patch test build failed ({crate_dir})")
                };
                match self.patch_policy {
                    PatchPolicy::BounceFailuresToSender => {
                        let reply =
                            AgentMail::new(colony_human_path(turn.path()), bounce_body).at_millis(occurred_at_millis);
                        agent::send_mail(turn, sender, reply)?;

                        agent::report_status(
                            turn,
                            AgentStatus::Reflex,
                            Str::from_static("bounced failing tests to sender"),
                        )
                    }
                    PatchPolicy::BounceAndRecord => {
                        let reply =
                            AgentMail::new(colony_human_path(turn.path()), bounce_body).at_millis(occurred_at_millis);
                        agent::send_mail(turn, sender.clone(), reply)?;

                        let id = self.allocate_id();
                        self.append_entry(InboxEntry {
                            id,
                            kind: InboxEntryKind::CompileError,
                            sender,
                            title: entry_title,
                            body: text!("{branch}: {diagnostic}"),
                            attachments: Vec::new(),
                            created_at_millis: occurred_at_millis,
                            read: false,
                            resolved: false,
                        });

                        self.publish_mailbox_status(turn)
                    }
                    PatchPolicy::RecordOnly => {
                        let id = self.allocate_id();
                        self.append_entry(InboxEntry {
                            id,
                            kind: InboxEntryKind::CompileError,
                            sender,
                            title: entry_title,
                            body: text!("{branch}: {diagnostic}"),
                            attachments: Vec::new(),
                            created_at_millis: occurred_at_millis,
                            read: false,
                            resolved: false,
                        });

                        self.publish_mailbox_status(turn)
                    }
                }
            }
            PatchVerificationOutcome::NeedsAttention {
                branch,
                open_defects,
                open_hotspots,
                findings_card,
                occurred_at_millis,
            } => {
                let bounce_body = text!(
                    "Patch verification on `{branch}` blocked by {open_defects} Sabi Attention defect(s) ({open_hotspots} hotspot(s)):
{findings_card}

Address the findings or supply explicit discharges and resend via `send_patch`."
                );
                match self.patch_policy {
                    PatchPolicy::BounceFailuresToSender => {
                        let reply =
                            AgentMail::new(colony_human_path(turn.path()), bounce_body).at_millis(occurred_at_millis);
                        agent::send_mail(turn, sender, reply)?;
                        agent::report_status(
                            turn,
                            AgentStatus::Reflex,
                            Str::from_static("bounced attention defects to sender"),
                        )
                    }
                    PatchPolicy::BounceAndRecord => {
                        let reply =
                            AgentMail::new(colony_human_path(turn.path()), bounce_body).at_millis(occurred_at_millis);
                        agent::send_mail(turn, sender.clone(), reply)?;
                        let id = self.allocate_id();
                        self.append_entry(InboxEntry {
                            id,
                            kind: InboxEntryKind::CompileError,
                            sender,
                            title: text!("Patch needs attention ({open_defects} defect(s))"),
                            body: findings_card,
                            attachments: Vec::new(),
                            created_at_millis: occurred_at_millis,
                            read: false,
                            resolved: false,
                        });
                        self.publish_mailbox_status(turn)
                    }
                    PatchPolicy::RecordOnly => {
                        let id = self.allocate_id();
                        self.append_entry(InboxEntry {
                            id,
                            kind: InboxEntryKind::CompileError,
                            sender,
                            title: text!("Patch needs attention ({open_defects} defect(s))"),
                            body: findings_card,
                            attachments: Vec::new(),
                            created_at_millis: occurred_at_millis,
                            read: false,
                            resolved: false,
                        });
                        self.publish_mailbox_status(turn)
                    }
                }
            }
        }
    }

    #[agent]
    fn on_turn_done(&mut self, _done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.publish_mailbox_status(turn)
    }

    #[agent]
    fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match control {
            AgentControl::Pause => {
                self.paused = true;
                agent::report_status(turn, AgentStatus::Paused, Str::from_static("mailbox paused"))
            }
            AgentControl::Resume | AgentControl::Wake => {
                self.paused = false;
                self.publish_mailbox_status(turn)
            }
            AgentControl::StopTurn => agent::interrupt(turn),
            AgentControl::Archive => {
                self.paused = true;
                agent::withdraw_tools(turn)?;
                agent::report_status(turn, AgentStatus::Done, Str::from_static("mailbox archived"))
            }
        }
    }
}
