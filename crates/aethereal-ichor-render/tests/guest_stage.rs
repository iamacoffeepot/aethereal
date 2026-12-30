//! A stage, its performer, and its baker that all run in a guest on wasm32 draw what the native ones do (ICDR-0001).
#![cfg(all(feature = "bundled", not(target_arch = "wasm32")))]

use aethereal_actor::{ActorRef, Answered, Prepare, Render, Tick};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::text;
use aethereal_guest_ichor_stage::{FindStage, Showman, StageFound};
use aethereal_ichor_mesh::{BakerConfig, Pace};
use aethereal_ichor_render::desk::{Easel, HEIGHT, Picture, Studio, WIDTH, draws};
use aethereal_ichor_render::{
    BakerSource, Enter, Entered, EntityId, Look, Material, Medium, OutputTexture, Stage, StageConfig, StageTarget,
    StorybookMood,
};
use aethereal_ichor_rig::RigSpec;
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_math::Vec3;
use aethereal_render::Renderer;
use aethereal_render::frame::Size;
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Steps, Unheard};
use aethereal_window::Windows;
use core::time::Duration;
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
        baker: BakerSource::Owned(BakerConfig { pace: Pace::EachTick, slab_cells: 1 << 16 }),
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
    let at = RigidPose { translation: Vec3::Y, ..RigidPose::IDENTITY };
    let shape = Shape::Ellipsoid { at, radii_meters: Vec3::new(0.3, 0.5, 0.3) };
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
