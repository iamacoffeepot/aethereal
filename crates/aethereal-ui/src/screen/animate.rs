//! Ephemeral declarative animation runtime (ADR-0074) kept inside `Screen.unkept` (`Ephemeral<Worked>`).
//!
//! Stores all standard channels (`Background`, `BorderColour`, `Foreground`, `Opacity`, `TranslateX`, `TranslateY`,
//! `Scale`) inline inside a single `ByPath<NodeAnim>` hash map alongside optional widget-internal `Custom(u16)` slots.
//! Hot-path lookups borrow `&KeyPath` directly (zero `KeyPath::clone()` per frame), `advance` steps only nodes with
//! active tracks in `O(active_nodes)`, and unmount pruning uses generation stamps in place without allocating a live-set
//! `HashSet`.

use crate::style::{Cycle, MAX_SPRING_STEP_SECONDS, Motion, MotionPolicy, Spring, Transition, lerp_colour, lerp_f32};
use crate::tree::{ByPath, KeyPath};
use aethereal_actor::Time;
use aethereal_render::text::Colour;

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

/// Target values for all seven standard style animation channels of one node, batched for a single map lookup.
#[derive(Debug, Clone, Copy)]
pub struct NodeTargets {
    pub background: Colour,
    pub border_colour: Option<Colour>,
    pub foreground: Colour,
    pub opacity: f32,
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale: f32,
}

/// Sampled values for all seven standard style animation channels plus widget-custom activity state for one node.
#[derive(Debug, Clone, Copy)]
pub struct SampledNode {
    pub background: Colour,
    pub border_colour: Option<Colour>,
    pub foreground: Colour,
    pub opacity: f32,
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale: f32,
    pub custom_animating: bool,
}

impl SampledNode {
    /// Pass-through sampled values directly from `targets` with `custom_animating`.
    const fn from_targets(targets: NodeTargets, custom_animating: bool) -> Self {
        Self {
            background: targets.background,
            border_colour: targets.border_colour,
            foreground: targets.foreground,
            opacity: targets.opacity,
            translate_x: targets.translate_x,
            translate_y: targets.translate_y,
            scale: targets.scale,
            custom_animating,
        }
    }
}

/// One in-flight scalar track.
#[derive(Debug, Clone, Copy)]
enum ScalarTrack {
    Ease { from: f32, to: f32, transition: Transition, start_nanos: u64 },
    Spring { value: f32, velocity: f32, target: f32, spring: Spring },
}

impl ScalarTrack {
    fn new(from: f32, to: f32, motion: Motion, now_nanos: u64) -> Option<Self> {
        match motion {
            Motion::Instant => None,
            Motion::Ease(transition) if transition.is_instant() => None,
            Motion::Ease(transition) => Some(Self::Ease { from, to, transition, start_nanos: now_nanos }),
            Motion::Spring(spring) => Some(Self::Spring { value: from, velocity: 0.0, target: to, spring }),
        }
    }

    const fn target(&self) -> f32 {
        match *self {
            Self::Ease { to, .. } => to,
            Self::Spring { target, .. } => target,
        }
    }

    fn current(&self, now_nanos: u64) -> f32 {
        match *self {
            Self::Ease { from, to, transition, start_nanos } => {
                let elapsed_millis = nanos_to_millis(now_nanos.saturating_sub(start_nanos));
                lerp_f32(from, to, transition.sample(elapsed_millis))
            }
            Self::Spring { value, .. } => value,
        }
    }

    fn retarget(&mut self, new_target: f32, motion: Motion, now_nanos: u64) {
        let current = self.current(now_nanos);
        match (self, motion) {
            (Self::Spring { target, spring: kept_spring, .. }, Motion::Spring(next_spring)) => {
                *target = new_target;
                *kept_spring = next_spring;
            }
            (slot, Motion::Spring(spring)) => {
                *slot = Self::Spring { value: current, velocity: 0.0, target: new_target, spring };
            }
            (slot, Motion::Ease(transition)) => {
                *slot = Self::Ease { from: current, to: new_target, transition, start_nanos: now_nanos };
            }
            (_, Motion::Instant) => {}
        }
    }

    fn step(&mut self, chunks: u32, chunk_seconds: f32, now_nanos: u64) -> bool {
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
                let u = transition.sample(nanos_to_millis(elapsed_nanos));
                (lerp_f32(from, to, u) - to).abs() <= SETTLE_EPSILON
            }
            Self::Spring { value, velocity, target, spring } => {
                for _ in 0..chunks {
                    let (next_value, next_velocity) = spring.step(*value, *velocity, *target, chunk_seconds);
                    *value = next_value;
                    *velocity = next_velocity;
                }

                (*value - *target).abs() <= SETTLE_EPSILON && velocity.abs() <= SETTLE_EPSILON
            }
        }
    }
}

/// One in-flight colour track.
#[derive(Debug, Clone, Copy)]
enum ColourTrack {
    Ease { from: Colour, to: Colour, transition: Transition, start_nanos: u64 },
    Spring { premul: [f32; 4], velocity: [f32; 4], target: Colour, target_premul: [f32; 4], spring: Spring },
}

impl ColourTrack {
    fn new(from: Colour, to: Colour, motion: Motion, now_nanos: u64) -> Option<Self> {
        match motion {
            Motion::Instant => None,
            Motion::Ease(transition) if transition.is_instant() => None,
            Motion::Ease(transition) => Some(Self::Ease { from, to, transition, start_nanos: now_nanos }),
            Motion::Spring(spring) => Some(Self::Spring {
                premul: to_premul(from),
                velocity: [0.0; 4],
                target: to,
                target_premul: to_premul(to),
                spring,
            }),
        }
    }

    const fn target(&self) -> Colour {
        match *self {
            Self::Ease { to, .. } | Self::Spring { target: to, .. } => to,
        }
    }

