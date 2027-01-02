//! Typed [`Patch`] and [`HumanInbox`] artifacts for the first-class live `HumanActor` (Bloomery ADR-0006).
//!
//! Reviewable patches, agent escalations, compile errors, circuit-breaker notices, and arbitrary future typed
//! artifacts all travel through one uniform mailbox and open in whichever `Stage` declares `type Input = T`.

use crate::DataLink;
use aethereal_bloomery_journal::{AgentId, Blob, ErasedRef, HeadRef, Ref, Seq};
use aethereal_data::{ActorPath, Key, KindKey, Migrate, Plain, Str};
use alloc::vec::Vec;
use core::fmt;

/// Stable numeric identifier for one reviewable [`Patch`] artifact.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.patch_id")]
pub struct PatchId(pub u64);

impl PatchId {
    /// Constructs a patch identifier from its numeric ordinal.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Underlying numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Next sequential patch identifier (`self + 1`, saturating).
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl Key for PatchId {}

impl fmt::Display for PatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "patch#{}", self.0)
    }
}

/// Attached `DomainReviewCard` (`bloomery.review.domain_card`) reference on a [`Patch`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "bloomery.patch.review_card_ref")]
pub enum PatchReviewCard {
    /// No domain review card is attached to this patch.
    #[default]
    Absent,
    /// Content-addressed `DomainReviewCard` (`bloomery.review.domain_card`) reference.
    Attached(ErasedRef),
}

impl PatchReviewCard {
    /// Attached erased journal reference when [`Self::Attached`].
    #[must_use]
    pub const fn erased_ref(self) -> Option<ErasedRef> {
        match self {
            Self::Absent => None,
            Self::Attached(reference) => Some(reference),
        }
    }
}

/// Compiled candidate `.wasm` blob attached to a [`Patch`] for isolated ADR-0077 `Environments` live preview.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "bloomery.patch.preview_wasm")]
pub enum PatchPreviewWasm {
    /// No candidate `.wasm` preview artifact is attached.
    #[default]
    Absent,
    /// Compiled `.wasm` blob ready for sandboxed preview.
    Blob(Ref<Blob>),
}

impl PatchPreviewWasm {
    /// Preview `.wasm` blob reference when [`Self::Blob`].
    #[must_use]
    pub const fn blob_ref(self) -> Option<Ref<Blob>> {
        match self {
            Self::Absent => None,
            Self::Blob(blob) => Some(blob),
        }
    }
}

/// Typed diff artifact targeting a branch for human review and atomic merge (Bloomery ADR-0006 §2.3).
///
/// Used uniformly for application edits, Bloomery self-edits, `Human` actor edits, and `codeBranch` promotions.
/// Optional `DomainReviewCard` (`bloomery.review.domain_card`) and Sabi cost/attention evidence travel as
/// content-addressed [`ErasedRef`] journal links so `aethereal-bloomery-agent` stays free of circular stage-crate
/// dependencies while preserving full ADR-0063 kind verification.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.patch")]
pub struct Patch {
    /// Stable numeric identifier for this patch.
    pub patch_id: PatchId,
    /// Authoring agent that produced this patch.
    pub author: AgentId,
    /// Source branch holding the candidate commits (for example an `OwnedBranch` or `codeBranch`).
    pub source_branch: HeadRef,
    /// Target branch to merge into (for example `engine/main` or the nearest code-owning ancestor).
    pub target_branch: HeadRef,
    /// Concise human-readable title or summary of the change.
    pub summary: Str,
    /// Content-addressed unified diff blob stored in the journal.
    pub diff_blob: Ref<Blob>,
    /// Journal [`Seq`] identifiers of `BuildRequested` entries verifying this patch.
    pub build_ids: Vec<Seq>,
    /// Content-addressed `DomainReviewCard` (`bloomery.review.domain_card`) artifact reference.
    pub review_card: PatchReviewCard,
    /// Content-addressed Sabi cost and attention evidence artifact references.
    pub sabi_evidence: Vec<ErasedRef>,
    /// Compiled candidate `.wasm` blob for isolated ADR-0077 `Environments` live preview.
    pub preview_wasm: PatchPreviewWasm,
}

/// Stable numeric identifier for one entry in [`HumanInbox`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.inbox_entry_id")]
pub struct InboxEntryId(pub u64);

impl InboxEntryId {
    /// Constructs an inbox entry identifier from its numeric ordinal.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Underlying numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Next sequential inbox entry identifier (`self + 1`, saturating).
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl Key for InboxEntryId {}

impl fmt::Display for InboxEntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "inbox#{}", self.0)
    }
}

/// Classification of one [`InboxEntry`] delivered to live `HumanActor` (Bloomery ADR-0006 §2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.inbox_entry_kind")]
pub enum InboxEntryKind {
    /// Reviewable typed [`Patch`] artifact targeting a branch.
    Patch,
    /// Escalation or decision request from an agent (`AskHuman` / `NeedsYou`).
    Message,
    /// Failed self-edit Sabi build diagnostic referencing the agent's `codeBranch`.
    CompileError,
    /// Autonomous agent-to-agent turn circuit-breaker alert pausing a subtree.
    CircuitBreaker,
    /// Extensible typed ADR-0063 artifact opening in any matching `Stage::Input = T`.
    Artifact(KindKey),
}

/// Deterministic `0`-token inbox triage policy configured on `HumanActor` (Bloomery ADR-0006 §2.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.auto_triage_policy")]
pub enum AutoTriagePolicy {
    /// Leave every incoming item unread and unresolved for explicit human review.
    #[default]
    Manual,
    /// Mark plain informational `Message` entries as read automatically while keeping patches and alerts unread.
    AutoReadMessages,
    /// Resolve plain `Message` entries without attachments automatically while keeping patches and alerts pending.
    AutoResolvePlainMessages,
}

