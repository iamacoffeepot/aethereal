//! The baker on the pumped harness: each slab runs when the test pumps it, or inline as in a browser (ADR-0072).

use super::worker::BakeSlab;
use super::{Bake, BakeGround, BakeWorker, Baker, BakerConfig, Close, DEFAULT_CACHE_BYTES, InFlight, Pace};
use crate::{
    BakeRefused, Baked, Detail, FormBake, Layer, Level, MeshPart, NO_FLOW, Piece, Progress, Sculpt, SculptRefused,
    SculptVertex, pack_direction,
};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Refused, Render, Tick, Turn, Unanswered, actor};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid, Terrain,
};
use aethereal_math::{Quat, Vec3};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Asked, Bench, Harness, Steps, Unheard};
use core::iter;
use core::time::Duration;
use std::num::NonZeroUsize;

const DETAIL: Detail = Detail { cell_meters: 0.02, halvings: 1 };

const PAINT: Paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 1.0 };

/// A ball of `radius` metres.
fn ball(radius: f32) -> Form {
    let rest = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
    let shape =
        Shape::RoundCone { from: Vec3::ZERO, to: Vec3::ZERO, from_radius_meters: radius, to_radius_meters: radius };
    Form {
        skeleton: Skeleton { bones: vec![Bone { name: text!("root"), parent: Parent::Root, rest }] },
        materials: 1,
        nodes: vec![SdfNode::Shape { shape, paint: PAINT, bone: BoneId(0) }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    }
}

/// The solid layer of `form`, made with no actor.
fn made(form: Form) -> Result<MeshPart, BakeRefused> {
    let mut bake = FormBake::new(form, DETAIL)?;
    while bake.advance(1 << 16)? == Progress::More {}
    Ok(bake.finish().remove(0))
}

/// A harness over an engine whose cycle holds `Tick`, with room for `blob_bytes` of blobs.
fn cycling(blob_bytes: usize) -> Result<Harness<Bench>, Unheard> {
    let engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, blob_bytes, 0);
    Harness::bare(engine.with_cycle::<(Tick, Render)>().ready())
}

/// A baker of slabs of `slab_cells`.
fn baking(pace: Pace, slab_cells: u32) -> Result<(Harness<Bench>, ActorRef<Baker>), Unheard> {
    let mut harness = cycling(1 << 24)?;
    harness.add_root::<Baker>(&(), BakerConfig { pace, slab_cells, cache_bytes: DEFAULT_CACHE_BYTES })?;
    harness.settle();
    let baker = harness.root::<Baker>();
    Ok((harness, baker))
}

fn ask(harness: &mut Harness<Bench>, baker: ActorRef<Baker>, form: &Form) -> Result<Asked<Baked>, Unheard> {
    let form = harness.put(to_bytes(form)?)?;
    harness.ask(baker, &Bake { form, sculpts: Vec::new(), detail: DETAIL })
}

/// Why a bake was refused, or `None` when it was made.
fn refusal(answered: &Answered<Baked>) -> Option<BakeRefused> {
    match answered {
        Answered::Yes(Baked::Made(_)) => None,
        Answered::Yes(Baked::Refused(refused)) => Some(*refused),
        Answered::No(why) => panic!("the baker answers every bake: {why:?}"),
    }
}

#[test]
fn a_bake_is_answered_with_the_bytes_the_extraction_makes() -> Result<(), Unheard> {
    // Catches blobs that change places, a layer let go, and a key that two details share.
    let (mut harness, baker) = baking(Pace::Eager, 4096)?;
    let asked = ask(&mut harness, baker, &ball(0.1))?;
    harness.settle_blocking();
    let Answered::Yes(Baked::Made(form)) = harness.answer(asked)? else {
        panic!("a ball bakes");
    };
    let coarser = harness.put(to_bytes(&ball(0.1))?)?;
    let asked =
        harness.ask(baker, &Bake { form: coarser, sculpts: Vec::new(), detail: Detail { halvings: 0, ..DETAIL } })?;
    harness.settle_blocking();
    let Answered::Yes(Baked::Made(other)) = harness.answer(asked)? else {
        panic!("a ball bakes");
    };
    let Ok(expected) = made(ball(0.1)) else {
        panic!("a ball bakes");
    };

    assert_eq!(form.parts.len(), 1);
    assert_eq!(harness.read(&form.parts[0].vertices), Some(expected.vertex_bytes().as_slice()));
    assert_eq!(harness.read(&form.parts[0].indices), Some(expected.index_bytes().as_slice()));
    assert_eq!(form.bounds, expected.bounds());
    assert_ne!(form.key, other.key);
    Ok(())
}

