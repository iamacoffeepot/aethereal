//! Typed colony messaging, event delivery, lifecycle, and supervision vocabulary (Bloomery ADR-0005).
//!
//! All internal addressing uses typed [`ActorPath`] values rather than display strings or a flat address enum so
//! renaming an agent never breaks routing, tool dispatch, or mailbox delivery. Colony-relative formatting and parsing
//! ([`crate::format_relative_path`], [`crate::parse_relative_path`]) are strictly prompt/wire boundary codecs.

use crate::Patch;
use aethereal_bloomery_journal::{AgentSessionId, Batch, Blob, Entry, ErasedRef, Ref, Seq};
use aethereal_data::{ActorPath, Key, Kind, KindKey, KindName, Migrate, Plain, Str};
use aethereal_tools::{Caller, ToolScope};
use std::vec::Vec;

/// Subscribed journal or stage event notification delivered to a live `#[agent]` actor at `0` LLM tokens
/// (Bloomery ADR-0005 §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.event")]
pub struct AgentEvent {
    /// ADR-0063 kind key matching one of the agent's declared `on = [...]` subscriptions.
    pub kind_key: KindKey,
    /// Journal sequence number of the committed entry (`Seq::ZERO` for synthetic stage events).
    pub seq: Seq,
    /// Content-addressed payload blob reference in the journal.
    pub payload: Ref<Blob>,
}

impl AgentEvent {
    /// Constructs an event notification for kind `K` at journal sequence `seq` carrying `payload`.
    #[must_use]
    pub const fn for_kind<K: Kind>(seq: Seq, payload: Ref<Blob>) -> Self {
        Self { kind_key: K::KEY, seq, payload }
    }

    /// Builds an [`AgentEvent`] from a raw journal [`Entry`] when `is_subscribed` accepts its [`KindKey`], staging the
    /// entry payload bytes into a [`Blob`] reference.
    ///
    /// Returns `None` when no live `#[agent]` subscribes to the entry kind or staging fails.
    pub fn from_subscribed_entry(entry: &Entry, is_subscribed: impl FnOnce(KindKey) -> bool) -> Option<Self> {
        if !is_subscribed(entry.kind_key) {
            return None;
        }
        let mut batch = Batch::new();
        let payload = batch.stage(&Blob(entry.payload.clone())).ok()?;
        Some(Self { kind_key: entry.kind_key, seq: entry.seq, payload })
    }

    /// Returns `true` when this event's `kind_key` matches `K::KEY`.
    #[must_use]
    pub fn is_kind<K: Kind>(&self) -> bool {
        self.kind_key == K::KEY
    }
}

/// Lifecycle policy controlling whether an agent persists in the colony tree or auto-archives after completion
/// (Bloomery ADR-0005 §2.5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.lifetime")]
pub enum AgentLifetime {
    /// Stays in the colony tree, remains subscribed to events, and restores cleanly on boot.
    Persistent,
    /// Default for agent-spawned one-off workers; transitions to [`AgentStatus::Done`] and enters auto-archive
    /// countdown upon completion.
    #[default]
    Ephemeral,
}

/// Live execution status reported by or tracked for an agent actor (Bloomery ADR-0005).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.status")]
pub enum AgentStatus {
    /// Resident at zero LLM tokens, listening for subscribed events, mail, or timers.
    #[default]
    Resting,
    /// Executing deterministic Rust reflex code at zero LLM tokens.
    Reflex,
    /// Active LLM cortex turn in progress.
    Thinking,
    /// Waiting on human decision or input (`AskHuman`).
    NeedsYou,
    /// Completed its objective.
    Done,
    /// Paused explicitly or by subtree cascade / autonomous turn circuit breaker.
    Paused,
    /// Faulted or failed self-edit compilation (last-known-good wasm kept intact or reflex halted).
    Error,
}

impl AgentStatus {
    /// Short human-readable status badge label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Resting => "Resting",
            Self::Reflex => "Reflex",
            Self::Thinking => "Thinking",
            Self::NeedsYou => "Needs You",
            Self::Done => "Done",
            Self::Paused => "Paused",
            Self::Error => "Error",
        }
    }
}

