//! A screen's marks cache (ADR-0061): one mark made by the renderer for each SVG document shown by widgets,
//! deduplicated by document id and kept while any widget shows it.

use crate::svg::{SvgId, SvgSource};
use crate::tree::Flat;

use aethereal_actor::Answered;
use aethereal_data::Plain;
use aethereal_render::mark::{MarkMade, Marked};
use aethereal_render::texture::TextureId;

/// A document's mark was asked for: the document, and the number of the making.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.marking")]
pub struct Marking {
    svg: SvgId,
    serial: u64,
}

impl Marking {
    /// The document whose mark was asked for.
    #[must_use]
    pub const fn svg(self) -> SvgId {
        self.svg
    }
}

/// What a layout's mark pass found: whether any mark is still being made, every document id shown in sorted order,
/// and any new mark requests to send to the renderer.
pub struct MarksAsked {
    /// Whether at least one shown mark is still waiting on the renderer.
    pub waiting: bool,
    /// Sorted, deduplicated document ids shown in this layout.
    pub shown: Vec<SvgId>,
    /// New `(context, source)` pairs to ask the renderer to generate.
    pub asks: Vec<(Marking, SvgSource)>,
}

/// Outcome of delivering a renderer answer to [`Marks::finish`].
pub enum MarkOutcome {
    /// The mark is now ready; the screen should lay out again.
    Made,
    /// The renderer refused or failed the mark; the screen should log the refusal and lay out again.
    Refused(Answered<Marked>),
    /// The answer no longer matches an in-flight request; if a texture was produced, it must be released.
    Stale(Option<TextureId>),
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

impl Marks {
    /// The documents `flat` shows for nodes passing `include`, each once, in the order of their ids: a widget of no
    /// text shows none.
    fn shown_where<'flat>(flat: &[Flat<'flat>], include: impl Fn(usize) -> bool) -> Vec<&'flat SvgSource> {
        let mut shown: Vec<&SvgSource> = flat
            .iter()
            .enumerate()
            .filter(|(at, _)| include(*at))
            .filter_map(|(_, node)| node.node.widget().svg_source())
            .filter(|source| !source.is_empty())
            .collect();
        shown.sort_unstable_by_key(|source| source.id());
        shown.dedup_by_key(|source| source.id());

        shown
    }

    /// Collects the mark requests needed for every document `flat` shows that is not yet kept, numbering each new
    /// request from `serial` on.
    pub fn ask(&mut self, flat: &[Flat<'_>], serial: &mut u64) -> MarksAsked {
        self.ask_where(flat, |_| true, serial)
    }

    /// Collects the mark requests needed for every document shown by nodes in `flat` matching `include` that is not
    /// yet kept, numbering each new request from `serial` on.
    pub fn ask_where(&mut self, flat: &[Flat<'_>], include: impl Fn(usize) -> bool, serial: &mut u64) -> MarksAsked {
        let shown = Self::shown_where(flat, include);
        let mut waiting = false;
        let mut asks = Vec::new();
        for source in &shown {
            let svg = source.id();
            let stage = match self.kept.binary_search_by_key(&svg, |kept| kept.svg) {
                Ok(at) => self.kept[at].stage,
                Err(at) => {
                    let asked = Stage::Asked { serial: *serial };
                    asks.push((Marking { svg, serial: *serial }, (*source).clone()));
                    *serial += 1;
                    self.kept.insert(at, Kept { svg, stage: asked });
                    asked
                }
            };
            if let Stage::Asked { .. } = stage {
                waiting = true;
            }
        }

        MarksAsked { waiting, shown: shown.iter().map(|source| source.id()).collect(), asks }
    }

    /// Lets go of each mark kept that `shown`, every document a layout about to be drawn shows, leaves out: its texture
    /// is released once the list that layout sends no longer names it.
    pub fn unshown(&mut self, shown: &[SvgId]) {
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

    /// Drains the textures of marks no longer shown so the caller can release them once the draw list no longer names
    /// them.
    pub fn drain_releasing(&mut self) -> impl Iterator<Item = TextureId> + '_ {
        self.releasing.drain(..)
    }

    /// Records the renderer's answer for an in-flight mark request.
    pub fn finish(&mut self, answered: Answered<Marked>, context: Marking) -> MarkOutcome {
        let Marking { svg, serial } = context;
        let Some(kept) = self.making(svg, serial) else {
            let texture = if let Answered::Yes(Marked::Made(made)) = answered {
                Some(made.texture)
            } else {
                None
            };
            return MarkOutcome::Stale(texture);
        };
        if let Answered::Yes(Marked::Made(made)) = answered {
            kept.stage = Stage::Made(made);
            MarkOutcome::Made
        } else {
            kept.stage = Stage::Refused;
            MarkOutcome::Refused(answered)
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
    pub fn texture(&self, svg: SvgId) -> Option<TextureId> {
        self.made(svg).map(|made| made.texture)
    }

    /// The mark kept as `svg`, if its making numbered `serial` is still under way.
    fn making(&mut self, svg: SvgId, serial: u64) -> Option<&mut Kept> {
        let at = self.kept.binary_search_by_key(&svg, |kept| kept.svg).ok()?;
        let kept = &mut self.kept[at];

        (kept.stage == Stage::Asked { serial }).then_some(kept)
    }
}
