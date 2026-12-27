//! What a screen measured of its texts, kept from one pass to the next (ADR-0056: Layout is Taffy; *settled by the
//! library's layout-cost stage*): each text by the key path of the widget that measured it, its runs, font, and size,
//! and what it measured as at each wrap it was asked at. Layout asks a leaf its size many times over, at each width its
//! parents try, and drawing asks again, so a text is measured once for each wrap it is asked at and never again while
//! its widget stands unchanged. A text unwrapped measures the same at any width, so its one measure answers every
//! width.
//!
//! What is kept is let go as it stops being asked. A text layout asked is kept while its widget lays out as it did, as
//! layout may ask it again whenever its parent lays out anew: the tree's comparison tells of a widget that lays out
//! otherwise, or that left the tree ([`Relaid`]). A text only drawing or input asked, as a text input measures what
//! its state holds, is kept while each pass asks it again. Every text kept is let go at another UI scale.

use super::{Asked, Fonts, Unmeasured, Unmet};
use crate::tree::{Folding, KeyPath, Relaid, Segment};
use aethereal_render::text::{Font, Measured, Run, Shaped, Wrap, same_shaping, shape};
use core::hash::BuildHasherDefault;
use core::ops::Bound;
use core::ptr;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The most wraps one text keeps its measures at: as many as a resize offers it in a few passes, past which the oldest
/// is let go.
const MOST_WRAPS: usize = 8;

/// The texts a screen measured, by the key path of the widget that measured each.
#[derive(Debug, Default)]
pub struct Texts {
    /// The slot in `slots` that holds the texts of each widget's path.
    by: BTreeMap<KeyPath, usize>,
    /// The texts of each widget's path in `by`, by slot: never empty while a path has the slot, and empty while the
    /// slot is in `free`.
    slots: Vec<Vec<Measures>>,
    /// The slots no path has, to give the next path that needs one.
    free: Vec<usize>,
    /// The slot the last [`Asking`] found for each path, by its address: emptied as each asking begins.
    found: HashMap<usize, usize, BuildHasherDefault<Folding>>,
    /// The paths in `by` that currently hold at least one [`Held::Drawn`] entry, so [`Self::sweep`] visits only those
    /// paths rather than scanning every layout-held text on every pass.
    drawn: BTreeSet<KeyPath>,
    /// The UI scale what is kept was measured at.
    scale: f32,
    /// The number of the screen's pass now measuring, counted from its first.
    pass: u64,
    /// Cumulative exact `(font, size, shaping, wrap)` measure cache hits.
    measure_hits: u64,
    /// Cumulative `Shaped` reuse hits at a new wrap width (zero cmap/kerning lookups).
    measure_shaped_hits: u64,
    /// Cumulative full `text::shape()` cache misses.
    measure_misses: u64,
}

/// What asks a text's box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    /// Layout, as it measures a leaf or asks a widget its room.
    Layout,
    /// Drawing, or input, as a widget lays out what it draws or finds where a press landed.
    Drawing,
}

/// One text a widget measured: `runs` in `font` at `size` pixels to the em, what it measured as at each wrap it was
/// asked at, the oldest first, and why it is kept.
#[derive(Debug)]
struct Measures {
    font: Font,
    size: f32,
    runs: Vec<Run>,
    shaped: Shaped,
    wraps: Vec<(Wrap, Measured)>,
    held: Held,
}

/// Why a text is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// Layout asked it: it is kept while its widget lays out as it did.
    Laid,
    /// Only drawing or input asked it, last in the pass of this number: it is kept while each pass asks it.
    Drawn(u64),
}

impl Measures {
    /// Whether it shapes identically to `runs` in `font` at `size`, ignoring run colours.
    fn is(&self, font: Font, size: f32, runs: &[Run]) -> bool {
        let font = self.font == font;
        let size = self.size.to_bits() == size.to_bits();
        let runs = same_shaping(&self.runs, runs);

        font && size && runs
    }

    /// What it measured as at `wrap`, if it was measured at it.
    fn at(&self, wrap: Wrap) -> Option<Measured> {
        self.wraps.iter().find(|(kept, _)| kept.same(wrap)).map(|(_, measured)| *measured)
    }

