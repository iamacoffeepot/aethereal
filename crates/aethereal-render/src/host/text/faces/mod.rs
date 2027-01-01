//! The fonts the render root keeps (ADR-0052): its own three, compiled in, its proportional and monospace fonts each a
//! face for every weight and slant and its math font one face, each face falling back to its own colour emoji font and
//! then its monochrome symbol font, both compiled in too, the math font to its proportional font's regular face first,
//! and each an actor made, each a face of its own and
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
use aethereal_actor::Bytes;
#[cfg(test)]
use aethereal_actor::Refused;
use std::sync::{Arc, OnceLock};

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

/// The renderer's own colour emoji font, the first fallback of `Sans` and `Mono` and after `Sans` regular for `Math`:
/// Noto Color Emoji (SIL OFL), its glyphs PNG images in `CBDT` (ADR-0052).
pub const EMOJI: &[u8] = include_bytes!("../../../../fonts/NotoColorEmoji.ttf");

/// The renderer's own monochrome symbol font, the fallback of every face of its own three after `EMOJI`: Noto Sans
/// Symbols 2 Regular (SIL OFL), covering geometric shapes (`▾`, `▸`), dingbats (`✗`), and keyboard symbols (ADR-0052).
pub const SYMBOLS: &[u8] = include_bytes!("../../../../fonts/NotoSansSymbols2-Regular.ttf");

/// Which font a glyph is of, as the atlas keys it: a face of one of the renderer's own, by its weight and slant, its
/// math font, its emoji font, its symbol fallback font, or one read from bytes, numbered as it was read, a number no
/// other is given again. A font made from one of the renderer's own is keyed as that face, so its glyphs are the ones
/// already in the atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FontKey {
    Sans(Weight, Slant),
    Mono(Weight, Slant),
    Math,
    Emoji,
    Symbols,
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

/// One of the renderer's eleven compiled-in bundled fonts, cached once per process on first use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundledFont {
    Emoji,
    Symbols,
    SansRegular,
    SansBold,
    SansItalic,
    SansBoldItalic,
    MonoRegular,
    MonoBold,
    MonoItalic,
    MonoBoldItalic,
    Math,
}

/// Parsed bundled font and its pre-encoded metrics bytes, kept once per process in [`BUNDLED_CACHE`].
struct CachedBundled {
    font: Arc<font::Font>,
    encoded_metrics: Vec<u8>,
}

/// Process-wide cache of parsed bundled fonts so `Font::read` and `Metrics::encode` run at most once per font face.
static BUNDLED_CACHE: [OnceLock<CachedBundled>; BundledFont::COUNT] = [const { OnceLock::new() }; BundledFont::COUNT];

impl BundledFont {
    /// Total number of compiled-in bundled font slots.
    const COUNT: usize = 11;

    /// All bundled font slots in dependency order (`Emoji` and `Symbols` before faces that fall back to them,
    /// `SansRegular` before `Math`).
    #[cfg(test)]
    const ALL: [Self; Self::COUNT] = [
        Self::Emoji,
        Self::Symbols,
        Self::SansRegular,
        Self::SansBold,
        Self::SansItalic,
        Self::SansBoldItalic,
        Self::MonoRegular,
        Self::MonoBold,
        Self::MonoItalic,
        Self::MonoBoldItalic,
        Self::Math,
    ];

    /// Dense array index of this bundled font slot.
    const fn index(self) -> usize {
        match self {
            Self::Emoji => 0,
            Self::Symbols => 1,
            Self::SansRegular => 2,
            Self::SansBold => 3,
            Self::SansItalic => 4,
            Self::SansBoldItalic => 5,
            Self::MonoRegular => 6,
            Self::MonoBold => 7,
            Self::MonoItalic => 8,
            Self::MonoBoldItalic => 9,
            Self::Math => 10,
        }
    }

    /// Maps a resolved proportional or monospace `(weight, slant)` pair to its bundled font slot.
    const fn for_face(face: text::Face) -> Option<Self> {
        let text::Face { font, weight, slant } = face.resolved();
        match (font, weight, slant) {
            (Font::Sans, Weight::Regular, Slant::Upright) => Some(Self::SansRegular),
            (Font::Sans, Weight::Bold, Slant::Upright) => Some(Self::SansBold),
            (Font::Sans, Weight::Regular, Slant::Italic) => Some(Self::SansItalic),
            (Font::Sans, Weight::Bold, Slant::Italic) => Some(Self::SansBoldItalic),
            (Font::Mono, Weight::Regular, Slant::Upright) => Some(Self::MonoRegular),
            (Font::Mono, Weight::Bold, Slant::Upright) => Some(Self::MonoBold),
            (Font::Mono, Weight::Regular, Slant::Italic) => Some(Self::MonoItalic),
            (Font::Mono, Weight::Bold, Slant::Italic) => Some(Self::MonoBoldItalic),
            (Font::Math, _, _) => Some(Self::Math),
            (Font::Made(_), _, _) => None,
        }
    }