    fn current(&self, now_nanos: u64) -> Colour {
        match *self {
            Self::Ease { from, to, transition, start_nanos } => {
                let elapsed_millis = nanos_to_millis(now_nanos.saturating_sub(start_nanos));
                lerp_colour(from, to, transition.sample(elapsed_millis))
            }
            Self::Spring { premul, .. } => from_premul(premul),
        }
    }

    fn retarget(&mut self, new_target: Colour, motion: Motion, now_nanos: u64) {
        let current = self.current(now_nanos);
        match (self, motion) {
            (Self::Spring { target, target_premul, spring: kept_spring, .. }, Motion::Spring(next_spring)) => {
                *target = new_target;
                *target_premul = to_premul(new_target);
                *kept_spring = next_spring;
            }
            (slot, Motion::Spring(spring)) => {
                *slot = Self::Spring {
                    premul: to_premul(current),
                    velocity: [0.0; 4],
                    target: new_target,
                    target_premul: to_premul(new_target),
                    spring,
                };
            }
            (slot, Motion::Ease(transition)) => {
                *slot = Self::Ease { from: current, to: new_target, transition, start_nanos: now_nanos };
            }
            (_, Motion::Instant) => {}
        }
    }

    fn step(&mut self, chunks: u32, chunk_seconds: f32, now_nanos: u64) -> bool {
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
                let u = transition.sample(nanos_to_millis(elapsed_nanos));
                colour_distance(lerp_colour(from, to, u), to) <= SETTLE_EPSILON
            }
            Self::Spring { premul, velocity, target_premul, spring, .. } => {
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

/// Inline baseline + optional active track for one scalar channel.
#[derive(Debug, Clone, Copy, Default)]
struct ScalarSlot {
    baseline: Option<f32>,
    active: Option<ScalarTrack>,
}

impl ScalarSlot {
    /// Samples or starts/retargets this slot, returning `(sampled_value, active_delta)` where `active_delta` is
    /// `-1`, `0`, or `+1`.
    fn sample(&mut self, target: f32, motion: Motion, instant: bool, now_nanos: u64) -> (f32, isize) {
        if instant {
            let removed = isize::from(self.active.take().is_some());
            if motion.is_instant() {
                self.baseline = None;
            } else {
                self.baseline = Some(target);
            }
            return (target, -removed);
        }

        if let Some(track) = &mut self.active {
            if (track.target() - target).abs() > f32::EPSILON {
                track.retarget(target, motion, now_nanos);
                self.baseline = Some(target);
            }
            return (track.current(now_nanos), 0);
        }

        let Some(previous) = self.baseline else {
            self.baseline = Some(target);
            return (target, 0);
        };
        if (previous - target).abs() <= SETTLE_EPSILON {
            self.baseline = Some(target);
            return (target, 0);
        }

        self.baseline = Some(target);
        if let Some(track) = ScalarTrack::new(previous, target, motion, now_nanos) {
            let current = track.current(now_nanos);
            self.active = Some(track);
            return (current, 1);
        }

        (target, 0)
    }

    fn step(&mut self, chunks: u32, chunk_seconds: f32, now_nanos: u64) -> bool {
        let Some(track) = &mut self.active else {
            return false;
        };
        if track.step(chunks, chunk_seconds, now_nanos) {
            self.active = None;
            return true;
        }

        false
    }

    fn clear_active(&mut self) -> bool {
        self.active.take().is_some()
    }
}

/// Inline baseline + optional active track for one colour channel.
#[derive(Debug, Clone, Copy, Default)]
struct ColourSlot {
    baseline: Option<Colour>,
    active: Option<ColourTrack>,
}

impl ColourSlot {
    /// Samples or starts/retargets this slot, returning `(sampled_colour, active_delta)` where `active_delta` is
    /// `-1`, `0`, or `+1`.
    fn sample(&mut self, target: Colour, motion: Motion, instant: bool, now_nanos: u64) -> (Colour, isize) {
        if instant {
            let removed = isize::from(self.active.take().is_some());
            if motion.is_instant() {
                self.baseline = None;
            } else {
                self.baseline = Some(target);
            }
            return (target, -removed);
        }

        if let Some(track) = &mut self.active {
            if track.target() != target {
                track.retarget(target, motion, now_nanos);
                self.baseline = Some(target);
            }
            return (track.current(now_nanos), 0);
        }

        let Some(previous) = self.baseline else {
            self.baseline = Some(target);
            return (target, 0);
        };
        if colour_distance(previous, target) <= SETTLE_EPSILON {
            self.baseline = Some(target);
            return (target, 0);
        }

        self.baseline = Some(target);
        if let Some(track) = ColourTrack::new(previous, target, motion, now_nanos) {
            let current = track.current(now_nanos);
            self.active = Some(track);
            return (current, 1);
        }

        (target, 0)
    }

    fn step(&mut self, chunks: u32, chunk_seconds: f32, now_nanos: u64) -> bool {
        let Some(track) = &mut self.active else {
            return false;
        };
        if track.step(chunks, chunk_seconds, now_nanos) {
            self.active = None;
            return true;
        }

        false
    }

    fn clear_active(&mut self) -> bool {
        self.active.take().is_some()
    }
}

/// Lifecycle state of a continuous periodic cycle on one keyed widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CycleState {
    #[default]
    Idle,
    /// Cycle was active on a previous frame, awaiting touch during the current layout pass.
    PendingSweep,
    /// Cycle was requested during the current frame.
    Touched,
}

impl CycleState {
    const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// One widget-internal custom scalar animation slot with the layout generation in which it was last touched.
#[derive(Debug)]
struct CustomSlot {
    id: u16,
    slot: ScalarSlot,
    touched_generation: u64,
}

/// All animation channels, baselines, and generation metadata for a single keyed widget.
#[derive(Debug)]
struct NodeAnim {
    background: ColourSlot,
    border_colour: ColourSlot,
    foreground: ColourSlot,
    opacity: ScalarSlot,
    translate_x: ScalarSlot,
    translate_y: ScalarSlot,
    scale: ScalarSlot,
    custom: Vec<CustomSlot>,
    active_tracks: usize,
    active_custom: usize,
    just_settled_custom: bool,
    cycle: CycleState,
    activity_nanos: Option<u64>,
    activity_dirty: bool,
    seen_generation: u64,
    flat_index: usize,
}

impl Default for NodeAnim {
    fn default() -> Self {
        Self {
            background: ColourSlot::default(),
            border_colour: ColourSlot::default(),
            foreground: ColourSlot::default(),
            opacity: ScalarSlot::default(),
            translate_x: ScalarSlot::default(),
            translate_y: ScalarSlot::default(),
            scale: ScalarSlot::default(),
            custom: Vec::new(),
            active_tracks: 0,
            active_custom: 0,
            just_settled_custom: false,
            cycle: CycleState::Idle,
            activity_nanos: None,
            activity_dirty: false,
            seen_generation: 0,
            flat_index: usize::MAX,
        }
    }
}

impl NodeAnim {
    fn has_any_baseline(&self) -> bool {
        self.background.baseline.is_some()
            || self.border_colour.baseline.is_some()
            || self.foreground.baseline.is_some()
            || self.opacity.baseline.is_some()
            || self.translate_x.baseline.is_some()
            || self.translate_y.baseline.is_some()
            || self.scale.baseline.is_some()
            || self.custom.iter().any(|entry| entry.slot.baseline.is_some())
    }

