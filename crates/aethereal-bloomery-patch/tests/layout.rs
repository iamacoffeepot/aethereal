//! Headless `Screen::inspect` layout verification, interactive typed-action tests, and compiled `wasm32`
//! `bloomery.stages` custom-section verification for [`PatchStage`] and [`InboxStage`] (Bloomery ADR-0003,
//! ADR-0006).

#![cfg(not(target_arch = "wasm32"))]

use aethereal_acp::Acp;
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Reply, Services, Tick, actor};
use aethereal_bloomery_acp::{AcpSessions, AcpSessionsSettings};
use aethereal_bloomery_agent::{
    AgentId, DataLink, HeadRef, HumanInbox, InboxEntry, InboxEntryId, InboxEntryKind, Patch, PatchId, PatchPreviewWasm,
    PatchReviewCard,
};
use aethereal_bloomery_agent::{DEFAULT_AGENT_KIND_NAME, colony_agent_path};
use aethereal_bloomery_desk_ui::styles::WorkbenchTheme;
use aethereal_bloomery_journal::{Batch, Blob, Journal, JournalSettings, Seq, Vault, memory::Memory};
use aethereal_bloomery_patch::{
    ApplyPatch, DismissPatch, InboxAction, InboxStage, LoadInbox, LoadPatch, OpenAgentChat, OpenHumanCode, PatchAction,
    PatchResolution, PatchStage, ResolveInboxEntry, SetStageTheme, SetStageUiScale, SubscribeInboxActions,
    SubscribePatchActions,
};
use aethereal_bloomery_program::{Driver, DriverSettings};
use aethereal_bloomery_reactor::{ReactorSettings, Reactors};
use aethereal_bloomery_stage::{
    AttentionFrameId, AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict,
    CostEntrySummary, CostProofTier, CostSummary, CritiqueVerdict, DomainReviewCard, ReviewCritique, ReviewDomain,
    ReviewMetric, ReviewQueue, StageBus, StageControl, StandaloneViewers, SteeringCadence, TrajectoryPhase,
};
#[cfg(feature = "bundled")]
use aethereal_data::Kind;
use aethereal_data::{ActorPath, Bound, KindName, Plain, Str};
use aethereal_files::{Files, FilesConfig};
use aethereal_library::Library;
use aethereal_math::Vec2;
use aethereal_mcp::Mcp;
use aethereal_process::{Processes, ProcessesSettings};
use aethereal_render::Renderer;
use aethereal_render::frame::Frame;
use aethereal_render::harness::{begin_on, gpu};
use aethereal_render::shape::ColourFormat;
use aethereal_render::surface::WindowFormat;
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_tools::Tools;
use aethereal_ui::{
    PinConfig, PinMode, PinName, SandboxAction, SandboxInput, SandboxInputApplied, ScreenInspected, Screens, Viewport,
    assert_no_layout_shift, assert_screen_clean,
};
use aethereal_window::harness::open_one;
use aethereal_window::{InitialWindows, Surface as WinSurface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;
use std::sync::Arc;

const WIDTH: u32 = 1040;
const HEIGHT: u32 = 760;

desk!(
    struct StageDesk(StageKept);
);

#[derive(Default)]
struct StageKept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<StageDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let (windows, window, hosting) = open_one(cx, WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 })?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<StageDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let ends = begin_on(cx, gpu::noop(), drawn)?;
        cx.host().ends.push(Box::new(ends));

        Ok(())
    }
}

impl Bootstrap<StageDesk> for Files {
    const SECTION: &'static str = "files";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, StageDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), FilesConfig::default())?;
        Ok(())
    }
}

impl Bootstrap<StageDesk> for Processes {
    const SECTION: &'static str = "processes";
    type Settings = ProcessesSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ProcessesSettings,
        (): (),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl Bootstrap<StageDesk> for Driver {
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), config)?;
        Ok(())
    }
}

