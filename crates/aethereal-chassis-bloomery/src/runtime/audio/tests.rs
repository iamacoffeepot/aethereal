//! Unit tests for `AudioPrefsStore` persistence and `AudioOutputBridge` reactive host sync & command dispatch.

use super::{
    AUDIO_PREFS_FORMAT_VERSION, AudioOutputBridge, AudioOutputBridgeConfig, AudioPrefsDocument, AudioPrefsLocation,
    AudioPrefsStore, AudioSnapshotFeed, LoadedAudioPrefs,
};
use aethereal_actor::{ActorRef, Answered, Service, Services};
use aethereal_audio::{
    AudioDeviceSelection, AudioOutputCommand, AudioOutputDevice, AudioOutputHost, AudioOutputNotice, AudioOutputStatus,
    AudioSettingsSnapshot, sanitize_master_gain,
};
use aethereal_bloomery_stage::{StageAudioAction, StageBus, StageBusCommand, StageBusConfig};
use aethereal_data::Str;
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_substrate::{Engine, Inline};
use std::env;
use std::fs;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process;
use std::sync::{Arc, Mutex, PoisonError};

/// In-memory fake `AudioOutputHost` for deterministic headless verification of `AudioOutputBridge`.
struct FakeAudioHost {
    state: Mutex<FakeAudioState>,
}

struct FakeAudioState {
    snapshot: AudioSettingsSnapshot,
    listener: Option<Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>>,
    applied: Vec<AudioOutputCommand>,
}

impl FakeAudioHost {
    fn new() -> Self {
        Self {
            state: Mutex::new(FakeAudioState {
                snapshot: AudioSettingsSnapshot {
                    revision: 1,
                    status: AudioOutputStatus::Active {
                        device_name: Str::from_static("Built-in Speakers"),
                        sample_rate_hertz: 48_000,
                        channel_count: 2,
                    },
                    selection: AudioDeviceSelection::SystemDefault,
                    devices: vec![
                        AudioOutputDevice { name: Str::from_static("Built-in Speakers"), is_default: true },
                        AudioOutputDevice { name: Str::from_static("Studio Headphones"), is_default: false },
                    ],
                    master_gain: 1.0,
                    muted: false,
                    notice: AudioOutputNotice::None,
                },
                listener: None,
                applied: Vec::new(),
            }),
        }
    }

    fn simulate_os_device_switch(&self, next_device: &str, sample_rate_hertz: u32) {
        let (listener, snap) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.snapshot.revision += 1;
            guard.snapshot.status = AudioOutputStatus::Active {
                device_name: Str::copy_str(next_device),
                sample_rate_hertz,
                channel_count: 2,
            };
            (guard.listener.clone(), guard.snapshot.clone())
        };
        if let Some(cb) = listener {
            cb(snap);
        }
    }
}

impl AudioOutputHost for FakeAudioHost {
    fn snapshot(&self) -> AudioSettingsSnapshot {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).snapshot.clone()
    }

    fn apply(&self, command: AudioOutputCommand) -> AudioSettingsSnapshot {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.applied.push(command.clone());
        guard.snapshot.revision += 1;
        match command {
            AudioOutputCommand::RefreshDevices | AudioOutputCommand::Reconnect => {}
            AudioOutputCommand::SelectDevice(selection) => {
                guard.snapshot.selection = selection.clone();
                let active_name = match selection {
                    AudioDeviceSelection::SystemDefault => Str::from_static("Built-in Speakers"),
                    AudioDeviceSelection::Named(name) => name,
                };
                guard.snapshot.status =
                    AudioOutputStatus::Active { device_name: active_name, sample_rate_hertz: 48_000, channel_count: 2 };
            }
            AudioOutputCommand::SetMasterGain(gain) => {
                guard.snapshot.master_gain = sanitize_master_gain(gain);
            }
            AudioOutputCommand::SetMuted(muted) => {
                guard.snapshot.muted = muted;
            }
            AudioOutputCommand::DismissNotice => {
                guard.snapshot.notice = AudioOutputNotice::None;
            }
        }

        guard.snapshot.clone()
    }

    fn set_change_listener(&self, listener: Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).listener = Some(listener);
    }
}

struct TestTempDir {
    path: PathBuf,
}

impl TestTempDir {
    fn new(name: &str) -> Self {
        let pid = process::id();
        Self { path: env::temp_dir().join(format!("bloomery-audio-{name}-{pid}")) }
    }

    fn file(&self, file_name: &str) -> PathBuf {
        self.path.join(file_name)
    }
}

impl Drop for TestTempDir {
    #[allow(clippy::disallowed_methods, reason = "test cleans up temporary audio-prefs.json directory")]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn audio_prefs_store_round_trips_and_handles_missing_files_cleanly() {
    // Catches broken JSON serialization or failure to persist selection, master gain, and mute across launches.
    let dir = TestTempDir::new("prefs-roundtrip");
    let path = dir.file("audio-prefs.json");

