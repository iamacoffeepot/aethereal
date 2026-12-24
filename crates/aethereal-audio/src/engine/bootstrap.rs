//! Host bootstrap wiring for the [`Audio`] root actor (ADR-0029, ADR-0073 §1).

use crate::engine::bridge::{AudioBridge, AudioSink};
use crate::engine::mixer_engine::{
    DEFAULT_MAX_BLOCK_FRAMES, DEFAULT_MAX_TRACKS, DEFAULT_MAX_VOICES, DEFAULT_SAMPLE_RATE_HERTZ, MixerConfig,
};
use crate::engine::reverb::{DEFAULT_MAX_REVERB_PARTITIONS, DEFAULT_REVERB_PARTITION_FRAMES};
use crate::root::{Audio, AudioConfig};
use aethereal_data::Plain;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Serves, Unbuilt};

/// Configuration section `audio` for bootstrapping [`Audio`] on any host chassis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.settings")]
#[settings]
pub struct AudioSettings {
    /// Output sample rate in hertz (default `48_000`).
    #[flag]
    pub sample_rate_hertz: u32,
    /// Preallocated polyphonic voice count (default `128`).
    #[flag]
    pub max_voices: u32,
    /// Preallocated mixer track slots (default `32`).
    #[flag]
    pub max_tracks: u32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            sample_rate_hertz: DEFAULT_SAMPLE_RATE_HERTZ,
            max_voices: u32::try_from(DEFAULT_MAX_VOICES).unwrap_or(128),
            max_tracks: u32::try_from(DEFAULT_MAX_TRACKS).unwrap_or(32),
        }
    }
}

impl AudioSettings {
    /// Converts these settings into a [`MixerConfig`].
    #[must_use]
    pub const fn mixer_config(self) -> MixerConfig {
        MixerConfig {
            sample_rate_hertz: self.sample_rate_hertz,
            max_voices: self.max_voices as usize,
            max_tracks: self.max_tracks as usize,
            reverb_partition_frames: DEFAULT_REVERB_PARTITION_FRAMES,
            max_reverb_partitions: DEFAULT_MAX_REVERB_PARTITIONS,
            max_block_frames: DEFAULT_MAX_BLOCK_FRAMES,
        }
    }
}

impl<H: Host + Serves<AudioSink>> Bootstrap<H> for Audio {
    const SECTION: &'static str = "audio";
    type Settings = AudioSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: AudioSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        let (bridge, sink) = AudioBridge::pair(settings.mixer_config());
        let bridge = cx.hand(bridge);
        let config = AudioConfig { bridge, sample_rate_hertz: settings.sample_rate_hertz };
        cx.begin(&(), config)?;
        cx.serve::<AudioSink>(sink);

        Ok(())
    }
}
