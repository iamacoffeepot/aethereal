//! How a baked vertex, and what a placement binds in group 1, are laid out.

use crate::Likeness;
use crate::performer::Lens;
use crate::stage::Block;
use aethereal_ichor_mesh::{RestVertex, Span};
use aethereal_ichor_rig::{DualQuat, Weighted};
use aethereal_render::mesh::{Attribute, VertexFormat, VertexLayout};

/// How many bytes `Entity` takes in the shader.
pub const ENTITY_BYTES: usize = 448;

/// The fewest bytes `Shown` takes in the shader: its count and one span, as a binding is of something.
pub const LEAST_SHOWN_BYTES: usize = 32;

/// How many bytes `Shown` takes for a part of `spans`.
pub fn shown_bytes(spans: usize) -> u64 {
    let bytes = spans.saturating_mul(16).saturating_add(16);
    u64::try_from(bytes.max(LEAST_SHOWN_BYTES)).unwrap_or(u64::MAX)
}

/// A `RestVertex` as its `write` lays it out. `VertexFormat` has no 16-bit whole numbers, so the bones and the weights
/// are read two to a word.
pub fn vertices() -> VertexLayout {
    let words = [
        VertexFormat::Float32x3,
        VertexFormat::Uint32,
        VertexFormat::Uint32,
        VertexFormat::Uint32,
        VertexFormat::Uint32,
        VertexFormat::Uint32,
        VertexFormat::Uint32,
        VertexFormat::Uint32,
        VertexFormat::Uint32,
        VertexFormat::Unorm8x4,
        VertexFormat::Unorm8x4,
        VertexFormat::Unorm8x4,
    ];
    let mut offset = 0;
    let attributes = (0..).zip(words).map(|(location, format)| {
        let attribute = Attribute { location, format, offset };
        offset += format.bytes();
        attribute
    });
    VertexLayout { stride: u32::try_from(RestVertex::BYTES).unwrap_or(u32::MAX), attributes: attributes.collect() }
}

/// What the shader's `Entity` holds.
pub fn entity(number: u16, bones: u32, likeness: &Likeness, lenses: &[Lens]) -> Vec<u8> {
    let mut block = Block::default();
    block.whole(u32::from(number));
    block.whole(bones);
    block.fill(16);
    likeness.write(&mut block);
    Lens::write_all(lenses, &mut block);
    block.into_bytes()
}

pub fn palette(moves: &[DualQuat]) -> Vec<u8> {
    let mut block = Block::default();
    for each in moves {
        block.floats(&each.real.to_array());
        block.floats(&each.dual.to_array());
    }
    block.into_bytes()
}

/// What the shader's `Shown` holds of a part whose expressions are `spans`, as `weights` say. A part that several
/// solids make has several spans of one expression, and all of them are there: `shown_bytes` has room for every span.
pub fn shown(spans: &[Span], weights: &[Weighted]) -> Vec<u8> {
    let weighed = |span: &Span| {
        let weight = weights.iter().find(|weighted| weighted.expression == span.expression)?.weight;
        (weight > 0.0).then_some((*span, weight))
    };
    let showing: Vec<_> = spans.iter().filter_map(weighed).collect();

    let mut block = Block::default();
    block.whole(u32::try_from(showing.len()).unwrap_or(0));
    block.fill(16);
    for (span, weight) in showing {
        for part in [span.first_vertex, span.vertices, span.first_delta, weight.to_bits()] {
            block.whole(part);
        }
    }
    block.into_bytes()
}
