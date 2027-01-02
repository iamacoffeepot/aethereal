//! Host handlers, async asset-loading jobs, and offline bounce job for the [`Audio`] root actor (ADR-0073 §1, §3–5).

use crate::engine::asset_store::{AssetStoreError, AudioAssetStore};
use crate::engine::bridge::AudioCommand;
use crate::engine::mixer_engine::MixerConfig;
use crate::engine::mp3::{encode_mp3, is_supported_mp3_sample_rate};
use crate::engine::offline::{encode_wav_f32, encode_wav_pcm16, render_score_offline, render_score_tracks_offline};
use crate::engine::output_host::AudioOutputHost;
use crate::engine::reverb::{ConvolverIr, DEFAULT_MAX_REVERB_PARTITIONS, DEFAULT_REVERB_PARTITION_FRAMES};
use crate::engine::sfz::{SampleBank, SampleLoadError, parse_sfz, resolve_sample_path};
use crate::engine::timeline::CompiledScore;
use crate::ids::{AssetKey, InstrumentId, ReverbId, TrackId};
use crate::mail::{
    AllNotesOff, AudioExportFormat, AudioRefused, AudioTelemetry, BounceAudio, BounceAudioOutcome, BounceWav,
    BounceWavOutcome, BouncedAudio, BouncedWav, CreateTrack, InstrumentLoaded, InstrumentSummary, LoadInstrument,
    LoadInstrumentOutcome, LoadReverbIr, LoadReverbOutcome, NoteOff, NoteOn, Pedal, RemoveTrack, ReverbLoaded,
    SubscribeTelemetry, TrackCreated, UnloadInstrument, UnsubscribeTelemetry,
};
use crate::mixer::{MasterBus, SetMasterBus, SetTrackStrip, TrackStrip};
use crate::output::{AudioOutputCommand, AudioSettingsSnapshot, SubscribeAudioOutput, UnsubscribeAudioOutput};
use crate::root::{
    Audio, AudioConfig, AudioOutputFeedConfig, AudioOutputJobContext, AudioOutputSource, Bouncing, BouncingAudio,
    LoadingInstrument, LoadingReverb, PendingOutputFeed,
};
use crate::score::{LoadScore, Score, ScrubMode, ScrubSlice, SetTransport};
use aethereal_actor::{
    Answered, Beginning, Ended, Fault, Given, Guard, Job, Later, Level, Resource, Runner, Running, Speaks, Subscribers,
    Tick, Turn,
};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text};
use aethereal_substrate::Feed;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem;
use core::str;

/// Maximum serialized score payload budget accepted by [`LoadScore`].
const MAX_SCORE_BYTES: usize = 4 << 20;

/// Maximum duration in micro-beats allowed for a single offline WAV bounce (~30 minutes at 120 BPM).
const MAX_BOUNCE_BEAT_SPAN: u64 = 3_600_000_000;

/// Per-track host state tracked by [`AudioState`].
#[derive(Debug, Clone, Copy)]
struct TrackEntry {
    strip: TrackStrip,
    instrument: Option<InstrumentId>,
}

/// Attachment lifecycle of [`Audio`]'s connection to `Service<dyn AudioOutputHost>`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum OutputHostPhase {
    /// No subscriber has requested output observation yet.
    #[default]
    Unattached,
    /// Initial [`AttachAudioOutputJob`] is queued or running.
    Attaching,
    /// Initial snapshot (or graceful inactive fallback) has been read and listener installed if available.
    Attached,
}

/// Serialized off-thread job execution state for `Service<dyn AudioOutputHost>` work items.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum OutputJobPhase {
    #[default]
    Idle,
    Running,
}

/// Monotonically updated snapshot cache for [`Audio`]'s host audio output controller.
#[derive(Debug, Default, Clone, PartialEq)]
enum CachedOutputSnapshot {
    #[default]
    Unset,
    Cached(AudioSettingsSnapshot),
}

impl CachedOutputSnapshot {
    fn current_or_default(&self) -> AudioSettingsSnapshot {
        match self {
            Self::Unset => AudioSettingsSnapshot::default(),
            Self::Cached(snapshot) => snapshot.clone(),
        }
    }

    fn update_if_newer(&mut self, snapshot: AudioSettingsSnapshot) -> bool {
        match self {
            Self::Unset => {
                *self = Self::Cached(snapshot);
                true
            }
            Self::Cached(existing) => {
                if snapshot.revision < existing.revision {
                    return false;
                }
                if snapshot.revision == existing.revision && snapshot == *existing {
                    return false;
                }
                *existing = snapshot;
                true
            }
        }
    }
}

/// Serialized work item executed against `Service<dyn AudioOutputHost>` off the actor turn thread.
#[derive(Debug, Clone, PartialEq)]
enum OutputWorkItem {
    Attach,
    Apply(AudioOutputCommand),
}

/// Host feed handle passed through [`AudioConfig`] so [`Audio`] can register a reactive change listener on
/// `Service<dyn AudioOutputHost>` when the first output subscriber attaches.
pub struct AudioSnapshotFeed(pub Arc<Feed<AudioSettingsSnapshot>>);

impl Resource for AudioSnapshotFeed {}

