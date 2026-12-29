//! Locks of hair and sheets of cloth, swept along their spines (ICDR-0002).

mod outline;
mod rings;
mod spine;
#[cfg(test)]
mod tests;

use crate::coat::{Coat, Strand};
use crate::detail::Detail;
use crate::pack::{Skin, fraction8, pack_direction};
use crate::work::Work;
use crate::{BakeRefused, Progress, RestVertex, SolidMesh};
use aethereal_ichor_sdf::{Influences, Ribbon, Station};
use outline::{Outline, Point};
use rings::{Ring, Rings};

/// The most vertices one ribbon may have.
const MOST_VERTICES: usize = 1 << 22;

/// How many vertices, and how many rings, are worked out for each cell counted: none of them asks a field anything.
const SWEPT_PER_CELL: usize = 8;

/// A ribbon on its way to being a mesh: a tube closed at both ends, or a surface with two sides.
///
/// It is made with [`Sweep::new`], and moved on by [`Sweep::advance`] until that says it is done.
#[derive(Debug)]
pub struct Sweep {
    outline: Outline,
    rings: Rings,
    mesh: SolidMesh,
    pass: Pass,
}

#[derive(Debug, Clone, Copy)]
enum Pass {
    /// Finding where the section stands.
    Walking,
    /// Standing it at the ring numbered `ring`.
    Standing {
        ring: usize,
    },
    /// Joining that ring to the one before it.
    Joining {
        ring: usize,
    },
    Made,
}

impl Sweep {
    /// Begins on `ribbon`, which its form has checked.
    pub fn new(ribbon: &Ribbon, detail: Detail) -> Result<Self, BakeRefused> {
        let finest = detail.finest_meters()?;
        let outline = Outline::of(&ribbon.section, detail.cell_meters);
        let rings = Rings::new(detail.cell_meters, finest, MOST_VERTICES / outline.points.len());
        Ok(Self { outline, rings, mesh: SolidMesh::default(), pass: Pass::Walking })
    }

    /// Goes on by whole spans of the spine, and then by whole rings. `ribbon` is the one it was begun on.
    pub fn advance(&mut self, ribbon: &Ribbon, work: &mut Work) -> Result<Progress, BakeRefused> {
        let width = self.outline.points.len();
        loop {
            if work.is_spent() {
                return Ok(Progress::More);
            }
            self.pass = match self.pass {
                Pass::Walking => {
                    let before = self.rings.made.len();
                    let walked = self.rings.walk(&ribbon.spine)?;
                    work.spend(cells(self.rings.made.len() - before));
                    if walked == Progress::More {
                        Pass::Walking
                    } else {
                        // All at once: growing as they fill would copy them all within one slab.
                        self.mesh.vertices.reserve_exact(self.rings.made.len() * width + 2);
                        self.mesh.indices.reserve_exact(self.rings.made.len() * width * 6);
                        Pass::Standing { ring: 0 }
                    }
                }
                Pass::Standing { ring } => match self.rings.made.get(ring) {
                    Some(stood) => {
                        let skin = skin_between(&ribbon.spine, stood);
                        let reached = stood.reached / self.rings.length;
                        let vertices =
                            self.outline.points.iter().map(|point| vertex(ribbon, stood, reached, skin, point));
                        self.mesh.vertices.extend(vertices);
                        work.spend(cells(width));
                        Pass::Standing { ring: ring + 1 }
                    }
                    None => Pass::Joining { ring: 1 },
                },
                Pass::Joining { ring } if ring < self.rings.made.len() => {
                    for (point, next) in self.outline.sides() {
                        let (root, tip) = ((ring - 1) * width, ring * width);
                        let face = [root + point, root + next, tip + next, tip + point];
                        join(face, self.outline.closed, &mut self.mesh);
                    }
                    work.spend(cells(width));
                    Pass::Joining { ring: ring + 1 }
                }
                Pass::Joining { .. } => {
                    self.close_ends();
                    Pass::Made
                }
                Pass::Made => return Ok(Progress::Done),
            };
        }
    }

    /// The mesh, once [`Sweep::advance`] has said it is done.
    pub const fn mesh(&self) -> &SolidMesh {
        &self.mesh
    }

    fn close_ends(&mut self) {
        if !self.outline.closed {
            return;
        }
        if let [root, .., tip] = &self.rings.made[..] {
            let last = (self.rings.made.len() - 1) * self.outline.points.len();
            close(root, 0, &self.outline, false, &mut self.mesh);
            close(tip, last, &self.outline, true, &mut self.mesh);
        }
    }
}

