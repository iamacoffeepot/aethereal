//! End-to-end deterministic tests for `record_proof` and `query_proofs` via [`ProofTools`] and bundled `ProofView`.

#![allow(clippy::disallowed_methods, reason = "test fixture creates isolated temp journal and snapshot directories")]

use super::{ProofQueryOutput, ProofRequirementCheck, ProofTarget, ProofTools, QueryProofs, RecordProof};
use crate::host::{NativeJournal, NativeReactors};
use crate::runtime::release::{ACTIVE_REACTORS, MAIN_SOURCE, bundled_views_wasm};
use aethereal_actor::Answered;
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, HeadRef, Journal, JournalSettings, Ref, Seq,
};
use aethereal_bloomery_proof::{
    CrateRoot, ProofClaim, ProofEvidence, ProofHealth, ProofKey, ProofKind, ProofRecorded, ProofSatisfaction,
    ProofScope, ProofVerdict, ProverKind,
};
use aethereal_bloomery_reactor::{
    InspectReactors, ReactorRootPhase, ReactorSet, ReactorSettings, Reactors, ReactorsSnapshot, View, ViewName, ViewRef,
};
use aethereal_bloomery_tree::{Commit, Name, Node, Tree, TreePath};
use aethereal_bloomery_views::{BranchView, ProofView};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{Str, text, to_bytes};
use aethereal_substrate::harness::{Asked, Harness, Steps as _, Unheard};
use aethereal_substrate::{EngineSettings, Host as _};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolOutput, ToolSpec, Toolbox, Tools};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn build_harness(dir: &Scratch) -> Result<Harness<Headless>, Unheard> {
    let journal =
        JournalSettings { root: dir.named("journal"), most_artifact_bytes: 1 << 26, ..JournalSettings::default() };
    let reactors = ReactorSettings { view_snapshot_dir: dir.named("snapshots"), ..ReactorSettings::default() };

    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .with_guests(Arc::new(Runtime::default()))
            .root_by::<NativeJournal>(journal)
            .root_by::<NativeReactors>(reactors)
            .root::<Tools>()
            .root::<Toolbox<(ProofTools,), Tools>>(),
    )
}

fn journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("journal answers GetHead");
    };

    Ok(head)
}

fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = journal_head(harness)?;
    let bytes = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch: bytes })?;
    let Answered::Yes(Appended::Committed { head, .. }) = harness.answer(asked)? else {
        panic!("batch commits");
    };

    Ok(head)
}

fn call_tool<S: ToolSpec>(
    harness: &mut Harness<Headless>,
    input: &S::Input,
) -> Result<Result<S::Output, Str>, Unheard> {
    let asked = ask_tool::<S>(harness, input)?;

    tool_answer::<S>(harness, asked)
}

/// Asks the tool `S` `input` once it is offered, its answer left on its way.
fn ask_tool<S: ToolSpec>(harness: &mut Harness<Headless>, input: &S::Input) -> Result<Asked<Called>, Unheard> {
    let tools = harness.root::<Tools>();
    let revision = harness.wait_until(|harness| {
        let listed = harness.ask(tools, &ListTools)?;
        let Answered::Yes(Sheets { tools: sheets, revision }) = harness.answer(listed)? else {
            panic!("Tools answers ListTools");
        };
        let ready = sheets.iter().any(|sheet| sheet.name.as_str() == S::NAME);
        Ok(ready.then_some(revision))
    })?;

    let blob = harness.put(to_bytes(input)?)?;
    let request = CallTool { tool: Str::from_static(S::NAME), input: blob, caller: Caller::Owner, revision };

    harness.ask(tools, &request)
}

/// What the tool `S` answered `asked`: its output, or why it refused.
fn tool_answer<S: ToolSpec>(
    harness: &mut Harness<Headless>,
    asked: Asked<Called>,
) -> Result<Result<S::Output, Str>, Unheard> {
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("Tools answers {}", S::NAME);
    };
    match called {
        Called::Output(out) => {
            let Some(bytes) = harness.read(&out) else {
                panic!("output blob is readable");
            };
            let decoded =
                S::Output::from_value_bytes(bytes).unwrap_or_else(|error| panic!("decode {} output: {error}", S::NAME));
            Ok(Ok(decoded))
        }
        Called::Refused(why) => Ok(Err(why)),
        Called::Image { .. } => panic!("unexpected image reply"),
    }
}

