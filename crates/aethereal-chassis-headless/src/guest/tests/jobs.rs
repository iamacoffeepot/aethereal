use super::*;

#[test]
fn a_child_of_a_guest_s_blob_that_subscribes_to_a_stage_its_engine_does_not_run_is_refused() {
    // Catches a guest's host answering its call out for whether a stage is run with anything but its engine's
    // cycle, and a native turn's spawn from a blob that checks no stage: a child would be made on an engine that
    // never sends it its stage, or refused on one that does.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let said = |setup: Setup<()>| {
        let (mut engine, code) = with_echo(setup);
        let Ok(metronome) = engine.add_root_from::<echo::Metronome>(&code, &(), &echo::EchoConfig) else {
            panic!("the metronome begins");
        };
        let Ok(breeder) = engine.add_root::<Breeder>(&(), Breeder { code }) else {
            panic!("the breeder begins");
        };

        [lines(&engine, metronome), lines(&engine, breeder)]
    };
    let ticking = Engine::new(parts, 1024, 0, 1 << 20, 0).with_cycle::<(Tick,)>();

    assert_eq!(said(ticking), [["ticker made"], ["ticker made"]]);
    let refused = [["ticker refused for tick"], ["ticker refused for tick"]];
    assert_eq!(said(Engine::new(parts, 1024, 0, 1 << 20, 0)), refused);
}

/// What a boss tells the foreman guest, as it begins.
#[derive(Plain)]
#[kind(name = "aether.test.order")]
struct Order {
    what: u64,
}

/// A native actor that tells the foreman guest, as it begins, to run a chore of five, to call off its jobs, or to
/// close: as its order is nought, one, or anything else.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.boss")]
struct Boss;

#[actor(key = u64)]
impl Boss {
    fn begin(order: Order, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let foreman = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.foreman"), &()));
        let Some(found) = turn.resolve(&foreman) else {
            return Err(Fault::new(&Doom)?);
        };
        match order.what {
            0 => {
                if let Some(foreman) = turn.cast::<(echo::Go,)>(found) {
                    turn.to(foreman).send(&echo::Go { n: 5 })?;
                }
            }
            1 => {
                if let Some(foreman) = turn.cast::<(echo::CallOff,)>(found) {
                    turn.to(foreman).send(&echo::CallOff)?;
                }
            }
            _ => {
                if let Some(foreman) = turn.cast::<(echo::Shut,)>(found) {
                    turn.to(foreman).send(&echo::Shut)?;
                }
            }
        }

        Ok(Self)
    }

    #[tell]
    fn pong(&mut self, _: Pong) -> Result<(), Fault> {
        Ok(())
    }
}

/// A host's runner of the foreman's jobs, which runs them as [`Inline`] does, or holds each until it is let go of.
/// A test reads what the engine asked of it from the engine's own record, [`stopped`].
struct Holding {
    inline: Inline,
    holds: bool,
    /// The jobs it holds. A runner is handed jobs through `&self` from wherever the engine runs, as [`Jobs`] is
    /// `Send` and `Sync`, so what it keeps between being handed a job and letting it go is behind a lock: no mail
    /// orders it.
    held: Mutex<Vec<(JobId, JobType, Taken)>>,
}

impl Holding {
    /// Runs the foreman's jobs, holding each until it is let go of when `holds`.
    fn new(holds: bool) -> Arc<Self> {
        let inline = Inline::new(Arc::new(Services::none()));

        Arc::new(Self { inline, holds, held: Mutex::default() })
    }

    /// Runs each job it holds.
    fn let_go(&self) {
        let held = self.held.lock().map(|mut held| mem::take(&mut *held)).unwrap_or_default();
        for (id, of, job) in held {
            self.inline.start(id, of, job);
        }
    }
}

impl Jobs for Holding {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        if !self.holds {
            self.inline.start(id, of, job);
            return;
        }
        if let Ok(mut held) = self.held.lock() {
            held.push((id, of, job));
        }
    }

    fn stop(&self, _: JobId) {}

    fn most(&self) -> usize {
        usize::MAX
    }
}

/// The jobs `engine` has asked its host to stop since this was last asked, by their counts, as it records them.
fn stopped(engine: &mut Engine) -> Vec<u64> {
    let stops = engine.take_jobbed().into_iter().filter_map(|jobbed| match jobbed {
        Jobbed::Stopped(id) => Some(id.mail().count),
        Jobbed::Started { .. } => None,
    });

    stops.collect()
}

/// An engine of `parts` parts and `hops` hops whose jobs `jobs` runs, letting its guests run the foreman's jobs, the
/// foreman guest begun in it, and the bosses of each of `orders`, by their keys and orders, begun after it
/// together, each settled before the next. It records its jobs from the start, so [`stopped`] reads every stop.
fn foreman(parts: usize, hops: usize, jobs: Arc<Holding>, orders: &[&[(u64, u64)]]) -> (Engine, ActorId) {
    let foremans = vec![JobType::of::<echo::Chore>(), JobType::of::<echo::Measure>()];

    foreman_letting(foremans, parts, hops, jobs, orders)
}