    fn is_empty(&self) -> bool {
        self.active_tracks == 0 && !self.just_settled_custom && !self.cycle.is_active() && !self.has_any_baseline()
    }

    #[cfg(test)]
    fn baseline_count(&self) -> usize {
        usize::from(self.background.baseline.is_some())
            + usize::from(self.border_colour.baseline.is_some())
            + usize::from(self.foreground.baseline.is_some())
            + usize::from(self.opacity.baseline.is_some())
            + usize::from(self.translate_x.baseline.is_some())
            + usize::from(self.translate_y.baseline.is_some())
            + usize::from(self.scale.baseline.is_some())
            + self.custom.iter().filter(|entry| entry.slot.baseline.is_some()).count()
    }

    fn custom_slot_mut(&mut self, id: u16, generation: u64) -> &mut ScalarSlot {
        if let Some(index) = self.custom.iter().position(|entry| entry.id == id) {
            self.custom[index].touched_generation = generation;
            return &mut self.custom[index].slot;
        }
        self.custom.push(CustomSlot { id, slot: ScalarSlot::default(), touched_generation: generation });
        let last = self.custom.len() - 1;

        &mut self.custom[last].slot
    }

    fn clear_standard_channels(&mut self) -> usize {
        let mut removed = 0_usize;
        removed += usize::from(self.background.clear_active());
        removed += usize::from(self.border_colour.clear_active());
        removed += usize::from(self.foreground.clear_active());
        removed += usize::from(self.opacity.clear_active());
        removed += usize::from(self.translate_x.clear_active());
        removed += usize::from(self.translate_y.clear_active());
        removed += usize::from(self.scale.clear_active());
        self.background.baseline = None;
        self.border_colour.baseline = None;
        self.foreground.baseline = None;
        self.opacity.baseline = None;
        self.translate_x.baseline = None;
        self.translate_y.baseline = None;
        self.scale.baseline = None;
        self.active_tracks = self.active_tracks.saturating_sub(removed);

        removed
    }

    fn clear_spatial_active(&mut self) -> usize {
        let removed = usize::from(self.translate_x.clear_active())
            + usize::from(self.translate_y.clear_active())
            + usize::from(self.scale.clear_active());
        self.active_tracks = self.active_tracks.saturating_sub(removed);

        removed
    }

    fn settle_all(&mut self) -> (usize, usize) {
        let removed_total = self.active_tracks;
        let removed_custom = self.active_custom;
        let _ = self.background.clear_active();
        let _ = self.border_colour.clear_active();
        let _ = self.foreground.clear_active();
        let _ = self.opacity.clear_active();
        let _ = self.translate_x.clear_active();
        let _ = self.translate_y.clear_active();
        let _ = self.scale.clear_active();
        for entry in &mut self.custom {
            let _ = entry.slot.clear_active();
        }
        self.active_tracks = 0;
        self.active_custom = 0;
        if removed_custom > 0 {
            self.just_settled_custom = true;
        }

        (removed_total, removed_custom)
    }

