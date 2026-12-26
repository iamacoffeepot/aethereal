//! Deterministic, `no_std`-compatible motion primitives (ADR-0074): easing curves, timed transitions, velocity-preserving
//! critically damped springs, stateless periodic cycles, motion policies, and alpha-safe colour interpolation.
//!
//! All math uses pure `core` arithmetic and bounded Horner polynomials so `aethereal-ui` builds cleanly on
//! `wasm32-unknown-unknown` without extra math crates or `std`-only float intrinsics.

use aethereal_render::text::Colour;
use core::f32::consts::{LN_2, TAU};

/// Maximum single step accepted by [`Spring::step`], in seconds (~30 fps floor), preventing large frame hitches from
/// amplifying integration error.
pub const MAX_SPRING_STEP_SECONDS: f32 = 0.033;

/// Maximum implicit-Euler substep used inside [`Spring::step`], in seconds (250 Hz), keeping stiff springs smooth and
/// overshoot-free.
const MAX_SPRING_SUBSTEP_SECONDS: f32 = 0.004;

/// Normalization divisor for [`Easing::EaseOutExpo`] so `sample(1.0)` lands continuously at `1.0` without a jump
/// (`1.0 - 2^-10 = 1023 / 1024`).
const EXPO_NORMALIZE: f32 = 1024.0 / 1023.0;

/// Minimum alpha below which premultiplied colour channels collapse to [`Colour::CLEAR`].
const MIN_ALPHA_EPSILON: f32 = 1e-6;

/// Monotonic easing curve mapping normalized time `t` in `0.0..=1.0` to progress in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Easing {
    /// Constant rate from start to end.
    Linear,
    /// Decelerating cubic curve: fast initial response, gentle landing.
    #[default]
    EaseOutCubic,
    /// Symmetric cubic curve: smooth acceleration and deceleration.
    EaseInOutCubic,
    /// Rapid exponential deceleration for crisp, high-responsiveness transitions.
    EaseOutExpo,
}

impl Easing {
    /// Samples this curve at normalized time `t` (clamped to `0.0..=1.0`), returning exact `0.0` at `t <= 0.0`
    /// and exact `1.0` at `t >= 1.0` (non-finite inputs settle to `1.0`).
    #[must_use]
    pub fn sample(self, t: f32) -> f32 {
        if !t.is_finite() || t >= 1.0 {
            return 1.0;
        }
        if t <= 0.0 {
            return 0.0;
        }

        let value = match self {
            Self::Linear => t,
            Self::EaseOutCubic => {
                let remaining = 1.0 - t;
                (remaining * remaining).mul_add(-remaining, 1.0)
            }
            Self::EaseInOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    let doubled = (-2.0_f32).mul_add(t, 2.0);
                    (0.5 * doubled * doubled).mul_add(-doubled, 1.0)
                }
            }
            Self::EaseOutExpo => (1.0 - pow2_neg(10.0 * t)) * EXPO_NORMALIZE,
        };

        value.clamp(0.0, 1.0)
    }
}

/// Duration-based transition curve with optional start delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    /// Active interpolation duration, in milliseconds.
    pub duration_millis: u32,
    /// Delay before interpolation begins, in milliseconds.
    pub delay_millis: u32,
    /// Easing curve applied across `duration_millis`.
    pub easing: Easing,
}

impl Transition {
    /// Instant zero-duration transition with no delay.
    #[must_use]
    pub const fn none() -> Self {
        Self { duration_millis: 0, delay_millis: 0, easing: Easing::Linear }
    }

    /// Snappy micro-interaction transition: 100 ms with [`Easing::EaseOutCubic`].
    #[must_use]
    pub const fn fast() -> Self {
        Self { duration_millis: 100, delay_millis: 0, easing: Easing::EaseOutCubic }
    }

    /// Standard surface/state transition: 160 ms with [`Easing::EaseOutCubic`].
    #[must_use]
    pub const fn normal() -> Self {
        Self { duration_millis: 160, delay_millis: 0, easing: Easing::EaseOutCubic }
    }

