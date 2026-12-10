//! A version's way through its runner: one-time compiling on a compiler of its own, paged reads of the log folded
//! inline on the runner's worker thread (reading cited artifacts from the journal), and inline query answering
//! (ADR-0065, §6, ADR-0072).

use super::{
    CompilingView, FetchingView, LoadingViewSnapshot, Order, PagingView, Read, Role, SavingSnapshot,
    SavingViewSnapshot, Slot, SnapshotStoreState, SnapshotSupport, Stage, Told, Version, ViewRunner, Waiting,
};
use crate::host::compiler::{CompileViewBundle, ViewBundleCompiled, ViewBundleCompiler, ViewBundleCompilerConfig};
use crate::host::executor::{LiveFold, LiveQuery, LiveSnapshot, OpenedView, ViewBundleCode, ViewInstance, ViewLimits};
use crate::host::mail::{Deploy, ViewQueried};
use crate::host::settings::ViewSnapshots;
use crate::host::snapshot::{
    LoadViewSnapshot, SaveViewSnapshot, ViewSnapshotLoaded, ViewSnapshotSaved, entry_fingerprint,
};
use crate::host::{cut, put_text, unpack};
use crate::{ViewFaultReason, ViewFoldResume, ViewQueryReply, matches_subscriptions};
use aethereal_actor::{Answered, Bytes, Fault, Handle, Level, Spawn, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, EntriesRead, Entry, Journal, ReadArtifact, ReadEntries, Seq};
use aethereal_data::{Digest, Str, text};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

/// Maximum concurrent `Journal::ReadArtifact` asks a single view keeps in flight during one fold read round.
const MOST_INFLIGHT_READS: u32 = 64;

impl ViewRunner {
    /// The root deployed `deploy`: nothing when it is the version warming; the version warming let go when it is the
    /// one serving, which was rolled back to; and otherwise opened to warm, in place of any warming. The target moves
    /// on to the deployment's pin, which a version warming with none serving folds up to before it serves.
    pub(super) fn deployed(&mut self, deploy: Deploy, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.target = self.target.max(deploy.target);

        if let Slot::Held(warming) = &self.warming
            && warming.view == deploy.view
        {
            return Ok(());
        }

        self.release(Role::Warming, turn)?;
        self.swap = Order::Unordered;

        if let Slot::Held(live) = &self.live
            && live.view == deploy.view
            && !matches!(live.stage, Stage::Faulted)
        {
            return Ok(());
        }

        let generation = self.next;
        self.next += 1;
        let digest = deploy.view.bundle.digest();
        self.warming = Slot::Held(Box::new(Version {
            view: deploy.view,
            subscribes: deploy.subscribes,
            generation,
            at: Seq::ZERO,
            initial_target: self.target,
            stage: Stage::Compiling,
            warmed: Told::No,
            snapshot_at: Seq::ZERO,
            snapshot_support: SnapshotSupport::Unknown,
            saving_snapshot: SavingSnapshot::Idle,
        }));

        self.compile(generation, digest, deploy.wasm, turn)
    }

    /// Compiles the bundle `wasm`, whose digest is `digest`, of the version `generation` warming, on a compiler of its
    /// own apart from the steps, which answers once it has: the version fails at once on a host that compiles no view
    /// bundle, or when the compiler is refused its seat (ADR-0072).
    fn compile(
        &mut self,
        generation: u64,
        digest: Digest,
        wasm: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(compiler) = &self.compiler else {
            let detail = text!("the host serves no view executor");
            return self.fault(Role::Warming, ViewFaultReason::Failed, Seq::ZERO, detail, turn);
        };
        let share = turn.resource(compiler)?.share();
        let kept = turn.keep(share)?;
        let given = turn.give(kept)?;
        let key = self.compilers;
        self.compilers += 1;
        let config = ViewBundleCompilerConfig { compiler: given };
        let child = match turn.spawn::<ViewBundleCompiler>(&key, config) {
            Ok(child) => child,
            Err(refused) => {
                let detail = text!("the view bundle's compiler was refused: {refused:?}");
                return self.fault(Role::Warming, ViewFaultReason::Failed, Seq::ZERO, detail, turn);
            }
        };
        let most_fault_detail_bytes = self.view.most_fault_detail_bytes;
        let compile = CompileViewBundle { bundle_digest: digest, bundle_wasm: wasm, most_fault_detail_bytes };
        turn.to(child).ask(&compile, &CompilingView { generation })?;

        Ok(())
    }

