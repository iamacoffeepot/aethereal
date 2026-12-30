//! The baker as a root of a native or a browser's program.

use super::{Baker, BakerConfig};
use aethereal_actor::ActorRef;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

/// Begins the baker with what its settings say, and hands the roots after it the reference they ask it through. A
/// browser's program lists it with [`Pace::EachTick`](super::Pace::EachTick).
impl<H: Host> Bootstrap<H> for Baker {
    const SECTION: &'static str = "ichor_mesh";
    type Settings = BakerConfig;
    type Needs = ();
    type Provides = (ActorRef<Self>,);

    async fn bootstrap(
        config: BakerConfig,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(ActorRef<Self>,), Unbuilt> {
        let baker = cx.begin(&(), config)?;

        Ok((baker,))
    }
}
