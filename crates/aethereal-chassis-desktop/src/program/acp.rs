//! The peer session driver on the desktop host (ADR-0070): ensures its working directory exists and serves the system's
//! randomness for its bearers.

use crate::running::Desktop;
use aethereal_bloomery_acp::{AcpSessions, AcpSessionsSettings};
use aethereal_chassis_headless::bootstrap_acp_sessions;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};

/// The peer session driver on the desktop host, as on the headless host: one [`bootstrap_acp_sessions`] stands it up
/// on both.
impl Bootstrap<Desktop> for AcpSessions {
    const SECTION: &'static str = "bloomery_acp";
    type Settings = AcpSessionsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: AcpSessionsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desktop, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_acp_sessions(settings, cx)
    }
}
