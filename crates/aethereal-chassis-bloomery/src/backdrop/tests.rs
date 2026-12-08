//! Unit tests for [`VoidBackdrop`] uniform byte layout and semantic word bank texture.

use aethereal_math::Vec2;
use aethereal_ui::Viewport;

use super::encode_params;
use super::shaders::{PARAMS_BYTES, WORD_BANK_HEIGHT, WORD_BANK_WIDTH, word_bank_pixels};
use super::{BackdropFocus, BackdropStyle, MapperStyle};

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

    let bytes = encode_params(viewport, 2_500_000_000, style);
    assert_eq!(bytes.len(), PARAMS_BYTES as usize);

    let words: Vec<f32> =
        bytes.chunks_exact(4).map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])).collect();
    assert_eq!(words, vec![1920.0, 1080.0, 2.5, 1.5, 12.0, 2.0, 1.0, 0.0, 1.0, 0.85, 0.04, 0.0]);
}

#[test]
fn word_bank_covers_exact_texture_dimensions_with_printable_ascii() {
    // Catches row length mismatches or non-ASCII bytes that would fail CreateTexture validation or index past the MSDF atlas.
    let pixels = word_bank_pixels();

    assert_eq!(pixels.len(), (WORD_BANK_WIDTH * WORD_BANK_HEIGHT) as usize);
    assert!(pixels.iter().all(|byte| (32..=126).contains(byte)));
}
