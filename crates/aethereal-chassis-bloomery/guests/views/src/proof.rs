//! [`ProofView`]: pure per-tree proof ledger view folded from [`ProofRecorded`] events, plus the typed tool specs
//! (`record_proof`, `query_proofs`) served by Bloomery's runtime `ProofTools`.

use aethereal_bloomery_journal::{HeadRef, Ref, Seq};
use aethereal_bloomery_proof::{
    ProofClaim, ProofEvidence, ProofKey, ProofLedger, ProofRecorded, ProofSatisfaction, TreeProofs,
};
use aethereal_bloomery_reactor::view;
use aethereal_bloomery_tree::Tree;
use aethereal_data::Plain;
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Query asked of [`ProofView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_query")]
pub enum ProofQuery {
    /// Every folded proof entry recorded against `tree`.
    ForTree(Ref<Tree>),
}

/// Pure view folded from [`ProofRecorded`] journal events via [`ProofLedger`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProofView {
    ledger: ProofLedger,
}

impl ProofView {
    /// Folded proof entries for `tree`.
    #[must_use]
    pub fn proofs_for(&self, tree: Ref<Tree>) -> TreeProofs {
        self.ledger.proofs_for(tree)
    }
}

#[view(
    name = "bloomery.proof",
    doc = "Tracks per-tree proof claims and automatic flake detection folded from ProofRecorded events.",
    query = ProofQuery,
    answer = TreeProofs,
)]
impl ProofView {
    #[query]
    fn query(&self, query: &ProofQuery) -> Result<TreeProofs> {
        match query {
            ProofQuery::ForTree(tree) => Ok(self.ledger.proofs_for(*tree)),
        }
    }

    #[on]
    fn proof_recorded(&mut self, recorded: ProofRecorded, entry: &Entry) -> Result<()> {
        self.ledger.record(entry.seq, recorded);

        Ok(())
    }
}

/// Input of `record_proof`: append one [`ProofRecorded`] event for `tree` to the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.proof_tools.record_proof")]
#[tool(
    name = "record_proof",
    output = ProofCommitted,
    doc = "Records one or more immutable proof claims against a content-addressed tree in the journal and returns \
           the committed journal sequence. Refuses empty claim lists.",
)]
pub struct RecordProof {
    /// Immutable content-addressed tree the claims were proven against.
    pub tree: Ref<Tree>,
    /// Non-empty set of proof claims observed for `tree`.
    pub claims: Vec<ProofClaim>,
    /// Supporting evidence artifact for this proof run, if any.
    pub evidence: ProofEvidence,
}

/// Output of `record_proof`: the journal sequence that committed the [`ProofRecorded`] event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_tools.proof_committed")]
pub struct ProofCommitted {
    /// Journal sequence of the appended [`ProofRecorded`] event.
    pub seq: Seq,
}

/// Which tree `query_proofs` inspects.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_tools.target")]
pub enum ProofTarget {
    /// Inspect proofs directly for a content-addressed tree.
    Tree(Ref<Tree>),
    /// Resolve a typed branch head through `BranchView` to its tip commit's tree, then inspect proofs for that tree.
    Head(HeadRef),
}

/// Input of `query_proofs`: read folded proofs from [`ProofView`], optionally evaluating a required checklist.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.proof_tools.query_proofs")]
#[tool(
    name = "query_proofs",
    output = ProofQueryOutput,
    doc = "Queries ProofView for all folded proof entries of a tree (or a branch head's tip tree), and evaluates \
           satisfaction against `required` when non-empty. Read only.",
)]
pub struct QueryProofs {
    /// Tree or branch head to query proofs for.
    pub target: ProofTarget,
    /// Required proof keys to evaluate against the tree's proofs; leave empty to skip satisfaction checking.
    pub required: Vec<ProofKey>,
}

/// Satisfaction evaluation attached to [`ProofQueryOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_tools.requirement_check")]
pub enum ProofRequirementCheck {
    /// No `required` keys were supplied in [`QueryProofs`].
    NotRequested,
    /// Result of evaluating [`TreeProofs::satisfies`] against `required`.
    Checked(ProofSatisfaction),
}

/// Output of `query_proofs`: the tree's folded proofs and optional requirement check.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_tools.query_output")]
pub struct ProofQueryOutput {
    /// Folded proofs for the resolved tree.
    pub proofs: TreeProofs,
    /// Satisfaction check result when `QueryProofs::required` was non-empty.
    pub check: ProofRequirementCheck,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry};
    use aethereal_bloomery_proof::{CrateRoot, ProofHealth, ProofKind, ProofScope, ProofVerdict, ProverKind};
    use aethereal_bloomery_reactor::{ViewFoldStep, ViewQueryReply, ViewRun, from_bare, to_bare};
    use aethereal_bloomery_tree::{Name, Node, Tree};
    use aethereal_data::{Kind, KindId, text, to_bytes};
    use alloc::collections::BTreeMap;
    use alloc::vec;

    fn proof_entry(seq: u64, recorded: &ProofRecorded) -> Entry {
        Entry {
            seq: Seq::new(seq),
            kind_key: ProofRecorded::KEY,
            kind_id: KindId::of::<ProofRecorded>(),
            payload: to_bytes(recorded).expect("encode ProofRecorded"),
            citations: Vec::new(),
            cause: Cause::Seed,
            recorded_at_millis: 0,
        }
    }

    fn query_tree(run: &ViewRun, tree: Ref<Tree>) -> TreeProofs {
        let raw = to_bare(&ProofQuery::ForTree(tree)).expect("encode ProofQuery");
        let ViewQueryReply::Answer { payload, .. } = run.query(&raw) else {
            panic!("ProofView answers ProofQuery::ForTree");
        };

        from_bare(&payload).expect("decode TreeProofs")
    }

    #[test]
    fn proof_view_folds_recorded_events_and_answers_queries_per_tree() {
        // Catches ProofView dropping Entry::seq, failing to deserialize ProofRecorded, mixing trees, or missing flakes.
        let mut batch = Batch::new();
        let tree_a = batch.stage(&Tree::empty()).expect("stage tree_a");
        let blob = batch.stage(&Blob(vec![7, 8, 9])).expect("stage blob");
        let mut map = BTreeMap::new();
        map.insert(Name::parse("main.rs").expect("valid name"), Node::File(blob));
        let tree_b = batch.stage(&Tree::new(map)).expect("stage tree_b");

        let key = ProofKey {
            scope: ProofScope::Crate(CrateRoot::RepoRoot),
            kind: ProofKind::Test,
            prover: ProverKind::BloomeryWasm,
        };
        let mut run = ViewRun::new::<ProofView>();

        let pass = ProofRecorded {
            tree: tree_a,
            claims: vec![ProofClaim { key: key.clone(), verdict: ProofVerdict::Passed, duration_millis: 12 }],
            evidence: ProofEvidence::Artifact(blob.erase()),
        };
        assert_eq!(run.fold_batch(vec![proof_entry(3, &pass)]), ViewFoldStep::Done);

        let first_answer = query_tree(&run, tree_a);
        assert_eq!(first_answer.health(&key), ProofHealth::Passed { passes: 1, latest: Seq::new(3) });
        assert_eq!(
            first_answer.entry(&key).map(|entry| entry.latest_evidence),
            Some(ProofEvidence::Artifact(blob.erase()))
        );

        let fail = ProofRecorded {
            tree: tree_a,
            claims: vec![ProofClaim {
                key: key.clone(),
                verdict: ProofVerdict::Failed { detail: text!("flaky failure") },
                duration_millis: 19,
            }],
            evidence: ProofEvidence::None,
        };
        assert_eq!(run.fold_batch(vec![proof_entry(7, &fail)]), ViewFoldStep::Done);

        let flaky_answer = query_tree(&run, tree_a);
        assert_eq!(
            flaky_answer.health(&key),
            ProofHealth::Flaky { passes: 1, failures: 1, latest: Seq::new(7), last_failure: text!("flaky failure") }
        );

        let empty_answer = query_tree(&run, tree_b);
        assert!(empty_answer.entries.is_empty());
        assert_eq!(empty_answer.health(&key), ProofHealth::Unproven);
    }
}
