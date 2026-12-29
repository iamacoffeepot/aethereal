use super::{Form, Glow, Parent, SdfNode};
use crate::number::{count, is_place, is_pose, is_size};
use crate::{BoneId, ExpressionId, MOST_GLOW, MaterialId, NodeId};
use aethereal_data::Plain;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

/// The most nodes a form may have.
pub const MOST_NODES: usize = 1 << 14;

/// The most of anything a 16-bit id names.
const MOST_NAMED: usize = 1 << 16;

/// The first thing found wrong with a form, and where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum FormRefused {
    /// A node names one that is not before it.
    Forward {
        /// The node that names it.
        node: NodeId,
    },
    /// A bone's parent is not before it.
    Orphan {
        /// The bone, and not its parent.
        bone: BoneId,
    },
    /// A bone has an earlier bone's name.
    Named {
        /// The later of the two.
        bone: BoneId,
    },
    /// An expression has an earlier expression's name.
    Expressed {
        /// The later of the two.
        expression: ExpressionId,
    },
    /// A bone is named that is not there.
    Bone {
        /// The bone named.
        bone: BoneId,
    },
    /// A material is named that is not there.
    Material {
        /// The material named.
        material: MaterialId,
    },
    /// A node is named that is not there, by the list of solids or by an expression.
    Node {
        /// The node named.
        node: NodeId,
    },
    /// An expression is asked for that is not there.
    Expression {
        /// The expression asked for.
        expression: ExpressionId,
    },
    /// A bone's rest pose has a bad number.
    Rest {
        /// The bone.
        bone: BoneId,
    },
    /// A node, its paint, or what an expression puts in its place has a bad number.
    Number {
        /// The node.
        node: NodeId,
    },
    /// A ribbon has under two stations, a spine that doubles straight back, an `outward` along its spine, no section to
    /// sweep, or a bad number, its paint's among them.
    Ribbon {
        /// Its place in the form's ribbons.
        ribbon: u32,
    },
    /// A glow has a bad number.
    Glow {
        /// Its place in the form's glows.
        glow: u32,
    },
    /// A solid has no end, as the form has it or as an expression does.
    Unbounded {
        /// The solid.
        node: NodeId,
    },
    /// There are more of something than a form may have.
    TooMany {
        /// Of what.
        part: Part,
        /// How many there are.
        given: u32,
    },
}

/// What a form has only so many of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Part {
    /// Its bones: 65536, as many as a [`BoneId`] names.
    Bones,
    /// Its nodes: [`MOST_NODES`].
    Nodes,
    /// Its expressions: 65536, as many as an [`ExpressionId`] names.
    Expressions,
}

impl Form {
    /// The first thing wrong with any part of it, asked before anything is made from it.
    pub fn check(&self) -> Result<(), FormRefused> {
        self.check_counts()?;
        self.check_skeleton()?;
        for (node, content) in numbered(&self.nodes) {
            self.check_node(node, content)?;
        }
        for solid in &self.solids {
            self.check_named(solid.node)?;
        }
        self.check_bounded(&self.nodes)?;
        self.check_ribbons()?;
        self.check_expressions()?;
        self.check_glows()
    }

    fn check_counts(&self) -> Result<(), FormRefused> {
        let counts = [
            (Part::Bones, self.skeleton.bones.len(), MOST_NAMED),
            (Part::Nodes, self.nodes.len(), MOST_NODES),
            (Part::Expressions, self.expressions.len(), MOST_NAMED),
        ];
        match counts.into_iter().find(|(_, given, most)| given > most) {
            Some((part, given, _)) => Err(FormRefused::TooMany { part, given: count(given) }),
            None => Ok(()),
        }
    }

    fn check_skeleton(&self) -> Result<(), FormRefused> {
        let mut names = BTreeSet::new();
        for (bone, content) in (0..=u16::MAX).map(BoneId).zip(&self.skeleton.bones) {
            let orphaned = match content.parent {
                Parent::Root => false,
                Parent::Bone(parent) => parent >= bone,
            };
            if orphaned {
                return Err(FormRefused::Orphan { bone });
            }
            if !names.insert(&content.name) {
                return Err(FormRefused::Named { bone });
            }
            if !is_pose(content.rest) {
                return Err(FormRefused::Rest { bone });
            }
        }
        Ok(())
    }

