//! What a whole figure and a ground are baked to, read as a renderer reads them.
#![cfg(not(target_arch = "wasm32"))]

mod figure;

use aethereal_data::text;
use aethereal_ichor_mesh::{
    BakeRefused, Detail, Extraction, FormBake, GroundBake, Layer, MeshPart, Progress, RestVertex, unpack_direction,
};
use aethereal_ichor_sdf::{
    BoneId, Expression, ExpressionId, Field, Form, FormField, FormScratch, Heights, MaterialId, NodeChange, NodeId,
    Paint, RigidPose, Sample, SdfNode, Shape, Solid, Stroke,
};
use aethereal_math::{Aabb, Quat, Vec3};
use std::collections::BTreeMap;

const DETAIL: Detail = Detail { cell_meters: 0.016, halvings: 2 };

/// The side of its finest cells.
const FINEST_METERS: f32 = 0.004;

/// `form` baked `cells` at a time.
fn baked(form: Form, detail: Detail, cells: u32) -> Result<Vec<MeshPart>, BakeRefused> {
    let mut bake = FormBake::new(form, detail)?;
    while bake.advance(cells)? == Progress::More {}
    Ok(bake.finish())
}

const PLAIN: Paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.5 };

/// The figure's bones with one solid instead of its own, the last of `nodes`, and no ribbon or expression.
fn solid(nodes: Vec<SdfNode>) -> Form {
    let last = NodeId(u32::try_from(nodes.len()).unwrap_or(u32::MAX) - 1);
    Form { nodes, solids: vec![Solid::new(last)], ribbons: Vec::new(), expressions: Vec::new(), ..figure::form() }
}

/// A box about `at`, all but sharp.
fn slab(at: Vec3, half_extents_meters: Vec3, paint: Paint) -> SdfNode {
    let at = RigidPose { rotation: Quat::IDENTITY, translation: at };
    SdfNode::Shape { shape: Shape::RoundBox { at, half_extents_meters, round_meters: 0.002 }, paint, bone: BoneId(0) }
}

fn ball(at: Vec3, radius: f32) -> SdfNode {
    let shape = Shape::RoundCone { from: at, to: at, from_radius_meters: radius, to_radius_meters: radius };
    SdfNode::Shape { shape, paint: PLAIN, bone: BoneId(0) }
}

/// Five balls about one place, each of a bone of its own, that all pull its middle alike.
fn crowded() -> Form {
    let mut form = figure::form();
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 };
    let ball = |bone: u16| {
        let turn = f32::from(bone) * 1.2566;
        let from = Vec3::new(libm::cosf(turn), 0.0, libm::sinf(turn)) * 0.05;
        let shape = Shape::RoundCone { from, to: from, from_radius_meters: 0.04, to_radius_meters: 0.04 };
        SdfNode::Shape { shape, paint, bone: BoneId(bone) }
    };
    form.nodes = (0..5).map(ball).collect();
    for right in 1..5 {
        let left = if right == 1 {
            NodeId(0)
        } else {
            NodeId(right + 3)
        };
        form.nodes.push(SdfNode::Join { left, right: NodeId(right), blend_meters: 0.2 });
    }
    form.solids = vec![Solid::new(NodeId(8))];
    form.expressions.clear();
    form
}

/// The vertex of `part` nearest to `at`.
fn nearest(part: &MeshPart, at: Vec3) -> RestVertex {
    let far = |vertex: &RestVertex| (vertex.position - at).length();
    let nearer = |one: RestVertex, other: RestVertex| {
        if far(&other) < far(&one) {
            other
        } else {
            one
        }
    };
    part.vertices.iter().copied().fold(part.vertices[0], nearer)
}

/// The corners of each triangle.
fn triangles(part: &MeshPart) -> impl Iterator<Item = [RestVertex; 3]> + '_ {
    part.indices.chunks_exact(3).map(|corners| [0, 1, 2].map(|corner| part.vertices[corners[corner] as usize]))
}

