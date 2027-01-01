//! Pure state machine for [`BootSplash`](super::BootSplash): phase text, progress clamping, fatal boot error state,
//! anti-flicker reveal threshold, gentle animation pacing, and dismiss lifecycle.

use super::{BootError, UpdateBootSplash};
use aethereal_data::{Plain, Str, text};

/// Elapsed time before the splash reveals its emblem, phase text, and progress bar over the Sumi dark ground.
///
/// Warm launches that finish faster than this threshold show only the calm `#0e0f12` ground and hand off directly to
/// Desk with zero visual flicker.
pub const REVEAL_DELAY_MILLIS: u64 = 200;

/// Duration of the calm fade-in once [`REVEAL_DELAY_MILLIS`] has elapsed.
pub const REVEAL_FADE_MILLIS: u64 = 180;

/// Minimum interval between visual animation updates while the splash is visible (~25 Hz, never 120 Hz busy redraw).
pub const ANIMATION_STEP_MILLIS: u64 = 40;

/// Duration of one full gentle blossom petal turn cycle in milliseconds.
pub const BLOSSOM_CYCLE_MILLIS: u64 = 3_600;

/// Duration of one full indeterminate progress bar sweep cycle in milliseconds.
pub const RUNNER_CYCLE_MILLIS: u64 = 1_400;

/// Track width of the restrained splash progress bar in logical pixels.
pub const PROGRESS_TRACK_WIDTH_PIXELS: f32 = 240.0;

/// Sliding runner segment width inside the indeterminate progress bar track in logical pixels.
pub const PROGRESS_RUNNER_WIDTH_PIXELS: f32 = 84.0;

/// Initial headline shown as Bloomery Studio opens.
pub const INITIAL_PHASE: &str = "Preparing Bloomery Studio…";

/// Initial muted secondary line shown as Bloomery Studio opens.
pub const INITIAL_DETAIL: &str = "Checking workspace and runtime";

/// Whether the native boot splash is active, halted on a fatal error, or dismissed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.splash.lifecycle")]
pub enum SplashLifecycle {
    /// Active and drawing over the window until Desk is ready.
    Active,
    /// Stopped on a fatal startup failure, showing diagnostics and recovery guidance.
    Failed,
    /// Dismissed once Desk is ready; ignores further ticks and updates.
    Dismissed,
}

/// Visual reveal state of the splash lockup over the immediate `#0e0f12` Sumi ground.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.splash.visibility")]
pub enum SplashVisibility {
    /// Only the opaque Sumi dark ground draws, keeping fast warm starts flicker-free.
    GroundOnly,
    /// Emblem, phase copy, and progress bar are shown at `opacity` in `(0.0, 1.0]`.
    Revealed { opacity: f32 },
}

/// Current progress bar mode for the boot splash.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.splash.progress")]
pub enum SplashProgress {
    /// Calm sliding runner segment while total duration is unknown (e.g., cold `.cwasm` compilation).
    Indeterminate { runner_phase: f32 },
    /// Determinate fraction clamped to `0.0..=1.0`.
    Determinate { fraction: f32 },
}

/// Monotonic tick clock anchor recorded from engine `Tick` timestamps (never wall-clock `Instant::now`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.splash.clock")]
pub enum SplashClock {
    /// No `Tick` has been observed yet.
    Unstarted,
    /// Anchored at `started_nanos`, with `last_step_millis` recording the last visual animation step.
    Running { started_nanos: u64, last_step_millis: u64 },
}

/// Clamps an incoming progress fraction to `[0.0, 1.0]`, mapping `NaN` to `0.0`.
#[must_use]
pub fn clamp_progress(value: f32) -> f32 {
    if value.is_nan() {
        return 0.0;
    }

    value.clamp(0.0, 1.0)
}

/// Pure, deterministic state of [`BootSplash`](super::BootSplash).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.splash.state")]
pub struct SplashState {
    lifecycle: SplashLifecycle,
    visibility: SplashVisibility,
    phase: Str,
    detail: Str,
    progress: SplashProgress,
    clock: SplashClock,
    blossom_phase: f32,
    error: Option<BootError>,
}

impl Default for SplashState {
    fn default() -> Self {
        Self::initial()
    }
}

