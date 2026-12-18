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

use super::Asked;
use super::Fonts;
use crate::tree::{KeyPath, Relaid, Segment};
use aethereal_render::text::{Font, Measured, Run, Shaped, Unheld, Wrap, measure, same_shaping, shape};
use core::ops::Bound;
use std::collections::{BTreeMap, BTreeSet};

/// The most wraps one text keeps its measures at: as many as a resize offers it in a few passes, past which the oldest
/// is let go.
const MOST_WRAPS: usize = 8;

/// The texts a screen measured, by the key path of the widget that measured each.
#[derive(Debug, Default)]
pub struct Texts {
    by: BTreeMap<KeyPath, Vec<Measures>>,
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
            self.by.clear();
            self.drawn.clear();
            self.scale = scale;
        }
    }

    /// Lets go of each text only drawing or input asked that the pass ending did not ask again, visiting only the
    /// paths tracked in `drawn`.
    pub fn sweep(&mut self) {
        if self.drawn.is_empty() {
            return;
        }
        let Self { by, drawn, pass, .. } = self;
        drawn.retain(|path| {
            let Some(kept) = by.get_mut(path) else {
                return false;
            };
            kept.retain(|entry| asked_since(entry.held, *pass));
            let has_drawn = kept.iter().any(|entry| matches!(entry.held, Held::Drawn(_)));
            if kept.is_empty() {
                by.remove(path);
            }

            has_drawn
        });
    }

    /// The box `asked` measures as, asked by `asker` for the widget at `path`: what was kept of it, or measured with
    /// the metrics `fonts` holds and kept.
    ///
    /// # Errors
    ///
    /// [`Unheld`] for a face `fonts` holds no metrics of: nothing is kept.
    pub(super) fn measure(
        &mut self,
        path: &KeyPath,
        text: Asked<'_>,
        asker: Asker,
        fonts: &Fonts,
    ) -> Result<Measured, Unheld> {
        let Asked { font, size, runs, wrap } = text;
        let held = match asker {
            Asker::Layout => Held::Laid,
            Asker::Drawing => Held::Drawn(self.pass),
        };
        let met = self.by.contains_key(path);
        if !met {
            self.by.insert(path.clone(), Vec::new());
        }
        let Some(kept) = self.by.get_mut(path) else {
            return measure(fonts, font, size, runs, wrap);
        };
        let mut shaped_miss = false;
        let at = if let Some(found) = kept.iter().position(|entry| entry.is(font, size, runs)) {
            found
        } else {
            let shaped = shape(fonts, font, size, runs)?;
            shaped_miss = true;
            self.measure_misses += 1;
            kept.push(Measures { font, size, runs: runs.to_vec(), shaped, wraps: Vec::new(), held });
            kept.len() - 1
        };
        let entry = &mut kept[at];
        let laid = entry.held == Held::Laid;
        if !laid {
            entry.held = held;
        }
        let is_drawn = matches!(entry.held, Held::Drawn(_));
        if is_drawn && !self.drawn.contains(path) {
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
            self.by.clear();
            self.drawn.clear();
            return;
        }
        let removing: Vec<KeyPath> = self
            .by
            .range::<[Segment], _>((Bound::Included(path), Bound::Unbounded))
            .take_while(|(kept, _)| kept.segments().starts_with(path))
            .map(|(kept, _)| kept.clone())
            .collect();
        for key in removing {
            self.by.remove(&key);
            self.drawn.remove(&key);
        }
    }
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
        self.by.remove(path);
        self.drawn.remove(path);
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
    use aethereal_render::text::Colour;

    fn path(segments: &[Segment]) -> KeyPath {
        KeyPath::of(segments)
    }

    fn insert_entry(texts: &mut Texts, key: &KeyPath, held: Held) {
        texts.by.entry(key.clone()).or_default().push(Measures {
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
        assert_eq!(texts.by.get(&mixed).map(Vec::len), Some(1), "layout entry on mixed path kept, stale drawn dropped");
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
}
