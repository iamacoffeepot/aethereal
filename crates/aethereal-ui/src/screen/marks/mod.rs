//! A screen's marks (ADR-0061): a mark the renderer makes of each SVG document its widgets show, one for each document
//! whatever widgets show it, kept while any does.
//!
//! ```text
//! layout ──> the documents its tree shows ──> one not kept ──> CreateMark ──> made ──> laid out again, drawn with it
//!                                         └─> one being made ──> the layout waits, as for a picture
//!        ──> drawn ──> a kept one no widget shows ──> its texture released once the list sent no longer names it
//! ```

#[cfg(test)]
mod tests;

use super::orders::Orders;
use super::pictures::{Making, Pictures};
use super::{Fresh, Screen};
use crate::pixels::PictureId;
use crate::svg::{SvgId, SvgSource};
use crate::tree::Flat;
use crate::widgets::Svg;
use aethereal_actor::{Answered, Level};
use aethereal_data::Plain;
use aethereal_render::Release;
use aethereal_render::mark::{MarkMade, Marked};
use aethereal_render::texture::TextureId;

/// A document's mark was asked for: the document, and the number of the making.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.marking")]
pub struct Marking {
    svg: SvgId,
    serial: u64,
}

/// What a screen has made of the documents it shows: each document's mark, by its id, in order, and the textures of
/// those no longer shown, released once the list sent no longer names them.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
pub struct Marks {
    kept: Vec<Kept>,
    releasing: Vec<TextureId>,
}

/// No marks: what a measuring that lays out no screen's widgets reads.
pub static NO_MARKS: Marks = Marks { kept: Vec::new(), releasing: Vec::new() };

/// One document's mark, and where its making stands.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
struct Kept {
    svg: SvgId,
    stage: Stage,
}

/// Where the making of a document's mark stands.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
enum Stage {
    /// It is asked for, by the making numbered `serial`.
    Asked {
        serial: u64,
    },
    Made(MarkMade),
    /// The renderer refused it, and why was logged: the widgets showing it measure and draw nothing.
    Refused,
}

/// What a layout shows that the renderer makes for it: its tree's pictures and marks, each once, in order, and whether
/// any is still being made.
pub(super) struct Shown {
    making: Making,
    pictures: Vec<PictureId>,
    marks: Vec<SvgId>,
}

