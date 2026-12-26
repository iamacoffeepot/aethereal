//! Ephemeral declarative animation runtime (ADR-0074) kept inside `Screen.unkept` (`Ephemeral<Worked>`).
//!
//! Tracks paint-only and visual-transform channels keyed by `(KeyPath, AnimChannel)`. On first sight of a key path
//! without an explicit enter seed, each channel seeds directly at its target so initial mount never pops or drifts.
//! Once a track settles within [`SETTLE_EPSILON`] of its target (and velocity for springs), it snaps to the exact
//! target and is removed from the active map so idle screens incur zero per-frame work.

use crate::style::{MAX_SPRING_STEP_SECONDS, Motion, MotionPolicy, Spring, Transition, lerp_colour, lerp_f32};
use crate::tree::KeyPath;
use aethereal_actor::Time;
use aethereal_render::text::Colour;
use std::collections::BTreeMap;

/// Convergence tolerance below which an active track snaps to its exact target and is removed.
pub const SETTLE_EPSILON: f32 = 1e-3;

/// Maximum elapsed duration integrated across sub-chunks on one frame for spring tracks, in seconds.
const MAX_FRAME_SPRING_SECONDS: f32 = 1.0;

/// Minimum alpha below which premultiplied colour channels collapse to [`Colour::CLEAR`].
const MIN_ALPHA_EPSILON: f32 = 1e-6;

/// One animated paint, transform, or widget-internal scalar channel for a keyed widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnimChannel {
    /// Box background fill colour.
    Background,
    /// Uniform or hover/press override border colour.
    BorderColour,
    /// Content foreground colour (text, bar fill, SVG/image tint).
    Foreground,
    /// Node opacity multiplier (`0.0..=1.0`), cascaded multiplicatively to descendants.
    Opacity,
    /// Horizontal visual translation offset, in logical pixels.
    TranslateX,
    /// Vertical visual translation offset, in logical pixels.
    TranslateY,
    /// Uniform visual scale factor around `transform_origin`.
    Scale,
    /// Widget-internal scalar animation slot (for example toggle thumb ratio, slider knob, or tab indicator).
    Custom(u16),
}

impl AnimChannel {
    /// Whether this channel moves or scales geometry spatially (collapsed to instant under [`MotionPolicy::Reduced`]).
    #[must_use]
    pub const fn is_spatial(self) -> bool {
        matches!(self, Self::TranslateX | Self::TranslateY | Self::Scale)
    }

    /// Whether this channel is a widget-internal [`Self::Custom`] slot.
    #[must_use]
    pub const fn is_custom(self) -> bool {
        matches!(self, Self::Custom(_))
    }
}

/// Settled baseline or sampled value for an [`AnimChannel`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum TrackValue {
    Scalar(f32),
    Colour(Colour),
}

/// One in-flight animation track stored while moving toward its target.
#[derive(Debug, Clone, Copy)]
enum ActiveTrack {
    Ease { from: TrackValue, to: TrackValue, transition: Transition, start_nanos: u64 },
    SpringScalar { value: f32, velocity: f32, target: f32, spring: Spring },
    SpringColour { premul: [f32; 4], velocity: [f32; 4], target: Colour, target_premul: [f32; 4], spring: Spring },
}

impl ActiveTrack {
    /// Constructs a new scalar track starting at `from` and heading to `to` under `motion` at `now_nanos`.
    fn new_scalar(from: f32, to: f32, motion: Motion, now_nanos: u64) -> Option<Self> {
        match motion {
            Motion::Instant => None,
            Motion::Ease(transition) if transition.is_instant() => None,
            Motion::Ease(transition) => Some(Self::Ease {
                from: TrackValue::Scalar(from),
                to: TrackValue::Scalar(to),
                transition,
                start_nanos: now_nanos,
            }),
            Motion::Spring(spring) => Some(Self::SpringScalar { value: from, velocity: 0.0, target: to, spring }),
        }
    }

