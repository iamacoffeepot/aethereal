//! [`ReviewView`]: pure materialized view of Bloomery's Patch Review queue, Domain Review Cards, Sabi steering
//! cadence, Attention verdicts, Projects-sidebar roster, pinned stage mappings, and runtime faults (ADR-0065,
//! Bloomery ADR-0006).

use crate::{MAIN_SOURCE, StagePinned};
use aethereal_bloomery_agent::MergeStatus;
use aethereal_bloomery_build::{
    AttentionSummary, AttentionVerdictRecorded, CostSummary, DomainReviewAttached, DomainReviewCard, PatchCommitRef,
    PatchDeployPin, PatchDiffStats, PatchTreeRef, ProjectRosterChanged, ProjectRosterState, SteeringCadence,
    SteeringCadenceChanged,
};
use aethereal_bloomery_journal::{HeadMoved, HeadRef, ProjectId, Ref, Seq, StageId, Symbol};
use aethereal_bloomery_reactor::{ReactorFault, ViewFault, view};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{KindName, Migrate, Plain, Str, text};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Maximum recent reactor/view fault notices retained by [`ReviewView`].
const MAX_RETAINED_FAULTS: usize = 32;

/// Durable journal event queuing one receiver-verified patch for human review, preview, merge, or discard.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.review.patch_queued")]
pub struct PatchQueued {
    pub patch_id: u64,
    pub stage: StageId,
    pub title: Str,
    pub summary: Str,
    pub branch: HeadRef,
    pub crate_dir: Str,
    pub commit: Ref<Commit>,
    pub base_commit: PatchCommitRef,
    pub base_tree: PatchTreeRef,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub pin: PatchDeployPin,
    pub files_touched: Str,
    pub diff_stats: PatchDiffStats,
    pub diff_lines: Vec<Str>,
    pub merge_status: MergeStatus,
    pub cost: CostSummary,
    pub attention: AttentionSummary,
    pub attention_report_json: Str,
}

/// Terminal disposition recorded when a queued patch leaves the review queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.patch_close_outcome")]
pub enum PatchCloseOutcome {
    Merged,
    Discarded,
}

/// Durable journal event closing a queued patch after merge or discard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.patch_closed")]
pub struct PatchClosed {
    pub patch_id: u64,
    pub outcome: PatchCloseOutcome,
}

/// Durable journal event recording a completed 3-way merge cleanliness check of `patch_id` against `main_commit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.patch_merge_checked")]
pub struct PatchMergeChecked {
    pub patch_id: u64,
    pub main_commit: Ref<Commit>,
    pub status: MergeStatus,
}

/// Current `engine/main` commit head tracked by [`ReviewView`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.main_head")]
pub enum ReviewMainHead {
    #[default]
    Unknown,
    At(Ref<Commit>),
}

impl ReviewMainHead {
    /// Referenced commit when [`Self::At`].
    #[must_use]
    pub const fn commit(self) -> Option<Ref<Commit>> {
        match self {
            Self::Unknown => None,
            Self::At(commit) => Some(commit),
        }
    }
}

/// Fixed-size counters answered by [`ReviewQuery::Counts`] and embedded in [`ReviewSummary`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.counts")]
pub struct ReviewCounts {
    pub pending: u32,
    pub clean: u32,
    pub overlaps: u32,
    pub checking: u32,
    pub unknown: u32,
    pub next_patch_id: u64,
}

/// Lightweight per-patch summary answered inside [`ReviewSummary`] (omits full `diff_lines` and raw JSON reports).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.review.patch_summary")]
pub struct ReviewPatchSummary {
    pub id: u64,
    pub stage: StageId,
    pub title: Str,
    pub summary: Str,
    pub branch: HeadRef,
    pub commit: Ref<Commit>,
    pub files_touched: Str,
    pub merge_status: MergeStatus,
    pub diff_stats: PatchDiffStats,
    pub cost: CostSummary,
    pub attention: AttentionSummary,
    pub review_cards: Vec<DomainReviewCard>,
}

