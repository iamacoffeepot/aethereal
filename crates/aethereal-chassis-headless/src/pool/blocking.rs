//! A crew of threads for blocking work beside the step's workers, one queue for each group of cores sharing a
//! last-level cache, each thread stealing from the others' queues once its own is empty (ADR-0011).

use super::WorkerStack;
use super::cores::{self, BlockingGroup, Cores};
use crate::Monotonic;
use aethereal_substrate::Clock;
use crossbeam_queue::SegQueue;
use std::hint;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle, Thread};

/// How long a thread that finds every queue empty keeps looking before it parks: about what a wake costs, so work
/// handed out in a burst is taken by a thread still awake, and a crew left idle sleeps soon after.
const SPIN_NANOS: u64 = 50_000;

/// Which of a crew's groups of threads a piece of work ran on, or is handed to: one group for each cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GroupHint(usize);

impl GroupHint {
    /// The group numbered `group`, counted round the crew's groups as work is handed to it.
    #[must_use]
    pub const fn new(group: usize) -> Self {
        Self(group)
    }

    /// The number of the group.
    #[must_use]
    pub const fn group(self) -> usize {
        self.0
    }
}

/// Threads that run blocking work `W`, in groups by the cache their cores share, waking a parked thread whenever one
/// is.
///
/// Each group has a queue of its own, so work handed to it stays in its cache, and a thread whose own queue is empty
/// takes from the other groups' queues, nearest first, so no work waits while any thread is idle. A thread that finds
/// nothing spins for [`SPIN_NANOS`], then parks. Dropping the crew runs every piece of work handed to it, then joins
/// its threads.
pub struct BlockingCrew<W: Send + 'static> {
    shared: Arc<Shared<W>>,
    /// Every thread, joined in order as the crew drops.
    threads: Vec<JoinHandle<()>>,
}

/// What a crew and its threads share. Atomics and lock-free queues, as work crosses from the threads that hand it out
/// to the crew's own, which no turn's mail reaches.
struct Shared<W> {
    groups: Box<[Group<W>]>,
    slots: Box<[WorkerSlot]>,
    /// Pieces of work handed out and not yet taken: counted before each is queued, so it never falls below the work a
    /// thread can take, and a thread about to park sees what was handed out as it did.
    pending: AtomicUsize,
    /// Whether the crew is dropping: its threads end once nothing is pending.
    stopping: AtomicBool,
    /// The group the next piece of work handed out without a hint goes to, counted round the groups.
    next_group: AtomicUsize,
    /// How long a thread spins before it parks.
    spin_nanos: u64,
}

/// One group's queue and the threads it belongs to, on a cache line of its own so threads of other groups taking
/// from their own queues do not contend for it.
#[repr(align(128))]
struct Group<W> {
    queue: SegQueue<W>,
    /// The numbers of the group's threads, as their slots are numbered.
    workers: Range<usize>,
}

/// Whether one thread is parked, and the thread to unpark, on a cache line of its own.
#[repr(align(128))]
struct WorkerSlot {
    parked: AtomicBool,
    /// Set by the thread itself before it can first park, so it is set whenever `parked` is.
    thread: OnceLock<Thread>,
}

/// What a thread found as it looked for work.
enum Sought<W> {
    /// A piece of work, to run.
    Found(W),
    /// Nothing, for as long as it spins: it parks.
    Idle,
    /// Nothing, and nothing will come: the crew is dropping and nothing is pending.
    Done,
}

