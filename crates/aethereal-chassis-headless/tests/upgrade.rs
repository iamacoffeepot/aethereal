//! Guests moving onto their kind's new code while the program runs (ADR-0054): the echo guest, and its second build,
//! `v2`, which a library root publishes as the head of every kind the echo makes, so every running guest of the echo is
//! in the publish's group, which moves between steps, whole or not at all. Each guest answers a probe with the version
//! of the code that handled it and what its state holds; what each answered when the engine asked it whether to move,
//! and about which publish, is read in the engine's record of its asks, and where each group stands in its heads view.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    Actor, ActorName, ActorRef, Answered, Beginning, Bytes, Ended, Entry, Fault, Given, Handle, How, Level, Origin,
    Publisher, Reaches, Reliance, Relied, Relying, Root, Seated, Standing, Table, Tick, Turn, Unanswered, Upgrade,
    WaitsOn, actor, path,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Bound, Kind, KindId, PathSegment, Plain};
use aethereal_guest_echo as echo;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Askable, Bench, Harness, Outside, Steps, Turned, Unheard};
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::Arc;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// The echo guest's second build, with its `echo_v2` cfg: the second version of the guests the tests move.
const ECHO_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_V2"));

/// What the library is made from: the engine's one publisher.
#[derive(Bound)]
#[kind(name = "aether.test.shelves")]
struct Shelves {
    publisher: Given<Publisher>,
}

/// A word to the library to publish `blob`, a group of one, as the head of every kind it makes.
#[derive(Bound)]
#[kind(name = "aether.test.publish")]
struct Publish {
    blob: Bytes,
}

/// Why the library did not publish: the engine refused it.
#[derive(Plain)]
#[kind(name = "aether.test.unpublished")]
struct Unpublished;

/// A native root that holds the engine's publisher and publishes what it is told to.
#[derive(Bound)]
#[kind(name = "aether.test.library")]
struct Library {
    publisher: Handle<Publisher>,
}

#[actor]
impl Library {
    fn begin(shelves: Shelves, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { publisher: turn.take(shelves.publisher)? })
    }

    #[tell]
    fn publish(&mut self, publish: Publish, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let published = turn.publish(&self.publisher, &[publish.blob]);
        let Ok(_) = published else {
            return Err(Fault::new(&Unpublished)?);
        };

        Ok(())
    }
}

/// What a lookout is made from: the path of the actor it watches.
#[derive(Plain)]
#[kind(name = "aether.test.looks")]
struct Looks {
    at: ActorPath,
}

/// How an actor the lookout watched ended, as it was shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Sighting {
    Closed,
    Failed,
    Earlier,
}

impl From<&How> for Sighting {
    fn from(how: &How) -> Self {
        match how {
            How::Closed => Self::Closed,
            How::Failed(_) => Self::Failed,
            How::Earlier => Self::Earlier,
        }
    }
}

/// A question to the lookout: how has each actor it watches ended so far?
#[derive(Plain)]
#[kind(name = "aether.test.recall")]
struct Recall;

/// What the lookout answers a recall with: each ending it was shown, oldest first.
#[derive(Plain)]
#[kind(name = "aether.test.sightings")]
struct Sightings {
    endings: Vec<Sighting>,
}

/// A native root that watches the actor at its config's path, keeps how it ended, and answers a recall with it.
#[derive(Bound)]
#[kind(name = "aether.test.lookout")]
struct Lookout {
    seen: Vec<Sighting>,
}

#[actor]
impl Lookout {
    fn begin(looks: Looks, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if let Some(found) = turn.resolve(&looks.at) {
            turn.watch(found);
        }

        Ok(Self { seen: Vec::new() })
    }

    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.seen.push(Sighting::from(ended.how()));

        Ok(())
    }

    #[request]
    fn recall(&mut self, _: Recall) -> Result<Sightings, Fault> {
        Ok(Sightings { endings: self.seen.clone() })
    }
}

/// A word to the pinger to ping the mover with `n`.
#[derive(Plain)]
#[kind(name = "aether.test.call")]
struct Call {
    n: u64,
}

/// A question to the pinger: which pongs has it taken?
#[derive(Plain)]
#[kind(name = "aether.test.taken")]
struct Taken;

/// What the pinger answers a question of what it took with: the number of each pong, oldest first.
#[derive(Plain)]
#[kind(name = "aether.test.pongs")]
struct Pongs {
    numbers: Vec<u64>,
}

/// A native root that pings the mover when told to, and takes a pong only from a mover of the type this program names,
/// the echo's first build: its guard reads the type each pong was sent as (ADR-0058).
#[derive(Plain)]
#[kind(name = "aether.test.pinger")]
struct Pinger {
    taken: Vec<u64>,
}

#[actor(depends(echo::Mover))]
impl Pinger {
    fn begin(pinger: Self) -> Result<Self, Fault> {
        Ok(pinger)
    }

    #[tell]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<echo::Mover>(())).send(&echo::Ping { n: call.n })?;

        Ok(())
    }

    #[tell]
    fn pong(&mut self, pong: echo::Pong, _: &mut Turn<'_, Self, ActorRef<echo::Mover>>) -> Result<(), Fault> {
        self.taken.push(pong.n);

        Ok(())
    }

    #[request]
    fn taken(&mut self, _: Taken) -> Result<Pongs, Fault> {
        Ok(Pongs { numbers: self.taken.clone() })
    }
}

/// A program a test runs: its harness, its guest root, the library, and the blobs of the echo's second build.
struct Program<A> {
    harness: Harness<Bench>,
    guest: ActorRef<A>,
    library: ActorRef<Library>,
    second: Vec<Bytes>,
}

/// A program on two parts that runs guests with wasmtime: the echo put as code, the guest root `A` made from it with
/// `config`, the library holding the engine's publisher, and `seconds` blobs of the echo's second build put as code,
/// each its own blob, for the library to publish. Its harness, the root, the library, and the second build's blobs.
fn program<A: Root + Actor<Key = ()>>(config: &A::Config, seconds: usize) -> Result<Program<A>, Unheard> {
    program_fusing(config, seconds, 64)
}

/// The program [`program`] makes, whose parts each run at most `hops` fused hops a step: with none, each piece of mail
/// is handled in a step after the one it was sent in.
fn program_fusing<A: Root + Actor<Key = ()>>(
    config: &A::Config,
    seconds: usize,
    hops: usize,
) -> Result<Program<A>, Unheard> {
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let mut engine = Engine::new(parts, 1024, 1 << 20, 1 << 23, hops).with_guests(Arc::new(Runtime::default())).ready();
    let Ok(first) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    let mut second = Vec::new();
    for _ in 0..seconds {
        let Ok(code) = engine.put_code(ECHO_V2.to_vec()) else {
            panic!("the echo guest's second build is fit to run");
        };
        second.push(code);
    }
    engine.add_root_from::<A>(&first, &(), config)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let guest = harness.root::<A>();
    let library = harness.root::<Library>();

    Ok(Program { harness, guest, library, second })
}

/// What became of a probe: its report, or why none came.
fn report(answered: Answered<echo::Report>) -> Result<echo::Report, Unanswered> {
    match answered {
        Answered::Yes(report) => Ok(report),
        Answered::No(why) => Err(why),
    }
}

/// Probes `guest`, and answers with what became of the probe once it has.
fn probe<A>(harness: &mut Harness<Bench>, guest: ActorRef<A>) -> Result<Result<echo::Report, Unanswered>, Unheard>
where
    ActorRef<A>: Askable<echo::Probe, Answer = echo::Report>,
{
    let asked = harness.ask(guest, &echo::Probe)?;

    harness.answer(asked).map(report)
}

/// What became of a recall: the endings the lookout was shown, or why it did not answer.
fn endings(answered: Answered<Sightings>) -> Result<Vec<Sighting>, Unanswered> {
    match answered {
        Answered::Yes(sightings) => Ok(sightings.endings),
        Answered::No(why) => Err(why),
    }
}

/// Asks `lookout` how each actor it watches has ended so far, and answers with what became of the recall once it has.
fn recall(
    harness: &mut Harness<Bench>,
    lookout: ActorRef<Lookout>,
) -> Result<Result<Vec<Sighting>, Unanswered>, Unheard> {
    let asked = harness.ask(lookout, &Recall)?;

    harness.answer(asked).map(endings)
}

