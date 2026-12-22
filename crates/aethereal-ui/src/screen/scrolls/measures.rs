//! What a scroll has measured of each item of its list ([`Measures`]), so its bar is by pixel though it builds only the
//! items that can show (ADR-0056: Lists and conditions are settings): each item's pitch, its length and what stands
//! between it and the next, as the last layout that built it laid it out, by its place in the list. An item not yet
//! measured counts the mean of those that are, so the whole's length is exact once every item has been built, and
//! moves smoothly toward it before.
//!
//! The pitches are kept with two Fenwick trees over the places, of the measured pitches and of how many are measured,
//! so the length before any place and the whole's are found in `O(log count)`, and a layout records the items it built
//! in `O(built × log count)`: a frame stays bounded by the items that can show. What it measured holds while the
//! scroll's length across its axis and the UI scale hold; past either, every item is measured anew.
//!
//! ```text
//! layout ──> each item built: its pitch, set at its place ──> before(place), whole(): measured, the rest at the mean
//! bar <── (lead + before(item) + into) / whole        drag ──> share × whole ──> at(pixels): the item and into it
//! ```

use core::{iter, mem};

/// How near, in pixels, the length across a scroll's axis, and how near the UI scale, stay to those its items were
/// measured at for their pitches to hold: a part of a pixel, as a layout that changes neither lays out the same.
const SAME: f32 = 0.01;

/// What a scroll has measured of each item of its list, laid out `across` pixels across its axis at `scale`.
#[derive(Debug, Clone, PartialEq)]
pub struct Measures {
    across: f32,
    scale: f32,
    pitches: Vec<Pitch>,
    sums: Vec<f64>,
    counts: Vec<u32>,
}

/// What a scroll knows of one item's pitch along its axis.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pitch {
    /// It was never laid out at the scroll's length across and scale, or the list moved under it.
    Unmeasured,
    /// The last layout that built it laid it out this long, with what stands between it and the next item.
    Measured(f32),
}

impl Pitch {
    /// What it adds to the measured lengths, and to how many are measured.
    fn counted(self) -> (f64, u32) {
        match self {
            Self::Unmeasured => (0.0, 0),
            Self::Measured(length) => (f64::from(length), 1),
        }
    }
}

impl Measures {
    /// Nothing measured yet, of a scroll laid out `across` pixels across its axis at `scale`.
    pub const fn new(across: f32, scale: f32) -> Self {
        Self { across, scale, pitches: Vec::new(), sums: Vec::new(), counts: Vec::new() }
    }

    /// Takes over what `was` measured, when it measured at the length across and the scale these measure at: `was`
    /// keeps what these held.
    pub fn carry(&mut self, was: &mut Self) {
        let across = (self.across - was.across).abs() < SAME;
        let scale = (self.scale - was.scale).abs() < SAME;
        if across && scale {
            mem::swap(&mut self.pitches, &mut was.pitches);
            mem::swap(&mut self.sums, &mut was.sums);
            mem::swap(&mut self.counts, &mut was.counts);
        }
    }

    /// How many items it keeps a pitch for.
    pub fn len(&self) -> u32 {
        u32::try_from(self.pitches.len()).unwrap_or(u32::MAX)
    }

    /// Keeps a pitch for each of `count` items: those past its last unmeasured, those past `count` dropped.
    pub fn resize(&mut self, count: u32) {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        let same = count == self.pitches.len();
        if same {
            return;
        }
        self.pitches.resize(count, Pitch::Unmeasured);
        self.rebuild();
    }

    /// Moves each pitch `by` places on, as items were added before them, the places it opens at the list's start
    /// unmeasured, or back, as items before them were dropped, those it moves past dropped with them.
    pub fn shift(&mut self, by: i64) {
        let moved = usize::try_from(by.unsigned_abs()).unwrap_or(usize::MAX);
        let none = moved == 0;
        if none {
            return;
        }
        let on = by > 0;
        if on {
            self.pitches.splice(0..0, iter::repeat_n(Pitch::Unmeasured, moved));
        } else {
            self.pitches.drain(..moved.min(self.pitches.len()));
        }
        self.rebuild();
    }

    /// Notes that the item at `place` is `pitch` pixels long, with what stands between it and the next: nothing past
    /// the items it keeps a pitch for.
    pub fn set(&mut self, place: u32, pitch: f32) {
        let Some(at) = usize::try_from(place).ok().filter(|at| *at < self.pitches.len()) else {
            return;
        };
        let (old, newly) = self.pitches[at].counted();
        let pitch = pitch.max(0.0);
        self.pitches[at] = Pitch::Measured(pitch);
        let (sum, newly) = (f64::from(pitch) - old, 1 - newly);
        let mut node = at + 1;
        while node <= self.pitches.len() {
            self.sums[node - 1] += sum;
            self.counts[node - 1] += newly;
            node += lowest(node);
        }
    }