    fn step_active(&mut self, chunks: u32, chunk_seconds: f32, now_nanos: u64) -> (usize, usize) {
        let mut settled_total = 0_usize;
        settled_total += usize::from(self.background.step(chunks, chunk_seconds, now_nanos));
        settled_total += usize::from(self.border_colour.step(chunks, chunk_seconds, now_nanos));
        settled_total += usize::from(self.foreground.step(chunks, chunk_seconds, now_nanos));
        settled_total += usize::from(self.opacity.step(chunks, chunk_seconds, now_nanos));
        settled_total += usize::from(self.translate_x.step(chunks, chunk_seconds, now_nanos));
        settled_total += usize::from(self.translate_y.step(chunks, chunk_seconds, now_nanos));
        settled_total += usize::from(self.scale.step(chunks, chunk_seconds, now_nanos));

        let mut settled_custom = 0_usize;
        for entry in &mut self.custom {
            if entry.slot.step(chunks, chunk_seconds, now_nanos) {
                settled_custom += 1;
            }
        }
        settled_total += settled_custom;
        self.active_tracks = self.active_tracks.saturating_sub(settled_total);
        self.active_custom = self.active_custom.saturating_sub(settled_custom);
        if settled_custom > 0 {
            self.just_settled_custom = true;
        }

        (settled_total, settled_custom)
    }
}

/// Ephemeral per-screen animator managing active tracks, settled baselines, and [`MotionPolicy`].
#[derive(Debug, Default)]
pub struct Animator {
    policy: MotionPolicy,
    last_nanos: Option<u64>,
    last_time: Time,
    nodes: ByPath<NodeAnim>,
    active_paths: Vec<KeyPath>,
    cycling_paths: Vec<KeyPath>,
    active_track_count: usize,
    active_custom_count: usize,
    settled_custom_paths: Vec<KeyPath>,
    dirty_indices: Vec<usize>,
    dirty_unmapped: bool,
    just_settled: bool,
    generation: u64,
    shape_generation: u64,
}

impl Animator {
    /// Creates an empty animator initialized with `policy`.
    #[must_use]
    pub fn with_policy(policy: MotionPolicy) -> Self {
        Self { policy, ..Self::default() }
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

    /// Whether any track or continuous periodic cycle is currently active.
    #[must_use]
    pub const fn has_active(&self) -> bool {
        self.active_track_count > 0 || !self.cycling_paths.is_empty()
    }

    /// Whether no node tracks or baselines are retained (fast-path idle check).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Number of currently active tracks.
    #[must_use]
    pub const fn active_track_count(&self) -> usize {
        self.active_track_count
    }

    /// Number of retained settled baselines (used in tests to verify unmount pruning).
    #[cfg(test)]
    #[must_use]
    pub fn baseline_count(&self) -> usize {
        self.nodes.values().map(NodeAnim::baseline_count).sum()
    }

    /// Advances the internal layout generation counter at the start of a layout walk for zero-allocation pruning, and
    /// resets per-frame cycle touch flags so widgets that stopped cycling are swept at pass end.
    pub fn begin_layout_pass(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for path in &self.cycling_paths {
            if let Some(node) = self.nodes.get_mut(path) {
                node.cycle = CycleState::PendingSweep;
            }
        }
    }

    /// Removes one [`AnimChannel::Custom`] slot `id` from `path` (e.g. a closed popup's scrim opacity), dropping the
    /// `NodeAnim` entry when no other channels remain.
    pub fn clear_custom_slot(&mut self, path: &KeyPath, id: u16) {
        if self.nodes.is_empty() {
            return;
        }
        let Some(node) = self.nodes.get_mut(path) else {
            return;
        };
        let Some(index) = node.custom.iter().position(|entry| entry.id == id) else {
            return;
        };
        let was_active = node.active_tracks > 0;
        let removed = node.custom.swap_remove(index);
        if removed.slot.active.is_some() {
            node.active_tracks = node.active_tracks.saturating_sub(1);
            node.active_custom = node.active_custom.saturating_sub(1);
            self.active_track_count = self.active_track_count.saturating_sub(1);
            self.active_custom_count = self.active_custom_count.saturating_sub(1);
        }
        if node.custom.is_empty() {
            node.just_settled_custom = false;
        }
        let is_active = node.active_tracks > 0;
        if node.is_empty() {
            self.nodes.remove(path);
        }
        if was_active && !is_active {
            self.active_paths.retain(|active| active != path);
        }
    }

    /// Sweeps any [`AnimChannel::Custom`] slots on `path` that were not touched during the current layout pass (after
    /// `widget.draw` ran for `path`), dropping the `NodeAnim` entry when no channels or cycles remain so reused
    /// static paths never leak animation state.
    pub fn sweep_untouched_custom(&mut self, path: &KeyPath) {
        if self.nodes.is_empty() {
            return;
        }
        let Some(node) = self.nodes.get_mut(path) else {
            return;
        };
        if node.custom.is_empty() {
            return;
        }
        let generation = self.generation;
        let was_active = node.active_tracks > 0;
        let mut removed_active = 0_usize;
        node.custom.retain(|entry| {
            if entry.touched_generation == generation {
                return true;
            }
            if entry.slot.active.is_some() {
                removed_active += 1;
            }
            false
        });
        if removed_active > 0 {
            node.active_tracks = node.active_tracks.saturating_sub(removed_active);
            node.active_custom = node.active_custom.saturating_sub(removed_active);
            self.active_track_count = self.active_track_count.saturating_sub(removed_active);
            self.active_custom_count = self.active_custom_count.saturating_sub(removed_active);
        }
        if node.custom.is_empty() {
            node.just_settled_custom = false;
        }
        let is_active = node.active_tracks > 0;
        if node.is_empty() {
            self.nodes.remove(path);
        }
        if was_active && !is_active {
            self.active_paths.retain(|active| active != path);
        }
    }

    /// Drops continuous cycles for any widget that did not request a cycle during the completed layout pass.
    pub fn sweep_cycles(&mut self) {
        if self.cycling_paths.is_empty() {
            return;
        }
        let nodes = &mut self.nodes;
        self.cycling_paths.retain(|path| {
            let Some(node) = nodes.get_mut(path) else {
                return false;
            };
            if node.cycle == CycleState::Touched {
                return true;
            }
            node.cycle = CycleState::Idle;
            node.activity_nanos = None;
            node.activity_dirty = false;
            if node.is_empty() {
                nodes.remove(path);
            }

            false
        });
    }

    /// Records the `Shape` generation matching all stamped `flat_index` entries after a full layout pass.
    pub const fn set_shape_generation(&mut self, generation: u64) {
        self.shape_generation = generation;
    }

    /// The `Shape` generation matching this animator's stamped `flat_index` entries.
    #[must_use]
    pub const fn shape_generation(&self) -> u64 {
        self.shape_generation
    }

    /// Sorted, deduplicated flat indices of all nodes stepped (or settled) during the latest [`Self::advance`], or
    /// `None` when any stepped node lacks a valid flat index or nothing is dirty.
    #[must_use]
    pub fn dirty_indices(&self) -> Option<&[usize]> {
        if self.dirty_unmapped || self.dirty_indices.is_empty() {
            return None;
        }

        Some(self.dirty_indices.as_slice())
    }

    /// Whether `path` has an active or just-settled [`AnimChannel::Custom`] track or active periodic cycle requiring
    /// a redraw this frame.
    #[must_use]
    pub fn has_custom_activity(&self, path: &KeyPath) -> bool {
        if self.active_custom_count == 0 && self.settled_custom_paths.is_empty() && self.cycling_paths.is_empty() {
            return false;
        }

        self.nodes
            .get(path)
            .is_some_and(|node| node.active_custom > 0 || node.just_settled_custom || node.cycle.is_active())
    }

    /// Sets this screen's [`MotionPolicy`], immediately snapping any tracks disallowed under the new policy and
    /// returning whether a repaint is required.
    pub fn set_policy(&mut self, policy: MotionPolicy) -> bool {
        if self.policy == policy {
            return false;
        }
        self.policy = policy;
        match policy {
            MotionPolicy::Instant => {
                let settled = self.settle_all();
                let cleared = self.clear_cycles();

                settled || cleared
            }
            MotionPolicy::Reduced => {
                let mut removed_any = false;
                let mut active_removed = 0_usize;
                let nodes = &mut self.nodes;
                self.active_paths.retain(|path| {
                    let Some(node) = nodes.get_mut(path) else {
                        return false;
                    };
                    let cleared = node.clear_spatial_active();
                    if cleared > 0 {
                        removed_any = true;
                        active_removed += cleared;
                    }
                    node.active_tracks > 0
                });
                self.active_track_count = self.active_track_count.saturating_sub(active_removed);
                if removed_any {
                    self.just_settled = true;
                }
                let cleared_cycles = self.clear_cycles();

                removed_any || cleared_cycles
            }
            MotionPolicy::Full => true,
        }
    }

    /// Snaps every in-flight track immediately to its target and removes it, returning whether any track was active.
    pub fn settle_all(&mut self) -> bool {
        if self.active_track_count == 0 {
            return false;
        }
        for path in self.active_paths.drain(..) {
            if let Some(node) = self.nodes.get_mut(&path) {
                let (_, settled_custom) = node.settle_all();
                if settled_custom > 0 {
                    self.settled_custom_paths.push(path);
                }
            }
        }
        self.active_track_count = 0;
        self.active_custom_count = 0;
        self.just_settled = true;

        true
    }

    /// Stops every continuous periodic cycle and marks affected nodes for one final static repaint.
    fn clear_cycles(&mut self) -> bool {
        if self.cycling_paths.is_empty() {
            return false;
        }
        for path in self.cycling_paths.drain(..) {
            if let Some(node) = self.nodes.get_mut(&path) {
                node.cycle = CycleState::Idle;
                node.activity_nanos = None;
                node.activity_dirty = false;
                node.just_settled_custom = true;
                self.settled_custom_paths.push(path);
            }
        }
        self.just_settled = true;

        true
    }

    /// Explicitly seeds a scalar baseline for `(path, channel)` so the first mount targeting another value runs an
    /// enter animation from `value`.
    pub fn seed_scalar(&mut self, path: KeyPath, channel: AnimChannel, value: f32) {
        let generation = self.generation;
        let became_inactive = if let Some(node) = self.nodes.get_mut(&path) {
            let slot = match channel {
                AnimChannel::Opacity => &mut node.opacity,
                AnimChannel::TranslateX => &mut node.translate_x,
                AnimChannel::TranslateY => &mut node.translate_y,
                AnimChannel::Scale => &mut node.scale,
                AnimChannel::Custom(id) => node.custom_slot_mut(id, generation),
                AnimChannel::Background | AnimChannel::BorderColour | AnimChannel::Foreground => return,
            };
            let was_active = slot.clear_active();
            slot.baseline = Some(value);
            if was_active {
                node.active_tracks = node.active_tracks.saturating_sub(1);
                self.active_track_count = self.active_track_count.saturating_sub(1);
                if channel.is_custom() {
                    node.active_custom = node.active_custom.saturating_sub(1);
                    self.active_custom_count = self.active_custom_count.saturating_sub(1);
                }
                node.active_tracks == 0
            } else {
                false
            }
        } else {
            let mut fresh = NodeAnim { seen_generation: generation, ..NodeAnim::default() };
            match channel {
                AnimChannel::Opacity => fresh.opacity.baseline = Some(value),
                AnimChannel::TranslateX => fresh.translate_x.baseline = Some(value),
                AnimChannel::TranslateY => fresh.translate_y.baseline = Some(value),
                AnimChannel::Scale => fresh.scale.baseline = Some(value),
                AnimChannel::Custom(id) => fresh.custom_slot_mut(id, generation).baseline = Some(value),
                AnimChannel::Background | AnimChannel::BorderColour | AnimChannel::Foreground => return,
            }
            self.nodes.insert(path, fresh);
            return;
        };
        if became_inactive {
            self.active_paths.retain(|active| active != &path);
        }
    }

    /// Explicitly seeds a colour baseline for `(path, channel)` so the first mount targeting another colour runs an
    /// enter animation from `value`.
    pub fn seed_colour(&mut self, path: KeyPath, channel: AnimChannel, value: Colour) {
        let generation = self.generation;
        let became_inactive = if let Some(node) = self.nodes.get_mut(&path) {
            let slot = match channel {
                AnimChannel::Background => &mut node.background,
                AnimChannel::BorderColour => &mut node.border_colour,
                AnimChannel::Foreground => &mut node.foreground,
                AnimChannel::Opacity
                | AnimChannel::TranslateX
                | AnimChannel::TranslateY
                | AnimChannel::Scale
                | AnimChannel::Custom(_) => return,
            };
            let was_active = slot.clear_active();
            slot.baseline = Some(value);
            if was_active {
                node.active_tracks = node.active_tracks.saturating_sub(1);
                self.active_track_count = self.active_track_count.saturating_sub(1);
                node.active_tracks == 0
            } else {
                false
            }
        } else {
            let mut fresh = NodeAnim { seen_generation: generation, ..NodeAnim::default() };
            match channel {
                AnimChannel::Background => fresh.background.baseline = Some(value),
                AnimChannel::BorderColour => fresh.border_colour.baseline = Some(value),
                AnimChannel::Foreground => fresh.foreground.baseline = Some(value),
                AnimChannel::Opacity
                | AnimChannel::TranslateX
                | AnimChannel::TranslateY
                | AnimChannel::Scale
                | AnimChannel::Custom(_) => return,
            }
            self.nodes.insert(path, fresh);
            return;
        };
        if became_inactive {
            self.active_paths.retain(|active| active != &path);
        }
    }

    /// Advances all in-flight tracks to chassis timestamp `now` in `O(active_nodes)`, pruning settled tracks and
    /// returning whether this frame requires a paint pass (active tracks or tracks that just snapped on this tick).
    pub fn advance(&mut self, now: Time) -> bool {
        let now_nanos = now.nanos();
        let dt_seconds =
            self.last_nanos.map_or(0.0, |previous_nanos| nanos_to_seconds(now_nanos.saturating_sub(previous_nanos)));
        self.last_nanos = Some(now_nanos);
        self.last_time = now;

        let had_external_settle = self.just_settled;
        self.dirty_indices.clear();
        self.dirty_unmapped = had_external_settle;
        if self.active_paths.is_empty() && self.cycling_paths.is_empty() {
            return had_external_settle;
        }

        let (chunks, chunk_seconds) = spring_chunks(dt_seconds);
        let mut total_settled = 0_usize;
        let mut custom_settled = 0_usize;
        let nodes = &mut self.nodes;
        let settled_custom_paths = &mut self.settled_custom_paths;
        let dirty_indices = &mut self.dirty_indices;
        let mut dirty_unmapped = false;
        self.active_paths.retain(|path| {
            let Some(node) = nodes.get_mut(path) else {
                dirty_unmapped = true;
                return false;
            };
            if node.flat_index == usize::MAX {
                dirty_unmapped = true;
            } else {
                dirty_indices.push(node.flat_index);
            }
            let (settled, custom) = node.step_active(chunks, chunk_seconds, now_nanos);
            total_settled += settled;
            custom_settled += custom;
            if custom > 0 {
                settled_custom_paths.push(path.clone());
            }
            node.active_tracks > 0
        });
        for path in &self.cycling_paths {
            let Some(node) = nodes.get(path) else {
                dirty_unmapped = true;
                continue;
            };
            if node.flat_index == usize::MAX {
                dirty_unmapped = true;
            } else {
                dirty_indices.push(node.flat_index);
            }
        }
        dirty_indices.sort_unstable();
        dirty_indices.dedup();
        self.dirty_unmapped = dirty_unmapped || had_external_settle;
        self.active_track_count = self.active_track_count.saturating_sub(total_settled);
        self.active_custom_count = self.active_custom_count.saturating_sub(custom_settled);
        self.just_settled = true;

        true
    }

    /// Clears single-frame settle flags once a frame has finished painting.
    pub fn finish_frame(&mut self) {
        self.just_settled = false;
        self.dirty_indices.clear();
        self.dirty_unmapped = false;
        for path in self.settled_custom_paths.drain(..) {
            if let Some(node) = self.nodes.get_mut(&path) {
                node.just_settled_custom = false;
            }
        }
    }

    /// Removes all nodes not stamped during the current layout pass without allocating a live-path set.
    pub fn prune_unseen(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let generation = self.generation;
        let mut dropped_tracks = 0_usize;
        let mut dropped_custom = 0_usize;
        self.nodes.retain(|_, node| {
            let keep = node.seen_generation == generation;
            if !keep {
                dropped_tracks += node.active_tracks;
                dropped_custom += node.active_custom;
            }
            keep
        });
        if dropped_tracks > 0 {
            self.active_track_count = self.active_track_count.saturating_sub(dropped_tracks);
            self.active_custom_count = self.active_custom_count.saturating_sub(dropped_custom);
            let nodes = &self.nodes;
            self.active_paths.retain(|path| nodes.contains_key(path));
        }
        if !self.cycling_paths.is_empty() {
            let nodes = &self.nodes;
            self.cycling_paths.retain(|path| nodes.contains_key(path));
        }
    }

    /// Batched single-lookup sampler for all seven standard style channels of `path` at `now`.
    ///
    /// Performs zero `KeyPath::clone()` allocations for already-known nodes and at most one borrowed hash probe
    /// (zero probes when `self.nodes.is_empty()`) for static `Motion::Instant` nodes.
    pub fn sample_node(
        &mut self,
        path: &KeyPath,
        flat_index: usize,
        targets: NodeTargets,
        motion: Motion,
        now: Time,
    ) -> SampledNode {
        let generation = self.generation;
        if motion.is_instant() {
            if self.nodes.is_empty() {
                return SampledNode::from_targets(targets, false);
            }
            let Some(node) = self.nodes.get_mut(path) else {
                return SampledNode::from_targets(targets, false);
            };
            node.seen_generation = generation;
            node.flat_index = flat_index;
            let removed = node.clear_standard_channels();
            let custom_animating = node.active_custom > 0 || node.just_settled_custom || node.cycle.is_active();
            let empty = node.is_empty();
            let became_inactive = removed > 0 && node.active_tracks == 0;
            if removed > 0 {
                self.active_track_count = self.active_track_count.saturating_sub(removed);
            }
            if empty {
                self.nodes.remove(path);
            }
            if became_inactive {
                self.active_paths.retain(|active| active != path);
            }

            return SampledNode::from_targets(targets, custom_animating);
        }

        let now_nanos = now.nanos();
        if self.last_nanos.is_none() {
            self.last_nanos = Some(now_nanos);
            self.last_time = now;
        }
        let non_spatial_instant = matches!(self.policy, MotionPolicy::Instant);
        let spatial_instant = matches!(self.policy, MotionPolicy::Instant | MotionPolicy::Reduced);

        let (sampled, delta, was_active, is_active) = if let Some(node) = self.nodes.get_mut(path) {
            node.flat_index = flat_index;
            sample_node_slots(node, targets, motion, (non_spatial_instant, spatial_instant), generation, now_nanos)
        } else {
            let mut fresh = NodeAnim { seen_generation: generation, flat_index, ..NodeAnim::default() };
            let outcome = sample_node_slots(
                &mut fresh,
                targets,
                motion,
                (non_spatial_instant, spatial_instant),
                generation,
                now_nanos,
            );
            self.nodes.insert(path.clone(), fresh);
            outcome
        };
        apply_delta(&mut self.active_track_count, delta);
        if !was_active && is_active {
            self.active_paths.push(path.clone());
        } else if was_active && !is_active {
            self.active_paths.retain(|active| active != path);
        }

        sampled
    }

    /// Requests continuous per-frame ticks for `path` (at `flat_index`) driven by `cycle` under
    /// [`MotionPolicy::Full`], returning `Some(phase)` in `0.0..1.0` once `hold_nanos` have elapsed since the node's
    /// most recent activity (or `None` during the hold window, or under `Reduced`/`Instant` with zero ticks).
    pub fn sample_cycle_at(
        &mut self,
        path: &KeyPath,
        flat_index: usize,
        cycle: Cycle,
        hold_nanos: u64,
        now: Time,
    ) -> Option<f32> {
        if !matches!(self.policy, MotionPolicy::Full) {
            return None;
        }
        let now_nanos = now.nanos();
        if self.last_nanos.is_none() {
            self.last_nanos = Some(now_nanos);
            self.last_time = now;
        }
        let generation = self.generation;
        let (was_cycling, origin_nanos) = if let Some(node) = self.nodes.get_mut(path) {
            node.seen_generation = generation;
            node.flat_index = flat_index;
            let was_cycling = node.cycle.is_active();
            node.cycle = CycleState::Touched;
            let origin = if hold_nanos > 0 {
                if node.activity_dirty || node.activity_nanos.is_none() {
                    node.activity_nanos = Some(now_nanos);
                    node.activity_dirty = false;
                }
                node.activity_nanos.unwrap_or(now_nanos)
            } else {
                0
            };
            (was_cycling, origin)
        } else {
            let origin = if hold_nanos > 0 {
                now_nanos
            } else {
                0
            };
            let fresh = NodeAnim {
                seen_generation: generation,
                flat_index,
                cycle: CycleState::Touched,
                activity_nanos: (hold_nanos > 0).then_some(now_nanos),
                activity_dirty: false,
                ..NodeAnim::default()
            };
            self.nodes.insert(path.clone(), fresh);
            (false, origin)
        };
        if !was_cycling {
            self.cycling_paths.push(path.clone());
        }
        if hold_nanos > 0 {
            let elapsed = now_nanos.saturating_sub(origin_nanos);
            if elapsed < hold_nanos {
                return None;
            }

            return Some(cycle.phase(elapsed - hold_nanos));
        }

        Some(cycle.phase(now_nanos))
    }

    /// Marks user input activity on `path` so any hold-gated periodic cycle resets its solid hold window on the next
    /// paint pass without allocating for untracked widgets.
    pub fn note_activity(&mut self, path: &KeyPath) {
        if let Some(node) = self.nodes.get_mut(path) {
            node.activity_dirty = true;
        }
    }

    /// Samples or starts/retargets a widget-internal [`AnimChannel::Custom`] slot while stamping `flat_index` for
    /// targeted animation repaints.
    pub fn sample_custom_at(
        &mut self,
        path: &KeyPath,
        flat_index: usize,
        slot: u16,
        target: f32,
        motion: Motion,
        now: Time,
    ) -> f32 {
        let value = self.sample_scalar(path, AnimChannel::Custom(slot), target, motion, now);
        if let Some(node) = self.nodes.get_mut(path) {
            node.flat_index = flat_index;
        }

        value
    }

    /// Samples or starts/retargets a single scalar animation channel (including [`AnimChannel::Custom`]) for `path`
    /// at `now`.
    pub fn sample_scalar(
        &mut self,
        path: &KeyPath,
        channel: AnimChannel,
        target: f32,
        motion: Motion,
        now: Time,
    ) -> f32 {
        let instant = self.is_instant_for(channel, motion);
        if instant && self.nodes.is_empty() {
            return target;
        }
        let now_nanos = now.nanos();
        if self.last_nanos.is_none() {
            self.last_nanos = Some(now_nanos);
            self.last_time = now;
        }
        let generation = self.generation;
        let outcome = if let Some(node) = self.nodes.get_mut(path) {
            Some(sample_scalar_in_node(node, channel, target, motion, instant, generation, now_nanos))
        } else if instant {
            None
        } else {
            let mut fresh = NodeAnim { seen_generation: generation, ..NodeAnim::default() };
            let out = sample_scalar_in_node(&mut fresh, channel, target, motion, instant, generation, now_nanos);
            if !out.empty {
                self.nodes.insert(path.clone(), fresh);
            }
            Some(out)
        };
        let Some(out) = outcome else {
            return target;
        };
        if channel.is_custom() {
            apply_delta(&mut self.active_custom_count, out.delta);
        }
        apply_delta(&mut self.active_track_count, out.delta);
        if out.empty {
            self.nodes.remove(path);
        }
        if !out.was_active && out.is_active {
            self.active_paths.push(path.clone());
        } else if out.was_active && !out.is_active {
            self.active_paths.retain(|active| active != path);
        }

        out.value
    }

    /// Samples or starts/retargets a single colour animation channel for `path` at `now`.
    pub fn sample_colour(
        &mut self,
        path: &KeyPath,
        channel: AnimChannel,
        target: Colour,
        motion: Motion,
        now: Time,
    ) -> Colour {
        let instant = self.is_instant_for(channel, motion);
        if instant && self.nodes.is_empty() {
            return target;
        }
        let now_nanos = now.nanos();
        if self.last_nanos.is_none() {
            self.last_nanos = Some(now_nanos);
            self.last_time = now;
        }
        let generation = self.generation;
        let outcome = if let Some(node) = self.nodes.get_mut(path) {
            Some(sample_colour_in_node(node, channel, target, motion, instant, generation, now_nanos))
        } else if instant {
            None
        } else {
            let mut fresh = NodeAnim { seen_generation: generation, ..NodeAnim::default() };
            let out = sample_colour_in_node(&mut fresh, channel, target, motion, instant, generation, now_nanos);
            if !out.empty {
                self.nodes.insert(path.clone(), fresh);
            }
            Some(out)
        };
        let Some(out) = outcome else {
            return target;
        };
        apply_delta(&mut self.active_track_count, out.delta);
        if out.empty {
            self.nodes.remove(path);
        }
        if !out.was_active && out.is_active {
            self.active_paths.push(path.clone());
        } else if out.was_active && !out.is_active {
            self.active_paths.retain(|active| active != path);
        }

        out.value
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

/// Result of sampling one scalar or colour slot inside a `NodeAnim`.
struct SlotOutcome<T> {
    value: T,
    delta: isize,
    was_active: bool,
    is_active: bool,
    empty: bool,
}

/// Samples all seven standard style slots of `node` in place, returning `(sampled, active_delta, was_active, is_active)`.
fn sample_node_slots(
    node: &mut NodeAnim,
    targets: NodeTargets,
    motion: Motion,
    (non_spatial_instant, spatial_instant): (bool, bool),
    generation: u64,
    now_nanos: u64,
) -> (SampledNode, isize, bool, bool) {
    node.seen_generation = generation;
    let was_active = node.active_tracks > 0;
    let mut delta = 0_isize;

    let (background, background_delta) =
        node.background.sample(targets.background, motion, non_spatial_instant, now_nanos);
    delta += background_delta;
    let border_colour = if let Some(target_border) = targets.border_colour {
        let (sampled, border_delta) = node.border_colour.sample(target_border, motion, non_spatial_instant, now_nanos);
        delta += border_delta;
        Some(sampled)
    } else {
        if node.border_colour.clear_active() {
            delta -= 1;
        }
        node.border_colour.baseline = None;
        None
    };
    let (foreground, text_delta) = node.foreground.sample(targets.foreground, motion, non_spatial_instant, now_nanos);
    delta += text_delta;
    let (opacity, alpha_delta) = node.opacity.sample(targets.opacity, motion, non_spatial_instant, now_nanos);
    delta += alpha_delta;
    let (translate_x, horizontal_delta) =
        node.translate_x.sample(targets.translate_x, motion, spatial_instant, now_nanos);
    delta += horizontal_delta;
    let (translate_y, vertical_delta) =
        node.translate_y.sample(targets.translate_y, motion, spatial_instant, now_nanos);
    delta += vertical_delta;
    let (scale, zoom_delta) = node.scale.sample(targets.scale, motion, spatial_instant, now_nanos);
    delta += zoom_delta;

    let custom_animating = node.active_custom > 0 || node.just_settled_custom || node.cycle.is_active();
    apply_delta(&mut node.active_tracks, delta);
    let is_active = node.active_tracks > 0;
    let sampled = SampledNode {
        background,
        border_colour,
        foreground,
        opacity,
        translate_x,
        translate_y,
        scale,
        custom_animating,
    };

    (sampled, delta, was_active, is_active)
}

/// Samples one scalar channel slot inside `node`.
fn sample_scalar_in_node(
    node: &mut NodeAnim,
    channel: AnimChannel,
    target: f32,
    motion: Motion,
    instant: bool,
    generation: u64,
    now_nanos: u64,
) -> SlotOutcome<f32> {
    node.seen_generation = generation;
    let was_active = node.active_tracks > 0;
    let slot = match channel {
        AnimChannel::Opacity => &mut node.opacity,
        AnimChannel::TranslateX => &mut node.translate_x,
        AnimChannel::TranslateY => &mut node.translate_y,
        AnimChannel::Scale => &mut node.scale,
        AnimChannel::Custom(id) => node.custom_slot_mut(id, generation),
        AnimChannel::Background | AnimChannel::BorderColour | AnimChannel::Foreground => {
            return SlotOutcome { value: target, delta: 0, was_active, is_active: was_active, empty: node.is_empty() };
        }
    };
    let (value, delta) = slot.sample(target, motion, instant, now_nanos);
    apply_delta(&mut node.active_tracks, delta);
    if channel.is_custom() {
        apply_delta(&mut node.active_custom, delta);
    }

    SlotOutcome { value, delta, was_active, is_active: node.active_tracks > 0, empty: node.is_empty() }
}

/// Samples one colour channel slot inside `node`.
fn sample_colour_in_node(
    node: &mut NodeAnim,
    channel: AnimChannel,
    target: Colour,
    motion: Motion,
    instant: bool,
    generation: u64,
    now_nanos: u64,
) -> SlotOutcome<Colour> {
    node.seen_generation = generation;
    let was_active = node.active_tracks > 0;
    let slot = match channel {
        AnimChannel::Background => &mut node.background,
        AnimChannel::BorderColour => &mut node.border_colour,
        AnimChannel::Foreground => &mut node.foreground,
        AnimChannel::Opacity
        | AnimChannel::TranslateX
        | AnimChannel::TranslateY
        | AnimChannel::Scale
        | AnimChannel::Custom(_) => {
            return SlotOutcome { value: target, delta: 0, was_active, is_active: was_active, empty: node.is_empty() };
        }
    };
    let (value, delta) = slot.sample(target, motion, instant, now_nanos);
    apply_delta(&mut node.active_tracks, delta);

    SlotOutcome { value, delta, was_active, is_active: node.active_tracks > 0, empty: node.is_empty() }
}

/// Applies a signed active-track count delta (`-7..=+7`) to an unsigned counter without underflow.
fn apply_delta(counter: &mut usize, delta: isize) {
    if delta > 0 {
        *counter = counter.saturating_add(delta.unsigned_abs());
    } else if delta < 0 {
        *counter = counter.saturating_sub(delta.unsigned_abs());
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