    /// The [`FontKey`] identifying this bundled font in the glyph atlas.
    const fn font_key(self) -> FontKey {
        match self {
            Self::Emoji => FontKey::Emoji,
            Self::Symbols => FontKey::Symbols,
            Self::SansRegular => FontKey::Sans(Weight::Regular, Slant::Upright),
            Self::SansBold => FontKey::Sans(Weight::Bold, Slant::Upright),
            Self::SansItalic => FontKey::Sans(Weight::Regular, Slant::Italic),
            Self::SansBoldItalic => FontKey::Sans(Weight::Bold, Slant::Italic),
            Self::MonoRegular => FontKey::Mono(Weight::Regular, Slant::Upright),
            Self::MonoBold => FontKey::Mono(Weight::Bold, Slant::Upright),
            Self::MonoItalic => FontKey::Mono(Weight::Regular, Slant::Italic),
            Self::MonoBoldItalic => FontKey::Mono(Weight::Bold, Slant::Italic),
            Self::Math => FontKey::Math,
        }
    }

    /// Raw compiled-in TTF bytes for this bundled font.
    const fn bytes(self) -> &'static [u8] {
        match self {
            Self::Emoji => EMOJI,
            Self::Symbols => SYMBOLS,
            Self::SansRegular => SANS,
            Self::SansBold => SANS_BOLD,
            Self::SansItalic => SANS_ITALIC,
            Self::SansBoldItalic => SANS_BOLD_ITALIC,
            Self::MonoRegular => MONO,
            Self::MonoBold => MONO_BOLD,
            Self::MonoItalic => MONO_ITALIC,
            Self::MonoBoldItalic => MONO_BOLD_ITALIC,
            Self::Math => MATH,
        }
    }

    /// Parses and encodes this bundled font at most once per process.
    fn cached(self) -> &'static CachedBundled {
        BUNDLED_CACHE[self.index()].get_or_init(|| {
            let font = font::Font::read(self.bytes()).expect("bundled font bytes are valid TrueType");
            let encoded_metrics = font.metrics().encode();
            CachedBundled { font: Arc::new(font), encoded_metrics }
        })
    }

    /// Shared parsed font handle for this bundled font.
    #[must_use]
    pub fn font(self) -> Arc<font::Font> {
        Arc::clone(&self.cached().font)
    }

    /// Pre-encoded metrics bytes ready to store in an engine blob.
    #[must_use]
    pub fn encoded_metrics(self) -> &'static [u8] {
        &self.cached().encoded_metrics
    }
}

/// Installation state of one compiled-in bundled font slot in [`Faces`].
#[derive(Default)]
enum BundledSlot {
    #[default]
    Unloaded,
    Installed(Typeface),
}

/// The fonts kept: the renderer's own bundled faces (installed lazily on first use from the process-wide font cache),
/// those actors made, by id, and how many fonts have been read from bytes, which numbers the next.
pub struct Faces {
    bundled: [BundledSlot; BundledFont::COUNT],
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

impl TextFaces {
    /// The default font of the text these faces lay out.
    #[must_use]
    pub const fn font(&self) -> Font {
        self.font
    }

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
    /// Starts with no bundled faces parsed or put yet; each bundled font is parsed once per process and installed into
    /// this renderer on first request via [`Self::missing_for_face`] and [`Self::install_bundled`].
    #[must_use]
    pub fn lazy() -> Self {
        Self { bundled: [const { BundledSlot::Unloaded }; BundledFont::COUNT], made: Made::default(), read: 0 }
    }

    /// The renderer's own fonts, all installed up front with their metrics put as blobs by `put`, using the
    /// process-wide parsed font cache.
    ///
    /// # Errors
    ///
    /// [`FontNotMade::Unstored`] when a metrics blob could not be put.
    #[cfg(test)]
    pub fn new(mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>) -> Result<Self, FontNotMade> {
        let mut faces = Self::lazy();
        for which in BundledFont::ALL {
            let metrics = put(which.encoded_metrics().to_vec()).map_err(|_| FontNotMade::Unstored)?;
            faces.install_bundled(which, metrics);
        }

        Ok(faces)
    }

    /// Bundled font slots (in dependency order) that must be installed before `face` can be resolved.
    #[must_use]
    pub fn missing_for_face(&self, face: text::Face) -> Vec<BundledFont> {
        let mut missing = Vec::new();
        self.push_missing_for_face(face, &mut missing);
        missing
    }

    /// Bundled font slots (in dependency order) that must be installed before laying out text in `font` with `runs`.
    #[must_use]
    pub fn missing_for_runs(&self, font: Font, runs: &[Run]) -> Vec<BundledFont> {
        let mut missing = Vec::new();
        for face in text::Face::of_text(font, runs) {
            self.push_missing_for_face(face, &mut missing);
        }
        missing
    }

    /// Bundled font slots (in dependency order) that must be installed before [`Self::make`] builds `own`.
    #[must_use]
    pub fn missing_for_own(&self, own: &Own) -> Vec<BundledFont> {
        match own {
            Own::Sans => self.missing_for_face(text::Face::regular(Font::Sans)),
            Own::Mono => self.missing_for_face(text::Face::regular(Font::Mono)),
            Own::Math => self.missing_for_face(text::Face::regular(Font::Math)),
            Own::Read { .. } => Vec::new(),
        }
    }

