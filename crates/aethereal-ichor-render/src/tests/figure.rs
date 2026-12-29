//! What the tests draw: a woman of 1.7 metres who carries a lantern, a standing stone, a ball, and a slope.

use crate::{Material, Medium};
use aethereal_data::text;
use aethereal_ichor_rig::{Chain, GazeJoint, Leg, RigSpec};
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, Glow, MaterialId, NodeId, Paint, Parent, Ribbon, RigidPose, SdfNode, Section, Shape, Skeleton,
    Solid, Station, Surface, Terrain,
};
use aethereal_math::{Quat, Vec2, Vec3};

const SKIN: MaterialId = MaterialId(0);
const DRESS: MaterialId = MaterialId(1);
const HAIR: MaterialId = MaterialId(2);
const IRIS: MaterialId = MaterialId(3);
const LANTERN: MaterialId = MaterialId(4);
const BOOT: MaterialId = MaterialId(5);
const SILK: MaterialId = MaterialId(6);

const fn material(medium: Medium, base: Vec3, rim: f32) -> Material {
    Material { medium, roughness: 0.6, cover: 0.0, base, granulation: 0.5, emission: Vec3::ZERO, rim, sway_meters: 0.0 }
}

/// Her materials, in the order her paints name them.
pub fn materials() -> Vec<Material> {
    vec![
        material(Medium::Skin, Vec3::new(0.78, 0.55, 0.43), 0.5),
        material(Medium::Cloth, Vec3::new(0.16, 0.30, 0.38), 0.6),
        Material { roughness: 0.35, ..material(Medium::Hair, Vec3::new(0.32, 0.12, 0.06), 0.8) },
        Material { roughness: 0.1, ..material(Medium::Iris, Vec3::new(0.10, 0.22, 0.16), 0.0) },
        Material { emission: Vec3::new(5.0, 2.6, 0.9), ..material(Medium::Gloss, Vec3::new(0.8, 0.6, 0.3), 0.0) },
        Material { roughness: 0.4, ..material(Medium::Gloss, Vec3::new(0.13, 0.07, 0.05), 0.3) },
        Material { cover: 0.35, ..material(Medium::Cloth, Vec3::new(0.62, 0.36, 0.40), 0.6) },
    ]
}

const HIPS: BoneId = BoneId(0);
const CHEST: BoneId = BoneId(1);
const HEAD: BoneId = BoneId(2);
const LEGS: [[BoneId; 4]; 2] =
    [[BoneId(3), BoneId(4), BoneId(5), BoneId(6)], [BoneId(7), BoneId(8), BoneId(9), BoneId(10)]];
const LOCK: [BoneId; 3] = [BoneId(11), BoneId(12), BoneId(13)];

const BONES: [(&str, Option<u16>, [f32; 3]); 14] = [
    ("hips", None, [0.0, 0.95, 0.0]),
    ("chest", Some(0), [0.0, 1.2, 0.0]),
    ("head", Some(1), [0.0, 1.46, 0.0]),
    ("left hip", Some(0), [0.09, 0.9, 0.0]),
    ("left knee", Some(3), [0.09, 0.49, 0.015]),
    ("left ankle", Some(4), [0.09, 0.08, 0.0]),
    ("left ball", Some(5), [0.09, 0.025, 0.12]),
    ("right hip", Some(0), [-0.09, 0.9, 0.0]),
    ("right knee", Some(7), [-0.09, 0.49, 0.015]),
    ("right ankle", Some(8), [-0.09, 0.08, 0.0]),
    ("right ball", Some(9), [-0.09, 0.025, 0.12]),
    ("lock root", Some(2), [0.0, 1.66, -0.08]),
    ("lock middle", Some(11), [0.0, 1.42, -0.13]),
    ("lock tip", Some(12), [0.0, 1.18, -0.15]),
];

const fn paint(material: MaterialId, ink: f32) -> Paint {
    Paint { material, pigment: [0; 4], ink }
}

fn joint(bone: BoneId) -> Vec3 {
    Vec3::from_array(BONES[usize::from(bone.0)].2)
}

