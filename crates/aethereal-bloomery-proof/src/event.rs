//! Immutable journal event recording proof claims observed against a content-addressed tree.

use crate::ProofKey;
use aethereal_bloomery_journal::{ErasedRef, Ref};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Migrate, Plain, Str};
use alloc::vec::Vec;

/// Outcome of running one proof check.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof.verdict")]
pub enum ProofVerdict {
    /// The check succeeded.
    Passed,
    /// The check failed with diagnostic detail.
    Failed {
        /// Summary or diagnostic output explaining the failure.
        detail: Str,
    },
    /// The check was skipped without proving or disproving the claim.
    Skipped {
        /// Explanation of why the check did not run.
        reason: Str,
    },
}

/// One verdict for one [`ProofKey`], with the elapsed execution duration.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof.claim")]
pub struct ProofClaim {
    /// Identity of the proof claim.
    pub key: ProofKey,
    /// Observed verdict.
    pub verdict: ProofVerdict,
    /// Wall-clock duration of the check in milliseconds.
    pub duration_millis: u32,
}

/// Supporting journal artifact attached to a [`ProofRecorded`] event, if any.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof.evidence")]
pub enum ProofEvidence {
    /// No separate evidence artifact was attached.
    #[default]
    None,
    /// Reference to an immutable journal artifact (such as logs, diagnostics, or a report blob).
    Artifact(ErasedRef),
}

/// Append-only journal event asserting one or more [`ProofClaim`]s observed against an immutable [`Tree`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.proof.recorded")]
pub struct ProofRecorded {
    /// Immutable content-addressed tree the claims apply to.
    pub tree: Ref<Tree>,
    /// Claims observed in this proof run.
    pub claims: Vec<ProofClaim>,
    /// Supporting evidence artifact for this proof run, if any.
    pub evidence: ProofEvidence,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CrateRoot, ProofKind, ProofScope, ProverKind};
    use aethereal_bloomery_journal::{Batch, Blob, Journaled};
    use aethereal_bloomery_tree::{Tree, TreePath};
    use aethereal_data::{Budget, Migrate, NamedSchema, Schema, SchemaNodes, from_bytes, text, to_bytes};
    use alloc::vec;

    #[test]
    fn proof_recorded_roundtrips_through_plain_and_migrate() {
        // Catches any schema/wire mismatch or broken Migrate derive on ProofRecorded across all verdict/evidence variants.
        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::empty()).expect("stage empty tree");
        let blob = batch.stage(&Blob(vec![1, 2, 3])).expect("stage evidence blob");
        let crate_dir = TreePath::parse("crates/demo").expect("valid crate path");
        let recorded = ProofRecorded {
            tree,
            claims: vec![
                ProofClaim {
                    key: ProofKey {
                        scope: ProofScope::Crate(CrateRoot::Directory(crate_dir)),
                        kind: ProofKind::Test,
                        prover: ProverKind::BloomeryWasm,
                    },
                    verdict: ProofVerdict::Passed,
                    duration_millis: 42,
                },
                ProofClaim {
                    key: ProofKey {
                        scope: ProofScope::Tree,
                        kind: ProofKind::Lint,
                        prover: ProverKind::External { runner: text!("ci") },
                    },
                    verdict: ProofVerdict::Failed { detail: text!("unused variable") },
                    duration_millis: 15,
                },
                ProofClaim {
                    key: ProofKey { scope: ProofScope::Tree, kind: ProofKind::Scenario, prover: ProverKind::Human },
                    verdict: ProofVerdict::Skipped { reason: text!("no gpu") },
                    duration_millis: 0,
                },
            ],
            evidence: ProofEvidence::Artifact(blob.erase()),
        };

        let bytes = to_bytes(&recorded).expect("encode ProofRecorded");
        let decoded: ProofRecorded = from_bytes(&bytes, &mut Budget::new(16_384)).expect("decode ProofRecorded");
        assert_eq!(decoded, recorded);

        let nodes = SchemaNodes::of(&ProofRecorded::SHAPE);
        let schema = NamedSchema::of(&nodes);
        let migrated = <ProofRecorded as Migrate<Journaled>>::migrate(&schema, &bytes, &mut Budget::new(16_384))
            .expect("migrate ProofRecorded");
        assert_eq!(migrated, recorded);
    }
}
