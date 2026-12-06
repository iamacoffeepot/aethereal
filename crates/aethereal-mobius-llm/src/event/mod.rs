//! The journal events of a session (ADR-0069, §6): the [`control`] events callers submit, and the [`progress`] events
//! the session's reactor records as it runs turns and tools.

pub mod control;
pub mod progress;
