//! Musical score, transport, and interactive harmonic scrubbing vocabulary (ADR-0073 §3).

use crate::ids::TrackId;
use crate::mail::PedalKind;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain};
use alloc::vec::Vec;

/// Loads a serialized [`Score`] blob into [`Audio`](crate::Audio) for transport playback, scrubbing, and WAV bounce.
#[derive(Debug, Bound)]
#[kind(name = "aether.audio.load_score")]
pub struct LoadScore {
    /// Plain-encoded [`Score`] bytes carried in the engine's blob arena (ADR-0014).
    pub score: Bytes,
}

/// One tempo change event in a musical score's tempo map.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.tempo_point")]
pub struct TempoPoint {
    /// Beat position in micro-beats (`1_000_000` per quarter-note beat).
    pub beat_micros: u64,
    /// Tempo in quarter-note beats per minute from `beat_micros` onward.
    pub beats_per_minute: f32,
}

/// One timed note inside a [`ScoreTrack`].
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.score_note")]
pub struct ScoreNote {
    /// Note onset position in micro-beats.
    pub start_beat_micros: u64,
    /// Note sounding length in micro-beats.
    pub duration_beat_micros: u64,
    /// MIDI note number (`0..=127`).
    pub pitch_midi: u8,
    /// Strike velocity in `0.0..=1.0`.
    pub velocity: f32,
}

/// One timed pedal automation event inside a [`ScoreTrack`].
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.score_pedal")]
pub struct ScorePedal {
    /// Pedal event position in micro-beats.
    pub beat_micros: u64,
    /// Which piano pedal changes.
    pub kind: PedalKind,
    /// Target pedal depth in `0.0..=1.0`.
    pub amount: f32,
}

/// Timed notes and pedal events belonging to one mixer track in a [`Score`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.audio.score_track")]
pub struct ScoreTrack {
    /// Track receiving these musical events.
    pub track: TrackId,
    /// Notes on this track.
    pub notes: Vec<ScoreNote>,
    /// Pedal events on this track.
    pub pedals: Vec<ScorePedal>,
}

/// Portable musical score containing a tempo map and per-track note and pedal events.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "aether.audio.score")]
pub struct Score {
    /// Tempo map sorted by `beat_micros`; an empty map defaults to 120 BPM.
    pub tempo_map: Vec<TempoPoint>,
    /// Musical tracks in the score.
    pub tracks: Vec<ScoreTrack>,
}

/// Transport control command for score playback.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.transport_command")]
pub enum TransportCommand {
    /// Begins or resumes score playback from the current playhead.
    Play,
    /// Pauses playback while keeping the current playhead position.
    Pause,
    /// Stops playback, releases sounding notes, and rewinds to beat zero.
    Stop,
    /// Moves the playhead to an exact beat position in micro-beats.
    SeekBeat {
        /// Target playhead position in micro-beats.
        beat_micros: u64,
    },
    /// Configures the playback loop region.
    SetLoop {
        /// Loop start in micro-beats.
        start_beat_micros: u64,
        /// Loop end in micro-beats.
        end_beat_micros: u64,
        /// Whether looping is active.
        enabled: bool,
    },
    /// Scales playback tempo (`1.0` is original score tempo).
    SetTempoScale {
        /// Tempo multiplier (`0.25..=4.0`).
        ratio: f32,
    },
}

/// Applies a [`TransportCommand`] to [`Audio`](crate::Audio).
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.set_transport")]
pub struct SetTransport {
    /// Transport command to apply.
    pub state: TransportCommand,
}

/// Interactive harmonic scrubbing mode (ADR-0073 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.audio.scrub_mode")]
pub enum ScrubMode {
    /// Triggers notes whose onsets were crossed since the previous scrub position.
    Crossed,
    /// Auditions every note sounding at `beat_micros` as a sustained harmonic slice.
    FreezeChord,
    /// Releases all active scrub voices cleanly.
    Release,
}

/// Interactive score scrubbing command for hovering chords or dragging a playhead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.scrub_slice")]
pub struct ScrubSlice {
    /// Beat position being inspected, in micro-beats.
    pub beat_micros: u64,
    /// Scrub auditioning mode.
    pub mode: ScrubMode,
    /// Optional track filter so only one part is auditioned.
    pub solo_track: Option<TrackId>,
}
