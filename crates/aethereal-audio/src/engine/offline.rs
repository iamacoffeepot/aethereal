//! Deterministic offline audio rendering and pure-Rust RIFF/WAVE PCM16 & IEEE f32 encoders (ADR-0073 §3).

use crate::engine::mixer_engine::{MixerConfig, MixerEngine};
use crate::engine::reverb::ConvolverIr;
use crate::engine::sfz::SampleBank;
use crate::engine::smoother::{linear_to_decibels, millis_to_frames};
use crate::engine::timeline::{CompiledScore, TimelineEventKind};
use crate::ids::TrackId;
use crate::mixer::{MasterBus, TrackStrip};
use crate::score::Score;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

/// Default offline render block size in stereo frames.
const OFFLINE_BLOCK_FRAMES: usize = 256;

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

/// Renders a [`Score`] deterministically over `[start_beat_micros, end_beat_micros]` plus `tail_millis` of release and
/// convolution reverb tail across every track in the score.
#[must_use]
#[allow(clippy::too_many_arguments)]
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
    render_score_tracks_offline(
        score,
        config,
        start_beat_micros,
        end_beat_micros,
        tail_millis,
        master_bus,
        tracks,
        reverb_ir,
        &[],
    )
}

/// Renders a [`Score`] deterministically over `[start_beat_micros, end_beat_micros]` plus `tail_millis` of release and
/// convolution reverb tail, optionally filtering to only the tracks listed in `track_filter` (empty renders all tracks).
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::too_many_arguments
)]
pub fn render_score_tracks_offline(
    score: &Score,
    config: MixerConfig,
    start_beat_micros: u64,
    end_beat_micros: u64,
    tail_millis: u32,
    master_bus: MasterBus,
    tracks: &[(TrackId, TrackStrip, Option<Arc<SampleBank>>)],
    reverb_ir: Option<Arc<ConvolverIr>>,
    track_filter: &[TrackId],
) -> OfflineRender {
    let mut engine = MixerEngine::new(config);
    let sample_rate_hertz = engine.sample_rate_hertz();
    let mut discard = |_| {};

    for (track, strip, sample_bank) in tracks {
        if !track_filter.is_empty() && !track_filter.contains(track) {
            continue;
        }
        let _ = engine.create_track(*track, None);
        engine.set_track_strip(*track, *strip);
        if let Some(bank) = sample_bank {
            engine.set_track_sample_bank(*track, Some(Arc::clone(bank)), &mut discard);
        }
    }
    for score_track in &score.tracks {
        if !track_filter.is_empty() && !track_filter.contains(&score_track.track) {
            continue;
        }
        let _ = engine.create_track(score_track.track, None);
    }
    engine.set_master_bus(master_bus);
    engine.set_reverb_ir(reverb_ir, &mut discard);

    let compiled = CompiledScore::from_score(score);
    let score_frames =
        compiled.frames_between_beats(start_beat_micros, end_beat_micros, sample_rate_hertz, 1.0).round() as u64;
    let tail_frames = u64::from(millis_to_frames(tail_millis as f32, sample_rate_hertz));
    let total_frames = score_frames.saturating_add(tail_frames) as usize;
    let events = framed_events(&compiled, start_beat_micros, end_beat_micros, sample_rate_hertz, track_filter);

    let mut pcm_interleaved = vec![0.0_f32; total_frames * 2];
    let mut event_index = 0_usize;
    let mut frame_cursor = 0_usize;
    while frame_cursor < total_frames {
        let chunk_frames = (total_frames - frame_cursor).min(OFFLINE_BLOCK_FRAMES);
        let chunk_start = frame_cursor as u64;
        let chunk_end = chunk_start + chunk_frames as u64;

        while let Some(&(frame, kind)) = events.get(event_index).filter(|(frame, _)| *frame < chunk_end) {
            let offset_frames = frame.saturating_sub(chunk_start) as u32;
            match kind {
                TimelineEventKind::NoteOn { track, pitch_midi, velocity } => {
                    engine.note_on(track, pitch_midi, velocity, offset_frames);
                }
                TimelineEventKind::NoteOff { track, pitch_midi } => {
                    engine.note_off(track, pitch_midi, offset_frames);
                }
                TimelineEventKind::Pedal { track, kind, amount } => {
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

/// What a bounce of `compiled` from `start_beat_micros` to `end_beat_micros` plays of the tracks in `track_filter`, or of
/// all when it is empty: each event of the excerpt, in its order, at the frame it falls on.
///
/// A note is let go a frame after it is struck at the soonest, so one shorter than a frame lasts one.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn framed_events(
    compiled: &CompiledScore,
    start_beat_micros: u64,
    end_beat_micros: u64,
    sample_rate_hertz: u32,
    track_filter: &[TrackId],
) -> Vec<(u64, TimelineEventKind)> {
    let mut events = Vec::new();
    let mut struck: BTreeMap<(TrackId, u8), u64> = BTreeMap::new();
    for event in compiled.excerpt(start_beat_micros, end_beat_micros) {
        let (TimelineEventKind::NoteOn { track, .. }
        | TimelineEventKind::NoteOff { track, .. }
        | TimelineEventKind::Pedal { track, .. }) = event.kind;
        if !track_filter.is_empty() && !track_filter.contains(&track) {
            continue;
        }

        let mut frame =
            compiled.frames_between_beats(start_beat_micros, event.beat_micros, sample_rate_hertz, 1.0).round() as u64;
        match event.kind {
            TimelineEventKind::NoteOn { pitch_midi, .. } => {
                struck.insert((track, pitch_midi), frame);
            }
            TimelineEventKind::NoteOff { pitch_midi, .. } => {
                let soonest = struck.get(&(track, pitch_midi)).map_or(0, |frame| frame.saturating_add(1));
                frame = frame.max(soonest);
            }
            TimelineEventKind::Pedal { .. } => {}
        }
        events.push((frame, event.kind));
    }
    // A release held back a frame goes after what else is on its note's own frame; the rest is in order already.
    events.sort_by_key(|(frame, _)| *frame);

    events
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
        let quantized = quantize_pcm16(sample);
        out.extend_from_slice(&quantized.to_le_bytes());
    }

    out
}

/// Clamps and quantizes one normalized `f32` audio sample into signed 16-bit PCM.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn quantize_pcm16(sample: f32) -> i16 {
    let clamped = if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let scaled = (clamped * 32_767.0).round();

    scaled.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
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
