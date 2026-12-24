//! Real-time native desktop audio output backed by `cpal` (ADR-0073 §6).
//!
//! When a desktop program lists [`Audio`](aethereal_audio::Audio), its bootstrap serves an [`AudioSink`] to the
//! desktop host. [`AudioOutput::open`] queries the system default output device, selects a stream configuration
//! matching the mixer sample rate when available, preallocates a reusable stereo scratch buffer before opening the
//! stream, and moves `(AudioSink, Vec<f32>)` into the `cpal` data callback so zero heap allocations occur on the
//! real-time audio thread.
//!
//! On headless machines or containers without an output device, [`AudioOutput::open`] logs a warning and returns an
//! inactive handle rather than failing desktop startup.

use aethereal_audio::{AudioSink, DEFAULT_MAX_BLOCK_FRAMES};
use core::fmt;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, SizedSample, Stream, SupportedStreamConfig, SupportedStreamConfigRange};
use std::env;
use std::ffi::OsString;
use std::io::{self, Write as _};
use std::path::PathBuf;

/// Number of interleaved stereo `f32` samples preallocated for the `cpal` output callback scratch buffer.
const SCRATCH_SAMPLES: usize = DEFAULT_MAX_BLOCK_FRAMES * 2;

/// Why [`AudioOutput`] is not currently driving a hardware DAC stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioInactiveReason {
    /// The desktop program did not register the `Audio` root actor.
    NotConfigured,
    /// The host reported no default audio output device (for example a headless CI runner or container).
    NoOutputDevice,
    /// The default output device offered no supported sample format or channel layout.
    NoSupportedConfig,
    /// Opening or starting the hardware output stream failed.
    StreamStartFailed,
}

/// Live or inactive native desktop audio output stream (ADR-0073 §6).
///
/// Dropping an active `AudioOutput` stops and closes the underlying `cpal::Stream`.
pub struct AudioOutput {
    state: AudioOutputState,
}

enum AudioOutputState {
    Active { _stream: Stream, sample_rate_hertz: u32, channel_count: u16 },
    Inactive(AudioInactiveReason),
}

impl AudioOutput {
    /// An inactive audio handle holding no hardware stream.
    #[must_use]
    pub const fn inactive(reason: AudioInactiveReason) -> Self {
        Self { state: AudioOutputState::Inactive(reason) }
    }

    /// Opens the system default `cpal` output device for `sink` and starts playback.
    ///
    /// Preallocates the stereo render scratch buffer before building the stream so the real-time callback performs
    /// zero heap allocations. If no audio output device exists or starting the stream fails, logs a warning and
    /// degrades gracefully to an inactive handle.
    #[must_use]
    pub fn open(sink: AudioSink) -> Self {
        let target_sample_rate_hertz = sink.engine().sample_rate_hertz();
        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            log_audio_warning(format_args!(
                "no default audio output device available; continuing without hardware audio"
            ));
            return Self::inactive(AudioInactiveReason::NoOutputDevice);
        };

        let supported: Vec<SupportedStreamConfigRange> = match device.supported_output_configs() {
            Ok(configs) => configs.collect(),
            Err(error) => {
                log_audio_warning(format_args!("could not query audio output configs: {error}"));
                Vec::new()
            }
        };
        let default_config = device.default_output_config().ok();
        let selected = select_output_config(&supported, default_config, target_sample_rate_hertz);
        let Some(selected) = selected else {
            log_audio_warning(format_args!(
                "audio output device offered no supported configuration; continuing without hardware audio"
            ));
            return Self::inactive(AudioInactiveReason::NoSupportedConfig);
        };

        let actual_sample_rate_hertz = selected.config.sample_rate();
        if !selected.rate_matched {
            log_audio_warning(format_args!(
                "audio output device does not support {target_sample_rate_hertz} Hz; using default {actual_sample_rate_hertz} Hz"
            ));
        }

        let channel_count = selected.config.channels();
        let sample_format = selected.config.sample_format();
        let scratch = vec![0.0_f32; SCRATCH_SAMPLES];
        let stream = match build_output_stream_for_config(&device, selected.config, sink, scratch) {
            Ok(stream) => stream,
            Err(error) => {
                log_audio_warning(format_args!(
                    "failed to open audio output stream ({actual_sample_rate_hertz} Hz, {channel_count} ch, {sample_format}): {error}"
                ));
                return Self::inactive(AudioInactiveReason::StreamStartFailed);
            }
        };

