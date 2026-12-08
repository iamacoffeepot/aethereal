//! The journal bootstrapped on the desktop: its vault a directory on the machine's disk, served into the services its
//! runners hand every job (ADR-0029, ADR-0034, ADR-0063).

use crate::running::Desktop;
use aethereal_bloomery_journal::Journal;
use aethereal_bloomery_journal::JournalSettings;
use aethereal_chassis_headless::bootstrap_journal;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};

/// The journal on the desktop, as on the headless host: one [`bootstrap_journal`] stands it up on both.
impl Bootstrap<Desktop> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desktop, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_journal(&settings, cx)
    }
}
