//! The host side of the pacer capability (ADR-0045): settings bootstrap, [`Clockwork`], and pairing a [`PacerConfig`]
//! with a host's engine source and controller.

mod bootstrap;
mod clockwork;
#[cfg(test)]
mod tests;

pub use bootstrap::PaceSettings;
pub use clockwork::Clockwork;

use crate::pacer::{Pace, Paced, PacerConfig, Pacing};
use aethereal_actor::{Controller, Given, Requests, Source};
use aethereal_substrate::Feed;
use core::time::Duration;

impl PacerConfig {
    /// The pacer's config, its source the one the engine made, `(source, feed)`, as
    /// [`Setup::source`](aethereal_substrate::Setup::source) answers, and its controller `(control, requests)`, as
    /// [`Setup::controller`](aethereal_substrate::Setup::controller) answers, its clock moving as `pace` says as the
    /// program starts and no held delta past `limit`; and the clockwork its host keeps of it.
    #[must_use]
    pub fn paired(
        (source, feed): (Given<Source<Paced>>, Feed<Paced>),
        (control, requests): (Given<Controller<Pacing>>, Requests<Pacing>),
        pace: Pace,
        limit: Duration,
    ) -> (Self, Clockwork) {
        let limit_nanos = u64::try_from(limit.as_nanos()).unwrap_or(u64::MAX);

        (Self { source, control, pace, limit_nanos }, Clockwork::listed(requests, feed))
    }
}
