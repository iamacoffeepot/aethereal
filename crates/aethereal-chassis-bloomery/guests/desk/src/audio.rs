//! `Settings -> Audio` view-model projection, sample-rate formatting, and output/volume control dispatch.

use crate::Desk;
use crate::desk_state::SettingsTab;
use crate::styles::DaemonBadgeTone;
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_stage::{
    AudioDeviceSelection, AudioInactiveReason, AudioOutputNotice, AudioOutputStatus, StageAudioAction, StageBusCommand,
    sanitize_master_gain,
};
use aethereal_data::{Str, text};

/// Projected row rendered for one enumerated OS output device in `Settings -> Audio`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceRowItem {
    pub id: u64,
    pub name: Str,
    pub is_default: bool,
    pub selected: bool,
    pub enabled: bool,
}

/// Formats sample rate in hertz cleanly (`48 kHz`, `44.1 kHz`, `96 kHz`, or `{rate} Hz`).
#[must_use]
fn format_sample_rate_hertz(sample_rate_hertz: u32) -> Str {
    if sample_rate_hertz >= 1_000 && sample_rate_hertz.is_multiple_of(1_000) {
        let khz = sample_rate_hertz / 1_000;
        text!("{khz} kHz")
    } else if sample_rate_hertz >= 1_000 && sample_rate_hertz.is_multiple_of(100) {
        let whole = sample_rate_hertz / 1_000;
        let tenth = (sample_rate_hertz % 1_000) / 100;
        text!("{whole}.{tenth} kHz")
    } else {
        text!("{sample_rate_hertz} Hz")
    }
}

