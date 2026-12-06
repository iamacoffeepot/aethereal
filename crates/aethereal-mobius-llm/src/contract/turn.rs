//! One provider turn: its input and its result (ADR-0069, §3).

use super::content::Message;
use super::settings::{CachePolicy, ProviderEndpoint, SamplingConfig, ThinkingConfig, ToolChoice, ToolDeclaration};
use super::usage::{StopReason, TokenUsage};
use aethereal_data::{Json, Plain, Str};
use aethereal_mobius_effects::https::HttpsAuth;
use alloc::vec::Vec;

/// What a provider program runs on: one turn of a conversation, in full.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.turn_input")]
pub struct LlmTurnInput {
    /// The model, as the provider names it.
    pub model: Str,
    /// The system prompt.
    pub system: Str,
    /// The transcript so far.
    pub messages: Vec<Message>,
    /// The tools offered, in the order of their names, so the prompt's prefix stays the same from turn to turn.
    pub tools: Vec<ToolDeclaration>,
    /// Whether and which tools the model must call.
    pub tool_choice: ToolChoice,
    /// A JSON Schema constraining the model's final structured answer.
    pub output_schema: Option<Json>,
    /// The most tokens the model may write.
    pub max_tokens: u32,
    /// How the model reasons.
    pub thinking: ThinkingConfig,
    /// How long the provider is asked to keep the prompt's prefix cached.
    pub cache_policy: CachePolicy,
    /// Sampling parameters.
    pub sampling: SamplingConfig,
    /// An endpoint overriding the provider's own.
    pub endpoint: Option<ProviderEndpoint>,
    /// The secret the request is sent with, by its name in the host's store: never its bytes (ADR-0067).
    pub auth: Option<HttpsAuth>,
    /// Options of the provider's own, passed through as they are.
    pub provider_options: Option<Json>,
}

/// What a provider program makes: the turn's message, or why it has none.
///
/// Rate limits, overloads, and an overlong prompt are routine outcomes a session pauses on and resumes from, not a
/// program's fault; a fault is kept for a provider's bug, a malformed response, or a crash (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.turn_result")]
pub enum LlmTurnResult {
    /// The model answered.
    Completed {
        /// Its message.
        assistant_message: Message,
        /// Why it stopped.
        stop_reason: StopReason,
        /// The tokens the turn spent, when the provider reports them.
        usage: Option<TokenUsage>,
    },
    /// A passing refusal (a rate limit, an overload, a server error, a timeout): asking again later may succeed.
    RateLimited {
        /// How long the provider asked to be left, when it said.
        retry_after_millis: Option<u64>,
        /// What the provider said.
        detail: Str,
    },
    /// The prompt is longer than the model's context window: the session is compacted rather than ended.
    ContextLengthExceeded {
        /// What the provider said.
        detail: Str,
    },
    /// A lasting refusal: bad credentials, an unknown model, a policy's block.
    Rejected {
        /// The HTTP status the provider answered with.
        status_code: u16,
        /// What the provider said.
        detail: Str,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContentBlock, MediaRef, MediaType, Role};
    use aethereal_data::Str;
    use aethereal_mobius_journal::{Batch, Blob, Ref};
    use alloc::vec;

    /// A blob of `bytes`.
    fn blob(bytes: &[u8]) -> Ref<Blob> {
        let Ok(blob) = Batch::new().stage(&Blob(bytes.into())) else {
            panic!("a blob is staged");
        };
        blob
    }

    #[test]
    fn a_turn_cites_every_media_attachment_it_holds() {
        // Catches media held as bytes or a bare digest rather than a reference, so the journal never checks the blob a
        // transcript names is kept, and an attachment of a tool's result left uncited.
        let image = blob(b"png");
        let report = blob(b"pdf");
        let message = Message {
            role: Role::User,
            content: vec![
                ContentBlock::Text(Str::copy_str("look")),
                ContentBlock::Media(MediaRef { media_type: MediaType::ImagePng, data: image }),
                ContentBlock::ToolResult {
                    tool_use_id: Str::copy_str("call_1"),
                    content: Str::copy_str("ok"),
                    attachments: vec![MediaRef { media_type: MediaType::ApplicationPdf, data: report }],
                    is_error: false,
                },
            ],
        };
        let input = LlmTurnInput {
            model: Str::copy_str("model"),
            system: Str::empty(),
            messages: vec![message],
            tools: vec![],
            tool_choice: ToolChoice::Auto,
            output_schema: None,
            max_tokens: 1024,
            thinking: ThinkingConfig::Off,
            cache_policy: CachePolicy::ProviderDefault,
            sampling: SamplingConfig::default(),
            endpoint: None,
            auth: None,
            provider_options: None,
        };

        let mut batch = Batch::new();
        assert!(batch.stage(&input).is_ok());
        let citations = batch.artifacts().first().map(|artifact| artifact.citations().to_vec());
        assert_eq!(citations, Some(vec![image.erase(), report.erase()]));
    }
}
