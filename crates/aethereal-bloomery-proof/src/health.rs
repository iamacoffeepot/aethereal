//! Folded proof health, automatic flake detection, and policy-free decider evaluation over [`TreeProofs`].

use crate::{ProofEvidence, ProofKey, ProofVerdict};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// Aggregated verification health for one `(Ref<Tree>, ProofKey)` pair across all folded [`ProofRecorded`](crate::ProofRecorded)
/// events.
///
/// Because a [`Tree`] is immutable, observing both [`ProofVerdict::Passed`] and [`ProofVerdict::Failed`] for the same
/// `(tree, key)` automatically transitions health to [`Self::Flaky`], regardless of the order in which they arrived.
/// Observing [`ProofVerdict::Skipped`] never erases prior `Passed`, `Failed`, or `Flaky` evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof.health")]
pub enum ProofHealth {
    /// No claim has been recorded yet for this key on this tree.
    #[default]
    Unproven,
    /// Every substantive observation so far passed.
    Passed {
        /// Number of recorded passing runs.
        passes: u32,
        /// Latest journal sequence that recorded a passing run.
        latest: Seq,
    },
    /// Every substantive observation so far failed.
    Failed {
        /// Number of recorded failing runs.
        failures: u32,
        /// Latest journal sequence that recorded a failing run.
        latest: Seq,
        /// Diagnostic detail from the most recent failure.
        detail: Str,
    },
    /// Only skipped runs have been recorded so far.
    Skipped {
        /// Number of recorded skipped runs.
        runs: u32,
        /// Latest journal sequence that recorded a skipped run.
        latest: Seq,
        /// Reason from the most recent skip.
        reason: Str,
    },
    /// Both passing and failing runs have been recorded against the same immutable tree.
    Flaky {
        /// Number of recorded passing runs.
        passes: u32,
        /// Number of recorded failing runs.
        failures: u32,
        /// Latest journal sequence that recorded either a pass or a failure.
        latest: Seq,
        /// Diagnostic detail from the most recent failure.
        last_failure: Str,
    },
}

impl ProofHealth {
    /// Folds one verdict observed at journal sequence `seq` into this health state.
    ///
    /// Returns `true` when the observation updated health, or `false` when a `Skipped` verdict was ignored to
    /// preserve existing `Passed`, `Failed`, or `Flaky` evidence.
    pub fn apply(&mut self, verdict: &ProofVerdict, seq: Seq) -> bool {
        let current = core::mem::take(self);
        let (next, updated) = match (current, verdict) {
            (Self::Unproven | Self::Skipped { .. }, ProofVerdict::Passed) => {
                (Self::Passed { passes: 1, latest: seq }, true)
            }
            (Self::Unproven | Self::Skipped { .. }, ProofVerdict::Failed { detail }) => {
                (Self::Failed { failures: 1, latest: seq, detail: detail.clone() }, true)
            }
            (Self::Unproven, ProofVerdict::Skipped { reason }) => {
                (Self::Skipped { runs: 1, latest: seq, reason: reason.clone() }, true)
            }
            (Self::Skipped { runs, latest, .. }, ProofVerdict::Skipped { reason }) => {
                (Self::Skipped { runs: runs.saturating_add(1), latest: latest.max(seq), reason: reason.clone() }, true)
            }
            (Self::Passed { passes, latest }, ProofVerdict::Passed) => {
                (Self::Passed { passes: passes.saturating_add(1), latest: latest.max(seq) }, true)
            }
            (Self::Passed { passes, latest }, ProofVerdict::Failed { detail }) => {
                (Self::Flaky { passes, failures: 1, latest: latest.max(seq), last_failure: detail.clone() }, true)
            }
            (Self::Failed { failures, latest, detail }, ProofVerdict::Passed) => {
                (Self::Flaky { passes: 1, failures, latest: latest.max(seq), last_failure: detail }, true)
            }
            (Self::Failed { failures, latest, .. }, ProofVerdict::Failed { detail }) => (
                Self::Failed { failures: failures.saturating_add(1), latest: latest.max(seq), detail: detail.clone() },
                true,
            ),
            (Self::Flaky { passes, failures, latest, last_failure }, ProofVerdict::Passed) => (
                Self::Flaky { passes: passes.saturating_add(1), failures, latest: latest.max(seq), last_failure },
                true,
            ),
            (Self::Flaky { passes, failures, latest, .. }, ProofVerdict::Failed { detail }) => (
                Self::Flaky {
                    passes,
                    failures: failures.saturating_add(1),
                    latest: latest.max(seq),
                    last_failure: detail.clone(),
                },
                true,
            ),
            (
                preserved @ (Self::Passed { .. } | Self::Failed { .. } | Self::Flaky { .. }),
                ProofVerdict::Skipped { .. },
            ) => (preserved, false),
        };
        *self = next;

        updated
    }
}