/// How often each edge is walked one way, less how often the other, between places and not vertices, as a border
/// between two materials has two at one place.
fn open_edges(part: &MeshPart) -> usize {
    let mut walked: BTreeMap<[[u32; 3]; 2], i32> = BTreeMap::new();
    let place = |vertex: RestVertex| vertex.position.to_array().map(|along| (along + 0.0).to_bits());
    for corners in triangles(part) {
        for (from, to) in [(0, 1), (1, 2), (2, 0)] {
            let (from, to) = (place(corners[from]), place(corners[to]));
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

/// The most any bone's weight differs along an edge, of 1.
fn greatest_weight_step(part: &MeshPart) -> f32 {
    let weight = |vertex: &RestVertex, bone: u16| {
        let own = vertex.bones.iter().zip(vertex.weights).filter(|(held, _)| **held == bone);
        own.map(|(_, weight)| f32::from(weight)).sum::<f32>() / 65_535.0
    };
    let step = |one: &RestVertex, other: &RestVertex| {
        let bones = one.bones.iter().chain(&other.bones);
        bones.map(|bone| (weight(one, *bone) - weight(other, *bone)).abs()).fold(0.0, f32::max)
    };
    triangles(part).map(|[one, two, three]| step(&one, &two).max(step(&two, &three))).fold(0.0, f32::max)
}

#[test]
fn a_figure_is_closed_sound_and_weighed_to_a_whole() -> Result<(), BakeRefused> {
    // Catches a crack between cells of two sizes or two materials, a face wound the wrong way, an index past the end, a
    // weight rounded away, a number that is none, and a bone or a material that the form has not.
    let parts = baked(figure::form(), DETAIL, 1 << 16)?;
    let layers: Vec<Layer> = parts.iter().map(|part| part.layer).collect();

    assert_eq!(layers, [Layer::Solid, Layer::Sheet, Layer::Veil]);
    assert_eq!(open_edges(&parts[0]), 0, "solids and locks have no open edge");
    for part in &parts {
        for vertex in &part.vertices {
            assert_eq!(vertex.weights.into_iter().map(u32::from).sum::<u32>(), 65_535);
            assert!(vertex.position.to_array().into_iter().all(f32::is_finite));
            assert!(vertex.bones.into_iter().all(|bone| bone < 5) && vertex.material < 3);
            for direction in [vertex.normal, vertex.mass_normal, vertex.flow] {
                assert!((unpack_direction(direction).length() - 1.0).abs() < 1e-4);
            }
        }
        for [one, two, three] in triangles(part) {
            assert!(one.material == two.material && two.material == three.material);
        }
    }
    Ok(())
}

#[test]
fn a_figure_is_the_same_bytes_however_it_is_cut_into_slabs() -> Result<(), BakeRefused> {
    // Catches a pass that starts over or leaves something out when its slab ends: a browser's bake would be another mesh.
    let whole = baked(figure::form(), DETAIL, u32::MAX)?;

    for cells in [997, 50_021] {
        let cut = baked(figure::form(), DETAIL, cells)?;
        assert!(cut == whole, "{cells} cells a slab");
    }
    Ok(())
}

#[test]
fn a_solid_s_vertices_lie_on_its_surface_and_face_out_of_it() -> Result<(), BakeRefused> {
    // Catches a vertex left at the middle of its cell, a merged one moved off, and triangles turned inside out.
    let form = figure::form();
    let field = FormField::new(&form, form.solids[0].node)?;
    let mut scratch = FormScratch::default();
    let mut extraction = Extraction::new(field.clone(), DETAIL)?;
    while extraction.advance(1 << 16)? == Progress::More {}
    let mesh = extraction.mesh();
    let far =
        mesh.vertices.iter().map(|vertex| field.distance(vertex.position, &mut scratch).abs()).fold(0.0, f32::max);
    let part = MeshPart {
        layer: Layer::Solid,
        vertices: mesh.vertices.clone(),
        indices: mesh.indices.clone(),
        spans: mesh.spans.clone(),
        deltas: mesh.deltas.clone(),
    };
    let turned = triangles(&part).filter(|[one, two, three]| {
        let facing = (two.position - one.position).cross(three.position - one.position);
        let normals = [one, two, three].map(|corner| unpack_direction(corner.normal));
        facing.dot(normals[0] + normals[1] + normals[2]) < 0.0
    });

    assert!(mesh.vertices.len() > 1000);
    assert!(far < FINEST_METERS * 0.02, "a vertex is {far} m from the surface");
    assert_eq!(turned.count(), 0);
    Ok(())
}

#[test]
fn flat_places_are_cut_coarser_and_curved_ones_as_finely() -> Result<(), BakeRefused> {
    // Catches merging that never happens, and merging that takes the detail its author asked for.
    let fine = Detail { cell_meters: FINEST_METERS, halvings: 0 };
    let every = baked(figure::form(), fine, 1 << 16)?;
    let merged = baked(figure::form(), DETAIL, 1 << 16)?;
    let (every, merged) = (every[0].vertices.len(), merged[0].vertices.len());

    assert!(merged * 10 < every * 9 && merged * 10 > every, "{merged} of {every} are left");
    Ok(())
}

#[test]
fn weights_are_handed_over_a_joint_with_no_seam() -> Result<(), BakeRefused> {
    // Catches a bone let go of all at once, whose edge would open as the elbow bends however finely it is cut. A smooth
    // hand over changes half as much along an edge half as long.
    let mut form = figure::form();
    form.ribbons.clear();
    let coarse = baked(form.clone(), Detail { cell_meters: 0.008, halvings: 0 }, 1 << 16)?;
    let fine = baked(form, Detail { cell_meters: 0.004, halvings: 0 }, 1 << 16)?;
    let (coarse, fine) = (greatest_weight_step(&coarse[0]), greatest_weight_step(&fine[0]));

    assert!(coarse > 0.01, "the figure has joints");
    assert!(fine < coarse * 0.7, "{coarse} over an edge comes to {fine} over half of one");
    Ok(())
}

#[test]
fn an_expression_moves_its_vertices_onto_its_surface_and_no_others() -> Result<(), BakeRefused> {
    // Catches a vertex left behind or sent to the far side of the lid, and a span that begins at the wrong vertex.
    let form = figure::form();
    let expressed = FormField::expressing(&form, form.solids[1].node, ExpressionId(0))?;
    let parts = baked(form, DETAIL, 1 << 16)?;
    let solid = &parts[0];
    let [span] = solid.spans[..] else {
        panic!("one expression moves one solid: {:?}", solid.spans);
    };
    let mut scratch = FormScratch::default();
    let first = span.first_vertex as usize;
    let moved = &solid.vertices[first..first + span.vertices as usize];
    let far = moved
        .iter()
        .zip(&solid.deltas)
        .map(|(vertex, delta)| expressed.distance(vertex.position + delta.position, &mut scratch).abs());
    let farthest = far.fold(0.0, f32::max);
    let reached = solid.deltas.iter().filter(|delta| delta.position != Vec3::ZERO).count();

    assert_eq!(solid.deltas.len(), moved.len());
    assert!(reached > 50, "{reached} vertices make the lid");
    assert!(farthest < FINEST_METERS * 0.1, "a vertex ends {farthest} m from the closed lid");
    assert!(moved.iter().all(|vertex| vertex.bones[0] == 2), "only the head's are in the span");
    Ok(())
}

#[test]
fn a_flat_place_keeps_the_vertices_an_expression_shapes_it_with() -> Result<(), BakeRefused> {
    // Catches cells merged for being flat at rest, whose few corners are then all that an expression has to raise a lump
    // from: it would come out a tent.
    let lump = |at: f32, radius: f32| ball(Vec3::Y * at, radius);
    let mut form = solid(vec![
        slab(Vec3::ZERO, Vec3::new(0.1, 0.03, 0.1), PLAIN),
        lump(0.0, 0.01),
        SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters: 0.02 },
    ]);
    form.expressions =
        vec![Expression { name: text!("lump"), changes: vec![NodeChange { node: NodeId(1), to: lump(0.03, 0.02) }] }];
    let expressed = FormField::expressing(&form, form.solids[0].node, ExpressionId(0))?;
    let mut scratch = FormScratch::default();
    let mut sag = |part: &MeshPart| {
        let [span] = part.spans[..] else {
            panic!("one expression moves one solid: {:?}", part.spans);
        };
        let place = |vertex: u32| {
            let moved = vertex.checked_sub(span.first_vertex).filter(|moved| *moved < span.vertices);
            let delta = moved.map_or(Vec3::ZERO, |moved| part.deltas[(span.first_delta + moved) as usize].position);
            part.vertices[vertex as usize].position + delta
        };
        let middles = part.indices.chunks_exact(3).map(|corners| {
            let [one, two, three] = [corners[0], corners[1], corners[2]].map(place);
            (one + two + three) / 3.0
        });
        middles.map(|middle| expressed.distance(middle, &mut scratch).abs()).fold(0.0, f32::max)
    };

    let every = baked(form.clone(), Detail { cell_meters: FINEST_METERS, halvings: 0 }, 1 << 16)?;
    let merged = baked(form, DETAIL, 1 << 16)?;
    let (own, coarse) = (sag(&every[0]), sag(&merged[0]));

    // Merged only once, a quarter would be left at the least.
    assert!(merged[0].vertices.len() * 4 < every[0].vertices.len(), "what no expression reaches is merged twice");
    assert!(coarse - own <= FINEST_METERS * 0.5, "{own} m from the lump comes to {coarse} m once merged");
    Ok(())
}

#[test]
fn a_painted_spot_on_a_flat_place_keeps_its_size() -> Result<(), BakeRefused> {
    // Catches merging that asks only for a plane and a skin: a freckle would vanish, or spread over a whole cell.
    let spot = Paint { material: MaterialId(1), pigment: [200, 40, 40, 255], ink: 0.5 };
    let form = solid(vec![
        slab(Vec3::ZERO, Vec3::new(0.1, 0.03, 0.1), PLAIN),
        slab(Vec3::new(0.013, 0.0001, 0.007), Vec3::new(0.02, 0.03, 0.02), spot),
        SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters: 0.0 },
    ]);
    let is_above = |corners: &[RestVertex; 3]| corners.iter().all(|corner| corner.position.y > 0.025);
    let painted = |part: &MeshPart| -> f32 {
        let own = triangles(part).filter(is_above).filter(|corners| corners[0].material == spot.material.0);
        own.map(|[one, two, three]| (two.position - one.position).cross(three.position - one.position).length() * 0.5)
            .sum()
    };

    let every = baked(form.clone(), Detail { cell_meters: FINEST_METERS, halvings: 0 }, 1 << 16)?;
    let merged = baked(form, DETAIL, 1 << 16)?;
    let (own, coarse) = (painted(&every[0]), painted(&merged[0]));

    assert!((0.0012..0.0020).contains(&own), "4 cm by 4 cm, and not {own}");
    assert!((coarse - own).abs() < own * 0.1, "{own} square metres come to {coarse}");
    Ok(())
}

#[test]
fn a_seam_between_two_bones_on_a_flat_place_is_no_wider_once_merged() -> Result<(), BakeRefused> {
    // Catches cells merged for being flat though their bones differ: a plate that hinges on a flat chest would drag a
    // whole coarse cell of it along.
    let plate = |at: Vec3, half_extents_meters: Vec3, bone: u16| {
        let at = RigidPose { rotation: Quat::IDENTITY, translation: at };
        let shape = Shape::RoundBox { at, half_extents_meters, round_meters: 0.002 };
        SdfNode::Shape { shape, paint: PLAIN, bone: BoneId(bone) }
    };
    // The second begins 4 mm along, between the two finest cells of a coarser one.
    let form = solid(vec![
        plate(Vec3::ZERO, Vec3::new(0.1, 0.03, 0.1), 0),
        plate(Vec3::new(0.044, 0.0001, 0.0), Vec3::new(0.04, 0.03, 0.08), 1),
        SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters: 0.0 },
    ]);
    let is_seam = |corners: &[RestVertex; 3]| {
        let is_above = corners.iter().all(|corner| corner.position.y > 0.025);
        // Its other edges lie elsewhere among their cells, and may be wider.
        let is_first = corners.iter().all(|corner| corner.position.x < 0.03 && corner.position.z.abs() < 0.06);
        let is_shared = corners.iter().any(|corner| corner.bones[0] != corners[0].bones[0]);
        is_above && is_first && is_shared
    };
    let seam = |part: &MeshPart| -> f32 {
        let own = triangles(part).filter(is_seam);
        own.map(|[one, two, three]| (two.position - one.position).cross(three.position - one.position).length() * 0.5)
            .sum()
    };

    let every = baked(form.clone(), Detail { cell_meters: FINEST_METERS, halvings: 0 }, 1 << 16)?;
    let merged = baked(form, DETAIL, 1 << 16)?;
    let (own, coarse) = (seam(&every[0]), seam(&merged[0]));

    assert!(own > 0.0, "the plate has a seam");
    assert!(coarse < own * 1.5, "{own} square metres of seam come to {coarse}");
    Ok(())
}

