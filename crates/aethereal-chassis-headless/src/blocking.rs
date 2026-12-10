//! One blocking thread pool and one-shot delivery for the native host (ADR-0001, ADR-0034): every capability that
//! runs blocking work off the polling threads shares [`BlockingPool`] so waking work always picks an idle thread rather
//! than a busy one, and [`Oneshot`] so deliveries wake the polling future once done or report [`Lost`] if the sender
//! drops without delivering.

use std::collections::VecDeque;
use std::future::Future;
use std::mem;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::thread::{self, JoinHandle};

/// What came of a one-shot whose sender dropped without delivering, or that was polled again once handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lost;

/// Where a one-shot delivery stands, as the thread that delivers it and the job that polls it both see it. A lock, as
/// the two are on different threads (which no turn's mail connects) and either may come first.
enum Delivery<T> {
    /// Asked, and not yet polled.
    Asked,
    /// Polled before it was delivered: woken once it is, or once its sender drops.
    Polled(Waker),
    /// Delivered, with what it came to.
    Done(T),
    /// Handed to the job that polled it, or dropped by its sender without delivering.
    Lost,
}

/// The sending half of a [`Oneshot`]: delivers one value and wakes any waiting poller, or wakes it with [`Lost`] if
/// dropped before delivering.
pub struct Deliver<T> {
    delivery: Arc<Mutex<Delivery<T>>>,
    delivered: bool,
}

impl<T> Deliver<T> {
    /// Hands `value` to the paired [`Oneshot`], waking the task that polled it if it has.
    pub fn deliver(mut self, value: T) {
        self.delivered = true;
        let was = {
            let mut slot = locked(&self.delivery);
            mem::replace(&mut *slot, Delivery::Done(value))
        };
        if let Delivery::Polled(waker) = was {
            waker.wake();
        }
    }
}

impl<T> Drop for Deliver<T> {
    fn drop(&mut self) {
        if self.delivered {
            return;
        }
        let was = {
            let mut slot = locked(&self.delivery);
            mem::replace(&mut *slot, Delivery::Lost)
        };
        if let Delivery::Polled(waker) = was {
            waker.wake();
        }
    }
}

/// The future half of a one-shot delivery: resolves to `Ok(value)` once [`Deliver::deliver`] hands it, or `Err(Lost)`
/// if the sender dropped without delivering or the one-shot is polled again after handing its value.
pub struct Oneshot<T> {
    delivery: Arc<Mutex<Delivery<T>>>,
}

impl<T> Clone for Oneshot<T> {
    fn clone(&self) -> Self {
        Self { delivery: Arc::clone(&self.delivery) }
    }
}

impl<T> Oneshot<T> {
    /// A paired sender and future for one delivery.
    #[must_use]
    pub fn pair() -> (Deliver<T>, Self) {
        let delivery = Arc::new(Mutex::new(Delivery::Asked));
        let sender = Deliver { delivery: Arc::clone(&delivery), delivered: false };

        (sender, Self { delivery })
    }
}

impl<T> Future for Oneshot<T> {
    type Output = Result<T, Lost>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut slot = locked(&self.delivery);
        let was = mem::replace(&mut *slot, Delivery::Lost);
        match was {
            Delivery::Done(value) => Poll::Ready(Ok(value)),
            Delivery::Lost => Poll::Ready(Err(Lost)),
            Delivery::Asked | Delivery::Polled(_) => {
                *slot = Delivery::Polled(context.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// One boxed errand for a [`BlockingPool`] that runs ad-hoc closures.
pub type Errand = Box<dyn FnOnce() + Send>;

/// A pool of named native threads that run blocking work `W`, waking an idle thread whenever one is parked (ADR-0001,
/// ADR-0034). Dropping it stops its threads once each has finished its current work and joins them in order.
pub struct BlockingPool<W: Send + 'static> {
    shared: Arc<Shared<W>>,
    /// Every worker thread, joined in order when the pool drops.
    threads: Vec<JoinHandle<()>>,
}

/// What the pool and its worker threads share: the queued work and whether the pool is stopping. Protected by a mutex
/// and woken by a condvar because work crosses from polling threads to native blocking threads (which no turn's mail
/// reaches), and `Condvar::notify_one` wakes only a thread parked waiting for work rather than one currently busy.
struct Shared<W> {
    queue: Mutex<Queue<W>>,
    ready: Condvar,
}

/// The queue protected by [`Shared::queue`].
struct Queue<W> {
    items: VecDeque<W>,
    stopping: bool,
}

impl<W: Send + 'static> BlockingPool<W> {
    /// A pool of `count` threads named `{name}-{n}`, each taking queued work and passing it to `run`.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn new(name: &str, count: NonZeroUsize, run: impl Fn(W) + Send + Sync + 'static) -> Self {
        Self::with_state(name, count, || (), move |(): &mut (), item| run(item))
    }

    /// A pool of `count` threads named `{name}-{n}`, each given a stack of `stack_size_bytes` bytes.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_stack(
        name: &str,
        count: NonZeroUsize,
        stack_size_bytes: usize,
        run: impl Fn(W) + Send + Sync + 'static,
    ) -> Self {
        Self::spawn(name, count, Some(stack_size_bytes), || (), move |(): &mut (), item| run(item))
    }

