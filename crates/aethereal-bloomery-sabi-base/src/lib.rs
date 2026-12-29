//! The seed of Bloomery's prebuilt libraries (ADR-0071).
//!
//! It holds no code. `cargo xtask pack-sabi-base` packs what its manifest reaches, so a crate that a guest may name is
//! added there, and not to a guest that has no use for it.

#![no_std]
#![forbid(unsafe_code)]
