//! Jobs run on the native host's threads for computing.

use super::*;
use crate::Monotonic;
use crate::waiting::{self, BUDGET};
use aethereal_actor::{
    ActorRef, Answered, Beginning, BlockingTurn, Fault, Job, Runner, Running, Seated, Services, Sleep, Slept, Spawn,
    Time, Turn, Unanswered, WallTime, actor,
};
use aethereal_data::{ActorId, Bound, Plain};
use aethereal_substrate::harness::{Harness, Steps, Turned, Unheard};
use aethereal_substrate::{Clock, Engine};
use std::future;
use std::hint;
use std::thread;
use std::time::Duration;

/// A job that says whether it ran on one of the host's threads for jobs.
#[derive(Plain)]
#[kind(name = "aether.test.where")]
struct Where {
    at: u64,
}

/// What a job that says where it ran answers with.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ran")]
struct Ran {
    at: u64,
    on_a_job_thread: bool,
}

impl Job for Where {
    type Done = Ran;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, _: &mut Running) -> Result<Ran, Fault> {
        let on_a_job_thread = thread::current().name().is_some_and(|name| name.starts_with("aethereal-job-"));

        Ok(Ran { at: self.at, on_a_job_thread })
    }
}

/// What an asker keeps: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.nothing")]
struct Nothing;

/// An actor that runs three jobs as it begins: the test reads each answer from the turn it was handed.
#[derive(Bound)]
#[kind(name = "aether.test.asker")]
struct Asker;

#[actor]
impl Asker {
    fn begin(_: Nothing, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        for at in 0..3 {
            turn.run(&Where { at }, &Nothing)?;
        }

        Ok(Self)
    }

    #[answer]
    fn ran(&mut self, _: (Answered<Ran>, Nothing)) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
fn each_job_runs_on_a_thread_of_its_own_and_those_past_its_threads_wait_their_turn() -> Result<(), Unheard> {
    // Catches a job run on the engine's thread, one never answered, and one past what the threads let be in flight
    // left waiting for good. One thread runs three jobs, so two wait in the engine. Dropping the runners stops their
    // thread, or this never returns.
    let one = NonZeroUsize::MIN;
    let runners = Arc::new(Runners::new(one, Arc::new(Services::none())));
    let mut engine = Engine::new(one, 1024, 0, 1 << 20, 0).with_jobs(Arc::clone(&runners) as Arc<dyn Jobs>).ready();
    engine.record_turns();
    let Ok(_) = engine.add_root::<Asker>(&(), Nothing) else {
        panic!("the asker begins");
    };
    let clock = Monotonic::new();
    let mut turned = Vec::new();

    waiting::until(BUDGET, || {
        engine.bring();
        while !engine.is_idle() {
            engine.step(Time::ZERO, WallTime::ZERO, &clock);
        }
        turned.extend(engine.take_turned());
        turned.len() == 3
    });
    drop(engine);
    drop(runners);

    let mut ran = turned.iter().map(Turned::read).collect::<Result<Vec<Ran>, Unheard>>()?;
    ran.sort_by_key(|ran| ran.at);
    let on_job_threads = [0, 1, 2].map(|at| Ran { at, on_a_job_thread: true });
    assert_eq!(ran, on_job_threads);

    Ok(())
}

/// A job that waits for good, until it is dropped: its runner then drops where it was to answer too, which the engine
/// counts in flight until it goes.
#[derive(Plain)]
#[kind(name = "aether.test.forever")]
struct Forever;

impl Job for Forever {
    type Done = Ran;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, _: &mut Running) -> Result<Ran, Fault> {
        future::pending::<()>().await;

        Ok(Ran { at: 0, on_a_job_thread: true })
    }
}

/// What a sleeper keeps of each sleep: which it is, the time it sleeps until, and the job it gives up on.
#[derive(Bound)]
#[kind(name = "aether.test.woke")]
struct Woke {
    order: u64,
    until: Time,
    on: JobId,
}

/// What became of a sleeper's jobs, as it keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Did {
    /// The sleep `order` woke it, at a time past its own or not.
    Woke { order: u64, after_its_time: bool },
    /// A sleep went unanswered.
    NeverWoke(Unanswered),
    /// The job that waits for good was answered.
    Finished,
}

/// An actor that runs a job that waits for good and two sleeps as it begins, the later run first, and gives up on the
/// job once the later sleep wakes.
#[derive(Bound)]
#[kind(name = "aether.test.sleeper")]
struct Sleeper {
    /// What became of its jobs, in order: only it reads the time a sleep woke it at.
    did: Vec<Did>,
}

#[actor]
impl Sleeper {
    fn begin(_: Nothing, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let on = turn.run(&Forever, &Nothing)?;
        for (order, millis) in [(2, 30), (1, 10)] {
            let until = turn.now() + Duration::from_millis(millis);
            turn.run(&Sleep { until }, &Woke { order, until, on })?;
        }

        Ok(Self { did: Vec::new() })
    }

    #[answer]
    fn ran(&mut self, _: (Answered<Ran>, Nothing)) -> Result<(), Fault> {
        self.did.push(Did::Finished);

        Ok(())
    }

