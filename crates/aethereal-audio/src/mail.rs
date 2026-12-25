//! Mail, requests, performance events, telemetry, and offline bounce vocabulary (ADR-0073 §3).

use crate::ids::{AssetKey, InstrumentId, ReverbId, TrackId};
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain, Str};
use alloc::vec::Vec;

/// Request to create a new mixer track, optionally bound to a loaded instrument.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.create_track")]
pub struct CreateTrack {
    /// Human-readable track name.
    pub name: Str,
    /// Optional instrument assigned to this track; `None` uses the built-in fallback piano.
    pub instrument: Option<InstrumentId>,
}

/// Reply returned when [`CreateTrack`] succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.track_created")]
pub struct TrackCreated {
    /// Newly allocated track handle.
    pub track: TrackId,
}

/// Removes an existing mixer track and silences any active voices on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.remove_track")]
pub struct RemoveTrack {
    /// Track to remove.
    pub track: TrackId,
}

/// Request to load a multi-sample instrument from the host's asset store.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.load_instrument")]
pub struct LoadInstrument {
    /// Stable asset key, for example `"piano/salamander-grand"`.
    pub asset: AssetKey,
}

/// Metadata summarizing a loaded instrument bank.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.instrument_summary")]
pub struct InstrumentSummary {
    /// Display name of the instrument.
    pub name: Str,
    /// Number of decoded sample regions.
    pub region_count: u32,
    /// Distinct velocity layers present in the bank.
    pub velocity_layers: u8,
    /// Approximate resident PCM memory footprint in bytes.
    pub memory_bytes: u64,
}

/// Payload returned when [`LoadInstrument`] succeeds.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.instrument_loaded")]
pub struct InstrumentLoaded {
    /// Handle for the loaded instrument.
    pub instrument: InstrumentId,
    /// Summary metadata for UI display.
    pub summary: InstrumentSummary,
}

/// Structured reply to [`LoadInstrument`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.load_instrument_outcome")]
pub enum LoadInstrumentOutcome {
    /// Instrument loaded and ready for track assignment.
    Loaded(InstrumentLoaded),
    /// Instrument could not be loaded.
    Refused(AudioRefused),
}

/// Unloads a previously loaded instrument bank, retiring its memory off the audio thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.unload_instrument")]
pub struct UnloadInstrument {
    /// Instrument handle to unload.
    pub instrument: InstrumentId,
}

/// Request to load and pre-partition a stereo convolution reverb impulse response.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.load_reverb_ir")]
pub struct LoadReverbIr {
    /// Stable asset key for the impulse response.
    pub asset: AssetKey,
}

/// Payload returned when [`LoadReverbIr`] succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.reverb_loaded")]
pub struct ReverbLoaded {
    /// Handle for the loaded reverb impulse response.
    pub reverb: ReverbId,
    /// Length of the impulse response in milliseconds.
    pub duration_millis: u32,
}

/// Structured reply to [`LoadReverbIr`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.load_reverb_outcome")]
pub enum LoadReverbOutcome {
    /// Impulse response loaded and partitioned.
    Loaded(ReverbLoaded),
    /// Impulse response could not be loaded.
    Refused(AudioRefused),
}

/// Structured refusal returned by audio requests when an asset is missing or parameters are invalid.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.refused")]
pub enum AudioRefused {
    /// Requested asset key is not installed in the host asset directory.
    AssetMissing {
        /// Missing asset key.
        asset: AssetKey,
    },
    /// Asset manifest or audio payload failed UTF-8, SFZ, or WAV decoding.
    DecodeFailed {
        /// Asset key that failed to decode.
        asset: AssetKey,
        /// Human-readable decode failure reason.
        reason: Str,
    },
    /// Feature or format is unsupported in this build.
    Unsupported {
        /// Human-readable reason.
        reason: Str,
    },
    /// Time range, sample rate, or parameter is invalid.
    InvalidRange {
        /// Human-readable reason.
        reason: Str,
    },
    /// Active track limit has been reached.
    TrackLimitReached {
        /// Maximum simultaneous tracks supported.
        limit: u32,
    },
    /// Offline bounce failed to render, encode, or store its audio blob.
    BounceFailed {
        /// Human-readable reason.
        reason: Str,
    },
}