/// Formats an inactive audio reason into concise user-facing text.
#[must_use]
const fn format_inactive_reason(reason: AudioInactiveReason) -> &'static str {
    match reason {
        AudioInactiveReason::NotConfigured => "Audio host not configured",
        AudioInactiveReason::NoOutputDevice => "No output device available",
        AudioInactiveReason::NoSupportedConfig => "No supported audio format",
        AudioInactiveReason::StreamStartFailed => "Audio stream failed to start",
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Whether `Settings -> Audio` is the active Settings tab.
    #[must_use]
    pub const fn is_settings_tab_audio(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::Audio)
    }

    /// Whether desktop audio host controls are available to operate on.
    #[must_use]
    pub const fn audio_can_control(&self) -> bool {
        !matches!(
            self.stage_hub.audio.status,
            AudioOutputStatus::Inactive { reason: AudioInactiveReason::NotConfigured }
        )
    }

    /// Status pill label (`Active` or `Inactive`).
    #[must_use]
    pub const fn audio_status_badge_label(&self) -> &'static str {
        match self.stage_hub.audio.status {
            AudioOutputStatus::Active { .. } => "Active",
            AudioOutputStatus::Inactive { .. } => "Inactive",
        }
    }

    /// Semantic tone for the `Settings -> Audio` live status badge.
    #[must_use]
    pub const fn audio_status_badge_tone(&self) -> DaemonBadgeTone {
        match self.stage_hub.audio.status {
            AudioOutputStatus::Active { .. } => DaemonBadgeTone::Running,
            AudioOutputStatus::Inactive { reason: AudioInactiveReason::NotConfigured } => DaemonBadgeTone::Neutral,
            AudioOutputStatus::Inactive {
                reason: AudioInactiveReason::NoOutputDevice | AudioInactiveReason::NoSupportedConfig,
            } => DaemonBadgeTone::Warning,
            AudioOutputStatus::Inactive { reason: AudioInactiveReason::StreamStartFailed } => DaemonBadgeTone::Danger,
        }
    }

    /// Primary status line: active device name when streaming, or concise inactive reason.
    #[must_use]
    pub fn audio_status_device_label(&self) -> Str {
        match &self.stage_hub.audio.status {
            AudioOutputStatus::Active { device_name, .. } => device_name.clone(),
            AudioOutputStatus::Inactive { reason } => Str::from_static(format_inactive_reason(*reason)),
        }
    }

    /// Trailing monospace format readout (`48 kHz · 2 ch`), or empty string when inactive.
    #[must_use]
    pub fn audio_status_meta_label(&self) -> Str {
        match self.stage_hub.audio.status {
            AudioOutputStatus::Active { sample_rate_hertz, channel_count, .. } => {
                let rate = format_sample_rate_hertz(sample_rate_hertz);
                text!("{} · {} ch", rate.as_str(), channel_count)
            }
            AudioOutputStatus::Inactive { .. } => Str::empty(),
        }
    }

    /// Whether the status strip has a trailing format readout to show.
    #[must_use]
    pub const fn audio_has_status_meta(&self) -> bool {
        matches!(self.stage_hub.audio.status, AudioOutputStatus::Active { .. })
    }

    /// Whether a fallback or recovery notice alert is currently active.
    #[must_use]
    pub const fn audio_has_notice(&self) -> bool {
        self.stage_hub.audio.notice.is_present()
    }

    /// Operational notice message text.
    #[must_use]
    pub fn audio_notice_message(&self) -> Str {
        self.stage_hub.audio.notice.message()
    }

    /// Current master output linear gain clamped to `0.0..=1.0`.
    #[must_use]
    pub fn audio_master_gain(&self) -> f32 {
        sanitize_master_gain(self.stage_hub.audio.master_gain)
    }

    /// Whether master audio output is muted.
    #[must_use]
    pub const fn audio_is_muted(&self) -> bool {
        self.stage_hub.audio.muted
    }

    /// Fixed-position Mute / Unmute button label.
    #[must_use]
    pub const fn audio_mute_button_label(&self) -> &'static str {
        if self.stage_hub.audio.muted {
            "Unmute"
        } else {
            "Mute"
        }
    }

    /// Monospace percentage label (`0%`–`100%`) beside the master volume slider.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn audio_master_volume_label(&self) -> Str {
        let percent = (self.audio_master_gain() * 100.0).round().clamp(0.0, 100.0) as u8;
        text!("{percent}%")
    }

    /// Whether `System Default` routing is currently selected.
    #[must_use]
    pub const fn audio_is_system_default_selected(&self) -> bool {
        matches!(self.stage_hub.audio.selection, AudioDeviceSelection::SystemDefault)
    }

    /// Helpful subtitle below the `System Default` device row.
    #[must_use]
    pub fn audio_system_default_detail(&self) -> Str {
        if let Some(default_dev) = self.stage_hub.audio.devices.iter().find(|dev| dev.is_default) {
            text!("Follows OS default ({})", default_dev.name.as_str())
        } else {
            Str::from_static("Follows the operating system default output device automatically")
        }
    }

    /// Whether at least one host output device was enumerated.
    #[must_use]
    pub fn audio_has_devices(&self) -> bool {
        !self.stage_hub.audio.devices.is_empty()
    }

    /// Projected enumerated output device rows for `Settings -> Audio`.
    #[must_use]
    pub fn audio_device_rows(&self) -> Vec<AudioDeviceRowItem> {
        let enabled = self.audio_can_control();
        self.stage_hub
            .audio
            .devices
            .iter()
            .enumerate()
            .map(|(index, device)| {
                let selected = match &self.stage_hub.audio.selection {
                    AudioDeviceSelection::SystemDefault => false,
                    AudioDeviceSelection::Named(name) => *name == device.name,
                };
                AudioDeviceRowItem {
                    id: u64::try_from(index).unwrap_or(u64::MAX),
                    name: device.name.clone(),
                    is_default: device.is_default,
                    selected,
                    enabled,
                }
            })
            .collect()
    }

    /// Switches to `Settings -> Audio` and requests a fresh device enumeration when audio is configured.
    pub fn select_settings_tab_audio(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.settings_tab = SettingsTab::Audio;
        if self.audio_can_control() {
            self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::RefreshDevices), turn)?;
        }
        Ok(())
    }

    /// Re-enumerates host audio output devices.
    pub fn refresh_audio_devices(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::RefreshDevices), turn)
    }

    /// Reopens the active audio output stream for the current selection.
    pub fn reconnect_audio_output(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::Reconnect), turn)
    }

    /// Routes audio output to `System Default`.
    pub fn select_audio_system_default(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        self.stage_hub.audio.selection = AudioDeviceSelection::SystemDefault;
        self.send_stage_command(
            &StageBusCommand::Audio(StageAudioAction::SelectDevice(AudioDeviceSelection::SystemDefault)),
            turn,
        )
    }

    /// Routes audio output to the enumerated device at `index`.
    pub fn select_audio_device_row(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(device) = self.stage_hub.audio.devices.get(idx) else {
            return Ok(());
        };
        let selection = AudioDeviceSelection::Named(device.name.clone());
        self.stage_hub.audio.selection = selection.clone();

        self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::SelectDevice(selection)), turn)
    }

    /// Toggles master audio mute immediately and persists the updated state.
    pub fn toggle_audio_mute(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let next_muted = !self.stage_hub.audio.muted;
        self.stage_hub.audio.muted = next_muted;

        self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::SetMuted(next_muted)), turn)
    }

    /// Updates live master output gain while dragging the slider.
    pub fn preview_audio_master_gain(&mut self, turn: &mut Turn<'_, Self>, value: f32) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let clamped = sanitize_master_gain(value);
        self.stage_hub.audio.master_gain = clamped;

        self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::PreviewMasterGain(clamped)), turn)
    }

    /// Commits and persists master output gain when slider dragging or keyboard stepping completes.
    pub fn commit_audio_master_gain(&mut self, turn: &mut Turn<'_, Self>, value: f32) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let clamped = sanitize_master_gain(value);
        self.stage_hub.audio.master_gain = clamped;

        self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::SetMasterGain(clamped)), turn)
    }

    /// Dismisses the active audio output notice banner.
    pub fn dismiss_audio_notice(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stage_hub.audio.notice = AudioOutputNotice::None;
        self.send_stage_command(&StageBusCommand::Audio(StageAudioAction::DismissNotice), turn)
    }
}
