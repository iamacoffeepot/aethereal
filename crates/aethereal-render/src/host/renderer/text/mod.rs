//! Text as the render root keeps and draws it (ADR-0052): the fonts, the texts laid out, the texts placed, and the
//! atlas they are drawn from. A text's glyphs not in the atlas are generated in a job off the turn and written in as
//! it finishes; at each `Render` a text whose glyphs are all in shows what it was last laid out as, and until then
//! its placements draw nothing if it is new, or what it was before if it was written.

// The tests draw on a device that draws nothing, which only a native build has.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use super::resources::uploaded;
use super::{Kept, Renderer};
use crate::font::{self, Drawing};
use crate::frame::{DepthUse, Frame, Size};
use crate::host::check::draw_list::Lists;
use crate::host::check::placement::{Finds, Fits};
use crate::host::made::{Made, Owned};
use crate::pass::PassName;
use crate::placement::PlacementId;

use crate::host::check::stats::{self, Tally};
use crate::shape::Shape;
use crate::stats::AtlasFill;

use crate::font::{BASE_PIXELS_PER_EM, DEFAULT_PADDING, GlyphId};
use crate::host::text::atlas::texture::AtlasTexture;
use crate::host::text::atlas::{Arranged, Atlas, Field, GlyphKey};
use crate::host::text::faces::{BundledFont, Face as KeptFace, Faces, Own, TextFaces, Typeface};
use crate::host::text::generate::{
    GenerateGlyphs, Generating, GlyphBitmap, GlyphGenerator, GlyphGeneratorConfig, GlyphOutline, GlyphSource,
    GlyphsGenerated, Ink,
};
use crate::host::text::glyph_program::{self, INSTANCE_BYTES, Layouts, PICKING, PLACED_BYTES, Pipelines, Placing};
use crate::host::text::{check as text_check, placement as text_placement};
use crate::text::Laid;
use crate::text::{
    self, Align, CreateFont, CreateGlyphAtlas, CreateText, FontId, FontMade, FontMetrics, FontNotMade, FontSource,
    GlyphAtlas, GlyphAtlasMade, GlyphAtlasRefused, GlyphEntry, GlyphInk, MetricsRefused, MoveText, Outline, PlaceText,
    ReadMetrics, RewrapText, Run, Shaped, TextId, TextMade, TextPlaced, UpdateText, Wrap, WriteText,
    encode_glyph_entries, same_shaping,
};
use crate::texture::{TextureFormat, TextureId};
use aethereal_actor::{Answered, Bytes, Fault, Level, Reply, Spawn, Turn};
use aethereal_data::ActorId;
use core::iter;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::mem;
use std::sync::Arc;

/// What the render root keeps of text: the fonts; the texts laid out, and the texts placed, each by id beside its
/// maker; the atlas and its texture; the glyph program's layouts, and its pipelines for each shape of pass a text
/// joined; the batches of glyphs whose jobs run, and the count they are numbered by; the glyphs that fitted nowhere in
/// the atlas, split between those too large for an empty atlas and those crowded out until an atlas glyph is unpinned;
/// each character no font had that was logged; and how many `Render`s it has drawn, which says how lately each text
/// was drawn.
pub(super) struct Texts {
    pub faces: Faces,
    made: Made<Text>,
    placed: Made<PlacedText>,
    atlas: Atlas,
    texture: AtlasTexture,
    layouts: Layouts,
    pipelines: FxHashMap<Shape, Pipelines>,
    batches: Vec<Batch>,
    /// Standalone glyph atlases waiting on their off-turn glyph generation job, keyed by serial.
    pending_atlases: FxHashMap<u64, PendingAtlas>,
    /// Which texts `wanted()` needs to inspect for uncached glyphs since its last drain.
    pending_wanted: PendingWanted,
    batched: u64,
    unfit: Unfit,
    logged: FxHashSet<char>,
    renders: u64,
    /// Text ids currently listed in `Lists` as of `listed_generation`, so still frames skip scanning every list and
    /// placed text in `mark_drawn`.
    listed: FxHashSet<u64>,
    listed_generation: u64,
    /// Whether every placed text's uniforms are written as things are now, so a still frame checks its frames' sizes
    /// in place of every join.
    uniforms: Uniforms,
}

/// Whether every placed text's uniforms are written as things are now.
enum Uniforms {
    /// Every join was checked, and written where it differed, at these frames' sizes, each none for a frame that was
    /// gone; and no placement was made or moved, and no outline changed, since.
    Written { sizes: Vec<(Frame, Option<Size>)> },
    /// A placement was made or moved, or an outline changed, since the last check, or none was made: every join is
    /// checked at the next.
    Stale,
}

impl Uniforms {
    /// Whether every join is written as things are now, the frames' sizes being what `size` finds.
    fn current(&self, size: impl Fn(Frame) -> Option<Size>) -> bool {
        match self {
            Self::Written { sizes } => sizes.iter().all(|(frame, was)| size(*frame) == *was),
            Self::Stale => false,
        }
    }
}

/// Which texts [`Texts::wanted`] needs to inspect for uncached glyphs since its last drain.
#[derive(Debug, Default, PartialEq, Eq)]
enum PendingWanted {
    /// Nothing has become dirty since the last `wanted()` call.
    #[default]
    Clean,
    /// Only these text ids were created, rewritten, or lost an atlas glyph since the last `wanted()` call.
    Texts(Vec<u64>),
    /// Every waiting or rewriting text must be inspected (after a failed glyph batch, an atlas repack, or clearing
    /// crowded glyphs).
    All,
}

impl PendingWanted {
    /// Marks `id` to be inspected on the next `wanted()` call, unless a full rescan is already scheduled.
    fn mark(&mut self, id: u64) {
        match self {
            Self::Clean => *self = Self::Texts(vec![id]),
            Self::Texts(ids) => ids.push(id),
            Self::All => {}
        }
    }

    /// Schedules a full scan of every waiting or rewriting text on the next `wanted()` call.
    fn mark_all(&mut self) {
        *self = Self::All;
    }

    /// Takes what is pending and resets to [`Self::Clean`].
    fn drain(&mut self) -> Self {
        mem::replace(self, Self::Clean)
    }
}

/// Lazy lookup table over the glyph keys currently generating in [`Texts::batches`].
enum InFlight {
    /// No glyph generation batches are currently in flight.
    Empty,
    /// Batches are in flight, not yet indexed into a hash set because no glyph has missed the atlas yet.
    Unindexed,
    /// Indexed set of every glyph key across all in-flight batches.
    Indexed(FxHashSet<GlyphKey>),
}

impl InFlight {
    fn new(batches: &[Batch]) -> Self {
        if batches.is_empty() {
            Self::Empty
        } else {
            Self::Unindexed
        }
    }

    fn contains(&mut self, batches: &[Batch], key: &GlyphKey) -> bool {
        match self {
            Self::Empty => false,
            Self::Unindexed => {
                let keys: FxHashSet<GlyphKey> = batches.iter().flat_map(|batch| batch.keys.iter().copied()).collect();
                let present = keys.contains(key);
                *self = Self::Indexed(keys);
                present
            }
            Self::Indexed(keys) => keys.contains(key),
        }
    }
}

/// Glyphs that did not fit in the atlas, kept apart by whether releasing texts can ever make room for them.
#[derive(Default)]
struct Unfit {
    /// Glyphs larger than an empty atlas at its longest side: never retried.
    too_large: FxHashSet<GlyphKey>,
    /// Glyphs that fit an empty atlas but were crowded out by other texts' glyphs: retried once a released text
    /// unpins an atlas glyph.
    crowded: FxHashSet<GlyphKey>,
}

impl Unfit {
    fn contains(&self, key: &GlyphKey) -> bool {
        self.too_large.contains(key) || self.crowded.contains(key)
    }

    fn mark(&mut self, key: GlyphKey, can_fit: bool) {
        if can_fit {
            self.crowded.insert(key);
        } else {
            self.too_large.insert(key);
        }
    }

    fn has_crowded(&self) -> bool {
        !self.crowded.is_empty()
    }

    fn clear_crowded(&mut self) {
        self.crowded.clear();
    }
}

/// The GPU as a turn opens it: its device and its queue, held apart, as a turn opens one resource at a time.
pub(super) type Opened<'a> = (&'a wgpu::Device, &'a wgpu::Queue);

/// The glyphs a job is to generate, in order, and the PNGs of their images, one after another, to put as a blob the job
/// reads them from.
pub(super) struct Wanted {
    glyphs: Vec<GlyphSource>,
    images: Vec<u8>,
}

/// The glyphs one job generates, in the order it was asked to.
struct Batch {
    batch: u64,
    keys: Vec<GlyphKey>,
}

