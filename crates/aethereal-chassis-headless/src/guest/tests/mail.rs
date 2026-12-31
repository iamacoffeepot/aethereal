use super::*;
use crate::scratch::Scratch;
use crate::wasm::{Origin as LoadedFrom, cached};

#[test]
fn a_native_actor_and_a_guest_answer_each_other() {
    // Catches mail lost on its way into a guest or out of it, a guest's reply that does not reach its sender, and
    // a section that does not declare the guest's handler, which its host would refuse the mail for.
    let Some(parts) = NonZeroUsize::new(4) else {
        panic!("four is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 64));
    let Ok(_) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let Ok(pinger) = engine.add_root::<Pinger>(&(), Volley { pings: 9 }) else {
        panic!("the pinger begins");
    };
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    assert_eq!(state::<Pinger>(&engine, pinger).pongs, 10);
}

/// The protocol the echo guest is asked through: a ping, answered with a pong.
#[protocol(echo::Ping(answers = echo::Pong))]
pub(super) struct Pings;

/// What a questioner keeps until its ping is answered: which ping it was.
#[derive(Plain)]
#[kind(name = "aether.test.which")]
pub(super) struct Which {
    pub(super) at: u64,
}

/// A native actor that spawns the echo guest from its code and asks it two pings, keeping which each was, and keeps
/// what it was answered: each pong with what it kept for its ping.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.questioner")]
struct Questioner {
    code: Bytes,
    questioned: Vec<(u64, u64)>,
}

#[actor(spawns(echo::Echo))]
impl Questioner {
    fn begin(questioner: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(turn.me()).send(&Volley { pings: 2 })?;

        Ok(questioner)
    }

    #[tell]
    fn volley(&mut self, volley: Volley, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(echo) = turn.spawn_from::<echo::Echo>(Origin::Blob(&self.code), &(), &echo::EchoConfig) else {
            return Ok(());
        };
        for at in 0..volley.pings {
            turn.to(echo.protocol::<Pings>()).ask(&echo::Ping { n: at * 10 }, &Which { at })?;
        }

        Ok(())
    }

    #[answer]
    fn pong(&mut self, (pong, which): (Answered<echo::Pong>, Which)) -> Result<(), Fault> {
        let Answered::Yes(pong) = pong else {
            return Ok(());
        };
        self.questioned.push((pong.n, which.at));

        Ok(())
    }
}

#[test]
fn a_guest_answers_a_native_actors_request() {
    // Catches a guest's reply to a request that its host sends on as plain mail, which the asker cannot place,
    // and an answer tied to the wrong one of two requests.
    let Some(parts) = NonZeroUsize::new(4) else {
        panic!("four is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 64));
    let Ok(questioner) = engine.add_root::<Questioner>(&(), Questioner { code, questioned: Vec::new() }) else {
        panic!("the questioner begins");
    };
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    assert_eq!(state::<Questioner>(&engine, questioner).questioned, [(0, 0), (10, 1)]);
}

#[test]
fn guest_code_kept_compiled_by_one_runtime_loads_in_a_fresh_one_and_answers_after_its_epoch_moved() {
    // Catches a runtime made with a cache directory that writes nothing to it, or keys its code apart from a fresh
    // runtime's, so every launch compiles its bundled guests again; and a guest's instance left unarmed on its engine,
    // which checks its epoch, so the guest traps at its first check once anything has moved the epoch.
    let scratch = Scratch::new("guests");
    let compiled = Runtime::with_cache_dir(scratch.root().to_path_buf());
    assert!(Guests::compile(&compiled, ECHO).is_ok(), "the echo guest is fit to run");
    assert_eq!(cached(scratch.root()), 1);
    let fresh = Arc::new(Runtime::with_cache_dir(scratch.root().to_path_buf()));
    let (engine_of_fresh, disk) = fresh.compiler();
    let loaded = compile(engine_of_fresh, disk, ECHO).map(|(_, origin)| origin);
    assert!(matches!(loaded, Ok(LoadedFrom::Loaded)), "the fresh runtime loads the echo guest: {loaded:?}");
    engine_of_fresh.increment_epoch();

    let (mut engine, code) = with_echo_on(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0), fresh);
    let Ok(questioner) = engine.add_root::<Questioner>(&(), Questioner { code, questioned: Vec::new() }) else {
        panic!("the questioner begins");
    };
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    assert_eq!(state::<Questioner>(&engine, questioner).questioned, [(0, 0), (10, 1)]);
    assert_eq!(cached(scratch.root()), 1);
}

/// What a petitioner was answered: which request it was, and its answer's number or why it had none.
type Petitioned = (u64, Result<u64, Unanswered>);

/// What a petitioner is made from: the steward guest's code, and how the steward is to release what it holds.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.petitioning")]
struct Petitioning {
    code: Bytes,
    how: u64,
}

/// A native actor that spawns the steward guest from its code, asks it a ping, a weighing and a ping, one after
/// another, and tells it how to release them, keeping what it was answered.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.petitioner")]
struct Petitioner {
    petitioning: Petitioning,
    petitioned: Vec<Petitioned>,
}

#[actor(key = u64, spawns(echo::Steward))]
impl Petitioner {
    fn begin(petitioning: Petitioning, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(turn.me()).send(&Volley { pings: 2 })?;

        Ok(Self { petitioning, petitioned: Vec::new() })
    }

    #[tell]
    fn volley(&mut self, _: Volley, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Petitioning { code, how } = &self.petitioning;
        let Ok(steward) = turn.spawn_from::<echo::Steward>(Origin::Blob(code), &(), &echo::EchoConfig) else {
            return Err(Fault::new(&Doom)?);
        };
        // Held in one call into the guest, each answered with its own kind.
        turn.to(steward.protocol::<echo::Pings>()).ask(&echo::Ping { n: 0 }, &Which { at: 0 })?;
        turn.to(steward.protocol::<echo::Weighs>()).ask(&echo::Weigh { n: 5 }, &Which { at: 1 })?;
        turn.to(steward.protocol::<echo::Pings>()).ask(&echo::Ping { n: 20 }, &Which { at: 2 })?;
        turn.to(steward).send(&echo::Release { how: *how })?;

        Ok(())
    }

    #[answer]
    fn pong(&mut self, (pong, which): (Answered<echo::Pong>, Which)) -> Result<(), Fault> {
        let answered = match pong {
            Answered::Yes(pong) => Ok(pong.n),
            Answered::No(why) => Err(why),
        };
        self.petitioned(which.at, answered);

        Ok(())
    }

    #[answer]
    fn weight(&mut self, (weight, which): (Answered<echo::Weight>, Which)) -> Result<(), Fault> {
        let answered = match weight {
            Answered::Yes(weight) => Ok(weight.n),
            Answered::No(why) => Err(why),
        };
        self.petitioned(which.at, answered);

        Ok(())
    }
}

impl Petitioner {
    /// Keeps what became of the request it asked `at`th.
    fn petitioned(&mut self, at: u64, answered: Result<u64, Unanswered>) {
        self.petitioned.push((at, answered));
    }
}

#[test]
fn a_guest_holds_a_request_and_its_asker_hears_what_became_of_it() {
    // Catches a guest's hold its host does not file, or files as the hold of another turn of the call, an answer to a held request its host sends as plain mail or
    // as a reply to the item, a held request dropped in the guest that its asker never hears of, one the guest
    // closed on that is never said to have ended, one written into a request's context and read back that is
    // let go of as its first value is dropped, and an answer from the guest's closing turn its host refuses or
    // the engine sends as well as saying the guest ended.
    for (parts, hops) in [(1, 0), (1, 64), (4, 0), (4, 64)] {
        let Some(parts) = NonZeroUsize::new(parts) else {
            panic!("no engine has no parts");
        };
        let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, hops));
        let mut petitioners = Vec::new();
        for how in 0..5 {
            let petitioning = Petitioning { code: code.clone(), how };
            let Ok(petitioner) = engine.add_root::<Petitioner>(&how, petitioning) else {
                panic!("the petitioner begins");
            };
            petitioners.push((how, petitioner));
        }
        let clock = Monotonic::new();
        while !engine.is_idle() {
            engine.step(Time::ZERO, WallTime::ZERO, &clock);
        }

        let mut petitioned = Vec::new();
        for (how, petitioner) in petitioners {
            let answered = &state::<Petitioner>(&engine, petitioner).petitioned;
            petitioned.extend(answered.iter().map(|(at, answer)| (how, *at, *answer)));
        }
        petitioned.sort_by_key(|(how, at, _)| (*how, *at));
        let (unreplied, ended) = (Err(Unanswered::Unreplied), Err(Unanswered::Ended));
        let expected = [
            (0, 0, Ok(100)),
            (0, 1, Ok(105)),
            (0, 2, Ok(120)),
            (1, 0, unreplied),
            (1, 1, unreplied),
            (1, 2, unreplied),
            (2, 0, ended),
            (2, 1, ended),
            (2, 2, ended),
            (3, 0, Ok(200)),
            (3, 1, Ok(305)),
            (3, 2, Ok(220)),
            (4, 0, Ok(400)),
            (4, 1, Ok(405)),
            (4, 2, Ok(420)),
        ];
        assert_eq!(petitioned, expected, "{parts} parts, {hops} hops");
    }
}

/// A native actor that spawns the shelver guest from its code and pings it, keeping what it is told: each pong's
/// number, and a hundred and each book's length.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.shelving")]
struct Shelving {
    shelved: Vec<u64>,
}

#[actor(spawns(echo::Shelver))]
impl Shelving {
    fn begin(inquiring: Inquiring, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(shelver) = turn.spawn_from::<echo::Shelver>(Origin::Blob(&inquiring.code), &(), &echo::EchoConfig)
        else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(shelver).send(&echo::Ping { n: 3 })?;

        Ok(Self { shelved: Vec::new() })
    }

    #[tell]
    fn pong(&mut self, pong: echo::Pong) -> Result<(), Fault> {
        self.shelved.push(pong.n);

        Ok(())
    }

    #[tell]
    fn book(&mut self, book: echo::Book, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let len = 100 + turn.read(&book.blob).len() as u64;
        self.shelved.push(len);

        Ok(())
    }
}

#[test]
fn a_guest_s_run_of_mail_after_other_mail_holds_its_own_references() {
    // Catches the references in a guest's run of mail placed among the call's sends from the run's own first,
    // which pins the blobs of a run that does not come first on other mail.
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let Ok(shelving) = engine.add_root::<Shelving>(&(), Inquiring { code }) else {
        panic!("the shelving begins");
    };
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    assert_eq!(state::<Shelving>(&engine, shelving).shelved, [3, 103, 104]);
}

/// What a guest heard of each request it asked, by which it was: its pong's number, or why it had none.
type Heard = (u64, Result<u64, Unanswered>);

/// A native actor that spawns the querent guest from its code and has it ask, keeping what it hears: once more
/// when it hears its first query's last request went unanswered.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.inquirer")]
struct Inquirer {
    querent: ActorRef<echo::Querent>,
    heard: Vec<Heard>,
}

/// What an inquirer is made from: the querent guest's code.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.inquiring")]
struct Inquiring {
    code: Bytes,
}

#[actor(spawns(echo::Querent))]
impl Inquirer {
    fn begin(inquiring: Inquiring, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(querent) = turn.spawn_from(Origin::Blob(&inquiring.code), &(), &echo::EchoConfig) else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(querent).send(&echo::Query { first: 0, pings: 2 })?;

        Ok(Self { querent, heard: Vec::new() })
    }

    #[tell]
    fn heard(&mut self, heard: echo::Heard, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        // A second query, asked in a later call into the guest than the first.
        let is_first_done = matches!(heard, echo::Heard::No { at: 2, .. });
        if is_first_done {
            turn.to(self.querent).send(&echo::Query { first: 3, pings: 1 })?;
        }
        let heard = match heard {
            echo::Heard::Pong { at, n } => (at, Ok(n)),
            echo::Heard::No { at, why } => (at, Err(why)),
        };
        self.heard.push(heard);

        Ok(())
    }
}

#[test]
fn a_guest_asks_and_is_handed_what_became_of_each_request_with_what_it_kept() {
    // Catches a guest's request its host sends on as a tell, an answer handed into a guest as plain mail, which
    // its answer handler never sees, a context lost or tied to the wrong request on the way back in, a call's
    // requests filed with the contexts of an earlier call's, and an unanswered request whose word never reaches
    // the guest's handler.
    // In one part and in several, each piece of mail waiting its turn and handed on as it is sent.
    for (parts, hops) in [(1, 0), (1, 64), (4, 0), (4, 64)] {
        let Some(parts) = NonZeroUsize::new(parts) else {
            panic!("no engine has no parts");
        };
        let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, hops));
        let Ok(inquirer) = engine.add_root::<Inquirer>(&(), Inquiring { code }) else {
            panic!("the inquirer begins");
        };
        let clock = Monotonic::new();
        while !engine.is_idle() {
            engine.step(Time::ZERO, WallTime::ZERO, &clock);
        }

        let mut heard = state::<Inquirer>(&engine, inquirer).heard.clone();
        heard.sort_by_key(|(at, _)| *at);
        let unreplied = Err(Unanswered::Unreplied);
        let expected = [(0, Ok(0)), (1, Ok(10)), (2, unreplied), (3, Ok(30)), (4, unreplied)];
        assert_eq!(heard, expected, "{parts} parts, {hops} hops");
    }
}

