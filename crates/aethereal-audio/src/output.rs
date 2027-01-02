//! Portable (`#![no_std]`) audio output device selection, live status, and master output control vocabulary
//! (ADR-0073 §6).
//!
//! These types are shared cleanly across `aethereal-chassis-desktop`, `aethereal-bloomery-desk`, and
//! `aethereal-chassis-bloomery` without duplicating schemas across crates.

use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// Why hardware audio output is not currently driving an active DAC stream.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.inactive_reason")]
pub enum AudioInactiveReason {
    /// The program did not register the `Audio` root actor or host audio output service.
    #[default]
    NotConfigured,
    /// The host reported no available audio output device (for example a headless CI runner or container).
    NoOutputDevice,
    /// The selected output device offered no supported sample format or channel layout.
    NoSupportedConfig,
    /// Opening or starting the hardware output stream failed.
    StreamStartFailed,
}

/// Desired audio output device routing chosen by the user or host defaults.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.device_selection")]
pub enum AudioDeviceSelection {
    /// Follow the operating system default audio output device and recover automatically when it changes.
    #[default]
    SystemDefault,
    /// Target a specific named audio output device, falling back to [`Self::SystemDefault`] if it disappears.
    Named(Str),
}

/// One audio output device reported by the host audio backend.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.output_device")]
pub struct AudioOutputDevice {
    /// Human-readable device name exposed by the OS audio backend.
    pub name: Str,
    /// Whether this device is currently the operating system default output device.
    pub is_default: bool,
}

/// Live state of the host hardware audio output stream.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.output_status")]
pub enum AudioOutputStatus {
    /// A hardware output stream is actively pulling stereo audio blocks.
    Active {
        /// Human-readable name of the active output device.
        device_name: Str,
        /// Active stream sample rate in hertz.
        sample_rate_hertz: u32,
        /// Active stream channel count.
        channel_count: u16,
    },
    /// No hardware output stream is currently running.
    Inactive {
        /// Why no hardware stream is active.
        reason: AudioInactiveReason,
    },
}

impl Default for AudioOutputStatus {
    fn default() -> Self {
        Self::Inactive { reason: AudioInactiveReason::NotConfigured }
    }
}

/// Operational notice surfaced alongside audio output state (for example automatic device fallback).
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.output_notice")]
pub enum AudioOutputNotice {
    /// No active notice.
    #[default]
    None,
    /// Human-readable operational notice.
    Message(Str),
}

impl AudioOutputNotice {
    /// Whether this notice carries a visible message.
    #[must_use]
    pub const fn is_present(&self) -> bool {
        matches!(self, Self::Message(_))
    }

    /// Notice text when present, or empty string when [`Self::None`].
    #[must_use]
    pub fn message(&self) -> Str {
        match self {
            Self::None => Str::empty(),
            Self::Message(text) => text.clone(),
        }
    }
}

/// Complete snapshot of host audio output state, device list, selection, and master output level.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.audio.settings_snapshot")]
pub struct AudioSettingsSnapshot {
    /// Monotonic revision bumped whenever host audio status, devices, or controls change.
    pub revision: u64,
    /// Current live or inactive hardware stream status.
    pub status: AudioOutputStatus,
    /// Active routing preference (`SystemDefault` or a specific device name).
    pub selection: AudioDeviceSelection,
    /// Enumerated host audio output devices.
    pub devices: Vec<AudioOutputDevice>,
    /// Master output linear gain multiplier clamped to `0.0..=1.0` (default `1.0`).
    pub master_gain: f32,
    /// Whether master audio output is muted (default `false`).
    pub muted: bool,
    /// Non-fatal fallback or recovery notice surfaced to the user.
    pub notice: AudioOutputNotice,
}

impl Default for AudioSettingsSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            status: AudioOutputStatus::default(),
            selection: AudioDeviceSelection::SystemDefault,
            devices: Vec::new(),
            master_gain: 1.0,
            muted: false,
            notice: AudioOutputNotice::None,
        }
    }
}

/// Control command sent to a host audio output controller.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.audio.output_command")]
pub enum AudioOutputCommand {
    /// Re-enumerate host audio output devices without interrupting playback.
    RefreshDevices,
    /// Close and reopen the active audio output stream for the current selection.
    Reconnect,
    /// Switch output routing to `selection` and reopen the stream cleanly.
    SelectDevice(AudioDeviceSelection),
    /// Update master output linear gain (`0.0..=1.0`, clamped and NaN-safe).
    SetMasterGain(f32),
    /// Mute (`true`) or unmute (`false`) master audio output.
    SetMuted(bool),
    /// Clear any active operational notice.
    DismissNotice,
}

/// Subscribe to live [`AudioSettingsSnapshot`] pushes from [`Audio`](crate::Audio).
///
/// `Audio` pushes the current snapshot (attaching `Service<dyn AudioOutputHost>` on first demand, or falling back
/// cleanly to [`AudioSettingsSnapshot::default`] when no host audio output service is installed) and broadcasts every
/// subsequent update until [`UnsubscribeAudioOutput`] is sent or the subscriber ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.subscribe_audio_output")]
pub struct SubscribeAudioOutput;

/// Unsubscribe from live [`AudioSettingsSnapshot`] pushes from [`Audio`](crate::Audio).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.audio.unsubscribe_audio_output")]
pub struct UnsubscribeAudioOutput;

/// Clamps finite master output gain into `0.0..=1.0` and maps non-finite values (`NaN`, infinities) to exact `0.0`.
#[must_use]
pub fn sanitize_master_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
