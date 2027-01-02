//! Isolated native CPU tests for [`ColonyPanel`]: direct `ColonyControl` subscription & action dispatch,
//! `AgentDetail` timeline rendering, filter/search interaction, outbound `ColonyPanelEvent` callbacks, and
//! 4-theme clean layout audits.

use crate::{ColonyPanel, ColonyPanelNode};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Ended, Fault, Prepare, ProtocolRef, Render, Services, Speaks, Subscribers, Tick,
    Turn, actor,
};
use aethereal_bloomery_agent::{
    AgentControl, AgentId, AgentLifetime, AgentStatus, ColonyAction, ColonyAgent, ColonyArchiveCountdown,
    ColonyBinding, ColonyCodeOverride, ColonyControl, ColonyHearing, ColonyKnownGoodWasm, ColonyParent,
    ColonySelectedAgent, ColonySnapshot, ColonyTool, DEFAULT_AGENT_KIND_NAME, HeadRef, ProjectId, ReadColonySnapshot,
    StageId, SubscribeColony, UnsubscribeColony, colony_agent_path,
};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Journal, JournalSettings, Seq, Vault};
use aethereal_bloomery_llm::{AgentProfileName, SessionId, ToolCallInput, ToolName, TurnStopReason};
use aethereal_bloomery_reactor::{ReactorSettings, Reactors};
use aethereal_bloomery_stage::{ColonyPanelCommand, ColonyPanelConfig, ColonyPanelEvent, PanelTheme};
use aethereal_bloomery_views::{
    AgentConfig, AgentDetail, AgentModelChoice, AgentPhase, AgentRole, AgentRosterState, AgentScope, AgentSummary,
    AgentThoughtLevel, AgentTimelineItem,
};
use aethereal_data::{ActorPath, Bound, KindName, Plain, Str};
use aethereal_math::Vec2;
use aethereal_render::Renderer;
use aethereal_render::frame::Frame;
use aethereal_render::harness::{begin_on, gpu};
use aethereal_render::shape::ColourFormat;
use aethereal_render::surface::WindowFormat;
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_ui::{
    ItemKey, KeyPath, PinConfig, PinMode, PinName, SandboxAction, SandboxInput, SandboxInputApplied, Segment, Viewport,
    assert_screen_clean,
};
use aethereal_window::harness::open_one;
use aethereal_window::{InitialWindows, Surface as WinSurface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;
use std::sync::Arc;

const WIDTH: u32 = 1040;
const HEIGHT: u32 = 720;

desk!(
    struct PanelBench(BenchKept);
);

#[derive(Default)]
struct BenchKept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<PanelBench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, PanelBench, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let (windows, window, hosting) = open_one(cx, WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 })?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));
        Ok((windows,))
    }
}

impl Bootstrap<PanelBench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, PanelBench, Self>,
    ) -> Result<(), Unbuilt> {
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let ends = begin_on(cx, gpu::noop(), drawn)?;
        cx.host().ends.push(Box::new(ends));
        Ok(())
    }
}

impl Bootstrap<PanelBench> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, PanelBench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl Bootstrap<PanelBench> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, PanelBench, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), config)?;
        Ok(())
    }
}

/// Mock host `ColonyControl` actor verifying direct `SubscribeColony` and `ColonyAction` delivery from `ColonyPanel`.
#[derive(Default, Bound)]
#[kind(name = "bloomery.colony_panel.test.mock_colony")]
struct MockColony {
    subscribers: Subscribers<ColonyHearing>,
    snapshot: ColonySnapshot,
    actions: Vec<ColonyAction>,
}

#[derive(Debug, Clone, Copy, Default, Plain)]
#[kind(name = "bloomery.colony_panel.test.mock_colony_cfg")]
struct MockColonyCfg;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony_panel.test.push_snapshot")]
struct PushSnapshot(ColonySnapshot);

impl Bootstrap<PanelBench> for MockColony {
    const SECTION: &'static str = "mock_colony";
    type Settings = ();
    type Needs = ();
    type Provides = (ProtocolRef<ColonyControl>,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, PanelBench, Self>,
    ) -> Result<(ProtocolRef<ColonyControl>,), Unbuilt> {
        let actor = cx.begin(&(), MockColonyCfg)?;
        Ok((actor.protocol(),))
    }
}

#[actor]
impl MockColony {
    fn begin(_: MockColonyCfg) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn subscribe(&mut self, _: SubscribeColony, turn: &mut Turn<'_, Self, Speaks<ColonyHearing>>) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.subscribers.subscribe(turn, who);
        turn.to(who).send(&self.snapshot)?;
        Ok(())
    }

    #[tell]
    fn unsubscribe(&mut self, _: UnsubscribeColony, turn: &mut Turn<'_, Self>) {
        self.subscribers.unsubscribe(turn.sender());
    }

