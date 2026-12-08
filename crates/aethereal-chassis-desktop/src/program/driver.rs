//! The driver bootstrapped on the desktop: programs' modules run with wasmtime on the runners' jobs, whose stacks, and
//! the workers', grow to what the driver's settings ask (ADR-0029, ADR-0034, ADR-0064).

use crate::running::Desktop;
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_program::DriverSettings;
use aethereal_chassis_headless::bootstrap_driver;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};

/// The driver on the desktop, as on the headless host: one [`bootstrap_driver`] stands it up on both.
impl Bootstrap<Desktop> for Driver {
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desktop, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_driver(&settings, cx)
    }
}
