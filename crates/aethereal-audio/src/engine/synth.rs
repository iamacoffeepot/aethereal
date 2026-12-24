//! Preallocated polyphonic voice pool, multi-sample SFZ playback with cubic Hermite pitch interpolation, una corda
//! low-pass darkening, choke groups, oldest-quietest voice stealing with 5 ms micro-fade, and built-in
//! velocity-sensitive acoustic/electric piano fallback synthesizer (ADR-0073 §4).

use crate::engine::mixer_engine::RetiredAsset;
use crate::engine::sfz::SampleBank;
use crate::engine::smoother::decibels_to_linear;
use crate::engine::wav::cubic_hermite;
use crate::ids::TrackId;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::{FRAC_PI_4, LN_10, SQRT_2, TAU};

/// Number of harmonic partials synthesized per built-in fallback piano voice.
const PARTIAL_COUNT: usize = 6;

/// Micro-fade duration in milliseconds when stealing an active voice slot.
const STEAL_FADE_MILLIS: f32 = 5.0;

/// Default damper release duration in seconds when an SFZ region leaves `ampeg_release` at zero.
const DEFAULT_SAMPLE_RELEASE_SECONDS: f32 = 0.065;

/// Minimum de-click release duration in seconds for sample voices.
const MIN_SAMPLE_RELEASE_SECONDS: f32 = 0.002;

/// Fast choke release duration in seconds for SFZ `group`/`off_by` silencing.
const CHOKE_RELEASE_SECONDS: f32 = 0.010;

/// Natural log of 1000 (`-60 dB` amplitude decay threshold).
const RELEASE_DECAY_LN_FLOOR: f32 = 6.907_755;

/// Wide-open low-pass cutoff in hertz when the una corda pedal starts engaging.
const UNA_CORDA_MAX_CUTOFF_HERTZ: f32 = 18_000.0;

/// Warm darkened low-pass cutoff in hertz at full una corda pedal depth.
const UNA_CORDA_MIN_CUTOFF_HERTZ: f32 = 2_200.0;

/// Lifecycle phase of one polyphonic voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceStage {
    /// Slot is free.
    Inactive,
    /// Key is physically held down.
    Held,
    /// Key was released, but sustain or sostenuto pedal holds the string ringing.
    SustainedByPedal,
    /// Damper is engaged and the voice is decaying rapidly to silence.
    Releasing,
}

/// Signal generator backing an active [`Voice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoiceSource {
    /// Built-in 6-partial fallback piano synthesizer.
    Synth,
    /// Multi-sample SFZ PCM playback with cubic Hermite pitch shifting.
    Sample,
}

/// Snapshot of one active voice for zero-allocation telemetry export.
#[derive(Debug, Clone, Copy, Default)]
pub struct VoiceNoteInfo {
    /// Owning track identifier.
    pub track_raw: u32,
    /// MIDI pitch (`0..=127`).
    pub pitch_midi: u8,
    /// Strike velocity (`0.0..=1.0`).
    pub velocity: f32,
    /// Whether the note is held only by a pedal.
    pub sustained_by_pedal: bool,
}

/// Parameters for triggering a multi-sample SFZ [`Voice`] without heap allocation.
pub struct SampleTriggerParams {
    /// Owning mixer track.
    pub track: TrackId,
    /// MIDI pitch (`0..=127`).
    pub pitch_midi: u8,
    /// Normalized strike velocity (`0.0..=1.0`).
    pub velocity: f32,
    /// Una corda (soft pedal) depth (`0.0..=1.0`).
    pub soft_amount: f32,
    /// Engine output sample rate in hertz.
    pub sample_rate_hertz: u32,
    /// Shared immutable sample bank owning the decoded stereo buffers.
    pub bank: Arc<SampleBank>,
    /// Matched region index inside `bank.regions`.
    pub region_index: usize,
    /// True for one-shot `trigger=release` damper/felt voices excluded from held telemetry.
    pub is_release_voice: bool,
    /// Whether re-striking the same pitch on the same track may reuse its active non-release slot.
    pub allow_same_pitch_reuse: bool,
}

