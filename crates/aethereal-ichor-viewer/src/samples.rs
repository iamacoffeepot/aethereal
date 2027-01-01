//! What the tests show: a figure of round cones, kept as a bundle in memory. Its front is pale, its back dark, and one
//! arm is held out, so that it is told from every side.

use aethereal_data::{Digest, Str, text};
use aethereal_ichor_asset::{
    AssetError, AssetId, AssetKind, AssetManifest, AssetSlots, AssetSource, MANIFEST_FILE, Materials, RigBinding,
    RigFamily, SlotFile, encode_manifest, encode_slot,
};
use aethereal_ichor_render::{Likeness, Material, Medium};
use aethereal_ichor_rig::{Leg, RigSpec};
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_math::{Aabb, Quat, Vec3};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// What bounds the figure at rest.
pub const BOUNDS: Aabb = Aabb { min: Vec3::new(-0.3, 0.0, -0.3), max: Vec3::new(0.6, 1.75, 0.3) };

const PALE: MaterialId = MaterialId(0);
const DARK: MaterialId = MaterialId(1);

const HIPS: BoneId = BoneId(0);
const LEGS: [[BoneId; 4]; 2] =
    [[BoneId(1), BoneId(2), BoneId(3), BoneId(4)], [BoneId(5), BoneId(6), BoneId(7), BoneId(8)]];

/// Each bone's name, what it hangs from, and where it is.
const BONES: [(&str, Parent, Vec3); 9] = [
    ("hips", Parent::Root, Vec3::new(0.0, 0.95, 0.0)),
    ("left hip", Parent::Bone(HIPS), Vec3::new(0.1, 0.9, 0.0)),
    ("left knee", Parent::Bone(BoneId(1)), Vec3::new(0.1, 0.49, 0.015)),
    ("left ankle", Parent::Bone(BoneId(2)), Vec3::new(0.1, 0.08, 0.0)),
    ("left ball", Parent::Bone(BoneId(3)), Vec3::new(0.1, 0.025, 0.12)),
    ("right hip", Parent::Bone(HIPS), Vec3::new(-0.1, 0.9, 0.0)),
    ("right knee", Parent::Bone(BoneId(5)), Vec3::new(-0.1, 0.49, 0.015)),
    ("right ankle", Parent::Bone(BoneId(6)), Vec3::new(-0.1, 0.08, 0.0)),
    ("right ball", Parent::Bone(BoneId(7)), Vec3::new(-0.1, 0.025, 0.12)),
];

fn joint(bone: BoneId) -> Vec3 {
    BONES[usize::from(bone.0)].2
}

fn cone(from: Vec3, to: Vec3, radius_meters: f32, material: MaterialId, bone: BoneId) -> SdfNode {
    let shape = Shape::RoundCone { from, to, from_radius_meters: radius_meters, to_radius_meters: radius_meters };
    SdfNode::Shape { shape, paint: Paint { material, pigment: [0; 4], ink: 0.6 }, bone }
}

/// The figure, each of its shapes a solid of its own.
pub fn form() -> Form {
    let mut nodes = vec![
        cone(Vec3::new(0.0, 1.0, 0.06), Vec3::new(0.0, 1.35, 0.06), 0.14, PALE, HIPS),
        cone(Vec3::new(0.0, 1.0, -0.08), Vec3::new(0.0, 1.35, -0.08), 0.16, DARK, HIPS),
        cone(Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, 1.62, 0.0), 0.12, PALE, HIPS),
        cone(Vec3::new(0.15, 1.3, 0.0), Vec3::new(0.5, 1.4, 0.1), 0.05, DARK, HIPS),
    ];
    for [hip, knee, ankle, ball] in LEGS {
        nodes.push(cone(joint(hip), joint(knee), 0.07, DARK, hip));
        nodes.push(cone(joint(knee), joint(ankle), 0.05, PALE, knee));
        nodes.push(cone(joint(ankle) - Vec3::Y * 0.04, joint(ball) + Vec3::Y * 0.01, 0.035, DARK, ankle));
    }
    let solids = (0..).zip(&nodes).map(|(node, _)| Solid::new(NodeId(node))).collect();
    let bone = |(name, parent, translation): (&'static str, Parent, Vec3)| Bone {
        name: Str::from_static(name),
        parent,
        rest: RigidPose { rotation: Quat::IDENTITY, translation },
    };

    Form {
        skeleton: Skeleton { bones: BONES.map(bone).to_vec() },
        materials: 2,
        nodes,
        solids,
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    }
}

/// A rig that walks.
pub fn rig() -> RigSpec {
    let leg = |[hip, knee, ankle, ball]: [BoneId; 4]| {
        let aside = joint(hip).x;
        Leg { hip, knee, ankle, ball, heel: Vec3::new(aside, 0.0, -0.06), toe: Vec3::new(aside, 0.0, 0.19) }
    };

    RigSpec {
        center: HIPS,
        mass_kilograms: 60.0,
        legs: LEGS.map(leg).to_vec(),
        gaze: Vec::new(),
        chains: Vec::new(),
        hinges: Vec::new(),
        sways: Vec::new(),
        habits: Vec::new(),
    }
}

fn materials() -> Materials {
    let cloth = |base: Vec3| Material {
        medium: Medium::Cloth,
        roughness: 0.8,
        cover: 0.0,
        base,
        granulation: 0.4,
        emission: Vec3::ZERO,
        rim: 0.2,
        sway_meters: 0.0,
    };

    Materials(vec![cloth(Vec3::new(0.85, 0.62, 0.30)), cloth(Vec3::new(0.05, 0.10, 0.25))])
}

/// The figure's bundle.
#[derive(Debug, Clone)]
pub struct Bundle {
    files: BTreeMap<Str, Vec<u8>>,
}

impl Bundle {
    pub fn figure() -> Result<Self, AssetError> {
        let manifest = AssetManifest {
            id: AssetId(Digest::of(b"viewer sample figure")),
            name: text!("Sample figure"),
            kind: AssetKind::Character,
            tags: Vec::new(),
            rig_family: RigBinding::Family(RigFamily::Humanoid),
            slots: AssetSlots {
                form: SlotFile::File(text!("form.bin")),
                rig: SlotFile::File(text!("rig.bin")),
                likeness: SlotFile::File(text!("likeness.bin")),
                materials: SlotFile::File(text!("materials.bin")),
                ..AssetSlots::default()
            },
        };
        let files = [
            (Str::from_static(MANIFEST_FILE), encode_manifest(&manifest)?),
            (text!("form.bin"), encode_slot(&form())?),
            (text!("rig.bin"), encode_slot(&rig())?),
            (text!("likeness.bin"), encode_slot(&Likeness::PLAIN)?),
            (text!("materials.bin"), encode_slot(&materials())?),
        ];

        Ok(Self { files: files.into_iter().collect() })
    }
}

impl AssetSource for Bundle {
    fn read(&self, file_name: &str) -> Result<Option<Vec<u8>>, AssetError> {
        Ok(self.files.get(file_name).cloned())
    }
}
