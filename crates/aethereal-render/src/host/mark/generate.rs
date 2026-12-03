//! The job that makes a mark's field, off the render root's turn, as glyphs are generated (ADR-0052, ADR-0061): run by
//! the render root alone with the SVG it was asked for, and answered with the field's texels, which the render root
//! makes a texture of, or why the mark was refused.

use super::Field;
use crate::mark::MarkRefused;
use aethereal_actor::{Bytes, Fault, Job, Runner, Running, Utf8};
use aethereal_data::{Bound, Plain};
use aethereal_math::Vec2;

/// Makes the field of the mark `svg` holds, the text of an SVG document, read as text with no check (ADR-0062).
#[derive(Debug, Bound)]
#[kind(name = "aether.render.generate_mark")]
pub struct GenerateMark {
    pub svg: Utf8,
}

/// What the job answers with: the field, `width` by `height` texels of RGBA in `rgba`, with the size of its document's
/// `viewBox` and the size it asks to be drawn at, or why the mark was refused.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.mark_generated")]
pub enum MarkGenerated {
    Field { width: u32, height: u32, rgba: Bytes, view_box: Vec2, size: Vec2 },
    Refused(MarkRefused),
}

/// What the render root keeps for a job it ran: which mark it was asked for, by the number it gave the ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.marking")]
pub struct Marking {
    pub serial: u64,
}

/// It computes, on threads for computing, so no `Render` waits on a mark.
impl Job for GenerateMark {
    type Done = MarkGenerated;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<MarkGenerated, Fault> {
        let made = super::make(job.read_utf8(&self.svg));
        let generated = match made {
            Ok(Field { width, height, rgba, view_box, size }) => {
                MarkGenerated::Field { width, height, rgba: job.put(rgba), view_box, size }
            }
            Err(why) => MarkGenerated::Refused(why),
        };

        Ok(generated)
    }
}