/// What `actor` answered each time the engine asked it whether to move onto its kind's head, and the number of the
/// publish that made the head it was asked about, since the record was last taken, oldest first: every other actor's
/// asks are taken with them.
fn asks<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>) -> Vec<(Upgrade, u64)> {
    let asked = harness.host().engine().take_asked_to_move();

    asked.iter().filter(|ask| ask.actor == actor.seated()).map(|ask| (ask.answer, ask.publish)).collect()
}

/// How many turns of `actor` are among `turned`.
fn turns_of<A>(turned: &[Turned], actor: ActorRef<A>) -> usize {
    turned.iter().filter(|turn| turn.actor == actor.seated()).count()
}

/// The lines `actor` has logged at `level`, oldest first.
fn lines<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>, level: Level) -> Vec<String> {
    let logged = harness.host().engine().log(actor.seated());
    let lines = logged.filter_map(|entry| match entry {
        Entry::Line { level: at, text } if *at == level => Some(text.clone()),
        _ => None,
    });

    lines.collect()
}

/// What a probe's report, `report`, says of the code that handled it and the count it kept: its version and count, or
/// why no report came.
fn handled(report: Result<echo::Report, Unanswered>) -> Result<(u64, u64), Unanswered> {
    report.map(|report| (report.version, report.count))
}

#[test]
fn mail_a_guest_sent_before_it_moved_is_checked_as_the_type_that_sent_it() -> Result<(), Unheard> {
    // Catches a guard that reads the sender's type from the table where its mail is delivered: the mover's pong, sent
    // by its first version, is handed over after the mover has moved onto a second whose state's layout, and so its
    // type's id, differs, and such a guard refuses it as no mover of the type the pinger names.
    let Program { mut harness, guest: mover, library, second } =
        program_fusing::<echo::Mover>(&echo::MoverConfig { holds: false }, 1, 0)?;
    harness.add_root::<Pinger>(&(), Pinger { taken: Vec::new() })?;
    let pinger = harness.root::<Pinger>();
    harness.tell(pinger, &Call { n: 7 })?;
    harness.step();
    let blob = second[0].clone();
    harness.tell(library, &Publish { blob })?;

    let ponged = harness.step_turns();
    let asked_as_it_ponged = asks(&mut harness, mover);
    let handed = harness.step_turns();
    let asked = harness.ask(pinger, &Taken)?;
    let taken = match harness.answer(asked)? {
        Answered::Yes(pongs) => Ok(pongs.numbers),
        Answered::No(why) => Err(why),
    };
    let on_head = handled(probe(&mut harness, mover)?);

    assert_eq!(turns_of(&ponged, mover), 1, "the mover pongs on its first version, in the step its head moves");
    assert_eq!(
        asked_as_it_ponged,
        [(Upgrade::Now, 1)],
        "it moved as that step ended, with no mail, before its pong was handed over"
    );
    assert_eq!(turns_of(&handed, pinger), 1, "the pong is handed over in the next step");
    assert_eq!(taken, Ok(vec![7]), "the pinger's guard admits the pong as sent by the first version");
    assert_eq!(on_head, Ok((2, 1)), "the mover runs its second version");
    Ok(())
}

/// A program on two parts that runs guests with wasmtime: the echo put as code, the guest roots `A` and `B` made from it
/// with `configs`, seated so that they sit in different parts, the library holding the engine's publisher, and
/// `seconds` blobs of the echo's second build put as code, each its own blob, for the library to publish.
struct Pair<A, B> {
    harness: Harness<Bench>,
    one: ActorRef<A>,
    other: ActorRef<B>,
    library: ActorRef<Library>,
    second: Vec<Bytes>,
}

/// The [`Pair`] of `A` and `B`, made with `configs`, with `seconds` blobs of the second build.
fn pair<A, B>(configs: (&A::Config, &B::Config), seconds: usize) -> Result<Pair<A, B>, Unheard>
where
    A: Root + Actor<Key = ()>,
    B: Root + Actor<Key = ()>,
{
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let mut engine = Engine::new(parts, 1024, 1 << 20, 1 << 23, 64).with_guests(Arc::new(Runtime::default())).ready();
    let Ok(first) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    let second = (0..seconds).map(|_| engine.put_code(ECHO_V2.to_vec()).ok()).collect::<Option<Vec<_>>>();
    let Some(second) = second else {
        panic!("the echo guest's second build is fit to run");
    };
    engine.add_root_from::<A>(&first, &(), configs.0)?;
    engine.add_root_from::<B>(&first, &(), configs.1)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (one, other, library) = (harness.root::<A>(), harness.root::<B>(), harness.root::<Library>());
    let parts = [one.seated(), other.seated()].map(|seated| seated.seat.index() % 2);
    assert_ne!(parts[0], parts[1], "the pair sits in different parts");

    Ok(Pair { harness, one, other, library, second })
}

/// The lines `actor` has logged at `Info` and at `Error`, oldest first.
fn logged<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>) -> (Vec<String>, Vec<String>) {
    (lines(harness, actor, Level::Info), lines(harness, actor, Level::Error))
}

#[test]
fn two_guests_of_one_group_in_different_parts_move_in_the_same_step_once_every_one_answers_now() -> Result<(), Unheard>
{
    // Catches a guest moved alone, as soon as it answers `Now`, while another guest of its group, in another part, still
    // answers `Later`: the keeper would run its new code beside a mover on its old; a group asked only when its guests
    // have mail, which would never move, as the keeper has none; and a group whose guests move in different steps,
    // part by part, rather than all between the same two.
    let Pair { mut harness, one: mover, other: keeper, library, second } = pair::<echo::Mover, echo::Keeper>(
        (&echo::MoverConfig { holds: true }, &echo::MoverConfig { holds: false }),
        1,
    )?;
    harness.tell(library, &Publish { blob: second[0].clone() })?;
    harness.settle();
    let held = (handled(probe(&mut harness, mover)?), handled(probe(&mut harness, keeper)?));

    harness.tell(mover, &echo::LetGo)?;
    harness.step();
    let lines_after = (logged(&mut harness, mover), logged(&mut harness, keeper));
    let after = (handled(probe(&mut harness, mover)?), handled(probe(&mut harness, keeper)?));

    assert_eq!(held, (Ok((1, 1)), Ok((1, 1))), "the keeper, which answers `Now`, waits with the mover's group");
    let mover_moved = (vec![String::from("moved to publish 1; absent: first_move")], Vec::new());
    let keeper_moved = (vec![String::from("moved to publish 1; absent: none")], Vec::new());
    assert_eq!(lines_after, (mover_moved, keeper_moved), "both moved as the step that let the mover go ended");
    assert_eq!(after, (Ok((2, 2)), Ok((2, 2))), "both run their new code, with their counts");
    Ok(())
}

/// Where the engine records the group of the publish numbered `publish`: the guest of it named, and where it stands.
fn group_standing(harness: &mut Harness<Bench>, publish: u64) -> Option<(ActorName, Standing)> {
    let found = harness.host().engine().moves();
    let group = found.behind.into_iter().find(|behind| behind.publish == publish)?;

    Some((group.actor, group.standing))
}

/// How many guests moved onto the head of the kind `K`, and the fields their old states lacked.
fn moved_onto<K: Kind>(harness: &mut Harness<Bench>) -> Option<(u64, u64, Vec<String>)> {
    let found = harness.host().engine().moves();
    let head = found.head(&K::NAME)?;

    Some((head.publish, head.moved, head.absent.clone()))
}

/// The name the engine records `actor` by.
fn name_of<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>) -> ActorName {
    let Some(path) = harness.host().engine().table().name(actor.seated().id) else {
        panic!("the guest is live");
    };

    ActorName::Path(path)
}

