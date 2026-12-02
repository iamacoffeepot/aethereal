//! The page's clocks, handed to the engine: its monotonic one and the wall clock (ADR-0001).

use crate::WallClock;
use aethereal_actor::WallTime;
use aethereal_substrate::Clock;
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
extern "C" {
    /// Milliseconds since the page was opened, to a fraction: `performance.now()`.
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn performance_now() -> f64;
}

/// The page's monotonic clock, `performance.now()`, which reads zero when the page was opened. Animation frames are
/// timed on the same clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct Performance;

impl Clock for Performance {
    fn nanos(&self) -> u64 {
        // The page's clock reads milliseconds, never negative, and a u64 of nanoseconds holds centuries of them.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let nanos = (performance_now() * 1_000_000.0) as u64;

        nanos
    }
}

impl WallClock for Performance {
    /// `Date.now()`: milliseconds since the Unix epoch, whole. A wall clock set before the epoch reads as the epoch.
    fn wall_time(&self) -> WallTime {
        // The wall clock reads whole milliseconds, and a u64 of them holds far more than any date it reads.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let millis = js_sys::Date::now().max(0.0) as u64;

        WallTime::from_millis(millis)
    }
}
