//! End-to-end tests for Domain Review Cards on [`QueueBridge`]: `attach_review_card` blob staging and Journal
//! persistence across fold/restart, automatic `SwarmVerdictRecorded` critique attachment, audio A/B preview command
//! handling, and invalid payload rejection.

use super::{ReviewAction, ReviewQueue};
use crate::host::{NativeAcpSessions, NativeDriver, NativeJournal, NativeReactors};
use crate::runtime::release::bundled_views_wasm;
use aethereal_acp::Acp;
use aethereal_actor::Answered;
use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, Journal, JournalSettings,
    ProjectId, ReadArtifact, ReadEntries, Ref, Seq,
};
use aethereal_bloomery_program::decode;
use aethereal_bloomery_reactor::{QueryView, ReactorSet, ReactorSettings, Reactors, View as _, ViewQueried, ViewRef};
use aethereal_bloomery_stage::{
    AttachReviewCard, AudioComparisonInput, CritiqueVerdict, DomainReviewCard, MetricStatus, ProjectRosterChanged,
    ProjectRosterState, ReviewCardAttached, ReviewCritique, ReviewDomain, ReviewMetric, StageBus,
    VisualComparisonInput,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{ACTIVE_REACTORS, ReviewAnswer, ReviewQuery, ReviewSummary, ReviewView};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{Budget, Kind, KindId, Str, from_bytes, text, to_bytes};
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Asked, Handed, Harness, Steps, Turned, Unheard};
use aethereal_tools::{Call, CallTool, Called, Caller, ListTools, ToolSpec, Tools};
use std::collections::BTreeMap;

fn boot_harness_on_journal(journal_root: String) -> Result<Harness<Headless>, Unheard> {
    let journal = JournalSettings { root: journal_root, ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Tools>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by::<NativeReactors>(ReactorSettings::default())
            .root::<Processes>()
            .root::<Acp>()
            .root::<Mcp>()
            .root_by_default::<NativeAcpSessions>()
            .root::<StageBus>()
            .root::<ReviewQueue>(),
    )?;
    harness.settle();
    deploy_review_view(&mut harness)?;
    Ok(harness)
}

fn journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let ask = harness.ask(journal, &GetHead)?;
    harness.settle();
    match harness.answer(ask)? {
        Answered::Yes(HeadIs { head }) => Ok(head),
        other @ Answered::No(_) => Err(Unheard::Program(format!("GetHead failed: {other:?}"))),
    }
}

fn deploy_review_view(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    let reactors = harness.root::<Reactors>();
    let query = harness.put(to_bytes(&ReviewQuery::Counts).expect("encode ReviewQuery::Counts"))?;
    let probe = harness.ask(reactors, &QueryView { view: ReviewView::NAME, query })?;
    harness.settle();
    if matches!(harness.answer(probe)?, Answered::Yes(ViewQueried::Answer { .. })) {
        return Ok(());
    }
    let head = journal_head(harness)?;
    let views_bytes = bundled_views_wasm().expect("bundled views wasm");
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(views_bytes.to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let mut set = ReactorSet::default();
    set.views.insert(ReviewView::NAME, ViewRef { bundle, name: ReviewView::NAME });
    let set_ref = batch.stage(&set).map_err(|why| Unheard::Program(format!("{why}")))?;
    batch
        .event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(harness, head, &batch)?;
    harness.wait_until(|h| {
        h.settle_blocking();
        let q = h.put(to_bytes(&ReviewQuery::Counts).expect("encode ReviewQuery::Counts"))?;
        let ask = h.ask(reactors, &QueryView { view: ReviewView::NAME, query: q })?;
        Ok(matches!(h.answer(ask)?, Answered::Yes(ViewQueried::Answer { .. })).then_some(()))
    })?;
    harness.settle();
    Ok(())
}

fn query_review_summary(harness: &mut Harness<Headless>) -> Result<ReviewSummary, Unheard> {
    let reactors = harness.root::<Reactors>();
    let query = harness.put(to_bytes(&ReviewQuery::Summary).expect("encode ReviewQuery::Summary"))?;
    let ask = harness.ask(reactors, &QueryView { view: ReviewView::NAME, query })?;
    harness.settle();
    let Answered::Yes(ViewQueried::Answer { payload, .. }) = harness.answer(ask)? else {
        return Err(Unheard::Program(String::from("ReviewView did not answer Summary")));
    };
    let bytes = harness.read(&payload).ok_or_else(|| Unheard::Program(String::from("ReviewView bytes missing")))?;
    let answer = from_bytes::<ReviewAnswer>(bytes, &mut Budget::new(1 << 20))
        .map_err(|why| Unheard::Program(format!("decode ReviewAnswer: {why}")))?;
    match answer {
        ReviewAnswer::Summary(summary) => Ok(*summary),
        other => Err(Unheard::Program(format!("unexpected ReviewAnswer: {other:?}"))),
    }
}

fn append_batch(harness: &mut Harness<Headless>, expect_head: Seq, batch: &Batch) -> Result<Seq, Unheard> {
    let bytes = to_bytes(batch).map_err(|why| Unheard::Program(format!("encode batch: {why}")))?;
    let blob = harness.put(bytes)?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Append { expect_head, batch: blob })?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(Appended::Committed { head, .. }) => Ok(head),
        other => Err(Unheard::Program(format!("append failed: {other:?}"))),
    }
}

