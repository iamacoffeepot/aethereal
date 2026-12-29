//! A small figure with something of all that a bake makes: limbs that bend, a face with strokes and an eyelid that an
//! expression closes, a cutter, locks, a cape, and a veil; and a ground with a stair and a path.

use aethereal_data::text;
use aethereal_ichor_sdf::{
    Bone, BoneId, Expression, Form, MaterialId, NodeChange, NodeId, Paint, Parent, Ribbon, RigidPose, SdfNode, Section,
    Shape, Skeleton, Solid, Station, Stroke, Surface, Terrain,
};
use aethereal_math::{Quat, Vec2, Vec3};

const SKIN: Paint = Paint { material: MaterialId(0), pigment: [238, 196, 170, 255], ink: 0.6 };
const CLOTH: Paint = Paint { material: MaterialId(1), pigment: [92, 120, 150, 255], ink: 0.8 };
const HAIR: Paint = Paint { material: MaterialId(2), pigment: [150, 70, 40, 255], ink: 0.7 };

const HIPS: BoneId = BoneId(0);
const CHEST: BoneId = BoneId(1);
const HEAD: BoneId = BoneId(2);
const UPPER: BoneId = BoneId(3);
const LOWER: BoneId = BoneId(4);

/// Where each bone is, and the one it hangs from.
const BONES: [(&str, Parent, Vec3); 5] = [
    ("hips", Parent::Root, Vec3::new(0.0, 0.0, 0.0)),
    ("chest", Parent::Bone(HIPS), Vec3::new(0.0, 0.25, 0.0)),
    ("head", Parent::Bone(CHEST), Vec3::new(0.0, 0.5, 0.0)),
    ("upper", Parent::Bone(CHEST), Vec3::new(0.12, 0.4, 0.0)),
    ("lower", Parent::Bone(UPPER), Vec3::new(0.3, 0.4, 0.0)),
];

/// Nodes added one after another, each naming those before it.
#[derive(Default)]
struct Nodes(Vec<SdfNode>);

impl Nodes {
    fn add(&mut self, node: SdfNode) -> NodeId {
        self.0.push(node);
        NodeId(u32::try_from(self.0.len()).unwrap_or(u32::MAX) - 1)
    }

    fn cone(&mut self, [from, to]: [Vec3; 2], [start, end]: [f32; 2], paint: Paint, bone: BoneId) -> NodeId {
        let shape = Shape::RoundCone { from, to, from_radius_meters: start, to_radius_meters: end };
        self.add(SdfNode::Shape { shape, paint, bone })
    }

    fn egg(&mut self, at: Vec3, radii_meters: Vec3, bone: BoneId) -> NodeId {
        self.add(egg(at, radii_meters, bone))
    }

    fn join(&mut self, left: NodeId, right: NodeId, blend_meters: f32) -> NodeId {
        self.add(SdfNode::Join { left, right, blend_meters })
    }

    fn clay(&mut self, base: NodeId, stroke: Stroke) -> NodeId {
        self.add(SdfNode::Clay { base, stroke })
    }
}

fn egg(at: Vec3, radii_meters: Vec3, bone: BoneId) -> SdfNode {
    let at = RigidPose { rotation: Quat::IDENTITY, translation: at };
    SdfNode::Shape { shape: Shape::Ellipsoid { at, radii_meters }, paint: SKIN, bone }
}

/// The figure: a body and a head, each a solid of its own.
pub fn form() -> Form {
    let place = |bone: BoneId| BONES[usize::from(bone.0)].2;
    let mut nodes = Nodes::default();

    let hips = nodes.cone([place(HIPS), place(CHEST)], [0.10, 0.08], CLOTH, HIPS);
    let chest = nodes.cone([place(CHEST), place(CHEST) + Vec3::Y * 0.15], [0.09, 0.08], CLOTH, CHEST);
    let upper = nodes.cone([place(UPPER), place(LOWER)], [0.045, 0.035], CLOTH, UPPER);
    let lower = nodes.cone([place(LOWER), place(LOWER) + Vec3::X * 0.2], [0.035, 0.025], SKIN, LOWER);
    let trunk = nodes.join(hips, chest, 0.08);
    let arm = nodes.join(upper, lower, 0.05);
    let whole = nodes.join(trunk, arm, 0.05);
    let cutter = nodes.egg(Vec3::new(0.0, 0.2, 0.12), Vec3::new(0.03, 0.03, 0.05), HIPS);
    let body = nodes.add(SdfNode::Carve { from: whole, cutter, blend_meters: 0.01 });

    let skull = nodes.egg(place(HEAD) + Vec3::Y * 0.1, Vec3::new(0.085, 0.105, 0.1), HEAD);
    let lid = nodes.egg(Vec3::new(0.035, 0.63, 0.085), Vec3::new(0.018, 0.007, 0.014), HEAD);
    let face = nodes.join(skull, lid, 0.008);
    let cheek =
        Stroke::Hollow { center: Vec3::new(0.05, 0.57, 0.08), radii_meters: Vec3::splat(0.03), depth_meters: 0.004 };
    let brow = [Vec3::new(-0.05, 0.64, 0.085), Vec3::new(-0.02, 0.645, 0.095)];
    let mouth = [Vec3::new(-0.02, 0.55, 0.09), Vec3::new(0.02, 0.55, 0.09)];
    let marked = nodes.clay(face, cheek);
    let marked = nodes.clay(
        marked,
        Stroke::Strip { from: brow[0], to: brow[1], width_meters: 0.012, height_meters: 0.004, sharpness: 1.5 },
    );
    let head =
        nodes.clay(marked, Stroke::Crease { from: mouth[0], to: mouth[1], width_meters: 0.01, depth_meters: 0.003 });

    let closed = egg(Vec3::new(0.035, 0.618, 0.087), Vec3::new(0.02, 0.014, 0.015), HEAD);
    Form {
        skeleton: Skeleton { bones: BONES.into_iter().map(bone).collect() },
        materials: 3,
        nodes: nodes.0,
        solids: [body, head].map(Solid::new).to_vec(),
        ribbons: vec![lock(-0.04), lock(0.04), cape(), veil()],
        expressions: vec![Expression { name: text!("blink"), changes: vec![NodeChange { node: lid, to: closed }] }],
        glows: Vec::new(),
    }
}