/// One typed entry stored in [`HumanInbox`] (Bloomery ADR-0006 §2.2).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.inbox_entry")]
pub struct InboxEntry {
    /// Stable numeric identifier for this inbox item.
    pub id: InboxEntryId,
    /// Classification determining badge, triage behavior, and Stage dispatch.
    pub kind: InboxEntryKind,
    /// Logical colony [`ActorPath`] that delivered this item.
    pub sender: ActorPath,
    /// Short subject or headline shown in the Inbox list.
    pub title: Str,
    /// Concise message body or diagnostic summary.
    pub body: Str,
    /// Zero or more typed ADR-0063 data links (including [`Patch`] refs) attached to this item.
    pub attachments: Vec<DataLink>,
    /// Creation timestamp supplied by the colony host in milliseconds.
    pub created_at_millis: u64,
    /// Whether the human operator has read this entry.
    pub read: bool,
    /// Whether this entry has been resolved (applied, dismissed, or acknowledged).
    pub resolved: bool,
}

/// Durable mailbox state owned exclusively by live `HumanActor` (Bloomery ADR-0006 §2.1, §2.4).
///
/// Also serves as `Stage::Input = HumanInbox` so clicking `Open Stage` in Desk opens the full Inbox Stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.human_inbox")]
pub struct HumanInbox {
    /// Pending and resolved inbox entries in delivery order.
    pub entries: Vec<InboxEntry>,
}

impl HumanInbox {
    /// Creates an empty mailbox.
    #[must_use]
    pub const fn new() -> Self {
        Self { entries: Vec::new() }
    }

    /// Number of unread, unresolved entries currently waiting on the human operator.
    #[must_use]
    pub fn unread_count(&self) -> usize {
        self.entries.iter().filter(|entry| !entry.read && !entry.resolved).count()
    }

    /// Number of unresolved entries currently open in the mailbox.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.entries.iter().filter(|entry| !entry.resolved).count()
    }

    /// Looks up an entry by its typed [`InboxEntryId`].
    #[must_use]
    pub fn entry(&self, id: InboxEntryId) -> Option<&InboxEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// Appends `entry` to the mailbox.
    pub fn push(&mut self, entry: InboxEntry) {
        self.entries.push(entry);
    }

    /// Marks the entry with `id` as read, returning `true` when found.
    pub fn mark_read(&mut self, id: InboxEntryId) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.read = true;
            return true;
        }
        false
    }

    /// Marks the entry with `id` as read and resolved, returning `true` when found.
    pub fn resolve(&mut self, id: InboxEntryId) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.read = true;
            entry.resolved = true;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::Batch;
    use aethereal_data::{Budget, Kind, from_bytes, to_bytes};
    use alloc::vec;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.sample_evidence")]
    struct SampleEvidence {
        score: u32,
    }

    #[test]
    fn patch_and_human_inbox_track_unread_resolved_and_roundtrip_evidence() {
        // Catches broken unread/resolved bookkeeping or dropped ErasedRef evidence in Patch/HumanInbox.
        let mut batch = Batch::new();
        let diff_blob = batch.stage(&Blob(b"diff".to_vec())).expect("stage diff");
        let evidence = batch.stage(&SampleEvidence { score: 99 }).expect("stage evidence").erase();
        let patch = Patch {
            patch_id: PatchId::new(7),
            author: AgentId::new(2),
            source_branch: HeadRef::DeskAgent(AgentId::new(2)),
            target_branch: HeadRef::EngineMain,
            summary: Str::from_static("Optimize audio bounce"),
            diff_blob,
            build_ids: vec![Seq::new(10), Seq::new(11)],
            review_card: PatchReviewCard::Attached(evidence),
            sabi_evidence: vec![evidence],
            preview_wasm: PatchPreviewWasm::Absent,
        };
        let patch_ref = batch.stage(&patch).expect("stage patch");
        assert_eq!(
            patch.review_card.erased_ref().and_then(ErasedRef::typed::<SampleEvidence>).map(|r| r.digest()),
            Some(evidence.digest())
        );

        let mut inbox = HumanInbox::new();
        inbox.push(InboxEntry {
            id: InboxEntryId::new(1),
            kind: InboxEntryKind::Patch,
            sender: ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:2"),
            title: Str::from_static("Optimize audio bounce"),
            body: Str::from_static("All checks green."),
            attachments: vec![DataLink::for_patch(patch_ref, diff_blob, Str::from_static("Patch #7"))],
            created_at_millis: 1000,
            read: false,
            resolved: false,
        });
        inbox.push(InboxEntry {
            id: InboxEntryId::new(2),
            kind: InboxEntryKind::Artifact(SampleEvidence::KEY),
            sender: ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:3"),
            title: Str::from_static("Trace ready"),
            body: Str::from_static("Captured frame."),
            attachments: Vec::new(),
            created_at_millis: 2000,
            read: false,
            resolved: false,
        });

        assert_eq!(inbox.unread_count(), 2);
        assert_eq!(inbox.pending_count(), 2);
        assert!(inbox.mark_read(InboxEntryId::new(1)));
        assert_eq!(inbox.unread_count(), 1);
        assert_eq!(inbox.pending_count(), 2);
        assert!(inbox.resolve(InboxEntryId::new(1)));
        assert_eq!(inbox.unread_count(), 1);
        assert_eq!(inbox.pending_count(), 1);

        let bytes = to_bytes(&inbox).expect("encode inbox");
        let decoded: HumanInbox = from_bytes(&bytes, &mut Budget::new(8192)).expect("decode inbox");
        assert_eq!(decoded, inbox);
    }
}
