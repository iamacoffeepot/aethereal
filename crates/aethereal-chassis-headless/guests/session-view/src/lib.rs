//! The session's view, `SessionView`, as a deployment builds it: one module, its section and exports written by
//! `views!` (ADR-0065, ADR-0069).

#![no_std]

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::views!(aethereal_bloomery_llm::SessionView);
