//! What draws one entity, or the ground (ICDR-0001, ICDR-0004).

mod run;
mod state;

pub use run::{Lens, MOST_ADVANCED_NANOS};
pub use state::Cut;
#[cfg(test)]
pub use state::{Part, StaticProp};

use crate::pick::Picked;
use crate::stage::{Screen, SetBaker, Studio};
use crate::{CharacterRefused, EntityId, Material, Restyled, SlotChange, Stage};
use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Fault, Portability, ProtocolRef, Reply, Turn, Upgrades, actor,
};
use aethereal_data::{Bound, Plain};
use aethereal_ichor_mesh::{Baked, Baking};
use aethereal_ichor_rig::{Contact, Intent};
use aethereal_ichor_sdf::{MaterialId, RigidPose};
use aethereal_math::{Aabb, Vec3};
use aethereal_render::Renderer;
use aethereal_render::bundle::Bundled;
use aethereal_render::inspect::{DescribeEntry, EntryDescribed};
use state::{Act, Hanging, Next, Underfoot};

/// What a [`Performer`] begins with.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.performer_config")]
pub struct PerformerConfig {
    pub role: Role,
    pub studio: Studio,
    /// Who bakes what it is drawn from.
    pub baker: ProtocolRef<Baking>,
    /// The ground that is drawn as it begins.
    pub floor: Floor,
    pub vantage: Vantage,
}

/// Where the scene is seen from, as far as how finely a thing is drawn goes. Told to every performer as it changes.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.vantage")]
pub struct Vantage {
    pub eye: Vec3,
    /// How wide a pixel is on what is a metre away, in metres.
    pub pixel_ratio: f32,
}

/// Whom a performer plays.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Role {
    Entity { entity: EntityId, at: RigidPose },
    Ground,
}

/// The ground a rig stands on. Told to every performer as it is swapped in.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "ichor.render.floor")]
pub enum Floor {
    /// The level plane at height 0.
    Level,
    /// A `Terrain`, as plain data.
    Terrain(Bytes),
}

/// Asks a performer to be drawn as `costume` says. Answered with [`Performed`] once it is.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.perform")]
pub struct Perform {
    pub costume: Costume,
}

/// What a performer is drawn from: a character or static prop for an entity, and a terrain for the ground.
#[derive(Debug, Clone, PartialEq, Bound)]
pub enum Costume {
    Character(Box<crate::Character>),
    Prop(Box<crate::Prop>),
    Ground { terrain: Bytes, materials: Vec<Material> },
}

/// What [`Perform`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.performed")]
pub enum Performed {
    Drawn,
    Refused(CharacterRefused),
}

/// Asks a performer to place all it draws in the frame of `screen` too, while it is drawn where it was. Answered with
/// [`Restaged`] once it is placed, and followed by a [`Cue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.restage")]
pub struct Restage {
    pub screen: Screen,
}

/// What [`Restage`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.restaged")]
pub enum Restaged {
    Ready,
    /// The renderer refused it a placement, and it stays where it was.
    Refused,
}

/// Tells a performer what becomes of its last [`Restage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.cue")]
pub enum Cue {
    /// It is drawn in the new frame, from the `Tick` this is on the chain of.
    Swap,
    /// The new frame is given up, and it stays where it was.
    Strike,
}

/// Tells a performer that its entity left, or that its stage closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.exit")]
pub struct Exit;

/// Asks the hit performer to enrich a GPU depth+census pick with semantic part, bone, or ground-cell detail.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.enrich_pick")]
pub struct EnrichPick {
    pub world_position_meters: Vec3,
    pub distance_meters: f32,
    pub material: MaterialId,
}

/// Told to every performer at each `Tick`: how much of the stage's time passed, which is none while it is paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.advance")]
pub struct Advance {
    pub delta_nanos: u64,
}

/// Told to the stage at each `Tick`: where an entity is, for the key light's shadow to cover, and its soles, for the
/// ground to darken beneath.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.render.footprint")]
pub struct Footprint {
    pub entity: EntityId,
    pub bounds: Aabb,
    pub soles: Vec<Contact>,
}

/// Told to the stage in the turn that swaps the ground in.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "ichor.render.ground_laid")]
pub struct GroundLaid {
    pub terrain: Bytes,
}

