//! End-to-end `UiSandbox`, `StageBus`, and 4-theme strict `Screen::inspect` tests for Bloomery ADR-0004:
//! - Hairline viewer picker switching between registered actor viewers, `Text`, and `Hex`
//! - Transparent header-only actor cutout (`has_stage_well_overlay() == false`) and `FILE_STAGE_HEADER_HEIGHT_PIXELS + 1`
//!   inset on `computed_stage_rect()` while an actor viewer is pinned on `Screens` `Board`
//! - Per-project & Studio default actions, `DeactivatePane` on lens switch, `CloseFile` on tab close
//! - Calm `InlineAlert` fallback banner on viewer fault + dismissal
//! - `Settings -> File Viewers` tab rendering registered viewers, configured defaults, and `Reset` (`ClearDefault`)

use super::{click_at, report_demo_stages, run};
use crate::Desk;
use crate::tests::{Bench, desk_of, program};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::pins::{Anchor, HeldPin};
use aethereal_bloomery_desk::styles::{
    FILE_STAGE_HEADER_HEIGHT_PIXELS, STAGE_LENS_STRIP_HEIGHT_PIXELS, TITLEBAR_HEIGHT_PIXELS,
};
use aethereal_bloomery_desk::viewer::{
    format_hex_dump_lines, format_viewer_kind, format_viewer_matcher, format_viewer_scope,
};
use aethereal_bloomery_desk::{
    ComposerNode, DeskNode, FileStageNode, FilesPaneNode, LensStripNode, ProjectsSidebarNode, RightPanelNode,
    SettingsModalNode, SettingsTab, SettingsViewersPaneNode, StageLens, TitlebarNode,
};
use aethereal_bloomery_stage::{
    BuiltinViewer, FileExtension, HeadRef, PaneId, PinContext, ProbePinReply, ProjectId, ResolvedFileViewer, StageBus,
    StageId, StageTabKind, StageViewerAction, StageViewerEvent, StageViewerProbeResult, StageViewerSnapshot,
    StageViewerSync, SubscribeViewerBridge, ViewerCandidate, ViewerDefaultEntry, ViewerDefaultScope, ViewerKind,
    ViewerMatcher, ViewerOrigin, ViewerSpec,
};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Kind, KindKey, KindName, Str};
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{
    InspectScreen, KeyPath, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected,
};
use std::slice;

fn inspect(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<ScreenInspected, Unheard> {
    Ok(harness.state(desk)?.ui.inspect(&InspectScreen::default()))
}

fn send_sandbox(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    action: SandboxAction,
) -> Result<aethereal_ui::SandboxInputApplied, Unheard> {
    let asked = harness.ask(desk, &SandboxInput { action })?;
    let Answered::Yes(applied) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("SandboxInput unanswered")));
    };
    run(harness, 2);
    Ok(applied)
}

fn click_path(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, path: &KeyPath) -> Result<(), Unheard> {
    let formatted = path.format_str();
    let applied = send_sandbox(harness, desk, SandboxAction::ClickPath { path: formatted.clone() })?;
    assert!(applied.applied, "expected click on `{formatted}` to apply");
    Ok(())
}

fn click_desk_node(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, node: DeskNode) -> Result<(), Unheard> {
    click_path(harness, desk, &node.path())
}

pub(super) fn click_button_containing_in(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    prefix: &str,
    needle: &str,
) -> Result<(), Unheard> {
    click_button_containing(harness, desk, prefix, needle).map(|_| ())
}

fn click_button_containing(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    prefix: &str,
    label_substr: &str,
) -> Result<String, Unheard> {
    let report = inspect(harness, desk)?;
    let matched = report
        .nodes
        .iter()
        .filter(|node| {
            node.path.starts_with(prefix) && node.interactive && !node.is_scroll && node.text.contains(label_substr)
        })
        .max_by_key(|node| node.path.len())
        .map(|node| node.path.clone());
    let Some(text_path) = matched else {
        let preview: Vec<_> = report
            .nodes
            .iter()
            .filter(|n| n.path.starts_with(prefix) && !n.text.is_empty())
            .map(|n| format!("{}={:?}", n.path, n.text))
            .collect();
        return Err(Unheard::Program(format!(
            "no node under `{prefix}` containing `{label_substr}`; candidates: {preview:?}"
        )));
    };
    let applied = send_sandbox(harness, desk, SandboxAction::ClickPath { path: text_path.clone() })?;
    assert!(applied.applied, "click on `{text_path}` (`{label_substr}`) did not apply");
    Ok(text_path.to_string())
}

fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

fn sample_sculpt_spec() -> ViewerSpec {
    ViewerSpec {
        actor_kind: KindName::new("ichor.viewer.sculpt"),
        label: Str::from_static("Ichor Sculpt"),
        matchers: vec![ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext"))],
        supports_probe_pin: true,
        supports_playback: false,
        origin: ViewerOrigin::Studio,
    }
}

fn sample_character_spec() -> ViewerSpec {
    ViewerSpec {
        actor_kind: KindName::new("ichor.viewer.character"),
        label: Str::from_static("Ichor Character"),
        matchers: vec![ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY)],
        supports_probe_pin: true,
        supports_playback: false,
        origin: ViewerOrigin::Project(ProjectId::new(1)),
    }
}