/// One coupled quadrature oscillator partial with individual decay rate.
#[derive(Debug, Clone, Copy, Default)]
struct Partial {
    re: f32,
    im: f32,
    cos_step: f32,
    sin_step: f32,
    amplitude: f32,
    decay_coeff: f32,
}

impl Partial {
    #[inline]
    fn next_sample(&mut self) -> f32 {
        let next_re = self.re * self.cos_step - self.im * self.sin_step;
        let next_im = self.re * self.sin_step + self.im * self.cos_step;
        self.re = next_re;
        self.im = next_im;
        let sample = next_im * self.amplitude;
        self.amplitude *= self.decay_coeff;

        sample
    }
}

/// One preallocated polyphonic synthesizer or multi-sample SFZ voice.
///
/// Any `Arc<SampleBank>` held by a finished or stolen voice is never dropped inside `render_frame` or `trigger`;
/// callers extract displaced and inactive banks for off-thread retirement via [`VoicePool::retire_inactive_banks`].
#[derive(Debug, Clone)]
pub struct Voice {
    stage: VoiceStage,
    source: VoiceSource,
    track: TrackId,
    pitch_midi: u8,
    velocity: f32,
    age_frames: u64,
    release_triggered: bool,
    off_by_group: Option<u32>,
    attack_gain: f32,
    attack_step: f32,
    envelope: f32,
    base_decay_coeff: f32,
    release_decay_coeff: f32,
    pan_left: f32,
    pan_right: f32,
    sample_bank: Option<Arc<SampleBank>>,
    sample_buffer_index: usize,
    sample_start_frame: usize,
    sample_end_frame: usize,
    sample_position: f64,
    sample_rate_step: f64,
    sample_gain: f32,
    lp_alpha: f32,
    lp_state_left: f32,
    lp_state_right: f32,
    hammer_re: f32,
    hammer_im: f32,
    hammer_cos: f32,
    hammer_sin: f32,
    hammer_amp: f32,
    hammer_decay: f32,
    partials: [Partial; PARTIAL_COUNT],
    last_left: f32,
    last_right: f32,
    steal_fade_left: f32,
    steal_fade_right: f32,
    steal_fade_remaining: u32,
    steal_fade_total: u32,
}

impl Voice {
    fn inactive() -> Self {
        Self {
            stage: VoiceStage::Inactive,
            source: VoiceSource::Synth,
            track: TrackId::new(0),
            pitch_midi: 0,
            velocity: 0.0,
            age_frames: 0,
            release_triggered: false,
            off_by_group: None,
            attack_gain: 0.0,
            attack_step: 0.0,
            envelope: 0.0,
            base_decay_coeff: 1.0,
            release_decay_coeff: 1.0,
            pan_left: 0.707,
            pan_right: 0.707,
            sample_bank: None,
            sample_buffer_index: 0,
            sample_start_frame: 0,
            sample_end_frame: 0,
            sample_position: 0.0,
            sample_rate_step: 1.0,
            sample_gain: 0.0,
            lp_alpha: 1.0,
            lp_state_left: 0.0,
            lp_state_right: 0.0,
            hammer_re: 1.0,
            hammer_im: 0.0,
            hammer_cos: 1.0,
            hammer_sin: 0.0,
            hammer_amp: 0.0,
            hammer_decay: 0.0,
            partials: [Partial::default(); PARTIAL_COUNT],
            last_left: 0.0,
            last_right: 0.0,
            steal_fade_left: 0.0,
            steal_fade_right: 0.0,
            steal_fade_remaining: 0,
            steal_fade_total: 1,
        }
    }

