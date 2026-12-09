//! `BuildProgress`: where each build stands, folded from its events.

use super::event;
use crate::{BuildCompleted, BuildFailed, BuildRequested, BuildStage, StepCompleted, StepFailed};
use aethereal_bloomery_journal::{Blob, Entry, Ref, Seq};
use aethereal_data::{DecodeError, Plain, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// How a build stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.status")]
pub enum BuildStatus {
    /// It was requested, and has not ended.
    Running,
    /// It linked its target.
    Completed {
        /// The linked module's raw `.wasm`.
        wasm: Ref<Blob>,
        /// How many of its steps it took from the journal.
        cached_steps: u32,
        /// How many of its steps it ran.
        ran_steps: u32,
        /// Every crate's diagnostics, rendered.
        diagnostics: Str,
    },
    /// It did not.
    Failed {
        /// The crate it failed on.
        failed_crate: Str,
        /// What went wrong.
        detail: Str,
        /// Every crate's diagnostics up to the failure, rendered.
        diagnostics: Str,
    },
}

/// A step a build recorded as failed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.failed_step")]
pub struct FailedStep {
    /// The program it ran.
    pub stage: BuildStage,
    /// The crate it ran for.
    pub crate_name: Str,
    /// The unit of the crate it ran for.
    pub unit_name: Str,
    /// What went wrong.
    pub detail: Str,
}

/// One build, as its events have told it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.record")]
pub struct BuildRecord {
    /// What was requested.
    pub request: BuildRequested,
    /// How many of its steps it recorded completed: those it ran, as one it took from the journal records nothing.
    pub completed_steps: u32,
    /// Each step it recorded failed.
    pub failed_steps: Vec<FailedStep>,
    /// How it stands.
    pub status: BuildStatus,
}

/// Every build the journal records, by the position of its request: folded from its [`BuildRequested`], each
/// [`StepCompleted`] and [`StepFailed`], and its [`BuildCompleted`] or [`BuildFailed`]. An event of a build no request
/// started is left, as is an event of a build that has ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.progress")]
pub struct BuildProgress {
    builds: BTreeMap<Seq, BuildRecord>,
}

impl BuildProgress {
    /// Folds `entry`.
    ///
    /// # Errors
    ///
    /// The decode's error when the entry claims to be one of a build's events and its payload is not one; the fold is
    /// left as it was.
    pub fn fold(&mut self, entry: &Entry) -> Result<(), DecodeError> {
        if let Some(request) = event::<BuildRequested>(entry)? {
            let record =
                BuildRecord { request, completed_steps: 0, failed_steps: Vec::new(), status: BuildStatus::Running };
            self.builds.insert(entry.seq, record);
        } else if let Some(completed) = event::<StepCompleted>(entry)? {
            if let Some(record) = self.running(completed.build) {
                record.completed_steps = record.completed_steps.saturating_add(1);
            }
        } else if let Some(failed) = event::<StepFailed>(entry)? {
            if let Some(record) = self.running(failed.build) {
                let StepFailed { stage, crate_name, unit_name, detail, .. } = failed;
                record.failed_steps.push(FailedStep { stage, crate_name, unit_name, detail });
            }
        } else if let Some(completed) = event::<BuildCompleted>(entry)? {
            if let Some(record) = self.running(completed.build) {
                let BuildCompleted { wasm, cached_steps, ran_steps, diagnostics, .. } = completed;
                record.status = BuildStatus::Completed { wasm, cached_steps, ran_steps, diagnostics };
            }
        } else if let Some(failed) = event::<BuildFailed>(entry)?
            && let Some(record) = self.running(failed.build)
        {
            let BuildFailed { failed_crate, detail, diagnostics, .. } = failed;
            record.status = BuildStatus::Failed { failed_crate, detail, diagnostics };
        }

        Ok(())
    }

    /// The build requested at `build`.
    #[must_use]
    pub fn build(&self, build: Seq) -> Option<&BuildRecord> {
        self.builds.get(&build)
    }

    /// Every build, by the position of its request, in the order requested.
    pub fn builds(&self) -> impl Iterator<Item = (Seq, &BuildRecord)> {
        self.builds.iter().map(|(seq, record)| (*seq, record))
    }

    /// Every build that has not ended, in the order requested.
    pub fn unfinished(&self) -> impl Iterator<Item = (Seq, &BuildRecord)> {
        self.builds().filter(|(_, record)| record.status == BuildStatus::Running)
    }

    /// The build requested at `build`, while it runs.
    fn running(&mut self, build: Seq) -> Option<&mut BuildRecord> {
        self.builds.get_mut(&build).filter(|record| record.status == BuildStatus::Running)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{completed, entry, requested};
    use aethereal_data::text;

    #[test]
    fn a_build_runs_from_its_request_counts_its_steps_and_ends_once() {
        // Catches a step counted for a build that did not request it, an ended build moved again by a late event, and
        // a failed build reported still running, which a restarted driver would leave unfaulted.
        let mut progress = BuildProgress::default();
        let mut fold = |seq, entry: Entry| {
            assert_eq!(entry.seq, Seq::new(seq));
            progress.fold(&entry).unwrap_or_else(|error| panic!("the event folds: {error}"));
        };
        fold(1, entry(1, &requested()));
        fold(2, entry(2, &requested()));
        fold(3, entry(3, &completed(BuildStage::Analyse, b"analyse", b"one", b"result")));
        let mut stray = completed(BuildStage::Analyse, b"analyse", b"two", b"result");
        stray.build = Seq::new(9);
        fold(4, entry(4, &stray));
        let failed = BuildFailed {
            build: Seq::new(2),
            target: text!("app"),
            failed_crate: text!("app"),
            detail: text!("broken"),
            diagnostics: text!("error: broken"),
        };
        fold(5, entry(5, &failed));
        let mut late = completed(BuildStage::Analyse, b"analyse", b"three", b"result");
        late.build = Seq::new(2);
        fold(6, entry(6, &late));

        let first = progress.build(Seq::new(1)).map(|record| (record.completed_steps, record.status.clone()));
        assert_eq!(first, Some((1, BuildStatus::Running)));
        let second = progress.build(Seq::new(2)).map(|record| (record.completed_steps, record.status.clone()));
        let status = BuildStatus::Failed {
            failed_crate: text!("app"),
            detail: text!("broken"),
            diagnostics: text!("error: broken"),
        };
        assert_eq!(second, Some((0, status)));
        let unfinished: Vec<Seq> = progress.unfinished().map(|(seq, _)| seq).collect();
        assert_eq!(unfinished, [Seq::new(1)]);
    }
}
