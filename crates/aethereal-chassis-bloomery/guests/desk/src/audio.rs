//! Direct [`Audio`](aethereal_audio::Audio) output observation/control, `Files` (`Mount::save()`) preference
//! persistence (`audio-prefs.json`), and `Settings -> Audio` view-model projection for [`Desk`].

use crate::Desk;
use crate::desk_state::SettingsTab;
use crate::styles::DaemonBadgeTone;
use aethereal_actor::{Answered, Beginning, Fault, Turn, path};
use aethereal_audio::{
    Audio, AudioDeviceSelection, AudioInactiveReason, AudioOutputCommand, AudioOutputNotice, AudioOutputStatus,
    AudioSettingsSnapshot, SubscribeAudioOutput, UnsubscribeAudioOutput, sanitize_master_gain,
};
use aethereal_data::{
    Budget, FilePath, Plain, Schema as _, SchemaNodes, Str, from_bytes, from_json, text, to_bytes, to_json_pretty,
};
use aethereal_files::{FileRead, FileWritten, Files, Mount, ReadFile, WriteFile, Writes};
use core::mem;
use core::str;

/// Relative path within `Mount::save()` where Studio audio output preferences are persisted.
pub const AUDIO_PREFS_PATH: &str = "audio-prefs.json";

/// Current on-disk JSON schema version for `audio-prefs.json`.
pub const AUDIO_PREFS_FORMAT_VERSION: u32 = 1;

/// Maximum JSON decode budget when loading `audio-prefs.json` (1 MiB).
const PREFS_JSON_BUDGET_BYTES: usize = 1024 * 1024;

/// Serializable Studio audio output preferences persisted at `audio-prefs.json` on `Mount::save()`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.audio.prefs_document")]
pub struct AudioPrefsDocument {
    pub format_version: u32,
    pub selection: AudioDeviceSelection,
    pub master_gain: f32,
    pub muted: bool,
}

impl Default for AudioPrefsDocument {
    fn default() -> Self {
        Self {
            format_version: AUDIO_PREFS_FORMAT_VERSION,
            selection: AudioDeviceSelection::SystemDefault,
            master_gain: 1.0,
            muted: false,
        }
    }
}

/// Decodes an [`AudioPrefsDocument`] from UTF-8 schema-driven JSON bytes, returning `None` for malformed payloads or
/// unsupported schema versions.
#[must_use]
pub fn decode_audio_prefs(bytes: &[u8]) -> Option<AudioPrefsDocument> {
    let text = str::from_utf8(bytes).ok()?;
    let schema = SchemaNodes::of(&AudioPrefsDocument::SHAPE);
    let mut budget = Budget::new(PREFS_JSON_BUDGET_BYTES);
    let encoded = from_json(&schema, text, &mut budget).ok()?;
    let mut decode_budget = Budget::new(PREFS_JSON_BUDGET_BYTES);
    let mut doc: AudioPrefsDocument = from_bytes(&encoded, &mut decode_budget).ok()?;
    if doc.format_version != AUDIO_PREFS_FORMAT_VERSION {
        return None;
    }
    doc.master_gain = sanitize_master_gain(doc.master_gain);

    Some(doc)
}

/// Encodes `doc` as pretty UTF-8 JSON bytes using `aethereal-data`'s schema-driven JSON codec.
#[must_use]
pub fn encode_audio_prefs(doc: &AudioPrefsDocument) -> Option<Vec<u8>> {
    let normalized = AudioPrefsDocument {
        format_version: AUDIO_PREFS_FORMAT_VERSION,
        selection: doc.selection.clone(),
        master_gain: sanitize_master_gain(doc.master_gain),
        muted: doc.muted,
    };
    let bytes = to_bytes(&normalized).ok()?;
    let schema = SchemaNodes::of(&AudioPrefsDocument::SHAPE);
    let mut budget = Budget::new(PREFS_JSON_BUDGET_BYTES);

    to_json_pretty(&schema, &bytes, &mut budget).ok().map(|json| json.as_str().as_bytes().to_vec())
}

/// Lifecycle phase of [`Desk`]'s on-demand subscription to [`Audio`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.audio_watch_phase")]
pub enum AudioWatchPhase {
    /// `Settings -> Audio` is closed: zero subscription and zero idle push traffic.
    #[default]
    Unsubscribed,
    /// `Settings -> Audio` is active: subscribed to [`Audio`] via [`SubscribeAudioOutput`].
    Subscribed,
}

/// Startup preference restore phase for `audio-prefs.json` on `Files` (`Mount::save()`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.audio_prefs_load_phase")]
pub enum AudioPrefsLoadPhase {
    /// Startup `ReadFile` has not been issued (for example in sandbox mode).
    #[default]
    Idle,
    /// Startup `ReadFile` is currently in flight.
    Loading,
    /// Startup `ReadFile` completed.
    Done,
}

