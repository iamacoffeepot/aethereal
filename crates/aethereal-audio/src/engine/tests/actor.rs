//! End-to-end tests of the [`Audio`] root actor on a headless `aethereal-substrate` `Harness<Desk>` (ADR-0073).

#[cfg(not(target_arch = "wasm32"))]
use super::asset_store::TempAssetDir;
use crate::{
    AllNotesOff, AssetKey, Audio, AudioAssetStore, AudioDeviceSelection, AudioExportFormat, AudioInactiveReason,
    AudioOutputCommand, AudioOutputDevice, AudioOutputHost, AudioOutputNotice, AudioOutputStatus, AudioRefused,
    AudioSettings, AudioSettingsSnapshot, AudioSink, AudioTelemetry, BounceAudio, BounceAudioOutcome, BounceWav,
    BounceWavOutcome, CreateTrack, LoadInstrument, LoadInstrumentOutcome, LoadReverbIr, LoadReverbOutcome, LoadScore,
    MasterBus, MemoryAudioAssetStore, Mp3Bitrate, NoteOff, NoteOn, Pedal, PedalKind, Score, ScoreNote, ScoreTrack,
    ScrubMode, ScrubSlice, SetMasterBus, SetTrackStrip, SetTransport, SubscribeAudioOutput, SubscribeTelemetry,
    TempoPoint, TrackCreated, TrackId, TrackStrip, TransportCommand, UnloadInstrument, UnsubscribeAudioOutput,
    decode_wav, encode_wav_pcm16, sanitize_master_gain,
};
use aethereal_actor::{Answered, Fault, Service, Services, Tick, Turn, actor, path};
use aethereal_data::{Plain, Str, text, to_bytes};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Serves, Unbuilt};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::f32::consts::TAU;
use core::f64::consts::TAU as TAU_F64;
use core::mem;
use core::time::Duration;

const TEST_SAMPLE_RATE_HERTZ: u32 = 48_000;

#[derive(Default)]
struct DeskState {
    sink: RefCell<Option<AudioSink>>,
    services: RefCell<Services>,
}

desk!(
    /// Headless desk hosting the [`Audio`] root actor and receiving its [`AudioSink`] and host services.
    struct AudioDesk(DeskState);
);

impl Serves<AudioSink> for AudioDesk {
    #[allow(clippy::mut_mut, reason = "Desk::Hosting is &mut DeskState")]
    fn serve(hosting: &mut &mut DeskState, sink: AudioSink) {
        *hosting.sink.borrow_mut() = Some(sink);
    }
}

