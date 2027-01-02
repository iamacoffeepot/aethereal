//! Stereo 3-band parametric biquad equalizer using RBJ Audio EQ Cookbook coefficients (ADR-0073 §3).

use crate::mixer::{EqBand, ThreeBandEq};
use core::f32::consts::TAU;

/// Small threshold below which filter state is flushed to zero to avoid subnormal slowdowns.
const DENORMAL_THRESHOLD: f32 = 1e-20;

/// Filter topology for one biquad section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BiquadKind {
    LowShelf,
    Peaking,
    HighShelf,
}

/// Normalized Transposed Direct Form II biquad coefficients.
#[derive(Debug, Clone, Copy)]
struct Coefficients {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coefficients {
    const UNITY: Self = Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    #[allow(clippy::cast_precision_loss)]
    fn design(kind: BiquadKind, band: EqBand, sample_rate_hertz: u32) -> Self {
        let fs = sample_rate_hertz.max(8_000) as f32;
        let gain_decibels = if band.gain_decibels.is_finite() {
            band.gain_decibels.clamp(-24.0, 24.0)
        } else {
            0.0
        };
        if gain_decibels.abs() < 1e-4 {
            return Self::UNITY;
        }

        let max_cutoff = fs * 0.45;
        let cutoff_hertz = if band.cutoff_hertz.is_finite() {
            band.cutoff_hertz.clamp(20.0, max_cutoff)
        } else {
            1_000.0_f32.min(max_cutoff)
        };
        let q_factor = if band.q_factor.is_finite() {
            band.q_factor.clamp(0.1, 18.0)
        } else {
            0.707
        };

        let omega = TAU * cutoff_hertz / fs;
        let cos_omega = omega.cos();
        let sin_omega = omega.sin();
        let amp = 10.0_f32.powf(gain_decibels * 0.025);
        let alpha = sin_omega / (2.0 * q_factor);

        let (b0, b1, b2, a0, a1, a2) = match kind {
            BiquadKind::Peaking => (
                1.0 + alpha * amp,
                -2.0 * cos_omega,
                1.0 - alpha * amp,
                1.0 + alpha / amp,
                -2.0 * cos_omega,
                1.0 - alpha / amp,
            ),
            BiquadKind::LowShelf => {
                let two_sqrt_a_alpha = 2.0 * amp.sqrt() * alpha;
                let a_plus = amp + 1.0;
                let a_minus = amp - 1.0;
                (
                    amp * (a_plus - a_minus * cos_omega + two_sqrt_a_alpha),
                    2.0 * amp * (a_minus - a_plus * cos_omega),
                    amp * (a_plus - a_minus * cos_omega - two_sqrt_a_alpha),
                    a_plus + a_minus * cos_omega + two_sqrt_a_alpha,
                    -2.0 * (a_minus + a_plus * cos_omega),
                    a_plus + a_minus * cos_omega - two_sqrt_a_alpha,
                )
            }
            BiquadKind::HighShelf => {
                let two_sqrt_a_alpha = 2.0 * amp.sqrt() * alpha;
                let a_plus = amp + 1.0;
                let a_minus = amp - 1.0;
                (
                    amp * (a_plus + a_minus * cos_omega + two_sqrt_a_alpha),
                    -2.0 * amp * (a_minus + a_plus * cos_omega),
                    amp * (a_plus + a_minus * cos_omega - two_sqrt_a_alpha),
                    a_plus - a_minus * cos_omega + two_sqrt_a_alpha,
                    2.0 * (a_minus - a_plus * cos_omega),
                    a_plus - a_minus * cos_omega - two_sqrt_a_alpha,
                )
            }
        };

        if !a0.is_finite() || a0.abs() < 1e-12 {
            return Self::UNITY;
        }

        let inv_a0 = 1.0 / a0;

        Self { b0: b0 * inv_a0, b1: b1 * inv_a0, b2: b2 * inv_a0, a1: a1 * inv_a0, a2: a2 * inv_a0 }
    }
}

/// One stereo biquad filter stage.
#[derive(Debug, Clone, Copy)]
struct StereoBiquad {
    coefficients: Coefficients,
    left_z1: f32,
    left_z2: f32,
    right_z1: f32,
    right_z2: f32,
}

impl StereoBiquad {
    const fn unity() -> Self {
        Self { coefficients: Coefficients::UNITY, left_z1: 0.0, left_z2: 0.0, right_z1: 0.0, right_z2: 0.0 }
    }