#[test]
fn a_waiting_group_is_recorded_by_the_guest_it_waits_on_and_its_moves_counted_on_its_heads() -> Result<(), Unheard> {
    // Catches a group held by `Later` left out of the heads view, recorded by a guest that answered `Now`, or its steps
    // not counted as it waits; a group still recorded once it has moved; and a move not counted on its kind's head, or
    // what the old state lacked lost.
    let Pair { mut harness, one: mover, library, second, .. } = pair::<echo::Mover, echo::Keeper>(
        (&echo::MoverConfig { holds: true }, &echo::MoverConfig { holds: false }),
        1,
    )?;
    harness.tell(library, &Publish { blob: second[0].clone() })?;
    harness.step();
    let first = group_standing(&mut harness, 1);
    harness.step();
    let next = group_standing(&mut harness, 1);

    harness.tell(mover, &echo::LetGo)?;
    harness.settle();
    let once_moved = group_standing(&mut harness, 1);

    let waits_on = name_of(&mut harness, mover);
    let later = |steps| Standing::Waiting { on: WaitsOn::Later, steps };
    assert_eq!(first, Some((waits_on.clone(), later(1))), "it waits on the mover");
    assert_eq!(next, Some((waits_on, later(2))), "one step more");
    assert_eq!(once_moved, None, "a group that moved is let go");
    let first_move = vec![String::from("first_move")];
    assert_eq!(moved_onto::<echo::Mover>(&mut harness), Some((1, 1, first_move)));
    assert_eq!(moved_onto::<echo::Keeper>(&mut harness), Some((1, 1, Vec::new())));
    Ok(())
}

/// What every actor answered each time the engine asked it whether to move, and the number of the publish whose group
/// it was asked with, since the record was last taken, oldest first.
fn all_asks(harness: &mut Harness<Bench>) -> Vec<(Seated, Upgrade, u64)> {
    let asked = harness.host().engine().take_asked_to_move();

    asked.iter().map(|ask| (ask.actor, ask.answer, ask.publish)).collect()
}

#[test]
fn one_guests_failed_take_over_leaves_its_whole_group_on_its_old_code_parked_until_one_of_its_heads_moves()
-> Result<(), Unheard> {
    // Catches a group that moves the guests whose new code took their states and leaves the one whose did not: the
    // keeper, staged first in the other part, would run its new code beside a stubborn guest on its old; a guest put
    // back without the state it had; a parked group asked again while its heads stand, failing the same way each
    // step; and one never asked again once a head moves on.
    let Pair { mut harness, one: stubborn, other: keeper, library, second } = pair::<echo::Stubborn, echo::Keeper>(
        (&echo::MoverConfig { holds: false }, &echo::MoverConfig { holds: false }),
        2,
    )?;
    harness.tell(library, &Publish { blob: second[0].clone() })?;
    harness.settle();
    let failed = all_asks(&mut harness);

    let parked = (handled(probe(&mut harness, stubborn)?), handled(probe(&mut harness, keeper)?));
    let again = (handled(probe(&mut harness, stubborn)?), handled(probe(&mut harness, keeper)?));
    let while_parked = all_asks(&mut harness);
    harness.tell(library, &Publish { blob: second[1].clone() })?;
    harness.settle();
    let after_publish = all_asks(&mut harness);
    let still = (handled(probe(&mut harness, stubborn)?), handled(probe(&mut harness, keeper)?));

    let (stubborn_at, keeper_at) = (stubborn.seated(), keeper.seated());
    let asked = |publish| vec![(keeper_at, Upgrade::Now, publish), (stubborn_at, Upgrade::Now, publish)];
    assert_eq!(failed, asked(1), "each asked once, the keeper first");
    assert_eq!(parked, (Ok((1, 1)), Ok((1, 1))), "both on their old code, with their states");
    assert_eq!(again, (Ok((1, 2)), Ok((1, 2))));
    assert_eq!(while_parked, [], "parked: not asked while its heads stand");
    assert_eq!(after_publish, asked(2), "asked again once their heads moved on");
    assert_eq!(still, (Ok((1, 3)), Ok((1, 3))), "parked again, on their old code");
    let stubborn_path = ActorPath::from_root(&PathSegment::new(echo::Stubborn::NAME, &()));
    let refused = "the old state has no `answered`";
    let own = |publish| format!("did not move to publish {publish}: {refused}; parked");
    let group = |publish| {
        format!("did not move to publish {publish}: {stubborn_path}, of its group, did not: {refused}; parked")
    };
    assert_eq!(logged(&mut harness, stubborn), (Vec::new(), vec![own(1), own(2)]));
    assert_eq!(logged(&mut harness, keeper), (Vec::new(), vec![group(1), group(2)]));
    Ok(())
}

#[test]
fn a_guest_behind_a_head_a_later_publish_moved_again_joins_its_group_and_moves_onto_the_head_as_it_then_stands()
-> Result<(), Unheard> {
    // Catches a guest kept in the group of the publish it was first behind, which would move it onto that publish's
    // code, behind the head as it now stands, and move it again; and the earlier group still recorded, waiting on a
    // guest it no longer holds.
    let Program { mut harness, guest: mover, library, second } =
        program::<echo::Mover>(&echo::MoverConfig { holds: true }, 2)?;
    harness.tell(library, &Publish { blob: second[0].clone() })?;
    harness.settle();
    harness.tell(library, &Publish { blob: second[1].clone() })?;
    harness.settle();
    let groups = harness.host().engine().moves().behind;
    let _ = all_asks(&mut harness);

    harness.tell(mover, &echo::LetGo)?;
    harness.settle();
    let asked = all_asks(&mut harness);
    let version = probe(&mut harness, mover)?.map(|report| report.version);

    let waiting: Vec<(u64, Standing)> = groups.into_iter().map(|group| (group.publish, group.standing)).collect();
    let later = Standing::Waiting { on: WaitsOn::Later, steps: 1 };
    assert_eq!(waiting, [(2, later)], "the later publish's group alone waits on the mover");
    assert_eq!(asked, [(mover.seated(), Upgrade::Now, 2)], "asked once, with the later group");
    assert_eq!(version, Ok(2));
    assert_eq!(lines(&mut harness, mover, Level::Info), ["moved to publish 2; absent: first_move"], "moved once");
    assert_eq!(moved_onto::<echo::Mover>(&mut harness), Some((2, 1, vec![String::from("first_move")])));
    Ok(())
}

/// A word to a stander to stand up a dropper under nought from the blob it holds.
#[derive(Plain)]
#[kind(name = "aether.test.stand")]
struct Stand;

/// Why a stander stood up nothing: the spawn was refused.
#[derive(Plain)]
#[kind(name = "aether.test.unstood")]
struct Unstood;

/// A native root that, on a word to stand, stands up a dropper from the blob it holds, whatever its kind's head.
#[derive(Bound)]
#[kind(name = "aether.test.stander")]
struct Stander {
    code: Bytes,
}

#[actor(spawns(echo::Dropper))]
impl Stander {
    fn begin(stander: Self) -> Result<Self, Fault> {
        Ok(stander)
    }

    #[tell]
    fn stand(&mut self, _: Stand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let config = echo::MoverConfig { holds: false };
        let Ok(_) = turn.spawn_from::<echo::Dropper>(Origin::Blob(&self.code), &0, &config) else {
            return Err(Fault::new(&Unstood)?);
        };

        Ok(())
    }
}

#[test]
fn a_guest_stood_up_from_an_old_blob_after_its_group_moved_moves_onto_its_kinds_head_in_a_later_step()
-> Result<(), Unheard> {
    // Catches a guest stood up behind its kind's head never looked at, as the group of the publish that made the head
    // moved and was let go before it stood: it would run its old code until the head moved again, though it is behind
    // from its start, and its group moves it as it moves every guest.
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 64).with_guests(Arc::new(Runtime::default())).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    engine.add_root::<Stander>(&(), Stander { code: first })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (stander, library) = (harness.root::<Stander>(), harness.root::<Library>());
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    harness.tell(stander, &Stand)?;
    harness.settle();
    let stander_path = ActorPath::from_root(&PathSegment::new(Stander::NAME, &()));
    let Ok(path) = stander_path.child(&PathSegment::new(echo::Dropper::NAME, &0_u64)) else {
        panic!("a dropper beneath a root is not too deep");
    };
    let Some(seated) = Table::resolve(harness.host().engine().table(), &path) else {
        panic!("the stander stood up its dropper");
    };
    let dropper = ActorRef::<echo::Dropper>::found(seated);
    let version = probe(&mut harness, dropper)?.map(|report| report.version);

    assert_eq!(version, Ok(2), "the dropper moved onto its kind's head");
    assert_eq!(lines(&mut harness, dropper, Level::Info), ["moved to publish 1; absent: none"]);
    assert_eq!(moved_onto::<echo::Dropper>(&mut harness), Some((1, 1, Vec::new())));
    Ok(())
}