/// A native actor that spawns the opener guest from its code, which stands up one more beneath it, and that one a
/// native inlet, keeping what they hear of the request each asked as it began, by which it was.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.opening")]
struct Opening {
    opened: Vec<Heard>,
}

#[actor(spawns(echo::Opener))]
impl Opening {
    fn begin(inquiring: Inquiring, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let opening = echo::Opening { n: 3, below: 1 };
        let Ok(_) = turn.spawn_from::<echo::Opener>(Origin::Blob(&inquiring.code), &3, &opening) else {
            return Err(Fault::new(&Doom)?);
        };

        Ok(Self { opened: Vec::new() })
    }

    #[tell]
    fn heard(&mut self, heard: echo::Heard) -> Result<(), Fault> {
        let heard = match heard {
            echo::Heard::Pong { at, n } => (at, Ok(n)),
            echo::Heard::No { at, why } => (at, Err(why)),
        };
        self.opened.push(heard);

        Ok(())
    }
}

#[test]
fn a_guest_asks_in_its_begin_and_so_does_a_child_its_begin_stands_up() {
    // Catches a request a guest's `begin` asked that its host refuses, as only a turn that handles an item asked
    // before, one asked by a child the guest stood up in its own code taken for its parent's, one asked by a native
    // child its host began apart lost as that `begin` is taken in, and any filed beside an actor that never asked
    // it.
    for (parts, hops) in [(1, 0), (1, 64), (4, 0), (4, 64)] {
        let Some(parts) = NonZeroUsize::new(parts) else {
            panic!("no engine has no parts");
        };
        let engine = Engine::new(parts, 1024, 0, 1 << 21, hops).with_links(Links::default().with::<echo::Inlet>());
        let (mut engine, code) = with_echo(engine);
        let Ok(opening) = engine.add_root::<Opening>(&(), Inquiring { code }) else {
            panic!("the opening begins");
        };
        let clock = Monotonic::new();
        while !engine.is_idle() {
            engine.step(Time::ZERO, WallTime::ZERO, &clock);
        }

        let mut opened = state::<Opening>(&engine, opening).opened.clone();
        opened.sort_by_key(|(at, _)| *at);
        assert_eq!(opened, [(3, Ok(3)), (4, Ok(4)), (5, Ok(5))], "{parts} parts, {hops} hops");
    }
}