/// Whether a [`DataLink`] points to a reviewable [`Patch`] artifact in the journal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.data_link_patch")]
pub enum DataLinkPatch {
    /// Generic ADR-0063 artifact blob with no associated [`Patch`] record.
    #[default]
    None,
    /// Reviewable [`Patch`] artifact stored at this journal reference.
    Patch(Ref<Patch>),
}

impl DataLinkPatch {
    /// Returns `true` when this link points to a reviewable [`Patch`].
    #[must_use]
    pub const fn is_patch(self) -> bool {
        matches!(self, Self::Patch(_))
    }

    /// Referenced [`Patch`] artifact when [`Self::Patch`].
    #[must_use]
    pub const fn patch_ref(self) -> Option<Ref<Patch>> {
        match self {
            Self::None => None,
            Self::Patch(patch) => Some(patch),
        }
    }
}

/// Typed ADR-0063 data reference attached to colony mail, prompts, or human inbox entries (Bloomery ADR-0005,
/// ADR-0006).
///
/// Carrying `kind_key` beside the content-addressed `blob` lets Desk and Stages open any attachment directly in
/// whatever `Stage` declares `type Input = T`. When the attachment refers to a reviewable [`Patch`], `patch` carries
/// [`DataLinkPatch::Patch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.data_link")]
pub struct DataLink {
    /// ADR-0063 kind key identifying the referenced payload for `Stage::Input` dispatch.
    pub kind_key: KindKey,
    /// Content-addressed blob payload in the journal.
    pub blob: Ref<Blob>,
    /// Short human-readable label displayed on the link chip.
    pub label: Str,
    /// Typed [`Patch`] reference when this link points to a reviewable patch artifact.
    pub patch: DataLinkPatch,
}

impl DataLink {
    /// Constructs a typed data link for kind `K` pointing to `blob`.
    #[must_use]
    pub const fn for_kind<K: Kind>(blob: Ref<Blob>, label: Str) -> Self {
        Self { kind_key: K::KEY, blob, label, patch: DataLinkPatch::None }
    }

    /// Whether this link targets an ADR-0063 artifact of kind `K`.
    #[must_use]
    pub fn is_kind<K: Kind>(&self) -> bool {
        self.kind_key == K::KEY
    }

    /// Constructs a typed data link from an explicit [`KindKey`] and `blob`.
    #[must_use]
    pub const fn from_key(kind_key: KindKey, blob: Ref<Blob>, label: Str) -> Self {
        Self { kind_key, blob, label, patch: DataLinkPatch::None }
    }

    /// Constructs a typed data link from an [`ErasedRef`]'s kind key paired with its payload `blob`.
    #[must_use]
    pub const fn from_erased(artifact: ErasedRef, blob: Ref<Blob>, label: Str) -> Self {
        Self { kind_key: artifact.kind_key(), blob, label, patch: DataLinkPatch::None }
    }

    /// Constructs a typed data link referencing a reviewable [`Patch`] and its unified diff blob.
    #[must_use]
    pub const fn for_patch(patch: Ref<Patch>, diff_blob: Ref<Blob>, label: Str) -> Self {
        Self { kind_key: Patch::KEY, blob: diff_blob, label, patch: DataLinkPatch::Patch(patch) }
    }
}

/// Alias for [`DataLink`] when attached to [`AgentMail`], [`TurnDone`], or [`PromptRequest`].
pub type MailAttachment = DataLink;

/// Asynchronous mail delivered uniformly between colony `#[agent]` actors (including `HumanActor`) addressed by
/// logical [`ActorPath`] (Bloomery ADR-0005, ADR-0006).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.mail")]
pub struct AgentMail {
    /// Logical colony [`ActorPath`] that sent this message.
    pub sender: ActorPath,
    /// Concise prose message body.
    pub body: Str,
    /// Zero or more typed ADR-0063 data links attached to this message.
    pub attachments: Vec<MailAttachment>,
    /// Send timestamp supplied by the colony host in milliseconds.
    pub sent_at_millis: u64,
}

impl AgentMail {
    /// Constructs a plain prose mail message with no attachments and timestamp `0`.
    #[must_use]
    pub const fn new(sender: ActorPath, body: Str) -> Self {
        Self { sender, body, attachments: Vec::new(), sent_at_millis: 0 }
    }

