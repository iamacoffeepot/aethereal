//! Bundle loading, one-time compilation caching, admission dispatch, and [`ProgramRun`] spawning for [`Driver`].

use super::{
    ActiveRun, Bundle, Commit, Declares, Driver, Fetching, Outcome, Phase, ProgramRun, RunConfig, RunLimits, Unput,
    cut, pack, put_detail,
};
use crate::driver::compiler::{
    CompileProgramBundle, Compiling, ProgramBundleCompiled, ProgramBundleCompiler, ProgramBundleCompilerConfig,
};
use crate::driver::mail::BundleDescribed;
use crate::{BundleManifest, FaultReason, Memoized, Mode, Requested, unpack};
use aethereal_actor::{Answered, Bytes, Fault, Held, Spawn, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Batch, Blob, Cause, ErasedRef, Journal, ReadArtifact, Seq};
use aethereal_data::{Digest, KindId, Str, text, to_bytes};
use alloc::string::String;
use alloc::vec::Vec;

impl Driver {
    fn most_active_runs(&self) -> usize {
        let concurrent = usize::try_from(self.config.most_concurrent_runs).unwrap_or(usize::MAX);
        let suspended = usize::try_from(self.config.most_suspended_runs).unwrap_or(usize::MAX);
        concurrent.saturating_add(suspended)
    }

    pub(super) fn dispatch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !matches!(self.phase, Phase::Ready) {
            return Ok(());
        }
        let limit = self.most_active_runs();
        while self.active.len() < limit {
            let Some(request) = self.queue.pop_front() else {
                break;
            };
            let Some(requested) = self.pending.get(request).cloned() else {
                continue;
            };
            let digest = requested.program.bundle.digest();
            self.active.insert(request, ActiveRun::Preparing { requested });
            self.prepare_run(request, digest, turn)?;
        }