/// Full detail for one queued patch answered by [`ReviewQuery::Patch`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.review.patch_detail")]
pub struct ReviewPatchDetail {
    pub summary: ReviewPatchSummary,
    pub crate_dir: Str,
    pub base_commit: PatchCommitRef,
    pub base_tree: PatchTreeRef,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub pin: PatchDeployPin,
    pub diff_lines: Vec<Str>,
    pub attention_report_json: Str,
}

/// Durable mapping of one pinned project stage to its exported actor kind name.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.stage_pin")]
pub struct ReviewStagePin {
    pub stage: ProjectId,
    pub kind: KindName,
}

/// Recent reactor or view fault captured by [`ReviewView`] for live operator notification.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.fault")]
pub struct ReviewFault {
    pub seq: u64,
    pub source: Str,
    pub detail: Str,
}

/// Aggregated review workbench snapshot answered by [`ReviewQuery::Summary`].
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.review.summary")]
pub struct ReviewSummary {
    pub counts: ReviewCounts,
    pub main_commit: ReviewMainHead,
    pub patches: Vec<ReviewPatchSummary>,
    pub steering_cadence: SteeringCadence,
    pub project_roster: Vec<ProjectRosterChanged>,
    pub stage_pins: Vec<ReviewStagePin>,
    pub faults: Vec<ReviewFault>,
}

/// Lookup answer for [`ReviewQuery::Patch`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.review.patch_lookup")]
pub enum ReviewPatchLookup {
    Missing,
    Found(Box<ReviewPatchDetail>),
}

/// Narrow typed query asked of [`ReviewView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.query")]
pub enum ReviewQuery {
    /// Fixed-size pending/clean/overlaps/checking counters and next patch ID.
    Counts,
    /// Open patch summaries, steering cadence, project roster, stage pins, and recent runtime faults.
    Summary,
    /// Full single-patch detail including `diff_lines`, tree/commit refs, pin spec, and raw attention JSON.
    Patch(u64),
}

/// Typed answer returned by [`ReviewView`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.review.answer")]
pub enum ReviewAnswer {
    Counts(ReviewCounts),
    Summary(Box<ReviewSummary>),
    Patch(ReviewPatchLookup),
}

/// Internal stored patch record kept by [`ReviewView`].
#[derive(Debug, Clone, PartialEq)]
struct StoredPatch {
    detail: ReviewPatchDetail,
}

/// Pure materialized view of Bloomery's Patch Review queue, Domain Review Cards, steering cadence, and project roster.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewView {
    next_patch_id: u64,
    main_commit: ReviewMainHead,
    patches: Vec<StoredPatch>,
    branch_cards: BTreeMap<Symbol, Vec<DomainReviewCard>>,
    patch_cards: BTreeMap<u64, Vec<DomainReviewCard>>,
    steering_cadence: SteeringCadence,
    project_roster: BTreeMap<ProjectId, ProjectRosterState>,
    stage_pins: BTreeMap<ProjectId, KindName>,
    faults: Vec<ReviewFault>,
}

impl Default for ReviewView {
    fn default() -> Self {
        Self {
            next_patch_id: 1,
            main_commit: ReviewMainHead::Unknown,
            patches: Vec::new(),
            branch_cards: BTreeMap::new(),
            patch_cards: BTreeMap::new(),
            steering_cadence: SteeringCadence::default(),
            project_roster: BTreeMap::new(),
            stage_pins: BTreeMap::new(),
            faults: Vec::new(),
        }
    }
}