/// As [`foreman`], letting its guests run the jobs of `types`.
fn foreman_letting(
    types: Vec<JobType>,
    parts: usize,
    hops: usize,
    jobs: Arc<Holding>,
    orders: &[&[(u64, u64)]],
) -> (Engine, ActorId) {
    let Some(parts) = NonZeroUsize::new(parts) else {
        panic!("no engine has no parts");
    };
    let setup = Engine::new(parts, 1024, 0, 1 << 20, hops).with_jobs(jobs).with_guest_jobs(types);
    let (mut engine, code) = with_echo(setup);
    engine.record_jobs();
    let Ok(foreman) = engine.add_root_from::<echo::Foreman>(&code, &(), &echo::EchoConfig) else {
        panic!("the foreman begins");
    };
    for together in orders {
        for &(key, what) in *together {
            let Ok(_) = engine.add_root::<Boss>(&key, Order { what }) else {
                panic!("the boss begins");
            };
        }
        settle(&mut engine);
    }

    (engine, foreman)
}

#[test]
fn a_guest_runs_jobs_and_is_answered_with_what_it_kept_for_each() {
    // Catches a guest's job its host never reads, or reads and files with no context, so no answer runs a turn;
    // one filed at another count than its guest's id names, among the replies its turn sends either side of it, or
    // filed without taking a count, so the job after it is never due; a context handed back with another job's
    // answer; and a blob the job refers to not handed out with it, so it measures nothing. The foreman's `begin`
    // measures a blob of three bytes, and a turn of a later step runs chores of five and six between two replies.
    for (parts, hops) in [(1, 0), (1, 64), (4, 0), (4, 64)] {
        let (mut engine, foreman) = foreman(parts, hops, Holding::new(false), &[&[(1, 0)]]);
        let ran = lines(&engine, foreman);
        engine.bring();
        settle(&mut engine);

        let answered = ["ran 1", "ran 3 and 4", "0 answered 3", "5 answered 6", "6 answered 7"];
        assert_eq!(ran, answered[..2], "nothing is answered before a bring: {parts} parts, {hops} hops");
        assert_eq!(lines(&engine, foreman), answered, "{parts} parts, {hops} hops");
    }
}

#[test]
fn a_guest_s_job_of_a_type_its_engine_does_not_let_guests_run_is_answered_that_no_runner_runs_it() {
    // Catches a guest's job run with no code to run it, or handed its runner to answer, and one of a type the
    // engine lets guests run answered so: a guest cannot hand its host code, so its host runs only the types the
    // program lists. The foreman's engine lets its guests run measures and no chores.
    let measures = vec![JobType::of::<echo::Measure>()];
    let (mut engine, foreman) = foreman_letting(measures, 1, 0, Holding::new(false), &[&[(1, 0)]]);
    engine.bring();
    settle(&mut engine);

    let answered = ["ran 1", "ran 3 and 4", "0 answered 3", "5 unanswered: Faulted", "6 unanswered: Faulted"];
    assert_eq!(lines(&engine, foreman), answered);
    let Some(seat) = engine.table().seat(foreman) else {
        panic!("the foreman is seated");
    };
    let faulted: Vec<KindId> = engine
        .log(Seated { id: foreman, seat })
        .filter_map(|entry| match entry {
            aethereal_actor::Entry::JobFaulted(fault) => Some(fault.kind()),
            _ => None,
        })
        .collect();
    let no_runner = KindId::of::<aethereal_substrate::NoRunner>();
    assert_eq!(faulted, [no_runner, no_runner]);
}

#[test]
fn a_guest_s_cancelled_jobs_are_never_answered_and_its_host_is_asked_to_stop_them() {
    // Catches a guest's cancel its host never reads, so a job it called off is answered; and a job id a guest's
    // turn reckons from the count its own turn began at rather than its actor's, or a job its host files without
    // counting it, so its cancel names a job it did not run, or a later turn of the batch counts from a count its
    // host does not. The foreman calls off its `begin`'s job and those of two turns of one batch, held by their
    // host, in a turn after them.
    let holding = Holding::new(true);
    let (mut engine, foreman) = foreman(1, 0, Arc::clone(&holding), &[&[(1, 0), (2, 0)], &[(3, 1)]]);
    holding.let_go();
    engine.bring();
    settle(&mut engine);

    assert_eq!(lines(&engine, foreman), ["ran 1", "ran 3 and 4", "ran 7 and 8", "called off"]);
    assert_eq!(stopped(&mut engine), [1, 3, 4, 7, 8]);
}