    #[request]
    fn read_snapshot(&mut self, _: ReadColonySnapshot) -> Result<ColonySnapshot, Fault> {
        Ok(self.snapshot.clone())
    }

    #[tell]
    fn action(&mut self, action: ColonyAction) {
        self.actions.push(action);
    }

    #[tell]
    fn push(&mut self, PushSnapshot(snapshot): PushSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.snapshot = snapshot;
        if !self.subscribers.references().is_empty() {
            turn.to(&self.subscribers).send(&self.snapshot)?;
        }
        Ok(())
    }

    #[ended]
    fn subscriber_ended(&mut self, ended: Ended) {
        self.subscribers.ended(&ended);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony_panel.test.host_err")]
struct HostErr(Str);

#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.colony_panel.test.host_cfg")]
struct HostCfg {
    window: WindowId,
    colony: ProtocolRef<ColonyControl>,
}

#[derive(Bound)]
#[kind(name = "bloomery.colony_panel.test.host")]
struct PanelHost {
    panel: ActorRef<ColonyPanel>,
    events: Vec<ColonyPanelEvent>,
}

impl Bootstrap<PanelBench> for PanelHost {
    const SECTION: &'static str = "panel_host";
    type Settings = ();
    type Needs = (InitialWindows, ProtocolRef<ColonyControl>);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows, colony): Self::Needs,
        cx: &mut Bootstrapping<'_, PanelBench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), HostCfg { window: windows.first().id(), colony })?;
        Ok(())
    }
}

#[actor(spawns(ColonyPanel))]
impl PanelHost {
    fn begin(cfg: HostCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let config = ColonyPanelConfig {
            pin: PinConfig {
                name: PinName::new("colony-panel-test"),
                frame: Frame::Main(cfg.window),
                viewport,
                mode: PinMode::Live,
            },
            theme: PanelTheme::Sumi,
            selected_agent: ColonySelectedAgent::Selected(AgentId::new(2)),
            colony: ColonyBinding::Bound(cfg.colony),
            host: turn.me().protocol(),
        };
        let panel = turn.spawn::<ColonyPanel>(&1_u64, config).map_err(|_| Fault::bare::<HostErr>())?;
        Ok(Self { panel, events: Vec::new() })
    }

    #[tell]
    fn on_panel_event(&mut self, event: ColonyPanelEvent) {
        self.events.push(event);
    }
}

type BootedColony = (Harness<PanelBench>, ActorRef<MockColony>, ActorRef<PanelHost>, ActorRef<ColonyPanel>);

