//! Per-turn ACP telemetry recorded in the journal beside `TurnCompleted` (ADR-0070): setup latency, prompt duration,
//! time-to-first-event/thought/message, chunk counts and byte totals, observed ACP-level tool calls (including
//! agent-internal calls that never enter Bloomery's `Program` log), model/mode, and agent-reported token usage.

use crate::mail::ThoughtLevel;
use aethereal_acp::protocol::AcpUsage;
#[cfg(feature = "host")]
use aethereal_actor::Time;
use aethereal_bloomery_llm::SessionId;
use aethereal_data::{Migrate, Plain, Str};
#[cfg(feature = "host")]
use std::collections::BTreeMap;

/// Maximum number of ACP-level tool calls kept in [`AcpTurnTelemetry::observed_tools`].
pub const MOST_OBSERVED_TOOLS: usize = 128;

/// One tool call observed on the agent's ACP update stream during a turn, including non-Bloomery built-in or external
/// tools (such as MCP schema reads) that never run through Bloomery's `Program` driver.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.acp.observed_tool")]
pub struct ObservedToolCall {
    /// Programmatic tool name when reported, otherwise the tool's display title.
    pub tool: Str,
    /// Milliseconds from sending `session/prompt` until this tool call was first reported.
    pub started_offset_millis: u64,
    /// Milliseconds from first report until a terminal status (`completed`, `failed`, or `denied`), when observed.
    pub duration_millis: Option<u64>,
    /// Last status reported (`completed`, `failed`, `denied`, `in_progress`, `pending`, or empty).
    pub status: Str,
}

/// Timing, model, usage, and ACP-level tool breakdown for one completed ACP prompt turn (ADR-0070).
///
/// Appended atomically beside `TurnCompleted` (caused by the same `UserPrompted` entry) so journal analysis can
/// separate setup latency, TTFT, thinking vs. prose volume, non-Bloomery tool calls, and token usage without altering
/// `TurnCompleted`'s provider-parity schema.
/// Whether an explicit [`ThoughtLevel`] was configured for a turn or left at the provider's default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.acp.configured_thought_level")]
pub enum ConfiguredThoughtLevel {
    #[default]
    ProviderDefault,
    Explicit(ThoughtLevel),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.acp.turn_telemetry")]
pub struct AcpTurnTelemetry {
    /// The Bloomery session.
    pub session: SessionId,
    /// The agent profile name (for example `"agy"`).
    pub agent: Str,
    /// Model reported by the agent when opening or loading its session, when reported.
    pub model: Option<Str>,
    /// Mode reported by the agent when opening/loading its session or via `current_mode_update`, when reported.
    pub mode: Option<Str>,
    /// Explicit thought level configured on the session for this turn, or [`ConfiguredThoughtLevel::ProviderDefault`].
    pub thought_level: ConfiguredThoughtLevel,
    /// Milliseconds spent preparing the turn (manifests, bearer, MCP offer, agent launch/init/session, attachment
    /// reads) before `session/prompt` was sent.
    pub setup_millis: u64,
    /// Total milliseconds from sending `session/prompt` to receiving `session/prompt`'s response.
    pub prompt_millis: u64,
    /// Milliseconds from sending `session/prompt` to the first thought, message, or tool-call update, when any
    /// arrived.
    pub first_event_millis: Option<u64>,
    /// Milliseconds from sending `session/prompt` to the first `agent_thought_chunk`, when any arrived.
    pub first_thought_millis: Option<u64>,
    /// Milliseconds from sending `session/prompt` to the first `agent_message_chunk`, when any arrived.
    pub first_message_millis: Option<u64>,
    /// Total `agent_thought_chunk` updates received during the turn.
    pub thought_chunks: u32,
    /// Total UTF-8 bytes of `agent_thought_chunk` text received during the turn.
    pub thought_bytes: u64,
    /// Total `agent_message_chunk` updates received during the turn.
    pub message_chunks: u32,
    /// Total UTF-8 bytes of `agent_message_chunk` text received during the turn.
    pub message_bytes: u64,
    /// Total `session/request_permission` requests received during the turn.
    pub permission_requests: u32,
    /// How many of those permission requests were denied by policy.
    pub permission_denials: u32,
    /// Every tool call observed on the ACP update stream, in first-seen order (up to [`MOST_OBSERVED_TOOLS`]).
    pub observed_tools: Vec<ObservedToolCall>,
    /// Agent-reported token usage from `session/prompt`'s result, when reported.
    pub usage: Option<AcpUsage>,
    /// Single-request context window occupancy from the final model call in the turn (`0` when the provider only
    /// reports per-turn cumulative `usage`).
    #[migrate(default)]
    pub context_tokens: u64,
    /// Model context window limit reported by the provider (for example `1_000_000` for 1M-context Claude models, or
    /// `0` when unreported).
    #[migrate(default)]
    pub context_limit_tokens: u64,
}

impl AcpTurnTelemetry {
    /// Effective context window occupancy at the end of the turn.
    ///
    /// Prefers the final model call's single-request [`Self::context_tokens`] when recorded (avoiding cumulative
    /// multi-tool `cache_read_input_tokens` over-counting), falling back to per-turn [`Self::usage`] when absent.
    #[must_use]
    pub fn effective_context_tokens(&self) -> Option<u64> {
        if self.context_tokens > 0 {
            return Some(self.context_tokens);
        }
        let usage = self.usage?;
        let sum = usage
            .input_tokens
            .saturating_add(usage.cached_read_tokens)
            .saturating_add(usage.cached_write_tokens)
            .saturating_add(usage.output_tokens);
        Some(usage.total_tokens.max(sum))
    }
}

/// Execution target metadata stamped onto [`AcpTurnTelemetry`] when a turn completes.
#[cfg(feature = "host")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnTarget {
    pub agent: Str,
    pub model: Option<Str>,
    pub mode: Option<Str>,
    pub thought_level: ConfiguredThoughtLevel,
}

