//! The driver records what its builds came to: each step's answer as it is taken, each failed step, and each build's
//! end, appended one at a time through its lane.

use super::{Active, Appending, BuildDriver, Building, Ran};
use crate::{BuildCompleted, BuildFailed, Failure, SabiBlob, StepCompleted, StepFailed};
use aethereal_actor::{Answered, BlockingTurn, Fault, Level, path};
use aethereal_bloomery_journal::{Appended, Batch, Blob, Cause, Journal, Landed, Lane, Seq};
use aethereal_data::{Plain, Str, text, to_bytes};
use std::mem;
use std::vec::Vec;

/// What an append of the driver's records, which it goes on with once the append lands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.commit")]
pub enum Commit {
    /// A step's answer, which the memo keeps once it is committed.
    Step(StepCompleted),
    /// A build's end: when the journal refuses it, the build is recorded failed in its place.
    Ended {
        /// The build.
        build: Seq,
        /// Its target.
        target: Str,
    },
    /// A step's failure, or a build's: nothing waits on it.
    Recorded,
}

/// Puts `batch` as a blob and queues it on `lane`, recording `commit`: a batch the engine has no room for is logged and
/// left unrecorded.
pub(super) fn queue(
    lane: &mut Lane<Commit>,
    batch: &Batch,
    commit: Commit,
    turn: &mut BlockingTurn<'_, BuildDriver>,
) -> Result<(), Fault> {
    match turn.put(to_bytes(batch)?) {
        Ok(batch) => lane.push(batch, commit),
        Err(refused) => {
            turn.log(Level::Error, format_args!("the engine had no room for the build driver's append: {refused:?}"));
        }
    }

    Ok(())
}

impl Building {
    /// The batch recording the answer of the step `step`, which ran and left `ran`, and what it commits: none for a
    /// step the build does not hold.
    pub(super) fn completed(&self, step: u32, ran: Ran) -> Result<Option<(Batch, Commit)>, Fault> {
        let Some(step) = self.steps.get(&step) else {
            return Ok(None);
        };
        let mut batch = Batch::new();
        let result = batch.stage(&Blob(ran.result))?;
        let mut staged = Vec::with_capacity(ran.staged.len());
        for (sabi_digest, bytes) in ran.staged {
            staged.push(SabiBlob { sabi_digest, blob: batch.stage(&Blob(bytes))? });
        }
        let completed = StepCompleted {
            build: self.build,
            stage: step.stage,
            crate_name: step.crate_name.clone(),
            unit_name: step.unit_name.clone(),
            module_digest: step.module,
            input_digest: step.input,
            result,
            staged,
        };
        batch.event(&completed, Cause::Entry(self.build))?;

        Ok(Some((batch, Commit::Step(completed))))
    }

    /// The build's failure at `step`, when a step's failed, as `detail` says.
    pub(super) fn failure(&self, step: Option<u32>, detail: Str) -> Failure {
        let crate_name = step.and_then(|step| self.steps.get(&step)).map(|step| step.crate_name.clone());
        let crate_name = crate_name.unwrap_or_else(|| self.request.target.clone());

        Failure { crate_name, step, detail, diagnostics: self.plan.diagnostics() }
    }
}

impl BuildDriver {
    /// Ends the active build as linked: its module, and every crate's diagnostics, recorded.
    pub(super) fn end_completed(
        &mut self,
        wasm: Vec<u8>,
        diagnostics: Str,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let Active::Building(building) = mem::replace(&mut self.active, Active::Idle) else {
            return Ok(());
        };
        let mut batch = Batch::new();
        let completed = BuildCompleted {
            build: building.build,
            target: building.request.target.clone(),
            wasm: batch.stage(&Blob(wasm))?,
            diagnostics,
            cached_steps: building.cached_steps,
            ran_steps: building.ran_steps,
        };
        batch.event(&completed, Cause::Entry(building.build))?;
        let commit = Commit::Ended { build: building.build, target: building.request.target };
        queue(&mut self.lane, &batch, commit, turn)?;
        self.start_next(turn)?;

        self.pump_lane(turn)
    }

    /// Ends the active build as failed: the failing step recorded, when one failed, then the build.
    pub(super) fn fail_building(&mut self, failure: Failure, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let Active::Building(building) = mem::replace(&mut self.active, Active::Idle) else {
            return Ok(());
        };
        let failed_step = failure.step.and_then(|step| building.steps.get(&step));
        if let Some(step) = failed_step {
            let failed = StepFailed {
                build: building.build,
                stage: step.stage,
                crate_name: step.crate_name.clone(),
                unit_name: step.unit_name.clone(),
                module_digest: step.module,
                input_digest: step.input,
                detail: failure.detail.clone(),
            };
            let mut batch = Batch::new();
            batch.event(&failed, Cause::Entry(building.build))?;
            queue(&mut self.lane, &batch, Commit::Recorded, turn)?;
        }
        let Failure { crate_name, detail, diagnostics, .. } = failure;

        self.end_failed(building.build, building.request.target.clone(), crate_name, detail, diagnostics, turn)
    }

    /// Records the build `build` of `target` failed at `failed_crate`, as `detail` says, and goes on with the next.
    pub(super) fn end_failed(
        &mut self,
        build: Seq,
        target: Str,
        failed_crate: Str,
        detail: Str,
        diagnostics: Str,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        self.active = Active::Idle;
        let failed = BuildFailed { build, target, failed_crate, detail, diagnostics };
        let mut batch = Batch::new();
        batch.event(&failed, Cause::Entry(build))?;
        queue(&mut self.lane, &batch, Commit::Recorded, turn)?;
        self.start_next(turn)?;

        self.pump_lane(turn)
    }

    /// Sends the lane's next append, when one waits and none is out.
    pub(super) fn pump_lane(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &Appending)?;

        Ok(())
    }

    /// The driver's append was answered: a step's answer is kept in the memo once committed, and a build whose end
    /// the journal refused is recorded failed in its place.
    pub(super) fn handle_appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(unanswered) => {
                turn.log(Level::Error, format_args!("the journal did not answer an append: {unanswered:?}"));
                Appended::Failed
            }
        };
        match self.lane.landed(appended) {
            Landed::Committed { commit: Commit::Step(completed), .. } => self.memo.record(&completed),
            Landed::Refused { commit: Commit::Ended { build, target }, appended } => {
                let detail = text!("the journal refused the build's end: {appended:?}");
                let failed =
                    BuildFailed { build, target: target.clone(), failed_crate: target, detail, diagnostics: text!("") };
                let mut batch = Batch::new();
                batch.event(&failed, Cause::Entry(build))?;
                queue(&mut self.lane, &batch, Commit::Recorded, turn)?;
            }
            Landed::Refused { appended, .. } => {
                turn.log(Level::Error, format_args!("the journal refused the build driver's record: {appended:?}"));
            }
            Landed::Committed { .. } | Landed::Retried | Landed::Unasked => {}
        }

        self.pump_lane(turn)
    }
}
