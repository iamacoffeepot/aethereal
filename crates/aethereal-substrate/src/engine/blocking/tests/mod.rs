//! Blocking actors on the pumped harness: each turn runs apart when the test pumps it, on the test's thread, and is
//! folded into the step it lands in (ADR-0072).

mod blobs;
mod buffers;
mod fair;
mod resources;

use super::{BlockingRunner, BlockingWork, CancelToken};
use crate::Engine;
use crate::harness::{Asked, Bench, Harness, Steps, Unheard};
use aethereal_actor::{
    ActorRef, Answered, Beginning, BlockingTurn, Bytes, Cancels, Fault, InFlightBlocking, Time, Turn, Unanswered, actor,
};
use aethereal_data::{Bound, Plain};
use core::time::Duration;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// What a cruncher is asked: to sum the bytes of `blob`, then do what `then` says.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.crunch")]
struct Crunch {
    blob: Bytes,
    then: Then,
}

/// What a cruncher does once it has summed a blob, in the same turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Then {
    /// Nothing more: it answers.
    Answers,
    /// It tells its sink the sum, then answers.
    Tells,
    /// Its code panics.
    Panics,
    /// It fails with [`Failed`].
    Fails,
}

/// What a cruncher answers with: the sum, the time its turn read, and whether it had been asked to stop by then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking.crunched")]
struct Crunched {
    sum: u64,
    at: Time,
    cancelled: bool,
}

/// The reason a cruncher fails with.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.failed")]
struct Failed;

/// What a sink is told: a sum.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.summed")]
struct Summed {
    sum: u64,
}

/// What an actor of these tests is made from: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.blank")]
struct Blank;

/// What a cruncher is made from: the sink it tells.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.aimed")]
struct Aimed {
    sink: ActorRef<Sink>,
}

/// A blocking actor that sums the blobs it is asked to, one turn at a time, apart from the steps.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.cruncher")]
struct Cruncher {
    sink: ActorRef<Sink>,
}

#[actor(key = u64, parent = Boss, blocking)]
impl Cruncher {
    fn begin(aimed: Aimed) -> Result<Self, Fault> {
        Ok(Self { sink: aimed.sink })
    }

    #[request]
    fn crunch(&mut self, crunch: Crunch, turn: &mut BlockingTurn<'_, Self>) -> Result<Crunched, Fault> {
        let sum = turn.read(&crunch.blob).iter().map(|&byte| u64::from(byte)).sum();
        match crunch.then {
            Then::Answers => {}
            Then::Tells => {
                turn.to(self.sink).send(&Summed { sum })?;
            }
            Then::Panics => panic!("a blocking turn that panics"),
            Then::Fails => return Err(Fault::new(&Failed)?),
        }

        Ok(Crunched { sum, at: turn.now(), cancelled: turn.is_cancelled() })
    }
}

/// A blocking actor whose turns its type gives ten milliseconds.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.slowpoke")]
struct Slowpoke;

#[actor(blocking, deadline_millis = 10)]
impl Slowpoke {
    fn begin(_: Blank) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn crunch(&mut self, crunch: Crunch, turn: &mut BlockingTurn<'_, Self>) -> Result<Crunched, Fault> {
        let sum = turn.read(&crunch.blob).iter().map(|&byte| u64::from(byte)).sum();

        Ok(Crunched { sum, at: turn.now(), cancelled: turn.is_cancelled() })
    }
}

/// A sync actor that keeps every sum it is told.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.sink")]
struct Sink {
    heard: Vec<u64>,
}

#[actor(key = u64, parent = Boss)]
impl Sink {
    fn begin(_: Blank) -> Result<Self, Fault> {
        Ok(Self { heard: Vec::new() })
    }