    /// Transition running for `duration_millis` using `easing` and zero delay.
    #[must_use]
    pub const fn ease(duration_millis: u32, easing: Easing) -> Self {
        Self { duration_millis, delay_millis: 0, easing }
    }

    /// Returns a copy of this transition with `delay_millis` prepended before interpolation begins.
    #[must_use]
    pub const fn with_delay_millis(mut self, delay_millis: u32) -> Self {
        self.delay_millis = delay_millis;
        self
    }

    /// Total time from trigger until completion, in milliseconds.
    #[must_use]
    pub const fn total_millis(self) -> u64 {
        self.delay_millis as u64 + self.duration_millis as u64
    }

    /// Whether this transition completes immediately with no duration or delay.
    #[must_use]
    pub const fn is_instant(self) -> bool {
        self.duration_millis == 0 && self.delay_millis == 0
    }

    /// Evaluates normalized progress in `0.0..=1.0` at `elapsed_millis` since trigger.
    #[must_use]
    pub fn sample(self, elapsed_millis: f32) -> f32 {
        if !elapsed_millis.is_finite() {
            return 1.0;
        }
        #[allow(clippy::cast_precision_loss, reason = "UI transition durations are milliseconds far below 2^24")]
        let delay = self.delay_millis as f32;
        if elapsed_millis < delay {
            return 0.0;
        }
        if self.duration_millis == 0 {
            return 1.0;
        }

        #[allow(clippy::cast_precision_loss, reason = "UI transition durations are milliseconds far below 2^24")]
        let duration = self.duration_millis as f32;
        let active = (elapsed_millis - delay) / duration;

        self.easing.sample(active)
    }
}

impl Default for Transition {
    fn default() -> Self {
        Self::none()
    }
}

/// Velocity-preserving damped harmonic spring integrated with unconditional implicit-Euler sub-stepping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    /// Hooke spring stiffness constant `k`.
    pub stiffness: f32,
    /// Viscous damping coefficient `c` (critically damped when `c == 2 * sqrt(k * m)`).
    pub damping: f32,
    /// Oscillator mass `m` (clamped above zero during integration).
    pub mass: f32,
}

impl Spring {
    /// Critically damped snappy spring settling visually in ~130 ms (`k = 2200`, `c = 2 * sqrt(2200)`, `m = 1`).
    #[must_use]
    pub const fn snappy() -> Self {
        Self { stiffness: 2200.0, damping: 93.808_31, mass: 1.0 }
    }

    /// Critically damped gentle spring settling visually in ~220 ms (`k = 750`, `c = 2 * sqrt(750)`, `m = 1`).
    #[must_use]
    pub const fn gentle() -> Self {
        Self { stiffness: 750.0, damping: 54.772_255, mass: 1.0 }
    }

    /// Constructs a custom spring with `stiffness`, `damping`, and `mass`.
    #[must_use]
    pub const fn new(stiffness: f32, damping: f32, mass: f32) -> Self {
        Self { stiffness, damping, mass }
    }

    /// Advances `(value, velocity)` toward `target` by `dt_seconds`, clamped to [`MAX_SPRING_STEP_SECONDS`]
    /// (`0.033` s) and sub-stepped via unconditionally stable implicit Euler so large frame hitches never explode or
    /// oscillate.
    #[must_use]
    pub fn step(self, value: f32, velocity: f32, target: f32, dt_seconds: f32) -> (f32, f32) {
        if !target.is_finite() {
            return (value, 0.0);
        }
        if !value.is_finite() || !velocity.is_finite() {
            return (target, 0.0);
        }
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return (value, velocity);
        }

        let dt = dt_seconds.min(MAX_SPRING_STEP_SECONDS);
        let mass = if self.mass.is_finite() {
            self.mass.max(1e-4)
        } else {
            1.0
        };
        let stiffness = if self.stiffness.is_finite() {
            self.stiffness.max(0.0)
        } else {
            0.0
        };
        let damping = if self.damping.is_finite() {
            self.damping.max(0.0)
        } else {
            0.0
        };

        let steps = substeps_for(dt);
        #[allow(clippy::cast_precision_loss, reason = "substep count is at most 16")]
        let h = dt / (steps as f32);
        let k_over_m = stiffness / mass;
        let c_over_m = damping / mass;
        let denom = (h * h).mul_add(k_over_m, h.mul_add(c_over_m, 1.0));