    /// A pool of `count` threads named `{name}-{n}`, each making its own state with `make` as it starts, then taking
    /// queued work and passing it to `run` with that state. The state is the thread's alone, on its own stack, so it
    /// needs no lock and need not be `Send`: it lives from the thread's first work to its last, and is dropped as the
    /// thread stops, when the pool drops.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn with_state<S, Make, Run>(name: &str, count: NonZeroUsize, make: Make, run: Run) -> Self
    where
        Make: Fn() -> S + Send + Sync + 'static,
        Run: Fn(&mut S, W) + Send + Sync + 'static,
    {
        Self::spawn(name, count, None, make, run)
    }

    /// Spawns `count` threads named `{name}-{n}`, sized to `stack_size_bytes` when given, running `run` with `make`.
    fn spawn<S, Make, Run>(
        name: &str,
        count: NonZeroUsize,
        stack_size_bytes: Option<usize>,
        make: Make,
        run: Run,
    ) -> Self
    where
        Make: Fn() -> S + Send + Sync + 'static,
        Run: Fn(&mut S, W) + Send + Sync + 'static,
    {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue { items: VecDeque::new(), stopping: false }),
            ready: Condvar::new(),
        });
        let make = Arc::new(make);
        let run = Arc::new(run);
        let threads: Vec<JoinHandle<()>> = (0..count.get())
            .map(|number| {
                let shared = Arc::clone(&shared);
                let make = Arc::clone(&make);
                let run = Arc::clone(&run);
                let thread_name = format!("{name}-{number}");
                let mut builder = thread::Builder::new().name(thread_name);
                if let Some(bytes) = stack_size_bytes {
                    builder = builder.stack_size(bytes);
                }
                #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
                let spawned = builder.spawn(move || {
                    let mut state = make();
                    work(&shared, |item| run(&mut state, item));
                });
                let Ok(thread) = spawned else {
                    panic!("the host makes a thread for `{name}`");
                };
                thread
            })
            .collect();

        Self { shared, threads }
    }

    /// Queues `work` and wakes one idle worker thread if any is parked.
    pub fn submit(&self, work: W) {
        {
            let mut queue = locked(&self.shared.queue);
            queue.items.push_back(work);
        }
        self.shared.ready.notify_one();
    }
}

impl BlockingPool<Errand> {
    /// A pool of `count` threads named `{name}-{n}` that runs one-off boxed errands.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn errands(name: &str, count: NonZeroUsize) -> Self {
        Self::new(name, count, |errand: Errand| errand())
    }

    /// Runs `errand` on an idle thread of this pool and answers with what it returns once done.
    pub fn ask<T: Send + 'static>(&self, errand: impl FnOnce() -> T + Send + 'static) -> Oneshot<T> {
        let (deliver, oneshot) = Oneshot::pair();
        self.submit(Box::new(move || deliver.deliver(errand())));

        oneshot
    }
}

impl<W: Send + 'static> Drop for BlockingPool<W> {
    fn drop(&mut self) {
        {
            let mut queue = locked(&self.shared.queue);
            queue.stopping = true;
        }
        self.shared.ready.notify_all();
        for thread in self.threads.drain(..) {
            // A thread that panicked has nothing left to do.
            let _ = thread.join();
        }
    }
}

