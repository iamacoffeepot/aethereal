//! Per-`(provider, model)` context compaction and idle prompt-cache TTL policy, plus the autonomous agent-to-agent
//! turn circuit breaker (Bloomery ADR-0005 §2.5, §2.7).

use super::roster::ModelSelection;
pub use aethereal_bloomery_agent::{CompactionPolicy, DEFAULT_COMPACT_AFTER_TOKENS, DEFAULT_IDLE_HIBERNATE_SECONDS};
use aethereal_bloomery_agent::{InboxEntry, InboxEntryId, InboxEntryKind};
use aethereal_bloomery_journal::AgentId;
use aethereal_bloomery_llm::{AgentProfileName, ModelId};
use aethereal_data::{ActorPath, Key, Plain, text};
use std::collections::{BTreeMap, BTreeSet};

/// Default maximum consecutive autonomous agent-to-agent hops allowed without human input (Bloomery ADR-0005 §2.7).
pub const DEFAULT_MAX_AUTONOMOUS_HOPS: u32 = 16;

/// Default context token threshold before an `agy` session triggers transcript compaction.
pub const AGY_COMPACT_AFTER_TOKENS: u64 = DEFAULT_COMPACT_AFTER_TOKENS;

/// Default idle prompt-cache TTL hibernation window in seconds for `agy` sessions.
pub const AGY_IDLE_HIBERNATE_SECONDS: u64 = DEFAULT_IDLE_HIBERNATE_SECONDS;

/// Default context token threshold before a `claude` session triggers transcript compaction (75% of 200k context).
pub const CLAUDE_COMPACT_AFTER_TOKENS: u64 = 150_000;

/// Default idle prompt-cache TTL hibernation window in seconds for `claude` sessions (5-minute prompt-cache TTL).
pub const CLAUDE_IDLE_HIBERNATE_SECONDS: u64 = DEFAULT_IDLE_HIBERNATE_SECONDS;

/// Typed `(provider, model)` key for per-model compaction and idle prompt-cache TTL overrides (ADR-0005 §2.5).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.compaction_key")]
pub struct CompactionKey {
    /// Locked LLM provider profile name.
    pub provider: AgentProfileName,
    /// Specific model identifier within `provider`.
    pub model: ModelId,
}

impl Key for CompactionKey {}

impl CompactionKey {
    /// Constructs a typed `(provider, model)` compaction policy key.
    #[must_use]
    pub const fn new(provider: AgentProfileName, model: ModelId) -> Self {
        Self { provider, model }
    }
}

/// Hierarchical compaction & idle TTL configuration table: exact `(provider, model)` override -> provider default ->
/// global fallback (Bloomery ADR-0005 §2.5).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.compaction_table")]
pub struct CompactionTable {
    /// Fallback policy when neither provider nor `(provider, model)` has an explicit override.
    pub default_policy: CompactionPolicy,
    /// Per-provider default policies respecting each provider's prompt-cache TTL.
    pub provider_defaults: BTreeMap<AgentProfileName, CompactionPolicy>,
    /// Per-`(provider, model)` explicit overrides taking precedence over provider and global defaults.
    pub overrides: BTreeMap<CompactionKey, CompactionPolicy>,
}

impl Default for CompactionTable {
    fn default() -> Self {
        let mut table = Self::with_default(CompactionPolicy::default());
        if let Ok(agy) = AgentProfileName::parse(crate::runtime::DEFAULT_ACP_PROFILE) {
            table.set_provider_default(
                agy,
                CompactionPolicy {
                    compact_after_tokens: AGY_COMPACT_AFTER_TOKENS,
                    idle_hibernate_seconds: AGY_IDLE_HIBERNATE_SECONDS,
                    compact_before_hibernate: false,
                },
            );
        }
        if let Ok(claude) = AgentProfileName::parse(crate::runtime::CLAUDE_ACP_PROFILE) {
            table.set_provider_default(
                claude,
                CompactionPolicy {
                    compact_after_tokens: CLAUDE_COMPACT_AFTER_TOKENS,
                    idle_hibernate_seconds: CLAUDE_IDLE_HIBERNATE_SECONDS,
                    compact_before_hibernate: false,
                },
            );
        }

        table
    }
}

impl CompactionTable {
    /// Creates a compaction table with `default_policy` and empty override maps.
    #[must_use]
    pub const fn with_default(default_policy: CompactionPolicy) -> Self {
        Self { default_policy, provider_defaults: BTreeMap::new(), overrides: BTreeMap::new() }
    }

    /// Sets the default compaction policy for `provider`.
    pub fn set_provider_default(&mut self, provider: AgentProfileName, policy: CompactionPolicy) {
        self.provider_defaults.insert(provider, policy);
    }

    /// Sets an exact `(provider, model)` compaction policy override.
    pub fn set_override(&mut self, provider: AgentProfileName, model: ModelId, policy: CompactionPolicy) {
        self.overrides.insert(CompactionKey::new(provider, model), policy);
    }

