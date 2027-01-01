//! In-memory fold state for [`ProofRecorded`] events, shared by `ProofView` and unit tests.

use crate::{ProofEntry, ProofEvidence, ProofHealth, ProofKey, ProofRecorded, TreeProofs};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_tree::Tree;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Folded per-tree proof ledger keyed by immutable [`Ref<Tree>`] and canonical [`ProofKey`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProofLedger {
    trees: BTreeMap<Ref<Tree>, BTreeMap<ProofKey, ProofEntry>>,
}

impl ProofLedger {
    /// Creates an empty proof ledger.
    #[must_use]
    pub const fn new() -> Self {
        Self { trees: BTreeMap::new() }
    }

    /// Folds one [`ProofRecorded`] event committed at journal sequence `seq` into the ledger.
    pub fn record(&mut self, seq: Seq, recorded: ProofRecorded) {
        if recorded.claims.is_empty() {
            return;
        }
        let entries = self.trees.entry(recorded.tree).or_default();
        for claim in recorded.claims {
            let entry = entries.entry(claim.key.clone()).or_insert_with(|| ProofEntry {
                key: claim.key,
                health: ProofHealth::Unproven,
                latest_evidence: ProofEvidence::None,
            });
            let updated = entry.health.apply(&claim.verdict, seq);
            let has_artifact = matches!(recorded.evidence, ProofEvidence::Artifact(_));
            if updated && has_artifact {
                entry.latest_evidence = recorded.evidence;
            }
        }
    }

    /// Returns all folded proof entries for `tree` in canonical [`ProofKey`] order.
    #[must_use]
    pub fn proofs_for(&self, tree: Ref<Tree>) -> TreeProofs {
        let entries: Vec<ProofEntry> = match self.trees.get(&tree) {
            Some(map) => map.values().cloned().collect(),
            None => Vec::new(),
        };

        TreeProofs { tree, entries }
    }

    /// Returns the folded [`ProofHealth`] for `(tree, key)`, or [`ProofHealth::Unproven`] when absent.
    #[must_use]
    pub fn health(&self, tree: Ref<Tree>, key: &ProofKey) -> ProofHealth {
        let found = self.trees.get(&tree).and_then(|map| map.get(key));
        match found {
            Some(entry) => entry.health.clone(),
            None => ProofHealth::Unproven,
        }
    }

    /// Number of distinct trees with at least one folded proof entry.
    #[must_use]
    pub fn tree_count(&self) -> usize {
        self.trees.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CrateRoot, ProofClaim, ProofKind, ProofSatisfaction, ProofScope, ProofVerdict, ProverKind};
    use aethereal_bloomery_journal::{Batch, Blob};
    use aethereal_bloomery_tree::{Name, Node, Tree, TreePath};
    use aethereal_data::text;
    use alloc::vec;

    fn sample_trees() -> (Ref<Tree>, Ref<Tree>, Ref<Blob>, Ref<Blob>) {
        let mut batch = Batch::new();
        let tree_a = batch.stage(&Tree::empty()).expect("stage tree_a");
        let blob_a = batch.stage(&Blob(vec![0xAA])).expect("stage blob_a");
        let blob_b = batch.stage(&Blob(vec![0xBB])).expect("stage blob_b");
        let mut entries = BTreeMap::new();
        entries.insert(Name::parse("lib.rs").expect("valid name"), Node::File(blob_a));
        let tree_b = batch.stage(&Tree { entries }).expect("stage tree_b");

        (tree_a, tree_b, blob_a, blob_b)
    }

    fn key(scope: ProofScope, kind: ProofKind, prover: ProverKind) -> ProofKey {
        ProofKey { scope, kind, prover }
    }

    fn seq(n: u64) -> Seq {
        Seq::new(n)
    }

    fn record_one(
        ledger: &mut ProofLedger,
        at: u64,
        tree: Ref<Tree>,
        key: ProofKey,
        verdict: ProofVerdict,
        evidence: ProofEvidence,
    ) {
        let event = ProofRecorded { tree, claims: vec![ProofClaim { key, verdict, duration_millis: 10 }], evidence };
        ledger.record(seq(at), event);
    }

    #[test]
    fn repeated_passes_and_failures_increment_counts_and_advance_latest_seq() {
        // Catches overwritten counts or stale latest Seq when the same proof runs multiple times.
        let (tree, _, blob_a, blob_b) = sample_trees();
        let build_key = key(ProofScope::Crate(CrateRoot::RepoRoot), ProofKind::Build, ProverKind::BloomerySabi);
        let lint_key = key(ProofScope::Tree, ProofKind::Lint, ProverKind::BloomeryEnvironment);
        let mut ledger = ProofLedger::new();

        record_one(
            &mut ledger,
            1,
            tree,
            build_key.clone(),
            ProofVerdict::Passed,
            ProofEvidence::Artifact(blob_a.erase()),
        );
        record_one(&mut ledger, 4, tree, build_key.clone(), ProofVerdict::Passed, ProofEvidence::None);
        record_one(
            &mut ledger,
            2,
            tree,
            lint_key.clone(),
            ProofVerdict::Failed { detail: text!("first err") },
            ProofEvidence::Artifact(blob_a.erase()),
        );
        record_one(
            &mut ledger,
            5,
            tree,
            lint_key.clone(),
            ProofVerdict::Failed { detail: text!("second err") },
            ProofEvidence::Artifact(blob_b.erase()),
        );

        let proofs = ledger.proofs_for(tree);
        assert_eq!(proofs.health(&build_key), ProofHealth::Passed { passes: 2, latest: seq(4) });
        assert_eq!(
            proofs.entry(&build_key).map(|entry| entry.latest_evidence),
            Some(ProofEvidence::Artifact(blob_a.erase()))
        );
        assert_eq!(
            proofs.health(&lint_key),
            ProofHealth::Failed { failures: 2, latest: seq(5), detail: text!("second err") }
        );
        assert_eq!(
            proofs.entry(&lint_key).map(|entry| entry.latest_evidence),
            Some(ProofEvidence::Artifact(blob_b.erase()))
        );
    }

    #[test]
    fn flake_detection_is_automatic_and_order_independent() {
        // Catches asymmetric Passed+Failed vs Failed+Passed transitions or failing to update counts once Flaky.
        let (tree, _, _, _) = sample_trees();
        let k = key(
            ProofScope::Crate(CrateRoot::Directory(TreePath::parse("crates/app").expect("valid path"))),
            ProofKind::Test,
            ProverKind::BloomeryWasm,
        );

        let mut pass_first = ProofLedger::new();
        record_one(&mut pass_first, 1, tree, k.clone(), ProofVerdict::Passed, ProofEvidence::None);
        record_one(
            &mut pass_first,
            2,
            tree,
            k.clone(),
            ProofVerdict::Failed { detail: text!("assertion failed") },
            ProofEvidence::None,
        );

        let mut fail_first = ProofLedger::new();
        record_one(
            &mut fail_first,
            1,
            tree,
            k.clone(),
            ProofVerdict::Failed { detail: text!("assertion failed") },
            ProofEvidence::None,
        );
        record_one(&mut fail_first, 2, tree, k.clone(), ProofVerdict::Passed, ProofEvidence::None);

        let expected =
            ProofHealth::Flaky { passes: 1, failures: 1, latest: seq(2), last_failure: text!("assertion failed") };
        assert_eq!(pass_first.health(tree, &k), expected);
        assert_eq!(fail_first.health(tree, &k), expected);

        record_one(&mut pass_first, 3, tree, k.clone(), ProofVerdict::Passed, ProofEvidence::None);
        assert_eq!(
            pass_first.health(tree, &k),
            ProofHealth::Flaky { passes: 2, failures: 1, latest: seq(3), last_failure: text!("assertion failed") }
        );

        record_one(
            &mut pass_first,
            4,
            tree,
            k.clone(),
            ProofVerdict::Failed { detail: text!("second flake") },
            ProofEvidence::None,
        );
        assert_eq!(
            pass_first.health(tree, &k),
            ProofHealth::Flaky { passes: 2, failures: 2, latest: seq(4), last_failure: text!("second flake") }
        );
    }

    #[test]
    fn skipped_transitions_never_erase_prior_pass_fail_or_flaky_evidence() {
        // Catches a late Skipped run clobbering Passed, Failed, or Flaky health, or failing to promote Skipped once a real run happens.
        let (tree, _, blob_a, blob_b) = sample_trees();
        let skip_then_pass = key(ProofScope::Tree, ProofKind::Format, ProverKind::BloomeryEnvironment);
        let skip_then_fail = key(ProofScope::Tree, ProofKind::Lint, ProverKind::BloomeryEnvironment);
        let pass_then_skip = key(ProofScope::Tree, ProofKind::Build, ProverKind::BloomerySabi);
        let fail_then_skip = key(ProofScope::Tree, ProofKind::Test, ProverKind::BloomeryWasm);
        let flaky_then_skip = key(ProofScope::Tree, ProofKind::Scenario, ProverKind::Human);
        let mut ledger = ProofLedger::new();

        record_one(
            &mut ledger,
            1,
            tree,
            skip_then_pass.clone(),
            ProofVerdict::Skipped { reason: text!("offline") },
            ProofEvidence::None,
        );
        record_one(
            &mut ledger,
            2,
            tree,
            skip_then_pass.clone(),
            ProofVerdict::Skipped { reason: text!("still offline") },
            ProofEvidence::None,
        );
        assert_eq!(
            ledger.health(tree, &skip_then_pass),
            ProofHealth::Skipped { runs: 2, latest: seq(2), reason: text!("still offline") }
        );
        record_one(&mut ledger, 3, tree, skip_then_pass.clone(), ProofVerdict::Passed, ProofEvidence::None);
        assert_eq!(ledger.health(tree, &skip_then_pass), ProofHealth::Passed { passes: 1, latest: seq(3) });

        record_one(
            &mut ledger,
            4,
            tree,
            skip_then_fail.clone(),
            ProofVerdict::Skipped { reason: text!("not ready") },
            ProofEvidence::None,
        );
        record_one(
            &mut ledger,
            5,
            tree,
            skip_then_fail.clone(),
            ProofVerdict::Failed { detail: text!("broken") },
            ProofEvidence::None,
        );
        assert_eq!(
            ledger.health(tree, &skip_then_fail),
            ProofHealth::Failed { failures: 1, latest: seq(5), detail: text!("broken") }
        );

        record_one(
            &mut ledger,
            6,
            tree,
            pass_then_skip.clone(),
            ProofVerdict::Passed,
            ProofEvidence::Artifact(blob_a.erase()),
        );
        record_one(
            &mut ledger,
            7,
            tree,
            pass_then_skip.clone(),
            ProofVerdict::Skipped { reason: text!("cached") },
            ProofEvidence::Artifact(blob_b.erase()),
        );
        assert_eq!(ledger.health(tree, &pass_then_skip), ProofHealth::Passed { passes: 1, latest: seq(6) });
        assert_eq!(
            ledger.proofs_for(tree).entry(&pass_then_skip).map(|entry| entry.latest_evidence),
            Some(ProofEvidence::Artifact(blob_a.erase()))
        );

        record_one(
            &mut ledger,
            8,
            tree,
            fail_then_skip.clone(),
            ProofVerdict::Failed { detail: text!("boom") },
            ProofEvidence::None,
        );
        record_one(
            &mut ledger,
            9,
            tree,
            fail_then_skip.clone(),
            ProofVerdict::Skipped { reason: text!("aborted") },
            ProofEvidence::None,
        );
        assert_eq!(
            ledger.health(tree, &fail_then_skip),
            ProofHealth::Failed { failures: 1, latest: seq(8), detail: text!("boom") }
        );

        record_one(&mut ledger, 10, tree, flaky_then_skip.clone(), ProofVerdict::Passed, ProofEvidence::None);
        record_one(
            &mut ledger,
            11,
            tree,
            flaky_then_skip.clone(),
            ProofVerdict::Failed { detail: text!("intermittent") },
            ProofEvidence::None,
        );
        record_one(
            &mut ledger,
            12,
            tree,
            flaky_then_skip.clone(),
            ProofVerdict::Skipped { reason: text!("quarantined") },
            ProofEvidence::None,
        );
        assert_eq!(
            ledger.health(tree, &flaky_then_skip),
            ProofHealth::Flaky { passes: 1, failures: 1, latest: seq(11), last_failure: text!("intermittent") }
        );
    }

    #[test]
    fn satisfies_checks_superset_and_classifies_missing_failed_and_flaky() {
        // Catches decider policy checks failing when extra proofs exist, treating Skipped as Passed, or misclassifying Failed/Flaky.
        let (tree_a, tree_b, _, _) = sample_trees();
        let build = key(ProofScope::Crate(CrateRoot::RepoRoot), ProofKind::Build, ProverKind::BloomerySabi);
        let format = key(ProofScope::Tree, ProofKind::Format, ProverKind::BloomeryEnvironment);
        let skipped = key(ProofScope::Tree, ProofKind::Scenario, ProverKind::Human);
        let unproven = key(ProofScope::Tree, ProofKind::Lint, ProverKind::External { runner: text!("ci") });
        let failed = key(ProofScope::Tree, ProofKind::Test, ProverKind::BloomeryWasm);
        let flaky = key(
            ProofScope::Item { crate_root: CrateRoot::RepoRoot, name: text!("timing") },
            ProofKind::Test,
            ProverKind::BloomeryWasm,
        );
        let mut ledger = ProofLedger::new();

        record_one(&mut ledger, 1, tree_a, build.clone(), ProofVerdict::Passed, ProofEvidence::None);
        record_one(&mut ledger, 2, tree_a, format.clone(), ProofVerdict::Passed, ProofEvidence::None);
        record_one(
            &mut ledger,
            3,
            tree_a,
            skipped.clone(),
            ProofVerdict::Skipped { reason: text!("manual") },
            ProofEvidence::None,
        );
        record_one(
            &mut ledger,
            4,
            tree_a,
            failed.clone(),
            ProofVerdict::Failed { detail: text!("panic") },
            ProofEvidence::None,
        );
        record_one(&mut ledger, 5, tree_a, flaky.clone(), ProofVerdict::Passed, ProofEvidence::None);
        record_one(
            &mut ledger,
            6,
            tree_a,
            flaky.clone(),
            ProofVerdict::Failed { detail: text!("race") },
            ProofEvidence::None,
        );

        let proofs_a = ledger.proofs_for(tree_a);
        assert_eq!(proofs_a.satisfies(core::slice::from_ref(&build)), ProofSatisfaction::Satisfied);
        assert_eq!(proofs_a.satisfies(&[build.clone(), format.clone()]), ProofSatisfaction::Satisfied);
        assert!(proofs_a.satisfies(&[]).is_satisfied());

        let check = proofs_a.satisfies(&[
            build.clone(),
            skipped.clone(),
            unproven.clone(),
            failed.clone(),
            flaky.clone(),
            unproven.clone(),
        ]);
        assert_eq!(
            check,
            ProofSatisfaction::Unsatisfied {
                missing: vec![skipped, unproven],
                failed: vec![failed],
                flaky: vec![flaky],
            }
        );

        // Separate tree stays completely isolated.
        let proofs_b = ledger.proofs_for(tree_b);
        assert!(proofs_b.entries.is_empty());
        assert_eq!(proofs_b.health(&build), ProofHealth::Unproven);
        assert_eq!(
            proofs_b.satisfies(core::slice::from_ref(&build)),
            ProofSatisfaction::Unsatisfied { missing: vec![build], failed: Vec::new(), flaky: Vec::new() }
        );
        assert_eq!(ledger.tree_count(), 1);
    }
}
