//! Live desktop audio output state and control messages bridged between host `AudioOutputBridge`,
//! [`StageBus`](crate::StageBus), and `Desk` (`Settings -> Audio`).

pub use aethereal_audio::{
    AudioDeviceSelection, AudioInactiveReason, AudioOutputCommand, AudioOutputDevice, AudioOutputNotice,
    AudioOutputStatus, AudioSettingsSnapshot, sanitize_master_gain,
};
use aethereal_data::Plain;

/// Control commands forwarded from [`StageBus`](crate::StageBus) to host `AudioOutputBridge`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.audio_action")]
pub enum StageAudioAction {
    /// Re-enumerates host audio output devices without interrupting playback.
    RefreshDevices,
    /// Tears down and reopens the active audio output stream cleanly.
    Reconnect,
    /// Switches routing to `selection`, reopens the stream, and persists the preference.
    SelectDevice(AudioDeviceSelection),
    /// Updates live master output gain (`0.0..=1.0`) during continuous slider drag without writing disk prefs.
    PreviewMasterGain(f32),
    /// Updates live master output gain (`0.0..=1.0`) and persists the preference.
    SetMasterGain(f32),
    /// Mutes (`true`) or unmutes (`false`) master audio output and persists the preference.
    SetMuted(bool),
    /// Dismisses any operational fallback or recovery notice.
    DismissNotice,
}

/// Subscription sent by host `AudioOutputBridge` to receive [`StageAudioAction`] commands from [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_audio_bridge")]
pub struct SubscribeAudioBridge;

/// Host-to-`StageBus` live audio output snapshot sync emitted by `AudioOutputBridge`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.audio_sync")]
pub struct StageAudioSync {
    pub snapshot: AudioSettingsSnapshot,
}
