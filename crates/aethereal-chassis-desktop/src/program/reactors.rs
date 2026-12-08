//! The reactors bootstrapped on the desktop: views and reactions run with wasmtime on the runners' jobs, their snapshots
//! kept in a directory on the machine's disk when the settings name one (ADR-0029, ADR-0034, ADR-0065).

use crate::running::Desktop;
use aethereal_bloomery_reactor::ReactorSettings;
use aethereal_bloomery_reactor::Reactors;
use aethereal_chassis_headless::bootstrap_reactors;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};

/// The reactors on the desktop, as on the headless host: one [`bootstrap_reactors`] stands them up on both.
impl Bootstrap<Desktop> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desktop, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_reactors(&settings, cx)
    }
}
