//! The root's deployments: the set each move of its head points at, the bundles it names and what they declare, each
//! view's runner told what to run, each reactor's versions, and what the runners say back (ADR-0065, §6).

use super::{
    Bundle, Commit, Compiled, ConfigArtifact, Cutover, Deployed, Deploying, Deployment, Fetching, Form, Reactors,
    ReactorsDeclared, Serving, Step, Trouble, Unput, Version, ViewSlot, ViewsDeclared, Waiter, Warm,
};
use crate::host::executor::ViewCompiler;
use crate::host::mail::{
    Advance, Deploy, ReactorBundleDescribed, Retire, ViewBundleDescribed, ViewFaulted, ViewSwapped,
};
use crate::host::runner::{ViewRunner, ViewRunnerConfig};
use crate::host::unpack;
use crate::host::{cut, put_text};
use crate::{
    ReactorAdvanced, ReactorFault, ReactorFaultReason, ReactorName, ReactorRef, ReactorSet, Subscription, ViewFault,
    ViewFaultReason, ViewName, ViewRef, read_reactor_manifest, read_view_manifest,
};
use aethereal_actor::{Bytes, Fault, Given, Level, Spawn, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Batch, Blob, Cause, ErasedRef, Journal, KindSchema, ReadArtifact, Seq};
use aethereal_data::{Digest, Kind, KindId, KindKey, Str, text, to_bytes};
use alloc::boxed::Box;
use alloc::collections::btree_map::Entry as MapEntry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::mem;

/// What a read of a bundle came to, for what waited on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resolved {
    /// It is known, in `bundles`.
    Known,
    Trouble(Trouble),
}

