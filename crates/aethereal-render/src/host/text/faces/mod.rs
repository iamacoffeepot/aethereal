//! The fonts the render root keeps (ADR-0052): its own three, compiled in, its proportional and monospace fonts each a
//! face for every weight and slant and its math font one face, each face falling back to its own colour emoji font,
//! compiled in too, the math font to its proportional font's regular face first, and each an actor made, each a face of its own and
//! the faces of its fallbacks, fixed as it was made. A face is read once and shared, by every font made from it and
//! every text laid out in it, so a text keeps drawing, and is written, after a font it is set in is released, and a
//! font keeps its fallbacks after they are released. Each face's metrics are encoded once, as a blob kept for the
//! face's life, and every ask for a face's metrics is answered with those blobs.

#[cfg(test)]
pub mod tests;

use crate::font::{self, Metrics};
use crate::host::made::Made;
use crate::host::text::atlas::GlyphKey;
use crate::text::{self, Font, FontId, FontMetrics, FontNotMade, Run, Slant, TextRefused, Unheld, Weight};
#[cfg(test)]
use crate::text::{Align, Wrap, lay_out};
use crate::text::{Laid, LaidGlyph, Shaped, Which, shape};
use aethereal_actor::{Bytes, Refused};
use std::sync::Arc;

/// The renderer's own proportional font, regular: IBM Plex Sans Regular (SIL OFL), as the owner chose (ADR-0052).
pub const SANS: &[u8] = include_bytes!("../../../../fonts/IBMPlexSans-Regular.ttf");

/// The renderer's own proportional font, bold: IBM Plex Sans Bold (SIL OFL).
pub const SANS_BOLD: &[u8] = include_bytes!("../../../../fonts/IBMPlexSans-Bold.ttf");

/// The renderer's own proportional font, italic: IBM Plex Sans Italic (SIL OFL).
pub const SANS_ITALIC: &[u8] = include_bytes!("../../../../fonts/IBMPlexSans-Italic.ttf");

/// The renderer's own proportional font, bold and italic: IBM Plex Sans Bold Italic (SIL OFL).
pub const SANS_BOLD_ITALIC: &[u8] = include_bytes!("../../../../fonts/IBMPlexSans-BoldItalic.ttf");

/// The renderer's own monospace font, regular: IBM Plex Mono Regular (SIL OFL), as the owner chose (ADR-0052).
pub const MONO: &[u8] = include_bytes!("../../../../fonts/IBMPlexMono-Regular.ttf");

/// The renderer's own monospace font, bold: IBM Plex Mono Bold (SIL OFL).
pub const MONO_BOLD: &[u8] = include_bytes!("../../../../fonts/IBMPlexMono-Bold.ttf");

/// The renderer's own monospace font, italic: IBM Plex Mono Italic (SIL OFL).
pub const MONO_ITALIC: &[u8] = include_bytes!("../../../../fonts/IBMPlexMono-Italic.ttf");

/// The renderer's own monospace font, bold and italic: IBM Plex Mono Bold Italic (SIL OFL).
pub const MONO_BOLD_ITALIC: &[u8] = include_bytes!("../../../../fonts/IBMPlexMono-BoldItalic.ttf");

/// The renderer's own math font, one face: Libertinus Math Regular (SIL OFL), as the owner chose (ADR-0052). Its
/// letters in each style are Unicode's mathematical alphanumeric symbols, so it has no other face.
pub const MATH: &[u8] = include_bytes!("../../../../fonts/LibertinusMath-Regular.ttf");

/// The renderer's own colour emoji font, the fallback of every face of its own three: Noto Color Emoji (SIL OFL), its
/// glyphs PNG images in `CBDT` (ADR-0052).
pub const EMOJI: &[u8] = include_bytes!("../../../../fonts/NotoColorEmoji.ttf");

/// Which font a glyph is of, as the atlas keys it: a face of one of the renderer's own, by its weight and slant, its
/// math font, its emoji font, or one read from bytes, numbered as it was read, a number no other is given again. A font made from one
/// of the renderer's own is keyed as that face, so its glyphs are the ones already in the atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FontKey {
    Sans(Weight, Slant),
    Mono(Weight, Slant),
    Math,
    Emoji,
    Read(u64),
}