    #[tell]
    fn summed(&mut self, summed: Summed) -> Result<(), Fault> {
        self.heard.push(summed.sum);

        Ok(())
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// Tells a sink to close.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.close")]
struct Close;

/// What a test tells the boss to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking.order")]
enum Order {
    /// Ask its cruncher to stop the turn it has in flight.
    Interrupt,
    /// Close its sink.
    CloseSink,
    /// Stand up a new sink under a new key, which may take the seat the old one left.
    NewSink,
}

/// The root of these tests: the parent of a cruncher and the sink it tells.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.boss")]
struct Boss {
    cruncher: ActorRef<Cruncher>,
    sink: ActorRef<Sink>,
    /// How many sinks it has stood up: the key of the next.
    sinks: u64,
}

#[actor(spawns(Cruncher, Sink))]
impl Boss {
    fn begin(_: Blank, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(sink) = turn.spawn(&0, Blank) else {
            return Err(Fault::new(&Blank)?);
        };
        let Ok(cruncher) = turn.spawn(&0, Aimed { sink }) else {
            return Err(Fault::new(&Blank)?);
        };

        Ok(Self { cruncher, sink, sinks: 1 })
    }

    #[tell]
    fn order(&mut self, order: Order, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match order {
            Order::Interrupt => turn.interrupt(self.cruncher)?,
            Order::CloseSink => {
                turn.to(self.sink).send(&Close)?;
            }
            Order::NewSink => {
                let Ok(sink) = turn.spawn(&self.sinks, Blank) else {
                    return Err(Fault::new(&Blank)?);
                };
                self.sink = sink;
                self.sinks += 1;
            }
        }

        Ok(())
    }
}

/// A root that is not the cruncher's parent, and asks it to stop all the same.
#[derive(Bound)]
#[kind(name = "aether.test.blocking.stranger")]
struct Stranger {
    cruncher: ActorRef<Cruncher>,
}

/// Tells a stranger to ask the cruncher to stop.
#[derive(Plain)]
#[kind(name = "aether.test.blocking.meddle")]
struct Meddle;

#[actor]
impl Stranger {
    fn begin(stranger: Self) -> Result<Self, Fault> {
        Ok(stranger)
    }

    #[tell]
    fn meddle(&mut self, _: Meddle, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.interrupt(self.cruncher)?;

        Ok(())
    }
}

/// What became of a crunch, as the test reads its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    Crunched(Crunched),
    No(Unanswered),
}

impl Heard {
    /// `answered`, kept.
    const fn of(answered: &Answered<Crunched>) -> Self {
        match answered {
            Answered::Yes(crunched) => Self::Crunched(*crunched),
            Answered::No(why) => Self::No(*why),
        }
    }
}

/// The bytes the tests' blobs hold, which sum to ten.
const BYTES: [u8; 4] = [1, 2, 3, 4];

/// What a cruncher answers for a blob of [`BYTES`] read at the start of the clock, not asked to stop.
const SUMMED: Heard = Heard::Crunched(Crunched { sum: 10, at: Time::ZERO, cancelled: false });

/// Each engine the tests run in: how many parts, and how many fused hops each part runs at most in a step.
const ENGINES: [(usize, usize); 2] = [(1, 64), (4, 0)];

/// A harness, with its boss and the boss's cruncher.
type Bossed = (Harness<Bench>, ActorRef<Boss>, ActorRef<Cruncher>);

/// A harness over an engine in `parts` parts running at most `hops` fused hops each, holding a boss with its cruncher
/// and sink stood up, at the start of its clock: the boss, and its cruncher.
fn bossing((parts, hops): (usize, usize)) -> Result<Bossed, Unheard> {
    let Some(parts) = NonZeroUsize::new(parts) else {
        panic!("an engine has parts");
    };
    let mut harness = Harness::bare(Engine::new(parts, 1024, 1 << 20, 1 << 20, hops).ready())?;
    harness.add_root::<Boss>(&(), Blank)?;
    harness.settle();
    let boss = harness.root::<Boss>();
    let cruncher = harness.state(boss)?.cruncher;

    Ok((harness, boss, cruncher))
}

/// Asks `cruncher` to crunch a new blob of [`BYTES`] and do what `then` says.
fn crunch(harness: &mut Harness<Bench>, cruncher: ActorRef<Cruncher>, then: Then) -> Result<Asked<Crunched>, Unheard> {
    let blob = harness.put(BYTES.to_vec())?;

    harness.ask(cruncher, &Crunch { blob, then })
}

/// What became of `asked`, once every blocking turn has run and been folded in.
fn heard(harness: &mut Harness<Bench>, asked: Asked<Crunched>) -> Result<Heard, Unheard> {
    harness.settle_blocking();

    harness.answer(asked).map(|answered| Heard::of(&answered))
}

/// Each blocking turn in flight.
fn in_flight(harness: &mut Harness<Bench>) -> Vec<InFlightBlocking> {
    harness.host().engine().blocking_in_flight()
}

#[test]
fn a_blocking_turn_reads_a_blob_pinned_across_its_flight_and_the_time_of_the_step_it_left_in() -> Result<(), Unheard> {
    // Catches a blob swept while only the turn in flight holds it, a turn that reads the live engine's time rather
    // than its step's, and a turn run inside the step that handed it its item.
    for engine in ENGINES {
        let (mut harness, _, cruncher) = bossing(engine)?;
        let asked = crunch(&mut harness, cruncher, Then::Answers)?;
        harness.settle();
        let away = harness.state(cruncher).is_err();
        harness.advance(Duration::from_millis(5));
        harness.settle();
        let still_away = in_flight(&mut harness).len();

        let heard = heard(&mut harness, asked)?;

        assert!(away, "{engine:?}: the actor is away from its seat while its turn is in flight");
        assert_eq!(still_away, 1, "{engine:?}: steps go on while its turn waits for the crew");
        assert_eq!(heard, SUMMED, "{engine:?}: it read the blob, and the time of the step its item came in");
        assert!(harness.state(cruncher).is_ok(), "{engine:?}: it is home again once its turn is folded in");
    }

    Ok(())
}

#[test]
fn mail_a_blocking_turn_sends_reaches_a_live_actor_and_never_one_seated_where_its_target_ended() -> Result<(), Unheard>
{
    // Catches a blocking turn's mail lost on its way in, and mail to an actor that ended while the turn was in flight
    // handed to the one seated where it sat.
    // In one part, the new sink takes the seat the old one left.
    for engine in [(1, 0), (1, 64)] {
        let (mut harness, boss, cruncher) = bossing(engine)?;
        let told = crunch(&mut harness, cruncher, Then::Tells)?;
        let first = heard(&mut harness, told)?;
        let old_sink = harness.state(boss)?.sink;
        let reached = harness.state(old_sink)?.heard.clone();

        let stale = crunch(&mut harness, cruncher, Then::Tells)?;
        harness.settle();
        harness.tell(boss, &Order::CloseSink)?;
        harness.settle();
        harness.tell(boss, &Order::NewSink)?;
        harness.settle();
        let second = heard(&mut harness, stale)?;
        let new_sink = harness.state(boss)?.sink;
        let misdelivered = harness.state(new_sink)?.heard.clone();

        assert_eq!((first, reached), (SUMMED, vec![10]), "{engine:?}: the live sink is told the sum");
        assert_eq!(new_sink.seated().seat, old_sink.seated().seat, "{engine:?}: the new sink took the old one's seat");
        assert_eq!(second, SUMMED, "{engine:?}: the turn whose target ended still answers");
        assert_eq!(misdelivered, Vec::<u64>::new(), "{engine:?}: the sink stood up in its place is never told");
    }

    Ok(())
}

#[test]
fn only_its_parent_asking_it_to_stop_cancels_a_blocking_turn_in_flight() -> Result<(), Unheard> {
    // Catches an interrupt any actor may send, a parent's interrupt failing to poison-pill the blocking child,
    // an interrupted turn still committing outgoing mail, or queued asks left unanswered.
    for engine in ENGINES {
        let (mut harness, boss, cruncher) = bossing(engine)?;
        let sink = harness.state(boss)?.sink;
        harness.add_root::<Stranger>(&(), Stranger { cruncher })?;
        harness.settle();
        let stranger = harness.root::<Stranger>();
        let asked = crunch(&mut harness, cruncher, Then::Tells)?;
        harness.settle();
        let queued = crunch(&mut harness, cruncher, Then::Answers)?;
        harness.settle();

        harness.tell(stranger, &Meddle)?;
        harness.settle();
        let meddled: Vec<bool> = in_flight(&mut harness).iter().map(|flight| flight.cancelled).collect();
        harness.tell(boss, &Order::Interrupt)?;
        harness.settle();
        let unwinding: Vec<bool> = in_flight(&mut harness).iter().map(|flight| flight.cancelled).collect();
        let ended_before_unwind = harness.state(cruncher).is_err();
        let first = harness.answer(asked).map(|answered| Heard::of(&answered))?;
        let second = harness.answer(queued).map(|answered| Heard::of(&answered))?;
        harness.settle_blocking();
        let drained = in_flight(&mut harness);

        assert_eq!(meddled, [false], "{engine:?}: a stranger's interrupt is dropped");
        assert_eq!(unwinding, [true], "{engine:?}: its parent's interrupt marks the unwinding flight cancelled");
        assert!(ended_before_unwind, "{engine:?}: its parent's interrupt ends the child immediately");
        let ended = Heard::No(Unanswered::Ended);
        assert_eq!((first, second), (ended, ended), "{engine:?}: in-flight and queued asks are answered ended");
        assert_eq!(drained, [], "{engine:?}: the orphaned flight clears once its worker unwinds");
        assert_eq!(
            harness.state(sink)?.heard,
            Vec::<u64>::new(),
            "{engine:?}: an interrupted turn commits no outgoing mail"
        );
    }

    Ok(())
}

#[test]
fn interrupting_an_idle_blocking_child_ends_it_immediately() -> Result<(), Unheard> {
    // Catches `Own::Interrupt` ignoring an idle (`State::Home`) blocking child instead of ending it cleanly.
    for engine in ENGINES {
        let (mut harness, boss, cruncher) = bossing(engine)?;
        assert!(harness.state(cruncher).is_ok(), "{engine:?}: child begins live and idle");

        harness.tell(boss, &Order::Interrupt)?;
        harness.settle();

        assert!(harness.state(cruncher).is_err(), "{engine:?}: idle child ended on parent interrupt");
    }

    Ok(())
}

#[test]
fn a_blocking_turn_that_panics_or_fails_ends_its_actor_and_every_request_it_holds_is_answered_ended()
-> Result<(), Unheard> {
    // Catches torn state kept after a panic, a fault that leaves the actor running, and a request queued behind the
    // turn, or the turn's own, left unanswered for good.
    for engine in ENGINES {
        for then in [Then::Panics, Then::Fails] {
            let (mut harness, _, cruncher) = bossing(engine)?;
            let ending = crunch(&mut harness, cruncher, then)?;
            let queued = crunch(&mut harness, cruncher, Then::Answers)?;
            harness.settle_blocking();

            let heard = (
                harness.answer(ending).map(|answered| Heard::of(&answered))?,
                harness.answer(queued).map(|answered| Heard::of(&answered))?,
            );

            let ended = Heard::No(Unanswered::Ended);
            assert_eq!(heard, (ended, ended), "{engine:?} {then:?}: both are answered as the actor ended");
            assert!(harness.state(cruncher).is_err(), "{engine:?} {then:?}: the actor has ended");
        }
    }

    Ok(())
}

#[test]
fn a_blocking_turn_past_its_deadline_ends_its_actor_at_that_step_and_not_before() -> Result<(), Unheard> {
    // Catches a deadline never kept, one kept early, a waiting asker left unanswered while the turn never returns,
    // and a turn that comes back after its actor ended taken back in.
    let mut harness = Harness::bare(Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 20, 0).ready())?;
    harness.add_root::<Slowpoke>(&(), Blank)?;
    harness.settle();
    let slowpoke = harness.root::<Slowpoke>();
    let blob = harness.put(BYTES.to_vec())?;
    let asked = harness.ask(slowpoke, &Crunch { blob, then: Then::Answers })?;
    harness.settle();

