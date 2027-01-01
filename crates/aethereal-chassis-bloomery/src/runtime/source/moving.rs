//! [`Moving`]: what a source tool's call starts from, where the source heads point, and the batch it makes of that
//! (ADR-0068, §3).

use super::{Cache, Live, Told};
use crate::runtime::placing::{Place, Placing, Tip};
use aethereal_actor::Bytes;
use aethereal_bloomery_journal::{Ref, Symbol};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_views::{BranchHead, BranchSnapshot, is_source_head};
use aethereal_data::{Bound, Str, text};
use std::collections::BTreeSet;

/// Where a call's heads are placed, which its work starts from, and the change it makes.
#[derive(Bound)]
pub struct Moving {
    pub placing: Placing,
    /// The commits heads moved to since `BranchView` told where they pointed, as read.
    pub tips: Cache,
    pub change: Change,
}

/// The batch a call appends.
#[derive(Bound)]
pub enum Change {
    /// None is made.
    Unmade,
    /// `batch`, which moves `branch`, made as it pointed at `tip`, and kept for as long as it points there: the call is
    /// answered `output` once it is committed.
    Branch { branch: Symbol, tip: Tip, batch: Bytes, output: Vec<u8> },
    /// The record of the deploy `live`, made with the heads as `place` has them: the call is told `told` once it is
    /// committed.
    Deploy { live: Live, place: Place, told: Told },
}

impl Moving {
    /// A call's at its beginning, where it asks where the heads point.
    pub fn new() -> Self {
        Self { placing: Placing::Reaching, tips: Cache::default(), change: Change::Unmade }
    }

    /// Where every source head points, once placed and every commit of [`unread_tips`](Self::unread_tips) is read.
    pub fn heads(&self) -> Result<BranchSnapshot, Str> {
        let Placing::Placed { viewed, place } = &self.placing else {
            return Err(text!("the source heads are not placed"));
        };
        let heads = place.commits().filter(|(head, _)| is_source_head(*head)).map(|(head, commit)| {
            let told = viewed.get(head).filter(|told| told.commit == commit).copied();
            let read = || self.tips.commit(commit).map(|read| BranchHead { head, commit, tree: read.tree });

            told.or_else(read).ok_or_else(|| text!("the commit of `{head}` was not read"))
        });

        Ok(BranchSnapshot { heads: heads.collect::<Result<_, Str>>()? })
    }

    /// Whether its batch moves a branch that still points where it was made from.
    pub fn stands(&self) -> bool {
        match (&self.placing, &self.change) {
            (Placing::Placed { place, .. }, Change::Branch { branch, tip, .. }) => place.tip(*branch) == *tip,
            _ => false,
        }
    }

    /// The commits source heads moved to since `BranchView` told where they pointed, whose trees it did not say.
    pub fn unread_tips(&self) -> BTreeSet<Ref<Commit>> {
        let Placing::Placed { viewed, place } = &self.placing else {
            return BTreeSet::new();
        };
        let untold = place.commits().filter(|&(head, commit)| {
            let is_told = viewed.get(head).is_some_and(|told| told.commit == commit);

            is_source_head(head) && !is_told && !self.tips.has_commit(commit)
        });

        untold.map(|(_, commit)| commit).collect()
    }
}
