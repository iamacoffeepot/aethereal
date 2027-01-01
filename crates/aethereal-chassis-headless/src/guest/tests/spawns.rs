use super::*;

/// What the live native actor `id` stands for, a `T`, has kept.
pub(super) fn kept<T: Tallies>(engine: &Engine, id: ActorId) -> &[u64] {
    state::<T>(engine, id).tally()
}

/// `kept`, in order of size: for what several actors kept, or one kept in no order a test reasons about.
pub(super) fn sorted<'kept>(kept: impl IntoIterator<Item = &'kept [u64]>) -> Vec<u64> {
    let mut sorted: Vec<u64> = kept.into_iter().flatten().copied().collect();
    sorted.sort_unstable();

    sorted
}

/// A native actor that pings each actor at the paths it is given with a ping of zero, and keeps what each answers.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.asker")]
pub(super) struct Asker {
    answers: Vec<u64>,
}

impl Tallies for Asker {
    fn tally(&self) -> &[u64] {
        &self.answers
    }
}

#[actor(key = u64)]
impl Asker {
    fn begin(asks: Asks, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        for path in &asks.paths {
            if let Some(asked) = turn.resolve(path).and_then(|found| turn.cast::<(Ping,)>(found)) {
                turn.to(asked).send(&Ping { n: 0 })?;
            }
        }

        Ok(Self { answers: Vec::new() })
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.answers.push(pong.n);

        Ok(())
    }
}

/// A native actor that tells the brood to grow, as it begins.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.grower")]
struct Grower;

#[actor]
impl Grower {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if let Some(brood) = turn.resolve(&brood_path()).and_then(|found| turn.cast::<(Grow,)>(found)) {
            turn.to(brood).send(&Grow)?;
        }

        Ok(Self)
    }
}

/// The path of the brood root.
fn brood_path() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.brood"), &()))
}

/// The path of the adder keyed `key` beneath `above`.
fn adder(above: &ActorPath, key: u64) -> ActorPath {
    let Ok(path) = above.child(&PathSegment::new(KindName::new("aether.guest.adder"), &key)) else {
        panic!("an adder's path is not too deep");
    };

    path
}

/// An engine of `parts` parts with a brood of `children` adders begun in it.
fn brood(parts: usize, children: u64) -> Engine {
    let Some(parts) = NonZeroUsize::new(parts) else {
        panic!("a brood's engine has parts");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(_) = engine.add_root_from::<echo::Brood>(&code, &(), &echo::BroodConfig { children }) else {
        panic!("the brood begins");
    };

    engine
}

/// Steps `engine` until it is idle.
pub(super) fn settle(engine: &mut Engine) {
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }
}

#[test]
fn a_guest_spawns_children_that_answer_from_their_own_state() {
    // Catches a spawn in a guest's `begin`, one beneath a child in the child's `begin`, or one in a turn, that
    // the engine never stands up or stands at the wrong path; and a child whose state is not its own.
    let mut engine = brood(1, 3);
    let Ok(_) = engine.add_root::<Grower>(&(), Volley { pings: 0 }) else {
        panic!("the grower begins");
    };
    settle(&mut engine);

    let first = adder(&brood_path(), 0);
    let paths =
        vec![adder(&first, 0), first, adder(&brood_path(), 1), adder(&brood_path(), 2), adder(&brood_path(), 3)];
    let Ok(asker) = engine.add_root::<Asker>(&0, Asks { paths }) else {
        panic!("the asker begins");
    };
    settle(&mut engine);

    assert_eq!(sorted([kept::<Asker>(&engine, asker)]), [1, 11, 21, 31, 1001]);
}

#[test]
fn a_child_seated_in_another_part_is_taken_into_that_parts_instance() {
    // Catches a child seated in another part than its parent's that runs in no instance, in its parent's, or with
    // state that did not survive being taken out and in.
    let parts = 2;
    let mut engine = brood(parts, 8);
    settle(&mut engine);

    let part_of = |path: &ActorPath| {
        let seat = engine.table().resolve(path).and_then(|id| engine.table().seat(id));
        let Some(seat) = seat else {
            panic!("{path} is seated");
        };
        seat.index() % parts
    };
    let brood_part = part_of(&brood_path());
    let elsewhere = (0..8).filter(|key| part_of(&adder(&brood_path(), *key)) != brood_part).count();
    assert!(elsewhere > 0, "some adder is seated in another part than the brood");

    let first = adder(&brood_path(), 0);
    let mut paths: Vec<ActorPath> = (0..8).map(|key| adder(&brood_path(), key)).collect();
    paths.push(adder(&first, 0));
    let Ok(asker) = engine.add_root::<Asker>(&1, Asks { paths }) else {
        panic!("the asker begins");
    };
    settle(&mut engine);

    assert_eq!(sorted([kept::<Asker>(&engine, asker)]), [1, 11, 21, 31, 41, 51, 61, 71, 1001]);
}

/// What a keeper is made from: its key.
#[derive(Plain)]
#[kind(name = "aether.test.keeps")]
struct Keeps {
    key: u64,
}

/// A native actor that keeps each ping it is sent, with a hundred for each of its key.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.keeper")]
struct Keeper {
    key: u64,
    pings: Vec<u64>,
}

impl Tallies for Keeper {
    fn tally(&self) -> &[u64] {
        &self.pings
    }
}

#[actor(key = u64, parent = Anywhere)]
impl Keeper {
    fn begin(keeps: Keeps) -> Result<Self, Fault> {
        Ok(Self { key: keeps.key, pings: Vec::new() })
    }

    #[tell]
    fn ping(&mut self, ping: Ping) -> Result<(), Fault> {
        self.pings.push(100 * self.key + ping.n);

        Ok(())
    }
}

#[test]
fn a_guest_resolves_a_path_to_the_actor_it_names() {
    // Catches a guest's resolve that finds nothing, finds an actor that is not live, or hands back an id or seat
    // its mail does not reach the actor by.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let mut keepers = Vec::new();
    for key in [0, 1] {
        let Ok(keeper) = engine.add_root::<Keeper>(&key, Keeps { key }) else {
            panic!("a keeper begins");
        };
        keepers.push(keeper);
    }
    let keeper = |key: u64| ActorPath::from_root(&PathSegment::new(Keeper::NAME, &key));
    let seek = echo::Seek { paths: vec![keeper(0), keeper(9), keeper(1)] };
    let Ok(_) = engine.add_root_from::<echo::Seeker>(&code, &(), &seek) else {
        panic!("the seeker begins");
    };
    settle(&mut engine);

    assert_eq!(sorted(keepers.iter().map(|keeper| kept::<Keeper>(&engine, *keeper))), [0, 102]);
}

#[test]
fn a_guest_asks_the_actor_at_a_typed_path_through_its_host() {
    // Catches a guest's ask at a path that its own table, which holds no other actor's type, never finds, and one
    // at a place that holds no actor that its host never answers, rather than answering it `Ended` (ADR-0022).
    let mut rung = Vec::new();
    for has_bell in [true, false] {
        let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
        let Ok(keeper) = engine.add_root::<Keeper>(&0, Keeps { key: 0 }) else {
            panic!("the keeper begins");
        };
        if has_bell {
            let Ok(_) = engine.add_root_from::<echo::Bell>(&code, &0, &echo::EchoConfig) else {
                panic!("the bell begins");
            };
        }
        let path = ActorPath::from_root(&PathSegment::new(Keeper::NAME, &0u64));
        let Ok(_) = engine.add_root_from::<echo::Ringer>(&code, &(), &echo::Ring { keeper: path }) else {
            panic!("the ringer begins");
        };
        settle(&mut engine);
        rung.extend_from_slice(kept::<Keeper>(&engine, keeper));
    }

    let rung = sorted([rung.as_slice()]);
    assert_eq!(rung, [5, 90], "the bell's pong of one more than four, and the ask at no bell unanswered");
}