#[test]
fn a_guest_whose_state_keeps_its_layout_is_taken_in_as_it_is() -> Result<(), Unheard> {
    // Catches a state of the same kind handed to `take_over`, which the keeper does not write, so its move would fail,
    // and a same-layout move that loses its state.
    let Program { mut harness, guest: keeper, library, second } =
        program::<echo::Keeper>(&echo::MoverConfig { holds: false }, 1)?;
    let before = handled(probe(&mut harness, keeper)?);
    let blob = second[0].clone();
    harness.tell(library, &Publish { blob })?;
    harness.settle();

    let after = handled(probe(&mut harness, keeper)?);

    assert_eq!(before, Ok((1, 1)));
    assert_eq!(after, Ok((2, 2)), "it moved with its count, through no `take_over`");
    assert_eq!(lines(&mut harness, keeper, Level::Info), ["moved to publish 1; absent: none"]);
    Ok(())
}

#[test]
fn a_changed_layout_is_read_by_field_name_and_a_field_the_old_state_lacks_is_absent() -> Result<(), Unheard> {
    // Catches a field read by its place instead of its name, after the second version reordered them; a field the old
    // state lacks read as present; and a move that does not log what was absent.
    let Program { mut harness, guest: mover, library, second } =
        program::<echo::Mover>(&echo::MoverConfig { holds: false }, 1)?;
    let before = probe(&mut harness, mover)?.map(|report| (report.version, report.count, report.first_move));
    let blob = second[0].clone();
    harness.tell(library, &Publish { blob })?;
    harness.settle();

    let after = probe(&mut harness, mover)?.map(|report| (report.version, report.count, report.first_move));

    assert_eq!(before, Ok((1, 1, false)));
    assert_eq!(after, Ok((2, 2, true)), "its count read by name, and the field the first version lacks absent");
    assert_eq!(lines(&mut harness, mover, Level::Info), ["moved to publish 1; absent: first_move"]);
    Ok(())
}

#[test]
fn a_field_added_inside_a_value_the_state_holds_is_new_and_the_rest_of_the_value_is_carried() -> Result<(), Unheard> {
    // Catches a value inside the state read whole by its layout, so the field its second version adds inside it
    // refuses the move; and one whose fields the move does not carry, so the probes it counted start again.
    let Program { mut harness, guest: mover, library, second } =
        program::<echo::Mover>(&echo::MoverConfig { holds: false }, 1)?;
    let before = probe(&mut harness, mover)?.map(|report| (report.version, report.count, report.since_move));
    let blob = second[0].clone();
    harness.tell(library, &Publish { blob })?;
    harness.settle();

    let after = probe(&mut harness, mover)?.map(|report| (report.version, report.count, report.since_move));

    assert_eq!(before, Ok((1, 1, 0)));
    assert_eq!(after, Ok((2, 2, 1)), "the probes carried inside the counts, and the probes since the move new");
    Ok(())
}

#[test]
fn a_moved_guest_keeps_its_path_its_watchers_and_the_references_it_holds() -> Result<(), Unheard> {
    // Catches a move that ends the actor and begins another, which its watchers would be shown; one that gives it
    // another path; and one that drops the references in its state, whose blobs it could then not read.
    let Program { mut harness, guest: mover, library, second } =
        program::<echo::Mover>(&echo::MoverConfig { holds: false }, 1)?;
    let path = ActorPath::from_root(&PathSegment::new(echo::Mover::NAME, &()));
    harness.add_root::<Lookout>(&(), Looks { at: path.clone() })?;
    let lookout = harness.root::<Lookout>();
    let kept = harness.put(vec![7; 300])?;
    harness.tell(mover, &echo::Keep { blob: kept })?;
    let blob = second[0].clone();
    harness.tell(library, &Publish { blob })?;
    harness.settle();

    let report = probe(&mut harness, mover)?.map(|report| (report.version, report.kept));
    let resolved = harness.host().engine().table().resolve(&path);
    let seen_moving = recall(&mut harness, lookout)?;
    harness.tell(mover, &echo::Shut)?;
    harness.settle();
    let seen_closing = recall(&mut harness, lookout)?;

    assert_eq!(report, Ok((2, 300)), "the new code reads the blob its state refers to");
    assert_eq!(resolved, Some(mover.seated().id), "its path still names it");
    assert_eq!(seen_moving, Ok(Vec::new()), "moving is not ending");
    assert_eq!(seen_closing, Ok(vec![Sighting::Closed]), "the watch made on its old code sees it close on its new");
    Ok(())
}

/// A program of one part that runs guests with wasmtime, and in it, from the echo, a breaker and a mover, each holding
/// until it is told to let go, a keeper from the echo's second build, which lives in that build's instance in the part,
/// and the library: its harness, those, and the second build's blob.
struct Crowd {
    harness: Harness<Bench>,
    breaker: ActorRef<echo::Breaker>,
    mover: ActorRef<echo::Mover>,
    keeper: ActorRef<echo::Keeper>,
    library: ActorRef<Library>,
    second: Bytes,
}

/// The [`Crowd`].
fn crowd() -> Result<Crowd, Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 64).with_guests(Arc::new(Runtime::default())).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    let holds = echo::MoverConfig { holds: true };
    engine.add_root_from::<echo::Breaker>(&first, &(), &holds)?;
    engine.add_root_from::<echo::Mover>(&first, &(), &holds)?;
    engine.add_root_from::<echo::Keeper>(&second, &(), &holds)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (breaker, mover, keeper) = (harness.root(), harness.root(), harness.root());
    let library = harness.root::<Library>();

    Ok(Crowd { harness, breaker, mover, keeper, library, second })
}

#[test]
fn a_trap_taking_a_guest_over_ends_the_actors_of_the_new_codes_instance_and_parks_its_group_on_its_old_code()
-> Result<(), Unheard> {
    // Catches a trap in `take_over` that leaves the second build's instance in place, so the keeper living there runs
    // on in an instance whose state cannot be trusted; and a group that moves, or loses a guest's state, once a guest's
    // new code broke taking it over. The breaker's move traps in the instance the keeper lives in.
    let Crowd { mut harness, breaker, mover, keeper, library, second } = crowd()?;
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    harness.tell(breaker, &echo::LetGo)?;
    harness.tell(mover, &echo::LetGo)?;
    harness.settle();

    let probes =
        (harness.ask(breaker, &echo::Probe)?, harness.ask(mover, &echo::Probe)?, harness.ask(keeper, &echo::Probe)?);
    let (broke, held, lost) = harness.answers(probes)?;

    assert_eq!(handled(report(broke)), Ok((1, 1)), "the breaker runs its old code");
    assert_eq!(handled(report(held)), Ok((1, 1)), "so does the mover, with its state");
    assert_eq!(handled(report(lost)), Err(Unanswered::Ended), "the keeper ended with its instance, between steps");
    let errors = (lines(&mut harness, breaker, Level::Error), lines(&mut harness, mover, Level::Error));
    let broke_taking_over = errors.0.iter().any(|line| line.contains("its new code broke taking it over"));
    let parked_with_it = errors.1.iter().any(|line| line.contains("aether.guest.breaker, of its group, did not"));
    assert!(broke_taking_over && parked_with_it, "the breaker's new code broke, and parked its group: {errors:?}");
    Ok(())
}

/// What a relay is made from: the blob it stands its dropper up from.
#[derive(Bound)]
#[kind(name = "aether.test.relay_config")]
struct RelayConfig {
    code: Bytes,
}

/// A word to the relay to ask its dropper a tally.
#[derive(Plain)]
#[kind(name = "aether.test.count")]
struct Count;

/// What the relay keeps while a tally it asked is out.
#[derive(Plain)]
#[kind(name = "aether.test.counting")]
struct Counting;

