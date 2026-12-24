//! Preallocated polyphonic voice pool, oldest-quietest voice stealing with 5 ms micro-fade, and built-in
//! velocity-sensitive acoustic/electric piano fallback synthesizer (ADR-0073 §4).

use crate::ids::TrackId;
use aethereal_data::Str;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::{FRAC_PI_4, LN_10, TAU};

/// Number of harmonic partials synthesized per built-in fallback piano voice.
const PARTIAL_COUNT: usize = 6;

/// Micro-fade duration in milliseconds when stealing an active voice slot.
const STEAL_FADE_MILLIS: f32 = 5.0;

/// Immutable multi-sample instrument bank placeholder ready for Phase 2 SFZ decoding and Phase 1 off-thread `Arc`
/// retirement verification.
#[derive(Debug, Clone)]
pub struct SampleBank {
    /// Human-readable bank name.
    pub name: Str,
    /// Number of decoded sample regions.
    pub region_count: u32,
    /// Distinct velocity layers.
    pub velocity_layers: u8,
    /// Approximate resident PCM footprint in bytes.
    pub memory_bytes: u64,
}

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

/// One preallocated polyphonic synthesizer voice.
#[derive(Debug, Clone)]
pub struct Voice {
    stage: VoiceStage,
    track: TrackId,
    pitch_midi: u8,
    velocity: f32,
    age_frames: u64,
    attack_gain: f32,
    attack_step: f32,
    envelope: f32,
    base_decay_coeff: f32,
    release_decay_coeff: f32,
    pan_left: f32,
    pan_right: f32,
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
            track: TrackId::new(0),
            pitch_midi: 0,
            velocity: 0.0,
            age_frames: 0,
            attack_gain: 0.0,
            attack_step: 0.0,
            envelope: 0.0,
            base_decay_coeff: 1.0,
            release_decay_coeff: 1.0,
            pan_left: 0.707,
            pan_right: 0.707,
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

    /// Triggers a new note on this voice slot, applying a 5 ms micro-fade if stealing an active voice.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn trigger(&mut self, track: TrackId, pitch_midi: u8, velocity: f32, soft_amount: f32, sample_rate_hertz: u32) {
        let fs = sample_rate_hertz.max(8_000) as f32;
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

        let clamped_velocity = if velocity.is_finite() {
            velocity.clamp(0.01, 1.0)
        } else {
            0.7
        };
        let clamped_soft = if soft_amount.is_finite() {
            soft_amount.clamp(0.0, 1.0)
        } else {
            0.0
        };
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
        self.release_decay_coeff = (-6.907_755 / (0.065 * fs)).exp();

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

        self.stage = VoiceStage::Held;
        self.track = track;
        self.pitch_midi = pitch;
        self.velocity = clamped_velocity;
        self.age_frames = 0;
        self.last_left = 0.0;
        self.last_right = 0.0;
    }

    /// Renders one stereo sample pair for this voice, returning `(left, right)`.
    #[inline]
    #[allow(clippy::cast_precision_loss)]
    pub fn render_frame(&mut self, half_pedal_damping: f32) -> (f32, f32) {
        if !self.is_active() {
            return (0.0, 0.0);
        }

        self.age_frames += 1;
        if self.attack_gain < 1.0 {
            self.attack_gain = (self.attack_gain + self.attack_step).min(1.0);
        }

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

        let decay = match self.stage {
            VoiceStage::Held => self.base_decay_coeff,
            VoiceStage::SustainedByPedal => {
                // Blend between free string decay and damper release under half-pedaling.
                let damp = half_pedal_damping.clamp(0.0, 1.0);
                self.base_decay_coeff * (1.0 - damp) + self.release_decay_coeff * damp
            }
            VoiceStage::Releasing => self.release_decay_coeff,
            VoiceStage::Inactive => return (0.0, 0.0),
        };
        self.envelope *= decay;

        let shaped = mono * self.attack_gain * self.envelope;
        let mut out_left = shaped * self.pan_left;
        let mut out_right = shaped * self.pan_right;

        if self.steal_fade_remaining > 0 {
            let ratio = self.steal_fade_remaining as f32 / self.steal_fade_total as f32;
            out_left += self.steal_fade_left * ratio;
            out_right += self.steal_fade_right * ratio;
            self.steal_fade_remaining -= 1;
        }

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

    fn steal_score(&self) -> (u8, f32, u64) {
        // Lower tier is stolen first: releasing voices before sustained/held, then quietest, then oldest.
        let tier = match self.stage {
            VoiceStage::Inactive => 0,
            VoiceStage::Releasing => 1,
            VoiceStage::SustainedByPedal => 2,
            VoiceStage::Held => 3,
        };
        let loudness = self.envelope * self.partials[0].amplitude.max(1e-6);

        (tier, loudness, u64::MAX - self.age_frames)
    }
}

/// Preallocated fixed-capacity pool of polyphonic synthesizer voices.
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

    /// Triggers a note, selecting a free slot or stealing the oldest-quietest active voice with a 5 ms micro-fade.
    pub fn trigger(&mut self, track: TrackId, pitch_midi: u8, velocity: f32, soft_amount: f32, sample_rate_hertz: u32) {
        // Re-striking the exact same pitch on the same track reuses/fades that slot smoothly.
        let same_pitch_slot = self
            .voices
            .iter()
            .position(|voice| voice.is_active() && voice.track == track && voice.pitch_midi == pitch_midi);
        let free_slot = self.voices.iter().position(|voice| !voice.is_active());

        let chosen = same_pitch_slot.or(free_slot).unwrap_or_else(|| self.find_steal_candidate());
        self.voices[chosen].trigger(track, pitch_midi, velocity, soft_amount, sample_rate_hertz);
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
