//! Host-side mesh validation and wgpu vertex-format conversion (ADR-0021).

#[cfg(test)]
mod tests;

use crate::mesh::{MeshRefused, VertexFormat, VertexLayout};

impl VertexFormat {
    /// The format, as wgpu names it.
    #[must_use]
    pub const fn wgpu(self) -> wgpu::VertexFormat {
        match self {
            Self::Float32 => wgpu::VertexFormat::Float32,
            Self::Float32x2 => wgpu::VertexFormat::Float32x2,
            Self::Float32x3 => wgpu::VertexFormat::Float32x3,
            Self::Float32x4 => wgpu::VertexFormat::Float32x4,
            Self::Uint32 => wgpu::VertexFormat::Uint32,
            Self::Unorm8x4 => wgpu::VertexFormat::Unorm8x4,
            Self::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
            Self::Unorm16x2 => wgpu::VertexFormat::Unorm16x2,
            Self::Snorm16x2 => wgpu::VertexFormat::Snorm16x2,
            Self::Float16x2 => wgpu::VertexFormat::Float16x2,
            Self::Float16x4 => wgpu::VertexFormat::Float16x4,
        }
    }
}

/// A mesh's counts, as its check found them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counted {
    pub vertices: u32,
    pub indices: u32,
}

/// Checks a mesh before it is made: its layout, that its vertices are whole, and that every index names one of them.
///
/// # Errors
///
/// Why it would not be drawn as asked.
pub fn check(
    layout: &VertexLayout,
    vertices: &[u8],
    indices: &[u8],
    limits: &wgpu::Limits,
) -> Result<Counted, MeshRefused> {
    check_layout(layout, limits)?;

    let stride = u64::from(layout.stride);
    let vertex_bytes = vertices.len() as u64;
    let whole_vertices = vertex_bytes > 0 && vertex_bytes.is_multiple_of(stride);
    let counted = u32::try_from(vertex_bytes / stride);
    let (true, Ok(vertex_count)) = (whole_vertices, counted) else {
        return Err(MeshRefused::Vertices { bytes: vertex_bytes });
    };

    let index_bytes = indices.len() as u64;
    let whole_triangles = index_bytes > 0 && index_bytes.is_multiple_of(12);
    let counted = u32::try_from(index_bytes / 4);
    let (true, Ok(index_count)) = (whole_triangles, counted) else {
        return Err(MeshRefused::Indices { bytes: index_bytes });
    };
    let past = indices
        .chunks_exact(4)
        .map(|bytes| u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .find(|index| *index >= vertex_count);
    if let Some(index) = past {
        return Err(MeshRefused::Index { index, vertices: vertex_count });
    }

    Ok(Counted { vertices: vertex_count, indices: index_count })
}

/// Checks that a layout's stride is whole words within `limits.max_vertex_buffer_array_stride`, and that each
/// attribute lies inside it, on a word, at a location of its own within `limits.max_vertex_attributes`: what WebGPU
/// asks of a vertex buffer's layout.
pub fn check_layout(layout: &VertexLayout, limits: &wgpu::Limits) -> Result<(), MeshRefused> {
    let stride = layout.stride;
    let valid_stride = stride > 0 && stride.is_multiple_of(4) && stride <= limits.max_vertex_buffer_array_stride;
    if !valid_stride {
        return Err(MeshRefused::Stride { stride });
    }
    for (at, attribute) in layout.attributes.iter().enumerate() {
        let location = attribute.location;
        let end = attribute.offset.checked_add(attribute.format.bytes());
        let inside = end.is_some_and(|end| end <= stride);
        let aligned = attribute.offset.is_multiple_of(4);
        let readable = location < limits.max_vertex_attributes;
        let fits = inside && aligned && readable;
        if !fits {
            return Err(MeshRefused::Attribute { location });
        }
        let shared = layout.attributes[..at].iter().any(|before| before.location == location);
        if shared {
            return Err(MeshRefused::Location { location });
        }
    }

    Ok(())
}