        if let Err(error) = stream.play() {
            log_audio_warning(format_args!("failed to start audio output stream: {error}"));
            return Self::inactive(AudioInactiveReason::StreamStartFailed);
        }

        Self {
            state: AudioOutputState::Active {
                _stream: stream,
                sample_rate_hertz: actual_sample_rate_hertz,
                channel_count,
            },
        }
    }

    /// Whether a live hardware output stream is currently running.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self.state, AudioOutputState::Active { .. })
    }

    /// Why this output handle is inactive, or `None` when a live hardware stream is active.
    #[must_use]
    pub const fn inactive_reason(&self) -> Option<AudioInactiveReason> {
        match self.state {
            AudioOutputState::Active { .. } => None,
            AudioOutputState::Inactive(reason) => Some(reason),
        }
    }

    /// Active stream sample rate in hertz, or `None` when inactive.
    #[must_use]
    pub const fn sample_rate_hertz(&self) -> Option<u32> {
        match self.state {
            AudioOutputState::Active { sample_rate_hertz, .. } => Some(sample_rate_hertz),
            AudioOutputState::Inactive(_) => None,
        }
    }

    /// Active stream channel count, or `None` when inactive.
    #[must_use]
    pub const fn channel_count(&self) -> Option<u16> {
        match self.state {
            AudioOutputState::Active { channel_count, .. } => Some(channel_count),
            AudioOutputState::Inactive(_) => None,
        }
    }
}

/// Output stream configuration chosen by [`select_output_config`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedOutputConfig {
    /// Concrete `cpal` stream configuration ready to open.
    pub config: SupportedStreamConfig,
    /// Whether `config.sample_rate()` matches the mixer engine sample rate exactly.
    pub rate_matched: bool,
}

/// Selects the best supported output stream configuration for `target_sample_rate_hertz`.
///
/// Prefers configurations supporting `target_sample_rate_hertz` in stereo `F32`, then stereo `I16` / `U16` / `I32` /
/// `F64`, then any matching channel layout at `target_sample_rate_hertz`. Falls back to `default_config` when no
/// supported range includes the target sample rate.
#[must_use]
pub fn select_output_config(
    supported: &[SupportedStreamConfigRange],
    default_config: Option<SupportedStreamConfig>,
    target_sample_rate_hertz: u32,
) -> Option<SelectedOutputConfig> {
    let mut best: Option<((u8, u8, u16), SupportedStreamConfigRange)> = None;
    for &range in supported {
        if !range.contains_rate(target_sample_rate_hertz) {
            continue;
        }
        let Some(rank) = config_rank(range.channels(), range.sample_format()) else {
            continue;
        };
        let is_better = match best {
            None => true,
            Some((best_rank, _)) => rank < best_rank,
        };
        if is_better {
            best = Some((rank, range));
        }
    }

    if let Some((_, range)) = best {
        if let Some(config) = range.try_with_sample_rate(target_sample_rate_hertz) {
            return Some(SelectedOutputConfig { config, rate_matched: true });
        }
    }

    let fallback = default_config?;
    let _ = config_rank(fallback.channels(), fallback.sample_format())?;
    let rate_matched = fallback.sample_rate() == target_sample_rate_hertz;

    Some(SelectedOutputConfig { config: fallback, rate_matched })
}

