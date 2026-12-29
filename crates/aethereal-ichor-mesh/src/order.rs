use crate::Progress;
use crate::work::Work;
use std::collections::VecDeque;
use std::mem;

/// How many values are sorted in one call.
const RUN: usize = 1 << 12;

/// How many values are merged for each cell counted.
const MERGED_PER_CELL: usize = 64;

/// Values being put in order, each kept once.
///
/// A solid's millions of corners sorted in one call would hold a frame up for longer than all the slabs around it. So
/// short runs are sorted as they fill, and pairs of runs are then merged a little at a time.
#[derive(Debug)]
pub struct Ordering<T> {
    filling: Vec<T>,
    /// Each in order with nothing twice. The first two are being merged.
    runs: VecDeque<Vec<T>>,
    /// How far the first two have been read.
    read: [usize; 2],
    /// What they have come to so far.
    merged: Vec<T>,
}

impl<T: Copy + Ord> Ordering<T> {
    pub fn new() -> Self {
        Self { filling: Vec::new(), runs: VecDeque::new(), read: [0; 2], merged: Vec::new() }
    }

    pub fn add(&mut self, values: impl IntoIterator<Item = T>) {
        for value in values {
            self.filling.push(value);
            if self.filling.len() == RUN {
                self.end_run();
            }
        }
    }

    fn end_run(&mut self) {
        let mut run = mem::take(&mut self.filling);
        run.sort_unstable();
        run.dedup();
        self.runs.push_back(run);
    }

    /// Goes on with putting what was added in order. Nothing is added from the first call on.
    pub fn advance(&mut self, work: &mut Work) -> Progress {
        if !self.filling.is_empty() {
            self.end_run();
        }
        while self.runs.len() > 1 {
            if work.is_spent() {
                return Progress::More;
            }
            self.merge();
            work.spend(1);
        }
        Progress::Done
    }

    /// What was added, in order, once [`Ordering::advance`] is done.
    pub fn ordered(&mut self) -> Vec<T> {
        self.runs.pop_front().unwrap_or_default()
    }

    /// Merges a little more of the first two runs, and puts what they come to last when there is no more of either.
    fn merge(&mut self) {
        let (left, right) = (&self.runs[0], &self.runs[1]);
        if self.merged.is_empty() {
            // All at once: growing as it fills would copy millions of values within one slab.
            self.merged.reserve_exact(left.len() + right.len());
        }
        for _ in 0..MERGED_PER_CELL {
            let [from_left, from_right] = &mut self.read;
            let next = match (left.get(*from_left), right.get(*from_right)) {
                (Some(one), Some(other)) => *one.min(other),
                (Some(rest), None) | (None, Some(rest)) => *rest,
                (None, None) => {
                    self.runs.drain(..2);
                    self.runs.push_back(mem::take(&mut self.merged));
                    self.read = [0; 2];
                    return;
                }
            };
            // A value both have is passed over in both, so it is kept once.
            *from_left += usize::from(left.get(*from_left) == Some(&next));
            *from_right += usize::from(right.get(*from_right) == Some(&next));
            self.merged.push(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_out_in_order_and_once_however_they_are_cut() {
        // Catches a run left out or merged twice, a value both runs hold kept twice, and an end reached early: each
        // is a corner missing from a solid, or one that a search for it may not find.
        for count in [0_u64, 1, 4095, 4096, 4097, 50_000] {
            let values: Vec<u64> = (0..count).map(|value| value * 7919 % 30_011).collect();
            let mut expected = values.clone();
            expected.sort_unstable();
            expected.dedup();
            for cells in [1, 100_000] {
                let mut ordering = Ordering::new();
                ordering.add(values.iter().copied());
                while ordering.advance(&mut Work::slab(cells)) == Progress::More {}

                assert_eq!(ordering.ordered(), expected, "{count} values, {cells} cells a slab");
            }
        }
    }
}