    /// Constructs a new colour track starting at `from` and heading to `to` under `motion` at `now_nanos`.
    fn new_colour(from: Colour, to: Colour, motion: Motion, now_nanos: u64) -> Option<Self> {
        match motion {
            Motion::Instant => None,
            Motion::Ease(transition) if transition.is_instant() => None,
            Motion::Ease(transition) => Some(Self::Ease {
                from: TrackValue::Colour(from),
                to: TrackValue::Colour(to),
                transition,
                start_nanos: now_nanos,
            }),
            Motion::Spring(spring) => Some(Self::SpringColour {
                premul: to_premul(from),
                velocity: [0.0; 4],
                target: to,
                target_premul: to_premul(to),
                spring,
            }),
        }
    }

    /// The current target value of this track.
    const fn target(&self) -> TrackValue {
        match *self {
            Self::Ease { to, .. } => to,
            Self::SpringScalar { target, .. } => TrackValue::Scalar(target),
            Self::SpringColour { target, .. } => TrackValue::Colour(target),
        }
    }

    /// Samples this track's current value at `now_nanos`.
    fn current(&self, now_nanos: u64) -> TrackValue {
        match *self {
            Self::Ease { from, to, transition, start_nanos } => {
                let elapsed_nanos = now_nanos.saturating_sub(start_nanos);
                let elapsed_millis = nanos_to_millis(elapsed_nanos);
                let u = transition.sample(elapsed_millis);
                match (from, to) {
                    (TrackValue::Scalar(start), TrackValue::Scalar(end)) => TrackValue::Scalar(lerp_f32(start, end, u)),
                    (TrackValue::Colour(start), TrackValue::Colour(end)) => {
                        TrackValue::Colour(lerp_colour(start, end, u))
                    }
                    _ => to,
                }
            }
            Self::SpringScalar { value, .. } => TrackValue::Scalar(value),
            Self::SpringColour { premul, .. } => TrackValue::Colour(from_premul(premul)),
        }
    }

    /// Retargets this track to `new_target` under `motion`, preserving velocity on springs.
    fn retarget_scalar(&mut self, new_target: f32, motion: Motion, now_nanos: u64) {
        let current = match self.current(now_nanos) {
            TrackValue::Scalar(value) => value,
            TrackValue::Colour(_) => new_target,
        };
        match (self, motion) {
            (Self::SpringScalar { target, spring: kept_spring, .. }, Motion::Spring(next_spring)) => {
                *target = new_target;
                *kept_spring = next_spring;
            }
            (slot, Motion::Spring(spring)) => {
                *slot = Self::SpringScalar { value: current, velocity: 0.0, target: new_target, spring };
            }
            (slot, Motion::Ease(transition)) => {
                *slot = Self::Ease {
                    from: TrackValue::Scalar(current),
                    to: TrackValue::Scalar(new_target),
                    transition,
                    start_nanos: now_nanos,
                };
            }
            (_, Motion::Instant) => {}
        }
    }

    /// Retargets this colour track to `new_target` under `motion`, preserving premultiplied velocity on springs.
    fn retarget_colour(&mut self, new_target: Colour, motion: Motion, now_nanos: u64) {
        let current = match self.current(now_nanos) {
            TrackValue::Colour(value) => value,
            TrackValue::Scalar(_) => new_target,
        };
        match (self, motion) {
            (Self::SpringColour { target, target_premul, spring: kept_spring, .. }, Motion::Spring(next_spring)) => {
                *target = new_target;
                *target_premul = to_premul(new_target);
                *kept_spring = next_spring;
            }
            (slot, Motion::Spring(spring)) => {
                *slot = Self::SpringColour {
                    premul: to_premul(current),
                    velocity: [0.0; 4],
                    target: new_target,
                    target_premul: to_premul(new_target),
                    spring,
                };
            }
            (slot, Motion::Ease(transition)) => {
                *slot = Self::Ease {
                    from: TrackValue::Colour(current),
                    to: TrackValue::Colour(new_target),
                    transition,
                    start_nanos: now_nanos,
                };
            }
            (_, Motion::Instant) => {}
        }
    }

