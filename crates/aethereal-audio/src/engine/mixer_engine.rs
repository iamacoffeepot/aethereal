//! Deterministic pure-Rust studio mixer engine with hard real-time invariants (ADR-0073 §2, §4).
//!
//! Inside [`MixerEngine::render_block`], zero heap allocations, zero mutexes, zero syscalls, and zero `Arc` drops
//! occur. All voices, scratch buses, pending event slots, EQ filters, convolution delay lines, and dynamics state
//! are preallocated once inside [`MixerEngine::new`].

use crate::engine::biquad::StereoThreeBandEq;
use crate::engine::dynamics::{StereoBusCompressor, TruePeakLimiter};
use crate::engine::pedal::{PedalAction, TrackPedals};
use crate::engine::reverb::{
    ConvolverIr, DEFAULT_MAX_REVERB_PARTITIONS, DEFAULT_REVERB_PARTITION_FRAMES, PartitionedConvolver,
};
use crate::engine::sfz::{SampleBank, SampleTrigger};
use crate::engine::smoother::{
    METER_DECIBELS_FLOOR, SmoothedValue, decibels_to_linear, linear_to_decibels, millis_to_frames,
};
use crate::engine::synth::{SampleTriggerParams, VoiceNoteInfo, VoicePool, VoiceStage};
use crate::engine::timeline::{CompiledScore, TimelineEventKind};
use crate::ids::{InstrumentId, TrackId};
use crate::mail::{PedalKind, SoundingNote};
use crate::mixer::{MasterBus, TrackStrip};
use crate::score::TransportCommand;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::{FRAC_PI_4, SQRT_2};
use core::mem;

/// Default engine output sample rate in hertz.
pub const DEFAULT_SAMPLE_RATE_HERTZ: u32 = 48_000;

/// Default preallocated polyphonic voice count.
pub const DEFAULT_MAX_VOICES: usize = 128;

/// Default preallocated logical track count.
pub const DEFAULT_MAX_TRACKS: usize = 32;

/// Default internal scratch block size in stereo frames.
pub const DEFAULT_MAX_BLOCK_FRAMES: usize = 4_096;

/// Maximum pending sample-accurate events buffered without heap allocation.
const MAX_SCHEDULED_EVENTS: usize = 1_024;

/// Maximum sounding notes reported per telemetry snapshot without heap allocation.
pub const MAX_TELEMETRY_NOTES: usize = 32;

/// Default parameter smoothing ramp duration in milliseconds.
const PARAMETER_RAMP_MILLIS: f32 = 8.0;

/// Maximum stacked SFZ regions triggered per single note-on or release event without heap allocation.
const MAX_MATCHED_REGIONS: usize = 4;

/// Deterministic non-zero xorshift64* seed for reproducible `lorand`/`hirand` round-robin selection.
const INITIAL_RNG_STATE: u64 = 0x9E37_79B9_7F4A_7C15;

/// Configuration for constructing a [`MixerEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerConfig {
    /// Output sample rate in hertz (default `48_000`).
    pub sample_rate_hertz: u32,
    /// Preallocated polyphonic voice pool size (default `128`).
    pub max_voices: usize,
    /// Preallocated simultaneous track slots (default `32`).
    pub max_tracks: usize,
    /// Partitioned FFT convolution block size in frames (default `128`).
    pub reverb_partition_frames: usize,
    /// Maximum impulse response partitions stored in the frequency-domain delay line (default `512`).
    pub max_reverb_partitions: usize,
    /// Maximum frames processed per internal chunk without allocating (default `4_096`).
    pub max_block_frames: usize,
}

impl Default for MixerConfig {
    fn default() -> Self {
        Self {
            sample_rate_hertz: DEFAULT_SAMPLE_RATE_HERTZ,
            max_voices: DEFAULT_MAX_VOICES,
            max_tracks: DEFAULT_MAX_TRACKS,
            reverb_partition_frames: DEFAULT_REVERB_PARTITION_FRAMES,
            max_reverb_partitions: DEFAULT_MAX_REVERB_PARTITIONS,
            max_block_frames: DEFAULT_MAX_BLOCK_FRAMES,
        }
    }
}

/// Asset displaced on the audio thread that must be dropped on the actor thread via the retire queue.
#[derive(Debug)]
pub enum RetiredAsset {
    /// Previously active convolution reverb impulse response.
    ReverbIr(Arc<ConvolverIr>),
    /// Previously loaded multi-sample instrument bank.
    SampleBank(Arc<SampleBank>),
    /// Previously installed compiled musical score.
    CompiledScore(CompiledScore),
}

/// Fixed-size, `Copy` real-time telemetry record written by [`MixerEngine`] with zero heap allocations.
#[derive(Debug, Clone, Copy)]
pub struct TelemetrySnapshot {
    /// Whether transport playback is active.
    pub transport_playing: bool,
    /// Current playhead position in micro-beats.
    pub playhead_beat_micros: u64,
    /// Total stereo frames rendered since engine start.
    pub playhead_frames: u64,
    /// Number of currently active voices.
    pub active_voices: u16,
    /// Master bus peak levels in dBFS `[left, right]`.
    pub master_peak_decibels: [f32; 2],
    /// Master bus RMS levels in dBFS `[left, right]`.
    pub master_rms_decibels: [f32; 2],
    /// Number of valid entries in `sounding`.
    pub sounding_count: u8,
    /// Fixed-capacity snapshot of currently sounding notes.
    pub sounding: [VoiceNoteInfo; MAX_TELEMETRY_NOTES],
}

