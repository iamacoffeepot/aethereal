//! A stage, its performer, and its baker that all run in a guest on wasm32 draw what the native ones do (ICDR-0001).
#![cfg(all(feature = "bundled", not(target_arch = "wasm32")))]

use aethereal_actor::{ActorRef, Answered, Prepare, Render, Tick};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{text, to_bytes};
use aethereal_guest_ichor_stage::{Depart, FindStage, Showman, StageFound};
use aethereal_ichor_mesh::{Bake, BakeRefused, Baked, Baker, BakerConfig, DEFAULT_CACHE_BYTES, Detail, Pace};
use aethereal_ichor_render::desk::{Easel, HEIGHT, Picture, Studio, WIDTH, draws};
use aethereal_ichor_render::{
    BakerSource, Close, Enter, Entered, EntityId, Look, Material, Medium, OutputTexture, Replace, Replaced, Stage,
    StageConfig, StageTarget, StorybookMood,
};
use aethereal_ichor_rig::RigSpec;
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_math::Vec3;
use aethereal_render::Renderer;
use aethereal_render::frame::Size;
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_substrate::harness::{Asked, Bench, Harness, Steps, Turned, Unheard};
use aethereal_substrate::{Engine, Host};
use aethereal_window::Windows;
use core::time::Duration;
use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::sync::Arc;

/// The guest the build script built.
const GUEST: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ICHOR_STAGE"));

/// A sixtieth of a second, and more of them than the egg has slabs, one of which is baked at each.
const FRAME: Duration = Duration::from_micros(16_667);
const BAKING_FRAMES: u32 = 40;

const SIZE: Size = Size { width: WIDTH, height: HEIGHT };

/// An easel of a window and a renderer, with the guest's showman on it, and the stage the showman stood up.
fn shown() -> Result<(Studio, ActorRef<Stage>), Unheard> {
    let program = Easel::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(Studio::engine())
        .with_guests(Arc::new(Runtime::default()))
        .root::<Windows>()
        .root::<Renderer>();
    let mut studio = Studio::over(program.build().map_err(|error| Unheard::Program(error.to_string()))?)?;

    // The bake is of many slabs, so that a worker in the guest goes on with what its last turn left.
    let config = StageConfig {
        target: StageTarget::Texture { size: SIZE, format: TextureFormat::Rgba8Srgb },
        mood: StorybookMood::default(),
        look: Look::default(),
        baker: BakerSource::Owned(BakerConfig {
            pace: Pace::EachTick,
            slab_cells: 1 << 16,
            cache_bytes: DEFAULT_CACHE_BYTES,
        }),
    };
    let engine = Steps::engine(studio.harness.host());
    let Ok(code) = engine.put_code(GUEST.to_vec()) else {
        panic!("the guest is fit to run");
    };
    engine.add_root_from::<Showman>(&code, &(), &config)?;
    studio.harness.settle_blocking();

    let showman = studio.harness.root::<Showman>();
    let asked = studio.harness.ask(showman, &FindStage)?;
    match studio.harness.answer(asked)? {
        Answered::Yes(StageFound { stage }) => Ok((studio, stage)),
        Answered::No(why) => panic!("the showman answers: {why:?}"),
    }
}

/// An egg of one material and half a metre, that stands where a figure's chest would.
fn egg() -> Form {
    egg_wide(0.3)
}

fn egg_wide(width_meters: f32) -> Form {
    let at = RigidPose { translation: Vec3::Y, ..RigidPose::IDENTITY };
    let shape = Shape::Ellipsoid { at, radii_meters: Vec3::new(width_meters, 0.5, width_meters) };
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.8 };
    Form {
        skeleton: Skeleton {
            bones: vec![Bone { name: text!("root"), parent: Parent::Root, rest: RigidPose::IDENTITY }],
        },
        materials: 1,
        nodes: vec![SdfNode::Shape { shape, paint, bone: BoneId(0) }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    }
}

