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
    DeskNode, QueuePaneNode, ReviewDomainCardsNode, ReviewStageNode, RightPanelNode, TitlebarNode,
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
        stage: Str::from_static("pong"),
        title: Str::from_static("Character turntable & audio polish"),
        summary: Str::from_static("Refines character lighting, mesh budget, and stereo reverb tail."),
        branch: Str::from_static("branch/desk-turntable"),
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
        ("Sumi", TitlebarNode::ThemeSumiBtn),
        ("Obsidian", TitlebarNode::ThemeObsidianBtn),
        ("Kuro", TitlebarNode::ThemeKuroBtn),
        ("Washi", TitlebarNode::ThemeWashiBtn),
    ];
    for (label, theme_btn) in themes {
        click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        click_desk_node(harness, desk, DeskNode::Titlebar(theme_btn))?;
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
