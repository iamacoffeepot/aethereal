//! The engine's one table of actors (ADR-0008).

mod actors;
mod bindings;
#[cfg(test)]
mod tests;

use crate::by_actor::IdBits;
use crate::id::{child_id, path_id};
use crate::{Column, Context, Folded, Routed};
pub use actors::Actors;
use actors::Entry;
use aethereal_actor::{
    BlobId, Bytes, DeclaredRef, Effect, LiveGuest, Relied, Relying, SeatNumber, Seated, Table, Time, WallTime,
};
use aethereal_data::Digest;
use aethereal_data::{ActorId, ActorPath, KindId, KindKey, KindName, PathSegment};
pub use bindings::BindingChange;
use bindings::Bindings;
use std::collections::HashSet;
use std::hash::BuildHasherDefault;
use std::num::NonZeroUsize;

/// The actor `path` names in `table`, and its seat, when one of key `key` is live there; otherwise the place, the id
/// the engine computes for it, in no seat (ADR-0006, ADR-0022).
pub fn reach(table: &impl Table, resolved: Option<Seated>, path: &ActorPath, key: KindKey) -> Seated {
    let is_key = |seated: &Seated| table.declared(seated.id).is_some_and(|declared| declared.key() == key);
    let reached = resolved.filter(is_key);

    reached.unwrap_or_else(|| Seated { id: path_id(path), seat: SeatNumber::NOWHERE })
}

/// The table as a turn reads it. The id of a child is computed here, by the engine, and nowhere else.
impl Table for ActorTable {
    fn resolve(&self, path: &ActorPath) -> Option<Seated> {
        let concrete = self.resolve_concrete(path);
        if concrete.is_some() || self.bindings.is_empty() {
            return concrete;
        }

        Table::resolve_binding(self, path)
    }

    fn reach(&self, path: &ActorPath, key: KindKey) -> Seated {
        reach(self, self.resolve_concrete(path), path, key)
    }

    fn reach_child(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        let id = child_id(parent, segment);
        let is_key = self.entry(id).is_some_and(|entry| entry.declared().key() == key);
        if !is_key {
            return None;
        }

        Some(Seated { id, seat: Self::seat(self, id)? })
    }

    fn resolve_binding(&self, path: &ActorPath) -> Option<Seated> {
        if self.bindings.is_empty() {
            return None;
        }
        let slot_id = path_id(path);
        let target = self.bindings.target(slot_id)?;

        Some(Seated { id: target, seat: Self::seat(self, target)? })
    }

    fn reach_binding(&self, path: &ActorPath, key: KindKey) -> Seated {
        reach(self, Table::resolve_binding(self, path), path, key)
    }

    fn reach_child_binding(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        if self.bindings.is_empty() {
            return None;
        }
        let slot_id = child_id(parent, segment);
        let target = self.bindings.target(slot_id)?;
        let is_key = self.entry(target).is_some_and(|entry| entry.declared().key() == key);
        if !is_key {
            return None;
        }

        Some(Seated { id: target, seat: Self::seat(self, target)? })
    }

    fn child_binding(&self, slot: ActorId) -> Option<ActorId> {
        if self.bindings.is_empty() {
            return None;
        }

        self.bindings.target(slot).filter(|&target| Self::is_live(self, target))
    }

    fn next_generation(&self, slot: ActorId) -> u64 {
        self.bindings.next_generation(slot)
    }

    fn child(&self, parent: ActorId, segment: &PathSegment) -> ActorId {
        child_id(parent, segment)
    }

    fn is_live(&self, id: ActorId) -> bool {
        Self::is_live(self, id)
    }

    fn held(&self, id: ActorId) -> bool {
        Self::is_live(self, id)
    }

    fn child_seat(&self, id: ActorId) -> Option<SeatNumber> {
        Self::seat(self, id)
    }

    fn declared(&self, id: ActorId) -> Option<DeclaredRef> {
        self.entry(id).map(Entry::declared)
    }

    fn path_of(&self, id: ActorId) -> Option<ActorPath> {
        Self::path(self, id)
    }

    fn parent_of(&self, id: ActorId) -> Option<ActorId> {
        Self::parent(self, id)
    }

    /// The table holds no blobs: a turn reads them through what the engine opens it with, beside the table.
    fn blob(&self, _: BlobId) -> Option<&aethereal_actor::Stored> {
        None
    }

    fn blob_hash(&self, _: BlobId) -> Option<Digest> {
        None
    }

    /// The table holds no heads: a turn reads them through what the engine opens it with, beside the table.
    fn head(&self, _: &KindName) -> Option<Bytes> {
        None
    }

    /// The table numbers no publish: a turn reads the heads view through what the engine opens it with.
    fn published(&self) -> u64 {
        0
    }

    /// Every part's live guests of the kind, read where they lie.
    fn guests_of<'t>(&'t self, kind: &KindName, each: &mut dyn FnMut(LiveGuest<'t>)) {
        self.actors.shards().flat_map(|standing| standing.guests_of(kind)).for_each(each);
    }

