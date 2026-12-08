//! What a screen's last layout found of each scroll ([`Window`]): its view's length, the children it built, each with
//! its place among what it holds, its key, and where it was laid along the axis, and whether it windows its items.
//! Where a scroll stands ([`Stand`]) is worked out against it in pixels and back: as the screen settles the scroll at
//! a layout, and as the wheel slides it before the next.
//!
//! The children it built are laid out from its content's start, the first one there; in what the scroll holds they
//! stand `base` further on, the place of the first built in the content's coordinates, which follows a child built in
//! both layouts by its key, and each child built in both keeps where it stood to the bit while it stands within
//! [`STILL`] of it. So a child that stays built is drawn where it was drawn as the window moves past others, and only
//! the scroll's shift moves: the window is placed afresh only on a jump, or once its base passes [`REBASE`].
//!
//! What it measured of each item of its list ([`Measures`]) it takes over from the layout before and adds to: its bar
//! is by pixel, the items it did not build at their pitches as they were last laid out, and a drag of the thumb goes to
//! the pixel at its share.
//!
//! ```text
//! stand ──> offset_of ──> pixels along the children built ──> settled: clamped at what it holds' true ends
//!       <── stand_of  <── the child the view's start is in, and how far into it, kept by its key
//! ```

use super::measures::Measures;
use crate::tree::{KeyPath, Segment};
use crate::widget::{Anchor, Axis, Keeps, Span, Stand};

/// How near its end, in pixels, a scroll stands at it: a part of a pixel, as an offset clamped to its end is its end.
const AT_END: f32 = 0.5;

/// How far from the content's origin a scroll's base may stand before its window is placed afresh at the origin: far
/// enough that it is met once in hundreds of rows, and near enough that an `f32` there counts a five-hundredth of a
/// pixel, so the few roundings that place a row built in both layouts keep it well within [`STILL`] of where it stood,
/// and a row and the shift sliding it are drawn where they should be. Past twice as far, a row is placed a part of a
/// pixel past `STILL` from where it stood on many a layout, and drawn anew.
pub const REBASE: f32 = 16_384.0;

/// How near, in pixels, where a child built in two layouts stands now is to where it stood for it to keep where it
/// stood to the bit: the window's two layouts sum its children in another order, which moves a child by a part of a
/// pixel that is not there, and would draw it anew.
const STILL: f32 = 0.01;

/// How many items a list in a scroll may hold for its scroll to build every one it has not measured, so its bar is
/// exact from its first layout: a list this short builds a few more items once, and a longer one measures its items as
/// they show.
pub const MEASURED_WHOLE: u32 = 64;

/// What a screen's last layout found of the scroll at `path`, along `axis`: how long its view is, how far what it built
/// reaches, and past its view, how many items it holds, each child it built, in order, whether it windows them, where in
/// its content's coordinates the first child built stands, and what it measured of each item.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    path: KeyPath,
    axis: Axis,
    view: f32,
    extent: f32,
    travel: f32,
    count: u32,
    items: Vec<Lined>,
    windowing: Windowing,
    base: f32,
    measures: Measures,
}

/// One child a scroll built, as its last layout laid it: its place among what the scroll holds, its key, where it
/// starts and how long it is along the scroll's axis, from the scroll's content box's start, before it slides, as its
/// window was laid out; and where it stands in what the scroll holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lined {
    pub place: u32,
    pub key: Segment,
    pub start: f32,
    pub length: f32,
    pub placed: f32,
}

/// Whether a scroll builds only the items that can show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Windowing {
    /// It holds children its markup writes, no list: it builds them all.
    Whole,
    /// It holds children its markup writes, one of which holds a list's items: it builds them all, every item of that
    /// list with them, which the list's own scroll would not.
    Wraps,
    /// It holds a list's items and built none, so it knows no item's least length: its next view builds the item it
    /// stands at.
    Unmeasured,
    /// It holds a list's items, and builds those that can show: no item is shorter than `least` pixels along its axis,
    /// the gap after it counted.
    Bounded { least: f32 },
    /// It holds a list's items and builds every one, as its items or its style fail a condition of windowing.
    Every(Failed),
}