/// One requested character's resolved glyph key and advance for a pending standalone [`GlyphAtlas`].
struct RequestedChar {
    key: GlyphKey,
    advance_pixels: f32,
}

/// Metadata kept while a standalone [`GlyphAtlas`] waits on its off-turn [`GenerateGlyphs`] job.
struct PendingAtlas {
    ascender_pixels: f32,
    descender_pixels: f32,
    unique_keys: Vec<GlyphKey>,
    requested: Vec<RequestedChar>,
}

/// A standalone atlas texture packed by [`Atlas`] and ready to upload.
pub(super) struct PackedAtlas {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rgba: Vec<u8>,
    pub(super) atlas: Atlas,
}

/// A text: the faces it is laid out in, its own font's and each its runs are set in, with their fallbacks, its size, wrap, alignment, and outline, what it
/// shows, the last `Render` that drew it, 0 before any, and the placements of it, whoever made them, so releasing it
/// finds them without a walk over every placement.
pub(super) struct Text {
    faces: TextFaces,
    size: f32,
    runs: Vec<Run>,
    shaped: Shaped,
    wrap: Wrap,
    align: Align,
    outline: Outline,
    shown: Shown,
    drawn: u64,
    placements: Vec<u64>,
}

/// What a text shows.
enum Shown {
    /// Nothing: it is new, and these glyphs are not all in the atlas.
    Waiting { next: Laid },
    /// This layout.
    Ready { shown: Built },
    /// This layout, until every glyph of the one it was written as is in the atlas.
    Rewriting { shown: Built, next: Laid },
}

/// A layout laid into the atlas: its instances, how many, and the atlas's count of packings they were laid at.
struct Built {
    laid: Laid,
    instances: wgpu::Buffer,
    count: u32,
    packing: u64,
}

/// A text placed: the text, how it is drawn, and each pass it joins.
pub(super) struct PlacedText {
    text: u64,
    placing: Placing,
    joins: Vec<TextJoined>,
}

/// One pass a placed text draws in: what the pass is made against, its uniforms
/// there and the group binding them, the glyph program's pipelines for the pass's shape, and what was last written
/// into its uniform buffer so a still frame skips redundant uploads.
pub(super) struct TextJoined {
    frame: Frame,
    pass: PassName,
    fits: Fits,
    uniforms: wgpu::Buffer,
    group: wgpu::BindGroup,
    pipelines: Pipelines,
    written: Written,
}

/// What was last written to a joined text's uniform buffer.
#[derive(Clone, Copy, PartialEq)]
enum Written {
    /// Nothing has been written since the join was made.
    Unwritten,
    /// Written for this frame size, placing, and outline.
    For { size: Size, placing: Placing, outline: Outline },
}

impl Texts {
    /// The fonts `faces`, no text, and an empty atlas that grows to `longest`, on `device`, the glyph program binding
    /// the picking step through `picking` (ADR-0055).
    pub fn new(device: &wgpu::Device, longest: u32, picking: &wgpu::BindGroupLayout, faces: Faces) -> Self {
        let layouts = Layouts::new(device, picking);
        let atlas = Atlas::new(longest);
        let texture = AtlasTexture::new(device, atlas.side(), layouts.atlas.clone(), layouts.sampler.clone());

        Self {
            faces,
            made: Made::default(),
            placed: Made::default(),
            atlas,
            texture,
            layouts,
            pipelines: FxHashMap::default(),
            batches: Vec::new(),
            pending_atlases: FxHashMap::default(),
            pending_wanted: PendingWanted::Clean,
            batched: 0,
            unfit: Unfit::default(),
            logged: FxHashSet::default(),
            renders: 0,
            listed: FxHashSet::default(),
            listed_generation: 0,
            uniforms: Uniforms::Stale,
        }
    }

    /// The texts kept so far, read-only; mutations go through [`Self::keep_text`], [`Self::write`],
    /// [`Self::rewrap`], [`Self::update`], [`Self::release_text`], and [`Self::ended`] so `pending_wanted` stays
    /// exact.
    pub const fn made(&self) -> &Made<Text> {
        &self.made
    }

    /// Keeps `text` under `id`, made by `maker`, and marks it pending for [`Self::wanted`].
    pub fn keep_text(&mut self, id: u64, maker: ActorId, text: Text) {
        self.made.keep(id, maker, text);
        self.pending_wanted.mark(id);
    }

    /// The text `create` asks for, laid out, with each character no font had that is not logged yet, to log.
    ///
    /// # Errors
    ///
    /// Why it would not be made as asked.
    pub fn text(&mut self, create: CreateText) -> Result<(Text, Vec<char>), text::TextRefused> {
        let faces = self.faces.text(create.font, &create.runs);
        text_check::check(&create, faces.is_ok())?;
        let faces = faces?;
        let CreateText { size, runs, wrap, align, outline, .. } = create;
        let shaped = faces.shape(size, &runs).map_err(|_| text::TextRefused::Font)?;
        let laid = shaped.lay_out(&runs, wrap, align);
        let unlogged = self.unlogged(&laid);
        let shown = Shown::Waiting { next: laid };
        let made = Text { faces, size, runs, shaped, wrap, align, outline, shown, drawn: 0, placements: Vec::new() };

        Ok((made, unlogged))
    }

    /// Lays the text `write` names out again, when `by` made it, in the faces it holds and any other its runs name, with
    /// their fallbacks: it shows what it showed until every glyph of its new layout is in the atlas. Answers each character no font had that is not
    /// logged yet, to log, or why the write was refused, the text left as it was.
    pub fn write(&mut self, write: &WriteText, by: ActorId) -> Owned<Result<Vec<char>, text::TextRefused>> {
        let checked = text_check::check_runs(&write.runs);
        let Self { made, faces: kept, logged, pending_wanted, .. } = self;

        made.owned(write.text.id, by).map(|text| {
            checked?;
            if text.runs == write.runs {
                return Ok(Vec::new());
            }
            if same_shaping(&text.runs, &write.runs) {
                text.runs.clone_from(&write.runs);
                let laid = text.shaped.lay_out(&text.runs, text.wrap, text.align);
                let shown = mem::replace(&mut text.shown, Shown::Waiting { next: Laid::default() });
                text.shown = shown.rewritten(laid);
                pending_wanted.mark(write.text.id);
                return Ok(Vec::new());
            }
            let faces = text.faces.rewritten(kept, &write.runs)?;
            let shaped = faces.shape(text.size, &write.runs).map_err(|_| text::TextRefused::Font)?;
            let laid = shaped.lay_out(&write.runs, text.wrap, text.align);
            text.faces = faces;
            text.shaped = shaped;
            text.runs.clone_from(&write.runs);
            let unlogged = laid.missing.iter().copied().filter(|character| logged.insert(*character)).collect();
            let shown = mem::replace(&mut text.shown, Shown::Waiting { next: Laid::default() });
            text.shown = shown.rewritten(laid);
            pending_wanted.mark(write.text.id);
            Ok(unlogged)
        })
    }

    /// Lays the text `rewrap` names out again at `rewrap.wrap`, when `by` made it, keeping its runs, faces, size,
    /// alignment, and outline.
    pub fn rewrap(&mut self, rewrap: RewrapText, by: ActorId) -> Owned<Result<(), text::TextRefused>> {
        let checked = text_check::check_wrap(rewrap.wrap);
        let Self { made, pending_wanted, .. } = self;

        made.owned(rewrap.text.id, by).map(|text| {
            checked?;
            if text.wrap.same(rewrap.wrap) {
                return Ok(());
            }
            let laid = text.shaped.lay_out(&text.runs, rewrap.wrap, text.align);
            text.wrap = rewrap.wrap;
            let shown = mem::replace(&mut text.shown, Shown::Waiting { next: Laid::default() });
            text.shown = shown.rewritten(laid);
            pending_wanted.mark(rewrap.text.id);
            Ok(())
        })
    }