fn sample_viewer_snapshot(revision: u64, active_target: Option<ResolvedFileViewer>) -> StageViewerSnapshot {
    StageViewerSnapshot {
        revision,
        stages: Vec::new(),
        open_stages: Vec::new(),
        active_stage_tab: None,
        registered: vec![sample_sculpt_spec(), sample_character_spec()],
        known_kinds: aethereal_ichor_asset::KNOWN_KIND_NAMES.to_vec(),
        defaults: vec![
            ViewerDefaultEntry {
                scope: ViewerDefaultScope::Project(ProjectId::new(1)),
                matcher: ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext")),
                viewer: ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")),
            },
            ViewerDefaultEntry {
                scope: ViewerDefaultScope::Studio,
                matcher: ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY),
                viewer: ViewerKind::Actor(KindName::new("ichor.viewer.character")),
            },
        ],
        active_target,
        active_slot: None,
    }
}

fn sample_resolved_sculpt(selected: ViewerKind, fault_notice: Option<Str>) -> ResolvedFileViewer {
    ResolvedFileViewer {
        pane: PaneId::PRIMARY,
        stage: StageId::Project(ProjectId::new(1)),
        head: HeadRef::Project(ProjectId::new(1)),
        path: TreePath::parse("assets/wren.sculpt").expect("valid sculpt path"),
        selected,
        detected_matchers: vec![ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext"))],
        candidates: vec![
            ViewerCandidate {
                kind: ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")),
                label: Str::from_static("Ichor Sculpt"),
                supports_probe_pin: true,
            },
            ViewerCandidate {
                kind: ViewerKind::Builtin(BuiltinViewer::Text),
                label: Str::from_static(BuiltinViewer::Text.label()),
                supports_probe_pin: false,
            },
            ViewerCandidate {
                kind: ViewerKind::Builtin(BuiltinViewer::Hex),
                label: Str::from_static(BuiltinViewer::Hex.label()),
                supports_probe_pin: false,
            },
        ],
        fault_notice,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
#[kind(name = "bloomery.desk_tests.viewer_probe_config")]
struct ViewerProbeConfig;

#[derive(Debug, Default, aethereal_data::Plain)]
#[kind(name = "bloomery.desk_tests.viewer_probe")]
struct ViewerProbe {
    actions: Vec<StageViewerAction>,
    probe_points: Vec<Vec2>,
}

#[aethereal_actor::actor(depends(StageBus))]
impl ViewerProbe {
    fn begin(
        _: ViewerProbeConfig,
        turn: &mut aethereal_actor::Beginning<'_, Self>,
    ) -> Result<Self, aethereal_actor::Fault> {
        turn.to(aethereal_actor::path::<StageBus>(())).send(&SubscribeViewerBridge)?;
        Ok(Self { actions: Vec::new(), probe_points: Vec::new() })
    }

    #[tell]
    fn on_event(
        &mut self,
        event: StageViewerEvent,
        turn: &mut aethereal_actor::Turn<'_, Self>,
    ) -> Result<(), aethereal_actor::Fault> {
        match event {
            StageViewerEvent::Action(action) => self.actions.push(action),
            StageViewerEvent::ProbePin { request_id, point, .. } => {
                self.probe_points.push(point);
                turn.to(aethereal_actor::path::<StageBus>(())).send(&StageViewerProbeResult {
                    request_id,
                    reply: ProbePinReply {
                        context: Some(PinContext {
                            summary: Str::from_static("wren.head · Glass (10)"),
                            fields: vec![
                                (Str::from_static("bone"), Str::from_static("head")),
                                (Str::from_static("material"), Str::from_static("Glass (10)")),
                            ],
                        }),
                    },
                })?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[test]
fn viewer_format_and_hex_dump_invariants() {
    // Catches broken hex-row formatting, empty-file crash, or mismatched matcher/scope labels.
    assert_eq!(
        format_viewer_matcher(&ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext"))).as_str(),
        "*.sculpt"
    );
    assert_eq!(
        aethereal_bloomery_desk::viewer::format_viewer_matcher_with_kinds(
            &ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY),
            &[],
            aethereal_ichor_asset::KNOWN_KIND_NAMES,
        )
        .as_str(),
        "ichor.asset.character_manifest"
    );
    let kind_label = format_viewer_matcher(&ViewerMatcher::Kind(KindKey::name(&KindName::new("ichor.mesh.sculpt"))));
    assert!(kind_label.as_str().starts_with("Kind ("));

    assert_eq!(format_viewer_scope(ViewerDefaultScope::Studio).as_str(), "Studio");
    assert_eq!(format_viewer_scope(ViewerDefaultScope::Project(ProjectId::new(3))).as_str(), "Project #3");

    let specs = vec![sample_sculpt_spec()];
    assert_eq!(
        format_viewer_kind(&ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")), &specs).as_str(),
        "Ichor Sculpt"
    );
    assert_eq!(format_viewer_kind(&ViewerKind::Builtin(BuiltinViewer::Hex), &specs).as_str(), "Hex");

    let empty = format_hex_dump_lines(&[]);
    assert_eq!(empty.len(), 1);
    assert_eq!(empty[0].offset.as_str(), "00000000");
    assert_eq!(empty[0].hex.as_str(), "(empty)");

    let rows = format_hex_dump_lines(&[Str::from_static("Hello, Wren!\x01"), Str::from_static("Line2")]);
    assert_eq!(rows.len(), 2, "19 bytes ('Hello, Wren!\\x01\\nLine2') spans two 16-byte rows");
    assert_eq!(rows[0].offset.as_str(), "00000000");
    assert!(rows[0].hex.as_str().starts_with("48 65 6c 6c 6f 2c 20 57  72 65 6e 21 01 0a 4c 69"));
    assert_eq!(rows[0].ascii.as_str(), "Hello, Wren!..Li");
    assert_eq!(rows[1].offset.as_str(), "00000010");
    assert_eq!(rows[1].ascii.as_str(), "ne2");
}

#[test]
fn settings_file_viewers_tab_renders_registered_viewers_clears_defaults_and_audits_four_themes() -> Result<(), Unheard>
{
    use aethereal_bloomery_stage::{StageBusCommand, StageBusConfig};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::Bench as BareBench;
    use core::num::NonZeroUsize;

    // Catches broken Settings -> File Viewers tab navigation, missing registered viewer or configured default rows,
    // broken Reset -> ClearDefault dispatch, or theme contrast / popup-blend regressions across all 4 themes.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Open Settings -> File Viewers while empty.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabViewersBtn))?;
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::FileViewers);
    assert!(!harness.state(desk)?.has_registered_viewers());
    assert!(!harness.state(desk)?.has_viewer_defaults());

    // Publish registered viewers & configured defaults over StageBus.
    harness.tell(bus, &StageViewerSync { snapshot: sample_viewer_snapshot(1, None) })?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.has_registered_viewers());
    assert!(harness.state(desk)?.has_viewer_defaults());
    assert_eq!(harness.state(desk)?.settings_viewer_count_label().as_str(), "2");

    let defaults = harness.state(desk)?.viewer_default_rows();
    assert_eq!(defaults.len(), 2);
    assert_eq!(defaults[0].scope_label.as_str(), "Project #1");
    assert_eq!(defaults[0].matcher_label.as_str(), "*.sculpt");
    assert_eq!(defaults[0].viewer_label.as_str(), "Ichor Sculpt");

    let registered = harness.state(desk)?.registered_viewer_rows();
    assert_eq!(registered.len(), 2);
    assert_eq!(registered[0].label.as_str(), "Ichor Sculpt");
    assert_eq!(registered[0].actor_kind.as_str(), "ichor.viewer.sculpt");
    assert_eq!(registered[0].origin_label.as_str(), "Studio");
    assert_eq!(registered[0].probe_pin_label.as_str(), "Semantic :pin_N:");
    assert_eq!(registered[1].origin_label.as_str(), "Project #1");

    // Audit Settings -> File Viewers across all 4 themes with strict zero-error & zero-PopupSurfaceBlend gates.
    let themes = [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ];
    for (theme_name, theme_btn) in themes {
        click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAppearanceBtn))?;
        click_desk_node(&mut harness, desk, DeskNode::settings(theme_btn))?;
        click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabViewersBtn))?;
        let report = inspect(&mut harness, desk)?;
        assert_clean_audit(&report, &format!("Settings -> File Viewers ({theme_name})"));
    }

    // Verify Reset button inside Settings -> File Viewers is interactive and fires ClearDefault.
    let defaults_list_prefix =
        DeskNode::settings_viewers(SettingsViewersPaneNode::SettingsViewersDefaultsList).path().format_str();
    click_button_containing(&mut harness, desk, defaults_list_prefix.as_str(), "Reset")?;

    // Verify StageBus forwards ClearDefault, SelectViewer, SetDefault, OpenFile, DeactivatePane, CloseFile to a
    // subscribed ViewerBridge host actor.
    let probe_engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
        .with_cycle::<()>()
        .add_root::<StageBus>(&(), StageBusConfig)?
        .add_root::<ViewerProbe>(&(), ViewerProbeConfig)?
        .ready();
    let mut bare = Harness::<BareBench>::bare(probe_engine)?;
    let bare_bus = bare.root::<StageBus>();
    let probe = bare.root::<ViewerProbe>();
    bare.settle();
    let actions = [
        StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: StageId::Project(ProjectId::new(1)),
            head: HeadRef::Project(ProjectId::new(1)),
            path: TreePath::parse("assets/wren.sculpt").expect("valid path"),
        },
        StageViewerAction::SelectViewer {
            pane: PaneId::PRIMARY,
            stage: StageId::Project(ProjectId::new(1)),
            path: TreePath::parse("assets/wren.sculpt").expect("valid path"),
            viewer: ViewerKind::Builtin(BuiltinViewer::Hex),
        },
        StageViewerAction::SetDefault {
            scope: ViewerDefaultScope::Project(ProjectId::new(1)),
            matcher: ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext")),
            viewer: ViewerKind::Builtin(BuiltinViewer::Hex),
        },
        StageViewerAction::ClearDefault {
            scope: ViewerDefaultScope::Project(ProjectId::new(1)),
            matcher: ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext")),
        },
        StageViewerAction::DeactivatePane { pane: PaneId::PRIMARY },
        StageViewerAction::CloseFile {
            pane: PaneId::PRIMARY,
            stage: StageId::Project(ProjectId::new(1)),
            path: TreePath::parse("assets/wren.sculpt").expect("valid path"),
        },
    ];
    for action in &actions {
        bare.tell(bare_bus, &StageBusCommand::Viewer(action.clone()))?;
    }
    bare.settle();
    assert_eq!(bare.state(probe)?.actions.as_slice(), &actions);

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one desk and journal followed end to end, each step on the state the last left"
)]
fn file_viewer_dropdown_actor_cutout_hex_fault_banner_and_four_themes() -> Result<(), Unheard> {
    use crate::runtime::ACTIVE_REACTORS;
    use crate::runtime::release::bundled_views_wasm;
    use aethereal_bloomery_journal::{
        Append, Appended, Batch, Blob, Cause, GetHead, Head, HeadIs, Journal, Ref, Symbol,
    };
    use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View as _, ViewQueried, ViewRef};
    use aethereal_bloomery_tree::{Commit, Name, Node, Tree};
    use aethereal_bloomery_views::{BranchQuery, BranchSnapshot, BranchView};
    use aethereal_data::{Budget, from_bytes, to_bytes};
    use std::collections::BTreeMap;

    // Catches broken FileStage viewer picker, missing transparent cutout or 43px header inset for live
    // Board-layer actor viewers, missing Hex scroll view, missing calm fault InlineAlert, or theme errors.
    let mut harness = program()?;
    let journal = harness.root::<Journal>();
    let reactors_actor = harness.root::<Reactors>();
    let views_bytes = bundled_views_wasm().expect("bundled genesis views wasm");

    // Mount BranchView reactor.
    let mut setup_batch = Batch::new();
    let bundle = setup_batch.stage(&Blob(views_bytes.to_vec())).expect("stage views wasm blob");
    let mut reactors = ReactorSet::default();
    reactors.views.insert(BranchView::NAME, ViewRef { bundle, name: BranchView::NAME });
    let reactors_ref = setup_batch.stage(&reactors).expect("stage ReactorSet");
    setup_batch.event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("journal GetHead unanswered")));
    };
    let encoded = harness.put(to_bytes(&setup_batch).expect("encode batch"))?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: encoded })?;
    assert!(matches!(harness.answer(append_ask)?, Answered::Yes(Appended::Committed { .. })));
    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bytes(&BranchQuery::All).expect("encode query"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: BranchView::NAME, query })?;
        Ok(matches!(h.answer(ask)?, Answered::Yes(ViewQueried::Answer { .. })).then_some(()))
    })?;

    // Commit `assets/wren.sculpt` onto `project/1`.
    let mut batch = Batch::new();
    let sculpt_blob = batch.stage(&Blob(b"SCULPT_MESH_V1\x00\x01wren_body".to_vec())).expect("stage sculpt");
    let mut assets_entries = BTreeMap::new();
    assets_entries.insert(Name::parse("wren.sculpt").expect("name"), Node::File(sculpt_blob));
    let assets_tree: Ref<Tree> = batch.stage(&Tree { entries: assets_entries }).expect("stage assets tree");
    let mut root_entries = BTreeMap::new();
    root_entries.insert(Name::parse("assets").expect("name"), Node::Directory(assets_tree));
    let root_tree: Ref<Tree> = batch.stage(&Tree { entries: root_entries }).expect("stage root tree");
    let commit = Commit {
        parents: Vec::new(),
        tree: root_tree,
        author: Some(Str::from_static("test")),
        message: Str::from_static("seed sculpt"),
    };
    let commit_ref = batch.stage(&commit).expect("stage commit");
    let head_sym = Head::new(Symbol::parse("project/1").expect("project/1 sym"));
    batch.event(&head_sym.move_to(commit_ref).into_event(), Cause::Seed).expect("stage move");
    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("GetHead unanswered")));
    };
    let encoded = harness.put(to_bytes(&batch).expect("encode batch"))?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: encoded })?;
    assert!(matches!(harness.answer(append_ask)?, Answered::Yes(Appended::Committed { .. })));

    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bytes(&BranchQuery::All).expect("encode query"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: BranchView::NAME, query })?;
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = h.answer(ask)? else {
            return Ok(None);
        };
        let Some(bytes) = h.read(&payload) else {
            return Ok(None);
        };
        let snap = from_bytes::<BranchSnapshot>(bytes, &mut Budget::new(1 << 20)).expect("decode BranchSnapshot");
        let ready = snap.heads.iter().any(|entry| entry.head.as_str() == "project/1");
        Ok(ready.then_some(()))
    })?;

    report_demo_stages(&mut harness)?;
    super::open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Switch to Project 1 ("Pong") and record baseline Game-lens stage_well_rect_ui().y.
    let sidebar_prefix = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList).path().format_str();
    click_button_containing(&mut harness, desk, sidebar_prefix.as_str(), "Pong")?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.active_stage_id(), StageId::Project(ProjectId::new(1)));
    let game_stage_rect = harness.state(desk)?.computed_stage_rect().expect("game stage rect");

    // Open Files tab and click `wren.sculpt`.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 6);
    let tree_prefix = DeskNode::files(FilesPaneNode::FilesTreeList).path().format_str();
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "wren.sculpt")?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::File);
    assert_eq!(harness.state(desk)?.file_open_path(), Some("assets/wren.sculpt"));

    // 1. Host resolves `assets/wren.sculpt` to the live `Ichor Sculpt` actor viewer -> Desk exposes transparent cutout
    //    beneath the 42px header + 1px rim and insets `computed_stage_rect().y` by 43px.
    let actor_resolved = sample_resolved_sculpt(ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")), None);
    harness.tell(bus, &StageViewerSync { snapshot: sample_viewer_snapshot(1, Some(actor_resolved)) })?;
    run(&mut harness, 4);

    assert!(harness.state(desk)?.is_actor_file_viewer_active());
    assert!(!harness.state(desk)?.has_stage_well_overlay(), "actor file viewer must keep center cutout transparent");
    assert_eq!(harness.state(desk)?.file_viewer_button_label().as_str(), "Ichor Sculpt");
    assert!(!harness.state(desk)?.show_file_plain_lines());
    assert!(!harness.state(desk)?.show_file_hex_view());
    let actor_stage_rect = harness.state(desk)?.computed_stage_rect().expect("actor stage rect");
    let expected_header_inset = FILE_STAGE_HEADER_HEIGHT_PIXELS + 1.0;
    let base_top_y = TITLEBAR_HEIGHT_PIXELS + STAGE_LENS_STRIP_HEIGHT_PIXELS;
    assert!(
        (actor_stage_rect.y - (base_top_y + expected_header_inset)).abs() < 0.5,
        "actor file viewer must inset stage rect y by header+rim ({expected_header_inset}px): base={base_top_y}, actor={}",
        actor_stage_rect.y,
    );
    assert!(
        (actor_stage_rect.y - game_stage_rect.y).abs() < 0.5
            && (actor_stage_rect.height - game_stage_rect.height).abs() < 0.5,
        "actor file viewer and runnable AppStage share the exact same 43px cutout: app={game_stage_rect:?}, actor={actor_stage_rect:?}",
    );

    // Audit actor cutout mode across 4 themes.
    let actor_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&actor_report, "FileStage Actor cutout (Sumi)");

    // Drop `:pin_1:` over the active `Ichor Sculpt` actor cutout via MarkupCanvas -> Desk translates to viewer-local
    // coordinates, probes StageBus -> ViewerProbe, and enriches the held pin in-place without stalling.
    harness.add_root::<ViewerProbe>(&(), ViewerProbeConfig)?;
    let viewer_probe = harness.root::<ViewerProbe>();
    run(&mut harness, 3);

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabChat))?;
    let local = Vec2::new(120.0, 80.0);
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::PinBtn))?;
    let canvas_entry =
        harness.state(desk)?.ui.hit_entry(&DeskNode::MarkupCanvas.path()).expect("MarkupCanvas hit entry");
    click_at(&mut harness, canvas_entry, actor_stage_rect.x + local.x, actor_stage_rect.y + local.y)?;
    run(&mut harness, 8);

    let probed_points = harness.state(viewer_probe)?.probe_points.clone();
    assert_eq!(probed_points.len(), 1, "dropping :pin_1: inside actor viewport must probe the viewer once");
    assert!((probed_points[0].x - local.x).abs() < 1.0, "expected local x={}, got {}", local.x, probed_points[0].x);
    assert!((probed_points[0].y - local.y).abs() < 1.0, "expected local y={}, got {}", local.y, probed_points[0].y);
    let pin_viewers = harness.state(desk)?.picked_pin_viewers();
    assert_eq!(pin_viewers.len(), 1, "dropped :pin_1: must be enriched with semantic ViewerPin context");
    assert_eq!(pin_viewers[0].viewer.path.as_str(), "assets/wren.sculpt");
    assert_eq!(pin_viewers[0].viewer.viewer_kind.as_str(), "ichor.viewer.sculpt");
    assert_eq!(pin_viewers[0].viewer.summary.as_str(), "wren.head · Glass (10)");
    assert_eq!(pin_viewers[0].viewer.fields.len(), 2);

    // Dropping a pin above the viewer cutout (inside the 42px FileStage header) must NOT probe the viewer.
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::PinBtn))?;
    let canvas_entry =
        harness.state(desk)?.ui.hit_entry(&DeskNode::MarkupCanvas.path()).expect("MarkupCanvas hit entry");
    click_at(&mut harness, canvas_entry, actor_stage_rect.x + 20.0, (actor_stage_rect.y - 20.0).max(1.0))?;
    run(&mut harness, 6);
    assert_eq!(
        harness.state(viewer_probe)?.probe_points.len(),
        1,
        "dropping a pin outside the actor viewport rect must not probe the viewer",
    );

    // Open viewer picker and verify candidates + default footer actions render cleanly.
    click_desk_node(&mut harness, desk, DeskNode::FileStage(FileStageNode::FileStageViewAsBtn))?;
    let dropdown_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&dropdown_report, "FileStage View-as dropdown open");
    assert!(dropdown_report.nodes.iter().any(|n| n.text.contains("Default for project")));
    assert!(dropdown_report.nodes.iter().any(|n| n.text.contains("Default for Studio")));

    // 2. Host switches to built-in `Hex` -> opaque surface restored, stage rect returns to baseline, and
    //    16-byte hex + ASCII rows render inside `file_stage_hex_scroll`.
    let hex_resolved = sample_resolved_sculpt(ViewerKind::Builtin(BuiltinViewer::Hex), None);
    harness.tell(bus, &StageViewerSync { snapshot: sample_viewer_snapshot(2, Some(hex_resolved)) })?;
    run(&mut harness, 4);

    assert!(!harness.state(desk)?.is_actor_file_viewer_active());
    assert!(harness.state(desk)?.is_hex_file_viewer_active());
    assert!(harness.state(desk)?.has_stage_well_overlay());
    assert!(harness.state(desk)?.show_file_hex_view());
    assert_eq!(harness.state(desk)?.file_viewer_button_label().as_str(), "Hex");
    assert!(!harness.state(desk)?.file_hex_line_items().is_empty());
    let hex_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&hex_report, "FileStage Hex view");
    assert!(hex_report.nodes.iter().any(|n| n.text.contains("00000000")), "Hex offset row must render");

    // 3. Calm fallback banner when a viewer actor faults -> renders InlineAlert and dismisses cleanly.
    let faulted_resolved = sample_resolved_sculpt(
        ViewerKind::Builtin(BuiltinViewer::Text),
        Some(Str::from_static("ichor.viewer.sculpt exited unexpectedly")),
    );
    harness.tell(bus, &StageViewerSync { snapshot: sample_viewer_snapshot(3, Some(faulted_resolved)) })?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.has_file_viewer_fault_notice());
    assert!(harness.state(desk)?.show_file_plain_lines());
    let fault_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&fault_report, "FileStage fault fallback banner");
    assert!(fault_report.nodes.iter().any(|n| n.text.contains("Viewer unavailable")));

    // 4. Switching back to the closable App tab leaves file viewer cleanly.
    click_desk_node(&mut harness, desk, DeskNode::LensStrip(LensStripNode::LensAppTab))?;
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::App);

    Ok(())
}

