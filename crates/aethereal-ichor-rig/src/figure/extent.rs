use aethereal_ichor_sdf::{Form, Ribbon, RigidPose, SdfNode, Section, Shape};
use aethereal_math::{Aabb, Vec3};
use alloc::vec;
use alloc::vec::Vec;

/// What of `form` each of its bones pulls, in rest space, in any of its expressions: a box about its shapes, wider by the
/// form's widest blend, as that is how far past a shape a join lets it pull, and about the ribbons it carries.
pub fn extents(form: &Form) -> Vec<Aabb> {
    let changed = form.expressions.iter().flat_map(|expression| expression.changes.iter().map(|change| &change.to));
    let nodes = form.nodes.iter().chain(changed);
    let blend = nodes.clone().map(blend_of).fold(0.0, f32::max);
    let mut extents = vec![Aabb::EMPTY; form.skeleton.bones.len()];
    for node in nodes {
        if let SdfNode::Shape { shape, bone, .. } = node {
            let extent = &mut extents[usize::from(bone.0)];
            *extent = extent.union(grown(bounds(shape), blend));
        }
    }
    for ribbon in &form.ribbons {
        let width = width_of(ribbon);
        for pair in ribbon.spine.windows(2) {
            // The spine bows out between two stations, by less than the way from one to the next.
            let slack = (pair[1].at - pair[0].at).length() * 0.25;
            let span = pair.iter().fold(Aabb::EMPTY, |span, station| {
                let reach = Vec3::splat(width * station.scale + slack);
                span.including(station.at - reach).including(station.at + reach)
            });
            for station in pair {
                let extent = &mut extents[usize::from(station.bone.0)];
                *extent = extent.union(span);
            }
        }
    }
    extents
}

/// The box about what `pose` makes of `extent`.
pub fn moved(extent: Aabb, pose: RigidPose) -> Aabb {
    extent.corners().iter().fold(Aabb::EMPTY, |bounds, corner| bounds.including(pose.apply(*corner)))
}

fn blend_of(node: &SdfNode) -> f32 {
    match node {
        SdfNode::Join { blend_meters, .. } | SdfNode::Carve { blend_meters, .. } => *blend_meters,
        SdfNode::Shape { .. } | SdfNode::Clay { .. } => 0.0,
    }
}

fn grown(bounds: Aabb, by: f32) -> Aabb {
    Aabb { min: bounds.min - Vec3::splat(by), max: bounds.max + Vec3::splat(by) }
}

fn bounds(shape: &Shape) -> Aabb {
    match shape {
        Shape::RoundCone { from, to, from_radius_meters, to_radius_meters } => {
            grown(Aabb::EMPTY.including(*from), *from_radius_meters)
                .union(grown(Aabb::EMPTY.including(*to), *to_radius_meters))
        }
        Shape::Ellipsoid { at, radii_meters } => moved(Aabb::from_half_extents(*radii_meters), at.normalize()),
        Shape::RoundBox { at, half_extents_meters, .. } => {
            moved(Aabb::from_half_extents(*half_extents_meters), at.normalize())
        }
        // One without an end only ever cuts, and a cutter pulls nothing.
        Shape::HalfSpace { .. } => Aabb::EMPTY,
    }
}

/// The farthest a ribbon's section reaches from its spine.
fn width_of(ribbon: &Ribbon) -> f32 {
    match &ribbon.section {
        Section::Lock { half_width_meters, half_thickness_meters, .. } => half_width_meters.max(*half_thickness_meters),
        Section::Sheet { profile_meters } => profile_meters.iter().map(|point| point.length()).fold(0.0, f32::max),
    }
}
