//! Journal scanning, schema/view/artifact answer handlers, and receiver-verified patch registration for [`QueueBridge`].

use super::fold::extract_runtime_fault;
use super::{
    ArtifactContext, MainCommitHead, PatchRecord, ProfilesQuery, QueueBridge, ViewCheck, actions, agents, diff,
};
use crate::runtime::asked::Asked;
use aethereal_acp::ProfileList;
use aethereal_actor::{Answered, Fault, Level, NoContext, Turn, path};
use aethereal_bloomery_build::{SabiEvaluation, SabiPatchInput};
use aethereal_bloomery_journal::{ArtifactRead, Batch, DispatchOutcome, Followed, Journal, Unfollowed};
use aethereal_bloomery_programs::DeployPin;
use aethereal_bloomery_reactor::ViewQueried;
use aethereal_bloomery_stage::{
    MergeStatus, PatchDiffStats, PatchPinKind, PatchPinLayer, QueuedPatch, StageBus, VerifiedPatchPin,
    VerifiedPatchRegistration,
};
use aethereal_bloomery_tree::Commit;
use aethereal_data::Str;
use core::mem;

impl QueueBridge {
    /// The journal answered a read of the log: what it brought is folded, and the log is read on.
    pub fn handle_read(&mut self, read: Result<(), Unfollowed>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Err(error) = read {
            turn.log(Level::Error, format_args!("the queue bridge cannot follow the log: {error}"));
        }

        let mut dirty = false;
        let mut live_faults = Vec::new();
        let mut follower = mem::take(&mut self.follower);
        let passed = follower.fold(|Followed { entry, schemas, is_live }| {
            if is_live {
                match extract_runtime_fault(entry, schemas) {
                    DispatchOutcome::Unmatched => {}
                    DispatchOutcome::Handled(fault) => live_faults.push(fault),
                    DispatchOutcome::NeedsSchema(kind_id) => return DispatchOutcome::NeedsSchema(kind_id),
                    DispatchOutcome::Fault(error) => return DispatchOutcome::Fault(error),
                }
            }
            let outcome = self.apply_entry_with_schemas(entry, schemas);
            dirty |= matches!(outcome, DispatchOutcome::Handled(true));
            outcome
        });
        self.follower = follower;

        for entry in passed {
            turn.log(Level::Error, format_args!("the queue bridge cannot fold the log: {entry}"));
        }
        if dirty {
            self.sync_stage_bus(turn)?;
        }
        for fault in live_faults {
            turn.to(path::<StageBus>(())).send(&fault)?;
        }

        self.follow(turn)?;
        // `engine/main` is where the log leaves it: a commit it only passed through is not merged into.
        if self.follower.is_rested() {
            self.check_merges(turn)?;
        }

        Ok(())
    }

