//! Standalone Bloomery Studio `Settings` child UI panel actor (`guests/settings`).
//!
//! Spawned on demand by `Desk` when the user opens Settings, embedded via `aethereal-ui`'s native `child { ... }` slot
//! (`CallArea::Inherit`), and terminated immediately on close for zero idle cost. Communicates directly with
//! `Audio`, `Daemons`, `Files`, `Journal`, `AcpProfiles`, `Reactors` (`GitView`), `GitBridge`, `Viewers`,
//! `ReviewQueue`, `StageBus`, and `ColonyControl` through unforgeable `ProtocolRef` capabilities (ADR-0056, ADR-0071).

#![forbid(unsafe_code)]

mod agents;
mod audio;
mod daemons;
mod git;
mod storage;
pub mod styles;
mod view;
mod viewers;

pub use aethereal_bloomery_desk_ui::settings as contract;
pub use agents::{ModelTtlRowItem, SettingsAcpProfilesAsk};
pub use audio::{AudioDeviceRowItem, AudioPrefsWritePhase, AudioWatchPhase, SettingsAudioState, WritingAudioPrefs};
pub use daemons::{
    DaemonControlPhase, DaemonNotice, DaemonRecord, DaemonRowItem, DaemonsAvailability, DaemonsState,
    DaemonsWatchPhase, DeskDaemonsList, DeskRestartingDaemon, DeskStoppingDaemon, ListSyncPhase,
};
pub use git::{
    GitEditorMode, GitHeadOptionItem, GitRemoteCardItem, GitRemoteEditor, GitSettingsState, GitTargetSelection,
    SettingsGitAwaitView, SettingsGitWatchAsk,
};
pub use storage::{
    BlobCategory, BlobCategoryStat, JournalStatsSlot, JournalStorageStats, ReadingStorageJournalStats,
    StatingStorageUsage, StorageBarSegmentItem, StorageFolderItem, StorageLegendItem, StorageLocationKind,
    StorageLocationStat, StorageLocationStatus, StorageRefreshBatch, StorageRefreshFollowUp, StorageRefreshPhase,
    StorageSnapshot, StorageState, StorageTelemetry, UsageStatSlot,
};
pub use view::{
    SettingsAudioPaneNode, SettingsDaemonsPaneNode, SettingsNode, SettingsStoragePaneNode, SettingsViewersPaneNode,
};
pub use viewers::{RegisteredViewerRowItem, ViewerDefaultRowItem};

use aethereal_acp::ProfileList;
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Portability, ProtocolRef, Turn, Upgrades, actor};
use aethereal_audio::AudioSettingsSnapshot;
use aethereal_bloomery_desk_ui::settings::{
    RailSide, SettingsAppearance, SettingsColonyPrefs, SettingsCommand, SettingsConfig, SettingsParent,
    SettingsParentEvent, SettingsServices, SettingsStageLabel, SettingsTab,
};
use aethereal_bloomery_desk_ui::styles::{WorkbenchTheme, chrome};
use aethereal_bloomery_git::GitActivitySnapshot;
use aethereal_bloomery_journal::{StatsRead, Symbol};
use aethereal_bloomery_reactor::{ViewAvailable, ViewUpdated, ViewWatched};
use aethereal_bloomery_stage::{StageAgentRuntimeSettings, StageId, SteeringCadence, ViewerSnapshot};
use aethereal_daemons::{DaemonEvent, DaemonList, RestartResult, StopResult};
use aethereal_data::{Bound, Ephemeral, Str};
use aethereal_files::{FileWritten, UsageStat};
use aethereal_lattice::icons::Icon;
use aethereal_lattice::palette::Palette;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::text::Colour;
use aethereal_ui::prelude::SvgSource;
use aethereal_ui::{Controls, First, Key, MotionPolicy, PinMode, Screen, Target};
use aethereal_window::KeyCode;

