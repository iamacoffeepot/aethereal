//! End-to-end GPU tests for texture-first `Stage::Pick` and `Performer`'s ADR-0055 `EntryDescriber`.

use super::figure;
use crate::desk::{Studio, draws};
use crate::performer::{Part, StaticProp};
use crate::{
    Character, Entered, EntityHit, EntityId, GroundHit, GroundSurface, Look, Medium, Pick, Picked, PickedBone, Prop,
    Stage,
};
use aethereal_actor::{Answered, ProtocolRef};
use aethereal_data::text;
use aethereal_ichor_mesh::{Layer, Level, NO_FLOW, PartLabel, Piece, Sculpt, SculptVertex, pack_direction};
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid, Terrain,
};
use aethereal_math::{Aabb, Quat, Vec2, Vec3};
use aethereal_render::frame::Size;
use aethereal_render::inspect::{DescribeEntry, ElementKind, EntryDescribed, EntryDescriber};
use aethereal_render::texture::TextureFormat;
use aethereal_substrate::harness::Unheard;
use core::time::Duration;

const PICK_SIZE: Size = Size { width: 160, height: 120 };
const FRAME: Duration = Duration::from_millis(16);

/// A solid 1m x 1m panel facing `+Z`, worn as a named sculpt piece on material slot `1`.
fn panel_sculpt() -> Sculpt {
    let corner = |x: f32, y: f32| SculptVertex {
        position: Vec3::new(x, y, 0.35),
        normal: pack_direction(Vec3::Z),
        mass_normal: pack_direction(Vec3::Z),
        flow: NO_FLOW,
        bones: [0; 4],
        weights: [u16::MAX, 0, 0, 0],
        paint: [180, 128, 128, 255],
        line: [0, 0, 128, 128],
        wash: [128, 0, 0, 0],
    };
    let vertices = vec![corner(-0.4, 0.5), corner(0.4, 0.5), corner(0.4, 1.3), corner(-0.4, 1.3)];
    let piece = Piece {
        name: text!("chest_plate"),
        layer: Layer::Sheet,
        material: MaterialId(1),
        fineness: 12,
        levels: vec![Level { error_meters: 0.0, vertices: 4, indices: vec![0, 1, 2, 0, 2, 3] }],
        runs: Vec::new(),
        moves: Vec::new(),
        vertices,
    };

    Sculpt { bones: vec![text!("root")], expressions: Vec::new(), pieces: vec![piece] }
}

fn flat_terrain() -> Terrain {
    Terrain {
        corner: Vec3::new(-4.0, 0.0, -4.0),
        cell_meters: 2.0,
        columns: 5,
        heights_meters: vec![0.0; 25],
        materials: 1,
        paints: vec![Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 }; 16],
    }
}

fn panel_character(studio: &mut Studio) -> Result<Character, Unheard> {
    let mut materials = figure::plain(Medium::Stone);
    materials.extend(figure::plain(Medium::Cloth));
    let form = Form { materials: 2, ..figure::ball(0.15) };
    let character = studio.character(&form, &figure::still(), &materials)?;
    let file = panel_sculpt().to_file().expect("valid sculpt");
    Ok(Character { sculpts: vec![studio.harness.put(file)?], ..character })
}

#[test]
fn performer_implements_entry_describer_for_entity_and_ground() -> Result<(), Unheard> {
    // Catches Performer failing ADR-0055 EntryDescriber protocol cast or returning Unknown for live draw-list entries.
    let mut studio = Studio::offscreen(PICK_SIZE, TextureFormat::Rgba8Srgb)?;
    studio.lay(&flat_terrain(), &figure::plain(Medium::Stone))?;
    let character = panel_character(&mut studio)?;
    assert_eq!(studio.enter(7, Vec3::ZERO, character)?, Answered::Yes(Entered::Entered(EntityId(7))));
    studio.pass(FRAME);

    let ground_ref = studio.stage()?.ground_performer().expect("ground performer exists");
    let entity_ref = studio.stage()?.entity_performer(EntityId(7)).expect("entity 7 exists");

    let ground_describer: ProtocolRef<EntryDescriber> = ground_ref.protocol();
    let entity_describer: ProtocolRef<EntryDescriber> = entity_ref.protocol();

    let ground_ask = studio.harness.ask(ground_describer, &DescribeEntry { entry: 0 })?;
    let ground_ans = studio.hear(ground_ask)?;
    match ground_ans {
        Answered::Yes(EntryDescribed::Scene(scene)) => {
            assert_eq!(scene.kind, ElementKind::Scene3d);
            assert_eq!(scene.name, text!("ground"));
            assert!(scene.world_position.is_some());
        }
        other => panic!("expected DescribedScene for ground entry 0, got {other:?}"),
    }

    let entity_ask_0 = studio.harness.ask(entity_describer, &DescribeEntry { entry: 0 })?;
    let entity_ans_0 = studio.hear(entity_ask_0)?;
    match entity_ans_0 {
        Answered::Yes(EntryDescribed::Scene(scene)) => {
            assert_eq!(scene.kind, ElementKind::Mesh);
            assert!(scene.id.as_str().starts_with("entity:7/cut:"));
            assert!(scene.world_position.is_some());
        }
        other => panic!("expected DescribedScene for entity entry 0, got {other:?}"),
    }

    let entity_ask_1 = studio.harness.ask(entity_describer, &DescribeEntry { entry: 1 })?;
    let entity_ans_1 = studio.hear(entity_ask_1)?;
    match entity_ans_1 {
        Answered::Yes(EntryDescribed::Scene(scene)) => {
            assert_eq!(scene.kind, ElementKind::Mesh);
            assert_eq!(scene.name, text!("chest_plate"));
        }
        other => panic!("expected DescribedScene for sculpt piece entry 1, got {other:?}"),
    }

    let oob_ask = studio.harness.ask(entity_describer, &DescribeEntry { entry: 999 })?;
    assert_eq!(studio.hear(oob_ask)?, Answered::Yes(EntryDescribed::Unknown));

    Ok(())
}