impl Bootstrap<StageDesk> for AcpSessions {
    const SECTION: &'static str = "bloomery_acp";
    type Settings = AcpSessionsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: AcpSessionsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.test.host_err")]
struct StageHostErr(Str);

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.patch_stage.test.host_cfg")]
struct StageHostCfg {
    window: WindowId,
}

#[derive(Debug, Clone, Copy, Default, Plain)]
#[kind(name = "bloomery.patch_stage.test.read_patch_actions")]
struct ReadPatchActions;

#[derive(Debug, Clone, Copy, Default, Plain)]
#[kind(name = "bloomery.patch_stage.test.read_inbox_actions")]
struct ReadInboxActions;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.test.patch_actions_out")]
struct PatchActionsOut(Vec<PatchAction>);

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.test.inbox_actions_out")]
struct InboxActionsOut(Vec<InboxAction>);

#[derive(Bound)]
#[kind(name = "bloomery.patch_stage.test.host")]
struct StageTestHost {
    patch_stage: ActorRef<PatchStage>,
    inbox_stage: ActorRef<InboxStage>,
    patch_actions: Vec<PatchAction>,
    inbox_actions: Vec<InboxAction>,
}

#[actor(spawns(PatchStage, InboxStage))]
impl StageTestHost {
    fn begin(cfg: StageHostCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let patch_stage = turn
            .spawn::<PatchStage>(
                &1_u64,
                PinConfig {
                    name: PinName::new("patch-stage-test"),
                    frame: Frame::Main(cfg.window),
                    viewport,
                    mode: PinMode::Live,
                },
            )
            .map_err(|_| Fault::bare::<StageHostErr>())?;
        let inbox_stage = turn
            .spawn::<InboxStage>(
                &2_u64,
                PinConfig {
                    name: PinName::new("inbox-stage-test"),
                    frame: Frame::Main(cfg.window),
                    viewport,
                    mode: PinMode::Live,
                },
            )
            .map_err(|_| Fault::bare::<StageHostErr>())?;
        turn.to(patch_stage).send(&SubscribePatchActions)?;
        turn.to(inbox_stage).send(&SubscribeInboxActions)?;
        Ok(Self { patch_stage, inbox_stage, patch_actions: Vec::new(), inbox_actions: Vec::new() })
    }

    #[tell]
    fn on_patch_action(&mut self, action: PatchAction) -> Result<(), Fault> {
        self.patch_actions.push(action);
        Ok(())
    }

    #[tell]
    fn on_inbox_action(&mut self, action: InboxAction) -> Result<(), Fault> {
        self.inbox_actions.push(action);
        Ok(())
    }

    #[request]
    fn read_patch_actions(&mut self, _: ReadPatchActions) -> Result<Reply<PatchActionsOut>, Fault> {
        Ok(Reply::Now(PatchActionsOut(self.patch_actions.clone())))
    }

    #[request]
    fn read_inbox_actions(&mut self, _: ReadInboxActions) -> Result<Reply<InboxActionsOut>, Fault> {
        Ok(Reply::Now(InboxActionsOut(self.inbox_actions.clone())))
    }
}

impl Bootstrap<StageDesk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl Bootstrap<StageDesk> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), config)?;
        Ok(())
    }
}

impl Bootstrap<StageDesk> for StageTestHost {
    const SECTION: &'static str = "stage_test_host";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, StageDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), StageHostCfg { window: windows.first().id() })?;
        Ok(())
    }
}