#[test]
fn cycles_run_to_their_end_while_a_slab_is_away() -> Result<(), Unheard> {
    // Catches a bake that runs within a step: every frame would wait for it.
    let (mut harness, baker) = baking(Pace::Eager, 4096)?;
    let asked = ask(&mut harness, baker, &ball(0.1))?;
    harness.settle();
    for _ in 0..10 {
        harness.advance(Duration::from_millis(8));
        harness.settle();
        let away = Steps::engine(harness.host()).blocking_in_flight().len();
        assert_eq!(away, 1, "the slab is still away");
        assert!(harness.host().engine().has_cycled(), "the cycle came to its end without it");
    }
    harness.settle_blocking();

    assert_eq!(refusal(&harness.answer(asked)?), None);
    Ok(())
}

#[test]
fn a_baker_that_paces_itself_makes_one_slab_a_tick() -> Result<(), Unheard> {
    // Catches slabs asked for as each is answered, all of which a browser would run within one frame, and two bakes
    // that take a slab each.
    let (mut harness, baker) = baking(Pace::EachTick, 512)?;
    let form = ask(&mut harness, baker, &ball(0.1))?;
    let terrain = Terrain {
        corner: Vec3::ZERO,
        cell_meters: 1.0,
        columns: 2,
        heights_meters: vec![0.0; 4],
        materials: 1,
        paints: vec![PAINT],
    };
    let terrain = harness.put(to_bytes(&terrain)?)?;
    let ground = harness.ask(baker, &BakeGround { terrain })?;
    harness.settle_blocking();
    assert!(!harness.pump_one_blocking(), "nothing is made before the first tick");
    for _ in 0..3 {
        harness.advance(Duration::from_millis(8));
        harness.settle();
    }
    let away: Vec<usize> =
        harness.host().engine().blocking_in_flight().iter().map(|flight| flight.inbox_depth).collect();
    assert_eq!(away, [0], "a slab that outlasts its tick is not asked for again");
    assert!(harness.pump_one_blocking());
    harness.settle();

    let mut ticks = 0;
    while !harness.state(baker)?.baking.is_empty() {
        harness.advance(Duration::from_millis(8));
        harness.settle();
        let mut slabs = 0;
        while harness.pump_one_blocking() {
            slabs += 1;
            harness.settle();
        }
        assert_eq!(slabs, 1, "tick {ticks}");
        ticks += 1;
    }

    assert!(ticks > 10, "the ball takes more than {ticks} slabs");
    assert_eq!(refusal(&harness.answer(form)?), None);
    assert_eq!(refusal(&harness.answer(ground)?), None);
    Ok(())
}

#[test]
fn a_newer_bake_takes_the_place_of_its_asker_s_last() -> Result<(), Unheard> {
    // Catches a slider dragged across fifty places that costs fifty bakes, an old bake that never hears, and a worker
    // left behind, whether its slab was away or waited for a tick.
    for pace in [Pace::Eager, Pace::EachTick] {
        let (mut harness, baker) = baking(pace, 512)?;
        let old = ask(&mut harness, baker, &ball(0.1))?;
        harness.settle();
        let left = harness.state(baker)?.baking[0].worker;
        let new = ask(&mut harness, baker, &ball(0.05))?;
        harness.settle();
        assert_eq!(refusal(&harness.answer(old)?), Some(BakeRefused::Interrupted), "{pace:?}");

        while !harness.state(baker)?.baking.is_empty() {
            harness.advance(Duration::from_millis(8));
            harness.settle_blocking();
        }
        assert_eq!(refusal(&harness.answer(new)?), None, "{pace:?}");
        assert!(harness.state(left).is_err(), "{pace:?}: the old worker has closed");
    }
    Ok(())
}

#[test]
fn a_slab_that_is_told_to_stop_says_so_within_it() -> Result<(), Unheard> {
    // Catches a worker that never looks whether it is still wanted: a slab is as long as its host likes, and the crew
    // would finish each one that no one waits for. The test asks for the slab, so that it hears what came of it.
    let (mut harness, baker) = baking(Pace::EachTick, 512)?;
    let old = ask(&mut harness, baker, &ball(0.1))?;
    harness.settle();
    let InFlight { worker, document, .. } = &harness.state(baker)?.baking[0];
    let (worker, document) = (*worker, document.clone());
    let slab = harness.ask(worker, &BakeSlab { document })?;
    harness.settle();
    let new = ask(&mut harness, baker, &ball(0.05))?;
    harness.settle();
    assert!(harness.pump_one_blocking());
    harness.settle();

    // Under ADR-0072 §5, `turn.interrupt(worker)` is a poison pill that ends the worker and answers pending slabs
    // `Unanswered::Ended` without committing late state.
    assert!(matches!(harness.answer(slab)?, Answered::No(Unanswered::Ended)));
    assert_eq!(refusal(&harness.answer(old)?), Some(BakeRefused::Interrupted));
    while !harness.state(baker)?.baking.is_empty() {
        harness.advance(Duration::from_millis(8));
        harness.settle_blocking();
    }
    assert_eq!(refusal(&harness.answer(new)?), None);
    Ok(())
}

