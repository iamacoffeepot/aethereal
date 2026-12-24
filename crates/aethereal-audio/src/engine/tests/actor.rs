//! End-to-end tests of the [`Audio`] root actor on a headless `aethereal-substrate` `Harness<Desk>` (ADR-0073).

use crate::{
    AllNotesOff, AssetKey, Audio, AudioRefused, AudioSettings, AudioSink, AudioTelemetry, BounceWav, BounceWavOutcome,
    CreateTrack, LoadInstrument, LoadInstrumentOutcome, LoadReverbIr, LoadReverbOutcome, LoadScore, MasterBus, NoteOff,
    NoteOn, Pedal, PedalKind, Score, ScoreNote, ScoreTrack, ScrubMode, ScrubSlice, SetMasterBus, SetTrackStrip,
    SetTransport, SubscribeTelemetry, TempoPoint, TrackCreated, TrackStrip, TransportCommand,
};
use aethereal_actor::{Answered, Fault, Services, Tick, Turn, actor, path};
use aethereal_data::{Plain, text, to_bytes};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Serves, Unbuilt};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;

#[derive(Default)]
struct DeskState {
    sink: RefCell<Option<AudioSink>>,
}

desk!(
    /// Headless desk hosting the [`Audio`] root actor and receiving its [`AudioSink`] end.
    struct AudioDesk(DeskState);
);

impl Serves<AudioSink> for AudioDesk {
    #[allow(clippy::mut_mut, reason = "Desk::Hosting is &mut DeskState")]
    fn serve(hosting: &mut &mut DeskState, sink: AudioSink) {
        *hosting.sink.borrow_mut() = Some(sink);
    }
}

/// Empty configuration kind for [`TelemetrySubscriber`].
#[derive(Debug, Default, Clone, Copy, Plain)]
#[kind(name = "aether.audio.test_subscriber_config")]
struct SubscriberConfig;

/// Tell command asking [`TelemetrySubscriber`] to send [`SubscribeTelemetry`] to [`Audio`].
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.audio.test_subscribe_now")]
struct SubscribeNow;

/// Test actor that speaks `(AudioTelemetry,)` and collects live telemetry published on `Tick`.
#[derive(Debug, Default, Plain)]
#[kind(name = "aether.audio.test_subscriber")]
struct TelemetrySubscriber {
    snapshots: Vec<AudioTelemetry>,
}

#[actor(depends(Audio))]
impl TelemetrySubscriber {
    fn begin(_: SubscriberConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn subscribe_now(&mut self, _: SubscribeNow, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Audio>(())).send(&SubscribeTelemetry)?;

        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn telemetry(&mut self, mail: AudioTelemetry, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.snapshots.push(mail);

        Ok(())
    }
}

impl Bootstrap<AudioDesk> for TelemetrySubscriber {
    const SECTION: &'static str = "subscriber";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, AudioDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), SubscriberConfig)?;

        Ok(())
    }
}

fn audio_harness() -> Result<Harness<AudioDesk>, Unheard> {
    let program = AudioDesk::program()
        .with_cycle::<(Tick,)>()
        .root_with::<Audio>(AudioSettings::default())
        .root::<TelemetrySubscriber>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    harness.settle();

    Ok(harness)
}