/// How many cells working out `count` vertices or rings counts for.
fn cells(count: usize) -> u32 {
    u32::try_from(count.div_ceil(SWEPT_PER_CELL)).unwrap_or(u32::MAX)
}

/// The pull of the two stations a ring is between, handed on from one to the next.
fn skin_between(spine: &[Station], ring: &Ring) -> Skin {
    let (from, to) = (spine[ring.span].bone, spine[ring.span + 1].bone);
    // Two bones always have a place, so nothing is dropped.
    Skin::of(&Influences::gather(&mut [(from, 1.0 - ring.share), (to, ring.share)]))
        .unwrap_or_else(|_| Skin::whole(from))
}

/// The vertex at `point` of the section that stands at `ring`, which is `reached` of the way to the tip.
fn vertex(ribbon: &Ribbon, ring: &Ring, reached: f32, skin: Skin, point: &Point) -> RestVertex {
    let Ring { at, along, outward, side, .. } = *ring;
    // Where the section shrinks along the spine its walls lean toward the tip, and where it grows, toward the root.
    let lean = along * -(ring.growth * point.stands);
    let normal = (side * point.normal.x + outward * point.normal.y + lean).normalize();
    let mass_normal = (side * point.mass.x + outward * point.mass.y + lean).normalize();
    let strand = Strand::Ribbon { across: point.across, along: reached };
    let coat = Coat { paint: ribbon.paint, crest: point.crest, crevice: point.crevice, strand };
    RestVertex {
        position: at + (side * point.at.x + outward * point.at.y) * ring.scale,
        normal: pack_direction(normal),
        mass_normal: pack_direction(mass_normal),
        flow: pack_direction((along - normal * normal.dot(along)).normalize_or(along)),
        bones: skin.bones,
        weights: skin.weights,
        material: ribbon.paint.material.0,
        crest: coat.crest(),
        cover: coat.cover(),
        paint: coat.paint(),
        line: coat.line(),
        wash: coat.wash(),
    }
}

/// Joins the four vertices of `face`, cut along its shorter way across. In a tube they go round as its outline does and
/// then toward the tip, which is counter-clockwise from outside. An open outline runs along the side its front faces
/// away from, so there it is the other way.
fn join(face: [usize; 4], closed: bool, mesh: &mut SolidMesh) {
    let [first, second, third, fourth] = if closed {
        face
    } else {
        [face[3], face[2], face[1], face[0]]
    };
    let across =
        |one: usize, other: usize| (mesh.vertices[one].position - mesh.vertices[other].position).length_squared();
    let triangles = if across(first, third) <= across(second, fourth) {
        [[first, second, third], [first, third, fourth]]
    } else {
        [[first, second, fourth], [second, third, fourth]]
    };
    for triangle in triangles {
        add(triangle, mesh);
    }
}

/// Closes the end of a tube at `ring`, whose vertices begin at `first`: at the tip facing along the spine, and at the
/// root back along it. An end drawn to a point is closed as it is.
fn close(ring: &Ring, first: usize, outline: &Outline, tip: bool, mesh: &mut SolidMesh) {
    if ring.scale <= 0.0 {
        return;
    }

    let along = if tip {
        ring.along
    } else {
        -ring.along
    };
    let facing = pack_direction(along);
    let middle = mesh.vertices.len();
    let rim = mesh.vertices[first];
    let [shade, over, _, reached] = rim.wash;
    // The middle is midway across.
    let wash = [shade, over, fraction8(0.5), reached];
    mesh.vertices.push(RestVertex { position: ring.at, normal: facing, mass_normal: facing, wash, ..rim });
    for (point, next) in outline.sides() {
        let (from, to) = if tip {
            (point, next)
        } else {
            (next, point)
        };
        add([middle, first + from, first + to], mesh);
    }
}

/// Adds a triangle, unless two of its corners are at one place, as at a tip drawn to a point.
fn add(triangle: [usize; 3], mesh: &mut SolidMesh) {
    let [first, second, third] = triangle.map(|corner| mesh.vertices[corner].position);
    let apart = first != second && second != third && third != first;
    if apart {
        #[expect(clippy::cast_possible_truncation, reason = "a ribbon is held to 2^22 vertices")]
        mesh.indices.extend(triangle.map(|corner| corner as u32));
    }
}