impl Reactors {
    /// Hands `waiter` what the bundle `digest` names is, reading its blob unless it is known or being read.
    pub(super) fn want_bundle(
        &mut self,
        digest: Digest,
        waiter: Waiter,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match self.bundles.get_mut(&digest) {
            Some(Bundle::Loading { waiters }) => {
                waiters.push(waiter);
                Ok(())
            }
            Some(Bundle::Known { .. }) => self.resolve(digest, waiter, Resolved::Known, turn),
            None => {
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::Bundle { digest })?;
                self.bundles.insert(digest, Bundle::Loading { waiters: Vec::from([waiter]) });
                Ok(())
            }
        }
    }

    /// The bundle `digest` names was read: its bytes and what they declare are kept, unless the journal lacked it or
    /// failed, and handed to each that waited on it.
    pub(super) fn bundle_read(
        &mut self,
        digest: Digest,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let resolved = match read {
            ArtifactRead::Found { kind_id, payload, .. } if kind_id == KindId::of::<Blob>() => {
                let known = match unpack::<Blob>(turn.read(&payload)) {
                    Ok(Blob(wasm)) => {
                        let views = match read_view_manifest(&wasm) {
                            Ok(manifest) => ViewsDeclared::Read(manifest),
                            Err(error) => ViewsDeclared::Invalid(text!("{error}")),
                        };
                        let reactors = match read_reactor_manifest(&wasm) {
                            Ok(manifest) => ReactorsDeclared::Read(manifest),
                            Err(error) => ReactorsDeclared::Invalid(text!("{error}")),
                        };
                        turn.put(wasm).ok().map(|wasm| Bundle::Known { wasm, views, reactors })
                    }
                    Err(error) => {
                        let detail = text!("the bundle does not read: {error}");
                        let views = ViewsDeclared::Invalid(detail.clone());
                        let reactors = ReactorsDeclared::Invalid(detail);
                        turn.put(Vec::new()).ok().map(|wasm| Bundle::Known { wasm, views, reactors })
                    }
                };
                known.ok_or(Trouble::Failed)
            }
            // An artifact of another kind is no bundle, whatever its bytes.
            ArtifactRead::Found { .. } | ArtifactRead::Missing => Err(Trouble::Missing),
            ArtifactRead::Corrupt | ArtifactRead::Failed => Err(Trouble::Failed),
        };
        let (resolved, waiters) = match resolved {
            Ok(known) => (Resolved::Known, self.bundles.insert(digest, known)),
            Err(trouble) => (Resolved::Trouble(trouble), self.bundles.remove(&digest)),
        };
        let Some(Bundle::Loading { waiters }) = waiters else {
            return Ok(());
        };
        for waiter in waiters {
            self.resolve(digest, waiter, resolved, turn)?;
        }

        Ok(())
    }

    /// Hands `waiter` what the bundle `digest` names is.
    fn resolve(
        &mut self,
        digest: Digest,
        waiter: Waiter,
        resolved: Resolved,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match waiter {
            Waiter::Deploy => {
                if let (
                    Step::Deploying { stage: Deploying::Bundles { troubles, .. }, .. },
                    Resolved::Trouble(trouble),
                ) = (&mut self.step, resolved)
                {
                    troubles.insert(digest, trouble);
                }
                self.deploy_when_read(turn)
            }
            Waiter::DescribeViews(held) => {
                let described = match (self.bundles.get(&digest), resolved) {
                    (Some(Bundle::Known { views: ViewsDeclared::Read(manifest), .. }), _) => turn
                        .put(to_bytes(manifest)?)
                        .map_or(ViewBundleDescribed::Failed, |manifest| ViewBundleDescribed::Found { manifest }),
                    (Some(Bundle::Known { views: ViewsDeclared::Invalid(detail), .. }), _) => put_text(detail, turn)
                        .map_or(ViewBundleDescribed::Failed, |detail| ViewBundleDescribed::Invalid { detail }),
                    (_, Resolved::Trouble(Trouble::Missing)) => ViewBundleDescribed::Missing,
                    _ => ViewBundleDescribed::Failed,
                };
                turn.answer(held, &described)?;
                Ok(())
            }
            Waiter::DescribeReactors(held) => {
                let described = match (self.bundles.get(&digest), resolved) {
                    (Some(Bundle::Known { reactors: ReactorsDeclared::Read(manifest), .. }), _) => turn
                        .put(to_bytes(manifest)?)
                        .map_or(ReactorBundleDescribed::Failed, |manifest| ReactorBundleDescribed::Found { manifest }),
                    (Some(Bundle::Known { reactors: ReactorsDeclared::Invalid(detail), .. }), _) => {
                        put_text(detail, turn)
                            .map_or(ReactorBundleDescribed::Failed, |detail| ReactorBundleDescribed::Invalid { detail })
                    }
                    (_, Resolved::Trouble(Trouble::Missing)) => ReactorBundleDescribed::Missing,
                    _ => ReactorBundleDescribed::Failed,
                };
                turn.answer(held, &described)?;
                Ok(())
            }
        }
    }

    /// The set the entry at `seq` deployed was read: each bundle it names is read, and the deployment made once all
    /// are. A set that could not be read deploys nothing, the deployment before it standing.
    pub(super) fn set_read(&mut self, seq: Seq, read: ArtifactRead, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Step::Deploying { seq: deploying, stage: Deploying::Set { reference } } = self.step else {
            return Ok(());
        };
        if deploying != seq {
            return Ok(());
        }
        let set = match read {
            ArtifactRead::Found { kind_key, kind_id, payload }
                if kind_key == ReactorSet::KEY && kind_id == KindId::of::<ReactorSet>() =>
            {
                aethereal_bloomery_program::decode::<ReactorSet>(turn.read(&payload)).ok()
            }
            _ => None,
        };
        let Some(set) = set else {
            turn.log(Level::Error, format_args!("the deployment at entry {} could not be read", seq.value()));
            self.barrier = seq;
            self.step = Step::Idle;
            return Ok(());
        };
        if let Some(reference) = reference {
            self.current_set = Some(reference);
        }

        let digests: BTreeSet<Digest> = set
            .views
            .values()
            .map(|view| view.bundle.digest())
            .chain(set.reactors.values().map(|reactor| reactor.bundle.digest()))
            .collect();
        let config_digests: BTreeSet<Digest> =
            set.reactors.values().filter_map(|reactor| reactor.config.map(|config| config.digest())).collect();
        self.step = Step::Deploying {
            seq,
            stage: Deploying::Bundles { set, troubles: BTreeMap::new(), config_troubles: BTreeMap::new() },
        };
        for digest in digests {
            if !matches!(self.bundles.get(&digest), Some(Bundle::Known { .. })) {
                self.want_bundle(digest, Waiter::Deploy, turn)?;
            }
        }
        for digest in config_digests {
            if let MapEntry::Vacant(slot) = self.configs.entry(digest) {
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::Config { digest })?;
                slot.insert(ConfigArtifact::Loading);
            }
        }

        self.deploy_when_read(turn)
    }

    /// The static reactor config artifact `digest` names was read: cached if found, or noted as troubled for the
    /// deployment in flight.
    pub(super) fn config_read(
        &mut self,
        digest: Digest,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let resolved = match read {
            ArtifactRead::Found { kind_key, kind_id, payload } => {
                Ok(ConfigArtifact::Known { kind_key, kind_id, payload })
            }
            ArtifactRead::Missing => Err(Trouble::Missing),
            ArtifactRead::Corrupt | ArtifactRead::Failed => Err(Trouble::Failed),
        };
        match resolved {
            Ok(known) => {
                self.configs.insert(digest, known);
            }
            Err(trouble) => {
                self.configs.remove(&digest);
                if let Step::Deploying { stage: Deploying::Bundles { config_troubles, .. }, .. } = &mut self.step {
                    config_troubles.insert(digest, trouble);
                }
            }
        }

        self.deploy_when_read(turn)
    }

    /// Makes the deployment being read once every bundle and static config artifact its set names is known or could
    /// not be read.
    fn deploy_when_read(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Step::Deploying { stage: Deploying::Bundles { set, troubles, config_troubles }, .. } = &self.step else {
            return Ok(());
        };
        let mut digests =
            set.views.values().map(|view| view.bundle.digest()).chain(set.reactors.values().map(|r| r.bundle.digest()));
        let waiting_bundles = digests.any(|digest| {
            let is_known = matches!(self.bundles.get(&digest), Some(Bundle::Known { .. }));
            let is_troubled = troubles.contains_key(&digest);

            !(is_known || is_troubled)
        });
        let waiting_configs = set.reactors.values().filter_map(|r| r.config.map(|c| c.digest())).any(|digest| {
            let is_known = matches!(self.configs.get(&digest), Some(ConfigArtifact::Known { .. }));
            let is_troubled = config_troubles.contains_key(&digest);

            !(is_known || is_troubled)
        });
        if waiting_bundles || waiting_configs {
            return Ok(());
        }

        let Step::Deploying { seq, stage: Deploying::Bundles { set, troubles, config_troubles } } =
            mem::replace(&mut self.step, Step::Idle)
        else {
            return Ok(());
        };
        self.barrier = seq;

        self.apply(seq, &set, &troubles, &config_troubles, turn)
    }

    /// Makes the deployment `set`, which the entry at `seq` moved the head to: refused whole when a reactor it deploys
    /// reads a view it does not name; otherwise its views first, so a reactor upgraded with a view it reads waits for
    /// that view, then its reactors, and last the views it removes, each let go once no version reacting reads it.
    fn apply(
        &mut self,
        seq: Seq,
        set: &ReactorSet,
        troubles: &BTreeMap<Digest, Trouble>,
        config_troubles: &BTreeMap<Digest, Trouble>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let dangling = self.dangling_reads(set);
        if !dangling.is_empty() {
            return self.refuse(seq, dangling, turn);
        }

        for (name, view) in &set.views {
            // A version retiring that the set names again runs on, deployed once more, with nothing to warm.
            if let Some(slot) = self.views.get_mut(name)
                && slot.active() == Some(*view)
            {
                slot.deployed = Deployment::Active(*view);
                continue;
            }
            match self.view_bundle(view, troubles) {
                Ok((subscribes, wasm)) => self.deploy_view(*name, *view, subscribes, wasm, turn)?,
                Err((reason, detail)) => self.record_view_fault(*name, seq, reason, detail, turn)?,
            }
        }

        for (name, reference) in &set.reactors {
            let loop_budget = set.loop_budgets.get(name).copied().unwrap_or(self.config.most_loop_iterations);
            self.deploy_reactor(seq, *name, *reference, loop_budget, troubles, config_troubles, turn)?;
        }
        self.deployed.retain(|name, _| set.reactors.contains_key(name));

        // The reactors are deployed first, so a view removed is kept only for a version that still reacts: one
        // upgraded at once no longer reads it, and one waiting for a view to swap in still does.
        for (name, slot) in &mut self.views {
            if let Deployment::Active(view) = slot.deployed
                && !set.views.contains_key(name)
            {
                slot.deployed = Deployment::Retiring(view);
            }
        }
        self.retire_unread(turn)?;

        self.prune(turn)
    }

    /// Each reactor `set` deploys whose manifest reads a view `set` does not name, with the views it misses. A reactor
    /// whose bundle cannot be read, or does not declare it, declares no reads, and is deployed broken as before.
    fn dangling_reads(&self, set: &ReactorSet) -> BTreeMap<ReactorName, Vec<ViewName>> {
        set.reactors
            .iter()
            .filter_map(|(name, reference)| {
                let Some(Bundle::Known { reactors: ReactorsDeclared::Read(manifest), .. }) =
                    self.bundles.get(&reference.bundle.digest())
                else {
                    return None;
                };
                let missing: Vec<ViewName> = manifest
                    .reactor(&reference.name)?
                    .reads
                    .iter()
                    .filter(|view| !set.views.contains_key(view))
                    .copied()
                    .collect();

                (!missing.is_empty()).then_some((*name, missing))
            })
            .collect()
    }

    /// Refuses the set the entry at `seq` moved the head to, every view and reactor of the deployment before it
    /// standing as it was: each reactor `dangling` names is recorded as faulted, its views unavailable, with an advance
    /// through `seq`, unless it was recorded before a restart. The advance moves no reactor still reacting past an
    /// entry it has yet to react to: every entry up to `seq` is behind the barrier.
    fn refuse(
        &mut self,
        seq: Seq,
        dangling: BTreeMap<ReactorName, Vec<ViewName>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        for (reactor, missing) in dangling {
            let missing = missing.iter().map(ViewName::as_str).collect::<Vec<_>>().join(", ");
            turn.log(
                Level::Error,
                format_args!(
                    "the deployment at entry {} is refused: the reactor {reactor} reads views it does not deploy: {missing}",
                    seq.value()
                ),
            );
            let detail = text!("the set does not deploy the views the reactor reads: {missing}");
            self.record_broken(seq, reactor, ReactorFaultReason::ViewUnavailable, detail, turn)?;
        }

        // Only the bundles and configs read for the set refused are let go.
        self.prune(turn)
    }

    /// Lets go each view retiring that no reactor's version reacting reads: its runner drops every version, and it
    /// folds again from the log's start if it is deployed again.
    fn retire_unread(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read: BTreeSet<ViewName> =
            self.deployed.values().flat_map(|deployed| deployed.live.reads().iter().copied()).collect();
        for (name, slot) in &mut self.views {
            let is_retiring = slot.is_retiring();
            let is_read = read.contains(name);
            if is_retiring && !is_read {
                turn.to(slot.runner).send(&Retire)?;
                slot.deployed = Deployment::Retired;
                slot.live = Serving::Nothing;
                slot.warm = Warm::Settled;
                // Deployed again, it folds from the log's start: nothing it reached before stands.
                slot.reached = Seq::ZERO;
            }
        }

        Ok(())
    }

    /// What the view `view` subscribes to and its bundle's bytes, or why it cannot run.
    fn view_bundle(
        &self,
        view: &ViewRef,
        troubles: &BTreeMap<Digest, Trouble>,
    ) -> Result<(Vec<Subscription>, Bytes), (ViewFaultReason, Str)> {
        let digest = view.bundle.digest();
        match (self.bundles.get(&digest), troubles.get(&digest)) {
            (Some(Bundle::Known { wasm, views: ViewsDeclared::Read(manifest), .. }), _) => manifest
                .view(&view.name)
                .map(|declared| (declared.subscribes.clone(), wasm.clone()))
                .ok_or_else(|| (ViewFaultReason::UnknownView, text!("the bundle declares no such view"))),
            (Some(Bundle::Known { views: ViewsDeclared::Invalid(detail), .. }), _) => {
                Err((ViewFaultReason::BundleInvalid, detail.clone()))
            }
            (_, Some(Trouble::Missing)) => {
                Err((ViewFaultReason::BundleMissing, text!("the journal keeps no such bundle")))
            }
            _ => Err((ViewFaultReason::Failed, text!("the bundle could not be read"))),
        }
    }

    /// A share of what compiles views' bundles, given for a view's runner to keep: none on a host that compiles none.
    fn view_compiler_share(&self, turn: &mut Turn<'_, Self>) -> Result<Option<Given<ViewCompiler>>, Fault> {
        let Some(compiler) = &self.view_compiler else {
            return Ok(None);
        };
        let share = turn.resource(compiler)?.share();
        let kept = turn.keep(share)?;

        Ok(Some(turn.give(kept)?))
    }

    /// Tells the runner of the view `name` to run `view`, spawning it when the view has none: pinned to serve in place of
    /// none once it has folded up to the barrier, and never past it, so a reaction the replay of a restart runs to an
    /// entry its reactor had not committed sees the view at that entry.
    fn deploy_view(
        &mut self,
        name: ViewName,
        view: ViewRef,
        subscribes: Vec<Subscription>,
        wasm: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !self.views.contains_key(&name) {
            let compiler = self.view_compiler_share(turn)?;
            let config = ViewRunnerConfig { name, view: self.config.view, compiler };
            let runner = match turn.spawn::<ViewRunner>(&name, config) {
                Ok(runner) => runner,
                Err(refused) => {
                    let detail = text!("the view's runner was not spawned: {refused:?}");
                    return self.record_view_fault(name, self.barrier, ViewFaultReason::Failed, detail, turn);
                }
            };
            let slot = ViewSlot {
                runner,
                deployed: Deployment::Retired,
                live: Serving::Nothing,
                warm: Warm::Settled,
                reached: Seq::ZERO,
            };
            self.views.insert(name, slot);
        }
        let Some(slot) = self.views.get_mut(&name) else {
            return Ok(());
        };
        turn.to(slot.runner).send(&Deploy { view, subscribes, wasm, target: self.barrier })?;
        turn.to(slot.runner).send(&Advance { to: self.barrier })?;
        slot.deployed = Deployment::Active(view);
        slot.warm = if slot.live == Serving::View(view) {
            Warm::Settled
        } else {
            Warm::Warming(view)
        };

        Ok(())
    }

    /// Deploys the reactor `name` as `reference`: added, it reacts after `seq`; upgraded, its new version takes over
    /// at once, unless a view either version reads warms, when it waits for that view to swap in.
    #[allow(clippy::too_many_arguments)]
    fn deploy_reactor(
        &mut self,
        seq: Seq,
        name: ReactorName,
        reference: ReactorRef,
        loop_budget: u32,
        troubles: &BTreeMap<Digest, Trouble>,
        config_troubles: &BTreeMap<Digest, Trouble>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let form = match self.reactor_form(&reference, troubles, config_troubles) {
            Ok(form) => form,
            Err((reason, detail)) => {
                self.record_broken(seq, name, reason, detail, turn)?;
                Form::Broken
            }
        };
        let version = Version { reference, loop_budget, form };

        let Some(deployed) = self.deployed.get_mut(&name) else {
            self.deployed.insert(name, Deployed { live: version, cutover: Cutover::Settled, activated: seq });
            return Ok(());
        };
        if deployed.live.reference == reference && deployed.live.loop_budget == loop_budget {
            deployed.cutover = Cutover::Settled;
            return Ok(());
        }
        if let Cutover::Waiting { next, .. } = &deployed.cutover
            && next.reference == reference
            && next.loop_budget == loop_budget
        {
            return Ok(());
        }

        let waits: BTreeSet<ViewName> = deployed
            .live
            .reads()
            .iter()
            .chain(version.reads())
            .filter(|view| self.views.get(view).is_some_and(ViewSlot::is_warming))
            .copied()
            .collect();
        if waits.is_empty() {
            deployed.live = version;
            deployed.cutover = Cutover::Settled;
        } else {
            deployed.cutover = Cutover::Waiting { next: Box::new(version), views: waits };
        }

        Ok(())
    }

    /// The reactor `reference` as its bundle declares it, with its static config validated and attached, or why it
    /// cannot run.
    fn reactor_form(
        &self,
        reference: &ReactorRef,
        troubles: &BTreeMap<Digest, Trouble>,
        config_troubles: &BTreeMap<Digest, Trouble>,
    ) -> Result<Form, (ReactorFaultReason, Str)> {
        let digest = reference.bundle.digest();
        let manifest = match (self.bundles.get(&digest), troubles.get(&digest)) {
            (Some(Bundle::Known { reactors: ReactorsDeclared::Read(manifest), .. }), _) => manifest
                .reactor(&reference.name)
                .cloned()
                .ok_or_else(|| (ReactorFaultReason::UnknownReactor, text!("the bundle declares no such reactor")))?,
            (Some(Bundle::Known { reactors: ReactorsDeclared::Invalid(detail), .. }), _) => {
                return Err((ReactorFaultReason::BundleInvalid, detail.clone()));
            }
            (_, Some(Trouble::Missing)) => {
                return Err((ReactorFaultReason::BundleMissing, text!("the journal keeps no such bundle")));
            }
            _ => return Err((ReactorFaultReason::Failed, text!("the bundle could not be read"))),
        };

        let config = self.resolve_config(manifest.config.as_ref(), reference.config, config_troubles)?;

        Ok(Form::Ready { manifest: Box::new(manifest), config })
    }

    /// Validates and extracts the pre-fetched static config payload for a reactor against its manifest schema.
    fn resolve_config(
        &self,
        expected: Option<&KindSchema>,
        bound: Option<ErasedRef>,
        config_troubles: &BTreeMap<Digest, Trouble>,
    ) -> Result<Option<Bytes>, (ReactorFaultReason, Str)> {
        let Some(expected) = expected else {
            if bound.is_some() {
                return Err((
                    ReactorFaultReason::ConfigInvalid,
                    text!("the reactor declares no config, but a config artifact was bound"),
                ));
            }
            return Ok(None);
        };
        let Some(config_ref) = bound else {
            return Err((
                ReactorFaultReason::ConfigMissing,
                text!("the reactor requires a {} config artifact, but none was bound", expected.name),
            ));
        };
        if !matches_schema(config_ref.kind_key(), config_ref.kind_id(), expected) {
            return Err((
                ReactorFaultReason::ConfigInvalid,
                text!("the bound config artifact is not a {}", expected.name),
            ));
        }

        let digest = config_ref.digest();
        if let Some(ConfigArtifact::Known { kind_key, kind_id, payload }) = self.configs.get(&digest) {
            if !matches_schema(*kind_key, *kind_id, expected) {
                return Err((
                    ReactorFaultReason::ConfigInvalid,
                    text!("the config artifact in the journal is not a {}", expected.name),
                ));
            }
            return Ok(Some(payload.clone()));
        }
        if matches!(config_troubles.get(&digest), Some(Trouble::Missing)) {
            return Err((ReactorFaultReason::ConfigMissing, text!("the journal keeps no such config artifact")));
        }
        Err((ReactorFaultReason::Failed, text!("the config artifact could not be read")))
    }

    /// Keeps only the bundles and static config artifacts a view running (retiring too) or a reactor deployed runs
    /// from, and those being read or compiling, releasing any pruned compiled reactor bundle handles.
    fn prune(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let views = self.views.values().filter_map(ViewSlot::active).map(|view| view.bundle.digest());
        let reactors = self.deployed.values().flat_map(|deployed| {
            let next = match &deployed.cutover {
                Cutover::Waiting { next, .. } => Some(next.reference.bundle.digest()),
                Cutover::Settled => None,
            };
            [Some(deployed.live.reference.bundle.digest()), next].into_iter().flatten()
        });
        let kept: BTreeSet<Digest> = views.chain(reactors).collect();
        self.bundles.retain(|digest, bundle| matches!(bundle, Bundle::Loading { .. }) || kept.contains(digest));
        let kept_configs: BTreeSet<Digest> = self
            .deployed
            .values()
            .flat_map(|deployed| {
                let next = match &deployed.cutover {
                    Cutover::Waiting { next, .. } => next.reference.config.map(|c| c.digest()),
                    Cutover::Settled => None,
                };
                [deployed.live.reference.config.map(|c| c.digest()), next].into_iter().flatten()
            })
            .collect();
        self.configs
            .retain(|digest, artifact| matches!(artifact, ConfigArtifact::Loading) || kept_configs.contains(digest));
        let drop_digests: Vec<Digest> = self
            .compiled
            .iter()
            .filter_map(|(&digest, compiled)| match compiled {
                Compiled::Ready(_) if !kept.contains(&digest) => Some(digest),
                Compiled::Compiling { .. } | Compiled::Ready(_) => None,
            })
            .collect();
        for digest in drop_digests {
            if let Some(Compiled::Ready(code)) = self.compiled.remove(&digest) {
                let _ = turn.give(code)?;
            }
        }

        Ok(())
    }

    /// A runner swapped in a new version: it serves, and each reactor that waited on it alone takes over in its new
    /// version, at the same entry. A view retiring that only the old versions read is let go then, with the bundles
    /// they ran from.
    pub(super) fn swapped(
        &mut self,
        ViewSwapped { name, view, seq }: ViewSwapped,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(slot) = self.views.get_mut(&name) else {
            return Ok(());
        };
        slot.live = Serving::View(view);
        slot.reached = slot.reached.max(seq);
        let settles =
            matches!(slot.warm, Warm::Warming(warm) | Warm::Warmed(warm) | Warm::Swapping(warm) if warm == view);
        if settles {
            slot.warm = Warm::Settled;
        }

        let mut changed_over = false;
        for deployed in self.deployed.values_mut() {
            let Cutover::Waiting { views, .. } = &mut deployed.cutover else {
                continue;
            };
            views.remove(&name);
            if !views.is_empty() {
                continue;
            }
            let Cutover::Waiting { next, .. } = mem::replace(&mut deployed.cutover, Cutover::Settled) else {
                continue;
            };
            deployed.live = *next;
            changed_over = true;
        }

        let is_retiring = self.views.values().any(ViewSlot::is_retiring);
        if changed_over && is_retiring {
            self.retire_unread(turn)?;
            self.prune(turn)?;
        }

        Ok(())
    }

    /// A runner's version failed: the fault is recorded, and when it was warming, each reactor that waited on it keeps
    /// its old version, paired with the view's that still serves, and with any view retiring that it reads.
    pub(super) fn view_failed(&mut self, faulted: &ViewFaulted, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let detail = Str::copy_str(turn.read_utf8(&faulted.detail));
        self.record_view_fault(faulted.name, faulted.entry, faulted.reason, detail, turn)?;

        let Some(slot) = self.views.get_mut(&faulted.name) else {
            return Ok(());
        };
        // A version serving that failed serves nothing: deployed again, it warms as any new version does.
        if slot.live == Serving::View(faulted.view) {
            slot.live = Serving::Nothing;
            return self.abandon_queries(faulted.name, turn);
        }
        let was_warming = matches!(slot.warm, Warm::Warming(warm) | Warm::Warmed(warm) | Warm::Swapping(warm) if warm == faulted.view);
        if !was_warming {
            return Ok(());
        }
        slot.warm = Warm::Settled;
        for deployed in self.deployed.values_mut() {
            if let Cutover::Waiting { views, .. } = &deployed.cutover
                && views.contains(&faulted.name)
            {
                deployed.cutover = Cutover::Settled;
            }
        }

        Ok(())
    }

    /// Records that the view `view` failed at `entry`.
    fn record_view_fault(
        &mut self,
        view: ViewName,
        entry: Seq,
        reason: ViewFaultReason,
        detail: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let detail = self.cut(detail);
        let mut batch = Batch::new();
        // A fault is caused by the entry it failed at, and a view that failed opening by none.
        let cause = if entry == Seq::ZERO {
            Cause::Seed
        } else {
            Cause::Entry(entry)
        };
        batch.event(&ViewFault { view, entry, reason, detail }, cause)?;
        self.record(&batch, turn)
    }

    /// Records that the reactor `reactor` deployed at `seq` cannot run, with an advance through `seq`, unless it was
    /// recorded before a restart.
    fn record_broken(
        &mut self,
        seq: Seq,
        reactor: ReactorName,
        reason: ReactorFaultReason,
        detail: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.cursors.get(&reactor).is_some_and(|through| through >= seq) {
            return Ok(());
        }
        let detail = self.cut(detail);
        let mut batch = Batch::new();
        batch.event(&ReactorFault { reactor, entry: seq, reason, detail }, Cause::Entry(seq))?;
        batch.event(&ReactorAdvanced { reactor, through: seq }, Cause::Entry(seq))?;
        self.record(&batch, turn)
    }

    /// Queues `batch` for the lane, as a record of the root's own.
    fn record(&mut self, batch: &Batch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(batch) = turn.put(to_bytes(batch)?) else {
            return Err(Fault::new(&Unput)?);
        };
        self.lane.push(batch, Commit::Record);

        Ok(())
    }

    /// `detail`, cut to `most_fault_detail_bytes` on a character's boundary.
    pub(super) fn cut(&self, detail: Str) -> Str {
        cut(detail, usize::try_from(self.config.most_fault_detail_bytes).unwrap_or(usize::MAX))
    }
}

/// Whether an artifact's `kind_key` and `kind_id` match `expected`.
fn matches_schema(kind_key: KindKey, kind_id: KindId, expected: &KindSchema) -> bool {
    kind_key == expected.kind_key && kind_id == expected.kind_id
}
