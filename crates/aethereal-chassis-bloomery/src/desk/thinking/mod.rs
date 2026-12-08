//! The thinking row's pulse: three dots whose ink swells and fades in one slow wave running left to right, so the row
//! reads as working at a glance while staying calm beside the thread, breathing rather than blinking.

use core::f32::consts::TAU;

#[cfg(test)]
mod tests;

/// One wave of the dots: slow enough to read as calm breathing rather than a hurried blink.
pub const PULSE_NANOS: u64 = 2_400_000_000;

/// How many dots the row holds.
pub const DOTS: u64 = 3;

/// The faintest a dot fades to.
pub const FAINTEST: f32 = 0.22;

/// The strongest a dot swells to.
pub const STRONGEST: f32 = 0.78;

/// The strength of the ink of the dot at `place`, counted from the left, at `now_nanos` on the desk's clock: each dot
/// trails the one before it by a sixth of a wave, so the swell runs left to right.
#[must_use]
pub fn strength(place: u64, now_nanos: u64) -> f32 {
    let lag = place * PULSE_NANOS / 6 % PULSE_NANOS;
    let shifted = now_nanos % PULSE_NANOS + (PULSE_NANOS - lag);
    #[allow(clippy::cast_precision_loss, reason = "a phase within one wave of a few seconds, in nanoseconds")]
    let phase = (shifted % PULSE_NANOS) as f32 / PULSE_NANOS as f32;
    let swell = 0.5f32.mul_add(-(phase * TAU).cos(), 0.5);

    (STRONGEST - FAINTEST).mul_add(swell, FAINTEST)
}