    /// Updates any combination of `size`, `runs`, `wrap`, `align`, and `outline` on an existing text in one pass,
    /// preserving its [`TextId`] and placements and reusing cached shaping whenever `size` and run metrics are
    /// unchanged. Validation is atomic: a refused update leaves the text untouched.
    pub fn update(&mut self, update: &UpdateText, by: ActorId) -> Owned<Result<Vec<char>, text::TextRefused>> {
        let Self { made, faces: kept, logged, pending_wanted, uniforms, .. } = self;

        made.owned(update.text.id, by).map(|text| {
            let new_size = update.size.unwrap_or(text.size);
            let new_wrap = update.wrap.unwrap_or(text.wrap);
            let new_align = update.align.unwrap_or(text.align);
            let new_outline = update.outline.unwrap_or(text.outline);
            let new_runs = update.runs.as_deref().unwrap_or(&text.runs);

            text_check::check_size(new_size)?;
            if let Some(runs) = &update.runs {
                text_check::check_runs(runs)?;
            }
            text_check::check_wrap(new_wrap)?;
            text_check::check_outline(new_outline, new_size)?;

            let size_changed = new_size.to_bits() != text.size.to_bits();
            let runs_changed = update.runs.as_deref().is_some_and(|runs| runs != text.runs.as_slice());
            let wrap_changed = !text.wrap.same(new_wrap);
            let align_changed = new_align != text.align;
            let outline_changed = new_outline != text.outline;

            if !size_changed && !runs_changed && !wrap_changed && !align_changed && !outline_changed {
                return Ok(Vec::new());
            }
            // The outline is written into each placement's uniforms.
            if outline_changed {
                *uniforms = Uniforms::Stale;
            }

            let shaping_changed = size_changed || (runs_changed && !same_shaping(&text.runs, new_runs));
            if !shaping_changed && !runs_changed && !wrap_changed && !align_changed {
                text.outline = new_outline;
                return Ok(Vec::new());
            }

            let unlogged = if shaping_changed {
                let faces = if runs_changed {
                    text.faces.rewritten(kept, new_runs)?
                } else {
                    text.faces.clone()
                };
                let shaped = faces.shape(new_size, new_runs).map_err(|_| text::TextRefused::Font)?;
                let laid = shaped.lay_out(new_runs, new_wrap, new_align);
                let unlogged = laid.missing.iter().copied().filter(|character| logged.insert(*character)).collect();
                text.faces = faces;
                text.shaped = shaped;
                let shown = mem::replace(&mut text.shown, Shown::Waiting { next: Laid::default() });
                text.shown = shown.rewritten(laid);
                unlogged
            } else {
                let laid = text.shaped.lay_out(new_runs, new_wrap, new_align);
                let shown = mem::replace(&mut text.shown, Shown::Waiting { next: Laid::default() });
                text.shown = shown.rewritten(laid);
                Vec::new()
            };

            pending_wanted.mark(update.text.id);
            text.size = new_size;
            text.wrap = new_wrap;
            text.align = new_align;
            text.outline = new_outline;
            if let Some(runs) = &update.runs {
                text.runs.clone_from(runs);
            }

            Ok(unlogged)
        })
    }

    /// Whether the text `id` waits on a glyph still to come: one of its layout's not in the atlas, that its font has to
    /// generate and has not been found to fit nowhere. A text that has gone waits on nothing.
    fn waits(&self, id: u64) -> bool {
        let Some(text) = self.made.get(id) else {
            return false;
        };
        let next = match &text.shown {
            Shown::Waiting { next } | Shown::Rewriting { next, .. } => next,
            Shown::Ready { .. } => return false,
        };

        next.glyphs.iter().any(|glyph| {
            let Some(face) = text.faces.face(glyph) else {
                return false;
            };
            let key = GlyphKey { font: face.key, glyph: glyph.glyph };
            let held = self.atlas.slot(key).is_some();
            let unfit = self.unfit.contains(&key);
            let drawn = face.font.drawing(glyph.glyph).is_some();
            let settled = held || unfit || !drawn;
            !settled
        })
    }

    /// Each character `laid` lacked in every font that is not logged yet, to log, noted as logged.
    fn unlogged(&mut self, laid: &Laid) -> Vec<char> {
        laid.missing.iter().copied().filter(|character| self.logged.insert(*character)).collect()
    }

    /// Bundled fonts missing for `write` when `by` owns the text it names.
    pub fn missing_for_write(&mut self, write: &WriteText, by: ActorId) -> Vec<BundledFont> {
        let Self { made, faces, .. } = self;
        match made.owned(write.text.id, by) {
            Owned::Mine(text) => faces.missing_for_runs(text.faces.font(), &write.runs),
            Owned::NotOwner | Owned::Unknown => Vec::new(),
        }
    }

    /// Bundled fonts missing for `update` when `by` owns the text it names and `update.runs` is present.
    pub fn missing_for_update(&mut self, update: &UpdateText, by: ActorId) -> Vec<BundledFont> {
        let Some(runs) = &update.runs else {
            return Vec::new();
        };
        let Self { made, faces, .. } = self;
        match made.owned(update.text.id, by) {
            Owned::Mine(text) => faces.missing_for_runs(text.faces.font(), runs),
            Owned::NotOwner | Owned::Unknown => Vec::new(),
        }
    }

    /// The font made of `own` with the fallbacks `fallbacks` name, to keep.
    ///
    /// # Errors
    ///
    /// [`FontNotMade::Fallback`] when a fallback is not kept.
    pub fn font(&mut self, own: Own, fallbacks: &[FontId]) -> Result<Typeface, FontNotMade> {
        self.faces.make(own, fallbacks)
    }

    /// The metrics of `face` and its fallbacks, as the blobs kept for them.
    pub fn metrics(&self, face: text::Face) -> FontMetrics {
        self.faces.typeface(face).map_or(FontMetrics::Refused(MetricsRefused::Font), Typeface::metrics)
    }

    /// The glyphs dirty texts wait on that are not in the atlas, not being generated, and fitted somewhere, as what
    /// the job that generates them is made of, kept as a batch, and what the render root keeps for it: none when there
    /// are none. Inspects only texts marked dirty since the last call, or all texts after a failed batch, atlas
    /// repack, or crowded-glyph retry, so creating a burst of texts stays O(dirty) rather than rescanning every
    /// waiting text.
    fn wanted(&mut self) -> Option<(Wanted, Generating)> {
        let pending = self.pending_wanted.drain();
        if matches!(pending, PendingWanted::Clean) {
            return None;
        }
        let Self { made, atlas, unfit, batches, .. } = self;
        let mut in_flight = InFlight::new(batches);
        let mut seen = FxHashSet::default();
        let mut keys = Vec::new();
        let mut glyphs = Vec::new();
        let mut images = Vec::new();
        let mut inspect = |text: &Text| {
            let next = match &text.shown {
                Shown::Waiting { next } | Shown::Rewriting { next, .. } => next,
                Shown::Ready { .. } => return,
            };
            for glyph in &next.glyphs {
                let Some(face) = text.faces.face(glyph) else {
                    continue;
                };
                let key = GlyphKey { font: face.key, glyph: glyph.glyph };
                let held = atlas.slot(key).is_some();
                let unfit_glyph = unfit.contains(&key);
                let asked = seen.contains(&key);
                if held || unfit_glyph || asked {
                    continue;
                }
                if in_flight.contains(batches, &key) {
                    continue;
                }
                let Some(source) = glyph_source(&face.font, glyph.glyph, &mut images) else {
                    continue;
                };
                seen.insert(key);
                keys.push(key);
                glyphs.push(source);
            }
        };
        match pending {
            PendingWanted::Clean => return None,
            PendingWanted::Texts(ids) => {
                for id in ids {
                    if let Some(text) = made.get(id) {
                        inspect(text);
                    }
                }
            }
            PendingWanted::All => {
                for text in made.values() {
                    inspect(text);
                }
            }
        }
        if keys.is_empty() {
            return None;
        }
        self.batched += 1;
        let batch = self.batched;
        self.batches.push(Batch { batch, keys });

        Some((Wanted { glyphs, images }, Generating::Text { batch }))
    }

    /// Writes the glyphs the job of `batch` generated, `fields` and their texels `pixels`, into the atlas, on `gpu`.
    /// Answers each glyph that fitted nowhere.
    fn generated(&mut self, gpu: Opened<'_>, batch: u64, fields: &[Field], pixels: &[u8]) -> Vec<GlyphKey> {
        let Some(at) = self.batches.iter().position(|batched| batched.batch == batch) else {
            return Vec::new();
        };
        let Batch { keys, .. } = self.batches.swap_remove(at);
        let mut texels = FxHashMap::with_capacity_and_hasher(keys.len(), FxBuildHasher);
        let mut start = 0;
        for (key, field) in keys.iter().zip(fields) {
            let end = start + field.width as usize * field.height as usize * 4;
            texels.insert(*key, start..end);
            start = end;
        }
        let incoming: Vec<(GlyphKey, Field)> = keys.into_iter().zip(fields.iter().copied()).collect();

        let drawn = self.recency();
        let added = self.atlas.add(&incoming, &drawn, self.renders);
        if matches!(added.arranged, Arranged::Packed { .. }) {
            self.pending_wanted.mark_all();
        }
        let (device, queue) = gpu;
        self.texture.arrange(device, queue, &added.arranged);
        for (key, slot) in &added.placed {
            let field = texels.get(key).and_then(|range| pixels.get(range.clone()));
            if let Some(field) = field {
                self.texture.write(queue, *slot, field);
            }
        }
        for key in &added.unfit {
            let can_fit = incoming
                .iter()
                .find(|(candidate, _)| candidate == key)
                .is_some_and(|(_, field)| self.atlas.can_fit(*field));
            self.unfit.mark(*key, can_fit);
        }

        added.unfit
    }