    harness.advance(Duration::from_nanos(9_999_999));
    harness.settle();
    let before: Vec<(Option<Time>, bool)> =
        in_flight(&mut harness).iter().map(|flight| (flight.deadline, flight.cancelled)).collect();
    harness.advance(Duration::from_nanos(1));
    harness.settle();
    let after = in_flight(&mut harness);
    let heard = harness.answer(asked).map(|answered| Heard::of(&answered))?;
    harness.settle_blocking();

    assert_eq!(
        before,
        [(Some(Time::from_nanos(10_000_000)), false)],
        "a nanosecond before its deadline it is still in flight"
    );
    assert_eq!(after, [], "at its deadline it is no longer");
    assert_eq!(heard, Heard::No(Unanswered::Ended), "its asker is told the actor ended");
    assert!(harness.state(slowpoke).is_err(), "the turn that came back late is dropped, its actor ended");

    Ok(())
}

#[test]
fn a_blocking_actor_queues_at_most_its_inbox_behind_its_turn_and_answers_the_rest_unreplied() -> Result<(), Unheard> {
    // Catches an unbounded queue behind a stuck turn, an item past it left unanswered, and items queued out of order.
    let (mut harness, _, cruncher) = bossing((1, 0))?;
    let mut asked = Vec::new();
    for _ in 0..super::MOST_BLOCKING_INBOX + 2 {
        asked.push(crunch(&mut harness, cruncher, Then::Answers)?);
    }
    harness.settle();
    let depth: Vec<usize> = in_flight(&mut harness).iter().map(|flight| flight.inbox_depth).collect();
    harness.settle_blocking();

    let heard: Vec<Heard> = harness.answers(asked)?.into_iter().map(|answered| Heard::of(&answered)).collect();

    let mut expected = vec![SUMMED; super::MOST_BLOCKING_INBOX + 1];
    expected.push(Heard::No(Unanswered::Unreplied));
    assert_eq!(depth, [super::MOST_BLOCKING_INBOX], "the inbox fills to its bound");
    assert_eq!(heard, expected, "the one in flight and each queued is answered, the one past them unreplied");

    Ok(())
}