/// A native actor that spawns the stasher guest from its code and has it stash a blob of three bytes, keeping what
/// it hears: how many bytes the blob it kept held, and its pong's number.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.stashing")]
struct Stashing {
    stashed: Vec<Heard>,
}

#[actor(spawns(echo::Stasher))]
impl Stashing {
    fn begin(inquiring: Inquiring, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(stasher) = turn.spawn_from::<echo::Stasher>(Origin::Blob(&inquiring.code), &(), &echo::EchoConfig)
        else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(stasher).send(&echo::Stash { len: 3 })?;

        Ok(Self { stashed: Vec::new() })
    }

    #[tell]
    fn heard(&mut self, heard: echo::Heard) -> Result<(), Fault> {
        let heard = match heard {
            echo::Heard::Pong { at, n } => (at, Ok(n)),
            echo::Heard::No { at, why } => (at, Err(why)),
        };
        self.stashed.push(heard);

        Ok(())
    }
}

#[test]
fn a_blob_a_guest_s_context_refers_to_is_kept_and_offered_back_with_its_answer() {
    // Catches a guest's context whose blobs its host pins nothing for, freed once the guest lets go of its own
    // reference, and a context handed back without offering them, which takes its reference read back for one
    // the guest's code forged.
    for (parts, hops) in [(1, 0), (1, 64), (4, 0), (4, 64)] {
        let Some(parts) = NonZeroUsize::new(parts) else {
            panic!("no engine has no parts");
        };
        let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, hops));
        let Ok(stashing) = engine.add_root::<Stashing>(&(), Inquiring { code }) else {
            panic!("the stashing begins");
        };
        let clock = Monotonic::new();
        while !engine.is_idle() {
            engine.step(Time::ZERO, WallTime::ZERO, &clock);
        }

        assert_eq!(state::<Stashing>(&engine, stashing).stashed, [(3, Ok(0))], "{parts} parts, {hops} hops");
    }
}

