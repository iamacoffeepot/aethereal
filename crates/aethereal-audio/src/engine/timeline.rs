//! Immutable compiled musical score and piecewise tempo-map clock for live and offline playback (ADR-0073 §3, §7).
//!
//! [`CompiledScore`] flattens a wire [`Score`] into a sorted, immutable event list and a sanitized tempo map off the
//! audio thread. Inside [`MixerEngine::render_block`](crate::MixerEngine::render_block), all cursor lookups and
//! beat-to-frame integrations operate in read-only memory with zero heap allocations.

use crate::ids::TrackId;
use crate::mail::PedalKind;
use crate::score::{Score, TempoPoint};
use alloc::vec::Vec;

/// Default musical tempo in beats per minute used when a score carries no tempo map or lacks a beat-zero anchor.
pub const DEFAULT_BEATS_PER_MINUTE: f32 = 120.0;

/// Minimum sanitized tempo in beats per minute accepted into a [`CompiledScore`].
pub const MIN_BEATS_PER_MINUTE: f32 = 10.0;

/// Maximum sanitized tempo in beats per minute accepted into a [`CompiledScore`].
pub const MAX_BEATS_PER_MINUTE: f32 = 960.0;

/// Micro-beats per quarter-note beat.
const MICROS_PER_BEAT: f64 = 1_000_000.0;

/// Seconds per minute.
const SECONDS_PER_MINUTE: f64 = 60.0;

/// Minimum allowed transport tempo scale multiplier.
const MIN_TEMPO_SCALE: f32 = 0.25;

/// Maximum allowed transport tempo scale multiplier.
const MAX_TEMPO_SCALE: f32 = 4.0;

/// Sub-micro-beat snap threshold so accumulated floating-point ticks land cleanly on exact integer beats.
const FRACTION_SNAP_EPSILON: f64 = 1e-9;

/// Musical event payload stored inside a [`CompiledScore`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimelineEventKind {
    /// Releases a sounding note on `track`.
    NoteOff {
        /// Target track.
        track: TrackId,
        /// MIDI pitch (`0..=127`).
        pitch_midi: u8,
    },
    /// Updates a piano pedal depth on `track`.
    Pedal {
        /// Target track.
        track: TrackId,
        /// Which piano pedal changes.
        kind: PedalKind,
        /// Continuous pedal depth in `0.0..=1.0`.
        amount: f32,
    },
    /// Triggers a note on `track`.
    NoteOn {
        /// Target track.
        track: TrackId,
        /// MIDI pitch (`0..=127`).
        pitch_midi: u8,
        /// Strike velocity in `0.0..=1.0`.
        velocity: f32,
    },
}

impl TimelineEventKind {
    /// Deterministic tie-break order at identical beat positions: `NoteOff` < `Pedal` < `NoteOn`.
    const fn sort_order(self) -> u8 {
        match self {
            Self::NoteOff { .. } => 0,
            Self::Pedal { .. } => 1,
            Self::NoteOn { .. } => 2,
        }
    }
}

/// One timestamped musical event inside a [`CompiledScore`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineEvent {
    /// Event timestamp in micro-beats (`1_000_000` per quarter-note beat).
    pub beat_micros: u64,
    /// Musical action dispatched at `beat_micros`.
    pub kind: TimelineEventKind,
}

/// Real-time-safe compiled representation of a [`Score`] moved across [`AudioBridge`](crate::AudioBridge) by value.
///
/// [`CompiledScore::default`] performs zero heap allocations and runs the transport clock at `120.0` BPM.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CompiledScore {
    tempo_map: Vec<TempoPoint>,
    events: Vec<TimelineEvent>,
}

