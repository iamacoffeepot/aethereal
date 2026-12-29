use super::*;
use crate::unpack_direction;
use aethereal_ichor_sdf::{BoneId, MaterialId, Paint, Section, Surface};
use aethereal_math::{Vec2, Vec3};
use std::collections::BTreeMap;

const DETAIL: Detail = Detail { cell_meters: 0.01, halvings: 1 };

const LOCK: Section =
    Section::Lock { half_width_meters: 0.02, half_thickness_meters: 0.01, ridges: 4, ridge_depth: 0.2 };

fn station(at: [f32; 3], outward: Vec3, scale: f32, bone: u16) -> Station {
    Station { at: Vec3::from_array(at), outward, scale, bone: BoneId(bone) }
}

fn ribbon(spine: Vec<Station>, section: Section) -> Ribbon {
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 1.0 };
    Ribbon { spine, section, paint, surface: Surface::Opaque }
}

fn sheet() -> Section {
    Section::Sheet { profile_meters: vec![Vec2::new(-0.05, 0.0), Vec2::ZERO, Vec2::new(0.05, 0.0)] }
}

/// `ribbon` swept to its end, a few rings at a time.
fn swept(ribbon: &Ribbon, detail: Detail) -> Result<SolidMesh, BakeRefused> {
    let mut sweep = Sweep::new(ribbon, detail)?;
    while sweep.advance(ribbon, &mut Work::slab(3))? == Progress::More {}
    Ok(sweep.mesh().clone())
}

/// The triangles that face the other way from the normals at their corners.
fn turned(mesh: &SolidMesh) -> usize {
    let triangles = mesh.indices.chunks_exact(3);
    let corners = triangles.map(|triangle| [0, 1, 2].map(|corner| mesh.vertices[triangle[corner] as usize]));
    corners
        .filter(|[one, two, three]| {
            let facing = (two.position - one.position).cross(three.position - one.position);
            let normals = [one, two, three].map(|corner| unpack_direction(corner.normal));
            facing.dot(normals[0] + normals[1] + normals[2]) <= 0.0
        })
        .count()
}

/// The edges walked more one way than the other.
fn open_edges(mesh: &SolidMesh) -> usize {
    let mut walked: BTreeMap<[[u32; 3]; 2], i32> = BTreeMap::new();
    let place = |index: u32| mesh.vertices[index as usize].position.to_array().map(|along| (along + 0.0).to_bits());
    for triangle in mesh.indices.chunks_exact(3) {
        for (from, to) in [(0, 1), (1, 2), (2, 0)] {
            let (from, to) = (place(triangle[from]), place(triangle[to]));
            let (edge, way) = if from < to {
                ([from, to], 1)
            } else {
                ([to, from], -1)
            };
            *walked.entry(edge).or_default() += way;
        }
    }
    walked.values().filter(|way| **way != 0).count()
}

#[test]
fn a_lock_is_a_closed_tube_whether_its_tip_is_a_point_or_an_end() -> Result<(), BakeRefused> {
    // Catches an end left open, a cap wound the wrong way, and a tip with triangles of no area.
    for tip in [0.0, 0.7] {
        let spine = vec![
            station([0.0, 0.0, 0.0], Vec3::Z, 0.6, 0),
            station([0.02, -0.1, 0.02], Vec3::Z, 1.0, 0),
            station([0.0, -0.2, 0.05], Vec3::Z, tip, 1),
        ];
        let mesh = swept(&ribbon(spine, LOCK), DETAIL)?;

        assert_eq!(open_edges(&mesh), 0, "a tip of {tip}");
        assert_eq!(turned(&mesh), 0, "a tip of {tip}");
    }
    Ok(())
}

#[test]
fn a_sheet_is_one_layer_whose_front_faces_outward() -> Result<(), BakeRefused> {
    // Catches a sheet doubled, or wound so that its shader takes its front for its back.
    let spine = vec![station([0.0, 0.0, 0.0], Vec3::Z, 1.0, 0), station([0.0, -0.2, 0.0], Vec3::Z, 1.0, 0)];
    let mesh = swept(&ribbon(spine, sheet()), DETAIL)?;
    let area: f32 = mesh
        .indices
        .chunks_exact(3)
        .map(|triangle| {
            let [one, two, three] = [0, 1, 2].map(|corner| mesh.vertices[triangle[corner] as usize].position);
            (two - one).cross(three - one).length() * 0.5
        })
        .sum();

    assert!((area - 0.02).abs() < 1e-5, "0.1 m by 0.2 m, once, and not {area}");
    assert_eq!(turned(&mesh), 0);
    assert!(mesh.vertices.iter().all(|vertex| unpack_direction(vertex.normal).z > 0.99));
    Ok(())
}

