//! The table as one actor's turn reads it: the step's start, the children stood up in its part since, and what its
//! run has done (ADR-0009, ADR-0013).

use super::fuse::{BindingChange, Fusing, Run};
use super::lifecycle::runs;
use crate::flight::FlightRecorder;
use crate::heads::{HEADS, Head, Heads};
use crate::id::path_id;
use crate::log::{find, recent};
use crate::stats::Stats;
use crate::table::reach;
use crate::{ActorTable, Blobs, Folded, Log};
use aethereal_actor::{
    ActorName, BlobId, Bytes, Cycling, DeclaredRef, EngineStats, LiveGuest, Logged, Moves, Recent, RecentStalls,
    Relying, SeatNumber, Seated, Stored, Table, Time, WallTime,
};
use aethereal_data::Digest;
use aethereal_data::{ActorId, ActorPath, KindId, KindKey, KindName, PathSegment};
use std::sync::Arc;

/// The table as one actor's turn reads it (ADR-0009, ADR-0013).
///
/// Only an actor spawns beneath itself, so it knows whether a key is free
/// from the table as the step began and from the children stood up in its
/// part since, in earlier turns of this step. Those children are not live to
/// anyone yet: a resolve does not find them. A turn of a run sees, over that,
/// the children its run stood up as live, and the actors that ended in its run
/// as ended.
pub(super) struct Since<'a> {
    pub(super) table: &'a ActorTable,
    /// What the part has stood up, bound, and fused so far in this step, when running inside a part (ADR-0013,
    /// ADR-0076).
    pub(super) fusing: Option<&'a Fusing>,
    /// What else the turn sees.
    pub(super) sees: Sees,
    /// The blobs the store held as the step began (ADR-0014).
    pub(super) blobs: &'a Blobs,
    /// The time the step carries (ADR-0018).
    pub(super) now: Time,
    /// The wall time the step carries (ADR-0001).
    pub(super) wall_time: WallTime,
    /// The stages of the chassis's cycle (ADR-0020).
    pub(super) cycle: &'a [Cycling],
    /// The log as the step began (ADR-0044).
    pub(super) log: &'a Folded<Log>,
    /// What the engine keeps for its figures, as the step began (ADR-0053).
    pub(super) stats: &'a Stats,
    /// The causal flight recorder as the step began.
    pub(super) flight: &'a FlightRecorder,
    /// The heads as the step began (ADR-0054).
    pub(super) heads: &'a Folded<Heads>,
}

/// What a turn sees over the table as the step began and the children stood up since (ADR-0013).
#[derive(Clone, Copy)]
pub(super) enum Sees {
    /// Nothing more: the turn is not in a run.
    Step,
    /// The index of the run in `fusing` that the turn is in.
    Run(usize),
}

impl Since<'_> {
    /// The run the turn is in, when it is in one.
    fn run(&self) -> Option<&Run> {
        match self.sees {
            Sees::Step => None,
            Sees::Run(index) => Some(self.fusing?.run(index)),
        }
    }

    /// The run the turn is in and its index, when it is in one.
    fn run_indexed(&self) -> Option<(usize, &Run)> {
        match self.sees {
            Sees::Step => None,
            Sees::Run(index) => Some((index, self.fusing?.run(index))),
        }
    }
}

impl Since<'_> {
    /// Resolves `path` strictly against concrete actors in the run or table (never reading logical bindings).
    fn resolve_concrete(&self, path: &ActorPath) -> Option<Seated> {
        let Some(run) = self.run() else {
            return self.table.resolve_concrete(path);
        };
        let resolved = run.resolve(path).or_else(|| self.table.resolve_concrete(path))?;
        let has_ended = run.has_ended(resolved.id);

        (!has_ended).then_some(resolved)
    }

    /// Resolves a logical slot id via run bindings (if in a run) or the table's bindings.
    fn resolve_slot(&self, slot_id: ActorId) -> Option<Seated> {
        let Some((run_index, run)) = self.run_indexed() else {
            let target = self.table.child_binding(slot_id)?;
            return Some(Seated { id: target, seat: self.table.seat(target)? });
        };
        let run_binding = self.fusing.and_then(|fusing| fusing.run_binding(run_index, slot_id));
        let target = match run_binding {
            Some(BindingChange::Bound(target)) => target,
            Some(BindingChange::Unbound) => return None,
            None => self.table.child_binding(slot_id)?,
        };
        if run.has_ended(target) {
            return None;
        }
        let seat = run.stood(target).or_else(|| self.table.seat(target))?;

        Some(Seated { id: target, seat })
    }
}