/// Compiled standalone `wasm32-unknown-unknown` guest module bytes for `Settings` when `features = ["bundled"]`.
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
pub const SETTINGS_WASM: &[u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_SETTINGS_WASM"));

/// Standalone Studio Settings modal UI panel actor.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.settings")]
#[upgrade(now)]
pub struct Settings {
    #[upgrade(required)]
    pub ui: Screen,
    #[upgrade(required)]
    pub frame: Frame,
    pub mode: PinMode,
    #[upgrade(required)]
    parent: ProtocolRef<SettingsParent>,
    #[upgrade(required)]
    services: SettingsServices,
    pub theme: WorkbenchTheme,
    pub ui_scale_percent: u16,
    pub rail_side: RailSide,
    pub tab: SettingsTab,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub steering_cadence: SteeringCadence,
    pub colony_prefs: SettingsColonyPrefs,
    pub available_profiles: Vec<Str>,
    pub active_branch: Str,
    #[upgrade(required)]
    pub active_stage: StageId,
    pub known_branches: Vec<Symbol>,
    pub stage_labels: Vec<SettingsStageLabel>,
    pub viewer: ViewerSnapshot,
    pub storage: StorageState,
    pub daemons: DaemonsState,
    pub audio: SettingsAudioState,
    git: Ephemeral<GitSettingsState>,
    git_editor: Ephemeral<GitRemoteEditor>,
}

impl Settings {
    /// Whether this panel runs in offscreen sandbox mode without mutating live host roots.
    #[must_use]
    pub const fn is_sandbox(&self) -> bool {
        matches!(self.frame, Frame::Texture(_)) || !matches!(self.mode, PinMode::Live)
    }

    /// Current active [`SettingsTab`].
    #[must_use]
    pub const fn settings_tab(&self) -> SettingsTab {
        self.tab
    }

    /// Current [`SettingsAppearance`] snapshot.
    #[must_use]
    pub const fn appearance(&self) -> SettingsAppearance {
        SettingsAppearance { theme: self.theme, ui_scale_percent: self.ui_scale_percent, rail_side: self.rail_side }
    }

    /// Sends a typed [`SettingsParentEvent`] directly to the hosting parent (`Desk` or panel test host).
    pub fn notify_parent(&self, event: &SettingsParentEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(self.parent).send(event)?;
        Ok(())
    }

    /// Lattice semantic palette matched to the active theme.
    #[must_use]
    pub fn lattice_palette(&self) -> Palette {
        self.theme.lattice_palette()
    }

    /// Quiet hairline divider color for the active theme.
    #[must_use]
    pub fn header_rim(&self) -> Colour {
        chrome(self.theme).header_rim
    }

    /// Quiet chevron/close glyph tint for the active theme.
    #[must_use]
    pub fn chevron_colour(&self) -> Colour {
        chrome(self.theme).ink_muted
    }

    /// Static vector icon source from `aethereal-lattice`.
    #[must_use]
    pub fn icon(&self, icon: Icon) -> SvgSource {
        icon.svg().source
    }

    /// Live Git remote summaries projected from `Watched<GitView>` + `GitBridge`.
    #[must_use]
    pub fn git_remotes(&self) -> &[aethereal_bloomery_git::GitRemoteSummary] {
        &self.git.remotes
    }
}

#[aethereal_ui::events]
impl Settings {
    /// Requests the parent (`Desk`) to close the Settings modal and terminate this child actor.
    pub fn close_settings_modal(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_daemons_subscription(turn)?;
        self.close_audio_subscription(turn)?;
        self.notify_parent(&SettingsParentEvent::CloseRequested, turn)
    }

    /// Whether `Settings -> Appearance` is the active Settings tab.
    #[must_use]
    pub const fn is_settings_tab_appearance(&self) -> bool {
        matches!(self.tab, SettingsTab::Appearance)
    }

    /// Switches Settings to the `Appearance` tab.
    pub fn select_settings_tab_appearance(&mut self) {
        self.tab = SettingsTab::Appearance;
    }

    /// Selects a new [`WorkbenchTheme`] and notifies `Desk`.
    pub fn set_theme(&mut self, turn: &mut Turn<'_, Self>, theme: WorkbenchTheme) -> Result<(), Fault> {
        self.theme = theme;
        self.notify_parent(&SettingsParentEvent::AppearanceChanged(self.appearance()), turn)
    }

    #[must_use]
    pub const fn is_ui_scale_100(&self) -> bool {
        self.ui_scale_percent == 100
    }

    #[must_use]
    pub const fn is_ui_scale_115(&self) -> bool {
        self.ui_scale_percent == 115
    }

    #[must_use]
    pub const fn is_ui_scale_130(&self) -> bool {
        self.ui_scale_percent == 130
    }

    pub fn set_ui_scale_100(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.ui_scale_percent = 100;
        self.notify_parent(&SettingsParentEvent::AppearanceChanged(self.appearance()), turn)
    }

    pub fn set_ui_scale_115(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.ui_scale_percent = 115;
        self.notify_parent(&SettingsParentEvent::AppearanceChanged(self.appearance()), turn)
    }

    pub fn set_ui_scale_130(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.ui_scale_percent = 130;
        self.notify_parent(&SettingsParentEvent::AppearanceChanged(self.appearance()), turn)
    }

    #[must_use]
    pub const fn is_left_rail(&self) -> bool {
        matches!(self.rail_side, RailSide::Left)
    }

    #[must_use]
    pub const fn is_right_rail(&self) -> bool {
        matches!(self.rail_side, RailSide::Right)
    }

    pub fn set_dock_left(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Left;
        self.notify_parent(&SettingsParentEvent::AppearanceChanged(self.appearance()), turn)
    }

    pub fn set_dock_right(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Right;
        self.notify_parent(&SettingsParentEvent::AppearanceChanged(self.appearance()), turn)
    }
}

impl Controls for Settings {
    const HOTKEYS: &'static [&'static str] = &[KeyCode::Escape.as_str()];
    const FIRST: &'static [First] = &[First::key(KeyCode::Escape)];

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if key.key_code() == Some(KeyCode::Escape) {
            self.close_settings_modal(turn)?;
        }
        Ok(())
    }
}