/// A native root that stands up a dropper under nought as it begins, and pings it, or asks it a tally, when told to,
/// through the reference its spawn answered, which is proven where it is built: nothing relies on the dropper for pings
/// or tallies, so a publish whose code drops the one and answers the other with another kind is not refused (ADR-0054).
/// It keeps the number of each pong a tally was answered with, or nought for an answer it could not read.
#[derive(Bound)]
#[kind(name = "aether.test.relay")]
struct Relay {
    dropper: ActorRef<echo::Dropper>,
    tallies: Vec<u64>,
}

#[actor(spawns(echo::Dropper))]
impl Relay {
    fn begin(config: RelayConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let config_of_dropper = echo::MoverConfig { holds: false };
        let Ok(dropper) = turn.spawn_from::<echo::Dropper>(Origin::Blob(&config.code), &0, &config_of_dropper) else {
            return Err(Fault::new(&Unstood)?);
        };

        Ok(Self { dropper, tallies: Vec::new() })
    }

    #[tell]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(self.dropper).send(&echo::Ping { n: call.n })?;

        Ok(())
    }

    #[tell]
    fn count(&mut self, _: Count, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(self.dropper).ask(&echo::Tally, &Counting)?;

        Ok(())
    }

    #[answer]
    fn tallied(&mut self, (answered, _): (Answered<echo::Pong>, Counting)) -> Result<(), Fault> {
        let n = match answered {
            Answered::Yes(pong) => pong.n,
            Answered::No(_) => 0,
        };
        self.tallies.push(n);

        Ok(())
    }

    #[request]
    fn taken(&mut self, _: Taken) -> Result<Pongs, Fault> {
        Ok(Pongs { numbers: self.tallies.clone() })
    }
}

/// A program of the relay: its harness, the relay, the dropper it stood up, the library, and the blob of the echo's
/// second build.
struct Relayed {
    harness: Harness<Bench>,
    relay: ActorRef<Relay>,
    dropper: ActorRef<echo::Dropper>,
    library: ActorRef<Library>,
    second: Bytes,
}

/// The [`Relayed`] program on `parts` parts, which runs guests with wasmtime and no fused hops, so each piece of mail
/// is handled in a step after the one it was sent in: the roots `roots` makes from the echo's first build, then the
/// relay, which stands its dropper up from that build, and the library.
fn relayed(
    parts: NonZeroUsize,
    roots: impl FnOnce(&mut Engine, &Bytes) -> Result<(), Unheard>,
) -> Result<Relayed, Unheard> {
    let mut engine = Engine::new(parts, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    roots(&mut engine, &first)?;
    engine.add_root::<Relay>(&(), RelayConfig { code: first })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (relay, library) = (harness.root::<Relay>(), harness.root::<Library>());
    let relay_path = ActorPath::from_root(&PathSegment::new(Relay::NAME, &()));
    let Ok(path) = relay_path.child(&PathSegment::new(echo::Dropper::NAME, &0_u64)) else {
        panic!("a dropper beneath a root is not too deep");
    };
    let Some(seated) = Table::resolve(harness.host().engine().table(), &path) else {
        panic!("the relay stood up its dropper");
    };
    let dropper = ActorRef::<echo::Dropper>::found(seated);

    Ok(Relayed { harness, relay, dropper, library, second })
}

/// `steps` as the most steps a group waits on what its guests send one another, which is never nought.
fn most(steps: u32) -> NonZeroU32 {
    let Some(most) = NonZeroU32::new(steps) else {
        panic!("the most a group waits is not nought");
    };

    most
}

#[test]
fn mail_a_guests_new_code_drops_queued_as_its_group_would_move_is_taken_by_its_old_code_and_the_group_moves_after()
-> Result<(), Unheard> {
    // Catches a group moved while mail its new code does not take waits for one of its guests: the relay's ping, sent
    // in the step the dropper's head moves, would be handed to the dropper's second version, which takes no pings, and
    // the dropper would end, though its first version counts pings; and a group held by it recorded as waiting on
    // anything else.
    let Relayed { mut harness, relay, dropper, library, second } = relayed(NonZeroUsize::MIN, |_, _| Ok(()))?;
    harness.tell(relay, &Call { n: 7 })?;
    harness.tell(library, &Publish { blob: second })?;

    harness.step();
    let held = (group_standing(&mut harness, 1), lines(&mut harness, dropper, Level::Info));
    harness.step();
    let moved = lines(&mut harness, dropper, Level::Info);
    let report = handled(probe(&mut harness, dropper)?);

    let mailed = Standing::Waiting { on: WaitsOn::Mail, steps: 1 };
    assert_eq!(held, (Some((name_of(&mut harness, dropper), mailed)), Vec::new()), "the ping holds the group");
    assert_eq!(moved, ["moved to publish 1; absent: none"], "it moved once its first version took the ping");
    assert_eq!(report, Ok((2, 2)), "its second version answers, having counted the ping and the probe");
    Ok(())
}

/// A program of one part that runs guests with wasmtime and no fused hops, so each piece of mail is handled in a step
/// after the one it was sent in: the keeper and the asker `A`, made from the echo, the library, and the blob of the
/// echo's second build.
struct Asking<A> {
    harness: Harness<Bench>,
    asker: ActorRef<A>,
    library: ActorRef<Library>,
    second: Bytes,
}

/// The [`Asking`] program of `A`, whose engine parks a group once it has waited `most` steps on what its guests sent
/// one another.
fn asking<A: Root + Actor<Key = (), Config = echo::MoverConfig>>(most: NonZeroU32) -> Result<Asking<A>, Unheard> {
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0)
        .with_most_flush_steps(most)
        .with_guests(Arc::new(Runtime::default()))
        .ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    let config = echo::MoverConfig { holds: false };
    engine.add_root_from::<echo::Keeper>(&first, &(), &config)?;
    engine.add_root_from::<A>(&first, &(), &config)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (asker, library) = (harness.root::<A>(), harness.root::<Library>());

    Ok(Asking { harness, asker, library, second })
}

/// What became of an asker `A` told to ask the keeper a probe in the step its head moves, whose answer comes two steps
/// later: the lines it logged at `Info` by the end of each of those three steps, where the publish's group stood after
/// each, and what its own probe then reports, the version that answered and the answers it took.
struct AskedAround {
    lines: [Vec<String>; 3],
    standings: [Option<(ActorName, Standing)>; 3],
    report: Result<(u64, u64), Unanswered>,
    asker: ActorName,
}

/// The [`AskedAround`] of the asker `A`.
fn asked_around<A, I>() -> Result<AskedAround, Unheard>
where
    A: Root + Actor<Key = (), Config = echo::MoverConfig>,
    ActorRef<A>: Askable<echo::Probe, Answer = echo::Report> + Reaches<Outside, echo::AskKeeper, I>,
{
    let Asking { mut harness, asker, library, second } = asking::<A>(most(64))?;
    harness.tell(asker, &echo::AskKeeper)?;
    harness.tell(library, &Publish { blob: second })?;

    let mut step = || {
        harness.step();
        (lines(&mut harness, asker, Level::Info), group_standing(&mut harness, 1))
    };
    let steps = [step(), step(), step()];
    let report = handled(probe(&mut harness, asker)?);

    Ok(AskedAround {
        lines: steps.clone().map(|(lines, _)| lines),
        standings: steps.map(|(_, standing)| standing),
        report,
        asker: name_of(&mut harness, asker),
    })
}

#[test]
fn an_ask_whose_answer_a_guests_new_code_has_no_handler_for_holds_its_group_until_its_old_code_takes_the_answer()
-> Result<(), Unheard> {
    // Catches a group moved while a guest waits on an answer its new code has no handler for: the keeper's report,
    // asked in the step the unasker's head moves, would come to its second version, which has no handler for it, and
    // the unasker would end, though its first version counts reports.
    let AskedAround { lines, report, .. } = asked_around::<echo::Unasker, _>()?;

    let moved = vec![String::from("moved to publish 1; absent: none")];
    assert_eq!(lines, [Vec::new(), Vec::new(), moved], "it moved once the answer came and its first version took it");
    assert_eq!(report, Ok((2, 1)), "its second version answers, its first having taken the report");
    Ok(())
}