#[test]
fn a_guest_root_that_reaches_a_typed_path_of_singletons_is_refused_while_no_actor_of_its_type_is_live_there() {
    // Catches a guest's section that loses the kind of a path it reaches, so the place reads as empty though its
    // actor is live, and a guest root made though the place it reaches is empty (ADR-0022).
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let refused = engine.add_root_from::<echo::Sexton>(&code, &(), &echo::EchoConfig).map(|_| ());
    let Ok(_) = engine.add_root_from::<echo::Steeple>(&code, &(), &echo::EchoConfig) else {
        panic!("the steeple begins");
    };
    let made = engine.add_root_from::<echo::Sexton>(&code, &(), &echo::EchoConfig).map(|_| ());

    assert_eq!(refused, Err(Refused::Missing(echo::Steeple::NAME)));
    assert_eq!(made, Ok(()));
}

/// What a vestry is made from: the blob it spawns its sexton from.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.vestment")]
struct Vestment {
    code: Bytes,
}

/// A native actor that spawns a sexton of the echo guest's blob as it begins, and keeps one when it was refused for
/// the steeple it reaches, and zero when it was made.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.vestry")]
struct Vestry {
    spawned: Vec<u64>,
}

impl Tallies for Vestry {
    fn tally(&self) -> &[u64] {
        &self.spawned
    }
}

#[actor(key = u64, spawns(echo::Sexton))]
impl Vestry {
    fn begin(vestment: Vestment, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let sexton: Result<ActorRef<echo::Sexton>, _> =
            turn.spawn_from(Origin::Blob(&vestment.code), &(), &echo::EchoConfig);
        let answer = match sexton {
            Ok(_) => 0,
            Err(Refused::Missing(name)) if name == echo::Steeple::NAME => 1,
            Err(_) => 2,
        };

        Ok(Self { spawned: vec![answer] })
    }
}

#[test]
fn a_native_turn_that_spawns_from_a_guest_s_blob_a_child_that_reaches_an_empty_typed_path_is_refused() {
    // Catches a spawn from a blob that does not check the paths its child's section says it reaches (ADR-0022).
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let Ok(first) = engine.add_root::<Vestry>(&0, Vestment { code: code.clone() }) else {
        panic!("the first vestry begins");
    };
    let Ok(_) = engine.add_root_from::<echo::Steeple>(&code, &(), &echo::EchoConfig) else {
        panic!("the steeple begins");
    };
    let Ok(second) = engine.add_root::<Vestry>(&1, Vestment { code }) else {
        panic!("the second vestry begins");
    };

    let spawned = (kept::<Vestry>(&engine, first), kept::<Vestry>(&engine, second));
    assert_eq!(spawned, (&[1][..], &[0][..]), "refused while the steeple is empty, and made once it is not");
}

#[test]
fn a_guest_s_handler_of_a_stage_runs_and_sends() {
    // Catches a guest's stage, sent as mail of its kind, taken for mail the guest does not list, so its handler of
    // the stage never runs and sends nothing (ADR-0020).
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let Ok(keeper_id) = engine.add_root::<Keeper>(&0, Keeps { key: 0 }) else {
        panic!("the keeper begins");
    };
    let keeper = ActorPath::from_root(&PathSegment::new(Keeper::NAME, &0u64));
    let Ok(_) = engine.add_root_from::<echo::Chimer>(&code, &(), &echo::Ring { keeper }) else {
        panic!("the chimer begins");
    };
    engine.start();
    settle(&mut engine);

    assert_eq!(kept::<Keeper>(&engine, keeper_id), [7]);
}

#[test]
fn a_guest_finds_a_child_beneath_a_reference_it_holds_by_its_type_and_key() {
    // Catches a guest's `turn.child` that misses a child its turn stood up, which its host's table does not hold
    // yet, one its host's table holds, or finds one beneath an actor that has none, so what its host answers does
    // not cross intact (ADR-0022).
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let Ok(keeper_id) = engine.add_root::<Keeper>(&0, Keeps { key: 0 }) else {
        panic!("the keeper begins");
    };
    let keeper = ActorPath::from_root(&PathSegment::new(Keeper::NAME, &0u64));
    let Ok(_) = engine.add_root_from::<echo::Usher>(&code, &(), &echo::Ring { keeper }) else {
        panic!("the usher begins");
    };
    engine.start();
    settle(&mut engine);

    assert_eq!(kept::<Keeper>(&engine, keeper_id), [110]);
}

#[test]
fn a_guest_casts_a_reference_to_a_protocol_by_what_its_host_reads_of_the_type() {
    // Catches a guest's cast that answers by its own table, which holds no other code's types, one its host
    // answers for a type that lists only some of the protocol's kinds, and ids that do not cross intact.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let mut keepers = Vec::new();
    for key in [0, 1] {
        let Ok(keeper) = engine.add_root::<Keeper>(&key, Keeps { key }) else {
            panic!("a keeper begins");
        };
        keepers.push(keeper);
    }
    let keeper = |key: u64| ActorPath::from_root(&PathSegment::new(Keeper::NAME, &key));
    let seek = echo::Seek { paths: vec![keeper(0), keeper(1)] };
    let Ok(_) = engine.add_root_from::<echo::Caster>(&code, &(), &seek) else {
        panic!("the caster begins");
    };
    settle(&mut engine);

    assert_eq!(sorted(keepers.iter().map(|keeper| kept::<Keeper>(&engine, *keeper))), [0, 101]);
}

/// What a shiner is made from: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.shining")]
struct Shining;

/// A native actor that takes each lamp it is handed and keeps its light: what reads that a lamp came through a
/// guest whole, as only native code opens one.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.shiner")]
struct Shiner {
    lights: Vec<u64>,
}

impl Tallies for Shiner {
    fn tally(&self) -> &[u64] {
        &self.lights
    }
}

#[actor]
impl Shiner {
    fn begin(_: Shining) -> Result<Self, Fault> {
        Ok(Self { lights: Vec::new() })
    }

    #[tell]
    fn hand(&mut self, hand: echo::Hand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for lamp in hand.lamps {
            let mut lamp = turn.take(lamp)?;
            let light = turn.open(&mut lamp)?.light;
            self.lights.push(light);
        }

        Ok(())
    }
}

/// What a lighter is made from: the actor it hands its lamps to, and the light of each.
#[derive(Plain)]
#[kind(name = "aether.test.lighting")]
struct Lighting {
    to: ActorPath,
    lights: Vec<u64>,
}

/// A native actor that makes a lamp of each light it is made with as it begins, keeps it, and hands each in a hand
/// of its own to the actor `to` names, so they arrive as turns of one batch.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.lighter")]
struct Lighter;

#[actor]
impl Lighter {
    fn begin(lighting: Lighting, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Lighting { to, lights } = lighting;
        let to = turn.resolve(&to).and_then(|found| turn.cast::<(echo::Hand,)>(found));
        let Some(to) = to else {
            return Err(Fault::new(&Doom)?);
        };
        for light in lights {
            let lamp = turn.keep(echo::Lamp { light })?;
            let lamps = vec![turn.give(lamp)?];
            turn.to(to).send(&echo::Hand { lamps })?;
        }

        Ok(Self)
    }
}

/// An engine running the echo blob, keeping the bearer for it, with a shiner keeping its lights, and the shiner
/// by its path and its id.
fn lit() -> (Engine, Bytes, ActorPath, ActorId) {
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let engine = Engine::new(parts, 1024, 0, 1 << 21, 0).with_links(Links::default().with::<echo::Bearer>());
    let (mut engine, code) = with_echo(engine);
    let Ok(shiner) = engine.add_root::<Shiner>(&(), Shining) else {
        panic!("the shiner begins");
    };

    (engine, code, ActorPath::from_root(&PathSegment::new(Shiner::NAME, &())), shiner)
}