/// A font read, beside its key and its metrics as the blob they were encoded into.
#[derive(Debug, Clone)]
pub struct Face {
    pub key: FontKey,
    pub font: Arc<font::Font>,
    pub metrics: Bytes,
}

/// A font as texts are laid out in it: its own face, and its fallbacks' own faces, in the order they are tried. A
/// fallback's own fallbacks are not among them.
#[derive(Debug, Clone)]
pub struct Typeface {
    pub own: Face,
    pub fallbacks: Vec<Face>,
}

/// What a font is made of: one of the renderer's own, its regular face shared, or a font read from bytes, with its
/// metrics put.
pub enum Own {
    Sans,
    Mono,
    Math,
    Read { font: Arc<font::Font>, metrics: Bytes },
}

/// One of the renderer's own fonts: a typeface for each weight and slant.
struct Styles {
    regular: Typeface,
    bold: Typeface,
    italic: Typeface,
    bold_italic: Typeface,
}

/// The fonts kept: the renderer's own three, each face falling back to its own emoji font, the math font to its
/// proportional font's regular face first, that emoji font's face, those actors made, by id, and how many fonts have
/// been read from bytes, which numbers the next.
pub struct Faces {
    sans: Styles,
    mono: Styles,
    math: Typeface,
    emoji: Face,
    pub made: Made<Typeface>,
    read: u64,
}

/// The typefaces a text is laid out in: its own font's, regular and upright, first, then each other face its runs are
/// set in, each once, kept with the text so it draws, and is written, after a font it is set in is released.
#[derive(Debug, Clone)]
pub struct TextFaces {
    font: Font,
    faces: Vec<(text::Face, Typeface)>,
}

impl Face {
    /// The font `font` read, keyed `key`, its metrics put as a blob by `put`.
    ///
    /// # Errors
    ///
    /// [`FontNotMade::Unstored`] when the blob was not put.
    pub fn new(
        key: FontKey,
        font: Arc<font::Font>,
        put: impl FnOnce(Vec<u8>) -> Result<Bytes, Refused>,
    ) -> Result<Self, FontNotMade> {
        let metrics = put(font.metrics().encode()).map_err(|_| FontNotMade::Unstored)?;

        Ok(Self { key, font, metrics })
    }
}

/// A face's metrics are its font's.
impl AsRef<Metrics> for Face {
    fn as_ref(&self) -> &Metrics {
        self.font.metrics()
    }
}

impl Typeface {
    /// The face of the font `which` names: its own, or the fallback at its index. None for a fallback it has not.
    pub fn face(&self, which: Which) -> Option<&Face> {
        match which {
            Which::Own => Some(&self.own),
            Which::Fallback(at) => self.fallbacks.get(at),
        }
    }

    /// Its metrics, as the blobs kept for them: its own face's, then each fallback's, in order.
    pub fn metrics(&self) -> FontMetrics {
        let fallbacks = self.fallbacks.iter().map(|face| face.metrics.clone()).collect();

        FontMetrics::Read { own: self.own.metrics.clone(), fallbacks }
    }
}

impl Styles {
    /// The typeface of `weight` and `slant`.
    const fn get(&self, weight: Weight, slant: Slant) -> &Typeface {
        match (weight, slant) {
            (Weight::Regular, Slant::Upright) => &self.regular,
            (Weight::Bold, Slant::Upright) => &self.bold,
            (Weight::Regular, Slant::Italic) => &self.italic,
            (Weight::Bold, Slant::Italic) => &self.bold_italic,
        }
    }
}

impl TextFaces {
    /// The typefaces a text in `font` of `runs` is laid out in, each found by `find`.
    ///
    /// # Errors
    ///
    /// [`TextRefused::Font`] when `find` finds no typeface for the text's own font, or for a run's.
    fn gather(font: Font, runs: &[Run], find: impl Fn(text::Face) -> Option<Typeface>) -> Result<Self, TextRefused> {
        let wanted = text::Face::of_text(font, runs);
        let mut faces: Vec<(text::Face, Typeface)> = Vec::new();
        for face in wanted {
            if faces.iter().any(|(held, _)| *held == face) {
                continue;
            }
            let typeface = find(face).ok_or(TextRefused::Font)?;
            faces.push((face, typeface));
        }

        Ok(Self { font, faces })
    }