    /// Attaches one typed [`MailAttachment`] to this message.
    #[must_use]
    pub fn with_attachment(mut self, attachment: MailAttachment) -> Self {
        self.attachments.push(attachment);
        self
    }

    /// Stamps `sent_at_millis` on this message.
    #[must_use]
    pub const fn at_millis(mut self, sent_at_millis: u64) -> Self {
        self.sent_at_millis = sent_at_millis;
        self
    }
}

/// Notification delivered to an agent actor when its own LLM cortex turn completes (Bloomery ADR-0005 §2.2).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.turn_done")]
pub struct TurnDone {
    /// Durable ACP session generation whose turn finished.
    pub session: AgentSessionId,
    /// Whether the cortex turn succeeded without error or cancellation.
    pub succeeded: bool,
    /// Concise summary of the completed turn or error diagnostic when `!succeeded`.
    pub summary: Str,
    /// Typed ADR-0063 data links produced during the turn.
    pub attachments: Vec<MailAttachment>,
}

/// Caller-chosen opaque correlation token returned when a scheduled [`AgentTimer`] fires (Bloomery ADR-0005 §2.2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.timer_token")]
pub struct TimerToken(pub u64);

impl TimerToken {
    /// Constructs a timer correlation token from `raw`.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Underlying numeric correlation token.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl Key for TimerToken {}

/// Delayed non-blocking self-wakeup delivered to an agent actor after `schedule_after` elapses (Bloomery ADR-0005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.timer")]
pub struct AgentTimer {
    /// Correlation token supplied to `agent::schedule_after`.
    pub token: TimerToken,
}

/// Host-to-agent lifecycle control command (Bloomery ADR-0005 §2.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.control")]
pub enum AgentControl {
    /// Pause autonomous reflexes and active LLM turns (cascades to children).
    Pause,
    /// Resume a paused agent.
    Resume,
    /// Cancel any active LLM turn without pausing reflexes.
    StopTurn,
    /// Archive this agent cleanly (cascades to subtree when persistent).
    Archive,
    /// Wake a resting or hibernated agent actor.
    Wake,
}

/// Whether an agent's bound ACP session currently holds an active `Mcp` [`ToolScope`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.session_scope")]
pub enum SessionScope {
    /// No active ACP session scope is bound for this agent.
    #[default]
    Inactive,
    /// Active unforgeable [`ToolScope`] minted for this agent's live ACP session.
    Active(ToolScope),
}

impl SessionScope {
    /// Returns `true` when this scope is active and matches `scope`.
    #[must_use]
    pub fn matches(self, scope: ToolScope) -> bool {
        matches!(self, Self::Active(active) if active == scope)
    }
}

/// Supervision-tree relationship for an agent's authoritative controller check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.supervision_scope")]
pub enum SupervisionScope {
    /// Root (depth `0`) agent with no supervising parent agent.
    #[default]
    Root,
    /// Child agent supervised by a direct parent whose live session scope is `parent_scope`.
    Child { parent_scope: SessionScope },
}

/// Authoritative host-assigned colony identity and unforgeable `aethereal-tools` scopes delivered to a live `#[agent]`
/// actor so its `#[tool]` handlers can enforce self, parent, and owner caller guards in Rust (Bloomery ADR-0005 §2.9).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.identity")]
pub struct AgentIdentity {
    /// Stable logical [`ActorPath`] of this agent inside the colony tree.
    pub path: ActorPath,
    /// Unforgeable [`ToolScope`] of this agent's own ACP session, when active.
    pub own_scope: SessionScope,
    /// Supervision relationship and direct parent's active ACP session scope, if any.
    pub supervision: SupervisionScope,
}

impl AgentIdentity {
    /// Returns `true` when `caller` is the host owner, this agent's own ACP session, or its direct supervising parent.
    #[must_use]
    pub fn is_authorized_controller(&self, caller: Caller) -> bool {
        match caller {
            Caller::Owner => true,
            Caller::Scoped { scope } => {
                self.own_scope.matches(scope)
                    || matches!(self.supervision, SupervisionScope::Child { parent_scope } if parent_scope.matches(scope))
            }
            Caller::Session { .. } => false,
        }
    }
}

/// Bootstrap prompt delivered to a newly spawned child agent after startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.initial_prompt")]
pub enum InitialPrompt {
    /// Child starts resting with no initial prompt.
    #[default]
    None,
    /// Child receives this bootstrap prompt once registered.
    Text(Str),
}

impl InitialPrompt {
    /// Prompt text slice when [`Self::Text`].
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Text(prompt) => Some(prompt.as_str()),
        }
    }

    /// Returns `true` when an initial prompt is configured.
    #[must_use]
    pub const fn is_present(&self) -> bool {
        matches!(self, Self::Text(_))
    }
}