impl Default for TelemetrySnapshot {
    fn default() -> Self {
        Self {
            transport_playing: false,
            playhead_beat_micros: 0,
            playhead_frames: 0,
            active_voices: 0,
            master_peak_decibels: [METER_DECIBELS_FLOOR, METER_DECIBELS_FLOOR],
            master_rms_decibels: [METER_DECIBELS_FLOOR, METER_DECIBELS_FLOOR],
            sounding_count: 0,
            sounding: [VoiceNoteInfo::default(); MAX_TELEMETRY_NOTES],
        }
    }
}

impl TelemetrySnapshot {
    /// Converts this fixed-capacity snapshot into the wire [`AudioTelemetry`](crate::AudioTelemetry) message.
    #[must_use]
    pub fn as_wire(&self) -> crate::AudioTelemetry {
        let count = usize::from(self.sounding_count).min(MAX_TELEMETRY_NOTES);
        let mut sounding_notes = Vec::with_capacity(count);
        for info in &self.sounding[..count] {
            sounding_notes.push(SoundingNote {
                track: TrackId::new(info.track_raw),
                pitch_midi: info.pitch_midi,
                velocity: info.velocity,
                sustained_by_pedal: info.sustained_by_pedal,
            });
        }

        crate::AudioTelemetry {
            transport_playing: self.transport_playing,
            playhead_beat_micros: self.playhead_beat_micros,
            playhead_frames: self.playhead_frames,
            active_voices: self.active_voices,
            master_peak_decibels: self.master_peak_decibels,
            master_rms_decibels: self.master_rms_decibels,
            sounding_notes,
        }
    }
}

/// Sample-accurate scheduled event queued inside [`MixerEngine`] without heap allocation.
#[derive(Debug, Clone, Copy)]
enum ScheduledKind {
    NoteOn { track: TrackId, pitch_midi: u8, velocity: f32 },
    NoteOff { track: TrackId, pitch_midi: u8 },
    Pedal { track: TrackId, kind: PedalKind, amount: f32 },
    AllNotesOff { track: Option<TrackId> },
}

#[derive(Debug, Clone, Copy)]
struct ScheduledEvent {
    offset_frames: u32,
    kind: ScheduledKind,
}

/// Computes equal-power stereo pan gains `(left, right)` for a pan ratio in `[-1.0, 1.0]`.
fn equal_power_pan_gains(pan: f32) -> (f32, f32) {
    let pan_angle = (pan + 1.0) * FRAC_PI_4;
    (pan_angle.cos() * SQRT_2, pan_angle.sin() * SQRT_2)
}

/// Preallocated per-track mixer channel slot.
struct TrackSlot {
    active: bool,
    id: TrackId,
    instrument: Option<InstrumentId>,
    sample_bank: Option<Arc<SampleBank>>,
    strip: TrackStrip,
    gain_smoother: SmoothedValue,
    pan_smoother: SmoothedValue,
    cached_pan: f32,
    cached_pan_left: f32,
    cached_pan_right: f32,
    width_smoother: SmoothedValue,
    send_smoother: SmoothedValue,
    eq: StereoThreeBandEq,
    pedals: TrackPedals,
    last_note_velocity: [f32; 128],
}

impl TrackSlot {
    fn inactive(sample_rate_hertz: u32) -> Self {
        let (cached_pan_left, cached_pan_right) = equal_power_pan_gains(0.0);
        Self {
            active: false,
            id: TrackId::new(0),
            instrument: None,
            sample_bank: None,
            strip: TrackStrip::default(),
            gain_smoother: SmoothedValue::new(1.0),
            pan_smoother: SmoothedValue::new(0.0),
            cached_pan: 0.0,
            cached_pan_left,
            cached_pan_right,
            width_smoother: SmoothedValue::new(1.0),
            send_smoother: SmoothedValue::new(0.0),
            eq: StereoThreeBandEq::new(sample_rate_hertz),
            pedals: TrackPedals::new(),
            last_note_velocity: [0.7; 128],
        }
    }

    fn activate(&mut self, id: TrackId, instrument: Option<InstrumentId>) {
        let (cached_pan_left, cached_pan_right) = equal_power_pan_gains(0.0);
        self.active = true;
        self.id = id;
        self.instrument = instrument;
        self.strip = TrackStrip::default();
        self.gain_smoother.snap(1.0);
        self.pan_smoother.snap(0.0);
        self.cached_pan = 0.0;
        self.cached_pan_left = cached_pan_left;
        self.cached_pan_right = cached_pan_right;
        self.width_smoother.snap(1.0);
        self.send_smoother.snap(0.0);
        self.eq.reset();
        self.eq.configure(self.strip.eq);
        self.pedals.reset();
        self.last_note_velocity = [0.7; 128];
    }

