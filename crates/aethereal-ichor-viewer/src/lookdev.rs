//! Procedural multi-material shader-ball showcase [`Form`] for lookdev material inspection.

use aethereal_data::text;
use aethereal_ichor_render::{Material, Medium};
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_math::{Aabb, Quat, Vec3};
use alloc::vec::Vec;

/// Maximum number of material swatch spheres placed in one lookdev showcase grid.
pub const MAX_LOOKDEV_SWATCHES: usize = 16;

/// Maximum columns across the lookdev swatch grid.
const MAX_COLUMNS: usize = 4;

/// Radius of each lookdev swatch sphere, in metres.
const SWATCH_RADIUS_METERS: f32 = 0.24;

/// Centre-to-centre distance between adjacent swatch spheres, in metres.
const SWATCH_SPACING_METERS: f32 = 0.68;

/// Clearance between the floor plane and the bottom of the lowest swatch row, in metres.
const FLOOR_CLEARANCE_METERS: f32 = 0.10;

/// Procedural lookdev showcase geometry ready to enter on a [`Stage`](aethereal_ichor_render::Stage) as a static prop.
#[derive(Debug, Clone, PartialEq)]
pub struct LookdevShowcase {
    /// SDF form holding one smooth sphere per displayed material slot.
    pub form: Form,
    /// Tight world-space bounding box enclosing every swatch sphere, for camera framing.
    pub bounds: Aabb,
    /// Number of swatch spheres generated (at most [`MAX_LOOKDEV_SWATCHES`]).
    pub swatch_count: u32,
}

/// Fallback neutral material used when a material bundle contains an empty list.
#[must_use]
pub const fn default_lookdev_material() -> Material {
    Material {
        medium: Medium::Stone,
        roughness: 0.55,
        cover: 0.0,
        base: Vec3::new(0.72, 0.70, 0.66),
        granulation: 0.35,
        emission: Vec3::ZERO,
        rim: 0.2,
        sway_meters: 0.0,
    }
}

/// Builds a tidy upright grid of smooth SDF spheres — one sphere per material up to [`MAX_LOOKDEV_SWATCHES`] — where
/// sphere `i` is bound to `MaterialId(i)` and named bone `material_{i}` so `Stage::Pick` identifies every swatch.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "swatch grid indices are at most MAX_LOOKDEV_SWATCHES")]
pub fn build_lookdev_form(material_count: usize) -> LookdevShowcase {
    let displayed = material_count.clamp(1, MAX_LOOKDEV_SWATCHES);
    let total_materials = u16::try_from(material_count.max(1)).unwrap_or(u16::MAX);
    let columns = displayed.min(MAX_COLUMNS);
    let rows = displayed.div_ceil(columns);

    let mut bones = Vec::with_capacity(displayed);
    let mut nodes = Vec::with_capacity(displayed);
    let mut solids = Vec::with_capacity(displayed);
    let mut bounds = Aabb::EMPTY;

    let half_width = (columns.saturating_sub(1) as f32) * SWATCH_SPACING_METERS * 0.5;
    let base_y = FLOOR_CLEARANCE_METERS + SWATCH_RADIUS_METERS;
    let radius_vec = Vec3::splat(SWATCH_RADIUS_METERS);

    for index in 0..displayed {
        let column = index % columns;
        let row = index / columns;
        let x = (column as f32).mul_add(SWATCH_SPACING_METERS, -half_width);
        let y = ((rows - 1 - row) as f32).mul_add(SWATCH_SPACING_METERS, base_y);
        let center = Vec3::new(x, y, 0.0);

        let parent = if index == 0 {
            Parent::Root
        } else {
            Parent::Bone(BoneId(0))
        };
        let bone_id = BoneId(u16::try_from(index).unwrap_or(u16::MAX));
        let node_id = NodeId(u32::try_from(index).unwrap_or(u32::MAX));
        let material_id = MaterialId(u16::try_from(index).unwrap_or(u16::MAX));

        bones.push(Bone {
            name: text!("material_{index}"),
            parent,
            rest: RigidPose { rotation: Quat::IDENTITY, translation: center },
        });
        nodes.push(SdfNode::Shape {
            shape: Shape::RoundCone {
                from: center,
                to: center,
                from_radius_meters: SWATCH_RADIUS_METERS,
                to_radius_meters: SWATCH_RADIUS_METERS,
            },
            paint: Paint { material: material_id, pigment: [0; 4], ink: 0.0 },
            bone: bone_id,
        });
        solids.push(Solid::new(node_id));
        bounds = bounds.including(center - radius_vec).including(center + radius_vec);
    }

    let swatch_count = u32::try_from(if material_count == 0 {
        0
    } else {
        displayed
    })
    .unwrap_or(u32::MAX);
    let form = Form {
        skeleton: Skeleton { bones },
        materials: total_materials,
        nodes,
        solids,
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    };

    LookdevShowcase { form, bounds, swatch_count }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookdev_form_checks_cleanly_for_empty_small_grid_and_capped_palettes() {
        // Catches invalid SDF forms, wrong material-count headers, or broken swatch capping on large palettes.
        for (input, expected_swatches, expected_materials) in
            [(0, 0, 1), (1, 1, 1), (3, 3, 3), (4, 4, 4), (9, 9, 9), (16, 16, 16), (24, 16, 24)]
        {
            let showcase = build_lookdev_form(input);
            assert_eq!(showcase.form.check(), Ok(()), "count {input} must produce valid Form");
            assert_eq!(showcase.swatch_count, expected_swatches);
            assert_eq!(showcase.form.materials, expected_materials);
            assert!(!showcase.bounds.is_empty());
            assert!(showcase.bounds.min.y > 0.0, "swatches must sit cleanly above y=0");
            for (index, node) in showcase.form.nodes.iter().enumerate() {
                match node {
                    SdfNode::Shape { paint, bone, .. } => {
                        assert_eq!(paint.material, MaterialId(u16::try_from(index).expect("swatch index fits in u16")));
                        assert_eq!(*bone, BoneId(u16::try_from(index).expect("swatch index fits in u16")));
                    }
                    other => panic!("expected Shape node, got {other:?}"),
                }
            }
        }
    }
}