    /// Returns whether this voice slot is currently sounding.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        !matches!(self.stage, VoiceStage::Inactive)
    }

    /// Returns the track owning this voice.
    #[must_use]
    pub const fn track(&self) -> TrackId {
        self.track
    }

    /// Returns the MIDI pitch of this voice.
    #[must_use]
    pub const fn pitch_midi(&self) -> u8 {
        self.pitch_midi
    }

    /// Returns the current lifecycle stage.
    #[must_use]
    pub const fn stage(&self) -> VoiceStage {
        self.stage
    }

    /// Returns whether this voice is a one-shot `trigger=release` sample.
    #[must_use]
    pub const fn is_release_voice(&self) -> bool {
        self.release_triggered
    }

    /// Returns a compact telemetry record for this voice.
    #[must_use]
    pub const fn note_info(&self) -> VoiceNoteInfo {
        VoiceNoteInfo {
            track_raw: self.track.raw(),
            pitch_midi: self.pitch_midi,
            velocity: self.velocity,
            sustained_by_pedal: matches!(self.stage, VoiceStage::SustainedByPedal),
        }
    }

    /// Marks the voice as sustained by a pedal after key release.
    pub const fn mark_sustained(&mut self) {
        if matches!(self.stage, VoiceStage::Held) {
            self.stage = VoiceStage::SustainedByPedal;
        }
    }

    /// Enters damper release mode.
    pub const fn start_release(&mut self) {
        if !matches!(self.stage, VoiceStage::Inactive) {
            self.stage = VoiceStage::Releasing;
        }
    }

    /// Enters a fast de-clicked choke release for SFZ `group`/`off_by` silencing.
    #[allow(clippy::cast_precision_loss)]
    pub fn start_choke(&mut self, sample_rate_hertz: u32) {
        if !self.is_active() {
            return;
        }

        let fs = sample_rate_hertz.max(8_000) as f32;
        let fast_coeff = (-RELEASE_DECAY_LN_FLOOR / (CHOKE_RELEASE_SECONDS * fs)).exp();
        self.release_decay_coeff = self.release_decay_coeff.min(fast_coeff);
        self.stage = VoiceStage::Releasing;
    }

    /// Extracts any `SampleBank` still held by an inactive voice for off-thread retirement.
    pub fn take_retired_bank(&mut self) -> Option<Arc<SampleBank>> {
        if !self.is_active() {
            return self.sample_bank.take();
        }

        None
    }

    /// Triggers a built-in fallback piano note on this voice slot, applying a 5 ms micro-fade if stealing an active
    /// voice and returning any displaced `Arc<SampleBank>` for off-thread retirement.
    #[allow(clippy::cast_precision_loss)]
    pub fn trigger(
        &mut self,
        track: TrackId,
        pitch_midi: u8,
        velocity: f32,
        soft_amount: f32,
        sample_rate_hertz: u32,
    ) -> Option<Arc<SampleBank>> {
        let displaced_bank = self.sample_bank.take();
        let fs = sample_rate_hertz.max(8_000) as f32;
        self.begin_steal_fade(fs);

        let clamped_velocity = sanitize_velocity(velocity);
        let clamped_soft = sanitize_unit(soft_amount);
        let soft_gain = 1.0 - 0.38 * clamped_soft;
        let soft_brightness = 1.0 - 0.55 * clamped_soft;
        let pitch = pitch_midi.min(127);

        let semitones_from_a4 = f32::from(pitch) - 69.0;
        let fundamental_hertz = 440.0 * 2.0_f32.powf(semitones_from_a4 / 12.0);
        let pitch_norm = ((f32::from(pitch) - 21.0) / 87.0).clamp(0.0, 1.0);

        // Acoustic piano inharmonicity rises gently in the upper register.
        let inharmonicity = 0.000_12 + 0.000_65 * pitch_norm * pitch_norm;
        let nyquist_limit = fs * 0.44;
        let brightness = (0.28 + 0.72 * clamped_velocity) * soft_brightness;
        let base_level = 0.28 * clamped_velocity.powf(1.35) * soft_gain;

        // Longer string decay in bass (~4.2 s), shorter in treble (~0.9 s).
        let decay_seconds = 4.2 - 3.3 * pitch_norm;
        self.base_decay_coeff = (-LN_10 / (decay_seconds * fs)).exp();
        self.release_decay_coeff = (-RELEASE_DECAY_LN_FLOOR / (DEFAULT_SAMPLE_RELEASE_SECONDS * fs)).exp();

        let attack_frames = (0.002 * fs).max(1.0);
        self.attack_gain = 0.0;
        self.attack_step = 1.0 / attack_frames;
        self.envelope = 1.0;

        // Subtle key-position stereo spread: bass slightly left (-0.32), treble slightly right (+0.32).
        let pan = (pitch_norm * 2.0 - 1.0) * 0.32;
        let pan_angle = (pan + 1.0) * FRAC_PI_4;
        self.pan_left = pan_angle.cos();
        self.pan_right = pan_angle.sin();

        let partial_weights: [f32; PARTIAL_COUNT] = [1.0, 0.52, 0.28, 0.16, 0.09, 0.05];
        for (index, partial) in self.partials.iter_mut().enumerate() {
            let harmonic = (index + 1) as f32;
            let freq = fundamental_hertz * harmonic * (1.0 + inharmonicity * harmonic * harmonic).sqrt();
            if freq >= nyquist_limit {
                *partial = Partial::default();
                continue;
            }

            let omega = TAU * freq / fs;
            let harmonic_rolloff = if index == 0 {
                1.0
            } else {
                brightness.powi(i32::try_from(index).unwrap_or(0))
            };
            let partial_decay_seconds = (decay_seconds / (1.0 + 0.45 * index as f32)).max(0.18);
            *partial = Partial {
                re: 1.0,
                im: 0.0,
                cos_step: omega.cos(),
                sin_step: omega.sin(),
                amplitude: base_level * partial_weights[index] * harmonic_rolloff,
                decay_coeff: (-LN_10 / (partial_decay_seconds * fs)).exp(),
            };
        }

        // Brief percussive hammer transient scaled by velocity and attenuated by una corda.
        let hammer_freq = (fundamental_hertz * 4.5).clamp(600.0, nyquist_limit);
        let hammer_omega = TAU * hammer_freq / fs;
        self.hammer_re = 1.0;
        self.hammer_im = 0.0;
        self.hammer_cos = hammer_omega.cos();
        self.hammer_sin = hammer_omega.sin();
        self.hammer_amp = 0.085 * clamped_velocity.powf(1.6) * soft_brightness;
        self.hammer_decay = (-6.0 / (0.008 * fs)).exp();

        self.source = VoiceSource::Synth;
        self.stage = VoiceStage::Held;
        self.track = track;
        self.pitch_midi = pitch;
        self.velocity = clamped_velocity;
        self.age_frames = 0;
        self.release_triggered = false;
        self.off_by_group = None;
        self.sample_buffer_index = 0;
        self.sample_start_frame = 0;
        self.sample_end_frame = 0;
        self.sample_position = 0.0;
        self.sample_rate_step = 1.0;
        self.sample_gain = 0.0;
        self.lp_alpha = 1.0;
        self.lp_state_left = 0.0;
        self.lp_state_right = 0.0;
        self.last_left = 0.0;
        self.last_right = 0.0;

        displaced_bank
    }

    /// Triggers a multi-sample SFZ region on this voice slot, applying a 5 ms micro-fade if stealing an active voice
    /// and returning any displaced `Arc<SampleBank>` for off-thread retirement.
    #[allow(clippy::cast_precision_loss)]
    pub fn trigger_sample(&mut self, params: SampleTriggerParams) -> Option<Arc<SampleBank>> {
        let displaced_bank = self.sample_bank.take();
        let region = params.bank.regions[params.region_index];
        let buffer_frames = params.bank.buffers[region.buffer_index].frame_count();
        let start_frame = region.start_frame.min(buffer_frames);
        let end_frame = region.end_frame.min(buffer_frames);

        let fs = params.sample_rate_hertz.max(8_000) as f32;
        self.begin_steal_fade(fs);

        let clamped_velocity = sanitize_velocity(params.velocity);
        let clamped_soft = sanitize_unit(params.soft_amount);
        let pitch = params.pitch_midi.min(127);

        let tune_cents = if region.tune_cents.is_finite() {
            region.tune_cents
        } else {
            0.0
        };
        let semitone_delta =
            ((f64::from(pitch) - f64::from(region.root_key_midi)) + f64::from(tune_cents) / 100.0).clamp(-96.0, 96.0);
        let playback_rate = 2.0_f64.powf(semitone_delta / 12.0);

        let region_gain = decibels_to_linear(region.volume_decibels);
        let velocity_gain = compute_velocity_gain(region.amp_velocity_track_percent, clamped_velocity);
        let soft_gain = if params.is_release_voice {
            1.0
        } else {
            1.0 - 0.25 * clamped_soft
        };
        self.sample_gain = region_gain * velocity_gain * soft_gain;

        let region_pan = if region.pan_percent.is_finite() {
            (region.pan_percent / 100.0).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let pitch_norm = ((f32::from(pitch) - 21.0) / 87.0).clamp(0.0, 1.0);
        let key_spread = (pitch_norm * 2.0 - 1.0) * 0.12;
        let combined_pan = (region_pan + key_spread).clamp(-1.0, 1.0);
        let pan_angle = (combined_pan + 1.0) * FRAC_PI_4;
        self.pan_left = pan_angle.cos() * SQRT_2;
        self.pan_right = pan_angle.sin() * SQRT_2;

        if region.attack_seconds.is_finite() && region.attack_seconds > 0.0 {
            let attack_frames = (region.attack_seconds * fs).max(1.0);
            self.attack_gain = 0.0;
            self.attack_step = 1.0 / attack_frames;
        } else {
            self.attack_gain = 1.0;
            self.attack_step = 1.0;
        }

        let release_seconds = if region.release_seconds.is_finite() && region.release_seconds > 0.0 {
            region.release_seconds.max(MIN_SAMPLE_RELEASE_SECONDS)
        } else {
            DEFAULT_SAMPLE_RELEASE_SECONDS
        };
        self.base_decay_coeff = 1.0;
        self.release_decay_coeff = (-RELEASE_DECAY_LN_FLOOR / (release_seconds * fs)).exp();
        self.envelope = 1.0;

        if !params.is_release_voice && clamped_soft > 0.0 {
            let cutoff_ratio = UNA_CORDA_MIN_CUTOFF_HERTZ / UNA_CORDA_MAX_CUTOFF_HERTZ;
            let cutoff_hertz = (UNA_CORDA_MAX_CUTOFF_HERTZ * cutoff_ratio.powf(clamped_soft)).min(fs * 0.45);
            self.lp_alpha = (1.0 - (-TAU * cutoff_hertz / fs).exp()).clamp(0.001, 1.0);
        } else {
            self.lp_alpha = 1.0;
        }
        self.lp_state_left = 0.0;
        self.lp_state_right = 0.0;

        self.sample_bank = Some(params.bank);
        self.sample_buffer_index = region.buffer_index;
        self.sample_start_frame = start_frame;
        self.sample_end_frame = end_frame;
        self.sample_position = start_frame as f64;
        self.sample_rate_step = playback_rate;

        self.source = VoiceSource::Sample;
        self.stage = VoiceStage::Held;
        self.track = params.track;
        self.pitch_midi = pitch;
        self.velocity = clamped_velocity;
        self.age_frames = 0;
        self.release_triggered = params.is_release_voice;
        self.off_by_group = region.off_by_group;
        self.last_left = 0.0;
        self.last_right = 0.0;

        displaced_bank
    }

    /// Renders one stereo sample pair for this voice, returning `(left, right)`.
    #[inline]
    pub fn render_frame(&mut self, half_pedal_damping: f32) -> (f32, f32) {
        if !self.is_active() {
            return (0.0, 0.0);
        }

        self.age_frames += 1;
        if self.attack_gain < 1.0 {
            self.attack_gain = (self.attack_gain + self.attack_step).min(1.0);
        }

        match self.source {
            VoiceSource::Synth => self.render_synth_frame(half_pedal_damping),
            VoiceSource::Sample => self.render_sample_frame(half_pedal_damping),
        }
    }

    #[inline]
    #[allow(clippy::cast_precision_loss)]
    fn render_synth_frame(&mut self, half_pedal_damping: f32) -> (f32, f32) {
        let mut mono = 0.0_f32;
        for partial in &mut self.partials {
            if partial.amplitude > 1e-7 {
                mono += partial.next_sample();
            }
        }

        if self.hammer_amp > 1e-6 {
            let next_re = self.hammer_re * self.hammer_cos - self.hammer_im * self.hammer_sin;
            let next_im = self.hammer_re * self.hammer_sin + self.hammer_im * self.hammer_cos;
            self.hammer_re = next_re;
            self.hammer_im = next_im;
            mono += next_im * self.hammer_amp;
            self.hammer_amp *= self.hammer_decay;
        }

        self.envelope *= self.stage_decay_coeff(half_pedal_damping);
        let shaped = mono * self.attack_gain * self.envelope;
        let (out_left, out_right) = self.apply_steal_fade(shaped * self.pan_left, shaped * self.pan_right);

        self.last_left = out_left;
        self.last_right = out_right;

        let silent_envelope = self.envelope < 1e-4;
        let silent_partials = self.partials[0].amplitude < 1e-6 && self.hammer_amp < 1e-6;
        if (silent_envelope || silent_partials) && self.steal_fade_remaining == 0 {
            self.stage = VoiceStage::Inactive;
            self.last_left = 0.0;
            self.last_right = 0.0;
        }

        (out_left, out_right)
    }

    #[inline]
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn render_sample_frame(&mut self, half_pedal_damping: f32) -> (f32, f32) {
        let start = self.sample_start_frame;
        let end = self.sample_end_frame;
        let has_signal = self.sample_position < end as f64 && start < end;

        let (mut raw_left, mut raw_right) = if has_signal {
            if let Some(bank) = self.sample_bank.as_ref() {
                let buffer = &bank.buffers[self.sample_buffer_index];
                let last = end - 1;
                let floor_pos = self.sample_position.floor();
                let base = (floor_pos as usize).clamp(start, last);
                let frac = (self.sample_position - floor_pos) as f32;

                let i0 = if base > start {
                    base - 1
                } else {
                    start
                };
                let i1 = base;
                let i2 = (base + 1).min(last);
                let i3 = (base + 2).min(last);

                let left = cubic_hermite(buffer.left[i0], buffer.left[i1], buffer.left[i2], buffer.left[i3], frac);
                let right = cubic_hermite(buffer.right[i0], buffer.right[i1], buffer.right[i2], buffer.right[i3], frac);
                self.sample_position += self.sample_rate_step;

                (left, right)
            } else {
                (0.0, 0.0)
            }
        } else {
            (0.0, 0.0)
        };

        if self.lp_alpha < 1.0 {
            self.lp_state_left += self.lp_alpha * (raw_left - self.lp_state_left);
            self.lp_state_right += self.lp_alpha * (raw_right - self.lp_state_right);
            raw_left = self.lp_state_left;
            raw_right = self.lp_state_right;
        }

        self.envelope *= self.stage_decay_coeff(half_pedal_damping);
        let gain = self.sample_gain * self.attack_gain * self.envelope;
        let (out_left, out_right) =
            self.apply_steal_fade(raw_left * gain * self.pan_left, raw_right * gain * self.pan_right);

        self.last_left = out_left;
        self.last_right = out_right;

        let sample_finished = self.sample_position >= end as f64 || start >= end || self.sample_bank.is_none();
        let silent_envelope = self.envelope < 1e-4;
        if (sample_finished || silent_envelope) && self.steal_fade_remaining == 0 {
            // Keep `self.sample_bank` parked until `VoicePool::retire_inactive_banks` moves it off the audio thread.
            self.stage = VoiceStage::Inactive;
            self.last_left = 0.0;
            self.last_right = 0.0;
        }

        (out_left, out_right)
    }

    #[inline]
    fn stage_decay_coeff(&self, half_pedal_damping: f32) -> f32 {
        match self.stage {
            VoiceStage::Held => self.base_decay_coeff,
            VoiceStage::SustainedByPedal => {
                // Blend between free string decay and damper release under half-pedaling.
                let damp = half_pedal_damping.clamp(0.0, 1.0);
                self.base_decay_coeff * (1.0 - damp) + self.release_decay_coeff * damp
            }
            VoiceStage::Releasing => self.release_decay_coeff,
            VoiceStage::Inactive => 0.0,
        }
    }

    #[inline]
    #[allow(clippy::cast_precision_loss)]
    fn apply_steal_fade(&mut self, mut out_left: f32, mut out_right: f32) -> (f32, f32) {
        if self.steal_fade_remaining > 0 {
            let ratio = self.steal_fade_remaining as f32 / self.steal_fade_total as f32;
            out_left += self.steal_fade_left * ratio;
            out_right += self.steal_fade_right * ratio;
            self.steal_fade_remaining -= 1;
        }

        (out_left, out_right)
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn begin_steal_fade(&mut self, fs: f32) {
        if self.is_active() {
            let fade_frames = ((STEAL_FADE_MILLIS * 0.001 * fs).round() as u32).max(1);
            self.steal_fade_left = self.last_left;
            self.steal_fade_right = self.last_right;
            self.steal_fade_remaining = fade_frames;
            self.steal_fade_total = fade_frames;
        } else {
            self.steal_fade_left = 0.0;
            self.steal_fade_right = 0.0;
            self.steal_fade_remaining = 0;
            self.steal_fade_total = 1;
        }
    }

    fn steal_score(&self) -> (u8, f32, u64) {
        // Lower tier is stolen first: releasing/release-noise voices before sustained/held, then quietest, then oldest.
        let tier = match self.stage {
            VoiceStage::Inactive => 0,
            VoiceStage::Releasing => 1,
            VoiceStage::SustainedByPedal => {
                if self.release_triggered {
                    1
                } else {
                    2
                }
            }
            VoiceStage::Held => {
                if self.release_triggered {
                    1
                } else {
                    3
                }
            }
        };
        let base_amplitude = match self.source {
            VoiceSource::Synth => self.partials[0].amplitude,
            VoiceSource::Sample => self.sample_gain,
        };
        let loudness = self.envelope * base_amplitude.max(1e-6);

        (tier, loudness, u64::MAX - self.age_frames)
    }
}

/// Preallocated fixed-capacity pool of polyphonic synthesizer and multi-sample SFZ voices.
pub struct VoicePool {
    voices: Vec<Voice>,
}

impl VoicePool {
    /// Preallocates `capacity` inactive voices.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let count = capacity.max(1);

        Self { voices: vec![Voice::inactive(); count] }
    }

    /// Maximum simultaneous polyphony of this pool.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.voices.len()
    }

    /// Number of currently active voices.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.voices.iter().filter(|voice| voice.is_active()).count()
    }

    /// Mutable access to all voice slots.
    pub fn voices_mut(&mut self) -> &mut [Voice] {
        &mut self.voices
    }

    /// Read-only access to all voice slots.
    #[must_use]
    pub fn voices(&self) -> &[Voice] {
        &self.voices
    }

    /// Triggers a built-in fallback piano note, selecting a free slot or stealing the oldest-quietest active voice
    /// with a 5 ms micro-fade, and returning any displaced `Arc<SampleBank>` for off-thread retirement.
    pub fn trigger(
        &mut self,
        track: TrackId,
        pitch_midi: u8,
        velocity: f32,
        soft_amount: f32,
        sample_rate_hertz: u32,
    ) -> Option<Arc<SampleBank>> {
        let chosen = self.choose_slot(track, pitch_midi, true);

        self.voices[chosen].trigger(track, pitch_midi, velocity, soft_amount, sample_rate_hertz)
    }

    /// Triggers a multi-sample SFZ region, selecting a free slot or stealing the oldest-quietest active voice with a
    /// 5 ms micro-fade, and returning any displaced `Arc<SampleBank>` for off-thread retirement.
    pub fn trigger_sample(&mut self, params: SampleTriggerParams) -> Option<Arc<SampleBank>> {
        let valid_region = params.bank.regions.get(params.region_index).copied();
        let playable = valid_region.is_some_and(|region| {
            params.bank.buffers.get(region.buffer_index).is_some_and(|buffer| {
                let end = region.end_frame.min(buffer.frame_count());
                region.start_frame < end
            })
        });
        if !playable {
            return Some(params.bank);
        }

        let chosen = self.choose_slot(params.track, params.pitch_midi, params.allow_same_pitch_reuse);

        self.voices[chosen].trigger_sample(params)
    }

    /// Releases every active voice on `track` whose `off_by=` choke group matches `group`.
    pub fn choke_group(&mut self, track: TrackId, group: u32, sample_rate_hertz: u32) {
        for voice in &mut self.voices {
            let matches = voice.is_active() && voice.track == track && voice.off_by_group == Some(group);
            if matches {
                voice.start_choke(sample_rate_hertz);
            }
        }
    }

    /// Moves all `Arc<SampleBank>` handles parked on inactive voices into `retire` so they drop strictly off-thread.
    pub fn retire_inactive_banks(&mut self, retire: &mut impl FnMut(RetiredAsset)) {
        for voice in &mut self.voices {
            if let Some(bank) = voice.take_retired_bank() {
                retire(RetiredAsset::SampleBank(bank));
            }
        }
    }

    /// Silences every voice belonging to `track` (or all tracks if `None`) cleanly via release.
    pub fn release_all(&mut self, track: Option<TrackId>) {
        for voice in &mut self.voices {
            if !voice.is_active() {
                continue;
            }
            let matches_track = match track {
                Some(target) => voice.track == target,
                None => true,
            };
            if matches_track {
                voice.start_release();
            }
        }
    }

    fn choose_slot(&self, track: TrackId, pitch_midi: u8, allow_same_pitch_reuse: bool) -> usize {
        // Re-striking the exact same pitch on the same track reuses/fades that non-release slot smoothly.
        let same_pitch_slot = if allow_same_pitch_reuse {
            self.voices.iter().position(|voice| {
                voice.is_active() && !voice.release_triggered && voice.track == track && voice.pitch_midi == pitch_midi
            })
        } else {
            None
        };
        let clean_free_slot = self.voices.iter().position(|voice| !voice.is_active() && voice.sample_bank.is_none());
        let any_free_slot = self.voices.iter().position(|voice| !voice.is_active());

        same_pitch_slot.or(clean_free_slot).or(any_free_slot).unwrap_or_else(|| self.find_steal_candidate())
    }

    fn find_steal_candidate(&self) -> usize {
        let mut best_index = 0_usize;
        let mut best_score = self.voices[0].steal_score();
        for (index, voice) in self.voices.iter().enumerate().skip(1) {
            let score = voice.steal_score();
            let better_tier = score.0 < best_score.0;
            let same_tier_quieter = score.0 == best_score.0 && score.1 < best_score.1;
            let same_loudness_older =
                score.0 == best_score.0 && (score.1 - best_score.1).abs() <= 1e-6 && score.2 < best_score.2;
            if better_tier || same_tier_quieter || same_loudness_older {
                best_index = index;
                best_score = score;
            }
        }

        best_index
    }
}

fn sanitize_velocity(velocity: f32) -> f32 {
    if velocity.is_finite() {
        velocity.clamp(0.01, 1.0)
    } else {
        0.7
    }
}

fn sanitize_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn compute_velocity_gain(amp_velocity_track_percent: f32, velocity: f32) -> f32 {
    let raw_track = if amp_velocity_track_percent.is_finite() {
        (amp_velocity_track_percent / 100.0).clamp(-1.0, 1.0)
    } else {
        1.0
    };
    if raw_track >= 0.0 {
        (1.0 - raw_track) + raw_track * velocity * velocity
    } else {
        let inverted_track = -raw_track;
        let inverted_velocity = 1.0 - velocity;

        (1.0 - inverted_track) + inverted_track * inverted_velocity * inverted_velocity
    }
}