    fn apply_strip(&mut self, strip: TrackStrip, ramp_frames: u32) {
        self.strip = strip;
        self.gain_smoother.set_target(decibels_to_linear(strip.gain_decibels), ramp_frames);
        let pan = if strip.pan_ratio.is_finite() {
            strip.pan_ratio.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let width = if strip.stereo_width.is_finite() {
            strip.stereo_width.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.pan_smoother.set_target(pan, ramp_frames);
        self.width_smoother.set_target(width, ramp_frames);
        self.send_smoother.set_target(decibels_to_linear(strip.reverb_send_decibels), ramp_frames);
        self.eq.configure(strip.eq);
    }
}

/// Deterministic real-time studio mixer engine (ADR-0073).
pub struct MixerEngine {
    sample_rate_hertz: u32,
    ramp_frames: u32,
    max_block_frames: usize,
    tracks: Vec<TrackSlot>,
    voices: VoicePool,
    pending_events: Vec<ScheduledEvent>,
    pending_retired: Vec<RetiredAsset>,
    rng_state: u64,
    master_bus: MasterBus,
    master_gain_smoother: SmoothedValue,
    reverb_return_smoother: SmoothedValue,
    convolver: PartitionedConvolver,
    compressor: StereoBusCompressor,
    limiter: TruePeakLimiter,
    track_left: Vec<f32>,
    track_right: Vec<f32>,
    reverb_send_left: Vec<f32>,
    reverb_send_right: Vec<f32>,
    master_left: Vec<f32>,
    master_right: Vec<f32>,
    score: CompiledScore,
    score_cursor: usize,
    transport_playing: bool,
    playhead_beat_micros: u64,
    playhead_beat_frac: f64,
    playhead_frames: u64,
    tempo_scale: f32,
    loop_start_beat_micros: u64,
    loop_end_beat_micros: u64,
    loop_enabled: bool,
    last_telemetry: TelemetrySnapshot,
}

impl MixerEngine {
    /// Creates and preallocates a deterministic [`MixerEngine`].
    #[must_use]
    pub fn new(config: MixerConfig) -> Self {
        let sample_rate_hertz = config.sample_rate_hertz.max(8_000);
        let ramp_frames = millis_to_frames(PARAMETER_RAMP_MILLIS, sample_rate_hertz).max(1);
        let max_block_frames = config.max_block_frames.max(64);
        let max_tracks = config.max_tracks.max(1);
        let mut tracks = Vec::with_capacity(max_tracks);
        for _ in 0..max_tracks {
            tracks.push(TrackSlot::inactive(sample_rate_hertz));
        }

        let max_voices = config.max_voices.max(1);
        let retired_capacity = max_voices.saturating_mul(4).max(256);
        let master_bus = MasterBus::default();
        let convolver =
            PartitionedConvolver::new(sample_rate_hertz, config.reverb_partition_frames, config.max_reverb_partitions);
        let compressor = StereoBusCompressor::new(sample_rate_hertz);
        let limiter = TruePeakLimiter::new(sample_rate_hertz, master_bus.limiter_ceiling_decibels);

        Self {
            sample_rate_hertz,
            ramp_frames,
            max_block_frames,
            tracks,
            voices: VoicePool::new(max_voices),
            pending_events: Vec::with_capacity(MAX_SCHEDULED_EVENTS),
            pending_retired: Vec::with_capacity(retired_capacity),
            rng_state: INITIAL_RNG_STATE,
            master_bus,
            master_gain_smoother: SmoothedValue::new(decibels_to_linear(master_bus.gain_decibels)),
            reverb_return_smoother: SmoothedValue::new(decibels_to_linear(master_bus.reverb_return_decibels)),
            convolver,
            compressor,
            limiter,
            track_left: vec![0.0; max_block_frames],
            track_right: vec![0.0; max_block_frames],
            reverb_send_left: vec![0.0; max_block_frames],
            reverb_send_right: vec![0.0; max_block_frames],
            master_left: vec![0.0; max_block_frames],
            master_right: vec![0.0; max_block_frames],
            score: CompiledScore::default(),
            score_cursor: 0,
            transport_playing: false,
            playhead_beat_micros: 0,
            playhead_beat_frac: 0.0,
            playhead_frames: 0,
            tempo_scale: 1.0,
            loop_start_beat_micros: 0,
            loop_end_beat_micros: 0,
            loop_enabled: false,
            last_telemetry: TelemetrySnapshot::default(),
        }
    }

    /// Output sample rate in hertz.
    #[must_use]
    pub const fn sample_rate_hertz(&self) -> u32 {
        self.sample_rate_hertz
    }

    /// Reconfigures the mixer DSP sample rate in hertz off the real-time audio thread (for example after an OS audio
    /// output device switch changes hardware sample rate).
    pub fn set_sample_rate_hertz(&mut self, sample_rate_hertz: u32) {
        let next_rate = sample_rate_hertz.max(8_000);
        if next_rate == self.sample_rate_hertz {
            return;
        }
        self.sample_rate_hertz = next_rate;
        self.ramp_frames = millis_to_frames(PARAMETER_RAMP_MILLIS, next_rate).max(1);
        for slot in &mut self.tracks {
            slot.eq.set_sample_rate_hertz(next_rate, slot.strip.eq);
        }
        self.convolver.set_sample_rate_hertz(next_rate);
        self.compressor.set_sample_rate_hertz(next_rate);
        self.limiter.set_sample_rate_hertz(next_rate);
    }

    /// Number of currently sounding voices.
    #[must_use]
    pub fn active_voices(&self) -> usize {
        self.voices.active_count()
    }

    /// Latest real-time telemetry snapshot produced by [`Self::render_block`].
    #[must_use]
    pub const fn telemetry(&self) -> TelemetrySnapshot {
        self.last_telemetry
    }

    /// Moves all displaced and finished `Arc` assets out of the engine into `retire` so they drop strictly off-thread.
    pub fn drain_retired(&mut self, retire: &mut impl FnMut(RetiredAsset)) {
        for asset in self.pending_retired.drain(..) {
            retire(asset);
        }
        self.voices.retire_inactive_banks(retire);
    }

    /// Activates a track slot for `track`, returning `false` if all preallocated slots are occupied.
    pub fn create_track(&mut self, track: TrackId, instrument: Option<InstrumentId>) -> bool {
        if let Some(existing) = self.tracks.iter_mut().find(|slot| slot.active && slot.id == track) {
            existing.instrument = instrument;
            return true;
        }

        let Some(free) = self.tracks.iter_mut().find(|slot| !slot.active) else {
            return false;
        };
        free.activate(track, instrument);

        true
    }

    /// Removes `track`, silencing its voices and pushing any displaced `SampleBank` onto `retire`.
    pub fn remove_track(&mut self, track: TrackId, retire: &mut impl FnMut(RetiredAsset)) {
        self.voices.release_all(Some(track));
        if let Some(slot) = self.tracks.iter_mut().find(|slot| slot.active && slot.id == track) {
            slot.active = false;
            slot.pedals.reset();
            if let Some(bank) = slot.sample_bank.take() {
                retire(RetiredAsset::SampleBank(bank));
            }
        }
    }

    /// Replaces the sample bank bound to `track`, retiring any previously installed `Arc<SampleBank>` off-thread.
    pub fn set_track_sample_bank(
        &mut self,
        track: TrackId,
        bank: Option<Arc<SampleBank>>,
        retire: &mut impl FnMut(RetiredAsset),
    ) {
        let Some(slot) = self.tracks.iter_mut().find(|slot| slot.active && slot.id == track) else {
            if let Some(unused) = bank {
                retire(RetiredAsset::SampleBank(unused));
            }
            return;
        };

        if let Some(old) = slot.sample_bank.take() {
            retire(RetiredAsset::SampleBank(old));
        }
        slot.sample_bank = bank;
    }

    /// Updates a track's channel strip with de-clicked parameter ramping.
    pub fn set_track_strip(&mut self, track: TrackId, strip: TrackStrip) {
        if let Some(slot) = self.tracks.iter_mut().find(|slot| slot.active && slot.id == track) {
            slot.apply_strip(strip, self.ramp_frames);
        }
    }

    /// Updates the master bus parameters with de-clicked gain and reverb return ramping.
    pub fn set_master_bus(&mut self, bus: MasterBus) {
        self.master_bus = bus;
        self.master_gain_smoother.set_target(decibels_to_linear(bus.gain_decibels), self.ramp_frames);
        self.reverb_return_smoother.set_target(decibels_to_linear(bus.reverb_return_decibels), self.ramp_frames);
        self.compressor.configure(bus.compressor);
        self.limiter.set_ceiling_decibels(bus.limiter_ceiling_decibels);
    }

    /// Installs or clears the master convolution reverb impulse response, pushing the displaced `Arc<ConvolverIr>`
    /// onto `retire` so it is never dropped on the audio thread.
    pub fn set_reverb_ir(&mut self, ir: Option<Arc<ConvolverIr>>, retire: &mut impl FnMut(RetiredAsset)) {
        if let Some(old) = self.convolver.swap_ir(ir) {
            retire(RetiredAsset::ReverbIr(old));
        }
    }

    /// Queues a sample-accurate note-on event without allocating.
    pub fn note_on(&mut self, track: TrackId, pitch_midi: u8, velocity: f32, offset_frames: u32) {
        self.schedule_event(ScheduledEvent {
            offset_frames,
            kind: ScheduledKind::NoteOn { track, pitch_midi, velocity },
        });
    }

    /// Queues a sample-accurate note-off event without allocating.
    pub fn note_off(&mut self, track: TrackId, pitch_midi: u8, offset_frames: u32) {
        self.schedule_event(ScheduledEvent { offset_frames, kind: ScheduledKind::NoteOff { track, pitch_midi } });
    }

    /// Queues a sample-accurate pedal event without allocating.
    pub fn pedal(&mut self, track: TrackId, kind: PedalKind, amount: f32, offset_frames: u32) {
        self.schedule_event(ScheduledEvent { offset_frames, kind: ScheduledKind::Pedal { track, kind, amount } });
    }

    /// Releases all active notes on `track` (or across all tracks when `None`) and resets pedal holds.
    pub fn all_notes_off(&mut self, track: Option<TrackId>) {
        self.voices.release_all(track);
        for slot in &mut self.tracks {
            if !slot.active {
                continue;
            }
            let matches_track = match track {
                Some(target) => slot.id == target,
                None => true,
            };
            if matches_track {
                slot.pedals.reset();
            }
        }
    }

    /// Installs a [`CompiledScore`] for live transport playback by value, retiring any previously installed score
    /// that owns heap allocations off the audio thread.
    pub fn set_score(&mut self, score: CompiledScore, retire: &mut impl FnMut(RetiredAsset)) {
        let previous = mem::replace(&mut self.score, score);
        if previous.has_heap_allocations() {
            retire(RetiredAsset::CompiledScore(previous));
        }
        if self.transport_playing {
            self.all_notes_off(None);
        }
        self.score_cursor = self.score.cursor_for_beat(self.playhead_beat_micros);
    }

    /// Applies a transport command to the engine's transport state.
    pub fn set_transport(&mut self, command: TransportCommand) {
        match command {
            TransportCommand::Play => self.transport_playing = true,
            TransportCommand::Pause => {
                self.transport_playing = false;
                self.all_notes_off(None);
            }
            TransportCommand::Stop => {
                self.transport_playing = false;
                self.playhead_beat_micros = 0;
                self.playhead_beat_frac = 0.0;
                self.score_cursor = 0;
                self.all_notes_off(None);
            }
            TransportCommand::SeekBeat { beat_micros } => {
                self.all_notes_off(None);
                self.playhead_beat_micros = beat_micros;
                self.playhead_beat_frac = 0.0;
                self.score_cursor = self.score.cursor_for_beat(beat_micros);
            }
            TransportCommand::SetLoop { start_beat_micros, end_beat_micros, enabled } => {
                self.loop_start_beat_micros = start_beat_micros;
                self.loop_end_beat_micros = end_beat_micros;
                self.loop_enabled = enabled;
            }
            TransportCommand::SetTempoScale { ratio } => {
                self.tempo_scale = if ratio.is_finite() {
                    ratio.clamp(0.25, 4.0)
                } else {
                    1.0
                };
            }
        }
    }

    /// Renders stereo interleaved `[L, R, L, R, ...]` samples deterministically with ZERO heap allocations, ZERO
    /// locks, and ZERO `Arc` drops.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn render_block(&mut self, interleaved_stereo: &mut [f32]) {
        let total_frames = interleaved_stereo.len() / 2;
        if total_frames == 0 {
            return;
        }

        let mut peak_left = 0.0_f32;
        let mut peak_right = 0.0_f32;
        let mut sum_sq_left = 0.0_f32;
        let mut sum_sq_right = 0.0_f32;

        let mut rendered = 0_usize;
        while rendered < total_frames {
            let chunk_frames = (total_frames - rendered).min(self.max_block_frames);
            let out_slice = &mut interleaved_stereo[rendered * 2..(rendered + chunk_frames) * 2];
            self.render_chunk(
                chunk_frames,
                out_slice,
                &mut peak_left,
                &mut peak_right,
                &mut sum_sq_left,
                &mut sum_sq_right,
            );
            rendered += chunk_frames;
        }

        self.playhead_frames = self.playhead_frames.saturating_add(total_frames as u64);

        let inv_frames = 1.0 / total_frames as f32;
        let rms_left = (sum_sq_left * inv_frames).sqrt();
        let rms_right = (sum_sq_right * inv_frames).sqrt();
        self.update_telemetry(peak_left, peak_right, rms_left, rms_right);
    }

    fn schedule_event(&mut self, event: ScheduledEvent) {
        push_scheduled_event(&mut self.pending_events, event);
    }

    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn schedule_transport_for_chunk(&mut self, chunk_frames: usize) {
        let loop_active = self.loop_enabled && self.loop_end_beat_micros > self.loop_start_beat_micros;
        let sample_rate_hertz = self.sample_rate_hertz;
        let tempo_scale = self.tempo_scale;
        let mut frame_cursor = 0_usize;
        let mut wrapped_at_cursor = false;

        while frame_cursor < chunk_frames {
            let remaining_frames = chunk_frames - frame_cursor;

            if loop_active && self.playhead_beat_micros >= self.loop_end_beat_micros {
                wrap_playhead_to_loop_start(
                    &self.score,
                    &mut self.playhead_beat_micros,
                    &mut self.playhead_beat_frac,
                    &mut self.score_cursor,
                    &mut self.pending_events,
                    self.loop_start_beat_micros,
                    frame_cursor,
                );
                if wrapped_at_cursor {
                    frame_cursor += 1;
                    wrapped_at_cursor = false;
                    continue;
                }
                wrapped_at_cursor = true;
            }

            let frames_to_loop_end = loop_active.then(|| {
                self.score.frames_between_beats_exact(
                    self.playhead_beat_micros,
                    self.playhead_beat_frac,
                    self.loop_end_beat_micros,
                    sample_rate_hertz,
                    tempo_scale,
                )
            });

            if let Some(frames_left) = frames_to_loop_end.filter(|&frames| frames <= remaining_frames as f64) {
                let raw_seg_frames = (frames_left.round() as usize).min(remaining_frames);
                let tiny_loop =
                    self.playhead_beat_micros == self.loop_start_beat_micros && self.playhead_beat_frac == 0.0;
                let seg_frames = if wrapped_at_cursor || tiny_loop {
                    raw_seg_frames.max(1)
                } else {
                    raw_seg_frames
                };
                let seg_end_frame = frame_cursor + seg_frames;
                let window = SegmentWindow {
                    start_beat_micros: self.playhead_beat_micros,
                    start_beat_frac: self.playhead_beat_frac,
                    end_beat_micros: self.loop_end_beat_micros,
                    end_beat_frac: 0.0,
                    start_frame: frame_cursor,
                    end_frame: seg_end_frame.max(frame_cursor + 1).min(chunk_frames),
                    sample_rate_hertz,
                    tempo_scale,
                };
                schedule_compiled_segment(&self.score, &mut self.score_cursor, &mut self.pending_events, window);

                frame_cursor = seg_end_frame;
                wrap_playhead_to_loop_start(
                    &self.score,
                    &mut self.playhead_beat_micros,
                    &mut self.playhead_beat_frac,
                    &mut self.score_cursor,
                    &mut self.pending_events,
                    self.loop_start_beat_micros,
                    frame_cursor,
                );
                wrapped_at_cursor = seg_frames == 0;
            } else {
                let (next_beat, next_frac) = self.score.advance_beat_exact(
                    self.playhead_beat_micros,
                    self.playhead_beat_frac,
                    remaining_frames,
                    sample_rate_hertz,
                    tempo_scale,
                );
                let window = SegmentWindow {
                    start_beat_micros: self.playhead_beat_micros,
                    start_beat_frac: self.playhead_beat_frac,
                    end_beat_micros: next_beat,
                    end_beat_frac: next_frac,
                    start_frame: frame_cursor,
                    end_frame: chunk_frames,
                    sample_rate_hertz,
                    tempo_scale,
                };
                schedule_compiled_segment(&self.score, &mut self.score_cursor, &mut self.pending_events, window);

                self.playhead_beat_micros = next_beat;
                self.playhead_beat_frac = next_frac;
                frame_cursor = chunk_frames;
            }
        }
    }

    fn render_chunk(
        &mut self,
        chunk_frames: usize,
        out_interleaved: &mut [f32],
        peak_left: &mut f32,
        peak_right: &mut f32,
        sum_sq_left: &mut f32,
        sum_sq_right: &mut f32,
    ) {
        if self.transport_playing {
            self.schedule_transport_for_chunk(chunk_frames);
        }

        self.master_left[..chunk_frames].fill(0.0);
        self.master_right[..chunk_frames].fill(0.0);
        self.reverb_send_left[..chunk_frames].fill(0.0);
        self.reverb_send_right[..chunk_frames].fill(0.0);

        let mut cursor = 0_usize;
        while cursor < chunk_frames {
            self.dispatch_due_events(cursor);

            let next_boundary = self
                .pending_events
                .first()
                .map_or(chunk_frames, |event| (event.offset_frames as usize).min(chunk_frames));
            let segment_end = next_boundary.max(cursor + 1).min(chunk_frames);
            if next_boundary > cursor {
                self.render_tracks_segment(cursor, segment_end);
                cursor = segment_end;
            }
        }

        // Shift remaining future event offsets down by chunk_frames without allocating.
        let chunk_u32 = u32::try_from(chunk_frames).unwrap_or(u32::MAX);
        for event in &mut self.pending_events {
            event.offset_frames = event.offset_frames.saturating_sub(chunk_u32);
        }

        self.convolver.process_stereo(
            &mut self.reverb_send_left[..chunk_frames],
            &mut self.reverb_send_right[..chunk_frames],
            self.master_bus.reverb_predelay_millis,
        );

        for frame in 0..chunk_frames {
            let wet_gain = self.reverb_return_smoother.next_frame();
            let master_gain = self.master_gain_smoother.next_frame();
            let mixed_left = (self.master_left[frame] + self.reverb_send_left[frame] * wet_gain) * master_gain;
            let mixed_right = (self.master_right[frame] + self.reverb_send_right[frame] * wet_gain) * master_gain;

            let (comp_left, comp_right) = self.compressor.process_frame(mixed_left, mixed_right);
            let (out_left, out_right) = self.limiter.process_frame(comp_left, comp_right);

            out_interleaved[frame * 2] = out_left;
            out_interleaved[frame * 2 + 1] = out_right;

            let abs_left = out_left.abs();
            let abs_right = out_right.abs();
            if abs_left > *peak_left {
                *peak_left = abs_left;
            }
            if abs_right > *peak_right {
                *peak_right = abs_right;
            }
            *sum_sq_left += out_left * out_left;
            *sum_sq_right += out_right * out_right;
        }
    }

    fn dispatch_due_events(&mut self, current_frame: usize) {
        let mut consumed = 0_usize;
        while consumed < self.pending_events.len() {
            if (self.pending_events[consumed].offset_frames as usize) > current_frame {
                break;
            }
            let kind = self.pending_events[consumed].kind;
            self.apply_scheduled_kind(kind);
            consumed += 1;
        }

        if consumed > 0 {
            self.pending_events.drain(0..consumed);
        }
    }

    fn apply_scheduled_kind(&mut self, kind: ScheduledKind) {
        match kind {
            ScheduledKind::NoteOn { track, pitch_midi, velocity } => {
                // Auto-activate track slot if the caller skipped CreateTrack in low-level DSP tests.
                if !self.tracks.iter().any(|slot| slot.active && slot.id == track) {
                    let _ = self.create_track(track, None);
                }
                let Some(slot_index) = self.tracks.iter().position(|slot| slot.active && slot.id == track) else {
                    if let Some(old_bank) =
                        self.voices.trigger(track, pitch_midi, velocity, 0.0, self.sample_rate_hertz)
                    {
                        self.push_pending_retired(RetiredAsset::SampleBank(old_bank));
                    }
                    return;
                };

                self.trigger_note_on(slot_index, track, pitch_midi, velocity);
            }
            ScheduledKind::NoteOff { track, pitch_midi } => {
                let slot_index = self.tracks.iter().position(|slot| slot.active && slot.id == track);
                let should_release = match slot_index {
                    Some(index) => self.tracks[index].pedals.key_up(pitch_midi),
                    None => true,
                };
                for voice in self.voices.voices_mut() {
                    let matches = voice.is_active()
                        && !voice.is_release_voice()
                        && voice.track() == track
                        && voice.pitch_midi() == pitch_midi;
                    if !matches {
                        continue;
                    }
                    if should_release {
                        voice.start_release();
                    } else {
                        voice.mark_sustained();
                    }
                }
                if should_release {
                    if let Some(index) = slot_index {
                        self.trigger_release_regions(index, track, pitch_midi);
                    }
                }
            }
            ScheduledKind::Pedal { track, kind, amount } => {
                if !self.tracks.iter().any(|slot| slot.active && slot.id == track) {
                    let _ = self.create_track(track, None);
                }
                let Some(slot_index) = self.tracks.iter().position(|slot| slot.active && slot.id == track) else {
                    return;
                };
                let action = self.tracks[slot_index].pedals.set_pedal(kind, amount);
                match action {
                    PedalAction::None => {}
                    PedalAction::ReleaseUnheldSustain | PedalAction::ReleaseSostenuto => {
                        let mut released_pitches = [false; 128];
                        for voice in self.voices.voices_mut() {
                            if !voice.is_active() || voice.track() != track || voice.is_release_voice() {
                                continue;
                            }
                            if matches!(voice.stage(), VoiceStage::Releasing) {
                                continue;
                            }
                            let pitch = voice.pitch_midi();
                            let held_by_key = self.tracks[slot_index].pedals.is_key_held(pitch);
                            let held_by_pedal = self.tracks[slot_index].pedals.is_pitch_held_by_pedal(pitch);
                            if !held_by_key && !held_by_pedal {
                                voice.start_release();
                                released_pitches[usize::from(pitch.min(127))] = true;
                            }
                        }

                        for (pitch_index, &did_release) in released_pitches.iter().enumerate() {
                            if did_release {
                                let pitch_midi = u8::try_from(pitch_index).unwrap_or(127);
                                self.trigger_release_regions(slot_index, track, pitch_midi);
                            }
                        }
                    }
                }
            }
            ScheduledKind::AllNotesOff { track } => self.all_notes_off(track),
        }
    }

    fn trigger_note_on(&mut self, slot_index: usize, track: TrackId, pitch_midi: u8, velocity: f32) {
        let clamped_velocity = sanitize_note_velocity(velocity);
        let pitch_index = usize::from(pitch_midi.min(127));
        self.tracks[slot_index].pedals.key_down(pitch_midi);
        self.tracks[slot_index].last_note_velocity[pitch_index] = clamped_velocity;

        if self.trigger_bank_regions(slot_index, track, SampleTrigger::Attack, pitch_midi, clamped_velocity) > 0 {
            return;
        }

        let soft_amount = self.tracks[slot_index].pedals.soft_amount();
        if let Some(old_bank) = self.voices.trigger(track, pitch_midi, velocity, soft_amount, self.sample_rate_hertz) {
            self.push_pending_retired(RetiredAsset::SampleBank(old_bank));
        }
    }

    fn trigger_release_regions(&mut self, slot_index: usize, track: TrackId, pitch_midi: u8) {
        let pitch_index = usize::from(pitch_midi.min(127));
        let last_velocity = self.tracks[slot_index].last_note_velocity[pitch_index];
        let _ = self.trigger_bank_regions(slot_index, track, SampleTrigger::Release, pitch_midi, last_velocity);
    }

    fn trigger_bank_regions(
        &mut self,
        slot_index: usize,
        track: TrackId,
        trigger: SampleTrigger,
        pitch_midi: u8,
        velocity: f32,
    ) -> usize {
        if self.tracks[slot_index].sample_bank.is_none() {
            return 0;
        }

        let velocity_midi = velocity_to_midi(velocity);
        let sustain_cc = self.tracks[slot_index].pedals.sustain_cc();
        let soft_amount = self.tracks[slot_index].pedals.soft_amount();
        let random_unit = self.next_random_unit();

        let mut matched = [0_usize; MAX_MATCHED_REGIONS];
        let match_count = self.tracks[slot_index].sample_bank.as_ref().map_or(0, |bank| {
            bank.select_regions(trigger, pitch_midi, velocity_midi, sustain_cc, random_unit, &mut matched)
        });
        if match_count == 0 {
            return 0;
        }

        for &region_index in &matched[..match_count] {
            let choke_group = self.tracks[slot_index]
                .sample_bank
                .as_ref()
                .and_then(|bank| bank.regions.get(region_index))
                .and_then(|region| region.choke_group);
            if let Some(group) = choke_group {
                self.voices.choke_group(track, group, self.sample_rate_hertz);
            }
        }

        let is_release_voice = trigger == SampleTrigger::Release;
        for (layer_index, &region_index) in matched[..match_count].iter().enumerate() {
            let Some(bank) = self.tracks[slot_index].sample_bank.as_ref().map(Arc::clone) else {
                break;
            };
            let displaced = self.voices.trigger_sample(SampleTriggerParams {
                track,
                pitch_midi,
                velocity,
                soft_amount,
                sample_rate_hertz: self.sample_rate_hertz,
                bank,
                region_index,
                is_release_voice,
                allow_same_pitch_reuse: !is_release_voice && layer_index == 0,
            });
            if let Some(old_bank) = displaced {
                self.push_pending_retired(RetiredAsset::SampleBank(old_bank));
            }
        }

        match_count
    }

    fn push_pending_retired(&mut self, asset: RetiredAsset) {
        if self.pending_retired.len() < self.pending_retired.capacity() {
            self.pending_retired.push(asset);
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn next_random_unit(&mut self) -> f32 {
        // Xorshift64* provides deterministic, well-distributed `[0.0, 1.0)` draws with zero heap or OS entropy.
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        let mixed = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let mantissa_bits = (mixed >> 40) as u32;

        (mantissa_bits as f32) * (1.0 / 16_777_216.0)
    }

    fn render_tracks_segment(&mut self, start: usize, end: usize) {
        let any_solo = self.tracks.iter().any(|slot| slot.active && slot.strip.solo);

        for track_slot in &mut self.tracks {
            if !track_slot.active {
                continue;
            }

            let track_id = track_slot.id;
            let audible = !track_slot.strip.muted && (!any_solo || track_slot.strip.solo);

            self.track_left[start..end].fill(0.0);
            self.track_right[start..end].fill(0.0);

            let mut any_voice = false;
            for voice in self.voices.voices_mut() {
                if !voice.is_active() || voice.track() != track_id {
                    continue;
                }
                any_voice = true;
                let half_pedal_damping = track_slot.pedals.half_pedal_damping_for_pitch(voice.pitch_midi());
                for frame in start..end {
                    let (v_left, v_right) = voice.render_frame(half_pedal_damping);
                    self.track_left[frame] += v_left;
                    self.track_right[frame] += v_right;
                }
            }

            for frame in start..end {
                let gain = track_slot.gain_smoother.next_frame();
                let pan = track_slot.pan_smoother.next_frame();
                let width = track_slot.width_smoother.next_frame();
                let send = track_slot.send_smoother.next_frame();

                if !any_voice && !audible {
                    continue;
                }

                let (eq_left, eq_right) = track_slot.eq.process_frame(self.track_left[frame], self.track_right[frame]);
                if !audible {
                    continue;
                }

                let mid = 0.5 * (eq_left + eq_right);
                let side = 0.5 * (eq_left - eq_right) * width;
                let wide_left = mid + side;
                let wide_right = mid - side;

                if pan.to_bits() != track_slot.cached_pan.to_bits() {
                    let (left, right) = equal_power_pan_gains(pan);
                    track_slot.cached_pan = pan;
                    track_slot.cached_pan_left = left;
                    track_slot.cached_pan_right = right;
                }
                let left_pan_gain = track_slot.cached_pan_left;
                let right_pan_gain = track_slot.cached_pan_right;

                let final_left = wide_left * left_pan_gain * gain;
                let final_right = wide_right * right_pan_gain * gain;

                self.master_left[frame] += final_left;
                self.master_right[frame] += final_right;
                self.reverb_send_left[frame] += final_left * send;
                self.reverb_send_right[frame] += final_right * send;
            }
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn update_telemetry(&mut self, peak_left: f32, peak_right: f32, rms_left: f32, rms_right: f32) {
        let mut active_voices = 0_u16;
        let mut sounding_count = 0_usize;
        let mut sounding = [VoiceNoteInfo::default(); MAX_TELEMETRY_NOTES];

        for voice in self.voices.voices() {
            if !voice.is_active() {
                continue;
            }
            active_voices = active_voices.saturating_add(1);
            let is_sounding =
                !voice.is_release_voice() && matches!(voice.stage(), VoiceStage::Held | VoiceStage::SustainedByPedal);
            if is_sounding && sounding_count < MAX_TELEMETRY_NOTES {
                sounding[sounding_count] = voice.note_info();
                sounding_count += 1;
            }
        }

        self.last_telemetry = TelemetrySnapshot {
            transport_playing: self.transport_playing,
            playhead_beat_micros: self.playhead_beat_micros,
            playhead_frames: self.playhead_frames,
            active_voices,
            master_peak_decibels: [linear_to_decibels(peak_left), linear_to_decibels(peak_right)],
            master_rms_decibels: [linear_to_decibels(rms_left), linear_to_decibels(rms_right)],
            sounding_count: sounding_count as u8,
            sounding,
        };
    }
}

fn sanitize_note_velocity(velocity: f32) -> f32 {
    if velocity.is_finite() {
        velocity.clamp(0.01, 1.0)
    } else {
        0.7
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn velocity_to_midi(velocity: f32) -> u8 {
    (sanitize_note_velocity(velocity) * 127.0).round().clamp(1.0, 127.0) as u8
}

#[derive(Debug, Clone, Copy)]
struct SegmentWindow {
    start_beat_micros: u64,
    start_beat_frac: f64,
    end_beat_micros: u64,
    end_beat_frac: f64,
    start_frame: usize,
    end_frame: usize,
    sample_rate_hertz: u32,
    tempo_scale: f32,
}

fn push_scheduled_event(pending_events: &mut Vec<ScheduledEvent>, event: ScheduledEvent) {
    if pending_events.len() >= MAX_SCHEDULED_EVENTS {
        return;
    }
    // Maintain ascending offset order in place without heap allocation.
    let insert_at = pending_events
        .iter()
        .position(|existing| existing.offset_frames > event.offset_frames)
        .unwrap_or(pending_events.len());
    pending_events.insert(insert_at, event);
}

fn wrap_playhead_to_loop_start(
    score: &CompiledScore,
    playhead_beat_micros: &mut u64,
    playhead_beat_frac: &mut f64,
    score_cursor: &mut usize,
    pending_events: &mut Vec<ScheduledEvent>,
    loop_start_beat_micros: u64,
    frame_cursor: usize,
) {
    let offset_frames = u32::try_from(frame_cursor).unwrap_or(u32::MAX);
    push_scheduled_event(
        pending_events,
        ScheduledEvent { offset_frames, kind: ScheduledKind::AllNotesOff { track: None } },
    );
    *playhead_beat_micros = loop_start_beat_micros;
    *playhead_beat_frac = 0.0;
    *score_cursor = score.cursor_for_beat(loop_start_beat_micros);
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn schedule_compiled_segment(
    compiled: &CompiledScore,
    score_cursor: &mut usize,
    pending_events: &mut Vec<ScheduledEvent>,
    window: SegmentWindow,
) {
    let events = compiled.events();
    let max_frame = window.end_frame.saturating_sub(1);

    while *score_cursor < events.len() {
        let event = events[*score_cursor];
        let in_window = event.beat_micros < window.end_beat_micros
            || (window.end_beat_frac > 0.0 && event.beat_micros == window.end_beat_micros);
        if !in_window {
            break;
        }

        if event.beat_micros >= window.start_beat_micros {
            let relative_frames = compiled.frames_between_beats_exact(
                window.start_beat_micros,
                window.start_beat_frac,
                event.beat_micros,
                window.sample_rate_hertz,
                window.tempo_scale,
            );
            let frame_offset =
                window.start_frame.saturating_add(relative_frames.max(0.0).round() as usize).min(max_frame);
            let offset_frames = u32::try_from(frame_offset).unwrap_or(u32::MAX);
            let kind = match event.kind {
                TimelineEventKind::NoteOn { track, pitch_midi, velocity } => {
                    ScheduledKind::NoteOn { track, pitch_midi, velocity }
                }
                TimelineEventKind::NoteOff { track, pitch_midi } => ScheduledKind::NoteOff { track, pitch_midi },
                TimelineEventKind::Pedal { track, kind, amount } => ScheduledKind::Pedal { track, kind, amount },
            };
            push_scheduled_event(pending_events, ScheduledEvent { offset_frames, kind });
        }

        *score_cursor += 1;
    }
}