    /// Advances this track by `dt_seconds` to `now_nanos`, returning `true` once settled within [`SETTLE_EPSILON`].
    fn step(&mut self, dt_seconds: f32, now_nanos: u64) -> bool {
        match self {
            Self::Ease { from, to, transition, start_nanos } => {
                let (from, to, transition, start_nanos) = (*from, *to, *transition, *start_nanos);
                let elapsed_nanos = now_nanos.saturating_sub(start_nanos);
                let total_nanos = transition.total_millis().saturating_mul(1_000_000);
                if elapsed_nanos >= total_nanos {
                    return true;
                }
                let delay_nanos = u64::from(transition.delay_millis).saturating_mul(1_000_000);
                if elapsed_nanos <= delay_nanos {
                    return false;
                }
                let elapsed_millis = nanos_to_millis(elapsed_nanos);
                let u = transition.sample(elapsed_millis);
                let current = match (from, to) {
                    (TrackValue::Scalar(start), TrackValue::Scalar(end)) => TrackValue::Scalar(lerp_f32(start, end, u)),
                    (TrackValue::Colour(start), TrackValue::Colour(end)) => {
                        TrackValue::Colour(lerp_colour(start, end, u))
                    }
                    _ => to,
                };

                value_distance(current, to) <= SETTLE_EPSILON
            }
            Self::SpringScalar { value, velocity, target, spring } => {
                let (chunks, chunk_seconds) = spring_chunks(dt_seconds);
                for _ in 0..chunks {
                    let (next_value, next_velocity) = spring.step(*value, *velocity, *target, chunk_seconds);
                    *value = next_value;
                    *velocity = next_velocity;
                }

                (*value - *target).abs() <= SETTLE_EPSILON && velocity.abs() <= SETTLE_EPSILON
            }
            Self::SpringColour { premul, velocity, target_premul, spring, .. } => {
                let (chunks, chunk_seconds) = spring_chunks(dt_seconds);
                for _ in 0..chunks {
                    for index in 0..4 {
                        let (next_value, next_velocity) =
                            spring.step(premul[index], velocity[index], target_premul[index], chunk_seconds);
                        premul[index] = next_value;
                        velocity[index] = next_velocity;
                    }
                }

                (0..4).all(|index| {
                    (premul[index] - target_premul[index]).abs() <= SETTLE_EPSILON
                        && velocity[index].abs() <= SETTLE_EPSILON
                })
            }
        }
    }
}

/// Ephemeral per-screen animator managing active tracks, settled baselines, and [`MotionPolicy`].
#[derive(Debug, Default)]
pub struct Animator {
    policy: MotionPolicy,
    last_nanos: Option<u64>,
    last_time: Time,
    baselines: BTreeMap<(KeyPath, AnimChannel), TrackValue>,
    tracks: BTreeMap<(KeyPath, AnimChannel), ActiveTrack>,
    just_settled: bool,
    just_settled_custom: Vec<KeyPath>,
}

impl Animator {
    /// Creates an empty animator initialized with `policy`.
    #[must_use]
    pub const fn with_policy(policy: MotionPolicy) -> Self {
        Self {
            policy,
            last_nanos: None,
            last_time: Time::ZERO,
            baselines: BTreeMap::new(),
            tracks: BTreeMap::new(),
            just_settled: false,
            just_settled_custom: Vec::new(),
        }
    }

    /// Active motion policy.
    #[must_use]
    pub const fn policy(&self) -> MotionPolicy {
        self.policy
    }

    /// Last chassis timestamp observed by [`Self::advance`].
    #[must_use]
    pub const fn last_time(&self) -> Time {
        self.last_time
    }

    /// Whether any track is currently in flight.
    #[must_use]
    pub fn has_active(&self) -> bool {
        !self.tracks.is_empty()
    }