fn build_harness() -> Result<Harness<StageDesk>, Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = StageDesk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Files>()
        .root::<Library>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Tools>()
        .root::<Processes>()
        .root::<Acp>()
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<StageBus>()
        .root::<ReviewQueue>()
        .root::<Screens<()>>()
        .root_by_default::<StandaloneViewers<()>>()
        .root::<StageTestHost>();
    let built = program.build().map_err(|err| Unheard::Program(err.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    pump(&mut harness);
    Ok(harness)
}

fn pump(harness: &mut Harness<StageDesk>) {
    harness.settle();
    for _ in 0..4 {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

fn find_named_center(inspected: &ScreenInspected, name: &str) -> (Str, Vec2) {
    let suffix = format!("/{name}");
    let node = inspected
        .nodes
        .iter()
        .find(|node| {
            node.name.as_ref().is_some_and(|n| n.as_str() == name)
                || node.path.as_str() == name
                || node.path.as_str().ends_with(suffix.as_str())
        })
        .unwrap_or_else(|| panic!("expected named node `{name}` in inspected screen"));
    let center = Vec2::new((node.rect.min.x + node.rect.max.x) * 0.5, (node.rect.min.y + node.rect.max.y) * 0.5);
    (node.path.clone(), center)
}

fn find_button_center_with_label(inspected: &ScreenInspected, label: &str) -> Vec2 {
    let node = inspected
        .nodes
        .iter()
        .find(|node| node.text.as_str() == label)
        .unwrap_or_else(|| panic!("expected text node `{label}` in inspected screen"));
    Vec2::new((node.rect.min.x + node.rect.max.x) * 0.5, (node.rect.min.y + node.rect.max.y) * 0.5)
}

fn click_at<A>(harness: &mut Harness<StageDesk>, actor: ActorRef<A>, at: Vec2) -> Result<SandboxInputApplied, Unheard>
where
    A: aethereal_actor::Actor
        + aethereal_actor::Handles<SandboxInput>
        + aethereal_actor::Takes<SandboxInput, From = aethereal_actor::Anyone>
        + aethereal_actor::Carries<SandboxInput, Answers = (SandboxInputApplied,)>,
{
    let asked = harness.ask(actor, &SandboxInput { action: SandboxAction::ClickAt { at } })?;
    let Answered::Yes(applied) = harness.answer(asked)? else {
        panic!("SandboxInput did not answer");
    };
    pump(harness);
    Ok(applied)
}

fn sample_load_patch() -> LoadPatch {
    let mut batch = Batch::new();
    let diff_text = Str::from_static(
        "diff --git a/crates/demo/src/render.rs b/crates/demo/src/render.rs\n\
         --- a/crates/demo/src/render.rs\n\
         +++ b/crates/demo/src/render.rs\n\
         @@ -12,4 +12,6 @@\n\
          pub fn submit_frame(dt: f32) {\n\
         -    flush_all_targets();\n\
         +    pool_scratch_targets();\n\
         +    fold_casts_into_main_frame(dt);\n\
          }\n",
    );
    let diff_blob = batch.stage(&Blob(diff_text.as_str().as_bytes().to_vec())).expect("stage diff");
    let patch = Patch {
        patch_id: PatchId::new(7),
        author: AgentId::new(4),
        source_branch: HeadRef::DeskAgent(AgentId::new(4)),
        target_branch: HeadRef::EngineMain,
        summary: Str::from_static("Pool scratch render targets across frames"),
        diff_blob,
        build_ids: vec![Seq::new(101), Seq::new(102)],
        review_card: PatchReviewCard::Absent,
        sabi_evidence: Vec::new(),
        preview_wasm: PatchPreviewWasm::Absent,
    };
    let cost = CostSummary {
        entries: vec![CostEntrySummary {
            fn_id: Str::from_static("demo::render::submit_frame"),
            time_bound: Str::from_static("O(n)"),
            space_bound: Str::from_static("O(1)"),
            allocs_bound: Str::from_static("0"),
            proof_tier: CostProofTier::StaticMir,
            certificate_prefix: Str::from_static("a94f1c2e"),
            assumes_open: false,
            super_linear: false,
        }],
        proved_closed_count: 1,
        super_linear_count: 0,
        unproved_count: 0,
        budget_breaches: 0,
    };
    let attention = AttentionSummary {
        cadence: SteeringCadence::PerCompile,
        phase: TrajectoryPhase::Clean,
        items: vec![AttentionItem {
            frame_id: AttentionFrameId::from_external("hotspot:submit_frame"),
            fingerprint: Str::from_static("fp-01"),
            axis: Str::from_static("latency"),
            role: AttentionFrameRole::Hotspot,
            objective_score: 20,
            taste_score: 10,
            summary: Str::from_static("Scratch target reuse verified across consecutive passes."),
            location: Str::from_static("crates/demo/src/render.rs:14"),
            why_trail: Str::empty(),
            budget_note: Str::empty(),
            resolution: AttentionResolution::Addressed,
            verdict: AttentionVerdict::default(),
        }],
        open_defects: 0,
        open_hotspots: 0,
        addressed_count: 1,
        discharged_count: 0,
        balloon_squeeze: false,
        taste_calibrated: true,
    };
    let review_card = DomainReviewCard {
        title: Str::from_static("Frame Pacing Benchmark"),
        domain: ReviewDomain::Performance,
        summary: Str::from_static("Reduced per-frame scratch allocation overhead."),
        comparisons: Vec::new(),
        metrics: vec![ReviewMetric {
            name: Str::from_static("Frame Time"),
            unit: Str::from_static("ms"),
            before: Some(2.40),
            after: 1.65,
            higher_is_better: false,
            budget_limit: Some(4.0),
        }],
        critiques: vec![ReviewCritique {
            card_id: Str::from_static("perf-review"),
            reviewer_role: Str::from_static("Renderer Reviewer"),
            verdict: CritiqueVerdict::Approve,
            score_percent: Some(96),
            summary: Str::from_static("Zero transient texture churn under 120Hz load."),
            findings: vec![Str::from_static("Main pass stays within budget")],
        }],
        audio_ab: None,
    };

    LoadPatch { patch, diff_text, cost: Some(cost), attention: Some(attention), review_cards: vec![review_card] }
}

fn sample_inbox() -> HumanInbox {
    let mut batch = Batch::new();
    let diff_blob = batch.stage(&Blob(b"--- a/lib.rs\n+++ b/lib.rs\n".to_vec())).expect("stage diff");
    let patch = Patch {
        patch_id: PatchId::new(11),
        author: AgentId::new(4),
        source_branch: HeadRef::DeskAgent(AgentId::new(4)),
        target_branch: HeadRef::EngineMain,
        summary: Str::from_static("Wire InboxStage"),
        diff_blob,
        build_ids: vec![Seq::new(200)],
        review_card: PatchReviewCard::Absent,
        sabi_evidence: Vec::new(),
        preview_wasm: PatchPreviewWasm::Absent,
    };
    let patch_ref = batch.stage(&patch).expect("stage patch");

    let mut inbox = HumanInbox::new();
    inbox.push(InboxEntry {
        id: InboxEntryId::new(1),
        kind: InboxEntryKind::Patch,
        sender: colony_agent_path(
            &ActorPath::new("bloomery.agent_bridge.actor"),
            KindName::new(DEFAULT_AGENT_KIND_NAME),
            4,
        ),
        title: Str::from_static("Pool scratch render targets"),
        body: Str::from_static("Verified on engine/main with Sabi Cost proofs."),
        attachments: vec![DataLink::for_patch(patch_ref, diff_blob, Str::from_static("Patch #11"))],
        created_at_millis: 1000,
        read: false,
        resolved: false,
    });
    inbox.push(InboxEntry {
        id: InboxEntryId::new(2),
        kind: InboxEntryKind::CompileError,
        sender: colony_agent_path(
            &ActorPath::new("bloomery.agent_bridge.actor"),
            KindName::new(DEFAULT_AGENT_KIND_NAME),
            5,
        ),
        title: Str::from_static("Compile error in src/medic.rs"),
        body: Str::from_static("desk/agent-5: mismatched types on line 42"),
        attachments: Vec::new(),
        created_at_millis: 2000,
        read: false,
        resolved: false,
    });
    inbox.push(InboxEntry {
        id: InboxEntryId::new(3),
        kind: InboxEntryKind::CircuitBreaker,
        sender: colony_agent_path(
            &ActorPath::new("bloomery.agent_bridge.actor"),
            KindName::new(DEFAULT_AGENT_KIND_NAME),
            6,
        ),
        title: Str::from_static("Circuit breaker after 12 turns"),
        body: Str::from_static("Autonomous peer loop paused awaiting human steering."),
        attachments: Vec::new(),
        created_at_millis: 3000,
        read: true,
        resolved: true,
    });
    inbox
}

#[test]
fn patch_stage_layout_clean_across_themes_and_emits_typed_actions_without_shift() -> Result<(), Unheard> {
    // Catches layout overflow/clipping/overlap in Sumi Dark or Washi Light, layout shifts when Apply/Dismiss disable,
    // or broken typed PatchAction emission.
    let mut harness = build_harness()?;
    let host = harness.root::<StageTestHost>();
    let patch_stage = harness.state(host)?.patch_stage;

    // Empty state is layout-clean.
    let _ = assert_screen_clean(harness.state(patch_stage)?.screen());

    // Hydrate with full Patch + diff + Sabi Cost/Attention + DomainReviewCard in Sumi Dark.
    harness.tell(patch_stage, &sample_load_patch())?;
    pump(&mut harness);
    let sumi_before = assert_screen_clean(harness.state(patch_stage)?.screen());

    let (apply_path, apply_center) = find_named_center(&sumi_before, "patch_apply_btn");
    let (dismiss_path, _) = find_named_center(&sumi_before, "patch_dismiss_btn");
    let (chat_path, chat_center) = find_named_center(&sumi_before, "patch_chat_btn");

    // Click Chat first, then Apply to main; confirm zero layout shift on all header buttons!
    let _ = click_at(&mut harness, patch_stage, chat_center)?;
    let _ = click_at(&mut harness, patch_stage, apply_center)?;

    let sumi_after = assert_screen_clean(harness.state(patch_stage)?.screen());
    assert_no_layout_shift(
        &sumi_before,
        &sumi_after,
        &[apply_path.as_str(), dismiss_path.as_str(), chat_path.as_str()],
    );
    assert_eq!(harness.state(patch_stage)?.resolution(), PatchResolution::Applied);

    // Clicking Apply again while disabled must remain inert (zero duplicate actions).
    let repeat_apply = click_at(&mut harness, patch_stage, apply_center)?;
    assert_eq!(repeat_apply.raised_events, 0, "disabled Apply button must raise zero events");

    // Switch to Washi Light and reload a pending patch to test Dismiss + Washi Light audit cleanliness.
    harness.tell(patch_stage, &StageControl::SetThemeDark(false))?;
    harness.tell(patch_stage, &sample_load_patch())?;
    pump(&mut harness);
    let washi_before = assert_screen_clean(harness.state(patch_stage)?.screen());
    let (_, washi_dismiss_center) = find_named_center(&washi_before, "patch_dismiss_btn");
    let _ = click_at(&mut harness, patch_stage, washi_dismiss_center)?;
    let washi_after = assert_screen_clean(harness.state(patch_stage)?.screen());
    assert_no_layout_shift(
        &washi_before,
        &washi_after,
        &[apply_path.as_str(), dismiss_path.as_str(), chat_path.as_str()],
    );
    assert_eq!(harness.state(patch_stage)?.resolution(), PatchResolution::Dismissed);

    let actions_ask = harness.ask(host, &ReadPatchActions)?;
    harness.settle();
    let Answered::Yes(PatchActionsOut(actions)) = harness.answer(actions_ask)? else {
        panic!("ReadPatchActions did not answer");
    };
    assert_eq!(
        actions,
        vec![
            PatchAction::OpenChat(OpenAgentChat { agent: AgentId::new(4) }),
            PatchAction::Apply(ApplyPatch {
                patch_id: PatchId::new(7),
                source_branch: HeadRef::DeskAgent(AgentId::new(4)),
                target_branch: HeadRef::EngineMain,
            }),
            PatchAction::Dismiss(DismissPatch { patch_id: PatchId::new(7) }),
        ]
    );

    Ok(())
}

#[test]
fn inbox_stage_layout_clean_across_themes_and_emits_open_done_code_actions() -> Result<(), Unheard> {
    // Catches layout overflow/clipping/overlap in InboxStage across Sumi Dark and Washi Light, broken filtering,
    // or missing Open/Done/Code action emissions.
    let mut harness = build_harness()?;
    let host = harness.root::<StageTestHost>();
    let inbox_stage = harness.state(host)?.inbox_stage;

    // Empty state is layout-clean.
    let _ = assert_screen_clean(harness.state(inbox_stage)?.screen());

    // Hydrate with Patch, CompileError, and resolved CircuitBreaker entries in Sumi Dark.
    harness.tell(inbox_stage, &LoadInbox { inbox: sample_inbox() })?;
    pump(&mut harness);
    let sumi = assert_screen_clean(harness.state(inbox_stage)?.screen());

    // Click Code (`human.rs`), Open, and Done on the first entry.
    let (_, code_center) = find_named_center(&sumi, "inbox_code_btn");
    let open_center = find_button_center_with_label(&sumi, "Open");
    let done_center = find_button_center_with_label(&sumi, "Done");

    let _ = click_at(&mut harness, inbox_stage, code_center)?;
    let _ = click_at(&mut harness, inbox_stage, open_center)?;
    let _ = click_at(&mut harness, inbox_stage, done_center)?;
    let after_done = assert_screen_clean(harness.state(inbox_stage)?.screen());

    // Switch to Washi Light and exercise Pending / Resolved filter tabs cleanly.
    harness.tell(inbox_stage, &StageControl::SetThemeDark(false))?;
    pump(&mut harness);
    let washi = assert_screen_clean(harness.state(inbox_stage)?.screen());
    let (_, pending_center) = find_named_center(&washi, "inbox_filter_pending");
    let (_, resolved_center) = find_named_center(&washi, "inbox_filter_resolved");
    let _ = click_at(&mut harness, inbox_stage, pending_center)?;
    let _ = assert_screen_clean(harness.state(inbox_stage)?.screen());
    let _ = click_at(&mut harness, inbox_stage, resolved_center)?;
    let _ = assert_screen_clean(harness.state(inbox_stage)?.screen());

    let actions_ask = harness.ask(host, &ReadInboxActions)?;
    harness.settle();
    let Answered::Yes(InboxActionsOut(actions)) = harness.answer(actions_ask)? else {
        panic!("ReadInboxActions did not answer");
    };
    assert_eq!(actions.len(), 3, "expected Code, OpenEntry, and ResolveEntry actions");
    assert_eq!(actions[0], InboxAction::OpenHumanCode(OpenHumanCode));
    assert!(matches!(
        &actions[1],
        InboxAction::OpenEntry(open)
            if open.entry_id == InboxEntryId::new(1)
                && open.kind == InboxEntryKind::Patch
                && open.primary_link.is_some()
    ));
    assert_eq!(actions[2], InboxAction::ResolveEntry(ResolveInboxEntry { entry_id: InboxEntryId::new(1) }));
    assert!(
        !after_done.nodes.iter().any(|node| node.text.as_str().contains("Recipient::Human")),
        "InboxStage must not expose raw Recipient::Human jargon",
    );
    assert!(
        !after_done.nodes.iter().any(|node| node.text.as_str() == "Human Inbox"),
        "InboxStage must not duplicate the stage header with a stacked Human Inbox title",
    );
    assert!(
        !after_done.nodes.iter().any(|node| node.text.as_str().contains("Play")),
        "InboxStage must not render a Play button",
    );

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn compiled_wasm_declares_patch_and_inbox_typed_stages() {
    // Catches broken multi-stage `bloomery.stages` custom-section emission or missing `aethereal.declared`
    // cross-check on the real compiled `wasm32-unknown-unknown` binary (Bloomery ADR-0003, ADR-0006).
    use aethereal_bloomery_stage::{StageInputKind, read_stage_manifest};

    let wasm = aethereal_bloomery_patch::wasm();
    let manifest = read_stage_manifest(wasm).expect("aethereal-bloomery-patch .wasm manifest must validate");
    assert_eq!(manifest.stages.len(), 2);

    let patch = manifest.stage(&PatchStage::NAME).expect("PatchStage declared in bloomery.stages");
    assert_eq!(patch.label.as_str(), "Patch");
    assert_eq!(patch.input, StageInputKind::BlobKind(Patch::NAME));
    assert!(!patch.supports_probe_pin);
    assert!(!patch.supports_playback, "PatchStage must not opt into StagePlayback");

    let inbox = manifest.stage(&InboxStage::NAME).expect("InboxStage declared in bloomery.stages");
    assert_eq!(inbox.label.as_str(), "Inbox");
    assert_eq!(inbox.input, StageInputKind::BlobKind(HumanInbox::NAME));
    assert!(!inbox.supports_probe_pin);
    assert!(!inbox.supports_playback, "InboxStage must not opt into StagePlayback");
}

#[test]
fn patch_and_inbox_stages_honor_all_four_workbench_themes_and_ui_scale() -> Result<(), Unheard> {
    // Catches PatchStage or InboxStage failing contrast/layout checks under Obsidian or Kuro, clobbering a dark
    // palette back to Sumi on `StageControl::SetThemeDark`, or ignoring UI scale updates.
    let mut harness = build_harness()?;
    let host = harness.root::<StageTestHost>();
    let patch_stage = harness.state(host)?.patch_stage;
    let inbox_stage = harness.state(host)?.inbox_stage;

    harness.tell(patch_stage, &sample_load_patch())?;
    harness.tell(inbox_stage, &LoadInbox { inbox: sample_inbox() })?;
    pump(&mut harness);

    for theme in [WorkbenchTheme::Sumi, WorkbenchTheme::Obsidian, WorkbenchTheme::Kuro, WorkbenchTheme::Washi] {
        harness.tell(patch_stage, &SetStageTheme { theme })?;
        harness.tell(inbox_stage, &SetStageTheme { theme })?;
        pump(&mut harness);

        assert_eq!(harness.state(patch_stage)?.theme(), theme);
        assert_eq!(harness.state(inbox_stage)?.theme(), theme);
        let _ = assert_screen_clean(harness.state(patch_stage)?.screen());
        let _ = assert_screen_clean(harness.state(inbox_stage)?.screen());
    }

    // Selecting Kuro, toggling to light via StageControl::SetThemeDark(false), then back to dark via SetThemeDark(true)
    // must restore Kuro rather than clobbering it back to Sumi.
    harness.tell(patch_stage, &SetStageTheme { theme: WorkbenchTheme::Kuro })?;
    harness.tell(inbox_stage, &SetStageTheme { theme: WorkbenchTheme::Obsidian })?;
    pump(&mut harness);

    harness.tell(patch_stage, &StageControl::SetThemeDark(false))?;
    harness.tell(inbox_stage, &StageControl::SetThemeDark(false))?;
    pump(&mut harness);
    assert_eq!(harness.state(patch_stage)?.theme(), WorkbenchTheme::Washi);
    assert_eq!(harness.state(inbox_stage)?.theme(), WorkbenchTheme::Washi);

    harness.tell(patch_stage, &StageControl::SetThemeDark(true))?;
    harness.tell(inbox_stage, &StageControl::SetThemeDark(true))?;
    pump(&mut harness);
    assert_eq!(harness.state(patch_stage)?.theme(), WorkbenchTheme::Kuro);
    assert_eq!(harness.state(inbox_stage)?.theme(), WorkbenchTheme::Obsidian);

    // UI scale updates apply cleanly to Screen and remain layout-clean across 100%, 115%, and 130%.
    for scale in [1.0_f32, 1.15, 1.30] {
        harness.tell(patch_stage, &SetStageUiScale { scale })?;
        harness.tell(inbox_stage, &SetStageUiScale { scale })?;
        pump(&mut harness);

        let patch_report = assert_screen_clean(harness.state(patch_stage)?.screen());
        let inbox_report = assert_screen_clean(harness.state(inbox_stage)?.screen());
        assert!((patch_report.ui_scale - scale).abs() < 0.01, "patch ui_scale mismatch: {}", patch_report.ui_scale);
        assert!((inbox_report.ui_scale - scale).abs() < 0.01, "inbox ui_scale mismatch: {}", inbox_report.ui_scale);
    }

    Ok(())
}