fn still() -> RigSpec {
    RigSpec {
        center: BoneId(0),
        mass_kilograms: 500.0,
        legs: Vec::new(),
        gaze: Vec::new(),
        chains: Vec::new(),
        hinges: Vec::new(),
        sways: Vec::new(),
        habits: Vec::new(),
    }
}

const STONE: Material = Material {
    medium: Medium::Stone,
    roughness: 0.6,
    cover: 0.0,
    base: Vec3::new(0.42, 0.38, 0.33),
    granulation: 0.5,
    emission: Vec3::ZERO,
    rim: 0.5,
    sway_meters: 0.0,
};

fn texture(studio: &mut Studio, stage: ActorRef<Stage>) -> Result<TextureId, Unheard> {
    let asked = studio.harness.ask(stage, &OutputTexture)?;
    match studio.hear(asked)? {
        Answered::Yes(output) => Ok(output.texture().unwrap_or_else(|| panic!("a texture is handed out: {output:?}"))),
        Answered::No(why) => panic!("the stage answers: {why:?}"),
    }
}

/// The picture of `stage` before the egg is entered, and after.
fn pictures(studio: &mut Studio, stage: ActorRef<Stage>) -> Result<(Picture, Picture), Unheard> {
    let shown = texture(studio, stage)?;
    let bare = studio.picture_in(shown)?;
    let character = studio.character(&egg(), &still(), &[STONE])?;
    let asked = studio.harness.ask(stage, &Enter { entity: EntityId(1), at: RigidPose::IDENTITY, character })?;
    for _ in 0..BAKING_FRAMES {
        if studio.harness.is_answered(&asked) {
            break;
        }
        studio.pass(FRAME);
    }
    assert_eq!(studio.hear(asked)?, Answered::Yes(Entered::Entered(EntityId(1))));

    Ok((bare, studio.picture_in(shown)?))
}

fn changed(one: &Picture, other: &Picture) -> usize {
    let is_apart = |(one, other): &(&[u8; 4], &[u8; 4])| one.iter().zip(*other).any(|(a, b)| a.abs_diff(*b) > 24);
    one.0.iter().zip(&other.0).filter(is_apart).count()
}

#[test]
fn a_guests_own_stage_and_baker_draw_what_native_ones_do() -> Result<(), Unheard> {
    // Catches what builds for wasm32 and does not run there: a worker that keeps a resource no guest can, an actor the
    // guest does not list, a shader missing from its build, and a turn that needs more than a guest is lent.
    if !draws() {
        return Ok(());
    }
    let (mut studio, stage) = shown()?;
    let (bare, guest) = pictures(&mut studio, stage)?;
    assert!(changed(&guest, &bare) > 5_000, "the egg shows: {}", changed(&guest, &bare));

    let mut rooted = Studio::offscreen(SIZE, TextureFormat::Rgba8Srgb)?;
    let stage = rooted.harness.root::<Stage>();
    let (_, native) = pictures(&mut rooted, stage)?;
    let apart = changed(&native, &guest);
    assert!(apart < 50, "{apart} pixels differ from a native stage's");

    Ok(())
}

/// The paths of the actors at the stage or beneath it that took a turn of `turns` and are live yet.
fn living(studio: &mut Studio, turns: &[Turned]) -> BTreeSet<String> {
    let table = Steps::engine(studio.harness.host()).table();
    let live = turns.iter().filter(|turned| table.is_live(turned.actor.id));

    live.map(|turned| turned.path.to_string()).filter(|path| path.contains("ichor.render.stage")).collect()
}