/// Triggers a musical note on a track with sample-accurate block offset scheduling.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.note_on")]
pub struct NoteOn {
    /// Target mixer track.
    pub track: TrackId,
    /// MIDI note number (`0..=127`, middle C is `60`).
    pub pitch_midi: u8,
    /// Strike velocity normalized to `0.0..=1.0`.
    pub velocity: f32,
    /// Sample-accurate offset in frames within the next audio block.
    pub offset_frames: u32,
}

/// Releases a sounding musical note on a track.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.note_off")]
pub struct NoteOff {
    /// Target mixer track.
    pub track: TrackId,
    /// MIDI note number (`0..=127`).
    pub pitch_midi: u8,
    /// Key release velocity normalized to `0.0..=1.0`.
    pub release_velocity: f32,
    /// Sample-accurate offset in frames within the next audio block.
    pub offset_frames: u32,
}

/// Continuous or switchable acoustic piano pedal controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.audio.pedal_kind")]
pub enum PedalKind {
    /// Right damper pedal (MIDI CC 64), supporting continuous half-pedaling.
    Sustain,
    /// Middle sostenuto pedal (MIDI CC 66), capturing only keys held when pressed.
    Sostenuto,
    /// Left una corda / soft pedal (MIDI CC 67), attenuating strike level and brightness.
    Soft,
}

/// Updates a pedal position on a track.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.pedal")]
pub struct Pedal {
    /// Target mixer track.
    pub track: TrackId,
    /// Which pedal changed.
    pub kind: PedalKind,
    /// Continuous pedal depth in `0.0..=1.0`.
    pub amount: f32,
    /// Sample-accurate offset in frames within the next audio block.
    pub offset_frames: u32,
}

/// Releases all active notes and clears pedal holds on one track or across all tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.all_notes_off")]
pub struct AllNotesOff {
    /// Specific track to silence, or `None` for every track.
    pub track: Option<TrackId>,
}

/// Subscribes the sender to periodic [`AudioTelemetry`] updates published on `Tick`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.subscribe_telemetry")]
pub struct SubscribeTelemetry;

/// Unsubscribes the sender from [`AudioTelemetry`] updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.unsubscribe_telemetry")]
pub struct UnsubscribeTelemetry;

/// One currently sounding voice reported in [`AudioTelemetry`] for keyboard and score synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.sounding_note")]
pub struct SoundingNote {
    /// Track owning the voice.
    pub track: TrackId,
    /// MIDI pitch of the sounding note.
    pub pitch_midi: u8,
    /// Strike velocity in `0.0..=1.0`.
    pub velocity: f32,
    /// Whether the key is released and currently held only by sustain or sostenuto pedal.
    pub sustained_by_pedal: bool,
}

/// Real-time audio engine telemetry snapshot published at UI frame rate (~60 Hz).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.audio.telemetry")]
pub struct AudioTelemetry {
    /// Whether score transport playback is currently running.
    pub transport_playing: bool,
    /// Current playhead position in microseconds of a beat (`1_000_000` per quarter-note beat).
    pub playhead_beat_micros: u64,
    /// Monotonic count of rendered stereo frames since engine start.
    pub playhead_frames: u64,
    /// Number of currently active polyphonic voices.
    pub active_voices: u16,
    /// Left and right master bus peak levels in decibels full scale (dBFS).
    pub master_peak_decibels: [f32; 2],
    /// Left and right master bus RMS levels in decibels full scale (dBFS).
    pub master_rms_decibels: [f32; 2],
    /// Currently sounding notes for UI highlighting.
    pub sounding_notes: Vec<SoundingNote>,
}

impl Default for AudioTelemetry {
    fn default() -> Self {
        Self {
            transport_playing: false,
            playhead_beat_micros: 0,
            playhead_frames: 0,
            active_voices: 0,
            master_peak_decibels: [-120.0, -120.0],
            master_rms_decibels: [-120.0, -120.0],
            sounding_notes: Vec::new(),
        }
    }
}