    #[answer]
    fn slept(&mut self, (done, woke): (Answered<Slept>, Woke), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let did = match done {
            Answered::Yes(Slept) => Did::Woke { order: woke.order, after_its_time: turn.now() >= woke.until },
            Answered::No(why) => Did::NeverWoke(why),
        };
        self.did.push(did);
        if woke.order == 2 {
            turn.cancel(woke.on);
        }

        Ok(())
    }
}

/// The seat of the actor `id` names in `engine`.
fn seated(engine: &Engine, id: ActorId) -> Seated {
    let Some(seat) = engine.table().seat(id) else {
        panic!("the actor is seated");
    };

    Seated { id, seat }
}

#[test]
fn a_sleep_wakes_once_its_time_has_come_and_a_job_given_up_on_is_dropped() {
    // Catches a sleep answered before its time, or never; two sleeps answered out of the order of their times; a
    // timer on another clock than the steps' time; and a job that waits, cancelled, left running. The job that waits
    // for good is given up on once the later sleep wakes.
    let runners = Arc::new(Runners::new(NonZeroUsize::MIN, Arc::new(Services::none())));
    let one = NonZeroUsize::MIN;
    let mut engine = Engine::new(one, 1024, 0, 1 << 20, 0).with_jobs(Arc::clone(&runners) as Arc<dyn Jobs>).ready();
    let clock = Monotonic::new();
    let now = || Time::from_nanos(clock.nanos());
    // The root begins at the time of the last step.
    engine.step(now(), WallTime::ZERO, &clock);
    let Ok(sleeper) = engine.add_root::<Sleeper>(&(), Nothing) else {
        panic!("the sleeper begins");
    };
    let sleeper = seated(&engine, sleeper);
    let mut did = Vec::new();

    let mut in_flight = 0;
    waiting::until(BUDGET, || {
        engine.bring();
        while !engine.is_idle() {
            engine.step(now(), WallTime::ZERO, &clock);
        }
        did = engine.state::<Sleeper>(sleeper).map(|state| state.did.clone()).unwrap_or_default();
        in_flight = engine.jobs_in_flight();
        did.len() == 2 && in_flight == 0
    });
    drop(engine);
    drop(runners);

    assert_eq!(did, [Did::Woke { order: 1, after_its_time: true }, Did::Woke { order: 2, after_its_time: true }]);
    assert_eq!(in_flight, 0, "the job given up on is dropped, with where it was to answer");
}

/// How many start-and-stop rounds `Stopper` runs.
#[derive(Plain)]
#[kind(name = "aether.test.rounds")]
struct Rounds {
    count: u64,
}

/// Ask `Stopper` to cancel the job it just started.
#[derive(Plain)]
#[kind(name = "aether.test.stop_now")]
struct StopNow;

/// An actor that starts a waiting job and cancels it in the next turn, `left` times in a row, so start and stop hit
/// the waiting runner back to back.
#[derive(Bound)]
#[kind(name = "aether.test.stopper")]
struct Stopper {
    on: JobId,
    left: u64,
    answered: u64,
}

#[actor]
impl Stopper {
    fn begin(Rounds { count }: Rounds, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let on = turn.run(&Forever, &Nothing)?;
        turn.to(turn.me()).send(&StopNow)?;

        Ok(Self { on, left: count.saturating_sub(1), answered: 0 })
    }

    #[tell]
    fn stop_now(&mut self, _: StopNow, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.cancel(self.on);
        if self.left > 0 {
            self.left -= 1;
            self.on = turn.run(&Forever, &Nothing)?;
            turn.to(turn.me()).send(&StopNow)?;
        }

        Ok(())
    }

    #[answer]
    fn ran(&mut self, _: (Answered<Ran>, Nothing)) -> Result<(), Fault> {
        self.answered += 1;

        Ok(())
    }
}

#[test]
fn a_job_stopped_right_after_it_is_handed_out_is_dropped_and_never_answers() {
    // Catches starts and stops arriving on separate queues where a stop can run before its start, leaving a cancelled
    // job held for good with its pins and lent buffers.
    let runners = Arc::new(Runners::new(NonZeroUsize::MIN, Arc::new(Services::none())));
    let one = NonZeroUsize::MIN;
    let mut engine = Engine::new(one, 1024, 0, 1 << 20, 0).with_jobs(Arc::clone(&runners) as Arc<dyn Jobs>).ready();
    let clock = Monotonic::new();
    let Ok(stopper) = engine.add_root::<Stopper>(&(), Rounds { count: 256 }) else {
        panic!("the stopper begins");
    };
    let stopper = seated(&engine, stopper);

    let mut left = u64::MAX;
    let mut answered = 0;
    let mut in_flight = usize::MAX;
    waiting::until(BUDGET, || {
        engine.bring();
        while !engine.is_idle() {
            engine.step(Time::ZERO, WallTime::ZERO, &clock);
        }
        if let Some(state) = engine.state::<Stopper>(stopper) {
            left = state.left;
            answered = state.answered;
        }
        in_flight = engine.jobs_in_flight();
        left == 0 && in_flight == 0
    });
    drop(engine);
    drop(runners);

    assert_eq!(left, 0, "every start-and-stop round ran");
    assert_eq!(in_flight, 0, "no cancelled job stays held in the waiting runner");
    assert_eq!(answered, 0, "no cancelled job answers");
}

