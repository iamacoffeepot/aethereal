//! Reusable ~5 ms isolated CPU UI panel test harness built on [`aethereal_ui::harness::Desk`].
//!
//! Mounts any standalone UI panel actor (starting with [`Settings`], and ready for future `Colony`, `History`,
//! `Sidebar`, and `Chat` child panels) in pure CPU headless `aethereal-ui` layout with zero GPU, zero Wasmtime
//! compilation, zero SQLite/disk I/O, and zero full Bloomery chassis boot.
//!
//! Each isolated test boots only 4 lightweight native roots (`Windows`, `Renderer(gpu::noop())`, `MockUpstream`, and
//! the panel's host root), supports synthetic viewport resize, pointer clicks, hover, wheel scroll, and keystrokes,
//! and enforces reusable automatic layout and visual invariants across all 4 [`WorkbenchTheme`] palettes and narrow +
//! wide viewports.

use super::driving::{THEMES, assert_clean_audit};
use crate::Settings;
use aethereal_acp::protocol::AgentProfileName;
use aethereal_acp::{AcpProfiles, ListProfiles, ProfileList};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Fault, Prepare, ProtocolRef, Render, Reply, Services, Tick, Turn, actor, child, path,
};
use aethereal_audio::{
    AudioDeviceSelection, AudioInactiveReason, AudioOutputCommand, AudioOutputDevice, AudioOutputNotice,
    AudioOutputStatus, AudioSettingsSnapshot, SubscribeAudioOutput, UnsubscribeAudioOutput, sanitize_master_gain,
};
use aethereal_bloomery_agent::{
    ColonyAction, ColonyArchivePolicy, ColonyControl, ColonySnapshot, ReadColonySnapshot, SubscribeColony,
    UnsubscribeColony,
};
use aethereal_bloomery_desk::styles::WorkbenchTheme;
use aethereal_bloomery_git::{
    GitAction, GitAnswer, GitLinkPolicy, GitRemoteConfig, GitRemoteRecord, SubscribeGitActivity, UnsubscribeGitActivity,
};
use aethereal_bloomery_journal::{ArtifactKindStats, ReadStats, Seq, StatsRead, Symbol, VaultStats};
use aethereal_bloomery_reactor::{
    AwaitView, QueryView, UnwatchView, View, ViewAvailable, ViewQueried, ViewUpdated, ViewWatched, WatchId, WatchView,
};
use aethereal_bloomery_settings::contract::{
    AUDIO_PREFS_FORMAT_VERSION, AUDIO_PREFS_PATH, DaemonsControlBinding, RailSide, ServiceBinding, SettingsAppearance,
    SettingsColonyPrefs, SettingsCommand, SettingsCompaction, SettingsConfig, SettingsEphemeralArchive,
    SettingsGitInitialView, SettingsIdleCacheTtl, SettingsModelTtlRule, SettingsParent, SettingsParentEvent,
    SettingsServices, SettingsStageLabel, SettingsTab, decode_audio_prefs,
};
use aethereal_bloomery_settings::{
    AudioWatchPhase, DaemonsAvailability, DaemonsWatchPhase, SettingsAudioPaneNode, SettingsDaemonsPaneNode,
    SettingsNode, SettingsStoragePaneNode, SettingsViewersPaneNode, StorageLocationKind, StorageLocationStatus,
};
use aethereal_bloomery_stage::{
    BuiltinViewer, FileExtension, ProjectId, ReviewAction, StageAgentAction, StageAgentRuntimeSettings,
    StageHibernationPolicy, StageId, SteeringCadence, SubscribeViewers, UnsubscribeViewers, ViewerAction,
    ViewerDefaultEntry, ViewerDefaultScope, ViewerKind, ViewerMatcher, ViewerOrigin, ViewerSnapshot, ViewerSpec,
};
use aethereal_bloomery_views::GitView;
use aethereal_daemons::{
    BatchResult, CodeStatus, ConfigureDaemon, DaemonConfigured, DaemonEntry, DaemonEvent, DaemonId, DaemonList,
    DaemonState, DaemonsControl, DaemonsQuery, DependencyRestart, HolderSummary, ListDaemons, RestartDaemon,
    RestartPolicy, RestartRefused, RestartResult, StartBatch, StartDaemon, StartRefused, StartResult, StopDaemon,
    StopRefused, StopResult, SubscribeDaemons, UnsubscribeDaemons,
};
use aethereal_data::{
    ActorId, ActorPath, Bound, Digest, FilePath, KeyName, Kind, KindId, KindName, Plain, Str, to_bytes,
};
use aethereal_files::{FileRead, FileWritten, Mount, ReadFile, StatUsage, UsageStat, WriteFile};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_substrate::harness::{Askable, Harness, Outside, Steps, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_ui::harness::{Desk as UiDesk, Opened, inspect as inspect_ui, run_frames};
use aethereal_ui::{
    InspectScreen, ItemKey, KeyPath, NodeVisibility, PinMode, Resize, SandboxAction, SandboxInput, SandboxInputApplied,
    Screen, ScreenDriver, ScreenInspected, Segment, Viewport, assert_lands,
};
use aethereal_window::{InitialWindow, InitialWindows, Windows};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Narrow desktop viewport preset exercised by [`assert_panel_theme_and_viewport_sweep`].
pub const NARROW_VIEWPORT: (u32, u32) = (960, 640);
/// Wide desktop viewport preset exercised by [`assert_panel_theme_and_viewport_sweep`].
pub const WIDE_VIEWPORT: (u32, u32) = (1440, 900);

/// Default modal panel card width matching `Desk::settings_modal_width_pixels` on a 1440x900 viewport.
const SETTINGS_WIDE_PANEL: (u32, u32) = (720, 560);
/// Compact modal panel card size testing tight clamped margins (640x480 window -> 592x432 modal).
const SETTINGS_COMPACT_PANEL: (u32, u32) = (592, 432);

/// Any standalone UI panel actor that owns an `aethereal_ui::Screen` and can be driven by [`PanelTester`].
pub trait PanelScreen: Sized + 'static {
    /// Returns the panel's owned [`Screen`].
    fn panel_screen(&self) -> &Screen;
}

impl PanelScreen for Settings {
    fn panel_screen(&self) -> &Screen {
        &self.ui
    }
}

struct PanelDriver<'a, P: PanelScreen> {
    harness: &'a mut Harness<UiDesk>,
    panel: ActorRef<P>,
}

impl<P> ScreenDriver for PanelDriver<'_, P>
where
    P: PanelScreen,
    ActorRef<P>: Askable<SandboxInput, Answer = SandboxInputApplied>,
{
    fn screen(&mut self) -> &Screen {
        self.harness.state(self.panel).expect("panel is live").panel_screen()
    }

    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied {
        let asked = self.harness.ask(self.panel, &SandboxInput { action }).expect("panel takes input");
        let Answered::Yes(applied) = self.harness.answer(asked).expect("panel answers input") else {
            panic!("panel answered no input");
        };
        run_frames(self.harness, 2);

        applied
    }
}