impl ReviewView {
    /// Computes fixed-size [`ReviewCounts`] from the currently open patches.
    #[must_use]
    pub fn counts(&self) -> ReviewCounts {
        let mut clean = 0_u32;
        let mut overlaps = 0_u32;
        let mut checking = 0_u32;
        let mut unknown = 0_u32;
        for stored in &self.patches {
            match stored.detail.summary.merge_status {
                MergeStatus::Clean => clean = clean.saturating_add(1),
                MergeStatus::Overlaps => overlaps = overlaps.saturating_add(1),
                MergeStatus::Checking => checking = checking.saturating_add(1),
                MergeStatus::Unknown => unknown = unknown.saturating_add(1),
            }
        }
        ReviewCounts {
            pending: u32::try_from(self.patches.len()).unwrap_or(u32::MAX),
            clean,
            overlaps,
            checking,
            unknown,
            next_patch_id: self.next_patch_id,
        }
    }

    /// Evaluates one [`ReviewQuery`] against the folded state.
    #[must_use]
    pub fn answer(&self, query: &ReviewQuery) -> ReviewAnswer {
        match *query {
            ReviewQuery::Counts => ReviewAnswer::Counts(self.counts()),
            ReviewQuery::Summary => {
                let project_roster = self
                    .project_roster
                    .iter()
                    .map(|(&project, &state)| ProjectRosterChanged { project, state })
                    .collect();
                let stage_pins =
                    self.stage_pins.iter().map(|(&stage, kind)| ReviewStagePin { stage, kind: kind.clone() }).collect();
                ReviewAnswer::Summary(Box::new(ReviewSummary {
                    counts: self.counts(),
                    main_commit: self.main_commit,
                    patches: self.patches.iter().map(|stored| stored.detail.summary.clone()).collect(),
                    steering_cadence: self.steering_cadence,
                    project_roster,
                    stage_pins,
                    faults: self.faults.clone(),
                }))
            }
            ReviewQuery::Patch(patch_id) => {
                match self.patches.iter().find(|stored| stored.detail.summary.id == patch_id) {
                    Some(stored) => ReviewAnswer::Patch(ReviewPatchLookup::Found(Box::new(stored.detail.clone()))),
                    None => ReviewAnswer::Patch(ReviewPatchLookup::Missing),
                }
            }
        }
    }

    /// Folds one [`PatchQueued`] event into the view.
    pub fn apply_patch_queued(&mut self, event: PatchQueued) {
        self.next_patch_id = self.next_patch_id.max(event.patch_id.saturating_add(1));
        let branch_name = event.branch.to_ref_name();
        self.patches.retain(|existing| {
            existing.detail.summary.id != event.patch_id
                && existing.detail.summary.branch != event.branch
                && existing.detail.summary.branch.to_ref_name() != branch_name
        });

        let merge_status = match (self.main_commit, event.base_commit.commit()) {
            (ReviewMainHead::At(main), target) if target != Some(main) => MergeStatus::Checking,
            _ => event.merge_status,
        };
        let review_cards = self.cards_for(&event.branch, event.patch_id);
        let diff_stats = if event.diff_stats.is_populated() {
            event.diff_stats
        } else {
            count_diff_stats(&event.diff_lines)
        };
        let summary = ReviewPatchSummary {
            id: event.patch_id,
            stage: event.stage,
            title: event.title,
            summary: event.summary,
            branch: event.branch,
            commit: event.commit,
            files_touched: event.files_touched,
            merge_status,
            diff_stats,
            cost: event.cost,
            attention: event.attention,
            review_cards,
        };
        let detail = ReviewPatchDetail {
            summary,
            crate_dir: event.crate_dir,
            base_commit: event.base_commit,
            base_tree: event.base_tree,
            tree: event.tree,
            build: event.build,
            pin: event.pin,
            diff_lines: event.diff_lines,
            attention_report_json: event.attention_report_json,
        };
        self.patches.push(StoredPatch { detail });
    }

    /// Folds one [`PatchClosed`] event, removing the patch from the open queue.
    pub fn apply_patch_closed(&mut self, event: PatchClosed) {
        self.patches.retain(|stored| stored.detail.summary.id != event.patch_id);
    }