/// An asker that ends when it is told to, whose bake no one then waits for.
#[derive(Plain)]
#[kind(name = "aether.test.ichor.passer_by")]
struct PasserBy;

/// Tells a passer-by to ask for a bake.
#[derive(Bound)]
#[kind(name = "aether.test.ichor.ask_for")]
struct AskFor {
    baker: ActorRef<Baker>,
    bake: Bake,
}

/// Tells a passer-by to end.
#[derive(Plain)]
#[kind(name = "aether.test.ichor.leave")]
struct Leave;

/// What a passer-by keeps for its bake.
#[derive(Plain)]
#[kind(name = "aether.test.ichor.waiting")]
struct Waiting;

#[actor]
impl PasserBy {
    fn begin(passer_by: Self) -> Result<Self, Fault> {
        Ok(passer_by)
    }

    #[tell]
    fn ask(&mut self, asked: AskFor, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(asked.baker).ask(&asked.bake, &Waiting)?;
        Ok(())
    }

    #[tell]
    fn leave(&mut self, _: Leave, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        Ok(())
    }

    #[answer]
    fn baked(&mut self, _: (Answered<Baked>, Waiting)) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
fn a_bake_ends_with_its_asker() -> Result<(), Unheard> {
    // Catches a bake that goes on for no one, a second of the crew's time for each character that left.
    let (mut harness, baker) = baking(Pace::EachTick, 512)?;
    harness.add_root::<PasserBy>(&(), PasserBy)?;
    harness.settle();
    let passer_by = harness.root::<PasserBy>();
    let form = harness.put(to_bytes(&ball(0.1))?)?;
    harness.tell(passer_by, &AskFor { baker, bake: Bake { form, sculpts: Vec::new(), detail: DETAIL } })?;
    harness.settle();
    let worker = harness.state(baker)?.baking[0].worker;

    harness.tell(passer_by, &Leave)?;
    harness.settle_blocking();

    assert!(harness.state(baker)?.baking.is_empty());
    assert!(harness.state(worker).is_err(), "its worker has closed");
    Ok(())
}

/// The workers of the bakes that `baker` is at.
fn workers(harness: &mut Harness<Bench>, baker: ActorRef<Baker>) -> Result<Vec<ActorRef<BakeWorker>>, Unheard> {
    Ok(harness.state(baker)?.baking.iter().map(|baking| baking.worker).collect())
}

#[test]
fn a_worker_is_gone_once_its_bake_is_answered() -> Result<(), Unheard> {
    // Catches a worker that stands idle after its bake, made or refused: one more would stay for every bake there is.
    for pace in [Pace::Eager, Pace::EachTick] {
        let (mut harness, baker) = baking(pace, 4096)?;
        let mut worked = Vec::new();
        for radius in [0.05, f32::NAN, 0.06, 0.07] {
            let asked = ask(&mut harness, baker, &ball(radius))?;
            harness.settle();
            worked.extend(workers(&mut harness, baker)?);
            while !harness.state(baker)?.baking.is_empty() {
                harness.advance(Duration::from_millis(8));
                harness.settle_blocking();
            }
            assert_eq!(refusal(&harness.answer(asked)?).is_some(), radius.is_nan(), "{pace:?} {radius}");
        }

        assert_eq!(worked.len(), 4, "{pace:?}: each bake has a worker of its own");
        for worker in worked {
            assert!(harness.state(worker).is_err(), "{pace:?}: {worker:?} has closed");
        }
        assert!(harness.state(baker).is_ok(), "{pace:?}: the baker goes on");
    }
    Ok(())
}

#[test]
fn a_baker_told_to_close_stops_its_bakes_and_answers_them() -> Result<(), Unheard> {
    // Catches a worker left behind by a baker that closes, whether its slab was away or waited for a tick, and an asker
    // that hears only that the baker ended, or nothing.
    for pace in [Pace::Eager, Pace::EachTick] {
        let (mut harness, baker) = baking(pace, 512)?;
        let asked = ask(&mut harness, baker, &ball(0.1))?;
        harness.settle();
        let worked = workers(&mut harness, baker)?;
        assert_eq!(worked.len(), 1, "{pace:?}");

        harness.tell(baker, &Close)?;
        harness.settle_blocking();

        assert_eq!(refusal(&harness.answer(asked)?), Some(BakeRefused::Interrupted), "{pace:?}");
        assert!(harness.state(baker).is_err(), "{pace:?}: the baker has closed");
        assert!(harness.state(worked[0]).is_err(), "{pace:?}: its worker has closed");
    }
    Ok(())
}

/// The parent of a baker, which tells it nothing as it ends.
#[derive(Bound)]
#[kind(name = "aether.test.ichor.landlord")]
struct Landlord {
    baker: ActorRef<Baker>,
}

/// The parent of a landlord, as a root that fails stops its program.
#[derive(Bound)]
#[kind(name = "aether.test.ichor.street")]
struct Street {
    landlord: ActorRef<Landlord>,
}

/// How a landlord ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ichor.depart")]
enum Depart {
    Closing,
    Failing,
}

fn spawned<T>(spawned: Result<T, Refused>) -> T {
    spawned.unwrap_or_else(|refused| panic!("a child is stood up: {refused}"))
}

#[actor(spawns(Landlord))]
impl Street {
    fn begin(config: BakerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { landlord: spawned(turn.spawn::<Landlord>(&(), config)) })
    }
}

