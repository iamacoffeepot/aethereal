//! [`AudioOutputBridge`]: host-side reactive audio output observer, control dispatcher, and preference store
//! connecting `Service<dyn AudioOutputHost>`, [`StageBus`], and `Desk`'s `Settings -> Audio` tab.

mod prefs;
#[cfg(test)]
mod tests;

pub use prefs::{AUDIO_PREFS_FORMAT_VERSION, AudioPrefsDocument, AudioPrefsStore, LoadedAudioPrefs};

use aethereal_actor::{
    Answered, Beginning, Fault, Given, Handle, Job, Resource, Runner, Running, Source, Turn, actor, path,
};
use aethereal_audio::{AudioDeviceSelection, AudioOutputCommand, AudioOutputHost, AudioSettingsSnapshot};
use aethereal_bloomery_journal::JournalSettings;
use aethereal_bloomery_stage::{StageAudioAction, StageAudioSync, StageBus, SubscribeAudioBridge};
use aethereal_data::{Bound, Plain, Str};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use std::path::Path;
use std::sync::Arc;

/// Resolved path for Studio-local persisted audio preferences (`audio-prefs.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.audio_bridge.settings")]
#[settings]
pub struct AudioBridgeSettings {
    /// Optional path to `audio-prefs.json`; empty disables disk persistence.
    #[flag]
    pub prefs_path: String,
}

impl AudioBridgeSettings {
    /// Derives `audio-prefs.json` beside `journal.root`, or empty when `journal.root` is in-memory/unset.
    #[must_use]
    pub fn from_journal(journal: &JournalSettings) -> Self {
        if journal.root.is_empty() {
            return Self::default();
        }
        let journal_path = Path::new(&journal.root);
        let prefs_path = match journal_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join("audio-prefs.json"),
            _ => journal_path.join("audio-prefs.json"),
        };

        Self { prefs_path: prefs_path.to_string_lossy().into_owned() }
    }
}

/// Optional on-disk preference file path without `Option<T>`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.audio_bridge.prefs_location")]
pub enum AudioPrefsLocation {
    /// No disk file configured (in-memory session only).
    #[default]
    InMemory,
    /// Persist preferences at this filesystem path.
    File(Str),
}

impl AudioPrefsLocation {
    #[must_use]
    fn from_setting(raw: &str) -> Self {
        if raw.is_empty() {
            Self::InMemory
        } else {
            Self::File(Str::copy_str(raw))
        }
    }
}

/// Host feed handle passed through [`AudioOutputBridgeConfig`] so the initial host job can register a reactive
/// change listener on `Service<dyn AudioOutputHost>`.
pub struct AudioSnapshotFeed(Arc<Feed<AudioSettingsSnapshot>>);

impl Resource for AudioSnapshotFeed {}

/// Startup configuration for [`AudioOutputBridge`].
#[derive(Bound)]
#[kind(name = "bloomery.audio_bridge.config")]
pub struct AudioOutputBridgeConfig {
    pub source: Given<Source<AudioSettingsSnapshot>>,
    pub feed: Given<AudioSnapshotFeed>,
    pub prefs_location: AudioPrefsLocation,
}

/// Ask context distinguishing startup host initialization from control-action completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.audio_bridge.job_context")]
pub enum AudioJobContext {
    Initializing,
    Applying,
}

/// One-shot startup job connecting `Service<dyn AudioOutputHost>` to `Feed<AudioSettingsSnapshot>` and restoring
/// persisted audio preferences off the actor step thread.
#[derive(Bound)]
#[kind(name = "bloomery.audio_bridge.init_job")]
struct InitAudioHostJob {
    feed: Given<AudioSnapshotFeed>,
    prefs_location: AudioPrefsLocation,
}

impl Job for InitAudioHostJob {
    type Done = AudioSettingsSnapshot;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<AudioSettingsSnapshot, Fault> {
        let taken_feed = job.take(self.feed).ok();
        let Some(host) = job.service::<dyn AudioOutputHost>() else {
            return Ok(AudioSettingsSnapshot::default());
        };
        if let Some(feed_res) = taken_feed {
            let feed = Arc::clone(&feed_res.0);
            host.set_change_listener(Arc::new(move |snapshot| {
                let _ = feed.push(snapshot);
            }));
        }

        if let AudioPrefsLocation::File(path) = &self.prefs_location {
            if let LoadedAudioPrefs::Loaded(doc) = AudioPrefsStore::load(Path::new(path.as_str())) {
                let _ = host.apply(AudioOutputCommand::SetMasterGain(doc.master_gain));
                let _ = host.apply(AudioOutputCommand::SetMuted(doc.muted));
                if doc.selection != AudioDeviceSelection::SystemDefault {
                    return Ok(host.apply(AudioOutputCommand::SelectDevice(doc.selection)));
                }
            }
        }

        Ok(host.snapshot())
    }
}

/// Off-thread compute job applying one [`StageAudioAction`] to `Service<dyn AudioOutputHost>` and persisting
/// preferences when the action updates device routing, master gain, or mute.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.audio_bridge.apply_job")]
struct ApplyAudioActionJob {
    action: StageAudioAction,
    prefs_location: AudioPrefsLocation,
}