/// Takes work from `shared` and runs each item until told to stop and the queue is empty, parking whenever none is
/// ready.
fn work<W>(shared: &Shared<W>, mut run: impl FnMut(W)) {
    loop {
        let next = {
            let mut queue = locked(&shared.queue);
            loop {
                if let Some(item) = queue.items.pop_front() {
                    break Some(item);
                }
                if queue.stopping {
                    break None;
                }
                queue = shared.ready.wait(queue).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Some(item) = next else {
            return;
        };
        run(item);
    }
}

/// Acquires `mutex`, recovering the inner value if a thread panicked while holding it.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::task::Wake;
    use std::time::Duration;

    /// A waker that flips a flag when woken, so tests can observe polling wakeups directly.
    struct Flag(AtomicBool);

    impl Wake for Flag {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Release);
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn a_busy_thread_does_not_block_a_second_piece_of_work_from_waking_an_idle_thread() {
        // Catches round-robin unpark waking the thread that is still busy while another worker sits parked.
        let threads = NonZeroUsize::new(2).unwrap_or(NonZeroUsize::MIN);
        let pool = BlockingPool::errands("test-idle-wake", threads);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();

        // Hold one worker busy until released.
        let first_id = Arc::new(Mutex::new(None));
        let first_id_slot = Arc::clone(&first_id);
        let first = pool.ask(move || {
            *locked(&first_id_slot) = Some(thread::current().id());
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
            1u32
        });
        assert!(entered_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "first task started on a worker");

        // While the first worker is still held busy, submit several tasks and confirm the idle worker runs them.
        for expected in 2..=5u32 {
            let (done_tx, done_rx) = mpsc::channel();
            let second = pool.ask(move || {
                let id = thread::current().id();
                let _ = done_tx.send(id);
                expected
            });
            let second_id = done_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("idle thread must take task {expected} while first thread is busy"));
            assert_ne!(
                Some(second_id),
                *locked(&first_id),
                "second task must run on an idle thread, not the busy thread"
            );
            let answer = pollster::block_on(second);
            assert_eq!(answer, Ok(expected));
        }

        let _ = release_tx.send(());
        assert_eq!(pollster::block_on(first), Ok(1));
    }

    #[test]
    fn oneshot_delivers_before_and_after_poll_and_reports_lost_on_drop_or_repoll() {
        // Delivered before first poll.
        let (deliver, mut oneshot) = Oneshot::pair();
        deliver.deliver(42u32);
        let flag = Arc::new(Flag(AtomicBool::new(false)));
        let waker = Waker::from(Arc::clone(&flag));
        let mut cx = Context::from_waker(&waker);
        assert_eq!(Pin::new(&mut oneshot).poll(&mut cx), Poll::Ready(Ok(42)));
        assert_eq!(Pin::new(&mut oneshot).poll(&mut cx), Poll::Ready(Err(Lost)));

        // Polled before deliver: wakes waker and resolves.
        let (deliver, mut oneshot) = Oneshot::pair();
        let flag = Arc::new(Flag(AtomicBool::new(false)));
        let waker = Waker::from(Arc::clone(&flag));
        let mut cx = Context::from_waker(&waker);
        assert_eq!(Pin::new(&mut oneshot).poll(&mut cx), Poll::Pending);
        assert!(!flag.0.load(Ordering::Acquire));
        deliver.deliver(99u32);
        assert!(flag.0.load(Ordering::Acquire));
        assert_eq!(Pin::new(&mut oneshot).poll(&mut cx), Poll::Ready(Ok(99)));

        // Sender dropped without delivering: wakes waker and resolves to Err(Lost).
        let (deliver, mut oneshot) = Oneshot::<u32>::pair();
        let flag = Arc::new(Flag(AtomicBool::new(false)));
        let waker = Waker::from(Arc::clone(&flag));
        let mut cx = Context::from_waker(&waker);
        assert_eq!(Pin::new(&mut oneshot).poll(&mut cx), Poll::Pending);
        drop(deliver);
        assert!(flag.0.load(Ordering::Acquire));
        assert_eq!(Pin::new(&mut oneshot).poll(&mut cx), Poll::Ready(Err(Lost)));
    }

    #[test]
    fn each_thread_keeps_its_own_state_from_one_work_to_the_next() {
        // Catches state made afresh for each piece of work rather than once as the thread starts, or made on the thread
        // that builds the pool and shared, so a worker that holds a connection would reopen it every time.
        let pool = BlockingPool::with_state(
            "test-state",
            NonZeroUsize::MIN,
            || (thread::current().id(), 0_u32),
            |(made_on, count): &mut (thread::ThreadId, u32), done: Deliver<(bool, u32)>| {
                *count += 1;
                done.deliver((*made_on == thread::current().id(), *count));
            },
        );
        let mut counts = Vec::new();
        for _ in 0..3 {
            let (done, counted) = Oneshot::pair();
            pool.submit(done);
            counts.push(counted);
        }

        let answers: Vec<Result<(bool, u32), Lost>> = counts.into_iter().map(pollster::block_on).collect();
        assert_eq!(answers, [Ok((true, 1)), Ok((true, 2)), Ok((true, 3))]);
    }

    #[test]
    fn dropping_pool_finishes_queued_work_and_joins_threads() {
        let done = Arc::new(AtomicUsize::new(0));
        {
            let threads = NonZeroUsize::new(2).unwrap_or(NonZeroUsize::MIN);
            let pool = BlockingPool::errands("test-drop", threads);
            for _ in 0..8 {
                let done = Arc::clone(&done);
                pool.submit(Box::new(move || {
                    done.fetch_add(1, Ordering::AcqRel);
                }));
            }
        }
        assert_eq!(done.load(Ordering::Acquire), 8);
    }
}
