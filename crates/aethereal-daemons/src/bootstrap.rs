//! Bootstrapping [`Daemons`] on any host (ADR-0029, ADR-0075).

use crate::supervisor::controller::Controller;
use crate::{Daemons, DaemonsControl, DaemonsSettings};
use aethereal_actor::{ProtocolRef, path};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

/// Begins [`Daemons`] as a singleton kernel root and provides the capability-gated [`ProtocolRef<DaemonsControl>`]
/// pointing to its private child controller.
impl<H: Host> Bootstrap<H> for Daemons {
    const SECTION: &'static str = "daemons";
    type Settings = DaemonsSettings;
    type Needs = ();
    type Provides = (ProtocolRef<DaemonsControl>,);

    async fn bootstrap(
        settings: Self::Settings,
        (): Self::Needs,
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<Self::Provides, Unbuilt> {
        cx.begin(&(), settings)?;
        let Some(controller) = cx.found(&path::<Controller>(())) else {
            return Err(Unbuilt::Refused(aethereal_actor::Refused::NotMade));
        };

        Ok((controller.protocol::<DaemonsControl>(),))
    }
}
