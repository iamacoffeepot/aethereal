//! The fonts a screen measures text by (ADR-0056: Layout is Taffy; ADR-0052): each face's metrics and its fallbacks',
//! asked of the renderer once, the first time a build meets the face, and kept for good, as a face's metrics never
//! change. A text needs its own font's regular face, which spaces its lines, and the face of each of its runs: a bold,
//! an italic, or inline code's monospace. It is measured with them by the renderer's own [`measure`], so its measured
//! box is the box it is drawn in, once for each wrap it is asked at while it stands unchanged ([`Texts`]). A text
//! whose faces' metrics have not all come is not measured, and the layout that met it is not drawn: the next `Prepare`
//! after they come lays it out.

#[cfg(test)]
mod tests;
mod texts;

use texts::Asking;
pub use texts::{Asker, Texts};

use crate::marks::{Marks, NO_MARKS};
use crate::svg::SvgId;
use crate::tree::KeyPath;
use aethereal_render::font::Metrics;
use aethereal_render::mark::MarkMade;
use aethereal_render::text::{
    Align, Carets, Face, Faces, Font, Laid, Measured, Run, Unheld, Wrap, carets, lay_out, measure,
};

/// What a screen knows of each face it has met, each [resolved](Face::resolved), so the faces that draw alike are one.
#[derive(Debug, Default)]
pub struct Fonts {
    known: Vec<(Face, Known)>,
}

/// What a screen knows of one face.
#[derive(Debug)]
enum Known {
    /// Its metrics are asked for, and have not come.
    Asked,
    /// Its own metrics, and its fallbacks', in the order they are tried.
    Read { own: Metrics, fallbacks: Vec<Metrics> },
    /// The renderer keeps no such font, or its metrics did not read: text set in it measures nothing and draws
    /// nothing.
    Refused,
}

impl Fonts {
    /// What is known of `face`, if it has been met.
    fn known(&self, face: Face) -> Option<&Known> {
        let face = face.resolved();
        self.known.iter().find(|(known, _)| *known == face).map(|(_, known)| known)
    }

    /// Notes that `face`'s metrics are asked for.
    pub fn asked(&mut self, face: Face) {
        self.set(face, Known::Asked);
    }

    /// Keeps `face`'s metrics, its own and its fallbacks'.
    pub fn read(&mut self, face: Face, own: Metrics, fallbacks: Vec<Metrics>) {
        self.set(face, Known::Read { own, fallbacks });
    }

    /// Notes that `face`'s metrics will not come.
    pub fn refused(&mut self, face: Face) {
        self.set(face, Known::Refused);
    }

    /// Sets what is known of `face`.
    fn set(&mut self, face: Face, known: Known) {
        let face = face.resolved();
        match self.known.iter_mut().find(|(met, _)| *met == face) {
            Some((_, was)) => *was = known,
            None => self.known.push((face, known)),
        }
    }

    /// A measuring of text with these fonts, at `scale` pixels to the logical pixel, keeping what it measures for a
    /// widget in `texts`, that knows no marks.
    pub fn measuring<'fonts>(&'fonts self, texts: &'fonts mut Texts, scale: f32) -> Measuring<'fonts> {
        self.measuring_with_marks(texts, &NO_MARKS, scale)
    }

    /// A measuring of text and marks with these fonts and `marks`, at `scale` pixels to the logical pixel, keeping
    /// what it measures for a widget in `texts`.
    pub fn measuring_with_marks<'fonts>(
        &'fonts self,
        texts: &'fonts mut Texts,
        marks: &'fonts Marks,
        scale: f32,
    ) -> Measuring<'fonts> {
        let unmet = Unmet { faces: Vec::new(), waited: false };

        Measuring { fonts: self, texts: Asking::new(texts), marks, whose: Whose::Unplaced, unmet, scale }
    }
}

/// A text is laid out by the faces whose metrics have come.
impl Faces for Fonts {
    type Fallback = Metrics;

