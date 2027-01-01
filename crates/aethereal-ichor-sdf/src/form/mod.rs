mod check;
mod node;
mod ribbon;
mod skeleton;

pub use check::{FormRefused, MOST_NODES, Part};
pub use node::{Paint, SdfNode, Shape, Stroke};
pub use ribbon::{Ribbon, Section, Station, Surface};
pub use skeleton::{Bone, Parent, Skeleton};

use crate::{BoneId, NodeId};
use aethereal_data::{Migrate, Plain, Str};
use aethereal_math::Vec3;
use alloc::vec::Vec;

/// A character: its bones, its solids and ribbons, the expressions its solids take, and the light it gives.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "ichor.sdf.form")]
pub struct Form {
    /// The bones the nodes, the stations, and the glows name.
    #[migrate(nested)]
    pub skeleton: Skeleton,
    /// How many materials its ids name.
    pub materials: u16,
    /// The shapes and what is done with them. A node names only nodes before it.
    #[migrate(nested)]
    pub nodes: Vec<SdfNode>,
    /// What is meshed as closed surfaces, each of its own.
    #[migrate(nested, default)]
    pub solids: Vec<Solid>,
    /// Its hair and its cloth.
    #[migrate(nested, default)]
    pub ribbons: Vec<Ribbon>,
    /// The other shapes its solids take.
    #[migrate(nested, default)]
    pub expressions: Vec<Expression>,
    /// The light it gives to what is around it.
    #[migrate(nested, default)]
    pub glows: Vec<Glow>,
}

/// A node that is meshed as a closed surface of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
pub struct Solid {
    /// The last node of it.
    pub node: NodeId,
    /// How many of the halvings that whoever bakes the form asks for this one goes without: 0 on a face, and more on a
    /// sleeve, which is as well cut coarser. One that goes without more than there are is not halved.
    #[migrate(default)]
    pub spared: u8,
}

impl Solid {
    /// The solid `node` makes, cut as finely as is asked.
    #[must_use]
    pub const fn new(node: NodeId) -> Self {
        Self { node, spared: 0 }
    }
}

/// Another shape of the same solids: the form's nodes with some of them replaced, and none added.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
pub struct Expression {
    /// What it is asked for by, which no other expression of the form has.
    pub name: Str,
    /// What it puts in place of which nodes, in order: a later change of a node replaces an earlier one's.
    #[migrate(nested, default)]
    pub changes: Vec<NodeChange>,
}

impl Expression {
    /// `nodes` as this expression has them. A change of a node that is not there does nothing, and is refused by
    /// [`Form::check`].
    #[must_use]
    pub fn changed(&self, nodes: &[SdfNode]) -> Vec<SdfNode> {
        let mut nodes = nodes.to_vec();
        for change in &self.changes {
            if let Some(node) = nodes.get_mut(change.node.index()) {
                *node = change.to;
            }
        }
        nodes
    }
}

/// What an expression puts in place of one node.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct NodeChange {
    /// The node replaced.
    pub node: NodeId,
    /// What stands there instead, under the same rules as what it replaces.
    #[migrate(nested)]
    pub to: SdfNode,
}

/// A small light a bone carries.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Glow {
    /// The bone it moves with.
    pub bone: BoneId,
    /// Where it is, in rest space.
    pub at: Vec3,
    /// Its linear colour, each channel from 0 to [`MOST_GLOW`](crate::MOST_GLOW).
    pub colour: Vec3,
    /// How far its light comes, in metres.
    pub reach_meters: f32,
}