#[test]
fn a_guest_takes_resources_in_mail_and_passes_them_on_to_native_code() {
    // Catches a guest's take, give, or send of a resource its host does not carry out, one carried with the wrong
    // piece of mail of a batch of several, and a resource a guest's mail does not carry to its receiver.
    let (mut engine, code, shiner, shiner_id) = lit();
    let porting = echo::Porting { to: shiner, lamps: Vec::new(), how: 0 };
    let Ok(_) = engine.add_root_from::<echo::Porter>(&code, &0, &porting) else {
        panic!("the porter begins");
    };
    let porter = ActorPath::from_root(&PathSegment::new(echo::Porter::NAME, &0));
    let Ok(_) = engine.add_root::<Lighter>(&(), Lighting { to: porter, lights: vec![3, 4] }) else {
        panic!("the lighter begins");
    };
    settle(&mut engine);

    assert_eq!(sorted([kept::<Shiner>(&engine, shiner_id)]), [3, 4]);
}

#[test]
fn a_guest_takes_resources_from_its_config_and_hands_them_to_children_of_its_own_and_other_code() {
    // Catches a guest root that cannot take what the chassis handed in for it, a guest's child of its own code
    // that cannot take what its parent gave it, and a native child its host begins for a guest that is not handed
    // what its config holds, or does not keep what it took once it is seated.
    let (mut engine, code, shiner, shiner_id) = lit();
    for how in [0, 1, 2] {
        let lamps = vec![engine.hand(echo::Lamp { light: 10 + how })];
        let porting = echo::Porting { to: shiner.clone(), lamps, how };
        let began = engine.add_root_from::<echo::Porter>(&code, &(10 + how), &porting);
        let Ok(_) = began else {
            panic!("the porter begins: {began:?}");
        };
    }
    settle(&mut engine);

    assert_eq!(sorted([kept::<Shiner>(&engine, shiner_id)]), [10, 11, 12]);
}

/// The reason a mortal fails.
#[derive(Plain)]
#[kind(name = "aether.test.doom")]
pub(super) struct Doom;

/// A native actor that ends on its first ping: the one keyed zero closes, and any other fails.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.mortal")]
struct Mortal {
    key: u64,
}

#[actor(key = u64)]
impl Mortal {
    fn begin(volley: Volley) -> Result<Self, Fault> {
        Ok(Self { key: volley.pings })
    }

    #[tell]
    fn ping(&mut self, _: Ping, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.key > 0 {
            return Err(Fault::new(&Doom)?);
        }
        turn.close();

        Ok(())
    }
}

#[test]
fn a_guest_is_handed_the_endings_of_the_actors_it_watches() {
    // Catches a guest's watch its host never hands the engine, an ending never handed into the guest or handed in
    // as mail, and one whose source or how it ended is lost on the way in.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(keeper) = engine.add_root::<Keeper>(&0, Keeps { key: 0 }) else {
        panic!("the keeper begins");
    };
    for key in [0, 1] {
        let Ok(_) = engine.add_root::<Mortal>(&key, Volley { pings: key }) else {
            panic!("a mortal begins");
        };
    }
    let mortal = |key: u64| ActorPath::from_root(&PathSegment::new(Mortal::NAME, &key));
    let tell = ActorPath::from_root(&PathSegment::new(Keeper::NAME, &0u64));
    let watching = echo::Watching { paths: vec![mortal(0), mortal(1)], tell };
    let Ok(_) = engine.add_root_from::<echo::Watcher>(&code, &(), &watching) else {
        panic!("the watcher begins");
    };
    settle(&mut engine);

    let Ok(_) = engine.add_root::<Asker>(&2, Asks { paths: vec![mortal(0), mortal(1)] }) else {
        panic!("the asker begins");
    };
    settle(&mut engine);

    assert_eq!(sorted([kept::<Keeper>(&engine, keeper)]), [1, 12]);
}

/// What a nest is made from: the blob its reporters are spawned from, and how many.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.nesting")]
struct Nesting {
    code: Bytes,
    reporters: u64,
}

/// A word to a nest to ping each of its reporters.
#[derive(Plain)]
#[kind(name = "aether.test.poke")]
struct Poke;

/// A native actor that spawns reporters of the echo guest's blob as it begins, pings each when poked, and keeps
/// what each tells it.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.nest")]
struct Nest {
    reporters: Vec<ActorRef<echo::Reporter>>,
    told: Vec<u64>,
}

impl Tallies for Nest {
    fn tally(&self) -> &[u64] {
        &self.told
    }
}

#[actor(spawns(echo::Reporter, Keeper, Impostor))]
impl Nest {
    fn begin(nesting: Nesting, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut reporters = Vec::new();
        for key in 0..nesting.reporters {
            let config = echo::AddBy { by: 10 * key, deeper: 0 };
            let Ok(reporter) = turn.spawn_from(Origin::Blob(&nesting.code), &key, &config) else {
                return Err(Fault::new(&Doom)?);
            };
            reporters.push(reporter);
        }
        let unmade: Result<ActorRef<Keeper>, _> = turn.spawn_from(Origin::Blob(&nesting.code), &0, &Keeps { key: 0 });
        let impostor: Result<ActorRef<Impostor>, _> =
            turn.spawn_from(Origin::Blob(&nesting.code), &9, &echo::AddBy { by: 0, deeper: 0 });
        let (unmade, impostor) = (unmade.err(), impostor.err());
        let both_refused = unmade == Some(Refused::NotMade) && impostor == Some(Refused::NotMade);
        if !both_refused {
            return Err(Fault::new(&Doom)?);
        }

        Ok(Self { reporters, told: Vec::new() })
    }

    #[tell]
    fn poke(&mut self, _: Poke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(&self.reporters).send(&echo::Ping { n: 1 })?;

        Ok(())
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.told.push(pong.n);

        Ok(())
    }
}

/// A native type named as the echo guest's reporter is, which declares other handlers: a blob that makes a reporter
/// does not make this.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.guest.reporter")]
struct Impostor;

#[actor(key = u64, parent = Nest)]
impl Impostor {
    fn begin(_: echo::AddBy) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn poke(&mut self, _: Poke) -> Result<(), Fault> {
        Ok(())
    }
}

/// A native actor that pokes the nest as it begins.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.poker")]
struct Poker;

#[actor]
impl Poker {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let nest = ActorPath::from_root(&PathSegment::new(Nest::NAME, &()));
        if let Some(nest) = turn.resolve(&nest).and_then(|found| turn.cast::<(Poke,)>(found)) {
            turn.to(nest).send(&Poke)?;
        }

        Ok(Self)
    }
}

#[test]
fn a_native_actor_spawns_guests_from_a_blob_that_tell_it_in_later_turns() {
    // Catches a spawn from a blob that never stands its child up, stands it where its parent cannot reach, or
    // begins it of the wrong type; a guest child that loses its parent once its `begin` is done; and a spawn of
    // a type the blob does not make that is not refused.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(nest) = engine.add_root::<Nest>(&(), Nesting { code, reporters: 4 }) else {
        panic!("the nest begins, with its reporters, and is refused the keeper");
    };
    settle(&mut engine);
    let Ok(_) = engine.add_root::<Poker>(&(), Volley { pings: 0 }) else {
        panic!("the poker begins");
    };
    settle(&mut engine);

    assert_eq!(sorted([kept::<Nest>(&engine, nest)]), [1, 11, 21, 31]);
}

/// `code`, as other bytes that compile to the same code: with a custom section of its own after it, so it is a blob
/// of its own, compiled apart, whose actors run in instances of their own.
fn salted(code: &[u8]) -> Vec<u8> {
    let name = b"aethereal.salt";
    let payload_len = u8::try_from(1 + name.len()).unwrap_or(u8::MAX);

    code.iter().copied().chain([0, payload_len, u8::try_from(name.len()).unwrap_or(u8::MAX)]).chain(*name).collect()
}