    /// Lets go of the glyphs the job of `batch` was to generate, which it did not: asked for again at the next
    /// `Render`.
    fn ungenerated(&mut self, batch: u64) {
        self.batches.retain(|batched| batched.batch != batch);
        self.pending_wanted.mark_all();
    }

    /// The last `Render` the text `id` was drawn at: the current `renders` while it remains in `listed`, or the
    /// render stamped on it when it last left `listed`.
    fn effective_drawn(&self, id: u64, text: &Text) -> u64 {
        if self.renders > 0 && self.listed.contains(&id) {
            self.renders
        } else {
            text.drawn
        }
    }

    /// The last `Render` each glyph a text shows was drawn at: the latest of the texts that show it.
    fn recency(&self) -> FxHashMap<GlyphKey, u64> {
        let mut drawn: FxHashMap<GlyphKey, u64> = FxHashMap::default();
        for (id, text) in self.made.iter() {
            let built = match &text.shown {
                Shown::Ready { shown } | Shown::Rewriting { shown, .. } => shown,
                Shown::Waiting { .. } => continue,
            };
            let when = self.effective_drawn(id, text);
            for key in text.faces.keys(&built.laid) {
                let last = drawn.entry(key).or_default();
                *last = (*last).max(when);
            }
        }

        drawn
    }

    /// Lays each text whose glyphs are all in the atlas into it, as a `Render` begins: a text waiting shows its layout,
    /// a text written shows its new one, and a text the atlas was packed again under is laid into it again, or waits
    /// once more when a glyph it shows was dropped.
    fn refresh(&mut self, gpu: Opened<'_>) {
        let Self { made, atlas, pending_wanted, .. } = self;
        let packings = atlas.packings();
        for (id, text) in made.iter_mut() {
            // A text shown, laid into the atlas as it is now, has nothing to refresh: skip moving it out and back.
            if text.shown.is_current(packings) {
                continue;
            }
            let was_waiting = matches!(text.shown, Shown::Waiting { .. });
            let shown = mem::replace(&mut text.shown, Shown::Waiting { next: Laid::default() });
            text.shown = shown.refreshed(&text.faces, atlas, gpu, text.size);
            let became_waiting = !was_waiting && matches!(text.shown, Shown::Waiting { .. });
            if became_waiting {
                pending_wanted.mark(id);
            }
        }
    }

    /// Notes that each text with a placement held by a list in `lists` is drawn at this `Render`, recomputing the set
    /// of listed texts only when `lists` changed since the last `Render`. Answers whether the set was recomputed.
    fn mark_drawn(&mut self, lists: &Lists) -> bool {
        let changed = lists.generation() != self.listed_generation;
        if changed {
            if self.renders > 0 {
                for &id in &self.listed {
                    if let Some(text) = self.made.get_mut(id) {
                        text.drawn = self.renders;
                    }
                }
            }
            self.listed.clear();
            for placement in lists.all() {
                if let Some(placed) = self.placed.get(placement) {
                    self.listed.insert(placed.text);
                }
            }
            self.listed_generation = lists.generation();
        }
        self.renders += 1;

        changed
    }

    /// Writes each placed text's uniforms in each pass it joins whose frame size or placing changed since its last
    /// write, by the size of the pass's frame, which `size` finds: none is written for a frame that is gone or
    /// unchanged. Each frame's size is found once, and when no frame's size changed and no placement or outline did
    /// since the last write, no join is checked. Answers how many uniform buffers were written.
    fn write_uniforms(&mut self, queue: &wgpu::Queue, size: impl Fn(Frame) -> Option<Size>) -> usize {
        if self.uniforms.current(&size) {
            return 0;
        }

        let mut sizes: Vec<(Frame, Option<Size>)> = Vec::new();
        let mut writes = 0;
        for placed in self.placed.values_mut() {
            let Some(text) = self.made.get(placed.text) else {
                continue;
            };
            let placing = placed.placing;
            for join in &mut placed.joins {
                let Some(size) = size_once(&mut sizes, join.frame, &size) else {
                    continue;
                };
                let target = Written::For { size, placing, outline: text.outline };
                if join.written == target {
                    continue;
                }
                queue.write_buffer(&join.uniforms, 0, &glyph_program::placed(size, placing, text.outline));
                join.written = target;
                writes += 1;
            }
        }
        self.uniforms = Uniforms::Written { sizes };

        writes
    }

    /// The texts placed, each by id beside its maker.
    pub const fn placed(&self) -> &Made<PlacedText> {
        &self.placed
    }

    /// Keeps the text placement `placed` under `id`, made by `maker`, noted on the text it places.
    pub fn keep_placement(&mut self, id: u64, maker: ActorId, placed: PlacedText) {
        if let Some(text) = self.made.get_mut(placed.text) {
            text.placements.push(id);
        }
        self.placed.keep(id, maker, placed);
    }

    /// Moves the text placement `placement` to `placing`, when `by` made it: its uniforms are written again at the next
    /// `Render`.
    pub fn move_placement(&mut self, placement: u64, by: ActorId, placing: Placing) -> Owned<()> {
        let moved = self.placed.owned(placement, by).map(|placed| placed.placing = placing);
        if moved == Owned::Mine(()) {
            self.uniforms = Uniforms::Stale;
        }

        moved
    }

    /// Takes the placement `placement` off the placements noted on the text `text`, when it is still kept.
    fn unnote_placement(&mut self, text: u64, placement: u64) {
        if let Some(text) = self.made.get_mut(text) {
            text.placements.retain(|noted| *noted != placement);
        }
    }

    /// Releases the placements `placements` of a released text, whoever made them, taking each out of its maker's lists
    /// in `lists`.
    fn release_placements_of(&mut self, placements: &[u64], lists: &mut Lists) {
        for &id in placements {
            if let Some(maker) = self.placed.maker(id) {
                self.release_placement(id, maker, lists);
            }
        }
    }

    /// Releases the text placement `placement`, when `by` made it, taking it out of `by`'s lists in `lists`.
    pub fn release_placement(&mut self, placement: u64, by: ActorId, lists: &mut Lists) -> Owned<()> {
        let released = self.placed.release(placement, by);
        if let Owned::Mine(placed) = &released {
            lists.released(placement, by);
            self.unnote_placement(placed.text, placement);
        }

        released.map(drop)
    }

    /// Releases the text `text`, when `by` made it, with its placements.
    pub fn release_text(&mut self, text: u64, by: ActorId, lists: &mut Lists) -> Owned<()> {
        let released = self.made.release(text, by);
        if let Owned::Mine(released_text) = &released {
            self.release_placements_of(&released_text.placements, lists);
            self.maybe_retry_crowded([(text, released_text)]);
        }

        released.map(drop)
    }

    /// Releases everything `maker`, which ended, made: its fonts, its texts with their placements, and its placements. A
    /// font released leaves the fonts that fall back on it, and the texts laid out in it, as they were.
    pub fn ended(&mut self, maker: ActorId, lists: &mut Lists) {
        self.faces.made.release_all(maker);
        let released = self.made.release_all(maker);
        for (_, text) in &released {
            self.release_placements_of(&text.placements, lists);
        }
        self.maybe_retry_crowded(released.iter().map(|(id, text)| (*id, text)));
        for (id, placed) in self.placed.release_all(maker) {
            self.unnote_placement(placed.text, id);
        }
    }

