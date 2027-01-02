//! The `Audio` root actor and its boot configuration (ADR-0073 §1, §6).
//!
//! Every build sees [`Audio`] and [`AudioConfig`], so WASM guests depend on `aethereal-audio`
//! without its `engine` feature and address `Audio` at its typed path with zero DSP or host code linked. Only builds
//! with `engine` compile the actor handlers and DSP resources (ADR-0006, ADR-0059).

use crate::mail::{
    AllNotesOff, AudioTelemetry, BounceAudio, BounceAudioOutcome, BounceWav, BounceWavOutcome, CreateTrack,
    LoadInstrument, LoadInstrumentOutcome, LoadReverbIr, LoadReverbOutcome, NoteOff, NoteOn, Pedal, RemoveTrack,
    SubscribeTelemetry, TrackCreated, UnloadInstrument, UnsubscribeTelemetry,
};
use crate::mixer::{SetMasterBus, SetTrackStrip};
use crate::output::{AudioOutputCommand, AudioSettingsSnapshot, SubscribeAudioOutput, UnsubscribeAudioOutput};
use crate::score::{LoadScore, ScrubSlice, SetTransport};
use aethereal_actor::{Given, Handle, Held, Later, Speaks, Subscribers, actor};
use aethereal_data::{Bound, Plain};
use alloc::collections::BTreeMap;
#[cfg(feature = "engine")]
use {
    crate::engine::{AudioBridge, AudioSnapshotFeed, AudioState, LoadedInstrument, LoadedReverb},
    aethereal_actor::{Answered, Beginning, Ended, Fault, Source, Tick, Turn},
};

/// Optional host change-notification feed handed to [`Audio`] at boot so `Service<dyn AudioOutputHost>` can push
/// reactive snapshots directly into [`Audio`]'s mailbox.
#[aethereal_data::kind(erase(without = "engine"))]
#[derive(Bound)]
pub enum AudioOutputFeedConfig {
    /// No external host change-notification feed attached.
    Detached,
    /// Host change-notification feed wired into [`Audio`]'s mailbox.
    Attached {
        /// Receiver end kept by [`Audio`] so pushed host snapshots arrive directly.
        source: Given<Source<AudioSettingsSnapshot>>,
        /// Producer end handed once to `Service<dyn AudioOutputHost>::set_change_listener`.
        feed: Given<AudioSnapshotFeed>,
    },
}

/// Owned [`Source<AudioSettingsSnapshot>`] kept alive by [`Audio`] while receiving reactive host output pushes.
#[aethereal_data::kind(erase(without = "engine"))]
#[derive(Bound)]
pub enum AudioOutputSource {
    /// No external host change-notification source attached.
    Detached,
    /// Active mailbox source for reactive host output snapshots.
    Attached(Handle<Source<AudioSettingsSnapshot>>),
}

/// Boot-handed [`AudioSnapshotFeed`] waiting to be installed on `Service<dyn AudioOutputHost>` on first demand.
#[aethereal_data::kind(erase(without = "engine"))]
#[derive(Bound)]
pub enum PendingOutputFeed {
    /// No feed remaining to hand off (detached or already installed).
    None,
    /// Feed handle ready to be handed to the initial attach job.
    Ready(Handle<AudioSnapshotFeed>),
}

/// Boot configuration handed to [`Audio`] by its chassis during bootstrap (ADR-0010, ADR-0029).
#[aethereal_data::kind(name = "aether.audio.config", erase(without = "engine"))]
#[derive(Bound)]
pub struct AudioConfig {
    /// Producer end of the lock-free bridge to the real-time [`MixerEngine`](crate::MixerEngine).
    pub bridge: Given<AudioBridge>,
    /// Output sample rate in hertz used by the audio engine.
    pub sample_rate_hertz: u32,
    /// Optional reactive change-notification feed from `Service<dyn AudioOutputHost>`.
    pub output_feed: AudioOutputFeedConfig,
}