#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]
impl Settings {
    fn begin(config: SettingsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let mut ui = Screen::begin(target, config.viewport, turn)?;
        let is_sandbox = matches!(config.frame, Frame::Texture(_)) || !matches!(config.mode, PinMode::Live);
        if is_sandbox {
            ui.set_motion_policy(MotionPolicy::Instant);
        }

        let initial_tab = config.initial_tab;
        let initial_git_view = config.initial_git_view;
        let mut panel = Self {
            ui,
            frame: config.frame,
            mode: config.mode,
            parent: config.parent,
            services: config.services,
            theme: config.appearance.theme,
            ui_scale_percent: config.appearance.ui_scale_percent,
            rail_side: config.appearance.rail_side,
            tab: initial_tab,
            runtime_settings: config.runtime_settings,
            steering_cadence: config.steering_cadence,
            colony_prefs: config.colony_prefs,
            available_profiles: Vec::new(),
            active_branch: config.active_branch,
            active_stage: config.active_stage,
            known_branches: config.known_branches,
            stage_labels: config.stage_labels,
            viewer: ViewerSnapshot::default(),
            storage: StorageState::default(),
            daemons: DaemonsState::default(),
            audio: SettingsAudioState::default(),
            git: Ephemeral::default(),
            git_editor: Ephemeral::default(),
        };
        panel.apply_git_initial_view(initial_git_view);

        if !panel.is_sandbox() {
            panel.start_daemons_subscription(turn)?;
            panel.start_git_subscriptions(turn)?;
            panel.start_viewers_subscription(turn)?;
            panel.start_profiles_query(turn)?;
            if matches!(initial_tab, SettingsTab::Storage) {
                panel.start_storage_stats_load(turn)?;
            }
            if matches!(initial_tab, SettingsTab::Audio) {
                if let Some(audio) = panel.services.audio.target() {
                    panel.audio.watch = AudioWatchPhase::Subscribed;
                    let mut target_audio = turn.to(audio);
                    target_audio.send(&aethereal_audio::SubscribeAudioOutput)?;
                    target_audio.send(&aethereal_audio::AudioOutputCommand::RefreshDevices)?;
                }
            }
        }

        Ok(panel)
    }

