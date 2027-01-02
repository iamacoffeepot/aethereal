//! Asynchronous 3-way Merkle merge cleanliness checking driven reactively from `Watched<ReviewView>`.

use super::{PendingJournalEvent, ReviewQueue, append};
use crate::MergeStatus;
use aethereal_actor::{Answered, Fault, Job, Level, Runner, Running, Turn};
use aethereal_bloomery_journal::{Ref, Vault};
use aethereal_bloomery_tree::{Commit, MergeCheck, TreeCache, check_merge};
use aethereal_bloomery_views::{PatchMergeChecked, ReviewMainHead, ReviewSummary};
use aethereal_data::{Plain, Str, text};

/// A queued patch, as the commit it would merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.patch_tip")]
pub struct PatchTip {
    patch_id: u64,
    commit: Ref<Commit>,
}

/// Merges each of `patches` into `main` over `Vault` without mutating heads.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.check_merges_job")]
pub struct CheckMergesJob {
    main: Ref<Commit>,
    patches: Vec<PatchTip>,
}

/// Result of one patch merge check.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.checked_merge")]
pub struct CheckedMerge {
    tip: PatchTip,
    status: Result<MergeStatus, Str>,
}

/// Result of a batch of merge checks.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.check_merges_done")]
pub struct CheckMergesDone {
    checked: Vec<CheckedMerge>,
}

/// Ask context tracking an in-flight [`CheckMergesJob`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.checking_merges")]
pub struct CheckingMerges {
    main: Ref<Commit>,
    patches: Vec<PatchTip>,
}

/// Whether a [`CheckMergesJob`] is currently running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.merge_checks")]
pub enum MergeChecks {
    #[default]
    Idle,
    Running,
}

impl Job for CheckMergesJob {
    type Done = CheckMergesDone;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<CheckMergesDone, Fault> {
        let vault = job.service::<dyn Vault>();
        let mut cache = TreeCache::default();
        let mut checked = Vec::with_capacity(self.patches.len());
        for tip in self.patches {
            let status = match vault {
                Some(vault) => check_merge(vault, &mut cache, tip.commit, self.main).await.map(|check| match check {
                    MergeCheck::Clean => MergeStatus::Clean,
                    MergeCheck::Overlaps => MergeStatus::Overlaps,
                }),
                None => Err(text!("the journal's vault is unavailable")),
            };
            if status.is_err() {
                cache = TreeCache::default();
            }
            checked.push(CheckedMerge { tip, status });
        }

        Ok(CheckMergesDone { checked })
    }
}

/// Starts a [`CheckMergesJob`] when `summary` names `engine/main` and at least one open patch is `Checking`.
pub fn check_merges_from_summary(
    queue: &mut ReviewQueue,
    summary: &ReviewSummary,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let ReviewMainHead::At(main) = summary.main_commit else {
        return Ok(());
    };
    if queue.host.merge_checks == MergeChecks::Running {
        return Ok(());
    }
    let patches: Vec<PatchTip> = summary
        .patches
        .iter()
        .filter(|patch| patch.merge_status == MergeStatus::Checking)
        .map(|patch| PatchTip { patch_id: patch.id, commit: patch.commit })
        .collect();
    if patches.is_empty() {
        return Ok(());
    }

    queue.host.merge_checks = MergeChecks::Running;
    turn.run(&CheckMergesJob { main, patches: patches.clone() }, &CheckingMerges { main, patches })?;
    Ok(())
}

/// Records completed merge-check outcomes as durable [`PatchMergeChecked`] journal events when `engine/main` still matches.
pub fn handle_merges_checked(
    queue: &mut ReviewQueue,
    (answered, CheckingMerges { main, patches }): (Answered<CheckMergesDone>, CheckingMerges),
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.merge_checks = MergeChecks::Idle;
    let checked = match answered {
        Answered::Yes(CheckMergesDone { checked }) => checked,
        Answered::No(why) => {
            let unchecked = |tip| CheckedMerge { tip, status: Err(text!("its check did not answer: {why:?}")) };
            patches.into_iter().map(unchecked).collect()
        }
    };

    if queue.host.main_commit == ReviewMainHead::At(main) {
        for CheckedMerge { tip, status } in checked {
            let merge_status = match status {
                Ok(status) => status,
                Err(why) => {
                    turn.log(Level::Warn, format_args!("could not tell whether patch {} merges: {why}", tip.patch_id));
                    MergeStatus::Unknown
                }
            };
            append::record(
                queue,
                PendingJournalEvent::PatchMergeChecked(PatchMergeChecked {
                    patch_id: tip.patch_id,
                    main_commit: main,
                    status: merge_status,
                }),
                turn,
            )?;
        }
    }

    Ok(())
}
