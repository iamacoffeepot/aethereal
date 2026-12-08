//! What a turn asks of its provider beyond the transcript: tools, tool choice, reasoning, caching, sampling, and the
//! endpoint (ADR-0069, §3).

use crate::ToolName;
use aethereal_data::{Json, Plain, Str};
use alloc::vec::Vec;

/// A tool as the model is told of it: its name, what it does, and the JSON Schema of its arguments.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_declaration")]
pub struct ToolDeclaration {
    /// The name the model calls it by.
    pub name: ToolName,
    /// What it does.
    pub description: Str,
    /// The JSON Schema of its arguments, an object.
    pub input_schema: Json,
}

/// Whether and which tools the model must call on a turn.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_choice")]
pub enum ToolChoice {
    /// The model decides whether to call tools or answer.
    Auto,
    /// The model calls at least one declared tool.
    Any,
    /// The model calls no tool, as on a final summary turn.
    None,
    /// The model calls the named tool.
    Required(ToolName),
}

/// A provider-neutral, ordered scale of reasoning effort.
///
/// A provider maps a tier it does not distinguish to its nearest native level. Appending a tier later makes a new kind
/// id without making kept records unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.llm.reasoning_effort")]
pub enum ReasoningEffort {
    /// The least.
    Minimal,
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// The most the provider offers.
    Max,
}

/// How the model reasons before it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.thinking_config")]
pub enum ThinkingConfig {
    /// No reasoning asked for.
    Off,
    /// Adaptive reasoning at an effort.
    Effort(ReasoningEffort),
    /// Reasoning within a budget of tokens.
    Budget {
        /// The most tokens to reason with.
        budget_tokens: u32,
    },
}

/// How long a provider is asked to keep a prompt's prefix cached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.cache_policy")]
pub enum CachePolicy {
    /// No explicit prompt caching.
    Off,
    /// The provider's default prefix cache.
    ProviderDefault,
    /// Retention of at least `ttl_seconds`; each provider maps it to its nearest tier.
    Retain {
        /// The least seconds to keep the prefix.
        ttl_seconds: u32,
    },
}

/// Sampling parameters, scaled to thousandths as integers (`700` is `0.7`), so equality and content digests never meet
/// a float's `NaN` or `-0.0`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.sampling_config")]
pub struct SamplingConfig {
    /// The temperature, in thousandths: the provider's default when none.
    pub temperature_millis: Option<u32>,
    /// The nucleus sampling mass, in thousandths: the provider's default when none.
    pub top_p_millis: Option<u32>,
    /// Text at which the model stops.
    pub stop_sequences: Vec<Str>,
}

/// A TLS endpoint overriding the provider's own, as `HttpsRequest` addresses one, so one compiled provider reaches a
/// loopback test server, a proxy, or a compatible self-hosted server.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.provider_endpoint")]
pub struct ProviderEndpoint {
    /// The server's host name.
    pub host: Str,
    /// Its port.
    pub port: u16,
    /// The request path, when not the provider's own.
    pub path: Option<Str>,
}
