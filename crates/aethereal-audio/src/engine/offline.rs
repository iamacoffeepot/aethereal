//! Deterministic offline audio rendering and pure-Rust RIFF/WAVE PCM16 & IEEE f32 encoders (ADR-0073 §3).

use crate::engine::mixer_engine::{MixerConfig, MixerEngine};
use crate::engine::reverb::ConvolverIr;
use crate::engine::sfz::SampleBank;
use crate::engine::smoother::{linear_to_decibels, millis_to_frames};
use crate::ids::TrackId;
use crate::mail::PedalKind;
use crate::mixer::{MasterBus, TrackStrip};
use crate::score::{Score, TempoPoint};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

/// Default offline render block size in stereo frames.
const OFFLINE_BLOCK_FRAMES: usize = 256;

/// Default tempo used when a [`Score`] carries an empty tempo map.
const DEFAULT_BEATS_PER_MINUTE: f64 = 120.0;

/// Result of a deterministic offline score render.
#[derive(Debug, Clone)]
pub struct OfflineRender {
    /// Interleaved stereo `[L, R, L, R, ...]` samples in `-1.0..=1.0`.
    pub pcm_interleaved: Vec<f32>,
    /// Sample rate in hertz.
    pub sample_rate_hertz: u32,
    /// Peak sample amplitude across both channels in dBFS.
    pub peak_decibels: f32,
    /// Total rendered duration including release/reverb tail, in milliseconds.
    pub duration_millis: u64,
}

/// Renders `total_frames` of stereo interleaved audio deterministically from `engine` in chunks of `block_frames`.
#[must_use]
pub fn render_offline(engine: &mut MixerEngine, total_frames: usize, block_frames: usize) -> Vec<f32> {
    let chunk = block_frames.max(1);
    let mut output = vec![0.0_f32; total_frames * 2];
    let mut cursor = 0_usize;
    while cursor < total_frames {
        let count = (total_frames - cursor).min(chunk);
        engine.render_block(&mut output[cursor * 2..(cursor + count) * 2]);
        cursor += count;
    }

    output
}

#[derive(Debug, Clone, Copy)]
enum OfflineEventKind {
    NoteOn { track: TrackId, pitch_midi: u8, velocity: f32 },
    NoteOff { track: TrackId, pitch_midi: u8 },
    Pedal { track: TrackId, kind: PedalKind, amount: f32 },
}

#[derive(Debug, Clone, Copy)]
struct OfflineEvent {
    frame: u64,
    priority: u8,
    kind: OfflineEventKind,
}

/// Renders a [`Score`] deterministically over `[start_beat_micros, end_beat_micros]` plus `tail_millis` of release and
/// convolution reverb tail.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::too_many_arguments
)]
pub fn render_score_offline(
    score: &Score,
    config: MixerConfig,
    start_beat_micros: u64,
    end_beat_micros: u64,
    tail_millis: u32,
    master_bus: MasterBus,
    tracks: &[(TrackId, TrackStrip, Option<Arc<SampleBank>>)],
    reverb_ir: Option<Arc<ConvolverIr>>,
) -> OfflineRender {
    let mut engine = MixerEngine::new(config);
    let sample_rate_hertz = engine.sample_rate_hertz();
    let mut discard = |_| {};

    for (track, strip, sample_bank) in tracks {
        let _ = engine.create_track(*track, None);
        engine.set_track_strip(*track, *strip);
        if let Some(bank) = sample_bank {
            engine.set_track_sample_bank(*track, Some(Arc::clone(bank)), &mut discard);
        }
    }
    for score_track in &score.tracks {
        let _ = engine.create_track(score_track.track, None);
    }
    engine.set_master_bus(master_bus);
    engine.set_reverb_ir(reverb_ir, &mut discard);

    let start_seconds = beat_micros_to_seconds(&score.tempo_map, start_beat_micros);
    let end_seconds = beat_micros_to_seconds(&score.tempo_map, end_beat_micros);
    let span_seconds = (end_seconds - start_seconds).max(0.0);
    let score_frames = (span_seconds * f64::from(sample_rate_hertz)).round() as u64;
    let tail_frames = u64::from(millis_to_frames(tail_millis as f32, sample_rate_hertz));
    let total_frames = score_frames.saturating_add(tail_frames) as usize;

    let mut events = Vec::new();
    for score_track in &score.tracks {
        let track = score_track.track;
        for pedal in &score_track.pedals {
            if pedal.beat_micros < start_beat_micros || pedal.beat_micros > end_beat_micros {
                continue;
            }
            let frame = relative_frame(&score.tempo_map, start_seconds, pedal.beat_micros, sample_rate_hertz);
            events.push(OfflineEvent {
                frame,
                priority: 0,
                kind: OfflineEventKind::Pedal { track, kind: pedal.kind, amount: pedal.amount },
            });
        }
        for note in &score_track.notes {
            if note.start_beat_micros < start_beat_micros || note.start_beat_micros >= end_beat_micros {
                continue;
            }
            let on_frame = relative_frame(&score.tempo_map, start_seconds, note.start_beat_micros, sample_rate_hertz);
            let note_end_beat = note.start_beat_micros.saturating_add(note.duration_beat_micros).min(end_beat_micros);
            let off_frame = relative_frame(&score.tempo_map, start_seconds, note_end_beat, sample_rate_hertz)
                .max(on_frame.saturating_add(1));

            events.push(OfflineEvent {
                frame: on_frame,
                priority: 2,
                kind: OfflineEventKind::NoteOn { track, pitch_midi: note.pitch_midi, velocity: note.velocity },
            });
            events.push(OfflineEvent {
                frame: off_frame,
                priority: 1,
                kind: OfflineEventKind::NoteOff { track, pitch_midi: note.pitch_midi },
            });
        }
    }
    events.sort_by_key(|event| (event.frame, event.priority));

    let mut pcm_interleaved = vec![0.0_f32; total_frames * 2];
    let mut event_index = 0_usize;
    let mut frame_cursor = 0_usize;
    while frame_cursor < total_frames {
        let chunk_frames = (total_frames - frame_cursor).min(OFFLINE_BLOCK_FRAMES);
        let chunk_start = frame_cursor as u64;
        let chunk_end = chunk_start + chunk_frames as u64;

        while event_index < events.len() && events[event_index].frame < chunk_end {
            let event = events[event_index];
            let offset_frames = event.frame.saturating_sub(chunk_start) as u32;
            match event.kind {
                OfflineEventKind::NoteOn { track, pitch_midi, velocity } => {
                    engine.note_on(track, pitch_midi, velocity, offset_frames);
                }
                OfflineEventKind::NoteOff { track, pitch_midi } => {
                    engine.note_off(track, pitch_midi, offset_frames);
                }
                OfflineEventKind::Pedal { track, kind, amount } => {
                    engine.pedal(track, kind, amount, offset_frames);
                }
            }
            event_index += 1;
        }

        engine.render_block(&mut pcm_interleaved[frame_cursor * 2..(frame_cursor + chunk_frames) * 2]);
        frame_cursor += chunk_frames;
    }

    let mut peak_linear = 0.0_f32;
    for &sample in &pcm_interleaved {
        let abs = sample.abs();
        if abs > peak_linear {
            peak_linear = abs;
        }
    }

    let duration_millis = (total_frames as u64).saturating_mul(1_000) / u64::from(sample_rate_hertz);

    OfflineRender {
        pcm_interleaved,
        sample_rate_hertz,
        peak_decibels: linear_to_decibels(peak_linear),
        duration_millis,
    }
}

