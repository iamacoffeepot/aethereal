//! Deterministic tests for virtual-time fair scheduling and guarded elastic overflow (ADR-0072).

use super::super::fair::STALL_THRESHOLD_NANOS;
use super::super::{BlockingRunner, BlockingWork};
use crate::harness::Steps;
use crate::harness::{Bench, Harness, Unheard};
use crate::{Clock, Engine};
use aethereal_actor::{ActorRef, Beginning, BlockingTurn, Fault, Time, actor};
use aethereal_data::{Bound, Plain};
use core::time::Duration;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Blank config for test actors.
#[derive(Plain)]
#[kind(name = "aether.test.fair.blank")]
struct Blank;

/// Work request carrying an arbitrary tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.fair.work")]
struct DoWork {
    tag: u64,
}

/// Reply from a blocking worker echoing its tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.fair.done")]
struct WorkDone {
    tag: u64,
}

/// Heavy blocking actor kind.
#[derive(Bound)]
#[kind(name = "aether.test.fair.hog")]
struct Hog;

#[actor(key = u64, parent = FairBoss, blocking)]
impl Hog {
    fn begin(_: Blank) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn do_work(&mut self, work: DoWork, _: &mut BlockingTurn<'_, Self>) -> Result<WorkDone, Fault> {
        Ok(WorkDone { tag: work.tag })
    }
}

/// Nimble blocking actor kind.
#[derive(Bound)]
#[kind(name = "aether.test.fair.nimble")]
struct Nimble;

#[actor(key = u64, parent = FairBoss, blocking)]
impl Nimble {
    fn begin(_: Blank) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn do_work(&mut self, work: DoWork, _: &mut BlockingTurn<'_, Self>) -> Result<WorkDone, Fault> {
        Ok(WorkDone { tag: work.tag })
    }
}

/// Sync supervisor spawning two [`Hog`] and two [`Nimble`] blocking children.
#[derive(Bound)]
#[kind(name = "aether.test.fair.boss")]
struct FairBoss {
    hog_one: ActorRef<Hog>,
    hog_two: ActorRef<Hog>,
    nimble_one: ActorRef<Nimble>,
    nimble_two: ActorRef<Nimble>,
}

#[actor(spawns(Hog, Nimble))]
impl FairBoss {
    fn begin(_: Blank, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(hog_one) = turn.spawn(&1, Blank) else {
            return Err(Fault::new(&Blank)?);
        };
        let Ok(hog_two) = turn.spawn(&2, Blank) else {
            return Err(Fault::new(&Blank)?);
        };
        let Ok(nimble_one) = turn.spawn(&1, Blank) else {
            return Err(Fault::new(&Blank)?);
        };
        let Ok(nimble_two) = turn.spawn(&2, Blank) else {
            return Err(Fault::new(&Blank)?);
        };

        Ok(Self { hog_one, hog_two, nimble_one, nimble_two })
    }
}

/// Deterministic clock returning a test-controlled duration across two reads (`began`, `ended`).
struct StepClock {
    nanos: AtomicU64,
    step: u64,
}

impl StepClock {
    const fn new(elapsed_nanos: u64) -> Self {
        Self { nanos: AtomicU64::new(0), step: elapsed_nanos }
    }
}

impl Clock for StepClock {
    fn nanos(&self) -> u64 {
        self.nanos.fetch_add(self.step, Ordering::SeqCst)
    }
}

/// Controllable bounded blocking runner recording base vs overflow dispatches separately.
struct BoundedRunner {
    cap: usize,
    base: Mutex<VecDeque<BlockingWork>>,
    overflow: Mutex<VecDeque<BlockingWork>>,
}

impl BoundedRunner {
    fn new(cap: usize) -> Arc<Self> {
        Arc::new(Self { cap, base: Mutex::new(VecDeque::new()), overflow: Mutex::new(VecDeque::new()) })
    }

    fn pop_base(&self) -> Option<BlockingWork> {
        self.base.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
    }

    fn pop_overflow(&self) -> Option<BlockingWork> {
        self.overflow.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
    }

