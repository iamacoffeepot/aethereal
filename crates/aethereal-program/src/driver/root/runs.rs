//! A run's way through the driver: its bundle's manifest, its input, the executor's steps and the reads between them,
//! and what it came to (ADR-0064, §6).

use super::{
    Bundle, Commit, Declares, Driver, Fetching, Handed, Outcome, Phase, Place, Resolved, Running, Slot, Stage, Unput,
    Waiter, pack, release, unpack,
};
use crate::driver::SuspendedRun;
use crate::driver::jobs::{ResumeRun, Resumed, StartRun, Stepped, Stepping};
use crate::driver::mail::BundleDescribed;
use crate::{FaultReason, Memoized, Mode, Transition, verify_output};
use aethereal_actor::{Answered, Bytes, Fault, Handle, Turn, path};
use aethereal_data::{Digest, KindId, Str, to_bytes};
use aethereal_journal::{ArtifactRead, Batch, Blob, Cause, ErasedRef, Journal, ReadArtifact, Seq};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

impl Driver {
    /// Suspends the runs waiting for a place among the suspended while fewer than `most_suspended_runs` are, then
    /// fills the places in flight while fewer than `most_concurrent_runs` are taken: first with the runs whose effect
    /// was answered, in the order answered, then with the requests waiting, in the order made.
    pub(super) fn dispatch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !matches!(self.phase, Phase::Ready) {
            return Ok(());
        }

        let most_suspended = usize::try_from(self.config.most_suspended_runs).unwrap_or(usize::MAX);
        while self.placed(Place::Suspended) < most_suspended {
            let Some(number) = self.blocked.pop_front() else {
                break;
            };
            self.unblock(number, turn)?;
        }

        // An answered run is resumed ahead of any request: it holds its store while it waits, and resuming it is what
        // lets a run in flight that waits for a place among the suspended take one.
        let most = usize::try_from(self.config.most_concurrent_runs).unwrap_or(usize::MAX);
        while self.placed(Place::Flight) < most {
            if let Some(number) = self.woken.pop_front() {
                self.resume_woken(number, turn)?;
                continue;
            }
            let Some(request) = self.queue.pop_front() else {
                break;
            };
            // A request whose terminal entry another appended is not run again.
            let Some(requested) = self.pending.get(request).cloned() else {
                continue;
            };
            let number = self.next;
            self.next += 1;
            let digest = requested.program.bundle.digest();
            self.runs.insert(number, Running { request, requested, stage: Stage::Bundle });
            self.want_bundle(digest, Waiter::Run(number), turn)?;
        }

