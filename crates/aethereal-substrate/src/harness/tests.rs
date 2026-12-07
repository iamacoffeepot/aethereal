//! The outside asked of, asking, and hearing, over a bare engine (ADR-0036).

use super::{Budget, Harness, Ran, Unheard};
use crate::Engine;
use aethereal_actor::{Answered, Bytes, Fault, Later, ProtocolRef, Turn, Unanswered, WallTime, actor, protocol};
use aethereal_data::{Bound, DecodeError, Plain};
use std::num::NonZeroUsize;

#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.outside.ping")]
struct Ping(u32);

#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.outside.pong")]
struct Pong(u32);

#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.outside.note")]
struct Note(u32);

#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.outside.silence")]
struct Silence;

/// A request for the wall time the answering turn reads.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.outside.ask_wall_time")]
struct AskWallTime;

/// The wall time a turn read, in milliseconds since the Unix epoch.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.outside.wall_millis")]
struct WallMillis(u64);

/// What the relay asks and tells: the outside, as it takes every kind.
#[protocol(Ping(answers = Pong), Note)]
struct Listening;

/// A root that doubles what it is asked, holds a silence and lets go of it unanswered, and answers the wall time its
/// turn reads.
#[derive(Plain)]
#[kind(name = "aether.test.outside.doubler")]
struct Doubler;

#[actor]
impl Doubler {
    fn begin(doubler: Self) -> Result<Self, Fault> {
        Ok(doubler)
    }

    #[request]
    fn ping(&mut self, Ping(value): Ping) -> Result<Pong, Fault> {
        Ok(Pong(value * 2))
    }

    #[request]
    fn silence(&mut self, _: Silence, turn: &mut Turn<'_, Self>) -> Result<Later<Pong>, Fault> {
        let (held, later) = turn.hold();
        drop(held);

        Ok(later)
    }

    #[request]
    fn ask_wall_time(&mut self, _: AskWallTime, turn: &mut Turn<'_, Self>) -> Result<WallMillis, Fault> {
        Ok(WallMillis(turn.wall_time().millis()))
    }
}

/// The config of a [`Relay`]: where it reports.
#[derive(Bound)]
#[kind(name = "aether.test.outside.relay_config")]
struct Report {
    to: ProtocolRef<Listening>,
}

/// What a relay keeps for a request it asks: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.outside.waiting")]
struct Waiting;

/// A root that notes what it is told, and asks the outside what it is told to.
#[derive(Bound)]
#[kind(name = "aether.test.outside.relay")]
struct Relay {
    report: ProtocolRef<Listening>,
}

#[actor]
impl Relay {
    fn begin(report: Report) -> Result<Self, Fault> {
        Ok(Self { report: report.to })
    }

    #[tell]
    fn note(&mut self, note: Note, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(turn.to(self.report).send(&note).map(|_| ())?)
    }

    #[tell]
    fn ping(&mut self, ping: Ping, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(turn.to(self.report).ask(&ping, &Waiting).map(|_| ())?)
    }

    #[answer]
    fn pong(&mut self, (answered, _): (Answered<Pong>, Waiting), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let note = match answered {
            Answered::Yes(Pong(value)) => Note(value),
            Answered::No(_) => Note(0),
        };

        Ok(turn.to(self.report).send(&note).map(|_| ())?)
    }
}

/// A harness over a one-part engine holding a [`Doubler`].
fn harness() -> Harness<super::Bench> {
    harness_of(NonZeroUsize::MIN, 0)
}

/// A harness over an engine of `parts` parts that fuses `hops` hops, holding a [`Doubler`].
fn harness_of(parts: NonZeroUsize, hops: usize) -> Harness<super::Bench> {
    let Ok(setup) = Engine::new(parts, 1024, 1 << 20, 1 << 20, hops).add_root::<Doubler>(&(), Doubler) else {
        panic!("the doubler is made");
    };

    Harness::bare(setup.ready()).expect("the outside is seated")
}

#[test]
fn an_answer_comes_back_typed() -> Result<(), Unheard> {
    let mut harness = harness();
    let doubler = harness.root::<Doubler>();

    let asked = harness.ask(doubler, &Ping(21))?;

    assert_eq!(harness.answer(asked), Ok(Answered::Yes(Pong(42))));
    assert_eq!(harness.rest(), Vec::new());

    Ok(())
}