    /// The typefaces the same text, written as `runs`, is laid out in: each it holds kept, and each other found in
    /// `kept`, as a run may name a face the text was not set in before.
    ///
    /// # Errors
    ///
    /// [`TextRefused::Font`] when a run names a font neither it nor `kept` holds: never made, or released.
    pub fn rewritten(&self, kept: &Faces, runs: &[Run]) -> Result<Self, TextRefused> {
        Self::gather(self.font, runs, |face| self.typeface(face).or_else(|| kept.typeface(face)).cloned())
    }

    /// The typeface of `face`, if the text is set in it.
    pub fn typeface(&self, face: text::Face) -> Option<&Typeface> {
        self.faces.iter().find(|(held, _)| *held == face).map(|(_, typeface)| typeface)
    }

    /// The face that draws `glyph`, of a text laid out in it: none for a face it does not hold.
    pub fn face(&self, glyph: &LaidGlyph) -> Option<&Face> {
        self.typeface(glyph.face)?.face(glyph.font)
    }

    /// `runs` laid out in it at `size` pixels to the em, wrapped and aligned as `shaping` says.
    ///
    /// # Errors
    ///
    /// [`Unheld`] for a run in a face it does not hold: the runs it was gathered for, or rewritten for, never are.
    /// Shapes `runs` in it at `size` pixels to the em, independent of wrap width, alignment, and run colours.
    ///
    /// # Errors
    ///
    /// [`Unheld`] for a run in a face it does not hold: the runs it was gathered for, or rewritten for, never are.
    pub fn shape(&self, size: f32, runs: &[Run]) -> Result<Shaped, Unheld> {
        shape(self, self.font, size, runs)
    }

    #[cfg(test)]
    pub fn lay_out(&self, size: f32, runs: &[Run], shaping: (Wrap, Align)) -> Result<Laid, Unheld> {
        lay_out(self, self.font, size, runs, shaping)
    }

    /// The atlas's key for `glyph`, of a text laid out in it. None for a glyph of a font it has not.
    pub fn key(&self, glyph: &LaidGlyph) -> Option<GlyphKey> {
        self.face(glyph).map(|face| GlyphKey { font: face.key, glyph: glyph.glyph })
    }

    /// The atlas's keys for every glyph `laid`, a text laid out in it, draws, each once.
    pub fn keys(&self, laid: &Laid) -> impl Iterator<Item = GlyphKey> + use<> {
        let mut keys: Vec<GlyphKey> = laid.glyphs.iter().filter_map(|glyph| self.key(glyph)).collect();
        keys.sort_unstable();
        keys.dedup();

        keys.into_iter()
    }
}

/// A text is laid out by the faces it holds.
impl text::Faces for TextFaces {
    type Fallback = Face;

    fn metrics(&self, face: text::Face) -> Option<(&Metrics, &[Face])> {
        self.typeface(face).map(|typeface| (typeface.own.font.metrics(), typeface.fallbacks.as_slice()))
    }
}