impl Serves<Service<dyn AudioAssetStore>> for AudioDesk {
    #[allow(clippy::mut_mut, reason = "Desk::Hosting is &mut DeskState")]
    fn serve(hosting: &mut &mut DeskState, service: Service<dyn AudioAssetStore>) {
        let mut guard = hosting.services.borrow_mut();
        let next = service.added_to(mem::take(&mut *guard));
        *guard = next;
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

fn audio_harness_with(
    settings: AudioSettings,
    store: Option<Arc<dyn AudioAssetStore>>,
) -> Result<Harness<AudioDesk>, Unheard> {
    let program =
        AudioDesk::program().with_cycle::<(Tick,)>().root_with::<Audio>(settings).root::<TelemetrySubscriber>();
    let mut harness = Harness::of(program)?;
    let mut services = harness.host().kept().services.borrow().clone();
    if let Some(asset_store) = store {
        services = Service::<dyn AudioAssetStore>::of(asset_store).added_to(services);
    }
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    harness.settle();

    Ok(harness)
}

fn audio_harness() -> Result<Harness<AudioDesk>, Unheard> {
    audio_harness_with(AudioSettings::default(), None)
}

#[allow(clippy::cast_precision_loss)]
fn sine_wav(frequency_hertz: f32, frames: usize, amplitude: f32) -> Vec<u8> {
    let mut interleaved = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let phase = TAU * frequency_hertz * (frame as f32) / (TEST_SAMPLE_RATE_HERTZ as f32);
        let sample = phase.sin() * amplitude;
        interleaved.push(sample);
        interleaved.push(sample);
    }

    encode_wav_pcm16(&interleaved, TEST_SAMPLE_RATE_HERTZ)
}

fn stereo_echo_ir_wav(frames: usize) -> Vec<u8> {
    let mut interleaved = vec![0.0_f32; frames * 2];
    for &(delay_frame, left_gain, right_gain) in
        &[(960_usize, 0.55_f32, 0.45), (2_400, 0.45, 0.55), (3_840, 0.35, 0.35)]
    {
        if delay_frame < frames {
            interleaved[delay_frame * 2] = left_gain;
            interleaved[delay_frame * 2 + 1] = right_gain;
        }
    }

    encode_wav_pcm16(&interleaved, TEST_SAMPLE_RATE_HERTZ)
}

#[allow(clippy::cast_precision_loss)]
fn mono_rms(interleaved: &[f32]) -> f64 {
    let frames = interleaved.len() / 2;
    if frames == 0 {
        return 0.0;
    }

    let mut sum_sq = 0.0_f64;
    for pair in interleaved.chunks_exact(2) {
        let mono = 0.5 * f64::from(pair[0] + pair[1]);
        sum_sq += mono * mono;
    }

    (sum_sq / frames as f64).sqrt()
}

#[allow(clippy::cast_precision_loss)]
fn tone_magnitude(interleaved: &[f32], frequency_hertz: f32) -> f64 {
    let frames = interleaved.len() / 2;
    if frames == 0 {
        return 0.0;
    }

    let omega = TAU_F64 * f64::from(frequency_hertz) / f64::from(TEST_SAMPLE_RATE_HERTZ);
    let mut re = 0.0_f64;
    let mut im = 0.0_f64;
    for (frame, pair) in interleaved.chunks_exact(2).enumerate() {
        let mono = 0.5 * f64::from(pair[0] + pair[1]);
        let angle = omega * frame as f64;
        re += mono * angle.cos();
        im += mono * angle.sin();
    }

    2.0 * (re * re + im * im).sqrt() / frames as f64
}

fn pump_blocks(harness: &mut Harness<AudioDesk>, total_frames: usize) -> Vec<f32> {
    let mut out = vec![0.0_f32; total_frames * 2];
    let mut sink_guard = harness.host().kept().sink.borrow_mut();
    let sink = sink_guard.as_mut().expect("bootstrap serves AudioSink");
    let mut cursor = 0_usize;
    while cursor < total_frames {
        let count = (total_frames - cursor).min(512);
        sink.process_block(&mut out[cursor * 2..(cursor + count) * 2]);
        cursor += count;
    }

    out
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
    let _ = pump_blocks(&mut harness, 512);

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

    // Verify structured refusals for invalid bounce range and missing assets when no asset store is registered.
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

const FIXTURE_SOFT_FRAMES: usize = 4_800;
const FIXTURE_LOUD_FRAMES: usize = 4_800;
const FIXTURE_RELEASE_FRAMES: usize = 2_400;
const FIXTURE_IR_FRAMES: usize = 4_800;

fn fixture_asset_store() -> MemoryAudioAssetStore {
    let sfz_manifest = "<control>
default_path=samples/
<global>
ampeg_release=0.03
<group>
lokey=0 hikey=127 pitch_keycenter=60
<region> lovel=1 hivel=64 sample=soft.wav
<region> lovel=65 hivel=127 sample=loud.wav
<group>
lokey=0 hikey=127 pitch_keycenter=60 trigger=release
<region> sample=release.wav
";

    let mut piano_files: BTreeMap<Str, Vec<u8>> = BTreeMap::new();
    piano_files.insert(text!("samples/soft.wav"), sine_wav(220.0, FIXTURE_SOFT_FRAMES, 0.7));
    piano_files.insert(text!("samples/loud.wav"), sine_wav(880.0, FIXTURE_LOUD_FRAMES, 0.8));
    piano_files.insert(text!("samples/release.wav"), sine_wav(1_320.0, FIXTURE_RELEASE_FRAMES, 0.5));

    let mut broken_wav_files: BTreeMap<Str, Vec<u8>> = BTreeMap::new();
    broken_wav_files.insert(text!("bad.wav"), b"NOT_A_VALID_WAV".to_vec());

    MemoryAudioAssetStore::new()
        .with_instrument(AssetKey::new(text!("piano/fixture")), sfz_manifest.as_bytes().to_vec(), piano_files)
        .with_instrument(
            AssetKey::new(text!("broken/sfz")),
            b"<region> lovel=not_a_number sample=bad.wav".to_vec(),
            BTreeMap::new(),
        )
        .with_instrument(
            AssetKey::new(text!("broken/wav")),
            b"<region> lokey=0 hikey=127 sample=bad.wav".to_vec(),
            broken_wav_files,
        )
        .with_reverb_ir(AssetKey::new(text!("reverb/hall")), stereo_echo_ir_wav(FIXTURE_IR_FRAMES))
        .with_reverb_ir(AssetKey::new(text!("broken/ir")), b"CORRUPT_IR".to_vec())
}

#[test]
fn audio_root_actor_refuses_missing_and_corrupt_assets() -> Result<(), Unheard> {
    // Catches conflating AssetMissing with DecodeFailed or panicking on corrupt SFZ/WAV payloads in compute jobs.
    let mut harness = audio_harness_with(AudioSettings::default(), Some(Arc::new(fixture_asset_store())))?;
    let audio = harness.root::<Audio>();

    let asked_missing_inst = harness.ask(audio, &LoadInstrument { asset: AssetKey::new(text!("piano/absent")) })?;
    assert!(matches!(
        harness.answer(asked_missing_inst)?,
        Answered::Yes(LoadInstrumentOutcome::Refused(AudioRefused::AssetMissing { .. }))
    ));

    let asked_missing_rev = harness.ask(audio, &LoadReverbIr { asset: AssetKey::new(text!("reverb/absent")) })?;
    assert!(matches!(
        harness.answer(asked_missing_rev)?,
        Answered::Yes(LoadReverbOutcome::Refused(AudioRefused::AssetMissing { .. }))
    ));

    let asked_bad_sfz = harness.ask(audio, &LoadInstrument { asset: AssetKey::new(text!("broken/sfz")) })?;
    assert!(matches!(
        harness.answer(asked_bad_sfz)?,
        Answered::Yes(LoadInstrumentOutcome::Refused(AudioRefused::DecodeFailed { .. }))
    ));

    let asked_bad_wav = harness.ask(audio, &LoadInstrument { asset: AssetKey::new(text!("broken/wav")) })?;
    assert!(matches!(
        harness.answer(asked_bad_wav)?,
        Answered::Yes(LoadInstrumentOutcome::Refused(AudioRefused::DecodeFailed { .. }))
    ));

    let asked_bad_ir = harness.ask(audio, &LoadReverbIr { asset: AssetKey::new(text!("broken/ir")) })?;
    assert!(matches!(
        harness.answer(asked_bad_ir)?,
        Answered::Yes(LoadReverbOutcome::Refused(AudioRefused::DecodeFailed { .. }))
    ));

    Ok(())
}

#[test]
fn audio_root_actor_loads_sfz_instrument_and_reverb_ir_for_live_playback_bounce_and_unload() -> Result<(), Unheard> {
    // Catches broken LoadInstrument/LoadReverbIr async job plumbing, wrong InstrumentSummary counts, unbound SFZ banks
    // in live or offline BounceWav rendering, or leaked track bindings on UnloadInstrument.
    let mut harness = audio_harness_with(AudioSettings::default(), Some(Arc::new(fixture_asset_store())))?;
    let audio = harness.root::<Audio>();

    // Load multi-velocity SFZ instrument and stereo convolution reverb IR.
    let asked_inst = harness.ask(audio, &LoadInstrument { asset: AssetKey::new(text!("piano/fixture")) })?;
    let Answered::Yes(LoadInstrumentOutcome::Loaded(loaded_inst)) = harness.answer(asked_inst)? else {
        panic!("LoadInstrument must succeed with InstrumentLoaded");
    };
    let expected_memory_bytes = ((FIXTURE_SOFT_FRAMES + FIXTURE_LOUD_FRAMES + FIXTURE_RELEASE_FRAMES) * 2 * 4) as u64;
    assert_eq!(loaded_inst.summary.name, text!("piano/fixture"));
    assert_eq!(loaded_inst.summary.region_count, 3);
    assert_eq!(loaded_inst.summary.velocity_layers, 2);
    assert_eq!(loaded_inst.summary.memory_bytes, expected_memory_bytes);

    let asked_rev = harness.ask(audio, &LoadReverbIr { asset: AssetKey::new(text!("reverb/hall")) })?;
    let Answered::Yes(LoadReverbOutcome::Loaded(loaded_rev)) = harness.answer(asked_rev)? else {
        panic!("LoadReverbIr must succeed with ReverbLoaded");
    };
    assert_eq!(loaded_rev.duration_millis, 100);

    // Bind instrument to a track, route reverb on master bus, and verify live SFZ + reverb tail rendering.
    let asked_track =
        harness.ask(audio, &CreateTrack { name: text!("Studio Grand"), instrument: Some(loaded_inst.instrument) })?;
    let Answered::Yes(TrackCreated { track }) = harness.answer(asked_track)? else {
        panic!("CreateTrack must answer TrackCreated");
    };
    harness.tell(
        audio,
        &SetTrackStrip { track, strip: TrackStrip { reverb_send_decibels: 0.0, ..TrackStrip::default() } },
    )?;
    harness.tell(
        audio,
        &SetMasterBus {
            bus: MasterBus {
                reverb: Some(loaded_rev.reverb),
                reverb_return_decibels: 0.0,
                reverb_predelay_millis: 0.0,
                ..MasterBus::default()
            },
        },
    )?;
    harness.tell(audio, &NoteOn { track, pitch_midi: 60, velocity: 0.95, offset_frames: 0 })?;
    harness.settle();

    let attack_audio = pump_blocks(&mut harness, 2_048);
    let loud_mag = tone_magnitude(&attack_audio, 880.0);
    let soft_mag = tone_magnitude(&attack_audio, 220.0);
    assert!(
        loud_mag > 0.1 && loud_mag > soft_mag * 4.0,
        "loud velocity must trigger 880 Hz SFZ layer (loud={loud_mag}, soft={soft_mag})"
    );

    harness.tell(audio, &NoteOff { track, pitch_midi: 60, release_velocity: 0.5, offset_frames: 0 })?;
    harness.settle();
    let release_and_tail = pump_blocks(&mut harness, 5_120);
    assert!(tone_magnitude(&release_and_tail[..1_024 * 2], 1_320.0) > 0.01, "NoteOff must trigger release sample");
    assert!(mono_rms(&release_and_tail[2_560 * 2..4_608 * 2]) > 0.005, "convolution reverb must sustain audible tail");

    // Offline BounceWav renders score through loaded SFZ bank + convolution IR deterministically.
    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![ScoreNote {
                start_beat_micros: 0,
                duration_beat_micros: 150_000,
                pitch_midi: 60,
                velocity: 0.95,
            }],
            pedals: Vec::new(),
        }],
    };
    let score_blob = harness.put(to_bytes(&score)?)?;
    harness.tell(audio, &LoadScore { score: score_blob })?;
    harness.settle();

    let bounce_req =
        BounceWav { start_beat_micros: 0, end_beat_micros: 300_000, sample_rate_hertz: 48_000, tail_millis: 120 };
    let asked_bounce_a = harness.ask(audio, &bounce_req)?;
    let Answered::Yes(BounceWavOutcome::Bounced(bounced_a)) = harness.answer(asked_bounce_a)? else {
        panic!("first BounceWav with SFZ + reverb must succeed");
    };
    let asked_bounce_b = harness.ask(audio, &bounce_req)?;
    let Answered::Yes(BounceWavOutcome::Bounced(bounced_b)) = harness.answer(asked_bounce_b)? else {
        panic!("second BounceWav with SFZ + reverb must succeed");
    };
    let wav_a = harness.read(&bounced_a.wav).expect("first bounced WAV blob is readable").to_vec();
    let wav_b = harness.read(&bounced_b.wav).expect("second bounced WAV blob is readable").to_vec();
    assert_eq!(wav_a, wav_b, "BounceWav with loaded SFZ + IR must be bit-exact deterministic");
    let decoded_bounce = decode_wav(&wav_a).expect("bounced WAV decodes cleanly");
    let bounce_head: Vec<f32> =
        decoded_bounce.left.iter().zip(&decoded_bounce.right).take(2_048).flat_map(|(&l, &r)| [l, r]).collect();
    assert!(tone_magnitude(&bounce_head, 880.0) > 0.1, "offline BounceWav must render through loaded SFZ bank");

    // UnloadInstrument clears track bindings, retires Arc<SampleBank> off-thread, and falls back cleanly.
    harness.tell(audio, &UnloadInstrument { instrument: loaded_inst.instrument })?;
    harness.tell(audio, &SetMasterBus { bus: MasterBus { reverb: None, ..MasterBus::default() } })?;
    harness.settle();
    let _ = pump_blocks(&mut harness, 1_024);
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let asked_fallback = harness.ask(audio, &bounce_req)?;
    let Answered::Yes(BounceWavOutcome::Bounced(fallback_bounce)) = harness.answer(asked_fallback)? else {
        panic!("BounceWav after UnloadInstrument must succeed with fallback piano");
    };
    let wav_fallback = harness.read(&fallback_bounce.wav).expect("fallback WAV blob is readable").to_vec();
    assert_ne!(wav_a, wav_fallback, "unloading instrument and reverb must revert bounce to fallback piano");

    harness.tell(audio, &NoteOn { track, pitch_midi: 60, velocity: 0.8, offset_frames: 0 })?;
    harness.settle();
    let fallback_live = pump_blocks(&mut harness, 1_024);
    assert!(mono_rms(&fallback_live) > 0.01, "unbound track must remain audible via fallback synth");

    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audio_bootstrap_serves_fs_asset_store_when_assets_dir_configured() -> Result<(), Unheard> {
    // Catches broken Service<dyn AudioAssetStore> registration in Bootstrap<H> for Audio.
    let dir = TempAssetDir::create("bootstrap");
    dir.write_file(
        "instruments/piano/mini/instrument.sfz",
        b"<region> lokey=0 hikey=127 pitch_keycenter=60 sample=c4.wav",
    );
    dir.write_file("instruments/piano/mini/c4.wav", &sine_wav(440.0, 2_400, 0.7));
    dir.write_file("reverbs/studio.wav", &stereo_echo_ir_wav(2_400));

    let settings = AudioSettings { assets_dir: dir.path().to_string_lossy().into_owned(), ..AudioSettings::default() };
    let mut harness = audio_harness_with(settings, None)?;
    let audio = harness.root::<Audio>();

    let asked_inst = harness.ask(audio, &LoadInstrument { asset: AssetKey::new(text!("piano/mini")) })?;
    let Answered::Yes(LoadInstrumentOutcome::Loaded(loaded_inst)) = harness.answer(asked_inst)? else {
        panic!("bootstrapped FsAudioAssetStore must load piano/mini");
    };
    assert_eq!(loaded_inst.summary.region_count, 1);

    let asked_rev = harness.ask(audio, &LoadReverbIr { asset: AssetKey::new(text!("studio")) })?;
    let Answered::Yes(LoadReverbOutcome::Loaded(loaded_rev)) = harness.answer(asked_rev)? else {
        panic!("bootstrapped FsAudioAssetStore must load studio reverb IR");
    };
    assert_eq!(loaded_rev.duration_millis, 50);

    Ok(())
}