#[test]
fn each_step_carries_the_wall_time_last_set() -> Result<(), Unheard> {
    // Catches a bench that steps at a wall time other than the one the test set: the epoch, its first, or one read
    // from the machine's own wall clock.
    let mut harness = harness();
    let doubler = harness.root::<Doubler>();

    harness.set_wall_time(WallTime::from_millis(1_700_000_000_123));
    let first = harness.ask(doubler, &AskWallTime)?;
    assert_eq!(harness.answer(first), Ok(Answered::Yes(WallMillis(1_700_000_000_123))));
    harness.set_wall_time(WallTime::from_millis(1_800_000_000_456));
    let second = harness.ask(doubler, &AskWallTime)?;
    assert_eq!(harness.answer(second), Ok(Answered::Yes(WallMillis(1_800_000_000_456))));

    Ok(())
}

#[test]
fn two_requests_are_read_in_either_order() -> Result<(), Unheard> {
    let mut harness = harness();
    let doubler = harness.root::<Doubler>();

    let first = harness.ask(doubler, &Ping(1))?;
    let second = harness.ask(doubler, &Ping(2))?;

    assert_eq!(harness.answer(second), Ok(Answered::Yes(Pong(4))));
    assert_eq!(harness.answer(first), Ok(Answered::Yes(Pong(2))));

    Ok(())
}

#[test]
fn a_request_let_go_of_unanswered_reads_as_the_asker_would() -> Result<(), Unheard> {
    let mut harness = harness();
    let doubler = harness.root::<Doubler>();

    let asked = harness.ask(doubler, &Silence)?;

    assert_eq!(harness.answer(asked), Ok(Answered::No(Unanswered::Unreplied)));

    Ok(())
}

#[test]
fn what_an_actor_tells_is_heard_and_nothing_else_came() -> Result<(), Unheard> {
    let mut harness = harness();
    let report = harness.protocol::<Listening>();
    harness.add_root::<Relay>(&(), Report { to: report })?;
    let relay = harness.root::<Relay>();

    harness.tell(relay, &Note(7))?;

    assert_eq!(harness.heard::<Note>(), Ok(Note(7)));
    harness.settle();
    assert_eq!(harness.rest(), Vec::new());

    Ok(())
}

#[test]
fn what_arrived_is_read_whole_in_the_order_it_came_and_is_gone() -> Result<(), Unheard> {
    // Catches arrivals handed over from the back of the queue, which would turn the order of an answer among events
    // around, and a queue left holding them, which would hand each out twice.
    let mut harness = harness();
    let report = harness.protocol::<Listening>();
    harness.add_root::<Relay>(&(), Report { to: report })?;
    let (doubler, relay) = (harness.root::<Doubler>(), harness.root::<Relay>());

    let _ = harness.ask(doubler, &Ping(4))?;
    harness.settle();
    harness.tell(relay, &Note(7))?;
    harness.settle();

    let arrived = harness.arrived();
    let [answer, told] = &arrived[..] else {
        panic!("two pieces of mail came: {}", arrived.len());
    };
    assert_eq!(answer.read::<Pong>(), Ok(Some(Pong(8))));
    assert_eq!(told.read::<Note>(), Ok(Some(Note(7))));
    assert_eq!(harness.arrived().len(), 0);

    Ok(())
}

#[test]
fn a_request_of_the_outside_is_held_and_replied_to() -> Result<(), Unheard> {
    let mut harness = harness();
    let report = harness.protocol::<Listening>();
    harness.add_root::<Relay>(&(), Report { to: report })?;
    let relay = harness.root::<Relay>();
    harness.tell(relay, &Ping(5))?;

    let held = harness.asked::<Ping>()?;
    assert_eq!(held.request, Ping(5));
    harness.reply(held, &Pong(50))?;

    assert_eq!(harness.heard::<Note>(), Ok(Note(50)));

    Ok(())
}

#[test]
fn a_request_of_the_outside_can_be_let_go_unanswered() -> Result<(), Unheard> {
    let mut harness = harness();
    let report = harness.protocol::<Listening>();
    harness.add_root::<Relay>(&(), Report { to: report })?;
    let relay = harness.root::<Relay>();
    harness.tell(relay, &Ping(5))?;

    let held = harness.asked::<Ping>()?;
    harness.unanswered(held, Unanswered::Failed)?;

    assert_eq!(harness.heard::<Note>(), Ok(Note(0)));

    Ok(())
}

