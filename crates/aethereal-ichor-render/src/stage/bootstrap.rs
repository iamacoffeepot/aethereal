//! The stage as a root of a native or a browser's program.

use super::{BakerSource, Opens, Stage, StageConfig, StageSettings, StageTarget};
use crate::{Look, StorybookMood};
use aethereal_actor::ActorRef;
use aethereal_ichor_mesh::Baker;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::InitialWindows;

/// Begins the stage where its settings say, the first window opened if they say nothing, on cream paper, before a figure
/// at the origin. What it is told after changes both. Its forms are baked by the program's root `Baker`, listed before
/// it, and the roots after it are handed the reference they reach it through.
impl<H: Host> Bootstrap<H> for Stage {
    const SECTION: &'static str = "ichor_render";
    type Settings = StageSettings;
    type Needs = (InitialWindows, ActorRef<Baker>);
    type Provides = (ActorRef<Self>,);

    async fn bootstrap(
        settings: StageSettings,
        (windows, baker): (InitialWindows, ActorRef<Baker>),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(ActorRef<Self>,), Unbuilt> {
        let target = match settings.opens {
            Opens::FirstWindow => StageTarget::Window(windows.first().id()),
            Opens::Offscreen { size, format } => StageTarget::Texture { size, format },
        };
        let config = StageConfig {
            target,
            mood: StorybookMood::default(),
            look: Look::default(),
            baker: BakerSource::At(baker.protocol()),
        };
        let stage = cx.begin(&(), config)?;

        Ok((stage,))
    }
}