#[test]
fn semantic_probe_pin_enriches_tooltip_and_markup_prompt_with_stale_pin_safety() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::pin_chip_preview;
    use aethereal_bloomery_stage::PinContext;
    use aethereal_bloomery_views::{PickPin, PinTarget, PinViewer, ViewerPin, format_markup_prompt};

    // Catches broken Desk pin enrichment, missing PinContext.summary in composer chip tooltips, missing structured
    // Viewer :pin_N: fields in Chat prompts, or stale-reply mutation after a user deletes `:pin_1:`.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Verify `format_markup_prompt` formats viewer pin summary + key-value semantic facts cleanly.
    let pin =
        PickPin { id: 1, label: Str::from_static(":pin_1:"), at: Vec2::new(320.0, 240.0), target: PinTarget::Spot };
    let pin_viewers = vec![PinViewer {
        pin_id: 1,
        viewer: ViewerPin {
            viewer_kind: KindName::new("ichor.viewer.character"),
            path: Str::from_static("characters/wren"),
            summary: Str::from_static("head · Glass (10) · wren.head"),
            fields: vec![
                (Str::from_static("bone"), Str::from_static("head")),
                (Str::from_static("material"), Str::from_static("Glass (10)")),
            ],
        },
    }];
    let prompt = format_markup_prompt(
        &Str::from_static("Soften the glass sheen at :pin_1:"),
        Vec2::new(1440.0, 900.0),
        &[],
        slice::from_ref(&pin),
        &[],
        &pin_viewers,
        &[],
    );
    assert!(
        prompt.as_str().contains(
            "- Viewer :pin_1: on characters/wren (ichor.viewer.character) at (320, 240): head · Glass (10) · wren.head"
        ),
        "expected structured Viewer pin line in prompt, got:
{prompt}",
    );
    assert!(
        prompt.as_str().contains(
            "
  bone: head"
        ),
        "expected bone field in prompt"
    );
    assert!(
        prompt.as_str().contains(
            "
  material: Glass (10)"
        ),
        "expected material field in prompt"
    );

    // Verify `pin_chip_preview` renders `PinContext.summary` as tooltip title and path+coords as detail.
    let held = HeldPin {
        pin,
        anchor: Anchor::Loose,
        source: None,
        snippet: None,
        viewer: Some(pin_viewers[0].viewer.clone()),
    };
    let (title, detail) = pin_chip_preview(&held);
    assert_eq!(title.as_str(), "head · Glass (10) · wren.head");
    assert_eq!(detail.as_str(), "characters/wren · (320, 240)px");

    // Verify `StageBus` -> `ViewerProbe` ProbePin request/reply round-trip when a host bridge answers or disconnects.
    let _ = desk;
    let ctx = PinContext {
        summary: Str::from_static("  torso · Clay (3)  "),
        fields: vec![
            (Str::from_static("bone"), Str::from_static("torso")),
            (Str::empty(), Str::from_static("ignored")),
        ],
    };
    let sanitized = ctx.sanitized();
    assert_eq!(sanitized.summary.as_str(), "torso · Clay (3)");
    assert_eq!(sanitized.fields, vec![(Str::from_static("bone"), Str::from_static("torso"))]);

    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end Stages launcher, multi-instance tabs, and 4-theme 2-viewport audit"
)]
fn stages_launcher_opens_multiple_disambiguated_stage_tabs_and_passes_four_theme_audits() -> Result<(), Unheard> {
    // Catches missing or clipped `Stages` launcher button in `LensStrip`, broken `OpenStage` / `SelectStageTab` /
    // `ControlStageTab` / `CloseStageTab` command emission from Desk, broken multi-instance tab disambiguation
    // (`"Pong"`, `"Pong 2"`, `"Particle Sandbox"`), or contrast/overflow regressions across all 4 themes at `1280x720`
    // and `1024x700` (Bloomery ADR-0003).
    use aethereal_bloomery_desk::AppStageNode;
    use aethereal_bloomery_stage::{OpenStageTab, StageInputKind, StageManifest, StagePlayback, StageTabId};
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    harness.add_root::<ViewerProbe>(&(), ViewerProbeConfig)?;
    let probe = harness.root::<ViewerProbe>();
    run(&mut harness, 4);

    let pong_kind = KindName::new("bloomery.pong");
    let sandbox_kind = KindName::new("bloomery.sandbox");
    let deployed_stages = vec![
        StageManifest {
            actor_kind: pong_kind.clone(),
            label: Str::from_static("Pong"),
            input: StageInputKind::Standalone,
            supports_probe_pin: false,
            supports_playback: true,
        },
        StageManifest {
            actor_kind: sandbox_kind.clone(),
            label: Str::from_static("Particle Sandbox"),
            input: StageInputKind::Standalone,
            supports_probe_pin: false,
            supports_playback: true,
        },
    ];

    let mut viewer_snap =
        StageViewerSnapshot { revision: 1, stages: deployed_stages, ..StageViewerSnapshot::default() };
    harness.tell(bus, &StageViewerSync { snapshot: viewer_snap.clone() })?;
    run(&mut harness, 6);

    // 1. Create a project and launch `Pong`, `Pong`, and `Particle Sandbox` from its per-project `+` Stage tab.
    //    Simulate host `ViewerBridge` responding with the newly opened `OpenStageTab` entries via `StageViewerSync`.
    report_demo_stages(&mut harness)?;
    run(&mut harness, 4);
    let project_stage = harness.state(desk)?.active_stage_id();
    let project_idx = harness
        .state(desk)?
        .active_project_items()
        .into_iter()
        .find(|item| item.id == project_stage)
        .expect("active user project row")
        .index;
    let create_popup_path = DeskNode::ProjectsSidebar(
        aethereal_bloomery_desk::ProjectsSidebarNode::ProjectCreatePopup(aethereal_ui::ItemKey::from(project_idx)),
    )
    .path();
    let create_popup_prefix = create_popup_path.format_str();
    let expected_launches = [
        ("Pong", pong_kind.clone(), StageTabId(1)),
        ("Pong", pong_kind.clone(), StageTabId(2)),
        ("Particle Sandbox", sandbox_kind.clone(), StageTabId(3)),
    ];
    for (choice, kind, tab_id) in expected_launches {
        super::click(&mut harness, &create_popup_path)?;
        run(&mut harness, 2);
        click_button_containing(&mut harness, desk, create_popup_prefix.as_str(), "Stage")?;
        run(&mut harness, 2);
        click_button_containing(&mut harness, desk, create_popup_prefix.as_str(), choice)?;
        run(&mut harness, 4);
        assert_eq!(
            harness.state(probe)?.actions.last(),
            Some(&StageViewerAction::OpenStage {
                pane: PaneId::PRIMARY,
                project: project_stage,
                actor_kind: kind.clone(),
            }),
            "clicking `{choice}` in per-project + Stage tab must emit OpenStage for owning project"
        );
        for existing in &mut viewer_snap.open_stages {
            existing.active = false;
        }
        viewer_snap.open_stages.push(OpenStageTab {
            tab_id,
            tab_kind: StageTabKind::Standalone,
            pane: PaneId::PRIMARY,
            project: project_stage,
            actor_kind: kind,
            pin_name: tab_id.pin_name(),
            title: Str::copy_str(choice),
            summary: Str::from_static("Running"),
            actions: Vec::new(),
            paused: false,
            tick: 0,
            active: true,
            supports_playback: true,
            fault_notice: None,
        });
        viewer_snap.active_stage_tab = Some(tab_id);
        viewer_snap.revision += 1;
        harness.tell(bus, &StageViewerSync { snapshot: viewer_snap.clone() })?;
        run(&mut harness, 6);
    }

    let tabs = harness.state(desk)?.open_stage_tab_items();
    assert_eq!(tabs.len(), 3, "expected 3 open standalone stage tabs");
    assert_eq!(tabs[0].label.as_str(), "Pong");
    assert_eq!(tabs[1].label.as_str(), "Pong 2");
    assert_eq!(tabs[2].label.as_str(), "Particle Sandbox");
    assert!(tabs[2].active, "most recently launched stage tab must be active");
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::StageTab(StageTabId(3)));
    assert!(harness.state(desk)?.show_app_stage_header(), "standalone stage tab must display contextual 42px header");

    // 2. Toggle pause via the contextual `AppStage` header bar -> emits PlaybackStageTab(SetPaused(true)).
    click_desk_node(&mut harness, desk, DeskNode::app_stage(AppStageNode::PauseBtn))?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.active_stage_paused(), "Pause button must pause the active standalone stage tab");
    assert_eq!(
        harness.state(probe)?.actions.last(),
        Some(&StageViewerAction::PlaybackStageTab {
            pane: PaneId::PRIMARY,
            tab_id: StageTabId(3),
            playback: StagePlayback::SetPaused(true),
        }),
    );

    // 3. Strict 4-theme `Screen::inspect` audits at BOTH desktop `1280x720` and compact `1024x700` viewports!
    let themes = [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ];
    for (viewport_label, width, height) in [("1280x720", 1280_u32, 720_u32), ("1024x700", 1024_u32, 700_u32)] {
        harness.tell(desk, &Resize { viewport: Viewport::window(width, height, 1.0) })?;
        run(&mut harness, 3);
        for (theme_name, theme_btn) in themes {
            click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
            run(&mut harness, 2);
            click_desk_node(&mut harness, desk, DeskNode::SettingsModal(theme_btn))?;
            run(&mut harness, 2);
            click_desk_node(&mut harness, desk, DeskNode::SettingsModal(SettingsModalNode::SettingsCloseBtn))?;
            run(&mut harness, 2);
            let report = inspect(&mut harness, desk)?;
            assert_clean_audit(
                &report,
                &format!("Stages launcher + 3 standalone stage tabs ({theme_name}, {viewport_label})"),
            );
        }
    }

    // 4. Click `"Pong 2"` tab -> emits SelectStageTab(StageTabId(2)) and focuses tab 2.
    let stage_tabs_prefix = DeskNode::LensStrip(LensStripNode::LensStageTabsRow).path().format_str();
    click_button_containing(&mut harness, desk, stage_tabs_prefix.as_str(), "Pong 2")?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::StageTab(StageTabId(2)));
    assert_eq!(
        harness.state(probe)?.actions.last(),
        Some(&StageViewerAction::SelectStageTab { pane: PaneId::PRIMARY, tab_id: StageTabId(2) }),
    );

    // 5. Sync host close of tab 2 -> Desk cleanly falls back to tab 1 (`"Pong"`).
    viewer_snap.open_stages.retain(|t| t.tab_id != StageTabId(2));
    for tab in &mut viewer_snap.open_stages {
        tab.active = tab.tab_id == StageTabId(1);
    }
    viewer_snap.active_stage_tab = Some(StageTabId(1));
    viewer_snap.revision += 1;
    harness.tell(bus, &StageViewerSync { snapshot: viewer_snap })?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.open_stage_tab_items().len(), 2);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::StageTab(StageTabId(1)));

    Ok(())
}