/// Context kept by [`Audio`] while an offline [`BounceWav`] job is computing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.bouncing")]
pub struct Bouncing {
    /// Monotonic bounce request serial number.
    pub serial: u64,
}

/// Context kept by [`Audio`] while an offline [`BounceAudio`] job is computing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.bouncing_audio")]
pub struct BouncingAudio {
    /// Monotonic bounce request serial number.
    pub serial: u64,
}

/// Context kept by [`Audio`] while a [`LoadInstrument`] compute job is reading and decoding an SFZ bank.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.loading_instrument")]
pub struct LoadingInstrument {
    /// Monotonic load request serial number.
    pub serial: u64,
}

/// Context kept by [`Audio`] while a [`LoadReverbIr`] compute job is reading and partitioning a reverb IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.loading_reverb")]
pub struct LoadingReverb {
    /// Monotonic load request serial number.
    pub serial: u64,
}

/// Context distinguishing initial `Service<dyn AudioOutputHost>` attachment from [`AudioOutputCommand`] dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.output_job_context")]
pub enum AudioOutputJobContext {
    /// Initial job attaching the reactive host change listener and reading the first snapshot.
    Attaching,
    /// Job executing one [`AudioOutputCommand`] against `Service<dyn AudioOutputHost>`.
    Applying,
}

/// The audio capability root actor (ADR-0073).
///
/// Guests address `Audio` at `path::<Audio>(())`. The actor itself never runs audio DSP on
/// actor turns: it forwards real-time musical commands over [`AudioBridge`], drains retired `Arc` assets and publishes
/// [`AudioTelemetry`] on `Tick`, dispatches instrument loads, reverb IR partitioning, and offline [`BounceWav`]
/// renders to compute jobs, and observes/controls `Service<dyn AudioOutputHost>` off-thread for live output routing
/// and master volume settings.
#[aethereal_data::kind(name = "aether.audio", erase(without = "engine"))]
#[derive(Bound)]
pub struct Audio {
    pub bridge: Handle<AudioBridge>,
    pub state: Handle<AudioState>,
    pub subscribers: Subscribers<(AudioTelemetry,)>,
    pub output_subscribers: Subscribers<(AudioSettingsSnapshot,)>,
    pub output_source: AudioOutputSource,
    pub pending_output_feed: PendingOutputFeed,
    pub pending_bounces: BTreeMap<u64, Held<BounceWavOutcome>>,
    pub pending_audio_bounces: BTreeMap<u64, Held<BounceAudioOutcome>>,
    pub pending_instruments: BTreeMap<u64, Held<LoadInstrumentOutcome>>,
    pub pending_reverbs: BTreeMap<u64, Held<LoadReverbOutcome>>,
}

#[actor(run(with = "engine"))]
impl Audio {
    fn begin(config: AudioConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_tick(tick, turn)
    }

    #[request]
    fn create_track(&mut self, request: CreateTrack, turn: &mut Turn<'_, Self>) -> Result<TrackCreated, Fault> {
        self.handle_create_track(&request, turn)
    }

    #[tell]
    fn remove_track(&mut self, mail: RemoveTrack, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_remove_track(mail, turn)
    }