impl CompiledScore {
    /// Compiles a wire [`Score`] into a sanitized tempo map and sorted event timeline off the audio thread.
    ///
    /// Tempo points are clamped into `10.0..=960.0` BPM, sorted by `beat_micros` (last point wins at duplicate
    /// timestamps), and anchored at beat `0` with `120.0` BPM when non-empty and missing beat `0`. An empty tempo map
    /// stays empty (zero allocation) and evaluates at `120.0` BPM. Zero-duration notes are omitted so paired `NoteOff`
    /// events never precede `NoteOn` at the same beat.
    #[must_use]
    pub fn from_score(score: &Score) -> Self {
        let tempo_map = sanitize_tempo_map(&score.tempo_map);

        let estimated_events: usize = score.tracks.iter().map(|track| track.notes.len() * 2 + track.pedals.len()).sum();
        let mut events = if estimated_events == 0 {
            Vec::new()
        } else {
            Vec::with_capacity(estimated_events)
        };

        for score_track in &score.tracks {
            let track = score_track.track;
            for pedal in &score_track.pedals {
                events.push(TimelineEvent {
                    beat_micros: pedal.beat_micros,
                    kind: TimelineEventKind::Pedal { track, kind: pedal.kind, amount: pedal.amount },
                });
            }

            for note in &score_track.notes {
                let end_beat_micros = note.start_beat_micros.saturating_add(note.duration_beat_micros);
                if end_beat_micros <= note.start_beat_micros {
                    continue;
                }
                events.push(TimelineEvent {
                    beat_micros: note.start_beat_micros,
                    kind: TimelineEventKind::NoteOn { track, pitch_midi: note.pitch_midi, velocity: note.velocity },
                });
                events.push(TimelineEvent {
                    beat_micros: end_beat_micros,
                    kind: TimelineEventKind::NoteOff { track, pitch_midi: note.pitch_midi },
                });
            }
        }

        events.sort_by_key(|event| (event.beat_micros, event.kind.sort_order()));

        Self { tempo_map, events }
    }

    /// Returns `true` when either internal buffer owns a heap allocation that must be retired off the audio thread.
    #[must_use]
    pub const fn has_heap_allocations(&self) -> bool {
        self.tempo_map.capacity() > 0 || self.events.capacity() > 0
    }

    /// Returns `true` when the compiled timeline contains no musical events.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Sanitized, strictly ascending tempo map (empty implies constant `120.0` BPM).
    #[must_use]
    pub fn tempo_map(&self) -> &[TempoPoint] {
        &self.tempo_map
    }

    /// Flattened musical events sorted by `(beat_micros, kind_order)`.
    #[must_use]
    pub fn events(&self) -> &[TimelineEvent] {
        &self.events
    }

    /// Returns the index of the first event at or after `beat_micros` in O(log N) with zero allocations.
    #[must_use]
    pub fn cursor_for_beat(&self, beat_micros: u64) -> usize {
        self.events.partition_point(|event| event.beat_micros < beat_micros)
    }

    /// The events that sound when the score is played from `start_beat_micros` and let go at `end_beat_micros`, in
    /// playback's order.
    ///
    /// A note struck on the last beat is left out, as it would have no length, and a pedal moved on it is kept, for the
    /// tail. A note still held then is released on that beat, ahead of its pedals as any note's end is.
    #[must_use]
    pub fn excerpt(&self, start_beat_micros: u64, end_beat_micros: u64) -> Vec<TimelineEvent> {
        let (first, last) = (self.cursor_for_beat(start_beat_micros), self.cursor_for_beat(end_beat_micros));
        let mut events = self.events.get(first..last).unwrap_or_default().to_vec();

        let mut held: Vec<(TrackId, u8)> = Vec::new();
        for event in &events {
            match event.kind {
                TimelineEventKind::NoteOn { track, pitch_midi, .. } => held.push((track, pitch_midi)),
                TimelineEventKind::NoteOff { track, pitch_midi } => {
                    if let Some(at) = held.iter().position(|key| *key == (track, pitch_midi)) {
                        held.swap_remove(at);
                    }
                }
                TimelineEventKind::Pedal { .. } => {}
            }
        }
        events.extend(held.into_iter().map(|(track, pitch_midi)| TimelineEvent {
            beat_micros: end_beat_micros,
            kind: TimelineEventKind::NoteOff { track, pitch_midi },
        }));

        let on_last_beat = self.events.get(last..).unwrap_or_default().iter();
        let on_last_beat = on_last_beat.take_while(|event| event.beat_micros == end_beat_micros);
        events.extend(on_last_beat.filter(|event| matches!(event.kind, TimelineEventKind::Pedal { .. })));

        events
    }