/// Reusable generic driver for any isolated UI panel actor mounted on [`aethereal_ui::harness::Desk`].
pub struct PanelTester<P: PanelScreen> {
    pub harness: Harness<UiDesk>,
    pub panel: ActorRef<P>,
    pub viewport: Viewport,
}

impl<P> PanelTester<P>
where
    P: PanelScreen,
    ActorRef<P>: Askable<SandboxInput, Answer = SandboxInputApplied> + Askable<InspectScreen, Answer = ScreenInspected>,
{
    /// Resizes the panel to `(width, height)` at `scale` and settles layout.
    pub fn resize<I>(&mut self, width: u32, height: u32, scale: f32) -> Result<(), Unheard>
    where
        ActorRef<P>: aethereal_actor::Reaches<Outside, Resize, I>,
    {
        let viewport = Viewport::window(width, height, scale);
        self.viewport = viewport;
        self.harness.tell(self.panel, &Resize { viewport })?;
        run_frames(&mut self.harness, 3);
        Ok(())
    }

    /// Drives one synthetic [`SandboxAction`] against the panel, failing immediately if nothing took it.
    pub fn drive(&mut self, action: SandboxAction) {
        assert_lands(&mut PanelDriver { harness: &mut self.harness, panel: self.panel }, action);
    }

    /// Clicks the widget at `path`.
    pub fn click_path(&mut self, path: &KeyPath) {
        self.drive(SandboxAction::ClickPath { path: path.format_str() });
    }

    /// Clicks the deepest interactive button under `prefix` whose visible text contains `label`.
    pub fn click_button_containing(&mut self, prefix: &str, label: &str) -> Result<Str, Unheard> {
        let report = self.inspect()?;
        let matched = report
            .nodes
            .iter()
            .filter(|node| {
                node.path.as_str().starts_with(prefix)
                    && node.interactive
                    && !node.is_scroll
                    && node.text.as_str().contains(label)
            })
            .max_by_key(|node| node.path.len())
            .map(|node| node.path.clone());
        let Some(path) = matched else {
            return Err(Unheard::Program(format!("no button under `{prefix}` contains `{label}`")));
        };
        self.drive(SandboxAction::ClickPath { path: path.clone() });
        Ok(path)
    }

    /// Clicks `path` and types `text` into it.
    pub fn type_into_path(&mut self, path: &KeyPath, text: &str) {
        self.click_path(path);
        self.drive(SandboxAction::TypeText { text: Str::copy_str(text) });
    }

    /// Sends a synthetic wheel scroll at `at` with `delta`.
    pub fn wheel_at(&mut self, at: Vec2, delta: Vec2) {
        self.drive(SandboxAction::WheelAt { at, delta });
    }

    /// Sends a synthetic keystroke (`code`, `key`).
    pub fn key(&mut self, code: &str, key: &str) {
        self.drive(SandboxAction::Key { code: Str::copy_str(code), key: Str::copy_str(key) });
    }

    /// Sends synthetic `Escape`.
    pub fn press_escape(&mut self) {
        self.key("Escape", "Escape");
    }

    /// Inspects the panel's current laid-out widget tree and deterministic audit findings.
    pub fn inspect(&mut self) -> Result<ScreenInspected, Unheard> {
        inspect_ui(&mut self.harness, self.panel)
    }

    /// Reads the panel actor's current Rust state directly.
    pub fn state(&mut self) -> Result<&P, Unheard> {
        self.harness.state(self.panel)
    }

    /// Advances `frames` 16 ms frames and settles mail.
    pub fn settle_frames(&mut self, frames: usize) {
        run_frames(&mut self.harness, frames);
    }
}

/// Reusable automatic layout & visual invariant assertions for any isolated UI panel:
/// 1. Zero `Screen::inspect` errors (`ViewportOverflow`, `ClippedContent`, `ZeroSizeInteractive`,
///    `OverlappingInteractive`, `LowContrastText`, `CollapsedText`, `ParentOverflow`) + zero `PopupSurfaceBlend`.
/// 2. Zero sibling overlap within flex containers (`Row` / `Column`) across rendered siblings.
/// 3. Zero clipped/off-screen interactive buttons and zero text nodes overflowing panel horizontal bounds.
pub fn assert_panel_layout_invariants(inspected: &ScreenInspected, label: &str) {
    assert_clean_audit(inspected, label);

    let root_rect = Rect2 { min: Vec2::ZERO, max: Vec2::new(inspected.viewport_width, inspected.viewport_height) };

    for node in &inspected.nodes {
        if node.visibility == NodeVisibility::Offscreen {
            continue;
        }
        if node.interactive && !node.is_scroll {
            assert!(
                node.visible.width() >= 1.0 && node.visible.height() >= 1.0,
                "{label}: interactive node `{}` (`{}`) is clipped to empty visible box {:?}",
                node.path,
                node.text,
                node.visible,
            );
            assert!(
                node.visible.min.x >= root_rect.min.x - 1.0
                    && node.visible.max.x <= root_rect.max.x + 1.0
                    && node.visible.min.y >= root_rect.min.y - 1.0
                    && node.visible.max.y <= root_rect.max.y + 1.0,
                "{label}: interactive node `{}` (`{}`) extends outside panel bounds {:?} (visible={:?})",
                node.path,
                node.text,
                root_rect,
                node.visible,
            );
        }
        if !node.text.is_empty() {
            assert!(
                node.rect.min.x >= root_rect.min.x - 1.5 && node.rect.max.x <= root_rect.max.x + 1.5,
                "{label}: text node `{}` (`{}`) overflows panel horizontal bounds {:?} (rect={:?})",
                node.path,
                node.text,
                root_rect,
                node.rect,
            );
        }
    }

    let mut by_parent: BTreeMap<&str, Vec<(&str, Rect2)>> = BTreeMap::new();
    for node in &inspected.nodes {
        if node.visibility == NodeVisibility::Offscreen {
            continue;
        }
        if node.rect.width() <= 0.5 || node.rect.height() <= 0.5 {
            continue;
        }
        let Some((parent, _)) = node.path.as_str().rsplit_once('/') else {
            continue;
        };
        by_parent.entry(parent).or_default().push((node.path.as_str(), node.rect));
    }

    for (parent, siblings) in by_parent {
        for index_a in 0..siblings.len() {
            for index_b in (index_a + 1)..siblings.len() {
                let (path_a, rect_a) = siblings[index_a];
                let (path_b, rect_b) = siblings[index_b];
                let overlap = rect_a.intersection(rect_b);
                assert!(
                    overlap.width() <= 1.0 || overlap.height() <= 1.0,
                    "{label}: flex siblings `{path_a}` ({rect_a:?}) and `{path_b}` ({rect_b:?}) under `{parent}` overlap by {:.1}x{:.1}px",
                    overlap.width(),
                    overlap.height(),
                );
            }
        }
    }
}