fn seed_patch_artifacts(
    harness: &mut Harness<Headless>,
    expect_head: Seq,
) -> Result<(Seq, Ref<Commit>, Ref<Tree>), Unheard> {
    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::new(BTreeMap::new())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let wasm = batch.stage(&Blob(b"wasm".to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let toolchain = batch
        .stage(&SabiToolchain { analyse: wasm, emit: wasm, link: wasm })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let base = batch
        .stage(&BaseLayer {
            triple: Str::from_static("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let graph = batch
        .stage(&BuildGraph { target: Str::from_static("aethereal-bloomery-pong"), crates: Vec::new() })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let commit = batch
        .stage(&Commit { tree, parents: Vec::new(), message: text!("review card patch"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let build_seq = expect_head.next().expect("next seq");
    batch
        .event(
            &BuildRequested { target: Str::from_static("aethereal-bloomery-pong"), tree, toolchain, base, graph },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    batch
        .event(
            &BuildCompleted {
                build: build_seq,
                target: Str::from_static("aethereal-bloomery-pong"),
                wasm,
                ran_steps: 1,
                cached_steps: 0,
                diagnostics: Str::empty(),
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let head = append_batch(harness, expect_head, &batch)?;
    Ok((head, commit, tree))
}

fn tools_revision(harness: &mut Harness<Headless>) -> Result<u64, Unheard> {
    let tools = harness.root::<Tools>();
    let asked = harness.ask(tools, &ListTools)?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(sheets) => Ok(sheets.revision),
        other @ Answered::No(_) => Err(Unheard::Program(format!("ListTools failed: {other:?}"))),
    }
}

fn call_tool_raw<T: ToolSpec>(harness: &mut Harness<Headless>, input: &T::Input) -> Result<Called, Unheard> {
    let asked = ask_tool::<T>(harness, input)?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(called) => Ok(called),
        other @ Answered::No(_) => Err(Unheard::Program(format!("{} unanswered: {other:?}", T::NAME))),
    }
}

/// Asks the tool `T` `input`, its answer left on its way.
fn ask_tool<T: ToolSpec>(harness: &mut Harness<Headless>, input: &T::Input) -> Result<Asked<Called>, Unheard> {
    let revision = tools_revision(harness)?;
    let tools = harness.root::<Tools>();
    let bytes = to_bytes(input).map_err(|why| Unheard::Program(format!("encode {}: {why}", T::NAME)))?;
    let handle = harness.put(bytes)?;

    harness.ask(tools, &CallTool { caller: Caller::Owner, revision, tool: Str::from_static(T::NAME), input: handle })
}

fn enqueue_sample_patch(
    harness: &mut Harness<Headless>,
    branch: &'static str,
    commit: Ref<Commit>,
    tree: Ref<Tree>,
) -> Result<u64, Unheard> {
    use aethereal_bloomery_stage::{
        AttentionSummary, CostSummary, MergeStatus, PatchCommitRef, PatchTreeRef, VerifiedPatchPin,
        VerifiedPatchRegistration,
    };
    let queue = harness.root::<ReviewQueue>();
    let reg = VerifiedPatchRegistration {
        patch_id: 0,
        stage: aethereal_bloomery_journal::StageId::Project(aethereal_bloomery_journal::ProjectId::new(1)),
        title: Str::from_static("Shader & audio refinement"),
        summary: Str::from_static("Updated turntable shadows and reverb tail."),
        branch: aethereal_bloomery_journal::HeadRef::Branch(Str::from_static(branch)),
        crate_dir: Str::from_static("crates/guests/pong"),
        commit: PatchCommitRef::At(commit),
        base_commit: PatchCommitRef::Absent,
        base_tree: PatchTreeRef::Absent,
        tree,
        build: Seq::ZERO.next().expect("first seq"),
        pin: VerifiedPatchPin::Absent,
        files_touched: Str::from_static("2 files"),
        files_changed: 2,
        added_lines: 40,
        removed_lines: 12,
        diff_lines: vec![
            Str::from_static("diff --git a/src/shader.wgsl b/src/shader.wgsl"),
            Str::from_static("@@ -1,2 +1,3 @@"),
            Str::from_static("+let rim = 0.25;"),
        ],
        merge_status: MergeStatus::Clean,
        cost: CostSummary::default(),
        attention: AttentionSummary::default(),
        attention_report_json: Str::empty(),
    };
    let before_count = query_review_summary(harness)?.patches.len();
    harness.tell(queue, &ReviewAction::RegisterVerifiedPatch(Box::new(reg)))?;
    let patch_id = harness.wait_until(|h| {
        h.settle_blocking();
        let summary = query_review_summary(h)?;
        Ok((summary.patches.len() > before_count).then(|| summary.patches.last().expect("patch").id))
    })?;
    Ok(patch_id)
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

fn build_sample_attach_request(patch_id: u64, before_png: Vec<u8>, after_png: Vec<u8>) -> AttachReviewCard {
    AttachReviewCard {
        patch_id: Some(patch_id),
        branch: Str::empty(),
        commit: None,
        title: Str::from_static("5-View Character Turntable"),
        domain: ReviewDomain::Visual,
        summary: Str::from_static("Improved shadow plane separation and reduced GPU frame time."),
        comparisons: vec![VisualComparisonInput {
            label: Str::from_static("Front / Three-Quarter Contact Sheet"),
            before_blob: None,
            before_png: Some(before_png),
            after_blob: None,
            after_png: Some(after_png),
            diff_note: Str::from_static("Crisper jawline shadow and balanced fill"),
            width_pixels: 0,
            height_pixels: 0,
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
                name: Str::from_static("Triangles"),
                unit: Str::from_static("k"),
                before: Some(274.0),
                after: 268.0,
                higher_is_better: false,
                budget_limit: Some(300.0),
            },
        ],
        critiques: vec![ReviewCritique {
            card_id: Str::from_static("portrait-autopsy"),
            reviewer_role: Str::from_static("Portrait Autopsy Panel"),
            verdict: CritiqueVerdict::Approve,
            score_percent: Some(100),
            summary: Str::from_static("Panel passed (1/1 pass votes)"),
            findings: vec![Str::from_static("Keep: Eye socket depth")],
        }],
        audio_ab: Some(AudioComparisonInput {
            label: Str::from_static("Footstep Foley Mix"),
            before_audio: None,
            before_audio_bytes: Some(b"RIFF-before-clip".to_vec()),
            after_audio: None,
            after_audio_bytes: Some(b"RIFF-after-clip-longer".to_vec()),
            duration_millis: 2400,
            format: Str::from_static("wav"),
        }),
    }
}

#[test]
fn attach_review_card_stages_blobs_persists_across_restart_and_loads_audio() -> Result<(), Unheard> {
    let dir = Scratch::new("attach_and_restart");
    let mut harness = boot_harness_on_journal(dir.named("journal"))?;
    let journal = harness.root::<Journal>();
    let head = journal_head(&mut harness)?;
    let (_head, commit, tree) = seed_patch_artifacts(&mut harness, head)?;
    let patch_id = enqueue_sample_patch(&mut harness, "branch/desk-turntable", commit, tree)?;

    let before_png = encode_test_png(2, 2, [40, 80, 120, 255]);
    let after_png = encode_test_png(4, 3, [220, 140, 60, 255]);
    let attach_req = build_sample_attach_request(patch_id, before_png.clone(), after_png.clone());

    let Called::Output(out_handle) = call_tool_raw::<AttachReviewCard>(&mut harness, &attach_req)? else {
        return Err(Unheard::Program(String::from("attach_review_card did not return Output")));
    };
    let out_bytes = harness.read(&out_handle).expect("attach_review_card output bytes");
    let attached = from_bytes::<ReviewCardAttached>(out_bytes, &mut Budget::new(1 << 20))
        .map_err(|why| Unheard::Program(format!("decode ReviewCardAttached: {why}")))?;
    assert_eq!(attached.staged_blobs, 4);
    assert!(attached.applied_to_queued_patch);
    assert_eq!(attached.branch.as_str(), "branch/desk-turntable");
    assert_eq!(attached.card.comparisons[0].width_pixels, 4);
    assert_eq!(attached.card.comparisons[0].height_pixels, 3);
    assert_eq!(attached.card.metrics[0].status(), MetricStatus::Pass);
    assert_eq!(attached.card.critiques[0].verdict, CritiqueVerdict::Approve);

    // Verify ReviewView folded the attached card onto the queued patch.
    let snap = harness.wait_until(|h| {
        h.settle_blocking();
        let summary = query_review_summary(h)?;
        Ok(summary.patches.first().is_some_and(|p| !p.review_cards.is_empty()).then_some(summary))
    })?;
    assert_eq!(snap.patches.len(), 1);
    assert_eq!(snap.patches[0].review_cards.len(), 1);
    let projected_card = &snap.patches[0].review_cards[0];
    assert_eq!(projected_card.title.as_str(), "5-View Character Turntable");
    let after_ref = projected_card.comparisons[0].after_blob;
    let before_ref = projected_card.comparisons[0].before_blob.expect("before_blob staged");
    assert!(projected_card.audio_ab.is_some(), "audio_ab present");

    // Verify PNG blobs are stored content-addressed in Journal and readable verbatim.
    let read_after = harness.ask(journal, &ReadArtifact { digest: after_ref.digest() })?;
    let read_before = harness.ask(journal, &ReadArtifact { digest: before_ref.digest() })?;
    harness.settle();
    let Answered::Yes(ArtifactRead::Found { payload: after_payload, .. }) = harness.answer(read_after)? else {
        return Err(Unheard::Program(String::from("after_png blob missing from Journal")));
    };
    let Answered::Yes(ArtifactRead::Found { payload: before_payload, .. }) = harness.answer(read_before)? else {
        return Err(Unheard::Program(String::from("before_png blob missing from Journal")));
    };
    let after_bytes = harness.read(&after_payload).expect("after blob bytes");
    let decoded_after =
        from_bytes::<Blob>(after_bytes, &mut Budget::new(1 << 20)).map_err(|why| Unheard::Program(format!("{why}")))?;
    let before_bytes = harness.read(&before_payload).expect("before blob bytes");
    let decoded_before = from_bytes::<Blob>(before_bytes, &mut Budget::new(1 << 20))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    assert_eq!(decoded_after.0, after_png);
    assert_eq!(decoded_before.0, before_png);

    // Restart on the same Journal directory and verify ReviewView restores both the patch and DomainReviewCard.
    drop(harness);
    let mut restarted = boot_harness_on_journal(dir.named("journal"))?;
    let restarted_snap = restarted.wait_until(|h| {
        h.settle_blocking();
        let summary = query_review_summary(h)?;
        Ok(summary.patches.first().is_some_and(|p| !p.review_cards.is_empty()).then_some(summary))
    })?;
    assert_eq!(restarted_snap.patches.len(), 1);
    assert_eq!(restarted_snap.patches[0].review_cards.len(), 1);
    let restored: &DomainReviewCard = &restarted_snap.patches[0].review_cards[0];
    assert_eq!(restored.title.as_str(), "5-View Character Turntable");
    assert_eq!(restored.comparisons[0].after_blob, after_ref);
    assert_eq!(restored.comparisons[0].before_blob, Some(before_ref));
    assert_eq!(restored.metrics.len(), 2);
    assert_eq!(restored.critiques.len(), 1);
    assert!(restored.audio_ab.is_some());
    Ok(())
}

#[test]
fn attach_review_card_refuses_invalid_inputs() -> Result<(), Unheard> {
    let dir = Scratch::new("refuses_invalid");
    let mut harness = boot_harness_on_journal(dir.named("journal"))?;

    let missing_title = AttachReviewCard {
        patch_id: None,
        branch: Str::from_static("branch/test"),
        commit: None,
        title: Str::from_static("   "),
        domain: ReviewDomain::Visual,
        summary: Str::empty(),
        comparisons: Vec::new(),
        metrics: Vec::new(),
        critiques: Vec::new(),
        audio_ab: None,
    };
    assert!(matches!(call_tool_raw::<AttachReviewCard>(&mut harness, &missing_title)?, Called::Refused(_)));

    let invalid_png = AttachReviewCard {
        patch_id: None,
        branch: Str::from_static("branch/test"),
        commit: None,
        title: Str::from_static("Bad Image"),
        domain: ReviewDomain::Visual,
        summary: Str::empty(),
        comparisons: vec![VisualComparisonInput {
            label: Str::from_static("Corrupt"),
            before_blob: None,
            before_png: None,
            after_blob: None,
            after_png: Some(b"not-a-png".to_vec()),
            diff_note: Str::empty(),
            width_pixels: 0,
            height_pixels: 0,
        }],
        metrics: Vec::new(),
        critiques: Vec::new(),
        audio_ab: None,
    };
    assert!(matches!(call_tool_raw::<AttachReviewCard>(&mut harness, &invalid_png)?, Called::Refused(_)));

    let missing_target = AttachReviewCard {
        patch_id: None,
        branch: Str::empty(),
        commit: None,
        title: Str::from_static("No Target"),
        domain: ReviewDomain::General,
        summary: Str::empty(),
        comparisons: Vec::new(),
        metrics: Vec::new(),
        critiques: Vec::new(),
        audio_ab: None,
    };
    assert!(matches!(call_tool_raw::<AttachReviewCard>(&mut harness, &missing_target)?, Called::Refused(_)));

    Ok(())
}

/// Whether `turned` handled mail of the kind `K`.
fn was_handed<K: Kind>(turned: &Turned) -> bool {
    matches!(&turned.handed, Handed::Mail(mail) if mail.kind() == KindId::of::<K>())
}

#[test]
fn a_card_the_journal_refuses_is_refused_to_its_caller_and_what_was_recorded_behind_it_lands() -> Result<(), Unheard> {
    // Catches one refused event throwing away every event queued behind it with nothing said: a prompt that never
    // runs, or a project put away that comes back.
    let dir = Scratch::new("refused_card");
    let mut harness = boot_harness_on_journal(dir.named("journal"))?;
    let never_kept = Batch::new().stage(&Blob(b"never kept".to_vec())).expect("stage a blob");
    let card = AttachReviewCard {
        patch_id: None,
        branch: Str::from_static("branch/test"),
        commit: None,
        title: Str::from_static("Cites a picture the journal does not hold"),
        domain: ReviewDomain::Visual,
        summary: Str::empty(),
        comparisons: vec![VisualComparisonInput {
            label: Str::from_static("Missing"),
            before_blob: None,
            before_png: None,
            after_blob: Some(never_kept),
            after_png: None,
            diff_note: Str::empty(),
            width_pixels: 1,
            height_pixels: 1,
        }],
        metrics: Vec::new(),
        critiques: Vec::new(),
        audio_ab: None,
    };
    let archived = ProjectRosterChanged { project: ProjectId::new(3), state: ProjectRosterState::Archived };

    let attaching = ask_tool::<AttachReviewCard>(&mut harness, &card)?;
    Steps::engine(harness.host()).record_turns();
    harness.wait_until(|harness| {
        let turned = Steps::engine(harness.host()).take_turned();

        Ok(turned.iter().any(was_handed::<Call>).then_some(()))
    })?;
    let queue = harness.root::<ReviewQueue>();
    harness.tell(queue, &ReviewAction::SetProjectRoster(archived))?;
    let attached = harness.answer(attaching)?;
    assert!(matches!(attached, Answered::Yes(Called::Refused(_))), "{attached:?}");

    let journal = harness.root::<Journal>();
    let recorded = harness.wait_until(|harness| {
        let read = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 16 })?;
        let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(read)? else {
            return Err(Unheard::Program(String::from("the journal did not read its entries")));
        };
        let page = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();
        let entries = from_bytes::<Vec<Entry>>(&page, &mut Budget::new(1 << 18))?;

        Ok(entries.iter().find_map(|entry| decode::<ProjectRosterChanged>(&entry.payload).ok()))
    })?;
    assert_eq!(recorded, archived);

    Ok(())
}

fn seed_large_diff_fixture(harness: &mut Harness<Headless>) -> Result<(Ref<Commit>, Ref<Tree>), Unheard> {
    use aethereal_bloomery_journal::HeadMoved;
    use aethereal_bloomery_tree::{Name, Node};
    use aethereal_bloomery_views::MAIN_SOURCE;
    use core::fmt::Write as _;

    let mut base_modified = String::new();
    for line in 1..=1200 {
        let _ = writeln!(base_modified, "pub const MOD_{line}: u32 = {line};");
    }
    let mut next_modified = String::new();
    for line in 1..=1200 {
        if line == 50 {
            let _ = writeln!(next_modified, "pub const MOD_50: u32 = 5050;");
        } else if line == 1100 {
            let _ = writeln!(next_modified, "pub const MOD_1100: u32 = 110_000;");
        } else {
            let _ = writeln!(next_modified, "pub const MOD_{line}: u32 = {line};");
        }
    }
    let mut large_lib = String::new();
    for line in 1..=1150 {
        let _ = writeln!(large_lib, "pub fn generated_item_{line:04}() -> u32 {{ {line} * 7 + 3 }}");
    }
    assert!(large_lib.len() > 40 * 1024, "large_lib must exceed diff_trees_in 32 KiB cap");

    let mut batch = Batch::new();
    let base_mod_blob =
        batch.stage(&Blob(base_modified.into_bytes())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let base_src = batch
        .stage(&Tree::new(BTreeMap::from([(
            Name::parse("modified.rs").expect("valid name"),
            Node::File(base_mod_blob),
        )])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let base_tree = batch
        .stage(&Tree::new(BTreeMap::from([(Name::parse("src").expect("valid name"), Node::Directory(base_src))])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let base_commit = batch
        .stage(&Commit { tree: base_tree, parents: Vec::new(), message: text!("base main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;

    let next_mod_blob =
        batch.stage(&Blob(next_modified.into_bytes())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let lib_blob = batch.stage(&Blob(large_lib.into_bytes())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let bin_blob = batch
        .stage(&Blob(vec![0x89, b'P', b'N', b'G', 0x00, 0x01, 0x02]))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let huge_blob = batch.stage(&Blob(vec![b'x'; 520 * 1024])).map_err(|why| Unheard::Program(format!("{why}")))?;

    let next_src = batch
        .stage(&Tree::new(BTreeMap::from([
            (Name::parse("lib.rs").expect("valid name"), Node::File(lib_blob)),
            (Name::parse("modified.rs").expect("valid name"), Node::File(next_mod_blob)),
        ])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let assets_dir = batch
        .stage(&Tree::new(BTreeMap::from([
            (Name::parse("icon.bin").expect("valid name"), Node::File(bin_blob)),
            (Name::parse("huge.txt").expect("valid name"), Node::File(huge_blob)),
        ])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_tree = batch
        .stage(&Tree::new(BTreeMap::from([
            (Name::parse("src").expect("valid name"), Node::Directory(next_src)),
            (Name::parse("assets").expect("valid name"), Node::Directory(assets_dir)),
        ])))
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_commit = batch
        .stage(&Commit { tree: patch_tree, parents: vec![base_commit], message: text!("large patch"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    batch
        .event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: base_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let head = journal_head(harness)?;
    let _head = append_batch(harness, head, &batch)?;
    harness.settle();
    Ok((patch_commit, patch_tree))
}

#[test]
fn queue_bridge_loads_full_single_file_diff_on_demand_and_enforces_binary_and_size_bounds() -> Result<(), Unheard> {
    // Catches on-demand single-file diff loading failing on >1,100-line added/modified files, forgetting `base_tree`
    // comparison on edits, or letting binary / >512 KiB blobs bypass safety bounds.
    use aethereal_bloomery_stage::{LoadPatchFileDiff, PatchFileDiffLoaded};
    use core::str;

    let temp = Scratch::new("on-demand-diff");
    let mut harness = boot_harness_on_journal(temp.named("journal"))?;
    let queue = harness.root::<ReviewQueue>();
    let (patch_commit, patch_tree) = seed_large_diff_fixture(&mut harness)?;
    let patch_id = enqueue_sample_patch(&mut harness, "branch/large-diff", patch_commit, patch_tree)?;

    // 1. Newly added 1,150-line file loads completely without truncation.
    let lib_ask = harness.ask(queue, &LoadPatchFileDiff { patch_id, path: Str::from_static("src/lib.rs") })?;
    harness.settle();
    match harness.answer(lib_ask)? {
        Answered::Yes(PatchFileDiffLoaded::Loaded { added_lines, removed_lines, patch, .. }) => {
            assert_eq!(added_lines, 1150);
            assert_eq!(removed_lines, 0);
            let bytes = harness.read(patch.as_bytes()).expect("patch utf8 blob readable");
            let diff_text = str::from_utf8(bytes).expect("valid utf8");
            assert!(diff_text.contains("+pub fn generated_item_0001() -> u32 { 1 * 7 + 3 }"));
            assert!(diff_text.contains("+pub fn generated_item_1150() -> u32 { 1150 * 7 + 3 }"));
        }
        other => panic!("expected Loaded for src/lib.rs, got {other:?}"),
    }

    // 2. Modified 1,200-line file diffs accurately against base_tree at both edited hunks.
    let mod_ask = harness.ask(queue, &LoadPatchFileDiff { patch_id, path: Str::from_static("src/modified.rs") })?;
    harness.settle();
    match harness.answer(mod_ask)? {
        Answered::Yes(PatchFileDiffLoaded::Loaded { added_lines, removed_lines, patch, .. }) => {
            assert_eq!(added_lines, 2);
            assert_eq!(removed_lines, 2);
            let bytes = harness.read(patch.as_bytes()).expect("modified patch readable");
            let diff_text = str::from_utf8(bytes).expect("valid utf8");
            assert!(diff_text.contains("-pub const MOD_50: u32 = 50;"));
            assert!(diff_text.contains("+pub const MOD_50: u32 = 5050;"));
            assert!(diff_text.contains("-pub const MOD_1100: u32 = 1100;"));
            assert!(diff_text.contains("+pub const MOD_1100: u32 = 110_000;"));
        }
        other => panic!("expected Loaded for src/modified.rs, got {other:?}"),
    }

    // 3. Binary file, >512 KiB file, and unknown patch id return typed bounds/unavailable replies.
    let bin_ask = harness.ask(queue, &LoadPatchFileDiff { patch_id, path: Str::from_static("assets/icon.bin") })?;
    harness.settle();
    assert!(matches!(harness.answer(bin_ask)?, Answered::Yes(PatchFileDiffLoaded::BinaryOrOversized { .. })));

    let huge_ask = harness.ask(queue, &LoadPatchFileDiff { patch_id, path: Str::from_static("assets/huge.txt") })?;
    harness.settle();
    assert!(matches!(harness.answer(huge_ask)?, Answered::Yes(PatchFileDiffLoaded::BinaryOrOversized { .. })));

    let missing_ask = harness.ask(queue, &LoadPatchFileDiff { patch_id: 999, path: Str::from_static("src/lib.rs") })?;
    harness.settle();
    assert!(matches!(harness.answer(missing_ask)?, Answered::Yes(PatchFileDiffLoaded::Unavailable { .. })));

    Ok(())
}
