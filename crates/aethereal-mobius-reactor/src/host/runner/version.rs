//! A version's way through its runner: one-time opening on the compute runner, paged reads of the log folded inline on
//! the runner's worker thread (reading cited artifacts from the journal), and inline query answering (ADR-0065, §6).

use super::{
    CompilingView, FetchingView, Order, PagingView, Read, Role, Slot, Stage, Told, Version, ViewRunner, Waiting,
};
use crate::host::executor::{LiveFold, LiveQuery, OpenedView, ViewInstance, ViewLimits};
use crate::host::jobs::{CompileViewBundle, ViewBundleCompiled, unpack};
use crate::host::mail::{Deploy, ViewQueried};
use crate::{ViewFaultReason, ViewFoldResume, ViewQueryReply};
use aethereal_actor::{Answered, Fault, Handle, Turn, path};
use aethereal_mobius_journal::{ArtifactRead, EntriesRead, Entry, Journal, ReadArtifact, ReadEntries, Seq};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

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
        let compile = CompileViewBundle {
            bundle_digest: deploy.view.bundle.digest(),
            bundle_wasm: deploy.wasm,
            most_fault_detail_bytes: self.config.view.most_fault_detail_bytes,
        };
        turn.run(&compile, &CompilingView { generation })?;
        self.warming = Slot::Held(Box::new(Version {
            view: deploy.view,
            subscribes: deploy.subscribes,
            generation,
            at: Seq::ZERO,
            initial_target: self.target,
            stage: Stage::Compiling,
            warmed: Told::No,
        }));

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
        let most = usize::try_from(self.config.view.most_fault_detail_bytes).unwrap_or(usize::MAX);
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
                    let cut = String::from(&detail[..detail.floor_char_boundary(most)]);
                    let queried =
                        turn.put_utf8_owned(cut).map_or(ViewQueried::Faulted, |detail| ViewQueried::Fault { detail });
                    turn.answer(held, &queried)?;
                }
                LiveQuery::Fault { reason, detail } => {
                    let _ = turn.give(instance)?;
                    turn.answer(held, &ViewQueried::Faulted)?;
                    return self.fault(Role::Live, reason, at, &detail, turn);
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
        let limit = self.config.view.catchup_batch_size;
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

    /// The version `generation`'s one-time bundle compilation on the compute runner was answered: opens the view
    /// directly on this worker thread and releases the temporary bundle handle immediately.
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
                let limits = ViewLimits {
                    fuel_per_call: self.config.view.fuel_limit,
                    memory_limit_bytes: usize::try_from(self.config.view.memory_limit_bytes).unwrap_or(usize::MAX),
                };
                let opened = turn.resource(&code)?.open(self.config.name, limits);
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
                    OpenedView::Fault { reason, detail } => self.fault(role, reason, Seq::ZERO, &detail, turn),
                }
            }
            Answered::Yes(ViewBundleCompiled::Fault { reason, detail }) => {
                let detail = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                self.fault(role, reason, Seq::ZERO, &detail, turn)
            }
            Answered::No(_) => {
                self.fault(role, ViewFaultReason::Failed, Seq::ZERO, "the view bundle did not compile", turn)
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
            Answered::Yes(EntriesRead::Read { entries, .. }) => unpack::<Vec<Entry>>(turn.read(&entries)).ok(),
            Answered::Yes(EntriesRead::Failed) | Answered::No(_) => None,
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Paging { .. } = version.stage else {
            return Ok(());
        };
        let Some(page) = page else {
            let at = version.at;
            return self.fault(role, ViewFaultReason::Failed, at, "the log could not be read", turn);
        };

        let within: Vec<Entry> = page.into_iter().filter(|entry| entry.seq <= target).collect();
        let Some(through) = within.last().map(|entry| entry.seq) else {
            let at = version.at;
            return self.fault(
                role,
                ViewFaultReason::Failed,
                at,
                "the log ends before the entry it was told to reach",
                turn,
            );
        };
        let Stage::Paging { mut instance } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        // Entries of kinds the view does not fold never cross into its module.
        let matching: Vec<Entry> =
            within.into_iter().filter(|entry| version.subscribes.contains(&entry.kind_key)).collect();
        if matching.is_empty() {
            version.at = through;
            version.stage = Stage::Idle { instance };
            return Ok(());
        }

        let folded = turn.open(&mut instance)?.fold_batch(matching);
        self.apply_fold(role, instance, through, folded, turn)
    }

    /// Applies the outcome of an in-place fold or resumption, fanning out artifact reads directly to [`Journal`] when
    /// needed and resuming inline if a read round is empty.
    fn apply_fold(
        &mut self,
        role: Role,
        mut instance: Handle<ViewInstance>,
        through: Seq,
        mut folded: LiveFold,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        loop {
            match folded {
                LiveFold::Done => {
                    if let Some(version) = self.slot(role) {
                        version.at = through;
                        version.stage = Stage::Idle { instance };
                    } else {
                        let _ = turn.give(instance)?;
                    }
                    return Ok(());
                }
                LiveFold::Read(targets) if targets.is_empty() => {
                    folded = turn.open(&mut instance)?.resume(ViewFoldResume::Artifacts(Vec::new()));
                }
                LiveFold::Read(targets) => {
                    let Some(generation) = self.slot(role).map(|version| version.generation) else {
                        let _ = turn.give(instance)?;
                        return Ok(());
                    };
                    for (index, target) in targets.iter().enumerate() {
                        let index = u32::try_from(index).unwrap_or(u32::MAX);
                        turn.to(path::<Journal>(()))
                            .ask(&ReadArtifact { digest: target.digest() }, &FetchingView { generation, index })?;
                    }
                    let slots = targets.iter().map(|_| Read::Waiting).collect();
                    if let Some(version) = self.slot(role) {
                        version.stage = Stage::Reading { instance, through, targets, slots };
                    } else {
                        let _ = turn.give(instance)?;
                    }
                    return Ok(());
                }
                LiveFold::Fault { reason, entry, detail } => {
                    let _ = turn.give(instance)?;
                    return self.fault(role, reason, entry, &detail, turn);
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
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let at = version.at;
        let Stage::Reading { targets, slots, .. } = &mut version.stage else {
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
                Read::Found(payload)
            }
            ArtifactRead::Found { .. } | ArtifactRead::Missing => Read::Missing,
            // What the journal failed to read is not what it lacks: the fold is not handed an answer it would not get
            // again.
            ArtifactRead::Corrupt | ArtifactRead::Failed => {
                return self.fault(
                    role,
                    ViewFaultReason::Failed,
                    at,
                    "an artifact the view read could not be read",
                    turn,
                );
            }
        };

        self.resume_when_read(role, turn)
    }

    /// Resumes the fold of the version `role` names in place once every read of its round is answered.
    fn resume_when_read(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Reading { slots, .. } = &version.stage else {
            return Ok(());
        };
        if slots.iter().any(|slot| matches!(slot, Read::Waiting)) {
            return Ok(());
        }

        let Stage::Reading { mut instance, through, slots, .. } = mem::replace(&mut version.stage, Stage::Faulted)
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

        self.apply_fold(role, instance, through, folded, turn)
    }
}