#[actor(parent = Street, spawns(Baker))]
impl Landlord {
    fn begin(config: BakerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { baker: spawned(turn.spawn::<Baker>(&(), config)) })
    }

    #[tell]
    fn depart(&mut self, depart: Depart, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match depart {
            Depart::Closing => {
                turn.close();
                Ok(())
            }
            Depart::Failing => Err(Fault::new(&depart)?),
        }
    }
}

#[test]
fn a_baker_that_is_a_child_ends_with_its_parent() -> Result<(), Unheard> {
    // Catches a baker that outlives the actor that stood it up, as a child does unless it watches, with the bake it is
    // at, and one that takes its parent for ended as both begin in one step.
    for depart in [Depart::Closing, Depart::Failing] {
        let mut harness = cycling(1 << 24)?;
        harness.add_root::<Street>(
            &(),
            BakerConfig { pace: Pace::EachTick, slab_cells: 512, cache_bytes: DEFAULT_CACHE_BYTES },
        )?;
        harness.settle();
        let street = harness.root::<Street>();
        let landlord = harness.state(street)?.landlord;
        let baker = harness.state(landlord)?.baker;
        let asked = ask(&mut harness, baker, &ball(0.1))?;
        harness.settle();
        let worked = workers(&mut harness, baker)?;
        assert_eq!(worked.len(), 1, "{depart:?}: it bakes while its parent stands");

        harness.tell(landlord, &depart)?;
        harness.settle_blocking();

        assert_eq!(refusal(&harness.answer(asked)?), Some(BakeRefused::Interrupted), "{depart:?}");
        assert!(harness.state(baker).is_err(), "{depart:?}: the baker has closed");
        assert!(harness.state(worked[0]).is_err(), "{depart:?}: its worker has closed");
    }
    Ok(())
}

#[test]
fn a_document_that_does_not_read_or_check_is_refused() -> Result<(), Unheard> {
    // Catches a baker brought down by what an editor sends, and bytes that ask for more room than they fill.
    let (mut harness, baker) = baking(Pace::Eager, 4096)?;
    let torn = harness.put(vec![0xff; 64])?;
    let torn = harness.ask(baker, &Bake { form: torn, sculpts: Vec::new(), detail: DETAIL })?;
    harness.settle_blocking();
    let unsound = ask(&mut harness, baker, &ball(f32::NAN))?;
    harness.settle_blocking();

    assert_eq!(refusal(&harness.answer(torn)?), Some(BakeRefused::Unreadable));
    assert!(matches!(refusal(&harness.answer(unsound)?), Some(BakeRefused::Form(_))));
    Ok(())
}

/// A sculpt of one triangle beside [`ball`], moved by `bone`.
fn worn(bone: Str) -> Result<Vec<u8>, SculptRefused> {
    let corner = |position| SculptVertex {
        position,
        normal: pack_direction(Vec3::Z),
        mass_normal: pack_direction(Vec3::Z),
        flow: NO_FLOW,
        bones: [0; 4],
        weights: [u16::MAX, 0, 0, 0],
        paint: [255, 128, 128, 255],
        line: [0, 0, 128, 128],
        wash: [128, 0, 0, 0],
    };
    let vertices = [Vec3::X, Vec3::new(1.5, 0.0, 0.0), Vec3::new(1.0, 0.5, 0.0)].map(corner).to_vec();
    let level = Level { error_meters: 0.0, vertices: 3, indices: vec![0, 1, 2] };
    let piece = Piece {
        name: text!("pin"),
        layer: Layer::Sheet,
        material: MaterialId(0),
        fineness: 12,
        vertices,
        levels: vec![level],
        runs: Vec::new(),
        moves: Vec::new(),
    };
    Sculpt { bones: vec![bone], expressions: Vec::new(), pieces: vec![piece] }.to_file()
}