    /// Checks `content` as what stands at `node`.
    fn check_node(&self, node: NodeId, content: &SdfNode) -> Result<(), FormRefused> {
        let forward = content.inputs().any(|input| input >= node);
        if forward {
            return Err(FormRefused::Forward { node });
        }
        if let SdfNode::Shape { paint, bone, .. } = content {
            self.check_bone(*bone)?;
            self.check_material(paint.material)?;
        }
        if content.is_sound() {
            Ok(())
        } else {
            Err(FormRefused::Number { node })
        }
    }

    fn check_ribbons(&self) -> Result<(), FormRefused> {
        for (ribbon, content) in (0..).zip(&self.ribbons) {
            for station in &content.spine {
                self.check_bone(station.bone)?;
            }
            self.check_material(content.paint.material)?;
            if !content.is_sound() {
                return Err(FormRefused::Ribbon { ribbon });
            }
        }
        Ok(())
    }

    fn check_expressions(&self) -> Result<(), FormRefused> {
        let mut names = BTreeSet::new();
        for (expression, content) in (0..=u16::MAX).map(ExpressionId).zip(&self.expressions) {
            if !names.insert(&content.name) {
                return Err(FormRefused::Expressed { expression });
            }
            for change in &content.changes {
                self.check_named(change.node)?;
                self.check_node(change.node, &change.to)?;
            }
            // One that changes nothing has the form's own solids, which are checked, and costs no copy of its nodes.
            if !content.changes.is_empty() {
                self.check_bounded(&content.changed(&self.nodes))?;
            }
        }
        Ok(())
    }

    fn check_glows(&self) -> Result<(), FormRefused> {
        for (glow, content) in (0..).zip(&self.glows) {
            self.check_bone(content.bone)?;
            if !content.is_sound() {
                return Err(FormRefused::Glow { glow });
            }
        }
        Ok(())
    }

    /// Checks that each solid, which is there, has an end, over `nodes` that each name only nodes before them.
    fn check_bounded(&self, nodes: &[SdfNode]) -> Result<(), FormRefused> {
        let endless = endless(nodes);
        for solid in &self.solids {
            if endless[solid.node.index()] {
                return Err(FormRefused::Unbounded { node: solid.node });
            }
        }
        Ok(())
    }

    fn check_bone(&self, bone: BoneId) -> Result<(), FormRefused> {
        if usize::from(bone.0) < self.skeleton.bones.len() {
            Ok(())
        } else {
            Err(FormRefused::Bone { bone })
        }
    }

    fn check_material(&self, material: MaterialId) -> Result<(), FormRefused> {
        if material.0 < self.materials {
            Ok(())
        } else {
            Err(FormRefused::Material { material })
        }
    }

    fn check_named(&self, node: NodeId) -> Result<(), FormRefused> {
        if node.index() < self.nodes.len() {
            Ok(())
        } else {
            Err(FormRefused::Node { node })
        }
    }
}

impl Glow {
    fn is_sound(&self) -> bool {
        let coloured = self.colour.to_array().into_iter().all(|channel| (0.0..=MOST_GLOW).contains(&channel));
        is_place(self.at) && coloured && is_size(self.reach_meters)
    }
}

/// Each of `nodes` with its id.
fn numbered(nodes: &[SdfNode]) -> impl Iterator<Item = (NodeId, &SdfNode)> {
    (0..).map(NodeId).zip(nodes)
}