/// Multi-theme and multi-viewport sweep helper reusable across any UI panel.
pub fn assert_panel_theme_and_viewport_sweep<P, I, F>(
    tester: &mut PanelTester<P>,
    viewports: &[(&str, u32, u32)],
    mut apply_theme_and_check: F,
) -> Result<(), Unheard>
where
    P: PanelScreen,
    ActorRef<P>: Askable<SandboxInput, Answer = SandboxInputApplied>
        + Askable<InspectScreen, Answer = ScreenInspected>
        + aethereal_actor::Reaches<Outside, Resize, I>,
    F: FnMut(&mut PanelTester<P>, WorkbenchTheme, &str) -> Result<(), Unheard>,
{
    for &(vp_label, width, height) in viewports {
        tester.resize(width, height, 1.0)?;
        for theme in THEMES {
            apply_theme_and_check(tester, theme, vp_label)?;
        }
    }
    Ok(())
}

/// Seeded mock upstream fixture for isolated [`Settings`] panel tests (zero disk, zero SQLite, zero Wasmtime).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.test.mock_upstream_config")]
pub struct MockUpstreamConfig {
    pub profiles: Vec<AgentProfileName>,
    pub daemons: Vec<DaemonEntry>,
    pub audio_snapshot: AudioSettingsSnapshot,
    pub viewers: ViewerSnapshot,
    pub git_remotes: Vec<GitRemoteRecord>,
    pub usage_by_prefix: BTreeMap<Str, UsageStat>,
    pub vault_stats: VaultStats,
    pub grant_daemons_control: bool,
}

impl Default for MockUpstreamConfig {
    fn default() -> Self {
        let mut usage_by_prefix = BTreeMap::new();
        usage_by_prefix.insert(Str::from_static("save/journal"), UsageStat::Found { files: 3, bytes: 4_096 });
        usage_by_prefix.insert(Str::from_static("cache/wasi"), UsageStat::Found { files: 2, bytes: 10_240 });
        usage_by_prefix.insert(Str::from_static("cache/reactors"), UsageStat::Missing);
        usage_by_prefix.insert(Str::from_static("cache/sabi"), UsageStat::Missing);
        Self {
            profiles: vec![
                AgentProfileName::parse(Str::from_static("agy")).expect("valid profile"),
                AgentProfileName::parse(Str::from_static("claude")).expect("valid profile"),
            ],
            daemons: Vec::new(),
            audio_snapshot: sample_mock_audio_snapshot(),
            viewers: ViewerSnapshot::default(),
            git_remotes: Vec::new(),
            usage_by_prefix,
            vault_stats: VaultStats {
                entry_count: 14,
                head_seq: 14,
                head_count: 3,
                schema_count: 8,
                artifact_count: 6,
                artifact_bytes: 16_384,
                inline_artifact_bytes: 16_384,
                database_bytes: 4_096,
                blob_dir_bytes: 0,
                blob_dir_file_count: 0,
                artifact_kinds: vec![ArtifactKindStats {
                    kind_name: Str::from_static("bloomery.tree.commit"),
                    count: 4,
                    bytes: 12_288,
                }],
            },
            grant_daemons_control: true,
        }
    }
}

/// Update message allowing tests to mutate mock storage stats mid-test (for Refresh tests).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.test.mock_set_usage")]
pub struct MockSetUsage {
    pub key: Str,
    pub stat: UsageStat,
}

/// Lightweight in-memory mock actor serving every upstream capability protocol that [`Settings`] talks to directly.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.test.mock_upstream")]
pub struct MockUpstream {
    pub config: MockUpstreamConfig,
    pub parent_events: Vec<SettingsParentEvent>,
    pub audio_commands: Vec<AudioOutputCommand>,
    pub written_files: BTreeMap<Str, Vec<u8>>,
    pub git_actions: Vec<GitAction>,
    pub viewer_actions: Vec<ViewerAction>,
    pub review_actions: Vec<ReviewAction>,
    pub colony_actions: Vec<ColonyAction>,
    pub restarted_daemons: Vec<DaemonId>,
    pub stopped_daemons: Vec<DaemonId>,
    pub audio_subscribed: bool,
    pub daemons_subscribed: bool,
    pub viewers_subscribed: bool,
    pub git_activity_subscribed: bool,
    pub git_watch_id: WatchId,
    pub storage_stat_calls: u32,
    pub journal_stat_calls: u32,
}

impl Bootstrap<UiDesk> for MockUpstream {
    const SECTION: &'static str = "mock_upstream";
    type Settings = ();
    type Needs = ();
    type Provides = (ActorRef<MockUpstream>,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, UiDesk, Self>,
    ) -> Result<(ActorRef<MockUpstream>,), Unbuilt> {
        let actor = cx.begin(&(), MockUpstreamConfig::default())?;
        Ok((actor,))
    }
}

impl MockUpstream {
    fn encode_git_all(&self, turn: &mut Turn<'_, Self>) -> Result<ViewQueried, Fault> {
        let answer = GitAnswer::All { remotes: self.config.git_remotes.clone() };
        let bytes = to_bytes(&answer)?;
        let Ok(payload) = turn.put(bytes) else {
            return Ok(ViewQueried::NotDeployed);
        };
        Ok(ViewQueried::Answer { kind_key: GitAnswer::KEY, kind_id: KindId::of::<GitAnswer>(), payload })
    }
}

