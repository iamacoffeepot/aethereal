//! The driver runs a build's steps: each taken from the memo when it keeps the step's answer, and otherwise run
//! through the WASI root, laid out with exactly its input's closure.

use super::{Active, BuildDriver, Building, Fetching, Purpose, Ran, Running};
use crate::sabi::{Unready, accept};
use crate::{BuildStage, Outcome, StepKey};
use aethereal_actor::{Answered, Bytes, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Journal, ReadArtifact};
use aethereal_data::{Digest, Str, text};
use aethereal_wasi::{RunWasi, StoreEntry, Wasi, WasiRan};
use sabi_contracts::{AnalyseResult, EmitResult, Kind, LinkResult, Tag};
use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

/// The kind of the result of the program `stage` runs.
const fn result_tag(stage: BuildStage) -> Tag {
    match stage {
        BuildStage::Analyse => AnalyseResult::TAG,
        BuildStage::Emit => EmitResult::TAG,
        BuildStage::Link => LinkResult::TAG,
    }
}

/// What starting a waiting step came to.
enum Started {
    /// It was taken from the memo, or its run asked for.
    Yes,
    /// It waits on reads of its input's closure, or on a free run.
    Waits,
}

impl BuildDriver {
    /// Goes on with the active build as far as it can: what its plan has taken recorded, what it needs read asked for,
    /// each step it handed out taken from the memo or run, and its end recorded once it has one.
    pub(super) fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Active::Building(building) = &mut self.active else {
            return Ok(());
        };
        let advanced = building.plan.advance();
        for step in advanced.accepted {
            if let Some(ran) = building.ran.remove(&step) {
                let (batch, commit) = building.completed(step, ran)?;
                self.lane.push(batch, commit);
            }
        }
        for blob in advanced.fetch {
            building.ask(blob.blob.digest(), Purpose::Fill { sabi_digest: blob.sabi_digest }, turn)?;
        }
        for step in advanced.ready {
            building.waiting.push_back(step.id);
            building.steps.insert(step.id, step);
        }

        match building.plan.outcome().clone() {
            Outcome::Building => {}
            Outcome::Failed(failure) => return self.fail_building(failure, turn),
            Outcome::Linked { wasm, diagnostics } => return self.end_completed(wasm, diagnostics, turn),
        }

        self.start_waiting(turn)?;
        self.pump_lane(turn)
    }

    /// Starts each waiting step it can, in the order handed out.
    fn start_waiting(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = usize::try_from(self.settings.most_concurrent_steps).unwrap_or(usize::MAX);
        let limits = self.settings.limits();
        let Active::Building(building) = &mut self.active else {
            return Ok(());
        };
        let mut index = 0;
        while index < building.waiting.len() {
            let id = building.waiting[index];
            match building.start(id, &self.memo, &self.modules, most, limits, turn) {
                Ok(Started::Yes) => {
                    building.waiting.remove(index);
                }
                Ok(Started::Waits) => index += 1,
                Err(detail) => {
                    let failure = building.failure(None, detail);
                    return self.fail_building(failure, turn);
                }
            }
        }

        Ok(())
    }

    /// A step's run ended: what it left is checked and handed to the plan, or the build fails at the step.
    pub(super) fn handle_ran(
        &mut self,
        (answered, Running { build, step }): (Answered<WasiRan>, Running),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Active::Building(building) = &mut self.active else {
            return Ok(());
        };
        if building.build != build || !building.running.remove(&step) {
            turn.log(Level::Info, format_args!("a run of build {} came after it ended", build.value()));
            return Ok(());
        }
        let Some(stage) = building.steps.get(&step).map(|step| step.stage) else {
            return Ok(());
        };
        let left = match answered {
            Answered::Yes(WasiRan::Done { exit_code: 0, result: Some(result), staged, .. }) => {
                let staged = staged.iter().map(|file| (file.name.clone(), turn.read(&file.bytes).to_vec())).collect();
                Ok((turn.read(&result).to_vec(), staged))
            }
            Answered::Yes(WasiRan::Done { exit_code: 0, result: None, .. }) => {
                Err(text!("the run exited 0 and left no /out/result"))
            }
            Answered::Yes(WasiRan::Done { exit_code, stderr, .. }) => {
                let stderr = String::from_utf8_lossy(turn.read(&stderr)).into_owned();
                Err(text!("the run exited {exit_code}: {}", stderr.trim_end()))
            }
            Answered::Yes(WasiRan::Fault { reason, detail }) => Err(text!("the run faulted, {reason:?}: {detail}")),
            Answered::No(unanswered) => Err(text!("the WASI root did not answer the run: {unanswered:?}")),
        };
        let taken = left.and_then(|(result, staged)| building.take(step, stage, result, staged));
        if let Err(detail) = taken {
            let failure = building.failure(Some(step), detail);
            return self.fail_building(failure, turn);
        }

        self.pump(turn)
    }
}

