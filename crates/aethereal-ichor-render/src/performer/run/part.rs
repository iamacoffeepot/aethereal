//! What is played: a character's form and rig, or the ground.

use crate::performer::state::{Acting, Part, Underfoot};
use crate::performer::{Costume, Performer, Role};
use crate::{CharacterRefused, Likeness, LocalLight, Material};
use aethereal_actor::{Bytes, Turn};
use aethereal_data::{Budget, Plain, from_bytes};
use aethereal_ichor_mesh::{Bake, BakeGround, BakeRefused};
use aethereal_ichor_rig::{DualQuat, Intent, Posed, Rig, RigSpec, STEP_NANOS};
use aethereal_ichor_sdf::{Form, RigidPose, Terrain};
use aethereal_math::{Quat, Vec3};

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

impl Costume {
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
    pub fn bones(&self) -> usize {
        match self {
            Self::Character(acting) => acting.form.skeleton.bones.len().max(1),
            Self::Ground(_) => 1,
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
        }

        nanos % STEP_NANOS
    }

    /// Its pose `spare_nanos` past the step before its last.
    #[expect(clippy::cast_precision_loss, reason = "less than a step, which an f32 holds")]
    pub fn pose(&self, spare_nanos: u64) -> Posed {
        let mut posed = Posed::EMPTY;
        match self {
            Self::Character(acting) => acting.rig.pose(spare_nanos as f32 / STEP_NANOS as f32, &mut posed),
            Self::Ground(_) => {
                let still = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
                posed.palette.push(DualQuat::from_pose(still));
            }
        }

        posed
    }

    /// Its glows, each where its bone has taken it.
    pub fn lights(&self, posed: &Posed) -> Vec<LocalLight> {
        let Self::Character(acting) = self else {
            return Vec::new();
        };
        let lit = acting.form.glows.iter().filter_map(|glow| {
            let bone = posed.palette.get(usize::from(glow.bone.0))?;
            Some(LocalLight { at: bone.point(glow.at), reach_meters: glow.reach_meters, colour: glow.colour, flags: 0 })
        });

        lit.collect()
    }
}

/// The ground's bytes, for whoever stands on it.
pub fn terrain(costume: &Costume) -> Option<Bytes> {
    match costume {
        Costume::Character(_) => None,
        Costume::Ground { terrain, .. } => Some(terrain.clone()),
    }
}