    /// Every part's copies of what its live actors rely on, read where they lie: only once a publish is refused.
    fn holders<'t>(&'t self, each: &mut dyn FnMut(ActorId, &'t [(ActorId, Relying)])) {
        self.actors.shards().flat_map(actors::Standing::holding_all).for_each(|(holder, held)| each(holder, held));
    }

    /// The table holds no time: a turn reads its step's through what the engine opens it with, beside the table.
    fn now(&self) -> Time {
        Time::ZERO
    }

    /// The table holds no wall time: a turn reads its step's through what the engine opens it with, beside the table.
    fn wall_time(&self) -> WallTime {
        WallTime::ZERO
    }

    /// The table holds no cycle: a turn reads its engine's through what the engine opens it with, beside the table.
    fn runs_stage(&self, _: KindId) -> bool {
        false
    }
}

/// The engine's one table of live actors: which there are, and where each stands (ADR-0008).
///
/// It is a view (ADR-0011), folded from the spawns and endings of finished
/// turns. A turn reads it as it stood when the turn's step began, and it
/// changes only between two steps.
///
/// It holds the live actors. An actor is written once, when it is made, and
/// taken out once, by its own ending, so for whoever holds a reference an
/// actor that is not here has ended. The ending of an actor does not end the
/// actors beneath it (ADR-0009). Whether a key is free is the parent's own
/// knowledge, kept in its seat; the table keeps the roots the chassis has
/// made, for the engine's life.
pub struct ActorTable {
    actors: Folded<Actors>,
    /// Parent-owned O(1) logical slot bindings stored separately from concrete actors (ADR-0076).
    bindings: Bindings,
    /// The ids of the roots made, live or ended.
    roots: HashSet<u64, BuildHasherDefault<IdBits>>,
}

impl ActorTable {
    /// The empty table, its actors spread over `parts` parts.
    #[must_use]
    pub fn new(parts: NonZeroUsize) -> Self {
        Self { actors: Folded::new(parts), bindings: Bindings::default(), roots: HashSet::default() }
    }

    /// Folds in the effects of one turn, emitted in `context`, in the order given.
    ///
    /// # Panics
    ///
    /// Panics when an effect makes an actor under an id the table already holds (ADR-0008).
    pub fn fold(&mut self, effects: &[Effect], context: &Context) {
        // The table keeps nothing a record names in an arena.
        self.actors.fold(effects, context, &[]);
        for effect in effects {
            if let Some(change) = BindingChange::from_effect(effect) {
                self.apply_binding(change);
            }
        }
    }

    /// Whether any logical bindings are currently active in the table (ADR-0076).
    #[must_use]
    pub fn has_bindings(&self) -> bool {
        !self.bindings.is_empty()
    }

    /// Advances the monotonic generation counter for logical slot `slot_id` (ADR-0076).
    pub fn advance_generation(&mut self, slot_id: ActorId, next_generation: u64) {
        self.bindings.advance_generation(slot_id, next_generation);
    }

    /// Applies queued logical binding updates after all concrete actor shards have folded for the step (ADR-0076).
    pub fn apply_bindings(&mut self, changes: &mut Vec<BindingChange>) {
        if changes.is_empty() {
            return;
        }
        for change in changes.drain(..) {
            self.apply_binding(change);
        }
    }

    /// Applies one logical binding update against the already-folded concrete actor table (ADR-0076).
    fn apply_binding(&mut self, change: BindingChange) {
        match change {
            BindingChange::Bind { slot_id, owner, target } => {
                // Strictly 1-hop: bind only when both owner and concrete target are live in `self.actors`.
                let both_live = Self::is_live(self, owner) && Self::is_live(self, target);
                if both_live {
                    self.bindings.bind(slot_id, owner, target);
                }
            }
            BindingChange::Unbind { slot_id, owner } => {
                self.bindings.unbind(slot_id, owner);
            }
            BindingChange::AdvanceGeneration { slot_id, next_generation } => {
                self.bindings.advance_generation(slot_id, next_generation);
            }
            BindingChange::Ended(actor) => {
                self.bindings.clear_ended(actor);
            }
        }
    }

    /// Resolves `path` strictly against concrete live entries in `self.actors` (never checking logical bindings).
    pub fn resolve_concrete(&self, path: &ActorPath) -> Option<Seated> {
        let id = Self::resolve(self, path)?;

        Some(Seated { id, seat: Self::seat(self, id)? })
    }

    /// Notes that the chassis has made the root `id`, whose key is then never used again.
    pub(crate) fn made_root(&mut self, id: ActorId) {
        self.roots.insert(id.bits());
    }

    /// An empty row of buckets for one writer's records of the table.
    pub(crate) fn routed(&self) -> Routed<Actors> {
        self.actors.routed()
    }