/// A field that is asked whole everywhere.
#[derive(Debug, Clone)]
struct Unnarrowed(FormField);

impl Field for Unnarrowed {
    type Scratch = FormScratch;

    fn distance(&self, at: Vec3, scratch: &mut FormScratch) -> f32 {
        self.0.distance(at, scratch)
    }

    fn sample(&self, at: Vec3, scratch: &mut FormScratch) -> Sample {
        self.0.sample(at, scratch)
    }

    fn within(&self, _: Aabb, _: &mut FormScratch) -> Self {
        self.clone()
    }

    fn is_alike(&self, other: &Self) -> bool {
        self.0.is_alike(&other.0)
    }

    fn bounds(&self) -> Aabb {
        self.0.bounds()
    }

    fn steepness(&self) -> f32 {
        self.0.steepness()
    }
}

/// The surface of `field`, at a uniform detail.
fn extracted<F: Field>(field: F) -> Result<MeshPart, BakeRefused> {
    let mut extraction = Extraction::new(field, Detail { cell_meters: FINEST_METERS, halvings: 0 })?;
    while extraction.advance(1 << 16)? == Progress::More {}
    let mesh = extraction.mesh().clone();
    Ok(MeshPart {
        layer: Layer::Solid,
        vertices: mesh.vertices,
        indices: mesh.indices,
        spans: mesh.spans,
        deltas: mesh.deltas,
    })
}