/// What a spinner is asked: to spin until its parent asks it to stop.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.spin")]
struct Spin;

/// What a spinner answers with: whether it was asked to stop, and whether it ran on one of the crew's threads.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking.spun")]
struct Spun {
    cancelled: bool,
    on_the_crew: bool,
}

/// A blocking actor whose turn runs until its parent asks it to stop: it can come back only if it runs beside the
/// steps, which carry the ask to it.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.spinner")]
struct Spinner;

/// Asks a spinner whether it runs on the host's job crew thread.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.probe")]
struct Probe;

#[actor(parent = Foreman, blocking)]
impl Spinner {
    fn begin(_: Spinner) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Spun, Fault> {
        let on_the_crew = thread::current().name().is_some_and(|name| name.starts_with("aethereal-job-"));

        Ok(Spun { cancelled: false, on_the_crew })
    }

    #[request]
    fn spin(&mut self, _: Spin, turn: &mut BlockingTurn<'_, Self>) -> Result<Spun, Fault> {
        while !turn.is_cancelled() {
            hint::spin_loop();
        }

        Ok(Spun { cancelled: true, on_the_crew: true })
    }
}

/// What a foreman is asked: how many orders it has taken, which a sync actor answers while its spinner spins.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.tally")]
struct Tally;

/// How many orders a foreman has taken.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking.tallied")]
struct Tallied {
    stops: u64,
}

/// Tells a foreman to ask its spinner to stop.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.stop")]
struct Stop;

/// The sync parent of a spinner.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.foreman")]
struct Foreman {
    spinner: ActorRef<Spinner>,
    stops: u64,
}

#[actor(spawns(Spinner))]
impl Foreman {
    fn begin(_: Spin, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(spinner) = Spawn::spawn(turn, &(), Spinner) else {
            return Err(Fault::new(&Spin)?);
        };

        Ok(Self { spinner, stops: 0 })
    }

    #[request]
    fn tally(&mut self, _: Tally) -> Result<Tallied, Fault> {
        Ok(Tallied { stops: self.stops })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.interrupt(self.spinner)?;
        self.stops += 1;

        Ok(())
    }
}

#[test]
fn a_blocking_turn_runs_on_the_job_crew_beside_the_steps_until_its_parent_stops_it() -> Result<(), Unheard> {
    // Catches a blocking turn run on the stepping thread, which would hold up the steps that carry the ask to stop it
    // for good, one run anywhere but the crew, and an interrupt that never reaches a turn already running.
    let one = NonZeroUsize::MIN;
    let mut engine = Engine::new(one, 1024, 1 << 20, 1 << 20, 0).ready();
    Runners::new(one, Arc::new(Services::none())).run_for(&mut engine);
    let mut harness = Harness::over(crate::Headless::new(engine, one))?;
    harness.add_root::<Foreman>(&(), Spin)?;
    let foreman = harness.root::<Foreman>();
    let spinner = harness.state(foreman)?.spinner;
    let probed = harness.ask(spinner, &Probe)?;
    assert_eq!(harness.answer(probed)?, Answered::Yes(Spun { cancelled: false, on_the_crew: true }));

    let spun = harness.ask(spinner, &Spin)?;
    harness.wait_until(|harness| Ok(Steps::engine(harness.host()).blocking_in_flight().first().map(|_| ())))?;

    let tallied = harness.ask(foreman, &Tally)?;
    let while_spinning = harness.answer(tallied)?;
    harness.tell(foreman, &Stop)?;
    let stopped = harness.answer(spun)?;

    assert_eq!(while_spinning, Answered::Yes(Tallied { stops: 0 }), "the steps go on while it spins");
    assert!(matches!(stopped, Answered::No(Unanswered::Ended)), "its parent's interrupt ended the spinner cleanly");

    Ok(())
}

#[test]
fn beside_configured_honours_default_cap_and_explicit_blocking_worker_count() {
    // Catches Runners::beside_configured ignoring an explicit blocking_workers count or exceeding MOST_BESIDE_THREADS
    // when using the automatic default.
    let services = Arc::new(Services::none());
    let poller = Arc::new(Poller::new());
    let step_workers = NonZeroUsize::new(2).expect("2 is non-zero");

    let automatic =
        Runners::beside_configured(step_workers, None, Arc::clone(&services), Arc::clone(&poller), MIN_JOB_STACK_BYTES);
    let custom_count = NonZeroUsize::new(5).expect("5 is non-zero");
    let custom = Runners::beside_configured(step_workers, Some(custom_count), services, poller, MIN_JOB_STACK_BYTES);

    assert!((1..=MOST_BESIDE_THREADS).contains(&automatic.worker_count()));
    assert_eq!(custom.worker_count(), 5);
}
