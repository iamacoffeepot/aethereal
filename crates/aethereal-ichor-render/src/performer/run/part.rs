//! What is played: a character's form and rig, or the ground.

use crate::performer::state::{Acting, GeometryKey, Part, RigDigest, StaticProp, Underfoot};
use crate::performer::{Costume, Performer, Role};
use crate::{CharacterRefused, Likeness, LocalLight, Material};
use aethereal_actor::{Bytes, Turn};
use aethereal_data::{Budget, Plain, from_bytes};
use aethereal_ichor_mesh::{Bake, BakeGround, BakeRefused};
use aethereal_ichor_rig::{DualQuat, Intent, Posed, Rig, RigSpec, STEP_NANOS};
use aethereal_ichor_sdf::{Bone, Form, RigidPose, Terrain};
use aethereal_math::{Aabb, Quat, Vec3};

/// The most steps one frame takes. What is past them is let go, so that a stall is not answered by a longer one.
const MOST_STEPS: u64 = 8;

/// The most time that a performer runs whole, whatever it has left from before.
pub const MOST_ADVANCED_NANOS: u64 = MOST_STEPS * STEP_NANOS;

/// How many bytes a document may take as it is read, for each it has.
const READ_BYTES_PER_BYTE: usize = 16;

/// What a costume asks the baker for.
pub enum Baking {
    Form(Bake),
    Ground(BakeGround),
}

/// Reads a document from the blob it came in.
pub fn read<T: Plain>(bytes: &[u8]) -> Option<T> {
    from_bytes(bytes, &mut Budget::new(bytes.len().saturating_mul(READ_BYTES_PER_BYTE))).ok()
}

/// Normalizes `-0.0` so geometry keys treat signed zero consistently.
fn detail_bits(cell_meters: f32) -> u32 {
    if cell_meters == 0.0 {
        0.0_f32.to_bits()
    } else {
        cell_meters.to_bits()
    }
}

impl Costume {
    /// Content-addressed fingerprint of the geometry inputs that determine the baked meshes.
    pub fn geometry_key(&self, turn: &mut Turn<'_, Performer>) -> GeometryKey {
        match self {
            Self::Character(character) => GeometryKey::Character {
                form: turn.hash(&character.form),
                sculpts: character.sculpts.iter().map(|sculpt| turn.hash(sculpt)).collect(),
                cell_meters_bits: detail_bits(character.detail.cell_meters),
                halvings: character.detail.halvings,
            },
            Self::Prop(prop) => GeometryKey::Prop {
                form: turn.hash(&prop.form),
                sculpts: prop.sculpts.iter().map(|sculpt| turn.hash(sculpt)).collect(),
                cell_meters_bits: detail_bits(prop.detail.cell_meters),
                halvings: prop.detail.halvings,
            },
            Self::Ground { terrain, .. } => GeometryKey::Ground { terrain: turn.hash(terrain) },
        }
    }

    /// Content digest of the rig specification when this costume is a rigged character.
    pub fn rig_digest(&self, turn: &mut Turn<'_, Performer>) -> RigDigest {
        match self {
            Self::Character(character) => RigDigest::Rigged(turn.hash(&character.rig)),
            Self::Prop(_) | Self::Ground { .. } => RigDigest::Unrigged,
        }
    }

    /// Everything of it that can be refused before a bake is: its part, its materials' rows, its likeness, and what to bake.
    pub fn read(
        self,
        role: Role,
        turn: &Turn<'_, Performer>,
    ) -> Result<(Part, Vec<Material>, Likeness, Baking), CharacterRefused> {
        match self {
            Self::Character(character) => {
                let form: Form = read(turn.read(&character.form)).ok_or(CharacterRefused::Unreadable)?;
                let spec: RigSpec = read(turn.read(&character.rig)).ok_or(CharacterRefused::Unreadable)?;
                Material::check(&character.materials, form.materials)?;
                if !character.likeness.is_sound() {
                    return Err(CharacterRefused::Likeness);
                }
                let at = match role {
                    Role::Entity { at, .. } => at,
                    Role::Ground => RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO },
                };
                let rig = Rig::new(&form, &spec, at).map_err(CharacterRefused::Rig)?;
                let bake = Bake { form: character.form, sculpts: character.sculpts, detail: character.detail };
                let acting = Part::Character(Box::new(Acting { form, spec, rig }));
                Ok((acting, character.materials, character.likeness, Baking::Form(bake)))
            }
            Self::Prop(prop) => {
                let form: Form = read(turn.read(&prop.form)).ok_or(CharacterRefused::Unreadable)?;
                Material::check(&prop.materials, form.materials)?;
                if !prop.likeness.is_sound() {
                    return Err(CharacterRefused::Likeness);
                }
                let at = match role {
                    Role::Entity { at, .. } => at,
                    Role::Ground => RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO },
                };
                let bake = Bake { form: prop.form, sculpts: prop.sculpts, detail: prop.detail };
                let static_prop = Part::Prop(Box::new(StaticProp { form, at, bounds: Aabb::EMPTY }));
                Ok((static_prop, prop.materials, prop.likeness, Baking::Form(bake)))
            }
            Self::Ground { terrain, materials } => {
                let unreadable = CharacterRefused::Bake(BakeRefused::Unreadable);
                let read: Terrain = read(turn.read(&terrain)).ok_or(unreadable)?;
                Material::check(&materials, read.materials)?;

                Ok((Part::Ground(Box::new(read)), materials, Likeness::PLAIN, Baking::Ground(BakeGround { terrain })))
            }
        }
    }
}