#[test]
fn on_a_gpu_stage_pick_resolves_entity_ground_miss_and_paused_offscreen_frames() -> Result<(), Unheard> {
    // Catches broken Census/near target indices, wrong UV-to-pixel/depth unprojection, missing performer enrichment,
    // or hanging ReadFrameTarget when an offscreen stage is paused (Gating::Still).
    if !draws() {
        return Ok(());
    }

    let mut studio = Studio::offscreen(PICK_SIZE, TextureFormat::Rgba8Srgb)?;
    studio.lay(&flat_terrain(), &figure::plain(Medium::Stone))?;
    let character = panel_character(&mut studio)?;
    assert_eq!(studio.enter(3, Vec3::ZERO, character)?, Answered::Yes(Entered::Entered(EntityId(3))));

    let look = Look {
        eye: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(0.0, 0.9, 3.0) },
        vertical_radians: 0.8,
        near_meters: 0.1,
        far_meters: 50.0,
    };
    studio.see_from(look)?;
    for _ in 0..3 {
        studio.cycle(FRAME);
    }

    let stage = studio.harness.root::<Stage>();
    let pick_at = |studio: &mut Studio, uv: Vec2| -> Result<Picked, Unheard> {
        let asked = studio.harness.ask(stage, &Pick { uv })?;
        for _ in 0..4 {
            studio.cycle(Duration::ZERO);
            if studio.harness.is_answered(&asked) {
                break;
            }
        }
        match studio.harness.answer(asked)? {
            Answered::Yes(picked) => Ok(picked),
            Answered::No(why) => panic!("Pick request failed: {why:?}"),
        }
    };

    // 1. Center of viewport hits the worn `chest_plate` sculpt piece on entity 3 (material 1).
    let center = pick_at(&mut studio, Vec2::new(0.5, 0.5))?;
    match center {
        Picked::Entity(EntityHit { entity, part, material, bone, world_position_meters, distance_meters }) => {
            assert_eq!(entity, EntityId(3));
            assert_eq!(part, PartLabel::SculptPiece(text!("chest_plate")));
            assert_eq!(material, MaterialId(1));
            assert!(matches!(bone, PickedBone::Weighted { ref name, .. } if name.as_str() == "root"));
            assert!((world_position_meters.z - 0.35).abs() < 0.08, "z={}", world_position_meters.z);
            assert!(distance_meters > 2.0 && distance_meters < 3.2, "dist={distance_meters}");
        }
        other => panic!("expected Entity hit on chest_plate, got {other:?}"),
    }

    // 2. Lower-left viewport hits the flat ground plane at y ~= 0.
    let ground = pick_at(&mut studio, Vec2::new(0.15, 0.9))?;
    match ground {
        Picked::Ground(GroundHit { surface, world_position_meters, world_normal, distance_meters }) => {
            assert!(matches!(surface, GroundSurface::TerrainCell { material: MaterialId(0), .. }), "{surface:?}");
            assert!(world_position_meters.y.abs() < 0.1, "y={}", world_position_meters.y);
            assert!((world_normal - Vec3::Y).length() < 1e-3, "normal={world_normal:?}");
            assert!(distance_meters > 0.5);
        }
        other => panic!("expected Ground hit, got {other:?}"),
    }

    // 3. Top-left sky corner misses, and out-of-range UV misses immediately.
    assert_eq!(pick_at(&mut studio, Vec2::new(0.05, 0.05))?, Picked::Miss);
    assert_eq!(pick_at(&mut studio, Vec2::new(-0.1, 0.5))?, Picked::Miss);

    // 4. Pause the stage (time_scale = 0 -> Gating::Still) and advance past transient target idle TTL.
    // Picking must arm RunFrameOnce and still return the exact Entity hit without stalling!
    studio.pace(0.0)?;
    for _ in 0..65 {
        studio.cycle(FRAME);
    }
    let paused_hit = pick_at(&mut studio, Vec2::new(0.5, 0.5))?;
    match paused_hit {
        Picked::Entity(EntityHit { entity, part, material, .. }) => {
            assert_eq!(entity, EntityId(3));
            assert_eq!(part, PartLabel::SculptPiece(text!("chest_plate")));
            assert_eq!(material, MaterialId(1));
        }
        other => panic!("expected paused Entity hit on chest_plate, got {other:?}"),
    }

    Ok(())
}

