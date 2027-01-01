//! Single-threaded deterministic job runner ([`SteppedJobs`]) for child `Engine` universes (ADR-0077).
//!
//! Non-`Sleep` jobs (such as `OverlayVault` queries against a parent `Vault`) execute synchronously on the child's
//! stepping thread via `pollster::block_on`, never spawning nested thread pools. `Sleep` jobs (actor timers and
//! `Engine` deadline alarms) are held in a virtual min-heap so [`ClockMode::Stepped`](crate::ClockMode::Stepped)
//! fast-forwards virtual time deterministically and detects true quiescence.

use aethereal_actor::{Fault, JobId, JobType, Services, Sleep, Time, Timer};
use aethereal_data::{Budget, KindId, from_bytes};
use aethereal_substrate::{Jobs, Panicked, Taken};
use core::cmp::Ordering as CmpOrdering;
use core::sync::atomic::{AtomicU64, Ordering};
use core::task::Waker;
use std::collections::BinaryHeap;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::vec::Vec;

/// Virtual monotonic timer driven exclusively by the child `Engine` stepping loop.
///
/// Uses an atomic nanosecond counter because [`Timer`] is `Sync` and read by job futures through `&self`.
pub struct SteppedTimer {
    now_nanos: AtomicU64,
}

impl SteppedTimer {
    /// Creates a timer starting at `now`.
    #[must_use]
    pub const fn new(now: Time) -> Self {
        Self { now_nanos: AtomicU64::new(now.nanos()) }
    }

    /// Advances virtual time to `now`.
    pub fn set_now(&self, now: Time) {
        self.now_nanos.store(now.nanos(), Ordering::Release);
    }
}

impl Timer for SteppedTimer {
    fn now(&self) -> Time {
        Time::from_nanos(self.now_nanos.load(Ordering::Acquire))
    }

    fn wake_at(&self, _: Time, _: Waker) {}
}

/// One deferred `Sleep` job waiting for virtual time to reach `until`.
struct PendingSleep {
    until: Time,
    sequence: u64,
    id: JobId,
    of: JobType,
    job: Taken,
}

impl PartialEq for PendingSleep {
    fn eq(&self, other: &Self) -> bool {
        self.until == other.until && self.sequence == other.sequence
    }
}

impl Eq for PendingSleep {}

impl PartialOrd for PendingSleep {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for PendingSleep {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // Reversed so `BinaryHeap` pops the earliest `until` (and oldest `sequence`) first.
        other.until.cmp(&self.until).then_with(|| other.sequence.cmp(&self.sequence))
    }
}

/// Mutable timer queue protected by a mutex because [`Jobs`] is reached through `&self`.
#[derive(Default)]
struct TimerQueue {
    next_sequence: u64,
    sleeps: BinaryHeap<PendingSleep>,
    cancelled: Vec<JobId>,
}

impl TimerQueue {
    /// Discards any cancelled entries sitting at the top of the min-heap.
    fn prune_head(&mut self) {
        while let Some(top) = self.sleeps.peek() {
            if let Some(pos) = self.cancelled.iter().position(|cancelled| *cancelled == top.id) {
                self.cancelled.swap_remove(pos);
                let _ = self.sleeps.pop();
            } else {
                break;
            }
        }
    }
}

/// Deterministic single-threaded [`Jobs`] implementation for a child `Engine` (ADR-0077).
pub struct SteppedJobs {
    timer: Arc<SteppedTimer>,
    services: Arc<Services>,
    /// Protected by a mutex because [`Jobs`] methods take `&self`.
    timers: Mutex<TimerQueue>,
}

impl SteppedJobs {
    /// Creates a job runner serving `services` at initial virtual time `start_now`.
    #[must_use]
    pub fn new(services: Arc<Services>, start_now: Time) -> Self {
        Self { timer: Arc::new(SteppedTimer::new(start_now)), services, timers: Mutex::new(TimerQueue::default()) }
    }

    /// Earliest uncancelled `Sleep` wake time still pending, if any.
    #[must_use]
    pub fn next_timer_at(&self) -> Option<Time> {
        let mut queue = self.locked_timers();
        queue.prune_head();

        queue.sleeps.peek().map(|sleep| sleep.until)
    }

    /// Advances virtual time to `now` and completes every uncancelled `Sleep` job due at `<= now`.
    pub fn fire_due(&self, now: Time) -> usize {
        self.timer.set_now(now);
        let due = {
            let mut queue = self.locked_timers();
            let mut ready: Vec<PendingSleep> = Vec::new();
            loop {
                queue.prune_head();
                let is_due = queue.sleeps.peek().is_some_and(|sleep| sleep.until <= now);
                if !is_due {
                    break;
                }

                if let Some(sleep) = queue.sleeps.pop() {
                    ready.push(sleep);
                }
            }
            ready
        };

        let fired = due.len();
        for sleep in due {
            self.run_synchronously(sleep.of, sleep.job);
        }

        fired
    }

    /// Runs a single job future to completion on the current thread, catching panics cleanly.
    fn run_synchronously(&self, of: JobType, job: Taken) {
        let Taken { bytes, lent, limit, finish } = job;
        let future =
            of.drive(bytes, lent, limit, Arc::clone(&self.timer) as Arc<dyn Timer>, Arc::clone(&self.services));
        let outcome = match panic::catch_unwind(AssertUnwindSafe(|| pollster::block_on(future))) {
            Ok(outcome) => outcome,
            Err(_) => Err(Fault::bare::<Panicked>()),
        };
        finish.done(outcome);
    }

    /// Locks the pending sleep queue, recovering cleanly if a prior holder panicked.
    fn locked_timers(&self) -> MutexGuard<'_, TimerQueue> {
        self.timers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Jobs for SteppedJobs {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        if of.kind() == KindId::of::<Sleep>() {
            if let Ok(sleep) = from_bytes::<Sleep>(&job.bytes, &mut Budget::new(job.limit)) {
                if sleep.until > self.timer.now() {
                    let mut queue = self.locked_timers();
                    let sequence = queue.next_sequence;
                    queue.next_sequence = queue.next_sequence.saturating_add(1);
                    queue.sleeps.push(PendingSleep { until: sleep.until, sequence, id, of, job });

                    return;
                }
            }
        }
        self.run_synchronously(of, job);
    }

    fn stop(&self, id: JobId) {
        self.locked_timers().cancelled.push(id);
    }

    fn most(&self) -> usize {
        usize::MAX
    }
}