        let mut x = value;
        let mut v = velocity;
        for _ in 0..steps {
            let displacement = x - target;
            v = (h * k_over_m).mul_add(-displacement, v) / denom;
            x = h.mul_add(v, x);
        }

        (x, v)
    }
}

impl Default for Spring {
    fn default() -> Self {
        Self::snappy()
    }
}

/// Unified timing curve specification for declarative style and widget animations.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Motion {
    /// Snaps immediately to the target value with zero animation frames.
    #[default]
    Instant,
    /// Interpolates along a duration-based [`Transition`].
    Ease(Transition),
    /// Integrates continuously with a velocity-preserving [`Spring`].
    Spring(Spring),
}

impl Motion {
    /// Whether this motion curve resolves immediately without creating an in-flight track.
    #[must_use]
    pub const fn is_instant(self) -> bool {
        match self {
            Self::Instant => true,
            Self::Ease(transition) => transition.is_instant(),
            Self::Spring(_) => false,
        }
    }
}

impl From<Transition> for Motion {
    fn from(transition: Transition) -> Self {
        if transition.is_instant() {
            Self::Instant
        } else {
            Self::Ease(transition)
        }
    }
}

impl From<Spring> for Motion {
    fn from(spring: Spring) -> Self {
        Self::Spring(spring)
    }
}

/// Stateless periodic time source for continuous ambient motion (spinners, pulses, shimmer) driven directly from
/// deterministic chassis timestamps without mutable state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cycle {
    /// Full revolution period, in milliseconds.
    pub period_millis: u32,
}

impl Cycle {
    /// Creates a periodic cycle completing one revolution every `period_millis`.
    #[must_use]
    pub const fn new(period_millis: u32) -> Self {
        Self { period_millis }
    }

    /// Normalized phase in `[0.0, 1.0)` at chassis timestamp `now_nanos`.
    #[must_use]
    pub fn phase(self, now_nanos: u64) -> f32 {
        if self.period_millis == 0 {
            return 0.0;
        }
        let period_nanos = u64::from(self.period_millis) * 1_000_000;
        let remainder_nanos = now_nanos % period_nanos;
        #[allow(clippy::cast_precision_loss, reason = "f64 preserves sub-nanosecond precision for UI cycle periods")]
        let ratio = (remainder_nanos as f64) / (period_nanos as f64);
        #[allow(clippy::cast_possible_truncation, reason = "normalized phase in [0.0, 1.0)")]
        let phase = ratio as f32;
        if phase >= 1.0 || !phase.is_finite() {
            0.0
        } else {
            phase.max(0.0)
        }
    }

    /// Revolution angle in `[0.0, 2*pi)` radians at chassis timestamp `now_nanos`.
    #[must_use]
    pub fn radians(self, now_nanos: u64) -> f32 {
        self.phase(now_nanos) * TAU
    }

    /// Smooth cosine wave in `[0.0, 1.0]` at chassis timestamp `now_nanos` (`0.0` at phase `0.0`, `1.0` at
    /// phase `0.5`, returning smoothly to `0.0`).
    #[must_use]
    pub fn pulse(self, now_nanos: u64) -> f32 {
        let phase = self.phase(now_nanos);
        let wave = 0.5_f32.mul_add(-cos_turns(phase), 0.5);

        wave.clamp(0.0, 1.0)
    }
}

/// Screen-wide motion policy controlling how declarative transitions and springs execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MotionPolicy {
    /// Full motion: all colour, opacity, transform, and spring animations run normally (live window default).
    #[default]
    Full,
    /// Reduced motion: spatial transforms (`translate`, `scale`) snap immediately while colour and opacity fades
    /// remain smooth.
    Reduced,
    /// Instant motion: all tracks snap immediately to `t = 1.0` with zero in-flight frames (offscreen sandbox and
    /// deterministic verification default).
    Instant,
}

