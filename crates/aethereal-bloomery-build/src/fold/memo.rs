//! `BuildMemo`: the result of every step a build went on with, by the digests of its module and input.

use super::event;
use crate::{SabiBlob, StepCompleted};
use aethereal_bloomery_journal::{Blob, Entry, Ref};
use aethereal_data::{DecodeError, Digest, Key, Plain};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// What names a step's answer: its module and its input. Everything a run reads is its input and what that cites, and
/// its clock and randomness are fixed, so two runs of one key come to one answer (ADR-0071).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.build.step_key")]
pub struct StepKey {
    /// The BLAKE3 hash of the module's `.wasm`.
    pub module: Digest,
    /// The Sabi digest of the framed input.
    pub input: Digest,
}

// Ordered as its fields are written: the module's digest, then the input's, each by its bytes.
impl Key for StepKey {}

/// A step's answer, as the journal keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.cached_step")]
pub struct CachedStep {
    /// The framed result.
    pub result: Ref<Blob>,
    /// Each framed artifact the run staged.
    pub staged: Vec<SabiBlob>,
}

/// Every step's answer the journal records, by its [`StepKey`]: folded from each [`StepCompleted`], whichever build
/// recorded it, so it is rebuilt whole from the log after a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.memo")]
pub struct BuildMemo {
    steps: BTreeMap<StepKey, CachedStep>,
}

impl BuildMemo {
    /// Folds `entry`: a [`StepCompleted`] is kept under its key, the first one of a key kept, and any other entry left.
    ///
    /// # Errors
    ///
    /// The decode's error when the entry claims to be a `StepCompleted` and its payload is not one; the memo is left as
    /// it was.
    pub fn fold(&mut self, entry: &Entry) -> Result<(), DecodeError> {
        if let Some(completed) = event::<StepCompleted>(entry)? {
            self.record(&completed);
        }

        Ok(())
    }

    /// Keeps `completed`'s answer under its key, unless one is kept there already: both are the same answer.
    pub fn record(&mut self, completed: &StepCompleted) {
        let key = StepKey { module: completed.module_digest, input: completed.input_digest };
        let cached = CachedStep { result: completed.result, staged: completed.staged.clone() };
        self.steps.entry(key).or_insert(cached);
    }

    /// The answer kept under `key`.
    #[must_use]
    pub fn get(&self, key: &StepKey) -> Option<&CachedStep> {
        self.steps.get(key)
    }

    /// How many answers are kept.
    #[must_use]
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether no answer is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{completed, entry, requested};
    use crate::{BuildRequested, BuildStage};

    #[test]
    fn each_completed_step_is_kept_under_its_module_and_input_and_other_entries_are_left() {
        // Catches a step kept under its input alone, which would answer one program's input with another's result, a
        // later record of a key replacing the first, and an entry of another kind read as a step.
        let mut memo = BuildMemo::default();
        let analyse = completed(BuildStage::Analyse, b"analyse", b"input", b"result");
        let emit = completed(BuildStage::Emit, b"emit", b"input", b"object");
        let again = completed(BuildStage::Analyse, b"analyse", b"input", b"other");
        for (seq, event) in [(1, &analyse), (2, &emit), (3, &again)] {
            memo.fold(&entry(seq, event)).unwrap_or_else(|error| panic!("the step folds: {error}"));
        }
        let requested = requested();
        memo.fold(&entry::<BuildRequested>(4, &requested)).unwrap_or_else(|error| panic!("folds: {error}"));

        assert_eq!(memo.len(), 2);
        let key =
            |completed: &StepCompleted| StepKey { module: completed.module_digest, input: completed.input_digest };
        assert_eq!(memo.get(&key(&analyse)).map(|cached| cached.result), Some(analyse.result));
        assert_eq!(memo.get(&key(&emit)).map(|cached| cached.result), Some(emit.result));
    }
}