impl SplashState {
    /// Initial active state showing only the `#0e0f12` Sumi ground until [`REVEAL_DELAY_MILLIS`] passes.
    #[must_use]
    pub fn initial() -> Self {
        Self {
            lifecycle: SplashLifecycle::Active,
            visibility: SplashVisibility::GroundOnly,
            phase: Str::from_static(INITIAL_PHASE),
            detail: Str::from_static(INITIAL_DETAIL),
            progress: SplashProgress::Indeterminate { runner_phase: 0.0 },
            clock: SplashClock::Unstarted,
            blossom_phase: 0.0,
            error: None,
        }
    }

    /// Current lifecycle state.
    #[must_use]
    pub const fn lifecycle(&self) -> SplashLifecycle {
        self.lifecycle
    }

    /// Whether the splash is actively animating normal startup progress.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self.lifecycle, SplashLifecycle::Active)
    }

    /// Whether the splash is currently displaying a fatal startup error.
    #[must_use]
    pub const fn is_failed(&self) -> bool {
        matches!(self.lifecycle, SplashLifecycle::Failed)
    }

    /// Whether the splash is still mounted on the window (either animating startup or showing a fatal boot error).
    #[must_use]
    pub const fn is_mounted(&self) -> bool {
        !matches!(self.lifecycle, SplashLifecycle::Dismissed)
    }

    /// Fatal startup error currently displayed, if any.
    #[must_use]
    pub const fn error(&self) -> Option<&BootError> {
        self.error.as_ref()
    }

    /// Current reveal visibility state.
    #[must_use]
    pub const fn visibility(&self) -> SplashVisibility {
        self.visibility
    }

    /// Whether the emblem, status text, and progress or error panel are revealed above the Sumi ground.
    #[must_use]
    pub const fn is_revealed(&self) -> bool {
        matches!(self.visibility, SplashVisibility::Revealed { .. })
    }

    /// Opacity multiplier of the revealed splash lockup (`0.0` while `GroundOnly`).
    #[must_use]
    pub const fn reveal_opacity(&self) -> f32 {
        match self.visibility {
            SplashVisibility::GroundOnly => 0.0,
            SplashVisibility::Revealed { opacity } => opacity,
        }
    }

    /// Primary phase headline.
    #[must_use]
    pub fn phase(&self) -> &Str {
        &self.phase
    }

    /// Muted secondary detail line.
    #[must_use]
    pub fn detail(&self) -> &Str {
        &self.detail
    }

    /// Current progress state.
    #[must_use]
    pub const fn progress(&self) -> SplashProgress {
        self.progress
    }

    /// Normalized blossom rotation phase in `[0.0, 1.0)`.
    #[must_use]
    pub const fn blossom_phase(&self) -> f32 {
        self.blossom_phase
    }

    /// Horizontal offset in logical pixels for the indeterminate progress runner inside its clipped track.
    #[must_use]
    pub fn runner_offset_pixels(&self) -> f32 {
        let phase = match self.progress {
            SplashProgress::Indeterminate { runner_phase } => runner_phase,
            SplashProgress::Determinate { .. } => 0.0,
        };
        let travel = PROGRESS_TRACK_WIDTH_PIXELS + PROGRESS_RUNNER_WIDTH_PIXELS;

        travel.mul_add(phase, -PROGRESS_RUNNER_WIDTH_PIXELS)
    }

    /// Applies one live startup status update, returning `true` when state changed.
    ///
    /// Ignored once the splash has halted on a fatal [`BootError`] or been dismissed.
    pub fn apply_update(&mut self, update: UpdateBootSplash) -> bool {
        if !self.is_active() {
            return false;
        }
        let next_progress = match update.progress {
            Some(value) => SplashProgress::Determinate { fraction: clamp_progress(value) },
            None => match self.progress {
                SplashProgress::Indeterminate { runner_phase } => SplashProgress::Indeterminate { runner_phase },
                SplashProgress::Determinate { .. } => SplashProgress::Indeterminate { runner_phase: 0.0 },
            },
        };
        let unchanged = self.phase == update.phase && self.detail == update.detail && self.progress == next_progress;
        if unchanged {
            return false;
        }
        self.phase = update.phase;
        self.detail = update.detail;
        self.progress = next_progress;

        true
    }

    /// Transitions the splash into the fatal error state, immediately revealing the error UI at full opacity and
    /// halting progress animations so background updates cannot hide the diagnostic.
    pub fn apply_error(&mut self, error: BootError) -> bool {
        if !self.is_mounted() {
            return false;
        }
        let unchanged = self.lifecycle == SplashLifecycle::Failed
            && self.visibility == SplashVisibility::Revealed { opacity: 1.0 }
            && self.error.as_ref() == Some(&error);
        if unchanged {
            return false;
        }
        self.lifecycle = SplashLifecycle::Failed;
        self.visibility = SplashVisibility::Revealed { opacity: 1.0 };
        self.phase = error.title.clone();
        self.detail = error.detail.clone();
        self.error = Some(error);

        true
    }

    /// Marks an active splash dismissed, returning `true` on the first transition.
    ///
    /// Ignored once the splash has halted on a fatal [`BootError`] or has already been dismissed.
    pub fn dismiss(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.lifecycle = SplashLifecycle::Dismissed;
        self.visibility = SplashVisibility::GroundOnly;

        true
    }

    /// Advances the anti-flicker reveal timer and paced animation state from engine `Tick::elapsed_nanos`.
    ///
    /// Returns `true` only when a visual property actually changed (never more often than [`ANIMATION_STEP_MILLIS`]),
    /// and never animates once halted on a fatal error or dismissed.
    pub fn advance_tick(&mut self, elapsed_nanos: u64) -> bool {
        if !self.is_active() {
            return false;
        }
        let (started_nanos, last_step_millis) = match self.clock {
            SplashClock::Unstarted => {
                self.clock = SplashClock::Running { started_nanos: elapsed_nanos, last_step_millis: 0 };
                return false;
            }
            SplashClock::Running { started_nanos, last_step_millis } => (started_nanos, last_step_millis),
        };
        let elapsed_millis = elapsed_nanos.saturating_sub(started_nanos) / 1_000_000;
        if elapsed_millis < REVEAL_DELAY_MILLIS {
            return false;
        }
        let first_reveal = matches!(self.visibility, SplashVisibility::GroundOnly);
        let step_due = elapsed_millis.saturating_sub(last_step_millis) >= ANIMATION_STEP_MILLIS;
        if !first_reveal && !step_due {
            return false;
        }
        self.clock = SplashClock::Running { started_nanos, last_step_millis: elapsed_millis };

        let revealed_millis = elapsed_millis.saturating_sub(REVEAL_DELAY_MILLIS);
        let fade_millis = revealed_millis.saturating_add(ANIMATION_STEP_MILLIS).min(REVEAL_FADE_MILLIS);
        let fade_num = f32::from(u16::try_from(fade_millis).unwrap_or(u16::MAX));
        let fade_den = f32::from(u16::try_from(REVEAL_FADE_MILLIS).unwrap_or(u16::MAX));
        let opacity = clamp_progress(fade_num / fade_den);
        self.visibility = SplashVisibility::Revealed { opacity };

        let blossom_mod = revealed_millis % BLOSSOM_CYCLE_MILLIS;
        let blossom_num = f32::from(u16::try_from(blossom_mod).unwrap_or(0));
        let blossom_den = f32::from(u16::try_from(BLOSSOM_CYCLE_MILLIS).unwrap_or(1));
        self.blossom_phase = blossom_num / blossom_den;

        if let SplashProgress::Indeterminate { runner_phase } = &mut self.progress {
            let runner_mod = revealed_millis % RUNNER_CYCLE_MILLIS;
            let runner_num = f32::from(u16::try_from(runner_mod).unwrap_or(0));
            let runner_den = f32::from(u16::try_from(RUNNER_CYCLE_MILLIS).unwrap_or(1));
            *runner_phase = runner_num / runner_den;
        }

        true
    }
}

/// Formats a concise detail line describing a staged bundled-module refresh count.
#[must_use]
pub fn bundled_refresh_detail(blob_count: usize) -> Str {
    if blob_count == 1 {
        return Str::from_static("Updating 1 Studio module");
    }

    text!("Updating {blob_count} Studio modules")
}