/// The word to a lender to lend its nester a book.
#[derive(Plain)]
#[kind(name = "aether.test.lend")]
struct Lend;

/// A native actor that spawns the nester guest from its code, then puts a blob of three bytes and mails it to the
/// nester in a turn of its own, keeping none of it, and keeps each pong it is told.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.lender")]
struct Lender {
    nester: ActorRef<echo::Nester>,
    lent: Vec<u64>,
}

#[actor(spawns(echo::Nester))]
impl Lender {
    fn begin(inquiring: Inquiring, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(nester) = turn.spawn_from(Origin::Blob(&inquiring.code), &(), &echo::EchoConfig) else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(turn.me()).send(&Lend)?;

        Ok(Self { nester, lent: Vec::new() })
    }

    #[tell]
    fn lend(&mut self, _: Lend, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(blob) = turn.put(vec![7; 3]) else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(self.nester).send(&echo::Book { blob })?;

        Ok(())
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.lent.push(pong.n);

        Ok(())
    }
}

#[test]
fn a_blob_mailed_to_a_guest_and_handed_on_in_a_native_child_s_config_is_kept_and_offered() {
    // Catches mail a guest is handed, as a hop or as it waited, whose blobs its host does not offer the call, which
    // takes the reference the guest reads for one it forged; and a config a guest hands a native child read
    // without the pins its birth carries, so the child takes no reference to the blob it was made from.
    for (parts, hops) in [(1, 0), (1, 64), (4, 0), (4, 64)] {
        let Some(parts) = NonZeroUsize::new(parts) else {
            panic!("no engine has no parts");
        };
        let engine = Engine::new(parts, 1024, 0, 1 << 21, hops).with_links(Links::default().with::<echo::Nestling>());
        let (mut engine, code) = with_echo(engine);
        let Ok(lender) = engine.add_root::<Lender>(&(), Inquiring { code }) else {
            panic!("the lender begins");
        };
        let clock = Monotonic::new();
        while !engine.is_idle() {
            engine.step(Time::ZERO, WallTime::ZERO, &clock);
        }

        assert_eq!(state::<Lender>(&engine, lender).lent, [203], "{parts} parts, {hops} hops");
    }
}