    fn set_coefficients(&mut self, coefficients: Coefficients) {
        self.coefficients = coefficients;
    }

    fn reset(&mut self) {
        self.left_z1 = 0.0;
        self.left_z2 = 0.0;
        self.right_z1 = 0.0;
        self.right_z2 = 0.0;
    }

    #[inline]
    fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let c = self.coefficients;
        let out_left = c.b0 * left + self.left_z1;
        let next_left_z1 = c.b1 * left - c.a1 * out_left + self.left_z2;
        let next_left_z2 = c.b2 * left - c.a2 * out_left;
        self.left_z1 = flush_denormal(next_left_z1);
        self.left_z2 = flush_denormal(next_left_z2);

        let out_right = c.b0 * right + self.right_z1;
        let next_right_z1 = c.b1 * right - c.a1 * out_right + self.right_z2;
        let next_right_z2 = c.b2 * right - c.a2 * out_right;
        self.right_z1 = flush_denormal(next_right_z1);
        self.right_z2 = flush_denormal(next_right_z2);

        (out_left, out_right)
    }
}

/// Three-band stereo parametric equalizer (low shelf, mid peak, high shelf) with zero allocations.
#[derive(Debug, Clone, Copy)]
pub struct StereoThreeBandEq {
    sample_rate_hertz: u32,
    enabled: bool,
    low_shelf: StereoBiquad,
    mid_peak: StereoBiquad,
    high_shelf: StereoBiquad,
}

impl StereoThreeBandEq {
    /// Creates a flat (unity gain) three-band equalizer for `sample_rate_hertz`.
    #[must_use]
    pub fn new(sample_rate_hertz: u32) -> Self {
        let mut eq = Self {
            sample_rate_hertz,
            enabled: true,
            low_shelf: StereoBiquad::unity(),
            mid_peak: StereoBiquad::unity(),
            high_shelf: StereoBiquad::unity(),
        };
        eq.configure(ThreeBandEq::default());

        eq
    }

    /// Recomputes biquad coefficients for `settings` without allocating.
    pub fn configure(&mut self, settings: ThreeBandEq) {
        self.enabled = settings.enabled;
        self.low_shelf.set_coefficients(Coefficients::design(
            BiquadKind::LowShelf,
            settings.low_shelf,
            self.sample_rate_hertz,
        ));
        self.mid_peak.set_coefficients(Coefficients::design(
            BiquadKind::Peaking,
            settings.mid_peak,
            self.sample_rate_hertz,
        ));
        self.high_shelf.set_coefficients(Coefficients::design(
            BiquadKind::HighShelf,
            settings.high_shelf,
            self.sample_rate_hertz,
        ));
    }

    /// Updates the sample rate in hertz and recomputes filter coefficients for `settings`.
    pub fn set_sample_rate_hertz(&mut self, sample_rate_hertz: u32, settings: ThreeBandEq) {
        self.sample_rate_hertz = sample_rate_hertz.max(8_000);
        self.configure(settings);
    }

    /// Clears internal filter delay state.
    pub fn reset(&mut self) {
        self.low_shelf.reset();
        self.mid_peak.reset();
        self.high_shelf.reset();
    }

    /// Processes a single stereo sample pair through all three bands.
    #[inline]
    #[must_use]
    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        if !self.enabled {
            return (left, right);
        }

        let (left, right) = self.low_shelf.process_frame(left, right);
        let (left, right) = self.mid_peak.process_frame(left, right);

        self.high_shelf.process_frame(left, right)
    }
}

#[inline]
fn flush_denormal(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < DENORMAL_THRESHOLD {
        0.0
    } else {
        value
    }
}