fn boot() -> Result<BootedColony, Unheard> {
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 26, ..Default::default() };
    let built = PanelBench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Journal>()
        .root::<Reactors>()
        .root::<MockColony>()
        .root::<PanelHost>()
        .build()
        .map_err(|err| Unheard::Program(err.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    pump(&mut harness, 3);
    let mock = harness.root::<MockColony>();
    let host = harness.root::<PanelHost>();
    let panel = harness.state(host)?.panel;
    Ok((harness, mock, host, panel))
}

fn pump(harness: &mut Harness<PanelBench>, cycles: u32) {
    for _ in 0..cycles {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

fn click_path(harness: &mut Harness<PanelBench>, panel: ActorRef<ColonyPanel>, path: &KeyPath) -> Result<(), Unheard> {
    let laid = harness
        .state(panel)?
        .ui
        .laid(path)
        .ok_or_else(|| Unheard::Program(format!("node `{}` not laid out", path.format_str())))?;
    let center = Vec2::new((laid.rect.min.x + laid.rect.max.x) * 0.5, (laid.rect.min.y + laid.rect.max.y) * 0.5);
    let asked = harness.ask(panel, &SandboxInput { action: SandboxAction::ClickAt { at: center } })?;
    let Answered::Yes(_) = harness.answer::<SandboxInputApplied>(asked)? else {
        return Err(Unheard::Program(String::from("SandboxInput did not answer")));
    };
    pump(harness, 2);
    Ok(())
}

fn sample_snapshot() -> ColonySnapshot {
    let root_path = ActorPath::new("bloomery.colony");
    let kind = KindName::new(DEFAULT_AGENT_KIND_NAME);
    let overseer = ColonyAgent {
        agent_id: AgentId::new(1),
        path: colony_agent_path(&root_path, kind.clone(), 1),
        crate_name: Str::from_static("colony"),
        label: Str::from_static("Overseer"),
        parent: ColonyParent::Root,
        project: StageId::Project(ProjectId::new(1)),
        depth: 0,
        lifetime: AgentLifetime::Persistent,
        status: AgentStatus::Thinking,
        status_detail: Str::from_static("Coordinating wave"),
        archived: false,
        provider: Str::from_static("claude"),
        model: Str::from_static("claude-sonnet-4"),
        code_override: ColonyCodeOverride::FollowingMain,
        source_file: Str::from_static("agents/overseer.rs"),
        tools: vec![ColonyTool {
            name: Str::from_static("status"),
            description: Str::from_static("Inspect colony status"),
        }],
        archive_countdown: ColonyArchiveCountdown::Inactive,
        last_known_good_wasm: ColonyKnownGoodWasm::Absent,
    };
    let shader_leaf = ColonyAgent {
        agent_id: AgentId::new(2),
        path: colony_agent_path(&root_path, kind.clone(), 2),
        crate_name: Str::from_static("colony"),
        label: Str::from_static("ShaderLeaf"),
        parent: ColonyParent::Agent(AgentId::new(1)),
        project: StageId::Project(ProjectId::new(1)),
        depth: 1,
        lifetime: AgentLifetime::Ephemeral,
        status: AgentStatus::NeedsYou,
        status_detail: Str::from_static("Awaiting lighting verdict"),
        archived: false,
        provider: Str::from_static("claude"),
        model: Str::from_static("claude-sonnet-4"),
        code_override: ColonyCodeOverride::LocalBranch(HeadRef::DeskAgent(AgentId::new(2))),
        source_file: Str::from_static("agents/shader_leaf.rs"),
        tools: vec![ColonyTool {
            name: Str::from_static("lint_shader"),
            description: Str::from_static("Validate WGSL shader"),
        }],
        archive_countdown: ColonyArchiveCountdown::Inactive,
        last_known_good_wasm: ColonyKnownGoodWasm::Absent,
    };
    let watchdog = ColonyAgent {
        agent_id: AgentId::new(3),
        path: colony_agent_path(&root_path, kind, 3),
        crate_name: Str::from_static("colony"),
        label: Str::from_static("Watchdog"),
        parent: ColonyParent::Root,
        project: StageId::Void,
        depth: 0,
        lifetime: AgentLifetime::Persistent,
        status: AgentStatus::Paused,
        status_detail: Str::from_static("Paused by operator"),
        archived: false,
        provider: Str::from_static("agy"),
        model: Str::from_static("gemini-2.5-pro"),
        code_override: ColonyCodeOverride::FollowingMain,
        source_file: Str::from_static("agents/watchdog.rs"),
        tools: Vec::new(),
        archive_countdown: ColonyArchiveCountdown::Inactive,
        last_known_good_wasm: ColonyKnownGoodWasm::Absent,
    };
    ColonySnapshot { revision: 1, agents: vec![overseer, shader_leaf, watchdog], ..ColonySnapshot::default() }
}

fn sample_detail() -> AgentDetail {
    let profile = AgentProfileName::parse("claude").expect("profile");
    let session = SessionId::parse("agent-2-g1").expect("session");
    let summary = AgentSummary {
        agent_id: AgentId::new(2),
        role: AgentRole::Agent,
        scope: AgentScope::Project(ProjectId::new(1)),
        title: Str::from_static("ShaderLeaf"),
        session,
        generation: 1,
        branch: HeadRef::DeskAgent(AgentId::new(2)),
        base_commit: None,
        phase: AgentPhase::Idle,
        pinned: false,
        sticky: false,
        roster_state: AgentRosterState::Active,
        effective_bucket: AgentRosterState::Active,
        config: AgentConfig {
            profile,
            model: AgentModelChoice::ProviderDefault,
            thought_level: AgentThoughtLevel::Medium,
        },
        behind_main: false,
        open_patch_count: 1,
        last_activity_seq: Seq::new(4),
        created_at_seq: Seq::new(1),
        updated_at_seq: Seq::new(4),
        detail: Str::from_static("Awaiting lighting verdict"),
        system_prompt: Str::empty(),
    };
    AgentDetail {
        summary,
        generations: Vec::new(),
        patches: Vec::new(),
        timeline: vec![
            AgentTimelineItem::UserTurn {
                seq: Seq::new(1),
                recorded_at_millis: 1_700_000_000_000,
                generation: 1,
                content: Str::from_static("Tune rim falloff"),
                attachment_count: 0,
            },
            AgentTimelineItem::ToolStep {
                seq: Seq::new(2),
                recorded_at_millis: 1_700_000_001_000,
                generation: 1,
                tool_use_id: Str::from_static("call_1"),
                tool_name: ToolName::parse("edit_file").expect("tool name"),
                input: ToolCallInput::default(),
                summary: Str::from_static("Updated agents/shader_leaf.rs"),
                is_error: false,
            },
            AgentTimelineItem::AssistantTurn {
                seq: Seq::new(3),
                recorded_at_millis: 1_700_000_002_000,
                generation: 1,
                text: Str::from_static("Shader updated and verified cleanly."),
                stop_reason: TurnStopReason::EndTurn,
            },
        ],
    }
}

#[test]
fn colony_panel_direct_controls_filtering_timeline_and_four_theme_layout() -> Result<(), Unheard> {
    let (mut harness, mock, host, panel) = boot()?;

    // Direct ColonyControl subscription pushes live snapshot directly to ColonyPanel.
    harness.tell(mock, &PushSnapshot(sample_snapshot()))?;
    harness.tell(panel, &sample_detail())?;
    pump(&mut harness, 3);

    {
        let state = harness.state(panel)?;
        assert_eq!(state.selected_agent_title().as_str(), "ShaderLeaf");
        assert_eq!(state.roster_rows().len(), 3);
        assert_eq!(state.timeline_entries().len(), 3);
        assert!(state.has_offered_tools());
        assert_eq!(state.offered_tool_chips()[0].slash_name.as_str(), "/lint_shader");
        assert!(state.can_keep_selected_agent());
        let _ = assert_screen_clean(&state.ui);
    }

    // Filter pills narrow roster cleanly without altering selection.
    click_path(&mut harness, panel, &ColonyPanelNode::ColonyFilterNeedsBtn.path())?;
    assert_eq!(harness.state(panel)?.roster_rows().len(), 1);
    assert_eq!(harness.state(panel)?.roster_rows()[0].title.as_str(), "ShaderLeaf");

    click_path(&mut harness, panel, &ColonyPanelNode::ColonyFilterPausedBtn.path())?;
    assert_eq!(harness.state(panel)?.roster_rows().len(), 1);
    assert_eq!(harness.state(panel)?.roster_rows()[0].title.as_str(), "Watchdog");

    click_path(&mut harness, panel, &ColonyPanelNode::ColonyFilterAllBtn.path())?;
    assert_eq!(harness.state(panel)?.roster_rows().len(), 3);

    // Action buttons dispatch directly over ProtocolRef<ColonyControl> and ProtocolRef<ColonyPanelHost>.
    click_path(&mut harness, panel, &ColonyPanelNode::ColonyKeepBtn.path())?;
    click_path(&mut harness, panel, &ColonyPanelNode::ColonyPauseBtn.path())?;
    click_path(&mut harness, panel, &ColonyPanelNode::ColonyArchiveBtn.path())?;
    click_path(&mut harness, panel, &ColonyPanelNode::ColonyOpenCodeBtn.path())?;
    click_path(&mut harness, panel, &ColonyPanelNode::ColonyOpenDockBtn.path())?;

    // Selecting Overseer in the roster notifies the host directly.
    let overseer_row = ColonyPanelNode::ColonyRosterList.path().child(Segment::Item(ItemKey::new(1)));
    click_path(&mut harness, panel, &overseer_row)?;

    let actions = &harness.state(mock)?.actions;
    assert!(actions.iter().any(|a| matches!(a, ColonyAction::KeepAgent { agent_id } if *agent_id == AgentId::new(2))));
    assert!(actions.iter().any(|a| matches!(
        a,
        ColonyAction::ControlAgent { agent_id, control: AgentControl::Pause, .. } if *agent_id == AgentId::new(2)
    )));
    assert!(actions.iter().any(|a| matches!(
        a,
        ColonyAction::ControlAgent { agent_id, control: AgentControl::Archive, .. } if *agent_id == AgentId::new(2)
    )));

    let events = &harness.state(host)?.events;
    assert!(events.iter().any(|e| matches!(
        e,
        ColonyPanelEvent::OpenAgentCode { agent_id, path }
            if *agent_id == AgentId::new(2) && path.as_str() == "agents/shader_leaf.rs"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ColonyPanelEvent::OpenAgentInDock { agent_id } if *agent_id == AgentId::new(2)
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ColonyPanelEvent::SelectedAgentChanged { selected }
            if *selected == ColonySelectedAgent::Selected(AgentId::new(1))
    )));

    // Audit layout across all 4 Studio themes.
    for theme in [PanelTheme::Sumi, PanelTheme::Obsidian, PanelTheme::Kuro, PanelTheme::Washi] {
        harness.tell(panel, &ColonyPanelCommand::SetTheme { theme })?;
        pump(&mut harness, 2);
        let _ = assert_screen_clean(&harness.state(panel)?.ui);
    }

    // Close command cleanly terminates the child actor.
    harness.tell(panel, &ColonyPanelCommand::Close)?;
    pump(&mut harness, 2);
    assert!(harness.state(panel).is_err(), "ColonyPanel terminates on Close");
    Ok(())
}
