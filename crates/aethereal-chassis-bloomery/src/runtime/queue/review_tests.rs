//! End-to-end tests for Domain Review Cards on [`QueueBridge`]: `attach_review_card` blob staging and Journal
//! persistence across fold/restart, automatic `SwarmVerdictRecorded` critique attachment, audio A/B preview command
//! handling, and invalid payload rejection.

use super::QueueBridge;
use super::ReviewCardStore;
use aethereal_acp::Acp;
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Turn, actor, path};
use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, Journal, JournalSettings, ReadArtifact, Ref, Seq,
};
use aethereal_bloomery_programs::{EnqueuePatch, PatchEnqueued};
use aethereal_bloomery_reactor::ReactorSettings;
use aethereal_bloomery_stage::{
    AttachReviewCard, AudioComparisonInput, CritiqueVerdict, DomainReviewCard, MetricStatus, ReviewAudioCommand,
    ReviewCardAttached, ReviewCritique, ReviewDomain, ReviewMetric, StageBus, StageBusCommand, StageHubSnapshot,
    StageRuntimeFault, SubscribeObserver, VisualComparisonInput,
};
use aethereal_bloomery_swarm::{
    MustFixItem, NodeId, NodeKind, NodePhase, PanelVerdict, QuorumRule, SwarmGraph, SwarmNodeTransitioned,
    SwarmRunStarted, SwarmVerdictRecorded, Verdict, VerdictKind, aggregate_panel_verdicts, foundry,
    portrait_autopsy_panel,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, ListTools, ToolSpec, Toolbox, Tools};
use std::collections::BTreeMap;
use std::env::temp_dir;
use std::fs;
use std::path::PathBuf;
use std::process;

#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.queue_review_test.observer_config")]
struct ReviewObserverConfig;

#[derive(Bound)]
#[kind(name = "bloomery.queue_review_test.observer")]
struct ReviewObserver {
    latest: StageHubSnapshot,
}