    /// Clears crowded glyphs to try again when any text of `released` held an atlas glyph whose recency dropped or
    /// that no remaining text shows. Glyphs too large for an empty atlas are never cleared.
    fn maybe_retry_crowded<'a>(&mut self, released: impl IntoIterator<Item = (u64, &'a Text)>) {
        if !self.unfit.has_crowded() {
            return;
        }
        let mut released_shown = released.into_iter().filter_map(|(id, text)| {
            let built = match &text.shown {
                Shown::Ready { shown } | Shown::Rewriting { shown, .. } => shown,
                Shown::Waiting { .. } => return None,
            };
            Some((id, text, built))
        });
        let Some(first) = released_shown.next() else {
            return;
        };
        let remaining = self.recency();
        let freed = iter::once(first).chain(released_shown).any(|(id, text, built)| {
            let text_drawn = self.effective_drawn(id, text);
            text.faces.keys(&built.laid).any(|key| {
                let in_atlas = self.atlas.slot(key).is_some();
                let still_pinned = remaining.get(&key).is_some_and(|drawn| *drawn >= text_drawn);
                in_atlas && !still_pinned
            })
        });
        if freed {
            self.unfit.clear_crowded();
            self.pending_wanted.mark_all();
        }
    }

    /// The glyph program's pipelines for passes of `shape`, made the first time a text joins one.
    fn pipelines(&mut self, device: &wgpu::Device, shape: Shape) -> Pipelines {
        let layouts = &self.layouts;

        self.pipelines.entry(shape).or_insert_with(|| Pipelines::new(device, layouts, shape)).clone()
    }

    /// The text placement `place` asks for, whose joins' passes are made against `fitted`, in order, its uniforms
    /// written at the next `Render`.
    fn placement(&mut self, device: &wgpu::Device, place: &PlaceText, fitted: Vec<Fits>) -> PlacedText {
        self.uniforms = Uniforms::Stale;
        let joins = place
            .joins
            .iter()
            .zip(fitted)
            .map(|(join, fits)| {
                let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: PLACED_BYTES as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.layouts.placed,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() }],
                });
                let pipelines = self.pipelines(device, fits.shape);
                TextJoined {
                    frame: join.frame,
                    pass: join.pass,
                    fits,
                    uniforms,
                    group,
                    pipelines,
                    written: Written::Unwritten,
                }
            })
            .collect();
        let placing = Placing { at: place.at, layer: place.layer, opacity: place.opacity, clip: place.clip };

        PlacedText { text: place.text.id, placing, joins }
    }

    /// How full the atlas is, and the bytes of its texture (ADR-0053).
    pub fn atlas(&self) -> (AtlasFill, u64) {
        let fill =
            AtlasFill { used_texels: self.atlas.used_texels(), side: self.atlas.side(), most_side: self.atlas.most() };

        (fill, self.texture.bytes())
    }

    /// Records the placed text `placed`'s draw in its join `join` into `recording`, a pass that uses depth as `depth`
    /// says, counted into `tally`, binding the picking step through `stepped` at its call's offset, `offset`: nothing
    /// while its text shows nothing.
    pub fn draw(
        &self,
        recording: &mut wgpu::RenderPass<'_>,
        (placed, join): (&PlacedText, &TextJoined),
        depth: DepthUse,
        tally: &mut Tally,
        (stepped, offset): (&wgpu::BindGroup, u32),
    ) {
        let built = match self.made.get(placed.text).map(|text| &text.shown) {
            Some(Shown::Ready { shown } | Shown::Rewriting { shown, .. }) => shown,
            Some(Shown::Waiting { .. }) | None => return,
        };
        if built.count == 0 {
            return;
        }
        recording.set_pipeline(join.pipelines.drawing(placed.placing.layer, depth));
        recording.set_bind_group(0, self.texture.group(), &[]);
        recording.set_bind_group(1, &join.group, &[]);
        recording.set_bind_group(PICKING, stepped, &[offset]);
        recording.set_vertex_buffer(0, built.instances.slice(..));
        recording.draw(0..6, 0..built.count);
        tally.draw(stats::triangles(6, built.count));
    }
}

impl Shown {
    /// Whether it shows a layout laid into the atlas at its `packings`th packing, with nothing written waiting.
    fn is_current(&self, packings: u64) -> bool {
        match self {
            Self::Ready { shown } => shown.packing == packings,
            Self::Waiting { .. } | Self::Rewriting { .. } => false,
        }
    }

    /// What a text that showed this shows now, laid out in `faces` and laid into `atlas` on `gpu` at `size`, as
    /// [`Texts::refresh`] says.
    fn refreshed(self, faces: &TextFaces, atlas: &Atlas, gpu: Opened<'_>, size: f32) -> Self {
        let ready = match &self {
            Self::Waiting { next } | Self::Rewriting { next, .. } => atlas.holds(faces.keys(next)),
            Self::Ready { .. } => false,
        };
        match self {
            Self::Waiting { next } if ready => Self::Ready { shown: Built::new(next, faces, atlas, gpu, size) },
            Self::Rewriting { shown, next } if ready => {
                Self::Ready { shown: shown.rewrite(next, faces, atlas, gpu, size) }
            }
            Self::Waiting { next } => Self::Waiting { next },
            Self::Rewriting { shown, next } => match shown.current(faces, atlas, gpu, size) {
                Current::Shown(shown) => Self::Rewriting { shown, next },
                Current::Lost(_) => Self::Waiting { next },
            },
            Self::Ready { shown } => match shown.current(faces, atlas, gpu, size) {
                Current::Shown(shown) => Self::Ready { shown },
                Current::Lost(next) => Self::Waiting { next },
            },
        }
    }

    /// What a text that showed this shows once written as `next`: nothing while it waited, and what it showed until
    /// `next` is ready.
    fn rewritten(self, next: Laid) -> Self {
        match self {
            Self::Waiting { .. } => Self::Waiting { next },
            Self::Ready { shown } | Self::Rewriting { shown, .. } => Self::Rewriting { shown, next },
        }
    }
}

/// A shown layout, after the atlas changed.
enum Current {
    /// Still shown: laid into the atlas as it is now.
    Shown(Built),
    /// No longer: a glyph of it was dropped from the atlas, so it waits on it again.
    Lost(Laid),
}

impl Built {
    /// Encodes `laid` into packed glyph instance bytes and its drawn glyph count.
    fn encode(laid: &Laid, faces: &TextFaces, atlas: &Atlas, size: f32) -> (Vec<u8>, u32) {
        let instances =
            laid.glyphs.iter().filter_map(|glyph| glyph_program::instance(glyph, atlas.slot(faces.key(glyph)?)?, size));
        // Each instance goes in whole: flattening them would push their bytes one at a time.
        let mut bytes = Vec::with_capacity(laid.glyphs.len() * INSTANCE_BYTES);
        for instance in instances {
            bytes.extend_from_slice(&instance);
        }
        let count = u32::try_from(bytes.len() / INSTANCE_BYTES).unwrap_or(u32::MAX);

        (bytes, count)
    }

    /// `laid`, laid out in `faces`, laid into `atlas`, its instances on `gpu`, at `size`.
    fn new(laid: Laid, faces: &TextFaces, atlas: &Atlas, (device, queue): Opened<'_>, size: f32) -> Self {
        let (bytes, count) = Self::encode(&laid, faces, atlas, size);
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes.len().max(INSTANCE_BYTES) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !bytes.is_empty() {
            queue.write_buffer(&instances, 0, &bytes);
        }

        Self { laid, instances, count, packing: atlas.packings() }
    }

    /// Writes `laid` into this text's existing GPU vertex buffer when its capacity fits, avoiding per-frame
    /// `wgpu::Buffer` allocations during continuous rewrap or streaming text updates.
    fn rewrite(mut self, laid: Laid, faces: &TextFaces, atlas: &Atlas, (device, queue): Opened<'_>, size: f32) -> Self {
        let (bytes, count) = Self::encode(&laid, faces, atlas, size);
        let needed = bytes.len().max(INSTANCE_BYTES) as u64;
        if needed > self.instances.size() {
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: needed.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.instances, 0, &bytes);
        }
        self.laid = laid;
        self.count = count;
        self.packing = atlas.packings();

        self
    }

    /// It, laid out in `faces`, as the atlas is now: as it was when the atlas was not packed again since, laid in
    /// again when it holds every glyph, and lost when it does not.
    fn current(mut self, faces: &TextFaces, atlas: &Atlas, gpu: Opened<'_>, size: f32) -> Current {
        let packed = self.packing != atlas.packings();
        if !packed {
            return Current::Shown(self);
        }
        if !atlas.holds(faces.keys(&self.laid)) {
            return Current::Lost(self.laid);
        }

        let laid = mem::take(&mut self.laid);
        Current::Shown(self.rewrite(laid, faces, atlas, gpu, size))
    }
}

impl PlacedText {
    /// Each pass it joins, in the order its placement named them.
    pub fn joins(&self) -> &[TextJoined] {
        &self.joins
    }
}

impl TextJoined {
    /// Whether it draws in the pass `pass` of `frame`, whose programs are made against `fits`: the pass it joined, of
    /// the shape it was made against.
    pub fn draws_in(&self, frame: Frame, pass: PassName, fits: &Fits) -> bool {
        self.joins(frame, pass) && self.fits == *fits
    }