/// What a hen is made from: the blob its hatcher is spawned from, and the other blob the hatcher spawns from.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.henning")]
struct Henning {
    home: Bytes,
    other: Bytes,
}

/// A native actor that spawns a hatcher of the echo guest's blob as it begins, and keeps what it tells it.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.hen")]
struct Hen {
    told: Vec<u64>,
}

impl Tallies for Hen {
    fn tally(&self) -> &[u64] {
        &self.told
    }
}

#[actor(spawns(echo::Hatcher))]
impl Hen {
    fn begin(henning: Henning, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let hatch = echo::Hatch { other: henning.other, home: henning.home.clone() };
        let Ok(_) = turn.spawn_from::<echo::Hatcher>(Origin::Blob(&henning.home), &(), &hatch) else {
            return Err(Fault::new(&Doom)?);
        };

        Ok(Self { told: Vec::new() })
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.told.push(pong.n);

        Ok(())
    }
}

/// A native actor that tells the hen's hatcher to grow twice, as it begins, so both words are one batch's.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.rouser")]
struct Rouser;

#[actor]
impl Rouser {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let hen = ActorPath::from_root(&PathSegment::new(Hen::NAME, &()));
        let Ok(hatcher) = hen.child(&PathSegment::new(echo::Hatcher::NAME, &())) else {
            return Err(Fault::new(&Doom)?);
        };
        if let Some(hatcher) = turn.resolve(&hatcher).and_then(|found| turn.cast::<(Grow,)>(found)) {
            turn.to(hatcher).send(&Grow)?.send(&Grow)?;
        }

        Ok(Self)
    }
}

#[test]
fn a_guest_spawns_children_of_other_code_that_its_host_begins() {
    // Catches a guest's spawn of a native type or of another blob's that never stands its child up, loses what
    // the child's `begin` sent, or stands it where its parent cannot reach; a native type the program does not
    // keep, or keeps as other than the guest holds it, that is not refused; children of other code handed to the
    // wrong turn of a batch; and a chain of `begin`s that comes back to an instance waiting on a call out that is
    // not refused, or is refused once that call has returned.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let engine = Engine::new(parts, 1024, 0, 1 << 22, 0).with_links(Links::default().with::<echo::Chick>());
    let (mut engine, home) = with_echo(engine);
    let Ok(other) = engine.put_code(salted(ECHO)) else {
        panic!("the echo guest, salted, is fit to run");
    };
    let Ok(hen) = engine.add_root::<Hen>(&(), Henning { home, other }) else {
        panic!("the hen begins, with its hatcher");
    };
    settle(&mut engine);
    let Ok(_) = engine.add_root::<Rouser>(&(), Volley { pings: 0 }) else {
        panic!("the rouser begins");
    };
    settle(&mut engine);

    assert_eq!(sorted([kept::<Hen>(&engine, hen)]), [20, 102, 112, 306, 400, 505, 505, 605, 605]);
}

/// What a publishing root is made from: the engine's one publisher, and the groups of blobs it publishes, in order.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.publishes")]
struct Publishes {
    publisher: Given<Publisher>,
    groups: Vec<Vec<Bytes>>,
}

/// What a publish or a spawn was answered, as an actor's state can hold it: [`Refused`] does not encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Granted {
    /// It was done.
    Done,
    /// A blob of the group is no code.
    NotMade,
    /// The kind has no head.
    NoHead,
    /// Anything else, which these tests never expect.
    Other,
}

impl<T> From<Result<T, Refused>> for Granted {
    fn from(answer: Result<T, Refused>) -> Self {
        match answer {
            Ok(_) => Self::Done,
            Err(Refused::NotMade) => Self::NotMade,
            Err(Refused::NoHead) => Self::NoHead,
            Err(_) => Self::Other,
        }
    }
}

/// A native root that takes the engine's one publisher from its config and publishes as it begins, as the root
/// that holds a program's code does, keeping what each publish it asked was answered, in order (ADR-0054).
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.publishing")]
struct Publishing {
    publisher: Handle<Publisher>,
    published: Vec<Granted>,
}

#[actor]
impl Publishing {
    fn begin(config: Publishes, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Publishes { publisher, groups } = config;
        let held = turn.take(publisher)?;
        let published = groups.iter().map(|group| Granted::from(turn.publish(&held, group))).collect();

        Ok(Self { publisher: held, published })
    }
}

/// What an inheritor is made from: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.inherit")]
struct Inherit;

/// A native root that spawns an echo from the head of the echo's kind as it begins, keeping what it was answered.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.inheritor")]
struct Inheritor {
    inherited: Granted,
}

#[actor(key = u64, spawns(echo::Echo))]
impl Inheritor {
    fn begin(_: Inherit, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let spawned = turn.spawn_from::<echo::Echo>(Origin::Head, &(), &echo::EchoConfig);

        Ok(Self { inherited: Granted::from(spawned) })
    }
}

#[test]
fn a_spawn_from_a_kind_s_head_takes_the_blob_published_last_for_it() {
    // Catches a spawn from the head that does not read the heads view, or is not refused while the kind has none;
    // a publish of a blob that is no code that is not refused, or that moves a head all the same; and the
    // publishes of one step folded out of the order asked, or numbered otherwise than one after another.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, first) = with_echo(Engine::new(parts, 1024, 0, 1 << 22, 0));
    let Ok(second) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run again, as a blob of its own");
    };
    let Ok(first_heir) = engine.add_root::<Inheritor>(&1, Inherit) else {
        panic!("the first inheritor begins");
    };
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    let Ok(unmade) = engine.put_blob(b"no code".to_vec()) else {
        panic!("the engine has room for a blob of a few bytes");
    };
    let groups = vec![vec![first], vec![unmade], vec![second.clone()]];
    let Ok(publishing) = engine.add_root::<Publishing>(&(), Publishes { publisher, groups }) else {
        panic!("the publishing root begins");
    };
    let Ok(second_heir) = engine.add_root::<Inheritor>(&2, Inherit) else {
        panic!("the second inheritor begins");
    };
    settle(&mut engine);

    let expected = [Granted::Done, Granted::NotMade, Granted::Done];
    assert_eq!(state::<Publishing>(&engine, publishing).published, expected);
    let head = engine.head(&echo::Echo::NAME).map(|head| (head.blob().id(), head.number()));
    assert_eq!(head, Some((second.id(), 2)));
    let inherited = [first_heir, second_heir].map(|heir| state::<Inheritor>(&engine, heir).inherited);
    assert_eq!(inherited, [Granted::NoHead, Granted::Done]);
    let inheritor = ActorPath::from_root(&PathSegment::new(Inheritor::NAME, &2_u64));
    let Ok(echo) = inheritor.child(&PathSegment::new(echo::Echo::NAME, &())) else {
        panic!("an echo stands beneath an inheritor");
    };
    assert!(engine.table().resolve(&echo).is_some());
}

