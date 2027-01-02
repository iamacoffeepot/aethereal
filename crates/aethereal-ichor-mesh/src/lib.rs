//! A character's solids and ribbons, and the ground, baked into skinned meshes (ICDR-0001, ICDR-0002).
//!
//! [`FormBake`] makes the meshes of a `Form` and [`GroundBake`] that of a `Terrain`, each a slab at a time and naming
//! no actor, so a test or a tool calls them directly. [`SculptRead`] reads a finished [`Sculpt`] from its file in the
//! same way, and [`SculptBake`] lays it out as a form's meshes are. [`Extraction`] is the surface of any one `Field`. [`Baker`] runs them
//! for whoever asks it, each on a blocking child of its own (ADR-0072), as a root or as a child of the actor it bakes for.
//!
//! The same document and detail make the same bytes on every host. Everything is `f32` arithmetic, `libm`, and
//! integers, and every order is that of the cells.
//!
//! All of it runs in a guest too. The `host` feature adds only the `Bootstrap` that lists [`Baker`] as a root.

#![forbid(unsafe_code)]
#![expect(clippy::suboptimal_flops, reason = "`mul_add` rounds as the host does, and a bake has one set of bytes")]

mod baked;
mod baker;
mod coat;
mod detail;
mod form_bake;
mod grain;
mod ground;
mod order;
mod pack;
mod part;
mod place;
mod ribbon;
mod sculpt;
mod solid;
mod work;

pub use baked::{
    BakeRefused, Baked, BakedForm, BakedLevel, BakedPart, Delta, Layer, MOST_DROPPED_WEIGHT, Morphs, PartLabel,
    RestVertex, Span,
};
pub use baker::{
    Bake, BakeCache, BakeGround, BakeKey, BakeWorker, Baker, BakerConfig, BakerDaemon, BakerDaemonConfig, Baking,
    Close, DEFAULT_CACHE_BYTES, DetailKey, Pace,
};
pub use detail::Detail;
pub use form_bake::FormBake;
pub use ground::GroundBake;
pub use pack::{pack_direction, unpack_direction};
pub use part::MeshPart;
pub use sculpt::{
    Fitted, Level, Moved, NO_FLOW, Piece, Run, Sculpt, SculptBake, SculptContents, SculptPart, SculptRead,
    SculptRefused, SculptVertex,
};
pub use solid::{Extraction, SolidMesh};
pub use work::Progress;
