use crate::easing::smooth;
use crate::{Habit, STEP_NANOS};
use aethereal_data::Plain;
use aethereal_ichor_sdf::ExpressionId;
use core::f32::consts::TAU;

/// A habit as it is being played.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Playing {
    pub habit: Habit,
    beat: Beat,
}

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
enum Beat {
    /// How far into this breath it is.
    Breath { since_nanos: u64 },
    /// How long ago the last blink began, how long after that the next does, and which that is.
    Blink { since_nanos: u64, gap_nanos: u64, count: u32 },
}

impl Playing {
    /// The habit at its beginning: breathed out, and with its eyes open.
    pub fn new(habit: Habit) -> Self {
        let beat = match habit {
            Habit::Breath { .. } => Beat::Breath { since_nanos: 0 },
            Habit::Blink { mean_nanos, shut_nanos, seed, .. } => {
                Beat::Blink { since_nanos: shut_nanos, gap_nanos: gap(mean_nanos, seed, 0), count: 0 }
            }
        };
        Self { habit, beat }
    }

    pub fn expression(&self) -> ExpressionId {
        match self.habit {
            Habit::Breath { expression, .. } | Habit::Blink { expression, .. } => expression,
        }
    }

    /// This habit gone on from where `last`, one of the same kind, was.
    pub fn resumed(self, last: &Self) -> Self {
        let beat = match (self.beat, last.beat) {
            (Beat::Breath { .. }, Beat::Breath { .. }) | (Beat::Blink { .. }, Beat::Blink { .. }) => last.beat,
            (Beat::Breath { .. }, Beat::Blink { .. }) | (Beat::Blink { .. }, Beat::Breath { .. }) => self.beat,
        };
        Self { habit: self.habit, beat }
    }

    pub fn step(&mut self) {
        match (self.habit, &mut self.beat) {
            (Habit::Breath { cycle_nanos, .. }, Beat::Breath { since_nanos }) => {
                *since_nanos = (*since_nanos + STEP_NANOS) % cycle_nanos;
            }
            (Habit::Blink { mean_nanos, seed, .. }, Beat::Blink { since_nanos, gap_nanos, count }) => {
                *since_nanos += STEP_NANOS;
                if *since_nanos >= *gap_nanos {
                    *since_nanos -= *gap_nanos;
                    *count = count.wrapping_add(1);
                    *gap_nanos = gap(mean_nanos, seed, *count);
                }
            }
            (Habit::Breath { .. }, Beat::Blink { .. }) | (Habit::Blink { .. }, Beat::Breath { .. }) => {}
        }
    }

    /// How much of its expression it plays now.
    pub fn weight(&self) -> f32 {
        match (self.habit, self.beat) {
            (Habit::Breath { cycle_nanos, depth, .. }, Beat::Breath { since_nanos }) => {
                depth * (0.5 - 0.5 * libm::cosf(TAU * part(since_nanos, cycle_nanos)))
            }
            // A third of the time to shut, a third shut, and a third to open.
            (Habit::Blink { shut_nanos, .. }, Beat::Blink { since_nanos, .. }) => {
                let through = 3.0 * part(since_nanos, shut_nanos).min(1.0);
                smooth(through.min(3.0 - through))
            }
            (Habit::Breath { .. }, Beat::Blink { .. }) | (Habit::Blink { .. }, Beat::Breath { .. }) => 0.0,
        }
    }
}

/// How long after blink `count` the next begins: from half of the mean to half as much again.
fn gap(mean_nanos: u64, seed: u32, count: u32) -> u64 {
    let mut mixed = (u64::from(seed) << 32 | u64::from(count)).wrapping_add(0x9e37_79b9_7f4a_7c15);
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mean_nanos / 2 + ((mean_nanos * (mixed >> 48)) >> 16)
}

#[expect(clippy::cast_precision_loss, reason = "a part of a time, which is drawn and not summed")]
fn part(of_nanos: u64, whole_nanos: u64) -> f32 {
    of_nanos as f32 / whole_nanos as f32
}
