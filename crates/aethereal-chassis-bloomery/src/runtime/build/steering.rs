//! Sabi steering tools (`check_steering_cadence`, `evaluate_build_steering`) and journal tracking for [`BuildTools`].

use super::tools::{BuildTools, Pending, Reading};
use crate::runtime::asked::Asked;
use aethereal_actor::{Answered, Fault, Level, NoContext, Turn, path};
use aethereal_bloomery_build::{
    BuildAnalyseStep, BuildCompleted, BuildFailed, BuildRequested, BuildSabiArtifacts, BuildStage, PendingOutputReads,
    SabiOutputSlot, SteeringCadence, SteeringCadenceChanged, StepCompleted, decode_sabi_blob_text, plan_output_reads,
};
use aethereal_bloomery_journal::{
    ArtifactRead, Blob, DispatchOutcome, Entry, Followed, Journal, ProjectId, ReadArtifact, Ref, Seq, StageId,
    Unfollowed,
};
use aethereal_bloomery_programs::SteeringCadenceChecked;
use aethereal_bloomery_views::StagePinned;
use aethereal_data::{Digest, KindId, SchemaNodes, Str, to_bytes};
use aethereal_tools::Called;
use core::mem;
use std::collections::{BTreeMap, BTreeSet};

impl BuildTools {
    /// Returns the currently active Sabi Attention steering cadence.
    #[must_use]
    pub fn steering_cadence_checked(&self) -> SteeringCadenceChecked {
        let cadence = self.sabi.steering_cadence();
        SteeringCadenceChecked {
            cadence: Str::from_static(cadence.as_str()),
            per_edit: cadence == SteeringCadence::PerEdit,
        }
    }

    /// Starts loading Sabi Cost and Attention outputs for `build` to answer `evaluate_build_steering`.
    pub fn begin_steer_artifact_load(
        &mut self,
        call: u64,
        build: Seq,
        pending: Pending,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(cached) = self.sabi.cached_build_artifacts(build) {
            return self.finish_steer_with_artifacts(pending, &cached, turn);
        }
        if let Some(step) = self.sabi.analyse_step(build) {
            let result = step.result;
            self.calls.insert(call, pending);
            let req = ReadArtifact { digest: result.digest() };
            turn.to(path::<Journal>(())).ask(&req, &Reading::SteerAnalyse { call, result })?;
            return Ok(());
        }
        if !self.follower.is_rested() {
            self.calls.insert(call, pending);
            self.analyses_awaited.push(call);
            return self.follow(turn);
        }
        let empty = BuildSabiArtifacts::default();
        self.sabi.cache_build_artifacts(build, empty.clone());
        self.finish_steer_with_artifacts(pending, &empty, turn)
    }

    /// Asks for the next journal follower read and resumes any steering calls waiting for build analysis metadata.
    pub fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(next) = self.follower.next_read() {
            next.ask(&mut turn.to(path::<Journal>(())), &NoContext)?;
        }