    /// Folds one [`PatchMergeChecked`] event when `main_commit` matches the current `engine/main` head.
    pub fn apply_patch_merge_checked(&mut self, event: PatchMergeChecked) {
        if self.main_commit != ReviewMainHead::At(event.main_commit) {
            return;
        }
        if let Some(stored) = self.patches.iter_mut().find(|stored| stored.detail.summary.id == event.patch_id) {
            stored.detail.summary.merge_status = event.status;
        }
    }

    /// Folds one [`DomainReviewAttached`] event into the card index and any matching open patch.
    pub fn apply_domain_review_attached(&mut self, attached: &DomainReviewAttached) {
        if let Ok(symbol) = Symbol::parse(attached.branch.as_str().trim()) {
            let list = self.branch_cards.entry(symbol).or_default();
            upsert_domain_card(list, attached.card.clone());
        }
        if let Some(patch_id) = attached.patch_id {
            let list = self.patch_cards.entry(patch_id).or_default();
            upsert_domain_card(list, attached.card.clone());
        }
        for stored in &mut self.patches {
            let matches_id = attached.patch_id.is_some_and(|id| stored.detail.summary.id == id);
            let matches_branch = !attached.branch.is_empty()
                && stored.detail.summary.branch.to_ref_name().as_str() == attached.branch.as_str().trim();
            let matches_commit = attached.commit.is_none_or(|digest| stored.detail.summary.commit.digest() == digest);
            if matches_id || (matches_branch && matches_commit) {
                upsert_domain_card(&mut stored.detail.summary.review_cards, attached.card.clone());
            }
        }
    }

    /// Folds one [`AttentionVerdictRecorded`] event onto the matching open patch item.
    pub fn apply_attention_verdict(&mut self, recorded: &AttentionVerdictRecorded) {
        let found = self.patches.iter_mut().find(|stored| stored.detail.summary.id == recorded.patch_id);
        let Some(stored) = found else {
            return;
        };
        let item_found =
            stored.detail.summary.attention.items.iter_mut().find(|item| item.frame_id == recorded.frame_id);
        if let Some(item) = item_found {
            item.verdict = recorded.verdict;
        }
    }

    /// Folds one [`SteeringCadenceChanged`] event.
    pub const fn apply_steering_cadence(&mut self, changed: SteeringCadenceChanged) {
        self.steering_cadence = changed.cadence;
    }

    /// Folds one [`ProjectRosterChanged`] event.
    pub fn apply_project_roster_changed(&mut self, changed: ProjectRosterChanged) {
        match changed.state {
            ProjectRosterState::Active => {
                self.project_roster.remove(&changed.project);
            }
            ProjectRosterState::Archived | ProjectRosterState::Deleted => {
                self.project_roster.insert(changed.project, changed.state);
            }
        }
    }

    /// Folds a [`HeadMoved`] event for `engine/main`, invalidating open patch merge statuses to `Checking`.
    pub fn apply_head_moved(&mut self, moved: &HeadMoved) {
        if moved.symbol != MAIN_SOURCE.symbol() {
            return;
        }
        let Some(new_main) = moved.to.typed::<Commit>() else {
            return;
        };
        if self.main_commit == ReviewMainHead::At(new_main) {
            return;
        }
        self.main_commit = ReviewMainHead::At(new_main);
        for stored in &mut self.patches {
            stored.detail.summary.merge_status = MergeStatus::Checking;
        }
    }

    /// Folds one [`StagePinned`] event so merge pinning knows each project's exported kind.
    pub fn apply_stage_pinned(&mut self, pinned: StagePinned) {
        self.stage_pins.insert(pinned.stage, pinned.kind);
    }

    /// Records a bounded runtime fault notice from a journaled [`ReactorFault`] or [`ViewFault`].
    pub fn push_fault(&mut self, fault: ReviewFault) {
        if self.faults.len() >= MAX_RETAINED_FAULTS {
            self.faults.remove(0);
        }
        self.faults.push(fault);
    }