#[test]
fn an_ask_whose_answer_a_guests_new_code_hands_another_kind_of_context_holds_its_group_until_its_old_code_takes_it()
-> Result<(), Unheard> {
    // Catches a group moved while a guest waits on an answer its new code takes with another kind of context than the
    // ask kept, and a flush that reads only whether the new code has a handler for the answer: the reframer's second
    // version would be handed the probing its first version kept as a probing since, which does not read, and the
    // reframer would end.
    let AskedAround { lines, report, .. } = asked_around::<echo::Reframer, _>()?;

    let moved = vec![String::from("moved to publish 1; absent: none")];
    assert_eq!(lines, [Vec::new(), Vec::new(), moved], "it moved once the answer came and its first version took it");
    assert_eq!(report, Ok((2, 1)), "its second version answers, its first having taken the report");
    Ok(())
}

#[test]
fn an_ask_whose_answer_a_guests_new_code_takes_alike_does_not_hold_its_group() -> Result<(), Unheard> {
    // Catches a flush that waits on every ask still out, which would hold a group whose new code takes the answer as
    // its old code would, with the same kind of context, for as long as any of its guests asks anything.
    let AskedAround { lines, standings, report, .. } = asked_around::<echo::Asker, _>()?;

    let moved = vec![String::from("moved to publish 1; absent: none")];
    assert_eq!(lines, [moved.clone(), moved.clone(), moved], "it moved in the step its head moved");
    assert_eq!(standings, [None, None, None], "nothing held the group");
    assert_eq!(report, Ok((2, 1)), "its second version took the answer");
    Ok(())
}

#[test]
fn a_group_held_by_an_ask_is_recorded_by_the_guest_that_asked_and_its_steps_counted_until_it_moves()
-> Result<(), Unheard> {
    // Catches a group held by the flush left out of the heads view, recorded by another guest of it, as waiting on a
    // guest's `Later` or on mail, or its steps not counted; and one still recorded once it moved.
    let AskedAround { standings, asker, .. } = asked_around::<echo::Unasker, _>()?;

    let asked = |steps| Some((asker.clone(), Standing::Waiting { on: WaitsOn::Ask, steps }));
    assert_eq!(standings, [asked(1), asked(2), None]);
    Ok(())
}

/// A program of one part that runs guests with wasmtime and no fused hops, so each piece of mail is handled in a step
/// after the one it was sent in: the echo put as code, the roots a test makes from it, the library, and the blob of the
/// echo's second build.
struct Echoes {
    harness: Harness<Bench>,
    library: ActorRef<Library>,
    second: Bytes,
}

/// The [`Echoes`] whose roots `roots` makes in the engine from the echo's code.
fn echoes(roots: impl FnOnce(&mut Engine, &Bytes) -> Result<(), Unheard>) -> Result<Echoes, Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    roots(&mut engine, &first)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let library = harness.root::<Library>();

    Ok(Echoes { harness, library, second })
}

/// The path of the root singleton of the type `K`.
fn root_path<K: Kind>() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(K::NAME, &()))
}

/// The dropper under the key 1, a root.
fn dropper(harness: &mut Harness<Bench>) -> ActorRef<echo::Dropper> {
    let path = ActorPath::from_root(&PathSegment::new(echo::Dropper::NAME, &1_u64));
    let Some(seated) = Table::resolve(harness.host().engine().table(), &path) else {
        panic!("the program has a dropper under 1");
    };

    ActorRef::found(seated)
}

/// The line a guest logs as its group is parked on publish 1, its new state holding, where `at` says, a reference that
/// fails its check.
fn parked_holding(at: &str) -> String {
    format!("did not move to publish 1: {at} holds a reference its actor's code, once moved, does not keep; parked")
}

#[test]
fn a_reference_a_take_over_keeps_whose_actor_moves_off_its_protocol_parks_the_group_naming_the_field()
-> Result<(), Unheard> {
    // Catches a group moved though a reference a guest's new state holds no longer proves what it says: the pinner's
    // second version keeps its reference to the dropper, proven for pings, which the dropper's second version, moving
    // with it, does not take, so mail sent through it would go unhandled. And a refusal that leaves the dropper, staged
    // before the pinner, on its new code, or does not name where the pinner holds the reference.
    let Echoes { mut harness, library, second } = echoes(|engine, first| {
        engine.add_root_from::<echo::Dropper>(first, &1, &echo::MoverConfig { holds: false })?;
        let at = ActorPath::from_root(&PathSegment::new(echo::Dropper::NAME, &1_u64));
        engine.add_root_from::<echo::Pinner>(first, &(), &echo::RelyingOn { at })?;
        Ok(())
    })?;
    let (pinner, dropper) = (harness.root::<echo::Pinner>(), dropper(&mut harness));
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    assert_eq!(lines(&mut harness, pinner, Level::Error), [parked_holding("`pings`")]);
    assert_eq!(handled(probe(&mut harness, pinner)?), Ok((1, 0)), "the pinner runs its old code");
    assert_eq!(handled(probe(&mut harness, dropper)?), Ok((1, 1)), "and so does the dropper, unstaged with it");
    Ok(())
}

#[test]
fn a_reference_to_a_guest_of_the_same_group_is_checked_against_the_code_it_moves_onto() -> Result<(), Unheard> {
    // Catches a reference checked against the code its actor runs as the group is looked at, not the code it runs once
    // the group has moved: the marker's second version reads its reference to the tallier as one proven for marks
    // answered with a pong, which the tallier's second version, moving with it, answers so and its first does not, and
    // the group would be parked for a reference that holds. And a holder set left as the old code made it: the tallier
    // would still be counted on for told marks, which nothing the marker holds proves, and not for marks answered.
    let Echoes { mut harness, library, second } = echoes(|engine, first| {
        engine.add_root_from::<echo::Tallier>(first, &(), &echo::MoverConfig { holds: false })?;
        let at = root_path::<echo::Tallier>();
        engine.add_root_from::<echo::Marker>(first, &(), &echo::RelyingOn { at })?;
        Ok(())
    })?;
    let (marker, tallier) = (harness.root::<echo::Marker>(), harness.root::<echo::Tallier>());
    harness.settle();
    let before = relied_on(&mut harness, tallier);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let (mark, pong) = (KindId::of::<echo::Mark>(), KindId::of::<echo::Pong>());
    let told = Reliance { relying: Relying::told(mark), holders: 1 };
    let answered = Reliance { relying: Relying::answered(mark, &[pong]), holders: 1 };
    assert_eq!(before, [told]);
    assert_eq!(lines(&mut harness, marker, Level::Error), Vec::<String>::new());
    assert_eq!(handled(probe(&mut harness, marker)?), Ok((2, 0)), "the marker moved");
    assert_eq!(relied_on(&mut harness, tallier), [answered], "relied on for what the marker's new state proves");
    Ok(())
}

#[test]
fn a_reference_in_the_context_of_an_ask_still_out_whose_actor_moves_off_its_protocol_parks_the_group_naming_the_ask()
-> Result<(), Unheard> {
    // Catches a check that reads the new state alone: the scout's ask of the keeper keeps a reference to the dropper,
    // proven for pings, in its context, which the scout's new code would be handed with the answer, though the
    // dropper's second version, moving with it, does not take pings.
    let Echoes { mut harness, library, second } = echoes(|engine, first| {
        let config = echo::MoverConfig { holds: false };
        engine.add_root_from::<echo::Keeper>(first, &(), &config)?;
        engine.add_root_from::<echo::Dropper>(first, &1, &config)?;
        let at = ActorPath::from_root(&PathSegment::new(echo::Dropper::NAME, &1_u64));
        engine.add_root_from::<echo::Scout>(first, &(), &echo::RelyingOn { at })?;
        Ok(())
    })?;
    let scout = harness.root::<echo::Scout>();
    harness.tell(scout, &echo::AskKeeper)?;
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    assert_eq!(lines(&mut harness, scout, Level::Error), [parked_holding("the context of ask 1")]);
    assert_eq!(handled(probe(&mut harness, scout)?), Ok((1, 1)), "its old code took the answer");
    Ok(())
}

