//! The uniform provider contract (ADR-0069, §3): every LLM provider is a program taking an [`LlmTurnInput`](turn::LlmTurnInput) and making
//! an [`LlmTurnResult`](turn::LlmTurnResult), whatever vendor, endpoint, or mock it speaks to.
//!
//! [`content`] holds the transcript: messages of text, media, reasoning, tool calls, and their results.
//! [`settings`] holds what a turn asks for: tools, tool choice, reasoning, caching, sampling, and the endpoint.
//! [`usage`] holds what a turn reports: why it stopped and the tokens it spent, normalized across vendors. [`turn`]
//! holds the input and result themselves.

pub mod content;
pub mod settings;
pub mod turn;
pub mod usage;