#[test]
fn a_reply_of_the_wrong_kind_is_refused() -> Result<(), Unheard> {
    let mut harness = harness();
    let report = harness.protocol::<Listening>();
    harness.add_root::<Relay>(&(), Report { to: report })?;
    let relay = harness.root::<Relay>();
    harness.tell(relay, &Ping(5))?;

    let held = harness.asked::<Ping>()?;

    assert!(matches!(harness.reply(held, &Note(1)), Err(Unheard::OtherAnswer { .. })));

    Ok(())
}

#[test]
fn waiting_on_what_never_comes_names_what_came_instead() -> Result<(), Unheard> {
    let mut harness = harness();
    let report = harness.protocol::<Listening>();
    harness.add_root::<Relay>(&(), Report { to: report })?;
    let relay = harness.root::<Relay>();
    harness.tell(relay, &Note(1))?;

    assert!(matches!(harness.heard::<Pong>(), Err(Unheard::OtherKind { .. })));
    assert!(matches!(harness.heard::<Pong>(), Err(Unheard::OtherKind { .. })));
    assert_eq!(harness.heard::<Note>(), Ok(Note(1)));
    assert!(matches!(harness.heard::<Note>(), Err(Unheard::Spent { .. })));

    Ok(())
}

#[test]
fn the_outside_is_asked_across_parts_and_through_hops() -> Result<(), Unheard> {
    let mut harness = harness_of(NonZeroUsize::new(4).expect("four is not nought"), 64);
    let report = harness.protocol::<Listening>();
    harness.add_root::<Relay>(&(), Report { to: report })?;
    let doubler = harness.root::<Doubler>();
    let relay = harness.root::<Relay>();

    let asked = harness.ask(doubler, &Ping(3))?;
    harness.tell(relay, &Ping(4))?;

    let held = harness.asked::<Ping>()?;
    harness.reply(held, &Pong(40))?;
    assert_eq!(harness.heard::<Note>(), Ok(Note(40)));
    assert_eq!(harness.answer(asked), Ok(Answered::Yes(Pong(6))));

    Ok(())
}

/// A hop down from `Pass(n)` to `Pass(0)`.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.outside.pass")]
struct Pass(u32);

/// A root that keeps what it is passed, passes one less on to itself, and fails on `Pass(0)`.
#[derive(Plain)]
#[kind(name = "aether.test.outside.passer")]
struct Passer {
    seen: Vec<u32>,
}

#[actor]
impl Passer {
    fn begin(passer: Self) -> Result<Self, Fault> {
        Ok(passer)
    }

    #[tell]
    fn pass(&mut self, Pass(left): Pass, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.seen.push(left);
        if left == 0 {
            return Err(Fault::new(&Pass(left))?);
        }
        turn.to(turn.me()).send(&Pass(left - 1))?;

        Ok(())
    }
}

#[test]
fn a_step_is_read_turn_by_turn_with_its_hops_and_its_failure() -> Result<(), Unheard> {
    // Catches a hop not told from a turn of a waiting item, and a failed turn left out of the record, which is what a
    // report by mail could not show.
    let mut harness = harness_of(NonZeroUsize::MIN, 64);
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(2))?;

    let turns = harness.step_turns();

    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0].read::<Pass>()?, Pass(2));
    assert_eq!(turns[0].ran, Ran::Waiting);
    assert!(turns[1].is_hop());
    assert_eq!(turns[2].read::<Pass>()?, Pass(0));
    assert!(turns[2].failed());
    assert!(!turns[1].failed());

    Ok(())
}

#[test]
fn a_closing_turn_is_recorded() -> Result<(), Unheard> {
    // Catches a closing turn left out of the record, so a test could not see an actor end.
    let mut harness = harness_of(NonZeroUsize::MIN, 0);
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(0))?;

    assert!(harness.step_turns()[0].failed());

    assert_eq!(harness.step_turns()[0].ran, Ran::Closing);

    Ok(())
}

#[test]
fn an_actor_s_state_is_read_between_steps_and_recording_sends_nothing() -> Result<(), Unheard> {
    // Catches a read of the wrong seat, and a record that counts as a send, which would change what a test measures.
    let mut harness = harness_of(NonZeroUsize::MIN, 0);
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(1))?;

    let _ = harness.step_turns();

    assert_eq!(harness.state(passer)?.seen, [1]);
    let sent = harness.host().engine.sent(passer.seated());
    assert_eq!(sent, 1, "the one piece it passed on, and nothing for the record");

    Ok(())
}