/// Specification for spawning a child agent under the calling agent (Bloomery ADR-0005 §2.2, §2.5).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.spawn_spec")]
pub struct SpawnAgentSpec {
    /// Qualified Aethereal actor kind name of the `#[agent]` archetype to spawn.
    pub archetype: KindName,
    /// Human-readable display label for the spawned child agent.
    pub label: Str,
    /// Lifetime policy (`Ephemeral` by default for agent-spawned one-off workers).
    pub lifetime: AgentLifetime,
    /// Initial prompt delivered to the child once registered.
    pub initial_prompt: InitialPrompt,
}

impl SpawnAgentSpec {
    /// Constructs an ephemeral child spawn specification for `archetype` with `label`.
    #[must_use]
    pub const fn ephemeral(archetype: KindName, label: Str) -> Self {
        Self { archetype, label, lifetime: AgentLifetime::Ephemeral, initial_prompt: InitialPrompt::None }
    }

    /// Constructs a persistent child spawn specification for `archetype` with `label`.
    #[must_use]
    pub const fn persistent(archetype: KindName, label: Str) -> Self {
        Self { archetype, label, lifetime: AgentLifetime::Persistent, initial_prompt: InitialPrompt::None }
    }

    /// Sets the initial prompt delivered to the child after startup.
    #[must_use]
    pub fn with_prompt(mut self, prompt: Str) -> Self {
        self.initial_prompt = InitialPrompt::Text(prompt);
        self
    }
}

/// Prompt payload appended as `UserPrompted` to an agent's own ACP session (Bloomery ADR-0005 §2.2).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.prompt_request")]
pub struct PromptRequest {
    /// Prompt text delivered to the LLM cortex.
    pub text: Str,
    /// Optional typed ADR-0063 data links included with the prompt.
    pub attachments: Vec<MailAttachment>,
}

impl PromptRequest {
    /// Constructs a prompt request with plain `text` and no attachments.
    #[must_use]
    pub const fn new(text: Str) -> Self {
        Self { text, attachments: Vec::new() }
    }

    /// Attaches one typed [`MailAttachment`] to this prompt request.
    #[must_use]
    pub fn with_attachment(mut self, attachment: MailAttachment) -> Self {
        self.attachments.push(attachment);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentKeyed, Patch, PatchId, PatchPreviewWasm, PatchReviewCard, RelativePathError, colony_human_path,
        format_relative_path, parse_relative_path, strip_generation_segment,
    };
    use aethereal_bloomery_journal::{AgentId, Batch, HeadMoved, HeadRef, Seq};
    use aethereal_data::{Budget, KeyName, PathSegment, from_bytes, to_bytes};
    use std::vec;

    #[test]
    fn data_link_and_agent_mail_roundtrip_and_cite_journal_blobs() {
        // Catches broken Plain/Journaled encoding or dropped Patch citations inside AgentMail attachments.
        let mut batch = Batch::new();
        let diff_blob = batch.stage(&Blob(b"--- a/lib.rs\n+++ b/lib.rs\n".to_vec())).expect("stage diff");
        let patch = Patch {
            patch_id: PatchId::new(1),
            author: AgentId::new(4),
            source_branch: HeadRef::DeskAgent(AgentId::new(4)),
            target_branch: HeadRef::EngineMain,
            summary: Str::from_static("Fix frame pacing"),
            diff_blob,
            build_ids: vec![Seq::new(42)],
            review_card: PatchReviewCard::Absent,
            sabi_evidence: Vec::new(),
            preview_wasm: PatchPreviewWasm::Absent,
        };
        let patch_ref = batch.stage(&patch).expect("stage patch");
        let link = DataLink::for_patch(patch_ref, diff_blob, Str::from_static("Frame pacing patch"));
        assert_eq!(link.kind_key, Patch::KEY);
        assert_eq!(link.patch, DataLinkPatch::Patch(patch_ref));

        let sender = ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:4");
        let mail = AgentMail::new(sender, Str::from_static("Ready for review")).with_attachment(link).at_millis(12_345);
        let bytes = to_bytes(&mail).expect("encode mail");
        let decoded: AgentMail = from_bytes(&bytes, &mut Budget::new(4096)).expect("decode mail");
        assert_eq!(decoded, mail);

        let event = AgentEvent::for_kind::<HeadMoved>(Seq::new(7), diff_blob);
        assert!(event.is_kind::<HeadMoved>());
        let event_bytes = to_bytes(&event).expect("encode event");
        let decoded_event: AgentEvent = from_bytes(&event_bytes, &mut Budget::new(4096)).expect("decode event");
        assert_eq!(decoded_event, event);
    }

