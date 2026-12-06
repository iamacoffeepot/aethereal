//! The secrets capability bootstrapped on the desktop: the native store, its vault on the machine's disk sealed by the key
//! its settings name, served into the services its runners hand every job (ADR-0029, ADR-0034, ADR-0067).

use crate::running::Desktop;
use aethereal_chassis_headless::SecretsBootSettings;
use aethereal_chassis_headless::bootstrap_secrets;
use aethereal_secrets::Secrets;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};

/// Secrets on the desktop, as on the headless host: one [`bootstrap_secrets`] stands them up on both.
impl Bootstrap<Desktop> for Secrets {
    const SECTION: &'static str = "secrets";
    type Settings = SecretsBootSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: SecretsBootSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desktop, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_secrets(&settings, cx)
    }
}