    fn cards_for(&self, branch: &HeadRef, patch_id: u64) -> Vec<DomainReviewCard> {
        let mut combined =
            branch.to_symbol().ok().and_then(|symbol| self.branch_cards.get(&symbol).cloned()).unwrap_or_default();
        if let Some(by_patch) = self.patch_cards.get(&patch_id) {
            for card in by_patch {
                upsert_domain_card(&mut combined, card.clone());
            }
        }
        combined
    }
}

fn upsert_domain_card(list: &mut Vec<DomainReviewCard>, card: DomainReviewCard) {
    if let Some(existing) = list.iter_mut().find(|item| item.title == card.title && item.domain == card.domain) {
        *existing = card;
    } else {
        list.push(card);
    }
}

fn count_diff_stats(diff_lines: &[Str]) -> PatchDiffStats {
    let mut files = 0_u32;
    let mut added = 0_u32;
    let mut removed = 0_u32;
    for line in diff_lines {
        let raw = line.as_str();
        if raw.starts_with("diff --git ") {
            files = files.saturating_add(1);
        } else if raw.starts_with('+') && !raw.starts_with("+++") {
            added = added.saturating_add(1);
        } else if raw.starts_with('-') && !raw.starts_with("---") {
            removed = removed.saturating_add(1);
        }
    }
    PatchDiffStats { files, added, removed }
}

#[view(
    name = "bloomery.review",
    doc = "Tracks Bloomery's Patch Review queue, Domain Review Cards, steering cadence, \
           Attention verdicts, project roster, stage pins, and runtime faults.",
    query = ReviewQuery,
    answer = ReviewAnswer,
)]
impl ReviewView {
    #[query]
    fn query(&self, query: &ReviewQuery) -> Result<ReviewAnswer, FaultError> {
        Ok(self.answer(query))
    }

    #[on]
    fn patch_queued(&mut self, event: PatchQueued) -> Result<(), FaultError> {
        self.apply_patch_queued(event);
        Ok(())
    }

    #[on]
    fn patch_closed(&mut self, event: PatchClosed) -> Result<(), FaultError> {
        self.apply_patch_closed(event);
        Ok(())
    }

    #[on]
    fn patch_merge_checked(&mut self, event: PatchMergeChecked) -> Result<(), FaultError> {
        self.apply_patch_merge_checked(event);
        Ok(())
    }

    #[on]
    fn domain_review_attached(&mut self, event: DomainReviewAttached) -> Result<(), FaultError> {
        self.apply_domain_review_attached(&event);
        Ok(())
    }

    #[on]
    fn attention_verdict_recorded(&mut self, event: AttentionVerdictRecorded) -> Result<(), FaultError> {
        self.apply_attention_verdict(&event);
        Ok(())
    }

    #[on]
    fn steering_cadence_changed(&mut self, event: SteeringCadenceChanged) -> Result<(), FaultError> {
        self.apply_steering_cadence(event);
        Ok(())
    }

    #[on]
    fn project_roster_changed(&mut self, event: ProjectRosterChanged) -> Result<(), FaultError> {
        self.apply_project_roster_changed(event);
        Ok(())
    }

    #[on]
    fn head_moved(&mut self, moved: HeadMoved) -> Result<(), FaultError> {
        self.apply_head_moved(&moved);
        Ok(())
    }

    #[on]
    fn stage_pinned(&mut self, pinned: StagePinned) -> Result<(), FaultError> {
        self.apply_stage_pinned(pinned);
        Ok(())
    }

    #[on]
    fn reactor_fault(&mut self, fault: ReactorFault, entry: &Entry) -> Result<(), FaultError> {
        let detail = if fault.detail.is_empty() {
            text!("{:?}", fault.reason)
        } else {
            fault.detail
        };
        self.push_fault(ReviewFault { seq: entry.seq.value(), source: text!("reactor {}", fault.reactor), detail });
        Ok(())
    }

