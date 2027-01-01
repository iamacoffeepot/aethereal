# ICDR-0001: Four crates, and the types that cross between them

- **Status:** Proposed
- **Date:** 2026-12-25

## Context

Ichor draws characters that are authored as signed distance fields, baked once into skinned meshes, moved by a deterministic rig, and shaded as watercolour and pencil. This record fixes the four Ichor engine crates, what each crate owns, which may depend on which, and the types and traits that cross between them, so the crates can be built one at a time against seams that do not move. How each crate works inside is left to records of its own.

What the engine already decides, and what follows from it here:

- **A kind cannot contain itself** (ADR-0003, ADR-0004: `Schema`, and `Box<T>`, which has `T`'s shape). An SDF written as a tree of boxed nodes is therefore not plain data, and cannot be mail, saved, or tuned.
- **Mail is small, and large bytes are blobs** (ADR-0014, ADR-0042: `Bytes`). An engine's blobs share a budget, 64 MiB unless its host says otherwise (`EngineSettings::blob_bytes`).
- **Nothing blocks, spawns a thread, or reads a clock** (ADR-0001). Long work is a blocking actor's turn (ADR-0072: `#[actor(blocking)]`). A native host runs that turn on its crew. **A browser runs it inline between steps** (`InlineBlocking`), so there a long turn holds up the page.
- **A pass draws into one colour target** (ADR-0025). A G-buffer of several targets, and blended transparency that needs two, cannot be written.
- **An effect reads at most four targets** (`aethereal_render::effect::Reads`).
- **A cleared colour target begins as opaque black**, its alpha at one (ADR-0025: `Load::Clear`), and `Blend::Additive` adds alpha as it adds colour.
- **A frame may end on a texture, and only in a format WebGPU filters** (ADR-0025: `TextureFormat`), so never in depth.
- **Only a resource's maker may write it** (ADR-0023: `WriteStorage`), and a list calls only its sender's direct children (ADR-0055: `Entry::Call`).
- **A window's frame is drawn from the program's root list, and a texture frame from its maker's list alone** (ADR-0055). A placement another root joins to a texture frame is made, and never drawn.
- **A parent never uses a child's key twice**, even once the child has ended (ADR-0008).
- **The math types are `f32`, `no_std`, and take `sqrt` and the trigonometric functions from `libm`** (ADR-0005), which returns the same bits on every host.

What early lookdev on SDF characters and creatures found: materials coded as a fixed list ran out and collided, one opaque pass punched holes through translucent wings, cloth faked as solid shells stair-stepped at its hem, glowing eyes lit nothing around them, and constants written for one character had to be patched for each other one.

## Decision

**A character is a plain document, a `Form`. One crate describes it, one bakes it, one moves it, and one draws it. Each crate depends only on those before it, the baker and the rig never depend on each other, and only the renderer crate names `aethereal-render`.**

| Crate | `no_std` | Depends on (Ichor) | Depends on (engine) | Owns |
|---|---|---|---|---|
| `aethereal-ichor-sdf` | yes | none | `data`, `math` | the documents `Form` and `Terrain`, the ids, `Skeleton`, `Field`, `FormField`, `Heights` |
| `aethereal-ichor-mesh` | no | `sdf` | `data`, `math`, `actor` | extraction, `RestVertex`, `Baker` and its blocking `BakeWorker` |
| `aethereal-ichor-rig` | yes | `sdf` | `data`, `math` | `RigSpec`, `Rig`, `DualQuat`, `Ground`, the fixed step |
| `aethereal-ichor-render` | no | `sdf`, `mesh`, `rig` | `data`, `math`, `actor`, `render`, `window` | material rows, moods, passes, WESL, `Stage` and `Performer` |

Every crate has `#![forbid(unsafe_code)]` and builds for `wasm32-unknown-unknown` as a host. A crate enters the workspace with the change that implements it (ADR-0001), so this record adds none. `sdf` and `rig` use `alloc` and no feature that turns `std` on, so a guest links them as they are.

**`Stage`, `Performer`, `Baker`, and `BakeWorker` run in a guest on `wasm32` as they do natively.** They hold ids, references, and plain state, and draw by mail to `Renderer`, so nothing in them is a host's. The default `host` feature of `mesh` and `render` adds only what makes them roots of a native or a browser's program: `impl Bootstrap`, with the substrate it is written against, the shader package that dressing links, and the desk the tests draw at. So a project that Bloomery builds as a `.bloom`, or a library pack loaded into one, stands up its own stage and baker, and `aethereal-chassis-bloomery` holds no Ichor code.

- **A guest lists every actor it runs:** `guest!(Mine, Stage, Performer, Baker, BakeWorker)`. One it leaves out is looked for among the host's own, and its spawn is refused.
- **Each of them says how it is upgraded** (ADR-0054), as every actor a guest lists has to: its state is `#[upgrade(required)]`, and a bake under way is `#[upgrade(reset)]`.
- **What a worker keeps between two slabs is `Ephemeral`, and not a resource**, which no guest can keep (ADR-0010). It is written as nothing, so a worker that is moved begins its bake again from the document that comes with every slab.
- **The programs are linked by the build script into WGSL text, for every target.** It takes `aethereal_render::shaders::PACKAGE` by that crate's feature `shaders`, which brings no GPU, and a guest links neither `wesl` nor `wesl-core`.

A distance is in metres and says so in its name, an angle is in radians, and space is ADR-0005's. A character stands at the origin of its rest space, facing `+Z`, toward the viewer.

### `aethereal-ichor-sdf`

```rust
use aethereal_data::{Key, Plain, Str};
use aethereal_math::{Aabb, Quat, Vec2, Vec3};
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct BoneId(pub u16);         // its place in `Skeleton::bones`
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct MaterialId(pub u16);     // its place among the form's own materials
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct NodeId(pub u32);         // its place in `Form::nodes`
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct ExpressionId(pub u16);   // its place in `Form::expressions`

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct RigidPose { pub rotation: Quat, pub translation: Vec3 }   // turned, then moved
impl RigidPose {
    pub fn normalize(self) -> Self { .. }            // its rotation at length one, as the next two need it
    pub fn apply(self, point: Vec3) -> Vec3 { .. }
    pub fn undo(self, point: Vec3) -> Vec3 { .. }
}

#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Skeleton { pub bones: Vec<Bone> }
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Bone { pub name: Str, pub parent: Parent, pub rest: RigidPose }   // `rest` is in rest space
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Parent { Root, Bone(BoneId) }   // a parent comes before its child

#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.sdf.form")]
pub struct Form {
    pub skeleton: Skeleton,
    pub materials: u16,                  // how many materials its ids name
    pub nodes: Vec<SdfNode>,
    pub solids: Vec<Solid>,              // each meshed as a closed surface of its own
    pub ribbons: Vec<Ribbon>,
    pub expressions: Vec<Expression>,
    pub glows: Vec<Glow>,
}
impl Form {
    /// The first thing wrong with any part of it, asked before anything is made from it.
    pub fn check(&self) -> Result<(), FormRefused> { .. }
}

/// A node that is meshed, and how many of a bake's halvings it does without: a sleeve needs no cell as fine as an eye's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Solid { pub node: NodeId, pub spared: u8 }

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum SdfNode {
    Shape { shape: Shape, paint: Paint, bone: BoneId },
    Join { left: NodeId, right: NodeId, blend_meters: f32 },
    Carve { from: NodeId, cutter: NodeId, blend_meters: f32 },
    Clay { base: NodeId, stroke: Stroke },
}

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Shape {
    RoundCone { from: Vec3, to: Vec3, from_radius_meters: f32, to_radius_meters: f32 },
    Ellipsoid { at: RigidPose, radii_meters: Vec3 },
    RoundBox { at: RigidPose, half_extents_meters: Vec3, round_meters: f32 },
    HalfSpace { point: Vec3, normal: Vec3 },
}

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Stroke {
    Strip { from: Vec3, to: Vec3, width_meters: f32, height_meters: f32, sharpness: f32 },
    Crease { from: Vec3, to: Vec3, width_meters: f32, depth_meters: f32 },
    Hollow { center: Vec3, radii_meters: Vec3, depth_meters: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Paint {
    pub material: MaterialId,
    pub pigment: [u8; 4],   // sRGB and how much of it lies over the material's own
    pub ink: f32,           // authored outline, none at 0, heaviest at 1
}

#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Ribbon { pub spine: Vec<Station>, pub section: Section, pub paint: Paint, pub surface: Surface }
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Station { pub at: Vec3, pub outward: Vec3, pub scale: f32, pub bone: BoneId }
#[derive(Debug, Clone, PartialEq, Plain)]
pub enum Section {
    Lock { half_width_meters: f32, half_thickness_meters: f32, ridges: u8, ridge_depth: f32 },   // closed
    Sheet { profile_meters: Vec<Vec2> },                                                          // open
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Surface { Opaque, Veil }   // `Veil` is blended

#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Expression { pub name: Str, pub changes: Vec<NodeChange> }
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct NodeChange { pub node: NodeId, pub to: SdfNode }

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Glow { pub bone: BoneId, pub at: Vec3, pub colour: Vec3, pub reach_meters: f32 }

/// The ground, as heights on a square grid: one at each corner of its cells, row by row along `+Z`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.sdf.terrain")]
pub struct Terrain {
    pub corner: Vec3,                // where the first height stands, and what the heights are above
    pub cell_meters: f32,
    pub columns: u32,                // heights in a row, along `+X`
    pub heights_meters: Vec<f32>,
    pub materials: u16,              // how many materials its paints name
    pub paints: Vec<Paint>,          // one for each cell
}

/// A terrain, checked: the one place that says which two triangles a cell is cut into.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Heights { .. }
impl Heights {
    pub fn new(terrain: &Terrain) -> Result<Self, TerrainRefused> { .. }
    pub fn facet(&self, at: Vec3) -> Facet { .. }   // the triangle straight above or below `at`
    pub fn cell(&self, column: u32, row: u32) -> Option<Cell> { .. }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell { pub triangles: [[Vec3; 3]; 2], pub paint: Paint }   // counter-clockwise from above, as a facet is
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Facet { Outside, On { corners: [Vec3; 3], paint: Paint } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum TerrainRefused {
    Cell,                                   // a cell's size, or the place of the first corner or the last, out of range, or a cell too small so far out
    Heights { given: u32, columns: u32 },   // not whole rows, or under two rows or two columns
    Paints { given: u32, cells: u32 },
    Number { height: u32 },
    Paint { cell: u32 },                    // an ink not from 0 to 1
    Material { material: MaterialId },
}

/// What a surface can be extracted from.
pub trait Field: Sized {
    type Scratch: Default;
    fn distance(&self, at: Vec3, scratch: &mut Self::Scratch) -> f32;
    fn sample(&self, at: Vec3, scratch: &mut Self::Scratch) -> Sample;
    fn within(&self, region: Aabb, scratch: &mut Self::Scratch) -> Self;   // equal to the last bit within `region`
    fn is_alike(&self, other: &Self) -> bool;                              // made of the same: every distance is equal
    fn bounds(&self) -> Aabb;       // holds all of `distance < 0`
    fn steepness(&self) -> f32;     // the most `distance` changes over a metre, at least 1
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample { pub distance: f32, pub influences: Influences, pub paint: Paint }

pub const MOST_INFLUENCES: usize = 8;
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Influences { .. }        // each bone once, heaviest first
impl Influences {
    pub fn gather(shares: &mut [(BoneId, f32)]) -> Self { .. }   // sums each bone's shares, then keeps the heaviest
    pub fn bones(&self) -> &[(BoneId, f32)] { .. }
    pub fn rest(&self) -> f32 { .. }   // the weight that found no place, which with the bones' sums to 1
}

/// One solid of a form, checked and ready to evaluate: the only way from a `Form` to a `Field`.
pub struct FormField { .. }
impl FormField {
    pub fn new(form: &Form, solid: NodeId) -> Result<Self, FormRefused> { .. }
    pub fn expressing(form: &Form, solid: NodeId, expression: ExpressionId) -> Result<Self, FormRefused> { .. }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum FormRefused {
    Forward { node: NodeId },           // names a node that is not before it
    Orphan { bone: BoneId },            // its parent is not before it
    Named { bone: BoneId },             // an earlier bone has its name
    Expressed { expression: ExpressionId }, // an earlier expression has its name
    Bone { bone: BoneId },              // named, and not there, as are the next three
    Material { material: MaterialId },
    Node { node: NodeId },
    Expression { expression: ExpressionId },
    Rest { bone: BoneId },              // a bad number in its rest pose
    Number { node: NodeId },            // a bad number in a node or its paint, or in what an expression puts there
    Ribbon { ribbon: u32 },             // under two stations, no direction or an `outward` along it, an empty section, or a bad number
    Glow { glow: u32 },                 // a bad number, by its place in `Form::glows`
    Unbounded { node: NodeId },         // a solid that reaches forever
    TooMany { part: Part, given: u32 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Part { Bones, Nodes, Expressions }   // 65536, `MOST_NODES`, and 65536

pub const MOST_NODES: usize = 1 << 14;
pub const MOST_METERS: f32 = 4096.0;                // of a coordinate or a length
pub const LEAST_METERS: f32 = 1.0 / 1_048_576.0;    // of a length that must be above zero
pub const MOST_SHARPNESS: f32 = 64.0;
pub const MOST_GLOW: f32 = 64.0;
```

- **The nodes are a flat list, and a node names only nodes before it.** That makes the document plain data, rules out a cycle, and lets a field be evaluated in one forward pass over the list with no recursion and no depth to cap. A node named twice is shared.
- **A bone's weight is the blend's own derivative.** `Join` is the cubic smooth minimum: with `h = max(k - |a - b|, 0) / k`, the distance is `min(a, b) - h³k/6`, the farther side's share is `h²/2`, and the nearer side's is the rest. Those shares are exactly the partial derivatives of the distance by `a` and by `b`, so they sum to one, the chain rule carries them through nested joins, and no weight is ever painted or solved for.
- **A blend of 0 is a hard edge, and is allowed.** It is evaluated as the plain `min(a, b)`, the nearer side's share 1 and `left`'s on a tie, and `h`, which would be 0/0, is never worked out. A pair of glasses on a face wants it. Its weight steps, so the C¹ oracle is asked only of blends above zero. A blend below zero or not finite is refused (`Number`), as is a radius, extent, or width not above zero. `round_meters`, a stroke's height or depth, and a cone's one tip may be 0.
- **Every number in a document is checked, and a bad one is refused at its place, never mended.** `Form::check` and `Heights::new` are the two checks. `FormField::new`, the baker, and `Rig::new` ask the first of the whole form, so a fault in a part that one of them does not read is found all the same. A bad number is one not finite, a direction or a rotation of no length, or one out of its range:
  - **A coordinate or a length is within `MOST_METERS`, and one that must be above zero is at least `LEAST_METERS`.** Finite is not enough: the square of a radius of `1e30` is not finite, and the square of one of `1e-30` is 0. Within these no evaluation overflows or divides by nothing.
  - **A terrain's cell is at least 1/65536 of how far its ground reaches from the origin along `X` or `Z`.** An `f32` there has at least 128 places across such a cell. In one much smaller the corners round to one place, and a triangle's normal, by which a foot is set and the ground is lit, has no length. Ground out to `MOST_METERS` so has cells of at least 62.5 mm, and ground within 100 m may have cells of 1.6 mm.
  - An ink is from 0 to 1. One outside it is `Number` for a node's paint, `Ribbon` for a ribbon's, and `TerrainRefused::Paint` for a cell's.
  - A glow's reach is above 0, and each channel of its colour is from 0 to 64 (`Glow`). A glow is written to a buffer that every medium reads, so one that is not a number would spoil all that its light falls on, whoever wrote that.
  - A station's scale is not below 0, a sharpness is from 0 to 64, and a ridge's depth is from 0 to 1, a part of the way to the lock's middle. A box's rounding is taken from within its extents, so it is at most the least of them. Two neighbouring stations, or points of a profile, at one place give no direction to sweep along, and are refused, as is a spine that doubles straight back and an `outward` along its spine, below. The sizes and blends are as above.
- **No weight is lost in silence.** `Influences` holds the eight heaviest bones, and the weight of any others is its `rest`, which the baker counts as dropped, below. A sample hands weight back from the solid to its shapes, and sums each bone over the whole form before any is let go, so a bone that comes in many light shares is counted whole.
- **The cubic is not a matter of taste.** The quadratic smooth minimum, `min(a, b) - h²k/4`, gives a share of `h/2`, whose slope jumps where the band begins. Sampled ever finer, that jump stays at 0.5 for each band's width, and the cubic's goes to zero with the step. Ichor requires a C¹ gradient, which the quadratic cannot give. A blend tuned with the quadratic keeps its depth at the middle of the band with `k` multiplied by 1.5.
- **A carve and a stroke keep the base's bones and paint.** A cutter shapes a surface and never pulls it. The paint of a join is its heavier side's material, and its pigment and ink are mixed by share. A pigment is weighed by its cover as well, so a stain that ends on bare material thins there and does not darken.
- **A stroke acts within its width or radii, and comes to nothing there with no step in its slope.** A strip is `(1 - r²)` to the power of 2 and its sharpness, and a hollow is `(1 - r²)²`. A crease is `(1 - r)²`, a V, whose slope jumps at its floor: a join that blends across one has weights whose slope jumps there too. So a crease is laid on what was joined, and not on what is yet to be.
- **An ellipsoid's distance is the true one**, sought by Newton's method until a step gains nothing, in at most 32. Most points need a few. One beside the rim of a thin disc, all but in its middle plane, needs some twenty, and a search cut short there calls the outside inside. The usual closed form has a slope that grows with the square of the ratio of its radii, and no one value at its centre, so `steepness` could not be told for it, nor would a blend beside it have the width it was given.
- **A lock of hair and a sheet of cloth are one primitive, a ribbon.** A `Lock` is a closed tube. A `Sheet` sweeps an open profile, is one surface with two sides, and frays by its stations' `scale`: a tatter, a wing, a cape. Its weights run from one station's bone to the next along the spine by a smooth step.
- **A ribbon's spine is the centripetal Catmull–Rom curve through its stations**, the one `aethereal-math` has in a plane, since the uniform one loops where stations bunch up. Its direction at a station is that of the sum of the two unit directions there, from the station before and on to the one after, and at an end that of the one it has. So a spine that doubles straight back has none, however far back it goes, and is refused, as is an `outward` along the spine, which leaves the section no side to face. The sum of the two unit directions, and the cross product of the unit `outward` and the spine's, are each at least 1/1024 long. That is asked at the stations. Between two, the sweep must answer for an `outward` that turns through the curve's direction.
- **A material id is the form's own.** Two characters both have a material 0, and each is drawn with its own rows, so forms written apart cannot collide and no list of materials is shared.
- **An expression replaces nodes and adds none**, so it bakes to moves of the neutral's vertices.
- **The ground is a document too, `Terrain`, and `Heights` is the one reading of it.** The mesh that is drawn and the feet that stand on it both ask `Heights` which triangles a cell has, so what is seen and what is stood on are one surface, and not a curve and its approximation. A cell is cut between the two opposite corners whose heights are nearer each other. It holds one height at a place: a stair is steep cells, and a bridge or the floor of a cave is left for later.
- **A solid's box does not grow with its joins.** A blend lowers a distance only where both sides are within its width, and by at most a sixth of it, so a join adds only what is near both its sides' boxes. A sixth added all around at each join would give a figure of a hundred joins a box several times its breadth.
- **`Field` is a trait because it has several implementors:** a form's solid, and the plain fields the extractor's tests are checked against.

### `aethereal-ichor-mesh`

```rust
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Digest, Plain};
use aethereal_ichor_sdf::{BoneId, ExpressionId, FormRefused, TerrainRefused};
use aethereal_math::{Aabb, Vec3};

/// One vertex in rest space: 56 bytes, little-endian, with no padding.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct RestVertex {
    pub position: Vec3,
    pub normal: u32,          // each direction octahedral, two signed 16-bit fractions
    pub mass_normal: u32,     // of the broad form beneath, which washes are shaded by
    pub flow: u32,            // along the hair, the weave, or the grain
    pub bones: [u16; 4],
    pub weights: [u16; 4],    // of 65535, which they sum to exactly
    pub material: u16,        // the same at all three corners of a triangle
    pub crest: u8,            // how far its surface bulges
    pub cover: u8,            // how much of the material's own colour `paint` lies over
    pub paint: [u8; 4],       // its colour in Oklab, and how open to the sky it is
    pub line: [u8; 4],        // how thick its ink is, and the ink's colour in Oklab
    pub wash: [u8; 4],        // how far shade gathers, how far it is painted over, and across and along a ribbon
}

/// One vertex's move under an expression: 16 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Delta { pub position: Vec3, pub normal: u32 }

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Detail { pub cell_meters: f32, pub halvings: u8 }   // the coarsest cell, and how often it may halve: 6 times at the most

/// What `Baker` is set up with, by a program that knows its host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.baker_config")]
pub struct BakerConfig { pub pace: Pace, pub slab_cells: u32, pub cache_bytes: u64 }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Pace { Eager, EachTick }   // the next slab at once, or one slab a `Tick`

/// Asks `Baker` for the meshes of a form and of what it wears. Answered with `Baked`.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.mesh.bake")]
pub struct Bake {
    pub form: Bytes,           // a `Form`, as plain data
    pub sculpts: Vec<Bytes>,   // files of pre-baked mesh sculpts worn with the form
    pub detail: Detail,
}

/// Asks `Baker` for the ground's mesh, a cell's two triangles as `Heights` cuts them. Answered with `Baked`.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.mesh.bake_ground")]
pub struct BakeGround { pub terrain: Bytes }              // a `Terrain`, as plain data

#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.mesh.baked")]
pub enum Baked { Made(BakedForm), Refused(BakeRefused) }

#[derive(Debug, Clone, PartialEq, Bound)]
pub struct BakedForm { pub key: Digest, pub bounds: Aabb, pub parts: Vec<BakedPart> }
#[derive(Debug, Clone, PartialEq, Bound)]
pub struct BakedPart {
    pub layer: Layer,
    pub vertices: Bytes,
    pub indices: Bytes,           // of every level, one after another
    pub levels: Vec<BakedLevel>,  // the finest first, and one for what is baked from a form
    pub bone: BoneId,             // the one that moves the most of it
    pub bounds: Aabb,             // in rest space
    pub morphs: Morphs,
}
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct BakedLevel { pub error_meters: f32, pub first_index: u32, pub indices: u32 }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Layer { Solid, Sheet, Veil }   // closed; open, two-sided; two-sided and blended
#[derive(Debug, Clone, PartialEq, Bound)]
pub enum Morphs { Still, Moves { spans: Vec<Span>, deltas: Bytes } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Span { pub expression: ExpressionId, pub first_vertex: u32, pub vertices: u32, pub first_delta: u32 }

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum BakeRefused {
    Unreadable,                                       // the bytes are no `Form`, or no `Terrain`
    Form(FormRefused),
    Sculpt { sculpt: u32, why: SculptRefused },       // its place among those worn
    Terrain(TerrainRefused),
    Detail,                                           // a cell not finite and above zero, or finer than the baker cuts
    Crowded { at: Vec3, fifth: BoneId, dropped: f32 },  // all but the four heaviest sum past `MOST_DROPPED_WEIGHT`
    Unsettled { expression: ExpressionId, at: Vec3 }, // a vertex that found no place on the expression's surface
    TooLarge { bytes: u64 },                          // more than the engine's blobs have room for
    Interrupted,
}

/// All that a vertex may drop: about 0.5 mm, where the bones dropped would carry it 256 mm from where the four kept do.
pub const MOST_DROPPED_WEIGHT: f32 = 1.0 / 512.0;
```

- **Four bones a vertex, and a bake that needs more is refused.** Dropping a weight that matters makes a pop where the fourth and fifth bones trade places, which no normalisation removes. **What is tested is the sum of everything dropped**: the fifth bone to the eighth and `Influences::rest`. Tested one by one, four bones each just under the bound would drop four times it, and move the vertex 2 mm. `Crowded` says where and how much, and its author narrows a blend. At or below the bound the four kept are scaled up to one.
- **Weights are whole numbers that sum to 65535.** The three lighter are rounded and the heaviest takes what is left, so the sum is exact by construction, and as a shader decodes them it is within 1.2e-7 of one, where the oracle asks 1e-5. In bytes they would step by 1/255, about a millimetre at the end of a 256 mm lever.
- **A triangle has one material.** An id cannot be interpolated, so the baker splits the vertices along a border between two materials, at one position with one set of weights, and no crack can open.
- **Each layer is a mesh of its own**, since a placement draws a whole mesh (ADR-0023) and each layer is drawn with other fixed state. `vertices` and `indices` go into `CreateMesh` as they are.
- **Extraction is a plain function of a field, done in slabs.** The crate's core takes a `Field` and a `Detail`, advances a slab at a time, and names no actor, so tests and tools call it directly.
- **`Baker` is a root or anyone's child, and `BakeWorker` is its blocking child, one for each bake:**

  ```text
  #[protocol(Bake(answers = Baked), BakeGround(answers = Baked))]  Baking
  #[actor(parent = Anywhere, spawns(BakeWorker))]          Baker       speaks Baking, GDSF BakeCache, coalesces in-flight bakes
  #[actor(parent = Daemons, replaceable, spawns(BakeWorker))] BakerDaemon shared replaceable daemon speaking Baking + Supervised
  #[actor(blocking, parent = Anywhere, key = u64)]         BakeWorker  one slab a turn, its partial mesh its state
  ```

  The baker stands `Anywhere` (ADR-0022), so `mesh` names no actor above it, and the actor that wants the mesh lives in `render`. An actor that may stand anywhere has no path its type says, so it is asked through a reference: its bootstrap provides one to the roots after it, and whoever spawns it holds one. It holds the document and sends it with each slab it asks for, as a blocking turn reads only the blobs its own mail pins (ADR-0072: `Snapshot`). An asker has one `Bake` and one `BakeGround` at a time. When it ends, or asks for a newer one of the same kind, the baker interrupts the worker and tells it to stop.
- **A worker closes itself in the turn that hands over its last slab,** made or refused, so a baker has as many children as it has bakes under way.
- **A baker ends with what stands above it.** An actor's children outlive it unless they say otherwise (ADR-0022), so a baker watches its parent and closes as that ends, and a root, which has none, stands until it is told. `Close` tells it. Either way it interrupts every worker, answers each bake that it holds with `Refused(Interrupted)`, and closes.
- **A program states the pace of its slabs, because one rule does not fit both hosts:**
  - `Eager` asks for the next slab as the last is answered. A native host runs each on its crew, and what a blocking turn lands begins a chain of its own (ADR-0020, ADR-0072), so no frame waits for a bake.
  - `EachTick` asks for at most one slab a `Tick`, and a program in a browser is set up with it, as is a baker that a stage stands up in a host of one thread. A browser's chassis steps until the engine is idle within each animation frame (`run_until_idle`), and runs a blocking turn inline. Slabs asked for eagerly would all run in one frame, and the page would stand still for the whole bake however finely it was cut. `slab_cells` bounds what one slab adds to a frame. At 0 no bake would end, so the baker refuses that as it begins.
  - The baker handles `Tick`, so it stands only in a program whose cycle holds it (ADR-0020). A tool without one calls the extraction directly.
- **The same document bakes to the same bytes on every host.** The crate uses only `f32` arithmetic, `libm`, and integers. It calls no `mul_add` and no `f32` method of `std` that reaches a platform library, never takes an order from a hash map, and numbers vertices by cell. `BakedForm::key` is the digest of the document's bytes, the detail, and the baker's revision, so a bake can be kept and found again.

### `aethereal-ichor-rig`

```rust
use aethereal_data::{Plain, Str};
use aethereal_ichor_sdf::{BoneId, ExpressionId, Form, FormRefused, Heights, RigidPose};
use aethereal_math::{Aabb, Vec3, Vec4};
use alloc::vec::Vec;

/// 120 steps a second.
pub const STEP_NANOS: u64 = 8_333_333;

/// A rigid move as a unit dual quaternion: 32 bytes, as the shader reads it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct DualQuat { pub real: Vec4, pub dual: Vec4 }
impl DualQuat {
    pub fn from_pose(pose: RigidPose) -> Self { .. }
    /// The reference the shader is held to: each turned to the first's side, summed by weight, made unit.
    pub fn blend(moves: &[Self; 4], weights: [f32; 4]) -> Self { .. }
    pub fn point(self, at: Vec3) -> Vec3 { .. }
}

#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.rig.spec")]
pub struct RigSpec {
    pub center: BoneId,
    pub mass_kilograms: f32,      // what a push moves it by
    pub legs: Vec<Leg>,
    pub gaze: Vec<GazeJoint>,
    pub chains: Vec<Chain>,
    pub habits: Vec<Habit>,
    pub hinges: Vec<Hinge>,
    pub sways: Vec<Sway>,
}
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Leg { pub hip: BoneId, pub knee: BoneId, pub ankle: BoneId, pub ball: BoneId, pub heel: Vec3, pub toe: Vec3 }
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct GazeJoint { pub bone: BoneId, pub share: f32, pub lag_nanos: u64 }   // eyes, then head, then shoulders
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Chain { pub bones: Vec<BoneId>, pub stiffness: f32, pub damping: f32, pub radius_meters: f32 }

/// A bone that an expression turns, as an eyelid: `turn` is an axis as long as the turn is, in radians, at full weight.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Hinge { pub bone: BoneId, pub expression: ExpressionId, pub turn: Vec3 }

/// A bone that goes with a leg's stride, as an arm: each turn is an axis as long as the turn is, in radians.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Sway { pub bone: BoneId, pub leg: u16, pub ahead: Vec3, pub behind: Vec3, pub running: Vec3 }

/// What a character does unasked, played by the rig over whatever its intent weighs.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Habit {
    Breath { expression: ExpressionId, cycle_nanos: u64, depth: f32 },
    Blink { expression: ExpressionId, mean_nanos: u64, shut_nanos: u64, seed: u32 },   // no two gaps alike
}

/// What whoever inhabits the character wants of it, held until the next.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.rig.intent")]
pub struct Intent { pub velocity: Vec3, pub facing: Vec3, pub gaze: Gaze, pub expressions: Vec<Wanted> }
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Gaze { Ahead, At(Vec3) }
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Wanted { pub expression: Str, pub weight: f32 }           // by the name it has in the form
/// An expression as the rig plays it, found in the form it stands in.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Weighted { pub expression: ExpressionId, pub weight: f32 }

/// The ground a foot stands on.
pub trait Ground {
    fn under(&self, foot: Vec3) -> Footing;
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Footing { Air, On { height_meters: f32, normal: Vec3 } }
impl Ground for Heights {
    fn under(&self, foot: Vec3) -> Footing { .. }   // on its facet, and `Air` outside the grid
}

#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.rig.state")]
pub struct Rig { .. }
impl Rig {
    /// Standing at `at` as if on level ground at its height, both of its steps the same.
    pub fn new(form: &Form, spec: &RigSpec, at: RigidPose) -> Result<Self, RigRefused> { .. }
    /// The same character moved onto another form and spec, from `was`, the form it stands in now.
    pub fn refitted(&self, was: &Form, form: &Form, spec: &RigSpec) -> Result<Self, RigRefused> { .. }
    /// Moves on by exactly `STEP_NANOS`.
    pub fn step<G: Ground>(&mut self, intent: &Intent, ground: &G) { .. }
    /// Stands it on ground that has changed beneath it, in both of the steps `pose` draws between. No time passes.
    pub fn replant<G: Ground>(&mut self, ground: &G) { .. }
    /// Pushes the whole character, in newton seconds.
    pub fn push(&mut self, impulse: Vec3) { .. }
    /// Writes the pose `between` the last two steps, from 0 to 1, over `posed`.
    pub fn pose(&self, between: f32, posed: &mut Posed) { .. }
}

/// What the renderer takes of a moving character.
#[derive(Debug, Clone, PartialEq)]
pub struct Posed {                     // `Posed::EMPTY` is one to write over
    pub palette: Vec<DualQuat>,        // rest space to world space, one for each bone
    pub contacts: Vec<Contact>,        // one for each leg
    pub expressions: Vec<Weighted>,
    pub bounds: Aabb,                  // in world space
}
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Contact { pub heel: Vec3, pub toe: Vec3, pub normal: Vec3, pub load: f32 }   // `load` is 0 in the air, 1 planted

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum RigRefused {
    Form(FormRefused),
    At,                                      // where it is to stand: a number not finite, or a rotation of no length
    Bone { bone: BoneId },
    Unlinked { bone: BoneId },               // a leg's or a chain's bones do not follow one another
    Shared { bone: BoneId },                 // two legs or chains, or the center and one of them, would each move it
    Mass,                                    // not from a milligram to a million kilograms
    Number { bone: BoneId },                 // a leg's, a gaze joint's, or a chain's, by its first bone
    Expression { expression: ExpressionId }, // a habit's, that the form has not, or with a number out of range
}
```

- **The rig is stepped, never timed.** A step is always `STEP_NANOS`. Whoever owns the rig adds up the time it is told has passed, runs the whole steps it holds, and draws `between` the last two with what is left. The same calls in the same order, each intent, push, and `replant` at its step, give the same bits, whatever the frame rate. A frame runs at most eight steps and drops the rest, so a stall is not answered by a longer one.
- **What the rig is stepped with is finite, and its caller sees to it.** `Rig::new` checks the documents and where the character is to stand. An intent or a push comes many times a second from someone who waits for no answer, so whoever takes it from outside drops a bad one, as `Stage` does. A finite one may be of any size: the rig holds a velocity and a push to a bound that its own record sets. A `facing` of no length turns the character nowhere, and a weight is held between 0 and 1.
- **The rig is a value and not an actor.** `Rig` is plain, so a replay, a rollback, and a move onto new code (ADR-0054) each carry it as bytes.
- **A palette entry takes a rest position straight to the world.** The inverse of the rest pose is already in it, so a shader holds one move for each bone and no bind matrices.
- **A move is rigid, and a rig scales no bone.** A dual quaternion holds no scale. Squash, breath, and a widened pupil are expressions.
- **A bone has one mover.** One that two legs or chains, or the center and one of them, would each move is refused (`Shared`), as the last of them would win in silence.
- **What a push does is the character's own**, so a spec says what it weighs. A mass common to all would throw a wisp as far as a stag.
- **A creature is another `RigSpec`:** two legs, four, or none, and as many chains as it trails. No family of creature is named in the crate.
- **A landmark is a `RigSpec` with none of these.** A tree, an arch, or a lantern on a post stands where it was placed, and costs a step that moves nothing. A character without legs keeps the height it was given.
- **Breath and blink are the rig's, not the inhabitant's.** `habits` names the expressions they play, so a character whose `Intent` is never sent still breathes and blinks. A blink's gaps vary around `mean_nanos` by a hash of its `seed` and the count of blinks so far, so a replay blinks at the same steps and two characters do not blink together. A habit's weight and the intent's for one expression are added, and held to 1.
- **An intent names an expression, and never numbers it.** An `ExpressionId` is a place in one form's list. The inhabitant and the author of a `Replace` are different senders, so an inhabitant that sent ids would go on sending the old form's, and an edit that put one expression before another would play a smile as a blink. The rig holds its form's names and finds each `Wanted` among them, `FormRefused::Expressed` keeps a name to one expression, and a name the form lacks plays nothing. A `Habit` and `Posed` keep ids: the first is authored and checked with its form, and the second is read by the renderer that holds the same form.
- **A new form keeps the motion it finds: `Rig::refitted`.** Bones are matched by name, as a `BoneId` is only a place and an edit may move it.
  - The character's place, facing, and velocity are kept, and so is each planted foot's place on the ground, but for one that its new leg does not reach: that foot is let go, as `replant` lets go of one.
  - A matched bone keeps its turn from rest and its rate. What the new proportions change is handed to inertialization, so it eases in and does not jump.
  - A bone the old form lacked starts at rest beneath its parent, and one the new form lacks is dropped.
  - An expression keeps the weight it had, matched by name as a bone is, and what a habit that is gone was playing of it eases away.
  - A chain keeps its state only when all its bones match in order, and otherwise starts from rest: half a chain's state would start the other half with a kick.
- **A chain's first bone is not simulated.** It takes its parent's move exactly, so a hair's root cannot leave the skull however hard the chain is pushed.
- **A planted foot is held at three points of its sole: heel, ball, and toe.** The heel and toe are the `Leg`'s, and the ball's point is where the line between them passes beneath the ball's joint. The rig asks `Ground` under each. The foot hinges at the ball, so all three can meet the ground across a crease, which a rigid sole could not. On a plane that holds the whole sole, as the line between two of its points lies in it.
- **A new rig is planted, and holds two equal steps.** `Rig::new` is given no ground. It takes the ground to be level at the height of `at`, plants every foot there under its rest stance, and starts everything at rest. Whoever owns the rig calls `replant` with the real ground before the first `step` and the first `pose`. A display faster than 120 Hz can have no whole step in that first frame, and an unplanted sole 240 mm long on a slope of 20° would be drawn 44 mm off at its heel and toe. So a character with legs stands at the ground's height, whatever the height of `at`, and one without stands at `at`.
- **Ground that changes moves the feet at once, and takes no time: `Rig::replant`.** The drawn ground changes between one frame and the next, so what stands on it must too. It changes both of the steps the rig holds, because a frame is drawn between them: with only the newer one planted, a foot would be drawn part of the way up from the old ground.
  - **A planted foot stays locked.** It keeps its place seen from above, its heading, and its load. The heights under its heel, ball, and toe are asked again, and its hinge and its leg are solved from them.
  - The body goes up or down by as much as the ground beneath its centre did, and its chains go with it as one piece. None of that is velocity, so nothing leans, swings, or is eased. Where there was no ground beneath its centre, or is none now, it keeps its height.
  - The body is then let down at once as far as its planted feet need to reach the ground, within a bound that the rig's own record sets. On a slope of 20° a foot 100 mm to the side of the centre is 36 mm lower than it, further than a leg nearly straight at rest can reach. The bound is at least what a rest stance needs on that slope.
  - A planted foot with no ground under it now, or whose place its leg no longer reaches, loses its lock: its load is 0, and the next `step` finds it a new place. A foot in the air goes up or down with the body, and is lifted clear if the ground is now above it.
  - A character without legs is not moved, and neither is one whose soles already lie on the ground it is given.
- **`Ground` is a trait because it has several implementors:** `Heights`, which every foot in a scene stands on, and the flat and sloped planes the oracles are measured on. It is implemented for `Heights` here, below the renderer, so whoever steps a rig can name it.

### `aethereal-ichor-render`

```rust
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain};
use aethereal_ichor_mesh::{BakeRefused, Detail};
use aethereal_ichor_rig::{Intent, RigRefused};
use aethereal_ichor_sdf::{MaterialId, RigidPose};
use aethereal_math::Vec3;
use aethereal_render::frame::{Frame, Size};
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_render::{pass::Pass, storage::StorageId, uniforms::UniformsId};
use aethereal_window::WindowId;

/// What a surface is made of, as its author writes it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Material {
    pub medium: Medium,
    pub roughness: f32,
    pub cover: f32,               // a veil's alpha, seen face on, below 1
    pub base: Vec3,               // linear
    pub granulation: f32,         // how strongly the paper shows
    pub emission: Vec3,           // linear, and blooms by what is past 1
    pub rim: f32,                 // its share of the mood's grazing light
    pub sway_meters: f32,         // how far across the air carries the tips of its ribbons (ICDR-0007)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Medium { Skin, Iris, Hair, Cloth, Brass, Enamel, Stone, Bark, Foliage, Gloss, Ink, Glass }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.mood")]
pub enum StorybookMood { MorningAtelierPaper, GoldenRembrandt, MoonlitDream, CandlelitEmber }

/// Told to `Stage`: the mood to turn to, over so long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.set_mood")]
pub struct SetMood { pub mood: StorybookMood, pub over_nanos: u64 }

/// Told to `Stage`: the wind to turn to, which the air takes up over a few seconds (ICDR-0007).
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.set_wind")]
pub struct SetWind { pub wind: Wind }   // of the rig's crate, whose `Air` it moves

/// Told to `Stage`: how fast its time goes beside the engine's, 1 as it opens and 0 to pause it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.set_time_scale")]
pub struct SetTimeScale { pub scale: f32 }

/// Told to `Stage`: moves its time on by exactly so much at the next `Tick`, beside what its scale lets pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.step_stage")]
pub struct StepStage { pub delta_nanos: u64 }

/// Told to `Stage`: whether it is suspended, as when nobody sees its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.set_suspended")]
pub struct SetSuspended { pub suspended: bool }

/// Told to `Stage`: closes it, with its performers and the baker that it owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.close")]
pub struct Close;

/// Told to `Stage`: where the scene is seen from.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.look")]
pub struct Look { pub eye: RigidPose, pub vertical_radians: f32, pub near_meters: f32, pub far_meters: f32 }

/// One thing that stands in the scene: a character, a creature, or a landmark. 0 is the ground's and the dressing's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct EntityId(pub u16);

/// All that is authored of an entity.
#[derive(Debug, Clone, PartialEq, Bound)]
pub struct Character {
    pub form: Bytes,              // a `Form`, as plain data
    pub sculpts: Vec<Bytes>,      // files of pre-baked mesh sculpts worn with the form
    pub rig: Bytes,               // a `RigSpec`, as plain data
    pub materials: Vec<Material>, // as many as the form says
    pub detail: Detail,
}
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum CharacterRefused {
    Rig(RigRefused),
    Unreadable,                                  // the bytes are no `Form`, or no `RigSpec`
    Materials { given: u32, named: u16 },
    Material { material: MaterialId },           // a number not finite, or out of its range
    Bake(BakeRefused),
    Superseded,                                  // a newer `Replace`, or a `Leave`, came before it was drawn
    Renderer,
}

/// Asks `Stage` for a new entity, standing at `at`. Answered with `Entered` once it is drawn.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.enter")]
pub struct Enter { pub entity: EntityId, pub at: RigidPose, pub character: Character }
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.entered")]
pub enum Entered { Entered(EntityId), Taken(EntityId), Refused(CharacterRefused) }

/// Asks `Stage` to draw an entity from another form, where it stands and as it moves. Answered with `Replaced`.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.replace")]
pub struct Replace { pub entity: EntityId, pub character: Character }
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.replaced")]
pub enum Replaced { Replaced(EntityId), Absent(EntityId), Refused(CharacterRefused) }

/// Asks `Stage` to take an entity away. Answered with `Left`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.leave")]
pub struct Leave { pub entity: EntityId }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.left")]
pub enum Left { Left(EntityId), Absent(EntityId) }

/// Told to `Stage` by an entity's inhabitant, and passed on to its `Performer`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.render.direct")]
pub struct Direct { pub entity: EntityId, pub intent: Intent }

/// Asks `Stage` for the ground, in place of the last. Answered with `Grounded` as it is swapped in, drawn and stood on.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.set_ground")]
pub struct SetGround { pub terrain: Bytes, pub materials: Vec<Material> }   // a `Terrain`, as plain data
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.grounded")]
pub enum Grounded { Set, Refused(GroundRefused) }
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum GroundRefused {
    Materials { given: u32, named: u16 },
    Material { material: MaterialId },
    Bake(BakeRefused),
    Superseded,                                  // a newer `SetGround` came before it was drawn
    Renderer,
}

/// Every light one entity carries, told to `Stage` by its `Performer` in place of all it told before.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.render.entity_lights")]
pub struct EntityLights { pub entity: EntityId, pub lights: Vec<LocalLight> }
/// One light: 32 bytes, as the shader reads it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct LocalLight { pub at: Vec3, pub reach_meters: f32, pub colour: Vec3, pub flags: u32 }   // `flags` kept at zero

/// Asks `Stage` what a program of the world's own binds to be lit as the stage is. Answered with `Shared`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.share")]
pub struct Share;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.shared")]
pub enum Shared { Shared(SceneBindings), Renderer }   // `Renderer`: the renderer refused the stage its frames
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct SceneBindings {
    pub frame: Frame,             // the frame it joins
    pub scene: UniformsId,        // the camera, the mood, the key light and its shadow's projection
    pub lights: StorageId,        // the `LocalLight`s chosen for this frame
    pub air: UniformsId,          // the moving air: its wind, its gusts, and its wakes (ICDR-0007)
}

#[derive(Debug, Clone, Copy, PartialEq, Bound)]
#[kind(name = "ichor.render.stage_config")]
pub struct StageConfig { pub target: StageTarget, pub mood: StorybookMood, pub look: Look, pub baker: BakerSource }
/// Which `Baker` a stage and its performers ask: one of the stage's own, which ends with it, or one that stands already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "ichor.render.baker_source")]
pub enum BakerSource { Owned(BakerConfig), At(ProtocolRef<Baking>) }   // by default `Owned`, of the default config
/// Where a stage draws its picture: a window, or a texture of a size until a `Resize` (ICDR-0004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.stage_target")]
pub enum StageTarget { Window(WindowId), Texture { size: Size, format: TextureFormat } }

/// Asks `Stage` for the texture its picture is drawn into. Answered with `Output` once its frames are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.output_texture")]
pub struct OutputTexture;
/// Asks `Stage` to draw its picture into a texture of `size`. Answered with `Output` once all is drawn there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.resize")]
pub struct Resize { pub size: Size }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.output")]
pub enum Output { Texture(TextureId), Window(WindowId), Renderer }   // `Renderer`: it refused the stage its frames, or a `Resize` its size

/// The passes of the stage's two frames, named by type.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.casts")]
pub struct Casts;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.census")]
pub struct Census;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.surfaces")]
pub struct Surfaces;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.inked")]
pub struct Inked;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.veils")]
pub struct Veils;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.glare")]
pub struct Glare;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.soften_across")]
pub struct SoftenAcross;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.soften_down")]
pub struct SoftenDown;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.glow")]
pub struct Glow;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.glow_across")]
pub struct GlowAcross;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.glow_down")]
pub struct GlowDown;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.glow_across_wide")]
pub struct GlowAcrossWide;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.halo")]
pub struct Halo;
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "ichor.render.compose")]
pub struct Compose;
impl Pass for Casts {}
impl Pass for Census {}
impl Pass for Surfaces {}
impl Pass for Inked {}
impl Pass for Veils {}
impl Pass for Glare {}
impl Pass for SoftenAcross {}
impl Pass for SoftenDown {}
impl Pass for Glow {}
impl Pass for GlowAcross {}
impl Pass for GlowDown {}
impl Pass for GlowAcrossWide {}
impl Pass for Halo {}
impl Pass for Compose {}
```

**What is drawn, in order.** Everything is one frame (`main_frame`), which ends on the stage's window or, for a stage in a texture, on that (ICDR-0004). Pass 0 (`Casts`) is a depth-only pass writing a fixed-size `2048×2048` `Depth32Float` target (`TargetSize::Fixed`), read by `Census`, `Surfaces`, and `Veils` at `@group(0) @binding(0)` (`texture_depth_2d`). Folding `Casts` into `main_frame` lets the renderer's `ScratchPool` (ADR-0025) share one `2048×2048` shadow map across all active stages regardless of viewport size and drop it to 0 B when stages pause.

| Pass | Into | Depth | Reads | Draws |
|---|---|---|---|---|
| `Casts` | none (depth-only) | `Depth32Float`, `TargetSize::Fixed(2048×2048)` | nothing | the ground, and every entity's solids and sheets, from the key light: 32-bit hardware depth, vertex-only |
| `Census` | whole numbers, one sample | writes | `Casts` | what is nearest: its entity in the high 16 bits, its material in the next 8, whether it glows in the next, and in the last 7 how much ink an edge of it takes |
| `Surfaces` | floats, four samples | writes its own | `Casts`, `Census`, `Census`'s depth | solids and sheets, shaded |
| `Inked` | floats, `Scale::Full` | none | `Surfaces`, `Census`, `Census`'s depth | an effect: the census's edges inked on surfaces, each by its nearest side |
| `Veils` | floats, one sample | tests `Census`'s | `Casts`, `Inked`, `Census` | veils, `Blend::Additive`; a translucent lens is tinted by what is behind it |
| `Glare` | floats, `Scale::Half` | none | `Inked`, `Veils` | an effect: veils laid over what is inked, and only what is past 1 kept |
| `SoftenAcross` | floats, `Scale::Quarter` | none | `Glare` | an effect: blurred one way |
| `SoftenDown` | floats, `Scale::Quarter` | none | `SoftenAcross` | the same effect: blurred the other way |
| `Glow` | floats, `Scale::Quarter` | none | `Inked`, `Census` | an effect: the light that bright painted emissives give off |
| `GlowAcross`, `GlowDown` | floats, `Scale::Eighth` | none | the pass before | the effect of `SoftenAcross`: blurred one way, and the other |
| `GlowAcrossWide` | floats, `Scale::Eighth` | none | `GlowDown` | the same effect, four times as wide: one way |
| `Halo` | floats, `Scale::Quarter` | none | `Glow`, `GlowDown`, `GlowAcrossWide` | an effect: the wide blur's other way, and the three summed |
| `Compose` | the end | none | `Inked`, `Veils`, `SoftenDown`, `Halo` | an effect: veils laid over what is inked, the softened glare added, and the halo screened over it |

- **Shading is forward, by a row of the entity's own materials.** One pass has one target, so there is no G-buffer to fit a material into. Each entity's rows are a storage buffer of their own, made by the actor that draws it, at the size its form states, and bound by its placements. The fragment reads the row its material id names and branches on the medium. No table is shared, so there is no place in one to hand out, no capacity to run out of, and no second actor to wait for when a form is replaced. `Surfaces` and `Veils` bind it, beside the palette, the deltas, and the lights: four storage buffers, where WebGPU promises eight to a stage. `Medium` is a type in the mail, so a number that is no medium does not decode. The row the shader reads is `render`'s own, written from the checked `Material`. A new creature is new rows, and a new medium is a new branch, so the limit that the old region codes ran into is gone.
- **Every number of a `Material` has a range**, and one outside it, or not finite, is refused as `Material`, for a character and for the ground alike:
  - `roughness`, `granulation`, `rim`, `sway_meters`, and each channel of `base` are from 0 to 1.
  - `cover` is from 0 to below 1.
  - Each channel of `emission` is from 0 to 64. A target of floats holds at most 65504, past which a number is infinite, and the blur would spread that over the picture. With the light a surface reflects held to 1, a surface writes at most 65.
- **The census says where an edge is, whose it is, and how heavy its ink is.** The ink in it is `ink · shade`, of 127: `ink` is the vertex's own, and `shade` is 0 where the key light falls full and 1 where none does, turned away or in a cast shadow. On hair it is at least two fifths of how pale the hair is, so white fur keeps a contour on cream paper. So a line is heavy on the shadow side and is lost in the light, and a cleared census is 0, which is no ink.
  - The material in it is `1 + id % 255`, and 0 only for dressing and where nothing is drawn. The ground is entity 0, as they are, so its material 0 is told from them by that one.
  - There is an edge at a pixel when its entity or material differs from that of any of the four beside it. Their ink is not compared, as it changes smoothly over one surface.
  - **The nearest of the five, by the depth that `Census` wrote, owns the edge, and the ink is that pixel's own.** The pixel itself wins a tie. What is behind never lends its ink, so grass before a shaded boot has no line, nor has a sunlit cheek before a shaded trunk, and a shaded cheek before a sunlit wall has all of its own.
  - The ink is in the census, and not in the alpha of `Surfaces`, because the census holds one sample. `Surfaces` is resolved from four, so on a silhouette its alpha mixes the figure's with what is behind it, and taking the least of it draws up to half a line on a lit edge and can lose half of one on a shaded edge.
  - `Inked` lays the paper where nothing was drawn, and then the ink, before the veils, so a line behind a wing is dimmed by the wing as the surface is, and a line across a glow dims its bloom. It is a pass of its own because telling whose edge it is takes the census's depth. `Compose` would then read six targets.
- **A veil adds optical depth.** A veil of alpha `a` and colour `c`, whose surface shines by `s`, writes `(c·t + s·t / a, t)`, where `t = -ln(1 - a)` and `t / a` is 1 where `a` is 0. `a` is held to at most 1 - 1/1024, so `t` is below 7. `c` is at most 65 and `s` at most 1, so a veil adds at most 458, and more than a hundred of the brightest can lie over one pixel before the sum overflows. `Compose` reads the sum `(rgb, t)`, `t` less the one that alpha was cleared to, and writes, `behind` being `Inked`,

  ```text
  rgb · f(t) + behind · exp(-t)        f(t) = (1 - exp(-t)) / t,  and 1 where t is not above 0
  ```

  One veil alone therefore shows `c·a + s`: its paint is as thin as the veil is, and what shines off its surface is not, so a lens of clear glass keeps a crisp specular highlight.

  `f` nears 1 as `t` nears 0, so a pixel with no veil is `behind` exactly, and nothing is divided by zero. The sum is the same in any order, so nothing is sorted. What shows through is exactly what sorted blending lets through, and veils of one colour match it exactly. Veils of several colours mix as wet glazes do, without saying which is in front. It takes one target, where the usual weighted blending takes two.
- **Brushwork can only read rest space.** The shader package gives a fragment its place as two types, `RestPoint` and `WorldPoint`. Every brush, grain, and hatch function takes a `RestPoint`, and every light and shadow function a `WorldPoint`, so paint that swims with the world does not link.
- **Skinning is one shared WESL function in the vertex stage**, `skin`, which `Casts`, `Census`, `Surfaces`, and `Veils` all call, so a character's shadow and outline never part from its surface. It is held to `DualQuat::blend` by a table of cases both follow, as `Segment` is (ADR-0030).
- **Bloom comes from emission alone**, but for the glow of what the hand paints, which has passes of its own and is screened over the picture, and not added. Light that a surface reflects is held to at most 1 before it is written, so on cream paper under a bright key only what glows is past 1. The blur runs at a quarter of the size, where one tap reaches four pixels of the window.
- **Emission lights what is near it.** A `Performer` whose form has glows tells the stage all of their places at each `Tick`, as one `EntityLights`. It stands in place of the entity's last, so a light that moved is never a second light, one the new form lacks is gone, and an entity that leaves takes its lights with it. Each frame the stage writes one storage buffer of at most `32` `LocalLight`s, those of the largest reach over distance from the camera, and every medium reads it. A glow therefore falls on the mask around it, on the ground, and on whoever stands beside it.
- **The mood owns the rim light, and a material only its share of it**, so a dark wing parts from a night sky with no constant of its own.
- **Nothing is a constant of one character.** Its number and how many bones it has are a uniform block for each entity, and what of its expressions shows is storage for each part of its mesh, written from its `Posed`. Its bounds and its soles go to the stage each `Tick`, since others are shaded by them: the bounds say what the key light's shadow covers, and the soles darken the ground under and beside them, whoever draws it, and nothing over them. They are in the buffer of the lights, 32 of them, the nearest to the eye.
- **Two actors draw:**

  ```text
  #[actor(parent = Anywhere, depends(Renderer, Window), spawns(Baker, Performer))]  Stage      a root, or anyone's child
  #[actor(parent = Stage, key = u64, depends(Renderer))]                            Performer  one for each entity
  ```

  `Stage` owns the frames, the programs, the mood, the camera, the lights, the air, and its time, and its draw list calls each performer. The ground has a performer too, of key 0, so that one actor's code bakes, places, and swaps whatever is drawn. `Performer` owns what is one entity's: its meshes, its material rows, its palette and delta storage, its uniform block, its placements, and its `Rig`. It steps the rig at each `Advance`, which the stage tells it at `Tick`, and writes the palette, which is handled before `Render` (ADR-0020).
- **A stage stands wherever it is wanted.** An actor spawns one beneath itself, and several stand in one engine, each with its own frames, entities, camera, and time.
  - **A stage in a texture is drawn wherever it stands**, as a texture's frame is walked from its maker's list (ADR-0055), so no program lists it. A stage on a window is drawn only where the program's root list, or its parent's list, calls it.
  - **There is one beneath each parent.** Its key is `()`, since only an actor of that key can be among a program's `.draws`, so an actor that shows two stages has a child to hold each.
  - **`BakerSource` says who bakes, and a performer is handed the reference as it begins.** There is no case for "the program's root baker": what may stand anywhere has no typed path, and no root is looked up by its name (ADR-0059). As a root, the stage's bootstrap needs the `ActorRef<Baker>` that the baker's provides and converts it via `.protocol::<Baking>()` into `At`, so a program still lists `.root::<Baker>().root::<Stage>()`. Any caller holding a stage can also swap its baker (for example after a `BakerDaemon` generation restart) with `SetBaker { baker: ProtocolRef<Baking> }` without tearing down the stage.
- **A stage has a time of its own, which it hands to its performers.** The stage alone subscribes to `Tick`. It works out how much of the tick passes on it, moves the air on by that, and tells every performer in an `Advance`. So one picture is slowed, paused, or stepped while the interface around it, its camera, and other stages go on. `Pacer` (ADR-0045) holds the whole program, and draws nothing while it does; a stage's scale works on whatever `Tick`s it lets through.
  - At a scale of 1 a tick's `delta_nanos` is passed on as it is. At any other the part of a nanosecond left over is kept for the next tick, so slow motion never falls behind. The rig still takes whole steps, and is drawn between two of them, so nothing it does is less stable for being slow.
  - **While the stage is paused, `Advance` of no time is sent only while a performer has work to swap in**, so who enters a paused stage is seen at once, and a performer refines its fineness as `Vantage` arrives. When nothing is pending and no time passes, performers stay idle and write nothing.
  - **A paused stage gates its offscreen frames when still.** Once its clock is at 0 and any mood transition has settled, the next `Prepare` writes the settled uniforms and arms its offscreen frames with `RunFrameOnce` (ADR-0025), so they draw once and pause themselves. Subsequent idle ticks write nothing and run no GPU passes until a change (camera, mood, step, enter, leave, resize, ground, or waking) marks the stage dirty again.
  - The turn to a mood goes by the engine's time, as the camera does: it is how the scene is looked at. The air goes by the stage's, so a wind told in a pause is taken up after it. An intent is held in the same way.
  - **A `StepStage` is owed until the next `Tick`.** What is told between two stages is on no chain that `Prepare` waits for, so performers told at once could be drawn in a new pose under the lights and soles of the last. Several owed at one `Tick` add up. All of a step is run, in parts of at most the eight rig steps that a performer takes at a time, since it was chosen and is no stall. Ten seconds is the most that may be owed, as it is all run in one frame.
  - A scale that is negative or not finite, and a step past the most, is logged and dropped.
- **A stage nobody sees is suspended, and costs nothing.** A scale of 0 stops its time and still reacts to camera, mood, and scene changes; `SetSuspended` stops all of it regardless of time scale or mood transitions: a `Tick` tells no performer anything, a `Prepare` writes nothing, and its frames are paused (ADR-0025), so none of their passes run.
  - Everything it made stands, its picture among it. Its texture shows the last picture until the stage is awake, and the next picture is the first one drawn over it, so nothing flashes. The time that passed is not made up for.
  - What it is told is taken as ever. An entity that enters, or a size that is asked for, is made ready, and is swapped in and answered at the first `Tick` awake.
  - A stage on a window writes nothing either, and its shadows are not drawn. The window's own frame is still drawn in a cycle that something else dirties, since what else is in it is not the stage's to stop.
- **A stage ends with what stands above it, and all of it ends.** It watches its parent and closes as that ends, and a root stands until it is told `Close`. As it closes it tells its performers to exit and the baker that it spawned to close. A baker it was handed by `At` is another's, and goes on. A performer also watches its stage, and a baker its parent, so a stage that fails, and has no turn to tell them in, leaves nothing standing either. The renderer drops what each of them made as it ends (ADR-0021).
- **An entity is reached through `Stage`, by its `EntityId`.** A performer's key is a count and not the entity's number, since a key is spent when its actor ends and an entity that left may enter again. So `Intent` crosses inside `Direct`, and no one outside learns a performer's path. An intent for an entity that is not there is logged and dropped.
- **There is a camera from the first frame, and never a broken one.** `StageConfig` holds the first `Look`, and one that is bad there refuses the stage as it begins. A bad `Look` told later is logged, and the last stands. Bad is a number not finite, a rotation of no length, a near plane not above 0 or not short of the far, or an angle not between 0 and π. A `Direct` whose intent has a number not finite is treated alike, so none reaches a rig.
- **An entity is changed by `Replace` and removed by `Leave`; `Enter` only makes one.** An `Enter` for an entity held, or for 0, is answered `Taken`, so two authors cannot take one number unawares.
  - While the new form bakes, the old one is drawn and moves. The performer has everything the new one draws from made beside it: meshes, material rows, palette, deltas, uniform block, and the placements that bind them. A placement's bindings are fixed when it is made (ADR-0023), so nothing the old form draws from is written over.
  - **The swap is one turn of the performer, at the first `Tick` after the last of these is made.** It refits its rig (`Rig::refitted`), replants it on the ground it holds, as the new form's soles may be of another length, and steps it, writes the new palette and block, tells the stage its lights even when it now has none, sends its draw list with the new placements in place of the old, and releases the old. `Render` begins only once every turn that `Tick` set off has run (ADR-0020), so the lights that the stage writes are in the same frame, and nothing is drawn half changed. A swap made when the last answer arrives would not be: that answer is on the bake's chain, which no stage waits for, and a `Render` could fall between the performer's turn and the stage's. The camera, mood, and other entities are untouched.
  - `Enter` goes the same way, with no old form: the performer's first list is sent at a `Tick`, and in that turn it calls `Rig::replant` with the ground it holds, before the first step and the first pose. A rig that is not drawn yet is not stepped. `Leave` takes the call out of the stage's list and ends the performer, and the renderer drops what an actor made when it ends (ADR-0021).
  - The performer makes a `Rig::new` of the documents before it asks for the bake, so what a rig refuses costs no bake. `Rig::refitted` refuses nothing that `Rig::new` accepts, so a swap that has begun does not fail.
  - **An entity refused before it was ever drawn is gone, and its number is free.** A number is held from its `Enter`. A `Replace` that comes while that `Enter` still bakes takes its place, to stand where it said, and the `Enter` is answered `Superseded`. Whichever of them is refused with nothing drawn, the stage ends the performer before it answers, so the asker may `Enter` the number again at once.
  - A `Replace` refused leaves an entity that is drawn as it was. A newer `Replace` ends the bake of the one before, or releases what it had made if it waits for its `Tick`, and the one before is answered `Superseded`, so a dragged slider costs one bake at a time.
  - The intent held is kept as it is. It names its expressions, so it and every `Direct` after it mean the same of the new form as of the old, and whoever inhabits the entity need not be told that its form changed.
- **The stage's ground is what feet stand on.** `SetGround` brings a `Terrain`. The stage has its performer bake it and draw it as entity 0, and hands the same bytes to every performer, each of which reads them with `Heights` and steps its rig over that. Until a ground is set, the ground is the level plane at height 0, and nothing is drawn for it.
  - **It is swapped at a `Tick` too, and every foot in the same frame.** The new mesh, rows, and placement are made beside the old. At the first `Tick` after the last of them is made, one turn of the ground's performer sends its list with the new placement in place of the old, releases the old, and tells the stage, which tells every performer the new bytes on the same chain.
  - **A performer told new ground replants.** It calls `Rig::replant`, writes its palette and block again, and tells the stage its lights again. The stage tells the ground's performer and every other to advance in one turn, so a performer has most often stepped over the old ground already, and what it writes now takes the place of what it wrote then. If it has not, it replants first and then steps over the new. In either order all of it is on `Tick`'s chain, which `Render` waits for, so no frame has the new ground under feet posed on the old.
  - A performer is given the ground that is drawn as it begins, and one whose entity is not drawn yet only keeps what it is told, and replants on it at its first list.
  - A `SetGround` refused leaves the ground as it was, and a newer one takes the place of one that bakes or waits, which is answered `Superseded`.
- **What casts a shadow is the stage's to draw.** `Casts` ends on a texture, so it is drawn from its maker's list alone. The world therefore enters in two ways:
  - **Landmarks and ground**, which cast: trees, arches, steps, and lanterns are entities, each a `Form` with a still `RigSpec`, and the ground is `SetGround`. They are drawn in every pass, and shaded, inked, and lit by the same path that draws characters.
  - **Dressing**, which is lit and shadowed and casts nothing: grass, water, and sky are roots of the world's own. One asks `Stage` with `Share`, held until the frames are made, and makes placements that join `Census`, `Surfaces`, or `Veils` of `SceneBindings::frame` by type, with programs that import the package `aethereal_ichor_render` and bind what `SceneBindings` names. Those ids stand for as long as the stage does. A texture's frame is drawn from its maker's list alone, so only a stage on a window has dressing that is drawn. The frame of `Casts` is not handed out: a join to it from another root would be accepted and never drawn.
  - Dressing writes 0 in `Census`, which is lineless and does not glow, keeping grass and distant vistas uninked. It owns the edges it is in front of, so it takes no ink from what it covers, and it still hides a veil behind it.
- **What `Share` hands out is bound in group 2**, as group 0 is what a program reads of its frame's targets: `Census` reads `Casts` (`Depth32`) at binding 0, `Surfaces` reads `(Casts, Census, Census depth)` at bindings 0..=2, and `Veils` reads `(Casts, Inked, Census)` at bindings 0..=2, so any dressing program joining those passes declares the matching `reads`.
- **A dressing root is a sibling of `Stage` in the program's root list, and is handed its reference:** its bootstrap needs the `ActorRef<Stage>` that the stage's provides, so it is listed after it, `.root::<Stage>().root::<Meadow>()`, `.draws::<(Stage, Meadow, Overlay)>()`. Either order of the two draws the same picture: `Census` and `Surfaces` test depth, and `Veils` is a sum.

### What crosses, and how

| From | To | What | As |
|---|---|---|---|
| author, guest, tool | `Stage` | `Enter`, `Replace`, `Leave`, `SetGround`, each answered | mail, its documents blobs |
| author, guest, tool | `Stage` | `SetMood`, `SetWind`, `Look`, `SetTimeScale`, `StepStage`, `SetSuspended`, `Close` | mail |
| player or agent | `Stage`, then the entity's `Performer` | `Direct`, then the `Intent` in it | mail |
| `Performer`, `Stage` | `Baker` | `Bake`, `BakeGround`, answered with `Baked` | mail, its bytes blobs |
| `Stage` | `Baker` | `Close`, to the one that it spawned | mail |
| `Stage` | `Performer` | the bytes of the `Terrain` it stands on | a kind private to `render`, holding a blob, as the performer begins and at each swap |
| `Stage` | `Performer` | how much of its time passed | `Advance`, a kind private to `render`, at each `Tick` |
| `Heights` | extraction, `Rig` | `facet`, `Ground` | a call |
| `Performer` | `Stage` | `EntityLights` | mail |
| dressing | `Stage` | `Share`, answered with `Shared` | mail |
| dressing | render root | placements in `Census`, `Surfaces`, `Veils` | `Place` |
| `FormField` | extraction | `Field`, `Sample` | a call |
| `Rig` | `Performer` | `Posed` | a call |
| `Performer` | render root | material rows, palette, entity block, meshes | `CreateStorage`, `WriteStorage`, `WriteUniforms`, `CreateMesh` |

### Where each oracle is proven

| Oracle | Crate | Proven by |
|---|---|---|
| A guest's own stage and baker draw | `render` | a `wasm32` guest that spawns a stage, in a program with no Ichor root: its picture read back beside a native stage's |
| M1 same bytes on native and `wasm32` | `mesh` | one digest, pinned with a `// Tripwire:`, checked by a native test and by a `wasm32` guest the test runs |
| M1 weights sum to one, C¹ gradient | `sdf`, `mesh` | random forms for the sum; the slope's jump shrinking with the step across a joint |
| M1 no frame waits for a bake | `mesh` | `Eager`: the harness holds the worker's turn away while cycles run to `Render`. `EachTick`: with turns run inline, one slab at most between two `Tick`s |
| M2 visual fidelity | `render` | reference scenes in each mood read back on headless, desktop, and browser: each scene's perceptual distance from its reference capture, by region. The bound is set in `render`'s record from two adapters' distance on one scene |
| M2 no crushed blacks, GPU time | `render` | `ReadBack` and `TimeFrame` (ADR-0023) on reference scenes, on native and in a browser |
| M2 no boiling | `render` | the type rule above, and a capture of the brushwork alone before and after a 1 m move |
| M3 volume kept at 110° | `rig`, `render` | the area of a ring of points through `DualQuat::blend`, and the table of cases that holds `skin` to it, run on an adapter |
| M3 C¹ motion and lean, hair root, impulse, replay | `rig` | stepping `Rig` through gait transitions and impulses, and comparing the bytes of two runs |
| M3 foot lock within 0.5 mm | `rig` | stepping over planes of 0°, 15°, and 20°, and over uneven `Heights`: the heel, ball, and toe points of each planted foot against the height under each. The same at once after a `replant` from each plane to each other, drawn between its two steps, and after `Rig::new` and a `replant` onto each, before any step |
| M3 toe-off flex of 25° to 35° | `rig` | in the same walks, the ball's angle at the last step before `load` reaches 0, with the forefoot's two ends within 0.5 mm of the ground |
| M3 contact occlusion rim | `render` | two captures, a sole planted and its heel lifted: the edge of the dark is narrower under the first by a set ratio, along a line out from the sole |
| M3 living idle | `rig` | no intent sent: a new gaze moves eyes, then head, then shoulders; breath's weight cycles; blink gaps differ and hold their mean |

A host without an adapter reports a picture's oracle as not run, never as passed.

No oracle is met by this record: each is met by the crate that proves it.

## Reinvented or library gaps

- **A rigid transform** (`RigidPose`). ADR-0005 leaves it out until a piece composes or interpolates one, and the rig does both. It stands in `aethereal-ichor-sdf`, the lowest crate all its users share, and belongs in `aethereal-math`. **For the owner:** whether to add it there before Ichor goes to `main`. Nothing waits on the answer.
- **Three-dimensional Catmull–Rom, and a blend of quaternions.** `aethereal-math` has the curve in a plane only, and no `slerp`. *One user* each: the sweep of a ribbon in `mesh`, and `rig`.
- **A box grown by a length on every side.** `Aabb` has no such method, as `Rect2::inset` is for a plane. *One user*, `sdf`; it belongs in `aethereal-math` when a second needs it.
- **The smooth minimum.** `aethereal-render`'s WESL `shape` has one for shaders. *Different meaning*: `sdf` needs the cubic, with its derivatives, on the CPU.
- **Several colour targets in a pass** (ADR-0025, left for later). Forward shading and optical depth need none.
- **A root that draws into another's texture frame.** ADR-0055 walks such a frame from its maker alone, and a parent calls by name only a guest it spawned. Dressing that casts, as a wind-blown hedge might, needs one of them widened. Nothing in M1 to M4 waits on it.
- **An effect that reads six targets.** `aethereal-render` implements `Reads` and `ReadsAs` for tuples of up to four. Two more would let `Compose` lay the ink and give back the pass `Inked`. **For the owner:** whether to widen it, if `TimeFrame` finds that pass dear. Nothing waits on the answer, and dropping `Inked` would change no type but its own, though a line across a glow would then leave its bloom as it was.
- **A camera.** The renderer knows none (ADR-0048), so `Look` is Ichor's. *One user*.
- **16-bit vertex formats.** `VertexFormat` has none, so `bones` and `weights` are each read as two `Uint32`s and unpacked in the shader.

## Consequences

- `sdf`, then `mesh` and `rig` in either order or at once, then `render`. A change inside one crate that keeps these types touches no other.
- A guest can write, check, and send a whole character with `sdf` and `rig` alone, and link neither the baker nor the renderer.
- A guest can also run all of Ichor, in a program that lists no more than a `Renderer` and the windows. It bakes on `wasm32` to the same bytes, and a program that has a native baker may still hand its guests that one by `At`.
- A form is a value, so it can be compared, saved, hashed, and tuned like any other, and an edit is one `Replace`.
- A landmark does not follow the ground. `replant` moves nothing without legs, and no mail moves an entity, so after a `SetGround` that changes the heights beneath a tree, the tree floats or is sunk until its author sends `Leave` and `Enter`. That bakes it again, and it is missing while it bakes. A mail that places an entity anew can be added beside `Replace` when an editor of the ground wants one.
- A landmark placed twice is baked and uploaded twice. A grove needs instances, below.
- Geometry is drawn three times for each solid: `Casts`, `Census`, and `Surfaces`. The vertex stage's cost follows the triangle count, so the GPU budget is met by `Detail` first. If skinning is what costs, a compute pass that skins once (ADR-0026) goes behind `skin` and moves no seam.
- `Census` shades each solid for its ink, so it reads the key light's shadow once a pixel more than `Surfaces` alone would.
- Where a sole meets lineless ground there is no line beneath it: the ground just before it is the nearer. What darkens there is the contact rim. Two materials of one entity whose ids are a multiple of 255 apart have no line between them.
- Ink is lost in the light on every medium alike, so white fur in the sun has no contour on pale paper, which `CREATURE_SHADER_GAPS.md` asks for (P2). `render` may change how the ink's 8 bits are worked out, to weigh in how pale a surface is, or how near its tone is to the paper's. That is inside the program that draws `Census`, and moves no seam.
- A veil casts no shadow, as `Casts` draws solids and sheets alone. A translucent wing lets all of the key light through, onto its owner and the ground alike. A wing that must cast is a ribbon whose `Surface` is `Opaque`.
- Optical depth is summed in half floats from one, so a veil fainter than about 0.1% of alpha may round away there. It still adds its colour, which is summed from zero, and only fails to dim what is behind.
- Between the points a foot is held at, a crease in the ground shows: one of 5° midway between a heel and a ball 170 mm apart leaves 3.7 mm. That is the ground's to avoid, with gentle turns where feet walk.
- The frame that swaps the ground waits while every performer reads the whole `Terrain` and replants. If a large ground makes that long, the bytes can be told and read ahead of the `Tick`, by kinds private to `render`.
- The glow of what the hand paints adds five passes at a quarter and an eighth of the size, 0.08 ms of a frame of 1920x1080.
- Bloom adds three passes at a half and a quarter of the size, and `Inked` one at the full size: one more target of floats as large as the window, 8 bytes a pixel, written once and read by two passes. The edge's own reads are not added, as `Compose` made them otherwise. `TimeFrame` counts all four against the 1.8 ms.
- A blend carried over from quadratic lookdev is retuned: its `k` is multiplied by 1.5, and its shoulders are softer.
- A bake in a browser takes at least as many frames as it has slabs, and each slab still costs its frame its own time. Finding a finished bake by its `key` in the store (ADR-0039) is follow-on work.
- **A form is drawn at one level of detail, the `Detail` its author gives**. Coarser levels are the same `Form` baked again at a coarser `Detail`, so they need no change to `sdf`, `mesh`, or `rig`; when to bake them and how to change between them unseen is left to a record.
- Left to records of their own: levels of detail, instances of one landmark, adaptive extraction and its seams, how a vertex follows an expression, the shading of each medium, and the shared wind field, which hair in the rig and grass in the shader must read alike (ICDR-0007).

## Alternatives considered

- **A tree of boxed nodes.** The natural Rust shape, and not a kind. It would need a second, flat form for mail and saving, and a depth cap.
- **A trait for a node, implemented by each shape.** Open to new shapes, and neither plain, comparable, nor writable by a guest. A new shape is a variant.
- **Weights from the distance to each bone, or solved as heat over the mesh.** Both guess at what the form already says. The first bleeds between limbs that lie close, and the second is an iterative solve whose bits are hard to hold equal across hosts.
- **Linear blend skinning.** Cheaper and able to scale, and it collapses at a bent elbow, which Ichor's volume-preservation invariant forbids.
- **The skeleton in the rig's crate.** The document would then need the rig to be checked, and the baker would depend on the rig.
- **The baker as a child of whoever wants a mesh.** Its type would name its parent, in a crate above its own.
- **The bake as a job** (ADR-0018). A job keeps nothing between runs, so each slab would carry the partial mesh there and back.
- **A deferred renderer with its G-buffer drawn one target a pass.** The geometry again for each target, to end with ids that must be packed into bits, which is what ran out before.
- **Every world actor joining every pass by itself.** The engine draws a texture frame from its maker's list, so the world would stand in the light and cast no shadow, with no refusal to say why.
- **`Casts` as a separate `Ends::Depth` frame.** Kept its `2048×2048` size independent of the window before `TargetSize::Fixed` existed, but forced every stage to hold its own dedicated 16 MiB shadow map even while paused and doubled frame pause/resume bookkeeping. Folding `Casts` into Pass 0 of `main_frame` with `TargetSize::Fixed` keeps fixed `2048×2048` shadow quality while sharing one pooled shadow map across all active stages.
- **One material table for the scene, kept by the stage.** Storage has one size for life (ADR-0023), so the table would need a capacity, a refusal when it is full, and a rule for the gaps that entities leave. A `Replace` would hold two sets of its rows, and would need the stage's turn as well as the performer's.
- **Every performer subscribing to `Tick` itself.** Each would then need the stage's scale, its pause, and its steps told to it, and one that entered or was told late would part from the others and from the air.
- **Holding performers back until the new ground is told**, so that each steps after it. It would still have to replant, as a frame is drawn between two steps and the first was taken on the old ground, and a frame may hold no whole step at all.
- **Ink's weight in the alpha of `Surfaces`.** It costs no shading in `Census`, and it is mixed with what is behind on the very pixels that are inked.
- **`Enter` on a held entity as an edit.** Two authors who took one number would each redraw the other's character, and neither would be told.
- **Sorted veils.** An order for each camera and each triangle, and still wrong where two cross.
- **One crate with modules.** A guest that writes a form would link the renderer, and nothing would stop the baker from reaching into the rig.