fn cone(ends: [Vec3; 2], radii: [f32; 2], paint: Paint, bone: BoneId) -> SdfNode {
    let [from, to] = ends;
    let [from_radius_meters, to_radius_meters] = radii;
    SdfNode::Shape { shape: Shape::RoundCone { from, to, from_radius_meters, to_radius_meters }, paint, bone }
}

fn egg(at: Vec3, radii_meters: Vec3, paint: Paint, bone: BoneId) -> SdfNode {
    let at = RigidPose { rotation: Quat::IDENTITY, translation: at };
    SdfNode::Shape { shape: Shape::Ellipsoid { at, radii_meters }, paint, bone }
}

/// One solid of `shapes`, each joined to those before it over so many metres.
fn join(nodes: &mut Vec<SdfNode>, shapes: impl IntoIterator<Item = (SdfNode, f32)>) -> NodeId {
    let mut whole = None;
    for (shape, blend_meters) in shapes {
        nodes.push(shape);
        let right = last(nodes);
        whole = Some(whole.map_or(right, |left| {
            nodes.push(SdfNode::Join { left, right, blend_meters });
            last(nodes)
        }));
    }
    whole.unwrap_or(NodeId(0))
}

fn last(nodes: &[SdfNode]) -> NodeId {
    NodeId(u32::try_from(nodes.len()).unwrap_or(u32::MAX) - 1)
}

