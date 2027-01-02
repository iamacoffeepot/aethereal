//! Isolated native CPU tests for [`HistoryPanel`]: direct `Journal::ReadArtifact` commit walking and Merkle tree diff
//! inspection, unified text diffs, Agent History filtering/callbacks, and 4-theme clean layout audits.

use crate::{FileChangeKind, HistoryPanel, HistoryPanelNode};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Services, Tick, actor};
use aethereal_bloomery_agent::{AgentId, HeadRef, ProjectId};
use aethereal_bloomery_desk_ui::review::DiffLineKind;
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, Head, Journal, JournalSettings, Seq, Symbol, Vault,
};
use aethereal_bloomery_llm::{AgentProfileName, SessionId};
use aethereal_bloomery_reactor::{ReactorSettings, Reactors};
use aethereal_bloomery_stage::{HistoryPanelCommand, HistoryPanelConfig, HistoryPanelEvent, PanelTheme};
use aethereal_bloomery_tree::{Commit, Name, Node, Tree};
use aethereal_bloomery_views::{
    AgentConfig, AgentModelChoice, AgentPhase, AgentRole, AgentRosterSnapshot, AgentRosterState, AgentScope,
    AgentSummary, AgentThoughtLevel, BranchHead, BranchSnapshot,
};
use aethereal_data::{Bound, Plain, Str, to_bytes};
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
use std::collections::BTreeMap;
use std::sync::Arc;

const WIDTH: u32 = 1080;
const HEIGHT: u32 = 720;

desk!(
    struct HistoryBench(BenchKept);
);

#[derive(Default)]
struct BenchKept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<HistoryBench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, HistoryBench, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let (windows, window, hosting) = open_one(cx, WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 })?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));
        Ok((windows,))
    }
}

impl Bootstrap<HistoryBench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, HistoryBench, Self>,
    ) -> Result<(), Unbuilt> {
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let ends = begin_on(cx, gpu::noop(), drawn)?;
        cx.host().ends.push(Box::new(ends));
        Ok(())
    }
}

impl Bootstrap<HistoryBench> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, HistoryBench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl Bootstrap<HistoryBench> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, HistoryBench, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), config)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history_panel.test.host_err")]
struct HostErr(Str);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history_panel.test.host_cfg")]
struct HostCfg {
    window: WindowId,
}

#[derive(Bound)]
#[kind(name = "bloomery.history_panel.test.host")]
struct PanelHost {
    panel: ActorRef<HistoryPanel>,
    events: Vec<HistoryPanelEvent>,
}

impl Bootstrap<HistoryBench> for PanelHost {
    const SECTION: &'static str = "panel_host";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): Self::Needs,
        cx: &mut Bootstrapping<'_, HistoryBench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), HostCfg { window: windows.first().id() })?;
        Ok(())
    }
}

#[actor(spawns(HistoryPanel))]
impl PanelHost {
    fn begin(cfg: HostCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let config = HistoryPanelConfig {
            pin: PinConfig {
                name: PinName::new("history-panel-test"),
                frame: Frame::Main(cfg.window),
                viewport,
                mode: PinMode::Live,
            },
            theme: PanelTheme::Sumi,
            initial_branch: Str::from_static("engine/main"),
            host: turn.me().protocol(),
        };
        let panel = turn.spawn::<HistoryPanel>(&1_u64, config).map_err(|_| Fault::bare::<HostErr>())?;
        Ok(Self { panel, events: Vec::new() })
    }

    #[tell]
    fn on_panel_event(&mut self, event: HistoryPanelEvent) {
        self.events.push(event);
    }
}

type BootedHistory = (Harness<HistoryBench>, ActorRef<Journal>, ActorRef<PanelHost>, ActorRef<HistoryPanel>);

