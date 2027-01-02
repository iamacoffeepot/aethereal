//! Shared child-actor contract between `Desk` and the standalone `Settings` guest (`guests/settings`), plus
//! audio preference JSON serialization and shared appearance/agent preference types.

use crate::styles::WorkbenchTheme;
use aethereal_acp::AcpProfiles;
use aethereal_actor::{ProtocolRef, protocol};
use aethereal_audio::{
    AudioDeviceSelection, AudioOutputCommand, SubscribeAudioOutput, UnsubscribeAudioOutput, sanitize_master_gain,
};
use aethereal_bloomery_agent::ColonyControl;
use aethereal_bloomery_git::{GitAction, SubscribeGitActivity, UnsubscribeGitActivity};
use aethereal_bloomery_journal::{ReadStats, StatsRead, Symbol};
use aethereal_bloomery_reactor::{
    AwaitView, QueryView, UnwatchView, ViewAvailable, ViewQueried, ViewWatched, WatchView,
};
use aethereal_bloomery_stage::{
    ProjectId, ReviewAction, StageAgentRuntimeSettings, StageBusCommand, StageId, SteeringCadence, SubscribeViewers,
    UnsubscribeViewers, ViewerAction,
};
use aethereal_daemons::{DaemonsControl, DaemonsQuery};
use aethereal_data::{
    Bound, Budget, KindName, Plain, Schema as _, SchemaNodes, Str, from_bytes, from_json, to_bytes, to_json_pretty,
};
use aethereal_files::{FileRead, FileWritten, ReadFile, StatUsage, UsageStat, WriteFile};
use aethereal_render::frame::Frame;
use aethereal_ui::{PinMode, Resize, Unfocus, Viewport};
use core::fmt;
use core::str;

/// Actor kind name of the standalone `Settings` child UI panel guest.
pub const SETTINGS_KIND_NAME: &str = "bloomery.settings";

/// Typed [`KindName`] of the standalone `Settings` child UI panel guest.
#[must_use]
pub fn settings_kind() -> KindName {
    KindName::new(SETTINGS_KIND_NAME)
}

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

/// Formats an ACP profile slug into its friendly Studio display label (`agy` -> `Antigravity`, `claude` -> `Claude`).
#[must_use]
pub fn provider_display_name(profile: &str) -> Str {
    let trimmed = profile.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "" | "agy" | "antigravity" => Str::from_static("Antigravity"),
        "claude" => Str::from_static("Claude"),
        "codex" => Str::from_static("Codex"),
        "gemini" => Str::from_static("Gemini"),
        _ => {
            let mut chars = trimmed.chars();
            let Some(first) = chars.next() else {
                return Str::from_static("Antigravity");
            };
            let mut titled = String::with_capacity(trimmed.len());
            for upper in first.to_uppercase() {
                titled.push(upper);
            }
            titled.push_str(chars.as_str());
            Str::from_owned(titled)
        }
    }
}

/// Which horizontal edge anchors the Studio Dock (and Play-mode edge pull-tab).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.rail_side")]
pub enum RailSide {
    /// Studio Dock anchored along the right edge (default).
    #[default]
    Right,
    /// Studio Dock anchored along the left edge.
    Left,
}

/// Active navigation tab inside the centered Studio Settings modal.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.settings_tab")]
pub enum SettingsTab {
    #[default]
    Appearance,
    Agents,
    GitRemotes,
    FileViewers,
    Daemons,
    Audio,
    Storage,
}

/// Capability-gated binding to [`DaemonsControl`] granted directly by the host chassis.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.daemons_control_binding")]
pub enum DaemonsControlBinding {
    /// Host has not granted `ProtocolRef<DaemonsControl>` (for example in sandboxed or read-only sessions).
    #[default]
    ReadOnly,
    /// Host granted the unforgeable `ProtocolRef<DaemonsControl>` token pointing to `Daemons`'s private controller.
    Control(ProtocolRef<DaemonsControl>),
}

