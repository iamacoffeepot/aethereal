#![no_main]

use aethereal_render::font::msdf::{BASE_PIXELS_PER_EM, DEFAULT_PADDING};
use aethereal_render::font::{Font, GlyphId};
use libfuzzer_sys::fuzz_target;

const MAX_FONT_BYTES: usize = 64 * 1024;
const MAX_SEGMENTS: usize = 512;

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > MAX_FONT_BYTES {
        return;
    }

    let Ok(font) = Font::read(data) else {
        return;
    };

    let _ = font.metrics().shape("AV To\n0");

    let count = font.glyph_count();
    if count == 0 {
        return;
    }

    // Pick a deterministic glyph from the font, preferring one with an outline of bounded segment count so
    // O(texels * edges) work stays fast while still exercising MSDF generation on every valid font.
    let start = usize::from(data[0]) % count;
    for offset in 0..count.min(16) {
        let Ok(index) = u16::try_from((start + offset) % count) else {
            continue;
        };
        let glyph = GlyphId(index);
        let Some(outline) = font.outline(glyph) else {
            continue;
        };
        if outline.contours.is_empty() {
            continue;
        }
        let segments: usize = outline.contours.iter().map(|contour| contour.segments.len()).sum();
        if segments <= MAX_SEGMENTS {
            let _ = font.msdf(glyph, BASE_PIXELS_PER_EM, DEFAULT_PADDING);
            break;
        }
    }
});
