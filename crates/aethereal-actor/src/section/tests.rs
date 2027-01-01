//! The section's tests: the schema of a state as a constant writes it, and what a host refuses of a section it reads.

use super::*;
use crate::{Fault, actor};
use aethereal_data::{Kind, Schema, SchemaNode, to_bytes};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;

/// A point, which the state below holds in several places, so its node is shared.
#[derive(Plain)]
#[kind(name = "aether.test.point")]
struct Point {
    x: f32,
    y: f32,
}

/// A point's layout under other names: the same kind as a point, as names are not in a kind's identity (ADR-0006).
#[derive(Plain)]
struct Spot {
    across: f32,
    up: f32,
}

/// A point's names over another layout.
#[derive(Plain)]
struct Wide {
    x: f64,
    y: f32,
}

/// A mark, of each kind of variant.
#[derive(Plain)]
enum Mark {
    Bare,
    At(Point, u8),
    Named { point: Point, label: String },
}

/// A state of every shape a schema has but a JSON value, some held twice and some nested in others.
#[derive(Plain)]
struct Everything {
    on: bool,
    count: i64,
    ratio: f64,
    label: String,
    bytes: Vec<u8>,
    maybe: Option<Point>,
    points: Vec<Point>,
    corners: [Point; 4],
    marks: BTreeMap<String, Mark>,
    pair: (u8, Point),
    again: Point,
}

/// A state of every shape a schema has, a JSON value among them, which no plain type here holds.
const EVERYTHING: &Shape = &Shape::Tuple { elements: &[Everything::SHAPE, Shape::Json] };
const ROOM: usize = state::shapes(EVERYTHING);
const LEN: usize = state::write::<ROOM>(&mut [], 0, EVERYTHING);
const WRITTEN: [u8; LEN] = {
    let mut out = [0; LEN];
    state::write::<ROOM>(&mut out, 0, EVERYTHING);

    out
};

/// A section of the one type of a point's name and id, whose state is of the schema `state`.
fn section_of_a_point(state: SchemaNodes) -> Vec<u8> {
    let point = Made {
        name: Point::NAME,
        id: KindId::of::<Point>(),
        key: Point::KEY,
        config: KindId::of::<Point>(),
        keyed: Key::Singleton,
        replaceable: false,
        spawner: Spawned::Anyone,
        depends: vec![],
        spawns: vec![],
        spawns_protocols: vec![],
        handlers: vec![],
        turns: Turns::InSteps,
        state,
        config_schema: SchemaNodes::of(&Point::SHAPE),
    };
    let Ok(section) = to_bytes(&vec![point]) else {
        panic!("a section encodes");
    };

    section
}

#[test]
fn a_state_written_in_a_constant_is_the_flat_schema_its_shape_makes() {
    // Catches the constant writer of a state's schema and `SchemaNodes::of` drifting apart: a shape given a node when
    // one equal to it has one, children written in another order, or a selector numbered otherwise than the case it
    // stands for, so a host refuses the section, or reads a schema other than the type's.
    let Ok(made) = to_bytes(&SchemaNodes::of(EVERYTHING)) else {
        panic!("a flat schema encodes");
    };

    assert_eq!(WRITTEN.to_vec(), made);
}

#[test]
fn a_section_is_refused_for_a_state_of_another_layout_than_its_id_and_taken_for_one_renamed() {
    // Catches a section taken whose type's state is of another layout than its id, by which a moving actor's state
    // would be read (ADR-0054), and a check that compares names, which a kind's identity leaves out (ADR-0006), so a
    // field renamed refuses its module.
    let mut budget = Budget::new(1 << 16);
    let wide = read(&section_of_a_point(SchemaNodes::of(&Wide::SHAPE)), &mut budget).err();
    let spot = read(&section_of_a_point(SchemaNodes::of(&Spot::SHAPE)), &mut budget).map(|made| made.len());

    assert_eq!((wide, spot), (Some(Unfit::Misstated(Point::NAME)), Ok(1)));
}