    #[tell]
    fn command(&mut self, cmd: SettingsCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match cmd {
            SettingsCommand::SelectTab(tab) => {
                self.tab = tab;
                match tab {
                    SettingsTab::Storage => self.refresh_storage_stats(turn)?,
                    SettingsTab::Audio => self.open_audio_subscription(turn)?,
                    SettingsTab::Daemons => self.open_daemons_subscription(turn)?,
                    SettingsTab::Appearance
                    | SettingsTab::Agents
                    | SettingsTab::GitRemotes
                    | SettingsTab::FileViewers => {}
                }
            }
            SettingsCommand::OpenGitEditor(initial) => {
                self.tab = SettingsTab::GitRemotes;
                self.apply_git_initial_view(initial);
            }
            SettingsCommand::GrantDaemonsControl(binding) => {
                self.set_daemons_control(binding);
            }
            SettingsCommand::GrantColony(colony) => {
                self.services.colony = aethereal_bloomery_desk_ui::settings::ServiceBinding::Bound(colony);
            }
            SettingsCommand::SyncAppearance(appearance) => {
                self.theme = appearance.theme;
                self.ui_scale_percent = appearance.ui_scale_percent;
                self.rail_side = appearance.rail_side;
            }
            SettingsCommand::SyncActiveBranch(branch) => {
                self.active_branch = branch;
            }
            SettingsCommand::SyncBranches(branches) => {
                self.known_branches = branches;
            }
            SettingsCommand::SyncStageLabels(labels) => {
                self.stage_labels = labels;
            }
        }
        Ok(())
    }

    #[tell]
    fn viewer_snapshot(&mut self, snapshot: ViewerSnapshot) {
        self.on_viewer_snapshot(snapshot);
    }

    #[tell]
    fn git_view_updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_git_view_updated(&updated, turn)
    }

    #[answer]
    fn git_view_watched(
        &mut self,
        (answered, SettingsGitWatchAsk(ticket)): (Answered<ViewWatched>, SettingsGitWatchAsk),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_git_view_watched(ticket, answered, turn)
    }

    #[answer]
    fn git_view_available(
        &mut self,
        (answered, _): (Answered<ViewAvailable>, SettingsGitAwaitView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_git_view_available(answered, turn)
    }

    #[tell]
    fn git_activity(&mut self, snapshot: GitActivitySnapshot) {
        self.on_git_activity(snapshot);
    }

    #[answer]
    fn acp_profiles_listed(&mut self, (answered, _): (Answered<ProfileList>, SettingsAcpProfilesAsk)) {
        self.on_acp_profiles_listed(answered);
    }

    #[tell]
    fn daemon_event(&mut self, event: DaemonEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_daemon_event(event, turn)
    }

    #[answer]
    fn daemons_list_read(
        &mut self,
        (answered, _): (Answered<DaemonList>, DeskDaemonsList),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_daemons_list_answered(answered, turn)
    }

    #[answer]
    fn daemon_restarted(
        &mut self,
        (answered, DeskRestartingDaemon { id }): (Answered<RestartResult>, DeskRestartingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_daemon_restarted(id, answered, turn)
    }

    #[answer]
    fn daemon_stopped(
        &mut self,
        (answered, DeskStoppingDaemon { id }): (Answered<StopResult>, DeskStoppingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_daemon_stopped(id, answered, turn)
    }

    #[tell]
    fn audio_settings_snapshot(&mut self, snapshot: AudioSettingsSnapshot) {
        self.on_audio_settings_snapshot(snapshot);
    }

    #[answer]
    fn audio_prefs_written(
        &mut self,
        (answered, _): (Answered<FileWritten>, WritingAudioPrefs),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_audio_prefs_written(answered, turn)
    }

    #[answer]
    fn storage_journal_stats_read(
        &mut self,
        (answered, ctx): (Answered<StatsRead>, ReadingStorageJournalStats),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_storage_journal_stats(answered, ctx, turn)
    }

    #[answer]
    fn storage_usage_stated(
        &mut self,
        (answered, ctx): (Answered<UsageStat>, StatingStorageUsage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_storage_usage_stat(answered, ctx, turn)
    }
}

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Settings);