#[test]
fn the_engine_shows_a_blocking_turn_in_flight_and_the_asker_waiting_on_it_until_it_lands() -> Result<(), Unheard> {
    // Catches a turn in flight the engine does not show, a request a blocking actor holds missing from who waits on
    // whom, and either kept once the turn has landed.
    let (mut harness, _, cruncher) = bossing((1, 0))?;
    let asked = crunch(&mut harness, cruncher, Then::Answers)?;
    harness.settle();
    harness.advance(Duration::from_millis(3));
    harness.settle();
    let flights = in_flight(&mut harness);
    let edges = harness.host().engine().waiting_asks();

    let heard = heard(&mut harness, asked)?;
    let landed = (in_flight(&mut harness), harness.host().engine().waiting_asks());

    let Some(path) = harness.host().engine().table().name(cruncher.seated().id) else {
        panic!("the cruncher is in the table");
    };
    let flight = InFlightBlocking {
        actor: path.clone(),
        seat: cruncher.seated(),
        started_at: Time::ZERO,
        elapsed_nanos: 3_000_000,
        deadline: None,
        inbox_depth: 0,
        cancelled: false,
    };
    let held: Vec<_> = edges.iter().map(|edge| (edge.target.clone(), edge.held_by)).collect();
    assert_eq!(flights, [flight], "its turn is in flight, three milliseconds in");
    assert_eq!(held, [(path, cruncher.seated())], "its asker waits on it, which holds the request");
    assert_eq!(heard, SUMMED);
    assert_eq!(landed, (Vec::new(), Vec::new()), "once it has landed, neither is shown");

    Ok(())
}