impl DaemonsControlBinding {
    /// Whether this binding holds live daemon control authority.
    #[must_use]
    pub const fn has_control(&self) -> bool {
        matches!(self, Self::Control(_))
    }

    /// Returns the granted `ProtocolRef<DaemonsControl>` when present.
    #[must_use]
    pub const fn control(&self) -> Option<ProtocolRef<DaemonsControl>> {
        self.protocol_ref()
    }

    /// Returns the granted `ProtocolRef<DaemonsControl>` when present.
    #[must_use]
    pub const fn protocol_ref(&self) -> Option<ProtocolRef<DaemonsControl>> {
        match self {
            Self::ReadOnly => None,
            Self::Control(control) => Some(*control),
        }
    }
}

/// Host-to-screen capability handoff granting unforgeable [`DaemonsControl`] authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.grant_daemons_control")]
pub struct GrantDaemonsControl {
    pub control: ProtocolRef<DaemonsControl>,
}

/// Direct capability binding to an upstream service protocol, avoiding `Option<ProtocolRef<P>>` in durable state.
#[derive(Bound)]
pub enum ServiceBinding<P> {
    /// Service is unavailable (for example in sandbox mode or minimal panel tests).
    Unbound,
    /// Direct unforgeable capability reference to the live or mock service actor.
    Bound(ProtocolRef<P>),
}

impl<P> fmt::Debug for ServiceBinding<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unbound => f.write_str("Unbound"),
            Self::Bound(bound) => f.debug_tuple("Bound").field(bound).finish(),
        }
    }
}

impl<P> PartialEq for ServiceBinding<P> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Unbound, Self::Unbound) => true,
            (Self::Bound(a), Self::Bound(b)) => a == b,
            _ => false,
        }
    }
}

impl<P> Eq for ServiceBinding<P> {}

#[allow(clippy::derivable_impls, reason = "protocol marker P is not Default")]
impl<P> Default for ServiceBinding<P> {
    fn default() -> Self {
        Self::Unbound
    }
}

impl<P> Clone for ServiceBinding<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for ServiceBinding<P> {}

impl<P> ServiceBinding<P> {
    /// Creates a binding from a lookup result.
    #[must_use]
    pub const fn from_option(target: Option<ProtocolRef<P>>) -> Self {
        match target {
            Some(bound) => Self::Bound(bound),
            None => Self::Unbound,
        }
    }

    /// Returns the live capability reference when bound.
    #[must_use]
    pub const fn target(self) -> Option<ProtocolRef<P>> {
        match self {
            Self::Unbound => None,
            Self::Bound(bound) => Some(bound),
        }
    }
}

/// Direct protocol for [`Audio`](aethereal_audio::Audio) operations used by `Settings`.
#[protocol(SubscribeAudioOutput, UnsubscribeAudioOutput, AudioOutputCommand)]
pub struct SettingsAudioService;

/// Direct protocol for [`Files`](aethereal_files::Files) operations used by `Settings`.
#[protocol(
    StatUsage(answers = UsageStat),
    ReadFile(answers = FileRead),
    WriteFile(answers = FileWritten),
)]
pub struct SettingsFilesService;

/// Direct protocol for [`Journal`](aethereal_bloomery_journal::Journal) stats used by `Settings`.
#[protocol(ReadStats(answers = StatsRead))]
pub struct SettingsJournalService;

/// Direct protocol for [`Reactors`](aethereal_bloomery_reactor::Reactors) views used by `Settings`.
#[protocol(
    WatchView(answers = ViewWatched),
    UnwatchView,
    AwaitView(answers = ViewAvailable),
    QueryView(answers = ViewQueried),
)]
pub struct SettingsReactorsService;

/// Direct protocol for [`GitBridge`](aethereal_bloomery_git::GitBridge) operations used by `Settings`.
#[protocol(SubscribeGitActivity, UnsubscribeGitActivity, GitAction)]
pub struct SettingsGitService;

