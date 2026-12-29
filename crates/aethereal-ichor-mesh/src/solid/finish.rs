use super::SolidMesh;
use super::faces::Corner;
use super::follow::{Moved, Moves};
use super::probe::Probe;
use super::spots::Spot;
use crate::coat::{Coat, Strand};
use crate::grain::{Grains, laid};
use crate::pack::pack_direction;
use crate::work::Work;
use crate::{Delta, Progress, RestVertex, Span};
use aethereal_ichor_sdf::{Field, MaterialId};
use aethereal_math::Vec3;
use core::ops::Range;

/// How far to each side the broad form beneath a surface is read, in metres: past what a stroke or a lip is wide.
pub const MASS_METERS: f32 = 0.016;

/// How far to each side along a surface its crests and crevices are read, in metres.
const MARK_METERS: f32 = 0.008;

/// The vertices as the shader reads them, then each triangle's places among them, then what each expression moves.
#[derive(Debug)]
pub struct Finish {
    spots: Vec<Spot>,
    moves: Vec<Moves>,
    triangles: Vec<[Corner; 3]>,
    /// Every corner any triangle has, in order: the vertices of the mesh.
    corners: Vec<Corner>,
    /// How many expressions have been given their span. The last one's may still want deltas.
    spanned: usize,
    /// What is finished so far.
    mesh: SolidMesh,
}

impl Finish {
    /// `corners` is every corner any triangle has, in order.
    pub fn of(spots: Vec<Spot>, moves: Vec<Moves>, triangles: Vec<[Corner; 3]>, corners: Vec<Corner>) -> Self {
        let mesh = SolidMesh {
            vertices: Vec::with_capacity(corners.len()),
            indices: Vec::with_capacity(triangles.len() * 3),
            spans: Vec::new(),
            deltas: Vec::new(),
        };
        Self { spots, moves, triangles, corners, spanned: 0, mesh }
    }

    pub fn mesh(self) -> SolidMesh {
        self.mesh
    }

    pub fn advance<F: Field>(&mut self, probe: &mut Probe<'_, F>, grains: &Grains, work: &mut Work) -> Progress {
        while let Some((spot, material)) = self.corners.get(self.mesh.vertices.len()).copied() {
            if work.is_spent() {
                return Progress::More;
            }
            let made = self.mesh.vertices.len();
            let before = made.checked_sub(1).map(|before| (self.corners[before].0, self.mesh.vertices[before]));
            let vertex = match before {
                // The same place on the other side of a border between two materials.
                Some((same, vertex)) if same == spot => RestVertex { material: material.0, ..vertex },
                _ => vertex(probe, grains, &self.spots[spot as usize], material),
            };
            self.mesh.vertices.push(vertex);
            work.spend(1);
        }

        while let Some(triangle) = self.triangles.get(self.mesh.indices.len() / 3) {
            if work.is_spent() {
                return Progress::More;
            }
            let place = |corner: &Corner| number(self.corners.partition_point(|other| other < corner));
            self.mesh.indices.extend(triangle.iter().map(place));
            work.spend(1);
        }

        self.span(work)
    }

    /// Goes on with the moves of the vertices that are left.
    fn span(&mut self, work: &mut Work) -> Progress {
        loop {
            while let Some(delta) = self.next_delta() {
                if work.is_spent() {
                    return Progress::More;
                }
                self.mesh.deltas.push(delta);
                work.spend(1);
            }

            let Some(moves) = self.moves.get(self.spanned) else {
                return Progress::Done;
            };
            self.spanned += 1;
            let vertices = self.moved_by(moves);
            if !vertices.is_empty() {
                self.mesh.spans.push(Span {
                    expression: moves.expression,
                    first_vertex: number(vertices.start),
                    vertices: number(vertices.len()),
                    first_delta: number(self.mesh.deltas.len()),
                });
                self.mesh.deltas.reserve(vertices.len());
            }
        }
    }