#[test]
fn audio_root_actor_plays_loaded_score_via_transport_without_manual_note_on() -> Result<(), Unheard> {
    // Catches broken `LoadScore` -> `CompiledScore` -> `AudioBridge` wiring where transport Play advances silently.
    let mut harness = audio_harness()?;
    let audio = harness.root::<Audio>();
    let subscriber = harness.root::<TelemetrySubscriber>();

    harness.tell(subscriber, &SubscribeNow)?;
    harness.settle();

    let asked_track = harness.ask(audio, &CreateTrack { name: text!("Live Score Piano"), instrument: None })?;
    let Answered::Yes(TrackCreated { track }) = harness.answer(asked_track)? else {
        panic!("CreateTrack must answer TrackCreated");
    };

    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 1_000_000, pitch_midi: 60, velocity: 0.9 },
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 1_000_000, pitch_midi: 64, velocity: 0.85 },
            ],
            pedals: Vec::new(),
        }],
    };
    let score_blob = harness.put(to_bytes(&score)?)?;
    harness.tell(audio, &LoadScore { score: score_blob })?;
    harness.tell(audio, &SetTransport { state: TransportCommand::Play })?;
    harness.settle();

    // Pump audio blocks with zero manual NoteOn commands: live timeline playback must trigger the chord.
    let pcm = pump_blocks(&mut harness, 2_048);
    assert!(mono_rms(&pcm) > 0.01, "live score playback must produce audible output without manual NoteOn");

    harness.advance(Duration::from_millis(16));
    harness.settle();

    let snapshots = &harness.state(subscriber)?.snapshots;
    let latest = snapshots.last().expect("Audio must publish AudioTelemetry on Tick");
    assert!(latest.transport_playing);
    assert!(latest.playhead_beat_micros > 0);
    assert_eq!(latest.playhead_frames, 2_048);
    let pitches: Vec<u8> = latest.sounding_notes.iter().map(|note| note.pitch_midi).collect();
    assert!(pitches.contains(&60), "telemetry must report live score pitch 60, got {pitches:?}");
    assert!(pitches.contains(&64), "telemetry must report live score pitch 64, got {pitches:?}");

    Ok(())
}