#[test]
fn a_handle_a_take_over_drops_is_let_go_of_as_its_guest_moves_and_one_in_the_context_of_an_ask_is_kept()
-> Result<(), Unheard> {
    // Catches a move that leaves a guest the resources its old state held and its new state does not, which nothing
    // can reach again and which would stay with it until it closes: the lantern's second version drops the lamps its
    // state held. And a release that reads the new state alone, which would let go of the lamp the ask's context holds,
    // which the answer hands back to the lantern's new code.
    let Echoes { mut harness, library, second } = echoes(|engine, first| {
        engine.add_root_from::<echo::Keeper>(first, &(), &echo::MoverConfig { holds: false })?;
        let lamps = vec![engine.hand(echo::Lamp { light: 1 }), engine.hand(echo::Lamp { light: 2 })];
        engine.add_root_from::<echo::Lantern>(first, &(), &echo::Lanterns { lamps })?;
        Ok(())
    })?;
    let lantern = harness.root::<echo::Lantern>();
    harness.settle();
    let before = harness.resources(lantern);
    harness.tell(lantern, &echo::AskKeeper)?;
    harness.tell(library, &Publish { blob: second })?;
    harness.step();
    let moved = (lines(&mut harness, lantern, Level::Info), harness.resources(lantern));
    harness.settle();

    let moved_line = vec![String::from("moved to publish 1; absent: lit, moved")];
    assert_eq!(before, 2);
    assert_eq!(moved, (moved_line, 1), "it keeps the lamp of the ask alone");
    assert_eq!(harness.resources(lantern), 1, "the answer handed the lamp to its new code");
    assert_eq!(lines(&mut harness, lantern, Level::Error), Vec::<String>::new());
    Ok(())
}

/// What the actor `actor` refers to is relied on for, as of the last step, when it is a live guest.
///
/// # Panics
///
/// When it is not.
fn relied_on<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>) -> Vec<Reliance> {
    let Relied::Guest { reliances, .. } = harness.relied(actor) else {
        panic!("the actor is a live guest");
    };

    reliances.all().to_vec()
}

#[test]
fn a_group_whose_guests_keep_mailing_one_another_what_their_new_code_drops_is_parked_after_the_most_flush_steps()
-> Result<(), Unheard> {
    // Catches a group held by mail its new code drops that is never parked, though its guests keep sending it: the
    // rallier and its rallied ping each other, one a step, for ever, so the group would wait on them for ever, on code
    // its publish replaced; and a park for it that does not name the guest the mail was for, or why.
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0)
        .with_most_flush_steps(most(3))
        .with_guests(Arc::new(Runtime::default()))
        .ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    engine.add_root_from::<echo::Rallier>(&first, &(), &echo::MoverConfig { holds: false })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (rallier, library) = (harness.root::<echo::Rallier>(), harness.root::<Library>());
    harness.tell(rallier, &echo::Rally)?;
    harness.tell(library, &Publish { blob: second })?;

    let mut step = || {
        harness.step();
        group_standing(&mut harness, 1).map(|(_, standing)| standing)
    };
    let standings = [step(), step(), step(), step()];
    let parked_on = group_standing(&mut harness, 1).map(|(actor, _)| actor);
    let version = probe(&mut harness, rallier)?.map(|report| report.version);

    let mailed = |steps| Some(Standing::Waiting { on: WaitsOn::Mail, steps });
    let reason = "it waited 3 steps, the most a group waits, on mail its new code does not take as its old code does";
    let parked = Some(Standing::Parked { reason: String::from(reason) });
    assert_eq!(standings, [mailed(1), mailed(2), mailed(3), parked], "it waits three steps, then is parked");
    assert_eq!(parked_on, Some(name_of(&mut harness, rallier)), "parked on the guest the last ping was for");
    assert_eq!(version, Ok(1), "a parked group keeps its old code");
    Ok(())
}

#[test]
fn a_request_whose_kind_a_guests_new_code_answers_with_another_kind_holds_its_group_until_its_old_code_answers_it()
-> Result<(), Unheard> {
    // Catches a flush that reads only whether the new code takes a request's kind: the relay's tally, asked in the step
    // the dropper's head moves, would be answered by the dropper's second version with a report, which the relay, that
    // asked for a pong as the first version answers, cannot read.
    let Relayed { mut harness, relay, dropper, library, second } = relayed(NonZeroUsize::MIN, |_, _| Ok(()))?;
    harness.tell(relay, &Count)?;
    harness.tell(library, &Publish { blob: second })?;

    harness.step();
    let held = group_standing(&mut harness, 1);
    harness.step();
    let moved = lines(&mut harness, dropper, Level::Info);
    harness.step();
    let asked = harness.ask(relay, &Taken)?;
    let tallies = match harness.answer(asked)? {
        Answered::Yes(pongs) => Ok(pongs.numbers),
        Answered::No(why) => Err(why),
    };

    let mailed = Standing::Waiting { on: WaitsOn::Mail, steps: 1 };
    assert_eq!(held, Some((name_of(&mut harness, dropper), mailed)), "the tally holds the group");
    assert_eq!(moved, ["moved to publish 1; absent: none"], "it moved once its first version answered the tally");
    assert_eq!(tallies, Ok(vec![1]), "the relay read its first version's pong");
    Ok(())
}

#[test]
fn a_group_whose_guests_sit_in_two_parts_is_held_by_mail_waiting_in_either_and_moves_whole_after() -> Result<(), Unheard>
{
    // Catches a flush that reads the mail of the part its first guest sits in alone: the ping waits for the dropper in
    // the other part, and the group would move with it, handing it to the dropper's second version, which takes no
    // pings; and a group held across parts that does not then move every guest in the same step.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let Relayed { mut harness, relay, dropper, library, second } = relayed(parts, |engine, first| {
        let config = echo::MoverConfig { holds: false };
        engine.add_root_from::<echo::Keeper>(first, &(), &config)?;
        engine.add_root_from::<echo::Asker>(first, &(), &config)?;

        Ok(())
    })?;
    let (keeper, asker) = (harness.root::<echo::Keeper>(), harness.root::<echo::Asker>());
    let parts = [asker.seated(), dropper.seated()].map(|seated| seated.seat.index() % 2);
    assert_ne!(parts[0], parts[1], "the asker, first of the group by kind, and the dropper sit in different parts");
    harness.tell(relay, &Call { n: 7 })?;
    harness.tell(library, &Publish { blob: second })?;

    harness.step();
    let held = group_standing(&mut harness, 1);
    harness.step();
    let moved = [lines(&mut harness, asker, Level::Info), lines(&mut harness, keeper, Level::Info)];
    let reports = [
        handled(probe(&mut harness, asker)?),
        handled(probe(&mut harness, dropper)?),
        handled(probe(&mut harness, keeper)?),
    ];

    let mailed = Standing::Waiting { on: WaitsOn::Mail, steps: 1 };
    assert_eq!(held, Some((name_of(&mut harness, dropper), mailed)), "the ping in the dropper's part holds the group");
    let moved_line = vec![String::from("moved to publish 1; absent: none")];
    assert_eq!(moved, [moved_line.clone(), moved_line], "the guests in the other part moved in the same step");
    assert_eq!(
        reports,
        [Ok((2, 0)), Ok((2, 2)), Ok((2, 1))],
        "every guest runs its new code, the dropper's count kept"
    );
    Ok(())
}

#[test]
fn a_group_whose_guests_keep_asking_one_another_what_their_new_code_does_not_take_is_parked_after_the_most_flush_steps()
-> Result<(), Unheard> {
    // Catches a group held by an ask its guests keep out of one another that is never parked: the nagger asks the
    // keeper again each time its first version takes the answer, which its second has no handler for, so the group
    // would wait on it for ever; and a park for it that does not name the guest that asked, or why.
    let Asking { mut harness, asker: nagger, library, second } = asking::<echo::Nagger>(most(3))?;
    harness.tell(nagger, &echo::AskKeeper)?;
    harness.tell(library, &Publish { blob: second })?;

    let mut step = || {
        harness.step();
        group_standing(&mut harness, 1)
    };
    let standings = [step(), step(), step(), step()];
    let version = probe(&mut harness, nagger)?.map(|report| report.version);

    let nagger_name = name_of(&mut harness, nagger);
    let asked = |steps| Some((nagger_name.clone(), Standing::Waiting { on: WaitsOn::Ask, steps }));
    let reason =
        "it waited 3 steps, the most a group waits, on an answer its new code does not take as its old code does";
    let parked = Some((nagger_name.clone(), Standing::Parked { reason: String::from(reason) }));
    assert_eq!(standings, [asked(1), asked(2), asked(3), parked], "it waits three steps, then is parked");
    assert_eq!(version, Ok(1), "a parked group keeps its old code");
    Ok(())
}

