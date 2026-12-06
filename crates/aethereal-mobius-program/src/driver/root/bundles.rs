//! Bundle loading, one-time compilation caching, admission dispatch, and [`ProgramRun`] spawning for [`Driver`].

use super::{
    ActiveRun, Bundle, Commit, Declares, Driver, Fetching, Outcome, Phase, ProgramRun, RunConfig, RunLimits, Unput,
    pack,
};
use crate::driver::jobs::{CompileProgramBundle, Compiling, ProgramBundleCompiled};
use crate::driver::mail::BundleDescribed;
use crate::{BundleManifest, FaultReason, Memoized, Mode, Requested, unpack};
use aethereal_actor::{Answered, Bytes, Fault, Held, Spawn, Turn, path};
use aethereal_data::{Digest, KindId, Str, to_bytes};
use aethereal_mobius_journal::{ArtifactRead, Batch, Blob, Cause, ErasedRef, Journal, ReadArtifact, Seq};
use alloc::format;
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
            Action::Invalid(detail) => self.fault_active(request, FaultReason::BundleInvalid, &detail, turn),
            Action::Uncompiled(reason, detail) => self.fault_active(request, reason, &detail, turn),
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
                        Err(error) => Parsed::Invalid(Str::from_owned(format!("{error}"))),
                    },
                    Err(error) => Parsed::Invalid(Str::from_owned(format!("the bundle does not read: {error}"))),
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
                    self.fault_active(request, FaultReason::BundleInvalid, &detail, turn)?;
                }
                Ok(())
            }
            Parsed::Missing => {
                for request in runs {
                    self.fault_active(request, FaultReason::BundleMissing, "the journal keeps no such bundle", turn)?;
                }
                Ok(())
            }
            Parsed::Failed => {
                for request in runs {
                    self.fault_active(request, FaultReason::Failed, "the bundle could not be read", turn)?;
                }
                Ok(())
            }
        }
    }

    fn submit_compile(&self, digest: Digest, wasm: Bytes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most_fault_detail_bytes = self.config.most_fault_detail_bytes;
        turn.run(
            &CompileProgramBundle { bundle_digest: digest, bundle_wasm: wasm, most_fault_detail_bytes },
            &Compiling { digest },
        )?;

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
                let text = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                let stored = Str::from_owned(text.clone());
                self.bundles.insert(digest, Bundle::Uncompiled { manifest, reason, detail: stored });
                for request in runs {
                    self.fault_active(request, reason, &text, turn)?;
                }
                Ok(())
            }
            Answered::No(why) => {
                let text = format!("compiling the bundle did not finish: {why:?}");
                for request in runs {
                    self.fault_active(request, FaultReason::Failed, &text, turn)?;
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
            self.fault_active(request, FaultReason::UnknownProgram, "the bundle declares no such program", turn)?;
            return Ok(true);
        };
        let is_input_key = requested.input.kind_key() == declared.input.kind_key;
        let is_input_id = requested.input.kind_id() == declared.input.kind_id;
        if !(is_input_key && is_input_id) {
            let detail = format!("the input is not a {}", declared.input.name);
            self.fault_active(request, FaultReason::InputType, &detail, turn)?;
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
                let detail = format!("the program run actor could not spawn: {refused:?}");
                self.fault_active(request, FaultReason::Failed, &detail, turn)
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
        self.commits.push_back(Commit::Terminal { request, batch, outcome: Outcome::Memoized { result, of } });

        Ok(())
    }

    pub(super) fn fault_active(
        &mut self,
        request: Seq,
        reason: FaultReason,
        detail: &str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(active) = self.active.get(&request) else {
            return Ok(());
        };
        let requested = active.requested().clone();
        let limit = usize::try_from(self.config.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let detail = &detail[..detail.floor_char_boundary(limit)];
        let fault =
            crate::Fault { program: requested.program, input: requested.input, reason, detail: String::from(detail) };
        let mut batch = Batch::new();
        batch.event(&fault, Cause::Entry(request))?;
        let batch = pack(&batch, turn)?;
        let Ok(detail_utf8) = turn.put_utf8_owned(String::from(detail)) else {
            return Err(Fault::new(&Unput)?);
        };
        self.active.insert(request, ActiveRun::Committing { requested });
        self.commits.push_back(Commit::Terminal {
            request,
            batch,
            outcome: Outcome::Fault { reason, detail: detail_utf8 },
        });

        Ok(())
    }
}