#[actor(parent = Anywhere, depends(StageBus))]
impl ReviewObserver {
    fn begin(_: ReviewObserverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(())).send(&SubscribeObserver)?;
        Ok(Self { latest: StageHubSnapshot::default() })
    }

    #[tell]
    fn on_snapshot(&mut self, snapshot: StageHubSnapshot, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.latest = snapshot;
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result<(), Fault>")]
    fn on_runtime_fault(&mut self, _: StageRuntimeFault, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result<(), Fault>")]
    fn on_stage_upgrade(
        &mut self,
        _: aethereal_bloomery_stage::StageUpgradeNotice,
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for ReviewObserver {
    const SECTION: &'static str = "queue_review_test_observer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ReviewObserverConfig)?;
        Ok(())
    }
}

struct TempReviewJournalDir(PathBuf);

impl TempReviewJournalDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture creates an isolated temp journal directory")]
    fn new(name: &str) -> Self {
        let dir = temp_dir().join(format!("bloomery-queue-review-test-{name}-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        Self(dir)
    }

    fn journal_root(&self) -> String {
        self.0.join("journal").display().to_string()
    }
}

impl Drop for TempReviewJournalDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture removes its isolated temp journal directory")]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn boot_harness_on_journal(journal_root: String) -> Result<Harness<Headless>, Unheard> {
    let journal = JournalSettings { root: journal_root, ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Tools>()
            .root_by::<crate::host::NativeJournal>(journal)
            .root_by_default::<crate::host::NativeDriver>()
            .root_by::<crate::host::NativeReactors>(ReactorSettings::default())
            .root::<Processes>()
            .root::<Acp>()
            .root::<Mcp>()
            .root_by_default::<crate::host::NativeAcpSessions>()
            .root::<StageBus>()
            .root::<Toolbox<(QueueBridge,), Tools>>()
            .root::<ReviewObserver>(),
    )?;
    harness.settle();
    Ok(harness)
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
    let revision = tools_revision(harness)?;
    let tools = harness.root::<Tools>();
    let bytes = to_bytes(input).map_err(|why| Unheard::Program(format!("encode {}: {why}", T::NAME)))?;
    let handle = harness.put(bytes)?;
    let asked = harness
        .ask(tools, &CallTool { caller: Caller::Owner, revision, tool: Str::from_static(T::NAME), input: handle })?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(called) => Ok(called),
        other @ Answered::No(_) => Err(Unheard::Program(format!("{} unanswered: {other:?}", T::NAME))),
    }
}

fn enqueue_sample_patch(
    harness: &mut Harness<Headless>,
    branch: &'static str,
    commit: Ref<Commit>,
    tree: Ref<Tree>,
) -> Result<u64, Unheard> {
    let req = EnqueuePatch {
        stage: Some(aethereal_bloomery_journal::StageId::Project(aethereal_bloomery_journal::ProjectId::new(1))),
        title: Str::from_static("Shader & audio refinement"),
        summary: Str::from_static("Updated turntable shadows and reverb tail."),
        branch: Str::from_static(branch),
        crate_dir: Str::from_static("crates/guests/pong"),
        commit,
        tree,
        build: Seq::ZERO.next().expect("first seq"),
        pin: None,
        files_touched: Str::from_static("2 files"),
        files_changed: 2,
        added_lines: 40,
        removed_lines: 12,
        diff_lines: vec![
            Str::from_static("diff --git a/src/shader.wgsl b/src/shader.wgsl"),
            Str::from_static("@@ -1,2 +1,3 @@"),
            Str::from_static("+let rim = 0.25;"),
        ],
        cost_ledger_text: None,
        cost_survey_text: None,
        attention_report_json: None,
        baseline_attention_json: None,
        discharge_ledger_json: None,
        attention_config_toml: None,
        discharges: Vec::new(),
    };
    let Called::Output(handle) = call_tool_raw::<EnqueuePatch>(harness, &req)? else {
        return Err(Unheard::Program(String::from("enqueue_patch did not return Output")));
    };
    let bytes = harness.read(&handle).expect("enqueue_patch output bytes");
    let outcome = from_bytes::<PatchEnqueued>(bytes, &mut Budget::new(1 << 20))
        .map_err(|why| Unheard::Program(format!("decode PatchEnqueued: {why}")))?;
    match outcome {
        PatchEnqueued::Queued { patch_id, .. } => Ok(patch_id),
        other @ PatchEnqueued::NeedsAttention { .. } => {
            Err(Unheard::Program(format!("expected Queued, got {other:?}")))
        }
    }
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
    let critique_spec = portrait_autopsy_panel();
    let aggregated = aggregate_panel_verdicts(
        QuorumRule::UnanimousPassOrOverlapRework,
        &[Verdict {
            judge_id: Str::from_static("critic-1"),
            kind: VerdictKind::Pass,
            summary: Str::from_static("20/20 views pass"),
            must_fix: Vec::new(),
            do_not_regress: vec![Str::from_static("Eye socket depth")],
        }],
    );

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
        critiques: vec![ReviewCritique::from_panel_verdict(&critique_spec, &aggregated)],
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
    let dir = TempReviewJournalDir::new("attach_and_restart");
    let mut harness = boot_harness_on_journal(dir.journal_root())?;
    let observer = harness.root::<ReviewObserver>();
    let journal = harness.root::<Journal>();
    let bus = harness.root::<StageBus>();

    let (_head, commit, tree) = seed_patch_artifacts(&mut harness, Seq::ZERO)?;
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

    // Verify StageBus observer received the attached card on the queued patch.
    let snap = harness.state(observer)?.latest.clone();
    assert_eq!(snap.patches.len(), 1);
    assert_eq!(snap.patches[0].review_cards.len(), 1);
    let projected_card = &snap.patches[0].review_cards[0];
    assert_eq!(projected_card.title.as_str(), "5-View Character Turntable");
    let after_ref = projected_card.comparisons[0].after_blob;
    let before_ref = projected_card.comparisons[0].before_blob.expect("before_blob staged");
    let audio_after_ref = projected_card.audio_ab.as_ref().expect("audio_ab present").after_audio;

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

    // Verify audio A/B preview command flows cleanly through StageBus -> QueueBridge -> Journal without faulting.
    harness.tell(
        bus,
        &StageBusCommand::ReviewAudioPreview(ReviewAudioCommand::Play { patch_id, blob: audio_after_ref }),
    )?;
    harness.settle();
    harness.tell(bus, &StageBusCommand::ReviewAudioPreview(ReviewAudioCommand::Stop))?;
    harness.settle();

    // Restart on the same Journal directory and verify DomainReviewCard restores across fold/restart.
    drop(harness);
    let mut restarted = boot_harness_on_journal(dir.journal_root())?;
    let restarted_observer = restarted.root::<ReviewObserver>();
    let _requeued_id = enqueue_sample_patch(&mut restarted, "branch/desk-turntable", commit, tree)?;
    let restarted_snap = restarted.state(restarted_observer)?.latest.clone();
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
fn swarm_verdict_recorded_auto_attaches_critique_card_to_queued_patch() -> Result<(), Unheard> {
    let dir = TempReviewJournalDir::new("swarm_auto_attach");
    let mut harness = boot_harness_on_journal(dir.journal_root())?;
    let observer = harness.root::<ReviewObserver>();

    let (head, commit, tree) = seed_patch_artifacts(&mut harness, Seq::ZERO)?;
    let _patch_id = enqueue_sample_patch(&mut harness, "branch/swarm-character", commit, tree)?;

    // Build a graph whose ExpertGate carries portrait_autopsy_panel() and emit a SwarmVerdictRecorded.
    let mut graph: SwarmGraph = foundry(Str::from_static("character-portrait"), Vec::new());
    let gate_id = graph
        .nodes
        .iter_mut()
        .find_map(|node| {
            if let NodeKind::ExpertGate { card, .. } = &mut node.kind {
                *card = portrait_autopsy_panel();
                Some(node.id.clone())
            } else {
                None
            }
        })
        .expect("foundry graph includes an ExpertGate");
    let worker_id = graph
        .nodes
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Worker { .. }).then(|| node.id.clone()))
        .unwrap_or_else(|| NodeId::from_static("worker"));

    let mut swarm_batch = Batch::new();
    swarm_batch
        .event(
            &SwarmRunStarted {
                run_id: aethereal_bloomery_journal::SwarmRunId::new(1),
                stage: aethereal_bloomery_journal::StageId::Project(aethereal_bloomery_journal::ProjectId::new(1)),
                goal: Str::from_static("Sculpt hero character portrait"),
                graph,
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    swarm_batch
        .event(
            &SwarmNodeTransitioned {
                run_id: aethereal_bloomery_journal::SwarmRunId::new(1),
                node_id: worker_id,
                phase: NodePhase::Done,
                branch: Some(aethereal_bloomery_journal::HeadRef::Branch(Str::from_static("swarm-character"))),
                summary: Str::from_static("Rendered 5-view contact sheet"),
                metrics: Vec::new(),
                artifact_digests: Vec::new(),
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    swarm_batch
        .event(
            &SwarmVerdictRecorded {
                run_id: aethereal_bloomery_journal::SwarmRunId::new(1),
                gate_id,
                verdict: PanelVerdict {
                    kind: VerdictKind::Rework,
                    pass_votes: 1,
                    rework_votes: 2,
                    taste_fork_votes: 0,
                    must_fix: vec![MustFixItem {
                        location: Str::from_static("eye:left"),
                        observable_defect: Str::from_static("Catchlight offset breaks gaze convergence"),
                        concrete_fix_target: Str::from_static("Align corneal highlight with right eye vector"),
                    }],
                    do_not_regress: vec![Str::from_static("Hairline silhouette")],
                },
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, head, &swarm_batch)?;
    harness.settle();

    let snap = harness.state(observer)?.latest.clone();
    assert_eq!(snap.patches.len(), 1);
    assert_eq!(snap.patches[0].review_cards.len(), 1);
    let card = &snap.patches[0].review_cards[0];
    assert_eq!(card.domain, ReviewDomain::Visual);
    assert_eq!(card.critiques.len(), 1);
    assert_eq!(card.critiques[0].reviewer_role.as_str(), "Portrait Autopsy Panel");
    assert_eq!(card.critiques[0].verdict, CritiqueVerdict::Block);
    assert_eq!(card.critiques[0].score_percent, Some(33));
    assert!(card.critiques[0].findings.iter().any(|f| f.as_str().contains("[eye:left]")));
    Ok(())
}

#[test]
fn attach_review_card_refuses_invalid_inputs() -> Result<(), Unheard> {
    let dir = TempReviewJournalDir::new("refuses_invalid");
    let mut harness = boot_harness_on_journal(dir.journal_root())?;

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

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end multi-round Atelier visual review card test")]
fn atelier_visual_rounds_and_verdict_auto_attach_side_by_side_domain_review_card() {
    // Catches QueueBridge failing to assemble Oracle reference vs. candidate visual comparisons, metric deltas, and
    // blind panel CritiqueCard verdicts when folding an Atelier Swarm run.
    let mut store = ReviewCardStore::default();
    let ref_digest = aethereal_data::Digest::of(b"oracle-ref-png");
    let r1_digest = aethereal_data::Digest::of(b"round-1-png");
    let r2_digest = aethereal_data::Digest::of(b"round-2-png");
    let run = aethereal_bloomery_journal::SwarmRunId::new(2);
    let branch = aethereal_bloomery_journal::HeadRef::SwarmWorker { run, lane: Str::from_static("lookdev") };
    let graph = aethereal_bloomery_swarm::atelier(
        Str::from_static("assets/hero"),
        vec![
            aethereal_bloomery_swarm::OracleRef::pinned(
                Str::from_static("refs/canon.png"),
                aethereal_bloomery_journal::ProjectId::new(90),
                ref_digest,
            ),
            aethereal_bloomery_swarm::OracleRef::with_threshold(
                Str::from_static("Triangles <= 260000"),
                aethereal_bloomery_swarm::OracleThreshold::max(
                    Str::from_static("triangles"),
                    Str::from_static("Triangles"),
                    Str::from_static("tris"),
                    260_000_000_000,
                    Str::from_static("260000"),
                ),
            ),
            aethereal_bloomery_swarm::OracleRef::with_threshold(
                Str::from_static("Frame Time <= 1.0 millis"),
                aethereal_bloomery_swarm::OracleThreshold::max(
                    Str::from_static("frame_millis"),
                    Str::from_static("Frame Time"),
                    Str::from_static("millis"),
                    1_000_000,
                    Str::from_static("1.0"),
                ),
            ),
        ],
    );
    store.record_swarm_run(&SwarmRunStarted {
        run_id: run,
        stage: aethereal_bloomery_journal::StageId::Project(aethereal_bloomery_journal::ProjectId::new(91)),
        goal: Str::from_static("Hero portrait lookdev"),
        graph,
    });
    store.record_swarm_transition(&SwarmNodeTransitioned {
        run_id: run,
        node_id: NodeId::from_static("lookdev-lane"),
        phase: NodePhase::Done,
        branch: Some(branch.clone()),
        summary: Str::from_static("Round 1"),
        metrics: vec![
            aethereal_bloomery_swarm::MetricReadout::lower_is_better(
                Str::from_static("triangles"),
                Str::from_static("tris"),
                Str::from_static("274000"),
            ),
            aethereal_bloomery_swarm::MetricReadout::lower_is_better(
                Str::from_static("frame_millis"),
                Str::from_static("millis"),
                Str::from_static("1.15"),
            ),
        ],
        artifact_digests: vec![r1_digest],
    });
    store.record_swarm_transition(&SwarmNodeTransitioned {
        run_id: run,
        node_id: NodeId::from_static("lookdev-lane"),
        phase: NodePhase::Done,
        branch: Some(branch.clone()),
        summary: Str::from_static("Round 2"),
        metrics: vec![
            aethereal_bloomery_swarm::MetricReadout::lower_is_better(
                Str::from_static("triangles"),
                Str::from_static("tris"),
                Str::from_static("248000"),
            ),
            aethereal_bloomery_swarm::MetricReadout::lower_is_better(
                Str::from_static("frame_millis"),
                Str::from_static("millis"),
                Str::from_static("0.82"),
            ),
        ],
        artifact_digests: vec![r2_digest],
    });

    let recorded = SwarmVerdictRecorded {
        run_id: run,
        gate_id: NodeId::from_static("blind-visual-panel"),
        verdict: PanelVerdict {
            kind: VerdictKind::Pass,
            pass_votes: 3,
            rework_votes: 0,
            taste_fork_votes: 0,
            must_fix: Vec::new(),
            do_not_regress: vec![Str::from_static("Warm jawline shadow plane")],
        },
    };
    let (resolved_branch, card) = store.record_swarm_verdict(&recorded).expect("visual domain review card");
    assert_eq!(resolved_branch, branch);
    assert_eq!(card.domain, ReviewDomain::Visual);
    assert_eq!(card.comparisons.len(), 1);
    assert_eq!(card.comparisons[0].before_blob.map(|b| b.digest()), Some(ref_digest));
    assert_eq!(card.comparisons[0].after_blob.digest(), r2_digest);
    assert_eq!(card.metrics.len(), 2);
    assert_eq!(card.metrics[0].before, Some(274_000.0));
    assert_eq!(card.metrics[0].after, 248_000.0);
    assert_eq!(card.metrics[0].budget_limit, Some(260_000.0));
    assert_eq!(card.metrics[0].status(), MetricStatus::Pass);
    assert_eq!(card.metrics[1].status(), MetricStatus::Pass);
    assert_eq!(card.critiques.len(), 1);
    assert_eq!(card.critiques[0].verdict, CritiqueVerdict::Approve);
    assert!(card.critiques[0].findings.iter().any(|f| f.as_str().contains("Warm jawline shadow plane")));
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
    let _head = append_batch(harness, Seq::ZERO, &batch)?;
    harness.settle();
    Ok((patch_commit, patch_tree))
}

#[test]
fn queue_bridge_loads_full_single_file_diff_on_demand_and_enforces_binary_and_size_bounds() -> Result<(), Unheard> {
    // Catches on-demand single-file diff loading failing on >1,100-line added/modified files, forgetting `base_tree`
    // comparison on edits, or letting binary / >512 KiB blobs bypass safety bounds.
    use aethereal_bloomery_stage::{LoadPatchFileDiff, PatchFileDiffLoaded};
    use core::str;

    let temp = TempReviewJournalDir::new("on-demand-diff");
    let mut harness = boot_harness_on_journal(temp.journal_root())?;
    let bus = harness.root::<StageBus>();
    let (patch_commit, patch_tree) = seed_large_diff_fixture(&mut harness)?;
    let patch_id = enqueue_sample_patch(&mut harness, "branch/large-diff", patch_commit, patch_tree)?;

    // 1. Newly added 1,150-line file loads completely without truncation.
    let lib_ask = harness.ask(bus, &LoadPatchFileDiff { patch_id, path: Str::from_static("src/lib.rs") })?;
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
    let mod_ask = harness.ask(bus, &LoadPatchFileDiff { patch_id, path: Str::from_static("src/modified.rs") })?;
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
    let bin_ask = harness.ask(bus, &LoadPatchFileDiff { patch_id, path: Str::from_static("assets/icon.bin") })?;
    harness.settle();
    assert!(matches!(harness.answer(bin_ask)?, Answered::Yes(PatchFileDiffLoaded::BinaryOrOversized { .. })));

    let huge_ask = harness.ask(bus, &LoadPatchFileDiff { patch_id, path: Str::from_static("assets/huge.txt") })?;
    harness.settle();
    assert!(matches!(harness.answer(huge_ask)?, Answered::Yes(PatchFileDiffLoaded::BinaryOrOversized { .. })));

    let missing_ask = harness.ask(bus, &LoadPatchFileDiff { patch_id: 999, path: Str::from_static("src/lib.rs") })?;
    harness.settle();
    assert!(matches!(harness.answer(missing_ask)?, Answered::Yes(PatchFileDiffLoaded::Unavailable { .. })));

    Ok(())
}