    /// Returns the installed typeface for a bundled font slot, if already loaded.
    const fn bundled_typeface(&self, which: BundledFont) -> Option<&Typeface> {
        match &self.bundled[which.index()] {
            BundledSlot::Unloaded => None,
            BundledSlot::Installed(typeface) => Some(typeface),
        }
    }

    /// Returns the installed own face for a bundled font slot, if already loaded.
    const fn bundled_own(&self, which: BundledFont) -> Option<&Face> {
        match &self.bundled[which.index()] {
            BundledSlot::Unloaded => None,
            BundledSlot::Installed(typeface) => Some(&typeface.own),
        }
    }

    /// Appends any unloaded bundled fonts required by `face` into `missing`, preserving dependency order and uniqueness.
    fn push_missing_for_face(&self, face: text::Face, missing: &mut Vec<BundledFont>) {
        let Some(slot) = BundledFont::for_face(face) else {
            return;
        };
        if self.bundled_typeface(slot).is_some() {
            return;
        }
        let mut push_unique = |which: BundledFont| {
            if !missing.contains(&which) {
                missing.push(which);
            }
        };
        if self.bundled_own(BundledFont::Emoji).is_none() {
            push_unique(BundledFont::Emoji);
        }
        if self.bundled_own(BundledFont::Symbols).is_none() {
            push_unique(BundledFont::Symbols);
        }
        if slot == BundledFont::Math && self.bundled_own(BundledFont::SansRegular).is_none() {
            push_unique(BundledFont::SansRegular);
        }
        push_unique(slot);
    }

    /// Installs one bundled font face whose metrics blob `metrics` was put by the caller.
    pub fn install_bundled(&mut self, which: BundledFont, metrics: Bytes) {
        let own = Face { key: which.font_key(), font: which.font(), metrics };
        let fallbacks = match which {
            BundledFont::Emoji | BundledFont::Symbols => Vec::new(),
            BundledFont::Math => {
                let mut list = Vec::with_capacity(3);
                if let Some(sans) = self.bundled_own(BundledFont::SansRegular) {
                    list.push(sans.clone());
                }
                if let Some(emoji) = self.bundled_own(BundledFont::Emoji) {
                    list.push(emoji.clone());
                }
                if let Some(symbols) = self.bundled_own(BundledFont::Symbols) {
                    list.push(symbols.clone());
                }
                list
            }
            _ => {
                let mut list = Vec::with_capacity(2);
                if let Some(emoji) = self.bundled_own(BundledFont::Emoji) {
                    list.push(emoji.clone());
                }
                if let Some(symbols) = self.bundled_own(BundledFont::Symbols) {
                    list.push(symbols.clone());
                }
                list
            }
        };
        self.bundled[which.index()] = BundledSlot::Installed(Typeface { own, fallbacks });
    }

    /// The typeface that draws `face`, [resolved](text::Face::resolved): none when it names a font not made, or
    /// released.
    pub fn typeface(&self, face: text::Face) -> Option<&Typeface> {
        if let Some(slot) = BundledFont::for_face(face) {
            return self.bundled_typeface(slot);
        }
        let Font::Made(id) = face.resolved().font else {
            return None;
        };

        self.made.get(id.id)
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
    /// renderer's emoji and symbol fonts, as that one does, and one made of its math font to its proportional font's
    /// regular face, then its emoji and symbol fonts.
    ///
    /// # Errors
    ///
    /// [`FontNotMade::Fallback`], naming the first fallback that is not kept: never made, or released, or
    /// [`FontNotMade::Unstored`] if a bundled font was not installed before calling `make`.
    pub fn make(&mut self, own: Own, fallbacks: &[FontId]) -> Result<Typeface, FontNotMade> {
        let mut fallbacks = self.fallbacks(fallbacks)?;
        let own = match own {
            Own::Sans => self.bundled_own(BundledFont::SansRegular).ok_or(FontNotMade::Unstored)?.clone(),
            Own::Mono => self.bundled_own(BundledFont::MonoRegular).ok_or(FontNotMade::Unstored)?.clone(),
            Own::Math => self.bundled_own(BundledFont::Math).ok_or(FontNotMade::Unstored)?.clone(),
            Own::Read { font, metrics } => {
                self.read += 1;
                Face { key: FontKey::Read(self.read), font, metrics }
            }
        };
        match own.key {
            FontKey::Sans(..) | FontKey::Mono(..) => {
                let emoji = self.bundled_own(BundledFont::Emoji).ok_or(FontNotMade::Unstored)?;
                let symbols = self.bundled_own(BundledFont::Symbols).ok_or(FontNotMade::Unstored)?;
                fallbacks.push(emoji.clone());
                fallbacks.push(symbols.clone());
            }
            FontKey::Math => {
                let math = self.bundled_typeface(BundledFont::Math).ok_or(FontNotMade::Unstored)?;
                fallbacks.extend(math.fallbacks.iter().cloned());
            }
            FontKey::Emoji | FontKey::Symbols | FontKey::Read(_) => {}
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