#[test]
fn a_solid_cut_from_narrowed_fields_is_the_one_cut_from_the_whole() -> Result<(), BakeRefused> {
    // Catches a field asked for a point farther out of its cube than it was narrowed to. Cubes of eight cells begin
    // every 32 mm, and no groove touches the one it ends before. Every other groove ends 0.3 mm short, where the slope
    // read 1 mm to each side of that cube's first corners is a little of the groove's. The rest end 12 mm short, past the
    // two cells that placing a vertex reaches, and within the 16 mm that its broad form is read from.
    let mut nodes = vec![slab(Vec3::ZERO, Vec3::new(0.1, 0.03, 0.1), PLAIN)];
    for (number, side) in [-0.064, -0.032, 0.0, 0.032, 0.064].into_iter().enumerate() {
        let short = if number % 2 == 0 {
            0.0123
        } else {
            0.024
        };
        let middle = Vec3::new(side - short, 0.03, 0.0);
        let reach = Vec3::Z * 0.08;
        let stroke =
            Stroke::Crease { from: middle - reach, to: middle + reach, width_meters: 0.012, depth_meters: 0.005 };
        nodes.push(SdfNode::Clay { base: NodeId(u32::try_from(number).unwrap_or(u32::MAX)), stroke });
    }
    let form = solid(nodes);
    let field = FormField::new(&form, form.solids[0].node)?;

    let whole = extracted(Unnarrowed(field.clone()))?;
    let narrowed = extracted(field)?;

    let differ = whole.vertices.iter().zip(&narrowed.vertices).filter(|(one, other)| one != other).count();
    assert_eq!(whole.vertices.len(), narrowed.vertices.len());
    assert_eq!(differ, 0, "of {} vertices", whole.vertices.len());
    assert_eq!(whole.indices, narrowed.indices);
    Ok(())
}