impl Table for Since<'_> {
    fn resolve(&self, path: &ActorPath) -> Option<Seated> {
        let concrete = self.resolve_concrete(path);
        if concrete.is_some() {
            return concrete;
        }
        let has_any = self.table.has_bindings() || self.fusing.is_some_and(Fusing::has_bindings);
        if !has_any {
            return None;
        }

        Table::resolve_binding(self, path)
    }

    fn reach(&self, path: &ActorPath, key: KindKey) -> Seated {
        reach(self, self.resolve_concrete(path), path, key)
    }

    fn reach_child(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        let Some(run) = self.run() else {
            return self.table.reach_child(parent, segment, key);
        };
        let id = self.table.child(parent, segment);
        if run.has_ended(id) {
            return None;
        }
        let Some(seat) = run.stood(id) else {
            return self.table.reach_child(parent, segment, key);
        };
        let is_key = Table::declared(self, id).is_some_and(|declared| declared.key() == key);

        is_key.then_some(Seated { id, seat })
    }

    fn resolve_binding(&self, path: &ActorPath) -> Option<Seated> {
        self.resolve_slot(path_id(path))
    }

    fn reach_binding(&self, path: &ActorPath, key: KindKey) -> Seated {
        reach(self, Table::resolve_binding(self, path), path, key)
    }

    fn reach_child_binding(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        let slot_id = self.table.child(parent, segment);
        let seated = self.resolve_slot(slot_id)?;
        let is_key = Table::declared(self, seated.id).is_some_and(|declared| declared.key() == key);

        is_key.then_some(seated)
    }

    fn child_binding(&self, slot: ActorId) -> Option<ActorId> {
        if let Some(change) = self.fusing.and_then(|fusing| fusing.bound(slot)) {
            return match change {
                BindingChange::Bound(target) => Some(target),
                BindingChange::Unbound => None,
            };
        }

        self.table.child_binding(slot)
    }

    fn next_generation(&self, slot: ActorId) -> u64 {
        let persisted = self.table.next_generation(slot);
        let in_step = self.fusing.and_then(|fusing| fusing.generation(slot)).unwrap_or(0);

        persisted.max(in_step)
    }

    fn child(&self, parent: ActorId, segment: &PathSegment) -> ActorId {
        self.table.child(parent, segment)
    }

    fn is_live(&self, id: ActorId) -> bool {
        let Some(run) = self.run() else {
            return Table::is_live(self.table, id);
        };
        if run.has_ended(id) {
            return false;
        }
        let stood_up = run.stood(id).is_some();

        stood_up || Table::is_live(self.table, id)
    }

    fn held(&self, id: ActorId) -> bool {
        let is_stood = self.fusing.is_some_and(|fusing| fusing.stood.contains_key(&id.bits()));

        is_stood || self.table.is_live(id)
    }

    fn child_seat(&self, id: ActorId) -> Option<SeatNumber> {
        let stood = self.fusing.and_then(|fusing| fusing.stood.get(&id.bits())).map(|(_, seat, _)| *seat);

        stood.or_else(|| self.table.seat(id))
    }

    fn declared(&self, id: ActorId) -> Option<DeclaredRef> {
        let stood =
            self.fusing.and_then(|fusing| fusing.stood.get(&id.bits())).map(|(_, _, declared)| declared.clone());

        stood.or_else(|| Table::declared(self.table, id))
    }

    fn path_of(&self, id: ActorId) -> Option<ActorPath> {
        self.table.path(id)
    }

    fn parent_of(&self, id: ActorId) -> Option<ActorId> {
        if let Some((path, _, _)) = self.fusing.and_then(|fusing| fusing.stood.get(&id.bits())) {
            return path.parent().as_ref().map(path_id);
        }

        self.table.parent(id)
    }

    fn blob(&self, id: BlobId) -> Option<&Stored> {
        self.blobs.stored(id)
    }

    fn blob_hash(&self, id: BlobId) -> Option<Digest> {
        self.blobs.hash(id)
    }

    fn shared(&self, id: BlobId) -> Option<(Arc<Stored>, Option<Digest>)> {
        self.blobs.shared(id)
    }

    /// A pin of its own on the head's blob, as the heads view stood when the step began (ADR-0054).
    fn head(&self, kind: &KindName) -> Option<Bytes> {
        self.heads.shard(HEADS).head(kind).map(Head::blob).cloned()
    }

    fn published(&self) -> u64 {
        self.heads.shard(HEADS).published()
    }

    /// As the table held them when the step began: a child stood up since is not yet live to anyone.
    fn guests_of<'t>(&'t self, kind: &KindName, each: &mut dyn FnMut(LiveGuest<'t>)) {
        self.table.guests_of(kind, each);
    }

    /// As the table held them when the step began: a proof made since is not yet folded.
    fn holders<'t>(&'t self, each: &mut dyn FnMut(ActorId, &'t [(ActorId, Relying)])) {
        self.table.holders(each);
    }

    fn now(&self) -> Time {
        self.now
    }

    fn wall_time(&self) -> WallTime {
        self.wall_time
    }

    fn runs_stage(&self, stage: KindId) -> bool {
        runs(self.cycle, stage)
    }

    /// A live actor's log is read at its seat; an ended one's, by its id, in the seat it last logged in (ADR-0044).
    fn logged(&self, path: &ActorPath) -> Logged<'_> {
        let live = Table::resolve(self.table, path);
        let kept = live
            .map_or_else(|| find(self.log, path_id(path)), |seated| self.log.shard(seated.seat.number()).get(seated));

        kept.map_or(Logged::Nothing, Logged::Kept)
    }

    /// Every part's ring is read where it lies, each actor named by the table, live or ended recently (ADR-0053).
    fn recent(&self, since: u64) -> Recent<'_> {
        recent(self.log, since, |id| self.table.name(id).map_or(ActorName::Unnamed(id), ActorName::Path))
    }

    /// The figures are read where they lie, each actor named as the log names it (ADR-0053).
    fn engine_stats(&self) -> EngineStats {
        let name = |id| self.table.name(id).map_or(ActorName::Unnamed(id), ActorName::Path);

        EngineStats::Read(self.stats.figures(self.blobs, name))
    }

    /// Frozen stall snapshots from the engine's causal flight recorder as of the last finished step.
    fn recent_stalls(&self) -> RecentStalls {
        RecentStalls::Read(self.flight.report())
    }

    /// The heads view is read where it lies, each guest behind its kind's head named by the table while it is live
    /// (ADR-0054).
    fn moves(&self) -> Moves {
        let name = |id| self.table.name(id).filter(|_| self.table.is_live(id)).map(ActorName::Path);

        Moves::Read(self.heads.shard(HEADS).standings(name))
    }
}
