//! Real-time audio, studio mixing, partitioned convolution reverb, and offline WAV bounce (ADR-0073).
//!
//! The crate is split into two feature tiers:
//!
//! - **Default (guest-safe, `#![no_std]` + `alloc`):** Pure `Plain` and `Bound` vocabulary types, typed identifiers
//!   ([`TrackId`], [`InstrumentId`], [`ReverbId`], [`ScoreId`], [`AssetKey`]), mixer strip and master bus parameters,
//!   musical timeline and scrubbing primitives, telemetry snapshots, and the erased
//!   [`Audio`] root actor marker. WASM guests depend on this tier with zero DSP or host-driver code linked.
//! - **`engine` feature:** The runnable [`Audio`] root actor, deterministic pure-Rust [`MixerEngine`], lock-free
//!   [`AudioBridge`] and [`AudioSink`] boundary with off-thread `Arc` retirement, 3-band parametric biquad EQ,
//!   partitioned FFT overlap-add convolution reverb ([`ConvolverIr`]), stereo bus compressor and true-peak limiter,
//!   built-in velocity-sensitive fallback piano synthesizer, [`AudioAssetStore`] host service, and deterministic offline
//!   WAV bounce.

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(feature = "engine"),
    allow(
        rustdoc::broken_intra_doc_links,
        reason = "the DSP engine and bridge named in crate docs sit behind the `engine` feature"
    )
)]

extern crate alloc;
#[cfg(any(feature = "engine", test))]
extern crate std;

#[cfg(feature = "engine")]
mod engine;
mod ids;
mod mail;
mod mixer;
mod output;
mod root;
mod score;

#[cfg(all(feature = "engine", not(target_arch = "wasm32")))]
pub use engine::FsAudioAssetStore;
#[cfg(feature = "engine")]
pub use engine::{
    AssetStoreError, AudioAssetStore, AudioBridge, AudioCommand, AudioOutputHost, AudioSettings, AudioSink,
    AudioSnapshotFeed, CompiledScore, ConvolverIr, DEFAULT_MAX_BLOCK_FRAMES, DEFAULT_MAX_REVERB_PARTITIONS,
    DEFAULT_MAX_TRACKS, DEFAULT_MAX_VOICES, DEFAULT_REVERB_PARTITION_FRAMES, DEFAULT_SAMPLE_RATE_HERTZ, DecodedAudio,
    MAX_WAV_SAMPLE_RATE_HERTZ, MasterOutputControl, MemoryAudioAssetStore, MixerConfig, MixerEngine, Mp3EncodeError,
    OfflineRender, RetiredAsset, SampleBank, SampleBuffer, SampleLoadError, SampleRegion, SampleTrigger, SfzDocument,
    SfzParseError, SfzRegionSpec, TimelineEvent, TimelineEventKind, WavDecodeError, decode_wav, encode_mp3,
    encode_wav_f32, encode_wav_pcm16, parse_sfz, render_score_offline, render_score_tracks_offline, resample_stereo,
    resolve_sample_path,
};
pub use ids::{AssetKey, InstrumentId, ReverbId, ScoreId, TrackId};
pub use mail::{
    AllNotesOff, AudioExportFormat, AudioRefused, AudioTelemetry, BounceAudio, BounceAudioOutcome, BounceWav,
    BounceWavOutcome, BouncedAudio, BouncedWav, CreateTrack, InstrumentLoaded, InstrumentSummary, LoadInstrument,
    LoadInstrumentOutcome, LoadReverbIr, LoadReverbOutcome, Mp3Bitrate, NoteOff, NoteOn, Pedal, PedalKind, RemoveTrack,
    ReverbLoaded, SoundingNote, SubscribeTelemetry, TrackCreated, UnloadInstrument, UnsubscribeTelemetry,
};
pub use mixer::{BusCompressor, EqBand, MasterBus, SetMasterBus, SetTrackStrip, ThreeBandEq, TrackStrip};
pub use output::{
    AudioDeviceSelection, AudioInactiveReason, AudioOutputCommand, AudioOutputDevice, AudioOutputNotice,
    AudioOutputStatus, AudioSettingsSnapshot, SubscribeAudioOutput, UnsubscribeAudioOutput, sanitize_master_gain,
};
pub use root::{
    Audio, AudioConfig, AudioOutputFeedConfig, AudioOutputJobContext, Bouncing, BouncingAudio, LoadingInstrument,
    LoadingReverb,
};
pub use score::{
    LoadScore, Score, ScoreNote, ScorePedal, ScoreTrack, ScrubMode, ScrubSlice, SetTransport, TempoPoint,
    TransportCommand,
};