    fn metrics(&self, face: Face) -> Option<(&Metrics, &[Metrics])> {
        match self.known(face)? {
            Known::Read { own, fallbacks } => Some((own, fallbacks.as_slice())),
            Known::Asked | Known::Refused => None,
        }
    }
}

/// Text measured with the fonts a screen knows, at its UI scale, for the widget being laid out or drawn, noting each
/// face met whose metrics have not come.
pub struct Measuring<'fonts> {
    fonts: &'fonts Fonts,
    texts: Asking<'fonts>,
    /// The marks its screen has made, which an [`Svg`](crate::widgets::Svg) measures and draws by (ADR-0061).
    marks: &'fonts Marks,
    whose: Whose<'fonts>,
    unmet: Unmet,
    scale: f32,
}

/// The faces a measuring met whose metrics have not come.
#[derive(Debug, Default)]
struct Unmet {
    /// Each face met that was never asked for, in the order first met.
    faces: Vec<Face>,
    /// Whether a text went unmeasured for want of a face's metrics.
    waited: bool,
}

impl Measuring<'_> {
    /// How many pixels a logical pixel is.
    #[must_use]
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// The mark its screen made of the SVG document `svg`, if one is made: none while it is being made, which the
    /// layout waits on, and none when the renderer refused it.
    #[must_use]
    pub fn mark(&self, svg: SvgId) -> Option<MarkMade> {
        self.marks.made(svg)
    }

    /// The box `runs` are laid out in, in `font` at `size` pixels to the em, each run in its own face, their lines
    /// broken as `wrap` says, as the renderer lays them out (see [`measure`]).
    ///
    /// # Errors
    ///
    /// [`Unmeasured::Waiting`] while a face's metrics have not come, noting every such face, so the screen asks for them
    /// all at once and draws nothing of this layout; [`Unmeasured::Refused`] for a face whose metrics will not come.
    pub fn text(&mut self, font: Font, size: f32, runs: &[Run], wrap: Wrap) -> Result<Measured, Unmeasured> {
        let Whose::Widget { path, asker } = self.whose else {
            self.ready(font, runs)?;
            return measure(self.fonts, font, size, runs, wrap).map_err(Unmeasured::from);
        };
        let asked = Asked { font, size, runs, wrap };

        self.texts.measure(path, asked, asker, self.fonts, &mut self.unmet)
    }

    /// Where a caret stands in the text `runs` make together, in `font` at `size` pixels to the em, each run in its own
    /// face, its lines broken as `wrap` says, as the renderer lays it out (see [`carets`]): for a widget that edits or
    /// selects its text. Laid out anew each time, as only input and drawing ask it, and nothing is kept.
    ///
    /// # Errors
    ///
    /// As [`Self::text`]'s, for want of a face's metrics.
    pub fn carets(&mut self, font: Font, size: f32, runs: &[Run], wrap: Wrap) -> Result<Carets, Unmeasured> {
        self.ready(font, runs)?;

        carets(self.fonts, font, size, runs, wrap).map_err(Unmeasured::from)
    }

    /// How tall one line of any text in `font` at `size` pixels to the em is, as [`Self::text`] measures each of its
    /// lines: its own font's line height, regular and upright, which neither its runs' faces nor its fallbacks change.
    /// Nothing is measured or kept.
    ///
    /// # Errors
    ///
    /// As [`Self::text`]'s, for want of the font's metrics.
    pub fn line(&mut self, font: Font, size: f32) -> Result<f32, Unmeasured> {
        self.ready(font, &[])?;
        let Some((own, _)) = self.fonts.metrics(Face::regular(font)) else {
            return Err(Unmeasured::Refused);
        };
        // A line's height is some thousands of font units, which an f32 holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let line = own.line_metrics().line_height() as f32 * own.pixels_per_unit(size);

        Ok(line)
    }

    /// `runs` laid out glyph by glyph in `font` at `size` pixels to the em, each in its own face, their lines broken and
    /// set as `layout` says, as the renderer lays them out to draw them: what a widget finds a place in its text by.
    /// Nothing is kept.
    ///
    /// # Errors
    ///
    /// As [`Self::text`]'s, for want of a face's metrics.
    pub fn laid(&mut self, font: Font, size: f32, runs: &[Run], layout: (Wrap, Align)) -> Result<Laid, Unmeasured> {
        self.ready(font, runs)?;

        lay_out(self.fonts, font, size, runs, layout).map_err(Unmeasured::from)
    }

    /// Whether a text went unmeasured for want of a face's metrics, so what was laid out is not drawn.
    pub(crate) const fn waited(&self) -> bool {
        self.unmet.waited
    }

    /// Each face met that was never asked for, in the order first met.
    pub(crate) fn into_unmet(self) -> Vec<Face> {
        self.unmet.faces
    }

    /// Whether every face a text in `font` of `runs` is set in has its metrics (see [`Unmet::ready`]).
    fn ready(&mut self, font: Font, runs: &[Run]) -> Result<(), Unmeasured> {
        self.unmet.ready(self.fonts, font, runs)
    }
}