    /// Whether both active tracks and settled baselines are empty (fast-path idle check).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.baselines.is_empty()
    }

    /// Number of currently active tracks.
    #[must_use]
    pub fn active_track_count(&self) -> usize {
        self.tracks.len()
    }

    /// Number of retained settled baselines (used in tests to verify unmount pruning).
    #[cfg(test)]
    #[must_use]
    pub fn baseline_count(&self) -> usize {
        self.baselines.len()
    }

    /// Whether `path` has an active or just-settled [`AnimChannel::Custom`] track requiring a redraw this frame.
    #[must_use]
    pub fn has_custom_activity(&self, path: &KeyPath) -> bool {
        if self.tracks.is_empty() && self.just_settled_custom.is_empty() {
            return false;
        }
        let active = self.tracks.keys().any(|(key, channel)| key == path && channel.is_custom());
        if active {
            return true;
        }

        self.just_settled_custom.iter().any(|settled| settled == path)
    }

    /// Sets this screen's [`MotionPolicy`], immediately snapping any tracks disallowed under the new policy and
    /// returning whether a repaint is required.
    pub fn set_policy(&mut self, policy: MotionPolicy) -> bool {
        if self.policy == policy {
            return false;
        }
        self.policy = policy;
        match policy {
            MotionPolicy::Instant => self.settle_all(),
            MotionPolicy::Reduced => {
                let before = self.tracks.len();
                self.tracks.retain(|(_, channel), _| !channel.is_spatial());
                let removed = self.tracks.len() < before;
                if removed {
                    self.just_settled = true;
                }
                removed
            }
            MotionPolicy::Full => false,
        }
    }

    /// Snaps every in-flight track immediately to its target and removes it, returning whether any track was active.
    pub fn settle_all(&mut self) -> bool {
        if self.tracks.is_empty() {
            return false;
        }
        let drained: Vec<(KeyPath, AnimChannel)> = self.tracks.keys().cloned().collect();
        self.tracks.clear();
        for (path, channel) in drained {
            if channel.is_custom() {
                self.just_settled_custom.push(path);
            }
        }
        self.just_settled = true;

        true
    }

    /// Explicitly seeds a scalar baseline for `(path, channel)` so the first mount targeting another value runs an
    /// enter animation from `value`.
    pub fn seed_scalar(&mut self, path: KeyPath, channel: AnimChannel, value: f32) {
        let key = (path, channel);
        self.tracks.remove(&key);
        self.baselines.insert(key, TrackValue::Scalar(value));
    }

    /// Explicitly seeds a colour baseline for `(path, channel)` so the first mount targeting another colour runs an
    /// enter animation from `value`.
    pub fn seed_colour(&mut self, path: KeyPath, channel: AnimChannel, value: Colour) {
        let key = (path, channel);
        self.tracks.remove(&key);
        self.baselines.insert(key, TrackValue::Colour(value));
    }

    /// Advances all in-flight tracks to chassis timestamp `now`, pruning settled tracks and returning whether this
    /// frame requires a paint pass (active tracks or tracks that just snapped on this tick).
    pub fn advance(&mut self, now: Time) -> bool {
        let now_nanos = now.nanos();
        let dt_seconds =
            self.last_nanos.map_or(0.0, |previous_nanos| nanos_to_seconds(now_nanos.saturating_sub(previous_nanos)));
        self.last_nanos = Some(now_nanos);
        self.last_time = now;

        if self.tracks.is_empty() {
            return self.just_settled;
        }

        let mut settled_keys = Vec::new();
        for (key, track) in &mut self.tracks {
            if track.step(dt_seconds, now_nanos) {
                settled_keys.push(key.clone());
            }
        }
        for key in settled_keys {
            self.tracks.remove(&key);
            if key.1.is_custom() {
                self.just_settled_custom.push(key.0);
            }
        }
        self.just_settled = true;

        true
    }

    /// Clears single-frame settle flags once a frame has finished painting.
    pub fn finish_frame(&mut self) {
        self.just_settled = false;
        self.just_settled_custom.clear();
    }

    /// Removes baselines and active tracks for any `KeyPath` no longer present in the live visible tree.
    pub fn prune(&mut self, is_live: impl Fn(&KeyPath) -> bool) {
        if self.baselines.is_empty() && self.tracks.is_empty() {
            return;
        }
        self.baselines.retain(|(path, _), _| is_live(path));
        self.tracks.retain(|(path, _), _| is_live(path));
    }

    /// Samples or starts/retargets a scalar animation channel for `path` at `now`.
    pub fn sample_scalar(
        &mut self,
        path: &KeyPath,
        channel: AnimChannel,
        target: f32,
        motion: Motion,
        now: Time,
    ) -> f32 {
        let instant = self.is_instant_for(channel, motion);
        if instant && self.tracks.is_empty() && self.baselines.is_empty() {
            return target;
        }

        let key = (path.clone(), channel);
        if instant {
            self.tracks.remove(&key);
            if motion.is_instant() {
                self.baselines.remove(&key);
            } else {
                self.baselines.insert(key, TrackValue::Scalar(target));
            }
            return target;
        }

        let now_nanos = now.nanos();
        if self.last_nanos.is_none() {
            self.last_nanos = Some(now_nanos);
            self.last_time = now;
        }
        if let Some(track) = self.tracks.get_mut(&key) {
            let changed = match track.target() {
                TrackValue::Scalar(old_target) => (old_target - target).abs() > f32::EPSILON,
                TrackValue::Colour(_) => true,
            };
            if changed {
                track.retarget_scalar(target, motion, now_nanos);
                self.baselines.insert(key.clone(), TrackValue::Scalar(target));
            }
            let sampled = track.current(now_nanos);
            return match sampled {
                TrackValue::Scalar(value) => value,
                TrackValue::Colour(_) => target,
            };
        }

        let Some(&TrackValue::Scalar(previous)) = self.baselines.get(&key) else {
            self.baselines.insert(key, TrackValue::Scalar(target));
            return target;
        };
        if (previous - target).abs() <= SETTLE_EPSILON {
            self.baselines.insert(key, TrackValue::Scalar(target));
            return target;
        }

        self.baselines.insert(key.clone(), TrackValue::Scalar(target));
        if let Some(track) = ActiveTrack::new_scalar(previous, target, motion, now_nanos) {
            let sampled = track.current(now_nanos);
            self.tracks.insert(key, track);
            return match sampled {
                TrackValue::Scalar(value) => value,
                TrackValue::Colour(_) => target,
            };
        }

        target
    }

    /// Samples or starts/retargets a colour animation channel for `path` at `now`.
    pub fn sample_colour(
        &mut self,
        path: &KeyPath,
        channel: AnimChannel,
        target: Colour,
        motion: Motion,
        now: Time,
    ) -> Colour {
        let instant = self.is_instant_for(channel, motion);
        if instant && self.tracks.is_empty() && self.baselines.is_empty() {
            return target;
        }

        let key = (path.clone(), channel);
        if instant {
            self.tracks.remove(&key);
            if motion.is_instant() {
                self.baselines.remove(&key);
            } else {
                self.baselines.insert(key, TrackValue::Colour(target));
            }
            return target;
        }

        let now_nanos = now.nanos();
        if self.last_nanos.is_none() {
            self.last_nanos = Some(now_nanos);
            self.last_time = now;
        }
        if let Some(track) = self.tracks.get_mut(&key) {
            let changed = match track.target() {
                TrackValue::Colour(old_target) => old_target != target,
                TrackValue::Scalar(_) => true,
            };
            if changed {
                track.retarget_colour(target, motion, now_nanos);
                self.baselines.insert(key.clone(), TrackValue::Colour(target));
            }
            let sampled = track.current(now_nanos);
            return match sampled {
                TrackValue::Colour(colour) => colour,
                TrackValue::Scalar(_) => target,
            };
        }

        let Some(&TrackValue::Colour(previous)) = self.baselines.get(&key) else {
            self.baselines.insert(key, TrackValue::Colour(target));
            return target;
        };
        if colour_distance(previous, target) <= SETTLE_EPSILON {
            self.baselines.insert(key, TrackValue::Colour(target));
            return target;
        }

        self.baselines.insert(key.clone(), TrackValue::Colour(target));
        if let Some(track) = ActiveTrack::new_colour(previous, target, motion, now_nanos) {
            let sampled = track.current(now_nanos);
            self.tracks.insert(key, track);
            return match sampled {
                TrackValue::Colour(colour) => colour,
                TrackValue::Scalar(_) => target,
            };
        }

        target
    }

    /// Whether `channel` with `motion` must resolve instantaneously under the current [`MotionPolicy`].
    const fn is_instant_for(&self, channel: AnimChannel, motion: Motion) -> bool {
        if motion.is_instant() {
            return true;
        }
        match self.policy {
            MotionPolicy::Full => false,
            MotionPolicy::Reduced => channel.is_spatial(),
            MotionPolicy::Instant => true,
        }
    }
}