    /// Keeps that it measured as `measured` at `wrap`, letting the oldest wrap go past [`MOST_WRAPS`].
    fn keep(&mut self, wrap: Wrap, measured: Measured) {
        let full = self.wraps.len() == MOST_WRAPS;
        if full {
            self.wraps.remove(0);
        }
        self.wraps.push((wrap, measured));
    }
}

impl Texts {
    /// Returns cumulative `(exact_hits, shaped_hits, misses)` for text measurement telemetry.
    #[must_use]
    pub const fn counts(&self) -> (u64, u64, u64) {
        (self.measure_hits, self.measure_shaped_hits, self.measure_misses)
    }

    /// Resets cumulative text measurement telemetry counters to zero.
    pub const fn reset_counts(&mut self) {
        self.measure_hits = 0;
        self.measure_shaped_hits = 0;
        self.measure_misses = 0;
    }

    /// Begins the screen's next pass, at `scale` pixels to the logical pixel: every text kept is let go at another.
    pub fn begin(&mut self, scale: f32) {
        self.pass += 1;
        let rescaled = self.scale.to_bits() != scale.to_bits();
        if rescaled {
            self.clear();
            self.scale = scale;
        }
    }

    /// Lets go of every text kept.
    fn clear(&mut self) {
        self.by.clear();
        self.slots.clear();
        self.slots.shrink_to(64);
        self.free.clear();
        self.free.shrink_to(64);
        self.drawn.clear();
    }

    /// The slot holding the texts of the widget at `path`, given it anew, empty, if it has none: one search.
    fn slot_of(&mut self, path: &KeyPath) -> usize {
        let Self { by, slots, free, .. } = self;
        let anew = || {
            free.pop().unwrap_or_else(|| {
                slots.push(Vec::new());
                slots.len() - 1
            })
        };

        *by.entry(path.clone()).or_insert_with(anew)
    }

    /// Lets go of every text kept by the widget at `path` alone, freeing its slot and dropping its inner buffer.
    fn remove(&mut self, path: &[Segment]) {
        if let Some(slot) = self.by.remove(path) {
            self.slots[slot] = Vec::new();
            self.free.push(slot);
            if self.by.is_empty() && self.slots.len() > 64 {
                self.slots.clear();
                self.slots.shrink_to(64);
                self.free.clear();
                self.free.shrink_to(64);
            }
        }
        self.drawn.remove(path);
    }

    /// Lets go of each text only drawing or input asked that the pass ending did not ask again, visiting only the
    /// paths tracked in `drawn`.
    pub fn sweep(&mut self) {
        if self.drawn.is_empty() {
            return;
        }
        let Self { by, slots, free, drawn, pass, .. } = self;
        drawn.retain(|path| {
            let Some(&slot) = by.get(path) else {
                return false;
            };
            let kept = &mut slots[slot];
            kept.retain(|entry| asked_since(entry.held, *pass));
            let has_drawn = kept.iter().any(|entry| matches!(entry.held, Held::Drawn(_)));
            if kept.is_empty() {
                *kept = Vec::new();
                by.remove(path);
                free.push(slot);
            }

            has_drawn
        });
        if self.by.is_empty() && self.slots.len() > 64 {
            self.slots.clear();
            self.slots.shrink_to(64);
            self.free.clear();
            self.free.shrink_to(64);
        }
    }