    /// Advances `(start_beat_micros, start_beat_frac)` across `frames` stereo samples without per-block rounding drift.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn advance_beat_exact(
        &self,
        start_beat_micros: u64,
        start_beat_frac: f64,
        frames: usize,
        sample_rate_hertz: u32,
        tempo_scale: f32,
    ) -> (u64, f64) {
        if frames == 0 || sample_rate_hertz == 0 {
            return (start_beat_micros, sanitize_fraction(start_beat_frac));
        }

        let scale = sanitize_tempo_scale(tempo_scale);
        let mut remaining_seconds = frames as f64 / f64::from(sample_rate_hertz);
        let mut cursor_beat = start_beat_micros;
        let mut cursor_frac = sanitize_fraction(start_beat_frac);

        if self.tempo_map.is_empty() {
            let micros_per_second =
                (f64::from(DEFAULT_BEATS_PER_MINUTE) * scale / SECONDS_PER_MINUTE) * MICROS_PER_BEAT;
            return add_fractional_micros(cursor_beat, cursor_frac + remaining_seconds * micros_per_second);
        }

        let mut tempo_index = self.tempo_index_at(cursor_beat);

        while let Some(next_point) = self.tempo_map.get(tempo_index + 1) {
            let effective_beats_per_minute = f64::from(self.tempo_map[tempo_index].beats_per_minute) * scale;
            let micros_per_second = (effective_beats_per_minute / SECONDS_PER_MINUTE) * MICROS_PER_BEAT;
            let micros_to_next = ((next_point.beat_micros.saturating_sub(cursor_beat)) as f64 - cursor_frac).max(0.0);
            let seconds_to_next = micros_to_next / micros_per_second;
            if remaining_seconds < seconds_to_next {
                return add_fractional_micros(cursor_beat, cursor_frac + remaining_seconds * micros_per_second);
            }
            remaining_seconds -= seconds_to_next;
            cursor_beat = next_point.beat_micros;
            cursor_frac = 0.0;
            tempo_index += 1;
        }

        let effective_beats_per_minute = f64::from(self.tempo_map[tempo_index].beats_per_minute) * scale;
        let micros_per_second = (effective_beats_per_minute / SECONDS_PER_MINUTE) * MICROS_PER_BEAT;

        add_fractional_micros(cursor_beat, cursor_frac + remaining_seconds * micros_per_second)
    }

    /// Computes the exact frame distance from `start_beat_micros` to `end_beat_micros` across all intervening tempo
    /// segments (or `120.0` BPM when `tempo_map` is empty).
    #[must_use]
    pub fn frames_between_beats(
        &self,
        start_beat_micros: u64,
        end_beat_micros: u64,
        sample_rate_hertz: u32,
        tempo_scale: f32,
    ) -> f64 {
        self.frames_between_beats_exact(start_beat_micros, 0.0, end_beat_micros, sample_rate_hertz, tempo_scale)
    }

    /// Computes the exact frame distance from `(start_beat_micros, start_beat_frac)` to `end_beat_micros`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn frames_between_beats_exact(
        &self,
        start_beat_micros: u64,
        start_beat_frac: f64,
        end_beat_micros: u64,
        sample_rate_hertz: u32,
        tempo_scale: f32,
    ) -> f64 {
        if end_beat_micros <= start_beat_micros || sample_rate_hertz == 0 {
            return 0.0;
        }

        let scale = sanitize_tempo_scale(tempo_scale);
        let mut cursor_beat = start_beat_micros;
        let mut cursor_frac = sanitize_fraction(start_beat_frac);

        if self.tempo_map.is_empty() {
            let effective_beats_per_minute = f64::from(DEFAULT_BEATS_PER_MINUTE) * scale;
            let delta_micros = ((end_beat_micros - cursor_beat) as f64 - cursor_frac).max(0.0);
            let seconds = (delta_micros / MICROS_PER_BEAT) * (SECONDS_PER_MINUTE / effective_beats_per_minute);
            return seconds * f64::from(sample_rate_hertz);
        }

        let mut tempo_index = self.tempo_index_at(cursor_beat);
        let mut total_seconds = 0.0_f64;

        while cursor_beat < end_beat_micros {
            let effective_beats_per_minute = f64::from(self.tempo_map[tempo_index].beats_per_minute) * scale;
            let segment_end = self
                .tempo_map
                .get(tempo_index + 1)
                .map_or(end_beat_micros, |next| next.beat_micros.min(end_beat_micros));
            let delta_micros = ((segment_end - cursor_beat) as f64 - cursor_frac).max(0.0);
            total_seconds += (delta_micros / MICROS_PER_BEAT) * (SECONDS_PER_MINUTE / effective_beats_per_minute);
            cursor_beat = segment_end;
            cursor_frac = 0.0;
            tempo_index += 1;
        }

        total_seconds * f64::from(sample_rate_hertz)
    }

    fn tempo_index_at(&self, beat_micros: u64) -> usize {
        self.tempo_map.partition_point(|point| point.beat_micros <= beat_micros).saturating_sub(1)
    }
}