#[test]
fn a_guest_s_job_keeps_its_blob_until_its_actor_ends_and_is_answered_to_no_one() {
    // Catches a blob a guest's job refers to that its host pins nothing for, freed while the job is in flight once
    // the guest lets go of its own reference, and one its host keeps once the actor that ran the job has ended. The
    // foreman's `begin` measures a blob it keeps nowhere else, held by its host, and it closes before the job is let
    // go of.
    let holding = Holding::new(true);
    let (mut engine, _) = foreman(1, 0, Arc::clone(&holding), &[&[(1, 0)]]);
    let in_flight = engine.blobs_held().0;
    let Ok(_) = engine.add_root::<Boss>(&2, Order { what: 2 }) else {
        panic!("the boss begins");
    };
    settle(&mut engine);
    holding.let_go();
    engine.bring();
    settle(&mut engine);

    assert_eq!((in_flight, engine.blobs_held().0), (2, 0), "the code's blob and the job's, then neither");
}

#[test]
fn a_job_a_native_child_of_a_guest_runs_as_its_host_begins_it_is_answered() {
    // Catches the jobs of a child of other code that its host begins apart from the guest's call dropped as what
    // its `begin` asked for is taken into the turn that spawned it, while the context it kept is filed: the child
    // would wait for good on an answer that never comes.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let setup = Engine::new(parts, 1024, 0, 1 << 20, 0).with_links(Links::default().with::<echo::Apprentice>());
    let (mut engine, code) = with_echo(setup.with_jobs(Holding::new(false)));
    let Ok(_) = engine.add_root_from::<echo::Overseer>(&code, &(), &echo::EchoConfig) else {
        panic!("the overseer begins");
    };
    engine.bring();
    settle(&mut engine);

    let overseer = PathSegment::new(KindName::new("aether.guest.overseer"), &());
    let apprentice = PathSegment::new(KindName::new("aether.guest.apprentice"), &());
    let Ok(path) = ActorPath::from_root(&overseer).child(&apprentice) else {
        panic!("the path is not too deep");
    };
    let Some(apprentice) = engine.table().resolve(&path) else {
        panic!("the apprentice began");
    };
    assert_eq!(lines(&engine, apprentice), ["7 answered 8"]);
}

#[test]
fn a_guest_answers_from_its_instance_after_another_in_it_has_ended() {
    // Catches two actors of one blob in one part each loading an instance of their own, and an instance dropped
    // when an actor in it ends while another still runs in it: the echo, asked for its turns from an instance that
    // does not hold it, would fail.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 20, 0));
    let Ok(echo) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let Ok(_) = engine.add_root_from::<echo::Mirror>(&code, &(), &echo::EchoConfig) else {
        panic!("the mirror begins");
    };
    let Ok(volleyer) = engine.add_root::<Volleyer>(&(), Volley { pings: 3 }) else {
        panic!("the volleyer begins");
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
    assert!(!failed, "the echo ran on in its instance");
    assert_eq!(state::<Volleyer>(&engine, volleyer).pongs, 4);
}

/// The word to crash, as the echo guest declares it.
#[derive(Plain)]
#[kind(name = "aether.guest.crash")]
struct Crash;

/// A native actor that tells the mirror guest to crash as it begins.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.crasher")]
struct Crasher;

#[actor]
impl Crasher {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mirror = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.mirror"), &()));
        if let Some(mirror) = turn.resolve(&mirror).and_then(|found| turn.cast::<(Crash,)>(found)) {
            turn.to(mirror).send(&Crash)?;
        }

        Ok(Self)
    }

    #[tell]
    fn pong(&mut self, _: Pong) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
fn a_trap_ends_every_actor_in_its_instance() {
    // Catches a trap that ends only the actor whose turn trapped, leaving an actor that lives in the same memory
    // looking live, and the ending a host reports for it dropped with the rest of the failed turn.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 20, 0));
    let Ok(echo) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let Ok(mirror) = engine.add_root_from::<echo::Mirror>(&code, &(), &echo::EchoConfig) else {
        panic!("the mirror begins");
    };
    let Ok(_) = engine.add_root::<Crasher>(&(), Volley { pings: 0 }) else {
        panic!("the crasher begins");
    };
    let (Some(echo_seat), Some(mirror_seat)) = (engine.table().seat(echo), engine.table().seat(mirror)) else {
        panic!("the echo and the mirror are seated");
    };
    let echo = Seated { id: echo, seat: echo_seat };
    let mirror = Seated { id: mirror, seat: mirror_seat };
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    let trapped = |actor| {
        let is_trap = |entry: &aethereal_actor::Entry| match entry {
            aethereal_actor::Entry::Failed(fault) => fault.kind() == KindId::of::<Trapped>(),
            _ => false,
        };
        engine.log(actor).any(is_trap)
    };
    assert!(trapped(mirror), "the mirror's turn trapped");
    let logged_trap = engine.log(mirror).any(|entry| {
        matches!(
            entry,
            aethereal_actor::Entry::Line { level: Level::Error, text }
                if text.contains("guest wasm trap:")
        )
    });
    assert!(logged_trap, "the trapped actor logs Wasmtime's trap cause at Error level");
    assert!(trapped(echo), "the echo, in the same instance, ended with it");
    assert!(!engine.table().is_live(echo.id));
}

#[test]
fn a_trap_in_a_begin_ends_every_actor_in_its_instance() {
    // Catches a `begin` that traps leaving the actors already in its instance looking live, whether its host
    // reports no ending for them or the engine drops what it reported with the rest of the failed `begin`.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 20, 0));
    let Ok(echo) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let Some(seat) = engine.table().seat(echo) else {
        panic!("the echo is seated");
    };
    let echo = Seated { id: echo, seat };

    let doomed = engine.add_root_from::<echo::Doomed>(&code, &(), &echo::EchoConfig);
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }

    let is_trap = |entry: &aethereal_actor::Entry| match entry {
        aethereal_actor::Entry::Failed(fault) => fault.kind() == KindId::of::<Trapped>(),
        _ => false,
    };
    let refused_trapped = matches!(&doomed, Err(Refused::Began(fault)) if fault.kind() == KindId::of::<Trapped>());
    assert!(refused_trapped, "the doomed root is refused with its trap");
    assert!(engine.log(echo).any(is_trap), "the echo, in the same instance, ended with it");
    assert!(!engine.table().is_live(echo.id));
}

