//! Assets the tests share: a ball that is a character.

use crate::{
    AssetError, AssetId, AssetKind, AssetManifest, AssetSlots, AssetSource, MANIFEST_FILE, Materials, RigBinding,
    RigFamily, SlotFile, encode_manifest, encode_slot,
};
use aethereal_data::{Digest, Str, text};
use aethereal_ichor_mesh::{Detail, Sculpt};
use aethereal_ichor_render::{Likeness, Material, Medium};
use aethereal_ichor_rig::RigSpec;
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_math::Vec3;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// A manifest, and each file it names with its bytes.
pub type Bundle = (AssetManifest, Vec<(Str, Vec<u8>)>);

pub fn detail() -> Detail {
    Detail { cell_meters: 0.02, halvings: 1 }
}

/// A ball on one bone.
pub fn form() -> Form {
    let shape = Shape::RoundCone { from: Vec3::ZERO, to: Vec3::ZERO, from_radius_meters: 0.3, to_radius_meters: 0.3 };
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 };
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

/// A rig that stands still.
pub fn spec() -> RigSpec {
    RigSpec {
        center: BoneId(0),
        mass_kilograms: 5.0,
        legs: Vec::new(),
        gaze: Vec::new(),
        chains: Vec::new(),
        hinges: Vec::new(),
        sways: Vec::new(),
        habits: Vec::new(),
    }
}

pub fn materials() -> Materials {
    Materials(vec![Material {
        medium: Medium::Cloth,
        roughness: 1.0,
        cover: 0.0,
        base: Vec3::ONE,
        granulation: 0.5,
        emission: Vec3::ZERO,
        rim: 0.0,
        sway_meters: 0.0,
    }])
}

/// A sculpt of nothing.
pub fn sculpt() -> Sculpt {
    Sculpt { bones: Vec::new(), expressions: Vec::new(), pieces: Vec::new() }
}

pub fn character_manifest() -> AssetManifest {
    AssetManifest {
        id: AssetId(Digest::of(b"ball")),
        name: text!("Ball"),
        kind: AssetKind::Character,
        tags: vec![text!("round"), text!("lead")],
        rig_family: RigBinding::Family(RigFamily::Humanoid),
        slots: AssetSlots {
            form: SlotFile::File(text!("form.bin")),
            rig: SlotFile::File(text!("rig.bin")),
            likeness: SlotFile::File(text!("likeness.bin")),
            materials: SlotFile::File(text!("materials.bin")),
            sculpts: vec![text!("hair.sculpt")],
            ..AssetSlots::default()
        },
    }
}

pub fn character_bundle() -> Result<Bundle, AssetError> {
    let files = vec![
        (text!("form.bin"), encode_slot(&form())?),
        (text!("rig.bin"), encode_slot(&spec())?),
        (text!("likeness.bin"), encode_slot(&Likeness::PLAIN)?),
        (text!("materials.bin"), encode_slot(&materials())?),
        (text!("hair.sculpt"), sculpt().to_file()?),
    ];

    Ok((character_manifest(), files))
}

/// A bundle kept in memory.
#[derive(Debug, Clone)]
pub struct Kept {
    pub files: BTreeMap<Str, Vec<u8>>,
}

impl Kept {
    pub fn of((manifest, files): &Bundle) -> Result<Self, AssetError> {
        let mut files: BTreeMap<Str, Vec<u8>> = files.iter().cloned().collect();
        files.insert(Str::from_static(MANIFEST_FILE), encode_manifest(manifest)?);

        Ok(Self { files })
    }
}

impl AssetSource for Kept {
    fn read(&self, file_name: &str) -> Result<Option<Vec<u8>>, AssetError> {
        Ok(self.files.get(file_name).cloned())
    }
}
