//! The WASI root bootstrapped on any host that serves its jobs an executor (ADR-0029, ADR-0034, ADR-0071).

use crate::{Wasi, WasiExecutor, WasiSettings};
use aethereal_actor::Service;
use aethereal_substrate::{Bootstrapping, Serves, Unbuilt};
use std::sync::Arc;

/// Serves `executor` to the root's jobs and begins the root from `settings`: what a chassis's bootstrap of [`Wasi`]
/// does once it has made its executor, whichever runtime that executor runs modules on.
///
/// # Errors
///
/// [`Unbuilt::Failed`] when `settings` do not fit, and [`Unbuilt::Refused`] when the root was refused as it began.
pub fn begin_wasi<H>(
    settings: &WasiSettings,
    executor: Arc<dyn WasiExecutor>,
    cx: &mut Bootstrapping<'_, H, Wasi>,
) -> Result<(), Unbuilt>
where
    H: Serves<Service<dyn WasiExecutor>>,
{
    let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
    cx.serve(Service::<dyn WasiExecutor>::of(executor));
    cx.begin(&(), config)?;

    Ok(())
}
