//! How much of the engine's time is the stage's.

use crate::stage::state::Clock;
use core::mem;

/// The most that steps may owe at once: what is owed runs whole in one frame, however long that takes.
const MOST_OWED_NANOS: u64 = 10_000_000_000;

impl Clock {
    /// One that goes as the engine's does.
    pub const RUNNING: Self = Self { scale: 1.0, part_nanos: 0.0, owed_nanos: 0 };

    /// What of the engine's `nanos` passes here. The part of a nanosecond left over is kept for the next, so that slow
    /// motion never falls behind.
    #[expect(clippy::cast_precision_loss, reason = "a tick's time, far below what an f64 counts")]
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "whole, never negative, and held")]
    pub fn pass(&mut self, nanos: u64) -> u64 {
        if self.scale == 1.0 {
            return nanos;
        }
        let passed = (nanos as f64).mul_add(f64::from(self.scale), self.part_nanos);
        let whole = passed.floor();
        self.part_nanos = passed - whole;

        whole as u64
    }

    /// Owes a step of `nanos`, and answers whether it may.
    pub fn owe(&mut self, nanos: u64) -> bool {
        let owed = self.owed_nanos.saturating_add(nanos);
        let is_held = owed <= MOST_OWED_NANOS;
        if is_held {
            self.owed_nanos = owed;
        }

        is_held
    }

    /// Hands over what is owed.
    pub const fn settle(&mut self) -> u64 {
        mem::replace(&mut self.owed_nanos, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_motion_loses_no_part_of_a_nanosecond() {
        // Catches a remainder that is dropped at each tick or lost as the scale changes: 0.7 of a nanosecond a frame.
        let mut clock = Clock { scale: 0.1, ..Clock::RUNNING };
        let tenth: u64 = (0..60_000).map(|_| clock.pass(16_666_667)).sum();
        assert!(tenth.abs_diff(100_000_003_490) < 200, "{tenth} of a thousand seconds");

        let mut clock = Clock { scale: 0.75, ..Clock::RUNNING };
        let first = clock.pass(1);
        clock.scale = 0.0;
        let paused = clock.pass(u64::MAX);
        clock.scale = 0.25;
        assert_eq!([first, paused, clock.pass(1)], [0, 0, 1]);
    }
}