    /// Whether it is the join of the pass `pass` of `frame`.
    fn joins(&self, frame: Frame, pass: PassName) -> bool {
        self.frame == frame && self.pass == pass
    }
}

impl Kept {
    /// The text placement `place` asks for, checked, with the glyph program's pipelines made for each shape of pass
    /// it joins that no text joined before, on `device`.
    ///
    /// # Errors
    ///
    /// Why it would not be made as asked.
    pub(super) fn place_text(
        &mut self,
        device: &wgpu::Device,
        place: &PlaceText,
    ) -> Result<PlacedText, text::TextPlacementRefused> {
        let has_text = self.text.made.get(place.text.id).is_some();
        let fitted = text_placement::check(place, has_text, |frame, pass| self.pass(frame, pass))?;

        Ok(self.text.placement(device, place, fitted))
    }

    /// Gets the texts ready for this `Render`, on `gpu`: each laid into the atlas whose glyphs are all in it, each
    /// noted as drawn that will be, and each placement's uniforms written for its frames' sizes now. Answers the job
    /// that generates the glyphs texts still wait on, to run: none when none does.
    pub(super) fn ready_texts(&mut self, gpu: Opened<'_>) -> Option<(Wanted, Generating)> {
        let Self { text, lists, windows, frames, .. } = self;
        text.refresh(gpu);
        text.mark_drawn(lists);
        text.write_uniforms(gpu.1, |frame| super::walk_in(windows, frames, frame).map(super::walk::Walk::size));

        text.wanted()
    }
}

impl Renderer {
    /// Runs the job that generates `wanted`, its images' PNGs put as a blob it reads. A blob not put lets the batch go,
    /// to be asked for again at the next `Render`.
    pub(super) fn generate(
        &mut self,
        turn: &mut Turn<'_, Self>,
        wanted: Option<(Wanted, Generating)>,
    ) -> Result<(), Fault> {
        let Some((Wanted { glyphs, images }, generating)) = wanted else {
            return Ok(());
        };
        let Ok(images) = turn.put(images) else {
            turn.log(Level::Warn, format_args!("glyphs were not generated: their images were not put"));
            if let Generating::Text { batch } = generating {
                turn.open(&mut self.kept)?.text.ungenerated(batch);
            }
            return Ok(());
        };
        let key = match generating {
            Generating::Text { batch } => batch << 1,
            Generating::Atlas { serial } => (serial << 1) | 1,
        };
        let Ok(generator) = turn.spawn::<GlyphGenerator>(&key, GlyphGeneratorConfig) else {
            turn.log(Level::Warn, format_args!("glyphs were not generated: generator could not start"));
            if let Generating::Text { batch } = generating {
                turn.open(&mut self.kept)?.text.ungenerated(batch);
            }
            return Ok(());
        };
        turn.to(generator).ask(&GenerateGlyphs { glyphs, images }, &generating)?;

        Ok(())
    }
}

impl Renderer {
    /// Installs any missing bundled fonts into `self.kept` by putting their pre-encoded metrics blobs.
    fn install_bundled(
        &mut self,
        missing: &[BundledFont],
        turn: &mut Turn<'_, Self>,
    ) -> Result<Result<(), FontNotMade>, Fault> {
        for &which in missing {
            let Ok(metrics) = turn.put(which.encoded_metrics().to_vec()) else {
                return Ok(Err(FontNotMade::Unstored));
            };
            turn.open(&mut self.kept)?.text.faces.install_bundled(which, metrics);
        }

        Ok(Ok(()))
    }

    /// Makes the font: one of the renderer's own shared, or its bytes read in this turn and its metrics put once as a
    /// blob, with its fallbacks' faces as they are now. Answers it, or why it was refused.
    pub(crate) fn handle_create_font(
        &mut self,
        create: CreateFont,
        turn: &mut Turn<'_, Self>,
    ) -> Result<FontMade, Fault> {
        let CreateFont { source, fallbacks } = create;
        let own = match source {
            FontSource::Sans => Own::Sans,
            FontSource::Mono => Own::Mono,
            FontSource::Math => Own::Math,
            FontSource::Bytes(bytes) => match read(turn, &bytes) {
                Ok(own) => own,
                Err(why) => return Ok(FontMade::Refused(why)),
            },
        };
        let missing = turn.open(&mut self.kept)?.text.faces.missing_for_own(&own);
        if let Err(why) = self.install_bundled(&missing, turn)? {
            return Ok(FontMade::Refused(why));
        }
        let made = turn.open(&mut self.kept)?.text.font(own, &fallbacks);
        let typeface = match made {
            Ok(typeface) => typeface,
            Err(why) => return Ok(FontMade::Refused(why)),
        };
        let id = self.made(turn, |kept, id, maker| kept.text.faces.made.keep(id, maker, typeface))?;

        Ok(FontMade::Made(FontId { id }))
    }
}

/// The font `bytes` hold, read in this turn, with its metrics put as a blob, to keep for its life.
fn read(turn: &mut Turn<'_, Renderer>, bytes: &Bytes) -> Result<Own, FontNotMade> {
    let font = font::Font::read(turn.read(bytes)).map_err(FontNotMade::Read)?;
    let metrics = turn.put(font.metrics().encode()).map_err(|_| FontNotMade::Unstored)?;

    Ok(Own::Read { font: Arc::new(font), metrics })
}

impl Renderer {
    /// Answers the font's metrics and its fallbacks', as the blobs kept since each face was read.
    pub(crate) fn handle_read_metrics(
        &mut self,
        read: ReadMetrics,
        turn: &mut Turn<'_, Self>,
    ) -> Result<FontMetrics, Fault> {
        let missing = turn.open(&mut self.kept)?.text.faces.missing_for_face(read.face);
        if self.install_bundled(&missing, turn)?.is_err() {
            return Ok(FontMetrics::Refused(MetricsRefused::Font));
        }

        Ok(turn.open(&mut self.kept)?.text.metrics(read.face))
    }