    /// Resolves the effective [`CompactionPolicy`] for `(provider, model)`.
    #[must_use]
    pub fn policy_for(&self, provider: &AgentProfileName, model: &ModelSelection) -> CompactionPolicy {
        if let ModelSelection::Explicit(model) = model {
            let key = CompactionKey::new(provider.clone(), model.clone());
            if let Some(policy) = self.overrides.get(&key) {
                return *policy;
            }
        }
        if let Some(policy) = self.provider_defaults.get(provider) {
            return *policy;
        }

        self.default_policy
    }

    /// Convenience check returning whether `context_tokens` triggers compaction for `(provider, model)`.
    #[must_use]
    pub fn should_compact(&self, provider: &AgentProfileName, model: &ModelSelection, context_tokens: u64) -> bool {
        self.policy_for(provider, model).should_compact(context_tokens)
    }
}

/// Outcome of recording one autonomous agent-to-agent hop in [`CircuitBreaker`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.circuit_breaker_decision")]
pub enum CircuitBreakerDecision {
    /// Autonomous hop is within budget and may proceed.
    Allow { hops: u32, remaining: u32 },
    /// Cap reached: participating agents must be paused and `Human` notified via `HumanInbox`.
    Tripped { hops: u32, max_hops: u32, participants: Vec<AgentId> },
}

/// Safety guardrail bounding consecutive autonomous agent-to-agent turns without human input (Bloomery ADR-0005 §2.7).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.circuit_breaker")]
pub struct CircuitBreaker {
    max_autonomous_hops: u32,
    consecutive_hops: u32,
    participants: BTreeSet<AgentId>,
    tripped: bool,
}

impl Default for CircuitBreaker {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_AUTONOMOUS_HOPS)
    }
}

impl CircuitBreaker {
    /// Creates a circuit breaker allowing up to `max_autonomous_hops` consecutive autonomous hops (`0` disables cap).
    #[must_use]
    pub const fn new(max_autonomous_hops: u32) -> Self {
        Self { max_autonomous_hops, consecutive_hops: 0, participants: BTreeSet::new(), tripped: false }
    }

    /// Configured cap on consecutive autonomous agent-to-agent hops.
    #[must_use]
    pub const fn max_autonomous_hops(&self) -> u32 {
        self.max_autonomous_hops
    }

    /// Updates the cap on consecutive autonomous hops.
    pub fn set_max_autonomous_hops(&mut self, max_autonomous_hops: u32) {
        self.max_autonomous_hops = max_autonomous_hops;
    }

    /// Current consecutive autonomous hop count since the last human input.
    #[must_use]
    pub const fn consecutive_hops(&self) -> u32 {
        self.consecutive_hops
    }

    /// Whether the circuit breaker is currently tripped.
    #[must_use]
    pub const fn is_tripped(&self) -> bool {
        self.tripped
    }

    /// Agents involved in the current autonomous turn streak.
    #[must_use]
    pub fn participants(&self) -> Vec<AgentId> {
        self.participants.iter().copied().collect()
    }

    /// Resets the hop counter, participating set, and tripped state when human input arrives.
    pub fn record_human_input(&mut self) {
        self.consecutive_hops = 0;
        self.participants.clear();
        self.tripped = false;
    }

    /// Records one autonomous agent-to-agent hop from `sender` to `target`.
    pub fn record_autonomous_hop(&mut self, sender: AgentId, target: AgentId) -> CircuitBreakerDecision {
        self.participants.insert(sender);
        self.participants.insert(target);
        self.consecutive_hops = self.consecutive_hops.saturating_add(1);

        if self.max_autonomous_hops == 0 {
            return CircuitBreakerDecision::Allow { hops: self.consecutive_hops, remaining: u32::MAX };
        }

        if self.consecutive_hops >= self.max_autonomous_hops {
            self.tripped = true;
            return CircuitBreakerDecision::Tripped {
                hops: self.consecutive_hops,
                max_hops: self.max_autonomous_hops,
                participants: self.participants(),
            };
        }

        let remaining = self.max_autonomous_hops.saturating_sub(self.consecutive_hops);
        CircuitBreakerDecision::Allow { hops: self.consecutive_hops, remaining }
    }

    /// Builds a typed [`InboxEntryKind::CircuitBreaker`] alert for `HumanInbox` when the cap trips.
    #[must_use]
    pub fn build_inbox_entry(
        entry_id: InboxEntryId,
        trigger_sender: ActorPath,
        hops: u32,
        max_hops: u32,
        paused_agents: &[AgentId],
        created_at_millis: u64,
    ) -> InboxEntry {
        let paused_count = paused_agents.len();
        let title = text!("Autonomous turn limit reached ({hops}/{max_hops})");
        let body = text!(
            "Paused {paused_count} participating agent(s) after {hops} consecutive autonomous hops without human input."
        );

        InboxEntry {
            id: entry_id,
            kind: InboxEntryKind::CircuitBreaker,
            sender: trigger_sender,
            title,
            body,
            attachments: Vec::new(),
            created_at_millis,
            read: false,
            resolved: false,
        }
    }
}