    #[test]
    fn colony_relative_path_formatting_and_parsing_roundtrips_cleanly() {
        // Catches lossy starter-namespace condensation, broken multi-hop relative parsing, or acceptance of malformed
        // colony-relative paths at prompt/tool ingress (Bloomery ADR-0005 §2.2).
        let supervisor = ActorPath::new("bloomery.agent_bridge");
        let nested =
            ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:1/bloomery.agents.build_medic:2");
        assert_eq!(colony_human_path(&nested), ActorPath::new("bloomery.agent_bridge/bloomery.agents.human"));

        let cases = [
            (ActorPath::new("bloomery.agent_bridge/bloomery.agents.human"), "human"),
            (ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:1"), "default_agent:1"),
            (nested, "default_agent:1/build_medic:2"),
            (
                ActorPath::new("bloomery.agent_bridge/my_game.watchdog:3/bloomery.agents.build_medic:1"),
                "my_game.watchdog:3/build_medic:1",
            ),
        ];

        for (canonical, expected_relative) in &cases {
            let formatted = format_relative_path(&supervisor, canonical);
            assert_eq!(formatted.as_str(), *expected_relative);
            let parsed = parse_relative_path(&supervisor, formatted.as_str()).expect("relative path parses");
            assert_eq!(&parsed, canonical);
            let parsed_full = parse_relative_path(&supervisor, canonical.as_str()).expect("full path parses");
            assert_eq!(&parsed_full, canonical);
        }

        let qualified =
            parse_relative_path(&supervisor, "bloomery.agents.default_agent:1/bloomery.agents.build_medic:2")
                .expect("qualified relative path parses");
        assert_eq!(
            qualified,
            ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:1/bloomery.agents.build_medic:2")
        );

        let external = ActorPath::new("other.root/my_game.actor:1");
        assert_eq!(format_relative_path(&supervisor, &external).as_str(), external.as_str());

        let concrete_human = PathSegment::instanced(KindName::new("bloomery.agents.human"), KeyName::new("0"));
        assert_eq!(
            strip_generation_segment(&concrete_human, AgentKeyed::Singleton),
            PathSegment::new(KindName::new("bloomery.agents.human"), &())
        );
        let concrete_default =
            PathSegment::instanced(KindName::new("bloomery.agents.default_agent"), KeyName::new("1.0"));
        assert_eq!(
            strip_generation_segment(&concrete_default, AgentKeyed::Instanced),
            PathSegment::instanced(KindName::new("bloomery.agents.default_agent"), KeyName::new("1"))
        );

        assert_eq!(parse_relative_path(&supervisor, ""), Err(RelativePathError::Empty));
        assert_eq!(parse_relative_path(&supervisor, "   "), Err(RelativePathError::Empty));
        assert_eq!(parse_relative_path(&supervisor, supervisor.as_str()), Err(RelativePathError::Empty));
        assert!(matches!(parse_relative_path(&supervisor, "a//b"), Err(RelativePathError::InvalidSegment { .. })));
        assert!(matches!(parse_relative_path(&supervisor, "UPPER:1"), Err(RelativePathError::InvalidSegment { .. })));
        assert!(matches!(
            parse_relative_path(&supervisor, "default_agent:"),
            Err(RelativePathError::InvalidSegment { .. })
        ));
    }
}