fn panel_prop(studio: &mut Studio) -> Result<Prop, Unheard> {
    let mut materials = figure::plain(Medium::Stone);
    materials.extend(figure::plain(Medium::Cloth));
    let form = Form { materials: 2, ..figure::ball(0.15) };
    let prop = studio.prop(&form, &materials)?;
    let file = panel_sculpt().to_file().expect("valid sculpt");
    Ok(Prop { sculpts: vec![studio.harness.put(file)?], ..prop })
}

#[test]
fn static_prop_part_poses_without_rig_and_transforms_bounds() {
    // Catches `Part::Prop` needing a `RigSpec`, failing to populate one palette entry per bone, or dropping world
    // translation/rotation on rest bounds.
    let form = Form {
        skeleton: Skeleton {
            bones: vec![
                Bone { name: text!("base"), parent: Parent::Root, rest: RigidPose::IDENTITY },
                Bone {
                    name: text!("finial"),
                    parent: Parent::Bone(BoneId(0)),
                    rest: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(0.0, 1.2, 0.0) },
                },
            ],
        },
        materials: 1,
        nodes: vec![SdfNode::Shape {
            shape: Shape::RoundCone {
                from: Vec3::new(0.0, 0.2, 0.0),
                to: Vec3::new(0.0, 1.0, 0.0),
                from_radius_meters: 0.25,
                to_radius_meters: 0.25,
            },
            paint: Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 },
            bone: BoneId(0),
        }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    };
    let at = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(3.0, 0.5, -2.0) };
    let rest_bounds = Aabb { min: Vec3::new(-0.25, 0.0, -0.25), max: Vec3::new(0.25, 1.2, 0.25) };
    let part = Part::Prop(Box::new(StaticProp { form, at, bounds: rest_bounds }));

    assert!(!part.is_dynamic());
    assert_eq!(part.bones(), 2);
    let posed = part.pose(0);
    assert_eq!(posed.palette.len(), 2);
    assert!((posed.bounds.min - Vec3::new(2.75, 0.5, -2.25)).length() < 1e-4);
    assert!((posed.bounds.max - Vec3::new(3.25, 1.7, -1.75)).length() < 1e-4);
}

#[test]
fn on_a_gpu_stage_costume_prop_renders_describes_and_picks_without_a_rig() -> Result<(), Unheard> {
    // Catches `Costume::Prop` failing to enter without a `RigSpec`, failing `EntryDescriber`, or failing texture-first
    // `Stage::Pick` resolution for static props with worn sculpt pieces.
    if !draws() {
        return Ok(());
    }

    let mut studio = Studio::offscreen(PICK_SIZE, TextureFormat::Rgba8Srgb)?;
    let prop = panel_prop(&mut studio)?;
    assert_eq!(studio.enter(9, Vec3::ZERO, prop)?, Answered::Yes(Entered::Entered(EntityId(9))));

    let look = Look {
        eye: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(0.0, 0.9, 3.0) },
        vertical_radians: 0.8,
        near_meters: 0.1,
        far_meters: 50.0,
    };
    studio.see_from(look)?;
    for _ in 0..3 {
        studio.cycle(FRAME);
    }

    let stage = studio.harness.root::<Stage>();
    let performer =
        studio.harness.state(stage).expect("stage state").entity_performer(EntityId(9)).expect("prop performer");
    let describer = performer.protocol::<EntryDescriber>();

    let desc_ask = studio.harness.ask(describer, &DescribeEntry { entry: 1 })?;
    match studio.hear(desc_ask)? {
        Answered::Yes(EntryDescribed::Scene(scene)) => {
            assert_eq!(scene.kind, ElementKind::Mesh);
            assert_eq!(scene.name, text!("chest_plate"));
            assert!(scene.id.as_str().starts_with("entity:9/cut:"));
            assert!(scene.world_position.is_some());
        }
        other => panic!("expected DescribedScene for prop sculpt entry 1, got {other:?}"),
    }

    let pick_ask = studio.harness.ask(stage, &Pick { uv: Vec2::new(0.5, 0.5) })?;
    for _ in 0..4 {
        studio.cycle(Duration::ZERO);
        if studio.harness.is_answered(&pick_ask) {
            break;
        }
    }
    match studio.harness.answer(pick_ask)? {
        Answered::Yes(Picked::Entity(EntityHit {
            entity,
            part,
            material,
            bone,
            world_position_meters,
            distance_meters,
        })) => {
            assert_eq!(entity, EntityId(9));
            assert_eq!(part, PartLabel::SculptPiece(text!("chest_plate")));
            assert_eq!(material, MaterialId(1));
            assert!(matches!(bone, PickedBone::Weighted { ref name, .. } if name.as_str() == "root"));
            assert!((world_position_meters.z - 0.35).abs() < 0.08, "z={}", world_position_meters.z);
            assert!(distance_meters > 2.0 && distance_meters < 3.2, "dist={distance_meters}");
        }
        other => panic!("expected Entity hit on chest_plate prop, got {other:?}"),
    }

    Ok(())
}