/// Host-side state kept behind a [`Handle`](aethereal_actor::Handle) by [`Audio`].
pub struct AudioState {
    sample_rate_hertz: u32,
    next_track_id: u32,
    next_instrument_id: u32,
    next_reverb_id: u32,
    next_job_serial: u64,
    tracks: BTreeMap<TrackId, TrackEntry>,
    master_bus: MasterBus,
    score: Score,
    instruments: BTreeMap<InstrumentId, Arc<SampleBank>>,
    reverbs: BTreeMap<ReverbId, Arc<ConvolverIr>>,
    last_scrub_beat_micros: Option<u64>,
    active_scrub_notes: Vec<(TrackId, u8)>,
    output_host_phase: OutputHostPhase,
    output_job_phase: OutputJobPhase,
    pending_output_work: VecDeque<OutputWorkItem>,
    cached_output_snapshot: CachedOutputSnapshot,
}

impl Resource for AudioState {}

impl AudioState {
    fn new(sample_rate_hertz: u32) -> Self {
        Self {
            sample_rate_hertz,
            next_track_id: 1,
            next_instrument_id: 1,
            next_reverb_id: 1,
            next_job_serial: 1,
            tracks: BTreeMap::new(),
            master_bus: MasterBus::default(),
            score: Score::default(),
            instruments: BTreeMap::new(),
            reverbs: BTreeMap::new(),
            last_scrub_beat_micros: None,
            active_scrub_notes: Vec::new(),
            output_host_phase: OutputHostPhase::Unattached,
            output_job_phase: OutputJobPhase::Idle,
            pending_output_work: VecDeque::new(),
            cached_output_snapshot: CachedOutputSnapshot::Unset,
        }
    }

    fn allocate_serial(&mut self) -> u64 {
        let serial = self.next_job_serial;
        self.next_job_serial = self.next_job_serial.saturating_add(1);

        serial
    }
}

/// Resource wrapper transferring a freshly decoded `Arc<SampleBank>` from [`LoadInstrumentJob`] to [`Audio`].
pub struct LoadedSampleBank(pub Arc<SampleBank>);

impl Resource for LoadedSampleBank {}

/// Resource wrapper transferring a freshly pre-partitioned `Arc<ConvolverIr>` from [`LoadReverbJob`] to [`Audio`].
pub struct LoadedConvolverIr(pub Arc<ConvolverIr>);

impl Resource for LoadedConvolverIr {}

/// Internal compute-job reply handed from [`LoadInstrumentJob`] back to [`Audio`].
#[derive(Bound)]
#[kind(name = "aether.audio.loaded_instrument")]
pub enum LoadedInstrument {
    /// SFZ instrument decoded and resampled into a shared immutable [`SampleBank`].
    Ready {
        /// Newly decoded bank handed back as a [`Resource`].
        bank: Given<LoadedSampleBank>,
        /// Metadata summary forwarded in [`InstrumentLoaded`].
        summary: InstrumentSummary,
    },
    /// Asset store read or SFZ/WAV decode failed cleanly.
    Refused(AudioRefused),
}

/// Internal compute-job reply handed from [`LoadReverbJob`] back to [`Audio`].
#[derive(Bound)]
#[kind(name = "aether.audio.loaded_reverb")]
pub enum LoadedReverb {
    /// Reverb impulse response decoded and pre-partitioned into a shared immutable [`ConvolverIr`].
    Ready {
        /// Newly partitioned IR handed back as a [`Resource`].
        ir: Given<LoadedConvolverIr>,
        /// Length of the impulse response in milliseconds.
        duration_millis: u32,
    },
    /// Asset store read or WAV decode failed cleanly.
    Refused(AudioRefused),
}

/// Compute job that reads an SFZ manifest and its unique sample WAVs via [`AudioAssetStore`] and decodes them into an
/// immutable [`SampleBank`] off the actor turn thread (ADR-0018, ADR-0034, ADR-0073 §4–5).
#[derive(Bound)]
#[kind(name = "aether.audio.load_instrument_job")]
struct LoadInstrumentJob {
    asset: AssetKey,
    sample_rate_hertz: u32,
}

impl Job for LoadInstrumentJob {
    type Done = LoadedInstrument;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<LoadedInstrument, Fault> {
        let loaded = load_instrument_from_store(&self.asset, self.sample_rate_hertz, job).await;
        match loaded {
            Ok(bank) => {
                let summary = InstrumentSummary {
                    name: bank.name.clone(),
                    region_count: u32::try_from(bank.regions.len()).unwrap_or(u32::MAX),
                    velocity_layers: bank.velocity_layers,
                    memory_bytes: bank.memory_bytes,
                };
                let given = job.hand(LoadedSampleBank(Arc::new(bank)));

                Ok(LoadedInstrument::Ready { bank: given, summary })
            }
            Err(refused) => Ok(LoadedInstrument::Refused(refused)),
        }
    }
}

/// Compute job that reads a reverb IR WAV via [`AudioAssetStore`] and pre-partitions it into an immutable
/// [`ConvolverIr`] off the actor turn thread (ADR-0018, ADR-0034, ADR-0073 §4–5).
#[derive(Bound)]
#[kind(name = "aether.audio.load_reverb_job")]
struct LoadReverbJob {
    asset: AssetKey,
    sample_rate_hertz: u32,
}

