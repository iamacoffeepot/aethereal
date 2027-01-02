//! Bloomery host-supplied offscreen GPU & UI verification capability provider (`Screens`) and session command
//! providers for ADR-0077 Phases B & C2.

use super::{
    BloomeryJournalModuleResolver, BloomeryJournalOverlay, BloomeryTreeOverlay, bloomery_child_journal_settings,
};
use aethereal_acp::{Acp, AcpSettings};
use aethereal_actor::{Guests, Service, Table};
use aethereal_audio::{Audio, AudioBridge, AudioConfig, AudioOutputFeedConfig, MixerConfig};
use aethereal_bloomery_acp::{AcpSessions, AcpSessionsSettings};
use aethereal_bloomery_agent::{Colony, ColonyConfig};
use aethereal_bloomery_git::{GitBridge, GitBridgeConfig};
use aethereal_bloomery_journal::{Journal, JournalSettings, OverlayVault, Vault};
use aethereal_bloomery_programs::{
    EnvironmentActorLogs, EnvironmentPinSelection, EnvironmentStageCommand, InspectFocus,
};
use aethereal_bloomery_reactor::{ReactorSettings, Reactors};
use aethereal_bloomery_stage::{
    ControlStageActor, ControlStageActorReply, SeedStageSnapshot, StageActorCommand, StageBus, StageBusConfig,
    StageControl, StageHubSnapshot, StagePlayback, Viewers, ViewersConfig,
};
use aethereal_bloomery_tree::git::remote::{GitRemote, GitRemoteConfig as RemoteActorConfig};
use aethereal_daemons::{Daemons, DaemonsSettings};
use aethereal_data::{ActorId, ActorPath, Budget, Kind, KindName, PathSegment, Plain, Str, from_bytes, text, to_bytes};
use aethereal_environments::{
    CapabilityProvider, ChildEngineBuilder, EnvironmentHost, EnvironmentHostBuilder, ProviderError,
    SessionCommandContext, SessionCommandProvider,
};
use aethereal_files::{Files, FilesConfig};
use aethereal_http::{Http, HttpSettings};
use aethereal_library::Library;
use aethereal_mcp::{Mcp, McpSettings};
use aethereal_substrate::{Clock, root_id};
use aethereal_tcp::{Tcp, TcpSettings};
use aethereal_tools::{Done, Tools, ToolsSettings};
use aethereal_ui::{
    BoardDriveReply, BoardInspectReply, BoardReply, DriveBoardScreen, InspectBoardScreen, ListScreens, PinLayer,
    PinName, PinScreen, PinnedScreen, SandboxAction, ScreenList, Screens, ScreensConfig,
};
use std::boxed::Box;
use std::sync::Arc;
use std::vec;
use std::vec::Vec;

/// Capability kind name registered for [`BloomeryScreensProvider`] (`CapabilitySpec::Custom`).
pub const BLOOMERY_SCREENS_KIND: KindName = KindName::new("bloomery.env.screens");

/// Session command pinning a UI screen onto the child `Engine`'s `Screens` root (optionally seeding child `StageBus`).
pub const BLOOMERY_SCREENS_PIN_CMD: KindName = KindName::new("bloomery.env.screens.pin");

/// Session command inspecting a pinned UI screen via `Screens::InspectBoardScreen`.
pub const BLOOMERY_SCREENS_INSPECT_CMD: KindName = KindName::new("bloomery.env.screens.inspect");

/// Session command driving a semantic/synthetic `SandboxAction` onto a pinned UI screen via `Screens::DriveBoardScreen`.
pub const BLOOMERY_SCREENS_DRIVE_CMD: KindName = KindName::new("bloomery.env.screens.drive");

/// Session command dispatching a `StagePlayback` or `StageControl` command to a stage actor on the child `StageBus`.
pub const BLOOMERY_SCREENS_CONTROL_STAGE_CMD: KindName = KindName::new("bloomery.env.screens.control_stage");

/// Session command reading recent `Warn`/`Error`/fault logs for an actor inside the child `Engine`.
pub const BLOOMERY_SCREENS_LOGS_CMD: KindName = KindName::new("bloomery.env.screens.logs");

/// Maximum encoded bytes decoded for one Bloomery session command payload.
const MAX_SESSION_CMD_BYTES: usize = 8 << 20;