    #[on]
    fn view_fault(&mut self, fault: ViewFault, entry: &Entry) -> Result<(), FaultError> {
        let detail = if fault.detail.is_empty() {
            text!("{:?}", fault.reason)
        } else {
            fault.detail
        };
        self.push_fault(ReviewFault { seq: entry.seq.value(), source: text!("view {}", fault.view), detail });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_build::{
        AttentionFrameId, AttentionFrameRole, AttentionItem, AttentionResolution, AttentionVerdict, ReviewDomain,
    };
    use aethereal_bloomery_journal::{Batch, Blob};
    use alloc::vec;

    fn sample_refs() -> (Ref<Commit>, Ref<Commit>, Ref<Tree>) {
        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::default()).expect("stage tree");
        let main_a = batch
            .stage(&Commit { tree, parents: Vec::new(), message: Str::from_static("main a"), author: None })
            .expect("stage commit a");
        let main_b = batch
            .stage(&Commit { tree, parents: vec![main_a], message: Str::from_static("main b"), author: None })
            .expect("stage commit b");
        (main_a, main_b, tree)
    }

    fn sample_patch(
        patch_id: u64,
        branch: HeadRef,
        commit: Ref<Commit>,
        base: Ref<Commit>,
        tree: Ref<Tree>,
    ) -> PatchQueued {
        PatchQueued {
            patch_id,
            stage: StageId::Project(ProjectId::new(1)),
            title: text!("Patch {patch_id}"),
            summary: Str::from_static("Summary"),
            branch,
            crate_dir: Str::from_static("crates/sample"),
            commit,
            base_commit: PatchCommitRef::At(base),
            base_tree: PatchTreeRef::At(tree),
            tree,
            build: Seq::new(10),
            pin: PatchDeployPin::Absent,
            files_touched: Str::from_static("src/sample.rs"),
            diff_stats: PatchDiffStats { files: 1, added: 3, removed: 1 },
            diff_lines: vec![
                Str::from_static("diff --git a/src/sample.rs b/src/sample.rs"),
                Str::from_static("+fn a() {}"),
            ],
            merge_status: MergeStatus::Clean,
            cost: CostSummary::default(),
            attention: AttentionSummary {
                items: vec![AttentionItem {
                    frame_id: AttentionFrameId::from_external("frame-1"),
                    fingerprint: Str::from_static("fp-1"),
                    axis: Str::from_static("perf"),
                    role: AttentionFrameRole::Hotspot,
                    objective_score: 50,
                    taste_score: 50,
                    summary: Str::from_static("Hotspot"),
                    location: Str::from_static("src/lib.rs:1"),
                    why_trail: Str::empty(),
                    budget_note: Str::empty(),
                    resolution: AttentionResolution::Open,
                    verdict: AttentionVerdict::Unrated,
                }],
                ..AttentionSummary::default()
            },
            attention_report_json: Str::empty(),
        }
    }

    #[test]
    fn folds_patch_lifecycle_cards_verdicts_and_merge_invalidation() {
        // Catches broken patch deduplication, missed card attachment before/after queuing, stale merge status after
        // `engine/main` moves, or stale `PatchMergeChecked` overwriting a newer `engine/main`.
        let (main_a, main_b, tree) = sample_refs();
        let mut view = ReviewView::default();
        view.apply_head_moved(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_a.erase() });

        let branch = HeadRef::Branch(Str::from_static("feat/one"));
        let card = DomainReviewCard {
            title: Str::from_static("Visual Check"),
            domain: ReviewDomain::Visual,
            summary: Str::from_static("Crisp edges"),
            comparisons: Vec::new(),
            metrics: Vec::new(),
            critiques: Vec::new(),
            audio_ab: None,
        };
        view.apply_domain_review_attached(&DomainReviewAttached {
            patch_id: None,
            branch: branch.to_ref_name(),
            commit: None,
            card: card.clone(),
        });

        view.apply_patch_queued(sample_patch(5, branch.clone(), main_b, main_a, tree));
        assert_eq!(
            view.counts(),
            ReviewCounts { pending: 1, clean: 1, overlaps: 0, checking: 0, unknown: 0, next_patch_id: 6 }
        );