#[actor]
impl MockUpstream {
    fn begin(config: MockUpstreamConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            config,
            parent_events: Vec::new(),
            audio_commands: Vec::new(),
            written_files: BTreeMap::new(),
            git_actions: Vec::new(),
            viewer_actions: Vec::new(),
            review_actions: Vec::new(),
            colony_actions: Vec::new(),
            restarted_daemons: Vec::new(),
            stopped_daemons: Vec::new(),
            audio_subscribed: false,
            daemons_subscribed: false,
            viewers_subscribed: false,
            git_activity_subscribed: false,
            git_watch_id: WatchId::new(1),
            storage_stat_calls: 0,
            journal_stat_calls: 0,
        })
    }

    #[tell]
    fn set_config(&mut self, config: MockUpstreamConfig) {
        self.config = config;
    }

    #[tell]
    fn set_usage(&mut self, MockSetUsage { key, stat }: MockSetUsage) {
        self.config.usage_by_prefix.insert(key, stat);
    }

    #[tell]
    fn parent_event(&mut self, event: SettingsParentEvent) {
        self.parent_events.push(event);
    }

    #[tell]
    fn subscribe_audio(&mut self, _: SubscribeAudioOutput, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.audio_subscribed = true;
        let sender = turn.sender();
        turn.to(ProtocolRef::<(AudioSettingsSnapshot,)>::found(sender.seated())).send(&self.config.audio_snapshot)?;
        Ok(())
    }

    #[tell]
    fn unsubscribe_audio(&mut self, _: UnsubscribeAudioOutput) {
        self.audio_subscribed = false;
    }

    #[tell]
    fn audio_command(&mut self, cmd: AudioOutputCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.audio_commands.push(cmd.clone());
        match cmd {
            AudioOutputCommand::SetMasterGain(gain) => {
                self.config.audio_snapshot.master_gain = sanitize_master_gain(gain);
            }
            AudioOutputCommand::SetMuted(muted) => {
                self.config.audio_snapshot.muted = muted;
            }
            AudioOutputCommand::SelectDevice(selection) => {
                self.config.audio_snapshot.selection = selection.clone();
                if let AudioDeviceSelection::Named(name) = selection {
                    if let Some(dev) = self.config.audio_snapshot.devices.iter().find(|d| d.name == name) {
                        self.config.audio_snapshot.status = AudioOutputStatus::Active {
                            device_name: dev.name.clone(),
                            sample_rate_hertz: 48_000,
                            channel_count: 2,
                        };
                    }
                }
            }
            AudioOutputCommand::DismissNotice => {
                self.config.audio_snapshot.notice = AudioOutputNotice::None;
            }
            AudioOutputCommand::RefreshDevices | AudioOutputCommand::Reconnect => {}
        }
        self.config.audio_snapshot.revision = self.config.audio_snapshot.revision.saturating_add(1);
        let sender = turn.sender();
        turn.to(ProtocolRef::<(AudioSettingsSnapshot,)>::found(sender.seated())).send(&self.config.audio_snapshot)?;
        Ok(())
    }

    #[tell]
    fn subscribe_daemons(&mut self, _: SubscribeDaemons, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.daemons_subscribed = true;
        let sender = turn.sender();
        turn.to(ProtocolRef::<(DaemonEvent,)>::found(sender.seated()))
            .send(&DaemonEvent::Snapshot { daemons: self.config.daemons.clone() })?;
        Ok(())
    }

    #[tell]
    fn unsubscribe_daemons(&mut self, _: UnsubscribeDaemons) {
        self.daemons_subscribed = false;
    }

    #[request]
    fn list_daemons(&mut self, _: ListDaemons) -> Result<Reply<DaemonList>, Fault> {
        Ok(Reply::Now(DaemonList { daemons: self.config.daemons.clone() }))
    }

    #[request]
    fn start_daemon(&mut self, req: StartDaemon) -> Result<Reply<StartResult>, Fault> {
        Ok(Reply::Now(StartResult::Refused(StartRefused::NotPublished(req.0.kind))))
    }

    #[request]
    fn start_batch(&mut self, _: StartBatch) -> Result<Reply<BatchResult>, Fault> {
        Ok(Reply::Now(BatchResult::Started { paths: Vec::new() }))
    }

    #[request]
    fn stop_daemon(&mut self, req: StopDaemon, turn: &mut Turn<'_, Self>) -> Result<Reply<StopResult>, Fault> {
        let id = DaemonId { kind: req.kind.clone(), key: req.key.clone() };
        self.stopped_daemons.push(id.clone());
        let before = self.config.daemons.len();
        self.config.daemons.retain(|entry| !(entry.kind == req.kind && entry.key == req.key));
        if self.config.daemons.len() < before {
            let sender = turn.sender();
            turn.to(ProtocolRef::<(DaemonEvent,)>::found(sender.seated()))
                .send(&DaemonEvent::Snapshot { daemons: self.config.daemons.clone() })?;
            Ok(Reply::Now(StopResult::Stopped))
        } else {
            Ok(Reply::Now(StopResult::Refused(StopRefused::NotRunning(id))))
        }
    }

    #[request]
    fn restart_daemon(&mut self, req: RestartDaemon, turn: &mut Turn<'_, Self>) -> Result<Reply<RestartResult>, Fault> {
        let id = DaemonId { kind: req.kind.clone(), key: req.key.clone() };
        self.restarted_daemons.push(id.clone());
        if let Some(entry) = self.config.daemons.iter_mut().find(|entry| entry.kind == req.kind && entry.key == req.key)
        {
            entry.generation = entry.generation.saturating_add(1);
            entry.state = DaemonState::Running;
            let path = entry.path.clone();
            let sender = turn.sender();
            turn.to(ProtocolRef::<(DaemonEvent,)>::found(sender.seated()))
                .send(&DaemonEvent::Snapshot { daemons: self.config.daemons.clone() })?;
            Ok(Reply::Now(RestartResult::Restarted { path }))
        } else {
            Ok(Reply::Now(RestartResult::Refused(RestartRefused::NotRunning(id))))
        }
    }

    #[request]
    fn configure_daemon(&mut self, _: ConfigureDaemon) -> Result<Reply<DaemonConfigured>, Fault> {
        Ok(Reply::Now(DaemonConfigured))
    }

    #[request]
    fn read_file(&mut self, _: ReadFile) -> Result<Reply<FileRead>, Fault> {
        Ok(Reply::Now(FileRead::Missing))
    }

    #[request]
    fn write_file(&mut self, req: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let data = turn.read(&req.bytes).to_vec();
        self.written_files.insert(Str::copy_str(req.path.as_str()), data);
        Ok(Reply::Now(FileWritten::Written))
    }

    #[request]
    fn stat_usage(&mut self, req: StatUsage) -> Result<Reply<UsageStat>, Fault> {
        self.storage_stat_calls = self.storage_stat_calls.saturating_add(1);
        let mount = if req.mount == Mount::save() {
            "save"
        } else {
            "cache"
        };
        let prefix = req.prefix.as_ref().map_or("", FilePath::as_str);
        let key = format!("{mount}/{prefix}");
        let stat = self.config.usage_by_prefix.get(key.as_str()).cloned().unwrap_or(UsageStat::Missing);
        Ok(Reply::Now(stat))
    }

    #[request]
    fn read_stats(&mut self, _: ReadStats) -> Result<Reply<StatsRead>, Fault> {
        self.journal_stat_calls = self.journal_stat_calls.saturating_add(1);
        Ok(Reply::Now(StatsRead::Read(self.config.vault_stats.clone())))
    }

    #[request]
    fn list_profiles(&mut self, _: ListProfiles) -> Result<Reply<ProfileList>, Fault> {
        Ok(Reply::Now(ProfileList { profiles: self.config.profiles.clone() }))
    }

    #[request]
    fn watch_view(&mut self, req: WatchView, turn: &mut Turn<'_, Self>) -> Result<Reply<ViewWatched>, Fault> {
        let watch = self.git_watch_id;
        let answer = self.encode_git_all(turn)?;
        let sender = turn.sender();
        turn.to(ProtocolRef::<(ViewUpdated,)>::found(sender.seated())).send(&ViewUpdated {
            watch,
            view: req.view,
            seq: Seq::ZERO,
            answer,
        })?;
        Ok(Reply::Now(ViewWatched::Watching { watch }))
    }

    #[tell]
    fn unwatch_view(&mut self, _: UnwatchView) {}

    #[request]
    fn query_view(&mut self, _: QueryView, turn: &mut Turn<'_, Self>) -> Result<Reply<ViewQueried>, Fault> {
        Ok(Reply::Now(self.encode_git_all(turn)?))
    }

    #[request]
    fn await_view(&mut self, _: AwaitView) -> Result<Reply<ViewAvailable>, Fault> {
        Ok(Reply::Now(ViewAvailable::Ready))
    }

    #[tell]
    fn git_action(&mut self, action: GitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.git_actions.push(action.clone());
        match action {
            GitAction::Configure(cfg) => {
                if let Some(existing) = self.config.git_remotes.iter_mut().find(|r| r.config.head == cfg.head) {
                    existing.apply_config(cfg);
                } else {
                    self.config.git_remotes.push(GitRemoteRecord::from_config(cfg));
                }
            }
            GitAction::Remove { head } => {
                self.config.git_remotes.retain(|record| record.config.head != head);
            }
            GitAction::Pull { .. } | GitAction::Push { .. } => {}
        }
        let answer = self.encode_git_all(turn)?;
        let sender = turn.sender();
        let _ = turn.to(ProtocolRef::<(ViewUpdated,)>::found(sender.seated())).send(&ViewUpdated {
            watch: self.git_watch_id,
            view: GitView::NAME,
            seq: Seq::ZERO,
            answer,
        });
        Ok(())
    }

    #[tell]
    fn subscribe_git_activity(&mut self, _: SubscribeGitActivity) {
        self.git_activity_subscribed = true;
    }

    #[tell]
    fn unsubscribe_git_activity(&mut self, _: UnsubscribeGitActivity) {
        self.git_activity_subscribed = false;
    }

    #[tell]
    fn subscribe_viewers(&mut self, _: SubscribeViewers, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.viewers_subscribed = true;
        let sender = turn.sender();
        turn.to(ProtocolRef::<(ViewerSnapshot,)>::found(sender.seated())).send(&self.config.viewers)?;
        Ok(())
    }

    #[tell]
    fn unsubscribe_viewers(&mut self, _: UnsubscribeViewers) {
        self.viewers_subscribed = false;
    }

    #[tell]
    fn viewer_action(&mut self, action: ViewerAction) {
        self.viewer_actions.push(action);
    }

    #[tell]
    fn review_action(&mut self, action: ReviewAction) {
        self.review_actions.push(action);
    }

    #[tell]
    fn subscribe_colony(&mut self, _: SubscribeColony) {}

    #[tell]
    fn unsubscribe_colony(&mut self, _: UnsubscribeColony) {}

    #[request]
    fn read_colony_snapshot(&mut self, _: ReadColonySnapshot) -> Result<Reply<ColonySnapshot>, Fault> {
        Ok(Reply::Now(ColonySnapshot::default()))
    }

    #[tell]
    fn colony_action(&mut self, action: ColonyAction) {
        self.colony_actions.push(action);
    }
}

