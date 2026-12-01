//! Bounded time-sliced sample history over [`KEPT_NANOS`] (ADR-0053): samples are grouped into fixed
//! [`SLICE_NANOS`] slices, each capped by [`Thinned`] so memory and per-figure sorting cost stay bounded regardless of
//! frame rate while staying exact up to 256 Hz.

use super::{Stamped, Thinned};
use crate::frames::{KEPT_NANOS, WINDOW_NANOS};
use aethereal_data::Plain;
use std::collections::VecDeque;

/// The duration of one retained sample slice: a quarter of a second. With [`Thinned`]'s 64-sample cap, every frame up
/// to 256 Hz is kept intact while higher rates thin evenly per slice.
pub const SLICE_NANOS: u64 = 250_000_000;

/// One [`SLICE_NANOS`] slice of retained samples: its span index, its thinned samples, and the newest sample pushed
/// into it.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
struct Slice<S> {
    span: u64,
    kept: Thinned<Stamped<S>>,
    last: Stamped<S>,
}

/// Samples kept over the last [`KEPT_NANOS`], oldest slice first, capped per [`SLICE_NANOS`] slice so memory and
/// per-figure work never grow unboundedly with the frame rate.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
pub struct History<S> {
    slices: VecDeque<Slice<S>>,
}

impl<S> Default for History<S> {
    fn default() -> Self {
        Self { slices: VecDeque::new() }
    }
}

impl<S: Copy> History<S> {
    /// Takes in the sample of the cycle at `elapsed_nanos`, and lets go of every slice whose samples are all more than
    /// [`KEPT_NANOS`] older than the newest.
    pub fn push(&mut self, elapsed_nanos: u64, sample: S) {
        let stamped = Stamped { elapsed_nanos, sample };
        let span = elapsed_nanos / SLICE_NANOS;
        match self.slices.back_mut() {
            Some(back) if span <= back.span => {
                back.kept.take(stamped);
                if elapsed_nanos >= back.last.elapsed_nanos {
                    back.last = stamped;
                }
            }
            _ => {
                self.slices.push_back(Slice { span, kept: Thinned::first(stamped), last: stamped });
            }
        }
        let newest = self.newest_nanos();
        while let Some(oldest) = self.slices.front() {
            let kept = newest.saturating_sub(oldest.last.elapsed_nanos) < KEPT_NANOS;
            if kept {
                break;
            }
            self.slices.pop_front();
        }
    }

    /// The newest sample: none while none has been taken in.
    pub fn newest(&self) -> Option<S> {
        self.slices.back().map(|slice| slice.last.sample)
    }

    /// The program's time of the newest sample: zero while none has been taken in.
    pub fn newest_nanos(&self) -> u64 {
        self.slices.back().map_or(0, |slice| slice.last.elapsed_nanos)
    }

    /// Every retained sample, oldest slice first.
    pub fn iter(&self) -> impl Iterator<Item = Stamped<S>> + '_ {
        self.slices.iter().flat_map(|slice| slice.kept.kept().iter().copied())
    }

    /// The retained samples of the last [`WINDOW_NANOS`] before the newest, from the newest back.
    pub fn window(&self) -> impl Iterator<Item = S> + '_ {
        let newest = self.newest_nanos();

        self.slices
            .iter()
            .rev()
            .flat_map(|slice| slice.kept.kept().iter().rev().copied())
            .take_while(move |stamped| newest.saturating_sub(stamped.elapsed_nanos) < WINDOW_NANOS)
            .map(|stamped| stamped.sample)
    }

    /// How many samples are retained across all slices.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.slices.iter().map(|slice| slice.kept.kept().len()).sum()
    }
}
