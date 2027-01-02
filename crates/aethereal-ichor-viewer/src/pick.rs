//! Shared formatting of 3D [`Picked`] hits for viewer pin inspection and tooltips.

use aethereal_data::{Str, text};
use aethereal_ichor_mesh::{Layer, PartLabel};
use aethereal_ichor_render::{EntityHit, GroundHit, GroundSurface, Picked, PickedBone};
use alloc::vec;
use alloc::vec::Vec;

/// Semantic summary and structured key-value fields extracted from a 3D [`Picked`] hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickDescription {
    /// No 3D surface was hit.
    Miss,
    /// A 3D entity or ground surface was hit.
    Hit {
        /// Compact human-readable hit description naming the piece, bone, material, or ground cell.
        summary: Str,
        /// Structured key-value fields for inspection tooltips and context panels.
        fields: Vec<(Str, Str)>,
    },
}

/// Human-readable label for a [`PartLabel`].
#[must_use]
pub fn part_label_text(label: &PartLabel) -> Str {
    match label {
        PartLabel::SculptPiece(name) => name.clone(),
        PartLabel::FormLayer(Layer::Solid) => Str::from_static("Solid"),
        PartLabel::FormLayer(Layer::Sheet) => Str::from_static("Sheet"),
        PartLabel::FormLayer(Layer::Veil) => Str::from_static("Veil"),
    }
}

/// Formats a [`Picked`] hit into a compact summary and structured `(key, value)` fields so viewers share one canonical
/// semantic representation.
#[must_use]
pub fn describe_pick_fields(picked: &Picked) -> PickDescription {
    match picked {
        Picked::Miss => PickDescription::Miss,
        Picked::Entity(EntityHit { entity, part, material, bone, world_position_meters, distance_meters }) => {
            let part_text = part_label_text(part);
            let summary = match bone {
                PickedBone::Weighted { name, .. } => text!("{part_text} · {name} · mat {}", material.0),
                PickedBone::Unweighted => text!("{part_text} · mat {}", material.0),
            };
            let mut fields = vec![
                (Str::from_static("hit_kind"), Str::from_static("entity")),
                (Str::from_static("entity_id"), text!("{}", entity.0)),
                (Str::from_static("part"), part_text),
                (Str::from_static("material_id"), text!("{}", material.0)),
            ];
            if let PickedBone::Weighted { id, name, .. } = bone {
                fields.push((Str::from_static("bone_name"), name.clone()));
                fields.push((Str::from_static("bone_id"), text!("{}", id.0)));
            }
            fields.push((
                Str::from_static("world_pos_meters"),
                text!("{:.3}, {:.3}, {:.3}", world_position_meters.x, world_position_meters.y, world_position_meters.z),
            ));
            fields.push((Str::from_static("distance_meters"), text!("{distance_meters:.3}")));

            PickDescription::Hit { summary, fields }
        }
        Picked::Ground(GroundHit { surface, world_position_meters, world_normal, distance_meters }) => {
            let (summary, cell_text, material_field) = match surface {
                GroundSurface::TerrainCell { column, row, material } => (
                    text!("ground ({column}, {row}) · mat {}", material.0),
                    text!("{column}, {row}"),
                    Some(text!("{}", material.0)),
                ),
                GroundSurface::LevelPlane => {
                    (Str::from_static("ground · level plane"), Str::from_static("level_plane"), None)
                }
            };
            let mut fields = vec![
                (Str::from_static("hit_kind"), Str::from_static("ground")),
                (Str::from_static("ground_cell"), cell_text),
            ];
            if let Some(mat) = material_field {
                fields.push((Str::from_static("material_id"), mat));
            }
            fields.push((
                Str::from_static("world_pos_meters"),
                text!("{:.3}, {:.3}, {:.3}", world_position_meters.x, world_position_meters.y, world_position_meters.z),
            ));
            fields.push((
                Str::from_static("world_normal"),
                text!("{:.3}, {:.3}, {:.3}", world_normal.x, world_normal.y, world_normal.z),
            ));
            fields.push((Str::from_static("distance_meters"), text!("{distance_meters:.3}")));

            PickDescription::Hit { summary, fields }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_ichor_render::EntityId;
    use aethereal_ichor_sdf::{BoneId, MaterialId};
    use aethereal_math::Vec3;

    #[test]
    fn describe_pick_fields_formats_entity_ground_and_miss() {
        // Catches missing or mistyped semantic pin fields across Entity, Ground, and Miss hits.
        assert_eq!(describe_pick_fields(&Picked::Miss), PickDescription::Miss);

        let entity_pick = Picked::Entity(EntityHit {
            entity: EntityId(2),
            part: PartLabel::SculptPiece(text!("helmet")),
            material: MaterialId(5),
            bone: PickedBone::Weighted { id: BoneId(3), name: text!("neck"), distance_meters: 0.12 },
            world_position_meters: Vec3::new(1.0, 1.5, -0.25),
            distance_meters: 2.75,
        });
        match describe_pick_fields(&entity_pick) {
            PickDescription::Hit { summary, fields } => {
                assert_eq!(summary, text!("helmet · neck · mat 5"));
                assert!(fields.contains(&(Str::from_static("hit_kind"), Str::from_static("entity"))));
                assert!(fields.contains(&(Str::from_static("part"), text!("helmet"))));
                assert!(fields.contains(&(Str::from_static("bone_name"), text!("neck"))));
                assert!(fields.contains(&(Str::from_static("bone_id"), text!("3"))));
                assert!(fields.contains(&(Str::from_static("material_id"), text!("5"))));
                assert!(fields.contains(&(Str::from_static("world_pos_meters"), text!("1.000, 1.500, -0.250"))));
                assert!(fields.contains(&(Str::from_static("distance_meters"), text!("2.750"))));
            }
            PickDescription::Miss => panic!("expected Hit for Entity"),
        }

        let ground_pick = Picked::Ground(GroundHit {
            surface: GroundSurface::TerrainCell { column: 2, row: 4, material: MaterialId(1) },
            world_position_meters: Vec3::new(0.5, 0.0, 3.0),
            world_normal: Vec3::Y,
            distance_meters: 4.2,
        });
        match describe_pick_fields(&ground_pick) {
            PickDescription::Hit { summary, fields } => {
                assert_eq!(summary, text!("ground (2, 4) · mat 1"));
                assert!(fields.contains(&(Str::from_static("hit_kind"), Str::from_static("ground"))));
                assert!(fields.contains(&(Str::from_static("ground_cell"), text!("2, 4"))));
                assert!(fields.contains(&(Str::from_static("material_id"), text!("1"))));
                assert!(fields.contains(&(Str::from_static("world_normal"), text!("0.000, 1.000, 0.000"))));
                assert!(fields.contains(&(Str::from_static("distance_meters"), text!("4.200"))));
            }
            PickDescription::Miss => panic!("expected Hit for Ground"),
        }

        let plane_pick = Picked::Ground(GroundHit {
            surface: GroundSurface::LevelPlane,
            world_position_meters: Vec3::ZERO,
            world_normal: Vec3::Y,
            distance_meters: 1.0,
        });
        match describe_pick_fields(&plane_pick) {
            PickDescription::Hit { summary, fields } => {
                assert_eq!(summary, Str::from_static("ground · level plane"));
                assert!(fields.contains(&(Str::from_static("ground_cell"), Str::from_static("level_plane"))));
            }
            PickDescription::Miss => panic!("expected Hit for LevelPlane"),
        }
    }
}
