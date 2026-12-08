//! Unit tests for [`VoidBackdrop`] uniform byte layout, glyph slot packing, and semantic word bank texture.

use aethereal_math::Vec2;
use aethereal_render::text::{GlyphEntry, GlyphInk};
use aethereal_ui::Viewport;

use super::shaders::{GLYPH_SLOT_BYTES, PARAMS_BYTES, WORD_BANK_HEIGHT, WORD_BANK_WIDTH, word_bank_pixels};
use super::{BackdropFocus, BackdropStyle, MapperStyle, encode_params, pack_glyph_slots};

#[test]
fn params_uniform_packs_all_twelve_f32_fields_in_wgsl_order() {
    // Tripwire: catches drift between Rust uniform packing and the 48-byte WGSL Params struct.
    let viewport = Viewport { size: Vec2::new(1280.0, 720.0), frame_width: 1920, frame_height: 1080, scale: 1.5 };
    let style = BackdropStyle {
        focus: BackdropFocus::Soft,
        mapper: MapperStyle::Engraving,
        cell_height_pixels: 12.0,
        edge_strokes: false,
        variable_weight: true,
        contrast: 0.85,
        weight_bias: 0.04,
    };

    let bytes = encode_params(viewport, 2_500_000_000, style, 0.125);
    assert_eq!(bytes.len(), PARAMS_BYTES as usize);

    let words: Vec<f32> =
        bytes.chunks_exact(4).map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])).collect();
    assert_eq!(words, vec![1920.0, 1080.0, 2.5, 1.5, 12.0, 2.0, 1.0, 0.0, 1.0, 0.85, 0.04, 0.125]);
}

#[test]
fn glyph_slot_packing_normalizes_atlas_uvs_and_cell_boxes() {
    // Catches inverted baseline math, wrong UV normalization, or mismatched 32-byte WGSL GlyphSlot stride.
    let entries = vec![
        GlyphEntry { x: 0, y: 0, width: 0, height: 0, left: 0, top: 0, advance_pixels: 28.8, ink: GlyphInk::Field },
        GlyphEntry {
            x: 128,
            y: 64,
            width: 32,
            height: 48,
            left: 2,
            top: 38,
            advance_pixels: 28.8,
            ink: GlyphInk::Field,
        },
    ];

    let (bytes, range_per_cell) = pack_glyph_slots((512, 256), 44.0, -12.0, 8.0, &entries);
    assert_eq!(bytes.len(), entries.len() * GLYPH_SLOT_BYTES as usize);
    assert!(range_per_cell > 0.0);

    let second = &bytes[GLYPH_SLOT_BYTES as usize..];
    let uv_x = f32::from_le_bytes([second[0], second[1], second[2], second[3]]);
    let uv_y = f32::from_le_bytes([second[4], second[5], second[6], second[7]]);
    let uv_w = f32::from_le_bytes([second[8], second[9], second[10], second[11]]);
    let uv_h = f32::from_le_bytes([second[12], second[13], second[14], second[15]]);
    assert_eq!((uv_x, uv_y, uv_w, uv_h), (0.25, 0.25, 0.0625, 0.1875));
}

#[test]
fn word_bank_covers_exact_texture_dimensions_with_printable_ascii() {
    // Catches row length mismatches or non-ASCII bytes that would fail CreateTexture validation or index past the MSDF atlas.
    let pixels = word_bank_pixels();

    assert_eq!(pixels.len(), (WORD_BANK_WIDTH * WORD_BANK_HEIGHT) as usize);
    assert!(pixels.iter().all(|byte| (32..=126).contains(byte)));
}