/// Live per-turn accumulator kept inside `AcpSession`'s `Turning::Running` state until `session/prompt` returns.
#[cfg(feature = "host")]
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.turn_trace")]
pub struct TurnTrace {
    sent_at: Time,
    setup_millis: u64,
    first_event_millis: Option<u64>,
    first_thought_millis: Option<u64>,
    first_message_millis: Option<u64>,
    thought_chunks: u32,
    thought_bytes: u64,
    message_chunks: u32,
    message_bytes: u64,
    permission_requests: u32,
    permission_denials: u32,
    observed_tools: Vec<ObservedToolCall>,
    tool_index: BTreeMap<Str, u32>,
}

#[cfg(feature = "host")]
impl TurnTrace {
    /// Begins tracing a prompt sent at `sent_at` after `setup_millis` of preparation.
    pub const fn start(sent_at: Time, setup_millis: u64) -> Self {
        Self {
            sent_at,
            setup_millis,
            first_event_millis: None,
            first_thought_millis: None,
            first_message_millis: None,
            thought_chunks: 0,
            thought_bytes: 0,
            message_chunks: 0,
            message_bytes: 0,
            permission_requests: 0,
            permission_denials: 0,
            observed_tools: Vec::new(),
            tool_index: BTreeMap::new(),
        }
    }

    /// Records one `agent_thought_chunk` received at `now`.
    pub fn record_thought(&mut self, now: Time, text: &Str) {
        let offset = elapsed_millis(now, self.sent_at);
        if self.first_event_millis.is_none() {
            self.first_event_millis = Some(offset);
        }
        if self.first_thought_millis.is_none() {
            self.first_thought_millis = Some(offset);
        }
        self.thought_chunks = self.thought_chunks.saturating_add(1);
        self.thought_bytes = self.thought_bytes.saturating_add(u64::try_from(text.len()).unwrap_or(u64::MAX));
    }

    /// Records one `agent_message_chunk` received at `now`.
    pub fn record_message(&mut self, now: Time, text: &Str) {
        let offset = elapsed_millis(now, self.sent_at);
        if self.first_event_millis.is_none() {
            self.first_event_millis = Some(offset);
        }
        if self.first_message_millis.is_none() {
            self.first_message_millis = Some(offset);
        }
        self.message_chunks = self.message_chunks.saturating_add(1);
        self.message_bytes = self.message_bytes.saturating_add(u64::try_from(text.len()).unwrap_or(u64::MAX));
    }

