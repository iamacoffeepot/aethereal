//! Texture-first 3D semantic picking on [`Stage`](crate::Stage) via GPU `Census` + `near` depth readback.

use crate::EntityId;
use crate::performer::Cut;
use aethereal_data::{Plain, Str, text};
use aethereal_ichor_mesh::{Layer, PartLabel};
use aethereal_ichor_rig::{DualQuat, Posed};
use aethereal_ichor_sdf::{Bone, BoneId, Facet, Heights, MaterialId, Terrain};
use aethereal_math::{Aabb, Mat4, Vec2, Vec3};

/// Asks a [`Stage`](crate::Stage) which rendered surface lies beneath normalized viewport coordinates `uv`.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.pick")]
pub struct Pick {
    /// Normalized viewport coordinates in `0.0..=1.0`, top-left `(0, 0)` to bottom-right `(1, 1)`.
    pub uv: Vec2,
}

/// What [`Pick`] is answered with.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.render.picked")]
pub enum Picked {
    /// Sky, background, out-of-range coordinates, suspended stage, or unreadable frame targets.
    Miss,
    /// A rendered character or landmark entity.
    Entity(EntityHit),
    /// The rendered ground plane or terrain.
    Ground(GroundHit),
}

/// Semantic hit on a rendered [`EntityId`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.render.entity_hit")]
pub struct EntityHit {
    pub entity: EntityId,
    pub part: PartLabel,
    pub material: MaterialId,
    pub bone: PickedBone,
    pub world_position_meters: Vec3,
    pub distance_meters: f32,
}

/// Nearest posed bone to a picked world position, when the entity has a skeleton.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.render.picked_bone")]
pub enum PickedBone {
    /// The entity has no posed bones.
    Unweighted,
    /// The closest posed bone in world space.
    Weighted { id: BoneId, name: Str, distance_meters: f32 },
}

/// Semantic hit on the stage's ground.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.ground_hit")]
pub struct GroundHit {
    pub surface: GroundSurface,
    pub world_position_meters: Vec3,
    pub world_normal: Vec3,
    pub distance_meters: f32,
}

/// Which ground surface was struck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.ground_surface")]
pub enum GroundSurface {
    /// Flat fallback plane at height 0 when outside terrain bounds.
    LevelPlane,
    /// One cell of the rendered [`Terrain`].
    TerrainCell { column: u32, row: u32, material: MaterialId },
}

/// Whether a [`Cut`] is drawn with one material (every `Sculpt::Piece` and single-material layers) or several.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.cut_material")]
pub enum CutMaterial {
    Single(MaterialId),
    Mixed,
}

/// Decoded contents of one `Census` pass `u32` word (`shaders/whose.wesl`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CensusPixel {
    /// `0`: nothing was drawn at this pixel.
    Miss,
    /// The ground (`entity_number == 0`) with its material index.
    Ground { material: MaterialId },
    /// A rendered entity (`entity_number > 0`) with its material index.
    Entity { entity: EntityId, material: MaterialId },
}

/// Decodes a `Census` pass pixel word packed by `shaders/whose.wesl`:
/// `0` is a miss, bits `16..32` hold `entity_number`, and bits `8..16` hold `1 + material % 255`.
#[must_use]
pub const fn decode_census_word(word: u32) -> CensusPixel {
    if word == 0 {
        return CensusPixel::Miss;
    }
    let material_bits = (word >> 8) & 0xff;
    if material_bits == 0 {
        return CensusPixel::Miss;
    }
    let entity_number = (word >> 16) as u16;
    let material = MaterialId((material_bits - 1) as u16);
    if entity_number == 0 {
        CensusPixel::Ground { material }
    } else {
        CensusPixel::Entity { entity: EntityId(entity_number), material }
    }
}

/// Converts normalized viewport coordinates `uv` in `0.0..=1.0` into a clamped pixel coordinate `(x, y)` inside
/// `width x height`, returning `None` when `uv` is non-finite, out of range, or the viewport is empty.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "viewport dimensions fit comfortably in f32")]
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to [0, side - 1]")]
pub fn uv_to_pixel(uv: Vec2, width: u32, height: u32) -> Option<(u32, u32)> {
    let valid_uv = uv.x.is_finite() && uv.y.is_finite() && (0.0..=1.0).contains(&uv.x) && (0.0..=1.0).contains(&uv.y);
    if !valid_uv || width == 0 || height == 0 {
        return None;
    }
    let x = ((uv.x * width as f32).floor() as u32).min(width - 1);
    let y = ((uv.y * height as f32).floor() as u32).min(height - 1);

    Some((x, y))
}