/// Direct protocol for [`Viewers`](aethereal_bloomery_stage::Viewers) operations used by `Settings`.
#[protocol(SubscribeViewers, UnsubscribeViewers, ViewerAction)]
pub struct SettingsViewersService;

/// Direct protocol for [`ReviewQueue`](aethereal_bloomery_stage::ReviewQueue) actions used by `Settings`.
#[protocol(ReviewAction)]
pub struct SettingsReviewService;

/// Direct protocol for [`StageBus`](aethereal_bloomery_stage::StageBus) commands used by `Settings`.
#[protocol(StageBusCommand)]
pub struct SettingsStageBusService;

/// Direct capability references handed to `Settings` at spawn time (zero relay actors).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.settings.services")]
pub struct SettingsServices {
    pub audio: ServiceBinding<SettingsAudioService>,
    pub daemons_query: ServiceBinding<DaemonsQuery>,
    pub daemons_control: DaemonsControlBinding,
    pub files: ServiceBinding<SettingsFilesService>,
    pub journal: ServiceBinding<SettingsJournalService>,
    pub acp_profiles: ServiceBinding<AcpProfiles>,
    pub reactors: ServiceBinding<SettingsReactorsService>,
    pub git_bridge: ServiceBinding<SettingsGitService>,
    pub viewers: ServiceBinding<SettingsViewersService>,
    pub review_queue: ServiceBinding<SettingsReviewService>,
    pub stage_bus: ServiceBinding<SettingsStageBusService>,
    pub colony: ServiceBinding<ColonyControl>,
}

/// Appearance preferences synchronized between `Desk` and `Settings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.appearance")]
pub struct SettingsAppearance {
    pub theme: WorkbenchTheme,
    pub ui_scale_percent: u16,
    pub rail_side: RailSide,
}

impl Default for SettingsAppearance {
    fn default() -> Self {
        Self { theme: WorkbenchTheme::default(), ui_scale_percent: 100, rail_side: RailSide::default() }
    }
}

/// Ephemeral auto-archive countdown policy in `Settings -> Agents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.settings.ephemeral_archive")]
pub enum SettingsEphemeralArchive {
    Minutes5,
    #[default]
    Minutes15,
    Hour1,
    Manual,
}

/// Per-`(provider, model)` auto-compaction threshold percentage in `Settings -> Agents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.settings.compaction")]
pub enum SettingsCompaction {
    Off,
    Percent60,
    #[default]
    Percent75,
    Percent85,
}

impl SettingsCompaction {
    /// Cycles to the next compaction threshold choice.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Percent60,
            Self::Percent60 => Self::Percent75,
            Self::Percent75 => Self::Percent85,
            Self::Percent85 => Self::Off,
        }
    }

    /// Human-readable label shown inside the compaction policy chip.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Percent60 => "60%",
            Self::Percent75 => "75%",
            Self::Percent85 => "85%",
        }
    }
}

/// Per-`(provider, model)` prompt-cache idle TTL in `Settings -> Agents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.settings.idle_cache_ttl")]
pub enum SettingsIdleCacheTtl {
    Minutes5,
    #[default]
    Minutes15,
    Hour1,
}

impl SettingsIdleCacheTtl {
    /// Cycles to the next idle cache TTL choice.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Minutes5 => Self::Minutes15,
            Self::Minutes15 => Self::Hour1,
            Self::Hour1 => Self::Minutes5,
        }
    }

    /// Human-readable label shown inside the cache TTL chip.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Minutes5 => "5m",
            Self::Minutes15 => "15m",
            Self::Hour1 => "1h",
        }
    }
}

/// One per-`(provider, model)` compaction and cache-TTL rule in `Settings -> Agents`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.model_ttl_rule")]
pub struct SettingsModelTtlRule {
    pub id: u64,
    pub provider: Str,
    pub model: Str,
    pub compaction: SettingsCompaction,
    pub idle_cache_ttl: SettingsIdleCacheTtl,
}