/// Splits `dt_seconds` (clamped to [`MAX_FRAME_SPRING_SECONDS`]) into an integer count of equal chunks, each at
/// most [`MAX_SPRING_STEP_SECONDS`].
fn spring_chunks(dt_seconds: f32) -> (u32, f32) {
    let total = dt_seconds.clamp(0.0, MAX_FRAME_SPRING_SECONDS);
    if total <= 0.0 {
        return (0, 0.0);
    }
    let raw = total / MAX_SPRING_STEP_SECONDS;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "total is clamped to [0, 1.0]")]
    let floor = raw as u32;
    #[allow(clippy::cast_precision_loss, reason = "chunk count is at most 32")]
    let extra = (floor as f32) < raw;
    let chunks = if extra {
        floor + 1
    } else {
        floor
    }
    .max(1);
    #[allow(clippy::cast_precision_loss, reason = "chunk count is at most 32")]
    let chunk_seconds = total / (chunks as f32);

    (chunks, chunk_seconds)
}

/// Converts nanoseconds to milliseconds as `f32` via `f64` to preserve precision.
fn nanos_to_millis(nanos: u64) -> f32 {
    #[allow(clippy::cast_precision_loss, reason = "f64 preserves sub-millisecond elapsed duration precision")]
    let millis = (nanos as f64) / 1_000_000.0;
    #[allow(clippy::cast_possible_truncation, reason = "elapsed animation duration fits well in f32")]
    let out = millis as f32;

    out
}