fn sanitize_tempo_map(raw: &[TempoPoint]) -> Vec<TempoPoint> {
    if raw.is_empty() {
        return Vec::new();
    }

    let mut sorted: Vec<TempoPoint> = raw
        .iter()
        .map(|point| TempoPoint {
            beat_micros: point.beat_micros,
            beats_per_minute: sanitize_beats_per_minute(point.beats_per_minute),
        })
        .collect();
    sorted.sort_by_key(|point| point.beat_micros);

    let mut collapsed: Vec<TempoPoint> = Vec::with_capacity(sorted.len() + 1);
    for point in sorted {
        if let Some(last) = collapsed.last_mut() {
            if last.beat_micros == point.beat_micros {
                last.beats_per_minute = point.beats_per_minute;
                continue;
            }
        }
        collapsed.push(point);
    }

    if collapsed.first().is_some_and(|point| point.beat_micros > 0) {
        collapsed.insert(0, TempoPoint { beat_micros: 0, beats_per_minute: DEFAULT_BEATS_PER_MINUTE });
    }

    collapsed
}

fn sanitize_beats_per_minute(beats_per_minute: f32) -> f32 {
    if beats_per_minute.is_finite() {
        beats_per_minute.clamp(MIN_BEATS_PER_MINUTE, MAX_BEATS_PER_MINUTE)
    } else {
        DEFAULT_BEATS_PER_MINUTE
    }
}

fn sanitize_tempo_scale(tempo_scale: f32) -> f64 {
    if tempo_scale.is_finite() {
        f64::from(tempo_scale.clamp(MIN_TEMPO_SCALE, MAX_TEMPO_SCALE))
    } else {
        1.0
    }
}

fn sanitize_fraction(fraction: f64) -> f64 {
    if fraction.is_finite() {
        fraction.clamp(0.0, 1.0 - f64::EPSILON)
    } else {
        0.0
    }
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn add_fractional_micros(base_beat_micros: u64, total_micros: f64) -> (u64, f64) {
    if !total_micros.is_finite() || total_micros <= 0.0 {
        return (base_beat_micros, 0.0);
    }
    if total_micros >= u64::MAX as f64 {
        return (u64::MAX, 0.0);
    }

    let mut whole = total_micros.floor() as u64;
    let mut fraction = (total_micros - whole as f64).max(0.0);
    if fraction >= 1.0 - FRACTION_SNAP_EPSILON {
        whole = whole.saturating_add(1);
        fraction = 0.0;
    }

    (base_beat_micros.saturating_add(whole), fraction)
}
