//! Meshes: vertices and the triangles that index them, asked for by any actor and checked as they are made
//! (ADR-0021).

use crate::pack::pack_gpu_slice;
use aethereal_actor::{Bytes, Refused, Turn};
use aethereal_data::{Bound, Plain};

/// Asks the renderer for a mesh: `vertices`, laid out as `layout` says, and the triangles of `indices`, each three
/// `u32`s in the platform's byte order that index the vertices. Answered with [`Meshed`].
#[derive(Bound)]
#[kind(name = "aether.render.create_mesh")]
pub struct CreateMesh {
    pub layout: VertexLayout,
    pub vertices: Bytes,
    pub indices: Bytes,
}

impl CreateMesh {
    /// Builds a [`CreateMesh`] for a clip-space full-screen quad from pre-stored vertex and index blobs (encoded via
    /// [`FullscreenQuad::vertex_bytes`] and [`FullscreenQuad::index_bytes`]).
    #[must_use]
    pub fn fullscreen_quad(vertices: Bytes, indices: Bytes) -> Self {
        Self { layout: FullscreenQuad::layout(), vertices, indices }
    }
}

/// Built-in clip-space full-screen quad (`Float32x2` corners at `@location(0)` in counter-clockwise order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullscreenQuad;

impl FullscreenQuad {
    /// The four clip-space corner positions `(-1, -1), (1, -1), (1, 1), (-1, 1)` in CCW winding order.
    pub const VERTICES: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];

    /// The six triangle indices covering clip space (`[0, 1, 2, 0, 2, 3]`).
    pub const INDICES: [u32; 6] = [0, 1, 2, 0, 2, 3];

    /// Vertex layout (`Float32x2` at `@location(0)`, stride 8 bytes).
    #[must_use]
    pub fn layout() -> VertexLayout {
        VertexLayout::from_formats(&[VertexFormat::Float32x2])
    }

    /// Little-endian vertex bytes for the four clip-space corners (32 bytes).
    #[must_use]
    pub fn vertex_bytes() -> Vec<u8> {
        pack_gpu_slice(&Self::VERTICES)
    }

    /// Little-endian index bytes for the two CCW triangles (24 bytes).
    #[must_use]
    pub fn index_bytes() -> Vec<u8> {
        pack_gpu_slice(&Self::INDICES)
    }

    /// Stores the quad's vertex and index blobs through `turn` and returns the ready [`CreateMesh`] request.
    ///
    /// # Errors
    ///
    /// Returns [`Refused`] if storing either blob exceeds the actor's blob budget.
    pub fn create_mesh<Me>(turn: &mut Turn<'_, Me>) -> Result<CreateMesh, Refused> {
        let vertices = turn.put(Self::vertex_bytes())?;
        let indices = turn.put(Self::index_bytes())?;

        Ok(CreateMesh::fullscreen_quad(vertices, indices))
    }
}

/// How a mesh's vertices are laid out: how many bytes each takes, and each attribute a program's vertex stage reads
/// of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.vertex_layout")]
pub struct VertexLayout {
    pub stride: u32,
    pub attributes: Vec<Attribute>,
}

impl VertexLayout {
    /// Builds a tightly packed vertex layout with attributes at sequential locations starting at `0`, computing
    /// byte offsets and total stride from [`VertexFormat::bytes`].
    #[must_use]
    pub fn from_formats(formats: &[VertexFormat]) -> Self {
        Self::from_formats_starting(0, formats)
    }

    /// Builds a tightly packed vertex layout with attributes at sequential locations starting at `first_location`,
    /// useful for per-instance layouts placed after vertex locations.
    #[must_use]
    pub fn from_formats_starting(first_location: u32, formats: &[VertexFormat]) -> Self {
        let mut attributes = Vec::with_capacity(formats.len());
        let mut offset: u32 = 0;
        for (index, &format) in formats.iter().enumerate() {
            let location = first_location.saturating_add(u32::try_from(index).unwrap_or(u32::MAX));
            attributes.push(Attribute { location, format, offset });
            offset = offset.saturating_add(format.bytes());
        }

        Self { stride: offset, attributes }
    }

    /// Whether an attribute of this layout is read at `location`.
    #[must_use]
    pub fn reads(&self, location: u32) -> bool {
        self.attributes.iter().any(|attribute| attribute.location == location)
    }
}

/// One attribute of a vertex: the location a vertex stage reads it at, its format, and where in the vertex it lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.attribute")]
pub struct Attribute {
    pub location: u32,
    pub format: VertexFormat,
    pub offset: u32,
}