/// The word to close, as the echo guest declares it.
#[derive(Plain)]
#[kind(name = "aether.guest.shut")]
struct Shut;

/// A native actor that asks the echo guest a ping, tells it to close, and asks it another ping, all in its `begin`,
/// and counts the pongs it is answered with.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.closer")]
struct Closer {
    pongs: u64,
}

#[actor]
impl Closer {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let echo = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.echo"), &()));
        let Some(found) = turn.resolve(&echo) else {
            return Err(Fault::new(&Doom)?);
        };
        let (Some(pings), Some(shuts)) = (turn.cast::<Pings>(found), turn.cast::<(Shut,)>(found)) else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(pings).ask(&echo::Ping { n: 0 }, &Which { at: 0 })?;
        turn.to(shuts).send(&Shut)?;
        turn.to(pings).ask(&echo::Ping { n: 0 }, &Which { at: 1 })?;

        Ok(Self { pongs: 0 })
    }

    #[answer]
    fn pong(&mut self, (pong, _): (Answered<echo::Pong>, Which)) -> Result<(), Fault> {
        if let Answered::Yes(_) = pong {
            self.pongs += 1;
        }

        Ok(())
    }
}

#[test]
fn a_guest_that_closes_answers_nothing_after() {
    // Catches a guest's close lost on its way out of the guest: the echo would then be asked for the turn of the
    // ping after it, which the guest did not run, and fail.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(echo) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let Ok(closer) = engine.add_root::<Closer>(&(), Volley { pings: 0 }) else {
        panic!("the closer begins");
    };
    let Some(seat) = engine.table().seat(echo) else {
        panic!("the echo is seated");
    };
    let echo = Seated { id: echo, seat };
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    let failed = engine.log(echo).any(|entry| matches!(entry, aethereal_actor::Entry::Failed(_)));
    assert!(!failed, "the echo closed, and did not fail");
    assert_eq!(state::<Closer>(&engine, closer).pongs, 1);
}