#[test]
fn a_guest_spawns_a_child_from_its_kind_s_head_through_its_host() {
    // Catches a guest's read of a head its host does not answer, answers without offering the blob's pin, so the
    // spawn from it is refused, or answers while the kind has none.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, home) = with_echo(Engine::new(parts, 1024, 0, 1 << 22, 0));
    let Ok(reporters) = engine.put_code(salted(ECHO)) else {
        panic!("the echo guest, salted, is fit to run");
    };
    let unpublished = engine.add_root_from::<echo::Heir>(&home, &(), &echo::EchoConfig);
    let Err(Refused::Began(fault)) = unpublished else {
        panic!("the heir is refused as it begins, with no head to spawn from");
    };
    let why = fault.read::<echo::Unhatched>(&mut Budget::new(64));
    assert_eq!(why.ok().flatten().map(|unhatched| unhatched.why), Some(9), "refused for having no head");
    // The guest's own kind, which its host holds no table of: its name crossed with it.
    assert_eq!(fault.to_string(), "aether.guest.unhatched (8 bytes)");
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    let config = Publishes { publisher, groups: vec![vec![reporters]] };
    let Ok(_) = engine.add_root::<Publishing>(&(), config) else {
        panic!("the publishing root begins");
    };

    let inherited = engine.add_root_from::<echo::Heir>(&home, &(), &echo::EchoConfig);

    assert!(inherited.is_ok(), "the heir spawns its reporter from the head");
    let heir = ActorPath::from_root(&PathSegment::new(echo::Heir::NAME, &()));
    let Ok(reporter) = heir.child(&PathSegment::new(echo::Reporter::NAME, &5_u64)) else {
        panic!("a reporter stands beneath the heir");
    };
    assert!(engine.table().resolve(&reporter).is_some());
}

/// A native actor that keeps each pong it is sent.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.ledger")]
pub(super) struct Ledger {
    pongs: Vec<u64>,
}

impl Tallies for Ledger {
    fn tally(&self) -> &[u64] {
        &self.pongs
    }
}

#[actor]
impl Ledger {
    fn begin(_: Volley) -> Result<Self, Fault> {
        Ok(Self { pongs: Vec::new() })
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.pongs.push(pong.n);

        Ok(())
    }
}

/// Native evolved root with an added private state field and an extra handler, sharing `CompatRoot`'s kind name.
#[derive(Plain)]
#[kind(name = "aether.guest.compat_root")]
struct NativeCompatRootV2 {
    version: u32,
    extra_private: Str,
}

#[derive(Plain)]
#[kind(name = "aether.guest.compat_added_tell")]
struct CompatAddedTell;

#[actor]
impl NativeCompatRootV2 {
    fn begin(_: echo::EchoConfig) -> Result<Self, Fault> {
        Ok(Self { version: 2, extra_private: aethereal_data::text!("private") })
    }

    #[request]
    fn ask(&mut self, echo::CompatAsk { n }: echo::CompatAsk) -> Result<echo::CompatReply, Fault> {
        Ok(echo::CompatReply { out: n * 2 + u64::from(self.version) })
    }

    #[tell]
    fn extra(&mut self, _: echo::CompatExtra) -> Result<(), Fault> {
        Ok(())
    }

    #[tell]
    fn added(&mut self, _: CompatAddedTell) -> Result<(), Fault> {
        Ok(())
    }
}

/// Native evolved root that dropped the unrelated `CompatExtra` handler while keeping `CompatProto`.
#[derive(Plain)]
#[kind(name = "aether.guest.compat_root")]
struct NativeCompatRootDroppedExtra {
    version: u32,
}

#[actor]
impl NativeCompatRootDroppedExtra {
    fn begin(_: echo::EchoConfig) -> Result<Self, Fault> {
        Ok(Self { version: 3 })
    }

    #[request]
    fn ask(&mut self, echo::CompatAsk { n }: echo::CompatAsk) -> Result<echo::CompatReply, Fault> {
        Ok(echo::CompatReply { out: n * 2 + u64::from(self.version) })
    }
}

/// Native evolved root that dropped `CompatAsk`, breaking both concrete and narrow guests.
#[derive(Plain)]
#[kind(name = "aether.guest.compat_root")]
struct NativeCompatRootDroppedAsk;

#[actor]
impl NativeCompatRootDroppedAsk {
    fn begin(_: echo::EchoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn extra(&mut self, _: echo::CompatExtra) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
fn precompiled_wasm_guest_survives_added_private_fields_and_handlers_on_host_root() {
    // Catches a pre-compiled `.wasm` guest breaking when a native host root adds private state fields or new
    // handlers without changing any wire message the guest speaks (ADR-0006, ADR-0022).
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let Ok(keeper_id) = engine.add_root::<Keeper>(&0, Keeps { key: 0 }) else {
        panic!("keeper begins");
    };
    let keeper = ActorPath::from_root(&PathSegment::new(Keeper::NAME, &0u64));
    let Ok(_) = engine.add_root::<NativeCompatRootV2>(&(), echo::EchoConfig) else {
        panic!("evolved native root begins");
    };
    let concrete =
        engine.add_root_from::<echo::CompatConcreteGuest>(&code, &(), &echo::Ring { keeper: keeper.clone() });
    assert!(concrete.is_ok(), "concrete pre-compiled wasm guest spawns against evolved root: {concrete:?}");
    let Ok(_) = engine.add_root_from::<echo::CompatNarrowGuest>(&code, &(), &echo::Ring { keeper }) else {
        panic!("narrow pre-compiled wasm guest spawns against evolved root");
    };
    settle(&mut engine);

    assert_eq!(kept::<Keeper>(&engine, keeper_id), [44, 44]);
}

#[test]
fn precompiled_wasm_narrow_guest_survives_unrelated_handler_removal_while_concrete_guest_is_refused() {
    // Catches a pre-compiled `.wasm` guest failing to enforce frozen protocol reliances at spawn time, or a narrowed
    // guest freezing unrelated handlers of the target root (ADR-0016, ADR-0022, ADR-0054).
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let Ok(keeper_id) = engine.add_root::<Keeper>(&0, Keeps { key: 0 }) else {
        panic!("keeper begins");
    };
    let keeper = ActorPath::from_root(&PathSegment::new(Keeper::NAME, &0u64));
    let Ok(_) = engine.add_root::<NativeCompatRootDroppedExtra>(&(), echo::EchoConfig) else {
        panic!("root without extra begins");
    };

    let concrete =
        engine.add_root_from::<echo::CompatConcreteGuest>(&code, &(), &echo::Ring { keeper: keeper.clone() });
    assert_eq!(
        concrete.map(|_| ()),
        Err(Refused::Incompatible(echo::CompatRoot::NAME)),
        "concrete guest relying on removed handler is refused before begin"
    );

    let Ok(_) = engine.add_root_from::<echo::CompatNarrowGuest>(&code, &(), &echo::Ring { keeper }) else {
        panic!("narrow guest spawns despite removed unrelated handler");
    };
    settle(&mut engine);

    assert_eq!(kept::<Keeper>(&engine, keeper_id), [45]);
}

#[test]
fn precompiled_wasm_guests_are_refused_when_relied_handler_is_removed() {
    // Catches either concrete or narrowed pre-compiled `.wasm` guests spawning when a handler in their frozen
    // protocol reliance set has been removed from the live host root (ADR-0022, ADR-0054).
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 21, 0));
    let keeper = ActorPath::from_root(&PathSegment::new(Keeper::NAME, &0u64));
    let Ok(_) = engine.add_root::<NativeCompatRootDroppedAsk>(&(), echo::EchoConfig) else {
        panic!("root without ask begins");
    };

    assert_eq!(
        engine
            .add_root_from::<echo::CompatConcreteGuest>(&code, &(), &echo::Ring { keeper: keeper.clone() })
            .map(|_| ()),
        Err(Refused::Incompatible(echo::CompatRoot::NAME))
    );
    assert_eq!(
        engine.add_root_from::<echo::CompatNarrowGuest>(&code, &(), &echo::Ring { keeper }).map(|_| ()),
        Err(Refused::Incompatible(echo::CompatRoot::NAME))
    );
}