    /// The box `asked` measures as, asked by `asker` for the widget at `path`, whose texts `slot` holds: what was kept
    /// of it, or measured with the metrics `fonts` holds and kept. Only a text shaped anew needs its faces' metrics, so
    /// only then are its faces checked, each whose metrics have not come noted in `unmet`: a text kept was shaped by
    /// faces whose metrics came, and metrics once come are kept for good.
    ///
    /// # Errors
    ///
    /// [`Unmeasured`] for a text shaped anew whose faces' metrics have not all come: nothing is kept, and a slot left
    /// empty is freed.
    fn measure(
        &mut self,
        (path, slot): (&KeyPath, usize),
        text: Asked<'_>,
        asker: Asker,
        fonts: &Fonts,
        unmet: &mut Unmet,
    ) -> Result<Measured, Unmeasured> {
        let Asked { font, size, runs, wrap } = text;
        let held = match asker {
            Asker::Layout => Held::Laid,
            Asker::Drawing => Held::Drawn(self.pass),
        };
        let kept = &mut self.slots[slot];
        let found = kept.iter().position(|entry| entry.is(font, size, runs));
        let shaped_miss = found.is_none();
        let at = match found {
            Some(found) => found,
            None => match shaped(fonts, unmet, text) {
                Ok(shaped) => {
                    self.measure_misses += 1;
                    kept.push(Measures { font, size, runs: runs.to_vec(), shaped, wraps: Vec::new(), held });
                    kept.len() - 1
                }
                Err(unmeasured) => {
                    // Nothing is kept of a text that did not shape, not even the slot given for it.
                    if kept.is_empty() {
                        self.remove(path.segments());
                    }
                    return Err(unmeasured);
                }
            },
        };
        let entry = &mut kept[at];
        let laid = entry.held == Held::Laid;
        if !laid {
            entry.held = held;
        }

        // A path holding a drawn text is already in `drawn`, so only a text kept anew as drawn adds its path.
        let drawn_anew = matches!(held, Held::Drawn(_));
        if shaped_miss && drawn_anew {
            self.drawn.insert(path.clone());
        }

        if let Some(measured) = entry.at(wrap) {
            self.measure_hits += 1;
            return Ok(measured);
        }
        if !shaped_miss {
            self.measure_shaped_hits += 1;
        }
        let measured = entry.shaped.measure(wrap);
        entry.keep(wrap, measured);

        Ok(measured)
    }

    /// Lets go of every text kept by the widget at `path` and those within it, in O(log n + k) over the sorted key
    /// prefix range rather than scanning every kept text.
    fn within(&mut self, path: &[Segment]) {
        if path.is_empty() {
            self.clear();
            return;
        }
        let removing: Vec<KeyPath> = self
            .by
            .range::<[Segment], _>((Bound::Included(path), Bound::Unbounded))
            .take_while(|(kept, _)| kept.segments().starts_with(path))
            .map(|(kept, _)| kept.clone())
            .collect();
        for key in removing {
            self.remove(key.segments());
        }
    }
}

/// A screen's texts as one measuring asks them, remembering the slot it found each widget's texts in, by the address of
/// the widget's path, so a widget asked again, as layout asks a leaf many times over, is found without a search.
///
/// An address names one path for as long as the asking lives: every path it is asked for is borrowed for that long,
/// so none is dropped and its address given to another. A slot stays the one it was found as: the texts are borrowed
/// for as long too, so nothing lets a path's texts go but the asking's own measures, and those free only a slot given
/// in the same measure, never one remembered.
///
/// What it remembers it keeps in the texts' own `found`, so each pass reuses the room the last one grew, emptied as
/// it begins: what an asking before it found named paths that may be gone.
pub struct Asking<'texts> {
    texts: &'texts mut Texts,
}

impl<'texts> Asking<'texts> {
    /// An asking of `texts` that has found nothing yet.
    pub fn new(texts: &'texts mut Texts) -> Self {
        texts.found.clear();
        if texts.found.capacity() > 256 && texts.found.capacity() > texts.by.len().saturating_mul(4) {
            texts.found.shrink_to(texts.by.len().saturating_mul(2).max(64));
        }

        Self { texts }
    }

    /// The box `asked` measures as, asked by `asker` for the widget at `path` (see [`Texts::measure`]).
    ///
    /// # Errors
    ///
    /// As [`Texts::measure`]'s.
    pub(super) fn measure(
        &mut self,
        path: &'texts KeyPath,
        text: Asked<'_>,
        asker: Asker,
        fonts: &Fonts,
        unmet: &mut Unmet,
    ) -> Result<Measured, Unmeasured> {
        // Distinct paths stand at least a path's size apart, so the address over that size keys them densely.
        let address = ptr::from_ref(path).addr() / size_of::<KeyPath>();
        let remembered = self.texts.found.get(&address).copied();
        let slot = match remembered {
            Some(slot) => slot,
            None => self.texts.slot_of(path),
        };
        let measured = self.texts.measure((path, slot), text, asker, fonts, unmet)?;

        // A slot is remembered once it holds a text, so a measure that failed and freed it leaves nothing behind.
        if remembered.is_none() {
            self.texts.found.insert(address, slot);
        }

        Ok(measured)
    }
}