#[test]
fn audio_root_actor_handles_tracks_notes_telemetry_scrub_and_offline_bounce() -> Result<(), Unheard> {
    // Catches broken actor wiring, missing Tick telemetry publishing, broken Compute Job bounce, or refusal
    // regressions.
    let mut harness = audio_harness()?;
    let audio = harness.root::<Audio>();
    let subscriber = harness.root::<TelemetrySubscriber>();

    // Subscribe to telemetry via actor speaking AudioTelemetry.
    harness.tell(subscriber, &SubscribeNow)?;
    harness.settle();

    // Create a track and send notes, pedals, mixer strip, master bus, and transport commands.
    let asked_track = harness.ask(audio, &CreateTrack { name: text!("Grand Piano"), instrument: None })?;
    let Answered::Yes(TrackCreated { track }) = harness.answer(asked_track)? else {
        panic!("CreateTrack must answer TrackCreated");
    };

    harness
        .tell(audio, &SetTrackStrip { track, strip: TrackStrip { gain_decibels: -1.5, ..TrackStrip::default() } })?;
    harness.tell(audio, &SetMasterBus { bus: MasterBus::default() })?;
    harness.tell(audio, &SetTransport { state: TransportCommand::Play })?;
    harness.tell(audio, &Pedal { track, kind: PedalKind::Sustain, amount: 1.0, offset_frames: 0 })?;
    harness.tell(audio, &NoteOn { track, pitch_midi: 60, velocity: 0.9, offset_frames: 0 })?;
    harness.tell(audio, &NoteOn { track, pitch_midi: 64, velocity: 0.85, offset_frames: 0 })?;
    harness.settle();

    // Pump the headless AudioSink as the DAC callback would.
    let mut block = vec![0.0_f32; 512 * 2];
    {
        let mut sink_guard = harness.host().kept().sink.borrow_mut();
        let sink = sink_guard.as_mut().expect("bootstrap serves AudioSink");
        sink.process_block(&mut block);
    }

    // Advance one Tick cycle -> Audio drains retire queue and broadcasts AudioTelemetry to subscribers.
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let snapshots = &harness.state(subscriber)?.snapshots;
    assert!(!snapshots.is_empty(), "Audio must publish AudioTelemetry on Tick");
    let latest = snapshots.last().expect("at least one telemetry snapshot");
    assert!(latest.transport_playing);
    assert_eq!(latest.playhead_frames, 512);
    assert_eq!(latest.active_voices, 2);
    assert_eq!(latest.sounding_notes.len(), 2);

    // Load a score, scrub FreezeChord + Release, and run offline BounceWav via Compute Job.
    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 500_000, pitch_midi: 60, velocity: 0.9 },
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 500_000, pitch_midi: 67, velocity: 0.85 },
            ],
            pedals: Vec::new(),
        }],
    };
    let score_blob = harness.put(to_bytes(&score)?)?;
    harness.tell(audio, &LoadScore { score: score_blob })?;
    harness.tell(audio, &AllNotesOff { track: Some(track) })?;
    harness.tell(audio, &ScrubSlice { beat_micros: 100_000, mode: ScrubMode::FreezeChord, solo_track: Some(track) })?;
    harness.tell(audio, &ScrubSlice { beat_micros: 100_000, mode: ScrubMode::Release, solo_track: None })?;
    harness.tell(audio, &NoteOff { track, pitch_midi: 60, release_velocity: 0.5, offset_frames: 0 })?;
    harness.settle();

    let asked_bounce = harness.ask(
        audio,
        &BounceWav { start_beat_micros: 0, end_beat_micros: 1_000_000, sample_rate_hertz: 48_000, tail_millis: 100 },
    )?;
    let Answered::Yes(BounceWavOutcome::Bounced(bounced)) = harness.answer(asked_bounce)? else {
        panic!("BounceWav must succeed with BouncedWav");
    };
    assert_eq!(bounced.duration_millis, 600);
    assert!(bounced.peak_decibels > -40.0);
    let wav_bytes = harness.read(&bounced.wav).expect("bounced WAV blob is readable");
    assert_eq!(&wav_bytes[0..4], b"RIFF");
    assert_eq!(&wav_bytes[8..12], b"WAVE");

    // Verify structured refusals for invalid bounce range and missing assets.
    let asked_bad = harness.ask(
        audio,
        &BounceWav { start_beat_micros: 500_000, end_beat_micros: 500_000, sample_rate_hertz: 48_000, tail_millis: 0 },
    )?;
    assert!(matches!(
        harness.answer(asked_bad)?,
        Answered::Yes(BounceWavOutcome::Refused(AudioRefused::InvalidRange { .. }))
    ));

    let asked_inst = harness.ask(audio, &LoadInstrument { asset: AssetKey::new(text!("piano/salamander")) })?;
    assert!(matches!(
        harness.answer(asked_inst)?,
        Answered::Yes(LoadInstrumentOutcome::Refused(AudioRefused::AssetMissing { .. }))
    ));

    let asked_rev = harness.ask(audio, &LoadReverbIr { asset: AssetKey::new(text!("reverb/concert-hall")) })?;
    assert!(matches!(
        harness.answer(asked_rev)?,
        Answered::Yes(LoadReverbOutcome::Refused(AudioRefused::AssetMissing { .. }))
    ));

    Ok(())
}
