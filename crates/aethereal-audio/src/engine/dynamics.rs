//! Stereo master bus compressor and true-peak safety limiter with finite/NaN guard (ADR-0073 §2, §3).

use crate::engine::smoother::{decibels_to_linear, linear_to_decibels};
use crate::mixer::BusCompressor;

/// Linked stereo master bus dynamics compressor.
#[derive(Debug, Clone, Copy)]
pub struct StereoBusCompressor {
    sample_rate_hertz: u32,
    settings: BusCompressor,
    attack_coeff: f32,
    release_coeff: f32,
    makeup_linear: f32,
    envelope_linear: f32,
}

impl StereoBusCompressor {
    /// Creates a new stereo bus compressor initialized from default settings.
    #[must_use]
    pub fn new(sample_rate_hertz: u32) -> Self {
        let mut comp = Self {
            sample_rate_hertz: sample_rate_hertz.max(8_000),
            settings: BusCompressor::default(),
            attack_coeff: 0.0,
            release_coeff: 0.0,
            makeup_linear: 1.0,
            envelope_linear: 0.0,
        };
        comp.configure(BusCompressor::default());

        comp
    }

    /// Updates the sample rate in hertz and recomputes attack/release coefficients.
    pub fn set_sample_rate_hertz(&mut self, sample_rate_hertz: u32) {
        self.sample_rate_hertz = sample_rate_hertz.max(8_000);
        self.configure(self.settings);
    }

    /// Updates compressor parameters without allocating.
    pub fn configure(&mut self, settings: BusCompressor) {
        self.settings = settings;
        let attack_millis = if settings.attack_millis.is_finite() {
            settings.attack_millis.clamp(0.1, 500.0)
        } else {
            10.0
        };
        let release_millis = if settings.release_millis.is_finite() {
            settings.release_millis.clamp(5.0, 2_000.0)
        } else {
            120.0
        };
        let makeup_decibels = if settings.makeup_decibels.is_finite() {
            settings.makeup_decibels.clamp(-24.0, 24.0)
        } else {
            0.0
        };

        self.attack_coeff = time_constant_coeff(attack_millis, self.sample_rate_hertz);
        self.release_coeff = time_constant_coeff(release_millis, self.sample_rate_hertz);
        self.makeup_linear = decibels_to_linear(makeup_decibels);
    }

    /// Processes a single stereo sample pair.
    #[inline]
    #[must_use]
    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        if !self.settings.enabled {
            return (left, right);
        }

        let peak = left.abs().max(right.abs());
        let coeff = if peak > self.envelope_linear {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.envelope_linear = peak + coeff * (self.envelope_linear - peak);
        if self.envelope_linear < 1e-20 {
            self.envelope_linear = 0.0;
        }

        let threshold = if self.settings.threshold_decibels.is_finite() {
            self.settings.threshold_decibels.clamp(-60.0, 0.0)
        } else {
            -12.0
        };
        let ratio = if self.settings.ratio.is_finite() {
            self.settings.ratio.clamp(1.0, 20.0)
        } else {
            2.5
        };

        let level_decibels = linear_to_decibels(self.envelope_linear);
        let gain_linear = if level_decibels > threshold {
            let over = level_decibels - threshold;
            let reduction_decibels = over * (1.0 - 1.0 / ratio);
            decibels_to_linear(-reduction_decibels) * self.makeup_linear
        } else {
            self.makeup_linear
        };

        (left * gain_linear, right * gain_linear)
    }
}

/// Stereo safety true-peak limiter with finite/NaN guard.
///
/// Signals below the configured ceiling pass at exact unity gain (`1.0`). Signals exceeding the ceiling receive
/// instant gain reduction with smooth release plus a hard ceiling clamp, guaranteeing every output sample is finite
/// and bounded by the configured ceiling.
#[derive(Debug, Clone, Copy)]
pub struct TruePeakLimiter {
    ceiling_linear: f32,
    release_coeff: f32,
    gain_linear: f32,
}

impl TruePeakLimiter {
    /// Creates a limiter configured at `ceiling_decibels` (for example `-1.0` dBTP).
    #[must_use]
    pub fn new(sample_rate_hertz: u32, ceiling_decibels: f32) -> Self {
        let mut limiter = Self {
            ceiling_linear: 1.0,
            release_coeff: time_constant_coeff(60.0, sample_rate_hertz.max(8_000)),
            gain_linear: 1.0,
        };
        limiter.set_ceiling_decibels(ceiling_decibels);

        limiter
    }

    /// Updates the sample rate in hertz and recomputes release coefficient.
    pub fn set_sample_rate_hertz(&mut self, sample_rate_hertz: u32) {
        self.release_coeff = time_constant_coeff(60.0, sample_rate_hertz.max(8_000));
    }

    /// Updates the ceiling in decibels true peak (`-24.0..=0.0`).
    pub fn set_ceiling_decibels(&mut self, ceiling_decibels: f32) {
        let clamped = if ceiling_decibels.is_finite() {
            ceiling_decibels.clamp(-24.0, 0.0)
        } else {
            -1.0
        };
        self.ceiling_linear = decibels_to_linear(clamped).clamp(0.05, 1.0);
    }

    /// Returns the linear amplitude ceiling currently enforced.
    #[cfg(test)]
    #[must_use]
    pub const fn ceiling_linear(&self) -> f32 {
        self.ceiling_linear
    }

    /// Sanitizes non-finite inputs and enforces the configured ceiling on one stereo frame.
    #[inline]
    #[must_use]
    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let safe_left = if left.is_finite() {
            left
        } else {
            0.0
        };
        let safe_right = if right.is_finite() {
            right
        } else {
            0.0
        };
        let peak = safe_left.abs().max(safe_right.abs());

        let target_gain = if peak > self.ceiling_linear && peak > 0.0 {
            self.ceiling_linear / peak
        } else {
            1.0
        };
        if target_gain < self.gain_linear {
            self.gain_linear = target_gain;
        } else {
            self.gain_linear = target_gain + self.release_coeff * (self.gain_linear - target_gain);
        }

        let limited_left = (safe_left * self.gain_linear).clamp(-self.ceiling_linear, self.ceiling_linear);
        let limited_right = (safe_right * self.gain_linear).clamp(-self.ceiling_linear, self.ceiling_linear);

        (limited_left, limited_right)
    }
}

#[allow(clippy::cast_precision_loss)]
fn time_constant_coeff(millis: f32, sample_rate_hertz: u32) -> f32 {
    let samples = (millis * 0.001 * sample_rate_hertz as f32).max(1.0);

    (-1.0 / samples).exp()
}