#[test]
fn a_ridge_is_a_crest_and_a_groove_a_crevice() -> Result<(), BakeRefused> {
    // Catches the two traded, and a stroke that is read as flat because it lifts the field about it as
    // well: the dark would gather along a brow, or a mouth would have none.
    let [ridge, groove] = [-0.05, 0.05].map(|x| [-0.05, 0.05].map(|z| Vec3::new(x, 0.03, z)));
    let form = solid(vec![
        slab(Vec3::ZERO, Vec3::new(0.1, 0.03, 0.1), PLAIN),
        SdfNode::Clay {
            base: NodeId(0),
            stroke: Stroke::Strip {
                from: ridge[0],
                to: ridge[1],
                width_meters: 0.012,
                height_meters: 0.006,
                sharpness: 1.0,
            },
        },
        SdfNode::Clay {
            base: NodeId(1),
            stroke: Stroke::Crease { from: groove[0], to: groove[1], width_meters: 0.012, depth_meters: 0.006 },
        },
    ]);
    let parts = baked(form, Detail { cell_meters: FINEST_METERS, halvings: 0 }, 1 << 16)?;
    let marks = |at: Vec3| {
        let vertex = nearest(&parts[0], at);
        (vertex.crest, u8::MAX - vertex.paint[3])
    };
    let (crest, crevice) = marks(Vec3::new(-0.05, 0.036, 0.0));
    let (sunk_crest, sunk_crevice) = marks(Vec3::new(0.05, 0.024, 0.0));
    let (flat_crest, flat_crevice) = marks(Vec3::new(0.0, 0.03, 0.0));

    assert!(crest > crevice + 20, "a ridge has {crest} and {crevice}");
    assert!(sunk_crevice > sunk_crest + 20, "a groove has {sunk_crest} and {sunk_crevice}");
    assert!(flat_crest < 8 && flat_crevice < 8, "a flat place has {flat_crest} and {flat_crevice}");
    Ok(())
}