/// A runner that runs each turn at once, as a thread of the crew's group [`GROUP`] would, and keeps the group each turn
/// was handed to. The seam is the subject here: the group a turn is handed to shows nowhere a turn or the engine's
/// records reach, so the fake keeps it, behind the lock its `Sync` seam needs.
struct Grouped {
    handed: Mutex<Vec<usize>>,
}

/// The group a [`Grouped`] runner runs every turn on.
const GROUP: usize = 7;

impl BlockingRunner for Grouped {
    fn run(&self, work: BlockingWork, near: usize) {
        self.handed.lock().unwrap_or_else(PoisonError::into_inner).push(near);
        work.run(GROUP);
    }
}

#[test]
fn a_blocking_actor_s_next_turn_is_handed_to_the_cache_group_its_last_ran_on() -> Result<(), Unheard> {
    // Catches the group a turn ran on dropped on its way back, so every turn is handed round the groups and reads
    // what its last left in another cache.
    let (mut harness, _, cruncher) = bossing((1, 0))?;
    let grouped = Arc::new(Grouped { handed: Mutex::new(Vec::new()) });
    harness.host().engine().set_blocking(Arc::clone(&grouped) as Arc<dyn BlockingRunner>);
    let first = crunch(&mut harness, cruncher, Then::Answers)?;
    let queued = crunch(&mut harness, cruncher, Then::Answers)?;
    let (first, queued) = harness.answers((first, queued))?;
    let later = crunch(&mut harness, cruncher, Then::Answers)?;
    let later = harness.answer(later)?;

    let handed = grouped.handed.lock().unwrap_or_else(PoisonError::into_inner).clone();

    let heard = [first, queued, later].map(|answered| Heard::of(&answered));
    assert_eq!(heard, [SUMMED; 3], "every turn ran");
    assert_eq!(handed, [0, GROUP, GROUP], "the first goes anywhere, each after it where the last ran");

    Ok(())
}

