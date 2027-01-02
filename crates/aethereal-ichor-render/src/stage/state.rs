//! What the stage keeps from one turn to the next, which has one layout in every build (ADR-0006).

use super::Fixture;
use super::target::{Output, Screen};
use crate::mood::Palette;
use crate::performer::{Floor, Footprint};
use crate::pick::Picked;
use crate::{
    Direct, Enter, Entered, EntityId, EntityLights, Grounded, Leave, Left, Look, Mount, Performer, Replace, Replaced,
    Restyle, Restyled, SetGround, Shared, StorybookMood,
};
use aethereal_actor::{ActorRef, Held, ProtocolRef};
use aethereal_data::{Bound, Plain};
use aethereal_ichor_mesh::Baking;
use aethereal_ichor_rig::{Air, Wake, Wind};
use aethereal_math::{Mat4, Vec2, Vec3};
use aethereal_render::effect::MadeEffect;
use aethereal_render::frame::Size;
use aethereal_render::program::ProgramId;
use aethereal_render::shape::ColourFormat;
use aethereal_render::storage::StorageId;
use aethereal_render::uniforms::UniformsId;

/// Whether the stage's frames are made.
#[derive(Bound)]
pub enum Act {
    /// They are asked for, and what was asked of the stage waits in its order.
    Making { rigging: Rigging, orders: Vec<Order> },
    /// They stand, and so do performers.
    Standing(Box<Company>),
    /// The renderer refused one, as the log says, and nothing is ever drawn.
    Dark,
}

/// What was asked of a stage whose frames are not made.
#[derive(Bound)]
pub enum Order {
    Enter(Enter, Held<Entered>),
    Replace(Replace, Held<Replaced>),
    Restyle(Box<Restyle>, Held<Restyled>),
    Leave(Leave, Held<Left>),
    Ground(SetGround, Held<Grounded>),
    Share(Held<Shared>),
    Output(Held<Output>),
    Resize(Size, Held<Output>),
    Direct(Direct),
}

/// The performers, and what is owed for them.
#[derive(Bound)]
pub struct Company {
    pub studio: Studio,
    pub baker: ProtocolRef<Baking>,
    /// What the main frame is made of, to make it again at another size.
    pub rigging: Rigging,
    pub resizing: Resizing,
    pub floor: Floor,
    pub ground: Laying,
    pub entities: Vec<Standing>,
    pub owed: Vec<Owed>,
    /// Logical target indices for GPU texture-first picking on the active main frame.
    pub pick_targets: PickTargets,
    /// In-flight `Pick` requests awaiting `ReadFrameTarget` and performer enrichment.
    pub picks: Vec<PendingPick>,
    /// In-flight [`Restyle`] requests awaiting performer completion.
    pub restyling: Vec<PendingRestyle>,
    /// The key of the next performer, and the number of the next thing asked of one.
    pub next_key: u64,
    pub next_number: u64,
}

/// Logical target indices of the `Census` (`Uint`) and `near` (`Depth32`) targets in the main frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
pub struct PickTargets {
    pub census: u32,
    pub near: u32,
}

/// One in-flight [`Restyle`] awaiting its performer's zero-bake reply.
#[derive(Bound)]
pub struct PendingRestyle {
    pub id: u64,
    pub held: Held<Restyled>,
}

/// One in-flight [`Pick`](crate::Pick) awaiting GPU target readbacks and performer enrichment.
#[derive(Bound)]
pub struct PendingPick {
    pub id: u64,
    pub held: Held<Picked>,
    pub pixel_uv: Vec2,
    pub inverse_view_projection: Mat4,
    pub eye_meters: Vec3,
    pub phase: PickPhase,
}

/// Progress of a [`PendingPick`] across its two target readbacks and performer enrichment.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum PickPhase {
    /// Waiting for both `Census` and `near` depth readbacks.
    ReadingBoth,
    /// `Census` arrived; waiting for `near` depth.
    HaveCensus { word: u32 },
    /// `near` depth arrived; waiting for `Census`.
    HaveDepth { depth_ndc: f32 },
    /// Both GPU readbacks arrived; waiting for the hit performer's `EnrichPick` answer.
    Enriching,
}