    /// Records a `tool_call` update received at `now`.
    pub fn record_tool_call(&mut self, now: Time, tool_call_id: &Str, tool: Str, status: Option<&Str>) {
        let offset = elapsed_millis(now, self.sent_at);
        if self.first_event_millis.is_none() {
            self.first_event_millis = Some(offset);
        }
        if let Some(&index) = self.tool_index.get(tool_call_id)
            && let Some(entry) = self.observed_tools.get_mut(usize::try_from(index).unwrap_or(usize::MAX))
        {
            if !tool.is_empty() {
                entry.tool = tool;
            }
            if let Some(status) = status {
                apply_status(entry, offset, status);
            }
            return;
        }
        if self.observed_tools.len() >= MOST_OBSERVED_TOOLS {
            return;
        }
        let Ok(index) = u32::try_from(self.observed_tools.len()) else {
            return;
        };
        let mut entry =
            ObservedToolCall { tool, started_offset_millis: offset, duration_millis: None, status: Str::empty() };
        if let Some(status) = status {
            apply_status(&mut entry, offset, status);
        }
        self.observed_tools.push(entry);
        self.tool_index.insert(tool_call_id.clone(), index);
    }

    /// Records a `tool_call_update` received at `now`.
    pub fn record_tool_update(&mut self, now: Time, tool_call_id: &Str, tool: Option<Str>, status: Option<&Str>) {
        let offset = elapsed_millis(now, self.sent_at);
        if let Some(&index) = self.tool_index.get(tool_call_id)
            && let Some(entry) = self.observed_tools.get_mut(usize::try_from(index).unwrap_or(usize::MAX))
        {
            if let Some(tool) = tool
                && !tool.is_empty()
            {
                entry.tool = tool;
            }
            if let Some(status) = status {
                apply_status(entry, offset, status);
            }
            return;
        }
        if let Some(tool) = tool {
            self.record_tool_call(now, tool_call_id, tool, status);
        }
    }

    /// Records a permission request (and denial, if refused) at `now`.
    pub fn record_permission(&mut self, now: Time, tool_call_id: Option<&Str>, denied: bool) {
        self.permission_requests = self.permission_requests.saturating_add(1);
        if !denied {
            return;
        }
        self.permission_denials = self.permission_denials.saturating_add(1);
        if let Some(id) = tool_call_id
            && let Some(&index) = self.tool_index.get(id)
            && let Some(entry) = self.observed_tools.get_mut(usize::try_from(index).unwrap_or(usize::MAX))
        {
            let offset = elapsed_millis(now, self.sent_at);
            entry.status = Str::from_static("denied");
            if entry.duration_millis.is_none() {
                entry.duration_millis = Some(offset.saturating_sub(entry.started_offset_millis));
            }
        }
    }

    /// Finalizes the turn telemetry at `now` when `session/prompt` settles.
    pub fn finish(
        self,
        session: SessionId,
        target: TurnTarget,
        now: Time,
        usage: Option<AcpUsage>,
        context_tokens: u64,
        context_limit_tokens: u64,
    ) -> AcpTurnTelemetry {
        AcpTurnTelemetry {
            session,
            agent: target.agent,
            model: target.model,
            mode: target.mode,
            thought_level: target.thought_level,
            setup_millis: self.setup_millis,
            prompt_millis: elapsed_millis(now, self.sent_at),
            first_event_millis: self.first_event_millis,
            first_thought_millis: self.first_thought_millis,
            first_message_millis: self.first_message_millis,
            thought_chunks: self.thought_chunks,
            thought_bytes: self.thought_bytes,
            message_chunks: self.message_chunks,
            message_bytes: self.message_bytes,
            permission_requests: self.permission_requests,
            permission_denials: self.permission_denials,
            observed_tools: self.observed_tools,
            usage,
            context_tokens,
            context_limit_tokens,
        }
    }
}

/// Milliseconds elapsed from `earlier` to `now`, saturating at `u64::MAX`.
#[cfg(feature = "host")]
pub fn elapsed_millis(now: Time, earlier: Time) -> u64 {
    u64::try_from(now.saturating_duration_since(earlier).as_millis()).unwrap_or(u64::MAX)
}

/// Updates an observed tool's status and records its duration once a terminal status arrives.
#[cfg(feature = "host")]
fn apply_status(entry: &mut ObservedToolCall, offset_millis: u64, status: &Str) {
    if entry.status.as_str() == "denied" {
        return;
    }
    entry.status = status.clone();
    let is_terminal = matches!(status.as_str(), "completed" | "failed");
    if is_terminal && entry.duration_millis.is_none() {
        entry.duration_millis = Some(offset_millis.saturating_sub(entry.started_offset_millis));
    }
}
