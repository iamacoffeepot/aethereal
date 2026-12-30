//! `UiSandbox` and `Screen::inspect` invariant tests for Desk's Domain Review Cards inside `ReviewStage`:
//! real on-demand `Journal` PNG blob loading, visual Before/After contact sheets + click-to-zoom `Lightbox`,
//! quantitative metric delta strip, collapsible `CritiqueCard` `Disclosure` rows, restrained Audio A/B controls,
//! and `SegmentedControl` Review/Diff switching across all 4 `WorkbenchTheme` palettes (`Sumi`, `Obsidian`, `Kuro`,
//! `Washi`).

use super::{click, key, program, report_demo_stages, run};
use crate::Desk;
use crate::tests::{Bench, desk_of};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{
    DeskNode, QueuePaneNode, ReviewDomainCardsNode, ReviewStageNode, RightPanelNode, SettingsModalNode, TitlebarNode,
};
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, Ref};
use aethereal_bloomery_stage::{
    AttentionSummary, AudioComparison, CostSummary, DomainReviewAttached, DomainReviewCard, MergeStatus,
    PatchDiffStats, QueuedPatch, ReviewCritique, ReviewDomain, ReviewMetric, StageBus, StageQueueSync,
    VisualComparison,
};
use aethereal_bloomery_swarm::{
    MustFixItem, PanelVerdict, VerdictKind, adversarial_code_reviewer, portrait_autopsy_panel,
};
use aethereal_data::{Str, to_bytes};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{
    InspectScreen, ItemKey, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected, Segment,
};
use aethereal_window::KeyEvent;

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

fn click_desk_node(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, node: DeskNode) -> Result<(), Unheard> {
    let _ = send_sandbox(harness, desk, SandboxAction::ClickPath { path: node.path().format_str() })?;
    Ok(())
}

fn click_button_containing(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    needle: &str,
) -> Result<aethereal_ui::SandboxInputApplied, Unheard> {
    let report = inspect(harness, desk)?;
    let button_path = report
        .nodes
        .iter()
        .filter(|node| node.interactive && !node.is_scroll && node.text.contains(needle))
        .max_by_key(|node| node.path.len())
        .unwrap_or_else(|| panic!("expected interactive non-scroll button containing `{needle}`"))
        .path
        .clone();
    send_sandbox(harness, desk, SandboxAction::ClickPath { path: button_path })
}

fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