/// Colony workbench settings mirrored between `Desk` and `Settings -> Agents`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.colony_prefs")]
pub struct SettingsColonyPrefs {
    pub ephemeral_auto_archive: SettingsEphemeralArchive,
    pub model_ttl_rules: Vec<SettingsModelTtlRule>,
    pub max_depth: u8,
    pub autonomous_turn_cap: u32,
}

impl Default for SettingsColonyPrefs {
    fn default() -> Self {
        Self {
            ephemeral_auto_archive: SettingsEphemeralArchive::Minutes15,
            model_ttl_rules: vec![
                SettingsModelTtlRule {
                    id: 1,
                    provider: Str::from_static("claude"),
                    model: Str::from_static("claude-sonnet"),
                    compaction: SettingsCompaction::Percent75,
                    idle_cache_ttl: SettingsIdleCacheTtl::Minutes5,
                },
                SettingsModelTtlRule {
                    id: 2,
                    provider: Str::from_static("gemini"),
                    model: Str::from_static("gemini-pro"),
                    compaction: SettingsCompaction::Percent85,
                    idle_cache_ttl: SettingsIdleCacheTtl::Minutes15,
                },
            ],
            max_depth: 4,
            autonomous_turn_cap: 16,
        }
    }
}

/// Initial Git Remotes subview state when `Settings` opens from the titlebar or Files toolbar.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.git_initial_view")]
pub enum SettingsGitInitialView {
    #[default]
    List,
    OpenForHead(Symbol),
    AddDefault,
}

/// Stage title hint used to display human-readable project names in `Settings -> Git Remotes`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.stage_label")]
pub struct SettingsStageLabel {
    pub project: ProjectId,
    pub title: Str,
}

/// Notifications sent directly from the `Settings` child actor back to its parent (`Desk` or test host).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.parent_event")]
pub enum SettingsParentEvent {
    CloseRequested,
    AppearanceChanged(SettingsAppearance),
    RuntimeSettingsChanged(StageAgentRuntimeSettings),
    SteeringCadenceChanged(SteeringCadence),
    ColonyPrefsChanged(SettingsColonyPrefs),
}

/// Protocol implemented by the parent hosting `Settings` (`Desk` or an isolated panel test host).
#[protocol(SettingsParentEvent)]
pub struct SettingsParent;

/// Live updates sent from `Desk` into an already-open `Settings` child actor.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.settings.command")]
pub enum SettingsCommand {
    SelectTab(SettingsTab),
    OpenGitEditor(SettingsGitInitialView),
    GrantDaemonsControl(DaemonsControlBinding),
    GrantColony(ProtocolRef<ColonyControl>),
    SyncAppearance(SettingsAppearance),
    SyncActiveBranch(Str),
    SyncBranches(Vec<Symbol>),
    SyncStageLabels(Vec<SettingsStageLabel>),
}

/// Protocol conformed to by the standalone `Settings` child UI panel actor (`Called::named`).
#[protocol(Resize, Unfocus, SettingsCommand)]
pub struct SettingsPanel;

/// Spawn configuration handed by `Desk` (or an isolated panel harness) when launching `Settings`.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.settings.config")]
pub struct SettingsConfig {
    pub frame: Frame,
    pub viewport: Viewport,
    pub mode: PinMode,
    pub parent: ProtocolRef<SettingsParent>,
    pub services: SettingsServices,
    pub initial_tab: SettingsTab,
    pub initial_git_view: SettingsGitInitialView,
    pub appearance: SettingsAppearance,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub steering_cadence: SteeringCadence,
    pub colony_prefs: SettingsColonyPrefs,
    pub active_branch: Str,
    pub active_stage: StageId,
    pub known_branches: Vec<Symbol>,
    pub stage_labels: Vec<SettingsStageLabel>,
}