/// Coalesced persistence state for writing `audio-prefs.json` to `Files` (`Mount::save()`).
#[derive(Debug, Default, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.audio_prefs_write_phase")]
pub enum AudioPrefsWritePhase {
    /// No `WriteFile` is currently in flight.
    #[default]
    Idle,
    /// One `WriteFile` is currently in flight.
    InFlight,
    /// One `WriteFile` is in flight and another newer document should be written once it finishes.
    InFlightWithPending(AudioPrefsDocument),
}

/// Ask context for reading `audio-prefs.json` from `Files` (`Mount::save()`) on `Desk` startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.reading_audio_prefs")]
pub struct ReadingAudioPrefs;

/// Ask context for writing `audio-prefs.json` to `Files` (`Mount::save()`) after persistent audio changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.writing_audio_prefs")]
pub struct WritingAudioPrefs;

/// Direct [`Audio`] output observation and `Files`-backed preference state owned by [`Desk`].
#[derive(Debug, Default, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.audio_state")]
pub struct DeskAudioState {
    pub watch: AudioWatchPhase,
    pub prefs_load: AudioPrefsLoadPhase,
    pub prefs_write: AudioPrefsWritePhase,
    pub snapshot: AudioSettingsSnapshot,
}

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

impl Desk {
    /// Starts the startup `Files::ReadFile` load for `audio-prefs.json` on `Mount::save()`.
    pub fn start_audio_prefs_load(&mut self, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        self.audio.prefs_load = AudioPrefsLoadPhase::Loading;
        turn.to(path::<Files>(()))
            .ask(&ReadFile { mount: Mount::save(), path: FilePath::new(AUDIO_PREFS_PATH) }, &ReadingAudioPrefs)?;

        Ok(())
    }

    /// Applies saved `audio-prefs.json` preferences directly to [`Audio`] when startup loading completes.
    pub fn on_audio_prefs_read(
        &mut self,
        answered: Answered<FileRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.audio.prefs_load = AudioPrefsLoadPhase::Done;
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            return Ok(());
        };
        let Some(doc) = decode_audio_prefs(turn.read(&bytes)) else {
            return Ok(());
        };

        self.audio.snapshot.selection = doc.selection.clone();
        self.audio.snapshot.master_gain = doc.master_gain;
        self.audio.snapshot.muted = doc.muted;

        let mut audio = turn.to(path::<Audio>(()));
        audio.send(&AudioOutputCommand::SetMasterGain(doc.master_gain))?;
        audio.send(&AudioOutputCommand::SetMuted(doc.muted))?;
        if doc.selection != AudioDeviceSelection::SystemDefault {
            audio.send(&AudioOutputCommand::SelectDevice(doc.selection))?;
        }