        Ok(())
    }

    /// Hands `waiter` the manifest of the bundle `digest` names, reading its blob unless it is known or being read.
    pub(super) fn want_bundle(
        &mut self,
        digest: Digest,
        waiter: Waiter,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let resolved = match self.bundles.get_mut(&digest) {
            Some(Bundle::Loading { waiters }) => {
                waiters.push(waiter);
                return Ok(());
            }
            Some(Bundle::Known { manifest }) => Resolved::Manifest(manifest.clone()),
            Some(Bundle::Invalid { detail }) => Resolved::Invalid(detail.clone()),
            None => {
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::Bundle { digest })?;
                self.bundles.insert(digest, Bundle::Loading { waiters: Vec::from([waiter]) });
                return Ok(());
            }
        };

        self.resolve(waiter, &resolved, turn)
    }

    /// The bundle `digest` names was read: what it is is kept, unless the journal lacked it or failed, and handed to
    /// each that waited on it.
    pub(super) fn bundle_read(
        &mut self,
        digest: Digest,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let resolved = match read {
            ArtifactRead::Found { kind_id, payload, .. } if kind_id == KindId::of::<Blob>() => {
                match unpack::<Blob>(turn.read(&payload)) {
                    Ok(Blob(wasm)) => match crate::read_manifest(&wasm) {
                        Ok(manifest) => Resolved::Manifest(manifest),
                        Err(error) => Resolved::Invalid(Str::from_owned(format!("{error}"))),
                    },
                    Err(error) => Resolved::Invalid(Str::from_owned(format!("the bundle does not read: {error}"))),
                }
            }
            // An artifact of another kind is no bundle, whatever its bytes.
            ArtifactRead::Found { .. } | ArtifactRead::Missing => Resolved::Missing,
            ArtifactRead::Corrupt | ArtifactRead::Failed => Resolved::Failed,
        };
        let kept = match &resolved {
            Resolved::Manifest(manifest) => Some(Bundle::Known { manifest: manifest.clone() }),
            Resolved::Invalid(detail) => Some(Bundle::Invalid { detail: detail.clone() }),
            Resolved::Missing | Resolved::Failed => None,
        };
        let waiters = match kept {
            Some(bundle) => self.bundles.insert(digest, bundle),
            None => self.bundles.remove(&digest),
        };
        let Some(Bundle::Loading { waiters }) = waiters else {
            return Ok(());
        };
        for waiter in waiters {
            self.resolve(waiter, &resolved, turn)?;
        }

        Ok(())
    }

    /// Hands `waiter` what its bundle is.
    fn resolve(&mut self, waiter: Waiter, resolved: &Resolved, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match waiter {
            Waiter::Run(number) => self.preflight(number, resolved, turn),
            Waiter::Describe(held) => {
                let described = match resolved {
                    Resolved::Manifest(manifest) => turn
                        .put(to_bytes(manifest)?)
                        .map_or(BundleDescribed::Failed, |manifest| BundleDescribed::Found { manifest }),
                    Resolved::Invalid(detail) => BundleDescribed::Invalid { detail: detail.clone() },
                    Resolved::Missing => BundleDescribed::Missing,
                    Resolved::Failed => BundleDescribed::Failed,
                };
                turn.answer(held, &described)?;
                Ok(())
            }
        }
    }

    /// Checks the run `number` against its bundle's manifest, and reuses a pure program's result, or reads its input.
    fn preflight(&mut self, number: u64, resolved: &Resolved, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Running { requested, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        let (program, input) = (requested.program, requested.input);
        let manifest = match resolved {
            Resolved::Manifest(manifest) => manifest,
            Resolved::Invalid(detail) => return self.fault(number, FaultReason::BundleInvalid, detail, turn),
            Resolved::Missing => {
                return self.fault(number, FaultReason::BundleMissing, "the journal keeps no such bundle", turn);
            }
            Resolved::Failed => return self.fault(number, FaultReason::Failed, "the bundle could not be read", turn),
        };
        let Some(declared) = manifest.program(&program.name) else {
            return self.fault(number, FaultReason::UnknownProgram, "the bundle declares no such program", turn);
        };

        let is_input_key = input.kind_key() == declared.input.kind_key;
        let is_input_id = input.kind_id() == declared.input.kind_id;
        if !(is_input_key && is_input_id) {
            let detail = format!("the input is not a {}", declared.input.name);
            return self.fault(number, FaultReason::InputType, &detail, turn);
        }

        // Only a pure program's result stands for another run's: a sampled one runs each time.
        let reused = self.memo.get(&program, input);
        if let (Mode::Pure, Some((of, result))) = (declared.mode, reused) {
            return self.memoized(number, result, of, turn);
        }

        let result =
            Declares { kind_key: declared.result.kind_key, kind_id: declared.result.kind_id, mode: declared.mode };
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: input.digest() }, &Fetching::Input { number })?;
        self.set(number, Stage::Input { result });

        Ok(())
    }

    /// The run `number`'s input was read: its run starts on it.
    pub(super) fn input_read(
        &mut self,
        number: u64,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Running { requested, stage: Stage::Input { result }, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        let (input, result) = (requested.input, *result);
        let payload = match read {
            ArtifactRead::Found { kind_key, kind_id, payload }
                if kind_key == input.kind_key() && kind_id == input.kind_id() =>
            {
                payload
            }
            ArtifactRead::Found { .. } => {
                return self.fault(number, FaultReason::InputType, "the input is kept as another kind", turn);
            }
            ArtifactRead::Missing => {
                return self.fault(number, FaultReason::InputMissing, "the journal keeps no such input", turn);
            }
            ArtifactRead::Corrupt | ArtifactRead::Failed => {
                return self.fault(number, FaultReason::Failed, "the input could not be read", turn);
            }
        };

        self.start(number, result, payload, None, turn)
    }

    /// The run `number`'s bundle's bytes were read, for the executor that asked for them: its run starts again, handed
    /// them.
    pub(super) fn wasm_read(
        &mut self,
        number: u64,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Running { stage: Stage::Wasm { result, input }, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        let (result, input) = (*result, input.clone());
        let wasm = match read {
            ArtifactRead::Found { kind_id, payload, .. } if kind_id == KindId::of::<Blob>() => {
                unpack::<Blob>(turn.read(&payload)).map(|Blob(wasm)| wasm)
            }
            ArtifactRead::Found { .. } | ArtifactRead::Missing => {
                return self.fault(number, FaultReason::BundleMissing, "the journal keeps no such bundle", turn);
            }
            ArtifactRead::Corrupt | ArtifactRead::Failed => {
                return self.fault(number, FaultReason::Failed, "the bundle could not be read", turn);
            }
        };
        let Ok(wasm) = wasm else {
            return self.fault(number, FaultReason::BundleInvalid, "the bundle does not read", turn);
        };
        let Ok(wasm) = turn.put(wasm) else {
            return self.fault(
                number,
                FaultReason::Failed,
                "the bundle is larger than the engine's budget for blobs",
                turn,
            );
        };

        self.start(number, result, input, Some(wasm), turn)
    }

    /// Asks the executor to start the run `number` on its input's plain bytes `input`, handed the bundle's bytes when
    /// `wasm` holds them.
    fn start(
        &mut self,
        number: u64,
        result: Declares,
        input: Bytes,
        wasm: Option<Bytes>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Running { requested, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        let handed = match wasm {
            Some(_) => Handed::Yes,
            None => Handed::No,
        };
        let start = StartRun {
            bundle_digest: requested.program.bundle.digest(),
            bundle_wasm: wasm,
            name: requested.program.name,
            input_ref: requested.input,
            input: input.clone(),
            fuel_per_run: self.config.fuel_per_run,
            memory_limit_bytes: self.config.memory_limit_bytes,
            most_fault_detail_bytes: self.config.most_fault_detail_bytes,
        };
        turn.run(&start, &Stepping { number })?;
        self.set(number, Stage::Starting { result, input, wasm: handed });

        Ok(())
    }

    /// The executor took a step of the run `number`.
    pub(super) fn step(
        &mut self,
        number: u64,
        answered: Answered<Stepped>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stage = self.runs.get(&number).map(|running| &running.stage);
        let (result, input, handed) = match stage {
            Some(Stage::Starting { result, input, wasm }) => (*result, Some(input.clone()), *wasm),
            Some(Stage::Resuming { result }) => (*result, None, Handed::Yes),
            // A run let go as the program stopped: a suspended run the step hands is not taken, so it is dropped as the
            // turn ends.
            _ => return Ok(()),
        };
        let Answered::Yes(stepped) = answered else {
            return self.fault(number, FaultReason::Failed, "the executor's job did not finish", turn);
        };

        match (stepped, input) {
            (Stepped::NeedBundle, Some(input)) if handed == Handed::No => {
                let Some(Running { requested, .. }) = self.runs.get(&number) else {
                    return Ok(());
                };
                let digest = requested.program.bundle.digest();
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::Wasm { number })?;
                self.set(number, Stage::Wasm { result, input });
                Ok(())
            }
            (Stepped::NeedBundle, _) => {
                self.fault(number, FaultReason::Failed, "the executor asked again for a bundle it was handed", turn)
            }
            (Stepped::NeedRead { run, targets }, _) => {
                let run = turn.take(run)?;
                self.read(number, result, run, targets, turn)
            }
            (Stepped::NeedEffect { run, call }, _) => {
                let run = turn.take(run)?;
                self.effect(number, result, run, call, turn)
            }
            (Stepped::Done { result: made, batch }, _) => self.done(number, result, made, &batch, turn),
            (Stepped::Fault { reason, detail }, _) => {
                let detail = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                self.fault(number, reason, &detail, turn)
            }
        }
    }

    /// Reads `targets` for the run `number`, suspended as `run`, all at once.
    fn read(
        &mut self,
        number: u64,
        result: Declares,
        run: Handle<SuspendedRun>,
        targets: Vec<ErasedRef>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        for (index, target) in targets.iter().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: target.digest() }, &Fetching::Read { number, index })?;
        }
        let slots = targets.iter().map(|_| Slot::Waiting).collect();
        self.set(number, Stage::Reading { result, run, targets, slots });

        self.resume_when_read(number, turn)
    }

    /// The `index`th read of the run `number`'s round was answered: an artifact of another kind than the one asked for
    /// reads as none.
    pub(super) fn artifact_read(
        &mut self,
        number: u64,
        index: u32,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Running { stage: Stage::Reading { targets, slots, .. }, .. }) = self.runs.get_mut(&number) else {
            return Ok(());
        };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let (Some(target), Some(slot)) = (targets.get(index), slots.get_mut(index)) else {
            return Ok(());
        };
        *slot = match read {
            ArtifactRead::Found { kind_key, kind_id, payload }
                if kind_key == target.kind_key() && kind_id == target.kind_id() =>
            {
                Slot::Found(payload)
            }
            ArtifactRead::Found { .. } | ArtifactRead::Missing => Slot::Missing,
            // What the journal failed to read is not what it lacks: the run is not handed an answer it would not get
            // again, and is let go.
            ArtifactRead::Corrupt | ArtifactRead::Failed => {
                if let Some(running) = self.runs.get_mut(&number) {
                    release(mem::replace(&mut running.stage, Stage::Committing), turn)?;
                }
                return self.fault(number, FaultReason::Failed, "an artifact the run read could not be read", turn);
            }
        };

        self.resume_when_read(number, turn)
    }

    /// Resumes the run `number` once every read of its round is answered.
    fn resume_when_read(&mut self, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Running { stage: Stage::Reading { slots, .. }, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        if slots.iter().any(|slot| matches!(slot, Slot::Waiting)) {
            return Ok(());
        }

        let Some(running) = self.runs.get_mut(&number) else {
            return Ok(());
        };
        let Stage::Reading { result, .. } = running.stage else {
            return Ok(());
        };
        let Stage::Reading { run, slots, .. } = mem::replace(&mut running.stage, Stage::Resuming { result }) else {
            return Ok(());
        };
        let artifacts = slots
            .into_iter()
            .map(|slot| match slot {
                Slot::Found(payload) => Some(payload),
                Slot::Missing | Slot::Waiting => None,
            })
            .collect();
        let run = turn.give(run)?;
        let most_fault_detail_bytes = self.config.most_fault_detail_bytes;
        let input = Resumed::Artifacts(artifacts);
        turn.run(&ResumeRun { run, input, most_fault_detail_bytes }, &Stepping { number })?;

        Ok(())
    }

    /// The run `number` finished, making `made` and staging what `batch` holds: committed as a transition when its
    /// output holds to what a program's must, and as a fault when it does not.
    fn done(
        &mut self,
        number: u64,
        result: Declares,
        made: ErasedRef,
        batch: &Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Running { requested, request, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        let (requested, request) = (requested.clone(), *request);
        let Ok(mut batch) = unpack::<Batch>(turn.read(batch)) else {
            return self.fault(number, FaultReason::Failed, "the run's output does not read as a batch", turn);
        };
        if let Err(error) = verify_output(made, &batch, result.kind_key, result.kind_id) {
            return self.fault(number, error.reason(), &format!("{error}"), turn);
        }

        let transition = Transition { program: requested.program, input: requested.input, result: made };
        batch.event(&transition, Cause::Entry(request))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return self.fault(
                number,
                FaultReason::Failed,
                "the run's output is larger than the engine's budget for blobs",
                turn,
            );
        };

        self.commit(number, request, batch, Outcome::Transition { result: made });

        Ok(())
    }

    /// The run `number` is answered by the earlier transition `of`, which made `result`.
    fn memoized(&mut self, number: u64, result: ErasedRef, of: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Running { requested, request, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        let request = *request;
        let memoized = Memoized { program: requested.program, input: requested.input, result, of };
        let mut batch = Batch::new();
        batch.event(&memoized, Cause::Entry(request))?;
        let batch = pack(&batch, turn)?;

        self.commit(number, request, batch, Outcome::Memoized { result, of });

        Ok(())
    }

    /// The run `number` failed, for `reason`: committed as a fault, its detail cut to `most_fault_detail_bytes`, and put
    /// as text for the calls it answers. The driver stops when that text does not fit the engine's budget for blobs.
    pub(super) fn fault(
        &mut self,
        number: u64,
        reason: FaultReason,
        detail: &str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Running { requested, request, .. }) = self.runs.get(&number) else {
            return Ok(());
        };
        let request = *request;
        let most = usize::try_from(self.config.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let detail = &detail[..detail.floor_char_boundary(most)];
        let fault =
            crate::Fault { program: requested.program, input: requested.input, reason, detail: String::from(detail) };
        let mut batch = Batch::new();
        batch.event(&fault, Cause::Entry(request))?;
        let batch = pack(&batch, turn)?;
        let Ok(detail) = turn.put_utf8_owned(String::from(detail)) else {
            return Err(Fault::new(&Unput)?);
        };
        let outcome = Outcome::Fault { reason, detail };

        self.commit(number, request, batch, outcome);

        Ok(())
    }

    /// Queues what the run `number` came to for the lane.
    fn commit(&mut self, number: u64, request: Seq, batch: Bytes, outcome: Outcome) {
        self.set(number, Stage::Committing);
        self.commits.push_back(Commit::Terminal { number, request, batch, outcome });
    }

    /// How many runs take a place that counts against `place`.
    pub(super) fn placed(&self, place: Place) -> usize {
        self.runs.values().filter(|running| running.stage.place() == place).count()
    }

    /// Moves the run `number` to `stage`.
    pub(super) fn set(&mut self, number: u64, stage: Stage) {
        if let Some(running) = self.runs.get_mut(&number) {
            running.stage = stage;
        }
    }
}