impl Unmet {
    /// Whether every face a text in `font` of `runs` is set in has its metrics in `fonts`: its own font's regular face
    /// and each run's. Every face met whose metrics have not come is noted, and one never asked for is listed to ask
    /// for.
    fn ready(&mut self, fonts: &Fonts, font: Font, runs: &[Run]) -> Result<(), Unmeasured> {
        let mut ready = Ok(());
        for face in Face::of_text(font, runs) {
            let unready = match fonts.known(face) {
                Some(Known::Read { .. }) => continue,
                Some(Known::Refused) => Unmeasured::Refused,
                Some(Known::Asked) => Unmeasured::Waiting,
                None => {
                    if !self.faces.contains(&face) {
                        self.faces.push(face);
                    }
                    Unmeasured::Waiting
                }
            };
            // A face refused refuses the text, though others are still to come: it will never measure.
            ready = match (ready, unready) {
                (Err(Unmeasured::Refused), _) | (_, Unmeasured::Refused) => Err(Unmeasured::Refused),
                (Ok(()) | Err(Unmeasured::Waiting), Unmeasured::Waiting) => Err(Unmeasured::Waiting),
            };
        }
        if ready == Err(Unmeasured::Waiting) {
            self.waited = true;
        }

        ready
    }
}

impl<'fonts> Measuring<'fonts> {
    /// Measures for the widget at `path` from here on, as `asker` asks, keeping what it measures under its path.
    pub(crate) const fn at(&mut self, path: &'fonts KeyPath, asker: Asker) {
        self.whose = Whose::Widget { path, asker };
    }
}

/// Whose texts a measuring measures.
#[derive(Debug, Clone, Copy)]
enum Whose<'path> {
    /// No widget's in particular: each is measured afresh, and nothing is kept.
    Unplaced,
    /// The widget's at `path`, as `asker` asks: what it measures is kept under its path, and measured once.
    Widget { path: &'path KeyPath, asker: Asker },
}

/// A text a widget asks the box of: `runs` in `font` at `size` pixels to the em, its lines broken as `wrap` says.
#[derive(Debug, Clone, Copy)]
struct Asked<'runs> {
    font: Font,
    size: f32,
    runs: &'runs [Run],
    wrap: Wrap,
}

/// Why a text was not measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unmeasured {
    /// A face's metrics have not come.
    Waiting,
    /// A face's metrics will not come.
    Refused,
}

/// A face the renderer's layout found unheld, which [`Measuring`] checks for before it lays a text out, is one whose
/// metrics will not come.
impl From<Unheld> for Unmeasured {
    fn from(_: Unheld) -> Self {
        Self::Refused
    }
}
