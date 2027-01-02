//! A prompt: a turn of a session, what it holds, and how it stopped (ADR-0070).

use aethereal_data::{Migrate, Plain, Str};

/// One block of a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.prompt_content")]
pub enum PromptContent {
    Text(Str),
    /// An image, its bytes in Base64, as JSON carries them; only an agent whose capabilities say `prompt_image` takes
    /// one.
    Image {
        data_base64: Str,
        mime_type: Str,
    },
}

/// What `session/prompt` asks: a turn of the session `session_id`, prompted with `content`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.prompt_params")]
pub struct PromptParams {
    pub session_id: Str,
    pub content: Vec<PromptContent>,
}

/// Why a turn stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.stop_reason")]
pub enum AcpStopReason {
    /// The agent finished it.
    EndTurn,
    /// The model wrote its most tokens.
    MaxTokens,
    /// The agent made its most requests of the model in one turn.
    MaxTurnRequests,
    /// The agent refused to go on.
    Refusal,
    /// The client cancelled it.
    Cancelled,
}

impl AcpStopReason {
    /// The reason ACP's `stopReason` names, when it names one.
    #[must_use]
    pub fn of_wire(name: &str) -> Option<Self> {
        let reason = match name {
            "end_turn" => Self::EndTurn,
            "max_tokens" => Self::MaxTokens,
            "max_turn_requests" => Self::MaxTurnRequests,
            "refusal" => Self::Refusal,
            "cancelled" => Self::Cancelled,
            _ => return None,
        };

        Some(reason)
    }
}

/// Token counts reported by an agent in `session/prompt`'s `usage` object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain, Migrate)]
#[kind(name = "aether.acp.usage")]
pub struct AcpUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_read_tokens: u64,
    pub cached_write_tokens: u64,
    pub thought_tokens: u64,
    pub total_tokens: u64,
}

/// What `session/prompt` answers once its turn has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.prompt_outcome")]
pub struct PromptOutcome {
    pub stop_reason: AcpStopReason,
    /// Token usage the agent reported for the turn, when present.
    pub usage: Option<AcpUsage>,
    /// Single-request context window occupancy from the final model call in the turn (`0` when the provider only
    /// reports per-turn cumulative `usage`).
    pub context_tokens: u64,
    /// Model context window limit reported by the provider (for example `1_000_000` for 1M-context Claude models, or
    /// `0` when unreported).
    pub context_limit_tokens: u64,
}

/// What `session/cancel` tells: stop the turn of the session `session_id`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.cancel_params")]
pub struct CancelParams {
    pub session_id: Str,
}
