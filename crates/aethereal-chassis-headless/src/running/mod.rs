//! A program run through its lifecycle: started, cycled on a timer, and stopped (ADR-0020).

#[cfg(test)]
mod tests;
mod timer;

use crate::Headless;
use aethereal_actor::Time;
use aethereal_substrate::{Clock, Halted, Lifecycle, Unbooted};
use core::time::Duration;
use std::process::ExitCode;
use std::sync::Arc;
use std::task::{Wake, Waker};
use std::thread::{self, Thread};
pub use timer::Timer;

/// The status a process exits with when its program stopped because a root failed: `EX_SOFTWARE` of `sysexits.h`, an
/// internal software error. It is apart from a boot that failed, which a native host reports as an error, and its
/// process exits with `ExitCode::FAILURE` or a panic's status.
const FAILED: u8 = 70;

/// How a program run to its end ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// `Stop` finished, the program stopping as this says: every turn it set off ran, and every subscriber answered
    /// it, let it go, or ended.
    Stopped(Halted),
    /// `Stop` had not finished in the time the host gave it once the program began to stop, as this says: a
    /// subscriber still held it, or its chain still ran.
    OutOfTime(Halted),
    /// The program did not boot: an actor quit, or a turn failed, before `Start`, as this says. Neither `Start` nor
    /// `Stop` was sent (ADR-0020).
    Unbooted(Unbooted),
}

impl Exit {
    /// The status the process exits with (ADR-0029): success for a program asked to stop, 70 (`EX_SOFTWARE`) for one a
    /// root's failure stopped, whether or not `Stop` finished in time, and `ExitCode::FAILURE` for one that did not
    /// boot. A service manager restarts a program that exits failing.
    #[must_use]
    pub fn status(&self) -> ExitCode {
        match self {
            Self::Stopped(Halted::Quit) | Self::OutOfTime(Halted::Quit) => ExitCode::SUCCESS,
            Self::Stopped(Halted::Failed(..)) | Self::OutOfTime(Halted::Failed(..)) => ExitCode::from(FAILED),
            Self::Unbooted(_) => ExitCode::FAILURE,
        }
    }
}

/// How long the host rests between steps with nothing to run.
#[derive(Clone, Copy)]
enum Rest {
    /// Until this time on the host's clock, in nanoseconds, or until it is woken, whichever comes first.
    Until(u64),
    /// Until it is woken: nothing is due.
    Woken,
}

/// What the engine wakes the host by: the thread that runs it, unparked (ADR-0010, ADR-0018).
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// A waker that unparks the calling thread whenever the engine receives external work or a job finishes.
pub fn unpark_current() -> Waker {
    Waker::from(Arc::new(Unpark(thread::current())))
}

/// Whether the program has been asked to stop, as the host keeps it.
#[derive(Clone, Copy)]
enum Stopping {
    /// It has not.
    Not,
    /// It has, and `Stop` must finish by this time on the host's clock, in nanoseconds.
    By(u64),
}

impl Headless {
    /// Runs the program through its lifecycle, then drops it (ADR-0020): boots and starts it, says a cycle is due every
    /// `every`, brings in what its sources were pushed and its jobs finished before each step (ADR-0010, ADR-0018),
    /// steps while any actor has anything to run, and once it is asked to stop, by an actor's
    /// [`quit`](aethereal_actor::Doing::quit), or a root fails, waits at most `stop_within` for `Stop` to finish, and
    /// ends holding which ([`Halted`]). A program whose boot failed ends at once, [`Exit::Unbooted`].
    ///
    /// Between steps with nothing to run it parks its workers and sleeps until the next cycle is due, or until the
    /// time it gives `Stop` has passed. A source pushed, or a job finished, while it sleeps wakes it, and what came in
    /// is brought in at once (ADR-0010, ADR-0018). Cycles are due on a grid of `every` from the start, and one missed
    /// while the program was busy is skipped, not queued: the next `Tick` covers the time. An engine whose cycle holds
    /// no stage has no cycle to wake for, and sleeps until something comes in.
    ///
    /// While the program's pacer holds its clock, no cycle is due on the timer: each held cycle the pacer asks for is
    /// said due once no actor has anything to run, and said finished to the pacer once it has (ADR-0045).
    ///
    /// # Panics
    ///
    /// Panics with a turn's panic, and when a turn makes an actor under an id the table already holds (ADR-0008).
    #[must_use]
    pub fn run(mut self, every: Duration, stop_within: Duration) -> Exit {
        let every = nanos(every);
        let stop_within = nanos(stop_within);
        self.engine.set_wake(unpark_current());
        self.engine.start();
        let mut timer = Timer::new(self.clock.nanos(), every);
        let mut stopping = Stopping::Not;
        loop {
            let now = self.clock.nanos();
            match (self.engine.lifecycle(), stopping) {
                (Lifecycle::Stopped(halted), _) => break Exit::Stopped(halted),
                (Lifecycle::Unbooted(why), _) => break Exit::Unbooted(why),
                (Lifecycle::Stopping(_), Stopping::Not) => stopping = Stopping::By(now.saturating_add(stop_within)),
                (Lifecycle::Stopping(halted), Stopping::By(by)) if now >= by => break Exit::OutOfTime(halted),
                (Lifecycle::Waiting | Lifecycle::Booting | Lifecycle::Running | Lifecycle::Stopping(_), _) => {}
            }
            // The timer's grid goes on through a hold, so a clock set running needs nothing asked of it here.
            let _ = self.clockwork.take(&mut self.engine, Time::from_nanos(now));
            let runs = self.clockwork.runs();
            if runs && timer.fires(now) {
                self.engine.cycle(Time::from_nanos(now));
            }
            self.engine.bring();
            if !self.engine.is_idle() {
                self.step();
                continue;
            }
            // A held cycle that has finished is said to the pacer, whose push wakes this thread; one asked for begins.
            let _ = self.clockwork.settle(&self.engine);
            if self.clockwork.is_owed() {
                self.clockwork.begin(&mut self.engine);
                continue;
            }
            self.pool.park();
            let waits_for_cycles = runs && self.engine.has_stages();
            let rest = match stopping {
                Stopping::By(by) => Rest::Until(by),
                Stopping::Not if waits_for_cycles => Rest::Until(timer.due()),
                Stopping::Not => Rest::Woken,
            };
            // A wake that came since the last bring has left this thread unparked, so the park returns at once, and so
            // does one a step's own waits woke: either way the loop looks again.
            match rest {
                Rest::Until(at) => thread::park_timeout(Duration::from_nanos(at.saturating_sub(self.clock.nanos()))),
                Rest::Woken => thread::park(),
            }
        }
    }
}

/// `duration` in nanoseconds, or the most a `u64` holds.
fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}