fn bone((name, parent, translation): (&'static str, Parent, Vec3)) -> Bone {
    Bone { name: text!("{name}"), parent, rest: RigidPose { rotation: Quat::IDENTITY, translation } }
}

const fn station(at: Vec3, outward: Vec3, scale: f32, bone: BoneId) -> Station {
    Station { at, outward, scale, bone }
}

fn lock(aside: f32) -> Ribbon {
    let spine = vec![
        station(Vec3::new(aside, 0.70, -0.02), Vec3::Y, 0.5, HEAD),
        station(Vec3::new(aside, 0.66, -0.10), Vec3::new(0.0, 0.5, -1.0), 1.0, HEAD),
        station(Vec3::new(aside * 1.5, 0.52, -0.13), -Vec3::Z, 0.8, CHEST),
        station(Vec3::new(aside * 1.2, 0.40, -0.12), -Vec3::Z, 0.0, CHEST),
    ];
    let section = Section::Lock { half_width_meters: 0.024, half_thickness_meters: 0.01, ridges: 5, ridge_depth: 0.25 };
    Ribbon { spine, section, paint: HAIR, surface: Surface::Opaque }
}

fn cape() -> Ribbon {
    let spine = vec![
        station(Vec3::new(0.0, 0.42, -0.10), -Vec3::Z, 0.7, CHEST),
        station(Vec3::new(0.0, 0.20, -0.14), -Vec3::Z, 1.0, HIPS),
        station(Vec3::new(0.02, -0.05, -0.20), -Vec3::Z, 1.3, HIPS),
    ];
    let folds = (0_u8..=16).map(|point| {
        let across = f32::from(point) / 16.0 - 0.5;
        let fold = if point % 2 == 0 {
            0.008
        } else {
            -0.008
        };
        Vec2::new(across * 0.3, fold)
    });
    Ribbon {
        spine,
        section: Section::Sheet { profile_meters: folds.collect() },
        paint: CLOTH,
        surface: Surface::Opaque,
    }
}

fn veil() -> Ribbon {
    let outward = Vec3::new(0.0, 0.2, -1.0);
    let spine = vec![
        station(Vec3::new(-0.05, 0.35, -0.12), outward, 0.3, CHEST),
        station(Vec3::new(-0.25, 0.50, -0.20), outward, 1.0, CHEST),
        station(Vec3::new(-0.45, 0.45, -0.22), outward, 0.2, CHEST),
    ];
    let profile_meters = vec![Vec2::new(-0.08, 0.01), Vec2::ZERO, Vec2::new(0.08, 0.01)];
    Ribbon { spine, section: Section::Sheet { profile_meters }, paint: SKIN, surface: Surface::Veil }
}

/// Eight cells by six: a slope, a step up in the middle of it, and a path of another paint across it.
#[expect(clippy::suboptimal_flops, reason = "the ground's own numbers are the same on every host, as its bake is")]
pub fn terrain() -> Terrain {
    let corners = (0_u8..7).flat_map(|row| (0_u8..9).map(move |column| (column, row)));
    let height = |(column, row): (u8, u8)| {
        let step = if column > 4 {
            0.3
        } else {
            0.0
        };
        f32::from(column) * 0.05 + f32::from(row * row) * 0.01 + step
    };
    let cells = (0_u8..6).flat_map(|row| (0_u8..8).map(move |column| (column, row)));
    let paint = |(_, row): (u8, u8)| {
        if row == 3 {
            SKIN
        } else {
            CLOTH
        }
    };
    Terrain {
        corner: Vec3::new(-2.0, 0.0, -1.5),
        cell_meters: 0.5,
        columns: 9,
        heights_meters: corners.map(height).collect(),
        paints: cells.map(paint).collect(),
        materials: 3,
    }
}
