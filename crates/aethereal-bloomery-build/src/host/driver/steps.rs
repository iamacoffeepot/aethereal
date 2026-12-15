//! The driver runs a build's steps: each taken from the memo when it keeps the step's answer, and otherwise run
//! through the WASI root, laid out with exactly its input's closure.

use super::base::BaseCache;
use super::record::queue;
use super::{Active, BuildDriver, Building, Fetching, Purpose, Ran, Running};
use crate::sabi::{Unready, accept};
use crate::{BuildMemo, BuildStage, Outcome, StepKey};
use aethereal_actor::{Answered, Bytes, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Journal, ReadArtifact};
use aethereal_data::{Digest, Str, text};
use aethereal_wasi::{RunWasi, StoreEntry, Wasi, WasiRan};
use sabi_contracts::{AnalyseResult, EmitResult, Kind, LinkResult, Tag};
use std::collections::BTreeSet;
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

/// What preparing a waiting step asks the driver to do.
enum Prepared {
    /// It hit the memo: fetch `digest` from the journal if not already asked.
    Cached { fetch: Option<Digest> },
    /// Its input closure still needs these digests fetched from the journal.
    NeedFetch(Vec<Digest>),
    /// All concurrent run slots are occupied.
    Busy,
    /// Ready to launch on WASI using `module`, `input`, and `closure` from the plan's store.
    Run { module: Digest, input: Digest, closure: BTreeSet<Digest> },
}

impl BuildDriver {
    /// Goes on with the active build as far as it can: what its plan has taken recorded, what it needs read asked for,
    /// each step it handed out taken from the memo or run, and its end recorded once it has one.
    pub(super) fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Active::Building(building) = &mut self.active else {
            return Ok(());
        };
        let build = building.build;
        let advanced = building.plan.advance();
        for step in advanced.accepted {
            let Some(ran) = building.ran.remove(&step) else {
                continue;
            };
            let Some((batch, commit)) = building.completed(step, ran)? else {
                continue;
            };
            queue(&mut self.lane, &batch, commit, turn)?;
        }
        let mut to_fetch = Vec::new();
        for blob in advanced.fetch {
            let digest = blob.blob.digest();
            if building.ask(digest, Purpose::Fill { sabi_digest: blob.sabi_digest }) {
                to_fetch.push(digest);
            }
        }
        for step in advanced.ready {
            building.waiting.push_back(step.id);
            building.steps.insert(step.id, step);
        }
        let outcome = building.plan.outcome().clone();