    pub fn handle_view_queried(
        &mut self,
        (answered, context): (Answered<ViewQueried>, ViewCheck),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ViewCheck::Baseline => actions::on_baseline_read(self, answered, turn),
        }
    }

    pub fn handle_artifact_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ArtifactContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ArtifactContext::PatchDiffBaseCommit { request_id, commit } => {
                diff::on_base_commit_read(self, turn.artifact(commit.digest(), answered), request_id, turn)
            }
            ArtifactContext::PatchDiffTree { request_id, is_target, tree } => {
                diff::on_tree_read(self, turn.artifact(tree.digest(), answered), request_id, is_target, turn)
            }
            ArtifactContext::PatchDiffBlob { request_id, is_target, blob } => {
                diff::on_blob_read(self, turn.artifact(blob.digest(), answered), request_id, is_target, turn)
            }
        }
    }

    /// Registers a receiver-verified patch execution record handed off by `AgentBridge` so `PatchStage` actions
    /// (`Apply to main`, `Live Preview`, `Dismiss`, `LoadPatchFileDiff`, `RecordAttentionVerdict`) operate without
    /// legacy sender-side `enqueue_patch`.
    pub fn handle_register_verified_patch(
        &mut self,
        registration: VerifiedPatchRegistration,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let patch_id = if registration.patch_id > 0 {
            self.next_patch_id = self.next_patch_id.max(registration.patch_id.saturating_add(1));
            registration.patch_id
        } else {
            let id = self.next_patch_id;
            self.next_patch_id = self.next_patch_id.saturating_add(1);
            id
        };

        let branch = registration.branch;
        let branch_name = branch.to_ref_name();
        self.workers
            .retain(|record| !record.origin.has_build(registration.build) && !record.origin.has_branch(&branch));
        for existing in &self.patches {
            if existing.patch.id == patch_id
                || existing.patch.branch == branch
                || existing.patch.branch.to_ref_name() == branch_name
            {
                self.sabi.forget_patch(existing.patch.id);
            }
        }
        self.patches.retain(|existing| {
            existing.patch.id != patch_id
                && existing.patch.branch != branch
                && existing.patch.branch.to_ref_name() != branch_name
        });

        // It was verified against its target as that stood then, and is merged into `engine/main` as it stands now.
        let merge_status = match (self.main_commit, registration.base_commit.commit()) {
            (MainCommitHead::At(main), target) if target != Some(main) => MergeStatus::Checking,
            _ => registration.merge_status,
        };
        let review_cards = self.review_store.cards_for(&branch, Some(patch_id));
        let patch = QueuedPatch {
            id: patch_id,
            stage: registration.stage,
            title: registration.title,
            summary: registration.summary,
            branch: branch.clone(),
            files_touched: registration.files_touched,
            merge_status,
            merge_error: Str::empty(),
            previewing: false,
            diff_stats: PatchDiffStats {
                files: registration.files_changed,
                added: registration.added_lines,
                removed: registration.removed_lines,
            },
            diff_lines: registration.diff_lines,
            cost: registration.cost,
            attention: registration.attention,
            review_cards,
        };
        let attention_report_json = if registration.attention_report_json.is_empty() {
            None
        } else {
            Some(registration.attention_report_json)
        };
        if let Some(report_json) = attention_report_json.as_ref() {
            let input = SabiPatchInput { attention_report_json: Some(report_json), ..SabiPatchInput::default() };
            if let SabiEvaluation::Ready { tracked_frames, .. } =
                self.sabi.evaluate_patch(&input, registration.stage, "")
            {
                self.sabi.register_patch_frames(patch_id, tracked_frames);
            }
        }
        self.sabi.register_patch_attention_report(patch_id, registration.stage, attention_report_json);

        let commit = match registration.commit.commit() {
            Some(commit) => commit,
            None => {
                let mut batch = Batch::new();
                let Ok(staged) = batch.stage(&Commit {
                    tree: registration.tree,
                    parents: Vec::new(),
                    message: patch.title.clone(),
                    author: None,
                }) else {
                    return Ok(());
                };
                staged
            }
        };
        let base_commit = registration.base_commit.commit().or_else(|| self.main_commit.commit());
        let patch_title = patch.title.clone();
        self.patches.push(PatchRecord {
            patch,
            crate_dir: registration.crate_dir,
            commit,
            base_commit,
            base_tree: registration.base_tree.tree(),
            tree: registration.tree,
            build: registration.build,
            pin: match registration.pin {
                VerifiedPatchPin::Absent => None,
                VerifiedPatchPin::Pin { name, kind, layer } => Some(DeployPin {
                    name,
                    kind: match kind {
                        PatchPinKind::Auto => None,
                        PatchPinKind::Kind(k) => Some(k),
                    },
                    layer: match layer {
                        PatchPinLayer::Auto => None,
                        PatchPinLayer::Layer(l) => Some(l),
                    },
                    at: None,
                }),
            },
        });
        agents::link_patch_to_agent(self, patch_id, &patch_title, &branch, turn)?;
        self.sync_stage_bus(turn)?;

        self.check_merges(turn)
    }

    /// Asks for what the follower reads next, and goes on with the calls that waited for what it folded.
    pub fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(next) = self.follower.next_read() {
            next.ask(&mut turn.to(path::<Journal>(())), &NoContext)?;
        }

        Ok(())
    }

    pub fn handle_profiles_listed(
        &mut self,
        (answered, _): (Answered<ProfileList>, ProfilesQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(list) = answered {
            self.available_profiles = list.profiles.into_iter().map(|name| Str::copy_str(name.as_str())).collect();
            self.sync_stage_bus(turn)?;
        }
        Ok(())
    }
}