fn encode_test_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xffff_ffff;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xedb8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &byte in data {
            s1 = (s1 + u32::from(byte)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        (s2 << 16) | s1
    }

    fn push_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
        out.extend_from_slice(&(u32::try_from(data.len()).unwrap_or(0)).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(&kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let mut row = Vec::with_capacity(1 + usize::try_from(width).unwrap_or(0) * 4);
    row.push(0);
    for _ in 0..width {
        row.extend_from_slice(&rgba);
    }
    let mut raw = Vec::with_capacity(row.len() * usize::try_from(height).unwrap_or(0));
    for _ in 0..height {
        raw.extend_from_slice(&row);
    }
    let len16 = u16::try_from(raw.len()).unwrap_or(0);
    let mut zlib = Vec::new();
    zlib.push(0x78);
    zlib.push(0x01);
    zlib.push(0x01);
    zlib.extend_from_slice(&len16.to_le_bytes());
    zlib.extend_from_slice(&(!len16).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8);
    ihdr.push(6);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);

    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    push_chunk(&mut png, *b"IHDR", &ihdr);
    push_chunk(&mut png, *b"IDAT", &zlib);
    push_chunk(&mut png, *b"IEND", &[]);
    png
}

struct StagedReviewBlobs {
    before_png: Ref<Blob>,
    after_png: Ref<Blob>,
    before_audio: Ref<Blob>,
    after_audio: Ref<Blob>,
}

fn stage_review_blobs_in_journal(harness: &mut Harness<Bench>) -> Result<StagedReviewBlobs, Unheard> {
    let journal = harness.root::<Journal>();
    let head_ask = harness.ask(journal, &GetHead)?;
    harness.settle();
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("GetHead unanswered")));
    };

    let mut batch = Batch::new();
    let before_png = batch
        .stage(&Blob(encode_test_png(16, 12, [52, 78, 118, 255])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let after_png = batch
        .stage(&Blob(encode_test_png(16, 12, [214, 146, 74, 255])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let before_audio =
        batch.stage(&Blob(b"RIFF-before-mix".to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let after_audio =
        batch.stage(&Blob(b"RIFF-after-mix".to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let blobs = StagedReviewBlobs { before_png, after_png, before_audio, after_audio };
    let attached = DomainReviewAttached {
        patch_id: Some(7),
        branch: Str::from_static("branch/desk-turntable"),
        commit: None,
        card: build_sample_card(&blobs),
    };
    batch.event(&attached, Cause::Seed).map_err(|why| Unheard::Program(format!("{why}")))?;

    let bytes = to_bytes(&batch).map_err(|why| Unheard::Program(format!("{why}")))?;
    let handle = harness.put(bytes)?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: handle })?;
    harness.settle();
    match harness.answer(append_ask)? {
        Answered::Yes(Appended::Committed { .. }) => Ok(blobs),
        other => Err(Unheard::Program(format!("stage blobs append failed: {other:?}"))),
    }
}

fn build_sample_card(blobs: &StagedReviewBlobs) -> DomainReviewCard {
    let portrait_verdict = PanelVerdict {
        kind: VerdictKind::Pass,
        pass_votes: 3,
        rework_votes: 0,
        taste_fork_votes: 0,
        must_fix: Vec::new(),
        do_not_regress: vec![Str::from_static("Binocular eye convergence"), Str::from_static("Chin cast shadow")],
    };
    let code_verdict = PanelVerdict {
        kind: VerdictKind::Rework,
        pass_votes: 0,
        rework_votes: 1,
        taste_fork_votes: 0,
        must_fix: vec![MustFixItem {
            location: Str::from_static("src/shader.wgsl:42"),
            observable_defect: Str::from_static("Specular lobe clips highlights under dusk lighting"),
            concrete_fix_target: Str::from_static("Clamp roughness floor to 0.18 in rim term"),
        }],
        do_not_regress: Vec::new(),
    };

    DomainReviewCard {
        title: Str::from_static("5-View Character Turntable & Mix"),
        domain: ReviewDomain::Visual,
        summary: Str::from_static(
            "Updated upper-lid shadow depth, trimmed mesh density, and balanced footstep foley tail.",
        ),
        comparisons: vec![VisualComparison {
            label: Str::from_static("Front / Three-Quarter / Profile Sheet"),
            before_blob: Some(blobs.before_png),
            after_blob: blobs.after_png,
            diff_note: Str::from_static("Cleaner 3-value shadow planes across jawline and collar"),
            width_pixels: 1280,
            height_pixels: 720,
        }],
        metrics: vec![
            ReviewMetric {
                name: Str::from_static("Frame Time"),
                unit: Str::from_static("ms"),
                before: Some(0.92),
                after: 0.78,
                higher_is_better: false,
                budget_limit: Some(1.2),
            },
            ReviewMetric {
                name: Str::from_static("VRAM"),
                unit: Str::from_static("MB"),
                before: Some(40.0),
                after: 41.2,
                higher_is_better: false,
                budget_limit: Some(64.0),
            },
            ReviewMetric {
                name: Str::from_static("Loudness"),
                unit: Str::from_static("LUFS"),
                before: None,
                after: -14.2,
                higher_is_better: true,
                budget_limit: Some(-16.0),
            },
        ],
        critiques: vec![
            ReviewCritique::from_panel_verdict(&portrait_autopsy_panel(), &portrait_verdict),
            ReviewCritique::from_panel_verdict(&adversarial_code_reviewer(), &code_verdict),
        ],
        audio_ab: Some(AudioComparison {
            label: Str::from_static("Grand Piano & Foley Mix"),
            before_audio: Some(blobs.before_audio),
            after_audio: blobs.after_audio,
            duration_millis: 4200,
            format: Str::from_static("wav"),
        }),
    }
}

fn sample_domain_review_patch(blobs: &StagedReviewBlobs) -> QueuedPatch {
    let card = build_sample_card(blobs);

    QueuedPatch {
        id: 7,
        stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
        title: Str::from_static("Character turntable & audio polish"),
        summary: Str::from_static("Refines character lighting, mesh budget, and stereo reverb tail."),
        branch: aethereal_bloomery_stage::HeadRef::Branch(Str::from_static("desk-turntable")),
        files_touched: Str::from_static("2 files"),
        merge_status: MergeStatus::Clean,
        merge_error: Str::empty(),
        previewing: false,
        diff_stats: PatchDiffStats { files: 2, added: 38, removed: 14 },
        diff_lines: vec![
            Str::from_static("diff --git a/src/shader.wgsl b/src/shader.wgsl"),
            Str::from_static("@@ -10,2 +10,3 @@"),
            Str::from_static("-let rim = 0.45;"),
            Str::from_static("+let rim = 0.25;"),
        ],
        cost: CostSummary::default(),
        attention: AttentionSummary::default(),
        review_cards: vec![card],
    }
}

fn verify_all_workbench_themes_audit_cleanly(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
) -> Result<(), Unheard> {
    let themes = [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ];
    for (label, theme_btn) in themes {
        click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        click_desk_node(harness, desk, DeskNode::settings(theme_btn))?;
        key(
            harness,
            KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
        )?;
        run(harness, 2);

        let report = inspect(harness, desk)?;
        let domain_cards_path =
            DeskNode::ReviewStage(ReviewStageNode::ReviewDomainCards(ReviewDomainCardsNode::ReviewDomainCards))
                .path()
                .format_str();
        assert!(
            report.nodes.iter().any(|node| node.path == domain_cards_path),
            "{label}: ReviewDomainCards container must be mounted and visible",
        );
        assert_clean_audit(&report, &format!("{label} ReviewStage with full DomainReviewCard"));
    }
    Ok(())
}

fn verify_domain_review_interactions(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    // 1. Click After visual frame -> opens unified Lightbox with Before/After deck, supports zoom & stepping, audits cleanly, Escape closes it.
    let zoom_applied = click_button_containing(harness, desk, "After")?;
    assert!(zoom_applied.applied, "After visual frame click must apply: {zoom_applied:?}");
    {
        let lb = &harness.state(desk)?.review_lightbox;
        assert!(lb.is_open(), "Clicking visual frame must open Lightbox");
        assert!(lb.len() >= 2, "Review Lightbox must load both Before and After sheets for stepping");
        assert_eq!(lb.active_index, 1, "Clicking After must open on the After sheet");
    }
    assert_clean_audit(&inspect(harness, desk)?, "ReviewStage with Lightbox open");

    let _ = send_sandbox(
        harness,
        desk,
        SandboxAction::Key { code: Str::from_static("Equal"), key: Str::from_static("+") },
    )?;
    assert!(harness.state(desk)?.review_lightbox.zoom > 1.0, "+ shortcut must zoom in inside Review Lightbox");

    let _ = send_sandbox(
        harness,
        desk,
        SandboxAction::Key { code: Str::from_static("ArrowLeft"), key: Str::from_static("ArrowLeft") },
    )?;
    assert_eq!(harness.state(desk)?.review_lightbox.active_index, 0, "ArrowLeft must step from After to Before sheet");

    key(
        harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(harness, 2);
    assert!(!harness.state(desk)?.review_lightbox.is_open(), "Escape must close Lightbox");

    // 2. Scroll down inside review_diff_scroll and expand a CritiqueCard Disclosure.
    let _ = send_sandbox(
        harness,
        desk,
        SandboxAction::WheelAt {
            at: aethereal_math::Vec2::new(400.0, 320.0),
            delta: aethereal_math::Vec2::new(0.0, 120.0),
        },
    )?;
    let toggle_applied = click_button_containing(harness, desk, "Adversarial Code & Build Reviewer")?;
    assert!(
        toggle_applied.applied && toggle_applied.raised_events >= 1,
        "Disclosure click must raise toggle event: {toggle_applied:?}",
    );
    let cards_after_toggle = harness.state(desk)?.review_domain_card_items();
    assert!(cards_after_toggle[0].critiques[1].open, "critique[1].open must be true after clicking Disclosure");
    let after_toggle = inspect(harness, desk)?;
    assert!(
        after_toggle.nodes.iter().any(|node| node.text.contains("Specular lobe clips highlights")),
        "Expanding critique Disclosure must reveal concrete must_fix findings",
    );
    assert_clean_audit(&after_toggle, "ReviewStage with expanded CritiqueCard Disclosure");

    // 3. Click Audio A/B buttons (Play A -> Play B -> Stop) and verify clean audit.
    let _ = send_sandbox(
        harness,
        desk,
        SandboxAction::WheelAt {
            at: aethereal_math::Vec2::new(400.0, 320.0),
            delta: aethereal_math::Vec2::new(0.0, 420.0),
        },
    )?;
    let play_a = click_button_containing(harness, desk, "Play A (Before)")?;
    assert!(play_a.applied, "Play A click must apply: {play_a:?}");
    assert_clean_audit(&inspect(harness, desk)?, "ReviewStage with Play A active");

    let play_b = click_button_containing(harness, desk, "Play B (After)")?;
    assert!(play_b.applied, "Play B click must apply: {play_b:?}");
    assert_clean_audit(&inspect(harness, desk)?, "ReviewStage with Play B active");

    let stop_applied = click_button_containing(harness, desk, "Stop")?;
    assert!(stop_applied.applied, "Stop click must apply: {stop_applied:?}");
    assert_clean_audit(&inspect(harness, desk)?, "ReviewStage after audio Stop");

    // 4. Switch SegmentedControl to Diff mode and verify Merge & Discard remain intact.
    let diff_applied = click_button_containing(harness, desk, "Diff")?;
    assert!(diff_applied.applied, "Diff segment click must apply: {diff_applied:?}");
    assert!(!harness.state(desk)?.show_review_domain_cards(), "Diff segment must hide domain cards");
    let diff_report = inspect(harness, desk)?;
    assert_clean_audit(&diff_report, "ReviewStage in Diff segment mode");
    assert!(
        diff_report
            .nodes
            .iter()
            .any(|node| node.path == DeskNode::ReviewStage(ReviewStageNode::ReviewMergeBtn).path().format_str()),
        "Merge button must remain intact",
    );
    assert!(
        diff_report
            .nodes
            .iter()
            .any(|node| node.path == DeskNode::ReviewStage(ReviewStageNode::ReviewDiscardBtn).path().format_str()),
        "Discard button must remain intact",
    );
    Ok(())
}

#[test]
fn desk_domain_review_card_renders_cleanly_across_all_themes_and_interactive_controls() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    let blobs = stage_review_blobs_in_journal(&mut harness)?;
    let patch = sample_domain_review_patch(&blobs);
    let sync = StageQueueSync { patches: vec![patch], ..StageQueueSync::default() };
    harness.tell(bus, &sync)?;
    run(&mut harness, 3);

    // Open Queue tab and click into the patch review surface.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    let queue_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&queue_report, "Queue tab with domain review badge");

    let patch_card = DeskNode::queue(QueuePaneNode::PatchesList).path().child(Segment::Item(ItemKey::new(7)));
    let patch_trigger = patch_card.child(Segment::Place(0)).child(Segment::Place(0));
    click(&mut harness, &patch_trigger)?;
    // Allow Desk's on-demand Journal::ReadArtifact asks for the selected patch's PNGs to settle.
    harness.settle();
    run(&mut harness, 3);

    assert!(harness.state(desk)?.review_has_domain_cards(), "Review surface must expose domain cards");
    assert!(harness.state(desk)?.show_review_domain_cards(), "Review mode must default to showing domain cards");
    let loaded_cards = harness.state(desk)?.review_domain_card_items();
    assert!(loaded_cards[0].comparisons[0].before_ready, "Before PNG must load on demand from Journal");
    assert!(loaded_cards[0].comparisons[0].after_ready, "After PNG must load on demand from Journal");

    verify_all_workbench_themes_audit_cleanly(&mut harness, desk)?;
    verify_domain_review_interactions(&mut harness, desk)
}

fn max_visible_target_line(report: &ScreenInspected) -> Option<u32> {
    report
        .nodes
        .iter()
        .filter(|node| node.visibility == aethereal_ui::NodeVisibility::Full)
        .filter_map(|node| {
            let tail = node.text.as_str().split("studio_review_target_").nth(1)?;
            let digits: String = tail.chars().take(4).collect();
            digits.parse::<u32>().ok()
        })
        .max()
}

fn stage_large_omitted_tree(
    harness: &mut Harness<Bench>,
) -> Result<(Ref<aethereal_bloomery_tree::Commit>, Ref<aethereal_bloomery_tree::Tree>), Unheard> {
    use aethereal_bloomery_journal::HeadMoved;
    use aethereal_bloomery_tree::{Commit, Name, Node, Tree};
    use aethereal_bloomery_views::MAIN_SOURCE;
    use aethereal_data::text;
    use core::fmt::Write as _;
    use std::collections::BTreeMap;

    let journal = harness.root::<Journal>();
    let head_ask = harness.ask(journal, &GetHead)?;
    harness.settle();
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("GetHead unanswered")));
    };

    let mut large_lib = String::new();
    for line in 1..=1150 {
        let _ = writeln!(large_lib, "pub fn studio_review_target_{line:04}() -> u32 {{ {line} + 42 }}");
    }
    assert!(large_lib.len() > 40 * 1024, "large src/lib.rs must exceed 32 KiB cap");

    let mut batch = Batch::new();
    let base_tree = batch.stage(&Tree::new(BTreeMap::new())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let base_commit = batch
        .stage(&Commit { tree: base_tree, parents: Vec::new(), message: text!("empty main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;

    let mut src_entries = BTreeMap::new();
    let main_blob =
        batch.stage(&Blob(b"fn main() { let _ = 1; }\n".to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    src_entries.insert(Name::parse("main.rs").expect("name"), Node::File(main_blob));
    let lib_blob = batch.stage(&Blob(large_lib.into_bytes())).map_err(|why| Unheard::Program(format!("{why}")))?;
    src_entries.insert(Name::parse("lib.rs").expect("name"), Node::File(lib_blob));
    for idx in 1..=8_u32 {
        let content = format!("pub const EXTRA_{idx}: u32 = {idx};\n");
        let blob = batch.stage(&Blob(content.into_bytes())).map_err(|why| Unheard::Program(format!("{why}")))?;
        let fname = format!("extra_{idx:02}.rs");
        src_entries.insert(Name::parse(&fname).expect("name"), Node::File(blob));
    }

    let src_dir = batch.stage(&Tree::new(src_entries)).map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_tree = batch
        .stage(&Tree::new(BTreeMap::from([(Name::parse("src").expect("name"), Node::Directory(src_dir))])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_commit = batch
        .stage(&Commit { tree: patch_tree, parents: vec![base_commit], message: text!("add large lib"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    batch
        .event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: base_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;

    let bytes = to_bytes(&batch).map_err(|why| Unheard::Program(format!("{why}")))?;
    let handle = harness.put(bytes)?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: handle })?;
    harness.settle();
    assert!(matches!(harness.answer(append_ask)?, Answered::Yes(Appended::Committed { .. })));
    Ok((patch_commit, patch_tree))
}

fn enqueue_large_omitted_patch(harness: &mut Harness<Bench>) -> Result<u64, Unheard> {
    use aethereal_bloomery_journal::Seq;
    use aethereal_bloomery_journal::{ProjectId, StageId};
    use aethereal_bloomery_programs::{EnqueuePatch, PatchEnqueued};
    use aethereal_data::{Budget, from_bytes, text};
    use aethereal_tools::{CallTool, Called, Caller, ListTools, ToolSpec, Tools};

    let (patch_commit, patch_tree) = stage_large_omitted_tree(harness)?;
    let tools = harness.root::<Tools>();
    let mut diff_lines = vec![
        Str::from_static("diff --git a/src/main.rs b/src/main.rs"),
        Str::from_static("@@ -0,0 +1,1 @@"),
        Str::from_static("+fn main() { let _ = 1; }"),
        Str::from_static("diff --git a/src/lib.rs b/src/lib.rs"),
        Str::from_static("@@ -0,0 +0,0 @@ (+1150 -0 lines — diff omitted for size)"),
    ];
    for idx in 1..=8_u32 {
        diff_lines.push(text!("diff --git a/src/extra_{idx:02}.rs b/src/extra_{idx:02}.rs"));
        diff_lines.push(Str::from_static("@@ -0,0 +0,0 @@ (+1 -0 lines — diff omitted for size)"));
    }

    let list_ask = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(sheets) = harness.answer(list_ask)? else {
        return Err(Unheard::Program(String::from("ListTools unanswered")));
    };
    let enqueue_input = EnqueuePatch {
        stage: Some(StageId::Project(ProjectId::new(1))),
        title: Str::from_static("Add large lib.rs module"),
        summary: Str::from_static("Adds 1,150-line src/lib.rs plus supporting modules."),
        branch: Str::from_static("branch/large-lib"),
        crate_dir: Str::from_static("src"),
        commit: patch_commit,
        tree: patch_tree,
        build: Seq::ZERO,
        pin: None,
        files_touched: Str::from_static("10 files"),
        files_changed: 10,
        added_lines: 1159,
        removed_lines: 0,
        diff_lines,
        cost_ledger_text: None,
        cost_survey_text: None,
        attention_report_json: None,
        baseline_attention_json: None,
        discharge_ledger_json: None,
        attention_config_toml: None,
        discharges: Vec::new(),
    };
    let enqueue_bytes = to_bytes(&enqueue_input).map_err(|why| Unheard::Program(format!("{why}")))?;
    let enqueue_handle = harness.put(enqueue_bytes)?;
    let enqueue_ask = harness.ask(
        tools,
        &CallTool {
            caller: Caller::Owner,
            revision: sheets.revision,
            tool: Str::from_static(EnqueuePatch::NAME),
            input: enqueue_handle,
        },
    )?;
    harness.settle();
    match harness.answer(enqueue_ask)? {
        Answered::Yes(Called::Output(out)) => {
            let raw = harness.read(&out).expect("enqueue output readable");
            let mut budget = Budget::new(1 << 20);
            match from_bytes::<PatchEnqueued>(raw, &mut budget).expect("decode PatchEnqueued") {
                PatchEnqueued::Queued { patch_id, .. } => Ok(patch_id),
                other @ PatchEnqueued::NeedsAttention { .. } => panic!("expected Queued, got {other:?}"),
            }
        }
        other => panic!("enqueue_patch failed: {other:?}"),
    }
}

#[test]
fn desk_review_stage_auto_loads_large_omitted_file_diff_scrolls_pins_and_clears_cache() -> Result<(), Unheard> {
    // Catches large (>1,100-line, >40 KiB) omitted files failing to auto-load from Journal into ReviewStage,
    // failing to scroll smoothly to deep lines via `WheelAt`, failing `:review/<file>:L<num>:` pinning on loaded lines,
    // missing manual `Load full diff` past the 8-file auto-load cap, or leaking cached diff lines on Review close.
    use crate::tests::program_with_queue_bridge;
    use aethereal_bloomery_desk::LensStripNode;

    let mut harness = program_with_queue_bridge()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let patch_id = enqueue_large_omitted_patch(&mut harness)?;
    run(&mut harness, 3);

    // Open Queue tab and click into the queued patch -> auto-loads src/lib.rs + first 7 omitted extra files (cap = 8).
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    let patch_card = DeskNode::queue(QueuePaneNode::PatchesList).path().child(Segment::Item(ItemKey::new(patch_id)));
    let patch_trigger = patch_card.child(Segment::Place(0)).child(Segment::Place(0));
    click(&mut harness, &patch_trigger)?;
    harness.settle();
    run(&mut harness, 4);

    // 1. Verify full 1,150-line diff auto-loaded into ReviewStage while the 9th omitted file shows an explicit button.
    let rows_after_open = harness.state(desk)?.review_collapsible_rows();
    let lib_line_950 = rows_after_open
        .iter()
        .find(|row| row.file_path.as_str() == "src/lib.rs" && row.line_number == Some(950))
        .expect("line 950 of 1,150-line src/lib.rs must auto-load on open");
    assert!(lib_line_950.can_pin && lib_line_950.text.as_str().contains("studio_review_target_0950"));
    assert_eq!(harness.state(desk)?.review_loaded_diff_file_count(), 8, "auto-load caps at 8 omitted files");
    let ninth_loader = rows_after_open
        .iter()
        .find(|row| row.file_path.as_str() == "src/extra_08.rs" && row.load_row.is_active())
        .expect("9th omitted file beyond auto-load cap must render explicit Load full diff button");
    assert_eq!(ninth_loader.load_row.button_label().as_str(), "Load full diff (+1 -0)");

    // 2. Scroll deep inside review_diff_scroll using WheelAt and verify viewport advances to lines 900+ cleanly.
    let scroll_path = DeskNode::ReviewStage(ReviewStageNode::ReviewDiffScroll).path();
    let before_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&before_report, "ReviewStage after auto-loading 1,150-line diff");
    let before_max_line = max_visible_target_line(&before_report).unwrap_or(0);
    assert!(before_max_line < 200, "initial viewport should start near top of src/lib.rs, got {before_max_line}");
    let scroll_center = {
        let laid = harness.state(desk)?.ui.laid(&scroll_path).expect("review_diff_scroll laid out");
        (laid.content.min + laid.content.max) * 0.5
    };

    let mut revealed_deep_row: Option<(u64, u32)> = None;
    let mut after_max_line = before_max_line;
    for _ in 0..45 {
        let _ = send_sandbox(
            &mut harness,
            desk,
            SandboxAction::WheelAt { at: scroll_center, delta: aethereal_math::Vec2::new(0.0, 600.0) },
        )?;
        let report = inspect(&mut harness, desk)?;
        if let Some(found_line) = max_visible_target_line(&report) {
            after_max_line = after_max_line.max(found_line);
            if found_line >= 900 {
                let row_id = rows_after_open
                    .iter()
                    .find(|row| row.file_path.as_str() == "src/lib.rs" && row.line_number == Some(found_line))
                    .expect("revealed line row")
                    .id;
                revealed_deep_row = Some((row_id, found_line));
                assert_clean_audit(&report, "ReviewStage scrolled deep into 1,150-line diff");
                break;
            }
        }
    }
    assert!(after_max_line > before_max_line, "WheelAt must advance review_diff_scroll viewport");
    let (deep_row_id, deep_line_num) =
        revealed_deep_row.expect("scrolling review_diff_scroll must reveal lines 900+ inside src/lib.rs");

    // 3. Click the real `+` pin button on that deep loaded line -> inserts `:review/src/lib.rs:L<num>:` into composer.
    let pin_btn = DeskNode::ReviewStage(ReviewStageNode::ReviewDiffList)
        .path()
        .child(Segment::Item(ItemKey::new(deep_row_id)))
        .child(Segment::Place(1))
        .child(Segment::Place(0));
    click(&mut harness, &pin_btn)?;
    run(&mut harness, 2);
    let expected_pin = format!(":review/src/lib.rs:L{deep_line_num}:");
    assert!(
        harness.state(desk)?.state().draft().contains(&expected_pin),
        "pinning loaded line {deep_line_num} must insert `{expected_pin}`, got: {}",
        harness.state(desk)?.state().draft(),
    );

    // 4. Scroll to bottom and click explicit `Load full diff (+1 -0)` button for the 9th omitted file.
    for _ in 0..16 {
        let _ = send_sandbox(
            &mut harness,
            desk,
            SandboxAction::WheelAt { at: scroll_center, delta: aethereal_math::Vec2::new(0.0, 900.0) },
        )?;
    }
    let manual_load = click_button_containing(&mut harness, desk, "Load full diff (+1 -0)")?;
    assert!(manual_load.applied, "explicit Load full diff button click must apply");
    harness.settle();
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.review_loaded_diff_file_count(), 9);
    assert!(
        harness
            .state(desk)?
            .review_collapsible_rows()
            .iter()
            .any(|row| row.file_path.as_str() == "src/extra_08.rs" && row.text.as_str().contains("EXTRA_8")),
    );

    // 5. Closing Review clears the on-demand diff cache completely.
    click_desk_node(&mut harness, desk, DeskNode::LensStrip(LensStripNode::LensReviewCloseBtn))?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.review_loaded_diff_file_count(), 0);
    assert_eq!(harness.state(desk)?.review_loaded_diff_line_count(), 0);

    Ok(())
}