#[test]
fn a_tuple_of_requests_is_answered_each_in_its_own_type_whatever_order_they_settle_in() -> Result<(), Unheard> {
    // Catches answers read in the order they arrived rather than the order given, one wait spending the budget of the
    // next, and an unanswered request read as an answer: the silent request settles in the same step as the others.
    let mut harness = harness();
    let doubler = harness.root::<Doubler>();

    let silent = harness.ask(doubler, &Silence)?;
    let ping = harness.ask(doubler, &Ping(4))?;

    let answers = harness.answers((ping, silent))?;

    assert_eq!(answers, (Answered::Yes(Pong(8)), Answered::No(Unanswered::Unreplied)));
    assert_eq!(harness.rest(), Vec::new());

    Ok(())
}

#[test]
fn a_list_of_requests_is_answered_in_the_order_given() -> Result<(), Unheard> {
    // Catches a list read in the order its answers arrived.
    let mut harness = harness();
    let doubler = harness.root::<Doubler>();
    let mut asked = Vec::new();
    for value in [3, 1, 2] {
        asked.push(harness.ask(doubler, &Ping(value))?);
    }
    asked.reverse();

    let answers = harness.answers(asked)?;

    assert_eq!(answers, [Answered::Yes(Pong(4)), Answered::Yes(Pong(2)), Answered::Yes(Pong(6))]);

    Ok(())
}

#[test]
fn settling_answers_with_every_turn_of_every_step_in_order() -> Result<(), Unheard> {
    // Catches turns of earlier steps thrown away, and turns recorded before the settle reported as part of it.
    let mut harness = harness();
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(3))?;
    harness.step();

    let turns = harness.settle_turns();

    let handed: Vec<Pass> = turns.iter().filter_map(|turn| turn.read().ok()).collect();
    assert_eq!(handed, [Pass(2), Pass(1), Pass(0)]);
    assert_eq!(turns.last().map(|turn| turn.ran), Some(Ran::Closing));
    assert!(turns.iter().map(|turn| turn.step).is_sorted());

    Ok(())
}

/// A root that casts whoever tells it a `Note` to the protocol that takes one, and tells them back through the cast.
#[derive(Plain)]
#[kind(name = "aether.test.outside.caster")]
struct Caster;

#[actor]
impl Caster {
    fn begin(caster: Self) -> Result<Self, Fault> {
        Ok(caster)
    }

    #[tell]
    fn note(&mut self, note: Note, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sender = turn.sender();
        if let Some(sender) = turn.cast::<(Note,)>(sender) {
            turn.to(sender).send(&note)?;
        }

        Ok(())
    }
}

#[test]
fn the_outside_passes_a_cast_as_it_takes_every_kind() -> Result<(), Unheard> {
    // Catches a subscriber's cast refused for the outside, which lists no kind, so a test could not subscribe.
    let mut harness = harness();
    harness.add_root::<Caster>(&(), Caster)?;
    let caster = harness.root::<Caster>();

    harness.tell(caster, &Note(9))?;

    assert_eq!(harness.heard::<Note>(), Ok(Note(9)));

    Ok(())
}

#[test]
fn a_harness_budget_can_be_overridden_at_runtime() -> Result<(), Unheard> {
    // Catches `Harness::wait` reading `H::BUDGET` directly instead of the per-harness budget configured via
    // `with_budget` / `set_budget`.
    let mut harness = harness().with_budget(Budget::Steps(1));
    assert_eq!(harness.budget(), Budget::Steps(1));
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(5))?;

    // Waiting for a `Note` that never arrives must stop after 1 step, not `Bench::BUDGET`.
    assert!(matches!(harness.heard::<Note>(), Err(Unheard::Spent { steps: 1, .. })));

    harness.set_budget(Budget::Unlimited);
    assert_eq!(harness.budget(), Budget::Unlimited);
    harness.add_root::<Caster>(&(), Caster)?;
    let caster = harness.root::<Caster>();
    harness.tell(caster, &Note(42))?;
    assert_eq!(harness.heard::<Note>(), Ok(Note(42)));

    Ok(())
}