impl<W: Send + 'static> BlockingCrew<W> {
    /// A crew named `name` on the groups of cores `cores` leaves beside a step of `step_workers` workers, one group
    /// for each cache and each thread kept to its group's physical cores where cores are known ([`Cores::blocking_layout`]), at most
    /// `most` threads, each with `stack`, passing each piece of work to `run` with the group it ran on.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn beside(
        name: &str,
        stack: WorkerStack,
        cores: &Cores,
        step_workers: NonZeroUsize,
        most: usize,
        run: impl Fn(W, GroupHint) + Send + Sync + 'static,
    ) -> Self {
        let layout = cores::capped(&cores.blocking_layout(step_workers.get()), most);

        Self::spawn(name, stack, &layout, SPIN_NANOS, run)
    }

    /// A crew named `name` of one group of `threads` threads left to the host's scheduler, each with `stack`, passing
    /// each piece of work to `run`.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn unpinned(
        name: &str,
        stack: WorkerStack,
        threads: NonZeroUsize,
        run: impl Fn(W, GroupHint) + Send + Sync + 'static,
    ) -> Self {
        Self::spawn(name, stack, &[BlockingGroup { workers: threads.get(), cpus: Vec::new() }], SPIN_NANOS, run)
    }

    /// Spawns a thread named `{name}-{n}` for each worker of `layout`, kept to its group's cores, each spinning `spin_nanos`
    /// before it parks.
    fn spawn(
        name: &str,
        stack: WorkerStack,
        layout: &[BlockingGroup],
        spin_nanos: u64,
        run: impl Fn(W, GroupHint) + Send + Sync + 'static,
    ) -> Self {
        let mut first = 0;
        let groups: Box<[Group<W>]> = layout
            .iter()
            .map(|group| {
                let range = first..first + group.workers;
                first = range.end;
                Group { queue: SegQueue::new(), workers: range }
            })
            .collect();
        let slots =
            (0..first).map(|_| WorkerSlot { parked: AtomicBool::new(false), thread: OnceLock::new() }).collect();
        let shared = Arc::new(Shared {
            groups,
            slots,
            pending: AtomicUsize::new(0),
            stopping: AtomicBool::new(false),
            next_group: AtomicUsize::new(0),
            spin_nanos,
        });
        let run = Arc::new(run);
        let threads = layout
            .iter()
            .enumerate()
            .flat_map(|(group, layout_group)| {
                (0..layout_group.workers).map(move |_| (group, layout_group.cpus.clone()))
            })
            .enumerate()
            .map(|(worker, (group, cpus))| {
                let shared = Arc::clone(&shared);
                let run = Arc::clone(&run);
                let mut builder = thread::Builder::new().name(format!("{name}-{worker}"));
                if let WorkerStack::Sized(bytes) = stack {
                    builder = builder.stack_size(bytes);
                }
                #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
                let spawned = builder.spawn(move || {
                    cores::keep_to(&cpus);
                    shared.work(worker, group, |item, hint| run(item, hint));
                });
                let Ok(thread) = spawned else {
                    panic!("the host makes a thread for `{name}`");
                };
                thread
            })
            .collect();

        Self { shared, threads }
    }

    /// Hands `work` to the next group in turn, and wakes a parked thread if any is.
    pub fn submit(&self, work: W) {
        let group = self.shared.next_group.fetch_add(1, Ordering::Relaxed) % self.shared.groups.len();
        self.shared.hand(group, work);
    }

    /// Hands `work` to the group `hint`, as when it reads what work that ran there left in its cache, and wakes one of
    /// that group's threads if any is parked, or else another group's.
    pub fn submit_near(&self, hint: GroupHint, work: W) {
        self.shared.hand(hint.0 % self.shared.groups.len(), work);
    }

    /// How many threads the crew has.
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests read how the crew is laid out"))]
    pub fn worker_count(&self) -> usize {
        self.shared.slots.len()
    }

    /// How many groups the crew's threads are in, one for each cache.
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests read how the crew is laid out"))]
    pub fn group_count(&self) -> usize {
        self.shared.groups.len()
    }
}

impl<W> Shared<W> {
    /// Queues `work` on `group` and wakes one parked thread, of the group first.
    fn hand(&self, group: usize, work: W) {
        // Counted before it is queued, so a thread that takes it at once never counts below zero, and before the
        // threads' parked flags are read, so a thread about to park sees it or is seen parked (ADR-0011).
        self.pending.fetch_add(1, Ordering::SeqCst);
        self.groups[group].queue.push(work);
        self.wake_one(group);
    }

    /// Unparks one parked thread, of `group` first and then of the others in turn. None parked, each is awake and will
    /// look again before it parks.
    fn wake_one(&self, group: usize) {
        let own = self.groups[group].workers.clone();
        let others = (0..self.slots.len()).filter(|worker| !own.contains(worker));
        for worker in own.clone().chain(others) {
            let slot = &self.slots[worker];
            if slot.parked.swap(false, Ordering::SeqCst) {
                if let Some(thread) = slot.thread.get() {
                    thread.unpark();
                }
                return;
            }
        }
    }