/// Renders stereo audio from `sink` into an arbitrary interleaved hardware buffer `out` with zero heap allocations.
///
/// Chunks `out` to at most `scratch.len() / 2` stereo frames per `sink.process_block` call, mapping stereo `(L, R)`
/// onto mono (`0.5 * (L + R)`), stereo (`(L, R)`), or multi-channel (`(L, R)` on channels 0–1 and `0.0` on extra
/// channels). Any trailing partial frame is zeroed cleanly.
pub fn render_into_output_slice<S>(
    sink: &mut AudioSink,
    scratch: &mut [f32],
    out: &mut [S],
    channel_count: usize,
    convert: impl Fn(f32) -> S,
) {
    if channel_count == 0 || out.is_empty() {
        return;
    }

    let max_scratch_frames = scratch.len() / 2;
    if max_scratch_frames == 0 {
        for sample in out {
            *sample = convert(0.0);
        }
        return;
    }

    let total_frames = out.len() / channel_count;
    let mut rendered_frames = 0_usize;
    while rendered_frames < total_frames {
        let frames = (total_frames - rendered_frames).min(max_scratch_frames);
        let stereo_slice = &mut scratch[..frames * 2];
        sink.process_block(stereo_slice);

        let out_start = rendered_frames * channel_count;
        let out_end = (rendered_frames + frames) * channel_count;
        let out_chunk = &mut out[out_start..out_end];

        if channel_count == 1 {
            for frame in 0..frames {
                let left = stereo_slice[frame * 2];
                let right = stereo_slice[frame * 2 + 1];
                out_chunk[frame] = convert(0.5 * (left + right));
            }
        } else if channel_count == 2 {
            for frame in 0..frames {
                let base = frame * 2;
                out_chunk[base] = convert(stereo_slice[base]);
                out_chunk[base + 1] = convert(stereo_slice[base + 1]);
            }
        } else {
            for frame in 0..frames {
                let stereo_base = frame * 2;
                let out_base = frame * channel_count;
                out_chunk[out_base] = convert(stereo_slice[stereo_base]);
                out_chunk[out_base + 1] = convert(stereo_slice[stereo_base + 1]);
                for extra in &mut out_chunk[out_base + 2..out_base + channel_count] {
                    *extra = convert(0.0);
                }
            }
        }

        rendered_frames += frames;
    }

    for trailing in &mut out[total_frames * channel_count..] {
        *trailing = convert(0.0);
    }
}

/// Clamps finite samples into `[-1.0, 1.0]` and replaces `NaN` or infinities with `0.0`.
#[must_use]
pub fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Converts a normalized floating-point sample to signed 16-bit PCM without overflow or wraparound.
#[must_use]
pub fn f32_to_i16(sample: f32) -> i16 {
    let clamped = sanitize_sample(sample);
    let scaled = if clamped < 0.0 {
        clamped * 32_768.0
    } else {
        clamped * 32_767.0
    };

    #[allow(clippy::cast_possible_truncation, reason = "clamped into [-1.0, 1.0] before scaling into i16 bounds")]
    let quantized = scaled.round() as i16;

    quantized
}

/// Converts a normalized floating-point sample to unsigned 16-bit PCM (`0.0 -> 32_768`).
#[must_use]
pub fn f32_to_u16(sample: f32) -> u16 {
    f32_to_i16(sample).cast_unsigned() ^ 0x8000
}

/// Converts a normalized floating-point sample to signed 32-bit PCM without overflow or wraparound.
#[must_use]
pub fn f32_to_i32(sample: f32) -> i32 {
    let clamped = f64::from(sanitize_sample(sample));
    let scaled = if clamped < 0.0 {
        clamped * 2_147_483_648.0
    } else {
        clamped * 2_147_483_647.0
    };

    #[allow(clippy::cast_possible_truncation, reason = "clamped into [-1.0, 1.0] before scaling into i32 bounds")]
    let quantized = scaled.round() as i32;

    quantized
}

/// Converts a normalized floating-point sample to `f64` clamped to `[-1.0, 1.0]`.
#[must_use]
pub fn f32_to_f64(sample: f32) -> f64 {
    f64::from(sanitize_sample(sample))
}

/// Platform convention for the default per-user audio asset directory (`<data_dir>/audio`, ADR-0073 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "each variant is selected by target_os and tested across all platforms")]
enum AudioDataPlatform {
    /// `$HOME/Library/Application Support/Aethereal/audio`.
    MacOs,
    /// `%APPDATA%\Aethereal\audio`.
    Windows,
    /// `$XDG_DATA_HOME/aethereal/audio`, or `$HOME/.local/share/aethereal/audio` when unset, empty, or relative.
    Unix,
}

impl AudioDataPlatform {
    /// The platform this desktop build targets.
    #[cfg(target_os = "macos")]
    pub const CURRENT: Self = Self::MacOs;

    /// The platform this desktop build targets.
    #[cfg(target_os = "windows")]
    pub const CURRENT: Self = Self::Windows;

    /// The platform this desktop build targets.
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub const CURRENT: Self = Self::Unix;