#[test]
fn a_child_its_guest_cannot_take_out_to_its_part_traps_its_instance() {
    // Catches a child whose state does not encode to be taken out to another part dropped in silence while its
    // spawn stays, so the table holds it live with no actor; and the trap that bug in the guest's code makes
    // ending the actors of another instance than the one it trapped, or none.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 20, 0));
    // A root sits in the part with fewest actors, so the echo and the mirror are each in an instance of their own,
    // and the litter in one of theirs.
    let Ok(echo) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let Ok(mirror) = engine.add_root_from::<echo::Mirror>(&code, &(), &echo::EchoConfig) else {
        panic!("the mirror begins");
    };
    let (Some(echo_seat), Some(mirror_seat)) = (engine.table().seat(echo), engine.table().seat(mirror)) else {
        panic!("the echo and the mirror are seated");
    };
    let siblings = [Seated { id: echo, seat: echo_seat }, Seated { id: mirror, seat: mirror_seat }];

    // Past the one child its part has room for, the litter's homebodies are seated in the other part.
    let children = 4;
    let began = engine.add_root_from::<echo::Litter>(&code, &(), &echo::LitterConfig { children });
    settle(&mut engine);

    let refused_trapped = matches!(&began, Err(Refused::Began(fault)) if fault.kind() == KindId::of::<Trapped>());
    assert!(refused_trapped, "the litter is refused with its trap");

    let is_trap = |entry: &aethereal_actor::Entry| match entry {
        aethereal_actor::Entry::Failed(fault) => fault.kind() == KindId::of::<Trapped>(),
        _ => false,
    };
    // Whether each sibling ended with the trap in its log, and whether it is live.
    let mut fates: Vec<(bool, bool)> = siblings
        .iter()
        .map(|sibling| (engine.log(*sibling).any(is_trap), engine.table().is_live(sibling.id)))
        .collect();
    fates.sort_unstable();
    assert_eq!(
        fates,
        [(false, true), (true, false)],
        "the actor in the litter's instance ended with the trap in its log, and the other lives on"
    );

    let litter = ActorPath::from_root(&PathSegment::new(echo::Litter::NAME, &()));
    for key in 0..children {
        let Ok(path) = litter.child(&PathSegment::new(echo::Homebody::NAME, &key)) else {
            panic!("a homebody's path is not too deep");
        };
        let seated = engine.table().resolve(&path).and_then(|id| engine.table().seat(id));
        assert_eq!(seated, None, "{path} is not left in the table");
    }
}

/// The word to a brood to spawn one more child, as the echo guest declares it.
#[derive(Plain)]
#[kind(name = "aether.guest.grow")]
pub(super) struct Grow;

/// What an asker pings.
#[derive(Plain)]
#[kind(name = "aether.test.asks")]
pub(super) struct Asks {
    pub(super) paths: Vec<ActorPath>,
}

/// A native actor of these tests that keeps a number for each answer, ping, or light it is handed, in its own
/// state: what a test reads it saw through.
pub(super) trait Tallies: 'static {
    /// What it has kept, in the order it kept it.
    fn tally(&self) -> &[u64];
}