    /// The next move of the last span, or `None` when it has all of them.
    fn next_delta(&self) -> Option<Delta> {
        let span = self.mesh.spans.last()?;
        let place = self.mesh.deltas.len() - span.first_delta as usize;
        let vertex = (span.first_vertex as usize..).nth(place).filter(|_| place < span.vertices as usize)?;
        let RestVertex { position, normal, .. } = self.mesh.vertices[vertex];
        let stays = Delta { position: Vec3::ZERO, normal };
        let (spot, _) = self.corners[vertex];
        let moved = self.moves[self.spanned - 1].of(spot as usize);
        Some(moved.map_or(stays, |moved| Delta { position: moved.at - position, normal: pack_direction(moved.normal) }))
    }

    /// The vertices from the first that `moves` moves to the last, of those that were not merged away.
    fn moved_by(&self, moves: &Moves) -> Range<usize> {
        let is_left =
            |moved: &&Moved| self.corners.binary_search_by_key(&moved.spot, |(spot, _)| *spot as usize).is_ok();
        let first = moves.moved.iter().find(is_left);
        let last = moves.moved.iter().rfind(is_left);
        first.zip(last).map_or(0..0, |(first, last)| {
            let start = self.corners.partition_point(|(spot, _)| (*spot as usize) < first.spot);
            let end = self.corners.partition_point(|(spot, _)| *spot as usize <= last.spot);
            start..end
        })
    }
}

/// How far the surface bends away about `at`, or toward it below 0: 0 where it is flat, and some 0.8 on a ball as large
/// as [`MARK_METERS`].
///
/// `along` and `across` lie on the broad form beneath: in a sharp groove the surface's own normal is that of one wall.
/// It is read there and not above and beneath, where a stroke lifts the field as much as at the surface itself, and a
/// brow or a mouth would read as flat. Four places would not do: a narrow stroke at 45 degrees to the grain misses all of
/// them, where one along it runs through two, so a fold would darken as it turns.
fn bend<F: Field>(probe: &mut Probe<'_, F>, at: Vec3, along: Vec3, across: Vec3) -> f32 {
    let (rising, falling) = ((along + across).normalize(), (along - across).normalize());
    let beside = [along, -along, across, -across, rising, -rising, falling, -falling];
    beside.map(|aside| probe.distance(at + aside * MARK_METERS)).into_iter().sum::<f32>() / (4.0 * MARK_METERS)
}

#[expect(clippy::cast_possible_truncation, reason = "the search holds a solid to 2^22 cells")]
fn number(place: usize) -> u32 {
    place as u32
}

fn vertex<F: Field>(probe: &mut Probe<'_, F>, grains: &Grains, spot: &Spot, material: MaterialId) -> RestVertex {
    let Spot { cell, at, normal, skin, paint, .. } = *spot;
    probe.go(cell, 0);
    let mass = probe.facing(at, MASS_METERS, normal);
    // On a thin sheet the far side pulls the broad slope round, and there is no form beneath but the sheet.
    let mass_normal = if mass.dot(normal) < 0.0 {
        normal
    } else {
        mass
    };

    let weighed = skin.bones.iter().zip(skin.weights);
    let grain = weighed.fold(Vec3::ZERO, |sum, (bone, weight)| sum + grains.at(*bone) * f32::from(weight));
    let grain = grain / f32::from(u16::MAX);
    let along = laid(grain, mass_normal);
    let bend = bend(probe, at, along, mass_normal.cross(along));
    let coat = Coat { paint, crest: bend, crevice: -bend, strand: Strand::Nowhere };

    RestVertex {
        position: at,
        normal: pack_direction(normal),
        mass_normal: pack_direction(mass_normal),
        flow: pack_direction(laid(grain, normal)),
        bones: skin.bones,
        weights: skin.weights,
        material: material.0,
        crest: coat.crest(),
        cover: coat.cover(),
        paint: coat.paint(),
        line: coat.line(),
        wash: coat.wash(),
    }
}
