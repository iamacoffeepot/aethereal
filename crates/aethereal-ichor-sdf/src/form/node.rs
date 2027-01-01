use crate::number::{are_sizes, is_direction, is_fraction, is_length, is_place, is_pose, is_size};
use crate::{BoneId, MOST_SHARPNESS, MaterialId, NodeId, RigidPose};
use aethereal_data::{Migrate, Plain};
use aethereal_math::Vec3;

/// One step in making a solid: a shape, or something done to nodes before it.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub enum SdfNode {
    /// A shape, moved by one bone.
    Shape {
        /// What it is.
        #[migrate(nested)]
        shape: Shape,
        /// What it is made of.
        #[migrate(nested)]
        paint: Paint,
        /// The bone that moves it.
        bone: BoneId,
    },
    /// Two nodes as one. Each bone's pull and each side's paint are shared as the distance is.
    Join {
        /// One side, and the nearer on a tie.
        left: NodeId,
        /// The other.
        right: NodeId,
        /// How far apart the two distances may be and still blend, in metres: at 0 the edge is hard.
        blend_meters: f32,
    },
    /// One node with another taken out of it. What is left keeps its own bones and paint.
    Carve {
        /// What is cut.
        from: NodeId,
        /// What is taken out.
        cutter: NodeId,
        /// How widely the cut's edge is rounded, in metres: at 0 it is sharp.
        blend_meters: f32,
    },
    /// A node with its surface worked, which keeps its own bones and paint.
    Clay {
        /// What is worked.
        base: NodeId,
        /// How.
        #[migrate(nested)]
        stroke: Stroke,
    },
}

/// A solid shape, in rest space.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub enum Shape {
    /// Two balls and all that lies between them: a limb, a finger, or, with one radius of 0, a claw.
    RoundCone {
        /// The first ball's centre.
        from: Vec3,
        /// The second ball's centre.
        to: Vec3,
        /// The first ball's radius, in metres.
        from_radius_meters: f32,
        /// The second ball's radius, in metres.
        to_radius_meters: f32,
    },
    /// A ball stretched along each axis of a pose.
    Ellipsoid {
        /// Its centre and its turn.
        #[migrate(nested)]
        at: RigidPose,
        /// How far it reaches along each of the pose's axes, in metres.
        radii_meters: Vec3,
    },
    /// A box with rounded edges.
    RoundBox {
        /// Its centre and its turn.
        #[migrate(nested)]
        at: RigidPose,
        /// How far each face is from the centre, in metres.
        half_extents_meters: Vec3,
        /// The radius of its edges, in metres: no more than the least half extent, as it is taken from within.
        round_meters: f32,
    },
    /// All that lies behind a plane. It has no end, so it is a cutter or is cut from, never a solid's outside.
    HalfSpace {
        /// A point of the plane.
        point: Vec3,
        /// Which way is out, of any length but none.
        normal: Vec3,
    },
}

/// A mark worked into a surface. It acts only within its width or its radii.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub enum Stroke {
    /// Clay laid along a line: a brow, a tendon, or the roll of a lip.
    Strip {
        /// Where the line begins.
        from: Vec3,
        /// Where it ends.
        to: Vec3,
        /// How far from the line the clay reaches, in metres.
        width_meters: f32,
        /// How high it stands on the line, in metres.
        height_meters: f32,
        /// From 0, a soft pad, to [`MOST_SHARPNESS`], a narrow ridge.
        sharpness: f32,
    },
    /// A groove pressed along a line: the fold of an eyelid, or the parting of lips.
    ///
    /// It is a V, so the slope of the distance jumps at its floor. A join that blends across one has weights whose
    /// slope jumps there too, so a crease is laid on what was joined and not on what is yet to be.
    Crease {
        /// Where the line begins.
        from: Vec3,
        /// Where it ends.
        to: Vec3,
        /// How far from the line the groove reaches, in metres.
        width_meters: f32,
        /// How deep it is on the line, in metres.
        depth_meters: f32,
    },
    /// A bowl pressed in: a temple, or the pit of a throat.
    Hollow {
        /// Its middle.
        center: Vec3,
        /// How far it reaches along each axis of rest space, in metres.
        radii_meters: Vec3,
        /// How deep it is at its middle, in metres.
        depth_meters: f32,
    },
}

/// What a surface is made of.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Paint {
    /// Its material, among the document's own.
    pub material: MaterialId,
    /// A colour in sRGB, and how much of it lies over the material's own.
    pub pigment: [u8; 4],
    /// Its authored outline: none at 0 and the heaviest at 1.
    pub ink: f32,
}

impl SdfNode {
    /// The nodes it is made from.
    pub fn inputs(&self) -> impl Iterator<Item = NodeId> + use<> {
        let (first, second) = match *self {
            Self::Shape { .. } => (None, None),
            Self::Join { left, right, .. } => (Some(left), Some(right)),
            Self::Carve { from, cutter, .. } => (Some(from), Some(cutter)),
            Self::Clay { base, .. } => (Some(base), None),
        };
        first.into_iter().chain(second)
    }

    /// Whether each of its numbers is in its range, its paint's among them.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        match self {
            Self::Shape { shape, paint, .. } => shape.is_sound() && paint.is_sound(),
            Self::Join { blend_meters, .. } | Self::Carve { blend_meters, .. } => is_length(*blend_meters),
            Self::Clay { stroke, .. } => stroke.is_sound(),
        }
    }
}

impl Shape {
    /// Whether it goes on forever.
    #[must_use]
    pub fn is_endless(&self) -> bool {
        matches!(self, Self::HalfSpace { .. })
    }

    fn is_sound(&self) -> bool {
        match *self {
            Self::RoundCone { from, to, from_radius_meters, to_radius_meters } => {
                let placed = is_place(from) && is_place(to);
                let from_tipped = is_length(from_radius_meters) && is_size(to_radius_meters);
                let to_tipped = is_size(from_radius_meters) && is_length(to_radius_meters);
                placed && (from_tipped || to_tipped)
            }
            Self::Ellipsoid { at, radii_meters } => is_pose(at) && are_sizes(radii_meters),
            Self::RoundBox { at, half_extents_meters, round_meters } => {
                let fits = half_extents_meters.to_array().into_iter().all(|half| round_meters <= half);
                is_pose(at) && are_sizes(half_extents_meters) && is_length(round_meters) && fits
            }
            Self::HalfSpace { point, normal } => is_place(point) && is_direction(normal),
        }
    }
}

impl Stroke {
    fn is_sound(&self) -> bool {
        match *self {
            Self::Strip { from, to, width_meters, height_meters, sharpness } => {
                let sharpened = (0.0..=MOST_SHARPNESS).contains(&sharpness);
                is_place(from) && is_place(to) && is_size(width_meters) && is_length(height_meters) && sharpened
            }
            Self::Crease { from, to, width_meters, depth_meters } => {
                is_place(from) && is_place(to) && is_size(width_meters) && is_length(depth_meters)
            }
            Self::Hollow { center, radii_meters, depth_meters } => {
                is_place(center) && are_sizes(radii_meters) && is_length(depth_meters)
            }
        }
    }
}

impl Paint {
    /// Whether its ink is from none to all.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        is_fraction(self.ink)
    }
}