/// Configuration for [`SettingsPanelHost`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.test.settings_panel_host_config")]
struct SettingsPanelHostConfig {
    window: InitialWindow,
    upstream: ActorRef<MockUpstream>,
    initial_tab: SettingsTab,
    grant_daemons_control: bool,
    panel_width: u32,
    panel_height: u32,
}

/// Settings controlling how [`SettingsPanelHost`] mounts [`Settings`] in isolation.
#[derive(Debug, Clone, Plain)]
#[kind(name = "bloomery.test.settings_panel_host_settings")]
#[settings]
struct SettingsPanelHostSettings {
    initial_tab: SettingsTab,
    grant_daemons_control: bool,
    panel_width: u32,
    panel_height: u32,
}

impl Default for SettingsPanelHostSettings {
    fn default() -> Self {
        Self {
            initial_tab: SettingsTab::Appearance,
            grant_daemons_control: true,
            panel_width: SETTINGS_WIDE_PANEL.0,
            panel_height: SETTINGS_WIDE_PANEL.1,
        }
    }
}

/// Minimal host root that spawns [`Settings`] directly beneath itself on [`UiDesk`] with zero `Desk` or `Library`.
#[derive(Bound)]
#[kind(name = "bloomery.test.settings_panel_host")]
struct SettingsPanelHost {
    panel: ActorRef<Settings>,
}

impl Bootstrap<UiDesk> for SettingsPanelHost {
    const SECTION: &'static str = "settings_panel_host";
    type Settings = SettingsPanelHostSettings;
    type Needs = (InitialWindows, ActorRef<MockUpstream>);
    type Provides = ();

    async fn bootstrap(
        settings: SettingsPanelHostSettings,
        (windows, upstream): Self::Needs,
        cx: &mut Bootstrapping<'_, UiDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(
            &(),
            SettingsPanelHostConfig {
                window: windows.first(),
                upstream,
                initial_tab: settings.initial_tab,
                grant_daemons_control: settings.grant_daemons_control,
                panel_width: settings.panel_width,
                panel_height: settings.panel_height,
            },
        )?;
        Ok(())
    }
}

#[actor(depends(Renderer), spawns(Settings))]
impl SettingsPanelHost {
    fn begin(config: SettingsPanelHostConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let up = config.upstream;
        let services = SettingsServices {
            audio: ServiceBinding::Bound(up.protocol()),
            daemons_query: ServiceBinding::Bound(up.protocol::<DaemonsQuery>()),
            daemons_control: if config.grant_daemons_control {
                DaemonsControlBinding::Control(up.protocol::<DaemonsControl>())
            } else {
                DaemonsControlBinding::ReadOnly
            },
            files: ServiceBinding::Bound(up.protocol()),
            journal: ServiceBinding::Bound(up.protocol()),
            acp_profiles: ServiceBinding::Bound(up.protocol::<AcpProfiles>()),
            reactors: ServiceBinding::Bound(up.protocol()),
            git_bridge: ServiceBinding::Bound(up.protocol()),
            viewers: ServiceBinding::Bound(up.protocol()),
            review_queue: ServiceBinding::Bound(up.protocol()),
            stage_bus: ServiceBinding::Unbound,
            colony: ServiceBinding::Bound(up.protocol::<ColonyControl>()),
        };
        let settings_config = SettingsConfig {
            frame: Frame::Main(config.window.id()),
            viewport: Viewport::window(config.panel_width, config.panel_height, 1.0),
            mode: PinMode::Live,
            parent: up.protocol::<SettingsParent>(),
            services,
            initial_tab: config.initial_tab,
            initial_git_view: SettingsGitInitialView::List,
            appearance: SettingsAppearance {
                theme: WorkbenchTheme::Sumi,
                ui_scale_percent: 100,
                rail_side: RailSide::Right,
            },
            runtime_settings: StageAgentRuntimeSettings::default(),
            steering_cadence: SteeringCadence::PerCompile,
            colony_prefs: SettingsColonyPrefs {
                ephemeral_auto_archive: SettingsEphemeralArchive::Minutes15,
                model_ttl_rules: vec![SettingsModelTtlRule {
                    id: 1,
                    provider: Str::from_static("claude"),
                    model: Str::from_static("claude-sonnet-4"),
                    compaction: SettingsCompaction::Percent75,
                    idle_cache_ttl: SettingsIdleCacheTtl::Minutes5,
                }],
                max_depth: 4,
                autonomous_turn_cap: 16,
            },
            active_branch: Str::from_static("engine/main"),
            active_stage: StageId::Project(ProjectId::new(1)),
            known_branches: vec![Symbol::new("engine/main"), Symbol::new("project/1")],
            stage_labels: vec![SettingsStageLabel { project: ProjectId::new(1), title: Str::from_static("Pong") }],
        };
        let Ok(panel) = turn.spawn::<Settings>(&0_u64, settings_config) else {
            return Err(Fault::new(&aethereal_tools::Unlisted::Unspawned(Str::from_static("settings")))?);
        };
        turn.to(path::<Renderer>(()))
            .send(&DrawList { entries: vec![Entry::call(child::<Settings>(0), Area::WINDOW)] })?;
        Ok(Self { panel })
    }
}