impl Faces {
    /// The renderer's own fonts, read, their metrics put as blobs by `put`, and no other: the four faces of each of its
    /// proportional and monospace fonts, each falling back to its emoji font, its math font's one face, falling back to
    /// the proportional font's regular face, then the emoji font, and that emoji font.
    ///
    /// # Errors
    ///
    /// Why one of its own was not read, which a font compiled in never is, or its metrics not put.
    pub fn new(mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>) -> Result<Self, FontNotMade> {
        let mut face = |key, bytes| {
            let font = font::Font::read(bytes).map_err(FontNotMade::Read)?;
            Face::new(key, Arc::new(font), &mut put)
        };
        let emoji = face(FontKey::Emoji, EMOJI)?;
        let mut styles = |key: fn(Weight, Slant) -> FontKey,
                          [regular, bold, italic, bold_italic]: [&'static [u8]; 4]| {
            let mut typeface = |weight, slant, bytes| {
                Ok::<_, FontNotMade>(Typeface { own: face(key(weight, slant), bytes)?, fallbacks: vec![emoji.clone()] })
            };
            Ok::<_, FontNotMade>(Styles {
                regular: typeface(Weight::Regular, Slant::Upright, regular)?,
                bold: typeface(Weight::Bold, Slant::Upright, bold)?,
                italic: typeface(Weight::Regular, Slant::Italic, italic)?,
                bold_italic: typeface(Weight::Bold, Slant::Italic, bold_italic)?,
            })
        };
        let sans = styles(FontKey::Sans, [SANS, SANS_BOLD, SANS_ITALIC, SANS_BOLD_ITALIC])?;
        let mono = styles(FontKey::Mono, [MONO, MONO_BOLD, MONO_ITALIC, MONO_BOLD_ITALIC])?;
        // Libertinus Math draws math, and the Latin and Greek around it; a character of prose it lacks, in `\text{…}`,
        // draws upright in Sans rather than as a box.
        let math =
            Typeface { own: face(FontKey::Math, MATH)?, fallbacks: vec![sans.regular.own.clone(), emoji.clone()] };

        Ok(Self { sans, mono, math, emoji, made: Made::default(), read: 0 })
    }

    /// The typeface that draws `face`, [resolved](text::Face::resolved): none when it names a font not made, or
    /// released.
    pub fn typeface(&self, face: text::Face) -> Option<&Typeface> {
        let text::Face { font, weight, slant } = face.resolved();
        match font {
            Font::Sans => Some(self.sans.get(weight, slant)),
            Font::Mono => Some(self.mono.get(weight, slant)),
            Font::Math => Some(&self.math),
            Font::Made(id) => self.made.get(id.id),
        }
    }

    /// The typefaces a text in `font` of `runs` is laid out in.
    ///
    /// # Errors
    ///
    /// [`TextRefused::Font`] when its font, or a run's, is not kept: never made, or released.
    pub fn text(&self, font: Font, runs: &[Run]) -> Result<TextFaces, TextRefused> {
        TextFaces::gather(font, runs, |face| self.typeface(face).cloned())
    }

    /// The font made of `own` with the fallbacks `fallbacks` name, to keep: the face of one of the renderer's own
    /// shared, its glyphs the ones in the atlas, and each fallback's own face, so it does not change when they are
    /// released, and their fallbacks are not tried. A font made of one of the renderer's own falls back last to the
    /// renderer's emoji font, as that one does, and one made of its math font to its proportional font's regular face,
    /// then its emoji font.
    ///
    /// # Errors
    ///
    /// [`FontNotMade::Fallback`], naming the first fallback that is not kept: never made, or released.
    pub fn make(&mut self, own: Own, fallbacks: &[FontId]) -> Result<Typeface, FontNotMade> {
        let mut fallbacks = self.fallbacks(fallbacks)?;
        let own = match own {
            Own::Sans => self.sans.regular.own.clone(),
            Own::Mono => self.mono.regular.own.clone(),
            Own::Math => self.math.own.clone(),
            Own::Read { font, metrics } => {
                self.read += 1;
                Face { key: FontKey::Read(self.read), font, metrics }
            }
        };
        match own.key {
            FontKey::Sans(..) | FontKey::Mono(..) => fallbacks.push(self.emoji.clone()),
            FontKey::Math => fallbacks.extend(self.math.fallbacks.iter().cloned()),
            FontKey::Emoji | FontKey::Read(_) => {}
        }

        Ok(Typeface { own, fallbacks })
    }

    /// The fallbacks `fonts` name, each its own face, in order.
    fn fallbacks(&self, fonts: &[FontId]) -> Result<Vec<Face>, FontNotMade> {
        fonts
            .iter()
            .zip(0..)
            .map(|(font, fallback)| {
                let kept = self.made.get(font.id).ok_or(FontNotMade::Fallback { fallback })?;
                Ok(kept.own.clone())
            })
            .collect()
    }
}