#[test]
fn a_section_whose_state_does_not_read_back_is_refused() {
    // Catches a state's schema read without the checks a flat schema is read with, so a node naming one after it
    // reaches the walk a moving actor's state is read by (ADR-0003, ADR-0054).
    let state = SchemaNodes::of(&Point::SHAPE);
    let (Ok(written), Ok(forward)) = (to_bytes(&state), to_bytes(&vec![SchemaNode::Sequence(1), SchemaNode::Boolean]))
    else {
        panic!("a schema encodes");
    };
    let section = section_of_a_point(state);
    let kept = section.len() - written.len();
    let unread: Vec<u8> = section.iter().copied().take(kept).chain(forward).collect();

    assert_eq!(read(&unread, &mut Budget::new(1 << 16)).err(), Some(Unfit::Undeclared));
}

/// A sync actor, which runs its turns inside the steps.
#[derive(Plain)]
#[kind(name = "aether.test.section.prompt")]
struct Prompt;

#[actor]
impl Prompt {
    fn begin(prompt: Prompt) -> Result<Self, Fault> {
        Ok(prompt)
    }
}

/// A blocking actor that sets no deadline.
#[derive(Plain)]
#[kind(name = "aether.test.section.grinder")]
struct Grinder;

#[actor(blocking)]
impl Grinder {
    fn begin(grinder: Grinder) -> Result<Self, Fault> {
        Ok(grinder)
    }
}

/// A blocking actor whose every turn ends past its deadline.
#[derive(Plain)]
#[kind(name = "aether.test.section.bounded")]
struct Bounded;

#[actor(blocking, deadline_millis = 250)]
impl Bounded {
    fn begin(bounded: Bounded) -> Result<Self, Fault> {
        Ok(bounded)
    }
}

#[test]
fn a_section_carries_each_type_s_color_and_deadline_to_its_host() {
    // Catches the constant writer and the plain reader of where a type runs its turns drifting apart, so a host reads
    // the next field from inside a deadline; a guest's blocking type read back as sync, which its host would run inside
    // the steps; and a deadline dropped, or read as another, so a spinning guest is never ended (ADR-0072).
    const TYPES: &[&Declared] = &[Declared::of::<Prompt>(), Declared::of::<Grinder>(), Declared::of::<Bounded>()];
    const ROOM: usize = room(TYPES);
    const LEN: usize = len::<ROOM>(TYPES);
    const BYTES: [u8; LEN] = bytes::<LEN, ROOM>(TYPES);

    let Ok(made) = read(&BYTES, &mut Budget::new(1 << 16)) else {
        panic!("a section of sync and blocking types reads back");
    };
    let turns: Vec<Turns> = made.iter().map(|made| made.turns).collect();
    let leaked: Vec<(bool, Option<u64>)> = made
        .iter()
        .map(Made::to_declared)
        .map(|declared| (declared.is_blocking(), declared.deadline_nanos()))
        .collect();

    assert_eq!(
        turns,
        [Turns::InSteps, Turns::Apart { deadline_nanos: None }, Turns::Apart { deadline_nanos: Some(250_000_000) }]
    );
    assert_eq!(leaked, [(false, None), (true, None), (true, Some(250_000_000))]);
}

#[test]
fn a_section_written_by_its_host_reads_back_as_the_constant_wrote_it() {
    // Catches `Made`'s plain layout and the constant writer placing where a type runs its turns differently, so a
    // section a host builds itself, as a test's does, reads as another type than one a guest's build wrote (ADR-0072).
    const TYPES: &[&Declared] = &[Declared::of::<Bounded>()];
    const ROOM: usize = room(TYPES);
    const LEN: usize = len::<ROOM>(TYPES);
    const BYTES: [u8; LEN] = bytes::<LEN, ROOM>(TYPES);
    let Ok(made) = read(&BYTES, &mut Budget::new(1 << 16)) else {
        panic!("a section of a blocking type reads back");
    };

    let Ok(again) = to_bytes(&made) else {
        panic!("a section read back encodes");
    };

    assert_eq!(again, BYTES.to_vec());
}