/// The format of a vertex attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.vertex_format")]
pub enum VertexFormat {
    Float32,
    Float32x2,
    Float32x3,
    Float32x4,
    Uint32,
    /// Four bytes, each read as a fraction from zero to one: a colour.
    Unorm8x4,
    /// Four signed bytes, each read as a fraction from minus one to one.
    Snorm8x4,
    /// Two unsigned 16-bit integers, each read as a fraction from zero to one.
    Unorm16x2,
    /// Two signed 16-bit integers, each read as a fraction from minus one to one: an oct-encoded normal.
    Snorm16x2,
    /// Two 16-bit IEEE 754 floating-point values, unpacked to `vec2<f32>`.
    Float16x2,
    /// Four 16-bit IEEE 754 floating-point values, unpacked to `vec4<f32>`.
    Float16x4,
}

impl VertexFormat {
    /// How many bytes an attribute of this format takes.
    #[must_use]
    pub const fn bytes(self) -> u32 {
        match self {
            Self::Float32
            | Self::Uint32
            | Self::Unorm8x4
            | Self::Snorm8x4
            | Self::Unorm16x2
            | Self::Snorm16x2
            | Self::Float16x2 => 4,
            Self::Float32x2 | Self::Float16x4 => 8,
            Self::Float32x3 => 12,
            Self::Float32x4 => 16,
        }
    }
}

/// A mesh the renderer made, which any actor handed it may draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.mesh_id")]
pub struct MeshId {
    pub(crate) id: u64,
}

#[cfg(feature = "testing")]
impl MeshId {
    /// Constructs a synthetic identifier for unit tests outside `aethereal-render`.
    #[must_use]
    pub const fn for_test(id: u64) -> Self {
        Self { id }
    }
}

/// What the renderer answers [`CreateMesh`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.meshed")]
pub enum Meshed {
    Made(MeshId),
    Refused(MeshRefused),
}

/// Why a mesh was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.mesh_refused")]
pub enum MeshRefused {
    /// The layout's stride is zero, or not a whole number of four bytes.
    Stride { stride: u32 },
    /// An attribute lies past the end of the vertex, or not on four bytes, or at a location past the sixteenth.
    Attribute { location: u32 },
    /// Two attributes are read at one location.
    Location { location: u32 },
    /// The vertices are no whole number of the stride, or there are none.
    Vertices { bytes: u64 },
    /// The indices are no whole number of triangles of `u32`s, or there are none.
    Indices { bytes: u64 },
    /// An index names a vertex past the last.
    Index { index: u32, vertices: u32 },
}

#[cfg(test)]
mod tests {
    use super::{Attribute, FullscreenQuad, VertexFormat, VertexLayout};

    #[test]
    fn vertex_layout_from_formats_computes_packed_offsets_and_stride() {
        // Catches offset accumulation or starting-location errors that cause vertex shaders to read misaligned fields.
        let layout = VertexLayout::from_formats(&[
            VertexFormat::Float32x3,
            VertexFormat::Snorm16x2,
            VertexFormat::Unorm8x4,
            VertexFormat::Float16x4,
        ]);
        assert_eq!(layout.stride, 28);
        assert_eq!(
            layout.attributes,
            vec![
                Attribute { location: 0, format: VertexFormat::Float32x3, offset: 0 },
                Attribute { location: 1, format: VertexFormat::Snorm16x2, offset: 12 },
                Attribute { location: 2, format: VertexFormat::Unorm8x4, offset: 16 },
                Attribute { location: 3, format: VertexFormat::Float16x4, offset: 20 },
            ]
        );

        let instances = VertexLayout::from_formats_starting(4, &[VertexFormat::Float32x4, VertexFormat::Uint32]);
        assert_eq!(instances.stride, 20);
        assert_eq!(instances.attributes[0].location, 4);
        assert_eq!(instances.attributes[1].location, 5);
        assert_eq!(instances.attributes[1].offset, 16);
    }

    #[test]
    fn fullscreen_quad_layout_and_buffers_have_expected_dimensions() {
        // Catches quad vertex/index byte-count mismatches that would fail `mesh::check`.
        let layout = FullscreenQuad::layout();
        assert_eq!(layout.stride, 8);
        assert_eq!(FullscreenQuad::vertex_bytes().len(), 32);
        assert_eq!(FullscreenQuad::index_bytes().len(), 24);
    }
}