#[test]
fn a_wait_already_met_answers_without_a_step() -> Result<(), Unheard> {
    // Catches `wait_until` stepping before it first checks, which runs work the test has not yet looked past.
    let mut harness = harness();
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(1))?;

    let met = harness.wait_until(|_| Ok(Some(7)))?;

    assert_eq!(met, 7);
    assert_eq!(harness.state(passer)?.seen, Vec::<u32>::new(), "no step ran");

    Ok(())
}

#[test]
fn a_wait_over_a_bench_looks_after_every_step_and_stops_once_met() -> Result<(), Unheard> {
    // Catches `wait_until` over a count of steps running more than one step between looks, so a state that holds for a
    // step is missed, or stepping on past the look that met it.
    let mut harness = harness();
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(3))?;
    let mut looked = Vec::new();

    let seen = harness.wait_until(|harness| {
        let seen = harness.state(passer)?.seen.clone();
        looked.push(seen.clone());

        Ok(seen.contains(&2).then_some(seen))
    })?;

    assert_eq!(seen, [3, 2]);
    assert_eq!(looked, [vec![], vec![3], vec![3, 2]]);
    assert_eq!(harness.state(passer)?.seen, [3, 2], "nothing ran past the look that met it");

    Ok(())
}

#[test]
fn a_wait_never_met_is_spent_naming_what_it_wanted() {
    // Catches `wait_until` ignoring the harness's budget and stepping for good, or refusing without naming the steps
    // it spent.
    let mut harness = harness().with_budget(Budget::Steps(2));
    let mut looks = 0;

    let spent = harness.wait_until(|_| {
        looks += 1;

        Ok(None::<u32>)
    });

    assert_eq!(spent, Err(Unheard::Spent { wanted: "u32", steps: 2, waiting: 0 }));
    assert_eq!(looks, 3, "once before each step and once after the last");
}

#[test]
fn a_wait_whose_check_refuses_refuses_with_it_at_once() -> Result<(), Unheard> {
    // Catches `wait_until` swallowing what its check refused with and stepping on until its budget is spent.
    let mut harness = harness();
    harness.add_root::<Passer>(&(), Passer { seen: Vec::new() })?;
    let passer = harness.root::<Passer>();
    harness.tell(passer, &Pass(0))?;
    let mut looks = 0;

    let refused = harness.wait_until(|harness| {
        looks += 1;
        harness.state(passer)?;

        Ok(None::<()>)
    });

    assert_eq!(refused, Err(Unheard::NoState), "the passer failed on `Pass(0)` and ended");
    assert_eq!(looks, 3, "before its failing turn, before its closing turn, and once it has ended");

    Ok(())
}

/// A blob, handed over in mail.
#[derive(Bound)]
#[kind(name = "aether.test.outside.handed_blob")]
struct HandedBlob(Bytes);

/// A root that lets go of every blob it is handed.
#[derive(Plain)]
#[kind(name = "aether.test.outside.drop_blobs")]
struct DropBlobs;

#[actor]
impl DropBlobs {
    fn begin(dropper: Self) -> Result<Self, Fault> {
        Ok(dropper)
    }

    #[tell]
    fn handed_blob(&mut self, HandedBlob(blob): HandedBlob) -> Result<(), Fault> {
        drop(blob);

        Ok(())
    }
}

#[test]
fn a_recorded_turn_holds_no_blob_its_mail_refers_to() -> Result<(), Unheard> {
    // Catches a turn record that pins the blobs its mail refers to, so a test that never takes its turns holds every
    // blob it ever handed over: the store fills past its budget and refuses the next put, and a blob let go of is never
    // swept.
    let Ok(setup) = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 4096, 0).add_root::<DropBlobs>(&(), DropBlobs) else {
        panic!("the dropper is made");
    };
    let mut harness = Harness::bare(setup.ready())?;
    let dropper = harness.root::<DropBlobs>();

    for _ in 0..20 {
        let blob = harness.put(vec![7; 1024])?;
        harness.tell(dropper, &HandedBlob(blob))?;
        harness.settle();
    }

    // The pins the last piece's bytes held are let go as the step after it resets their arena, and swept as it ends.
    harness.step();
    assert_eq!(harness.host().engine.blobs_held(), (0, 0));
    let mut turned = harness.host().engine.take_turned();
    turned.retain(|turn| turn.actor == dropper.seated());
    assert_eq!(turned.len(), 20, "each turn is still recorded");
    let read = turned[0].read::<HandedBlob>().err();
    assert_eq!(read, Some(Unheard::Unread(DecodeError::Unheld)));

    Ok(())
}