/// Unprojects normalized top-left viewport coordinates `uv` and a `wgpu` NDC depth in `0.0..=1.0` through
/// `inverse_view_projection`, returning `(world_position_meters, distance_meters)` from `eye_meters`.
#[must_use]
pub fn unproject_depth(
    uv: Vec2,
    depth_ndc: f32,
    inverse_view_projection: Mat4,
    eye_meters: Vec3,
) -> Option<(Vec3, f32)> {
    if !(uv.x.is_finite() && uv.y.is_finite() && depth_ndc.is_finite()) {
        return None;
    }
    let ndc = Vec3::new(uv.x.mul_add(2.0, -1.0), uv.y.mul_add(-2.0, 1.0), depth_ndc);
    let world_position_meters = inverse_view_projection.project_point(ndc)?;
    let is_finite = world_position_meters.x.is_finite()
        && world_position_meters.y.is_finite()
        && world_position_meters.z.is_finite();
    if !is_finite {
        return None;
    }
    let distance_meters = (world_position_meters - eye_meters).length();

    Some((world_position_meters, distance_meters))
}

/// Finds the nearest posed bone to `world_position_meters` by transforming each bone's rest position through its live
/// [`DualQuat`].
#[must_use]
pub fn nearest_posed_bone(bones: &[Bone], palette: &[DualQuat], world_position_meters: Vec3) -> PickedBone {
    let mut best: Option<(u16, f32)> = None;
    for (index, (bone, transform)) in bones.iter().zip(palette).enumerate() {
        let Ok(id) = u16::try_from(index) else {
            break;
        };
        let joint_world = transform.point(bone.rest.translation);
        let distance_meters = (joint_world - world_position_meters).length();
        if !distance_meters.is_finite() {
            continue;
        }
        if best.is_none_or(|(_, best_distance)| distance_meters < best_distance) {
            best = Some((id, distance_meters));
        }
    }

    match best {
        Some((id, distance_meters)) => {
            PickedBone::Weighted { id: BoneId(id), name: bones[usize::from(id)].name.clone(), distance_meters }
        }
        None => PickedBone::Unweighted,
    }
}

/// Selects the best [`PartLabel`] among `cuts` for a hit at `world_position_meters` with `material`.
///
/// Prefers cuts whose [`CutMaterial`] matches `material` (exact `Single` before `Mixed`) and whose posed world [`Aabb`]
/// contains `world_position_meters` (tie-breaking by smallest distance to the posed AABB center), falling back to the
/// nearest matching-material cut, then the nearest cut overall.
#[must_use]
pub fn best_cut_label(cuts: &[Cut], posed: &Posed, material: MaterialId, world_position_meters: Vec3) -> PartLabel {
    let mut best: Option<(u8, f32, f32, usize)> = None;
    for (index, cut) in cuts.iter().enumerate() {
        let bounds = cut_world_bounds(cut, posed);
        let surface_distance = aabb_distance(bounds, world_position_meters);
        let center_distance = (bounds.center() - world_position_meters).length();
        let inside = !bounds.is_empty() && bounds.contains_point(world_position_meters);
        let tier = match (cut.material, inside) {
            (CutMaterial::Single(cut_mat), true) if cut_mat == material => 0_u8,
            (CutMaterial::Mixed, true) => 1_u8,
            (CutMaterial::Single(cut_mat), false) if cut_mat == material => 2_u8,
            (CutMaterial::Mixed, false) => 3_u8,
            (CutMaterial::Single(_), _) => 4_u8,
        };
        let is_better = match best {
            None => true,
            Some((best_tier, best_surface, best_center, _)) => {
                (tier < best_tier)
                    || (tier == best_tier
                        && (surface_distance < best_surface
                            || (surface_distance == best_surface && center_distance < best_center)))
            }
        };
        if is_better {
            best = Some((tier, surface_distance, center_distance, index));
        }
    }

    best.map_or(PartLabel::FormLayer(Layer::Solid), |(_, _, _, index)| cuts[index].label.clone())
}