fn wait_views_caught_up(
    harness: &mut Harness<Headless>,
    required_views: &[ViewName],
    target_seq: Seq,
) -> Result<(), Unheard> {
    let reactors = harness.root::<Reactors>();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = None;
    loop {
        harness.settle();
        let asked = harness.ask(reactors, &InspectReactors)?;
        if let Answered::Yes(snapshot) = harness.answer(asked)? {
            let ReactorsSnapshot { phase, ref views, .. } = snapshot;
            let ready = phase == ReactorRootPhase::Feeding
                && required_views.iter().all(|name| {
                    views.iter().any(|view| {
                        view.name == *name
                            && view.serving.is_some()
                            && view.reached_seq >= target_seq
                            && view.lag_entries == 0
                    })
                });
            if ready {
                return Ok(());
            }

            last = Some(snapshot);
        }

        if !harness.host().engine().is_idle() {
            continue;
        }
        assert!(Instant::now() < deadline, "timed out waiting for views to reach {target_seq:?}; last={last:?}");
        harness.host().park_idle(Some(Duration::from_millis(10)));
        harness.host().run_step();
    }
}

fn deploy_proof_and_branch_views(
    harness: &mut Harness<Headless>,
    views_wasm: &[u8],
) -> Result<(Ref<Tree>, Ref<Blob>), Unheard> {
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(views_wasm.to_vec()))?;
    let mut set = ReactorSet::default();
    for name in [ProofView::NAME, BranchView::NAME] {
        set.views.insert(name, ViewRef { bundle, name });
    }
    let set_ref = batch.stage(&set)?;
    batch.event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed)?;

    let evidence_blob = batch.stage(&Blob(b"cargo nextest ok".to_vec()))?;
    let mut entries = BTreeMap::new();
    entries.insert(Name::parse("lib.rs").expect("valid name"), Node::File(evidence_blob));
    let tree = batch.stage(&Tree::new(entries))?;
    let commit_ref = batch.stage(&Commit {
        tree,
        parents: Vec::new(),
        author: Some(text!("tester")),
        message: text!("seed tree"),
    })?;
    batch.event(&MAIN_SOURCE.move_to(commit_ref).into_event(), Cause::Seed)?;
    let target_seq = commit(harness, &batch)?;

    wait_views_caught_up(harness, &[ProofView::NAME, BranchView::NAME], target_seq)?;

    Ok((tree, evidence_blob))
}

