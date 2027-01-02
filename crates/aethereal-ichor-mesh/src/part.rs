use crate::pack::{pack_deltas, pack_indices, pack_vertices};
use crate::{BakeRefused, Delta, Layer, RestVertex, SolidMesh, Span};
use aethereal_math::{Aabb, Vec3};

/// The most bytes a bake makes, whatever its engine has room for.
const MOST_BYTES: usize = 1 << 30;

/// One layer of a bake, as plain lists: what [`BakedPart`](crate::BakedPart) holds as blobs.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshPart {
    /// How it is drawn.
    pub layer: Layer,
    /// Its vertices.
    pub vertices: Vec<RestVertex>,
    /// Three places among the vertices for each triangle, counter-clockwise from outside.
    pub indices: Vec<u32>,
    /// Which vertices each expression moves.
    pub spans: Vec<Span>,
    /// The moves of every span, one after another.
    pub deltas: Vec<Delta>,
}

impl MeshPart {
    #[must_use]
    pub const fn new(layer: Layer) -> Self {
        Self { layer, vertices: Vec::new(), indices: Vec::new(), spans: Vec::new(), deltas: Vec::new() }
    }

    /// Adds `mesh` after what is there.
    pub fn add(&mut self, mesh: &SolidMesh) {
        let first = number(self.vertices.len());
        let first_delta = number(self.deltas.len());
        self.vertices.extend_from_slice(&mesh.vertices);
        self.indices.extend(mesh.indices.iter().map(|index| first + index));
        self.spans.extend(mesh.spans.iter().map(|span| Span {
            first_vertex: first + span.first_vertex,
            first_delta: first_delta + span.first_delta,
            ..*span
        }));
        self.deltas.extend_from_slice(&mesh.deltas);
    }

    /// How many bytes it takes as blobs.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.vertices.len() * RestVertex::BYTES + self.indices.len() * 4 + self.deltas.len() * Delta::BYTES
    }

    /// Refuses what has grown past `MOST_BYTES`, which also keeps every place in it within a `u32`.
    pub fn check_size(&self) -> Result<(), BakeRefused> {
        check_bytes(self.bytes())
    }

    /// Its vertices as a mesh's are laid out.
    #[must_use]
    pub fn vertex_bytes(&self) -> Vec<u8> {
        pack_vertices(&self.vertices)
    }

    /// Its indices, little-endian.
    #[must_use]
    pub fn index_bytes(&self) -> Vec<u8> {
        pack_indices(&self.indices)
    }

    /// Its deltas as a storage buffer of them is laid out.
    #[must_use]
    pub fn delta_bytes(&self) -> Vec<u8> {
        pack_deltas(&self.deltas)
    }

    /// A box that holds every vertex, and every place one expression moves one to.
    pub fn bounds(&self) -> Aabb {
        let still = self.vertices.iter().map(|vertex| vertex.position);
        let moved = self.spans.iter().flat_map(|span| {
            let vertices = &self.vertices[span.first_vertex as usize..];
            let deltas = &self.deltas[span.first_delta as usize..][..span.vertices as usize];
            vertices.iter().zip(deltas).map(|(vertex, delta)| vertex.position + delta.position)
        });
        bounds_of(still.chain(moved))
    }
}

/// `bounds` with `at` in it. It compares, where the least of `0` and `-0` that `f32::min` gives depends on the host.
pub fn including(bounds: Aabb, at: Vec3) -> Aabb {
    let pick = |one: Vec3, other: Vec3, takes: fn(f32, f32) -> bool| {
        let least = |one: f32, other: f32| {
            if takes(other, one) {
                other
            } else {
                one
            }
        };
        Vec3::new(least(one.x, other.x), least(one.y, other.y), least(one.z, other.z))
    };
    Aabb { min: pick(bounds.min, at, |new, old| new < old), max: pick(bounds.max, at, |new, old| new > old) }
}

/// Folds `points` into a host-deterministic [`Aabb`] using [`including`].
pub fn bounds_of(points: impl IntoIterator<Item = Vec3>) -> Aabb {
    points.into_iter().fold(Aabb::EMPTY, including)
}

/// Folds `boxes` into a host-deterministic union [`Aabb`] using [`including`].
pub fn union_bounds(boxes: impl IntoIterator<Item = Aabb>) -> Aabb {
    bounds_of(boxes.into_iter().flat_map(|bounds| [bounds.min, bounds.max]))
}

#[expect(clippy::cast_possible_truncation, reason = "a part is held to 2^30 bytes")]
fn number(place: usize) -> u32 {
    place as u32
}

/// Refuses `bytes` where they are more than one layer of a mesh may take.
pub fn check_bytes(bytes: usize) -> Result<(), BakeRefused> {
    if bytes > MOST_BYTES {
        Err(BakeRefused::TooLarge { bytes: bytes as u64 })
    } else {
        Ok(())
    }
}