    /// Generates and packs every character of `create.chars` in `create.face` (and its fallbacks) into a standalone
    /// immutable `Rgba8` glyph atlas texture owned by the caller, running generation off-turn through [`GenerateGlyphs`]
    /// and packing through [`Atlas`] (ADR-0052).
    pub(crate) fn handle_create_glyph_atlas(
        &mut self,
        create: &CreateGlyphAtlas,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<GlyphAtlasMade>, Fault> {
        let chars: Vec<char> = turn.read_utf8(&create.chars).chars().collect();
        if chars.is_empty() {
            return Ok(Reply::Now(GlyphAtlasMade::Refused(GlyphAtlasRefused::Empty)));
        }
        let missing = turn.open(&mut self.kept)?.text.faces.missing_for_face(create.face);
        if self.install_bundled(&missing, turn)?.is_err() {
            return Ok(Reply::Now(GlyphAtlasMade::Refused(GlyphAtlasRefused::Unstored)));
        }
        let prepared = {
            let kept = turn.open(&mut self.kept)?;
            let Some(typeface) = kept.text.faces.typeface(create.face) else {
                return Ok(Reply::Now(GlyphAtlasMade::Refused(GlyphAtlasRefused::Font)));
            };
            prepare_standalone_atlas(typeface, &chars)
        };
        let (pending, glyphs, images) = prepared;
        let Ok(images) = turn.put(images) else {
            return Ok(Reply::Now(GlyphAtlasMade::Refused(GlyphAtlasRefused::Unstored)));
        };
        let (maker, serial) = self.kept_for(turn, |kept, maker| {
            let serial = kept.ids.next();
            kept.text.pending_atlases.insert(serial, pending);
            (maker, serial)
        })?;
        let key = (serial << 1) | 1;
        let Ok(generator) = turn.spawn::<GlyphGenerator>(&key, GlyphGeneratorConfig) else {
            let _ = turn.open(&mut self.kept)?.text.pending_atlases.remove(&serial);
            return Ok(Reply::Now(GlyphAtlasMade::Refused(GlyphAtlasRefused::Unstored)));
        };
        turn.to(generator).ask(&GenerateGlyphs { glyphs, images }, &Generating::Atlas { serial })?;
        let (held, later) = turn.hold();
        self.owed.atlases.push((serial, maker, held));

        Ok(Reply::Later(later))
    }

    /// Lays the text out, logging each character no font has the first time, keeps it, and asks for the glyphs it waits
    /// on. It is answered once it can be drawn: at once when every glyph of it is in the atlas, and otherwise once the
    /// last it waits on is written in, so an asker that lists its text beside what else it draws shows them together
    /// rather than the text a frame or more after the rest (ADR-0052).
    pub(crate) fn handle_create_text(
        &mut self,
        create: CreateText,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<TextMade>, Fault> {
        let missing = turn.open(&mut self.kept)?.text.faces.missing_for_runs(create.font, &create.runs);
        if self.install_bundled(&missing, turn)?.is_err() {
            return Ok(Reply::Now(TextMade::Refused(text::TextRefused::Font)));
        }
        let made = turn.open(&mut self.kept)?.text.text(create);
        let (made, unlogged) = match made {
            Ok(made) => made,
            Err(why) => return Ok(Reply::Now(TextMade::Refused(why))),
        };
        let id = self.made(turn, |kept, id, maker| kept.text.keep_text(id, maker, made))?;
        log_missing(turn, &unlogged);
        let kept = turn.open(&mut self.kept)?;
        let wanted = kept.text.wanted();
        let waits = kept.text.waits(id);
        self.generate(turn, wanted)?;
        if waits {
            let (held, later) = turn.hold();
            self.owed.texts.push((id, held));
            return Ok(Reply::Later(later));
        }

        Ok(Reply::Now(TextMade::Made(TextId { id })))
    }

    /// Lays the sender's text out again, in its font and that font's fallbacks; its placements draw what it was until
    /// every glyph of what it is now is in the atlas. A write refused is logged, and the text keeps what it had.
    pub(crate) fn handle_write_text(&mut self, write: &WriteText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let missing = turn.open(&mut self.kept)?.text.missing_for_write(write, by);
        let _ = self.install_bundled(&missing, turn)?;
        let kept = turn.open(&mut self.kept)?;
        let written = kept.text.write(write, by);
        let wanted = kept.text.wanted();
        match written {
            Owned::Mine(Ok(unlogged)) => {
                kept.mark_dirty();
                log_missing(turn, &unlogged);
            }
            Owned::Mine(Err(why)) => turn.log(Level::Warn, format_args!("{:?} was not written: {why:?}", write.text)),
            Owned::NotOwner => turn.log(Level::Warn, format_args!("{:?} was not written: another made it", write.text)),
            Owned::Unknown => turn.log(Level::Warn, format_args!("{:?} was not written: no such thing", write.text)),
        }
        self.generate(turn, wanted)?;

        Ok(())
    }

    /// Lays the sender's text out again at a new wrap width, keeping its runs, faces, size, alignment, and outline.
    pub(crate) fn handle_rewrap_text(&mut self, rewrap: RewrapText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let kept = turn.open(&mut self.kept)?;
        let rewrapped = kept.text.rewrap(rewrap, by);
        let wanted = kept.text.wanted();
        match rewrapped {
            Owned::Mine(Ok(())) => kept.mark_dirty(),
            Owned::Mine(Err(why)) => {
                turn.log(Level::Warn, format_args!("{:?} was not rewrapped: {why:?}", rewrap.text));
            }
            Owned::NotOwner => {
                turn.log(Level::Warn, format_args!("{:?} was not rewrapped: another made it", rewrap.text));
            }
            Owned::Unknown => {
                turn.log(Level::Warn, format_args!("{:?} was not rewrapped: no such thing", rewrap.text));
            }
        }
        self.generate(turn, wanted)?;

        Ok(())
    }

    /// Updates any subset of a text's `size`, `runs`, `wrap`, `align`, and `outline` in place in one pass.
    pub(crate) fn handle_update_text(&mut self, update: &UpdateText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let missing = turn.open(&mut self.kept)?.text.missing_for_update(update, by);
        let _ = self.install_bundled(&missing, turn)?;
        let kept = turn.open(&mut self.kept)?;
        let updated = kept.text.update(update, by);
        let wanted = kept.text.wanted();
        match updated {
            Owned::Mine(Ok(unlogged)) => {
                kept.mark_dirty();
                log_missing(turn, &unlogged);
            }
            Owned::Mine(Err(why)) => {
                turn.log(Level::Warn, format_args!("{:?} was not updated: {why:?}", update.text));
            }
            Owned::NotOwner => {
                turn.log(Level::Warn, format_args!("{:?} was not updated: another made it", update.text));
            }
            Owned::Unknown => {
                turn.log(Level::Warn, format_args!("{:?} was not updated: no such thing", update.text));
            }
        }
        self.generate(turn, wanted)?;

        Ok(())
    }

    /// Checks the placement, makes the glyph program's pipelines for each pass's shape it joins that none has joined
    /// before, and keeps it.
    pub(crate) fn handle_place_text(
        &mut self,
        place: &PlaceText,
        turn: &mut Turn<'_, Self>,
    ) -> Result<TextPlaced, Fault> {
        let device = turn.open(&mut self.gpu)?.device().clone();
        let placed = turn.open(&mut self.kept)?.place_text(&device, place);
        let made = match placed {
            Ok(made) => made,
            Err(why) => return Ok(TextPlaced::Refused(why)),
        };
        let id = self.made(turn, |kept, id, maker| kept.text.keep_placement(id, maker, made))?;

        Ok(TextPlaced::Made(PlacementId { id }))
    }

    /// Moves the sender's placed text, laying nothing out. A move refused is logged, and the placement stays where it
    /// was.
    pub(crate) fn handle_move_text(&mut self, moved: MoveText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let MoveText { placement, at, layer, opacity, clip } = moved;
        let placing = Placing { at, layer, opacity, clip };
        if let Err(why) = text_placement::check_placing(placing) {
            turn.log(Level::Warn, format_args!("{placement:?} was not moved: {why:?}"));
            return Ok(());
        }
        let kept = turn.open(&mut self.kept)?;
        let owned = kept.text.move_placement(placement.id, by, placing);
        match owned {
            Owned::Mine(()) => kept.mark_dirty(),
            Owned::NotOwner => turn.log(Level::Warn, format_args!("{placement:?} was not moved: another made it")),
            Owned::Unknown => turn.log(Level::Warn, format_args!("{placement:?} was not moved: no such text placed")),
        }

        Ok(())
    }

    /// Writes the glyphs the job generated into the shared text atlas or finishes a standalone glyph atlas.
    pub(crate) fn handle_glyphs_generated(
        &mut self,
        (answered, generating): (Answered<GlyphsGenerated>, Generating),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match generating {
            Generating::Text { batch } => self.finish_text_glyphs(answered, batch, turn),
            Generating::Atlas { serial } => self.finish_glyph_atlas(answered, serial, turn),
        }
    }

    /// Writes a shared text atlas batch and answers waiting `CreateText` asks.
    fn finish_text_glyphs(
        &mut self,
        answered: Answered<GlyphsGenerated>,
        batch: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let generated = match answered {
            Answered::Yes(generated) => generated,
            Answered::No(why) => {
                turn.log(Level::Warn, format_args!("glyphs were not generated: {why:?}"));
                turn.open(&mut self.kept)?.text.ungenerated(batch);
                return Ok(());
            }
        };
        let pixels = turn.read(&generated.pixels).to_vec();
        let fields: Vec<Field> = generated.fields.iter().copied().map(Field::from).collect();
        self.watch.uploaded(pixels.len());
        let gpu = turn.open(&mut self.gpu)?;
        let (device, queue) = (gpu.device().clone(), gpu.queue().clone());
        let kept = turn.open(&mut self.kept)?;
        let unfit = kept.text.generated((&device, &queue), batch, &fields, &pixels);
        kept.mark_dirty();
        let (waiting, ready): (Vec<_>, Vec<_>) =
            mem::take(&mut self.owed.texts).into_iter().partition(|(id, _)| kept.text.waits(*id));
        self.owed.texts = waiting;
        for key in unfit {
            turn.log(Level::Warn, format_args!("glyph {key:?} is not drawn: the atlas is full"));
        }
        for (id, held) in ready {
            turn.answer(held, &TextMade::Made(TextId { id }))?;
        }

        Ok(())
    }

    /// Packs a standalone glyph atlas through [`Atlas`], uploads its immutable `Rgba8` texture, and answers the caller.
    fn finish_glyph_atlas(
        &mut self,
        answered: Answered<GlyphsGenerated>,
        serial: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(position) = self.owed.atlases.iter().position(|(owed, ..)| *owed == serial) else {
            return Ok(());
        };
        let (_, maker, held) = self.owed.atlases.swap_remove(position);
        let pending = turn.open(&mut self.kept)?.text.pending_atlases.remove(&serial);
        let Some(pending) = pending else {
            return Ok(());
        };
        let generated = match answered {
            Answered::Yes(generated) => generated,
            Answered::No(why) => {
                turn.log(Level::Warn, format_args!("glyph atlas was not generated: {why:?}"));
                turn.answer(held, &GlyphAtlasMade::Refused(GlyphAtlasRefused::GenerationFailed))?;
                return Ok(());
            }
        };
        let pixels = turn.read(&generated.pixels).to_vec();
        let fields: Vec<Field> = generated.fields.iter().copied().map(Field::from).collect();
        let longest = turn.open(&mut self.kept)?.longest;
        let Some(packed) = pack_standalone_atlas(longest, &pending.unique_keys, &fields, &pixels) else {
            turn.answer(held, &GlyphAtlasMade::Refused(GlyphAtlasRefused::DoesNotFit))?;
            return Ok(());
        };
        let entries = build_glyph_entries(&pending.requested, &packed.atlas);
        let Ok(encoded_entries) = turn.put(encode_glyph_entries(&entries)) else {
            turn.answer(held, &GlyphAtlasMade::Refused(GlyphAtlasRefused::Unstored))?;
            return Ok(());
        };
        let gpu = turn.open(&mut self.gpu)?;
        let (device, queue) = (gpu.device().clone(), gpu.queue().clone());
        let kept = turn.open(&mut self.kept)?;
        if !kept.makers.watches(maker) {
            return Ok(());
        }
        let texture = uploaded((&device, &queue), (packed.width, packed.height), TextureFormat::Rgba8, &packed.rgba);
        let id = kept.ids.next();
        kept.textures.keep(id, maker, texture);
        kept.mark_dirty();
        self.watch.uploaded(packed.rgba.len());
        #[allow(clippy::cast_precision_loss)]
        let range_pixels = 2.0 * DEFAULT_PADDING as f32;
        let made = GlyphAtlas {
            texture: TextureId { id },
            width: packed.width,
            height: packed.height,
            pixels_per_em: BASE_PIXELS_PER_EM,
            range_pixels,
            ascender_pixels: pending.ascender_pixels,
            descender_pixels: pending.descender_pixels,
            entries: encoded_entries,
        };
        turn.answer(held, &GlyphAtlasMade::Made(made))?;

        Ok(())
    }
}

/// The size of `frame`, as `size` finds it the first time it is asked for, kept in `sizes` for the next.
fn size_once(
    sizes: &mut Vec<(Frame, Option<Size>)>,
    frame: Frame,
    size: impl Fn(Frame) -> Option<Size>,
) -> Option<Size> {
    let found = sizes.iter().find(|(known, _)| *known == frame);
    if let Some((_, known)) = found {
        return *known;
    }

    let now = size(frame);
    sizes.push((frame, now));
    now
}

/// Logs each character of `unlogged`, which no font has, and which is drawn as its font's missing glyph.
fn log_missing(turn: &mut Turn<'_, Renderer>, unlogged: &[char]) {
    for character in unlogged {
        turn.log(Level::Warn, format_args!("{character:?} is drawn as the missing glyph: no font has it"));
    }
}

/// Builds a [`GlyphSource`] for `glyph` of `font`, appending bitmap PNG bytes into `images` when needed.
pub(super) fn glyph_source(font: &font::Font, glyph: GlyphId, images: &mut Vec<u8>) -> Option<GlyphSource> {
    match font.drawing(glyph) {
        Some(Drawing::Outline(outline)) => {
            Some(GlyphSource::Outline(GlyphOutline::of(outline, font.metrics().units_per_em())))
        }
        Some(Drawing::Bitmap(bitmap)) => GlyphBitmap::of(bitmap, images).map(GlyphSource::Bitmap),
        Some(Drawing::Blank) => Some(GlyphSource::Blank),
        None => None,
    }
}

/// Resolves every character of `chars` against `typeface` (trying `own` then `fallbacks`, then `.notdef`) and builds
/// the deduplicated [`GlyphSource`] batch for [`GenerateGlyphs`].
fn prepare_standalone_atlas(typeface: &Typeface, chars: &[char]) -> (PendingAtlas, Vec<GlyphSource>, Vec<u8>) {
    let own_metrics = typeface.own.font.metrics();
    let line = own_metrics.line_metrics();
    let own_scale = own_metrics.pixels_per_unit(BASE_PIXELS_PER_EM);
    let ascender_pixels = f32::from(line.ascender) * own_scale;
    let descender_pixels = f32::from(line.descender) * own_scale;

    let mut unique_keys = Vec::new();
    let mut seen = FxHashSet::default();
    let mut glyphs = Vec::new();
    let mut images = Vec::new();
    let mut requested = Vec::with_capacity(chars.len());

    for &character in chars {
        let (resolved, glyph) = resolve_char_in_typeface(typeface, character);
        let metrics = resolved.font.metrics();
        let scale = metrics.pixels_per_unit(BASE_PIXELS_PER_EM);
        let advance_pixels = metrics.advance(glyph).map_or(0.0, |advance| f32::from(advance) * scale);
        let key = GlyphKey { font: resolved.key, glyph };
        requested.push(RequestedChar { key, advance_pixels });

        if seen.insert(key) {
            let source = glyph_source(&resolved.font, glyph, &mut images).unwrap_or(GlyphSource::Blank);
            unique_keys.push(key);
            glyphs.push(source);
        }
    }

    let pending = PendingAtlas { ascender_pixels, descender_pixels, unique_keys, requested };

    (pending, glyphs, images)
}

/// Resolves `character` against `typeface.own` first, then each fallback in order, defaulting to `.notdef`.
fn resolve_char_in_typeface(typeface: &Typeface, character: char) -> (&KeptFace, GlyphId) {
    if let Some(glyph) = typeface.own.font.metrics().glyph(character) {
        return (&typeface.own, glyph);
    }
    for fallback in &typeface.fallbacks {
        if let Some(glyph) = fallback.font.metrics().glyph(character) {
            return (fallback, glyph);
        }
    }

    (&typeface.own, GlyphId(0))
}

/// Packs generated `keys`, `fields`, and contiguous `Rgba8` `pixels` into a fresh [`Atlas`] bounded by `most` and
/// blits all placed glyph fields into one tight `Rgba8` texture buffer. Returns `None` if any glyph did not fit.
pub(super) fn pack_standalone_atlas(
    most: u32,
    keys: &[GlyphKey],
    fields: &[Field],
    pixels: &[u8],
) -> Option<PackedAtlas> {
    let mut texels = FxHashMap::with_capacity_and_hasher(keys.len(), FxBuildHasher);
    let mut cursor = 0usize;
    for (key, field) in keys.iter().zip(fields) {
        let end = cursor + field.width as usize * field.height as usize * 4;
        texels.insert(*key, cursor..end);
        cursor = end;
    }

    let incoming: Vec<(GlyphKey, Field)> = keys.iter().copied().zip(fields.iter().copied()).collect();
    let mut atlas = Atlas::new(most);
    let empty_drawn = FxHashMap::default();
    let added = atlas.add(&incoming, &empty_drawn, 0);
    if !added.unfit.is_empty() {
        return None;
    }

    let width = atlas.side().max(1);
    let used_height = added.placed.iter().map(|(_, slot)| slot.y + slot.field.height).max().unwrap_or(1).max(1);
    let mut rgba = vec![0u8; (width * used_height * 4) as usize];
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[3] = 255;
    }

    for (key, slot) in &added.placed {
        if slot.field.is_empty() {
            continue;
        }
        let Some(range) = texels.get(key) else {
            continue;
        };
        let src = &pixels[range.clone()];
        let row_bytes = slot.field.width as usize * 4;
        for row in 0..slot.field.height as usize {
            let src_start = row * row_bytes;
            let dst_start = (((slot.y as usize + row) * width as usize) + slot.x as usize) * 4;
            rgba[dst_start..dst_start + row_bytes].copy_from_slice(&src[src_start..src_start + row_bytes]);
        }
    }

    Some(PackedAtlas { width, height: used_height, rgba, atlas })
}

/// Builds the [`GlyphEntry`] list matching `requested` character order from the packed `atlas`.
fn build_glyph_entries(requested: &[RequestedChar], atlas: &Atlas) -> Vec<GlyphEntry> {
    requested
        .iter()
        .map(|item| {
            let Some(slot) = atlas.slot(item.key) else {
                return GlyphEntry {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    left: 0,
                    top: 0,
                    advance_pixels: item.advance_pixels,
                    ink: GlyphInk::Field,
                };
            };
            let ink = match slot.field.ink {
                Ink::Field => GlyphInk::Field,
                Ink::Colour => GlyphInk::Colour,
            };

            GlyphEntry {
                x: slot.x,
                y: slot.y,
                width: slot.field.width,
                height: slot.field.height,
                left: slot.field.left,
                top: slot.field.top,
                advance_pixels: item.advance_pixels,
                ink,
            }
        })
        .collect()
}