/// Request to render the loaded score deterministically offline into a stereo WAV blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.bounce_wav")]
pub struct BounceWav {
    /// Start position in micro-beats (`1_000_000` per quarter-note beat).
    pub start_beat_micros: u64,
    /// Exclusive end position in micro-beats.
    pub end_beat_micros: u64,
    /// Target output sample rate in hertz (for example `48_000`).
    pub sample_rate_hertz: u32,
    /// Extra release and reverb tail rendered after `end_beat_micros`, in milliseconds.
    pub tail_millis: u32,
}

/// Rendered stereo WAV payload returned when [`BounceWav`] succeeds.
#[derive(Debug, Bound)]
#[kind(name = "aether.audio.bounced_wav")]
pub struct BouncedWav {
    /// Complete RIFF/WAVE file bytes stored in the engine's blob arena.
    pub wav: Bytes,
    /// Peak sample amplitude across both channels in decibels full scale (dBFS).
    pub peak_decibels: f32,
    /// Total rendered audio duration including tail, in milliseconds.
    pub duration_millis: u64,
}

/// Structured reply to [`BounceWav`].
#[derive(Debug, Bound)]
#[kind(name = "aether.audio.bounce_wav_outcome")]
pub enum BounceWavOutcome {
    /// Offline bounce completed deterministically.
    Bounced(BouncedWav),
    /// Offline bounce was refused.
    Refused(AudioRefused),
}

/// Constant bitrates (CBR) supported for MPEG-1 Layer III offline bounce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.mp3_bitrate")]
pub enum Mp3Bitrate {
    /// 128 kilobits per second.
    Kilobits128,
    /// 192 kilobits per second.
    Kilobits192,
    /// 256 kilobits per second.
    Kilobits256,
    /// 320 kilobits per second.
    Kilobits320,
}

/// Output container and codec selected for [`BounceAudio`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.export_format")]
pub enum AudioExportFormat {
    /// Uncompressed stereo 16-bit signed integer RIFF/WAVE.
    WavPcm16,
    /// Uncompressed stereo 32-bit IEEE float RIFF/WAVE.
    WavFloat32,
    /// Stereo constant-bitrate MPEG-1 Layer III (MP3).
    Mp3 {
        /// Target constant bitrate.
        bitrate: Mp3Bitrate,
    },
}

/// Request to render the loaded score deterministically offline into WAV or MP3, optionally filtered to a subset of
/// tracks for stem export.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.bounce_audio")]
pub struct BounceAudio {
    /// Start position in micro-beats (`1_000_000` per quarter-note beat).
    pub start_beat_micros: u64,
    /// Exclusive end position in micro-beats.
    pub end_beat_micros: u64,
    /// Target output sample rate in hertz (for example `44_100` or `48_000`; MP3 accepts `32_000`, `44_100`, or
    /// `48_000`).
    pub sample_rate_hertz: u32,
    /// Extra release and reverb tail rendered after `end_beat_micros`, in milliseconds.
    pub tail_millis: u32,
    /// Output audio format and encoding parameters.
    pub format: AudioExportFormat,
    /// Optional track filter for stem export. Empty renders the full mix of all tracks; non-empty renders only the
    /// listed tracks through their strips, SFZ banks, reverb send, and master bus.
    pub tracks: Vec<TrackId>,
}

/// Rendered stereo audio payload returned when [`BounceAudio`] succeeds.
#[derive(Debug, Bound)]
#[kind(name = "aether.audio.bounced_audio")]
pub struct BouncedAudio {
    /// Encoded audio file bytes stored in the engine's blob arena.
    pub bytes: Bytes,
    /// Format the bytes were encoded in.
    pub format: AudioExportFormat,
    /// Peak sample amplitude across both channels in decibels full scale (dBFS).
    pub peak_decibels: f32,
    /// Total rendered audio duration including tail, in milliseconds.
    pub duration_millis: u64,
}

/// Structured reply to [`BounceAudio`].
#[derive(Debug, Bound)]
#[kind(name = "aether.audio.bounce_audio_outcome")]
pub enum BounceAudioOutcome {
    /// Offline bounce completed deterministically.
    Bounced(BouncedAudio),
    /// Offline bounce was refused.
    Refused(AudioRefused),
}