/// Optional-free child `StageBus` snapshot seed passed with [`PinScreenCmd`] (Rule 7).
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.env.stage_bus_seed")]
pub enum StageBusSeed {
    /// Leave the child `StageBus` empty (default for standalone screens and `fixture-*` runs).
    #[default]
    Empty,
    /// Seed the child `StageBus` with a read-only clone of the parent's [`StageHubSnapshot`].
    Snapshot(Box<StageHubSnapshot>),
}

/// Request payload for [`BLOOMERY_SCREENS_PIN_CMD`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.screens.pin_cmd")]
pub struct PinScreenCmd {
    /// Screen actor kind exported by a module loaded into the child `Library`.
    pub kind: KindName,
    /// Pin name assigned to the screen (e.g. `fixture-review`, `isolated-desk`).
    pub name: PinName,
    /// Logical UI scale factor (`<= 0.0` keeps `1.0`).
    pub scale: f32,
    /// Optional read-only `StageHubSnapshot` to seed into the child `StageBus` before pinning.
    pub stage_snapshot: StageBusSeed,
}

/// Request payload for [`BLOOMERY_SCREENS_INSPECT_CMD`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.screens.inspect_cmd")]
pub struct InspectScreenCmd {
    /// Pin name of the screen to inspect on child `Screens` (`Default` inspects the single pinned screen).
    pub name: EnvironmentPinSelection,
    /// Whole screen or canonical `KeyPath` subtree scope.
    pub focus: InspectFocus,
    /// Whether to include non-interactive nodes.
    pub include_non_interactive: bool,
}

/// Request payload for [`BLOOMERY_SCREENS_DRIVE_CMD`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env.screens.drive_cmd")]
pub struct DriveScreenCmd {
    /// Pin name of the screen to drive on child `Screens` (`Default` drives the single pinned screen).
    pub name: EnvironmentPinSelection,
    /// Semantic or synthetic `SandboxAction` to apply.
    pub action: SandboxAction,
}

/// Request payload for [`BLOOMERY_SCREENS_CONTROL_STAGE_CMD`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.screens.control_stage_cmd")]
pub struct ControlStageCmd {
    /// Exact actor path of the target stage actor inside the child environment.
    pub actor: ActorPath,
    /// Stage playback or action command.
    pub command: EnvironmentStageCommand,
}

/// Request payload for [`BLOOMERY_SCREENS_LOGS_CMD`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.screens.logs_cmd")]
pub struct ReadLogsCmd {
    /// Exact actor path inside the child environment.
    pub actor: ActorPath,
    /// Maximum lines to return (`0` defaults to 20).
    pub most: u32,
}

/// [`CapabilityProvider`] that installs Bloomery's dynamic [`Screens`] board root (in `PinMode::Offscreen`) and an
/// isolated child [`StageBus`] onto a GPU child `Engine`'s virtual offscreen window so compiled WASM scenarios and
/// host commands can pin, drive, inspect, and capture real UI screens in full isolation (ADR-0059, ADR-0077).
pub struct BloomeryScreensProvider;

impl CapabilityProvider for BloomeryScreensProvider {
    fn kind(&self) -> KindName {
        BLOOMERY_SCREENS_KIND
    }

    fn drawn_roots(&self) -> Vec<ActorId> {
        vec![root_id(&PathSegment::new(Screens::<()>::NAME, &()))]
    }