    fn counts(&self) -> (usize, usize) {
        let base = self.base.lock().unwrap_or_else(PoisonError::into_inner).len();
        let overflow = self.overflow.lock().unwrap_or_else(PoisonError::into_inner).len();
        (base, overflow)
    }
}

impl BlockingRunner for BoundedRunner {
    fn run(&self, work: BlockingWork, _: usize) {
        self.base.lock().unwrap_or_else(PoisonError::into_inner).push_back(work);
    }

    fn concurrency(&self) -> Option<usize> {
        Some(self.cap)
    }

    fn run_overflow(&self, work: BlockingWork, _: usize) {
        self.overflow.lock().unwrap_or_else(PoisonError::into_inner).push_back(work);
    }
}

/// The actors created by [`setup`].
struct Actors {
    hog_one: ActorRef<Hog>,
    hog_two: ActorRef<Hog>,
    nimble_one: ActorRef<Nimble>,
    nimble_two: ActorRef<Nimble>,
}

/// Harness with a [`FairBoss`] root and a bounded runner of concurrency `cap`.
fn setup(cap: usize) -> Result<(Harness<Bench>, Actors, Arc<BoundedRunner>), Unheard> {
    let runner = BoundedRunner::new(cap);
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 20, 0).ready();
    let runner_dyn: Arc<dyn BlockingRunner> = Arc::clone(&runner) as Arc<dyn BlockingRunner>;
    engine.set_blocking(runner_dyn);
    let mut harness = Harness::bare(engine)?;
    harness.add_root::<FairBoss>(&(), Blank)?;
    harness.settle();
    let boss = harness.root::<FairBoss>();
    let state = harness.state(boss)?;
    let actors = Actors {
        hog_one: state.hog_one,
        hog_two: state.hog_two,
        nimble_one: state.nimble_one,
        nimble_two: state.nimble_two,
    };

    Ok((harness, actors, runner))
}

#[test]
fn nimble_leapfrogs_hog_and_hog_reclaims_slot_once_vtime_catches_up() -> Result<(), Unheard> {
    // Catches FIFO dispatch where a heavy kind starves a nimble kind, and unfair priority where a hog starves once
    // the nimble kind has consumed equal virtual worker time.
    let (mut harness, actors, runner) = setup(1)?;

    // Hog runs one 100 ms turn (`vtime[Hog] = 100 ms`).
    let _ = harness.ask(actors.hog_one, &DoWork { tag: 1 })?;
    harness.settle();
    let Some(first) = runner.pop_base() else {
        panic!("hog_one dispatched to base");
    };
    assert!(first.path().as_str().contains("hog"));
    first.run_with_clock(0, &StepClock::new(100_000_000));
    harness.settle();

    // Queue hog_two (first) AND nimble_one + nimble_two simultaneously on a 1-slot runner.
    let _ = harness.ask(actors.hog_two, &DoWork { tag: 2 })?;
    let _ = harness.ask(actors.nimble_one, &DoWork { tag: 3 })?;
    let _ = harness.ask(actors.nimble_two, &DoWork { tag: 4 })?;
    harness.settle();

    // Nimble_one must leapfrog hog_two despite arriving after it (`vtime[Nimble] = 0 < 100 ms`).
    let Some(turn_one) = runner.pop_base() else {
        panic!("first waiting turn dispatched");
    };
    assert!(turn_one.path().as_str().contains("nimble"), "nimble must leapfrog hog, got {}", turn_one.path());
    turn_one.run_with_clock(0, &StepClock::new(60_000_000));
    harness.settle();

    // Still `vtime[Nimble] = 60 ms < 100 ms`, so nimble_two goes next.
    let Some(turn_two) = runner.pop_base() else {
        panic!("second waiting turn dispatched");
    };
    assert!(turn_two.path().as_str().contains("nimble"), "nimble_two still ahead of hog, got {}", turn_two.path());
    turn_two.run_with_clock(0, &StepClock::new(60_000_000));
    harness.settle();

    // Now `vtime[Nimble] = 120 ms > 100 ms`: hog_two reclaims the slot (zero starvation!).
    let Some(turn_three) = runner.pop_base() else {
        panic!("hog_two dispatched once nimble caught up");
    };
    assert!(turn_three.path().as_str().contains("hog"), "hog must reclaim slot, got {}", turn_three.path());
    turn_three.run_with_clock(0, &StepClock::new(1_000_000));
    harness.settle();

    Ok(())
}