fn setup_multi_track_bounce_score(harness: &mut Harness<AudioDesk>) -> Result<(TrackId, TrackId, TrackId), Unheard> {
    let audio = harness.root::<Audio>();
    let asked_a = harness.ask(audio, &CreateTrack { name: text!("Lead"), instrument: None })?;
    let Answered::Yes(TrackCreated { track: track_a }) = harness.answer(asked_a)? else {
        panic!("CreateTrack A must answer TrackCreated");
    };
    let asked_b = harness.ask(audio, &CreateTrack { name: text!("Bass"), instrument: None })?;
    let Answered::Yes(TrackCreated { track: track_b }) = harness.answer(asked_b)? else {
        panic!("CreateTrack B must answer TrackCreated");
    };
    let asked_silent = harness.ask(audio, &CreateTrack { name: text!("Silent"), instrument: None })?;
    let Answered::Yes(TrackCreated { track: track_silent }) = harness.answer(asked_silent)? else {
        panic!("CreateTrack Silent must answer TrackCreated");
    };

    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![
            ScoreTrack {
                track: track_a,
                notes: vec![ScoreNote {
                    start_beat_micros: 0,
                    duration_beat_micros: 500_000,
                    pitch_midi: 64,
                    velocity: 0.85,
                }],
                pedals: Vec::new(),
            },
            ScoreTrack {
                track: track_b,
                notes: vec![ScoreNote {
                    start_beat_micros: 0,
                    duration_beat_micros: 500_000,
                    pitch_midi: 48,
                    velocity: 0.85,
                }],
                pedals: Vec::new(),
            },
            ScoreTrack { track: track_silent, notes: Vec::new(), pedals: Vec::new() },
        ],
    };
    let score_blob = harness.put(to_bytes(&score)?)?;
    harness.tell(audio, &LoadScore { score: score_blob })?;
    harness.settle();

    Ok((track_a, track_b, track_silent))
}