/// Which fitting a bake was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.measuring")]
pub struct Measuring {
    number: u64,
}

/// Which fitting, or which move to another frame, a bundle was asked of the renderer for, and the piece each of its
/// steps makes, in their order.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.sewing")]
pub struct Sewing {
    number: u64,
    pieces: Vec<Piece>,
}

/// One thing an entity is drawn from. A part is a place among the baked form's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Piece {
    Entity,
    Palette,
    Rows,
    Mesh(u32),
    Deltas(u32),
    Shown(u32),
    /// The indirect records of a part with several levels.
    Records(u32),
    Placement(u32),
    /// What casts of a part with several levels: it is drawn coarser than what is seen.
    Casting(u32),
}

/// Draws one entity, or the ground: it holds its meshes, its materials, its pose, and its rig, which it steps at each
/// `Advance`. It closes as it is told to exit, or once its stage has ended without telling it.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "ichor.render.performer")]
pub struct Performer {
    #[upgrade(required)]
    role: Role,
    #[upgrade(required)]
    studio: Studio,
    #[upgrade(required)]
    baker: ProtocolRef<Baking>,
    #[upgrade(required)]
    underfoot: Underfoot,
    #[upgrade(required)]
    vantage: Vantage,
    /// What it was last told to do, held until the next.
    #[upgrade(required)]
    intent: Intent,
    /// What of the time that has passed was too short for a step.
    #[upgrade(required)]
    spare_nanos: u64,
    #[upgrade(required)]
    act: Act,
    #[upgrade(required)]
    next: Next,
    #[upgrade(required)]
    hanging: Hanging,
    /// The number of the next fitting, or of the next move to another frame.
    #[upgrade(required)]
    fittings: u64,
}

#[actor(parent = Stage, key = u64, depends(Renderer))]
impl Performer {
    fn begin(config: PerformerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self::handle_begin(&config, turn))
    }

    #[request]
    fn perform(&mut self, perform: Perform, turn: &mut Turn<'_, Self>) -> Result<Reply<Performed>, Fault> {
        self.handle_perform(perform, turn)
    }

    #[request]
    fn restyle(&mut self, change: SlotChange, turn: &mut Turn<'_, Self>) -> Result<Reply<Restyled>, Fault> {
        Ok(Reply::Now(self.handle_restyle(change, turn)?))
    }

    #[tell]
    fn advance(&mut self, advance: Advance, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_advance(advance, turn)
    }

    #[tell]
    fn direct(&mut self, intent: Intent) -> Result<(), Fault> {
        self.handle_direct(intent);

        Ok(())
    }

    #[tell]
    fn floor(&mut self, floor: Floor, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_floor(&floor, turn)
    }

    #[tell]
    fn vantage(&mut self, vantage: Vantage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_vantage(vantage, turn)
    }

    #[request]
    fn restage(&mut self, restage: Restage, turn: &mut Turn<'_, Self>) -> Result<Reply<Restaged>, Fault> {
        self.handle_restage(restage, turn)
    }

    #[tell]
    fn cue(&mut self, cue: Cue, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_cue(cue, turn)
    }

    #[tell]
    fn set_baker(&mut self, set: SetBaker) -> Result<(), Fault> {
        self.baker = set.baker;

        Ok(())
    }

    #[tell]
    fn exit(&mut self, _: Exit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    /// The stage ended, as nobody else is watched.
    #[ended]
    fn ended(&mut self, _: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[answer]
    fn baked(&mut self, mail: (Answered<Baked>, Measuring), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_baked(mail, turn)
    }

    #[request]
    fn enrich_pick(&mut self, enrich: EnrichPick) -> Result<Reply<Picked>, Fault> {
        Ok(Reply::Now(self.handle_enrich_pick(enrich)))
    }

    #[request]
    fn describe_entry(&mut self, describe: DescribeEntry) -> Result<Reply<EntryDescribed>, Fault> {
        Ok(Reply::Now(self.handle_describe_entry(describe)))
    }

    #[answer]
    fn bundled(&mut self, mail: (Answered<Bundled>, Sewing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_bundled(mail, turn)
    }
}