        self.resume_analyses(turn)
    }

    /// Folds newly arrived journal follower entries into Sabi steering state and advances the follower.
    pub fn handle_follow_read(&mut self, read: Result<(), Unfollowed>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Err(error) = read {
            turn.log(Level::Error, format_args!("build tools cannot follow the journal: {error}"));
        }

        let mut newly_ended = BTreeSet::new();
        let mut follower = mem::take(&mut self.follower);
        let passed =
            follower.fold(|Followed { entry, schemas, .. }| self.fold_steering_entry(entry, schemas, &mut newly_ended));
        self.follower = follower;

        for entry in passed {
            turn.log(Level::Error, format_args!("build tools cannot fold journal entry: {entry}"));
        }

        if !newly_ended.is_empty() {
            let ready: Vec<u64> = self
                .calls
                .iter()
                .filter_map(|(&call, pending)| match pending {
                    Pending::Waiting { build, .. } if newly_ended.contains(build) => Some(call),
                    _ => None,
                })
                .collect();
            for call in ready {
                self.recheck_waiter(call, false, turn)?;
            }
        }

        self.follow(turn)
    }

    fn fold_steering_entry(
        &mut self,
        entry: &Entry,
        schemas: &BTreeMap<KindId, SchemaNodes>,
        newly_ended: &mut BTreeSet<Seq>,
    ) -> DispatchOutcome<()> {
        entry
            .dispatch(schemas)
            .on(|req: BuildRequested| {
                self.sabi.record_build_target(entry.seq, req.target);
            })
            .on(|step: StepCompleted| {
                if step.stage == BuildStage::Analyse {
                    let output = BuildAnalyseStep { result: step.result, staged: step.staged };
                    self.sabi.record_analyse_step(step.build, step.crate_name.as_str(), output);
                }
            })
            .on(|completed: BuildCompleted| {
                self.ended_builds.insert(completed.build);
                newly_ended.insert(completed.build);
            })
            .on(|failed: BuildFailed| {
                self.ended_builds.insert(failed.build);
                newly_ended.insert(failed.build);
            })
            .on(|pinned: StagePinned| {
                self.stage_pins.insert(pinned.stage, pinned);
            })
            .on(|changed: SteeringCadenceChanged| {
                self.sabi.set_steering_cadence(changed.cadence);
            })
            .finish()
    }

    /// Resumes any parked `evaluate_build_steering` calls whose build analysis step has now been folded.
    fn resume_analyses(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for call in mem::take(&mut self.analyses_awaited) {
            let Some(build) = self.calls.get(&call).and_then(Pending::steer_build_seq) else {
                continue;
            };
            if let Some(step) = self.sabi.analyse_step(build) {
                let result = step.result;
                let req = ReadArtifact { digest: result.digest() };
                turn.to(path::<Journal>(())).ask(&req, &Reading::SteerAnalyse { call, result })?;
                continue;
            }
            if !self.follower.is_rested() {
                self.analyses_awaited.push(call);
                continue;
            }
            if let Some(pending) = self.calls.remove(&call) {
                let empty = BuildSabiArtifacts::default();
                self.sabi.cache_build_artifacts(build, empty.clone());
                self.finish_steer_with_artifacts(pending, &empty, turn)?;
            }
        }

        Ok(())
    }

    /// Processes a `Journal::ReadArtifact` answer for `evaluate_build_steering`.
    pub fn handle_steer_artifact_read(
        &mut self,
        (answered, ctx): (Answered<ArtifactRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match ctx {
            Reading::SteerAnalyse { call, result } => self.on_analyse_result_read(answered, call, result, turn),
            Reading::SteerOutput { call, slot, digest } => self.on_output_blob_read(answered, call, slot, digest, turn),
            Reading::Plan { .. } => Ok(()),
        }
    }

    fn on_analyse_result_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        call: u64,
        result: Ref<Blob>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Some(build) = pending.steer_build_seq() else {
            self.calls.insert(call, pending);
            return Ok(());
        };
        let reads = match (turn.artifact::<Blob>(result.digest(), answered), self.sabi.analyse_step(build)) {
            (Ok(analysed), Some(step)) => plan_output_reads(&analysed, &step.staged),
            (Err(why), _) => {
                turn.log(Level::Warn, format_args!("build {}'s analysis does not read: {why}", build.value()));
                Vec::new()
            }
            (Ok(_), None) => Vec::new(),
        };
        if reads.is_empty() {
            let empty = BuildSabiArtifacts::default();
            self.sabi.cache_build_artifacts(build, empty.clone());
            return self.finish_steer_with_artifacts(pending, &empty, turn);
        }
        let mut pending_reads = PendingOutputReads { remaining: reads, collected: BuildSabiArtifacts::default() };
        let (slot, digest) = pending_reads.remaining.remove(0);
        self.sabi.start_output_reads(call, pending_reads);
        self.calls.insert(call, pending);
        let context = Reading::SteerOutput { call, slot, digest };
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &context)?;
        Ok(())
    }

    fn on_output_blob_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        call: u64,
        slot: SabiOutputSlot,
        digest: Digest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match turn.artifact::<Blob>(digest, answered) {
            Ok(output) => {
                let decoded = decode_sabi_blob_text(&output);
                if let Some(state) = self.sabi.pending_reads_mut(call) {
                    match slot {
                        SabiOutputSlot::CostLedger => state.collected.cost_ledger_text = decoded,
                        SabiOutputSlot::CostSurvey => state.collected.cost_survey_text = decoded,
                        SabiOutputSlot::AttentionReport => state.collected.attention_report_json = decoded,
                    }
                }
            }
            Err(why) => turn.log(Level::Warn, format_args!("a build's {slot:?} does not read: {why}")),
        }
        let next_read = self.sabi.pending_reads_mut(call).and_then(|state| {
            if state.remaining.is_empty() {
                None
            } else {
                Some(state.remaining.remove(0))
            }
        });
        if let Some((next_slot, digest)) = next_read {
            let context = Reading::SteerOutput { call, slot: next_slot, digest };
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &context)?;
            return Ok(());
        }

        let artifacts = self.sabi.take_pending_reads(call).map(|state| state.collected).unwrap_or_default();
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        if let Some(build) = pending.steer_build_seq() {
            self.sabi.cache_build_artifacts(build, artifacts.clone());
        }
        self.finish_steer_with_artifacts(pending, &artifacts, turn)
    }

    fn finish_steer_with_artifacts(
        &mut self,
        pending: Pending,
        artifacts: &BuildSabiArtifacts,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Pending::LoadingSteerArtifacts { held, request } = pending else {
            return Ok(());
        };
        let stage = request
            .stage
            .or_else(|| {
                self.sabi
                    .build_target(request.build)
                    .and_then(|target| self.project_for_build_target(target))
                    .map(StageId::Project)
            })
            .unwrap_or(StageId::Void);
        let outcome = self.sabi.evaluate_build_steering(stage, artifacts);
        let called = Called::output(turn, to_bytes(&outcome)?);
        turn.answer(held, &called)?;
        Ok(())
    }

    fn project_for_build_target(&self, target: &str) -> Option<ProjectId> {
        let normalized = normalize_build_target_token(target);
        self.stage_pins.values().find_map(|pinned| {
            let suffix = pinned.kind.as_str().rsplit('.').next().unwrap_or(pinned.kind.as_str());
            (normalize_build_target_token(pinned.kind.as_str()) == normalized
                || normalize_build_target_token(suffix) == normalized)
                .then_some(pinned.stage)
        })
    }
}

fn normalize_build_target_token(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("aethereal-bloomery-").unwrap_or(trimmed);
    stripped
        .chars()
        .map(|ch| {
            if ch == '-' {
                '_'
            } else {
                ch.to_ascii_lowercase()
            }
        })
        .collect()
}