/// Whether the main frame is being made at another size.
#[derive(Bound)]
pub enum Resizing {
    Settled,
    Moving(Box<Rebuild>),
}

/// The main frame at another size, beside the one that is drawn.
#[derive(Bound)]
pub struct Rebuild {
    pub size: Size,
    pub askers: Vec<Held<Output>>,
    pub step: Step,
    pub next: Wanted,
}

/// How far the new main frame has come.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Step {
    /// The renderer was asked for it.
    Framing,
    /// It is made, and the performers `awaited`, by their keys, have yet to place what they draw in it. With none it
    /// waits for a `Tick` to be swapped in at.
    Hanging { screen: Screen, round: u64, awaited: Vec<u64> },
}

/// The size asked for since.
#[derive(Bound)]
pub enum Wanted {
    Nothing,
    Size { size: Size, askers: Vec<Held<Output>> },
}

/// Whether the ground has a performer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
pub enum Laying {
    Bare,
    Laid(ActorRef<Performer>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
pub struct Standing {
    pub entity: EntityId,
    pub key: u64,
    pub performer: ActorRef<Performer>,
    pub is_drawn: bool,
}

/// An answer owed for the performance `number`, asked of the performer `key`.
#[derive(Bound)]
pub struct Owed {
    pub number: u64,
    pub key: u64,
    pub to: Asker,
}

#[derive(Bound)]
pub enum Asker {
    Enter(EntityId, Held<Entered>),
    Replace(EntityId, Held<Replaced>),
    Ground(Held<Grounded>),
}

/// How the stage's time goes beside the engine's.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Clock {
    pub scale: f32,
    /// What of a nanosecond has passed and was not told.
    pub part_nanos: f64,
    /// What steps were asked for since the last `Tick`.
    pub owed_nanos: u64,
}

/// Whether the stage is seen, as it was last told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Showing {
    Shown,
    /// Nothing passes on it and nothing is drawn.
    Suspended,
}

/// Whether the stage's offscreen frames run every render cycle or rest until something changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Gating {
    /// Frames run every `Render` on the renderer.
    Running,
    /// Something changed while the stage's clock is stopped, to be prepared and drawn once.
    Dirty,
    /// The latest state was prepared and armed for one draw; nothing has changed since.
    Still,
}

/// The mood, the camera, and who stands where.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Scene {
    pub mood: Turning,
    pub mount: Mount,
    pub look: Look,
    pub width: u32,
    pub height: u32,
    pub lights: Vec<EntityLights>,
    pub footprints: Vec<Footprint>,
    pub air: Air,
    /// The wind the air is turning to.
    pub wind: Wind,
    /// One for each footprint.
    pub wakes: Vec<Trail>,
}

/// What an entity stirs as it goes.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Trail {
    pub entity: EntityId,
    pub wake: Wake,
}

/// The mood, and the way to it from the last.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Turning {
    pub from: Palette,
    pub to: StorybookMood,
    pub since_nanos: u64,
    pub over_nanos: u64,
}

/// What a performer draws into and with: the stage's, and all but its screen the same for as long as the stage stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Studio {
    pub screen: Screen,
    pub scene: UniformsId,
    pub lights: StorageId,
    pub air: UniformsId,
    pub casts_program: ProgramId,
    pub census_program: ProgramId,
    pub census_sheets_program: ProgramId,
    pub surfaces_program: ProgramId,
    pub surfaces_sheets_program: ProgramId,
    pub veils_program: ProgramId,
    /// Whether the format of what it ends on leaves the encoding as sRGB to the shader.
    pub encodes: bool,
}

/// One fixture the renderer made.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Made {
    Uniforms(UniformsId),
    Storage(StorageId),
    Format(ColourFormat),
    Effect(MadeEffect),
    Program(ProgramId),
}

/// The fixtures made so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub struct Rigging {
    pub made: Vec<(Fixture, Made)>,
    pub pick_targets: PickTargets,
}