    /// Runs the work the version `role` names is free for, once it is idle: for the serving version, answers any
    /// waiting queries inline first, then pages the next batch of the log if behind its reach.
    pub(super) fn work(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if role == Role::Live && !self.queries.is_empty() {
            self.drain_queries(turn)?;
        }

        let target = self.reach();
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Idle { .. } = version.stage else {
            return Ok(());
        };
        if version.at >= target {
            return Ok(());
        }

        self.page(role, turn)
    }

    /// Answers every queued query directly in place against the idle serving instance. A query that halts the module
    /// drops the instance, answers that query and all remaining queued queries `Faulted`, and fails the version
    /// immediately.
    fn drain_queries(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = usize::try_from(self.view.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let Slot::Held(version) = &mut self.live else {
            return Ok(());
        };
        let Stage::Idle { .. } = version.stage else {
            return Ok(());
        };
        let at = version.at;
        let Stage::Idle { mut instance } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        while let Some(Waiting { held, query }) = self.queries.pop_front() {
            let query_bytes = turn.read(&query).to_vec();
            let reply = turn.open(&mut instance)?.query(&query_bytes);
            match reply {
                LiveQuery::Reply(ViewQueryReply::Answer { kind_key, kind_id, payload }) => {
                    let queried = turn.put(payload).map_or(ViewQueried::Faulted, |payload| ViewQueried::Answer {
                        kind_key,
                        kind_id,
                        payload,
                    });
                    turn.answer(held, &queried)?;
                }
                LiveQuery::Reply(ViewQueryReply::Fault(detail)) => {
                    let kept = cut(detail, most);
                    let queried =
                        put_text(&kept, turn).map_or(ViewQueried::Faulted, |detail| ViewQueried::Fault { detail });
                    turn.answer(held, &queried)?;
                }
                LiveQuery::Fault { reason, detail } => {
                    let _ = turn.give(instance)?;
                    turn.answer(held, &ViewQueried::Faulted)?;
                    return self.fault(Role::Live, reason, at, detail, turn);
                }
            }
        }

        if let Slot::Held(version) = &mut self.live {
            version.stage = Stage::Idle { instance };
        } else {
            let _ = turn.give(instance)?;
        }

        Ok(())
    }

    /// Asks the journal for the next page of the log for the version `role` names, idle, from where it has folded to.
    fn page(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let limit = self.view.catchup_batch_size;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Idle { .. } = version.stage else {
            return Ok(());
        };
        let Stage::Idle { instance } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };
        let since = version.at;
        let generation = version.generation;
        version.stage = Stage::Paging { instance };
        turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit }, &PagingView { generation })?;

        Ok(())
    }

    /// The limits applied when opening a view instance.
    fn view_limits(&self) -> ViewLimits {
        ViewLimits {
            fuel_per_call: self.view.fuel_limit,
            memory_limit_bytes: usize::try_from(self.view.memory_limit_bytes).unwrap_or(usize::MAX),
        }
    }

    /// Opens a fresh view instance at `Seq::ZERO` from `code`, drops `code`, and puts the version into `Stage::Idle`
    /// (or faults it if opening fails).
    fn open_fresh(&mut self, role: Role, code: Handle<ViewBundleCode>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let limits = self.view_limits();
        let opened = turn.resource(&code)?.open(self.name, limits);
        let _ = turn.give(code)?;
        match opened {
            OpenedView::Ready(instance) => {
                let instance = turn.keep(instance)?;
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::Idle { instance };
                } else {
                    let _ = turn.give(instance)?;
                }
                Ok(())
            }
            OpenedView::Fault { reason, detail } => self.fault(role, reason, Seq::ZERO, detail, turn),
        }
    }

    /// The version `generation`'s one-time bundle compilation on its compiler was answered: probes the host
    /// snapshot store when snapshots are enabled and entries exist, or opens the view directly at `Seq::ZERO`.
    pub(super) fn compiled_view(
        &mut self,
        generation: u64,
        answered: Answered<ViewBundleCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(ViewBundleCompiled::Ready { code }) => {
                let code = turn.take(code)?;
                let reach = self.reach();
                let ViewSnapshots::Enabled { most_bytes, .. } = self.view.snapshots else {
                    return self.open_fresh(role, code, turn);
                };
                if self.snapshot_store == SnapshotStoreState::Absent || reach == Seq::ZERO {
                    return self.open_fresh(role, code, turn);
                }
                let Some(view) = self.slot(role).map(|version| version.view) else {
                    let _ = turn.give(code)?;
                    return Ok(());
                };
                let load = LoadViewSnapshot {
                    view,
                    at_most_seq: reach,
                    most_bytes,
                    most_fault_detail_bytes: self.view.most_fault_detail_bytes,
                };
                turn.run(&load, &LoadingViewSnapshot { generation })?;
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::LoadingSnapshot { code };
                } else {
                    let _ = turn.give(code)?;
                }
                Ok(())
            }
            Answered::Yes(ViewBundleCompiled::Fault { reason, detail }) => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                self.fault(role, reason, Seq::ZERO, detail, turn)
            }
            Answered::No(why) => {
                let detail = text!("the view bundle did not compile: {why:?}");
                self.fault(role, ViewFaultReason::Failed, Seq::ZERO, detail, turn)
            }
        }
    }

    /// The snapshot load job for `generation` finished: verifies the snapshot's entry fingerprint against the journal
    /// when found, or falls back cleanly to opening at `Seq::ZERO`.
    pub(super) fn handle_snapshot_loaded(
        &mut self,
        generation: u64,
        answered: Answered<ViewSnapshotLoaded>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let reach = self.reach();
        let name = self.name;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::LoadingSnapshot { .. } = version.stage else {
            return Ok(());
        };
        let Stage::LoadingSnapshot { code } = mem::replace(&mut version.stage, Stage::Compiling) else {
            return Ok(());
        };

        let (at_seq, entry_digest, bytes) = match answered {
            Answered::Yes(ViewSnapshotLoaded::Found { at_seq, entry_digest, bytes }) => {
                self.snapshot_store = SnapshotStoreState::Available;
                (at_seq, entry_digest, bytes)
            }
            Answered::Yes(ViewSnapshotLoaded::NotFound) => {
                self.snapshot_store = SnapshotStoreState::Available;
                return self.open_fresh(role, code, turn);
            }
            Answered::Yes(ViewSnapshotLoaded::NoStore) => {
                self.snapshot_store = SnapshotStoreState::Absent;
                return self.open_fresh(role, code, turn);
            }
            Answered::Yes(ViewSnapshotLoaded::Failed { detail }) => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                turn.log(
                    Level::Warn,
                    format_args!("view {name} snapshot load failed ({detail}); replaying from start"),
                );
                return self.open_fresh(role, code, turn);
            }
            Answered::No(why) => {
                turn.log(
                    Level::Warn,
                    format_args!("view {name} snapshot load unanswered ({why:?}); replaying from start"),
                );
                return self.open_fresh(role, code, turn);
            }
        };

        let Some(since) = at_seq.value().checked_sub(1).map(Seq::new) else {
            return self.open_fresh(role, code, turn);
        };
        if at_seq > reach {
            return self.open_fresh(role, code, turn);
        }

        turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit: 1 }, &PagingView { generation })?;
        if let Some(version) = self.slot(role) {
            version.stage = Stage::VerifyingSnapshot { code, at_seq, entry_digest, bytes };
        } else {
            let _ = turn.give(code)?;
        }

        Ok(())
    }

    /// Whether `generation` is currently awaiting its snapshot verification read from the journal.
    pub(super) fn is_verifying_snapshot(&self, generation: u64) -> bool {
        let Some(role) = self.role(generation) else {
            return false;
        };
        let slot = match role {
            Role::Live => &self.live,
            Role::Warming => &self.warming,
        };
        matches!(slot, Slot::Held(version) if matches!(version.stage, Stage::VerifyingSnapshot { .. }))
    }

    /// The journal read verifying a loaded snapshot's entry at `at_seq` returned: restores the view into a freshly
    /// opened instance if the entry fingerprint matches and `restore` succeeds, otherwise drops any tainted instance
    /// and opens a clean instance at `Seq::ZERO`.
    pub(super) fn handle_snapshot_verified(
        &mut self,
        generation: u64,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let reach = self.reach();
        let name = self.name;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::VerifyingSnapshot { .. } = version.stage else {
            return Ok(());
        };
        let Stage::VerifyingSnapshot { code, at_seq, entry_digest, bytes } =
            mem::replace(&mut version.stage, Stage::Compiling)
        else {
            return Ok(());
        };

        let verified = match answered {
            Answered::Yes(EntriesRead::Read { entries, .. }) => unpack::<Vec<Entry>>(turn.read(&entries))
                .ok()
                .and_then(|list| list.into_iter().next())
                .is_some_and(|entry| entry.seq == at_seq && entry_fingerprint(&entry) == Some(entry_digest)),
            Answered::Yes(EntriesRead::Failed) | Answered::No(_) => false,
        };
        if !verified || at_seq > reach {
            turn.log(
                Level::Warn,
                format_args!(
                    "view {name} snapshot at seq {} did not match journal entry; replaying from start",
                    at_seq.value()
                ),
            );
            return self.open_fresh(role, code, turn);
        }

        let limits = self.view_limits();
        let opened = turn.resource(&code)?.open(name, limits);
        let mut instance = match opened {
            OpenedView::Ready(instance) => instance,
            OpenedView::Fault { reason, detail } => {
                let _ = turn.give(code)?;
                return self.fault(role, reason, Seq::ZERO, detail, turn);
            }
        };
        let restore_result = instance.restore(turn.read(&bytes));
        if let Err(error) = restore_result {
            drop(instance);
            turn.log(
                Level::Warn,
                format_args!(
                    "view {name} snapshot restore failed at seq {} ({}); replaying from start",
                    at_seq.value(),
                    error.detail()
                ),
            );
            return self.open_fresh(role, code, turn);
        }

        let _ = turn.give(code)?;
        let instance = turn.keep(instance)?;
        if let Some(version) = self.slot(role) {
            version.at = at_seq;
            version.snapshot_at = at_seq;
            version.snapshot_support = SnapshotSupport::Supported;
            version.stage = Stage::Idle { instance };
        } else {
            let _ = turn.give(instance)?;
        }

        Ok(())
    }

    /// The background snapshot save job for `generation` finished.
    pub(super) fn handle_snapshot_saved(
        &mut self,
        generation: u64,
        answered: Answered<ViewSnapshotSaved>,
        turn: &mut Turn<'_, Self>,
    ) {
        if let Some(role) = self.role(generation)
            && let Some(version) = self.slot(role)
        {
            version.saving_snapshot = SavingSnapshot::Idle;
        }
        let name = self.name;
        match answered {
            Answered::Yes(ViewSnapshotSaved::Saved) => {
                self.snapshot_store = SnapshotStoreState::Available;
            }
            Answered::Yes(ViewSnapshotSaved::NoStore) => {
                self.snapshot_store = SnapshotStoreState::Absent;
            }
            Answered::Yes(ViewSnapshotSaved::Failed { detail }) => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                turn.log(Level::Warn, format_args!("view {name} snapshot save failed: {detail}"));
            }
            Answered::No(why) => {
                turn.log(Level::Warn, format_args!("view {name} snapshot save unanswered: {why:?}"));
            }
        }
    }

    /// A page of the log was read for the version `generation`: the entries up to its reach of the kinds it subscribes
    /// to are folded directly in place on this worker thread.
    pub(super) fn page_read(
        &mut self,
        generation: u64,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let target = self.reach();
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let page = match answered {
            Answered::Yes(EntriesRead::Read { entries, .. }) => {
                unpack::<Vec<Entry>>(turn.read(&entries)).map_err(|_| text!("the log page could not be decoded"))
            }
            Answered::Yes(EntriesRead::Failed) => Err(text!("the log could not be read")),
            Answered::No(why) => Err(text!("the log could not be read: {why:?}")),
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Paging { .. } = version.stage else {
            return Ok(());
        };
        let page = match page {
            Ok(page) => page,
            Err(detail) => {
                let at = version.at;
                return self.fault(role, ViewFaultReason::Failed, at, detail, turn);
            }
        };

        let within: Vec<Entry> = page.into_iter().filter(|entry| entry.seq <= target).collect();
        let Some((through, through_digest)) = within.last().map(|entry| (entry.seq, entry_fingerprint(entry))) else {
            let at = version.at;
            return self.fault(
                role,
                ViewFaultReason::Failed,
                at,
                text!("the log ends before the entry it was told to reach"),
                turn,
            );
        };
        let Stage::Paging { mut instance } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        // Entries of kinds the view does not fold never cross into its module.
        let matching: Vec<Entry> =
            within.into_iter().filter(|entry| matches_subscriptions(entry, &version.subscribes)).collect();
        if matching.is_empty() {
            return self.finish_fold(role, instance, through, through_digest, turn);
        }

        let folded = turn.open(&mut instance)?.fold_batch(matching);
        self.apply_fold(role, instance, through, through_digest, folded, turn)
    }

    /// Advances `role` to `through`, optionally captures a periodic snapshot in the background, and returns the
    /// instance to `Stage::Idle`.
    fn finish_fold(
        &mut self,
        role: Role,
        mut instance: Handle<ViewInstance>,
        through: Seq,
        through_digest: Option<Digest>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let snapshots = self.view.snapshots;
        let store_absent = self.snapshot_store == SnapshotStoreState::Absent;
        let most_detail = self.view.most_fault_detail_bytes;
        let name = self.name;

        let Some(version) = self.slot(role) else {
            let _ = turn.give(instance)?;
            return Ok(());
        };
        version.at = through;

        let ViewSnapshots::Enabled { every_entries, most_bytes } = snapshots else {
            version.stage = Stage::Idle { instance };
            return Ok(());
        };
        let should_capture = !store_absent
            && version.snapshot_support != SnapshotSupport::Unavailable
            && version.saving_snapshot == SavingSnapshot::Idle
            && through.value().saturating_sub(version.snapshot_at.value()) >= u64::from(every_entries);
        let Some(entry_digest) = through_digest.filter(|_| should_capture) else {
            version.stage = Stage::Idle { instance };
            return Ok(());
        };

        let view = version.view;
        let generation = version.generation;
        match turn.open(&mut instance)?.snapshot() {
            LiveSnapshot::Snapshot(bytes) => {
                if let Some(version) = self.slot(role) {
                    version.snapshot_support = SnapshotSupport::Supported;
                    version.snapshot_at = through;
                }
                let within_limit = u64::try_from(bytes.len()).is_ok_and(|len| len <= most_bytes);
                if within_limit {
                    match turn.put(bytes) {
                        Ok(payload) => {
                            let save = SaveViewSnapshot {
                                view,
                                at_seq: through,
                                entry_digest,
                                bytes: payload,
                                most_fault_detail_bytes: most_detail,
                            };
                            turn.run(&save, &SavingViewSnapshot { generation })?;
                            if let Some(version) = self.slot(role) {
                                version.saving_snapshot = SavingSnapshot::InFlight;
                            }
                        }
                        Err(why) => {
                            turn.log(
                                Level::Warn,
                                format_args!("view {name} snapshot could not be buffered ({why:?}); skipped"),
                            );
                        }
                    }
                } else {
                    turn.log(
                        Level::Warn,
                        format_args!(
                            "view {name} snapshot at seq {} ({} bytes) exceeded most_view_snapshot_bytes ({most_bytes}); skipped",
                            through.value(),
                            bytes.len()
                        ),
                    );
                }
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::Idle { instance };
                } else {
                    let _ = turn.give(instance)?;
                }
                Ok(())
            }
            LiveSnapshot::Unavailable => {
                if let Some(version) = self.slot(role) {
                    version.snapshot_support = SnapshotSupport::Unavailable;
                    version.stage = Stage::Idle { instance };
                } else {
                    let _ = turn.give(instance)?;
                }
                Ok(())
            }
            LiveSnapshot::Fault { reason, detail } => {
                let _ = turn.give(instance)?;
                self.fault(role, reason, through, detail, turn)
            }
        }
    }

    /// Applies the outcome of an in-place fold or resumption, fanning out artifact reads directly to [`Journal`] when
    /// needed and resuming inline if a read round is empty.
    fn apply_fold(
        &mut self,
        role: Role,
        mut instance: Handle<ViewInstance>,
        through: Seq,
        through_digest: Option<Digest>,
        mut folded: LiveFold,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        loop {
            match folded {
                LiveFold::Done => {
                    return self.finish_fold(role, instance, through, through_digest, turn);
                }
                LiveFold::Read(targets) if targets.is_empty() => {
                    folded = turn.open(&mut instance)?.resume(ViewFoldResume::Artifacts(Vec::new()));
                }
                LiveFold::Read(targets) => {
                    let Some((generation, at)) = self.slot(role).map(|version| (version.generation, version.at)) else {
                        let _ = turn.give(instance)?;
                        return Ok(());
                    };
                    let Ok(total) = u32::try_from(targets.len()) else {
                        let _ = turn.give(instance)?;
                        return self.fault(
                            role,
                            ViewFaultReason::Failed,
                            at,
                            text!("the view asked to read too many artifacts"),
                            turn,
                        );
                    };
                    let initial = total.min(MOST_INFLIGHT_READS);
                    for index in 0..initial {
                        let target = targets[usize::try_from(index).unwrap_or(usize::MAX)];
                        turn.to(path::<Journal>(()))
                            .ask(&ReadArtifact { digest: target.digest() }, &FetchingView { generation, index })?;
                    }
                    let slots = targets.iter().map(|_| Read::Waiting).collect();
                    if let Some(version) = self.slot(role) {
                        version.stage = Stage::Reading {
                            instance,
                            through,
                            through_digest,
                            targets,
                            slots,
                            next_ask: initial,
                            remaining: total,
                        };
                    } else {
                        let _ = turn.give(instance)?;
                    }
                    return Ok(());
                }
                LiveFold::Fault { reason, entry, detail } => {
                    let _ = turn.give(instance)?;
                    return self.fault(role, reason, entry, detail, turn);
                }
            }
        }
    }

    /// The `index`th read of the round of the version `generation`'s fold was answered: an artifact of another kind
    /// than the one asked for reads as none.
    pub(super) fn artifact_read(
        &mut self,
        generation: u64,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let at = version.at;
        let Stage::Reading { targets, slots, next_ask, remaining, .. } = &mut version.stage else {
            return Ok(());
        };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let (Some(target), Some(slot)) = (targets.get(index).copied(), slots.get_mut(index)) else {
            return Ok(());
        };
        let resolved = match answered {
            Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload })
                if kind_key == target.kind_key() && kind_id == target.kind_id() =>
            {
                Read::Found(payload)
            }
            Answered::Yes(ArtifactRead::Found { .. } | ArtifactRead::Missing) => Read::Missing,
            // What the journal failed to read is not what it lacks: the fold is not handed an answer it would not get
            // again.
            Answered::Yes(ArtifactRead::Corrupt) => {
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    text!("an artifact the view read is corrupt"),
                    turn,
                );
            }
            Answered::Yes(ArtifactRead::Failed) => {
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    text!("an artifact the view read could not be read"),
                    turn,
                );
            }
            Answered::No(why) => {
                let detail = text!("an artifact the view read could not be read: {why:?}");
                return self.fault(role, ViewFaultReason::Failed, at, detail, turn);
            }
        };
        if matches!(slot, Read::Waiting) {
            *slot = resolved;
            *remaining = remaining.saturating_sub(1);
        }
        if let Some(next_target) = usize::try_from(*next_ask).ok().and_then(|pos| targets.get(pos).copied()) {
            let ask_index = *next_ask;
            *next_ask = next_ask.saturating_add(1);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: next_target.digest() }, &FetchingView { generation, index: ask_index })?;
        }

        self.resume_when_read(role, turn)
    }

    /// Resumes the fold of the version `role` names in place once every read of its round is answered.
    fn resume_when_read(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Reading { remaining, .. } = &version.stage else {
            return Ok(());
        };
        if *remaining > 0 {
            return Ok(());
        }

        let Stage::Reading { mut instance, through, through_digest, slots, .. } =
            mem::replace(&mut version.stage, Stage::Faulted)
        else {
            return Ok(());
        };
        let artifacts = slots
            .into_iter()
            .map(|slot| match slot {
                Read::Found(payload) => Some(turn.read(&payload).to_vec()),
                Read::Missing | Read::Waiting => None,
            })
            .collect();
        let folded = turn.open(&mut instance)?.resume(ViewFoldResume::Artifacts(artifacts));

        self.apply_fold(role, instance, through, through_digest, folded, turn)
    }
}
