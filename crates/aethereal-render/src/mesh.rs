//! Meshes: vertices and the triangles that index them, asked for by any actor and checked as they are made
//! (ADR-0021).

use aethereal_actor::Bytes;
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

/// How a mesh's vertices are laid out: how many bytes each takes, and each attribute a program's vertex stage reads
/// of it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.vertex_layout")]
pub struct VertexLayout {
    pub stride: u32,
    pub attributes: Vec<Attribute>,
}

impl VertexLayout {
    /// Whether an attribute of this layout is read at `location`.
    #[must_use]
    pub fn reads(&self, location: u32) -> bool {
        self.attributes.iter().any(|attribute| attribute.location == location)
    }
}

/// One attribute of a vertex: the location a vertex stage reads it at, its format, and where in the vertex it lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.attribute")]
pub struct Attribute {
    pub location: u32,
    pub format: VertexFormat,
    pub offset: u32,
}

/// The format of a vertex attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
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