/// One folded entry inside [`TreeProofs`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof.entry")]
pub struct ProofEntry {
    /// Proof identity.
    pub key: ProofKey,
    /// Aggregated verification health.
    pub health: ProofHealth,
    /// Latest supporting evidence artifact attached to a substantive proof run for `key`.
    pub latest_evidence: ProofEvidence,
}

/// Result of checking a decider-supplied list of required [`ProofKey`]s against a [`TreeProofs`] snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof.satisfaction")]
pub enum ProofSatisfaction {
    /// Every required key is in [`ProofHealth::Passed`].
    Satisfied,
    /// One or more required keys are not passing.
    Unsatisfied {
        /// Required keys that are [`ProofHealth::Unproven`] or [`ProofHealth::Skipped`].
        missing: Vec<ProofKey>,
        /// Required keys that are [`ProofHealth::Failed`].
        failed: Vec<ProofKey>,
        /// Required keys that are [`ProofHealth::Flaky`].
        flaky: Vec<ProofKey>,
    },
}

impl ProofSatisfaction {
    /// Whether all required proofs are satisfied.
    #[must_use]
    pub const fn is_satisfied(&self) -> bool {
        matches!(self, Self::Satisfied)
    }
}

/// All folded proof entries recorded for one immutable [`Tree`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof.tree_proofs")]
pub struct TreeProofs {
    /// The immutable tree these proofs apply to.
    pub tree: Ref<Tree>,
    /// Folded entries for every [`ProofKey`] recorded against `tree`, in canonical key order when built by
    /// [`ProofLedger`](crate::ProofLedger).
    pub entries: Vec<ProofEntry>,
}

impl TreeProofs {
    /// An empty proof set for `tree`.
    #[must_use]
    pub const fn empty(tree: Ref<Tree>) -> Self {
        Self { tree, entries: Vec::new() }
    }

    /// Looks up the folded entry for `key`, if one has been recorded.
    #[must_use]
    pub fn entry(&self, key: &ProofKey) -> Option<&ProofEntry> {
        self.entries.iter().find(|entry| entry.key == *key)
    }

    /// Returns the folded [`ProofHealth`] for `key`, or [`ProofHealth::Unproven`] when absent.
    #[must_use]
    pub fn health(&self, key: &ProofKey) -> ProofHealth {
        match self.entry(key) {
            Some(entry) => entry.health.clone(),
            None => ProofHealth::Unproven,
        }
    }

    /// Evaluates whether every key in `required` is [`ProofHealth::Passed`].
    ///
    /// Extra passing or failing proofs outside `required` do not block satisfaction: deciders check only whether the
    /// proven set matches or exceeds their own required checklist. Both [`ProofHealth::Unproven`] and
    /// [`ProofHealth::Skipped`] count as `missing` unless the decider inspects [`Self::health`] directly.
    #[must_use]
    pub fn satisfies(&self, required: &[ProofKey]) -> ProofSatisfaction {
        let mut missing = Vec::new();
        let mut failed = Vec::new();
        let mut flaky = Vec::new();
        for key in required {
            match self.health(key) {
                ProofHealth::Passed { .. } => {}
                ProofHealth::Unproven | ProofHealth::Skipped { .. } => push_unique(&mut missing, key),
                ProofHealth::Failed { .. } => push_unique(&mut failed, key),
                ProofHealth::Flaky { .. } => push_unique(&mut flaky, key),
            }
        }

        if missing.is_empty() && failed.is_empty() && flaky.is_empty() {
            ProofSatisfaction::Satisfied
        } else {
            ProofSatisfaction::Unsatisfied { missing, failed, flaky }
        }
    }
}

fn push_unique(list: &mut Vec<ProofKey>, key: &ProofKey) {
    if !list.contains(key) {
        list.push(key.clone());
    }
}
