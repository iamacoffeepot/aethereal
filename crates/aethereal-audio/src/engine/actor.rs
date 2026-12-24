//! Host handlers and offline bounce job for the [`Audio`] root actor (ADR-0073 §1, §3).

use crate::engine::bridge::AudioCommand;
use crate::engine::mixer_engine::MixerConfig;
use crate::engine::offline::{encode_wav_pcm16, render_score_offline};
use crate::engine::reverb::ConvolverIr;
use crate::ids::{ReverbId, TrackId};
use crate::mail::{
    AllNotesOff, AudioRefused, AudioTelemetry, BounceWav, BounceWavOutcome, BouncedWav, CreateTrack, LoadInstrument,
    LoadInstrumentOutcome, LoadReverbIr, LoadReverbOutcome, NoteOff, NoteOn, Pedal, RemoveTrack, SubscribeTelemetry,
    TrackCreated, UnloadInstrument, UnsubscribeTelemetry,
};
use crate::mixer::{MasterBus, SetMasterBus, SetTrackStrip, TrackStrip};
use crate::root::{Audio, AudioConfig, Bouncing};
use crate::score::{LoadScore, Score, ScrubMode, ScrubSlice, SetTransport};
use aethereal_actor::{
    Answered, Beginning, Ended, Fault, Given, Job, Later, Level, Resource, Runner, Running, Speaks, Subscribers, Tick,
    Turn,
};
use aethereal_data::{Bound, Budget, from_bytes, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Maximum serialized score payload budget accepted by [`LoadScore`].
const MAX_SCORE_BYTES: usize = 4 << 20;

/// Maximum duration in micro-beats allowed for a single offline WAV bounce (~30 minutes at 120 BPM).
const MAX_BOUNCE_BEAT_SPAN: u64 = 3_600_000_000;

/// Host-side state kept behind a [`Handle`](aethereal_actor::Handle) by [`Audio`].
pub struct AudioState {
    next_track_id: u32,
    next_bounce_serial: u64,
    tracks: BTreeMap<TrackId, TrackStrip>,
    master_bus: MasterBus,
    score: Score,
    reverbs: BTreeMap<ReverbId, Arc<ConvolverIr>>,
    last_scrub_beat_micros: Option<u64>,
    active_scrub_notes: Vec<(TrackId, u8)>,
}

impl Resource for AudioState {}

impl AudioState {
    fn new() -> Self {
        Self {
            next_track_id: 1,
            next_bounce_serial: 1,
            tracks: BTreeMap::new(),
            master_bus: MasterBus::default(),
            score: Score::default(),
            reverbs: BTreeMap::new(),
            last_scrub_beat_micros: None,
            active_scrub_notes: Vec::new(),
        }
    }
}

/// Immutable snapshot handed into a compute [`Job`] to render [`BounceWav`] off the actor turn thread.
struct BounceSnapshot {
    score: Score,
    master_bus: MasterBus,
    track_strips: Vec<(TrackId, TrackStrip)>,
    reverb_ir: Option<Arc<ConvolverIr>>,
}

impl Resource for BounceSnapshot {}

/// Compute job that renders a [`Score`] snapshot deterministically to a stereo PCM16 WAV blob (ADR-0018, ADR-0073 §3).
#[derive(Bound)]
#[kind(name = "aether.audio.bounce_job")]
struct BounceJob {
    snapshot: Given<BounceSnapshot>,
    request: BounceWav,
}

impl Job for BounceJob {
    type Done = BounceWavOutcome;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<BounceWavOutcome, Fault> {
        let snapshot = job.take(self.snapshot)?;
        let config = MixerConfig { sample_rate_hertz: self.request.sample_rate_hertz, ..MixerConfig::default() };
        let rendered = render_score_offline(
            &snapshot.score,
            config,
            self.request.start_beat_micros,
            self.request.end_beat_micros,
            self.request.tail_millis,
            snapshot.master_bus,
            &snapshot.track_strips,
            snapshot.reverb_ir,
        );
        let wav_bytes = encode_wav_pcm16(&rendered.pcm_interleaved, rendered.sample_rate_hertz);
        let wav = job.put(wav_bytes);
        let bounced =
            BouncedWav { wav, peak_decibels: rendered.peak_decibels, duration_millis: rendered.duration_millis };

        Ok(BounceWavOutcome::Bounced(bounced))
    }
}

impl Audio {
    /// Initializes [`Audio`], adopting its boot-handed [`AudioBridge`](crate::AudioBridge) and subscribing to [`Tick`].
    pub fn handle_begin(config: AudioConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let bridge = turn.take(config.bridge)?;
        let state = turn.keep(AudioState::new())?;
        turn.subscribe::<Tick>();

        Ok(Self { bridge, state, subscribers: Subscribers::new(), pending_bounces: BTreeMap::new() })
    }

    /// Drains retired `Arc` assets off the audio thread and publishes latest [`AudioTelemetry`] to subscribers.
    pub fn handle_tick(&mut self, _: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let telemetry = {
            let bridge = turn.open(&mut self.bridge)?;
            let _ = bridge.drain_retired();
            bridge.latest_telemetry()
        };

        if !self.subscribers.references().is_empty() {
            turn.to(&self.subscribers).send(&telemetry)?;
        }

        Ok(())
    }

    /// Creates a new logical mixer track and forwards track activation to [`AudioBridge`](crate::AudioBridge).
    pub fn handle_create_track(
        &mut self,
        request: &CreateTrack,
        turn: &mut Turn<'_, Self>,
    ) -> Result<TrackCreated, Fault> {
        let track = {
            let state = turn.open(&mut self.state)?;
            let id = TrackId::new(state.next_track_id);
            state.next_track_id = state.next_track_id.saturating_add(1);
            state.tracks.insert(id, TrackStrip::default());
            id
        };

        let bridge = turn.open(&mut self.bridge)?;
        let command = AudioCommand::CreateTrack { track, instrument: request.instrument };
        if bridge.send(command).is_err() {
            turn.log(Level::Warn, "audio command ring full while creating track");
        }

        Ok(TrackCreated { track })
    }

    /// Removes a track and releases its sounding voices.
    pub fn handle_remove_track(&mut self, mail: RemoveTrack, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = turn.open(&mut self.state)?;
        state.tracks.remove(&mail.track);

        let bridge = turn.open(&mut self.bridge)?;
        if bridge.send(AudioCommand::RemoveTrack { track: mail.track }).is_err() {
            turn.log(Level::Warn, "audio command ring full while removing track");
        }

        Ok(())
    }

    /// Handles [`LoadInstrument`]; Phase 1 reports `AssetMissing` cleanly until Phase 2 adds `AudioAssetStore`.
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    pub fn handle_load_instrument(
        &mut self,
        request: LoadInstrument,
        _: &mut Turn<'_, Self>,
    ) -> Result<LoadInstrumentOutcome, Fault> {
        let refused = AudioRefused::AssetMissing { asset: request.asset };

        Ok(LoadInstrumentOutcome::Refused(refused))
    }

    /// Handles [`UnloadInstrument`].
    pub fn handle_unload_instrument(&mut self, _: UnloadInstrument, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bridge = turn.open(&mut self.bridge)?;
        let _ = bridge.drain_retired();

        Ok(())
    }

    /// Handles [`LoadReverbIr`]; Phase 1 reports `AssetMissing` cleanly until Phase 2 adds `AudioAssetStore`.
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    pub fn handle_load_reverb_ir(
        &mut self,
        request: LoadReverbIr,
        _: &mut Turn<'_, Self>,
    ) -> Result<LoadReverbOutcome, Fault> {
        let refused = AudioRefused::AssetMissing { asset: request.asset };

        Ok(LoadReverbOutcome::Refused(refused))
    }

    /// Forwards [`NoteOn`] into the lock-free [`AudioBridge`](crate::AudioBridge).
    pub fn handle_note_on(&mut self, mail: NoteOn, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bridge = turn.open(&mut self.bridge)?;
        let command = AudioCommand::NoteOn {
            track: mail.track,
            pitch_midi: mail.pitch_midi,
            velocity: mail.velocity,
            offset_frames: mail.offset_frames,
        };
        if bridge.send(command).is_err() {
            turn.log(Level::Warn, "audio command ring full on NoteOn");
        }

        Ok(())
    }

    /// Forwards [`NoteOff`] into the lock-free [`AudioBridge`](crate::AudioBridge).
    pub fn handle_note_off(&mut self, mail: NoteOff, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bridge = turn.open(&mut self.bridge)?;
        let command =
            AudioCommand::NoteOff { track: mail.track, pitch_midi: mail.pitch_midi, offset_frames: mail.offset_frames };
        if bridge.send(command).is_err() {
            turn.log(Level::Warn, "audio command ring full on NoteOff");
        }

        Ok(())
    }

    /// Forwards [`Pedal`] into the lock-free [`AudioBridge`](crate::AudioBridge).
    pub fn handle_pedal(&mut self, mail: Pedal, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bridge = turn.open(&mut self.bridge)?;
        let command = AudioCommand::Pedal {
            track: mail.track,
            kind: mail.kind,
            amount: mail.amount,
            offset_frames: mail.offset_frames,
        };
        if bridge.send(command).is_err() {
            turn.log(Level::Warn, "audio command ring full on Pedal");
        }

        Ok(())
    }

    /// Forwards [`AllNotesOff`] into the lock-free [`AudioBridge`](crate::AudioBridge).
    pub fn handle_all_notes_off(&mut self, mail: AllNotesOff, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bridge = turn.open(&mut self.bridge)?;
        if bridge.send(AudioCommand::AllNotesOff { track: mail.track }).is_err() {
            turn.log(Level::Warn, "audio command ring full on AllNotesOff");
        }

        Ok(())
    }

    /// Decodes a [`Score`] blob and installs it for scrubbing and offline WAV bounce.
    pub fn handle_load_score(&mut self, mail: &LoadScore, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let raw = turn.read(&mail.score);
        let decoded = from_bytes::<Score>(raw, &mut Budget::new(MAX_SCORE_BYTES));
        match decoded {
            Ok(score) => {
                let state = turn.open(&mut self.state)?;
                state.score = score;
                state.last_scrub_beat_micros = None;
                state.active_scrub_notes.clear();
            }
            Err(_) => {
                turn.log(Level::Warn, "failed to decode LoadScore payload");
            }
        }

        Ok(())
    }

    /// Forwards [`SetTransport`] into the lock-free [`AudioBridge`](crate::AudioBridge).
    pub fn handle_set_transport(&mut self, mail: SetTransport, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bridge = turn.open(&mut self.bridge)?;
        if bridge.send(AudioCommand::SetTransport { command: mail.state }).is_err() {
            turn.log(Level::Warn, "audio command ring full on SetTransport");
        }

        Ok(())
    }

    /// Resolves interactive harmonic scrubbing against the loaded [`Score`] and sends note events to [`AudioBridge`](crate::AudioBridge).
    pub fn handle_scrub_slice(&mut self, mail: ScrubSlice, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let commands = {
            let state = turn.open(&mut self.state)?;
            collect_scrub_commands(state, mail)
        };

        let ring_full = {
            let bridge = turn.open(&mut self.bridge)?;
            let mut full = false;
            for command in commands {
                if bridge.send(command).is_err() {
                    full = true;
                    break;
                }
            }
            full
        };
        if ring_full {
            turn.log(Level::Warn, "audio command ring full on ScrubSlice");
        }

        Ok(())
    }

    /// Updates a track's studio channel strip and forwards it to [`AudioBridge`](crate::AudioBridge).
    pub fn handle_set_track_strip(&mut self, mail: SetTrackStrip, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = turn.open(&mut self.state)?;
        state.tracks.insert(mail.track, mail.strip);

        let bridge = turn.open(&mut self.bridge)?;
        if bridge.send(AudioCommand::SetTrackStrip { track: mail.track, strip: mail.strip }).is_err() {
            turn.log(Level::Warn, "audio command ring full on SetTrackStrip");
        }

        Ok(())
    }

    /// Updates the master bus configuration and forwards it to [`AudioBridge`](crate::AudioBridge).
    pub fn handle_set_master_bus(&mut self, mail: SetMasterBus, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let active_ir = {
            let state = turn.open(&mut self.state)?;
            state.master_bus = mail.bus;
            mail.bus.reverb.and_then(|id| state.reverbs.get(&id).cloned())
        };

        let (bus_full, ir_full) = {
            let bridge = turn.open(&mut self.bridge)?;
            let bus_full = bridge.send(AudioCommand::SetMasterBus { bus: mail.bus }).is_err();
            let ir_full = if mail.bus.reverb.is_none() || active_ir.is_some() {
                bridge.send(AudioCommand::SetReverbIr { ir: active_ir }).is_err()
            } else {
                false
            };
            (bus_full, ir_full)
        };
        if bus_full {
            turn.log(Level::Warn, "audio command ring full on SetMasterBus");
        }
        if ir_full {
            turn.log(Level::Warn, "audio command ring full on SetReverbIr");
        }

        Ok(())
    }

    /// Adds the sender to [`AudioTelemetry`] subscribers and watches its lifecycle.
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    pub fn handle_subscribe_telemetry(
        &mut self,
        _: SubscribeTelemetry,
        turn: &mut Turn<'_, Self, Speaks<(AudioTelemetry,)>>,
    ) -> Result<(), Fault> {
        let subscriber = *turn.from();
        self.subscribers.subscribe(turn, subscriber);

        Ok(())
    }

    /// Removes the sender from [`AudioTelemetry`] subscribers.
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    pub fn handle_unsubscribe_telemetry(
        &mut self,
        _: UnsubscribeTelemetry,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let sender = turn.sender();
        self.subscribers.unsubscribe(sender);

        Ok(())
    }

    /// Drops ended subscribers from the telemetry broadcast list.
    #[allow(clippy::unnecessary_wraps, reason = "actor ended handler returns Result")]
    pub fn handle_ended(&mut self, ended: &Ended, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(ended);

        Ok(())
    }

    /// Dispatches an offline [`BounceWav`] render onto a compute [`Job`].
    pub fn handle_bounce_wav(
        &mut self,
        request: BounceWav,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<BounceWavOutcome>, Fault> {
        let (held, later) = turn.hold();

        let valid_range = request.end_beat_micros > request.start_beat_micros
            && request.end_beat_micros.saturating_sub(request.start_beat_micros) <= MAX_BOUNCE_BEAT_SPAN;
        if !valid_range {
            let refused =
                AudioRefused::InvalidRange { reason: text!("bounce beat range must be positive and bounded") };
            turn.answer(held, &BounceWavOutcome::Refused(refused))?;
            return Ok(later);
        }

        let valid_rate = (8_000..=192_000).contains(&request.sample_rate_hertz);
        if !valid_rate {
            let refused =
                AudioRefused::InvalidRange { reason: text!("bounce sample_rate_hertz must be within 8000..=192000") };
            turn.answer(held, &BounceWavOutcome::Refused(refused))?;
            return Ok(later);
        }

        let (serial, snapshot) = {
            let state = turn.open(&mut self.state)?;
            let serial = state.next_bounce_serial;
            state.next_bounce_serial = state.next_bounce_serial.saturating_add(1);
            let track_strips = state.tracks.iter().map(|(&id, &strip)| (id, strip)).collect();
            let reverb_ir = state.master_bus.reverb.and_then(|id| state.reverbs.get(&id).cloned());
            let snap =
                BounceSnapshot { score: state.score.clone(), master_bus: state.master_bus, track_strips, reverb_ir };
            (serial, snap)
        };

        let snapshot_handle = turn.keep(snapshot)?;
        let snapshot_given = turn.give(snapshot_handle)?;
        let job = BounceJob { snapshot: snapshot_given, request };
        turn.run(&job, &Bouncing { serial })?;
        self.pending_bounces.insert(serial, held);

        Ok(later)
    }

    /// Completes a pending [`BounceWav`] request when its compute [`Job`] finishes.
    pub fn handle_bounced(
        &mut self,
        (answered, Bouncing { serial }): (Answered<BounceWavOutcome>, Bouncing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending_bounces.remove(&serial) else {
            return Ok(());
        };
        let outcome = match answered {
            Answered::Yes(done) => done,
            Answered::No(_) => BounceWavOutcome::Refused(AudioRefused::BounceFailed {
                reason: text!("offline bounce job did not complete"),
            }),
        };
        turn.answer(held, &outcome)?;

        Ok(())
    }
}

fn collect_scrub_commands(state: &mut AudioState, mail: ScrubSlice) -> Vec<AudioCommand> {
    let mut commands = Vec::new();
    match mail.mode {
        ScrubMode::Release => {
            for (track, pitch_midi) in state.active_scrub_notes.drain(..) {
                commands.push(AudioCommand::NoteOff { track, pitch_midi, offset_frames: 0 });
            }
            state.last_scrub_beat_micros = None;
        }
        ScrubMode::FreezeChord => {
            let previous: BTreeSet<(TrackId, u8)> = state.active_scrub_notes.iter().copied().collect();
            let mut target: BTreeMap<(TrackId, u8), f32> = BTreeMap::new();
            for score_track in &state.score.tracks {
                if mail.solo_track.is_some_and(|filter| score_track.track != filter) {
                    continue;
                }
                for note in &score_track.notes {
                    let end = note.start_beat_micros.saturating_add(note.duration_beat_micros);
                    let sounding = note.start_beat_micros <= mail.beat_micros && mail.beat_micros < end;
                    if sounding {
                        target
                            .entry((score_track.track, note.pitch_midi))
                            .and_modify(|velocity| *velocity = velocity.max(note.velocity))
                            .or_insert(note.velocity);
                    }
                }
            }

            for &(track, pitch_midi) in &previous {
                if !target.contains_key(&(track, pitch_midi)) {
                    commands.push(AudioCommand::NoteOff { track, pitch_midi, offset_frames: 0 });
                }
            }

            for (&(track, pitch_midi), &velocity) in &target {
                if !previous.contains(&(track, pitch_midi)) {
                    commands.push(AudioCommand::NoteOn { track, pitch_midi, velocity, offset_frames: 0 });
                }
            }

            state.active_scrub_notes.clear();
            state.active_scrub_notes.extend(target.keys().copied());
            state.last_scrub_beat_micros = Some(mail.beat_micros);
        }
        ScrubMode::Crossed => {
            let prev = state.last_scrub_beat_micros.unwrap_or(mail.beat_micros);
            let low = prev.min(mail.beat_micros);
            let high = prev.max(mail.beat_micros);
            for (track, pitch_midi) in state.active_scrub_notes.drain(..) {
                commands.push(AudioCommand::NoteOff { track, pitch_midi, offset_frames: 0 });
            }
            for score_track in &state.score.tracks {
                if let Some(filter) = mail.solo_track {
                    if score_track.track != filter {
                        continue;
                    }
                }
                for note in &score_track.notes {
                    let crossed = note.start_beat_micros >= low && note.start_beat_micros <= high;
                    if crossed {
                        commands.push(AudioCommand::NoteOn {
                            track: score_track.track,
                            pitch_midi: note.pitch_midi,
                            velocity: note.velocity,
                            offset_frames: 0,
                        });
                        state.active_scrub_notes.push((score_track.track, note.pitch_midi));
                    }
                }
            }
            state.last_scrub_beat_micros = Some(mail.beat_micros);
        }
    }

    commands
}

#[cfg(test)]
mod tests {
    use super::{AudioState, collect_scrub_commands};
    use crate::engine::bridge::AudioCommand;
    use crate::ids::TrackId;
    use crate::score::{Score, ScoreNote, ScoreTrack, ScrubMode, ScrubSlice, TempoPoint};
    use alloc::vec;
    use alloc::vec::Vec;

    fn extract_note_events(commands: &[AudioCommand]) -> Vec<(bool, TrackId, u8)> {
        commands
            .iter()
            .filter_map(|cmd| match *cmd {
                AudioCommand::NoteOn { track, pitch_midi, .. } => Some((true, track, pitch_midi)),
                AudioCommand::NoteOff { track, pitch_midi, .. } => Some((false, track, pitch_midi)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn freeze_chord_scrub_diffs_sounding_notes_without_restriking_held_pitches() {
        // Catches redundant NoteOff/NoteOn machine-gunning when scrubbing within a held chord or across overlapping
        // chords, duplicate active entries on overlapping same-pitch notes, and leaked notes on ScrubMode::Release.
        let track_a = TrackId::new(1);
        let track_b = TrackId::new(2);
        let mut state = AudioState::new();
        state.score = Score {
            tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
            tracks: vec![
                ScoreTrack {
                    track: track_a,
                    notes: vec![
                        ScoreNote {
                            start_beat_micros: 0,
                            duration_beat_micros: 1_000_000,
                            pitch_midi: 60,
                            velocity: 0.8,
                        },
                        ScoreNote {
                            start_beat_micros: 0,
                            duration_beat_micros: 500_000,
                            pitch_midi: 60,
                            velocity: 0.95,
                        },
                        ScoreNote {
                            start_beat_micros: 0,
                            duration_beat_micros: 500_000,
                            pitch_midi: 64,
                            velocity: 0.75,
                        },
                        ScoreNote {
                            start_beat_micros: 500_000,
                            duration_beat_micros: 500_000,
                            pitch_midi: 67,
                            velocity: 0.85,
                        },
                    ],
                    pedals: Vec::new(),
                },
                ScoreTrack {
                    track: track_b,
                    notes: vec![ScoreNote {
                        start_beat_micros: 0,
                        duration_beat_micros: 1_000_000,
                        pitch_midi: 48,
                        velocity: 0.7,
                    }],
                    pedals: Vec::new(),
                },
            ],
        };

        // Initial FreezeChord on solo track A triggers deduplicated chord {60, 64}.
        let initial = collect_scrub_commands(
            &mut state,
            ScrubSlice { beat_micros: 100_000, mode: ScrubMode::FreezeChord, solo_track: Some(track_a) },
        );
        assert_eq!(extract_note_events(&initial), vec![(true, track_a, 60), (true, track_a, 64)]);
        assert_eq!(state.active_scrub_notes, vec![(track_a, 60), (track_a, 64)]);

        // Scrubbing to another beat inside the same held chord must emit zero redundant commands.
        let same_chord = collect_scrub_commands(
            &mut state,
            ScrubSlice { beat_micros: 250_000, mode: ScrubMode::FreezeChord, solo_track: Some(track_a) },
        );
        assert!(same_chord.is_empty(), "scrubbing inside the same held chord must not re-strike notes");
        assert_eq!(state.active_scrub_notes, vec![(track_a, 60), (track_a, 64)]);

        // Moving into a partially overlapping chord releases only 64, keeps 60 sounding, and triggers only 67.
        let partial = collect_scrub_commands(
            &mut state,
            ScrubSlice { beat_micros: 600_000, mode: ScrubMode::FreezeChord, solo_track: Some(track_a) },
        );
        assert_eq!(extract_note_events(&partial), vec![(false, track_a, 64), (true, track_a, 67)]);
        assert_eq!(state.active_scrub_notes, vec![(track_a, 60), (track_a, 67)]);

        // Clearing solo_track adds track B pitch 48 without disturbing already-sounding track A notes.
        let unsolo = collect_scrub_commands(
            &mut state,
            ScrubSlice { beat_micros: 600_000, mode: ScrubMode::FreezeChord, solo_track: None },
        );
        assert_eq!(extract_note_events(&unsolo), vec![(true, track_b, 48)]);
        assert_eq!(state.active_scrub_notes, vec![(track_a, 60), (track_a, 67), (track_b, 48)]);

        // ScrubMode::Release silences all remaining active scrub notes and resets scrub memory.
        let release = collect_scrub_commands(
            &mut state,
            ScrubSlice { beat_micros: 600_000, mode: ScrubMode::Release, solo_track: None },
        );
        assert_eq!(
            extract_note_events(&release),
            vec![(false, track_a, 60), (false, track_a, 67), (false, track_b, 48)]
        );
        assert!(state.active_scrub_notes.is_empty());
        assert_eq!(state.last_scrub_beat_micros, None);
    }
}