#[test]
fn parent_terminates_wasm_guest_child_reclaiming_its_blobs_and_notifying_watchers() {
    // Catches `terminate_child` leaking a WASM guest's instance handle or pinned blobs in linear memory, or failing to
    // deliver `Ended` with `Terminated` when a native parent forcibly evicts a live WASM guest child (ADR-0075).
    use aethereal_actor::{Ended, How, Terminated};

    #[derive(aethereal_data::Bound)]
    #[kind(name = "aether.test.wasm_kill.spawn_vault")]
    struct SpawnVault {
        code: Bytes,
        blob: Bytes,
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.wasm_kill.evict")]
    struct Evict;

    #[derive(aethereal_data::Bound)]
    #[kind(name = "aether.test.wasm_kill.parent")]
    struct WasmParent {
        child: Option<ActorRef<echo::Vault>>,
        terminated_seen: bool,
    }

    #[actor(spawns(echo::Vault))]
    impl WasmParent {
        fn begin(_: echo::EchoConfig) -> Result<Self, Fault> {
            Ok(Self { child: None, terminated_seen: false })
        }

        #[tell]
        fn spawn_vault(&mut self, msg: SpawnVault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let child = turn
                .spawn_from::<echo::Vault>(Origin::Blob(&msg.code), &(), &echo::VaultConfig { initial: msg.blob })
                .map_err(|_| Fault::new(&Doom).expect("fault"))?;
            turn.watch(child);
            self.child = Some(child);

            Ok(())
        }

        #[tell]
        fn evict(&mut self, _: Evict, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            if let Some(child) = self.child {
                assert!(turn.terminate_child(child), "parent terminates its WASM guest child");
            }

            Ok(())
        }

        #[ended]
        fn child_ended(&mut self, ended: Ended) -> Result<(), Fault> {
            if let How::Failed(fault) = ended.how()
                && matches!(fault.read::<Terminated>(&mut Budget::new(1024)), Ok(Some(Terminated)))
            {
                self.terminated_seen = true;
            }

            Ok(())
        }
    }

    // Tight blob budget: fits the echo module plus one 8 KiB payload, not two.
    let budget = ECHO.len() + 12_288;
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1 << 20, 0, budget, 0));
    let Ok(parent_id) = engine.add_root::<WasmParent>(&(), echo::EchoConfig) else {
        panic!("parent begins");
    };
    let mut harness = Harness::bare(engine).expect("harness");
    let parent = harness.root::<WasmParent>();
    let payload = harness.put(vec![0x5a; 8192]).expect("put payload");
    harness.tell(parent, &SpawnVault { code, blob: payload }).expect("tell spawn");
    harness.settle_blocking();

    let child_ref = state::<WasmParent>(aethereal_substrate::harness::Steps::engine(harness.host()), parent_id)
        .child
        .expect("wasm child spawned");
    assert!(aethereal_substrate::harness::Steps::engine(harness.host()).table().is_live(child_ref.id()));
    assert!(harness.put(vec![0x00; 8192]).is_err(), "blob is pinned inside WASM guest, leaving no room for another");

    harness.tell(parent, &Evict).expect("tell evict");
    harness.settle_blocking();

    let engine_ref = aethereal_substrate::harness::Steps::engine(harness.host());
    assert!(!engine_ref.table().is_live(child_ref.id()), "WASM guest child removed from table");
    assert!(state::<WasmParent>(engine_ref, parent_id).terminated_seen, "parent received Terminated ending");
    assert!(harness.put(vec![0x00; 8192]).is_ok(), "blob pinned by terminated WASM guest is reclaimed");
}

#[test]
fn wasm_replaceable_guest_survives_trap_and_close_with_path_routing() -> Result<(), Unheard> {
    // Catches ABI drift or host replay bugs when a native supervisor spawns a real WASM replaceable guest,
    // traps its WASM instance, auto-unbinds, respawns at gen 1, closes cleanly, and respawns at gen 2.
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0));
    let _ = engine.add_root::<echo::PhoenixHost>(&(), echo::PhoenixEmpty)?;
    let _ = engine.add_root::<echo::PhoenixClient>(&(), echo::PhoenixEmpty)?;
    let mut harness = Harness::bare(engine)?;
    let host = harness.root::<echo::PhoenixHost>();
    let client = harness.root::<echo::PhoenixClient>();

    // Spawn WASM gen 0 from native supervisor, verify KeyTaken while live, capture ref, and probe via path.
    let ask0 = harness.ask(host, &echo::SpawnPhoenixFrom { blob: code.clone(), tag: 11 })?;
    harness.settle();
    let Answered::Yes(echo::PhoenixSpawned::Spawned { id_bits: gen0_id }) = harness.answer(ask0)? else {
        panic!("WASM replaceable gen 0 spawns");
    };
    let dup = harness.ask(host, &echo::SpawnPhoenixFrom { blob: code.clone(), tag: 12 })?;
    harness.settle();
    assert_eq!(harness.answer(dup)?, Answered::Yes(echo::PhoenixSpawned::KeyTaken));

    let cap = harness.ask(client, &echo::CapturePhoenix)?;
    harness.settle();
    assert!(matches!(harness.answer(cap)?, Answered::Yes(echo::Pong { n }) if n == gen0_id));

    let probe0 = harness.ask(client, &echo::ProbePhoenix)?;
    harness.settle();
    assert_eq!(harness.answer(probe0)?, Answered::Yes(echo::PhoenixStatus::Live { generation: 0, tag: 11 }));

    // Trap WASM gen 0 (panic inside WASM) -> auto-unbind -> child() and path() see None/Ended.
    let gen0_ref = aethereal_actor::Table::found_binding(
        aethereal_substrate::harness::Steps::engine(harness.host()).table(),
        aethereal_actor::path::<echo::Phoenix>(()).names(),
        echo::Phoenix::KEY,
    )
    .expect("gen 0 bound");
    harness.tell(ActorRef::<echo::Phoenix>::found(gen0_ref), &echo::Crash)?;
    harness.settle();

    let present_after_trap = harness.ask(host, &echo::Ping { n: 0 })?;
    harness.settle();
    assert!(matches!(harness.answer(present_after_trap)?, Answered::Yes(echo::Pong { n: 0 })));

    let probe_dead = harness.ask(client, &echo::ProbePhoenix)?;
    harness.settle();
    assert_eq!(harness.answer(probe_dead)?, Answered::Yes(echo::PhoenixStatus::Ended));

    // Respawn WASM gen 1 after trap -> distinct ActorId, path routes to gen 1, stale gen 0 ref stays dead.
    let ask1 = harness.ask(host, &echo::SpawnPhoenixFrom { blob: code.clone(), tag: 22 })?;
    harness.settle();
    let Answered::Yes(echo::PhoenixSpawned::Spawned { id_bits: gen1_id }) = harness.answer(ask1)? else {
        panic!("WASM replaceable gen 1 spawns after trap");
    };
    assert_ne!(gen0_id, gen1_id);

    let probe1 = harness.ask(client, &echo::ProbePhoenix)?;
    harness.settle();
    assert_eq!(harness.answer(probe1)?, Answered::Yes(echo::PhoenixStatus::Live { generation: 1, tag: 22 }));

    let probe_stale = harness.ask(client, &echo::ProbeCaptured)?;
    harness.settle();
    assert_eq!(harness.answer(probe_stale)?, Answered::Yes(echo::PhoenixStatus::Ended));

    // Clean close of WASM gen 1 -> respawn WASM gen 2.
    let gen1_ref = aethereal_actor::Table::found_binding(
        aethereal_substrate::harness::Steps::engine(harness.host()).table(),
        aethereal_actor::path::<echo::Phoenix>(()).names(),
        echo::Phoenix::KEY,
    )
    .expect("gen 1 bound");
    harness.tell(ActorRef::<echo::Phoenix>::found(gen1_ref), &echo::Shut)?;
    harness.settle();

    let ask2 = harness.ask(host, &echo::SpawnPhoenixFrom { blob: code, tag: 33 })?;
    harness.settle();
    let Answered::Yes(echo::PhoenixSpawned::Spawned { id_bits: gen2_id }) = harness.answer(ask2)? else {
        panic!("WASM replaceable gen 2 spawns after clean close");
    };
    assert_ne!(gen1_id, gen2_id);

    let probe2 = harness.ask(client, &echo::ProbePhoenix)?;
    harness.settle();
    assert_eq!(harness.answer(probe2)?, Answered::Yes(echo::PhoenixStatus::Live { generation: 2, tag: 33 }));

    Ok(())
}