    /// Runs the thread numbered `worker`, in `group`: takes work and passes it to `run` until the crew drops and
    /// nothing is pending.
    fn work(&self, worker: usize, group: usize, run: impl Fn(W, GroupHint)) {
        let slot = &self.slots[worker];
        let _ = slot.thread.set(thread::current());
        let clock = Monotonic::new();
        loop {
            match self.seek(group, &clock) {
                Sought::Found(item) => {
                    self.pending.fetch_sub(1, Ordering::AcqRel);
                    run(item, GroupHint(group));
                }
                Sought::Idle => self.park(slot),
                Sought::Done => return,
            }
        }
    }

    /// Takes work for a thread of `group`, spinning for as long as the crew spins on `clock` while there is none.
    fn seek(&self, group: usize, clock: &Monotonic) -> Sought<W> {
        if let Some(item) = self.take(group) {
            return Sought::Found(item);
        }
        let began = clock.nanos();
        loop {
            if let Some(item) = self.take(group) {
                return Sought::Found(item);
            }
            if self.is_done() {
                return Sought::Done;
            }
            if clock.nanos().saturating_sub(began) >= self.spin_nanos {
                return Sought::Idle;
            }
            hint::spin_loop();
        }
    }

    /// Takes the next piece of work from `group`'s queue, or else from each other group's in turn after it.
    fn take(&self, group: usize) -> Option<W> {
        let count = self.groups.len();
        (0..count).find_map(|offset| self.groups[(group + offset) % count].queue.pop())
    }

    /// Whether the crew is dropping and nothing is pending.
    fn is_done(&self) -> bool {
        let stopping = self.stopping.load(Ordering::Acquire);
        let idle = self.pending.load(Ordering::Acquire) == 0;

        stopping && idle
    }

    /// Parks the thread of `slot` until work is handed out or the crew drops.
    fn park(&self, slot: &WorkerSlot) {
        // Said parked before reading what is pending, as a hand counts what it queues before reading who is parked:
        // one of the two sees the other, so no work is left queued with every thread asleep.
        slot.parked.store(true, Ordering::SeqCst);
        let has_work = self.pending.load(Ordering::SeqCst) > 0;
        let stopping = self.stopping.load(Ordering::SeqCst);
        if has_work || stopping {
            slot.parked.store(false, Ordering::SeqCst);
            return;
        }

        thread::park();
        slot.parked.store(false, Ordering::Release);
    }
}

