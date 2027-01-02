//! Host DSP engine, lock-free bridge, convolution reverb, offline WAV renderer, asset store service, and runnable
//! [`Audio`](crate::Audio) actor handlers (ADR-0073).

mod actor;
mod asset_store;
mod biquad;
mod bootstrap;
mod bridge;
mod dynamics;
mod fft;
mod mixer_engine;
mod mp3;
mod offline;
mod output_host;
mod pedal;
mod reverb;
mod sfz;
mod smoother;
mod synth;
#[cfg(test)]
mod tests;
mod timeline;
mod wav;

pub use actor::{AudioSnapshotFeed, AudioState, LoadedInstrument, LoadedReverb};
#[cfg(not(target_arch = "wasm32"))]
pub use asset_store::FsAudioAssetStore;
pub use asset_store::{AssetStoreError, AudioAssetStore, MemoryAudioAssetStore};
pub use bootstrap::AudioSettings;
pub use bridge::{AudioBridge, AudioCommand, AudioSink, MasterOutputControl};
pub use mixer_engine::{
    DEFAULT_MAX_BLOCK_FRAMES, DEFAULT_MAX_TRACKS, DEFAULT_MAX_VOICES, DEFAULT_SAMPLE_RATE_HERTZ, MixerConfig,
    MixerEngine, RetiredAsset,
};
pub use mp3::{Mp3EncodeError, encode_mp3};
pub use offline::{OfflineRender, encode_wav_f32, encode_wav_pcm16, render_score_offline, render_score_tracks_offline};
pub use output_host::AudioOutputHost;
pub use reverb::{ConvolverIr, DEFAULT_MAX_REVERB_PARTITIONS, DEFAULT_REVERB_PARTITION_FRAMES};
pub use sfz::{
    SampleBank, SampleBuffer, SampleLoadError, SampleRegion, SampleTrigger, SfzDocument, SfzParseError, SfzRegionSpec,
    parse_sfz, resolve_sample_path,
};
pub use timeline::{CompiledScore, TimelineEvent, TimelineEventKind};
pub use wav::{DecodedAudio, MAX_WAV_SAMPLE_RATE_HERTZ, WavDecodeError, decode_wav, resample_stereo};
