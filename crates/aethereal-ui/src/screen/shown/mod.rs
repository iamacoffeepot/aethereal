//! What a screen shows that the renderer builds asynchronously: pictures and SVG marks (ADR-0061).

#[cfg(test)]
mod tests;

use super::orders::Orders;
use super::pictures::{Making, Pictures};
use super::popups::{Stands, Surface};
use super::{Fresh, Screen};
use crate::marks::{MarkOutcome, Marking, Marks};
use crate::pixels::PictureId;
use crate::svg::SvgId;
use crate::tree::Flat;
use aethereal_actor::{Answered, Level};
use aethereal_render::Release;
use aethereal_render::mark::Marked;

/// What a layout shows that the renderer makes for it: its tree's pictures and marks, each once, in order, and whether
/// any is still being made.
pub struct Shown {
    making: Making,
    pictures: Vec<PictureId>,
    marks: Vec<SvgId>,
}

impl Shown {
    /// Asks for a texture of each picture and a mark of each document shown on visible `surfaces` of `flat` that is
    /// not kept, in `pictures` and `marks`, each making numbered from `serial` on. Hidden popup/tooltip subtrees are
    /// skipped so closed overlays do not eagerly upload and pin GPU textures.
    pub fn ask(
        (pictures, marks): (&mut Pictures, &mut Marks),
        flat: &[Flat<'_>],
        surfaces: &[Surface],
        serial: &mut u64,
        orders: &mut Orders,
    ) -> Self {
        let visible = |at: usize| surfaces[at].stands != Stands::Hidden;
        let (pictures_making, pictures) = pictures.ask(flat, visible, serial, orders);
        let marks_asked = marks.ask_where(flat, visible, serial);
        for (context, source) in marks_asked.asks {
            orders.ask_mark(context, source);
        }
        let making = if pictures_making == Making::Under || marks_asked.waiting {
            Making::Under
        } else {
            Making::Done
        };

        Self { making, pictures, marks: marks_asked.shown }
    }

    /// Whether a picture or a mark the layout shows is still being made: it draws nothing then, as a layout that met a
    /// font's metrics still coming does, and the next after it is made lays out again.
    pub fn waits(&self) -> bool {
        self.making == Making::Under
    }

    /// Lets go of each picture kept in `pictures` and each mark kept in `marks` that the layout about to be drawn does
    /// not show.
    pub fn unshow(&self, pictures: &mut Pictures, marks: &mut Marks) {
        pictures.unshown(&self.pictures);
        marks.unshown(&self.marks);
    }
}

impl Screen {
    /// A document's mark was made or refused: made, it is kept and the next `Prepare` lays the screen out with it;
    /// refused, why is logged, naming what the renderer could not draw, and its widgets draw nothing; one no longer
    /// shown has its texture released.
    pub fn marked(&mut self, answered: Answered<Marked>, context: Marking) -> Orders {
        let mut orders = Orders::default();
        match self.marks.finish(answered, context) {
            MarkOutcome::Made => self.fresh = Fresh::Stale,
            MarkOutcome::Refused(refused) => {
                let svg = context.svg();
                orders.log(Level::Error, format!("the mark of the SVG {svg:?} was not made: {refused:?}"));
                self.fresh = Fresh::Stale;
            }
            MarkOutcome::Stale(Some(texture)) => orders.release(Release::Texture(texture)),
            MarkOutcome::Stale(None) => {}
        }

        orders
    }
}