#[test]
fn guarded_overflow_runs_locked_out_kind_without_oversubscribing_running_hog() -> Result<(), Unheard> {
    // Catches unguarded overflow spilling an already-running hog onto overflow threads, and missing overflow when a
    // locked-out kind arrives after base workers have stalled.
    let (mut harness, actors, runner) = setup(1)?;

    // Hog_one occupies the single base worker at t = 0 and stays in flight.
    let _ = harness.ask(actors.hog_one, &DoWork { tag: 1 })?;
    harness.settle();
    let Some(hog_one_work) = runner.pop_base() else {
        panic!("hog_one takes the base worker");
    };

    // Advance past STALL_THRESHOLD_NANOS (6 ms), then submit hog_two + nimble_one.
    harness.advance(Duration::from_millis(6));
    let _ = harness.ask(actors.hog_two, &DoWork { tag: 2 })?;
    let _ = harness.ask(actors.nimble_one, &DoWork { tag: 3 })?;
    harness.settle();

    // Guarded overflow MUST dispatch nimble_one (`in_flight == 0`) to overflow and MUST NOT spill hog_two (`in_flight == 1`).
    assert_eq!(runner.counts(), (0, 1), "only the locked-out nimble kind enters overflow");
    let Some(ovf) = runner.pop_overflow() else {
        panic!("nimble_one dispatched to overflow");
    };
    assert!(ovf.path().as_str().contains("nimble"), "overflow ran {}", ovf.path());

    // Finish both cleanly; hog_two moves onto the freed base worker once hog_one lands.
    ovf.run(0);
    hog_one_work.run(0);
    harness.settle();
    let Some(hog_two_work) = runner.pop_base() else {
        panic!("hog_two dispatched to freed base worker");
    };
    assert!(hog_two_work.path().as_str().contains("hog"));
    hog_two_work.run(0);
    harness.settle();

    Ok(())
}

#[test]
fn overflow_wake_alarm_triggers_guarded_overflow_once_stall_threshold_passes() -> Result<(), Unheard> {
    // Catches a locked-out kind arriving early (< 5 ms) getting stuck without a wake alarm when the engine idles.
    let (mut harness, actors, runner) = setup(1)?;

    let _ = harness.ask(actors.hog_one, &DoWork { tag: 1 })?;
    harness.settle();
    let Some(hog_one_work) = runner.pop_base() else {
        panic!("hog_one takes base worker");
    };
    let dispatched_at = harness.host().engine().now;

    // Nimble_one arrives only 1 ms later (< STALL_THRESHOLD_NANOS): not overflowed yet, alarm armed at dispatched_at + 5ms.
    harness.advance(Duration::from_millis(1));
    let _ = harness.ask(actors.nimble_one, &DoWork { tag: 2 })?;
    harness.settle();
    assert_eq!(runner.counts(), (0, 0), "no premature overflow before 5 ms");
    let expected_wake = Time::from_nanos(dispatched_at.nanos() + STALL_THRESHOLD_NANOS);
    assert_eq!(harness.host().engine().earliest_blocking(), Some(expected_wake));

    // Advancing to t = dispatched_at + 5 ms fires `expire_blocking(now)` and dispatches nimble_one to overflow.
    harness.advance(Duration::from_millis(4));
    harness.settle();
    assert_eq!(runner.counts(), (0, 1), "overflow triggers once stall threshold matures");
    let Some(ovf) = runner.pop_overflow() else {
        panic!("nimble_one overflowed at stall threshold");
    };
    ovf.run(0);
    hog_one_work.run(0);
    harness.settle();

    Ok(())
}