#[test]
fn audio_root_actor_bounces_wav_pcm16_wav_float32_and_deterministic_mp3() -> Result<(), Unheard> {
    // Catches broken BounceAudio format dispatch, malformed WAV/MP3 headers, or nondeterministic MP3 output.
    let mut harness = audio_harness()?;
    let _ = setup_multi_track_bounce_score(&mut harness)?;
    let audio = harness.root::<Audio>();

    let wav16_req = BounceAudio {
        start_beat_micros: 0,
        end_beat_micros: 500_000,
        sample_rate_hertz: 48_000,
        tail_millis: 100,
        format: AudioExportFormat::WavPcm16,
        tracks: Vec::new(),
    };
    let asked_wav16 = harness.ask(audio, &wav16_req)?;
    let Answered::Yes(BounceAudioOutcome::Bounced(wav16)) = harness.answer(asked_wav16)? else {
        panic!("WavPcm16 BounceAudio must succeed");
    };
    let wav16_bytes = harness.read(&wav16.bytes).expect("WavPcm16 blob readable").to_vec();
    assert_eq!(wav16.format, AudioExportFormat::WavPcm16);
    assert_eq!(&wav16_bytes[0..4], b"RIFF");
    assert_eq!(u16::from_le_bytes([wav16_bytes[20], wav16_bytes[21]]), 1);
    assert!(wav16.peak_decibels > -40.0);
    assert_eq!(wav16.duration_millis, 350);

    let wav32_req = BounceAudio { format: AudioExportFormat::WavFloat32, ..wav16_req.clone() };
    let asked_wav32 = harness.ask(audio, &wav32_req)?;
    let Answered::Yes(BounceAudioOutcome::Bounced(wav32)) = harness.answer(asked_wav32)? else {
        panic!("WavFloat32 BounceAudio must succeed");
    };
    let wav32_bytes = harness.read(&wav32.bytes).expect("WavFloat32 blob readable").to_vec();
    assert_eq!(wav32.format, AudioExportFormat::WavFloat32);
    assert_eq!(&wav32_bytes[0..4], b"RIFF");
    assert_eq!(u16::from_le_bytes([wav32_bytes[20], wav32_bytes[21]]), 3);
    assert_eq!(wav32.duration_millis, wav16.duration_millis);
    assert!((wav32.peak_decibels - wav16.peak_decibels).abs() < 1e-4);

    let mp3_req = BounceAudio { format: AudioExportFormat::Mp3 { bitrate: Mp3Bitrate::Kilobits320 }, ..wav16_req };
    let asked_mp3_a = harness.ask(audio, &mp3_req)?;
    let Answered::Yes(BounceAudioOutcome::Bounced(mp3_a)) = harness.answer(asked_mp3_a)? else {
        panic!("MP3 BounceAudio run A must succeed");
    };
    let mp3_bytes_a = harness.read(&mp3_a.bytes).expect("MP3 blob A readable").to_vec();
    let asked_mp3_b = harness.ask(audio, &mp3_req)?;
    let Answered::Yes(BounceAudioOutcome::Bounced(mp3_b)) = harness.answer(asked_mp3_b)? else {
        panic!("MP3 BounceAudio run B must succeed");
    };
    let mp3_bytes_b = harness.read(&mp3_b.bytes).expect("MP3 blob B readable").to_vec();

    assert_eq!(mp3_bytes_a, mp3_bytes_b, "MP3 BounceAudio must be deterministic across runs");
    assert_eq!(mp3_a.format, AudioExportFormat::Mp3 { bitrate: Mp3Bitrate::Kilobits320 });
    assert_eq!(mp3_a.duration_millis, wav16.duration_millis);
    assert!((mp3_a.peak_decibels - wav16.peak_decibels).abs() < 1e-4);
    assert!(mp3_bytes_a.len() > 1_024);
    assert_eq!(mp3_bytes_a[0], 0xFF);
    assert_eq!(mp3_bytes_a[1] & 0xFE, 0xFA);

    Ok(())
}