/// Converts nanoseconds to seconds as `f32` via `f64`.
fn nanos_to_seconds(nanos: u64) -> f32 {
    #[allow(clippy::cast_precision_loss, reason = "f64 preserves frame dt precision")]
    let seconds = (nanos as f64) / 1_000_000_000.0;
    #[allow(clippy::cast_possible_truncation, reason = "frame dt fits well in f32")]
    let out = seconds as f32;

    out
}

/// Converts a linear-light [`Colour`] into premultiplied `[r*a, g*a, b*a, a]`.
fn to_premul(colour: Colour) -> [f32; 4] {
    let alpha = colour.alpha.clamp(0.0, 1.0);
    [
        colour.red.clamp(0.0, 1.0) * alpha,
        colour.green.clamp(0.0, 1.0) * alpha,
        colour.blue.clamp(0.0, 1.0) * alpha,
        alpha,
    ]
}

/// Reconstructs a linear-light [`Colour`] from premultiplied `[pr, pg, pb, a]`.
fn from_premul(premul: [f32; 4]) -> Colour {
    let alpha = premul[3].clamp(0.0, 1.0);
    if alpha <= MIN_ALPHA_EPSILON {
        return Colour::CLEAR;
    }

    Colour {
        red: (premul[0] / alpha).clamp(0.0, 1.0),
        green: (premul[1] / alpha).clamp(0.0, 1.0),
        blue: (premul[2] / alpha).clamp(0.0, 1.0),
        alpha,
    }
}

/// Maximum channel distance between two linear-light colours in premultiplied space.
fn colour_distance(first: Colour, second: Colour) -> f32 {
    let a = to_premul(first);
    let b = to_premul(second);
    let mut max_diff = 0.0_f32;
    for index in 0..4 {
        max_diff = max_diff.max((a[index] - b[index]).abs());
    }

    max_diff
}

/// Distance between two [`TrackValue`]s for settle checking.
fn value_distance(first: TrackValue, second: TrackValue) -> f32 {
    match (first, second) {
        (TrackValue::Scalar(a), TrackValue::Scalar(b)) => (a - b).abs(),
        (TrackValue::Colour(a), TrackValue::Colour(b)) => colour_distance(a, b),
        _ => f32::INFINITY,
    }
}