    #[request]
    fn load_instrument(
        &mut self,
        request: LoadInstrument,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<LoadInstrumentOutcome>, Fault> {
        self.handle_load_instrument(request, turn)
    }

    #[answer]
    fn instrument_loaded(
        &mut self,
        mail: (Answered<LoadedInstrument>, LoadingInstrument),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_instrument_loaded(mail, turn)
    }

    #[tell]
    fn unload_instrument(&mut self, mail: UnloadInstrument, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unload_instrument(mail, turn)
    }

    #[request]
    fn load_reverb_ir(
        &mut self,
        request: LoadReverbIr,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<LoadReverbOutcome>, Fault> {
        self.handle_load_reverb_ir(request, turn)
    }

    #[answer]
    fn reverb_loaded(
        &mut self,
        mail: (Answered<LoadedReverb>, LoadingReverb),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_reverb_loaded(mail, turn)
    }

    #[tell]
    fn note_on(&mut self, mail: NoteOn, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_note_on(mail, turn)
    }

    #[tell]
    fn note_off(&mut self, mail: NoteOff, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_note_off(mail, turn)
    }

    #[tell]
    fn pedal(&mut self, mail: Pedal, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_pedal(mail, turn)
    }

    #[tell]
    fn all_notes_off(&mut self, mail: AllNotesOff, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_all_notes_off(mail, turn)
    }

    #[tell]
    fn load_score(&mut self, mail: LoadScore, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_load_score(&mail, turn)
    }

    #[tell]
    fn set_transport(&mut self, mail: SetTransport, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_transport(mail, turn)
    }

    #[tell]
    fn scrub_slice(&mut self, mail: ScrubSlice, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_scrub_slice(mail, turn)
    }

    #[tell]
    fn set_track_strip(&mut self, mail: SetTrackStrip, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_track_strip(mail, turn)
    }

    #[tell]
    fn set_master_bus(&mut self, mail: SetMasterBus, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_master_bus(mail, turn)
    }

    #[tell]
    fn subscribe_telemetry(
        &mut self,
        mail: SubscribeTelemetry,
        turn: &mut Turn<'_, Self, Speaks<(AudioTelemetry,)>>,
    ) -> Result<(), Fault> {
        self.handle_subscribe_telemetry(mail, turn)
    }

    #[tell]
    fn unsubscribe_telemetry(&mut self, mail: UnsubscribeTelemetry, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unsubscribe_telemetry(mail, turn)
    }

    #[tell]
    fn subscribe_audio_output(
        &mut self,
        mail: SubscribeAudioOutput,
        turn: &mut Turn<'_, Self, Speaks<(AudioSettingsSnapshot,)>>,
    ) -> Result<(), Fault> {
        self.handle_subscribe_audio_output(mail, turn)
    }

    #[tell]
    fn unsubscribe_audio_output(
        &mut self,
        mail: UnsubscribeAudioOutput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_unsubscribe_audio_output(mail, turn)
    }

    #[tell]
    fn apply_audio_output(&mut self, command: AudioOutputCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_apply_audio_output(command, turn)
    }

    #[tell]
    fn host_output_snapshot(
        &mut self,
        snapshot: AudioSettingsSnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_host_output_snapshot(snapshot, turn)
    }

    #[answer]
    fn audio_output_job_done(
        &mut self,
        mail: (Answered<AudioSettingsSnapshot>, AudioOutputJobContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_audio_output_job_done(mail, turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ended(&ended, turn)
    }

    #[request]
    fn bounce_wav(&mut self, request: BounceWav, turn: &mut Turn<'_, Self>) -> Result<Later<BounceWavOutcome>, Fault> {
        self.handle_bounce_wav(request, turn)
    }

    #[answer]
    fn bounced(
        &mut self,
        mail: (Answered<BounceWavOutcome>, Bouncing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_bounced(mail, turn)
    }

    #[request]
    fn bounce_audio(
        &mut self,
        request: BounceAudio,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<BounceAudioOutcome>, Fault> {
        self.handle_bounce_audio(request, turn)
    }

    #[answer]
    fn bounced_audio(
        &mut self,
        mail: (Answered<BounceAudioOutcome>, BouncingAudio),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_bounced_audio(mail, turn)
    }
}

#[cfg(test)]
mod kind_parity_tests {
    use super::Audio;
    use aethereal_data::KindId;

    #[test]
    fn the_audio_kind_is_the_same_with_and_without_engine() {
        // Catches a field of `Audio` gated on a feature, a resource it holds laid out by what it is, or an erased copy
        // of its state laid out apart from the written one: a guest built without `engine` that lists `Audio` in its
        // `depends` would name a kind its host has none of, and every actor of it be refused where it is made.
        // Tripwire: the id of `Audio`s name and its states layout, identical with and without `engine`.
        assert_eq!(u64::from_le_bytes(KindId::of::<Audio>().plain_bytes()), 0x2a7b_67d1_b08d_6c7d);
    }
}