#[test]
fn audio_root_actor_bounces_isolated_track_stems_and_silent_tracks() -> Result<(), Unheard> {
    // Catches leaked unselected tracks during stem bounce or broken silent-track isolation.
    let mut harness = audio_harness()?;
    let (track_a, _track_b, track_silent) = setup_multi_track_bounce_score(&mut harness)?;
    let audio = harness.root::<Audio>();

    let full_req = BounceAudio {
        start_beat_micros: 0,
        end_beat_micros: 500_000,
        sample_rate_hertz: 48_000,
        tail_millis: 100,
        format: AudioExportFormat::WavPcm16,
        tracks: Vec::new(),
    };
    let asked_full = harness.ask(audio, &full_req)?;
    let Answered::Yes(BounceAudioOutcome::Bounced(full)) = harness.answer(asked_full)? else {
        panic!("Full mix BounceAudio must succeed");
    };
    let full_bytes = harness.read(&full.bytes).expect("full mix blob readable").to_vec();

    let stem_a_req = BounceAudio { tracks: vec![track_a], ..full_req.clone() };
    let asked_stem_a = harness.ask(audio, &stem_a_req)?;
    let Answered::Yes(BounceAudioOutcome::Bounced(stem_a)) = harness.answer(asked_stem_a)? else {
        panic!("Track A stem BounceAudio must succeed");
    };
    let stem_a_bytes = harness.read(&stem_a.bytes).expect("stem A blob readable").to_vec();
    assert!(stem_a.peak_decibels > -40.0);
    assert_ne!(stem_a_bytes, full_bytes, "single-track stem must differ from full mix");

    let stem_silent_req = BounceAudio { tracks: vec![track_silent], ..full_req };
    let asked_stem_silent = harness.ask(audio, &stem_silent_req)?;
    let Answered::Yes(BounceAudioOutcome::Bounced(stem_silent)) = harness.answer(asked_stem_silent)? else {
        panic!("Silent stem BounceAudio must succeed");
    };
    assert!(stem_silent.peak_decibels < -100.0, "silent track stem must be silent, got {}", stem_silent.peak_decibels);

    Ok(())
}

#[test]
fn audio_root_actor_refuses_invalid_bounce_audio_requests() -> Result<(), Unheard> {
    // Catches missing validation for empty scores, invalid ranges, unsupported MP3 rates, and unknown stem tracks.
    let mut harness = audio_harness()?;
    let audio = harness.root::<Audio>();

    let no_score = BounceAudio {
        start_beat_micros: 0,
        end_beat_micros: 500_000,
        sample_rate_hertz: 48_000,
        tail_millis: 100,
        format: AudioExportFormat::WavPcm16,
        tracks: Vec::new(),
    };
    let asked_empty = harness.ask(audio, &no_score)?;
    assert!(
        matches!(
            harness.answer(asked_empty)?,
            Answered::Yes(BounceAudioOutcome::Refused(AudioRefused::InvalidRange { .. }))
        ),
        "BounceAudio without a loaded score must be refused"
    );

    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track: TrackId::new(1),
            notes: vec![ScoreNote {
                start_beat_micros: 0,
                duration_beat_micros: 500_000,
                pitch_midi: 60,
                velocity: 0.8,
            }],
            pedals: Vec::new(),
        }],
    };
    let score_blob = harness.put(to_bytes(&score)?)?;
    harness.tell(audio, &LoadScore { score: score_blob })?;
    harness.settle();

    let bad_range = BounceAudio { start_beat_micros: 500_000, end_beat_micros: 500_000, ..no_score.clone() };
    let asked_range = harness.ask(audio, &bad_range)?;
    assert!(matches!(
        harness.answer(asked_range)?,
        Answered::Yes(BounceAudioOutcome::Refused(AudioRefused::InvalidRange { .. }))
    ));

    let bad_mp3_rate = BounceAudio {
        sample_rate_hertz: 96_000,
        format: AudioExportFormat::Mp3 { bitrate: Mp3Bitrate::Kilobits192 },
        ..no_score.clone()
    };
    let asked_rate = harness.ask(audio, &bad_mp3_rate)?;
    assert!(matches!(
        harness.answer(asked_rate)?,
        Answered::Yes(BounceAudioOutcome::Refused(AudioRefused::InvalidRange { .. }))
    ));

    let unknown_track = BounceAudio { tracks: vec![TrackId::new(999)], ..no_score };
    let asked_unknown = harness.ask(audio, &unknown_track)?;
    assert!(matches!(
        harness.answer(asked_unknown)?,
        Answered::Yes(BounceAudioOutcome::Refused(AudioRefused::InvalidRange { .. }))
    ));

    Ok(())
}

struct FakeOutputHost {
    state: std::sync::Mutex<FakeOutputHostState>,
}

struct FakeOutputHostState {
    snapshot: AudioSettingsSnapshot,
    listener: Option<Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>>,
    applied: Vec<AudioOutputCommand>,
}

