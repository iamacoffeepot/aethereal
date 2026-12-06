//! The jobs only this crate makes: each the launcher's work, run on `Io` as it waits on the host (ADR-0018, ADR-0040).
//! The root alone launches and abandons a program; its process alone waits on it and signals it; its pipe alone waits
//! on its ends.

mod abandon;
mod launch;
mod raise;
mod ready;
mod wait;

pub use abandon::{Abandon, Abandoned, Abandoning};
pub use launch::{Launch, Launched, Launching};
pub use raise::{Raise, Raised, Raising};
pub use ready::{Ready, Wait as ReadyWait};
pub use wait::{Wait, Waited, Waiting};
