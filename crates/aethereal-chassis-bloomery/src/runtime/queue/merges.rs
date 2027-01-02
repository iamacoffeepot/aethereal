//! Whether each queued patch merges into `engine/main`: told by the merge applying it would make ([`check_merge`]),
//! made anew over the vault for every patch whenever `engine/main` moves, and [`MergeStatus::Checking`] until it is.

use super::{MainCommitHead, QueueBridge};
use aethereal_actor::{Answered, Fault, Job, Level, Runner, Running, Turn};
use aethereal_bloomery_journal::{Ref, Vault};
use aethereal_bloomery_stage::MergeStatus;
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_tree::{MergeCheck, TreeCache, check_merge};
use aethereal_data::{Plain, Str, text};

/// A queued patch, as the commit it would merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.patch_tip")]
pub struct PatchTip {
    patch_id: u64,
    commit: Ref<Commit>,
}

/// Merges each of `patches` into `main` and keeps nothing of it but whether it merges.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.check_merges_job")]
pub struct CheckMergesJob {
    main: Ref<Commit>,
    patches: Vec<PatchTip>,
}

/// What [`CheckMergesJob`] found of a patch: whether it merges, or why that could not be told.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.checked_merge")]
pub struct CheckedMerge {
    tip: PatchTip,
    status: Result<MergeStatus, Str>,
}

/// What [`CheckMergesJob`] found of every patch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.check_merges_done")]
pub struct CheckMergesDone {
    checked: Vec<CheckedMerge>,
}

/// What [`QueueBridge`] keeps for a [`CheckMergesJob`]: the patches it checks, and the commit it merges them into.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.checking_merges")]
pub struct CheckingMerges {
    main: Ref<Commit>,
    patches: Vec<PatchTip>,
}

/// Whether a [`CheckMergesJob`] runs: one at a time, as each reads much of the same history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.merge_checks")]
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
                // The next merge is worked out from whole histories, which one that failed may have left cut short.
                cache = TreeCache::default();
            }
            checked.push(CheckedMerge { tip, status });
        }

        Ok(CheckMergesDone { checked })
    }
}

impl QueueBridge {
    /// Asks anew whether each patch merges, as `engine/main` moved: answers whether what Desk is shown changed.
    pub fn doubt_merges(&mut self) -> bool {
        let mut changed = false;
        for record in &mut self.patches {
            changed |= record.patch.merge_status != MergeStatus::Checking;
            record.patch.merge_status = MergeStatus::Checking;
        }

        changed
    }

    /// Starts merging every patch whose status is not known into `engine/main`, unless a check runs: it asks again once
    /// it is done.
    pub fn check_merges(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let MainCommitHead::At(main) = self.main_commit else {
            return Ok(());
        };
        let unknown = self.patches.iter().filter(|record| record.patch.merge_status == MergeStatus::Checking);
        let patches: Vec<PatchTip> =
            unknown.map(|record| PatchTip { patch_id: record.patch.id, commit: record.commit }).collect();
        if patches.is_empty() || self.merge_checks == MergeChecks::Running {
            return Ok(());
        }

        self.merge_checks = MergeChecks::Running;
        turn.run(&CheckMergesJob { main, patches: patches.clone() }, &CheckingMerges { main, patches })?;

        Ok(())
    }

    /// A check is done: each patch still queued at the commit checked is told, when `engine/main` has not moved since.
    pub fn handle_merges_checked(
        &mut self,
        (answered, CheckingMerges { main, patches }): (Answered<CheckMergesDone>, CheckingMerges),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.merge_checks = MergeChecks::Idle;
        let checked = match answered {
            Answered::Yes(CheckMergesDone { checked }) => checked,
            Answered::No(why) => {
                let unchecked = |tip| CheckedMerge { tip, status: Err(text!("its check did not answer: {why:?}")) };
                patches.into_iter().map(unchecked).collect()
            }
        };
        if self.main_commit == MainCommitHead::At(main) {
            for CheckedMerge { tip, status } in checked {
                self.settle_merge(tip, status, turn);
            }
            self.sync_stage_bus(turn)?;
        }

        self.check_merges(turn)
    }

    /// Tells the patch at `tip`, when it is still queued, whether it merges.
    fn settle_merge(&mut self, tip: PatchTip, status: Result<MergeStatus, Str>, turn: &mut Turn<'_, Self>) {
        let status = status.unwrap_or_else(|why| {
            turn.log(Level::Warn, format_args!("cannot tell whether patch {} merges: {why}", tip.patch_id));
            MergeStatus::Unknown
        });
        let is_tip = |record: &&mut super::PatchRecord| record.patch.id == tip.patch_id && record.commit == tip.commit;
        if let Some(record) = self.patches.iter_mut().find(is_tip) {
            record.patch.merge_status = status;
        }
    }
}