/// Asks for [`ball`] with each of `worn` on it.
fn ask_worn(harness: &mut Harness<Bench>, baker: ActorRef<Baker>, worn: &[&[u8]]) -> Result<Asked<Baked>, Unheard> {
    let form = harness.put(to_bytes(&ball(0.1))?)?;
    let sculpts = worn.iter().map(|file| harness.put(file.to_vec())).collect::<Result<_, _>>()?;
    harness.ask(baker, &Bake { form, sculpts, detail: DETAIL })
}

#[test]
fn what_a_form_wears_comes_after_it_and_changes_its_key() -> Result<(), Unheard> {
    // Catches a second sculpt that is never read, a box that holds the form alone, and two dresses that share a key and
    // so a mesh. A baker that paces itself reads the files in slabs of their own.
    let Ok(file) = worn(text!("root")) else {
        panic!("a triangle is a sculpt");
    };
    for pace in [Pace::Eager, Pace::EachTick] {
        let (mut harness, baker) = baking(pace, 512)?;
        let mut keys = Vec::new();
        for worn in [&[][..], &[&file[..]], &[&file, &file]] {
            let asked = ask_worn(&mut harness, baker, worn)?;
            harness.settle();
            while !harness.state(baker)?.baking.is_empty() {
                harness.advance(Duration::from_millis(8));
                harness.settle_blocking();
            }
            let Answered::Yes(Baked::Made(form)) = harness.answer(asked)? else {
                panic!("{pace:?}: a dressed ball bakes");
            };

            let layers: Vec<Layer> = form.parts.iter().map(|part| part.layer).collect();
            let expected = iter::once(Layer::Solid).chain(worn.iter().map(|_| Layer::Sheet)).collect::<Vec<_>>();
            assert_eq!(layers, expected, "{pace:?}");
            assert_eq!(form.bounds.contains_point(Vec3::new(1.5, 0.0, 0.0)), !worn.is_empty(), "{pace:?}");
            keys.push(form.key);
        }
        assert!(keys[0] != keys[1] && keys[1] != keys[2], "{pace:?}: {keys:?}");
    }
    Ok(())
}

#[test]
fn a_sculpt_that_does_not_fit_says_which_and_why() -> Result<(), Unheard> {
    // Catches a refusal that comes only after the whole form is baked, or that names no file of the several worn.
    let (Ok(fits), Ok(stranger)) = (worn(text!("root")), worn(text!("tail"))) else {
        panic!("a triangle is a sculpt");
    };
    let mut torn = fits.clone();
    torn.pop();
    let refused = [(stranger, SculptRefused::Bone { bone: 0 }), (torn, SculptRefused::Unreadable)];
    for (file, why) in refused {
        let (mut harness, baker) = baking(Pace::Eager, 1)?;
        let asked = ask_worn(&mut harness, baker, &[&fits, &file])?;
        harness.settle();
        assert!(harness.pump_one_blocking());
        harness.settle();

        assert_eq!(refusal(&harness.answer(asked)?), Some(BakeRefused::Sculpt { sculpt: 1, why }));
    }
    Ok(())
}

#[test]
fn a_mesh_with_no_room_among_the_blobs_is_refused() -> Result<(), Unheard> {
    // Catches a turn that fails for want of room, which would end the worker and say nothing of why.
    let mut harness = cycling(1 << 14)?;
    harness.add_root::<Baker>(&(), BakerConfig::default())?;
    harness.settle();
    let baker = harness.root::<Baker>();
    let asked = ask(&mut harness, baker, &ball(0.1))?;
    harness.settle_blocking();

    assert!(matches!(refusal(&harness.answer(asked)?), Some(BakeRefused::TooLarge { bytes }) if bytes > 1 << 14));
    Ok(())
}

#[test]
fn a_baker_of_empty_slabs_does_not_begin() -> Result<(), Unheard> {
    // Catches a bake that never ends, as each of its slabs does nothing.
    let mut harness = cycling(1 << 20)?;
    let begun = harness
        .add_root::<Baker>(&(), BakerConfig { pace: Pace::Eager, slab_cells: 0, cache_bytes: DEFAULT_CACHE_BYTES });

    assert!(matches!(begun, Err(Unheard::Refused(Refused::Began(_)))), "{begun:?}");
    Ok(())
}

/// A keyed test caller that forwards `Bake` requests to any baker speaking `Baking` and records each answer.
#[derive(Bound)]
#[kind(name = "aether.test.ichor.caller")]
struct Caller {
    answers: Vec<Baked>,
}

#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.test.ichor.caller_ask")]
struct CallerAsk {
    baker: aethereal_actor::ProtocolRef<super::Baking>,
    bake: Bake,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ichor.caller_ctx")]
struct CallerCtx;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ichor.caller_config")]
struct CallerConfig;

#[actor(key = u64)]
impl Caller {
    fn begin(_: CallerConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { answers: Vec::new() })
    }