#[test]
fn a_guest_s_memory_is_counted_and_named_by_its_first_actor() {
    // Catches an instance whose memory the engine never measures, or names by no actor, so the band's guest meter
    // reads none while a guest runs (ADR-0053).
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(echo) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let Some(path) = engine.table().path(echo) else {
        panic!("the echo stands at a path");
    };

    let figures = engine.engine_stats();

    let named = figures.largest_guests.first().map(|guest| (guest.actor.clone(), guest.actors));
    assert!(figures.guest_bytes > 0, "{figures:?}");
    assert_eq!(named, Some((aethereal_actor::ActorName::Path(path), 1)));
}

/// A native actor that asks the echo guest a ping once as it begins, and keeps the number of each pong it is
/// answered with, its own or another's.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.caller")]
struct Caller {
    key: u64,
    answered: Vec<u64>,
}

#[actor(key = u64)]
impl Caller {
    fn begin(volley: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let echo = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.echo"), &()));
        if let Some(echo) = turn.resolve(&echo).and_then(|found| turn.cast::<Pings>(found)) {
            turn.to(echo).ask(&echo::Ping { n: volley.pings }, &Which { at: volley.pings })?;
        }

        Ok(Self { key: volley.pings, answered: Vec::new() })
    }

    #[answer]
    fn pong(&mut self, (pong, _): (Answered<echo::Pong>, Which)) -> Result<(), Fault> {
        if let Answered::Yes(pong) = pong {
            self.answered.push(pong.n);
        }

        Ok(())
    }
}

#[test]
fn each_of_a_batch_of_callers_is_answered_once() {
    // Catches a turn handed back what another turn of its batch sent, a send handed back twice or not at all, and
    // an item written over another as the inbox grows while a batch is written into it.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(_) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let mut callers = Vec::new();
    for key in 0..50 {
        let Ok(caller) = engine.add_root::<Caller>(&key, Volley { pings: key }) else {
            panic!("a caller begins");
        };
        callers.push(caller);
    }
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    let answered: Vec<(u64, Vec<u64>)> = callers
        .into_iter()
        .map(|caller| state::<Caller>(&engine, caller))
        .map(|caller| (caller.key, caller.answered.clone()))
        .collect();
    let each_its_own: Vec<(u64, Vec<u64>)> = (0..50).map(|key| (key, vec![key])).collect();
    assert_eq!(answered, each_its_own);
}

/// A native actor that tells the mirror guest to close, and volleys with the echo guest, both of one blob, asking
/// it a ping again on each pong while it has pings left, and counting the pongs it is answered with.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.volleyer")]
pub(super) struct Volleyer {
    echo: ProtocolRef<Pings>,
    pub(super) pongs: u64,
}

#[actor]
impl Volleyer {
    fn begin(volley: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mirror = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.mirror"), &()));
        let echo = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.echo"), &()));
        if let Some(mirror) = turn.resolve(&mirror).and_then(|found| turn.cast::<(Shut,)>(found)) {
            turn.to(mirror).send(&Shut)?;
        }
        let Some(echo) = turn.resolve(&echo).and_then(|found| turn.cast::<Pings>(found)) else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(echo).ask(&echo::Ping { n: volley.pings }, &Which { at: volley.pings })?;

        Ok(Self { echo, pongs: 0 })
    }

    #[answer]
    fn pong(&mut self, (pong, _): (Answered<echo::Pong>, Which), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(pong) = pong else {
            return Ok(());
        };
        self.pongs += 1;
        if pong.n > 0 {
            let n = pong.n - 1;
            turn.to(self.echo).ask(&echo::Ping { n }, &Which { at: n })?;
        }

        Ok(())
    }
}

/// A native actor that asks the timekeeper guest the time as it begins, and keeps the time it was last told.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.time_asker")]
struct TimeAsker {
    told: u64,
}