impl Part {
    /// How many material slots this part's document names.
    pub const fn named_materials(&self) -> u16 {
        match self {
            Self::Character(acting) => acting.form.materials,
            Self::Prop(prop) => prop.form.materials,
            Self::Ground(terrain) => terrain.materials,
        }
    }

    pub fn bones(&self) -> usize {
        match self {
            Self::Character(acting) => acting.form.skeleton.bones.len().max(1),
            Self::Prop(prop) => prop.form.skeleton.bones.len().max(1),
            Self::Ground(_) => 1,
        }
    }

    /// Whether this part steps a rig or reacts to underfoot terrain changes.
    pub const fn is_dynamic(&self) -> bool {
        matches!(self, Self::Character(_))
    }

    /// The rest skeleton bones for an entity part, or `None` for ground.
    pub fn skeleton_bones(&self) -> Option<&[Bone]> {
        match self {
            Self::Character(acting) => Some(&acting.form.skeleton.bones),
            Self::Prop(prop) => Some(&prop.form.skeleton.bones),
            Self::Ground(_) => None,
        }
    }

    /// Takes up the motion of `last`, which it stands in for.
    pub fn follow(&mut self, last: &Self) -> Result<(), CharacterRefused> {
        if let (Self::Character(acting), Self::Character(last)) = (self, last) {
            acting.rig = last.rig.refitted(&last.form, &acting.form, &acting.spec).map_err(CharacterRefused::Rig)?;
        }

        Ok(())
    }

    pub fn replant(&mut self, underfoot: &Underfoot) {
        if let Self::Character(acting) = self {
            acting.rig.replant(underfoot);
        }
    }

    /// Runs the whole steps that `nanos` holds, and answers what is left of it.
    pub fn step(&mut self, nanos: u64, intent: &Intent, underfoot: &Underfoot) -> u64 {
        if let Self::Character(acting) = self {
            for _ in 0..(nanos / STEP_NANOS).min(MOST_STEPS) {
                acting.rig.step(intent, underfoot);
            }
            return nanos % STEP_NANOS;
        }

        0
    }

    /// Its pose `spare_nanos` past the step before its last.
    #[expect(clippy::cast_precision_loss, reason = "less than a step, which an f32 holds")]
    pub fn pose(&self, spare_nanos: u64) -> Posed {
        let mut posed = Posed::EMPTY;
        match self {
            Self::Character(acting) => acting.rig.pose(spare_nanos as f32 / STEP_NANOS as f32, &mut posed),
            Self::Prop(prop) => {
                let moved = DualQuat::from_pose(prop.at);
                let count = prop.form.skeleton.bones.len().max(1);
                posed.palette.resize(count, moved);
                if !prop.bounds.is_empty() {
                    posed.bounds = prop
                        .bounds
                        .corners()
                        .iter()
                        .fold(Aabb::EMPTY, |bounds, corner| bounds.including(moved.point(*corner)));
                }
            }
            Self::Ground(_) => {
                let still = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
                posed.palette.push(DualQuat::from_pose(still));
            }
        }

        posed
    }

    /// Its glows, each where its bone has taken it.
    pub fn lights(&self, posed: &Posed) -> Vec<LocalLight> {
        let glows = match self {
            Self::Character(acting) => &acting.form.glows,
            Self::Prop(prop) => &prop.form.glows,
            Self::Ground(_) => return Vec::new(),
        };
        let lit = glows.iter().filter_map(|glow| {
            let bone = posed.palette.get(usize::from(glow.bone.0))?;
            Some(LocalLight { at: bone.point(glow.at), reach_meters: glow.reach_meters, colour: glow.colour, flags: 0 })
        });

        lit.collect()
    }
}

/// The ground's bytes, for whoever stands on it.
pub fn terrain(costume: &Costume) -> Option<Bytes> {
    match costume {
        Costume::Character(_) | Costume::Prop(_) => None,
        Costume::Ground { terrain, .. } => Some(terrain.clone()),
    }
}