#[test]
fn a_section_with_a_forged_key_is_refused() {
    // Catches a guest section claiming a `KindKey` that matches neither its name-based key nor its state-id key,
    // which would allow impersonating another actor's typed-path identity (ADR-0006, ADR-0022).
    let forged = Made {
        name: Point::NAME,
        id: KindId::of::<Point>(),
        key: KindKey::name(&KindName::new("aether.test.other")),
        config: KindId::of::<Point>(),
        keyed: Key::Singleton,
        replaceable: false,
        spawner: Spawned::Anyone,
        depends: vec![],
        spawns: vec![],
        spawns_protocols: vec![],
        handlers: vec![],
        turns: Turns::InSteps,
        state: SchemaNodes::of(&Point::SHAPE),
        config_schema: SchemaNodes::of(&Point::SHAPE),
    };
    let Ok(written) = to_bytes(&vec![forged]) else {
        panic!("forged section encodes");
    };
    let mut budget = Budget::new(1 << 16);

    assert_eq!(read(&written, &mut budget).err(), Some(Unfit::Misstated(Point::NAME)));
}

#[test]
fn concrete_and_narrowed_depends_round_trip_their_frozen_reliances_through_a_section() {
    // Catches `section::bytes` / `section::read` dropping or scrambling frozen `Relying` entries on concrete vs
    // narrowed typed-path dependencies (ADR-0022, ADR-0059).
    #[derive(Plain)]
    #[kind(name = "aether.test.sec.ping")]
    struct Ping;

    #[derive(Plain)]
    #[kind(name = "aether.test.sec.ask")]
    struct Ask;

    #[derive(Plain)]
    #[kind(name = "aether.test.sec.reply")]
    struct Reply;

    #[crate::protocol(Ask(answers = Reply))]
    struct OnlyAsk;

    #[derive(Plain)]
    #[kind(name = "aether.test.sec.target")]
    struct Target;

    #[actor]
    impl Target {
        fn begin(target: Self) -> Result<Self, Fault> {
            Ok(target)
        }

        #[tell]
        fn ping(&mut self, _: Ping) -> Result<(), Fault> {
            Ok(())
        }

        #[request]
        fn ask(&mut self, _: Ask) -> Result<Reply, Fault> {
            Ok(Reply)
        }
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.sec.concrete_dep")]
    struct ConcreteDep;

    #[actor(depends(Target))]
    impl ConcreteDep {
        fn begin(dep: Self) -> Result<Self, Fault> {
            Ok(dep)
        }
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.sec.narrow_dep")]
    struct NarrowDep;

    #[actor(depends(Target as OnlyAsk))]
    impl NarrowDep {
        fn begin(dep: Self) -> Result<Self, Fault> {
            Ok(dep)
        }
    }

    const TYPES: &[&Declared] = &[Declared::of::<ConcreteDep>(), Declared::of::<NarrowDep>()];
    const ROOM: usize = room(TYPES);
    const LEN: usize = len::<ROOM>(TYPES);
    const BYTES: [u8; LEN] = bytes::<LEN, ROOM>(TYPES);

    let mut budget = Budget::new(1 << 16);
    let Ok(made) = read(&BYTES, &mut budget) else {
        panic!("section reads back");
    };
    let built: Vec<DeclaredRef> = made.iter().map(Made::to_declared).collect();
    let concrete = built[0].depends().next().expect("concrete depends entry");
    let narrow = built[1].depends().next().expect("narrow depends entry");

    assert_eq!(concrete.key, Target::KEY);
    assert_eq!(
        concrete.relying(),
        &[Relying::told(KindId::of::<Ping>()), Relying::answered(KindId::of::<Ask>(), &[KindId::of::<Reply>()])]
    );
    assert_eq!(narrow.key, Target::KEY);
    assert_eq!(narrow.relying(), &[Relying::answered(KindId::of::<Ask>(), &[KindId::of::<Reply>()])]);
    assert_eq!(built[0].as_declared(), Declared::of::<ConcreteDep>());
    assert_eq!(built[1].as_declared(), Declared::of::<NarrowDep>());
}

#[test]
fn config_schema_round_trips_through_the_declared_section() {
    // Catches `section::bytes` / `section::read` dropping or mismatching an actor's config schema when its config
    // type differs from its state, which would break dynamic raw-bytes spawn validation (ADR-0059, ADR-0075).
    use crate::{Fault, actor};
    use aethereal_data::{Schema, to_bytes};

    #[derive(Plain)]
    #[kind(name = "aether.test.sec.daemon_config")]
    struct DaemonConfig {
        budget_bytes: u64,
        label: aethereal_data::Str,
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.sec.daemon_state")]
    struct DaemonState {
        started: bool,
    }

    #[actor]
    impl DaemonState {
        fn begin(_: DaemonConfig) -> Result<Self, Fault> {
            Ok(Self { started: true })
        }
    }

    const TYPES: &[&Declared] = &[Declared::of::<DaemonState>()];
    const ROOM: usize = room(TYPES);
    const LEN: usize = len::<ROOM>(TYPES);
    const BYTES: [u8; LEN] = bytes::<LEN, ROOM>(TYPES);

    let mut budget = Budget::new(1 << 16);
    let Ok(made) = read(&BYTES, &mut budget) else {
        panic!("section reads back");
    };
    let built = made[0].to_declared();
    let config_nodes = built.config_schema().nodes();
    assert_eq!(config_nodes.as_ref(), &SchemaNodes::of(&DaemonConfig::SHAPE));

    let Ok(valid) = to_bytes(&DaemonConfig { budget_bytes: 1024, label: aethereal_data::text!("ok") }) else {
        panic!("config encodes");
    };
    assert!(config_nodes.validate_bytes(&valid, &mut Budget::new(1024)).is_ok());
    assert!(config_nodes.validate_bytes(&[0xff, 0xff], &mut Budget::new(1024)).is_err());
}

#[test]
fn replaceable_flag_round_trips_through_declared_section_and_depends() {
    // Catches `replaceable` being dropped on either the actor's own declaration or a dependency's leaf segment.
    #[derive(Plain)]
    #[kind(name = "aether.test.section.sup")]
    struct Sup;

    #[actor(parent = crate::Top)]
    impl Sup {
        fn begin(config: Self) -> Result<Self, Fault> {
            Ok(config)
        }
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.section.rep")]
    struct Rep;

    #[actor(parent = Sup, replaceable)]
    impl Rep {
        fn begin(config: Self) -> Result<Self, Fault> {
            Ok(config)
        }
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.section.user")]
    struct User;

    #[actor(parent = crate::Top, depends(Rep))]
    impl User {
        fn begin(config: Self) -> Result<Self, Fault> {
            Ok(config)
        }
    }

    const TYPES: &[&Declared] = &[Declared::of::<Rep>(), Declared::of::<User>()];
    const ROOM: usize = room(TYPES);
    const LEN: usize = len::<ROOM>(TYPES);
    const WRITTEN: [u8; LEN] = bytes::<LEN, ROOM>(TYPES);

    let read = read(&WRITTEN, &mut Budget::new(1 << 16)).expect("section decodes");
    assert_eq!(read.len(), 2);
    assert!(read[0].replaceable);
    assert!(read[0].to_declared().is_replaceable());
    assert!(!read[1].replaceable);
    assert!(!read[1].to_declared().is_replaceable());
    let dep = read[1].to_declared().depends().next().expect("user depends on rep").clone();
    assert!(dep.replaceable);
    assert_eq!(*read[0].to_declared(), *Declared::of::<Rep>());
    assert_eq!(*read[1].to_declared(), *Declared::of::<User>());
}

#[test]
fn spawns_protocols_round_trip_through_declared_section_and_to_made() {
    // Catches `spawns(Protocol)` losing its protocol reliances during `section::bytes`, `section::read`,
    // `to_declared`, `to_made`, or `section::of`, or mis-evaluating `Declared::spawns_target`.
    #[derive(Plain)]
    #[kind(name = "aether.test.section.work_ask")]
    struct WorkAsk;

    #[derive(Plain)]
    #[kind(name = "aether.test.section.work_reply")]
    struct WorkReply;

    #[crate::protocol(WorkAsk(answers = WorkReply))]
    struct WorkProto;

    #[derive(Plain)]
    #[kind(name = "aether.test.section.boss")]
    struct Boss;

    #[actor(parent = crate::Top, spawns(WorkProto))]
    impl Boss {
        fn begin(config: Self) -> Result<Self, Fault> {
            Ok(config)
        }
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.section.good_worker")]
    struct GoodWorker;

    #[actor(parent = crate::Anywhere)]
    impl GoodWorker {
        fn begin(config: Self) -> Result<Self, Fault> {
            Ok(config)
        }

        #[request]
        fn work(&mut self, _: WorkAsk) -> Result<WorkReply, Fault> {
            Ok(WorkReply)
        }
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.section.bad_worker")]
    struct BadWorker;

    #[actor(parent = crate::Anywhere)]
    impl BadWorker {
        fn begin(config: Self) -> Result<Self, Fault> {
            Ok(config)
        }
    }

    const TYPES: &[&Declared] = &[Declared::of::<Boss>(), Declared::of::<GoodWorker>(), Declared::of::<BadWorker>()];
    const ROOM: usize = room(TYPES);
    const LEN: usize = len::<ROOM>(TYPES);
    const WRITTEN: [u8; LEN] = bytes::<LEN, ROOM>(TYPES);

    let Ok(decoded) = read(&WRITTEN, &mut Budget::new(1 << 16)) else {
        panic!("spawns_protocols section decodes");
    };
    let boss = decoded[0].to_declared();
    let good = decoded[1].to_declared();
    let bad = decoded[2].to_declared();

    assert_eq!(*boss, *Declared::of::<Boss>());
    assert_eq!(boss.spawns_protocols().len(), 1);
    assert!(boss.spawns_target(&good));
    assert!(!boss.spawns_target(&bad));

    let round_tripped = to_made(&boss).to_declared();

    assert_eq!(*round_tripped, *boss);
    assert_eq!(of(&round_tripped), of(&boss));
}

#[test]
fn forged_empty_spawned_protocol_is_refused_by_section_read() {
    // Catches a forged guest module declaring an empty `spawns_protocols` entry that would vacuously match every
    // target actor type.
    let forged = Made {
        name: Point::NAME,
        id: KindId::of::<Point>(),
        key: Point::KEY,
        config: KindId::of::<Point>(),
        keyed: Key::Singleton,
        replaceable: false,
        spawner: Spawned::Anyone,
        depends: vec![],
        spawns: vec![],
        spawns_protocols: vec![SpawnedProtocol { relying: vec![] }],
        handlers: vec![],
        turns: Turns::InSteps,
        state: SchemaNodes::of(&Point::SHAPE),
        config_schema: SchemaNodes::of(&Point::SHAPE),
    };
    let Ok(written) = to_bytes(&vec![forged]) else {
        panic!("forged section encodes");
    };

    let mut budget = Budget::new(1 << 16);

    assert_eq!(read(&written, &mut budget).err(), Some(Unfit::Undeclared));
}