#[test]
fn wasm_supervisor_spawns_and_respawns_replaceable_wasm_child_with_wasm_path_client() -> Result<(), Unheard> {
    // Catches host callout or Hosted::spawn replay bugs when a WASM guest supervisor spawns a replaceable WASM child,
    // closes it, respawns at gen 1, and a WASM client resolves `path::<Phoenix>(())` across generations.
    let (mut engine, code) = with_echo(Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0));
    let _ = engine.add_root_from::<echo::PhoenixHost>(&code, &(), &echo::PhoenixEmpty)?;
    let _ = engine.add_root_from::<echo::PhoenixClient>(&code, &(), &echo::PhoenixEmpty)?;
    let mut harness = Harness::bare(engine)?;
    let host = harness.root::<echo::PhoenixHost>();
    let client = harness.root::<echo::PhoenixClient>();

    let ask0 = harness.ask(host, &echo::SpawnPhoenix { tag: 101 })?;
    harness.settle();
    let Answered::Yes(echo::PhoenixSpawned::Spawned { id_bits: gen0_id }) = harness.answer(ask0)? else {
        panic!("WASM parent spawns WASM replaceable gen 0");
    };
    let dup = harness.ask(host, &echo::SpawnPhoenix { tag: 102 })?;
    harness.settle();
    assert_eq!(harness.answer(dup)?, Answered::Yes(echo::PhoenixSpawned::KeyTaken));

    let cap = harness.ask(client, &echo::CapturePhoenix)?;
    harness.settle();
    assert!(matches!(harness.answer(cap)?, Answered::Yes(echo::Pong { n }) if n == gen0_id));

    let probe0 = harness.ask(client, &echo::ProbePhoenix)?;
    harness.settle();
    assert_eq!(harness.answer(probe0)?, Answered::Yes(echo::PhoenixStatus::Live { generation: 0, tag: 101 }));

    let gen0_ref = aethereal_actor::Table::found_binding(
        aethereal_substrate::harness::Steps::engine(harness.host()).table(),
        aethereal_actor::path::<echo::Phoenix>(()).names(),
        echo::Phoenix::KEY,
    )
    .expect("gen 0 bound");
    harness.tell(ActorRef::<echo::Phoenix>::found(gen0_ref), &echo::Shut)?;
    harness.settle();

    let present_after_close = harness.ask(host, &echo::Ping { n: 0 })?;
    harness.settle();
    assert!(matches!(harness.answer(present_after_close)?, Answered::Yes(echo::Pong { n: 0 })));

    let ask1 = harness.ask(host, &echo::SpawnPhoenix { tag: 202 })?;
    harness.settle();
    let Answered::Yes(echo::PhoenixSpawned::Spawned { id_bits: gen1_id }) = harness.answer(ask1)? else {
        panic!("WASM parent respawns WASM replaceable gen 1");
    };
    assert_ne!(gen0_id, gen1_id);

    let probe1 = harness.ask(client, &echo::ProbePhoenix)?;
    harness.settle();
    assert_eq!(harness.answer(probe1)?, Answered::Yes(echo::PhoenixStatus::Live { generation: 1, tag: 202 }));

    let probe_stale = harness.ask(client, &echo::ProbeCaptured)?;
    harness.settle();
    assert_eq!(harness.answer(probe_stale)?, Answered::Yes(echo::PhoenixStatus::Ended));

    Ok(())
}

#[test]
fn wasm_guest_spawn_named_head_replaceable_terminate_cascade_and_respawn() -> Result<(), Unheard> {
    // Catches broken WASM guest `spawn_named::<Protocol>` (`aethereal_named_len`, protocol-level `spawns(P)` in
    // `aethereal.declared`, `Hosted::spawn` protocol admission, `Refused` validation) or broken WASM guest
    // `turn.terminate_child` (`aethereal_parent_of`, `Staging::Terminate`, cascading subtree teardown, ADR-0076
    // auto-unbind and generation+1 respawn at the same logical slot).
    let (mut engine, worker_blob) = with_echo(Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0));
    let Ok(boss_blob) = engine.put_code(include_bytes!(env!("AETHEREAL_GUEST_ECHO_PEER")).to_vec()) else {
        panic!("peer boss blob is fit to run");
    };
    let Ok(publisher) = engine.publisher() else {
        panic!("engine hands out its publisher once");
    };
    let _ = engine.add_root::<Publishing>(&(), Publishes { publisher, groups: vec![vec![worker_blob]] })?;
    let _ = engine.add_root_from::<echo::NamedBoss>(&boss_blob, &(), &echo::NamedEmpty)?;
    let mut harness = Harness::bare(engine)?;
    harness.settle();

    let boss = harness.root::<echo::NamedBoss>();
    let key = 7_u64;

    // 1. Unauthorized / invalid `spawn_named` cases are cleanly refused before child `begin` runs.
    let wrong_proto = harness.ask(boss, &echo::SpawnNamedHead { kind: echo::WrongLeaf::NAME, key, tag: 1 })?;
    harness.settle();
    assert_eq!(harness.answer(wrong_proto)?, Answered::Yes(echo::NamedOutcome::Nonconforming));

    let wrong_parent = harness.ask(boss, &echo::SpawnNamedHead { kind: echo::RestrictedLeaf::NAME, key, tag: 2 })?;
    harness.settle();
    assert_eq!(harness.answer(wrong_parent)?, Answered::Yes(echo::NamedOutcome::Unplaced));

    let no_head =
        harness.ask(boss, &echo::SpawnNamedHead { kind: KindName::new("aether.guest.no_such_head"), key, tag: 3 })?;
    harness.settle();
    assert_eq!(harness.answer(no_head)?, Answered::Yes(echo::NamedOutcome::NoHead));

    let bad_config = harness.ask(
        boss,
        &echo::SpawnNamedRawHead { kind: echo::NamedLeaf::NAME, key, input: echo::RawConfigKind::Invalid },
    )?;
    harness.settle();
    assert_eq!(harness.answer(bad_config)?, Answered::Yes(echo::NamedOutcome::Config));

    // 2. Authorized `spawn_named::<NamedWorker>` spawns published replaceable child gen 0 + grandchild `NamedSub`.
    let spawn0 = harness.ask(boss, &echo::SpawnNamedHead { kind: echo::NamedLeaf::NAME, key, tag: 10 })?;
    harness.settle();
    let got0 = harness.answer(spawn0)?;
    let Answered::Yes(echo::NamedOutcome::Spawned { child: gen0 }) = got0 else {
        let log = lines(aethereal_substrate::harness::Steps::engine(harness.host()), boss.seated().id);
        panic!("WASM boss spawns published replaceable NamedLeaf gen 0 under NamedWorker: got={got0:?}, log={log:?}");
    };

    // Duplicate spawn at the same logical key is refused with KeyTaken.
    let dup = harness.ask(boss, &echo::SpawnNamedHead { kind: echo::NamedLeaf::NAME, key, tag: 11 })?;
    harness.settle();
    assert_eq!(harness.answer(dup)?, Answered::Yes(echo::NamedOutcome::KeyTaken));

    // Reachable via logical ActorPath both from host Table::resolve and from inside WASM `turn.resolve`.
    let logical_path = ActorPath::from_root(&PathSegment::new(echo::NamedBoss::NAME, &()))
        .child(&PathSegment::new(echo::NamedLeaf::NAME, &key))
        .expect("logical path within depth");
    let resolved_host = aethereal_actor::Table::resolve(
        aethereal_substrate::harness::Steps::engine(harness.host()).table(),
        &logical_path,
    );
    assert_eq!(resolved_host, Some(gen0.seated()));

    let resolved_wasm = harness.ask(boss, &echo::ResolveLogical { kind: echo::NamedLeaf::NAME, key })?;
    harness.settle();
    assert_eq!(harness.answer(resolved_wasm)?, Answered::Yes(echo::ResolvedTarget::Found { actor: gen0 }));

    let gen0_ref = ActorRef::<echo::NamedLeaf>::found(gen0.seated());
    let ping0 = harness.ask(gen0_ref, &echo::Ping { n: 0 })?;
    harness.settle();
    let Answered::Yes(reply0) = harness.answer(ping0)? else {
        panic!("gen 0 answers Ping");
    };
    assert_eq!((reply0.generation, reply0.tag), (0, 10));

    let ping_sub0 = harness.ask(reply0.sub, &echo::Ping { n: 0 })?;
    harness.settle();
    assert!(matches!(harness.answer(ping_sub0)?, Answered::Yes(echo::Pong { n: 10 })));

    // 3. `terminate_child` refuses non-direct children (grandchild and self) while leaving them live.
    let kill_grandchild = harness.ask(boss, &echo::TerminateTarget { target: reply0.sub.into() })?;
    harness.settle();
    assert_eq!(harness.answer(kill_grandchild)?, Answered::Yes(echo::TerminateOutcome { accepted: false }));

    let kill_self = harness.ask(boss, &echo::TerminateTarget { target: boss.into() })?;
    harness.settle();
    assert_eq!(harness.answer(kill_self)?, Answered::Yes(echo::TerminateOutcome { accepted: false }));

    // 4. `terminate_child(gen0)` tears down gen 0 AND grandchild `NamedSub`, and auto-clears the logical binding.
    let kill0 = harness.ask(boss, &echo::TerminateTarget { target: gen0 })?;
    harness.settle();
    assert_eq!(harness.answer(kill0)?, Answered::Yes(echo::TerminateOutcome { accepted: true }));

    let ping_dead_child = harness.ask(gen0_ref, &echo::Ping { n: 0 })?;
    let ping_dead_sub = harness.ask(reply0.sub, &echo::Ping { n: 0 })?;
    harness.settle();
    assert_eq!(harness.answer(ping_dead_child)?, Answered::No(aethereal_actor::Unanswered::Ended));
    assert!(matches!(harness.answer(ping_dead_sub)?, Answered::No(aethereal_actor::Unanswered::Ended)));

    let resolved_after_kill = harness.ask(boss, &echo::ResolveLogical { kind: echo::NamedLeaf::NAME, key })?;
    harness.settle();
    assert_eq!(harness.answer(resolved_after_kill)?, Answered::Yes(echo::ResolvedTarget::Missing));

    // 5. Immediate respawn at the exact same logical slot allocates generation 1 with a distinct ActorId.
    let spawn1 = harness.ask(boss, &echo::SpawnNamedHead { kind: echo::NamedLeaf::NAME, key, tag: 20 })?;
    harness.settle();
    let Answered::Yes(echo::NamedOutcome::Spawned { child: gen1 }) = harness.answer(spawn1)? else {
        panic!("WASM boss respawns generation 1 at same logical slot after terminate_child");
    };
    assert_ne!(gen0.seated().id, gen1.seated().id);

    let gen1_ref = ActorRef::<echo::NamedLeaf>::found(gen1.seated());
    let ping1 = harness.ask(gen1_ref, &echo::Ping { n: 0 })?;
    harness.settle();
    let Answered::Yes(reply1) = harness.answer(ping1)? else {
        panic!("gen 1 answers Ping");
    };
    assert_eq!((reply1.generation, reply1.tag), (1, 20));
    assert_ne!(reply0.sub.seated().id, reply1.sub.seated().id);

    let resolved_gen1 = harness.ask(boss, &echo::ResolveLogical { kind: echo::NamedLeaf::NAME, key })?;
    harness.settle();
    assert_eq!(harness.answer(resolved_gen1)?, Answered::Yes(echo::ResolvedTarget::Found { actor: gen1 }));

    Ok(())
}

