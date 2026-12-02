//! The native clocks, handed to the engine: the monotonic one and the wall clock (ADR-0001).

use aethereal_actor::WallTime;
use aethereal_substrate::Clock;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime};

/// The moment every native clock of the process counts from: when the first was made.
static FIRST: OnceLock<Instant> = OnceLock::new();

/// The native monotonic clock, counted from when the process's first was made, so every one of them reads the same
/// time: the clock a step's time is read from and the one the jobs it runs wait on agree (ADR-0018).
#[derive(Debug, Clone, Copy)]
pub struct Monotonic {
    start: Instant,
}

impl Monotonic {
    /// The clock, which reads zero when the process's first is made.
    #[must_use]
    pub fn new() -> Self {
        #[allow(clippy::disallowed_methods)] // The native host owns the real clock (ADR-0001).
        let start = *FIRST.get_or_init(Instant::now);

        Self { start }
    }
}

impl Default for Monotonic {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for Monotonic {
    fn nanos(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

/// Where the native host reads each step's wall time from, once as it begins the step (ADR-0001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WallClock {
    /// The system's wall clock, `SystemTime`: a wall clock set before the Unix epoch reads as the epoch.
    #[default]
    System,
    /// One wall time, the same for every step: a test's, which states the wall time it reasons about.
    Fixed(WallTime),
}

impl WallClock {
    /// The wall clock as it reads now.
    #[must_use]
    pub fn read(self) -> WallTime {
        match self {
            Self::System => system_wall_time(),
            Self::Fixed(wall_time) => wall_time,
        }
    }
}

/// The system's wall clock as it reads now, in whole milliseconds since the Unix epoch.
fn system_wall_time() -> WallTime {
    #[allow(clippy::disallowed_methods, reason = "the native host owns the real wall clock (ADR-0001)")]
    let now = SystemTime::now();

    wall_time_of(now)
}

/// The wall time `moment`, a time on the system's wall clock, says, in whole milliseconds since the Unix epoch: the
/// epoch itself for a moment before it.
pub fn wall_time_of(moment: SystemTime) -> WallTime {
    let since_epoch = moment.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();

    WallTime::from_millis(u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX))
}