#[test]
fn a_fold_is_as_deep_a_crevice_whichever_way_it_runs() -> Result<(), BakeRefused> {
    // Catches a crevice read at places that a narrow fold passes between when it runs aslant of the grain: one that
    // curves down a cheek would darken along its way with no change of shape.
    let crevice = |turn: f32| -> Result<u8, BakeRefused> {
        let middle = Vec3::Y * 0.03;
        let reach = Vec3::new(libm::sinf(turn), 0.0, libm::cosf(turn)) * 0.06;
        let stroke =
            Stroke::Crease { from: middle - reach, to: middle + reach, width_meters: 0.006, depth_meters: 0.0025 };
        let form = solid(vec![
            slab(Vec3::ZERO, Vec3::new(0.04, 0.03, 0.04), PLAIN),
            SdfNode::Clay { base: NodeId(0), stroke },
        ]);
        let parts = baked(form, Detail { cell_meters: 0.002, halvings: 0 }, 1 << 16)?;
        Ok(u8::MAX - nearest(&parts[0], Vec3::Y * 0.0275).paint[3])
    };
    let along = crevice(0.0)?;

    for degrees in [22.5_f32, 45.0, 67.5, 90.0] {
        let turned = crevice(degrees.to_radians())?;
        assert!(turned.abs_diff(along) < along / 4, "{along} along the grain comes to {turned} at {degrees} degrees");
    }
    Ok(())
}

#[test]
fn the_grain_runs_along_a_limb() -> Result<(), BakeRefused> {
    // Catches a grain that hangs down everywhere: brushwork would cross an arm held out rather than follow it.
    let parts = baked(figure::form(), DETAIL, 1 << 16)?;
    let is_upper = |vertex: &&RestVertex| vertex.bones[0] == 3 && vertex.weights[0] > 60_000;
    let upper: Vec<Vec3> =
        parts[0].vertices.iter().filter(is_upper).map(|vertex| unpack_direction(vertex.flow)).collect();

    assert!(upper.len() > 50, "the figure has an upper arm");
    assert!(upper.iter().all(|flow| flow.x > 0.9), "it is held out along X");
    Ok(())
}

#[test]
fn a_refused_bake_stays_refused() {
    // Catches a refusal that leaves its bake looking done, which hands on half a figure to whoever asks once more.
    let Ok(mut bake) = FormBake::new(crowded(), DETAIL) else {
        panic!("the form is sound, and only its vertices have too many bones");
    };
    let refused = loop {
        match bake.advance(1 << 16) {
            Ok(Progress::More) => {}
            ended => break ended,
        }
    };

    assert!(matches!(refused, Err(BakeRefused::Crowded { .. })), "{refused:?}");
    assert_eq!(bake.advance(1 << 16), refused);
    assert!(bake.finish().is_empty());
}