    assert_eq!(AudioPrefsStore::load(&path), LoadedAudioPrefs::Absent);

    let doc = AudioPrefsDocument {
        format_version: AUDIO_PREFS_FORMAT_VERSION,
        selection: AudioDeviceSelection::Named(Str::from_static("Studio Headphones")),
        master_gain: 0.65,
        muted: true,
    };
    AudioPrefsStore::save(&doc, &path).expect("save audio prefs");
    assert_eq!(AudioPrefsStore::load(&path), LoadedAudioPrefs::Loaded(doc));
}

#[test]
fn audio_output_bridge_restores_prefs_dispatches_actions_and_pushes_reactive_device_switches() -> Result<(), Unheard> {
    // Catches broken StageBus <-> AudioOutputHost wiring, lost prefs restore, or polling regressions on OS device switch.
    let dir = TestTempDir::new("bridge-reactive");
    let prefs_path = dir.file("audio-prefs.json");
    let saved = AudioPrefsDocument {
        format_version: AUDIO_PREFS_FORMAT_VERSION,
        selection: AudioDeviceSelection::Named(Str::from_static("Studio Headphones")),
        master_gain: 0.75,
        muted: false,
    };
    AudioPrefsStore::save(&saved, &prefs_path).expect("seed saved prefs");

    let fake_host = Arc::new(FakeAudioHost::new());
    let mut services = Services::none();
    services =
        Service::<dyn AudioOutputHost>::of(Arc::clone(&fake_host) as Arc<dyn AudioOutputHost>).added_to(services);

    let mut setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
    let (source, feed) = setup.source::<AudioSettingsSnapshot>();
    let feed_handle = setup.hand(AudioSnapshotFeed(Arc::new(feed)));
    let mut engine = setup
        .add_root::<StageBus>(&(), StageBusConfig)?
        .add_root::<AudioOutputBridge>(
            &(),
            AudioOutputBridgeConfig {
                source,
                feed: feed_handle,
                prefs_location: AudioPrefsLocation::File(Str::copy_str(&prefs_path.to_string_lossy())),
            },
        )?
        .ready();
    engine.set_jobs(Arc::new(Inline::new(Arc::new(services))));

    let mut harness = Harness::<Bench>::bare(engine)?;
    let bus = harness.root::<StageBus>();
    harness.settle();

    let read_hub = |h: &mut Harness<Bench>,
                    target: ActorRef<StageBus>|
     -> Result<aethereal_bloomery_stage::StageHubSnapshot, Unheard> {
        let asked = h.ask(target, &aethereal_bloomery_stage::ReadStageSnapshot)?;
        let Answered::Yes(snapshot) = h.answer(asked)? else {
            panic!("ReadStageSnapshot unanswered");
        };
        Ok(snapshot)
    };

    // Startup job restored persisted selection and master gain and synced them to StageBus.
    let initial = read_hub(&mut harness, bus)?;
    assert_eq!(initial.audio.selection, AudioDeviceSelection::Named(Str::from_static("Studio Headphones")));
    assert!((initial.audio.master_gain - 0.75).abs() <= 1e-5);
    assert!(!initial.audio.muted);

    // Desk action through StageBus updates host, syncs back to StageBus, and persists to audio-prefs.json.
    harness.tell(bus, &StageBusCommand::Audio(StageAudioAction::SetMuted(true)))?;
    harness.tell(bus, &StageBusCommand::Audio(StageAudioAction::SetMasterGain(0.4)))?;
    harness.settle();
    Steps::engine(harness.host()).bring();
    harness.settle();

    let after_controls = read_hub(&mut harness, bus)?;
    assert!(after_controls.audio.muted);
    assert!((after_controls.audio.master_gain - 0.4).abs() <= 1e-5);
    let persisted = AudioPrefsStore::load(&prefs_path);
    assert_eq!(
        persisted,
        LoadedAudioPrefs::Loaded(AudioPrefsDocument {
            format_version: AUDIO_PREFS_FORMAT_VERSION,
            selection: AudioDeviceSelection::Named(Str::from_static("Studio Headphones")),
            master_gain: 0.4,
            muted: true,
        })
    );

    // Reactive OS device-switch event pushes straight into StageBus with zero polling.
    fake_host.simulate_os_device_switch("External USB DAC", 44_100);
    Steps::engine(harness.host()).bring();
    harness.settle();

    let after_switch = read_hub(&mut harness, bus)?;
    assert_eq!(
        after_switch.audio.status,
        AudioOutputStatus::Active {
            device_name: Str::from_static("External USB DAC"),
            sample_rate_hertz: 44_100,
            channel_count: 2,
        }
    );

    Ok(())
}