    fn install(&self, _config: &[u8], builder: &mut ChildEngineBuilder<'_>) -> Result<(), ProviderError> {
        let Some(window) = builder.primary_window() else {
            return Err(ProviderError::Failed(text!(
                "capability `{BLOOMERY_SCREENS_KIND}` requires `CapabilitySpec::Render`"
            )));
        };

        let library_path = ActorPath::from_root(&PathSegment::new(Library::NAME, &()));
        if Table::resolve(builder.engine_mut().table(), &library_path).is_none() {
            return Err(ProviderError::Failed(text!(
                "capability `{BLOOMERY_SCREENS_KIND}` requires `CapabilitySpec::Library`"
            )));
        }

        let journal_path = ActorPath::from_root(&PathSegment::new(Journal::NAME, &()));
        if Table::resolve(builder.engine_mut().table(), &journal_path).is_none() {
            let empty_vault: Arc<dyn Vault> = Arc::new(OverlayVault::empty());
            builder.add_service(Service::<dyn Vault>::of(empty_vault));
            builder
                .add_root::<Journal>(&(), bloomery_child_journal_settings().config())
                .map_err(|refused| ProviderError::Failed(text!("could not start child Journal root: {refused:?}")))?;
        }

        let reactors_cfg = ReactorSettings::default()
            .config()
            .map_err(|unfit| ProviderError::Failed(text!("invalid default child ReactorSettings: {unfit:?}")))?;
        builder
            .add_root::<Reactors>(&(), reactors_cfg)
            .map_err(|refused| ProviderError::Failed(text!("could not start child Reactors root: {refused:?}")))?;
        builder
            .add_root::<Tools>(&(), ToolsSettings::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child Tools root: {refused:?}")))?;
        builder
            .add_root::<Acp>(&(), AcpSettings::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child Acp root: {refused:?}")))?;
        builder
            .add_root::<Mcp>(&(), McpSettings::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child Mcp root: {refused:?}")))?;
        builder
            .add_root::<AcpSessions>(&(), AcpSessionsSettings::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child AcpSessions root: {refused:?}")))?;
        let tcp_cfg = TcpSettings::default()
            .config()
            .map_err(|why| ProviderError::Failed(text!("invalid default child TcpSettings: {why}")))?;
        builder
            .add_root::<Tcp>(&(), tcp_cfg)
            .map_err(|refused| ProviderError::Failed(text!("could not start child Tcp root: {refused:?}")))?;
        builder
            .add_root::<Http>(&(), HttpSettings::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child Http root: {refused:?}")))?;
        builder
            .add_root::<GitRemote>(&(), RemoteActorConfig::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child GitRemote root: {refused:?}")))?;
        builder
            .add_root::<Daemons>(&(), DaemonsSettings::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child Daemons root: {refused:?}")))?;
        let (audio_bridge, _audio_sink) = AudioBridge::pair(MixerConfig::default());
        let audio_sample_rate = audio_bridge.sample_rate_hertz();
        let audio_bridge = builder.hand(audio_bridge);
        builder
            .add_root::<Audio>(
                &(),
                AudioConfig {
                    bridge: audio_bridge,
                    sample_rate_hertz: audio_sample_rate,
                    output_feed: AudioOutputFeedConfig::Detached,
                },
            )
            .map_err(|refused| ProviderError::Failed(text!("could not start child Audio root: {refused:?}")))?;
        builder
            .add_root::<StageBus>(&(), StageBusConfig)
            .map_err(|refused| ProviderError::Failed(text!("could not start child StageBus root: {refused:?}")))?;
        builder
            .add_root::<GitBridge>(&(), GitBridgeConfig)
            .map_err(|refused| ProviderError::Failed(text!("could not start child GitBridge root: {refused:?}")))?;
        builder
            .add_root::<Colony>(&(), ColonyConfig)
            .map_err(|refused| ProviderError::Failed(text!("could not start child Colony root: {refused:?}")))?;
        let files_path = ActorPath::from_root(&PathSegment::new(Files::NAME, &()));
        if Table::resolve(builder.engine_mut().table(), &files_path).is_none() {
            builder
                .add_root::<Files>(&(), FilesConfig::default())
                .map_err(|refused| ProviderError::Failed(text!("could not start child Files root: {refused:?}")))?;
        }
        builder
            .add_root::<Screens<()>>(&(), ScreensConfig::offscreen(window))
            .map_err(|refused| ProviderError::Failed(text!("could not start child Screens root: {refused:?}")))?;
        builder
            .add_root::<Viewers<()>>(&(), ViewersConfig::default())
            .map_err(|refused| ProviderError::Failed(text!("could not start child Viewers root: {refused:?}")))?;

        Ok(())
    }
}

struct BloomeryScreensPinCommand;

impl SessionCommandProvider for BloomeryScreensPinCommand {
    fn kind(&self) -> KindName {
        BLOOMERY_SCREENS_PIN_CMD
    }

    fn execute(&self, payload: &[u8], cx: &mut SessionCommandContext<'_>) -> Result<Vec<u8>, Str> {
        let cmd: PinScreenCmd = from_bytes(payload, &mut Budget::new(MAX_SESSION_CMD_BYTES))
            .map_err(|err| text!("invalid PinScreenCmd payload: {err:?}"))?;

        if cmd.scale.is_finite() && cmd.scale > 0.0 && (cmd.scale - 1.0).abs() > f32::EPSILON {
            cx.set_scale(f64::from(cmd.scale))?;
        }

        if let StageBusSeed::Snapshot(snapshot) = cmd.stage_snapshot {
            cx.tell_root::<StageBus, _>(&SeedStageSnapshot(*snapshot))?;
        }

        let pin = PinScreen { name: cmd.name, kind: cmd.kind, layer: Some(PinLayer::Board), at: None };
        let reply: BoardReply = cx.ask_root::<Screens<()>, _, _>(&pin)?;
        let pinned: PinnedScreen = match reply {
            BoardReply::Pinned(pinned) => pinned,
            BoardReply::Refused(why) => return Err(why),
            BoardReply::Done => return Err(Str::from_static("child Screens answered PinScreen with Done")),
        };

        // Settle initial startup mail (such as Desk reading child StageBus snapshot) and paint initial frames.
        cx.step_frames(8);

        to_bytes(&pinned).map_err(|err| text!("could not encode PinnedScreen reply: {err:?}"))
    }
}

struct BloomeryScreensInspectCommand;

impl SessionCommandProvider for BloomeryScreensInspectCommand {
    fn kind(&self) -> KindName {
        BLOOMERY_SCREENS_INSPECT_CMD
    }

    fn execute(&self, payload: &[u8], cx: &mut SessionCommandContext<'_>) -> Result<Vec<u8>, Str> {
        let cmd: InspectScreenCmd = from_bytes(payload, &mut Budget::new(MAX_SESSION_CMD_BYTES))
            .map_err(|err| text!("invalid InspectScreenCmd payload: {err:?}"))?;

        let focus_path = match cmd.focus {
            InspectFocus::WholeScreen => None,
            InspectFocus::Path(path) => Some(path),
        };
        let name = resolve_child_pin_name(cmd.name, cx)?;
        let req = InspectBoardScreen { name, focus_path, include_non_interactive: Some(cmd.include_non_interactive) };
        let reply: BoardInspectReply = cx.ask_root::<Screens<()>, _, _>(&req)?;
        let inspected = match reply {
            BoardInspectReply::Inspected(snapshot) => snapshot,
            BoardInspectReply::Refused(why) => return Err(why),
        };

        to_bytes(&inspected).map_err(|err| text!("could not encode ScreenInspected reply: {err:?}"))
    }
}

struct BloomeryScreensDriveCommand;

impl SessionCommandProvider for BloomeryScreensDriveCommand {
    fn kind(&self) -> KindName {
        BLOOMERY_SCREENS_DRIVE_CMD
    }

    fn execute(&self, payload: &[u8], cx: &mut SessionCommandContext<'_>) -> Result<Vec<u8>, Str> {
        let cmd: DriveScreenCmd = from_bytes(payload, &mut Budget::new(MAX_SESSION_CMD_BYTES))
            .map_err(|err| text!("invalid DriveScreenCmd payload: {err:?}"))?;

        let name = resolve_child_pin_name(cmd.name, cx)?;
        let req = DriveBoardScreen { name, action: cmd.action };
        let reply: BoardDriveReply = cx.ask_root::<Screens<()>, _, _>(&req)?;
        let applied = match reply {
            BoardDriveReply::Applied(applied) => applied,
            BoardDriveReply::Refused(why) => return Err(why),
        };

        // Advance two render cycles so UI reactions and redraws take effect before any subsequent inspect or capture.
        cx.step_frames(2);

        to_bytes(&applied).map_err(|err| text!("could not encode SandboxInputApplied reply: {err:?}"))
    }
}

struct BloomeryScreensControlStageCommand;

impl SessionCommandProvider for BloomeryScreensControlStageCommand {
    fn kind(&self) -> KindName {
        BLOOMERY_SCREENS_CONTROL_STAGE_CMD
    }

    fn execute(&self, payload: &[u8], cx: &mut SessionCommandContext<'_>) -> Result<Vec<u8>, Str> {
        let cmd: ControlStageCmd = from_bytes(payload, &mut Budget::new(MAX_SESSION_CMD_BYTES))
            .map_err(|err| text!("invalid ControlStageCmd payload: {err:?}"))?;

        let stage_cmd = match cmd.command {
            EnvironmentStageCommand::StepFrames(count) => StageActorCommand::Playback(StagePlayback::StepFrames(count)),
            EnvironmentStageCommand::TriggerAction(action) => {
                StageActorCommand::Control(StageControl::TriggerAction(action))
            }
        };
        let reply: ControlStageActorReply =
            cx.ask_root::<StageBus, _, _>(&ControlStageActor { actor: cmd.actor, command: stage_cmd })?;
        match reply {
            ControlStageActorReply::Delivered => {
                cx.step_frames(2);
                to_bytes(&Done {}).map_err(|err| text!("could not encode Done reply: {err:?}"))
            }
            ControlStageActorReply::NotSubscribed(why) | ControlStageActorReply::Unsupported(why) => Err(why),
        }
    }
}

struct BloomeryScreensLogsCommand;

impl SessionCommandProvider for BloomeryScreensLogsCommand {
    fn kind(&self) -> KindName {
        BLOOMERY_SCREENS_LOGS_CMD
    }

    fn execute(&self, payload: &[u8], cx: &mut SessionCommandContext<'_>) -> Result<Vec<u8>, Str> {
        let cmd: ReadLogsCmd = from_bytes(payload, &mut Budget::new(MAX_SESSION_CMD_BYTES))
            .map_err(|err| text!("invalid ReadLogsCmd payload: {err:?}"))?;

        let most = if cmd.most == 0 {
            20
        } else {
            usize::try_from(cmd.most).unwrap_or(20)
        };
        let lines = cx.actor_warn_error_logs(&cmd.actor, most);
        to_bytes(&EnvironmentActorLogs { lines })
            .map_err(|err| text!("could not encode EnvironmentActorLogs reply: {err:?}"))
    }
}

/// Registers Bloomery's `Screens` and `StageBus` session command providers onto `builder`.
#[must_use]
pub fn register_bloomery_screen_commands(builder: EnvironmentHostBuilder) -> EnvironmentHostBuilder {
    builder
        .register_session_command(Arc::new(BloomeryScreensPinCommand))
        .register_session_command(Arc::new(BloomeryScreensInspectCommand))
        .register_session_command(Arc::new(BloomeryScreensDriveCommand))
        .register_session_command(Arc::new(BloomeryScreensControlStageCommand))
        .register_session_command(Arc::new(BloomeryScreensLogsCommand))
}

/// Builds a Bloomery [`EnvironmentHost`] combining all CPU providers (`Files`, `Library`, `Daemons`, `AudioSilent`,
/// [`BloomeryTreeOverlay`], [`BloomeryJournalOverlay`]) with shared-GPU offscreen `Render`,
/// [`BloomeryScreensProvider`], and Bloomery's screen session commands for isolated UI verification parity
/// (ADR-0077 Phases B & C2).
#[must_use]
pub fn bloomery_gpu_environment_host(
    guests: Arc<dyn Guests>,
    clock: Arc<dyn Clock + Send + Sync>,
    parent_vault: Arc<dyn Vault>,
    journal_settings: JournalSettings,
    device: wgpu::Device,
    queue: wgpu::Queue,
) -> EnvironmentHost {
    let builder = EnvironmentHost::builder()
        .with_guests(guests)
        .with_clock(clock)
        .with_shared_gpu(device, queue)
        .with_module_resolver(Arc::new(BloomeryJournalModuleResolver::new(Arc::clone(&parent_vault))))
        .register_host_mount(Arc::new(BloomeryTreeOverlay::new(Arc::clone(&parent_vault))))
        .register_capability(Arc::new(BloomeryJournalOverlay::new(parent_vault, journal_settings)))
        .register_capability(Arc::new(BloomeryScreensProvider));

    register_bloomery_screen_commands(builder).build()
}

fn resolve_child_pin_name(
    selection: EnvironmentPinSelection,
    cx: &mut SessionCommandContext<'_>,
) -> Result<PinName, Str> {
    if let EnvironmentPinSelection::Named(name) = selection {
        return Ok(name);
    }
    let list: ScreenList = cx.ask_root::<Screens<()>, _, _>(&ListScreens)?;
    list.screens
        .into_iter()
        .next()
        .map(|pinned| pinned.name)
        .ok_or_else(|| Str::from_static("child environment has no pinned UI screen"))
}