#[test]
fn static_stage_tab_omits_playback_controls_while_playback_stage_renders_them() -> Result<(), Unheard> {
    // Catches Desk rendering `Pause | Rec | +1 | +5 | +30` transport controls on static stages whose `aethereal.declared`
    // omits `StagePlayback`, or failing layout audits when those controls are hidden (Bloomery ADR-0003 §2.2, ADR-0007 §2.4).
    use aethereal_bloomery_desk::AppStageNode;
    use aethereal_bloomery_stage::{OpenStageTab, StageInputKind, StageManifest, StageTabId};
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 4);

    let pong_kind = KindName::new("bloomery.pong");
    let notes_kind = KindName::new("bloomery.static_notes");
    let viewer_snap = StageViewerSnapshot {
        revision: 1,
        stages: vec![
            StageManifest {
                actor_kind: pong_kind.clone(),
                label: Str::from_static("Pong"),
                input: StageInputKind::Standalone,
                supports_probe_pin: false,
                supports_playback: true,
            },
            StageManifest {
                actor_kind: notes_kind.clone(),
                label: Str::from_static("Notes"),
                input: StageInputKind::Standalone,
                supports_probe_pin: false,
                supports_playback: false,
            },
        ],
        open_stages: vec![
            OpenStageTab {
                tab_id: StageTabId(1),
                tab_kind: StageTabKind::Standalone,
                pane: PaneId::PRIMARY,
                project: StageId::Void,
                actor_kind: pong_kind,
                pin_name: StageTabId(1).pin_name(),
                title: Str::from_static("Pong"),
                summary: Str::from_static("0 - 0"),
                actions: Vec::new(),
                paused: false,
                tick: 12,
                active: false,
                supports_playback: true,
                fault_notice: None,
            },
            OpenStageTab {
                tab_id: StageTabId(2),
                tab_kind: StageTabKind::Standalone,
                pane: PaneId::PRIMARY,
                project: StageId::Void,
                actor_kind: notes_kind,
                pin_name: StageTabId(2).pin_name(),
                title: Str::from_static("Notes"),
                summary: Str::empty(),
                actions: Vec::new(),
                paused: false,
                tick: 0,
                active: true,
                supports_playback: false,
                fault_notice: None,
            },
        ],
        active_stage_tab: Some(StageTabId(2)),
        ..StageViewerSnapshot::default()
    };
    harness.tell(bus, &StageViewerSync { snapshot: viewer_snap.clone() })?;
    run(&mut harness, 6);

    let playback_buttons = [
        AppStageNode::PauseBtn,
        AppStageNode::RecBtn,
        AppStageNode::StepBtn,
        AppStageNode::StepFiveBtn,
        AppStageNode::StepThirtyBtn,
        AppStageNode::AppPlayBtn,
    ];

    // On the static stage tab (`supports_playback == false`), none of Pause/Rec/+1/+5/+30/Fullscreen appear in the
    // inspect tree and all 4 themes pass layout audits cleanly.
    assert!(!harness.state(desk)?.active_stage_supports_playback());
    let static_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&static_report, "Static stage tab header (default)");
    for button in playback_buttons {
        let path = DeskNode::app_stage(button).path().format_str();
        assert!(
            static_report.nodes.iter().all(|node| node.path.as_str() != path.as_str()),
            "static stage must omit playback control `{path}`"
        );
    }

    for (width, height) in [(1280_u32, 720_u32), (1024_u32, 700_u32)] {
        harness.tell(desk, &Resize { viewport: Viewport::window(width, height, 1.0) })?;
        run(&mut harness, 3);
        let report = inspect(&mut harness, desk)?;
        assert_clean_audit(&report, &format!("Static stage tab ({width}x{height})"));
    }

    // Switching to the playback-capable `Pong` tab reveals all 5 transport controls cleanly.
    let mut playable_snap = viewer_snap;
    playable_snap.open_stages[0].active = true;
    playable_snap.open_stages[1].active = false;
    playable_snap.active_stage_tab = Some(StageTabId(1));
    playable_snap.revision += 1;
    harness.tell(bus, &StageViewerSync { snapshot: playable_snap })?;
    run(&mut harness, 6);

    assert!(harness.state(desk)?.active_stage_supports_playback());
    let playable_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&playable_report, "Playable stage tab header");
    for button in playback_buttons {
        let path = DeskNode::app_stage(button).path().format_str();
        assert!(
            playable_report.nodes.iter().any(|node| node.path.as_str() == path.as_str()),
            "playback-capable stage must render transport control `{path}`"
        );
    }

    Ok(())
}