#[test]
fn a_section_never_collapses_where_its_outward_comes_to_lie_along_the_spine() -> Result<(), BakeRefused> {
    // Catches a side drawn from an outward turned straight from one station's to the next's. Halfway over this
    // arch that lies along the spine, and the sheet would shrink to a line there and come out turned over at once.
    let spine = vec![
        station([0.0, 0.0, 0.0], -Vec3::X, 1.0, 0),
        station([0.0, 0.1, 0.0], Vec3::new(-1.0, 1.0, 0.0), 1.0, 0),
        station([0.1, 0.1, 0.0], Vec3::new(-1.0, -1.0, 0.0), 1.0, 0),
        station([0.1, 0.0, 0.0], -Vec3::X, 1.0, 0),
    ];
    let mesh = swept(&ribbon(spine, sheet()), DETAIL)?;
    let widths = mesh.vertices.chunks_exact(3).map(|ring| (ring[2].position - ring[0].position).length());
    let normals: Vec<Vec3> = mesh.vertices.iter().step_by(3).map(|vertex| unpack_direction(vertex.normal)).collect();

    for width in widths {
        assert!((width - 0.1).abs() < 1e-4, "a ring is {width} m wide");
    }
    assert!(normals.windows(2).all(|pair| pair[0].dot(pair[1]) > 0.85), "it turns a little at each ring");
    Ok(())
}

#[test]
fn a_ribbon_s_pull_is_handed_from_one_bone_to_the_next_evenly() -> Result<(), BakeRefused> {
    // Catches a hand over that jumps at a station, where cloth would crease as it swings, and a tip given the wrong bone.
    let spine = vec![
        station([0.0, 0.0, 0.0], Vec3::Z, 1.0, 0),
        station([0.0, -0.1, 0.0], Vec3::Z, 1.0, 1),
        station([0.0, -0.2, 0.0], Vec3::Z, 1.0, 2),
    ];
    let mesh = swept(&ribbon(spine, sheet()), DETAIL)?;
    let weight = |vertex: &RestVertex, bone: u16| {
        let own = vertex.bones.iter().zip(vertex.weights).filter(|(held, _)| **held == bone);
        own.map(|(_, weight)| f32::from(weight)).sum::<f32>() / 65_535.0
    };
    let rings: Vec<[f32; 3]> =
        mesh.vertices.iter().step_by(3).map(|vertex| [0, 1, 2].map(|bone| weight(vertex, bone))).collect();

    assert_eq!(rings.first(), Some(&[1.0, 0.0, 0.0]));
    assert_eq!(rings.last(), Some(&[0.0, 0.0, 1.0]));
    assert!(rings.contains(&[0.0, 1.0, 0.0]));
    for pair in rings.windows(2) {
        let step = (0..3).map(|bone| (pair[1][bone] - pair[0][bone]).abs()).fold(0.0, f32::max);
        assert!(step < 0.4, "{pair:?}");
    }
    Ok(())
}

#[test]
fn a_ribbon_that_asks_for_too_many_rings_is_refused_before_they_are_made() {
    // Catches a mesh that fills the memory: a spine of 4 km at a detail of a millimetre is a slip of the author's.
    let far = vec![station([0.0, 0.0, 0.0], Vec3::Z, 1.0, 0), station([0.0, -4000.0, 0.0], Vec3::Z, 1.0, 0)];
    let refused = swept(&ribbon(far, LOCK), Detail { cell_meters: 0.001, halvings: 0 });

    assert!(matches!(refused, Err(BakeRefused::Detail)), "{:?}", refused.map(|mesh| mesh.vertices.len()));
}

#[test]
fn a_strand_keeps_its_place_across_a_lock() -> Result<(), BakeRefused> {
    // Catches a place across told round the tube, whose lines would jump where it closes, and one left at the solids' 0,
    // which would comb a lock as if it were a scalp.
    let spine = vec![station([0.0; 3], Vec3::Z, 1.0, 0), station([0.0, 0.2, 0.0], Vec3::Z, 0.3, 0)];
    for section in [LOCK, sheet()] {
        let mesh = swept(&ribbon(spine.clone(), section), DETAIL)?;
        for triangle in mesh.indices.chunks_exact(3) {
            let across = [0, 1, 2].map(|corner| mesh.vertices[triangle[corner] as usize].wash[2]);
            let (least, most) = (across.into_iter().min().unwrap_or(0), across.into_iter().max().unwrap_or(0));
            assert!(least > 0 && most - least < 140, "{across:?}");
        }
        let across: Vec<u8> = mesh.vertices.iter().map(|vertex| vertex.wash[2]).collect();
        assert!(across.contains(&1) && across.contains(&255));
    }
    Ok(())
}