/// The condition of windowing a scroll's list fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    /// Its items have no least length along its axis: no style's least length, and no text, gives one.
    Unbounded,
    /// Its style sets its items apart by all of them, as it spaces or wraps them, so where one stands depends on items
    /// after it.
    Distributed,
    /// Its length across its axis is sized by what it holds, so it depends on items it does not show.
    Across,
}

impl Window {
    /// What a layout found of the scroll at `path` along `axis`, its view `view` pixels long and what it built
    /// reaching `extent` from its content's start, holding `count` items, having built `items`, windowing them as
    /// `windowing` says, measuring them into `measures`: its first child built at its content's origin until it is
    /// [rebased](Self::rebase), and nothing measured until it [measures](Self::measure).
    pub fn new(
        (path, axis): (KeyPath, Axis),
        (view, extent): (f32, f32),
        (count, items): (u32, Vec<Lined>),
        windowing: Windowing,
        measures: Measures,
    ) -> Self {
        let travel = (extent - view).max(0.0);

        Self { path, axis, view, extent, travel, count, items, windowing, base: 0.0, measures }
    }

    /// The path of its scroll.
    pub const fn path(&self) -> &KeyPath {
        &self.path
    }

    /// Whether its scroll windows its items.
    pub const fn windowing(&self) -> Windowing {
        self.windowing
    }

    /// How long its view is along its axis, in pixels.
    pub const fn view(&self) -> f32 {
        self.view
    }

    /// The place in its list of the child keyed `key`, if it built it.
    pub fn place_of(&self, key: Segment) -> Option<u32> {
        self.items.iter().find(|lined| lined.key == key).map(|lined| lined.place)
    }

    /// Its axis.
    pub const fn axis(&self) -> Axis {
        self.axis
    }