    #[tell]
    fn ask(&mut self, asked: CallerAsk, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(asked.baker).ask(&asked.bake, &CallerCtx)?;
        Ok(())
    }

    #[tell]
    fn leave(&mut self, _: Leave, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        Ok(())
    }

    #[answer]
    fn baked(&mut self, (answered, _): (Answered<Baked>, CallerCtx)) -> Result<(), Fault> {
        if let Answered::Yes(baked) = answered {
            self.answers.push(baked);
        }
        Ok(())
    }
}

#[test]
fn cache_hit_skips_worker_and_edit_or_disabled_cache_rebakes() -> Result<(), Unheard> {
    // Catches a cache that re-spawns a worker on hit, misses byte-budget accounting, caches refusals, or fails to
    // re-bake when the form blob changes or `cache_bytes` is 0.
    let (mut harness, baker) = baking(Pace::Eager, 4096)?;

    // First bake populates the cache with exact blob byte accounting.
    let first = ask(&mut harness, baker, &ball(0.1))?;
    harness.settle_blocking();
    let Answered::Yes(Baked::Made(first_form)) = harness.answer(first)? else {
        panic!("first bake succeeds");
    };
    let expected_bytes = first_form.byte_len(|blob| harness.read(blob).map_or(0, <[u8]>::len));
    assert!(expected_bytes > 0);
    assert_eq!(harness.state(baker)?.next, 1);
    assert_eq!(harness.state(baker)?.cache.len(), 1);
    assert_eq!(harness.state(baker)?.cache.used_bytes(), expected_bytes);

    // Second identical bake hits cache immediately with 0 slabs and 0 new workers.
    let second = ask(&mut harness, baker, &ball(0.1))?;
    harness.settle();
    assert!(!harness.pump_one_blocking(), "cache hit spawns no blocking work");
    let Answered::Yes(Baked::Made(second_form)) = harness.answer(second)? else {
        panic!("cached bake succeeds");
    };
    assert_eq!(harness.state(baker)?.next, 1, "no second BakeWorker was spawned");
    assert_eq!(second_form.key, first_form.key);

    // Editing the form produces a different digest and triggers a fresh bake.
    let edited = ask(&mut harness, baker, &ball(0.12))?;
    harness.settle_blocking();
    let Answered::Yes(Baked::Made(edited_form)) = harness.answer(edited)? else {
        panic!("edited bake succeeds");
    };
    assert_eq!(harness.state(baker)?.next, 2);
    assert_eq!(harness.state(baker)?.cache.len(), 2);
    assert_ne!(edited_form.key, first_form.key);

    // Refused bakes are never cached.
    let refused_first = ask(&mut harness, baker, &ball(f32::NAN))?;
    harness.settle_blocking();
    assert!(refusal(&harness.answer(refused_first)?).is_some());
    assert_eq!(harness.state(baker)?.cache.len(), 2);
    let refused_second = ask(&mut harness, baker, &ball(f32::NAN))?;
    harness.settle_blocking();
    assert!(refusal(&harness.answer(refused_second)?).is_some());
    assert_eq!(harness.state(baker)?.next, 4, "refusal is not cached and re-runs a worker");

    // `cache_bytes = 0` disables caching completely.
    let mut uncached = cycling(1 << 24)?;
    uncached.add_root::<Baker>(&(), BakerConfig { pace: Pace::Eager, slab_cells: 4096, cache_bytes: 0 })?;
    uncached.settle();
    let uncached_baker = uncached.root::<Baker>();
    let a = ask(&mut uncached, uncached_baker, &ball(0.1))?;
    uncached.settle_blocking();
    assert_eq!(refusal(&uncached.answer(a)?), None);
    let b = ask(&mut uncached, uncached_baker, &ball(0.1))?;
    uncached.settle_blocking();
    assert_eq!(refusal(&uncached.answer(b)?), None);
    assert_eq!(uncached.state(uncached_baker)?.next, 2, "disabled cache re-bakes every request");
    assert!(uncached.state(uncached_baker)?.cache.is_empty());

    Ok(())
}

