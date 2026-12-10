//! The WASI root bootstrapped on any host that hands it an executor (ADR-0010, ADR-0029, ADR-0071).

use crate::{Wasi, WasiConfig, WasiExecutor, WasiHost, WasiSettings};
use aethereal_substrate::{Bootstrapping, Host, Unbuilt};
use std::sync::Arc;

/// Hands `executor` to the root as a [`WasiHost`] in its config and begins the root from `settings`: what a chassis's
/// bootstrap of [`Wasi`] does once it has made its executor, whichever runtime that executor runs modules on.
///
/// # Errors
///
/// [`Unbuilt::Failed`] when `settings` do not fit, and [`Unbuilt::Refused`] when the root was refused as it began.
pub fn begin_wasi<H: Host>(
    settings: &WasiSettings,
    executor: Arc<dyn WasiExecutor>,
    cx: &mut Bootstrapping<'_, H, Wasi>,
) -> Result<(), Unbuilt> {
    let bounds = settings.bounds().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
    let host = cx.hand(WasiHost::new(executor));
    cx.begin(&(), WasiConfig { bounds, host: Some(host) })?;

    Ok(())
}