/// Enriches a ground hit against `terrain`, querying [`Heights::facet`] for the exact cell, material, and triangle
/// normal, or falling back to [`GroundSurface::LevelPlane`] outside the terrain bounds.
#[must_use]
pub fn enrich_ground_hit(terrain: &Terrain, world_position_meters: Vec3, distance_meters: f32) -> GroundHit {
    if let Ok(heights) = Heights::new(terrain) {
        if let (Facet::On { corners, paint }, Some((column, row))) =
            (heights.facet(world_position_meters), terrain_cell_at(terrain, world_position_meters))
        {
            let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
            let world_normal = if normal.length_squared() > 0.0 {
                normal.normalize()
            } else {
                Vec3::Y
            };
            return GroundHit {
                surface: GroundSurface::TerrainCell { column, row, material: paint.material },
                world_position_meters,
                world_normal,
                distance_meters,
            };
        }
    }

    GroundHit { surface: GroundSurface::LevelPlane, world_position_meters, world_normal: Vec3::Y, distance_meters }
}

/// Human-readable static name for a mesh draw [`Layer`].
#[must_use]
pub const fn layer_name(layer: Layer) -> Str {
    match layer {
        Layer::Solid => Str::from_static("Solid"),
        Layer::Sheet => Str::from_static("Sheet"),
        Layer::Veil => Str::from_static("Veil"),
    }
}

/// Human-readable name for a [`PartLabel`].
#[must_use]
pub fn part_label_name(label: &PartLabel) -> Str {
    match label {
        PartLabel::FormLayer(layer) => layer_name(*layer),
        PartLabel::SculptPiece(name) => name.clone(),
    }
}

/// Formats a [`PartLabel`] for structured inspector properties.
#[must_use]
pub fn part_label_property(label: &PartLabel) -> Str {
    match label {
        PartLabel::FormLayer(layer) => text!("FormLayer({})", layer_name(*layer)),
        PartLabel::SculptPiece(name) => text!("SculptPiece({name})"),
    }
}

/// Computes the posed world bounds of `cut`, falling back to `posed.bounds` when `cut` has empty bounds.
fn cut_world_bounds(cut: &Cut, posed: &Posed) -> Aabb {
    let moved = cut.moved(posed);
    if moved.is_empty() {
        posed.bounds
    } else {
        moved
    }
}

/// Euclidean distance from `point` to the nearest point inside `bounds` (`0.0` when inside, `f32::INFINITY` when empty).
fn aabb_distance(bounds: Aabb, point: Vec3) -> f32 {
    if bounds.is_empty() {
        return f32::INFINITY;
    }
    (point.max(bounds.min).min(bounds.max) - point).length()
}

/// Computes the terrain grid `(column, row)` containing `at`, matching `Heights::facet` boundary semantics.
fn terrain_cell_at(terrain: &Terrain, at: Vec3) -> Option<(u32, u32)> {
    if !(terrain.cell_meters.is_finite() && terrain.cell_meters > 0.0) || terrain.columns < 2 {
        return None;
    }
    let columns = terrain.columns as usize;
    let rows = terrain.heights_meters.len() / columns;
    if rows < 2 {
        return None;
    }
    let from = (at - terrain.corner) / terrain.cell_meters;
    let column = cell_index_along(from.x, columns)?;
    let row = cell_index_along(from.z, rows)?;

    Some((column, row))
}