impl FakeOutputHost {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(FakeOutputHostState {
                snapshot: AudioSettingsSnapshot {
                    revision: 1,
                    status: AudioOutputStatus::Active {
                        device_name: Str::from_static("Built-in Speakers"),
                        sample_rate_hertz: 48_000,
                        channel_count: 2,
                    },
                    selection: AudioDeviceSelection::SystemDefault,
                    devices: vec![
                        AudioOutputDevice { name: Str::from_static("Built-in Speakers"), is_default: true },
                        AudioOutputDevice { name: Str::from_static("Studio Headphones"), is_default: false },
                    ],
                    master_gain: 1.0,
                    muted: false,
                    notice: AudioOutputNotice::None,
                },
                listener: None,
                applied: Vec::new(),
            }),
        }
    }

    fn simulate_route_change(&self, next_device: &str, sample_rate_hertz: u32) {
        let (listener, snap) = {
            let mut guard = self.state.lock().expect("fake host lock");
            guard.snapshot.revision += 1;
            guard.snapshot.status = AudioOutputStatus::Active {
                device_name: Str::copy_str(next_device),
                sample_rate_hertz,
                channel_count: 2,
            };
            (guard.listener.clone(), guard.snapshot.clone())
        };
        if let Some(cb) = listener {
            cb(snap);
        }
    }

    fn applied_commands(&self) -> Vec<AudioOutputCommand> {
        self.state.lock().expect("fake host lock").applied.clone()
    }
}

impl AudioOutputHost for FakeOutputHost {
    fn snapshot(&self) -> AudioSettingsSnapshot {
        self.state.lock().expect("fake host lock").snapshot.clone()
    }

    fn apply(&self, command: AudioOutputCommand) -> AudioSettingsSnapshot {
        let (listener, snap) = {
            let mut guard = self.state.lock().expect("fake host lock");
            guard.applied.push(command.clone());
            guard.snapshot.revision += 1;
            match command {
                AudioOutputCommand::RefreshDevices | AudioOutputCommand::Reconnect => {}
                AudioOutputCommand::SelectDevice(selection) => {
                    guard.snapshot.selection = selection.clone();
                    let active_name = match selection {
                        AudioDeviceSelection::SystemDefault => Str::from_static("Built-in Speakers"),
                        AudioDeviceSelection::Named(name) => name,
                    };
                    guard.snapshot.status = AudioOutputStatus::Active {
                        device_name: active_name,
                        sample_rate_hertz: 48_000,
                        channel_count: 2,
                    };
                }
                AudioOutputCommand::SetMasterGain(gain) => {
                    guard.snapshot.master_gain = sanitize_master_gain(gain);
                }
                AudioOutputCommand::SetMuted(muted) => {
                    guard.snapshot.muted = muted;
                }
                AudioOutputCommand::DismissNotice => {
                    guard.snapshot.notice = AudioOutputNotice::None;
                }
            }
            (guard.listener.clone(), guard.snapshot.clone())
        };
        if let Some(cb) = listener {
            cb(snap.clone());
        }

        snap
    }

    fn set_change_listener(&self, listener: Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>) {
        self.state.lock().expect("fake host lock").listener = Some(listener);
    }
}

#[derive(Debug, Default, Clone, Copy, Plain)]
#[kind(name = "aether.audio.test_output_observer_config")]
struct OutputObserverConfig;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.audio.test_output_observer_action")]
enum OutputObserverAction {
    Subscribe,
    Unsubscribe,
    Stop,
    ForgeSnapshot,
}

#[derive(Debug, Default, Plain)]
#[kind(name = "aether.audio.test_output_observer")]
struct OutputObserver {
    snapshots: Vec<AudioSettingsSnapshot>,
}

#[actor(depends(Audio))]
impl OutputObserver {
    fn begin(_: OutputObserverConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn action(&mut self, action: OutputObserverAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            OutputObserverAction::Subscribe => {
                turn.to(path::<Audio>(())).send(&SubscribeAudioOutput)?;
            }
            OutputObserverAction::Unsubscribe => {
                turn.to(path::<Audio>(())).send(&UnsubscribeAudioOutput)?;
            }
            OutputObserverAction::Stop => {
                return Err(Fault::new(&OutputObserverAction::Stop)?);
            }
            OutputObserverAction::ForgeSnapshot => {
                turn.to(path::<Audio>(())).send(&AudioSettingsSnapshot {
                    revision: 999,
                    muted: true,
                    ..AudioSettingsSnapshot::default()
                })?;
            }
        }

        Ok(())
    }

    #[tell]
    fn snapshot(&mut self, snapshot: AudioSettingsSnapshot) -> Result<(), Fault> {
        self.snapshots.push(snapshot);

        Ok(())
    }
}

impl Bootstrap<AudioDesk> for OutputObserver {
    const SECTION: &'static str = "output_observer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, AudioDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), OutputObserverConfig)?;

        Ok(())
    }
}

fn audio_harness_with_output_host(host: Option<Arc<dyn AudioOutputHost>>) -> Result<Harness<AudioDesk>, Unheard> {
    let built = AudioDesk::program()
        .with_cycle::<(Tick,)>()
        .root::<Audio>()
        .root::<OutputObserver>()
        .build()
        .map_err(|error| Unheard::Program(format!("{error}")))?;

    let mut harness = Harness::over(built)?;
    let mut services = Services::none();
    if let Some(output_host) = host {
        services = Service::<dyn AudioOutputHost>::of(output_host).added_to(services);
    }
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    harness.settle();

    Ok(harness)
}

