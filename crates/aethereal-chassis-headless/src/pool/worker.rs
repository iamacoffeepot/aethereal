//! One worker thread: what it is told, what it answers, and how it waits between steps.

use super::slot::Board;
use crate::Monotonic;
use aethereal_substrate::{Clock, Done, Fold, Folding, Reading, Share};
use std::any::Any;
use std::mem::{ManuallyDrop, MaybeUninit};
use std::panic::{self, AssertUnwindSafe};

/// What the stepping thread tells a worker.
#[allow(
    clippy::large_enum_variant,
    reason = "an order is sent once for each worker in a step, and a boxed one would be made on one thread and freed \
              on another"
)]
pub(super) enum Order {
    /// Run a part of the step, then wait for the next order as `then` says.
    Run { lend: Lent<Reading<'static>, Share>, then: Waiting },
    /// Run a whole single-worker step on worker 0's sized stack, then wait as `then` says.
    Alone { call: LentCall, clock: Monotonic, then: Waiting },
    /// Fold some parts of the views at the end of the step, then spin for the next order.
    Fold { lend: Lent<Folding<'static>, Fold> },
    /// Wait parked for the next order.
    Park,
    /// Answer at once, to measure how long a parked worker takes to wake.
    Ping,
    /// End: no order will follow.
    Stop,
}

/// How a worker waits between steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waiting {
    /// Spinning: woken at once, at the cost of a core kept busy.
    Spin,
    /// Parked by the operating system: no core kept busy, at the cost of a wake.
    Park,
}

/// What a worker answers.
#[allow(
    clippy::large_enum_variant,
    reason = "a reply is sent once for each worker in a step, and a boxed one would be made on one thread and freed \
              on another"
)]
pub(super) enum Reply {
    /// Its part of the step ran, left this, and cost it this.
    Done(Done, Report),
    /// Its single-worker step finished and wrote its result into the caller's slot.
    AloneDone(Report),
    /// Its parts of the views were folded, and cost it this.
    Folded(Fold, Report),
    /// Its part of the step panicked with this.
    Panicked(Box<dyn Any + Send>),
    /// It was pinged.
    Pong,
}

/// A borrowed one-shot closure run on worker 0 while the stepping thread blocks until it answers.
pub(super) struct LentCall {
    invoke: unsafe fn(*mut ()),
    data: *mut (),
}

// SAFETY: `AloneSlot::lend` requires `F: Send` and `T: Send`, and `Pool::alone` blocks until worker 0 answers, so
// the stack-allocated closure and output slot stay live and exclusively accessed by worker 0 until the reply arrives.
unsafe impl Send for LentCall {}

/// Stack-allocated closure and uninitialized output slot lent to worker 0 for one `Pool::alone` step.
pub(super) struct AloneSlot<F, T> {
    run: ManuallyDrop<F>,
    out: MaybeUninit<T>,
}

impl<F: FnOnce() -> T + Send, T: Send> AloneSlot<F, T> {
    /// Prepares `run` to execute on worker 0.
    pub(super) const fn new(run: F) -> Self {
        Self { run: ManuallyDrop::new(run), out: MaybeUninit::uninit() }
    }

    /// Lends this stack slot to worker 0.
    ///
    /// # Safety
    ///
    /// The caller must wait for worker 0's reply before moving, reading, or dropping `self`.
    pub(super) unsafe fn lend(&mut self) -> LentCall {
        unsafe fn call<F: FnOnce() -> T, T>(ptr: *mut ()) {
            // SAFETY: `ptr` points to a live `AloneSlot<F, T>` owned exclusively by this worker until it answers.
            let slot = unsafe { &mut *ptr.cast::<AloneSlot<F, T>>() };
            // SAFETY: `call` runs at most once per `AloneSlot`, taking `run` out before dropping `slot`.
            let run = unsafe { ManuallyDrop::take(&mut slot.run) };
            slot.out.write(run());
        }

        LentCall { invoke: call::<F, T>, data: (&raw mut *self).cast::<()>() }
    }

    /// Reads the output written by worker 0 after `Reply::AloneDone`.
    ///
    /// # Safety
    ///
    /// Must only be called after worker 0 replied `Reply::AloneDone` without panicking.
    pub(super) unsafe fn into_output(self) -> T {
        // SAFETY: worker 0 initialized `self.out` before replying `Reply::AloneDone`.
        unsafe { self.out.assume_init() }
    }
}