#[test]
fn concurrent_askers_coalesce_onto_one_worker_and_both_receive_made() -> Result<(), Unheard> {
    // Catches duplicate BakeWorkers spawned when multiple askers request the same uncached form concurrently.
    let (mut harness, baker) = baking(Pace::EachTick, 512)?;
    harness.add_root::<Caller>(&1, CallerConfig)?;
    harness.add_root::<Caller>(&2, CallerConfig)?;
    harness.settle();
    let table = Steps::engine(harness.host()).table();
    let first_caller = ActorRef::<Caller>::found(
        aethereal_actor::Table::resolve(table, &aethereal_data::ActorPath::new("aether.test.ichor.caller:1"))
            .expect("caller 1 live"),
    );
    let second_caller = ActorRef::<Caller>::found(
        aethereal_actor::Table::resolve(table, &aethereal_data::ActorPath::new("aether.test.ichor.caller:2"))
            .expect("caller 2 live"),
    );

    let form_a = harness.put(to_bytes(&ball(0.1))?)?;
    let form_b = harness.put(to_bytes(&ball(0.1))?)?;
    let proto = baker.protocol::<super::Baking>();
    harness.tell(
        first_caller,
        &CallerAsk { baker: proto, bake: Bake { form: form_a, sculpts: Vec::new(), detail: DETAIL } },
    )?;
    harness.tell(
        second_caller,
        &CallerAsk { baker: proto, bake: Bake { form: form_b, sculpts: Vec::new(), detail: DETAIL } },
    )?;
    harness.settle();

    assert_eq!(harness.state(baker)?.baking.len(), 1, "coalesced into one in-flight entry");
    assert_eq!(harness.state(baker)?.baking[0].waiters.len(), 2, "both callers wait on the same worker");
    assert_eq!(harness.state(baker)?.next, 1, "only one BakeWorker spawned");

    while !harness.state(baker)?.baking.is_empty() {
        harness.advance(Duration::from_millis(8));
        harness.settle_blocking();
    }

    let first_answers = harness.state(first_caller)?.answers.clone();
    let second_answers = harness.state(second_caller)?.answers.clone();
    assert_eq!(first_answers.len(), 1);
    assert_eq!(second_answers.len(), 1);
    let (Baked::Made(first_made), Baked::Made(second_made)) = (&first_answers[0], &second_answers[0]) else {
        panic!("both coalesced callers must receive Baked::Made");
    };
    assert_eq!(first_made.key, second_made.key);
    assert_eq!(harness.state(baker)?.next, 1, "still only one BakeWorker ever spawned");

    Ok(())
}

#[test]
fn coalesced_waiter_superseding_or_ending_preserves_other_waiter_and_last_ending_stops_worker() -> Result<(), Unheard> {
    // Catches one coalesced caller superseding or closing prematurely killing the shared worker for remaining waiters,
    // or failing to interrupt the worker once the final waiter leaves.
    // Case 1: Caller 1 supersedes its request while Caller 2 stays on the original worker.
    {
        let (mut harness, baker) = baking(Pace::EachTick, 512)?;
        harness.add_root::<Caller>(&1, CallerConfig)?;
        harness.add_root::<Caller>(&2, CallerConfig)?;
        harness.settle();
        let table = Steps::engine(harness.host()).table();
        let caller_1 = ActorRef::<Caller>::found(
            aethereal_actor::Table::resolve(table, &aethereal_data::ActorPath::new("aether.test.ichor.caller:1"))
                .expect("caller 1"),
        );
        let caller_2 = ActorRef::<Caller>::found(
            aethereal_actor::Table::resolve(table, &aethereal_data::ActorPath::new("aether.test.ichor.caller:2"))
                .expect("caller 2"),
        );
        let proto = baker.protocol::<super::Baking>();

        let shared_a = harness.put(to_bytes(&ball(0.1))?)?;
        let shared_b = harness.put(to_bytes(&ball(0.1))?)?;
        harness.tell(
            caller_1,
            &CallerAsk { baker: proto, bake: Bake { form: shared_a, sculpts: Vec::new(), detail: DETAIL } },
        )?;
        harness.tell(
            caller_2,
            &CallerAsk { baker: proto, bake: Bake { form: shared_b, sculpts: Vec::new(), detail: DETAIL } },
        )?;
        harness.settle();
        let shared_worker = harness.state(baker)?.baking[0].worker;

        let newer = harness.put(to_bytes(&ball(0.05))?)?;
        harness.tell(
            caller_1,
            &CallerAsk { baker: proto, bake: Bake { form: newer, sculpts: Vec::new(), detail: DETAIL } },
        )?;
        harness.settle();

        assert!(harness.state(shared_worker).is_ok(), "shared worker stays live for caller 2");
        assert_eq!(harness.state(baker)?.baking.len(), 2, "original bake continues alongside caller 1's new bake");
        assert_eq!(harness.state(baker)?.baking[0].waiters.len(), 1);
        assert_eq!(harness.state(caller_1)?.answers, vec![Baked::Refused(BakeRefused::Interrupted)]);

        while !harness.state(baker)?.baking.is_empty() {
            harness.advance(Duration::from_millis(8));
            harness.settle_blocking();
        }
        assert!(matches!(harness.state(caller_2)?.answers.as_slice(), [Baked::Made(_)]));
        assert!(matches!(
            harness.state(caller_1)?.answers.as_slice(),
            [Baked::Refused(BakeRefused::Interrupted), Baked::Made(_)]
        ));
    }

    // Case 2: Caller 1 ends while Caller 2 stays -> worker stays live; then Caller 2 ends -> worker stops.
    {
        let (mut harness, baker) = baking(Pace::EachTick, 512)?;
        harness.add_root::<Caller>(&1, CallerConfig)?;
        harness.add_root::<Caller>(&2, CallerConfig)?;
        harness.settle();
        let table = Steps::engine(harness.host()).table();
        let caller_1 = ActorRef::<Caller>::found(
            aethereal_actor::Table::resolve(table, &aethereal_data::ActorPath::new("aether.test.ichor.caller:1"))
                .expect("caller 1"),
        );
        let caller_2 = ActorRef::<Caller>::found(
            aethereal_actor::Table::resolve(table, &aethereal_data::ActorPath::new("aether.test.ichor.caller:2"))
                .expect("caller 2"),
        );
        let proto = baker.protocol::<super::Baking>();

        let shared_a = harness.put(to_bytes(&ball(0.1))?)?;
        let shared_b = harness.put(to_bytes(&ball(0.1))?)?;
        harness.tell(
            caller_1,
            &CallerAsk { baker: proto, bake: Bake { form: shared_a, sculpts: Vec::new(), detail: DETAIL } },
        )?;
        harness.tell(
            caller_2,
            &CallerAsk { baker: proto, bake: Bake { form: shared_b, sculpts: Vec::new(), detail: DETAIL } },
        )?;
        harness.settle();
        let shared_worker = harness.state(baker)?.baking[0].worker;

        harness.tell(caller_1, &Leave)?;
        harness.settle();
        assert_eq!(harness.state(baker)?.baking.len(), 1);
        assert_eq!(harness.state(baker)?.baking[0].waiters.len(), 1);
        assert!(harness.state(shared_worker).is_ok(), "worker stays live while caller 2 waits");

        harness.tell(caller_2, &Leave)?;
        harness.settle_blocking();
        assert!(harness.state(baker)?.baking.is_empty(), "in-flight entry removed after last waiter ends");
        assert!(harness.state(shared_worker).is_err(), "worker stopped once last waiter ended");
    }

    Ok(())
}