    /// The places of a list of `count` items it holds no measured pitch for: each it keeps unmeasured, and each past
    /// those it keeps.
    pub fn unmeasured_places(&self, count: u32) -> impl Iterator<Item = u32> + '_ {
        (0..count).filter(|place| {
            let pitch = usize::try_from(*place).ok().and_then(|at| self.pitches.get(at));

            !matches!(pitch, Some(Pitch::Measured(_)))
        })
    }

    /// Whether an item it keeps a pitch for is not yet measured.
    pub fn unmeasured(&self) -> bool {
        let (_, measured) = self.prefix(self.pitches.len());

        measured < self.len()
    }

    /// The pixels the items before `place` take, along the scroll's axis: each measured as it was, the rest at the
    /// mean.
    pub fn before(&self, place: u32) -> f32 {
        let place = usize::try_from(place).unwrap_or(usize::MAX).min(self.pitches.len());
        let (sum, measured) = self.prefix(place);
        let unmeasured = u32::try_from(place).unwrap_or(u32::MAX).saturating_sub(measured);
        let before = f64::from(unmeasured).mul_add(self.mean(), sum);

        // A pixel length, which an f32 holds as a layout does.
        #[allow(clippy::cast_possible_truncation)]
        let before = before as f32;

        before
    }

    /// The pixels every item takes, along the scroll's axis.
    pub fn whole(&self) -> f32 {
        self.before(self.len())
    }

    /// Whether at least one item has a positive measured pitch.
    pub fn has_measured(&self) -> bool {
        self.mean() > 0.0
    }

    /// Read-only estimate of pixels before `place` when the list currently has `count` items (which may have grown or
    /// shrunk since the last layout resized `self`).
    pub fn estimate_before(&self, place: u32, count: u32) -> f32 {
        let clamped = place.min(count);
        let len = self.len();
        if clamped <= len {
            return self.before(clamped);
        }
        let extra = clamped - len;
        let sum = f64::from(extra).mul_add(self.mean(), f64::from(self.whole()));

        #[allow(clippy::cast_possible_truncation)]
        let estimated = sum as f32;

        estimated
    }

    /// Read-only estimate of the total pixels across `count` items.
    pub fn estimate_whole(&self, count: u32) -> f32 {
        self.estimate_before(count, count)
    }

    /// Read-only lookup of the item at `pixels` along a list of `count` items.
    pub fn estimate_at(&self, pixels: f32, count: u32) -> (u32, f32) {
        if count == 0 {
            return (0, 0.0);
        }
        let pixels = pixels.max(0.0);
        let (mut low, mut high) = (0_u32, count - 1);
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            if self.estimate_before(middle, count) <= pixels {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        let pitch = self.estimate_before(low + 1, count) - self.estimate_before(low, count);
        let into = (pixels - self.estimate_before(low, count)).clamp(0.0, pitch.max(0.0));

        (low, into)
    }

    /// The item `pixels` along the items stands in, and how far into it: the first at or before them, the last past
    /// them.
    pub fn at(&self, pixels: f32) -> (u32, f32) {
        let empty = self.pitches.is_empty();
        if empty {
            return (0, 0.0);
        }
        let pixels = pixels.max(0.0);
        let (mut low, mut high) = (0, self.len() - 1);
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            let reached = self.before(middle) <= pixels;
            if reached {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        let pitch = self.before(low + 1) - self.before(low);
        let into = (pixels - self.before(low)).clamp(0.0, pitch.max(0.0));

        (low, into)
    }

    /// The mean of the measured pitches, which each item not yet measured counts: none while none is.
    fn mean(&self) -> f64 {
        let (sum, measured) = self.prefix(self.pitches.len());
        let none = measured == 0;
        if none {
            return 0.0;
        }

        sum / f64::from(measured)
    }

    /// The sum of the measured pitches of the first `end` places, and how many of them are measured.
    fn prefix(&self, end: usize) -> (f64, u32) {
        let (mut sum, mut count) = (0.0, 0_u32);
        let mut node = end.min(self.pitches.len());
        while node > 0 {
            sum += self.sums[node - 1];
            count = count.saturating_add(self.counts[node - 1]);
            node -= lowest(node);
        }

        (sum, count)
    }

    /// Builds both trees afresh from the pitches, in `O(count)`.
    fn rebuild(&mut self) {
        let len = self.pitches.len();
        let (sums, counts): (Vec<f64>, Vec<u32>) = self.pitches.iter().map(|pitch| pitch.counted()).unzip();
        self.sums = sums;
        self.counts = counts;
        for node in 1..=len {
            let parent = node + lowest(node);
            if parent <= len {
                self.sums[parent - 1] += self.sums[node - 1];
                self.counts[parent - 1] = self.counts[parent - 1].saturating_add(self.counts[node - 1]);
            }
        }
    }
}

/// The lowest set bit of a node of a Fenwick tree, counted from one: how many places it sums.
const fn lowest(node: usize) -> usize {
    node & node.wrapping_neg()
}