#[test]
fn proof_tools_record_passes_detects_flakes_and_queries_tree_and_head() -> Result<(), Unheard> {
    // Catches ProofTools failing to append ProofRecorded, losing distinct Seq on repeated passes, missing flake
    // detection in bundled ProofView, accepting empty claims, or failing HeadRef resolution via BranchView.
    let Some(views_wasm) = bundled_views_wasm() else {
        return Ok(());
    };
    let dir = Scratch::new("proof-tools-e2e");
    let mut harness = build_harness(&dir)?;
    let (tree, evidence_blob) = deploy_proof_and_branch_views(&mut harness, views_wasm)?;

    let empty_refused = call_tool::<RecordProof>(
        &mut harness,
        &RecordProof { tree, claims: Vec::new(), evidence: ProofEvidence::None },
    )?;
    assert!(empty_refused.is_err(), "empty claims must be refused");

    let build_key = ProofKey {
        scope: ProofScope::Crate(CrateRoot::RepoRoot),
        kind: ProofKind::Build,
        prover: ProverKind::BloomerySabi,
    };
    let test_key = ProofKey {
        scope: ProofScope::Crate(CrateRoot::Directory(TreePath::parse("crates/demo").expect("valid path"))),
        kind: ProofKind::Test,
        prover: ProverKind::BloomeryWasm,
    };

    let pass_claim = RecordProof {
        tree,
        claims: vec![ProofClaim { key: build_key.clone(), verdict: ProofVerdict::Passed, duration_millis: 25 }],
        evidence: ProofEvidence::Artifact(evidence_blob.erase()),
    };
    let first = call_tool::<RecordProof>(&mut harness, &pass_claim)?.expect("first record_proof commits");
    let second = call_tool::<RecordProof>(&mut harness, &pass_claim)?.expect("second record_proof commits");
    assert!(second.seq > first.seq, "identical proof payloads must commit distinct journal sequences");

    wait_views_caught_up(&mut harness, &[ProofView::NAME], second.seq)?;

    let by_tree: ProofQueryOutput = call_tool::<QueryProofs>(
        &mut harness,
        &QueryProofs { target: ProofTarget::Tree(tree), required: vec![build_key.clone()] },
    )?
    .expect("query_proofs by tree succeeds");
    assert_eq!(by_tree.proofs.tree, tree);
    assert_eq!(by_tree.proofs.health(&build_key), ProofHealth::Passed { passes: 2, latest: second.seq });
    assert_eq!(by_tree.check, ProofRequirementCheck::Checked(ProofSatisfaction::Satisfied));

    let flake_pass = call_tool::<RecordProof>(
        &mut harness,
        &RecordProof {
            tree,
            claims: vec![ProofClaim { key: test_key.clone(), verdict: ProofVerdict::Passed, duration_millis: 10 }],
            evidence: ProofEvidence::None,
        },
    )?
    .expect("test pass commits");
    let flake_fail = call_tool::<RecordProof>(
        &mut harness,
        &RecordProof {
            tree,
            claims: vec![ProofClaim {
                key: test_key.clone(),
                verdict: ProofVerdict::Failed { detail: text!("non-deterministic assertion") },
                duration_millis: 11,
            }],
            evidence: ProofEvidence::None,
        },
    )?
    .expect("test failure commits");
    assert!(flake_fail.seq > flake_pass.seq);

    wait_views_caught_up(&mut harness, &[ProofView::NAME], flake_fail.seq)?;

    let by_head = call_tool::<QueryProofs>(
        &mut harness,
        &QueryProofs {
            target: ProofTarget::Head(HeadRef::EngineMain),
            required: vec![build_key.clone(), test_key.clone()],
        },
    )?
    .expect("query_proofs by EngineMain head succeeds");
    assert_eq!(by_head.proofs.tree, tree);
    assert_eq!(
        by_head.proofs.health(&test_key),
        ProofHealth::Flaky {
            passes: 1,
            failures: 1,
            latest: flake_fail.seq,
            last_failure: text!("non-deterministic assertion"),
        }
    );
    assert_eq!(
        by_head.check,
        ProofRequirementCheck::Checked(ProofSatisfaction::Unsatisfied {
            missing: Vec::new(),
            failed: Vec::new(),
            flaky: vec![test_key],
        })
    );

    let unchecked =
        call_tool::<QueryProofs>(&mut harness, &QueryProofs { target: ProofTarget::Tree(tree), required: Vec::new() })?
            .expect("query_proofs without required keys succeeds");
    assert_eq!(unchecked.check, ProofRequirementCheck::NotRequested);
    assert_eq!(unchecked.proofs.entries.len(), 2);

    Ok(())
}

#[test]
fn proofs_recorded_at_once_are_every_one_recorded() -> Result<(), Unheard> {
    // Catches proofs appended side by side at one head, each overtaken by the others until one runs out of retries and
    // is refused, though nothing else writes the log.
    let scratch = Scratch::new("proof-tools-burst");
    let mut harness = build_harness(&scratch)?;
    let key = ProofKey {
        scope: ProofScope::Crate(CrateRoot::RepoRoot),
        kind: ProofKind::Build,
        prover: ProverKind::BloomerySabi,
    };
    let claims = vec![ProofClaim { key, verdict: ProofVerdict::Passed, duration_millis: 25 }];
    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::default()).expect("stage tree");
    let first = ProofRecorded { tree, claims: claims.clone(), evidence: ProofEvidence::None };
    batch.event(&first, Cause::Seed).expect("stage the first proof");
    commit(&mut harness, &batch)?;
    let input = RecordProof { tree, claims, evidence: ProofEvidence::None };

    let mut asked = Vec::new();
    for _ in 0..16 {
        asked.push(ask_tool::<RecordProof>(&mut harness, &input)?);
    }
    for asked in asked {
        tool_answer::<RecordProof>(&mut harness, asked)?.expect("the proof is recorded");
    }

    Ok(())
}