impl<W: Send + 'static> Drop for BlockingCrew<W> {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        for slot in &self.shared.slots {
            slot.parked.store(false, Ordering::SeqCst);
            if let Some(thread) = slot.thread.get() {
                thread.unpark();
            }
        }
        for thread in self.threads.drain(..) {
            // A thread that panicked has nothing left to do.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BlockingCrew, GroupHint, SPIN_NANOS};
    use crate::pool::WorkerStack;
    use crate::pool::cores::BlockingGroup;
    use crate::waiting;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread::{self, ThreadId};

    /// What a test hands a crew: each piece answers its asker with where it ran.
    enum Errand {
        /// Answers with the group and thread it ran on.
        Answer(Sender<(GroupHint, ThreadId)>),
        /// Answers with the group and thread it runs on, then holds that thread until released.
        Hold { entered: Sender<(GroupHint, ThreadId)>, release: Receiver<()> },
    }

    /// Runs `errand` on a crew's thread of group `hint`.
    fn run(errand: Errand, hint: GroupHint) {
        match errand {
            Errand::Answer(answer) => {
                let _ = answer.send((hint, thread::current().id()));
            }
            Errand::Hold { entered, release } => {
                let _ = entered.send((hint, thread::current().id()));
                let _ = release.recv();
            }
        }
    }

    /// A crew of `groups` groups of `each` threads, each left to the scheduler, spinning `spin_nanos` before it parks.
    fn crew(groups: usize, each: usize, spin_nanos: u64) -> BlockingCrew<Errand> {
        let layout = vec![BlockingGroup { workers: each, cpus: Vec::new() }; groups];

        BlockingCrew::spawn("test-crew", WorkerStack::Default, &layout, spin_nanos, run)
    }

    /// The next answer on `answers`, waited for within the test budget.
    fn answered<T>(answers: &Receiver<T>) -> Option<T> {
        let mut answer = None;
        waiting::until(waiting::BUDGET, || {
            answer = answers.try_recv().ok();
            answer.is_some()
        });

        answer
    }

    /// Holds one thread of `crew` and answers with where it is held and the sender that releases it.
    fn hold(crew: &BlockingCrew<Errand>) -> ((GroupHint, ThreadId), Sender<()>) {
        let (entered, held) = mpsc::channel();
        let (release, released) = mpsc::channel();
        crew.submit_near(GroupHint(0), Errand::Hold { entered, release: released });
        let Some(at) = answered(&held) else {
            panic!("a thread takes the held errand");
        };

        (at, release)
    }

    #[test]
    fn a_busy_thread_does_not_keep_later_work_from_an_idle_one() {
        // Catches a wake handed to the busy thread while another sits parked, or work queued behind a busy thread.
        let crew = crew(1, 2, SPIN_NANOS);
        let ((_, busy), release) = hold(&crew);

        let ran: Vec<Option<ThreadId>> = (0..4)
            .map(|_| {
                let (answer, answers) = mpsc::channel();
                crew.submit(Errand::Answer(answer));
                answered(&answers).map(|(_, thread)| thread)
            })
            .collect();

        let _ = release.send(());
        assert!(ran.iter().all(|thread| thread.is_some_and(|thread| thread != busy)), "ran on {ran:?}, held {busy:?}");
    }

    #[test]
    fn dropping_the_crew_runs_every_queued_piece_and_joins_its_threads() {
        // Catches a thread that ends as the crew drops with work still queued, in its own group or another's.
        let (answer, answers) = mpsc::channel();
        {
            let crew = crew(2, 1, 0);
            for _ in 0..64 {
                crew.submit(Errand::Answer(answer.clone()));
            }
        }

        assert_eq!(answers.try_iter().count(), 64);
    }

    #[test]
    fn bursts_handed_as_threads_spin_and_park_are_all_run() {
        // Catches a wake lost between a thread finding every queue empty and parking: a burst left queued with every
        // thread asleep never answers. With no spin every idle thread parks at once; with the crew's own, bursts land
        // as threads spin, as they give up, and as they park.
        for spin_nanos in [0, SPIN_NANOS] {
            let crew = crew(2, 2, spin_nanos);
            let mut ran = 0;
            for burst in 0..2_000 {
                let (answer, answers) = mpsc::channel();
                let size = burst % 7 + 1;
                for piece in 0..size {
                    let errand = Errand::Answer(answer.clone());
                    if piece % 2 == 0 {
                        crew.submit(errand);
                    } else {
                        crew.submit_near(GroupHint(burst % 2), errand);
                    }
                }
                ran += (0..size).filter_map(|_| answered(&answers)).count();
                let whole = ran == (0..=burst).map(|burst| burst % 7 + 1).sum::<usize>();
                if !whole {
                    break;
                }
            }

            assert_eq!(ran, (0..2_000).map(|burst| burst % 7 + 1).sum::<usize>(), "spin_nanos={spin_nanos}");
        }
    }

    #[test]
    fn work_handed_to_a_busy_group_is_taken_by_an_idle_one() {
        // Catches a thread that takes only from its own group's queue, so work waits on a busy group beside an idle
        // one, or a stolen piece run with the hint of the group it was handed to rather than the one it ran on.
        let crew = crew(2, 1, SPIN_NANOS);
        let ((busy, _), release) = hold(&crew);
        let idle = GroupHint(1 - busy.0);

        let (answer, answers) = mpsc::channel();
        crew.submit_near(busy, Errand::Answer(answer));
        let ran = answered(&answers).map(|(group, _)| group);

        let _ = release.send(());
        assert_eq!(ran, Some(idle));
    }

    #[test]
    fn work_handed_near_an_idle_group_runs_there() {
        // Catches a piece run with a hint other than its thread's group, as by the order the thread searched queues in.
        let crew = crew(2, 1, SPIN_NANOS);
        let ((busy, _), release) = hold(&crew);
        let idle = GroupHint(1 - busy.0);

        let (answer, answers) = mpsc::channel();
        crew.submit_near(idle, Errand::Answer(answer));
        let ran = answered(&answers).map(|(group, _)| group);

        let _ = release.send(());
        assert_eq!(ran, Some(idle));
        assert_eq!((crew.group_count(), crew.worker_count()), (2, 2));
    }
}
