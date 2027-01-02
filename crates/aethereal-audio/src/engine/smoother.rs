//! Linear parameter smoother and decibel conversion helpers (ADR-0073 §2).

/// Decibel floor below which linear gain is snapped to exact zero.
pub const SILENCE_DECIBELS_FLOOR: f32 = -90.0;

/// Minimum dBFS value reported by telemetry meters for silent signals.
pub const METER_DECIBELS_FLOOR: f32 = -120.0;

/// Converts a decibel gain into a linear amplitude multiplier.
///
/// Values at or below [`SILENCE_DECIBELS_FLOOR`] or non-finite inputs map to exact `0.0`.
#[must_use]
pub fn decibels_to_linear(decibels: f32) -> f32 {
    if !decibels.is_finite() || decibels <= SILENCE_DECIBELS_FLOOR {
        return 0.0;
    }

    10.0_f32.powf(decibels * 0.05)
}

/// Converts a non-negative linear amplitude into decibels full scale (dBFS).
///
/// Signals at or below `1e-6` or non-finite inputs clamp to [`METER_DECIBELS_FLOOR`].
#[must_use]
pub fn linear_to_decibels(linear: f32) -> f32 {
    if !linear.is_finite() || linear <= 1e-6 {
        return METER_DECIBELS_FLOOR;
    }

    (20.0 * linear.log10()).max(METER_DECIBELS_FLOOR)
}

/// Computes the frame count corresponding to `millis` at `sample_rate_hertz`.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
pub fn millis_to_frames(millis: f32, sample_rate_hertz: u32) -> u32 {
    if !millis.is_finite() || millis <= 0.0 {
        return 0;
    }

    let frames = (millis * 0.001 * sample_rate_hertz as f32).round();

    frames.clamp(0.0, u32::MAX as f32) as u32
}

/// De-clicked linear parameter ramp preventing zipper noise during live mixer changes.
#[derive(Debug, Clone, Copy)]
pub struct SmoothedValue {
    current: f32,
    target: f32,
    step_per_frame: f32,
    remaining_frames: u32,
}

impl SmoothedValue {
    /// Creates a smoother initialized at `initial` with no active ramp.
    #[must_use]
    pub const fn new(initial: f32) -> Self {
        Self { current: initial, target: initial, step_per_frame: 0.0, remaining_frames: 0 }
    }

    /// Sets a new target value, ramping linearly over `ramp_frames`.
    #[allow(clippy::cast_precision_loss)]
    pub fn set_target(&mut self, target: f32, ramp_frames: u32) {
        let safe_target = if target.is_finite() {
            target
        } else {
            self.current
        };
        if ramp_frames == 0 || (safe_target - self.current).abs() <= f32::EPSILON {
            self.current = safe_target;
            self.target = safe_target;
            self.step_per_frame = 0.0;
            self.remaining_frames = 0;
            return;
        }

        self.target = safe_target;
        self.step_per_frame = (safe_target - self.current) / ramp_frames as f32;
        self.remaining_frames = ramp_frames;
    }

    /// Advances by one sample frame and returns the smoothed value.
    #[must_use]
    pub fn next_frame(&mut self) -> f32 {
        if self.remaining_frames == 0 {
            return self.current;
        }

        self.remaining_frames -= 1;
        if self.remaining_frames == 0 {
            self.current = self.target;
        } else {
            self.current += self.step_per_frame;
        }

        self.current
    }

    /// Whether a parameter ramp is currently in progress.
    #[must_use]
    pub const fn is_ramping(&self) -> bool {
        self.remaining_frames > 0
    }

    /// Current smoothed value without advancing the ramp.
    #[must_use]
    pub const fn current(&self) -> f32 {
        self.current
    }

    /// Immediately jumps to `value` without ramping.
    pub fn snap(&mut self, value: f32) {
        let safe = if value.is_finite() {
            value
        } else {
            0.0
        };
        self.current = safe;
        self.target = safe;
        self.step_per_frame = 0.0;
        self.remaining_frames = 0;
    }
}