/// How long a worker's share of a step kept it busy, in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Report {
    pub(super) busy_nanos: u64,
}

/// The engine as the step's workers read it, lent to one worker for its share of one phase of the step, `R` the
/// engine as read in that phase and `S` the share, with the clock to time it by.
pub(super) struct Lent<R, S> {
    reading: *const R,
    clock: Monotonic,
    share: S,
}

// SAFETY: a `Lent` carries a pointer to an `R`, which is `Sync`, so reading it from another thread is sound while it
// lives; `Pool::spread` keeps it alive until every worker it was lent to answers. The share is `Send`, and moved.
unsafe impl<R: Sync, S: Send> Send for Lent<R, S> {}

impl<S> Lent<Reading<'static>, S> {
    /// `reading` lent for `share`, timed by `clock`.
    ///
    /// The `Reading` must outlive the worker's use of it: the caller waits for the worker's reply before it lets
    /// `reading` go.
    pub(super) fn run<'a>(reading: &'a Reading<'a>, clock: Monotonic, share: S) -> Self
    where
        Reading<'a>: Sync,
    {
        let reading = (&raw const *reading).cast::<Reading<'static>>();

        Self { reading, clock, share }
    }
}

impl<S> Lent<Folding<'static>, S> {
    /// `folding` lent for `share`, timed by `clock`. The `Folding` must outlive the worker's use of it, as in
    /// [`Lent::run`].
    pub(super) fn fold<'a>(folding: &'a Folding<'a>, clock: Monotonic, share: S) -> Self
    where
        Folding<'a>: Sync,
    {
        let folding = (&raw const *folding).cast::<Folding<'static>>();

        Self { reading: folding, clock, share }
    }
}

/// The life of the worker numbered `worker` on `board`: it waits as it was last told, runs what it is given, and
/// ends when it is told to stop.
pub(super) fn work(board: &Board, worker: usize) {
    let mut waiting = Waiting::Park;
    loop {
        let reply = match board.take(worker, waiting) {
            Order::Run { lend, then } => {
                waiting = then;
                let Lent { reading, clock, share } = lend;
                // SAFETY: the stepping thread lent this `Reading` in `Pool::spread`, which does not return, and so
                // does not let the `Reading` go, until this worker's answer arrives; the answer is given after the
                // last use of it.
                let reading = unsafe { &*reading };
                let ran = panic::catch_unwind(AssertUnwindSafe(|| perform(reading, clock, share)));

                ran.map_or_else(Reply::Panicked, |(done, report)| Reply::Done(done, report))
            }
            Order::Alone { call, clock, then } => {
                waiting = then;
                let start = clock.nanos();
                let ran = panic::catch_unwind(AssertUnwindSafe(|| {
                    // SAFETY: `Pool::alone` does not return until this worker answers, keeping `call.data` live.
                    unsafe { (call.invoke)(call.data) };
                }));
                let report = Report { busy_nanos: clock.nanos().saturating_sub(start) };

                ran.map_or_else(Reply::Panicked, |()| Reply::AloneDone(report))
            }
            Order::Fold { lend } => {
                waiting = Waiting::Spin;
                let Lent { reading: folding, clock, share } = lend;
                // SAFETY: as for `Order::Run`: `Pool::spread` keeps this `Folding` alive until this answer arrives.
                let folding = unsafe { &*folding };
                let folded = panic::catch_unwind(AssertUnwindSafe(|| fold(folding, clock, share)));

                folded.map_or_else(Reply::Panicked, |(fold, report)| Reply::Folded(fold, report))
            }
            Order::Park => {
                waiting = Waiting::Park;
                continue;
            }
            Order::Ping => Reply::Pong,
            Order::Stop => return,
        };
        board.answer(worker, reply);
    }
}

/// Folds `share` against `folding`, and how long it kept the worker busy, by `clock`.
pub(super) fn fold(folding: &Folding<'_>, clock: Monotonic, share: Fold) -> (Fold, Report) {
    let start = clock.nanos();
    let folded = folding.fold(share);

    (folded, Report { busy_nanos: clock.nanos().saturating_sub(start) })
}

/// Runs `share` against `reading`, timing its turns, and how long it kept the worker busy, by `clock`.
pub(super) fn perform(reading: &Reading<'_>, clock: Monotonic, share: Share) -> (Done, Report) {
    let start = clock.nanos();
    let done = reading.run(share, &clock);

    (done, Report { busy_nanos: clock.nanos().saturating_sub(start) })
}