        Ok(())
    }

    /// Finishes an in-flight `Files::WriteFile` for `audio-prefs.json` and flushes any coalesced follow-up document.
    pub fn on_audio_prefs_written(
        &mut self,
        _answered: Answered<FileWritten>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match mem::take(&mut self.audio.prefs_write) {
            AudioPrefsWritePhase::InFlightWithPending(next_doc) => {
                self.audio.prefs_write = AudioPrefsWritePhase::InFlight;
                self.send_audio_prefs_write(&next_doc, turn)
            }
            AudioPrefsWritePhase::Idle | AudioPrefsWritePhase::InFlight => Ok(()),
        }
    }

    /// Applies a live [`AudioSettingsSnapshot`] received from [`Audio`].
    pub fn on_audio_settings_snapshot(&mut self, snapshot: AudioSettingsSnapshot) {
        if self.audio.snapshot.revision != 0 && snapshot.revision < self.audio.snapshot.revision {
            return;
        }
        self.audio.snapshot = snapshot;
    }

    /// Subscribes to live [`AudioSettingsSnapshot`] pushes and requests fresh device enumeration while `Settings ->
    /// Audio` is active.
    pub fn open_audio_subscription(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if self.audio.watch == AudioWatchPhase::Subscribed {
            return self.send_audio_command(AudioOutputCommand::RefreshDevices, turn);
        }
        self.audio.watch = AudioWatchPhase::Subscribed;
        let mut audio = turn.to(path::<Audio>(()));
        audio.send(&SubscribeAudioOutput)?;
        audio.send(&AudioOutputCommand::RefreshDevices)?;

        Ok(())
    }

    /// Unsubscribes from [`Audio`] when the Settings modal closes so idle desks receive zero audio output pushes.
    pub fn close_audio_subscription(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() || self.audio.watch == AudioWatchPhase::Unsubscribed {
            return Ok(());
        }
        self.audio.watch = AudioWatchPhase::Unsubscribed;
        turn.to(path::<Audio>(())).send(&UnsubscribeAudioOutput)?;

        Ok(())
    }

    fn send_audio_command(&self, command: AudioOutputCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        turn.to(path::<Audio>(())).send(&command)?;

        Ok(())
    }

    fn persist_audio_prefs(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let doc = AudioPrefsDocument {
            format_version: AUDIO_PREFS_FORMAT_VERSION,
            selection: self.audio.snapshot.selection.clone(),
            master_gain: sanitize_master_gain(self.audio.snapshot.master_gain),
            muted: self.audio.snapshot.muted,
        };
        match self.audio.prefs_write {
            AudioPrefsWritePhase::Idle => {
                self.audio.prefs_write = AudioPrefsWritePhase::InFlight;
                self.send_audio_prefs_write(&doc, turn)
            }
            AudioPrefsWritePhase::InFlight | AudioPrefsWritePhase::InFlightWithPending(_) => {
                self.audio.prefs_write = AudioPrefsWritePhase::InFlightWithPending(doc);
                Ok(())
            }
        }
    }

    fn send_audio_prefs_write(&mut self, doc: &AudioPrefsDocument, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(encoded) = encode_audio_prefs(doc) else {
            self.audio.prefs_write = AudioPrefsWritePhase::Idle;
            return Ok(());
        };
        let Ok(bytes) = turn.put(encoded) else {
            self.audio.prefs_write = AudioPrefsWritePhase::Idle;
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(
            &WriteFile { mount: Mount::save(), path: FilePath::new(AUDIO_PREFS_PATH), bytes, how: Writes::Whole },
            &WritingAudioPrefs,
        )?;

        Ok(())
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
            self.audio.snapshot.status,
            AudioOutputStatus::Inactive { reason: AudioInactiveReason::NotConfigured }
        )
    }

    /// Status pill label (`Active` or `Inactive`).
    #[must_use]
    pub const fn audio_status_badge_label(&self) -> &'static str {
        match self.audio.snapshot.status {
            AudioOutputStatus::Active { .. } => "Active",
            AudioOutputStatus::Inactive { .. } => "Inactive",
        }
    }

    /// Semantic tone for the `Settings -> Audio` live status badge.
    #[must_use]
    pub const fn audio_status_badge_tone(&self) -> DaemonBadgeTone {
        match self.audio.snapshot.status {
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
        match &self.audio.snapshot.status {
            AudioOutputStatus::Active { device_name, .. } => device_name.clone(),
            AudioOutputStatus::Inactive { reason } => Str::from_static(format_inactive_reason(*reason)),
        }
    }

    /// Trailing monospace format readout (`48 kHz · 2 ch`), or empty string when inactive.
    #[must_use]
    pub fn audio_status_meta_label(&self) -> Str {
        match self.audio.snapshot.status {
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
        matches!(self.audio.snapshot.status, AudioOutputStatus::Active { .. })
    }

    /// Whether a fallback or recovery notice alert is currently active.
    #[must_use]
    pub const fn audio_has_notice(&self) -> bool {
        self.audio.snapshot.notice.is_present()
    }

    /// Operational notice message text.
    #[must_use]
    pub fn audio_notice_message(&self) -> Str {
        self.audio.snapshot.notice.message()
    }

    /// Current master output linear gain clamped to `0.0..=1.0`.
    #[must_use]
    pub fn audio_master_gain(&self) -> f32 {
        sanitize_master_gain(self.audio.snapshot.master_gain)
    }

    /// Whether master audio output is muted.
    #[must_use]
    pub const fn audio_is_muted(&self) -> bool {
        self.audio.snapshot.muted
    }

    /// Fixed-position Mute / Unmute button label.
    #[must_use]
    pub const fn audio_mute_button_label(&self) -> &'static str {
        if self.audio.snapshot.muted {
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
        matches!(self.audio.snapshot.selection, AudioDeviceSelection::SystemDefault)
    }

    /// Helpful subtitle below the `System Default` device row.
    #[must_use]
    pub fn audio_system_default_detail(&self) -> Str {
        if let Some(default_dev) = self.audio.snapshot.devices.iter().find(|dev| dev.is_default) {
            text!("Follows OS default ({})", default_dev.name.as_str())
        } else {
            Str::from_static("Follows the operating system default output device automatically")
        }
    }

    /// Whether at least one host output device was enumerated.
    #[must_use]
    pub fn audio_has_devices(&self) -> bool {
        !self.audio.snapshot.devices.is_empty()
    }

    /// Projected enumerated output device rows for `Settings -> Audio`.
    #[must_use]
    pub fn audio_device_rows(&self) -> Vec<AudioDeviceRowItem> {
        let enabled = self.audio_can_control();
        self.audio
            .snapshot
            .devices
            .iter()
            .enumerate()
            .map(|(index, device)| {
                let selected = match &self.audio.snapshot.selection {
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

    /// Switches to `Settings -> Audio`, subscribes directly to [`Audio`], and refreshes enumerated devices.
    pub fn select_settings_tab_audio(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.settings_tab = SettingsTab::Audio;
        self.open_audio_subscription(turn)
    }

    /// Re-enumerates host audio output devices.
    pub fn refresh_audio_devices(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        self.send_audio_command(AudioOutputCommand::RefreshDevices, turn)
    }

    /// Reopens the active audio output stream for the current selection.
    pub fn reconnect_audio_output(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        self.send_audio_command(AudioOutputCommand::Reconnect, turn)
    }

    /// Routes audio output to `System Default` and persists preferences to `Files`.
    pub fn select_audio_system_default(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        self.audio.snapshot.selection = AudioDeviceSelection::SystemDefault;
        self.send_audio_command(AudioOutputCommand::SelectDevice(AudioDeviceSelection::SystemDefault), turn)?;
        self.persist_audio_prefs(turn)
    }

    /// Routes audio output to the enumerated device at `index` and persists preferences to `Files`.
    pub fn select_audio_device_row(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(device) = self.audio.snapshot.devices.get(idx) else {
            return Ok(());
        };
        let selection = AudioDeviceSelection::Named(device.name.clone());
        self.audio.snapshot.selection = selection.clone();
        self.send_audio_command(AudioOutputCommand::SelectDevice(selection), turn)?;
        self.persist_audio_prefs(turn)
    }

    /// Toggles master audio mute immediately and persists the updated preference to `Files`.
    pub fn toggle_audio_mute(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let next_muted = !self.audio.snapshot.muted;
        self.audio.snapshot.muted = next_muted;
        self.send_audio_command(AudioOutputCommand::SetMuted(next_muted), turn)?;
        self.persist_audio_prefs(turn)
    }

    /// Updates live master output gain while dragging the slider without writing preferences to disk.
    pub fn preview_audio_master_gain(&mut self, turn: &mut Turn<'_, Self>, value: f32) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let clamped = sanitize_master_gain(value);
        self.audio.snapshot.master_gain = clamped;

        self.send_audio_command(AudioOutputCommand::SetMasterGain(clamped), turn)
    }

    /// Commits master output gain when slider dragging or keyboard stepping completes and persists preferences.
    pub fn commit_audio_master_gain(&mut self, turn: &mut Turn<'_, Self>, value: f32) -> Result<(), Fault> {
        if !self.audio_can_control() {
            return Ok(());
        }
        let clamped = sanitize_master_gain(value);
        self.audio.snapshot.master_gain = clamped;
        self.send_audio_command(AudioOutputCommand::SetMasterGain(clamped), turn)?;
        self.persist_audio_prefs(turn)
    }

    /// Dismisses the active audio output notice banner.
    pub fn dismiss_audio_notice(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.audio.snapshot.notice = AudioOutputNotice::None;
        self.send_audio_command(AudioOutputCommand::DismissNotice, turn)
    }
}

#[cfg(test)]
mod tests {
    use super::{AUDIO_PREFS_FORMAT_VERSION, AudioPrefsDocument, decode_audio_prefs, encode_audio_prefs};
    use aethereal_audio::AudioDeviceSelection;
    use aethereal_data::Str;

    #[test]
    fn audio_prefs_json_codec_round_trips_sanitizes_gain_and_rejects_bad_versions() {
        // Catches schema drift, invalid JSON encoding, NaN/out-of-range gain leaks, or accepting unsupported versions.
        let doc = AudioPrefsDocument {
            format_version: AUDIO_PREFS_FORMAT_VERSION,
            selection: AudioDeviceSelection::Named(Str::from_static("Studio Headphones")),
            master_gain: 0.65,
            muted: true,
        };
        let encoded = encode_audio_prefs(&doc).expect("encode audio prefs");
        assert_eq!(decode_audio_prefs(&encoded), Some(doc));

        let non_finite = AudioPrefsDocument {
            format_version: AUDIO_PREFS_FORMAT_VERSION,
            selection: AudioDeviceSelection::SystemDefault,
            master_gain: f32::NAN,
            muted: false,
        };
        let encoded_nan = encode_audio_prefs(&non_finite).expect("encode non-finite gain");
        let decoded_nan = decode_audio_prefs(&encoded_nan).expect("decode sanitized gain");
        assert_eq!(decoded_nan.master_gain, 0.0);

        assert_eq!(decode_audio_prefs(b"not json"), None);
        assert_eq!(
            decode_audio_prefs(br#"{"format_version":99,"selection":"SystemDefault","master_gain":1.0,"muted":false}"#),
            None
        );
    }
}
