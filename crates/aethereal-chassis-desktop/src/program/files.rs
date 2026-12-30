//! The file capability bootstrapped on the desktop: the native host's directories, mounted beside it (ADR-0029,
//! ADR-0032).

use crate::running::Desktop;
use aethereal_chassis_headless::{FileRoots, bootstrap_files};
use aethereal_files::Files;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};

/// The file capability on the desktop, as on the headless host: one [`bootstrap_files`] stands it up on both.
impl Bootstrap<Desktop> for Files {
    const SECTION: &'static str = "files";
    type Settings = FileRoots;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(roots: FileRoots, (): (), cx: &mut Bootstrapping<'_, Desktop, Self>) -> Result<(), Unbuilt> {
        bootstrap_files(&roots, cx)
    }
}