/// Boots [`Settings`] in complete CPU isolation (~5 ms) with the supplied [`MockUpstreamConfig`].
pub fn mount_isolated_settings(
    upstream_config: MockUpstreamConfig,
    initial_tab: SettingsTab,
) -> Result<(PanelTester<Settings>, ActorRef<MockUpstream>), Unheard> {
    let grant_daemons_control = upstream_config.grant_daemons_control;
    let engine = EngineSettings { read_limit: 1 << 22, mail_bytes: 0, blob_bytes: 1 << 24, ..Default::default() };
    let built = UiDesk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(engine)
        .root_with::<Windows>(Opened { width: SETTINGS_WIDE_PANEL.0, height: SETTINGS_WIDE_PANEL.1 })
        .root::<Renderer>()
        .root::<MockUpstream>()
        .root_with::<SettingsPanelHost>(SettingsPanelHostSettings {
            initial_tab,
            grant_daemons_control,
            panel_width: SETTINGS_WIDE_PANEL.0,
            panel_height: SETTINGS_WIDE_PANEL.1,
        })
        .draws::<(SettingsPanelHost,)>()
        .build()
        .map_err(|err| Unheard::Program(err.to_string()))?;

    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let upstream = harness.root::<MockUpstream>();
    harness.tell(upstream, &upstream_config)?;
    let host = harness.root::<SettingsPanelHost>();
    let panel = harness.state(host)?.panel;
    // Push seeded upstream snapshots after config update before initial frames settle.
    if !upstream_config.daemons.is_empty() {
        harness.tell(panel, &DaemonEvent::Snapshot { daemons: upstream_config.daemons.clone() })?;
    }
    if !upstream_config.viewers.registered.is_empty() || !upstream_config.viewers.defaults.is_empty() {
        harness.tell(panel, &upstream_config.viewers)?;
    }
    if !upstream_config.git_remotes.is_empty() {
        let answer = GitAnswer::All { remotes: upstream_config.git_remotes.clone() };
        let payload = harness.put(to_bytes(&answer)?)?;
        harness.tell(
            panel,
            &ViewUpdated {
                watch: WatchId::new(1),
                view: GitView::NAME,
                seq: Seq::ZERO,
                answer: ViewQueried::Answer { kind_key: GitAnswer::KEY, kind_id: KindId::of::<GitAnswer>(), payload },
            },
        )?;
    }
    run_frames(&mut harness, 4);

    let tester =
        PanelTester { harness, panel, viewport: Viewport::window(SETTINGS_WIDE_PANEL.0, SETTINGS_WIDE_PANEL.1, 1.0) };
    Ok((tester, upstream))
}

fn sample_mock_audio_snapshot() -> AudioSettingsSnapshot {
    AudioSettingsSnapshot {
        revision: 1,
        status: AudioOutputStatus::Active {
            device_name: Str::from_static("Studio Speakers"),
            sample_rate_hertz: 48_000,
            channel_count: 2,
        },
        selection: AudioDeviceSelection::SystemDefault,
        devices: vec![
            AudioOutputDevice { name: Str::from_static("Studio Speakers"), is_default: true },
            AudioOutputDevice { name: Str::from_static("USB-C DAC Headphones"), is_default: false },
        ],
        master_gain: 0.75,
        muted: false,
        notice: AudioOutputNotice::Message(Str::from_static(
            "Output device 'Bluetooth Monitor' is unavailable; switched to System Default.",
        )),
    }
}

fn sample_mock_daemons() -> Vec<DaemonEntry> {
    vec![
        DaemonEntry {
            kind: KindName::new("bloomery.indexer.worker"),
            key: Some(KeyName::new("shard-7")),
            path: ActorPath::new("aether.daemons/bloomery.indexer.worker:shard-7"),
            state: DaemonState::Running,
            generation: 2,
            crashes: 0,
            restart: RestartPolicy::Permanent,
            on_dependency_restart: DependencyRestart::OneForOne,
            dependencies: Vec::new(),
            code_status: CodeStatus::OutOfDate {
                running: Digest::of(b"indexer-v1"),
                head: Digest::of(b"indexer-v2"),
                pinned_by: vec![HolderSummary { actor: ActorId::new(1), path: Some(ActorPath::new("desk")) }],
            },
            holders: vec![HolderSummary { actor: ActorId::new(1), path: Some(ActorPath::new("desk")) }],
        },
        DaemonEntry {
            kind: KindName::new("bloomery.shader.compiler"),
            key: None,
            path: ActorPath::new("aether.daemons/bloomery.shader.compiler"),
            state: DaemonState::Faulted {
                crashes: 3,
                reason: Str::from_static("pipeline_compile_failed_without_spaces_to_verify_wrapping_inside_card"),
            },
            generation: 1,
            crashes: 3,
            restart: RestartPolicy::Transient,
            on_dependency_restart: DependencyRestart::Cascade,
            dependencies: Vec::new(),
            code_status: CodeStatus::UpToDate,
            holders: Vec::new(),
        },
    ]
}