impl Shown {
    /// Asks for a texture of each picture and a mark of each document `flat` shows that is not kept, in `pictures` and
    /// `marks`, each making numbered from `serial` on.
    pub(super) fn ask(
        (pictures, marks): (&mut Pictures, &mut Marks),
        flat: &[Flat<'_>],
        serial: &mut u64,
        orders: &mut Orders,
    ) -> Self {
        let (pictures_making, pictures) = pictures.ask(flat, serial, orders);
        let (marks_making, marks) = marks.ask(flat, serial, orders);
        let pictures_under = pictures_making == Making::Under;
        let marks_under = marks_making == Making::Under;
        let making = if pictures_under || marks_under {
            Making::Under
        } else {
            Making::Done
        };

        Self { making, pictures, marks }
    }

    /// Whether a picture or a mark the layout shows is still being made: it draws nothing then, as a layout that met a
    /// font's metrics still coming does, and the next after it is made lays out again.
    pub(super) fn waits(&self) -> bool {
        self.making == Making::Under
    }

    /// Lets go of each picture kept in `pictures` and each mark kept in `marks` that the layout about to be drawn does
    /// not show.
    pub(super) fn unshow(&self, pictures: &mut Pictures, marks: &mut Marks) {
        pictures.unshown(&self.pictures);
        marks.unshown(&self.marks);
    }
}

impl Marks {
    /// The documents `flat` shows, each once, in the order of their ids: a widget of no text shows none.
    fn shown<'flat>(flat: &[Flat<'flat>]) -> Vec<&'flat SvgSource> {
        let mut shown: Vec<&SvgSource> = flat
            .iter()
            .filter_map(|node| node.node.widget().as_any().downcast_ref::<Svg>())
            .map(|svg| &svg.source)
            .filter(|source| !source.is_empty())
            .collect();
        shown.sort_unstable_by_key(|source| source.id());
        shown.dedup_by_key(|source| source.id());

        shown
    }

    /// Asks for a mark of each document `flat` shows that is not kept, each making numbered from `serial` on: whether
    /// any is still being made, and the ids of every document shown, in order.
    pub(super) fn ask(&mut self, flat: &[Flat<'_>], serial: &mut u64, orders: &mut Orders) -> (Making, Vec<SvgId>) {
        let shown = Self::shown(flat);
        let mut making = Making::Done;
        for source in &shown {
            let svg = source.id();
            let stage = match self.kept.binary_search_by_key(&svg, |kept| kept.svg) {
                Ok(at) => self.kept[at].stage,
                Err(at) => {
                    let asked = Stage::Asked { serial: *serial };
                    orders.ask_mark(Marking { svg, serial: *serial }, (*source).clone());
                    *serial += 1;
                    self.kept.insert(at, Kept { svg, stage: asked });
                    asked
                }
            };
            if let Stage::Asked { .. } = stage {
                making = Making::Under;
            }
        }

        (making, shown.iter().map(|source| source.id()).collect())
    }

    /// Lets go of each mark kept that `shown`, every document a layout about to be drawn shows, leaves out: its texture
    /// is released once the list that layout sends no longer names it.
    pub(super) fn unshown(&mut self, shown: &[SvgId]) {
        let Self { kept, releasing } = self;
        kept.retain(|kept| {
            if shown.binary_search(&kept.svg).is_ok() {
                return true;
            }
            if let Stage::Made(made) = kept.stage {
                releasing.push(made.texture);
            }
            false
        });
    }

    /// Releases the textures of the marks no longer shown: called once the list sent no longer names them.
    pub(super) fn release(&mut self, orders: &mut Orders) {
        for texture in self.releasing.drain(..) {
            orders.release(Release::Texture(texture));
        }
    }

    /// Marks made of each document of `made`, as their asks were answered: what a widget's test measures by.
    #[cfg(test)]
    pub fn of(made: &[(SvgId, MarkMade)]) -> Self {
        let mut kept: Vec<Kept> = made.iter().map(|&(svg, made)| Kept { svg, stage: Stage::Made(made) }).collect();
        kept.sort_unstable_by_key(|kept| kept.svg);

        Self { kept, releasing: Vec::new() }
    }

    /// The mark made of `svg`, if one is.
    pub fn made(&self, svg: SvgId) -> Option<MarkMade> {
        let at = self.kept.binary_search_by_key(&svg, |kept| kept.svg).ok()?;

        match self.kept[at].stage {
            Stage::Made(made) => Some(made),
            Stage::Asked { .. } | Stage::Refused => None,
        }
    }

    /// The texture of the mark made of `svg`, if one is.
    pub(super) fn texture(&self, svg: SvgId) -> Option<TextureId> {
        self.made(svg).map(|made| made.texture)
    }

    /// The mark kept as `svg`, if its making numbered `serial` is still under way.
    fn making(&mut self, svg: SvgId, serial: u64) -> Option<&mut Kept> {
        let at = self.kept.binary_search_by_key(&svg, |kept| kept.svg).ok()?;
        let kept = &mut self.kept[at];

        (kept.stage == Stage::Asked { serial }).then_some(kept)
    }
}

impl Screen {
    /// A document's mark was made or refused: made, it is kept and the next `Prepare` lays the screen out with it;
    /// refused, why is logged, naming what the renderer could not draw, and its widgets draw nothing; one no longer
    /// shown has its texture released.
    pub fn marked(&mut self, answered: Answered<Marked>, context: Marking) -> Orders {
        let mut orders = Orders::default();
        let Marking { svg, serial } = context;
        let Some(kept) = self.marks.making(svg, serial) else {
            if let Answered::Yes(Marked::Made(made)) = answered {
                orders.release(Release::Texture(made.texture));
            }
            return orders;
        };
        kept.stage = match answered {
            Answered::Yes(Marked::Made(made)) => Stage::Made(made),
            refused => {
                orders.log(Level::Error, format!("the mark of the SVG {svg:?} was not made: {refused:?}"));
                Stage::Refused
            }
        };
        self.fresh = Fresh::Stale;

        orders
    }
}