/// `text` shaped with the metrics `fonts` holds, once each of its faces' metrics has come, noting in `unmet` each face
/// whose metrics have not.
fn shaped(fonts: &Fonts, unmet: &mut Unmet, text: Asked<'_>) -> Result<Shaped, Unmeasured> {
    let Asked { font, size, runs, .. } = text;
    unmet.ready(fonts, font, runs)?;

    shape(fonts, font, size, runs).map_err(Unmeasured::from)
}

/// Whether a text kept as `held` is kept past the pass numbered `pass`: one layout asked, or one asked in that pass.
const fn asked_since(held: Held, pass: u64) -> bool {
    match held {
        Held::Laid => true,
        Held::Drawn(drawn) => drawn == pass,
    }
}

/// A widget that lays out otherwise measures anew, and one that left the tree, or entered it where one stood in a tree
/// before the last, takes what it kept with it.
impl Relaid for Texts {
    fn changed(&mut self, path: &[Segment]) {
        self.remove(path);
    }

    /// What layout measured holds while only drawing changed, and what drawing measured is kept while each pass asks it.
    fn redrawn(&mut self, _: &[Segment]) {}

    fn entered(&mut self, path: &[Segment]) {
        self.within(path);
    }

    fn left(&mut self, path: &[Segment]) {
        self.within(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::ItemKey;

    use aethereal_data::text;
    use aethereal_render::font::Font as FontFile;
    use aethereal_render::text::{Colour, Face};

    fn path(segments: &[Segment]) -> KeyPath {
        KeyPath::of(segments)
    }

    fn insert_entry(texts: &mut Texts, key: &KeyPath, held: Held) {
        let slot = texts.slot_of(key);
        texts.slots[slot].push(Measures {
            font: Font::Sans,
            size: 14.0,
            runs: vec![Run::new(text!("hi"), Colour::WHITE)],
            shaped: Shaped::default(),
            wraps: Vec::new(),
            held,
        });
        if matches!(held, Held::Drawn(_)) {
            texts.drawn.insert(key.clone());
        }
    }

    #[test]
    fn within_removes_only_the_contiguous_subtree_prefix_and_keeps_siblings() {
        // Catches range bounds missing the prefix itself, stopping early before nested children, overrunning into
        // adjacent siblings (including max-valued segments), or leaving stale entries in `drawn`.
        let mut texts = Texts::default();
        let before = path(&[Segment::Place(0), Segment::Item(ItemKey::new(1))]);
        let target = path(&[Segment::Place(0), Segment::Item(ItemKey::new(2))]);
        let child = path(&[Segment::Place(0), Segment::Item(ItemKey::new(2)), Segment::Place(0)]);
        let grandchild = path(&[
            Segment::Place(0),
            Segment::Item(ItemKey::new(2)),
            Segment::Place(u32::MAX),
            Segment::Item(ItemKey::new(u64::MAX)),
        ]);
        let after = path(&[Segment::Place(0), Segment::Item(ItemKey::new(3))]);
        let max_sibling = path(&[Segment::Place(0), Segment::Item(ItemKey::new(u64::MAX))]);
        let max_child = path(&[Segment::Place(0), Segment::Item(ItemKey::new(u64::MAX)), Segment::Place(0)]);
        let other_root = path(&[Segment::Place(1)]);

        for (key, held) in [
            (&before, Held::Laid),
            (&target, Held::Laid),
            (&child, Held::Drawn(1)),
            (&grandchild, Held::Laid),
            (&after, Held::Drawn(1)),
            (&max_sibling, Held::Laid),
            (&max_child, Held::Drawn(1)),
            (&other_root, Held::Laid),
        ] {
            insert_entry(&mut texts, key, held);
        }

        texts.left(target.segments());
        assert!(!texts.by.contains_key(&target), "prefix root removed");
        assert!(!texts.by.contains_key(&child), "child removed");
        assert!(!texts.by.contains_key(&grandchild), "deep descendant removed");
        assert!(!texts.drawn.contains(&child), "drawn tracking cleared for removed child");
        assert!(texts.by.contains_key(&before), "earlier sibling kept");
        assert!(texts.by.contains_key(&after), "later sibling kept");
        assert!(texts.drawn.contains(&after), "later sibling drawn tracking kept");
        assert!(texts.by.contains_key(&other_root), "other root kept");

        // Boundary check: removing a max-keyed item still drops its subtree without overflowing a next-prefix bound.
        texts.entered(max_sibling.segments());
        assert!(!texts.by.contains_key(&max_sibling));
        assert!(!texts.by.contains_key(&max_child));
        assert!(!texts.drawn.contains(&max_child));
        assert!(texts.by.contains_key(&other_root), "subsequent root kept after max-keyed item");

        // Empty prefix clears everything.
        texts.within(&[]);
        assert!(texts.by.is_empty());
        assert!(texts.drawn.is_empty());
    }

    #[test]
    fn sweep_evicts_stale_drawn_entries_without_touching_layout_entries() {
        // Catches `drawn` tracking leaking stale entries, dropping layout-held entries on the same path, or failing
        // to untrack a path once its drawn entries are promoted or swept away.
        let mut texts = Texts::default();
        texts.begin(1.0);
        let laid_only = path(&[Segment::Place(0)]);
        let mixed = path(&[Segment::Place(1)]);
        let drawn_only = path(&[Segment::Place(2)]);
        let refreshed = path(&[Segment::Place(3)]);

        insert_entry(&mut texts, &laid_only, Held::Laid);
        insert_entry(&mut texts, &mixed, Held::Laid);
        insert_entry(&mut texts, &mixed, Held::Drawn(1));
        insert_entry(&mut texts, &drawn_only, Held::Drawn(1));
        insert_entry(&mut texts, &refreshed, Held::Drawn(2));

        // Advance to pass 2: pass-1 drawn entries are stale; pass-2 entry is fresh.
        texts.begin(1.0);
        texts.sweep();

        assert!(texts.by.contains_key(&laid_only), "layout-only path kept");
        assert!(!texts.drawn.contains(&laid_only), "layout-only path never enters drawn set");
        let mixed_kept = texts.by.get(&mixed).map(|&slot| texts.slots[slot].len());
        assert_eq!(mixed_kept, Some(1), "layout entry on mixed path kept, stale drawn dropped");
        assert!(!texts.drawn.contains(&mixed), "mixed path removed from drawn once no drawn entry remains");
        assert!(!texts.by.contains_key(&drawn_only), "drawn-only path removed when emptied");
        assert!(!texts.drawn.contains(&drawn_only), "drawn-only path untracked");
        assert!(texts.by.contains_key(&refreshed), "fresh drawn entry kept");
        assert!(texts.drawn.contains(&refreshed), "fresh drawn path stays tracked");

        // Rescale clears both maps.
        texts.begin(2.0);
        assert!(texts.by.is_empty());
        assert!(texts.drawn.is_empty());
    }

    #[test]
    fn a_text_that_does_not_shape_keeps_nothing_under_its_path() {
        // Catches the one search's room, made before shaping, being left behind empty when shaping finds no metrics,
        // and a text shaped anew skipping the check that notes its faces to ask for, so they would never be asked.
        let mut texts = Texts::default();
        texts.begin(1.0);
        let key = path(&[Segment::Place(0)]);
        let runs = [Run::new(text!("hi"), Colour::WHITE)];
        let asked = Asked { font: Font::Sans, size: 14.0, runs: &runs, wrap: Wrap::None };
        let mut unmet = Unmet::default();

        let measured = Asking::new(&mut texts).measure(&key, asked, Asker::Drawing, &Fonts::default(), &mut unmet);

        assert_eq!(measured, Err(Unmeasured::Waiting), "no metrics have come");
        assert_eq!(unmet.faces, [Face::regular(Font::Sans)], "the face is noted to ask for");
        assert!(unmet.waited, "the text waited on its face");
        assert!(!texts.by.contains_key(&key), "nothing kept under the path");
        assert!(!texts.drawn.contains(&key), "the path is not tracked as drawn");
        assert_eq!(texts.free, [0], "the slot given for it is free again");
    }

    #[test]
    fn an_asking_finds_each_widget_s_own_texts_again() {
        // Catches the asking's memory handing one widget the slot it found for another, so a text is kept under the
        // wrong path and let go with the other widget's, or shaped again on every ask.
        let Ok(sans) = FontFile::read(include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-Regular.ttf")) else {
            panic!("the renderer's font reads");
        };
        let mut fonts = Fonts::default();
        fonts.read(Face::regular(Font::Sans), sans.metrics().clone(), Vec::new());
        let first = path(&[Segment::Place(0)]);
        let second = path(&[Segment::Place(1)]);
        let short = [Run::new(text!("short"), Colour::WHITE)];
        let long = [Run::new(text!("a longer text"), Colour::WHITE)];
        let widgets = [(&first, &short[..]), (&second, &long[..])];
        let mut texts = Texts::default();
        texts.begin(1.0);
        let mut unmet = Unmet::default();

        let mut asking = Asking::new(&mut texts);
        for (key, runs) in widgets.iter().chain(&widgets) {
            let asked = Asked { font: Font::Sans, size: 14.0, runs, wrap: Wrap::None };
            assert!(asking.measure(key, asked, Asker::Layout, &fonts, &mut unmet).is_ok(), "measured");
        }

        assert_eq!(texts.counts(), (2, 0, 2), "each shaped once and found again");
        for (key, runs) in widgets {
            let kept = texts.by.get(key).map(|&slot| &texts.slots[slot]);
            let own = kept.is_some_and(|kept| kept.len() == 1 && kept[0].is(Font::Sans, 14.0, runs));
            assert!(own, "each path keeps its own text alone");
        }
    }

    #[test]
    fn measures_entry_matches_runs_regardless_of_colour() {
        let entry = Measures {
            font: Font::Sans,
            size: 14.0,
            runs: vec![Run::new(text!("hover me"), Colour::WHITE)],
            shaped: Shaped::default(),
            wraps: Vec::new(),
            held: Held::Laid,
        };
        let recoloured = [Run::new(text!("hover me"), Colour::opaque(0.9, 0.2, 0.3))];
        let bolded = [Run::new(text!("hover me"), Colour::WHITE).bold()];
        assert!(entry.is(Font::Sans, 14.0, &recoloured), "colour-only changes must reuse cached shaping");
        assert!(!entry.is(Font::Sans, 14.0, &bolded), "weight changes must not match cached shaping");
    }

    #[test]
    fn removing_texts_after_large_spike_drops_slot_buffers_and_shrinks_tables() {
        // Catches `Texts::remove` keeping freed inner `Vec<Measures>` allocations alive forever and `slots`/`free`
        // retaining peak-water-mark capacities after tearing down a large view.
        let Ok(sans) = FontFile::read(include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-Regular.ttf")) else {
            panic!("the renderer's font reads");
        };
        let mut fonts = Fonts::default();
        fonts.read(Face::regular(Font::Sans), sans.metrics().clone(), Vec::new());

        let mut texts = Texts::default();
        texts.begin(1.0);
        let mut unmet = Unmet::default();
        let keys: Vec<KeyPath> = (0..500_u64).map(|idx| path(&[Segment::Item(ItemKey::new(idx))])).collect();
        let runs = [Run::new(text!("row label"), Colour::WHITE)];
        let asked = Asked { font: Font::Sans, size: 14.0, runs: &runs, wrap: Wrap::None };
        {
            let mut asking = Asking::new(&mut texts);
            for key in &keys {
                assert!(asking.measure(key, asked, Asker::Layout, &fonts, &mut unmet).is_ok());
            }
        }
        assert_eq!(texts.by.len(), 500);
        assert!(texts.slots.len() >= 500);

        for key in &keys[..499] {
            texts.remove(key.segments());
        }
        assert_eq!(texts.by.len(), 1);
        let freed_with_capacity = texts.free.iter().filter(|&&slot| texts.slots[slot].capacity() > 0).count();
        assert_eq!(freed_with_capacity, 0, "every freed slot must drop its inner Vec<Measures> allocation");

        texts.remove(keys[499].segments());
        assert!(texts.by.is_empty());
        assert!(texts.slots.is_empty(), "empty post-spike slots table must clear");
        assert!(texts.slots.capacity() <= 64, "slots table must shrink after teardown: {}", texts.slots.capacity());
        assert!(texts.free.capacity() <= 64, "free list must shrink after teardown: {}", texts.free.capacity());
    }
}