        for digest in to_fetch {
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::Build { build, digest })?;
        }

        match outcome {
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
        let build = building.build;
        let mut index = 0;
        while index < building.waiting.len() {
            let id = building.waiting[index];
            let prepared = building.prepare(id, &self.memo, most);
            match prepared {
                Ok(Prepared::Cached { fetch }) => {
                    building.waiting.remove(index);
                    if let Some(digest) = fetch {
                        turn.to(path::<Journal>(()))
                            .ask(&ReadArtifact { digest }, &Fetching::Build { build, digest })?;
                    }
                }
                Ok(Prepared::NeedFetch(digests)) => {
                    index += 1;
                    for digest in digests {
                        turn.to(path::<Journal>(()))
                            .ask(&ReadArtifact { digest }, &Fetching::Build { build, digest })?;
                    }
                }
                Ok(Prepared::Busy) => index += 1,
                Ok(Prepared::Run { module, input, closure }) => {
                    let Some(module) = self.toolchain.module(module).cloned() else {
                        let failure = building.failure(None, text!("the program {module} was not read"));
                        return self.fail_building(failure, turn);
                    };
                    let base = &mut self.base;
                    let dispatched = (|| -> Result<RunWasi, Str> {
                        let input = handle(turn, base, building, input)?;
                        let mut entries = Vec::with_capacity(closure.len());
                        for digest in closure {
                            entries.push(StoreEntry { digest, bytes: handle(turn, base, building, digest)? });
                        }
                        Ok(RunWasi {
                            module,
                            input,
                            store: entries,
                            args: Vec::new(),
                            env: Vec::new(),
                            limits: Some(limits),
                        })
                    })();
                    let run = match dispatched {
                        Ok(run) => run,
                        Err(detail) => {
                            let failure = building.failure(None, detail);
                            return self.fail_building(failure, turn);
                        }
                    };
                    if let Err(error) = turn.to(path::<Wasi>(())).ask(&run, &Running { build, step: id }) {
                        let failure = building.failure(None, text!("the run does not encode: {error}"));
                        return self.fail_building(failure, turn);
                    }
                    building.waiting.remove(index);
                    building.mark_running(id);
                }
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
    /// Records `purpose` for the journal artifact `digest`, returning `true` if `digest` must now be asked for.
    pub(super) fn ask(&mut self, digest: Digest, purpose: Purpose) -> bool {
        let purposes = self.asked.entry(digest).or_default();
        let is_first = purposes.is_empty();
        if !purposes.contains(&purpose) {
            purposes.push(purpose);
        }

        is_first
    }

    /// Marks `step` as in flight after its WASI run is dispatched.
    fn mark_running(&mut self, step: u32) {
        self.running.insert(step);
        self.ran_steps += 1;
    }

    /// Decides what the driver should do for waiting step `id`: serve it from `memo`, fetch missing closure blobs,
    /// wait for a run slot, or launch it on WASI.
    fn prepare(&mut self, id: u32, memo: &BuildMemo, most: usize) -> Result<Prepared, Str> {
        let Some(step) = self.steps.get(&id).cloned() else {
            return Err(text!("no step {id} was handed out"));
        };
        if let Some(cached) = memo.get(&StepKey { module: step.module, input: step.input }) {
            let digest = cached.result.digest();
            let purpose = Purpose::Cached { step: id, staged: cached.staged.clone() };
            let fetch = self.ask(digest, purpose).then_some(digest);
            return Ok(Prepared::Cached { fetch });
        }

        let closure = match self.plan.store().closure(step.input) {
            Ok(closure) => closure,
            Err(Unready::Fetch(fetch)) => {
                let mut digests = Vec::new();
                for blob in fetch {
                    let digest = blob.blob.digest();
                    if self.ask(digest, Purpose::Fill { sabi_digest: blob.sabi_digest }) {
                        digests.push(digest);
                    }
                }
                return Ok(Prepared::NeedFetch(digests));
            }
            Err(Unready::Broken(detail)) => return Err(detail),
        };
        if self.running.len() >= most {
            return Ok(Prepared::Busy);
        }

        Ok(Prepared::Run { module: step.module, input: step.input, closure })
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
        store.put(result.as_slice());
        for (_, bytes) in &output.staged {
            store.put(bytes.as_slice());
        }
        self.ran.insert(step, Ran { result, staged: output.staged });

        self.plan.answered(step, digest)
    }
}

/// The engine's blob of the artifact `digest`, for a run of `building` to be laid out with: the one the base layer's
/// cache or the build keeps when a run was laid out with it before, so every step refers to the same blob, and
/// otherwise its bytes from the plan's store, checked as they came in, put once and hashed once, so the engine keeps
/// its hash and no run hashes it again (ADR-0018), and kept by `base` when it is the base layer's and by the build
/// otherwise.
fn handle(
    turn: &mut Turn<'_, BuildDriver>,
    base: &mut BaseCache,
    building: &mut Building,
    digest: Digest,
) -> Result<Bytes, Str> {
    let kept = base.handle(digest).or_else(|| building.handle(digest)).cloned();
    if let Some(handle) = kept {
        return Ok(handle);
    }
    let bytes = building.plan.store().bytes(digest).map_err(|_| text!("{digest} is not held"))?.to_vec();
    let handle = turn.put(bytes).map_err(|refused| text!("the engine had no room for {digest}: {refused:?}"))?;
    turn.hash(&handle);
    if let Some(own) = base.hold(digest, handle.clone()) {
        building.hold(digest, own);
    }

    Ok(handle)
}