fn bones(named: &[(&'static str, Option<u16>, [f32; 3])]) -> Skeleton {
    let bone = |&(name, parent, at): &(&'static str, Option<u16>, [f32; 3])| Bone {
        name: text!("{name}"),
        parent: parent.map_or(Parent::Root, |parent| Parent::Bone(BoneId(parent))),
        rest: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::from_array(at) },
    };
    Skeleton { bones: named.iter().map(bone).collect() }
}

/// Where her lantern is at rest.
pub const LANTERN_AT: Vec3 = Vec3::new(0.30, 0.98, 0.20);

pub fn woman() -> Form {
    let mut nodes = Vec::new();
    let (skin, dress, boot) = (paint(SKIN, 0.55), paint(DRESS, 0.8), paint(BOOT, 0.8));
    let gown = [
        (cone([Vec3::new(0.0, 1.30, 0.0), joint(CHEST)], [0.085, 0.10], dress, CHEST), 0.0),
        (cone([joint(CHEST), Vec3::new(0.0, 1.05, 0.0)], [0.095, 0.075], dress, CHEST), 0.05),
        (cone([joint(HIPS), Vec3::new(0.0, 0.42, 0.0)], [0.11, 0.21], dress, HIPS), 0.08),
        (cone([Vec3::new(0.12, 1.32, 0.0), Vec3::new(0.21, 1.12, 0.05)], [0.045, 0.038], dress, CHEST), 0.03),
        (cone([Vec3::new(0.21, 1.12, 0.05), Vec3::new(0.29, 1.10, 0.19)], [0.036, 0.026], skin, CHEST), 0.01),
        (cone([Vec3::new(-0.12, 1.32, 0.0), Vec3::new(-0.20, 1.10, 0.0)], [0.045, 0.038], dress, CHEST), 0.03),
        (cone([Vec3::new(-0.20, 1.10, 0.0), Vec3::new(-0.21, 0.88, 0.06)], [0.036, 0.024], skin, CHEST), 0.01),
        (cone([Vec3::new(0.0, 1.36, 0.0), Vec3::new(0.0, 1.47, 0.01)], [0.042, 0.038], skin, CHEST), 0.015),
    ];
    let body = join(&mut nodes, gown);
    let head = [
        (egg(Vec3::new(0.0, 1.575, 0.01), Vec3::new(0.078, 0.108, 0.090), skin, HEAD), 0.0),
        (cone([Vec3::new(0.0, 1.575, 0.093), Vec3::new(0.0, 1.548, 0.107)], [0.007, 0.010], skin, HEAD), 0.02),
        (egg(Vec3::new(0.0, 1.518, 0.088), Vec3::new(0.020, 0.007, 0.010), paint(BOOT, 0.0), HEAD), 0.002),
        (egg(Vec3::new(0.030, 1.585, 0.083), Vec3::new(0.013, 0.010, 0.010), paint(IRIS, 0.9), HEAD), 0.001),
        (egg(Vec3::new(-0.030, 1.585, 0.083), Vec3::new(0.013, 0.010, 0.010), paint(IRIS, 0.9), HEAD), 0.001),
    ];
    let head = join(&mut nodes, head);
    let crown = [(egg(Vec3::new(0.0, 1.615, -0.022), Vec3::new(0.092, 0.095, 0.098), paint(HAIR, 0.7), HEAD), 0.0)];
    let crown = join(&mut nodes, crown);
    let mut solids = vec![body, head, crown];
    for [hip, knee, ankle, ball] in LEGS {
        let leg = [
            (cone([joint(hip), joint(knee)], [0.07, 0.05], skin, hip), 0.0),
            (cone([joint(knee), joint(ankle) + Vec3::Y * 0.02], [0.05, 0.04], boot, knee), 0.02),
            (cone([joint(ankle) - Vec3::Y * 0.04, joint(ball) + Vec3::Y * 0.007], [0.04, 0.032], boot, ankle), 0.03),
        ];
        solids.push(join(&mut nodes, leg));
    }
    let lamp = [(egg(LANTERN_AT, Vec3::new(0.035, 0.045, 0.035), paint(LANTERN, 0.3), CHEST), 0.0)];
    solids.push(join(&mut nodes, lamp));

    Form {
        skeleton: bones(&BONES),
        materials: 7,
        nodes,
        solids: solids.into_iter().map(Solid::new).collect(),
        ribbons: vec![lock(-0.05), lock(0.0), lock(0.05), cape(), veil()],
        expressions: Vec::new(),
        glows: vec![Glow { bone: CHEST, at: LANTERN_AT, colour: Vec3::new(1.3, 0.72, 0.28), reach_meters: 1.1 }],
    }
}

/// Her bones with nothing on them but a bead at the hips: soles that stand and walk with no body in the way.
pub fn bones_alone() -> Form {
    Form {
        nodes: vec![egg(joint(HIPS), Vec3::splat(0.02), paint(SKIN, 0.0), HIPS)],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        glows: Vec::new(),
        ..woman()
    }
}

const fn station(at: Vec3, outward: Vec3, scale: f32, bone: BoneId) -> Station {
    Station { at, outward, scale, bone }
}

fn lock(aside: f32) -> Ribbon {
    let spine = vec![
        station(Vec3::new(aside, 1.70, -0.03), Vec3::Y, 0.7, HEAD),
        station(Vec3::new(aside * 1.3, 1.62, -0.12), -Vec3::Z, 1.0, LOCK[0]),
        station(Vec3::new(aside * 1.6, 1.38, -0.15), -Vec3::Z, 0.9, LOCK[1]),
        station(Vec3::new(aside * 1.2, 1.12, -0.16), -Vec3::Z, 0.1, LOCK[2]),
    ];
    let section = Section::Lock { half_width_meters: 0.045, half_thickness_meters: 0.018, ridges: 6, ridge_depth: 0.2 };
    Ribbon { spine, section, paint: paint(HAIR, 0.7), surface: Surface::Opaque }
}

fn cape() -> Ribbon {
    let spine = vec![
        station(Vec3::new(0.0, 1.36, -0.09), -Vec3::Z, 0.55, CHEST),
        station(Vec3::new(0.0, 0.95, -0.17), -Vec3::Z, 1.0, HIPS),
        station(Vec3::new(0.0, 0.30, -0.30), -Vec3::Z, 1.6, HIPS),
    ];
    let folds = (0_u8..=20).map(|point| {
        let across = f32::from(point) / 20.0 - 0.5;
        let fold = if point % 2 == 0 {
            0.012
        } else {
            -0.012
        };
        Vec2::new(across * 0.5, fold)
    });
    let section = Section::Sheet { profile_meters: folds.collect() };
    Ribbon { spine, section, paint: paint(DRESS, 0.8), surface: Surface::Opaque }
}

fn veil() -> Ribbon {
    let outward = Vec3::new(0.0, 0.2, 1.0);
    let spine = vec![
        station(Vec3::new(-0.08, 1.33, 0.10), outward, 0.4, CHEST),
        station(Vec3::new(-0.24, 1.10, 0.16), outward, 1.0, CHEST),
        station(Vec3::new(-0.36, 0.70, 0.14), outward, 1.5, HIPS),
        station(Vec3::new(-0.44, 0.40, 0.08), outward, 1.2, HIPS),
    ];
    let profile_meters = vec![Vec2::new(-0.09, 0.01), Vec2::ZERO, Vec2::new(0.09, 0.01)];
    Ribbon { spine, section: Section::Sheet { profile_meters }, paint: paint(SILK, 0.0), surface: Surface::Veil }
}

pub fn walker() -> RigSpec {
    let leg = |[hip, knee, ankle, ball]: [BoneId; 4]| {
        let aside = joint(hip).x;
        Leg { hip, knee, ankle, ball, heel: Vec3::new(aside, 0.0, -0.06), toe: Vec3::new(aside, 0.0, 0.19) }
    };
    RigSpec {
        center: HIPS,
        mass_kilograms: 58.0,
        legs: LEGS.map(leg).to_vec(),
        gaze: vec![GazeJoint { bone: HEAD, share: 0.6, lag_nanos: 150_000_000 }],
        chains: vec![Chain { bones: LOCK.to_vec(), stiffness: 2.5, damping: 0.4, radius_meters: 0.02 }],
        hinges: Vec::new(),
        sways: Vec::new(),
        habits: Vec::new(),
    }
}

/// How a thing that stands still is moved.
pub fn still() -> RigSpec {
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

/// A box of one material, `ink` its outline.
pub fn slab(half_extents_meters: Vec3, ink: f32) -> Form {
    let at = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
    let shape = Shape::RoundBox { at, half_extents_meters, round_meters: 0.004 };
    alone(SdfNode::Shape { shape, paint: paint(MaterialId(0), ink), bone: BoneId(0) })
}

pub fn ball(radius: f32) -> Form {
    alone(egg(Vec3::ZERO, Vec3::splat(radius), paint(MaterialId(0), 0.8), BoneId(0)))
}

/// As many balls of 60 millimetres as `places`, each a solid of its own.
pub fn eggs(places: &[Vec3]) -> Form {
    let count = u32::try_from(places.len()).unwrap_or(0);
    Form {
        nodes: places.iter().map(|at| small_egg(*at)).collect(),
        solids: (0..count).map(NodeId).map(Solid::new).collect(),
        ..ball(0.06)
    }
}

/// The same balls as one solid, with a crease where two meet.
pub fn beads(places: &[Vec3]) -> Form {
    let mut nodes = Vec::new();
    let whole = join(&mut nodes, places.iter().map(|at| (small_egg(*at), 0.0)));
    Form { nodes, solids: vec![Solid::new(whole)], ..ball(0.06) }
}

pub fn small_egg(at: Vec3) -> SdfNode {
    egg(at, Vec3::splat(0.06), paint(MaterialId(0), 0.0), BoneId(0))
}

/// A sheet 1 metre tall and 0.7 wide, of `surface`, whose section is `profile`, bowed toward the eye as a lens is.
pub fn sheet(profile_meters: Vec<Vec2>, surface: Surface) -> Form {
    let bowed = |step: u8| {
        let up = f32::from(step).mul_add(0.125, -0.5);
        let outward = Vec3::new(0.0, up * 2.0, 1.0).normalize();
        station(Vec3::new(0.0, up, up * -up), outward, 1.0, BoneId(0))
    };
    let spine = (0..=8).map(bowed).collect();
    let section = Section::Sheet { profile_meters };
    let ribbon = Ribbon { spine, section, paint: paint(MaterialId(0), 0.0), surface };

    Form { nodes: Vec::new(), solids: Vec::new(), ribbons: vec![ribbon], ..ball(0.06) }
}

/// A flat pane 0.6 metres across and up, of the second of two materials, 0.4 metres before a ball of the first.
pub fn pane_before_a_ball() -> Form {
    let spine = [-0.3, 0.0, 0.3].map(|up| station(Vec3::new(0.0, up, 0.4), Vec3::Z, 1.0, BoneId(0))).to_vec();
    let section = Section::Sheet { profile_meters: vec![Vec2::new(-0.3, 0.0), Vec2::ZERO, Vec2::new(0.3, 0.0)] };
    let pane = Ribbon { spine, section, paint: paint(MaterialId(1), 0.0), surface: Surface::Veil };

    Form { materials: 2, ribbons: vec![pane], ..ball(0.12) }
}

/// The bone of [`lens_on_a_head`] that turns.
pub const LENS_HEAD: BoneId = BoneId(1);

/// [`lens_before_a_ball`], with all of it on a bone that turns about the ball's middle, and nothing on the first.
pub fn lens_on_a_head() -> Form {
    let mut form = lens_before_a_ball();
    form.skeleton = bones(&[("root", None, [0.0; 3]), ("head", Some(0), [0.0; 3])]);
    form.nodes = vec![egg(Vec3::ZERO, Vec3::splat(0.3), paint(MaterialId(0), 0.8), LENS_HEAD)];
    form.ribbons.iter_mut().flat_map(|lens| &mut lens.spine).for_each(|station| station.bone = LENS_HEAD);
    form
}

/// Where the middle of the lens of [`lens_before_a_ball`] is, and how far it is from there to its rim.
pub const LENS_AT: Vec3 = Vec3::new(0.0, 0.0, 0.325);
pub const LENS_RADIUS: f32 = 0.02;

/// A lens of the second of two materials, 25 millimetres before a ball of the first that is 0.3 metres to each side.
/// After it comes another as far behind the ball, which is between that one and any light from before it.
pub fn lens_before_a_ball() -> Form {
    let ends = [-LENS_RADIUS, 0.0, LENS_RADIUS];
    let lens = |ahead: f32| {
        let middle = Vec3::new(LENS_AT.x, LENS_AT.y, LENS_AT.z * ahead);
        let spine = ends.map(|up| station(middle + Vec3::Y * up, Vec3::Z, 1.0, BoneId(0))).to_vec();
        let section = Section::Sheet { profile_meters: ends.map(|across| Vec2::new(across, 0.0)).to_vec() };
        Ribbon { spine, section, paint: paint(MaterialId(1), 0.0), surface: Surface::Veil }
    };

    Form { materials: 2, ribbons: vec![lens(1.0), lens(-1.0)], ..ball(0.3) }
}

fn alone(node: SdfNode) -> Form {
    Form {
        skeleton: bones(&[("root", None, [0.0; 3])]),
        materials: 1,
        nodes: vec![node],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    }
}

/// What a thing of one material is painted in.
pub fn plain(medium: Medium) -> Vec<Material> {
    vec![material(medium, Vec3::new(0.42, 0.38, 0.33), 0.5)]
}

/// A ground of 12 metres that rises by `rise` metres for each toward `+X`, and is at 0 in its middle.
pub fn slope(rise: f32) -> Terrain {
    let heights = (0_u8..25).flat_map(|_| (0_u8..25).map(|column| f32::from(column).mul_add(0.5, -6.0) * rise));
    Terrain {
        corner: Vec3::new(-6.0, 0.0, -6.0),
        cell_meters: 0.5,
        columns: 25,
        heights_meters: heights.collect(),
        paints: vec![paint(MaterialId(0), 0.5); 24 * 24],
        materials: 1,
    }
}

/// A face that rises steeply toward `+Z`, and ends at its top, 3 metres up.
pub fn hill() -> Terrain {
    let heights = (0_u8..25).flat_map(|row| (0_u8..25).map(move |_| f32::from(row) - 21.0));
    Terrain { heights_meters: heights.collect(), ..slope(0.0) }
}