#[expect(clippy::cast_precision_loss, reason = "grid dimensions fit comfortably in f32")]
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to [0, last - 1]")]
fn cell_index_along(from: f32, corners: usize) -> Option<u32> {
    let last = corners.checked_sub(1)?;
    if !(0.0..=last as f32).contains(&from) {
        return None;
    }
    let max_cell = u32::try_from(last.saturating_sub(1)).unwrap_or(u32::MAX);
    Some((from.floor() as u32).min(max_cell))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::Scene;
    use crate::{Look, StorybookMood};
    use aethereal_ichor_mesh::BakedLevel;
    use aethereal_ichor_sdf::{Paint, Parent, RigidPose};
    use aethereal_math::Quat;

    /// Mirrors `shaders/whose.wesl::whose` so decode parity is verified directly against the WGSL bit packing.
    fn pack_whose(entity: u32, material: u32, glows: bool, line: f32) -> u32 {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to [0, 127]")]
        let ink = (line.clamp(0.0, 1.0) * 127.0).round() as u32;
        let glow_bit = if glows {
            0x80_u32
        } else {
            0_u32
        };
        (entity << 16) | ((1 + material % 255) << 8) | glow_bit | ink
    }

    #[test]
    fn decode_census_word_matches_whose_wesl_packing() {
        // Catches off-by-one material decoding, ground vs sky confusion at entity 0, or bit-mask corruption from glow/ink.
        assert_eq!(decode_census_word(0), CensusPixel::Miss);
        assert_eq!(decode_census_word(0x0001_007f), CensusPixel::Miss);

        let ground_zero = pack_whose(0, 0, false, 0.5);
        assert_ne!(ground_zero, 0);
        assert_eq!(decode_census_word(ground_zero), CensusPixel::Ground { material: MaterialId(0) });

        let ground_high = pack_whose(0, 254, true, 1.0);
        assert_eq!(decode_census_word(ground_high), CensusPixel::Ground { material: MaterialId(254) });

        let entity_one = pack_whose(1, 7, true, 0.25);
        assert_eq!(
            decode_census_word(entity_one),
            CensusPixel::Entity { entity: EntityId(1), material: MaterialId(7) }
        );

        let entity_max = pack_whose(u32::from(u16::MAX), 255, false, 0.0);
        assert_eq!(
            decode_census_word(entity_max),
            CensusPixel::Entity { entity: EntityId(u16::MAX), material: MaterialId(0) }
        );
    }

    #[test]
    fn unproject_depth_round_trips_against_scene_clip_from_world() {
        // Catches Y-flip bugs, depth range mismatch ([-1, 1] vs wgpu [0, 1]), or view-matrix inversion bugs.
        let rotation = Quat::from_axis_angle(Vec3::Y, 0.42) * Quat::from_axis_angle(Vec3::X, -0.25);
        let look = Look {
            eye: RigidPose { rotation, translation: Vec3::new(1.5, 1.8, 3.2) },
            vertical_radians: 0.8,
            near_meters: 0.1,
            far_meters: 50.0,
        };
        let mut scene = Scene::new(StorybookMood::default(), look);
        scene.resize(640, 480);

        let vp = scene.clip_from_world();
        let inv = vp.inverse().expect("scene clip_from_world must invert");
        let eye = scene.look.eye.translation;

        let samples = [
            Vec3::new(0.0, 0.9, 0.0),
            Vec3::new(-0.8, 1.5, -0.5),
            Vec3::new(0.9, 0.3, 0.4),
            Vec3::new(0.2, 1.2, -4.0),
            Vec3::new(-0.3, 0.7, 2.5),
        ];

        for world in samples {
            let clip = vp.project_point(world).expect("sample in frustum");
            assert!((0.0..=1.0).contains(&clip.z), "wgpu depth in 0..=1, got {}", clip.z);
            let uv = Vec2::new((clip.x + 1.0) * 0.5, (1.0 - clip.y) * 0.5);
            let (recovered, distance) = unproject_depth(uv, clip.z, inv, eye).expect("unproject succeeds");
            assert!((recovered - world).length() < 1e-4, "round-trip drifted: expected {world:?}, got {recovered:?}");
            let expected_distance = (world - eye).length();
            assert!((distance - expected_distance).abs() < 1e-4);
        }

        assert_eq!(unproject_depth(Vec2::new(f32::NAN, 0.5), 0.5, inv, eye), None);
        assert_eq!(uv_to_pixel(Vec2::new(-0.01, 0.5), 100, 100), None);
        assert_eq!(uv_to_pixel(Vec2::new(1.01, 0.5), 100, 100), None);
        assert_eq!(uv_to_pixel(Vec2::new(0.0, 0.0), 100, 50), Some((0, 0)));
        assert_eq!(uv_to_pixel(Vec2::new(1.0, 1.0), 100, 50), Some((99, 49)));
    }

    #[test]
    fn nearest_posed_bone_transforms_rest_positions_by_live_palette() {
        // Catches querying rest-space bone positions instead of live posed world positions.
        let bones = vec![
            Bone { name: text!("root"), parent: Parent::Root, rest: RigidPose::IDENTITY },
            Bone {
                name: text!("head"),
                parent: Parent::Bone(BoneId(0)),
                rest: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(0.0, 1.6, 0.0) },
            },
        ];
        let shifted = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(4.0, 0.0, -2.0) };
        let palette = vec![DualQuat::from_pose(shifted), DualQuat::from_pose(shifted)];

        let hit = nearest_posed_bone(&bones, &palette, Vec3::new(4.05, 1.58, -1.95));
        match hit {
            PickedBone::Weighted { id, name, distance_meters } => {
                assert_eq!(id, BoneId(1));
                assert_eq!(name, text!("head"));
                assert!(distance_meters < 0.1);
            }
            PickedBone::Unweighted => panic!("expected weighted bone"),
        }

        assert_eq!(nearest_posed_bone(&[], &[], Vec3::ZERO), PickedBone::Unweighted);
    }

    #[test]
    fn best_cut_label_prefers_matching_single_material_inside_posed_bounds() {
        // Catches mixed form layers shadowing a single-material sculpt piece whose posed bounds contain the hit.
        let level = vec![BakedLevel { error_meters: 0.0, first_index: 0, indices: 3 }];
        let body = Cut {
            layer: Layer::Solid,
            label: PartLabel::FormLayer(Layer::Solid),
            material: CutMaterial::Mixed,
            spans: Vec::new(),
            levels: level.clone(),
            drawn: 0,
            bone: BoneId(0),
            bounds: Aabb { min: Vec3::new(-0.5, 0.0, -0.5), max: Vec3::new(0.5, 1.8, 0.5) },
        };
        let visor = Cut {
            layer: Layer::Veil,
            label: PartLabel::SculptPiece(text!("visor")),
            material: CutMaterial::Single(MaterialId(4)),
            spans: Vec::new(),
            levels: level,
            drawn: 0,
            bone: BoneId(0),
            bounds: Aabb { min: Vec3::new(-0.2, 1.4, -0.2), max: Vec3::new(0.2, 1.7, 0.2) },
        };
        let posed = Posed {
            palette: vec![DualQuat::from_pose(RigidPose {
                rotation: Quat::IDENTITY,
                translation: Vec3::new(2.0, 0.0, 0.0),
            })],
            ..Posed::EMPTY
        };

        let label = best_cut_label(&[body, visor], &posed, MaterialId(4), Vec3::new(2.0, 1.55, 0.0));
        assert_eq!(label, PartLabel::SculptPiece(text!("visor")));
    }

    #[test]
    fn enrich_ground_hit_resolves_sloped_terrain_cell_and_normal() {
        // Catches wrong cell indexing, inverted normal winding, or missing level-plane fallback outside terrain.
        let terrain = Terrain {
            corner: Vec3::new(-2.0, 0.0, -2.0),
            cell_meters: 2.0,
            columns: 3,
            heights_meters: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 2.0],
            materials: 4,
            paints: vec![
                Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 },
                Paint { material: MaterialId(1), pigment: [0; 4], ink: 0.0 },
                Paint { material: MaterialId(2), pigment: [0; 4], ink: 0.0 },
                Paint { material: MaterialId(3), pigment: [0; 4], ink: 0.0 },
            ],
        };

        let hit = enrich_ground_hit(&terrain, Vec3::new(1.0, 1.25, 1.0), 3.5);
        assert_eq!(hit.surface, GroundSurface::TerrainCell { column: 1, row: 1, material: MaterialId(3) });
        assert!(hit.world_normal.y > 0.5, "normal must point upward: {:?}", hit.world_normal);
        assert!((hit.world_normal.length() - 1.0).abs() < 1e-5);
        assert_eq!(hit.distance_meters, 3.5);

        let outside = enrich_ground_hit(&terrain, Vec3::new(20.0, 0.0, 20.0), 25.0);
        assert_eq!(outside.surface, GroundSurface::LevelPlane);
        assert_eq!(outside.world_normal, Vec3::Y);
    }
}