impl Building {
    /// Asks the journal for the artifact `digest`, for `purpose`, unless it is asked already.
    pub(super) fn ask(
        &mut self,
        digest: Digest,
        purpose: Purpose,
        turn: &mut Turn<'_, BuildDriver>,
    ) -> Result<(), Fault> {
        let purposes = self.asked.entry(digest).or_default();
        let is_first = purposes.is_empty();
        if !purposes.contains(&purpose) {
            purposes.push(purpose);
        }
        if is_first {
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching { build: self.build, digest })?;
        }

        Ok(())
    }

    /// Starts the step `id`: from the memo when it keeps its answer, and otherwise as a run once its input's closure is
    /// read and fewer than `most` runs are in flight.
    fn start(
        &mut self,
        id: u32,
        memo: &crate::BuildMemo,
        modules: &BTreeMap<Digest, Bytes>,
        most: usize,
        limits: aethereal_wasi::WasiLimits,
        turn: &mut Turn<'_, BuildDriver>,
    ) -> Result<Started, Str> {
        let Some(step) = self.steps.get(&id).cloned() else {
            return Err(text!("no step {id} was handed out"));
        };
        if let Some(cached) = memo.get(&StepKey { module: step.module, input: step.input }) {
            let purpose = Purpose::Cached { step: id, staged: cached.staged.clone() };
            self.ask(cached.result.digest(), purpose, turn).map_err(|error| text!("{error:?}"))?;
            return Ok(Started::Yes);
        }

        let closure = match self.plan.store().closure(step.input) {
            Ok(closure) => closure,
            Err(Unready::Fetch(fetch)) => {
                for blob in fetch {
                    let purpose = Purpose::Fill { sabi_digest: blob.sabi_digest };
                    self.ask(blob.blob.digest(), purpose, turn).map_err(|error| text!("{error:?}"))?;
                }
                return Ok(Started::Waits);
            }
            Err(Unready::Broken(detail)) => return Err(detail),
        };
        if self.running.len() >= most {
            return Ok(Started::Waits);
        }

        let Some(module) = modules.get(&step.module).cloned() else {
            return Err(text!("the program {} was not read", step.module));
        };
        let store = self.plan.store();
        let put = |turn: &mut Turn<'_, BuildDriver>, digest: Digest| -> Result<Bytes, Str> {
            let bytes = store.bytes(digest).map_err(|_| text!("{digest} is not held"))?.to_vec();
            turn.put(bytes).map_err(|refused| text!("the engine had no room for {digest}: {refused:?}"))
        };
        let input = put(turn, step.input)?;
        let mut entries = Vec::with_capacity(closure.len());
        for digest in closure {
            entries.push(StoreEntry { digest, bytes: put(turn, digest)? });
        }
        let run = RunWasi { module, input, store: entries, args: Vec::new(), env: Vec::new(), limits: Some(limits) };
        turn.to(path::<Wasi>(()))
            .ask(&run, &Running { build: self.build, step: id })
            .map_err(|error| text!("the run does not encode: {error}"))?;
        self.running.insert(id);
        self.ran_steps += 1;

        Ok(Started::Yes)
    }

    /// Takes what the step `step` of `stage` left, `result` and the files `staged`: checked against Sabi's contract
    /// and its input's closure, put in the plan's store, and handed to the plan.
    fn take(&mut self, step: u32, stage: BuildStage, result: Vec<u8>, staged: Vec<(Str, Vec<u8>)>) -> Result<(), Str> {
        let Some(input) = self.steps.get(&step).map(|step| step.input) else {
            return Err(text!("no step {step} was handed out"));
        };
        let closure = self.plan.store().closure(input).map_err(|_| text!("the step's closure is not whole"))?;
        let output = accept(result_tag(stage), result, staged, &closure)?;
        let store = self.plan.store_mut();
        let (digest, result) = output.result;
        store.put(result.clone());
        for (_, bytes) in &output.staged {
            store.put(bytes.clone());
        }
        self.ran.insert(step, Ran { result, staged: output.staged });

        self.plan.answered(step, digest)
    }
}
