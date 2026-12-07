//! The peer session driver on the native host (ADR-0070): the system's randomness, which each session's bearer of the
//! stack its tools are served on is drawn from, served to the host for its runners.

use crate::Headless;
use crate::link::SystemRandomness;
use aethereal_actor::{Randomness, Service};
use aethereal_mobius_acp::{AcpSessions, AcpSessionsSettings};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use std::sync::Arc;

/// The peer session driver on the native host, the system's randomness served for its bearers. It refuses to start
/// when the system's randomness does not open, as no session it drives could then be reached by its agent.
impl Bootstrap<Headless> for AcpSessions {
    const SECTION: &'static str = "mobius_acp";
    type Settings = AcpSessionsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: AcpSessionsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        let randomness = SystemRandomness::open().map_err(|why| Unbuilt::Failed(Box::new(why)))?;
        cx.serve(Service::<dyn Randomness>::of(Arc::new(randomness)));
        cx.begin(&(), settings)?;

        Ok(())
    }
}
