//! Concrete providers (ADR-0069, §9): sampled programs that answer a turn, an [`LlmTurnInput`](crate::LlmTurnInput)
//! made an [`LlmTurnResult`](crate::LlmTurnResult), through a vendor's HTTPS API over the outbound HTTPS effect, the
//! secret the request is sent with named and never held (ADR-0067).
//!
//! [`anthropic`] speaks the Anthropic Messages API.

pub mod anthropic;