/// How many times each of a token's hooks ran, by the order they were registered in: the hook seam is the subject, and
/// nothing a turn records or answers shows whether a host's stop ran, so the hooks report it themselves, each through
/// an atomic it alone adds to.
fn hooked(token: &CancelToken, count: usize) -> Vec<Arc<AtomicUsize>> {
    (0..count)
        .map(|_| {
            let ran = Arc::new(AtomicUsize::new(0));
            let adds = Arc::clone(&ran);
            Cancels::on_cancel(
                token,
                Box::new(move || {
                    adds.fetch_add(1, Ordering::SeqCst);
                }),
            );
            ran
        })
        .collect()
}

/// How many times each of `hooks` ran.
fn runs(hooks: &[Arc<AtomicUsize>]) -> Vec<usize> {
    hooks.iter().map(|ran| ran.load(Ordering::SeqCst)).collect()
}

#[test]
fn a_host_s_stop_registered_with_a_token_runs_once_as_it_is_set_or_at_once_once_it_is() {
    // Catches a stop a guest's host registers after the turn was asked to stop, which a token that only runs hooks as
    // it is set would never run, so the guest spins on; one run again as the token is set twice; and a hook replaced
    // by a later one still run, so a canceller of a turn that ended traps the next.
    let token = CancelToken::new();
    let before = hooked(&token, 2);
    let asked_before = Cancels::is_cancelled(&token);

    token.cancel();
    token.cancel();
    let after = hooked(&token, 1);

    assert!(!asked_before, "nothing asked it to stop before it was set");
    assert!(Cancels::is_cancelled(&token), "it reads as asked once set");
    assert_eq!((runs(&before), runs(&after)), (vec![0, 1], vec![1]), "the last hook before it ran once, and one after");
}
