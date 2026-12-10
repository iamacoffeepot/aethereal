//! The WASI root bootstrapped on the desktop: its modules run with wasmtime on its workers' blocking turns, on the
//! runners' crew, whose stacks it asks to be deep enough for the WebAssembly stack its settings allow (ADR-0029,
//! ADR-0071, ADR-0072).

use crate::running::Desktop;
use aethereal_chassis_headless::bootstrap_wasi;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use aethereal_wasi::{Wasi, WasiSettings};

/// The WASI root on the desktop, as on the headless host: one [`bootstrap_wasi`] stands it up on both.
impl Bootstrap<Desktop> for Wasi {
    const SECTION: &'static str = "wasi";
    type Settings = WasiSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: WasiSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desktop, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_wasi(&settings, cx)
    }
}
