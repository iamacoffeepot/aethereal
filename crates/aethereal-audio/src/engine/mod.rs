//! Host DSP engine, lock-free bridge, convolution reverb, offline WAV renderer, and runnable [`Audio`](crate::Audio)
//! actor handlers (ADR-0073).

mod actor;
mod biquad;
mod bootstrap;
mod bridge;
mod dynamics;
mod fft;
mod mixer_engine;
mod offline;
mod pedal;
mod reverb;
mod smoother;
mod synth;
#[cfg(test)]
mod tests;

pub use actor::AudioState;
pub use bootstrap::AudioSettings;
pub use bridge::{AudioBridge, AudioCommand, AudioSink};
pub use mixer_engine::{
    DEFAULT_MAX_BLOCK_FRAMES, DEFAULT_MAX_TRACKS, DEFAULT_MAX_VOICES, DEFAULT_SAMPLE_RATE_HERTZ, MixerConfig,
    MixerEngine, RetiredAsset,
};
pub use offline::{OfflineRender, encode_wav_f32, encode_wav_pcm16, render_offline, render_score_offline};
pub use reverb::{ConvolverIr, DEFAULT_MAX_REVERB_PARTITIONS, DEFAULT_REVERB_PARTITION_FRAMES};
pub use synth::SampleBank;
