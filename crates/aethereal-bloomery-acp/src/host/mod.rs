//! The peer driver as it runs, the default `host` feature's (ADR-0070): the root's handlers, which follow the journal
//! and let the stack's requests in; each session's worker, [`AcpSession`], which runs its agent over the ACP capability
//! and answers its tools' calls under the locks of their slots; and the loopback stack its tools are served on,
//! [`AcpStack`].

mod driver;
mod layer;
mod locks;
mod probe;
mod stack;
mod worker;

pub use stack::{AcpStack, defaults};
pub use worker::{AcpSession, WorkerConfig};
