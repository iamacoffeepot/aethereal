//! Unit tests for [`VoidBackdrop`] uniform byte layout, glyph slot packing, semantic word bank texture, and the pipeline
//! a backdrop moved onto new code makes again.

use aethereal_math::Vec2;
use aethereal_render::Release;
use aethereal_render::frame::FrameId;
use aethereal_render::mesh::MeshId;
use aethereal_render::placement::PlacementId;
use aethereal_render::program::ProgramId;
use aethereal_render::storage::StorageId;
use aethereal_render::text::{GlyphEntry, GlyphInk};
use aethereal_render::texture::TextureId;
use aethereal_render::uniforms::UniformsId;
use aethereal_ui::Viewport;

use super::shaders::{GLYPH_SLOT_BYTES, PARAMS_BYTES, WORD_BANK_HEIGHT, WORD_BANK_WIDTH, word_bank_pixels};
use super::{
    BackdropFocus, BackdropStyle, Field, Made, Mapper, MapperStyle, Pipeline, RECIPE, encode_params, pack_glyph_slots,
};

#[test]
fn params_uniform_packs_all_sixteen_f32_fields_in_wgsl_order() {
    // Tripwire: catches drift between Rust uniform packing and the 64-byte WGSL Params struct.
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

    let dark_bytes = encode_params(viewport, 2_500_000_000, style, 0.125, true);
    assert_eq!(dark_bytes.len(), PARAMS_BYTES as usize);
    let dark_words: Vec<f32> =
        dark_bytes.chunks_exact(4).map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])).collect();
    assert_eq!(
        dark_words,
        vec![1920.0, 1080.0, 2.5, 1.5, 12.0, 2.0, 1.0, 0.0, 1.0, 0.85, 0.04, 0.125, 1.0, 0.0, 0.0, 0.0]
    );

    let light_bytes = encode_params(viewport, 2_500_000_000, style, 0.125, false);
    assert_eq!(light_bytes.len(), PARAMS_BYTES as usize);
    let light_words: Vec<f32> =
        light_bytes.chunks_exact(4).map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])).collect();
    assert_eq!(
        light_words,
        vec![1920.0, 1080.0, 2.5, 1.5, 12.0, 2.0, 1.0, 0.0, 1.0, 0.85, 0.04, 0.125, 0.0, 0.0, 0.0, 0.0]
    );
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

/// A pipeline whose every resource has an id of its own.
fn made() -> Made {
    Made {
        field: Field {
            program: ProgramId::for_test(1),
            uniforms: UniformsId::for_test(2),
            frame: FrameId::for_test(3),
            texture: TextureId::for_test(4),
        },
        mapper: Mapper {
            mesh: MeshId::for_test(5),
            program: ProgramId::for_test(6),
            glyph_atlas: TextureId::for_test(7),
            glyph_slots: StorageId::for_test(8),
            word_bank: TextureId::for_test(9),
        },
        placement: PlacementId::for_test(10),
    }
}

#[test]
fn a_pipeline_made_from_another_recipe_is_released_whole_and_made_again() {
    // Catches a backdrop that moved onto code with another shader keeping the program its old code made, as a move
    // keeping a state of the same layout would; a remake that leaks what the old pipeline made, or releases a resource
    // still drawn before its placement; and one that remakes a pipeline still in flight, or one already current.
    let other = RECIPE ^ 1;
    let stale = Pipeline::Ready { recipe: other, made: made() };

    assert!(stale.is_stale(RECIPE));
    let releases = stale.releases();
    assert_eq!(releases.first(), Some(&Release::Placement(made().placement)));
    assert!(releases.contains(&Release::Program(made().field.program)));
    assert!(releases.contains(&Release::Program(made().mapper.program)));
    assert!(releases.contains(&Release::Frame(made().field.frame)));
    assert_eq!(releases.len(), 9, "everything made but the field's texture, which its frame takes with it");
    assert!(!Pipeline::Ready { recipe: RECIPE, made: made() }.is_stale(RECIPE));
    assert!(!Pipeline::Making { recipe: other }.is_stale(RECIPE), "a pipeline in flight finishes first");
    assert!(Pipeline::Unmade { recipe: other }.is_stale(RECIPE), "a refused pipeline is tried again on new code");
    assert!(!Pipeline::Unmade { recipe: RECIPE }.is_stale(RECIPE), "and not again on the code that refused it");
    assert!(Pipeline::Unread.is_stale(RECIPE));
    assert!(Pipeline::Unread.releases().is_empty());
}