impl Job for LoadReverbJob {
    type Done = LoadedReverb;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<LoadedReverb, Fault> {
        let loaded = load_reverb_from_store(&self.asset, self.sample_rate_hertz, job).await;
        match loaded {
            Ok(ir) => {
                let duration_millis = ir.duration_millis();
                let given = job.hand(LoadedConvolverIr(Arc::new(ir)));

                Ok(LoadedReverb::Ready { ir: given, duration_millis })
            }
            Err(refused) => Ok(LoadedReverb::Refused(refused)),
        }
    }
}

async fn load_instrument_from_store(
    asset: &AssetKey,
    sample_rate_hertz: u32,
    job: &Running,
) -> Result<SampleBank, AudioRefused> {
    let Some(store) = job.service::<dyn AudioAssetStore>() else {
        return Err(AudioRefused::AssetMissing { asset: asset.clone() });
    };

    let manifest_bytes = match store.read_instrument_manifest(asset).await {
        Ok(bytes) => bytes,
        Err(AssetStoreError::Missing) => return Err(AudioRefused::AssetMissing { asset: asset.clone() }),
        Err(AssetStoreError::InvalidKey) => {
            return Err(AudioRefused::InvalidRange { reason: text!("invalid instrument asset key") });
        }
        Err(AssetStoreError::Io(reason)) => return Err(AudioRefused::DecodeFailed { asset: asset.clone(), reason }),
    };

    let sfz_source = str::from_utf8(&manifest_bytes).map_err(|error| AudioRefused::DecodeFailed {
        asset: asset.clone(),
        reason: text!("SFZ manifest is not valid UTF-8: {error}"),
    })?;

    let document = parse_sfz(sfz_source)
        .map_err(|error| AudioRefused::DecodeFailed { asset: asset.clone(), reason: text!("{error}") })?;
    if document.regions.is_empty() {
        return Err(AudioRefused::DecodeFailed {
            asset: asset.clone(),
            reason: text!("SFZ instrument defines no sample regions"),
        });
    }

    let mut unique_paths = BTreeSet::new();
    for spec in &document.regions {
        let resolved = resolve_sample_path(document.default_path.as_str(), spec.sample_path.as_str())
            .map_err(|error| AudioRefused::DecodeFailed { asset: asset.clone(), reason: text!("{error}") })?;
        unique_paths.insert(resolved);
    }

    let mut sample_files: BTreeMap<Str, Vec<u8>> = BTreeMap::new();
    for path in unique_paths {
        let bytes = match store.read_instrument_file(asset, path.as_str()).await {
            Ok(bytes) => bytes,
            Err(AssetStoreError::Missing) => return Err(AudioRefused::AssetMissing { asset: asset.clone() }),
            Err(AssetStoreError::InvalidKey) => {
                return Err(AudioRefused::InvalidRange { reason: text!("invalid sample relative path") });
            }
            Err(AssetStoreError::Io(reason)) => {
                return Err(AudioRefused::DecodeFailed { asset: asset.clone(), reason });
            }
        };
        sample_files.insert(path, bytes);
    }

    SampleBank::from_document(asset.0.clone(), &document, sample_rate_hertz, |path| {
        sample_files
            .remove(path)
            .ok_or_else(|| SampleLoadError::AssetRead { path: Str::copy_str(path), reason: text!("missing sample") })
    })
    .map_err(|error| AudioRefused::DecodeFailed { asset: asset.clone(), reason: text!("{error}") })
}

async fn load_reverb_from_store(
    asset: &AssetKey,
    sample_rate_hertz: u32,
    job: &Running,
) -> Result<ConvolverIr, AudioRefused> {
    let Some(store) = job.service::<dyn AudioAssetStore>() else {
        return Err(AudioRefused::AssetMissing { asset: asset.clone() });
    };

    let wav_bytes = match store.read_reverb_ir(asset).await {
        Ok(bytes) => bytes,
        Err(AssetStoreError::Missing) => return Err(AudioRefused::AssetMissing { asset: asset.clone() }),
        Err(AssetStoreError::InvalidKey) => {
            return Err(AudioRefused::InvalidRange { reason: text!("invalid reverb asset key") });
        }
        Err(AssetStoreError::Io(reason)) => return Err(AudioRefused::DecodeFailed { asset: asset.clone(), reason }),
    };

    ConvolverIr::from_wav_bytes(
        &wav_bytes,
        sample_rate_hertz,
        DEFAULT_REVERB_PARTITION_FRAMES,
        DEFAULT_MAX_REVERB_PARTITIONS,
    )
    .map_err(|error| AudioRefused::DecodeFailed { asset: asset.clone(), reason: text!("{error}") })
}

/// Immutable snapshot handed into a compute [`Job`] to render [`BounceWav`] off the actor turn thread.
struct BounceSnapshot {
    score: Score,
    master_bus: MasterBus,
    tracks: Vec<(TrackId, TrackStrip, Option<Arc<SampleBank>>)>,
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
            &snapshot.tracks,
            snapshot.reverb_ir,
        );
        let wav_bytes = encode_wav_pcm16(&rendered.pcm_interleaved, rendered.sample_rate_hertz);
        let wav = job.put(wav_bytes);
        let bounced =
            BouncedWav { wav, peak_decibels: rendered.peak_decibels, duration_millis: rendered.duration_millis };

        Ok(BounceWavOutcome::Bounced(bounced))
    }
}