#[actor]
impl TimeAsker {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let keeper = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.timekeeper"), &()));
        if let Some(keeper) = turn.resolve(&keeper).and_then(|found| turn.cast::<(Ping,)>(found)) {
            turn.to(keeper).send(&Ping { n: 0 })?;
        }

        Ok(Self { told: 0 })
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.told = pong.n;

        Ok(())
    }
}

#[test]
fn a_guest_s_turn_reads_the_time_its_step_was_given() {
    // Catches a guest's host answering its call out for the time with anything but the step's.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(_) = engine.add_root_from::<echo::Timekeeper>(&code, &(), &echo::EchoConfig) else {
        panic!("the timekeeper begins");
    };
    let Ok(asker) = engine.add_root::<TimeAsker>(&(), Volley { pings: 0 }) else {
        panic!("the asker begins");
    };
    let clock = Monotonic::new();
    engine.step(Time::from_nanos(5), WallTime::ZERO, &clock);
    engine.step(Time::from_nanos(9), WallTime::ZERO, &clock);

    assert_eq!(state::<TimeAsker>(&engine, asker).told, 5);
}

/// A native actor that asks the timekeeper guest its wall time as it begins, and keeps the wall time it was last told,
/// in milliseconds since the Unix epoch.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.wall_time_asker")]
struct WallTimeAsker {
    told: u64,
}

#[actor]
impl WallTimeAsker {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let keeper = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.timekeeper"), &()));
        if let Some(keeper) = turn.resolve(&keeper).and_then(|found| turn.cast::<(echo::WallPing,)>(found)) {
            turn.to(keeper).send(&echo::WallPing)?;
        }

        Ok(Self { told: 0 })
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.told = pong.n;

        Ok(())
    }
}

#[test]
fn a_guest_s_turn_reads_the_wall_time_its_step_was_given() {
    // Catches a guest's host answering its call out for the wall time with anything but the step's: the step's time,
    // the epoch, or its own wall clock.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(_) = engine.add_root_from::<echo::Timekeeper>(&code, &(), &echo::EchoConfig) else {
        panic!("the timekeeper begins");
    };
    let Ok(asker) = engine.add_root::<WallTimeAsker>(&(), Volley { pings: 0 }) else {
        panic!("the asker begins");
    };
    let clock = Monotonic::new();
    engine.step(Time::from_nanos(5), WallTime::from_millis(1_700_000_000_123), &clock);
    engine.step(Time::from_nanos(9), WallTime::from_millis(1_700_000_000_456), &clock);

    assert_eq!(state::<WallTimeAsker>(&engine, asker).told, 1_700_000_000_123);
}

#[test]
fn a_guest_subscribes_to_the_lifecycle_and_asks_the_program_to_stop() {
    // Catches a guest's subscriptions and its request to stop going unread by its host: the guest would be sent no
    // stage, and the program would not stop.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(starter) = engine.add_root_from::<echo::Starter>(&code, &(), &echo::EchoConfig) else {
        panic!("the starter begins");
    };
    let Some(seat) = engine.table().seat(starter) else {
        panic!("the starter is seated");
    };
    let starter = Seated { id: starter, seat };
    engine.start();
    let clock = Monotonic::new();
    for _ in 0..8 {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    assert_eq!(engine.lifecycle(), aethereal_substrate::Lifecycle::Stopped(aethereal_substrate::Halted::Quit));
    let said: Vec<&str> = engine
        .log(starter)
        .filter_map(|entry| match entry {
            aethereal_actor::Entry::Line { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["started", "stopping"]);
}

/// A native actor that spawns a ticker from the echo's blob as it begins, and logs whether its engine made it.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.breeder")]
pub(super) struct Breeder {
    pub(super) code: Bytes,
}

#[actor(spawns(echo::Ticker))]
impl Breeder {
    fn begin(breeder: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let spawned = turn.spawn_from::<echo::Ticker>(Origin::Blob(&breeder.code), &(), &echo::EchoConfig);
        let said = match spawned {
            Ok(_) => "ticker made",
            Err(Refused::Unstaged(stage)) if stage.same(KindId::of::<Tick>()) => "ticker refused for tick",
            Err(_) => "ticker refused",
        };
        turn.log(Level::Info, said);

        Ok(breeder)
    }
}