/// Whether each of `nodes`, which name only nodes before them, goes on forever. A cutter's reach is not its cut's.
fn endless(nodes: &[SdfNode]) -> Vec<bool> {
    let mut endless: Vec<bool> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let reaches = match *node {
            SdfNode::Shape { shape, .. } => shape.is_endless(),
            SdfNode::Join { left, right, .. } => endless[left.index()] || endless[right.index()],
            SdfNode::Carve { from, .. } => endless[from.index()],
            SdfNode::Clay { base, .. } => endless[base.index()],
        };
        endless.push(reaches);
    }
    endless
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::bare;
    use crate::{
        Bone, Expression, MOST_METERS, NodeChange, Paint, Ribbon, RigidPose, Section, Shape, Solid, Station, Stroke,
        Surface,
    };
    use aethereal_data::text;
    use aethereal_math::{Quat, Vec2, Vec3};
    use std::vec;

    const PAINT: Paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.5 };

    fn ball(center: Vec3, radius: f32) -> SdfNode {
        let shape = Shape::RoundCone { from: center, to: center, from_radius_meters: radius, to_radius_meters: radius };
        painted(shape)
    }

    fn painted(shape: Shape) -> SdfNode {
        SdfNode::Shape { shape, paint: PAINT, bone: BoneId(0) }
    }

    fn plane() -> SdfNode {
        painted(Shape::HalfSpace { point: Vec3::ZERO, normal: Vec3::Y })
    }

    /// A form with one of everything, and nothing wrong with it: a ball cut flat, and marked.
    fn sound() -> Form {
        let station =
            |height: f32| Station { at: Vec3::new(0.0, height, 0.0), outward: Vec3::Z, scale: 1.0, bone: BoneId(1) };
        let stroke = Stroke::Crease { from: Vec3::ZERO, to: Vec3::X, width_meters: 0.01, depth_meters: 0.0 };
        Form {
            nodes: vec![
                ball(Vec3::ZERO, 0.1),
                plane(),
                SdfNode::Carve { from: NodeId(0), cutter: NodeId(1), blend_meters: 0.0 },
                SdfNode::Clay { base: NodeId(2), stroke },
            ],
            solids: vec![Solid::new(NodeId(3))],
            ribbons: vec![Ribbon {
                spine: vec![station(0.0), station(0.1)],
                section: Section::Sheet { profile_meters: vec![Vec2::ZERO, Vec2::X] },
                paint: PAINT,
                surface: Surface::Veil,
            }],
            expressions: vec![Expression {
                name: text!("blink"),
                changes: vec![NodeChange { node: NodeId(0), to: ball(Vec3::ZERO, 0.2) }],
            }],
            glows: vec![Glow { bone: BoneId(0), at: Vec3::ZERO, colour: Vec3::splat(MOST_GLOW), reach_meters: 1.0 }],
            ..bare()
        }
    }

    fn refused(spoil: impl FnOnce(&mut Form)) -> Result<(), FormRefused> {
        let mut form = sound();
        spoil(&mut form);
        form.check()
    }

    #[test]
    fn a_sound_form_is_not_refused() {
        // Catches a check so strict that it refuses a cutter with no end, a depth of 0, or the brightest glow.
        assert_eq!(sound().check(), Ok(()));
    }

    #[test]
    fn a_name_for_what_is_not_there_is_refused() {
        // Catches an id that nothing looks up, which would be read past the end of its list, or loop.
        let node = NodeId(2);
        let bone = BoneId(3);
        let missing = BoneId(99);
        let material = MaterialId(99);
        let forward = |input: NodeId| {
            refused(|form| form.nodes[2] = SdfNode::Join { left: NodeId(0), right: input, blend_meters: 0.1 })
        };
        let orphan = |parent: BoneId| refused(|form| form.skeleton.bones[3].parent = Parent::Bone(parent));

        assert_eq!(forward(node), Err(FormRefused::Forward { node }));
        assert_eq!(forward(NodeId(99)), Err(FormRefused::Forward { node }));
        assert_eq!(orphan(bone), Err(FormRefused::Orphan { bone }));
        assert_eq!(orphan(missing), Err(FormRefused::Orphan { bone }));
        assert_eq!(
            refused(|form| form.nodes[1] = SdfNode::Shape {
                shape: Shape::HalfSpace { point: Vec3::ZERO, normal: Vec3::Y },
                paint: PAINT,
                bone: missing
            }),
            Err(FormRefused::Bone { bone: missing })
        );
        assert_eq!(refused(|form| form.ribbons[0].spine[1].bone = missing), Err(FormRefused::Bone { bone: missing }));
        assert_eq!(refused(|form| form.glows[0].bone = missing), Err(FormRefused::Bone { bone: missing }));
        assert_eq!(refused(|form| form.ribbons[0].paint.material = material), Err(FormRefused::Material { material }));
        assert_eq!(refused(|form| form.materials = 0), Err(FormRefused::Material { material: MaterialId(0) }));
        assert_eq!(refused(|form| form.solids[0].node = NodeId(4)), Err(FormRefused::Node { node: NodeId(4) }));
        assert_eq!(
            refused(|form| form.expressions[0].changes[0].node = NodeId(4)),
            Err(FormRefused::Node { node: NodeId(4) })
        );
    }

    #[test]
    fn a_name_used_twice_is_refused() {
        // Catches two bones or two expressions of one name, of which a match by name would find only one.
        let bone = BoneId(3);
        let expression = ExpressionId(1);

        assert_eq!(
            refused(|form| form.skeleton.bones[3].name = form.skeleton.bones[1].name.clone()),
            Err(FormRefused::Named { bone })
        );
        assert_eq!(
            refused(|form| form.expressions.push(form.expressions[0].clone())),
            Err(FormRefused::Expressed { expression })
        );
    }

    #[test]
    fn a_bad_number_is_refused_wherever_it_stands() {
        // Catches a number no check reads, which would come out as a `NaN` in a mesh, a pose, or a light.
        let no_turn = RigidPose { rotation: Quat::new(0.0, 0.0, 0.0, 0.0), translation: Vec3::ZERO };
        let number = Err(FormRefused::Number { node: NodeId(0) });
        let as_first = |node: SdfNode| refused(|form| form.nodes[0] = node);
        let boxed = |round_meters: f32| {
            let half_extents_meters = Vec3::new(0.1, 0.02, 0.1);
            as_first(painted(Shape::RoundBox { at: RigidPose::IDENTITY, half_extents_meters, round_meters }))
        };
        let inked = |ink: f32| {
            as_first(SdfNode::Shape {
                shape: Shape::Ellipsoid { at: RigidPose::IDENTITY, radii_meters: Vec3::ONE },
                paint: Paint { ink, ..PAINT },
                bone: BoneId(0),
            })
        };

        assert_eq!(as_first(ball(Vec3::new(f32::NAN, 0.0, 0.0), 0.1)), number);
        assert_eq!(as_first(ball(Vec3::X * (2.0 * MOST_METERS), 0.1)), number);
        assert_eq!(as_first(ball(Vec3::ZERO, 0.0)), number);
        assert_eq!(as_first(ball(Vec3::ZERO, f32::MIN_POSITIVE)), number);
        assert_eq!(as_first(ball(Vec3::ZERO, f32::INFINITY)), number);
        assert_eq!(as_first(painted(Shape::Ellipsoid { at: no_turn, radii_meters: Vec3::ONE })), number);
        assert_eq!(as_first(painted(Shape::HalfSpace { point: Vec3::ZERO, normal: Vec3::ZERO })), number);
        assert_eq!(boxed(0.02), Ok(()));
        assert_eq!(boxed(0.03), number);
        assert_eq!(inked(1.5), number);
        assert_eq!(inked(-0.5), number);
        assert_eq!(
            refused(|form| form.nodes[2] = SdfNode::Carve { from: NodeId(0), cutter: NodeId(1), blend_meters: -0.1 }),
            Err(FormRefused::Number { node: NodeId(2) })
        );
        assert_eq!(
            refused(|form| form.expressions[0].changes[0].to = ball(Vec3::ZERO, f32::NAN)),
            Err(FormRefused::Number { node: NodeId(0) })
        );
        assert_eq!(refused(|form| form.skeleton.bones[2].rest = no_turn), Err(FormRefused::Rest { bone: BoneId(2) }));
        assert_eq!(refused(|form| form.glows[0].colour.y = f32::NAN), Err(FormRefused::Glow { glow: 0 }));
        assert_eq!(refused(|form| form.glows[0].colour.z = 65.0), Err(FormRefused::Glow { glow: 0 }));
        assert_eq!(refused(|form| form.glows[0].reach_meters = 0.0), Err(FormRefused::Glow { glow: 0 }));
    }

    #[test]
    fn a_ribbon_that_cannot_be_swept_is_refused() {
        // Catches a spine or a section that goes nowhere, whose surface would have no direction to face.
        let ribbon = Err(FormRefused::Ribbon { ribbon: 0 });
        let lock = |half_width_meters: f32, ridge_depth: f32| {
            let section = Section::Lock { half_width_meters, half_thickness_meters: 0.01, ridges: 3, ridge_depth };
            refused(|form| form.ribbons[0].section = section)
        };

        assert_eq!(refused(|form| form.ribbons[0].spine.truncate(1)), ribbon);
        assert_eq!(refused(|form| form.ribbons[0].spine[1].at = Vec3::ZERO), ribbon);
        assert_eq!(refused(|form| form.ribbons[0].spine[1].outward = Vec3::ZERO), ribbon);
        assert_eq!(refused(|form| form.ribbons[0].spine[1].scale = -1.0), ribbon);
        assert_eq!(refused(|form| form.ribbons[0].paint.ink = f32::NAN), ribbon);
        assert_eq!(
            refused(|form| form.ribbons[0].section = Section::Sheet { profile_meters: vec![Vec2::ZERO] }),
            ribbon
        );

        // `outward` along the spine at each end, either way, and at a bend, where the spine's own direction is neither
        // of its two sides'.
        let spined = |spine: Vec<(Vec3, Vec3)>| {
            let station = |(at, outward)| Station { at, outward, scale: 1.0, bone: BoneId(0) };
            refused(|form| form.ribbons[0].spine = spine.into_iter().map(station).collect())
        };
        let corner = |outward: Vec3| {
            spined(vec![(Vec3::ZERO, Vec3::Z), (Vec3::Y, outward), (Vec3::new(2.0, 1.0, 0.0), Vec3::Z)])
        };
        assert_eq!(spined(vec![(Vec3::ZERO, Vec3::Y), (Vec3::Y, Vec3::Z)]), ribbon);
        assert_eq!(spined(vec![(Vec3::ZERO, Vec3::Z), (Vec3::Y, Vec3::Y * -1e30)]), ribbon);
        assert_eq!(corner(Vec3::X + Vec3::Y), ribbon);
        assert_eq!(corner(Vec3::X), Ok(()));
        assert_eq!(corner(Vec3::Y), Ok(()));

        // A spine that doubles straight back stands still there, however far back it goes. One that turns sharply passes.
        let folded = |tip: Vec3| spined(vec![(Vec3::ZERO, Vec3::Z), (Vec3::Y, Vec3::Z), (tip, Vec3::Z)]);
        assert_eq!(folded(Vec3::ZERO), ribbon);
        assert_eq!(folded(Vec3::Y * 0.3), ribbon);
        assert_eq!(folded(Vec3::new(0.05, 0.0, 0.0)), Ok(()));

        assert_eq!(lock(0.02, 0.5), Ok(()));
        assert_eq!(lock(0.0, 0.5), ribbon);
        assert_eq!(lock(0.02, 1.5), ribbon);
    }

    #[test]
    fn a_solid_with_no_end_is_refused() {
        // Catches a box with no end given to the extraction, from a plane joined on, or from one an expression puts in
        // place of a shape.
        let node = NodeId(3);

        assert_eq!(
            refused(|form| form.nodes[2] = SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters: 0.0 }),
            Err(FormRefused::Unbounded { node })
        );
        assert_eq!(refused(|form| form.expressions[0].changes[0].to = plane()), Err(FormRefused::Unbounded { node }));
    }

    #[test]
    fn more_than_an_id_can_name_is_refused() {
        // Catches bones past the last id left unchecked, and a list of nodes long enough to stall whoever bakes it.
        let bone = Bone { name: text!("bone"), parent: Parent::Root, rest: RigidPose::IDENTITY };

        assert_eq!(
            refused(|form| form.skeleton.bones = vec![bone; MOST_NAMED + 1]),
            Err(FormRefused::TooMany { part: Part::Bones, given: 65_537 })
        );
        assert_eq!(
            refused(|form| form.nodes = vec![plane(); MOST_NODES + 1]),
            Err(FormRefused::TooMany { part: Part::Nodes, given: 16_385 })
        );
    }
}