        let ReviewAnswer::Patch(ReviewPatchLookup::Found(detail)) = view.answer(&ReviewQuery::Patch(5)) else {
            panic!("patch 5 must be found");
        };
        assert_eq!(detail.summary.review_cards, vec![card]);

        view.apply_attention_verdict(&AttentionVerdictRecorded {
            patch_id: 5,
            frame_id: AttentionFrameId::from_external("frame-1"),
            fingerprint: Str::from_static("fp-1"),
            verdict: AttentionVerdict::RealCatch,
            verdict_jsonl: Str::empty(),
        });
        let ReviewAnswer::Patch(ReviewPatchLookup::Found(detail)) = view.answer(&ReviewQuery::Patch(5)) else {
            panic!("patch 5 must remain found");
        };
        assert_eq!(detail.summary.attention.items[0].verdict, AttentionVerdict::RealCatch);

        // Moving `engine/main` invalidates open patch merge statuses to `Checking`.
        view.apply_head_moved(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_b.erase() });
        assert_eq!(view.counts().checking, 1);
        assert_eq!(view.counts().clean, 0);

        // A stale merge check against `main_a` is ignored; a check against `main_b` applies.
        view.apply_patch_merge_checked(PatchMergeChecked {
            patch_id: 5,
            main_commit: main_a,
            status: MergeStatus::Clean,
        });
        assert_eq!(view.counts().checking, 1);

        view.apply_patch_merge_checked(PatchMergeChecked {
            patch_id: 5,
            main_commit: main_b,
            status: MergeStatus::Overlaps,
        });
        assert_eq!(view.counts().overlaps, 1);

        view.apply_patch_closed(PatchClosed { patch_id: 5, outcome: PatchCloseOutcome::Merged });
        assert_eq!(view.counts().pending, 0);
        assert!(matches!(view.answer(&ReviewQuery::Patch(5)), ReviewAnswer::Patch(ReviewPatchLookup::Missing)));
    }

    #[test]
    fn folds_steering_cadence_project_roster_stage_pins_and_bounded_faults() {
        // Catches dropped cadence/roster/stage-pin updates or unbounded fault list growth in `ReviewView`.
        let mut view = ReviewView::default();
        view.apply_steering_cadence(SteeringCadenceChanged { cadence: SteeringCadence::PrePr });
        view.apply_project_roster_changed(ProjectRosterChanged {
            project: ProjectId::new(2),
            state: ProjectRosterState::Archived,
        });
        view.apply_project_roster_changed(ProjectRosterChanged {
            project: ProjectId::new(3),
            state: ProjectRosterState::Deleted,
        });
        view.apply_project_roster_changed(ProjectRosterChanged {
            project: ProjectId::new(2),
            state: ProjectRosterState::Active,
        });
        view.apply_stage_pinned(StagePinned {
            stage: ProjectId::new(1),
            kind: KindName::new("bloomery.pong"),
            layer: crate::StagePinLayer::Board,
            at: None,
            modules: Vec::<Ref<Blob>>::new(),
        });
        for idx in 1..=40_u64 {
            view.push_fault(ReviewFault { seq: idx, source: text!("view test"), detail: text!("err {idx}") });
        }

        let ReviewAnswer::Summary(summary) = view.answer(&ReviewQuery::Summary) else {
            panic!("Summary query must answer Summary");
        };
        assert_eq!(summary.steering_cadence, SteeringCadence::PrePr);
        assert_eq!(
            summary.project_roster,
            vec![ProjectRosterChanged { project: ProjectId::new(3), state: ProjectRosterState::Deleted }]
        );
        assert_eq!(
            summary.stage_pins,
            vec![ReviewStagePin { stage: ProjectId::new(1), kind: KindName::new("bloomery.pong") }]
        );
        assert_eq!(summary.faults.len(), MAX_RETAINED_FAULTS);
        assert_eq!(summary.faults[0].seq, 9);
        assert_eq!(summary.faults[MAX_RETAINED_FAULTS - 1].seq, 40);
    }
}