/// A guest's stage on which an egg stands and was replaced once, with every turn that was taken. Each bake was made by a
/// worker of its own, and none of them is left.
fn baked_twice() -> Result<(Studio, ActorRef<Stage>, Vec<Turned>), Unheard> {
    let (mut studio, stage) = shown()?;
    let first = studio.character(&egg(), &still(), &[STONE])?;
    let entered = Enter { entity: EntityId(1), at: RigidPose::IDENTITY, character: first };
    let asked = studio.harness.ask(stage, &entered)?;
    (0..BAKING_FRAMES).for_each(|_| studio.pass(FRAME));
    assert_eq!(studio.harness.answer(asked)?, Answered::Yes(Entered::Entered(EntityId(1))));
    let second = studio.character(&egg_wide(0.35), &still(), &[STONE])?;
    let asked = studio.harness.ask(stage, &Replace { entity: EntityId(1), character: second })?;
    (0..BAKING_FRAMES).for_each(|_| studio.pass(FRAME));
    assert_eq!(studio.harness.answer(asked)?, Answered::Yes(Replaced::Replaced(EntityId(1))));

    let turns = studio.turned();
    let paths = turns.iter().map(|turned| turned.path.to_string());
    let workers: BTreeSet<_> = paths.filter(|path| path.contains("bake_worker")).collect();
    assert_eq!(workers.len(), 2, "a worker for each bake: {workers:?}");
    let stood = living(&mut studio, &turns);
    assert_eq!(stood.len(), 3, "a stage, its baker, and the egg: {stood:?}");

    Ok((studio, stage, turns))
}

#[test]
fn a_guests_stage_told_to_close_leaves_nothing() -> Result<(), Unheard> {
    // Catches a worker that does not close on wasm32, one more for each bake, and a close that a guest's turn does not
    // hand on to the performers and the baker.
    let (mut studio, stage, mut turns) = baked_twice()?;

    studio.harness.tell(stage, &Close)?;
    studio.harness.settle_blocking();
    turns.extend(studio.turned());

    assert_eq!(living(&mut studio, &turns), BTreeSet::new());

    Ok(())
}

#[test]
fn a_guests_stage_ends_with_the_actor_that_showed_it() -> Result<(), Unheard> {
    // Catches a watch that a guest's turn does not hand to its host, whose stage, performers, and baker stand for ever
    // once a screen is gone.
    let (mut studio, _, mut turns) = baked_twice()?;

    let showman = studio.harness.root::<Showman>();
    studio.harness.tell(showman, &Depart)?;
    studio.harness.settle_blocking();
    turns.extend(studio.turned());

    assert_eq!(living(&mut studio, &turns), BTreeSet::new());

    Ok(())
}

/// Asks `baker` for the egg's meshes, each for the same asker, so that a newer one takes the place of the last.
fn bake(harness: &mut Harness<Bench>, baker: ActorRef<Baker>) -> Result<Asked<Baked>, Unheard> {
    let form = harness.put(to_bytes(&egg())?)?;
    harness.ask(baker, &Bake { form, sculpts: Vec::new(), detail: Detail { cell_meters: 0.05, halvings: 1 } })
}

#[test]
fn a_guests_baker_told_to_bake_anew_interrupts_its_worker_and_bakes_on() -> Result<(), Unheard> {
    // Catches a guest's baker brought down as it interrupts the worker of a bake that a newer one takes the place of,
    // as one is by a viewer that picks another character while the last still bakes: every bake after it is unanswered.
    let engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 24, 0);
    let mut engine = engine.with_cycle::<(Tick, Render)>().with_guests(Arc::new(Runtime::default())).ready();
    let Ok(code) = engine.put_code(GUEST.to_vec()) else {
        panic!("the guest is fit to run");
    };
    engine.add_root_from::<Baker>(
        &code,
        &(),
        &BakerConfig { pace: Pace::Eager, slab_cells: 512, cache_bytes: DEFAULT_CACHE_BYTES },
    )?;
    let mut harness = Harness::bare(engine)?;
    let baker = harness.root::<Baker>();

    let first = bake(&mut harness, baker)?;
    harness.settle();
    let away = harness.host().engine().blocking_in_flight().len();
    let second = bake(&mut harness, baker)?;
    harness.settle();
    let third = bake(&mut harness, baker)?;
    harness.settle_blocking();

    assert_eq!(away, 1, "the first bake's slab is in flight as the second is asked for");
    for replaced in [first, second] {
        assert_eq!(harness.answer(replaced)?, Answered::Yes(Baked::Refused(BakeRefused::Interrupted)));
    }
    let made = harness.answer(third)?;
    assert!(matches!(made, Answered::Yes(Baked::Made(_))), "the last bake is made: {made:?}");

    Ok(())
}