    /// Resolves `<data_dir>/audio` using `var` to read environment variables.
    #[must_use]
    pub fn audio_assets_dir(self, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
        let env_path = |name: &str| var(name).filter(|value| !value.is_empty()).map(PathBuf::from);

        let base = match self {
            Self::MacOs => {
                env_path("HOME").map(|home| home.join("Library").join("Application Support").join("Aethereal"))
            }
            Self::Windows => env_path("APPDATA").map(|roaming| roaming.join("Aethereal")),
            Self::Unix => env_path("XDG_DATA_HOME")
                .filter(|data| data.is_absolute())
                .or_else(|| env_path("HOME").map(|home| home.join(".local").join("share")))
                .map(|data| data.join("aethereal")),
        };

        base.map(|dir| dir.join("audio"))
    }
}

/// Default per-user audio assets directory (`<data_dir>/audio`) when the platform environment provides one.
#[must_use]
pub fn default_audio_assets_dir() -> Option<PathBuf> {
    AudioDataPlatform::CURRENT.audio_assets_dir(|name| env::var_os(name))
}

/// Ranks `(channel_count, sample_format)` where lower tuples are preferred, or `None` if unsupported.
const fn config_rank(channel_count: u16, sample_format: SampleFormat) -> Option<(u8, u8, u16)> {
    if channel_count == 0 {
        return None;
    }

    let format_rank = match sample_format {
        SampleFormat::F32 => 0,
        SampleFormat::I16 => 1,
        SampleFormat::U16 => 2,
        SampleFormat::I32 => 3,
        SampleFormat::F64 => 4,
        _ => return None,
    };

    let channel_rank = if channel_count == 2 {
        0
    } else if channel_count > 2 {
        1
    } else {
        2
    };

    Some((channel_rank, format_rank, channel_count))
}

fn build_output_stream_for_config(
    device: &Device,
    supported: SupportedStreamConfig,
    sink: AudioSink,
    scratch: Vec<f32>,
) -> Result<Stream, cpal::Error> {
    let channel_count = usize::from(supported.channels());
    let stream_config = supported.config();

    match supported.sample_format() {
        SampleFormat::F32 => {
            build_typed_output_stream::<f32, _>(device, stream_config, sink, scratch, channel_count, sanitize_sample)
        }
        SampleFormat::I16 => {
            build_typed_output_stream::<i16, _>(device, stream_config, sink, scratch, channel_count, f32_to_i16)
        }
        SampleFormat::U16 => {
            build_typed_output_stream::<u16, _>(device, stream_config, sink, scratch, channel_count, f32_to_u16)
        }
        SampleFormat::I32 => {
            build_typed_output_stream::<i32, _>(device, stream_config, sink, scratch, channel_count, f32_to_i32)
        }
        SampleFormat::F64 => {
            build_typed_output_stream::<f64, _>(device, stream_config, sink, scratch, channel_count, f32_to_f64)
        }
        other => Err(cpal::Error::with_message(
            cpal::ErrorKind::UnsupportedConfig,
            format!("unsupported audio output sample format: {other}"),
        )),
    }
}

fn build_typed_output_stream<S, F>(
    device: &Device,
    stream_config: cpal::StreamConfig,
    mut sink: AudioSink,
    mut scratch: Vec<f32>,
    channel_count: usize,
    convert: F,
) -> Result<Stream, cpal::Error>
where
    S: SizedSample,
    F: Fn(f32) -> S + Send + 'static,
{
    device.build_output_stream(
        stream_config,
        move |out: &mut [S], _| {
            render_into_output_slice(&mut sink, &mut scratch, out, channel_count, &convert);
        },
        move |error| {
            log_audio_warning(format_args!("audio output stream error: {error}"));
        },
        None,
    )
}

/// Writes a non-panicking warning line to `stderr` (never unwraps or panics on broken pipe).
fn log_audio_warning(message: fmt::Arguments<'_>) {
    let mut stderr = io::stderr();
    let _ = writeln!(stderr, "aethereal-chassis-desktop audio: {message}");
}

