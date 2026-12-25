//! The `Audio` root actor, its protocol, and its boot configuration (ADR-0073 §1).
//!
//! Every build sees [`Audio`], [`AudioProtocol`], and [`AudioConfig`], so WASM guests depend on `aethereal-audio`
//! without its `engine` feature and address `Audio` at its typed path with zero DSP or host code linked. Only builds
//! with `engine` compile the actor handlers and DSP resources (ADR-0006, ADR-0059).

use crate::mail::{
    AllNotesOff, AudioTelemetry, BounceAudio, BounceAudioOutcome, BounceWav, BounceWavOutcome, CreateTrack,
    LoadInstrument, LoadInstrumentOutcome, LoadReverbIr, LoadReverbOutcome, NoteOff, NoteOn, Pedal, RemoveTrack,
    SubscribeTelemetry, TrackCreated, UnloadInstrument, UnsubscribeTelemetry,
};
use crate::mixer::{SetMasterBus, SetTrackStrip};
use crate::score::{LoadScore, ScrubSlice, SetTransport};
use aethereal_actor::{Given, Handle, Held, Later, Speaks, Subscribers, actor, protocol};
use aethereal_data::{Bound, Plain};
use alloc::collections::BTreeMap;
#[cfg(feature = "engine")]
use {
    crate::engine::{AudioBridge, AudioState, LoadedInstrument, LoadedReverb},
    aethereal_actor::{Answered, Beginning, Ended, Fault, Tick, Turn},
};

/// Boot configuration handed to [`Audio`] by its chassis during bootstrap (ADR-0010, ADR-0029).
#[aethereal_data::kind(name = "aether.audio.config", erase(without = "engine"))]
#[derive(Bound)]
pub struct AudioConfig {
    /// Producer end of the lock-free bridge to the real-time [`MixerEngine`](crate::MixerEngine).
    pub bridge: Given<AudioBridge>,
    /// Output sample rate in hertz used by the audio engine.
    pub sample_rate_hertz: u32,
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

/// The audio capability root actor (ADR-0073).
///
/// Guests address `Audio` at `path::<Audio>(())` through [`AudioProtocol`]. The actor itself never runs audio DSP on
/// actor turns: it forwards real-time musical commands over [`AudioBridge`], drains retired `Arc` assets and publishes
/// [`AudioTelemetry`] on `Tick`, and dispatches instrument loads, reverb IR partitioning, and offline [`BounceWav`]
/// renders to compute jobs.
#[aethereal_data::kind(name = "aether.audio", erase(without = "engine"))]
#[derive(Bound)]
pub struct Audio {
    pub bridge: Handle<AudioBridge>,
    pub state: Handle<AudioState>,
    pub subscribers: Subscribers<(AudioTelemetry,)>,
    pub pending_bounces: BTreeMap<u64, Held<BounceWavOutcome>>,
    pub pending_audio_bounces: BTreeMap<u64, Held<BounceAudioOutcome>>,
    pub pending_instruments: BTreeMap<u64, Held<LoadInstrumentOutcome>>,
    pub pending_reverbs: BTreeMap<u64, Held<LoadReverbOutcome>>,
}

/// Protocol spoken by [`Audio`].
#[protocol(
    CreateTrack(answers = TrackCreated),
    RemoveTrack,
    LoadInstrument(answers = LoadInstrumentOutcome),
    UnloadInstrument,
    LoadReverbIr(answers = LoadReverbOutcome),
    NoteOn,
    NoteOff,
    Pedal,
    AllNotesOff,
    LoadScore,
    SetTransport,
    ScrubSlice,
    SetTrackStrip,
    SetMasterBus,
    SubscribeTelemetry,
    UnsubscribeTelemetry,
    BounceWav(answers = BounceWavOutcome),
    BounceAudio(answers = BounceAudioOutcome),
)]
pub struct AudioProtocol;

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