    /// Where each child it built stands in what its scroll holds, along its axis from its content box's start, in
    /// order.
    pub fn placed(&self) -> impl Iterator<Item = f32> + '_ {
        self.items.iter().map(|lined| lined.placed)
    }

    /// Places its first child built where [`Self::based`] says, `was` what the layout before found, if one did, and
    /// each child after it on from there: one built in both where it stood, to the bit, while it stands within
    /// [`STILL`] of it.
    pub fn rebase(&mut self, was: Option<&Self>, stand: Stand) {
        self.base = was.map_or(0.0, |was| self.based(was, stand));
        let base = self.base;
        let olds = was.map_or(&[][..], |was| was.items.as_slice());
        let mut from = 0;
        for lined in &mut self.items {
            let now = base + lined.start;
            let found = keyed(olds, lined.key, from);
            if let Some(at) = found {
                from = at + 1;
            }
            let stood = found.map(|at| olds[at].placed);
            lined.placed = match stood {
                Some(stood) if (stood - now).abs() < STILL => stood,
                Some(_) | None => now,
            };
        }
    }

    /// How far its scroll slides what it holds, in its content's coordinates, its view starting `shown` pixels into
    /// what it built.
    pub fn slid(&self, shown: f32) -> f32 {
        self.base + shown
    }

    /// Whether its scroll, holding `count` items, builds every one to measure it: a short list, while an item of it is
    /// not measured.
    pub fn measures_whole(&self, count: u32) -> bool {
        let short = count <= MEASURED_WHOLE;
        let unmeasured = count > self.measures.len() || self.measures.unmeasured();

        short && unmeasured
    }

    /// Takes over what `was`, the layout before, measured of its items, when it measured them at the same length across
    /// and scale, and moved as its list moved under it, and measures each item it built now: its pitch, from its start
    /// to the next item's; the last item's to the end of what it built; and the last built of others, its length and
    /// what stood between the last two items built one after another.
    pub fn measure(&mut self, was: Option<&mut Self>) {
        if let Some(was) = was {
            let moved = self.items.iter().find_map(|lined| self.both(was, lined.key));
            self.measures.carry(&mut was.measures);
            if let Some((old, new)) = moved {
                self.measures.shift(i64::from(new.place) - i64::from(old.place));
            }
        }
        self.measures.resize(self.count);
        let rim = self
            .items
            .windows(2)
            .rfind(|pair| pair[1].place == pair[0].place + 1)
            .map_or(0.0, |pair| pair[1].start - pair[0].start - pair[0].length);
        for (at, lined) in self.items.iter().enumerate() {
            let next = self.items.get(at + 1).filter(|next| next.place == lined.place + 1);
            let last = lined.place + 1 == self.count;
            let pitch = match next {
                Some(next) => next.start - lined.start,
                None if last => self.extent - lined.start,
                None => lined.length + rim,
            };
            self.measures.set(lined.place, pitch);
        }
    }

    /// Whether it builds every item it holds.
    pub fn every_built(&self) -> bool {
        u32::try_from(self.items.len()).is_ok_and(|built| built == self.count)
    }

    /// The least and the most offset it can stand at, in pixels from its built content's start: its start while it
    /// built its first item, and its end while it built its last, unbounded each way past the items it built.
    fn bounds(&self) -> (f32, f32) {
        let starts = self.items.first().is_some_and(|first| first.place == 0);
        let ends = self.items.last().is_some_and(|last| last.place + 1 == self.count);
        let least = if starts {
            0.0
        } else {
            f32::NEG_INFINITY
        };
        let most = if ends {
            self.travel
        } else {
            f32::INFINITY
        };

        (least, most.max(least))
    }

    /// The offset `stand` names, in pixels from its built content's start, kept to its bounds: a scroll that keeps
    /// `keeps` and was never laid out at its end or its start.
    pub fn offset_of(&self, stand: Stand, keeps: Keeps) -> f32 {
        let (least, most) = self.bounds();
        let offset = match stand {
            Stand::Unplaced => match keeps {
                Keeps::End => self.travel,
                Keeps::Offset => 0.0,
            },
            Stand::At(anchor) => self.start_of(anchor) + anchor.into,
            Stand::Item(item) => self.start_at(item),
            Stand::Share(share) => self.shared(share),
            Stand::End { .. } => self.travel,
        };

        offset.clamp(least, most)
    }

    /// Where it stands at `offset` pixels from its built content's start, kept to its bounds: at the child its view's
    /// start is in, or, at its end, kept to it when it `keeps` its end; and how far it slides what it holds, within
    /// what it built.
    pub fn stand_of(&self, offset: f32, keeps: Keeps) -> (Stand, f32) {
        let (least, most) = self.bounds();
        let offset = offset.clamp(least, most);
        let shown = offset.clamp(0.0, self.travel);
        let before = self.items.iter().rev().find(|lined| lined.start <= offset);
        let anchor = before.or_else(|| self.items.first()).map_or(Anchor::FIRST, |lined| Anchor {
            item: lined.place,
            key: lined.key,
            into: offset - lined.start,
        });
        let ends = self.items.last().is_none_or(|last| last.place + 1 == self.count);
        let at_end = ends && offset >= self.travel - AT_END;
        let stand = match keeps {
            Keeps::End if at_end => Stand::End { start: anchor },
            Keeps::End | Keeps::Offset => Stand::At(anchor),
        };

        (stand, shown)
    }

    /// Where `stand` settles as it is laid out in it, keeping `keeps`, and how far it slides what it holds.
    pub fn settle(&self, stand: Stand, keeps: Keeps) -> (Stand, f32) {
        self.stand_of(self.offset_of(stand, keeps), keeps)
    }

    /// Where `stand` stands slid `by` pixels, keeping `keeps`, and how far it moved: none at its end that way.
    pub fn slide(&self, stand: Stand, keeps: Keeps, by: f32) -> (Stand, f32) {
        let from = self.offset_of(stand, keeps);
        let (least, most) = self.bounds();
        let to = (from + by).clamp(least, most);
        let (slid, _) = self.stand_of(to, keeps);

        (slid, to - from)
    }

    /// Where its view stands within the whole it holds, slid `shown` pixels, by pixel: of what it built when it built
    /// every item, and otherwise of each item's pitch as it was measured, the rest at the mean, its view's start the
    /// pixels before the item it is in and how far into it.
    pub fn bar(&self, shown: f32) -> Span {
        let every = self.every_built();
        let whole = if every {
            self.view + self.travel
        } else {
            self.lead() + self.measures.whole()
        };
        let sized = whole > 0.0;
        if !sized {
            return Span::WHOLE;
        }
        let before = self.items.iter().rev().find(|lined| lined.start <= shown).or_else(|| self.items.first());
        let start = match before {
            Some(lined) if !every => self.lead() + self.measures.before(lined.place) + shown - lined.start,
            Some(_) | None => shown,
        };
        let length = (self.view / whole).min(1.0);

        Span { start: (start / whole).clamp(0.0, 1.0 - length), shown: length }
    }

    /// The item a share `share` of the whole it holds ends in, and how far into it, by pixel: of each item's pitch as it
    /// was measured, the rest at the mean.
    pub fn located(&self, share: f32) -> (u32, f32) {
        let lead = self.lead();
        let pixels = share.clamp(0.0, 1.0).mul_add(lead + self.measures.whole(), -lead);

        self.measures.at(pixels)
    }

    /// Where the first item stands in what it holds: before its first child built, its padding and its margin, as its
    /// layout packs what it built from its content's start.
    fn lead(&self) -> f32 {
        self.items.first().map_or(0.0, |lined| lined.start)
    }

    /// Where its first child built stands in its content's coordinates, `was` what the layout before found, the scroll
    /// standing at `stand` before it settles: where the layout before put a child built in both, the child it stood at
    /// first, so a child that stays built stays where it was drawn; at the origin on a jump, with no child built in both,
    /// or past [`REBASE`].
    fn based(&self, was: &Self, stand: Stand) -> f32 {
        let jumped = matches!(stand, Stand::Item(_) | Stand::Share(_) | Stand::Unplaced);
        if jumped {
            return 0.0;
        }
        let anchored = match stand {
            Stand::At(anchor) | Stand::End { start: anchor } => self.both(was, anchor.key),
            Stand::Item(_) | Stand::Share(_) | Stand::Unplaced => None,
        };
        let common = anchored.or_else(|| self.items.iter().find_map(|lined| self.both(was, lined.key)));
        let Some((old, new)) = common else {
            return 0.0;
        };
        let base = was.base + old.start - new.start;
        let far = base.abs() > REBASE;
        if far {
            return 0.0;
        }

        base
    }

    /// The child keyed `key` as `was` and as this found it, when both built it.
    fn both(&self, was: &Self, key: Segment) -> Option<(Lined, Lined)> {
        let old = was.items.iter().find(|lined| lined.key == key)?;
        let new = self.items.iter().find(|lined| lined.key == key)?;

        Some((*old, *new))
    }

    /// Where the child `anchor` names starts: the one of its key, or, its key gone from what was built, the first at
    /// its place or after it.
    fn start_of(&self, anchor: Anchor) -> f32 {
        let keyed = self.items.iter().find(|lined| lined.key == anchor.key);
        keyed.map_or_else(|| self.start_at(anchor.item), |lined| lined.start)
    }

    /// Where the first child built at `place` or after it starts: past what it built when it built none there.
    fn start_at(&self, place: u32) -> f32 {
        let found = self.items.iter().find(|lined| lined.place >= place);

        found.map_or(self.travel + self.view, |lined| lined.start)
    }

    /// Where a share `share` of what it holds ends, by pixel: of what it built when it built every item, and otherwise
    /// at the item [`Self::located`] finds, as far into it.
    fn shared(&self, share: f32) -> f32 {
        let every = self.every_built();
        if every {
            return share * (self.view + self.travel);
        }
        let (item, into) = self.located(share);

        self.start_at(item) + into
    }
}

/// The place among `items` of the one keyed `key`, looked for from `from` on and then before it: the children two
/// layouts built in order, so the next child built in both is looked for where the last was found, and found at once.
fn keyed(items: &[Lined], key: Segment, from: usize) -> Option<usize> {
    let from = from.min(items.len());
    let (before, after) = items.split_at(from);
    let on = after.iter().position(|lined| lined.key == key).map(|at| from + at);

    on.or_else(|| before.iter().position(|lined| lined.key == key))
}

/// `count` items, as a length is counted.
pub fn items(count: u32) -> f32 {
    // A list's items are far fewer than an f32 counts exactly.
    #[allow(clippy::cast_precision_loss)]
    let items = count as f32;

    items
}