/// Encodes stereo interleaved `f32` samples (`[-1.0, 1.0]`) into a standard 16-bit PCM RIFF/WAVE file.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn encode_wav_pcm16(interleaved_stereo: &[f32], sample_rate_hertz: u32) -> Vec<u8> {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let bytes_per_sample = u32::from(bits_per_sample / 8);
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate_hertz.saturating_mul(u32::from(block_align));
    let sample_count = interleaved_stereo.len() & !1;
    let data_bytes = (sample_count as u32).saturating_mul(bytes_per_sample);
    let riff_size = 36_u32.saturating_add(data_bytes);

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate_hertz.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &sample in &interleaved_stereo[..sample_count] {
        let clamped = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let scaled = (clamped * 32_767.0).round();
        let quantized = scaled.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        out.extend_from_slice(&quantized.to_le_bytes());
    }

    out
}

/// Encodes stereo interleaved `f32` samples into a standard 32-bit IEEE float RIFF/WAVE file.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn encode_wav_f32(interleaved_stereo: &[f32], sample_rate_hertz: u32) -> Vec<u8> {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 32;
    let bytes_per_sample = u32::from(bits_per_sample / 8);
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate_hertz.saturating_mul(u32::from(block_align));
    let sample_count = interleaved_stereo.len() & !1;
    let data_bytes = (sample_count as u32).saturating_mul(bytes_per_sample);
    let riff_size = 36_u32.saturating_add(data_bytes);

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&3_u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate_hertz.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &sample in &interleaved_stereo[..sample_count] {
        let safe = if sample.is_finite() {
            sample
        } else {
            0.0
        };
        out.extend_from_slice(&safe.to_le_bytes());
    }

    out
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn relative_frame(tempo_map: &[TempoPoint], start_seconds: f64, beat_micros: u64, sample_rate_hertz: u32) -> u64 {
    let seconds = (beat_micros_to_seconds(tempo_map, beat_micros) - start_seconds).max(0.0);

    (seconds * f64::from(sample_rate_hertz)).round() as u64
}

#[allow(clippy::cast_precision_loss)]
fn beat_micros_to_seconds(tempo_map: &[TempoPoint], target_beat_micros: u64) -> f64 {
    if tempo_map.is_empty() {
        return (target_beat_micros as f64 / 1_000_000.0) * (60.0 / DEFAULT_BEATS_PER_MINUTE);
    }

    let mut seconds = 0.0_f64;
    let mut cursor_beat = 0_u64;
    let mut current_bpm = DEFAULT_BEATS_PER_MINUTE;

    for point in tempo_map {
        if point.beat_micros >= target_beat_micros {
            break;
        }
        if point.beat_micros > cursor_beat {
            let delta_beats = (point.beat_micros - cursor_beat) as f64 / 1_000_000.0;
            seconds += delta_beats * (60.0 / current_bpm);
            cursor_beat = point.beat_micros;
        }
        if point.beats_per_minute.is_finite() && point.beats_per_minute > 1.0 {
            current_bpm = f64::from(point.beats_per_minute);
        }
    }

    if target_beat_micros > cursor_beat {
        let delta_beats = (target_beat_micros - cursor_beat) as f64 / 1_000_000.0;
        seconds += delta_beats * (60.0 / current_bpm);
    }

    seconds
}
