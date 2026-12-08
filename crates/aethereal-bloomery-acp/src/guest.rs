//! The peer driver's root as a guest names it (ADR-0070, ADR-0001): its handler of the mail a UI sends it, so a guest's
//! actor subscribes to a session's stream with `turn.to(path::<AcpSessions>(()))` and lists it in
//! `#[actor(depends(AcpSessions))]` without the driver's runtime, its agents' processes, or its tools' stack. It never
//! runs in a guest: the host's own root answers what the guest asks. Its state is the root's own, in every build, so
//! its kind is the one the host spawned (ADR-0006).

use crate::stream::SubscribeStream;
use crate::{AcpSessions, AcpSessionsSettings};
use aethereal_actor::{Beginning, Fault, Turn, actor};

/// A session's worker, as the root's state names it without `host`: a reference to an actor is laid out alike
/// whatever its type, and a guest never runs the root, so none is ever made.
pub enum AcpSession {}

#[actor]
impl AcpSessions {
    fn begin(_: AcpSessionsSettings, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        unreachable!("AcpSessions runs only with the `host` feature")
    }

    #[tell]
    fn subscribe_stream(&mut self, _: SubscribeStream, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("AcpSessions runs only with the `host` feature")
    }
}