/// Premultiplied linear-light colour interpolation safe across transparent endpoints (`alpha == 0.0` never introduces
/// dark RGB fringe), clamped to `0.0..=1.0`.
#[must_use]
pub fn lerp_colour(from: Colour, to: Colour, t: f32) -> Colour {
    if !t.is_finite() || t >= 1.0 {
        return to;
    }
    if t <= 0.0 {
        return from;
    }

    let from_alpha = from.alpha.clamp(0.0, 1.0);
    let to_alpha = to.alpha.clamp(0.0, 1.0);
    let out_alpha = lerp_f32(from_alpha, to_alpha, t).clamp(0.0, 1.0);
    if out_alpha <= MIN_ALPHA_EPSILON {
        return Colour::CLEAR;
    }

    let pr = lerp_f32(from.red * from_alpha, to.red * to_alpha, t);
    let pg = lerp_f32(from.green * from_alpha, to.green * to_alpha, t);
    let pb = lerp_f32(from.blue * from_alpha, to.blue * to_alpha, t);

    Colour {
        red: (pr / out_alpha).clamp(0.0, 1.0),
        green: (pg / out_alpha).clamp(0.0, 1.0),
        blue: (pb / out_alpha).clamp(0.0, 1.0),
        alpha: out_alpha,
    }
}

/// Linear interpolation between `from` and `to` at `t`.
#[must_use]
pub fn lerp_f32(from: f32, to: f32, t: f32) -> f32 {
    (to - from).mul_add(t, from)
}

/// Computes the number of implicit-Euler substeps for `dt` seconds (at least 1, each at most
/// [`MAX_SPRING_SUBSTEP_SECONDS`]).
fn substeps_for(dt: f32) -> u32 {
    let raw = dt / MAX_SPRING_SUBSTEP_SECONDS;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "dt is bounded in (0, 0.033]")]
    let floor = raw as u32;
    #[allow(clippy::cast_precision_loss, reason = "substep count is at most 16")]
    let needs_extra = (floor as f32) < raw;
    let count = if needs_extra {
        floor + 1
    } else {
        floor
    };

    count.max(1)
}

/// Pure `core` approximation of `2^(-exponent)` for `exponent >= 0.0`, accurate to ~1e-6 on `[0, 10]`.
fn pow2_neg(exponent: f32) -> f32 {
    if exponent <= 0.0 {
        return 1.0;
    }
    if exponent >= 20.0 {
        return 0.0;
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "exponent is bounded in (0, 20)")]
    let whole = exponent as u32;
    #[allow(clippy::cast_precision_loss, reason = "whole is at most 19")]
    let frac = exponent - (whole as f32);
    let x = -frac * LN_2;

    let mut poly = x / 7.0 + 1.0;
    poly = poly.mul_add(x / 6.0, 1.0);
    poly = poly.mul_add(x / 5.0, 1.0);
    poly = poly.mul_add(x / 4.0, 1.0);
    poly = poly.mul_add(x / 3.0, 1.0);
    poly = poly.mul_add(x / 2.0, 1.0);
    poly = poly.mul_add(x, 1.0);

    #[allow(clippy::cast_precision_loss, reason = "whole is at most 19 so 1 << whole fits exactly in f32")]
    let scale = (1_u32 << whole) as f32;

    poly / scale
}

/// Pure `core` approximation of `cos(2 * pi * turns)` for `turns` in `[0.0, 1.0)`, exact at `0.0`, `0.25`,
/// `0.5`, `0.75`, accurate to ~3e-7 everywhere.
fn cos_turns(turns: f32) -> f32 {
    let folded = if turns > 0.5 {
        1.0 - turns
    } else {
        turns
    };
    let (quarter, sign) = if folded > 0.25 {
        (0.5 - folded, -1.0_f32)
    } else {
        (folded, 1.0_f32)
    };
    let x = quarter * TAU;
    let x2 = x * x;

    let mut poly = 1.0 - x2 / 90.0;
    poly = (-x2 / 56.0).mul_add(poly, 1.0);
    poly = (-x2 / 30.0).mul_add(poly, 1.0);
    poly = (-x2 / 12.0).mul_add(poly, 1.0);
    poly = (-x2 / 2.0).mul_add(poly, 1.0);

    sign * poly
}