    /// Fills `column` with the part numbered `part` and each row's bucket for it, as [`Folded::fill`] does. Folding
    /// the column panics when a record makes an actor under an id the table already holds (ADR-0008).
    pub(crate) fn fill<'r>(
        &mut self,
        part: usize,
        rows: impl IntoIterator<Item = &'r mut Routed<Actors>>,
        column: &mut Column<Actors>,
    ) {
        self.actors.fill(part, rows, column);
    }

    /// Folds each row's records for the part numbered `part` where it lies, as [`Folded::fold_part`] does. It panics
    /// when a record makes an actor under an id the table already holds (ADR-0008).
    pub(crate) fn fold_part<'r>(&mut self, part: usize, rows: impl IntoIterator<Item = &'r mut Routed<Actors>>) {
        self.actors.fold_part(part, rows, &[]);
    }

    /// Empties `column` back into the part numbered `part`, as [`Folded::empty`] does.
    pub(crate) fn empty<'r>(
        &mut self,
        part: usize,
        column: &mut Column<Actors>,
        rows: impl IntoIterator<Item = &'r mut Routed<Actors>>,
    ) {
        self.actors.empty(part, column, rows);
    }

    /// Whether the actor `id` stands for is live: made, and not ended.
    #[must_use]
    pub fn is_live(&self, id: ActorId) -> bool {
        self.entry(id).is_some()
    }

    /// Whether a root has been made under the id `id`, live or ended.
    #[must_use]
    pub fn holds_root(&self, id: ActorId) -> bool {
        self.roots.contains(&id.bits())
    }

    /// The id of the actor `path` names, when that actor is live.
    ///
    /// Its entry is the one at the path's id, with the path's last segment, beneath the actor at the id of the
    /// path's parent: the actors above need not be live.
    #[must_use]
    pub fn resolve(&self, path: &ActorPath) -> Option<ActorId> {
        let id = path_id(path);
        let entry = self.entry(id)?;
        let is_last = *entry.segment() == path.last();
        let is_beneath = entry.above() == path.parent().as_ref().map(path_id);
        let resolves = is_last && is_beneath;

        resolves.then_some(id)
    }

    /// The path `id` stands for, when its actor and every actor above it are live.
    #[must_use]
    pub fn path(&self, id: ActorId) -> Option<ActorPath> {
        walked(id, |id| self.entry(id))
    }

    /// The path `id` stands for, when its actor and every actor above it are live or among those that ended most
    /// recently: how a log read across actors names one (ADR-0053).
    #[must_use]
    pub fn name(&self, id: ActorId) -> Option<ActorPath> {
        walked(id, |id| self.actors.shard(id.bits()).named(id.bits()))
    }

    /// Remembers the entries of at most `most` actors that ended in each part, the most recent: for the engine's
    /// setup, before any fold (ADR-0053).
    pub(crate) fn keep_ended_at_most(&mut self, most: usize) {
        self.actors.shards_mut().for_each(|standing| standing.keep_ended_at_most(most));
    }

    /// The seat of the actor `id` stands for, when it is live.
    #[must_use]
    pub fn seat(&self, id: ActorId) -> Option<SeatNumber> {
        self.entry(id).map(Entry::seat)
    }

    /// What the actor `id` stands for is relied on for (ADR-0054): nothing of a native actor, and of a live guest each
    /// reliance a live holder holds, with how many hold it, which the harness reads. An actor the table does not hold,
    /// never made or ended, is [`Relied::unheld`].
    #[must_use]
    pub fn reliances(&self, id: ActorId) -> Relied<'_> {
        self.entry(id).map_or_else(Relied::unheld, Entry::relied)
    }

    /// What the live actor `id` stands for relies on each guest for, each guest with each reliance, as its seat holds
    /// it and the table keeps a copy, in the order folded (ADR-0054): nothing for one that relies on none, or is not
    /// live. What the harness reads of a holder.
    #[must_use]
    pub fn holding(&self, id: ActorId) -> &[(ActorId, Relying)] {
        self.actors.shard(id.bits()).holding(id.bits())
    }

    /// The actor directly above the one `id` stands for, when that one is live and is not a root.
    #[must_use]
    pub fn parent(&self, id: ActorId) -> Option<ActorId> {
        self.entry(id)?.above()
    }

    /// The entry of the actor `id` stands for, when it is in the table.
    fn entry(&self, id: ActorId) -> Option<&Entry> {
        self.actors.shard(id.bits()).live(id.bits())
    }
}

/// The path `id` stands for, each actor's entry, its own and those above it, found by `entry`: none when one is not
/// found, or the path is deeper than a path may be.
fn walked<'a>(id: ActorId, entry: impl Fn(ActorId) -> Option<&'a Entry>) -> Option<ActorPath> {
    let mut found = entry(id)?;
    let mut segments = vec![found.segment()];
    while let Some(above) = found.above() {
        let is_too_deep = segments.len() >= ActorPath::MAX_DEPTH;
        if is_too_deep {
            return None;
        }
        found = entry(above)?;
        segments.push(found.segment());
    }

    let root = ActorPath::from_root(segments.pop()?);

    segments.iter().rev().try_fold(root, |path, segment| path.child(segment)).ok()
}