/// Compute job that renders a [`Score`] snapshot deterministically to WAV PCM16, WAV Float32, or CBR MP3, with
/// optional track filtering for stem export (ADR-0018, ADR-0073 §3).
#[derive(Bound)]
#[kind(name = "aether.audio.bounce_audio_job")]
struct BounceAudioJob {
    snapshot: Given<BounceSnapshot>,
    request: BounceAudio,
}

impl Job for BounceAudioJob {
    type Done = BounceAudioOutcome;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<BounceAudioOutcome, Fault> {
        let snapshot = job.take(self.snapshot)?;
        let config = MixerConfig { sample_rate_hertz: self.request.sample_rate_hertz, ..MixerConfig::default() };
        let rendered = render_score_tracks_offline(
            &snapshot.score,
            config,
            self.request.start_beat_micros,
            self.request.end_beat_micros,
            self.request.tail_millis,
            snapshot.master_bus,
            &snapshot.tracks,
            snapshot.reverb_ir,
            &self.request.tracks,
        );

        let encoded = match self.request.format {
            AudioExportFormat::WavPcm16 => Ok(encode_wav_pcm16(&rendered.pcm_interleaved, rendered.sample_rate_hertz)),
            AudioExportFormat::WavFloat32 => Ok(encode_wav_f32(&rendered.pcm_interleaved, rendered.sample_rate_hertz)),
            AudioExportFormat::Mp3 { bitrate } => {
                encode_mp3(&rendered.pcm_interleaved, rendered.sample_rate_hertz, bitrate)
            }
        };

        let outcome = match encoded {
            Ok(raw) => {
                let bytes = job.put(raw);
                let bounced = BouncedAudio {
                    bytes,
                    format: self.request.format,
                    peak_decibels: rendered.peak_decibels,
                    duration_millis: rendered.duration_millis,
                };

                BounceAudioOutcome::Bounced(bounced)
            }
            Err(error) => BounceAudioOutcome::Refused(AudioRefused::BounceFailed { reason: text!("{error}") }),
        };

        Ok(outcome)
    }
}

/// Optional boot feed transferred into [`AttachAudioOutputJob`].
#[derive(Bound)]
#[kind(name = "aether.audio.pending_feed_arg")]
enum PendingFeedArg {
    Detached,
    Attached(Given<AudioSnapshotFeed>),
}

/// One-shot compute job attaching [`Audio`]'s reactive [`Feed<AudioSettingsSnapshot>`] listener to
/// `Service<dyn AudioOutputHost>` and reading the initial snapshot (falling back cleanly to
/// [`AudioSettingsSnapshot::default`] on headless or browser hosts that provide no `AudioOutputHost`).
#[derive(Bound)]
#[kind(name = "aether.audio.attach_output_job")]
struct AttachAudioOutputJob {
    feed: PendingFeedArg,
}

impl Job for AttachAudioOutputJob {
    type Done = AudioSettingsSnapshot;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<AudioSettingsSnapshot, Fault> {
        let taken_feed = match self.feed {
            PendingFeedArg::Detached => None,
            PendingFeedArg::Attached(given) => job.take(given).ok(),
        };
        let Some(host) = job.service::<dyn AudioOutputHost>() else {
            return Ok(AudioSettingsSnapshot::default());
        };
        if let Some(feed_resource) = taken_feed {
            let feed = Arc::clone(&feed_resource.0);
            host.set_change_listener(Arc::new(move |snapshot| {
                let _ = feed.push(snapshot);
            }));
        }

        Ok(host.snapshot())
    }
}

/// Off-thread compute job executing one [`AudioOutputCommand`] against `Service<dyn AudioOutputHost>`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.audio.apply_output_job")]
struct ApplyAudioOutputJob {
    command: AudioOutputCommand,
}

impl Job for ApplyAudioOutputJob {
    type Done = AudioSettingsSnapshot;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<AudioSettingsSnapshot, Fault> {
        let Some(host) = job.service::<dyn AudioOutputHost>() else {
            return Ok(AudioSettingsSnapshot::default());
        };

        Ok(host.apply(self.command))
    }
}

impl Audio {
    /// Initializes [`Audio`], adopting its boot-handed [`AudioBridge`](crate::AudioBridge) and subscribing to [`Tick`].
    pub fn handle_begin(config: AudioConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let bridge = turn.take(config.bridge)?;
        let (output_source, pending_output_feed) = match config.output_feed {
            AudioOutputFeedConfig::Detached => (AudioOutputSource::Detached, PendingOutputFeed::None),
            AudioOutputFeedConfig::Attached { source, feed } => {
                (AudioOutputSource::Attached(turn.take(source)?), PendingOutputFeed::Ready(turn.take(feed)?))
            }
        };
        let state = turn.keep(AudioState::new(config.sample_rate_hertz))?;
        turn.subscribe::<Tick>();

        Ok(Self {
            bridge,
            state,
            subscribers: Subscribers::new(),
            output_subscribers: Subscribers::new(),
            output_source,
            pending_output_feed,
            pending_bounces: BTreeMap::new(),
            pending_audio_bounces: BTreeMap::new(),
            pending_instruments: BTreeMap::new(),
            pending_reverbs: BTreeMap::new(),
        })
    }