#[test]
fn baked_parts_preserve_form_layer_and_sculpt_piece_labels() -> Result<(), Unheard> {
    // Catches bake output dropping piece names or conflating form layers with worn sculpt pieces.
    let (mut harness, baker) = baking(Pace::EachTick, 512)?;
    let form_bytes = harness.put(to_bytes(&ball(0.1))?)?;
    let sculpt = crate::Sculpt {
        bones: vec![text!("root")],
        expressions: Vec::new(),
        pieces: vec![crate::Piece {
            name: text!("crown_piece"),
            layer: crate::Layer::Solid,
            material: aethereal_ichor_sdf::MaterialId(0),
            fineness: 12,
            vertices: [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.1, 0.0, 0.0), Vec3::new(0.0, 0.1, 0.0)]
                .map(|position| crate::SculptVertex {
                    position,
                    normal: crate::pack_direction(Vec3::Z),
                    mass_normal: crate::pack_direction(Vec3::Z),
                    flow: crate::NO_FLOW,
                    bones: [0; 4],
                    weights: [u16::MAX, 0, 0, 0],
                    paint: [128, 128, 128, 255],
                    line: [0; 4],
                    wash: [128, 0, 0, 0],
                })
                .to_vec(),
            levels: vec![crate::Level { error_meters: 0.0, vertices: 3, indices: vec![0, 1, 2] }],
            runs: Vec::new(),
            moves: Vec::new(),
        }],
    };
    let sculpt_file = sculpt.to_file().expect("valid sculpt file");
    let sculpt_bytes = harness.put(sculpt_file)?;

    let asked = harness.ask(baker, &Bake { form: form_bytes, sculpts: vec![sculpt_bytes], detail: DETAIL })?;
    harness.settle();
    while !harness.state(baker)?.baking.is_empty() {
        harness.advance(Duration::from_millis(8));
        harness.settle_blocking();
    }
    let baked = match harness.answer(asked)? {
        Answered::Yes(Baked::Made(form)) => form,
        other => panic!("expected baked form, got {other:?}"),
    };
    assert_eq!(baked.parts.len(), 2);
    assert_eq!(baked.parts[0].label, crate::PartLabel::FormLayer(crate::Layer::Solid));
    assert_eq!(baked.parts[1].label, crate::PartLabel::SculptPiece(text!("crown_piece")));

    Ok(())
}