impl Job for ApplyAudioActionJob {
    type Done = AudioSettingsSnapshot;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<AudioSettingsSnapshot, Fault> {
        let Some(host) = job.service::<dyn AudioOutputHost>() else {
            return Ok(AudioSettingsSnapshot::default());
        };

        let (command, should_persist) = match self.action {
            StageAudioAction::RefreshDevices => (AudioOutputCommand::RefreshDevices, false),
            StageAudioAction::Reconnect => (AudioOutputCommand::Reconnect, false),
            StageAudioAction::SelectDevice(selection) => (AudioOutputCommand::SelectDevice(selection), true),
            StageAudioAction::PreviewMasterGain(gain) => (AudioOutputCommand::SetMasterGain(gain), false),
            StageAudioAction::SetMasterGain(gain) => (AudioOutputCommand::SetMasterGain(gain), true),
            StageAudioAction::SetMuted(muted) => (AudioOutputCommand::SetMuted(muted), true),
            StageAudioAction::DismissNotice => (AudioOutputCommand::DismissNotice, false),
        };

        let snapshot = host.apply(command);
        if should_persist {
            if let AudioPrefsLocation::File(path) = &self.prefs_location {
                let doc = AudioPrefsDocument {
                    format_version: AUDIO_PREFS_FORMAT_VERSION,
                    selection: snapshot.selection.clone(),
                    master_gain: snapshot.master_gain,
                    muted: snapshot.muted,
                };
                let _ = AudioPrefsStore::save(&doc, Path::new(path.as_str()));
            }
        }

        Ok(snapshot)
    }
}

/// Coalesced slider-preview phase so furious master-volume drags never build an unbounded job backlog.
#[derive(Debug, Default, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.audio_bridge.preview_phase")]
enum PreviewGainPhase {
    #[default]
    Idle,
    InFlight,
    InFlightWithPending(f32),
}

/// Host root actor bridging desktop audio output state (`Service<dyn AudioOutputHost>`) and [`StageBus`].
#[derive(Bound)]
#[kind(name = "bloomery.audio_bridge")]
pub struct AudioOutputBridge {
    _source: Handle<Source<AudioSettingsSnapshot>>,
    prefs_location: AudioPrefsLocation,
    last_revision: u64,
    has_published: bool,
    preview_phase: PreviewGainPhase,
}

impl AudioOutputBridge {
    fn publish_if_newer(&mut self, snapshot: AudioSettingsSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.has_published && snapshot.revision < self.last_revision {
            return Ok(());
        }
        self.has_published = true;
        self.last_revision = snapshot.revision;
        turn.to(path::<StageBus>(())).send(&StageAudioSync { snapshot })?;

        Ok(())
    }

    fn dispatch_action(&mut self, action: StageAudioAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let job = ApplyAudioActionJob { action, prefs_location: self.prefs_location.clone() };
        let _ = turn.run(&job, &AudioJobContext::Applying)?;

        Ok(())
    }
}

#[actor(depends(StageBus))]
impl AudioOutputBridge {
    fn begin(config: AudioOutputBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let source = turn.take(config.source)?;
        let feed_handle = turn.take(config.feed)?;
        let feed_given = turn.give(feed_handle)?;
        turn.to(path::<StageBus>(())).send(&SubscribeAudioBridge)?;
        let init_job = InitAudioHostJob { feed: feed_given, prefs_location: config.prefs_location.clone() };
        let _ = turn.run(&init_job, &AudioJobContext::Initializing)?;

        Ok(Self {
            _source: source,
            prefs_location: config.prefs_location,
            last_revision: 0,
            has_published: false,
            preview_phase: PreviewGainPhase::Idle,
        })
    }

    #[tell]
    fn on_host_snapshot(&mut self, snapshot: AudioSettingsSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        // Accept reactive pushes brought strictly from this actor's own host `Source<AudioSettingsSnapshot>`.
        let is_brought = turn.sender() == turn.me().into();
        if !is_brought {
            return Ok(());
        }
        self.publish_if_newer(snapshot, turn)
    }

    #[tell]
    fn on_action(&mut self, action: StageAudioAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let StageAudioAction::PreviewMasterGain(gain) = action {
            match self.preview_phase {
                PreviewGainPhase::Idle => {
                    self.preview_phase = PreviewGainPhase::InFlight;
                    return self.dispatch_action(StageAudioAction::PreviewMasterGain(gain), turn);
                }
                PreviewGainPhase::InFlight | PreviewGainPhase::InFlightWithPending(_) => {
                    self.preview_phase = PreviewGainPhase::InFlightWithPending(gain);
                    return Ok(());
                }
            }
        }
        if matches!(action, StageAudioAction::SetMasterGain(_)) {
            self.preview_phase = PreviewGainPhase::Idle;
        }

        self.dispatch_action(action, turn)
    }

    #[answer]
    fn on_job_finished(
        &mut self,
        (answered, context): (Answered<AudioSettingsSnapshot>, AudioJobContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(snapshot) = answered {
            self.publish_if_newer(snapshot, turn)?;
        }

        if context == AudioJobContext::Applying {
            let next_preview = match self.preview_phase {
                PreviewGainPhase::Idle => None,
                PreviewGainPhase::InFlight => {
                    self.preview_phase = PreviewGainPhase::Idle;
                    None
                }
                PreviewGainPhase::InFlightWithPending(gain) => {
                    self.preview_phase = PreviewGainPhase::InFlight;
                    Some(gain)
                }
            };
            if let Some(gain) = next_preview {
                self.dispatch_action(StageAudioAction::PreviewMasterGain(gain), turn)?;
            }
        }

        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for AudioOutputBridge {
    const SECTION: &'static str = "audio_bridge";
    type Settings = AudioBridgeSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: AudioBridgeSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        let (source, feed) = cx.source::<AudioSettingsSnapshot>();
        let feed_handle = cx.hand(AudioSnapshotFeed(Arc::new(feed)));
        let prefs_location = AudioPrefsLocation::from_setting(&settings.prefs_path);
        cx.begin(&(), AudioOutputBridgeConfig { source, feed: feed_handle, prefs_location })?;

        Ok(())
    }
}