    /// Number of actors currently subscribed to live [`AudioSettingsSnapshot`] updates.
    #[must_use]
    pub fn output_subscriber_count(&self) -> usize {
        self.output_subscribers.references().len()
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

    /// Creates a new logical mixer track, binds any loaded instrument bank, and forwards track setup to
    /// [`AudioBridge`](crate::AudioBridge).
    pub fn handle_create_track(
        &mut self,
        request: &CreateTrack,
        turn: &mut Turn<'_, Self>,
    ) -> Result<TrackCreated, Fault> {
        let (track, bound_instrument, sample_bank) = {
            let state = turn.open(&mut self.state)?;
            let id = TrackId::new(state.next_track_id);
            state.next_track_id = state.next_track_id.saturating_add(1);
            let found_bank = request.instrument.and_then(|inst_id| state.instruments.get(&inst_id).cloned());
            let bound = found_bank.as_ref().and(request.instrument);
            state.tracks.insert(id, TrackEntry { strip: TrackStrip::default(), instrument: bound });

            (id, bound, found_bank)
        };

        let (create_full, bank_full) = {
            let bridge = turn.open(&mut self.bridge)?;
            let create_full = bridge.send(AudioCommand::CreateTrack { track, instrument: bound_instrument }).is_err();
            let bank_full = sample_bank
                .is_some_and(|bank| bridge.send(AudioCommand::SetTrackSampleBank { track, bank: Some(bank) }).is_err());

            (create_full, bank_full)
        };
        if create_full {
            turn.log(Level::Warn, "audio command ring full while creating track");
        }
        if bank_full {
            turn.log(Level::Warn, "audio command ring full while binding track instrument");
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

    /// Dispatches an asynchronous [`LoadInstrument`] compute job over the host's [`AudioAssetStore`].
    pub fn handle_load_instrument(
        &mut self,
        request: LoadInstrument,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<LoadInstrumentOutcome>, Fault> {
        let (held, later) = turn.hold();
        let (serial, sample_rate_hertz) = {
            let state = turn.open(&mut self.state)?;
            (state.allocate_serial(), state.sample_rate_hertz)
        };

        let job = LoadInstrumentJob { asset: request.asset, sample_rate_hertz };
        turn.run(&job, &LoadingInstrument { serial })?;
        self.pending_instruments.insert(serial, held);

        Ok(later)
    }

    /// Installs a freshly decoded [`SampleBank`] from a [`LoadInstrument`] compute job and answers the waiting caller.
    pub fn handle_instrument_loaded(
        &mut self,
        (answered, LoadingInstrument { serial }): (Answered<LoadedInstrument>, LoadingInstrument),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending_instruments.remove(&serial) else {
            return Ok(());
        };

        let outcome = match answered {
            Answered::Yes(LoadedInstrument::Ready { bank, summary }) => {
                let bank_handle = turn.take(bank)?;
                let bank = Arc::clone(&turn.resource(&bank_handle)?.0);
                let _ = turn.give(bank_handle)?;
                let instrument = {
                    let state = turn.open(&mut self.state)?;
                    let id = InstrumentId::new(state.next_instrument_id);
                    state.next_instrument_id = state.next_instrument_id.saturating_add(1);
                    state.instruments.insert(id, bank);

                    id
                };

                LoadInstrumentOutcome::Loaded(InstrumentLoaded { instrument, summary })
            }
            Answered::Yes(LoadedInstrument::Refused(refused)) => LoadInstrumentOutcome::Refused(refused),
            Answered::No(_) => LoadInstrumentOutcome::Refused(AudioRefused::DecodeFailed {
                asset: AssetKey::new(text!("")),
                reason: text!("instrument load job did not complete"),
            }),
        };

        turn.answer(held, &outcome)?;

        Ok(())
    }

    /// Unloads a loaded instrument, unbinds affected tracks on [`AudioBridge`](crate::AudioBridge), and drains retired
    /// assets off the audio thread.
    pub fn handle_unload_instrument(&mut self, mail: UnloadInstrument, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let unbound_tracks: Vec<TrackId> = {
            let state = turn.open(&mut self.state)?;
            state.instruments.remove(&mail.instrument);
            let mut affected = Vec::new();
            for (&track, entry) in &mut state.tracks {
                if entry.instrument == Some(mail.instrument) {
                    entry.instrument = None;
                    affected.push(track);
                }
            }

            affected
        };

        let ring_full = {
            let bridge = turn.open(&mut self.bridge)?;
            let mut full = false;
            for track in unbound_tracks {
                if bridge.send(AudioCommand::SetTrackSampleBank { track, bank: None }).is_err() {
                    full = true;
                    break;
                }
            }
            let _ = bridge.drain_retired();

            full
        };
        if ring_full {
            turn.log(Level::Warn, "audio command ring full while unloading instrument");
        }

        Ok(())
    }

    /// Dispatches an asynchronous [`LoadReverbIr`] compute job over the host's [`AudioAssetStore`].
    pub fn handle_load_reverb_ir(
        &mut self,
        request: LoadReverbIr,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<LoadReverbOutcome>, Fault> {
        let (held, later) = turn.hold();
        let (serial, sample_rate_hertz) = {
            let state = turn.open(&mut self.state)?;
            (state.allocate_serial(), state.sample_rate_hertz)
        };

        let job = LoadReverbJob { asset: request.asset, sample_rate_hertz };
        turn.run(&job, &LoadingReverb { serial })?;
        self.pending_reverbs.insert(serial, held);

        Ok(later)
    }

    /// Installs a freshly partitioned [`ConvolverIr`] from a [`LoadReverbIr`] compute job and answers the waiting caller.
    pub fn handle_reverb_loaded(
        &mut self,
        (answered, LoadingReverb { serial }): (Answered<LoadedReverb>, LoadingReverb),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending_reverbs.remove(&serial) else {
            return Ok(());
        };

        let outcome = match answered {
            Answered::Yes(LoadedReverb::Ready { ir, duration_millis }) => {
                let ir_handle = turn.take(ir)?;
                let ir = Arc::clone(&turn.resource(&ir_handle)?.0);
                let _ = turn.give(ir_handle)?;
                let reverb = {
                    let state = turn.open(&mut self.state)?;
                    let id = ReverbId::new(state.next_reverb_id);
                    state.next_reverb_id = state.next_reverb_id.saturating_add(1);
                    state.reverbs.insert(id, ir);

                    id
                };

                LoadReverbOutcome::Loaded(ReverbLoaded { reverb, duration_millis })
            }
            Answered::Yes(LoadedReverb::Refused(refused)) => LoadReverbOutcome::Refused(refused),
            Answered::No(_) => LoadReverbOutcome::Refused(AudioRefused::DecodeFailed {
                asset: AssetKey::new(text!("")),
                reason: text!("reverb load job did not complete"),
            }),
        };

        turn.answer(held, &outcome)?;

        Ok(())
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

    /// Decodes a [`Score`] blob, compiles a [`CompiledScore`] off the audio thread, and moves it by value over
    /// [`AudioBridge`](crate::AudioBridge) for live transport playback, scrubbing, and offline WAV bounce.
    pub fn handle_load_score(&mut self, mail: &LoadScore, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let raw = turn.read(&mail.score);
        let decoded = from_bytes::<Score>(raw, &mut Budget::new(MAX_SCORE_BYTES));
        match decoded {
            Ok(score) => {
                let compiled = CompiledScore::from_score(&score);
                {
                    let state = turn.open(&mut self.state)?;
                    state.score = score;
                    state.last_scrub_beat_micros = None;
                    state.active_scrub_notes.clear();
                }

                let ring_full = {
                    let bridge = turn.open(&mut self.bridge)?;
                    bridge.send(AudioCommand::SetScore { score: compiled }).is_err()
                };
                if ring_full {
                    turn.log(Level::Warn, "audio command ring full on LoadScore");
                }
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

    /// Resolves interactive harmonic scrubbing against the loaded [`Score`] and sends note events to
    /// [`AudioBridge`](crate::AudioBridge).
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
        state
            .tracks
            .entry(mail.track)
            .and_modify(|entry| entry.strip = mail.strip)
            .or_insert(TrackEntry { strip: mail.strip, instrument: None });

        let bridge = turn.open(&mut self.bridge)?;
        if bridge.send(AudioCommand::SetTrackStrip { track: mail.track, strip: mail.strip }).is_err() {
            turn.log(Level::Warn, "audio command ring full on SetTrackStrip");
        }

        Ok(())
    }

    /// Updates the master bus configuration and forwards both bus parameters and resolved reverb IR to
    /// [`AudioBridge`](crate::AudioBridge).
    pub fn handle_set_master_bus(&mut self, mail: SetMasterBus, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let active_ir = {
            let state = turn.open(&mut self.state)?;
            state.master_bus = mail.bus;
            mail.bus.reverb.and_then(|id| state.reverbs.get(&id).cloned())
        };

        let (bus_full, ir_full) = {
            let bridge = turn.open(&mut self.bridge)?;
            let bus_full = bridge.send(AudioCommand::SetMasterBus { bus: mail.bus }).is_err();
            let ir_full = bridge.send(AudioCommand::SetReverbIr { ir: active_ir }).is_err();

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
    pub fn handle_unsubscribe_telemetry(
        &mut self,
        _: UnsubscribeTelemetry,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let sender = turn.sender();
        self.subscribers.unsubscribe(sender);

        Ok(())
    }

    /// Registers a subscriber for live [`AudioSettingsSnapshot`] pushes, attaching `Service<dyn AudioOutputHost>` on
    /// first demand and pushing the current snapshot cleanly.
    pub fn handle_subscribe_audio_output(
        &mut self,
        _: SubscribeAudioOutput,
        turn: &mut Turn<'_, Self, Speaks<(AudioSettingsSnapshot,)>>,
    ) -> Result<(), Fault> {
        let subscriber = *turn.from();
        self.output_subscribers.subscribe(turn, subscriber);

        let immediate_snapshot = {
            let state = turn.open(&mut self.state)?;
            match state.output_host_phase {
                OutputHostPhase::Attached => Some(state.cached_output_snapshot.current_or_default()),
                OutputHostPhase::Attaching => None,
                OutputHostPhase::Unattached => {
                    state.output_host_phase = OutputHostPhase::Attaching;
                    state.pending_output_work.push_back(OutputWorkItem::Attach);
                    None
                }
            }
        };

        if let Some(snapshot) = immediate_snapshot {
            turn.to(subscriber).send(&snapshot)?;
        } else {
            self.pump_output_work(turn)?;
        }

        Ok(())
    }

    /// Removes the sender from [`AudioSettingsSnapshot`] subscribers so closed settings panes receive zero idle pushes.
    pub fn handle_unsubscribe_audio_output(
        &mut self,
        _: UnsubscribeAudioOutput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let sender = turn.sender();
        self.output_subscribers.unsubscribe(sender);

        Ok(())
    }

    /// Queues one [`AudioOutputCommand`] for serialized off-thread execution against `Service<dyn AudioOutputHost>`,
    /// coalescing bursty slider `SetMasterGain` and duplicate `RefreshDevices` requests cleanly.
    pub fn handle_apply_audio_output(
        &mut self,
        command: AudioOutputCommand,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        {
            let state = turn.open(&mut self.state)?;
            match (&command, state.pending_output_work.back_mut()) {
                (
                    AudioOutputCommand::SetMasterGain(_),
                    Some(OutputWorkItem::Apply(AudioOutputCommand::SetMasterGain(slot))),
                ) => {
                    if let AudioOutputCommand::SetMasterGain(next) = command {
                        *slot = next;
                    }
                }
                (
                    AudioOutputCommand::RefreshDevices,
                    Some(OutputWorkItem::Apply(AudioOutputCommand::RefreshDevices)),
                ) => {}
                _ => {
                    state.pending_output_work.push_back(OutputWorkItem::Apply(command));
                }
            }
        }

        self.pump_output_work(turn)
    }

    /// Accepts reactive [`AudioSettingsSnapshot`] pushes brought from [`Audio`]'s own host `Source` and broadcasts
    /// monotonic updates to active output subscribers.
    pub fn handle_host_output_snapshot(
        &mut self,
        snapshot: AudioSettingsSnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_brought = turn.sender() == turn.me().into();
        if !is_brought {
            return Ok(());
        }

        let updated = {
            let state = turn.open(&mut self.state)?;
            state.cached_output_snapshot.update_if_newer(snapshot.clone())
        };
        if updated && !self.output_subscribers.references().is_empty() {
            turn.to(&self.output_subscribers).send(&snapshot)?;
        }

        Ok(())
    }

    /// Completes one serialized `Service<dyn AudioOutputHost>` attach or apply job, updates the cached snapshot,
    /// broadcasts to active subscribers, and pumps the next queued command if any.
    pub fn handle_audio_output_job_done(
        &mut self,
        (answered, context): (Answered<AudioSettingsSnapshot>, AudioOutputJobContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let broadcast = {
            let state = turn.open(&mut self.state)?;
            state.output_job_phase = OutputJobPhase::Idle;
            match context {
                AudioOutputJobContext::Attaching => {
                    state.output_host_phase = OutputHostPhase::Attached;
                    if let Answered::Yes(snapshot) = answered {
                        let _ = state.cached_output_snapshot.update_if_newer(snapshot);
                    } else if matches!(state.cached_output_snapshot, CachedOutputSnapshot::Unset) {
                        let _ = state.cached_output_snapshot.update_if_newer(AudioSettingsSnapshot::default());
                    }
                    Some(state.cached_output_snapshot.current_or_default())
                }
                AudioOutputJobContext::Applying => match answered {
                    Answered::Yes(snapshot) => {
                        if state.cached_output_snapshot.update_if_newer(snapshot) {
                            Some(state.cached_output_snapshot.current_or_default())
                        } else {
                            None
                        }
                    }
                    Answered::No(_) => None,
                },
            }
        };

        if let Some(snapshot) = broadcast {
            if !self.output_subscribers.references().is_empty() {
                turn.to(&self.output_subscribers).send(&snapshot)?;
            }
        }

        self.pump_output_work(turn)
    }

    fn pump_output_work<F: Guard<Self>>(&mut self, turn: &mut Turn<'_, Self, F>) -> Result<(), Fault> {
        let next_item = {
            let state = turn.open(&mut self.state)?;
            if state.output_job_phase == OutputJobPhase::Running {
                return Ok(());
            }
            let Some(item) = state.pending_output_work.pop_front() else {
                return Ok(());
            };
            state.output_job_phase = OutputJobPhase::Running;
            item
        };

        match next_item {
            OutputWorkItem::Attach => {
                let feed = match mem::replace(&mut self.pending_output_feed, PendingOutputFeed::None) {
                    PendingOutputFeed::None => PendingFeedArg::Detached,
                    PendingOutputFeed::Ready(handle) => PendingFeedArg::Attached(turn.give(handle)?),
                };
                let _ = turn.run(&AttachAudioOutputJob { feed }, &AudioOutputJobContext::Attaching)?;
            }
            OutputWorkItem::Apply(command) => {
                let _ = turn.run(&ApplyAudioOutputJob { command }, &AudioOutputJobContext::Applying)?;
            }
        }

        Ok(())
    }

    /// Drops ended subscribers from the telemetry and audio output broadcast lists.
    pub fn handle_ended(&mut self, ended: &Ended, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(ended);
        self.output_subscribers.ended(ended);

        Ok(())
    }

    /// Dispatches an offline [`BounceWav`] render onto a compute [`Job`], capturing loaded SFZ banks and reverb IR.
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
            let serial = state.allocate_serial();
            let tracks = state
                .tracks
                .iter()
                .map(|(&id, entry)| {
                    let bank = entry.instrument.and_then(|inst_id| state.instruments.get(&inst_id).cloned());
                    (id, entry.strip, bank)
                })
                .collect();
            let reverb_ir = state.master_bus.reverb.and_then(|id| state.reverbs.get(&id).cloned());
            let snap = BounceSnapshot { score: state.score.clone(), master_bus: state.master_bus, tracks, reverb_ir };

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

    /// Dispatches a multi-format, optionally stem-filtered offline [`BounceAudio`] render onto a compute [`Job`].
    pub fn handle_bounce_audio(
        &mut self,
        request: BounceAudio,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<BounceAudioOutcome>, Fault> {
        let (held, later) = turn.hold();

        let valid_range = request.end_beat_micros > request.start_beat_micros
            && request.end_beat_micros.saturating_sub(request.start_beat_micros) <= MAX_BOUNCE_BEAT_SPAN;
        if !valid_range {
            let refused =
                AudioRefused::InvalidRange { reason: text!("bounce beat range must be positive and bounded") };
            turn.answer(held, &BounceAudioOutcome::Refused(refused))?;
            return Ok(later);
        }

        let valid_rate = match request.format {
            AudioExportFormat::WavPcm16 | AudioExportFormat::WavFloat32 => {
                (8_000..=192_000).contains(&request.sample_rate_hertz)
            }
            AudioExportFormat::Mp3 { .. } => is_supported_mp3_sample_rate(request.sample_rate_hertz),
        };
        if !valid_rate {
            let reason = match request.format {
                AudioExportFormat::WavPcm16 | AudioExportFormat::WavFloat32 => {
                    text!("bounce sample_rate_hertz must be within 8000..=192000")
                }
                AudioExportFormat::Mp3 { .. } => {
                    text!("MP3 bounce requires sample_rate_hertz of 32000, 44100, or 48000")
                }
            };
            let refused = AudioRefused::InvalidRange { reason };
            turn.answer(held, &BounceAudioOutcome::Refused(refused))?;
            return Ok(later);
        }

        let snapshot_result = {
            let state = turn.open(&mut self.state)?;
            if state.score.tracks.is_empty() {
                Err(AudioRefused::InvalidRange { reason: text!("no score loaded to bounce") })
            } else {
                let unknown_track = request.tracks.iter().any(|track_id| {
                    !state.tracks.contains_key(track_id)
                        && !state.score.tracks.iter().any(|entry| entry.track == *track_id)
                });
                if unknown_track {
                    Err(AudioRefused::InvalidRange { reason: text!("requested stem track does not exist") })
                } else {
                    let serial = state.allocate_serial();
                    let tracks = state
                        .tracks
                        .iter()
                        .map(|(&id, entry)| {
                            let bank = entry.instrument.and_then(|inst_id| state.instruments.get(&inst_id).cloned());
                            (id, entry.strip, bank)
                        })
                        .collect();
                    let reverb_ir = state.master_bus.reverb.and_then(|id| state.reverbs.get(&id).cloned());
                    let snap =
                        BounceSnapshot { score: state.score.clone(), master_bus: state.master_bus, tracks, reverb_ir };

                    Ok((serial, snap))
                }
            }
        };

        let (serial, snapshot) = match snapshot_result {
            Ok(ready) => ready,
            Err(refused) => {
                turn.answer(held, &BounceAudioOutcome::Refused(refused))?;
                return Ok(later);
            }
        };

        let snapshot_handle = turn.keep(snapshot)?;
        let snapshot_given = turn.give(snapshot_handle)?;
        let job = BounceAudioJob { snapshot: snapshot_given, request };
        turn.run(&job, &BouncingAudio { serial })?;
        self.pending_audio_bounces.insert(serial, held);

        Ok(later)
    }

    /// Completes a pending [`BounceAudio`] request when its compute [`Job`] finishes.
    pub fn handle_bounced_audio(
        &mut self,
        (answered, BouncingAudio { serial }): (Answered<BounceAudioOutcome>, BouncingAudio),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending_audio_bounces.remove(&serial) else {
            return Ok(());
        };
        let outcome = match answered {
            Answered::Yes(done) => done,
            Answered::No(_) => BounceAudioOutcome::Refused(AudioRefused::BounceFailed {
                reason: text!("offline audio bounce job did not complete"),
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
    use crate::engine::mixer_engine::DEFAULT_SAMPLE_RATE_HERTZ;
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
        let mut state = AudioState::new(DEFAULT_SAMPLE_RATE_HERTZ);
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
