//! The hub's stack (ADR-0035), the actor that owns its one port: on the loopback, for the owner. It is its own section,
//! which suggests no flags.

mod local;

pub use local::{LocalStack, defaults as local};