#[test]
fn audio_output_subscribe_apply_feed_unsubscribe_and_dead_cleanup() -> Result<(), Unheard> {
    // Catches broken Audio output subscription, lost reactive Feed pushes, out-of-order AudioOutputCommand
    // execution, forged external snapshots, or leaked output subscribers after unsubscribe / actor stop.
    let fake_host = Arc::new(FakeOutputHost::new());
    let mut harness = audio_harness_with_output_host(Some(Arc::clone(&fake_host) as Arc<dyn AudioOutputHost>))?;
    let audio = harness.root::<Audio>();
    let observer = harness.root::<OutputObserver>();

    assert_eq!(harness.state(audio)?.output_subscriber_count(), 0);
    assert!(harness.state(observer)?.snapshots.is_empty());

    // Subscribe pushes initial snapshot from Service<dyn AudioOutputHost>.
    harness.tell(observer, &OutputObserverAction::Subscribe)?;
    harness.settle();
    Steps::engine(harness.host()).bring();
    harness.settle();

    assert_eq!(harness.state(audio)?.output_subscriber_count(), 1);
    let initial = harness.state(observer)?.snapshots.last().expect("initial AudioSettingsSnapshot");
    assert_eq!(
        initial.status,
        AudioOutputStatus::Active {
            device_name: Str::from_static("Built-in Speakers"),
            sample_rate_hertz: 48_000,
            channel_count: 2,
        }
    );

    // Forged external AudioSettingsSnapshot sent by another actor is rejected cleanly.
    let count_before_forge = harness.state(observer)?.snapshots.len();
    harness.tell(observer, &OutputObserverAction::ForgeSnapshot)?;
    harness.settle();
    assert_eq!(harness.state(observer)?.snapshots.len(), count_before_forge);
    assert!(!harness.state(observer)?.snapshots.last().expect("snapshot").muted);

    // Direct AudioOutputCommand updates host off-thread in order and pushes updated snapshot to subscriber.
    harness.tell(audio, &AudioOutputCommand::SetMasterGain(0.55))?;
    harness.tell(audio, &AudioOutputCommand::SetMuted(true))?;
    harness.tell(
        audio,
        &AudioOutputCommand::SelectDevice(AudioDeviceSelection::Named(Str::from_static("Studio Headphones"))),
    )?;
    harness.settle();
    Steps::engine(harness.host()).bring();
    harness.settle();

    let after_cmds = harness.state(observer)?.snapshots.last().expect("updated snapshot");
    assert!((after_cmds.master_gain - 0.55).abs() <= 1e-5);
    assert!(after_cmds.muted);
    assert_eq!(after_cmds.selection, AudioDeviceSelection::Named(Str::from_static("Studio Headphones")));
    assert_eq!(
        fake_host.applied_commands(),
        vec![
            AudioOutputCommand::SetMasterGain(0.55),
            AudioOutputCommand::SetMuted(true),
            AudioOutputCommand::SelectDevice(AudioDeviceSelection::Named(Str::from_static("Studio Headphones"))),
        ]
    );

    // Reactive OS route change arrives over Feed<AudioSettingsSnapshot> with zero polling.
    fake_host.simulate_route_change("USB Studio DAC", 44_100);
    Steps::engine(harness.host()).bring();
    harness.settle();

    let after_route = harness.state(observer)?.snapshots.last().expect("route-change snapshot");
    assert_eq!(
        after_route.status,
        AudioOutputStatus::Active {
            device_name: Str::from_static("USB Studio DAC"),
            sample_rate_hertz: 44_100,
            channel_count: 2,
        }
    );

    // Unsubscribing stops live pushes cleanly.
    let count_before_unsub = harness.state(observer)?.snapshots.len();
    harness.tell(observer, &OutputObserverAction::Unsubscribe)?;
    harness.settle();
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 0);

    fake_host.simulate_route_change("HDMI Monitor", 48_000);
    Steps::engine(harness.host()).bring();
    harness.settle();
    assert_eq!(harness.state(observer)?.snapshots.len(), count_before_unsub, "unsubscribed actor receives zero pushes");

    // Re-subscribing immediately delivers the latest cached snapshot (HDMI Monitor) and ending cleans up the subscriber.
    harness.tell(observer, &OutputObserverAction::Subscribe)?;
    harness.settle();
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 1);
    let resub = harness.state(observer)?.snapshots.last().expect("resubscribe cached snapshot");
    assert_eq!(
        resub.status,
        AudioOutputStatus::Active {
            device_name: Str::from_static("HDMI Monitor"),
            sample_rate_hertz: 48_000,
            channel_count: 2,
        }
    );

    harness.tell(observer, &OutputObserverAction::Stop)?;
    harness.settle();
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 0, "ended subscriber removed automatically");

    Ok(())
}

#[test]
fn audio_output_falls_back_cleanly_when_output_host_service_is_absent() -> Result<(), Unheard> {
    // Catches panics or missing initial snapshot when Service<dyn AudioOutputHost> is not installed (headless/browser).
    let mut harness = audio_harness_with_output_host(None)?;
    let audio = harness.root::<Audio>();
    let observer = harness.root::<OutputObserver>();

    harness.tell(observer, &OutputObserverAction::Subscribe)?;
    harness.settle();
    Steps::engine(harness.host()).bring();
    harness.settle();

    assert_eq!(harness.state(audio)?.output_subscriber_count(), 1);
    let snap = harness.state(observer)?.snapshots.last().expect("inactive fallback snapshot");
    assert_eq!(snap.status, AudioOutputStatus::Inactive { reason: AudioInactiveReason::NotConfigured });
    assert_eq!(snap.revision, 0);

    // Commands with no host service still complete without faulting Audio.
    harness.tell(audio, &AudioOutputCommand::RefreshDevices)?;
    harness.settle();
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 1);

    Ok(())
}
