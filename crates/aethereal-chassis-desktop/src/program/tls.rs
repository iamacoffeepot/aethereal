//! The TLS capability bootstrapped on the desktop: rustls, trusting the platform's roots and any the settings add,
//! served into the services its runners hand every job (ADR-0029, ADR-0034, ADR-0066).

use crate::running::Desktop;
use aethereal_chassis_headless::TlsBootSettings;
use aethereal_chassis_headless::bootstrap_tls;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use aethereal_tls::Tls;

/// TLS on the desktop, as on the headless host: one [`bootstrap_tls`] stands it up on both.
impl Bootstrap<Desktop> for Tls {
    const SECTION: &'static str = "tls";
    type Settings = TlsBootSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: TlsBootSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desktop, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_tls(&settings, cx)
    }
}