#[test]
fn a_place_with_five_bones_that_matter_is_refused() {
    // Catches a fifth bone dropped in silence, which pops as it trades places with the fourth.
    let refused = baked(crowded(), DETAIL, 1 << 16);

    assert!(matches!(refused, Err(BakeRefused::Crowded { dropped, .. }) if dropped > 1.0 / 512.0), "{refused:?}");
}

#[test]
fn a_detail_too_fine_or_no_number_is_refused_before_any_work() {
    // Catches a bake that never ends, or fills the memory: a slider dragged to 0 asks for one.
    for cell_meters in [0.0, -0.01, f32::NAN, f32::INFINITY, 1e-9] {
        let refused = baked(figure::form(), Detail { cell_meters, halvings: 0 }, 1 << 16);
        assert!(matches!(refused, Err(BakeRefused::Detail)), "{cell_meters}: {refused:?}");
    }
    for halvings in [Detail::MOST_HALVINGS + 1, 200] {
        let halved = baked(figure::form(), Detail { cell_meters: 1.0, halvings }, 1 << 16);
        assert!(matches!(halved, Err(BakeRefused::Detail)), "{halvings} halvings");
    }
}

#[test]
fn the_ground_is_drawn_as_the_triangles_feet_stand_on() -> Result<(), BakeRefused> {
    // Catches a cell cut along its other diagonal, one left out, one wound from below, and a paint that bleeds over the
    // path's edge: a foot would stand above or in what is drawn.
    let terrain = figure::terrain();
    let heights = Heights::new(&terrain)?;
    let mut bake = GroundBake::new(terrain)?;
    while bake.advance(7) == Progress::More {}
    let parts = bake.finish();
    let mut drawn = triangles(&parts[0]);

    for (column, row) in (0..6).flat_map(|row| (0..8).map(move |column| (column, row))) {
        let Some(cell) = heights.cell(column, row) else {
            panic!("the ground has a cell at {column}, {row}");
        };
        for stood_on in cell.triangles {
            let Some(corners) = drawn.next() else {
                panic!("the cell at {column}, {row} is not drawn");
            };
            assert_eq!(corners.map(|corner| corner.position), stood_on);
            assert!(corners.iter().all(|corner| corner.material == cell.paint.material.0));
            assert!(corners.iter().all(|corner| unpack_direction(corner.normal).y > 0.0));
        }
    }
    assert!(drawn.next().is_none());
    // 63 corners, and the 9 along each side of the path once more for its other paint.
    assert_eq!(parts[0].vertices.len(), 63 + 18);
    Ok(())
}

#[test]
fn a_solid_that_spares_halvings_is_cut_as_at_a_coarser_detail() -> Result<(), BakeRefused> {
    // Catches a solid cut finely whatever it says, and one whose sparing coarsens its neighbours too.
    let detail = Detail { cell_meters: 0.02, halvings: 2 };
    let coarser = Detail { halvings: 1, ..detail };
    let whole = figure::form();
    let alone = |place: usize, spared: u8| {
        let solid = Solid { spared, ..whole.solids[place] };
        Form { solids: vec![solid], ribbons: Vec::new(), ..whole.clone() }
    };
    let cut = |form: Form, detail: Detail| -> Result<Vec<RestVertex>, BakeRefused> {
        Ok(baked(form, detail, 4096)?.into_iter().flat_map(|part| part.vertices).collect())
    };
    let apart = [cut(alone(0, 0), coarser)?, cut(alone(1, 0), detail)?];
    let mut mixed = whole.clone();
    mixed.solids[0].spared = 1;
    mixed.ribbons.clear();

    assert_eq!(cut(mixed, detail)?, apart.concat());
    // One that spares more than there are is cut into the coarsest cells.
    assert_eq!(cut(alone(0, 9), detail)?, cut(alone(0, 0), Detail { halvings: 0, ..detail })?);
    Ok(())
}