fn boot() -> Result<BootedHistory, Unheard> {
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 26, ..Default::default() };
    let built = HistoryBench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Journal>()
        .root::<Reactors>()
        .root::<PanelHost>()
        .build()
        .map_err(|err| Unheard::Program(err.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    pump(&mut harness, 3);
    let journal = harness.root::<Journal>();
    let host = harness.root::<PanelHost>();
    let panel = harness.state(host)?.panel;
    Ok((harness, journal, host, panel))
}

fn pump(harness: &mut Harness<HistoryBench>, cycles: u32) {
    for _ in 0..cycles {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

fn click_path(
    harness: &mut Harness<HistoryBench>,
    panel: ActorRef<HistoryPanel>,
    path: &KeyPath,
) -> Result<(), Unheard> {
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

fn seed_two_commits(
    harness: &mut Harness<HistoryBench>,
    journal: ActorRef<Journal>,
) -> Result<BranchSnapshot, Unheard> {
    let mut batch = Batch::new();

    let lib_v1 = batch.stage(&Blob(b"fn old_step() {}\nfn shared() {}\n".to_vec())).expect("lib v1");
    let drop_v1 = batch.stage(&Blob(b"// removed in commit 2\n".to_vec())).expect("drop v1");
    let mut src_v1 = BTreeMap::new();
    src_v1.insert(Name::parse("entry.rs").expect("name"), Node::File(lib_v1));
    src_v1.insert(Name::parse("drop.rs").expect("name"), Node::File(drop_v1));
    let src_tree_v1 = batch.stage(&Tree::new(src_v1)).expect("src tree v1");
    let mut root_v1 = BTreeMap::new();
    root_v1.insert(Name::parse("app").expect("name"), Node::Directory(src_tree_v1));
    let tree_v1 = batch.stage(&Tree::new(root_v1)).expect("root tree v1");
    let commit_1 = batch
        .stage(&Commit {
            tree: tree_v1,
            parents: Vec::new(),
            message: Str::from_static("Initial workspace tree"),
            author: Some(Str::from_static("Bloomery")),
        })
        .expect("commit 1");

    let lib_v2 = batch.stage(&Blob(b"fn new_step() {}\nfn shared() {}\n".to_vec())).expect("lib v2");
    let added_v2 = batch.stage(&Blob(b"pub const ADDED: u32 = 42;\n".to_vec())).expect("added v2");
    let mut src_v2 = BTreeMap::new();
    src_v2.insert(Name::parse("entry.rs").expect("name"), Node::File(lib_v2));
    src_v2.insert(Name::parse("added.rs").expect("name"), Node::File(added_v2));
    let src_tree_v2 = batch.stage(&Tree::new(src_v2)).expect("src tree v2");
    let mut root_v2 = BTreeMap::new();
    root_v2.insert(Name::parse("app").expect("name"), Node::Directory(src_tree_v2));
    let tree_v2 = batch.stage(&Tree::new(root_v2)).expect("root tree v2");
    let commit_2 = batch
        .stage(&Commit {
            tree: tree_v2,
            parents: vec![commit_1],
            message: Str::from_static("Refactor step and add constant"),
            author: Some(Str::from_static("Architect")),
        })
        .expect("commit 2");

    let main_head: Head<Commit> = Head::new(Symbol::new("engine/main"));
    batch.event(&main_head.move_to(commit_2).into_event(), Cause::Seed).expect("move head event");
    let encoded = to_bytes(&batch).expect("encode batch");
    let blob = harness.put(encoded).map_err(|err| Unheard::Program(format!("{err:?}")))?;
    let asked = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: blob })?;
    pump(harness, 3);
    let answered = harness.answer::<Appended>(asked)?;
    assert!(matches!(answered, Answered::Yes(Appended::Committed { .. })), "seed append committed: {answered:?}");

    Ok(BranchSnapshot {
        heads: vec![
            BranchHead { head: Symbol::new("engine/main"), commit: commit_2, tree: tree_v2 },
            BranchHead { head: Symbol::new("branch/base"), commit: commit_1, tree: tree_v1 },
        ],
    })
}

fn sample_history_agents() -> AgentRosterSnapshot {
    let profile = AgentProfileName::parse("claude").expect("profile");
    AgentRosterSnapshot {
        agents: vec![
            AgentSummary {
                agent_id: AgentId::new(10),
                role: AgentRole::Agent,
                scope: AgentScope::Project(ProjectId::new(1)),
                title: Str::from_static("Tune Physics Tick"),
                session: SessionId::parse("agent-10-g1").expect("session"),
                generation: 1,
                branch: HeadRef::DeskAgent(AgentId::new(10)),
                base_commit: None,
                phase: AgentPhase::Idle,
                pinned: false,
                sticky: false,
                roster_state: AgentRosterState::Recent,
                effective_bucket: AgentRosterState::Recent,
                config: AgentConfig {
                    profile: profile.clone(),
                    model: AgentModelChoice::ProviderDefault,
                    thought_level: AgentThoughtLevel::Medium,
                },
                behind_main: false,
                open_patch_count: 0,
                last_activity_seq: Seq::new(5),
                created_at_seq: Seq::new(1),
                updated_at_seq: Seq::new(5),
                detail: Str::from_static("Verified 60Hz substep"),
                system_prompt: Str::empty(),
            },
            AgentSummary {
                agent_id: AgentId::new(11),
                role: AgentRole::Agent,
                scope: AgentScope::General,
                title: Str::from_static("Legacy Sculpt Pass"),
                session: SessionId::parse("agent-11-g2").expect("session"),
                generation: 2,
                branch: HeadRef::DeskAgent(AgentId::new(11)),
                base_commit: None,
                phase: AgentPhase::Stopped,
                pinned: false,
                sticky: false,
                roster_state: AgentRosterState::Archived,
                effective_bucket: AgentRosterState::Archived,
                config: AgentConfig {
                    profile,
                    model: AgentModelChoice::ProviderDefault,
                    thought_level: AgentThoughtLevel::Low,
                },
                behind_main: false,
                open_patch_count: 0,
                last_activity_seq: Seq::new(3),
                created_at_seq: Seq::new(1),
                updated_at_seq: Seq::new(3),
                detail: Str::from_static("Archived after merge"),
                system_prompt: Str::empty(),
            },
        ],
    }
}

#[test]
fn history_panel_walks_journal_commits_diffs_trees_and_manages_agent_history() -> Result<(), Unheard> {
    let (mut harness, journal, host, panel) = boot()?;
    let branches = seed_two_commits(&mut harness, journal)?;

    // Feed BranchSnapshot directly (as Watched<BranchView> does) and pump real Journal::ReadArtifact reads!
    harness.tell(panel, &branches)?;
    pump(&mut harness, 12);

    {
        let state = harness.state(panel)?;
        let commits = state.commit_timeline_rows();
        assert_eq!(commits.len(), 2, "HistoryPanel walked both commits via Journal::ReadArtifact");
        assert_eq!(commits[0].subject.as_str(), "Refactor step and add constant");
        assert_eq!(commits[1].subject.as_str(), "Initial workspace tree");

        let changes = &state.cache.commit_changes;
        assert_eq!(changes.len(), 3, "commit 2 adds added.rs, removes drop.rs, modifies lib.rs");
        assert_eq!(changes[0].path.as_str(), "app/added.rs");
        assert_eq!(changes[0].kind, FileChangeKind::Added);
        assert_eq!(changes[1].path.as_str(), "app/drop.rs");
        assert_eq!(changes[1].kind, FileChangeKind::Removed);
        assert_eq!(changes[2].path.as_str(), "app/entry.rs");
        assert_eq!(changes[2].kind, FileChangeKind::Modified);

        let _ = assert_screen_clean(&state.ui);
    }

    // Click `src/lib.rs` (index 2) to inspect unified diff lines read directly from Journal blobs.
    let lib_row = HistoryPanelNode::HistoryChangedFiles.path().child(Segment::Item(ItemKey::new(2)));
    click_path(&mut harness, panel, &lib_row)?;
    pump(&mut harness, 6);

    {
        let lines = harness.state(panel)?.diff_line_rows();
        assert!(lines.iter().any(|l| l.kind == DiffLineKind::Removed && l.body.as_str() == "fn old_step() {}"));
        assert!(lines.iter().any(|l| l.kind == DiffLineKind::Added && l.body.as_str() == "fn new_step() {}"));
        assert!(lines.iter().any(|l| l.kind == DiffLineKind::Context && l.body.as_str() == "fn shared() {}"));
    }

    // Switch to Agents History mode, verify filter pills, and trigger Open / Archive / Delete callbacks.
    harness.tell(panel, &sample_history_agents())?;
    click_path(&mut harness, panel, &HistoryPanelNode::HistoryModeAgentsBtn.path())?;
    pump(&mut harness, 2);
    assert_eq!(harness.state(panel)?.history_agent_rows().len(), 2);

    click_path(&mut harness, panel, &HistoryPanelNode::HistoryFilterArchivedBtn.path())?;
    assert_eq!(harness.state(panel)?.history_agent_rows().len(), 1);
    assert_eq!(harness.state(panel)?.history_agent_rows()[0].title.as_str(), "Legacy Sculpt Pass");

    click_path(&mut harness, panel, &HistoryPanelNode::HistoryFilterRecentBtn.path())?;
    assert_eq!(harness.state(panel)?.history_agent_rows().len(), 1);
    assert_eq!(harness.state(panel)?.history_agent_rows()[0].title.as_str(), "Tune Physics Tick");

    // Click Open, Archive, and Delete buttons on the Recent agent row (agent_id = 10).
    let recent_card =
        HistoryPanelNode::HistoryAgentsList.path().child(Segment::Item(ItemKey::new(10))).child(Segment::Place(0));
    click_path(&mut harness, panel, &recent_card.child(Segment::Place(4)))?;
    click_path(&mut harness, panel, &recent_card.child(Segment::Place(5)))?;
    click_path(&mut harness, panel, &recent_card.child(Segment::Place(6)))?;

    let events = &harness.state(host)?.events;
    assert!(events.contains(&HistoryPanelEvent::OpenAgentInDock { agent_id: AgentId::new(10) }));
    assert!(events.contains(&HistoryPanelEvent::ArchiveAgent { agent_id: AgentId::new(10) }));
    assert!(events.contains(&HistoryPanelEvent::DeleteAgent { agent_id: AgentId::new(10) }));

    // Audit layout across all 4 Studio themes.
    for theme in [PanelTheme::Sumi, PanelTheme::Obsidian, PanelTheme::Kuro, PanelTheme::Washi] {
        harness.tell(panel, &HistoryPanelCommand::SetTheme { theme })?;
        pump(&mut harness, 2);
        let _ = assert_screen_clean(&harness.state(panel)?.ui);
    }

    // Close command cleanly terminates the child actor.
    harness.tell(panel, &HistoryPanelCommand::Close)?;
    pump(&mut harness, 2);
    assert!(harness.state(panel).is_err(), "HistoryPanel terminates on Close");
    Ok(())
}