#[cfg(test)]
mod tests {
    use super::{
        AudioDataPlatform, AudioInactiveReason, AudioOutput, f32_to_f64, f32_to_i16, f32_to_i32, f32_to_u16,
        render_into_output_slice, sanitize_sample, select_output_config,
    };
    use aethereal_audio::{AudioBridge, AudioCommand, AudioSink, MixerConfig, TrackId, TrackStrip};
    use cpal::{SampleFormat, SupportedBufferSize, SupportedStreamConfig, SupportedStreamConfigRange};
    use std::ffi::OsString;
    use std::path::PathBuf;

    /// Creates a deterministic `AudioSink` with one panned note active so `L != R` and audio energy is non-zero.
    fn panned_sounding_sink(pan_ratio: f32) -> (AudioBridge, AudioSink) {
        let (bridge, sink) = AudioBridge::pair(MixerConfig::default());
        let track = TrackId(1);
        let strip = TrackStrip { pan_ratio, ..TrackStrip::default() };

        assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());
        assert!(bridge.send(AudioCommand::SetTrackStrip { track, strip }).is_ok());
        assert!(bridge.send(AudioCommand::NoteOn { track, pitch_midi: 60, velocity: 0.9, offset_frames: 0 }).is_ok());

        (bridge, sink)
    }

    #[test]
    fn float_stereo_render_matches_audio_sink_process_block_exactly() {
        // Catches channel-indexing or scratch-copy bugs in the stereo f32 callback path.
        let (_ref_bridge, mut ref_sink) = panned_sounding_sink(-0.6);
        let (_out_bridge, mut out_sink) = panned_sounding_sink(-0.6);

        let frames = 128;
        let mut expected = vec![0.0_f32; frames * 2];
        ref_sink.process_block(&mut expected);

        let mut scratch = vec![0.0_f32; 512];
        let mut actual = vec![-9.0_f32; frames * 2];
        render_into_output_slice(&mut out_sink, &mut scratch, &mut actual, 2, sanitize_sample);

        assert_eq!(actual.len(), expected.len());
        assert!(actual.iter().any(|sample| sample.abs() > 1e-4), "expected audible signal");
        for (got, want) in actual.iter().zip(expected.iter()) {
            assert!((got - sanitize_sample(*want)).abs() <= 1e-6);
        }
    }

    #[test]
    fn mono_render_downmixes_left_and_right_average() {
        // Catches mono downmix taking only one channel or summing without 0.5 attenuation.
        let (_ref_bridge, mut ref_sink) = panned_sounding_sink(-0.75);
        let (_out_bridge, mut out_sink) = panned_sounding_sink(-0.75);

        let frames = 96;
        let mut stereo = vec![0.0_f32; frames * 2];
        ref_sink.process_block(&mut stereo);
        assert!(
            stereo.chunks_exact(2).any(|pair| (pair[0] - pair[1]).abs() > 1e-4),
            "panned fixture must have distinct L and R channels"
        );

        let mut scratch = vec![0.0_f32; 256];
        let mut mono = vec![7.0_f32; frames];
        render_into_output_slice(&mut out_sink, &mut scratch, &mut mono, 1, sanitize_sample);

        for frame in 0..frames {
            let expected = sanitize_sample(0.5 * (stereo[frame * 2] + stereo[frame * 2 + 1]));
            assert!((mono[frame] - expected).abs() <= 1e-6);
        }
    }

    #[test]
    fn multichannel_render_writes_stereo_pair_and_zeroes_extra_channels() {
        // Catches stale data or mis-strided writes on 4-channel and 6-channel hardware layouts.
        for channel_count in [4_usize, 6_usize] {
            let (_ref_bridge, mut ref_sink) = panned_sounding_sink(0.5);
            let (_out_bridge, mut out_sink) = panned_sounding_sink(0.5);

            let frames = 64;
            let mut stereo = vec![0.0_f32; frames * 2];
            ref_sink.process_block(&mut stereo);

            let mut scratch = vec![0.0_f32; 256];
            let mut out = vec![42.0_f32; frames * channel_count];
            render_into_output_slice(&mut out_sink, &mut scratch, &mut out, channel_count, sanitize_sample);

            for frame in 0..frames {
                let base = frame * channel_count;
                assert!((out[base] - sanitize_sample(stereo[frame * 2])).abs() <= 1e-6);
                assert!((out[base + 1] - sanitize_sample(stereo[frame * 2 + 1])).abs() <= 1e-6);
                for extra_channel in 2..channel_count {
                    assert_eq!(out[base + extra_channel], 0.0, "extra channel {extra_channel} must be silent");
                }
            }
        }
    }

    #[test]
    fn pcm_sample_conversions_stay_bounded_monotonic_and_nan_safe() {
        // Catches integer wraparound at +1.0 / out-of-range inputs and NaN propagation.
        assert_eq!(f32_to_i16(-2.0), i16::MIN);
        assert_eq!(f32_to_i16(-1.0), i16::MIN);
        assert_eq!(f32_to_i16(0.0), 0);
        assert_eq!(f32_to_i16(1.0), i16::MAX);
        assert_eq!(f32_to_i16(2.0), i16::MAX);
        assert_eq!(f32_to_i16(f32::NAN), 0);
        assert_eq!(f32_to_i16(f32::INFINITY), 0);
        assert_eq!(f32_to_i16(f32::NEG_INFINITY), 0);

        assert_eq!(f32_to_u16(-2.0), u16::MIN);
        assert_eq!(f32_to_u16(-1.0), u16::MIN);
        assert_eq!(f32_to_u16(0.0), 32_768);
        assert_eq!(f32_to_u16(1.0), u16::MAX);
        assert_eq!(f32_to_u16(2.0), u16::MAX);
        assert_eq!(f32_to_u16(f32::NAN), 32_768);

        assert_eq!(f32_to_i32(-1.0), i32::MIN);
        assert_eq!(f32_to_i32(0.0), 0);
        assert_eq!(f32_to_i32(1.0), i32::MAX);
        assert_eq!(f32_to_i32(f32::NAN), 0);

        assert_eq!(f32_to_f64(f32::NAN), 0.0);
        assert_eq!(f32_to_f64(1.5), 1.0);
        assert_eq!(f32_to_f64(-1.5), -1.0);

        let (_i16_bridge, mut i16_sink) = panned_sounding_sink(0.25);
        let mut scratch = vec![0.0_f32; 256];
        let mut signed_pcm = vec![0_i16; 128 * 2];
        render_into_output_slice(&mut i16_sink, &mut scratch, &mut signed_pcm, 2, f32_to_i16);
        assert!(signed_pcm.iter().any(|&sample| sample != 0), "i16 output must carry audible signal");

        let (_u16_bridge, mut u16_sink) = panned_sounding_sink(0.25);
        let mut unsigned_pcm = vec![0_u16; 128 * 2];
        render_into_output_slice(&mut u16_sink, &mut scratch, &mut unsigned_pcm, 2, f32_to_u16);
        assert!(unsigned_pcm.iter().any(|&sample| sample != 32_768), "u16 output must deviate from equilibrium");
    }

    #[test]
    fn oversized_buffer_chunks_seamlessly_across_scratch_boundaries() {
        // Catches slice-bounds panics or dropped tail frames when an OS driver supplies more frames than scratch.
        let (_ref_bridge, mut ref_sink) = panned_sounding_sink(-0.3);
        let (_chunk_bridge, mut chunk_sink) = panned_sounding_sink(-0.3);

        let total_frames = 53;
        let mut expected = vec![0.0_f32; total_frames * 2];
        ref_sink.process_block(&mut expected);

        // Scratch holds only 16 stereo frames, forcing 4 iterations (16 + 16 + 16 + 5 = 53 frames).
        let mut small_scratch = vec![0.0_f32; 16 * 2];
        let mut actual = vec![0.0_f32; total_frames * 2];
        render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut actual, 2, sanitize_sample);

        assert_eq!(chunk_sink.engine().telemetry().playhead_frames, total_frames as u64);
        for (got, want) in actual.iter().zip(expected.iter()) {
            assert!((got - sanitize_sample(*want)).abs() <= 1e-6);
        }

        // Degenerate shapes must return cleanly without dividing by zero or panicking.
        let mut trailing = vec![9.0_f32; 5];
        render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut trailing, 2, sanitize_sample);
        assert_eq!(trailing[4], 0.0, "trailing partial frame sample must be zeroed");

        let mut empty = Vec::<f32>::new();
        render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut empty, 2, sanitize_sample);
        render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut trailing, 0, sanitize_sample);
    }

    #[test]
    fn select_output_config_prefers_float_stereo_at_target_rate_and_falls_back_gracefully() {
        // Catches broken sample-rate or format ranking when a device exposes multiple config ranges.
        let mono_f32 =
            SupportedStreamConfigRange::new(1, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::F32);
        let signed_stereo =
            SupportedStreamConfigRange::new(2, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::I16);
        let unsigned_stereo =
            SupportedStreamConfigRange::new(2, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::U16);
        let float_stereo =
            SupportedStreamConfigRange::new(2, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::F32);
        let fallback_44100 = SupportedStreamConfig::new(2, 44_100, SupportedBufferSize::Unknown, SampleFormat::F32);

        let chosen = select_output_config(
            &[mono_f32, unsigned_stereo, signed_stereo, float_stereo],
            Some(fallback_44100),
            48_000,
        )
        .expect("must select matching config");
        assert!(chosen.rate_matched);
        assert_eq!(chosen.config.channels(), 2);
        assert_eq!(chosen.config.sample_format(), SampleFormat::F32);
        assert_eq!(chosen.config.sample_rate(), 48_000);

        let chosen_i16 =
            select_output_config(&[mono_f32, unsigned_stereo, signed_stereo], Some(fallback_44100), 48_000)
                .expect("must select stereo i16 when stereo f32 is absent");
        assert!(chosen_i16.rate_matched);
        assert_eq!(chosen_i16.config.channels(), 2);
        assert_eq!(chosen_i16.config.sample_format(), SampleFormat::I16);

        let only_44100 =
            SupportedStreamConfigRange::new(2, 44_100, 44_100, SupportedBufferSize::Unknown, SampleFormat::F32);
        let fell_back = select_output_config(&[only_44100], Some(fallback_44100), 48_000)
            .expect("must fall back to default output config when target rate is unavailable");
        assert!(!fell_back.rate_matched);
        assert_eq!(fell_back.config.sample_rate(), 44_100);

        assert!(select_output_config(&[], None, 48_000).is_none());
    }

    #[test]
    fn default_audio_assets_dir_follows_platform_conventions() {
        // Catches missing platform data-dir resolution or accepting relative XDG_DATA_HOME values.
        let env_from = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|&&(key, _)| key == name).map(|&(_, value)| OsString::from(value))
        };

        assert_eq!(
            AudioDataPlatform::MacOs.audio_assets_dir(env_from(&[("HOME", "/Users/someone")])),
            Some(PathBuf::from("/Users/someone/Library/Application Support/Aethereal/audio"))
        );
        assert_eq!(
            AudioDataPlatform::Windows.audio_assets_dir(env_from(&[("APPDATA", "C:\\Roaming")])),
            Some(PathBuf::from("C:\\Roaming").join("Aethereal").join("audio"))
        );
        assert_eq!(
            AudioDataPlatform::Unix
                .audio_assets_dir(env_from(&[("HOME", "/home/someone"), ("XDG_DATA_HOME", "/srv/data")])),
            Some(PathBuf::from("/srv/data/aethereal/audio"))
        );
        assert_eq!(
            AudioDataPlatform::Unix
                .audio_assets_dir(env_from(&[("HOME", "/home/someone"), ("XDG_DATA_HOME", "relative/data")])),
            Some(PathBuf::from("/home/someone/.local/share/aethereal/audio"))
        );
        assert_eq!(AudioDataPlatform::Unix.audio_assets_dir(env_from(&[])), None);
    }

    #[test]
    fn audio_output_open_handles_headless_or_live_host_without_panicking() {
        // Catches desktop startup crashing on headless CI runners with no audio output hardware.
        let inactive = AudioOutput::inactive(AudioInactiveReason::NotConfigured);
        assert!(!inactive.is_active());
        assert_eq!(inactive.inactive_reason(), Some(AudioInactiveReason::NotConfigured));
        assert_eq!(inactive.sample_rate_hertz(), None);
        assert_eq!(inactive.channel_count(), None);

        let (_bridge, sink) = AudioBridge::pair(MixerConfig::default());
        let output = AudioOutput::open(sink);
        if output.is_active() {
            assert_eq!(output.inactive_reason(), None);
            assert!(output.sample_rate_hertz().is_some_and(|rate| rate > 0));
            assert!(output.channel_count().is_some_and(|channels| channels > 0));
        } else {
            assert!(output.inactive_reason().is_some());
        }
        drop(output);
    }
}