#[test]
fn steps_a_group_waits_on_a_guests_later_between_steps_held_by_its_guests_mail_do_not_count_toward_the_most()
-> Result<(), Unheard> {
    // Catches a step waited on `Later` counted toward the most a group waits on what its guests send one another: the
    // mover holds every other step while the rallier and its rallied keep pinging, so the group would be parked after
    // the second step held by a ping, though it waited on pings two steps, the most.
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0)
        .with_most_flush_steps(most(2))
        .with_guests(Arc::new(Runtime::default()))
        .ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    engine.add_root_from::<echo::Mover>(&first, &(), &echo::MoverConfig { holds: true })?;
    engine.add_root_from::<echo::Rallier>(&first, &(), &echo::MoverConfig { holds: false })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (mover, rallier, library) =
        (harness.root::<echo::Mover>(), harness.root::<echo::Rallier>(), harness.root::<Library>());
    harness.tell(rallier, &echo::Rally)?;
    harness.tell(library, &Publish { blob: second })?;

    let step = |harness: &mut Harness<Bench>| {
        harness.step();
        group_standing(harness, 1).map(|(_, standing)| standing)
    };
    let mut standings = vec![step(&mut harness)];
    for _ in 0..2 {
        harness.tell(mover, &echo::LetGo)?;
        standings.push(step(&mut harness));
        harness.tell(mover, &echo::Hold)?;
        standings.push(step(&mut harness));
    }
    harness.tell(mover, &echo::LetGo)?;
    standings.push(step(&mut harness));

    let later = |steps| Some(Standing::Waiting { on: WaitsOn::Later, steps });
    let mailed = |steps| Some(Standing::Waiting { on: WaitsOn::Mail, steps });
    let reason = "it waited 2 steps, the most a group waits, on mail its new code does not take as its old code does";
    let parked = Some(Standing::Parked { reason: String::from(reason) });
    let expected = [later(1), mailed(2), later(3), mailed(4), later(5), parked];
    assert_eq!(standings, expected, "only the steps held by pings count");
    Ok(())
}

#[test]
fn a_group_held_by_an_ask_of_an_actor_outside_it_is_not_parked_however_long_it_waits() -> Result<(), Unheard> {
    // Catches a step held by an ask of an actor outside the group counted toward the most a group waits: the keeper
    // runs the head already, so it is outside the group, and the unasker's ask of it waits two steps, past the most of
    // one, which would park the group though the ask ends without its doing.
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0)
        .with_most_flush_steps(most(1))
        .with_guests(Arc::new(Runtime::default()))
        .ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    let config = echo::MoverConfig { holds: false };
    engine.add_root_from::<echo::Keeper>(&second, &(), &config)?;
    engine.add_root_from::<echo::Unasker>(&first, &(), &config)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (unasker, library) = (harness.root::<echo::Unasker>(), harness.root::<Library>());
    harness.tell(unasker, &echo::AskKeeper)?;
    harness.tell(library, &Publish { blob: second })?;

    let mut step = || {
        harness.step();
        group_standing(&mut harness, 1).map(|(_, standing)| standing)
    };
    let standings = [step(), step(), step()];
    let report = handled(probe(&mut harness, unasker)?);

    let asked = |steps| Some(Standing::Waiting { on: WaitsOn::Ask, steps });
    assert_eq!(standings, [asked(1), asked(2), None], "it waited on the keeper's answer, then moved");
    assert_eq!(report, Ok((2, 1)), "its second version answers, its first having taken the report");
    Ok(())
}

/// A program of one part that runs guests with wasmtime and no fused hops: the mover, and the onlooker, made from the
/// echo, the onlooker watching the mover; the library; and the blob of the echo's second build.
struct Onlooking {
    harness: Harness<Bench>,
    mover: ActorRef<echo::Mover>,
    onlooker: ActorRef<echo::Onlooker>,
    library: ActorRef<Library>,
    second: Bytes,
}

/// The [`Onlooking`] program, a step after the onlooker was told to watch the mover.
fn onlooking() -> Result<Onlooking, Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    let config = echo::MoverConfig { holds: false };
    engine.add_root_from::<echo::Mover>(&first, &(), &config)?;
    engine.add_root_from::<echo::Onlooker>(&first, &(), &config)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (mover, onlooker, library) =
        (harness.root::<echo::Mover>(), harness.root::<echo::Onlooker>(), harness.root::<Library>());
    let at = ActorPath::from_root(&PathSegment::new(echo::Mover::NAME, &()));
    harness.tell(onlooker, &echo::Look { at })?;
    harness.step();

    Ok(Onlooking { harness, mover, onlooker, library, second })
}

#[test]
fn a_guest_that_watches_a_live_actor_parks_its_group_when_its_new_code_has_no_handler_for_endings()
-> Result<(), Unheard> {
    // Catches a group moved while a guest watches an actor still live, on new code with no handler for endings: the
    // mover's ending would be handed to the onlooker's second version, which would trap, ending every actor of its
    // instance; and a park that does not name the onlooker, or why.
    let Onlooking { mut harness, onlooker, library, second, .. } = onlooking()?;
    harness.tell(library, &Publish { blob: second })?;

    harness.step();
    let standing = group_standing(&mut harness, 1);
    let version = probe(&mut harness, onlooker)?.map(|report| report.version);

    let reason = String::from("it watches an actor whose ending its new code has no handler for");
    assert_eq!(standing, Some((name_of(&mut harness, onlooker), Standing::Parked { reason })));
    assert_eq!(version, Ok(1), "a parked group keeps its old code");
    Ok(())
}

#[test]
fn an_ending_on_its_way_to_a_guest_whose_new_code_has_no_handler_for_endings_holds_its_group_until_its_old_code_takes_it()
-> Result<(), Unheard> {
    // Catches a flush that passes over endings: the mover's ending, on its way to the onlooker as its head moves, would
    // be handed to the onlooker's second version, which has no handler for endings, and its instance would trap.
    let Onlooking { mut harness, mover, onlooker, library, second } = onlooking()?;
    harness.tell(mover, &echo::Shut)?;
    harness.step();
    harness.tell(library, &Publish { blob: second })?;

    harness.step();
    let held = group_standing(&mut harness, 1);
    harness.step();
    let moved = lines(&mut harness, onlooker, Level::Info);
    let report = handled(probe(&mut harness, onlooker)?);

    let ending = Standing::Waiting { on: WaitsOn::Ending, steps: 1 };
    assert_eq!(held, Some((name_of(&mut harness, onlooker), ending)), "the ending holds the group");
    assert_eq!(moved, ["moved to publish 1; absent: none"], "it moved once its first version took the ending");
    assert_eq!(report, Ok((2, 1)), "its second version answers, having counted the ending");
    Ok(())
}

#[test]
fn a_guest_subscribed_to_a_stage_its_new_code_has_no_handler_for_parks_its_group() -> Result<(), Unheard> {
    // Catches a group moved while a guest is subscribed to a stage its new code has no handler for: the next tick
    // would be handed to the tocker's second version, which would trap, ending every actor of its instance; and a park
    // that does not name the tocker, or the stage.
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0)
        .with_cycle::<(Tick,)>()
        .with_guests(Arc::new(Runtime::default()))
        .ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("the echo guest's builds are fit to run");
    };
    engine.add_root_from::<echo::Tocker>(&first, &(), &echo::MoverConfig { holds: false })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (tocker, library) = (harness.root::<echo::Tocker>(), harness.root::<Library>());
    harness.tell(library, &Publish { blob: second })?;

    harness.step();
    let standing = group_standing(&mut harness, 1);
    let version = probe(&mut harness, tocker)?.map(|report| report.version);

    let tick = u64::from_le_bytes(KindId::of::<Tick>().plain_bytes());
    let reason = format!("it is subscribed to the stage of kind {tick:#018x}, which its new code has no handler for");
    assert_eq!(standing, Some((name_of(&mut harness, tocker), Standing::Parked { reason })));
    assert_eq!(version, Ok(1), "a parked group keeps its old code");
    Ok(())
}