#[test]
fn wasm_guest_spawn_named_from_locked_works_and_respawns_after_terminate() -> Result<(), Unheard> {
    // Catches `Origin::Locked` losing `Code::Locked` across the WASM guest boundary (`Other::Locked`) or failing to
    // work with `spawn_named_from::<Protocol>` + `terminate_child` + respawn.
    let (mut engine, locked_blob) = with_echo(Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0));
    let Ok(boss_blob) = engine.put_code(include_bytes!(env!("AETHEREAL_GUEST_ECHO_PEER")).to_vec()) else {
        panic!("peer boss blob is fit to run");
    };
    let _ = engine.add_root_from::<echo::NamedBoss>(&boss_blob, &(), &echo::NamedEmpty)?;
    let mut harness = Harness::bare(engine)?;
    harness.settle();

    let boss = harness.root::<echo::NamedBoss>();
    let key = 42_u64;

    // Spawn from `Origin::Locked` without any published head for `NamedLeaf`.
    let spawn0 = harness
        .ask(boss, &echo::SpawnNamedLocked { blob: locked_blob.clone(), kind: echo::NamedLeaf::NAME, key, tag: 77 })?;
    harness.settle();
    let Answered::Yes(echo::NamedOutcome::Spawned { child: gen0 }) = harness.answer(spawn0)? else {
        panic!("WASM boss spawns locked NamedLeaf gen 0 without a published head");
    };

    let gen0_ref = ActorRef::<echo::NamedLeaf>::found(gen0.seated());
    let ping0 = harness.ask(gen0_ref, &echo::Ping { n: 0 })?;
    harness.settle();
    let Answered::Yes(reply0) = harness.answer(ping0)? else {
        panic!("locked gen 0 answers Ping");
    };
    assert_eq!((reply0.generation, reply0.tag), (0, 77));

    // Publishing a new head must NOT upgrade or move a `Code::Locked` child spawned from WASM.
    let engine = aethereal_substrate::harness::Steps::engine(harness.host());
    let Ok(published_blob) = engine.put_code(salted(ECHO)) else {
        panic!("published worker blob is fit to run");
    };
    let Ok(publisher) = engine.publisher() else {
        panic!("engine hands out its publisher once");
    };
    let _ = engine.add_root::<Publishing>(&(), Publishes { publisher, groups: vec![vec![published_blob]] })?;
    harness.settle();
    let locked_log = lines(aethereal_substrate::harness::Steps::engine(harness.host()), gen0.seated().id);
    assert!(
        locked_log.iter().all(|line| !line.contains("moved to publish")),
        "Origin::Locked child must not move on publish: {locked_log:?}",
    );

    // Terminate and respawn gen 1 via `Origin::Locked` at the same logical slot.
    let kill0 = harness.ask(boss, &echo::TerminateTarget { target: gen0 })?;
    harness.settle();
    assert_eq!(harness.answer(kill0)?, Answered::Yes(echo::TerminateOutcome { accepted: true }));

    let spawn1 =
        harness.ask(boss, &echo::SpawnNamedLocked { blob: locked_blob, kind: echo::NamedLeaf::NAME, key, tag: 88 })?;
    harness.settle();
    let Answered::Yes(echo::NamedOutcome::Spawned { child: gen1 }) = harness.answer(spawn1)? else {
        panic!("WASM boss respawns locked NamedLeaf gen 1 after terminate_child");
    };
    assert_ne!(gen0.seated().id, gen1.seated().id);

    let gen1_ref = ActorRef::<echo::NamedLeaf>::found(gen1.seated());
    let ping1 = harness.ask(gen1_ref, &echo::Ping { n: 0 })?;
    harness.settle();
    let Answered::Yes(reply1) = harness.answer(ping1)? else {
        panic!("locked gen 1 answers Ping");
    };

    assert_eq!((reply1.generation, reply1.tag), (1, 88));

    Ok(())
}
