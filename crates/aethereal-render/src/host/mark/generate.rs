//! The blocking actor that makes a mark's field, off the render root's turn, as glyphs are generated (ADR-0052,
//! ADR-0061, ADR-0072): spawned per mark by [`Renderer`] with the SVG it was asked for, and answered with the field's
//! texels, which the render root makes a texture of, or why the mark was refused.

use super::Field;
use crate::Renderer;
use crate::mark::MarkRefused;
use aethereal_actor::{BlockingTurn, Bytes, Fault, Utf8, actor};
use aethereal_data::{Bound, Plain, text};
use aethereal_math::Vec2;

/// Makes the field of the mark `svg` holds, the text of an SVG document, read as text with no check (ADR-0062).
#[derive(Debug, Bound)]
#[kind(name = "aether.render.generate_mark")]
pub struct GenerateMark {
    pub svg: Utf8,
}

/// What [`MarkGenerator`] answers with: the field, `width` by `height` texels of RGBA in `rgba`, with the size of its
/// document's `viewBox` and the size it asks to be drawn at, or why the mark was refused.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.mark_generated")]
pub enum MarkGenerated {
    Field { width: u32, height: u32, rgba: Bytes, view_box: Vec2, size: Vec2 },
    Refused(MarkRefused),
}

/// What the render root keeps while a mark is generated: which mark it was asked for, by the number it gave the ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.marking")]
pub struct Marking {
    pub serial: u64,
}

/// What a [`MarkGenerator`] begins from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.mark_generator_config")]
pub struct MarkGeneratorConfig;

/// Keyed blocking child of [`Renderer`] that rasterises one SVG mark's MSDF off the step thread (ADR-0061, ADR-0072).
#[derive(Debug, Plain)]
#[kind(name = "aether.render.mark_generator")]
pub struct MarkGenerator;

#[actor(blocking, parent = Renderer, key = u64)]
impl MarkGenerator {
    fn begin(_: MarkGeneratorConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn generate(&mut self, req: GenerateMark, turn: &mut BlockingTurn<'_, Self>) -> Result<MarkGenerated, Fault> {
        let made = super::make(turn.read_utf8(&req.svg));
        let generated = match made {
            Ok(Field { width, height, rgba, view_box, size }) => turn.put(rgba).map_or_else(
                |_| {
                    MarkGenerated::Refused(MarkRefused::GenerationFailed(text!(
                        "the mark's field did not fit in the engine's blobs"
                    )))
                },
                |rgba| MarkGenerated::Field { width, height, rgba, view_box, size },
            ),
            Err(why) => MarkGenerated::Refused(why),
        };
        turn.close();

        Ok(generated)
    }
}
