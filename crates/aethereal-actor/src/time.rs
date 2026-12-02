//! The times a step carries: the host's clock and the wall clock, each as the host read it when it began the step
//! (ADR-0001, ADR-0011, ADR-0018).

use aethereal_data::Plain;
use core::ops::Add;
use core::time::Duration;

/// A moment on the host's clock: nanoseconds since a moment of the host's choosing, the clock its timers run on
/// (ADR-0018).
///
/// The engine reads no clock (ADR-0001). The host passes a step its time as it
/// begins it, and every turn of the step reads that one time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Plain)]
pub struct Time {
    nanos: u64,
}

impl Time {
    /// The host's first moment: the time before the host has passed one in.
    pub const ZERO: Self = Self { nanos: 0 };

    /// The moment `nanos` nanoseconds after the host's first.
    #[must_use]
    pub const fn from_nanos(nanos: u64) -> Self {
        Self { nanos }
    }

    /// How many nanoseconds after the host's first moment it is.
    #[must_use]
    pub const fn nanos(self) -> u64 {
        self.nanos
    }

    /// How long after `earlier` this moment is: none when `earlier` is not before it.
    #[must_use]
    pub const fn saturating_duration_since(self, earlier: Self) -> Duration {
        Duration::from_nanos(self.nanos.saturating_sub(earlier.nanos))
    }

    /// The moment `earlier` before this one, or the host's first moment when that is before it.
    #[must_use]
    pub fn saturating_sub(self, earlier: Duration) -> Self {
        Self { nanos: self.nanos.saturating_sub(span_nanos(earlier)) }
    }
}

/// The moment `later` after this one, or the last the host's clock can say when that is past it.
impl Add<Duration> for Time {
    type Output = Self;

    fn add(self, later: Duration) -> Self {
        Self { nanos: self.nanos.saturating_add(span_nanos(later)) }
    }
}

/// The nanoseconds of `span`, or the most a moment holds when it is longer.
fn span_nanos(span: Duration) -> u64 {
    u64::try_from(span.as_nanos()).unwrap_or(u64::MAX)
}

/// A moment on the wall clock: milliseconds since the Unix epoch, `1970-01-01T00:00:00Z` (ADR-0001).
///
/// The host reads the wall clock once as it begins a step, as it reads its own clock for [`Time`], and every turn of
/// the step reads that one time: `SystemTime` natively, `Date.now()` in a browser. Unlike [`Time`], it says what
/// moment of the calendar it is, and it may go back when the host's wall clock is set back, so it dates what an actor
/// records and never measures how long something took. A test hands the engine the wall time it reasons about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Plain)]
pub struct WallTime {
    millis: u64,
}

impl WallTime {
    /// The Unix epoch: the wall time before the host has passed one in.
    pub const ZERO: Self = Self { millis: 0 };

    /// The moment `millis` milliseconds after the Unix epoch.
    #[must_use]
    pub const fn from_millis(millis: u64) -> Self {
        Self { millis }
    }

    /// The moment `secs` seconds after the Unix epoch, or the last the wall clock can say when that is past it.
    #[must_use]
    pub const fn from_secs(secs: u64) -> Self {
        Self { millis: secs.saturating_mul(1000) }
    }

    /// How many milliseconds after the Unix epoch it is.
    #[must_use]
    pub const fn millis(self) -> u64 {
        self.millis
    }

    /// How many whole seconds after the Unix epoch it is.
    #[must_use]
    pub const fn secs(self) -> u64 {
        self.millis / 1000
    }
}
