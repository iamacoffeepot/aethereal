//! Marks as the render root makes them (ADR-0061): an ask's SVG handed to a job that makes its field off the turn, and
//! the field made a texture, kept for the actor that asked, once the job answers.

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use super::resources::uploaded;
use super::text::Opened;
use super::{Kept, Renderer};
use crate::host::mark::Field;
use crate::host::mark::generate::{GenerateMark, MarkGenerated, MarkGenerator, MarkGeneratorConfig, Marking};
use crate::mark::{CreateMark, MARK_FIELD_SIZE, MARK_PADDING, MOST_MARK_BYTES, MarkMade, MarkRefused, Marked};
use crate::texture::{self, TextureFormat, TextureId};
use aethereal_actor::{Answered, Fault, Reply, Spawn, Turn};
use aethereal_data::{ActorId, text};

impl Kept {
    /// Makes a texture of the mark's `field` on `gpu`'s device and queue, kept for `maker`, and answers the mark: none when `maker` has
    /// ended since it asked, as nothing it made is kept past its end; refused when the GPU holds no texture its size.
    pub(super) fn mark(&mut self, gpu: Opened<'_>, maker: ActorId, field: &Field) -> Option<Marked> {
        if !self.makers.watches(maker) {
            return None;
        }
        let Field { width, height, rgba, view_box, size } = field;
        let checked = texture::check(*width, *height, TextureFormat::Rgba8, rgba, self.longest);
        if let Err(why) = checked {
            return Some(Marked::Refused(MarkRefused::GenerationFailed(text!("its texture was refused: {why:?}"))));
        }
        let made = uploaded(gpu, (*width, *height), TextureFormat::Rgba8, rgba);
        let id = self.ids.next();
        self.textures.keep(id, maker, made);
        // The padding is a few texels, which an f32 holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let range = MARK_PADDING as f32;

        Some(Marked::Made(MarkMade {
            texture: TextureId { id },
            view_box: *view_box,
            size: *size,
            width: *width,
            height: *height,
            field_size: MARK_FIELD_SIZE,
            range,
        }))
    }
}

impl Renderer {
    /// Hands the mark's SVG to a job that makes its field, unless it is past [`MOST_MARK_BYTES`], and holds the ask,
    /// answered once the job is: the asker is watched from now, so a mark made after it ended is not kept.
    pub(crate) fn handle_create_mark(
        &mut self,
        create: CreateMark,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Marked>, Fault> {
        let bytes = turn.read_utf8(&create.svg).len() as u64;
        if bytes > MOST_MARK_BYTES {
            return Ok(Reply::Now(Marked::Refused(MarkRefused::TooLarge { bytes, most: MOST_MARK_BYTES })));
        }
        let (maker, serial) = self.kept_for(turn, |kept, maker| (maker, kept.ids.next()))?;
        let Ok(generator) = turn.spawn::<MarkGenerator>(&serial, MarkGeneratorConfig) else {
            return Ok(Reply::Now(Marked::Refused(MarkRefused::GenerationFailed(text!(
                "the mark generator could not start"
            )))));
        };
        turn.to(generator).ask(&GenerateMark { svg: create.svg }, &Marking { serial })?;
        let (held, later) = turn.hold();
        self.owed.marks.push((serial, maker, held));

        Ok(Reply::Later(later))
    }

    /// Makes the texture of the field the job made, and answers the mark's ask with it, or with why it was refused. A
    /// mark whose asker has ended is let go, its ask unanswered.
    pub(crate) fn handle_mark_generated(
        &mut self,
        (answered, Marking { serial }): (Answered<MarkGenerated>, Marking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(at) = self.owed.marks.iter().position(|(owed, ..)| *owed == serial) else {
            return Ok(());
        };
        let (_, maker, held) = self.owed.marks.swap_remove(at);
        let field = match answered {
            Answered::Yes(MarkGenerated::Field { width, height, rgba, view_box, size }) => {
                Field { width, height, rgba: turn.read(&rgba).to_vec(), view_box, size }
            }
            Answered::Yes(MarkGenerated::Refused(why)) => {
                turn.answer(held, &Marked::Refused(why))?;
                return Ok(());
            }
            Answered::No(why) => {
                let why = MarkRefused::GenerationFailed(text!("its job did not finish: {why:?}"));
                turn.answer(held, &Marked::Refused(why))?;
                return Ok(());
            }
        };
        let gpu = turn.open(&mut self.gpu)?;
        let (device, queue) = (gpu.device().clone(), gpu.queue().clone());
        let kept = turn.open(&mut self.kept)?;
        let Some(marked) = kept.mark((&device, &queue), maker, &field) else {
            return Ok(());
        };
        if let Marked::Made(_) = marked {
            kept.mark_queue_write();
            kept.mark_dirty();
            self.watch.uploaded(field.rgba.len());
        }
        turn.answer(held, &marked)?;

        Ok(())
    }
}