        Ok(())
    }

    pub(super) fn describe(
        &mut self,
        digest: Digest,
        held: Held<BundleDescribed>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match self.bundles.get_mut(&digest) {
            Some(Bundle::Loading { describes, .. }) => {
                describes.push(held);
                Ok(())
            }
            Some(
                Bundle::Compiling { manifest, .. }
                | Bundle::Described { manifest, .. }
                | Bundle::Ready { manifest, .. }
                | Bundle::Uncompiled { manifest, .. },
            ) => {
                let described = turn
                    .put(to_bytes(manifest)?)
                    .map_or(BundleDescribed::Failed, |manifest| BundleDescribed::Found { manifest });
                turn.answer(held, &described)?;
                Ok(())
            }
            Some(Bundle::Invalid { detail }) => {
                let detail = detail.clone();
                turn.answer(held, &BundleDescribed::Invalid { detail })?;
                Ok(())
            }
            None => {
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::Bundle { digest })?;
                self.bundles.insert(digest, Bundle::Loading { describes: Vec::from([held]), runs: Vec::new() });
                Ok(())
            }
        }
    }

    fn prepare_run(&mut self, request: Seq, digest: Digest, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        enum Action {
            Wait,
            Spawn { manifest: BundleManifest },
            Invalid(Str),
            Uncompiled(FaultReason, Str),
            StartCompile { manifest: BundleManifest, wasm: Bytes },
            StartRead,
        }

        let action = match self.bundles.get_mut(&digest) {
            Some(Bundle::Loading { runs, .. } | Bundle::Compiling { runs, .. }) => {
                runs.push(request);
                Action::Wait
            }
            Some(Bundle::Ready { manifest, .. }) => Action::Spawn { manifest: manifest.clone() },
            Some(Bundle::Invalid { detail }) => Action::Invalid(detail.clone()),
            Some(Bundle::Uncompiled { reason, detail, .. }) => Action::Uncompiled(*reason, detail.clone()),
            Some(Bundle::Described { manifest, wasm }) => {
                Action::StartCompile { manifest: manifest.clone(), wasm: wasm.clone() }
            }
            None => Action::StartRead,
        };

        match action {
            Action::Wait => Ok(()),
            Action::Spawn { manifest } => self.launch_run(request, digest, &manifest, turn),
            Action::Invalid(detail) => self.fault_active(request, FaultReason::BundleInvalid, detail, turn),
            Action::Uncompiled(reason, detail) => self.fault_active(request, reason, detail, turn),
            Action::StartCompile { manifest, wasm } => {
                if self.try_preflight_or_memo(request, &manifest, turn)? {
                    return Ok(());
                }
                self.bundles.insert(digest, Bundle::Compiling { manifest, runs: Vec::from([request]) });
                self.submit_compile(digest, wasm, turn)
            }
            Action::StartRead => {
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::Bundle { digest })?;
                self.bundles.insert(digest, Bundle::Loading { describes: Vec::new(), runs: Vec::from([request]) });
                Ok(())
            }
        }
    }

    pub(super) fn bundle_read(
        &mut self,
        digest: Digest,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        enum Parsed {
            Ok { manifest: BundleManifest, wasm: Bytes },
            Invalid(Str),
            Missing,
            Failed,
        }

        let Some(Bundle::Loading { describes, runs }) = self.bundles.remove(&digest) else {
            return Ok(());
        };

        let parsed = match read {
            ArtifactRead::Found { kind_id, payload, .. } if kind_id == KindId::of::<Blob>() => {
                match unpack::<Blob>(turn.read(&payload)) {
                    Ok(Blob(wasm)) => match crate::read_manifest(&wasm) {
                        Ok(manifest) => match turn.put(wasm) {
                            Ok(wasm_blob) => Parsed::Ok { manifest, wasm: wasm_blob },
                            Err(_) => return Err(Fault::new(&Unput)?),
                        },
                        Err(error) => Parsed::Invalid(text!("{error}")),
                    },
                    Err(error) => Parsed::Invalid(text!("the bundle does not read: {error}")),
                }
            }
            ArtifactRead::Found { .. } | ArtifactRead::Missing => Parsed::Missing,
            ArtifactRead::Corrupt | ArtifactRead::Failed => Parsed::Failed,
        };

        for held in describes {
            let described = match &parsed {
                Parsed::Ok { manifest, .. } => turn
                    .put(to_bytes(manifest)?)
                    .map_or(BundleDescribed::Failed, |manifest| BundleDescribed::Found { manifest }),
                Parsed::Invalid(detail) => BundleDescribed::Invalid { detail: detail.clone() },
                Parsed::Missing => BundleDescribed::Missing,
                Parsed::Failed => BundleDescribed::Failed,
            };
            turn.answer(held, &described)?;
        }

        match parsed {
            Parsed::Ok { manifest, wasm } if runs.is_empty() => {
                self.bundles.insert(digest, Bundle::Described { manifest, wasm });
                Ok(())
            }
            Parsed::Ok { manifest, wasm } => {
                let mut need_compile = Vec::new();
                for request in runs {
                    if !self.try_preflight_or_memo(request, &manifest, turn)? {
                        need_compile.push(request);
                    }
                }
                if need_compile.is_empty() {
                    self.bundles.insert(digest, Bundle::Described { manifest, wasm });
                    return Ok(());
                }
                self.bundles.insert(digest, Bundle::Compiling { manifest, runs: need_compile });
                self.submit_compile(digest, wasm, turn)
            }
            Parsed::Invalid(detail) => {
                self.bundles.insert(digest, Bundle::Invalid { detail: detail.clone() });
                for request in runs {
                    self.fault_active(request, FaultReason::BundleInvalid, detail.clone(), turn)?;
                }
                Ok(())
            }
            Parsed::Missing => {
                for request in runs {
                    self.fault_active(
                        request,
                        FaultReason::BundleMissing,
                        text!("the journal keeps no such bundle"),
                        turn,
                    )?;
                }
                Ok(())
            }
            Parsed::Failed => {
                for request in runs {
                    self.fault_active(request, FaultReason::Failed, text!("the bundle could not be read"), turn)?;
                }
                Ok(())
            }
        }
    }

    /// Compiles the bundle `wasm`, whose digest is `digest`, on a compiler of its own apart from the steps, which
    /// answers once it has: at once that it did not, on a host that compiles no bundle or when the compiler is refused
    /// its seat (ADR-0072).
    fn submit_compile(&mut self, digest: Digest, wasm: Bytes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(compiler) = &self.compiler else {
            return self.uncompiled(digest, FaultReason::Failed, text!("the host serves no executor"), turn);
        };
        let share = turn.resource(compiler)?.share();
        let kept = turn.keep(share)?;
        let given = turn.give(kept)?;
        let key = self.compilers;
        self.compilers += 1;
        let config = ProgramBundleCompilerConfig { compiler: given };
        let child = match turn.spawn::<ProgramBundleCompiler>(&key, config) {
            Ok(child) => child,
            Err(refused) => {
                let detail = text!("the bundle's compiler was refused: {refused:?}");
                return self.uncompiled(digest, FaultReason::Failed, detail, turn);
            }
        };
        let most_fault_detail_bytes = self.config.most_fault_detail_bytes;
        let compile = CompileProgramBundle { bundle_digest: digest, bundle_wasm: wasm, most_fault_detail_bytes };
        turn.to(child).ask(&compile, &Compiling { digest })?;

        Ok(())
    }

    /// The bundle of `digest` did not compile, for `reason`, as `detail` says: kept so, and each run waiting on it
    /// faulted.
    fn uncompiled(
        &mut self,
        digest: Digest,
        reason: FaultReason,
        detail: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Bundle::Compiling { manifest, runs }) = self.bundles.remove(&digest) else {
            return Ok(());
        };
        let detail = cut(detail, self.config.most_fault_detail_bytes);
        self.bundles.insert(digest, Bundle::Uncompiled { manifest, reason, detail: detail.clone() });
        for request in runs {
            self.fault_active(request, reason, detail.clone(), turn)?;
        }

        Ok(())
    }

    pub(super) fn bundle_compiled(
        &mut self,
        digest: Digest,
        answered: Answered<ProgramBundleCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Bundle::Compiling { manifest, runs }) = self.bundles.remove(&digest) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(ProgramBundleCompiled::Ready { code }) => {
                let code = turn.take(code)?;
                self.bundles.insert(digest, Bundle::Ready { manifest: manifest.clone(), code });
                for request in runs {
                    self.launch_run(request, digest, &manifest, turn)?;
                }
                Ok(())
            }
            Answered::Yes(ProgramBundleCompiled::Fault { reason, detail }) => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                self.bundles.insert(digest, Bundle::Uncompiled { manifest, reason, detail: detail.clone() });
                for request in runs {
                    self.fault_active(request, reason, detail.clone(), turn)?;
                }
                Ok(())
            }
            Answered::No(why) => {
                let text = text!("compiling the bundle did not finish: {why:?}");
                for request in runs {
                    self.fault_active(request, FaultReason::Failed, text.clone(), turn)?;
                }
                Ok(())
            }
        }
    }

    /// Validates `request` against `manifest` and resolves immediate faults or pure memoization hits.
    /// Returns `true` when `request` was already resolved.
    fn try_preflight_or_memo(
        &mut self,
        request: Seq,
        manifest: &BundleManifest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<bool, Fault> {
        let Some(active) = self.active.get(&request) else {
            return Ok(true);
        };
        let requested = active.requested().clone();
        let Some(declared) = manifest.program(&requested.program.name) else {
            self.fault_active(
                request,
                FaultReason::UnknownProgram,
                text!("the bundle declares no such program"),
                turn,
            )?;
            return Ok(true);
        };
        let is_input_key = requested.input.kind_key() == declared.input.kind_key;
        let is_input_id = requested.input.kind_id() == declared.input.kind_id;
        if !(is_input_key && is_input_id) {
            let detail = text!("the input is not a {}", declared.input.name);
            self.fault_active(request, FaultReason::InputType, detail, turn)?;
            return Ok(true);
        }
        if let (Mode::Pure, Some((of, result))) = (declared.mode, self.memo.get(&requested.program, requested.input)) {
            self.commit_memoized(request, &requested, result, of, turn)?;
            return Ok(true);
        }

        Ok(false)
    }

    fn launch_run(
        &mut self,
        request: Seq,
        digest: Digest,
        manifest: &BundleManifest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.try_preflight_or_memo(request, manifest, turn)? {
            return Ok(());
        }
        let Some(active) = self.active.get(&request) else {
            return Ok(());
        };
        let requested = active.requested().clone();
        let Some(declared) = manifest.program(&requested.program.name) else {
            return Ok(());
        };
        let declared = Declares {
            kind_key: declared.result.kind_key,
            kind_id: declared.result.kind_id,
            mode: declared.mode,
            effects: declared.effects.clone(),
        };
        let Some(Bundle::Ready { code, .. }) = self.bundles.get(&digest) else {
            return Ok(());
        };
        let cloned = turn.resource(code)?.clone();
        let kept = turn.keep(cloned)?;
        let given = turn.give(kept)?;
        let config = RunConfig {
            request,
            requested: requested.clone(),
            declared,
            limits: RunLimits {
                fuel_per_run: self.config.fuel_per_run,
                memory_limit_bytes: self.config.memory_limit_bytes,
                most_fault_detail_bytes: self.config.most_fault_detail_bytes,
            },
            bundle: given,
            capabilities: self.capabilities.clone(),
        };
        let key = request.value();
        match turn.spawn::<ProgramRun>(&key, config) {
            Ok(child) => {
                turn.watch(child);
                self.active.insert(request, ActiveRun::Spawned { requested, child });
                Ok(())
            }
            Err(refused) => {
                let detail = text!("the program run actor could not spawn: {refused:?}");
                self.fault_active(request, FaultReason::Failed, detail, turn)
            }
        }
    }

    fn commit_memoized(
        &mut self,
        request: Seq,
        requested: &Requested,
        result: ErasedRef,
        of: Seq,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let memoized = Memoized { program: requested.program, input: requested.input, result, of };
        let mut batch = Batch::new();
        batch.event(&memoized, Cause::Entry(request))?;
        let batch = pack(&batch, turn)?;
        self.active.insert(request, ActiveRun::Committing { requested: requested.clone() });
        self.lane.push(batch, Commit::Terminal { request, outcome: Outcome::Memoized { result, of } });

        Ok(())
    }

    pub(super) fn fault_active(
        &mut self,
        request: Seq,
        reason: FaultReason,
        detail: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(active) = self.active.get(&request) else {
            return Ok(());
        };
        let requested = active.requested().clone();
        let detail = cut(detail, self.config.most_fault_detail_bytes);
        let detail_utf8 = put_detail(&detail, turn)?;
        let fault = crate::Fault { program: requested.program, input: requested.input, reason, detail };
        let mut batch = Batch::new();
        batch.event(&fault, Cause::Entry(request))?;
        let batch = pack(&batch, turn)?;
        self.active.insert(request, ActiveRun::Committing { requested });
        self.lane.push(batch, Commit::Terminal { request, outcome: Outcome::Fault { reason, detail: detail_utf8 } });

        Ok(())
    }
}
