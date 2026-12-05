//! A version's way through its runner: its opening, its reads of the log, its folds and the reads between them, and
//! its rounds of queries (ADR-0065, §6).

use super::{
    FetchingView, FoldingView, MOST_QUERIES_PER_ROUND, NextTurn, OpeningView, Order, PagingView, QueryingView, Read,
    Role, Slot, Stage, Told, Version, ViewRunner, Waiting,
};
use crate::ViewFaultReason;
use crate::host::jobs::unpack;
use crate::host::jobs::{FoldView, Folded, InstanceQueried, OpenView, Opened, QueryInstance, Replied, ResumeViewFold};
use crate::host::mail::{Deploy, ViewQueried};
use aethereal_actor::{Answered, Fault, Held, Turn, path};
use aethereal_data::to_bytes;
use aethereal_journal::{ArtifactRead, EntriesRead, Entry, Journal, ReadArtifact, ReadEntries, Seq};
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
        let open = OpenView {
            bundle_digest: deploy.view.bundle.digest(),
            bundle_wasm: deploy.wasm,
            name: self.config.name,
            fuel_per_call: self.config.view.fuel_limit,
            memory_limit_bytes: self.config.view.memory_limit_bytes,
            most_fault_detail_bytes: self.config.view.most_fault_detail_bytes,
        };
        turn.run(&open, &OpeningView { generation })?;
        self.warming = Slot::Held(Box::new(Version {
            view: deploy.view,
            subscribes: deploy.subscribes,
            generation,
            at: Seq::ZERO,
            initial_target: self.target,
            stage: Stage::Opening,
            warmed: Told::No,
        }));

        Ok(())
    }

    /// Starts the work the version `role` names is free for, once it is home: a round of the queries waiting, for the
    /// one serving, and otherwise a read of the log on towards its reach.
    pub(super) fn work(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let target = self.reach();
        let has_queries = role == Role::Live && !self.queries.is_empty();
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Idle { .. } = version.stage else {
            return Ok(());
        };
        let is_caught_up = version.at >= target;

        // A version serving with nothing to fold owes no batch: the next turn is the queries'.
        let is_live = role == Role::Live;
        if is_live && is_caught_up {
            self.next_turn = NextTurn::Queries;
        }

        // Queries go ahead of the next batch, so a view catching up answers between its batches; but while it is behind
        // a batch goes between any two rounds, so queries that keep coming never keep it from reaching its target.
        let is_queries_turn = self.next_turn == NextTurn::Queries;
        if has_queries && (is_caught_up || is_queries_turn) {
            if !is_caught_up {
                self.next_turn = NextTurn::Fold;
            }
            return self.query_round(turn);
        }

        if is_caught_up {
            return Ok(());
        }
        self.page(role, turn)
    }

    /// Hands the version serving, home, a round of the queries waiting: the first [`MOST_QUERIES_PER_ROUND`] of them,
    /// in the order asked, the rest waiting for the rounds after.
    fn query_round(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = self.config.view.most_fault_detail_bytes;
        let Slot::Held(version) = &mut self.live else {
            return Ok(());
        };
        let Stage::Idle { .. } = version.stage else {
            return Ok(());
        };
        let Stage::Idle { instance } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };
        let count = self.queries.len().min(MOST_QUERIES_PER_ROUND);
        let (held, queries): (Vec<_>, Vec<_>) =
            self.queries.drain(..count).map(|Waiting { held, query }| (held, query)).unzip();
        version.stage = Stage::Querying { held };
        let generation = version.generation;
        let view = turn.give(instance)?;
        turn.run(&QueryInstance { view, queries, most_fault_detail_bytes: most }, &QueryingView { generation })?;

        Ok(())
    }

    /// Asks the journal for the next page of the log for the version `role` names, home, from where it has folded to.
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

    /// The version `role` names has folded a batch, or passed a page with nothing to fold: when it is the one serving,
    /// the queries waiting go next.
    fn batch_folded(&mut self, role: Role) {
        if role == Role::Live {
            self.next_turn = NextTurn::Queries;
        }
    }

    /// The version `generation`'s opening was answered.
    pub(super) fn opened_view(
        &mut self,
        generation: u64,
        answered: Answered<Opened>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Opened::Ready { view }) => {
                let instance = turn.take(view)?;
                if let Some(version) = self.slot(role) {
                    version.stage = Stage::Idle { instance };
                }
                Ok(())
            }
            Answered::Yes(Opened::Fault { reason, detail }) => {
                let detail = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                self.fault(role, reason, Seq::ZERO, &detail, turn)
            }
            Answered::No(_) => {
                self.fault(role, ViewFaultReason::Failed, Seq::ZERO, "the view's opening did not finish", turn)
            }
        }
    }

    /// A page of the log was read for the version `generation`: the entries up to its reach of the kinds it
    /// subscribes to are folded, and when there are none it has folded through the page at once.
    pub(super) fn page_read(
        &mut self,
        generation: u64,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let target = self.reach();
        let most = self.config.view.most_fault_detail_bytes;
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
        let Stage::Paging { instance } = mem::replace(&mut version.stage, Stage::Faulted) else {
            return Ok(());
        };

        // Entries of kinds the view does not fold never cross into its module.
        let matching: Vec<Entry> =
            within.into_iter().filter(|entry| version.subscribes.contains(&entry.kind_key)).collect();
        if matching.is_empty() {
            version.at = through;
            version.stage = Stage::Idle { instance };
            self.batch_folded(role);
            return Ok(());
        }

        let Ok(entries) = turn.put(to_bytes(&matching)?) else {
            version.stage = Stage::Idle { instance };
            let at = version.at;
            let detail = "the batch is larger than the engine's budget for blobs";
            return self.fault(role, ViewFaultReason::Failed, at, detail, turn);
        };
        version.stage = Stage::Folding { through };
        let view = turn.give(instance)?;
        turn.run(&FoldView { view, entries, most_fault_detail_bytes: most }, &FoldingView { generation })?;

        Ok(())
    }

    /// A fold of the version `generation`, or its resumption, took a step.
    pub(super) fn fold_stepped(
        &mut self,
        generation: u64,
        answered: Answered<Folded>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let (Stage::Folding { through } | Stage::Resuming { through }) = version.stage else {
            return Ok(());
        };
        let at = version.at;

        match answered {
            Answered::Yes(Folded::Done { view }) => {
                let instance = turn.take(view)?;
                version.at = through;
                version.stage = Stage::Idle { instance };
                self.batch_folded(role);
                Ok(())
            }
            Answered::Yes(Folded::NeedRead { fold, targets }) => {
                let fold = turn.take(fold)?;
                for (index, target) in targets.iter().enumerate() {
                    let index = u32::try_from(index).unwrap_or(u32::MAX);
                    turn.to(path::<Journal>(()))
                        .ask(&ReadArtifact { digest: target.digest() }, &FetchingView { generation, index })?;
                }
                let slots = targets.iter().map(|_| Read::Waiting).collect();
                version.stage = Stage::Reading { fold, through, targets, slots };
                self.resume_when_read(role, turn)
            }
            Answered::Yes(Folded::Fault { reason, entry, detail }) => {
                let detail = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                self.fault(role, reason, entry, &detail, turn)
            }
            Answered::No(_) => self.fault(role, ViewFaultReason::Failed, at, "the view's fold did not finish", turn),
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

    /// Resumes the fold of the version `role` names once every read of its round is answered.
    fn resume_when_read(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = self.config.view.most_fault_detail_bytes;
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let Stage::Reading { slots, through, .. } = &version.stage else {
            return Ok(());
        };
        if slots.iter().any(|slot| matches!(slot, Read::Waiting)) {
            return Ok(());
        }

        let through = *through;
        let Stage::Reading { fold, slots, .. } = mem::replace(&mut version.stage, Stage::Resuming { through }) else {
            return Ok(());
        };
        let artifacts = slots
            .into_iter()
            .map(|slot| match slot {
                Read::Found(payload) => Some(payload),
                Read::Missing | Read::Waiting => None,
            })
            .collect();
        let generation = version.generation;
        let fold = turn.give(fold)?;
        turn.run(&ResumeViewFold { fold, artifacts, most_fault_detail_bytes: most }, &FoldingView { generation })?;

        Ok(())
    }

    /// A round of queries of the version `generation` was answered: each query is answered in its order, and the
    /// instance is home again. When a query halted the view, those before it are answered, it and those after it are
    /// answered that the view faulted, and the version fails at once, its instance dropped with the job.
    pub(super) fn answered(
        &mut self,
        generation: u64,
        answered: Answered<InstanceQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(role) = self.role(generation) else {
            return Ok(());
        };
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let at = version.at;
        let Stage::Querying { .. } = version.stage else {
            return Ok(());
        };
        let Answered::Yes(queried) = answered else {
            return self.fault(role, ViewFaultReason::Failed, at, "the view's queries did not finish", turn);
        };

        match queried {
            InstanceQueried::Done { view, replies } => {
                let instance = turn.take(view)?;
                let Stage::Querying { held } = mem::replace(&mut version.stage, Stage::Idle { instance }) else {
                    return Ok(());
                };
                answer_round(held, replies, turn)
            }
            InstanceQueried::Faulted { answered, reason, detail } => {
                // Faulted before the version fails, so its failure does not answer this round's queries again.
                let Stage::Querying { held } = mem::replace(&mut version.stage, Stage::Faulted) else {
                    return Ok(());
                };
                answer_round(held, answered, turn)?;
                let detail = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                self.fault(role, reason, at, &detail, turn)
            }
        }
    }
}

/// Answers each query `held` holds with its reply in `replies`, in order: one past the replies, whose round halted
/// before it was answered, that the view faulted.
fn answer_round(
    held: Vec<Held<ViewQueried>>,
    replies: Vec<Replied>,
    turn: &mut Turn<'_, ViewRunner>,
) -> Result<(), Fault> {
    let mut replies = replies.into_iter();
    for held in held {
        let queried = match replies.next() {
            Some(Replied::Answer { kind_key, kind_id, payload }) => ViewQueried::Answer { kind_key, kind_id, payload },
            Some(Replied::Fault { detail }) => {
                let detail = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                turn.put_utf8_owned(detail)
                    .map_or_else(|_| ViewQueried::Faulted, |detail| ViewQueried::Fault { detail })
            }
            None => ViewQueried::Faulted,
        };
        turn.answer(held, &queried)?;
    }

    Ok(())
}