fn sample_mock_viewers() -> ViewerSnapshot {
    ViewerSnapshot {
        revision: 1,
        stages: Vec::new(),
        open_stages: Vec::new(),
        active_stage_tab: None,
        registered: vec![
            ViewerSpec {
                actor_kind: KindName::new("ichor.viewer.sculpt"),
                label: Str::from_static("Ichor Sculpt"),
                matchers: vec![ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext"))],
                supports_probe_pin: true,
                supports_playback: false,
                origin: ViewerOrigin::Studio,
            },
            ViewerSpec {
                actor_kind: KindName::new("bloomery.viewer.audio"),
                label: Str::from_static("Audio Inspector"),
                matchers: vec![ViewerMatcher::Extension(FileExtension::parse("wav").expect("valid ext"))],
                supports_probe_pin: false,
                supports_playback: false,
                origin: ViewerOrigin::Project(ProjectId::new(1)),
            },
        ],
        known_kinds: Vec::new(),
        defaults: vec![
            ViewerDefaultEntry {
                scope: ViewerDefaultScope::Project(ProjectId::new(1)),
                matcher: ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext")),
                viewer: ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")),
            },
            ViewerDefaultEntry {
                scope: ViewerDefaultScope::Studio,
                matcher: ViewerMatcher::Extension(FileExtension::parse("txt").expect("valid ext")),
                viewer: ViewerKind::Builtin(BuiltinViewer::Text),
            },
        ],
        active_target: None,
        active_slot: None,
    }
}

fn sample_mock_git_remotes() -> Vec<GitRemoteRecord> {
    let main_head = Symbol::new("engine/main");
    vec![GitRemoteRecord::from_config(GitRemoteConfig {
        head: main_head,
        url: Str::from_static("https://github.com/org/studio.git"),
        remote_branch: Str::from_static("refs/heads/main"),
        secret_name: Some(Str::from_static("git/studio")),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })]
}

#[test]
fn isolated_settings_appearance_tab_theme_scale_dock_and_escape_close() -> Result<(), Unheard> {
    let (mut tester, upstream) = mount_isolated_settings(MockUpstreamConfig::default(), SettingsTab::Appearance)?;

    tester.click_path(&SettingsNode::ThemeWashiBtn.path());
    tester.click_path(&SettingsNode::Scale115Btn.path());
    tester.click_path(&SettingsNode::DockLeftBtn.path());

    let report = tester.inspect()?;
    assert_panel_layout_invariants(&report, "isolated Settings Appearance");

    tester.press_escape();
    let events = &tester.harness.state(upstream)?.parent_events;
    assert!(events.contains(&SettingsParentEvent::AppearanceChanged(SettingsAppearance {
        theme: WorkbenchTheme::Washi,
        ui_scale_percent: 115,
        rail_side: RailSide::Left,
    })));
    assert!(events.contains(&SettingsParentEvent::CloseRequested));

    Ok(())
}

#[test]
fn isolated_settings_agents_providers_tab_cadence_hibernation_lru_and_colony_controls() -> Result<(), Unheard> {
    let (mut tester, upstream) = mount_isolated_settings(MockUpstreamConfig::default(), SettingsTab::Agents)?;
    assert_eq!(tester.state()?.settings_tab(), SettingsTab::Agents);

    tester.click_path(&SettingsNode::CadencePerEditBtn.path());
    tester.click_path(&SettingsNode::Hibernate30mBtn.path());
    tester.click_path(&SettingsNode::AutoCompactBtn.path());
    tester.click_path(&SettingsNode::LruCap12Btn.path());

    let scroll_center = tester
        .state()?
        .ui
        .laid(&SettingsNode::SettingsContentScroll.path())
        .expect("settings scroll laid out")
        .rect
        .center();
    tester.wheel_at(scroll_center, Vec2::new(0.0, 500.0));
    tester.click_path(&SettingsNode::EphemeralArchive1hBtn.path());
    tester.wheel_at(scroll_center, Vec2::new(0.0, 600.0));
    tester.click_path(&SettingsNode::ColonyDepth6Btn.path());
    tester.click_path(&SettingsNode::ColonyCap32Btn.path());

    let ttl_row = SettingsNode::SettingsModelTtlList.path().child(Segment::Item(ItemKey::new(1)));
    tester.click_path(&ttl_row.child(Segment::Place(2)));
    tester.click_path(&ttl_row.child(Segment::Place(3)));

    let report = tester.inspect()?;
    assert_panel_layout_invariants(&report, "isolated Settings Agents");

    let mock = tester.harness.state(upstream)?;
    assert!(mock.review_actions.contains(&ReviewAction::SetSteeringCadence(SteeringCadence::PerEdit)));
    assert!(mock.review_actions.iter().any(|action| matches!(
        action,
        ReviewAction::Agent(StageAgentAction::ConfigureRuntime(cfg))
            if cfg.idle_hibernation == StageHibernationPolicy::AfterSeconds(1_800) && cfg.active_lru_cap == 12
    )));
    assert!(mock.colony_actions.iter().any(|action| matches!(
        action,
        ColonyAction::UpdateSettings {
            ephemeral_auto_archive: ColonyArchivePolicy::AfterSeconds(3_600),
            max_spawn_depth: 6,
            max_autonomous_hops: 32,
            ..
        }
    )));
    Ok(())
}

#[test]
fn isolated_settings_git_remotes_tab_list_add_validate_edit_and_actions() -> Result<(), Unheard> {
    let config = MockUpstreamConfig { git_remotes: sample_mock_git_remotes(), ..Default::default() };
    let (mut tester, upstream) = mount_isolated_settings(config, SettingsTab::GitRemotes)?;

    assert_eq!(tester.state()?.settings_git_remote_items().len(), 1);
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings Git Remotes (list)");

    // Add form rejects embedded credentials inline and closes cleanly on Cancel.
    tester.click_path(&SettingsNode::SettingsGitAddBtn.path());
    assert!(tester.state()?.settings_git_editor_is_adding());
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings Git Remotes (add form)");

    tester.type_into_path(&SettingsNode::SettingsGitUrlInput.path(), "https://user:bad@github.com/org/x.git");
    tester.type_into_path(&SettingsNode::SettingsGitAuthorNameInput.path(), "Grace Hopper");
    tester.type_into_path(&SettingsNode::SettingsGitAuthorEmailInput.path(), "grace@example.com");
    tester.click_path(&SettingsNode::SettingsGitSaveBtn.path());
    assert!(tester.state()?.settings_git_has_form_error());

    tester.click_path(&SettingsNode::SettingsGitCancelBtn.path());
    assert!(!tester.state()?.settings_git_editor_open());

    // Pull, Push, and Remove on the listed remote card.
    let card_idx = tester.state()?.settings_git_remote_items()[0].index;
    let list_root = SettingsNode::SettingsGitRemoteList.path();
    let card_btn = |action: u32| {
        list_root.child(Segment::Item(ItemKey::new(card_idx))).child(Segment::Place(3)).child(Segment::Place(action))
    };
    tester.click_path(&card_btn(0));
    tester.click_path(&card_btn(1));
    tester.click_path(&card_btn(3));

    let mock = tester.harness.state(upstream)?;
    assert!(mock.git_actions.iter().any(|action| matches!(action, GitAction::Pull { .. })));
    assert!(mock.git_actions.iter().any(|action| matches!(action, GitAction::Push { .. })));
    assert!(mock.git_actions.iter().any(|action| matches!(action, GitAction::Remove { .. })));
    Ok(())
}

#[test]
fn isolated_settings_file_viewers_tab_registered_defaults_and_clear() -> Result<(), Unheard> {
    let config = MockUpstreamConfig { viewers: sample_mock_viewers(), ..Default::default() };
    let (mut tester, upstream) = mount_isolated_settings(config, SettingsTab::FileViewers)?;

    assert!(tester.state()?.has_registered_viewers());
    assert!(tester.state()?.has_viewer_defaults());
    assert_eq!(tester.state()?.settings_viewer_count_label().as_str(), "2");
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings File Viewers");

    let defaults_prefix =
        SettingsNode::SettingsViewersPane(SettingsViewersPaneNode::SettingsViewersDefaultsList).path().format_str();
    tester.click_button_containing(defaults_prefix.as_str(), "Reset")?;
    let actions = &tester.harness.state(upstream)?.viewer_actions;
    assert!(
        actions.iter().any(|action| matches!(action, ViewerAction::ClearDefault { .. })),
        "clicking Reset must send ClearDefault directly to Viewers: {actions:?}"
    );
    Ok(())
}

#[test]
fn isolated_settings_daemons_tab_live_states_control_and_read_only() -> Result<(), Unheard> {
    let config =
        MockUpstreamConfig { daemons: sample_mock_daemons(), grant_daemons_control: true, ..Default::default() };
    let (mut tester, upstream) = mount_isolated_settings(config, SettingsTab::Daemons)?;

    assert_eq!(tester.state()?.daemons_watch_phase(), DaemonsWatchPhase::Subscribed);
    assert_eq!(tester.state()?.daemons_availability(), DaemonsAvailability::Connected);
    assert_eq!(tester.state()?.daemon_rows().len(), 2);
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings Daemons (control)");

    let list_prefix =
        SettingsNode::SettingsDaemonsPane(SettingsDaemonsPaneNode::SettingsDaemonsList).path().format_str();
    tester.click_button_containing(&format!("{list_prefix}/#0/"), "Restart")?;
    assert_eq!(tester.harness.state(upstream)?.restarted_daemons.len(), 1);

    tester.click_button_containing(&format!("{list_prefix}/#0/"), "Stop")?;
    assert_eq!(tester.harness.state(upstream)?.stopped_daemons.len(), 1);
    assert_eq!(tester.state()?.daemon_rows().len(), 1);

    // Read-only daemon mode disables Restart and Stop cleanly.
    let ro_config =
        MockUpstreamConfig { daemons: sample_mock_daemons(), grant_daemons_control: false, ..Default::default() };
    let (mut ro_tester, _) = mount_isolated_settings(ro_config, SettingsTab::Daemons)?;
    assert!(!ro_tester.state()?.can_control_daemons());
    assert!(ro_tester.state()?.daemon_rows().iter().all(|row| !row.restart_enabled && !row.stop_enabled));
    assert_panel_layout_invariants(&ro_tester.inspect()?, "isolated Settings Daemons (read-only)");
    Ok(())
}

#[test]
fn isolated_settings_audio_tab_devices_volume_mute_and_prefs_persistence() -> Result<(), Unheard> {
    let (mut tester, upstream) = mount_isolated_settings(MockUpstreamConfig::default(), SettingsTab::Audio)?;

    assert_eq!(tester.state()?.audio.watch, AudioWatchPhase::Subscribed);
    assert!(tester.state()?.audio_can_control());
    assert_eq!(tester.state()?.audio_status_device_label().as_str(), "Studio Speakers");
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings Audio (active)");

    // Select second device, toggle Mute, click volume to 50%, and verify audio-prefs.json persisted via Files.
    let list_prefix =
        SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioDeviceList).path().format_str();
    tester.drive(SandboxAction::ClickPath { path: Str::copy_str(&format!("{list_prefix}/#1")) });
    tester.click_path(&SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioMuteBtn).path());
    tester.click_path(&SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioVolumeSlider).path());

    assert!(tester.state()?.audio_is_muted());
    assert_eq!(tester.state()?.audio_master_volume_label().as_str(), "50%");

    let saved = tester
        .harness
        .state(upstream)?
        .written_files
        .get(AUDIO_PREFS_PATH)
        .expect("audio-prefs.json written via Files");
    let doc = decode_audio_prefs(saved).expect("valid AudioPrefsDocument JSON");
    assert_eq!(doc.format_version, AUDIO_PREFS_FORMAT_VERSION);
    assert_eq!(doc.selection, AudioDeviceSelection::Named(Str::from_static("USB-C DAC Headphones")));
    assert!(doc.muted);
    assert!((doc.master_gain - 0.5).abs() <= 1e-2);

    // Inactive audio fallback renders cleanly too.
    let inactive = AudioSettingsSnapshot {
        revision: 9,
        status: AudioOutputStatus::Inactive { reason: AudioInactiveReason::NoOutputDevice },
        selection: AudioDeviceSelection::SystemDefault,
        devices: Vec::new(),
        master_gain: 1.0,
        muted: false,
        notice: AudioOutputNotice::None,
    };
    tester.harness.tell(tester.panel, &inactive)?;
    tester.settle_frames(2);
    assert_eq!(tester.state()?.audio_status_badge_label(), "Inactive");
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings Audio (inactive)");
    Ok(())
}

#[test]
fn isolated_settings_storage_tab_files_journal_stats_and_refresh() -> Result<(), Unheard> {
    let (mut tester, upstream) = mount_isolated_settings(MockUpstreamConfig::default(), SettingsTab::Storage)?;

    let snap = tester.state()?.storage_snapshot().expect("initial storage snapshot loaded");
    assert_eq!(snap.revision, 1);
    assert_eq!(snap.total_bytes, 4_096 + 10_240);
    assert_eq!(snap.locations[0].kind, StorageLocationKind::JournalRoot);
    assert_eq!(snap.locations[0].status, StorageLocationStatus::Present);
    assert_eq!(snap.locations[2].status, StorageLocationStatus::NotYetCreated);
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings Storage (initial)");

    // Update mock Files usage and click Refresh.
    tester.harness.tell(
        upstream,
        &MockSetUsage { key: Str::from_static("cache/reactors"), stat: UsageStat::Found { files: 1, bytes: 6_144 } },
    )?;
    tester.click_path(&SettingsNode::SettingsStoragePane(SettingsStoragePaneNode::SettingsStorageRefreshBtn).path());

    let refreshed = tester.state()?.storage_snapshot().expect("refreshed storage snapshot");
    assert_eq!(refreshed.revision, 2);
    assert_eq!(refreshed.total_bytes, 4_096 + 10_240 + 6_144);
    assert_eq!(refreshed.locations[2].status, StorageLocationStatus::Present);
    assert_panel_layout_invariants(&tester.inspect()?, "isolated Settings Storage (refreshed)");
    Ok(())
}

#[test]
fn isolated_settings_all_tabs_four_themes_narrow_and_wide_invariants() -> Result<(), Unheard> {
    let config = MockUpstreamConfig {
        daemons: sample_mock_daemons(),
        viewers: sample_mock_viewers(),
        git_remotes: sample_mock_git_remotes(),
        ..Default::default()
    };
    let (mut tester, _) = mount_isolated_settings(config, SettingsTab::Appearance)?;

    let viewports = [
        ("compact_592x432", SETTINGS_COMPACT_PANEL.0, SETTINGS_COMPACT_PANEL.1),
        ("narrow_960x640", NARROW_VIEWPORT.0, NARROW_VIEWPORT.1),
        ("wide_1440x900", WIDE_VIEWPORT.0, WIDE_VIEWPORT.1),
    ];

    let tabs = [
        ("Appearance", SettingsTab::Appearance),
        ("Agents", SettingsTab::Agents),
        ("GitRemotes", SettingsTab::GitRemotes),
        ("FileViewers", SettingsTab::FileViewers),
        ("Daemons", SettingsTab::Daemons),
        ("Audio", SettingsTab::Audio),
        ("Storage", SettingsTab::Storage),
    ];

    assert_panel_theme_and_viewport_sweep(&mut tester, &viewports, |tester, theme, vp_label| {
        tester.harness.tell(
            tester.panel,
            &SettingsCommand::SyncAppearance(SettingsAppearance {
                theme,
                ui_scale_percent: 100,
                rail_side: RailSide::Right,
            }),
        )?;
        tester.settle_frames(2);
        for (tab_name, tab) in tabs {
            tester.harness.tell(tester.panel, &SettingsCommand::SelectTab(tab))?;
            tester.settle_frames(2);
            let report = tester.inspect()?;
            assert_panel_layout_invariants(&report, &format!("{vp_label} {theme:?} Settings::{tab_name}"));
        }
        Ok(())
    })?;

    Ok(())
}
