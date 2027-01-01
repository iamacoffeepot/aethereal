//! The table a blocking turn reads: a snapshot of the step its item was handed in, taken as it leaves, so the turn
//! reads nothing of the live engine while the steps go on without it (ADR-0072).

use crate::{child_id, path_id};
use aethereal_actor::{Above, BlobId, Bytes, DeclaredRef, SeatNumber, Seated, Stored, Table, Time, WallTime};
use aethereal_data::{ActorId, ActorPath, Digest, KindId, KindKey, KindName, PathSegment};
use std::sync::Arc;

/// What a blocking turn reads of the engine: the step's time, the actors it reaches without a lookup of its own, and
/// the blobs its item or its own state pins (ADR-0072).
///
/// It knows the actor itself, its parent, the item's sender, and, for each type the actor's type depends on, every
/// singleton on the typed path to it: what a declared typed path reaches without a key, whose root and chain the type
/// names. A keyed actor the turn reaches by a reference it holds or was sent, which needs no lookup.
pub struct Snapshot {
    now: Time,
    wall_time: WallTime,
    known: Vec<Known>,
    bindings: Vec<(ActorId, ActorId)>,
    blobs: Vec<Shared>,
}

/// An actor a snapshot knows: where it stands, and what its type declares.
struct Known {
    path: ActorPath,
    seated: Seated,
    declared: DeclaredRef,
}

/// A blob a snapshot holds, shared with the store rather than copied, with its hash when one was kept.
struct Shared {
    id: BlobId,
    stored: Arc<Stored>,
    hash: Option<Digest>,
}

impl Snapshot {
    /// The snapshot of `table`, as the step began, for the turn of an item from `source`, holding the blobs `pins`
    /// shows, by the actor `me`, at `path` beneath `above`, of the type `declared` declares.
    pub(crate) fn of(
        table: &dyn Table,
        (me, path, above, declared): (Seated, &ActorPath, &Above, DeclaredRef),
        source: Seated,
        pins: impl FnOnce(&mut dyn FnMut(&Bytes)),
    ) -> Self {
        let mut snapshot = Self {
            now: table.now(),
            wall_time: table.wall_time(),
            known: Vec::new(),
            bindings: Vec::new(),
            blobs: Vec::new(),
        };
        for chain in declared.depends() {
            let mut segment = Some(chain);
            while let Some(on) = segment {
                if let Some(path) = on.singletons() {
                    if on.replaceable {
                        snapshot.know_binding(table, path);
                    } else {
                        snapshot.know_path(table, path);
                    }
                }
                segment = on.beneath.as_segment();
            }
        }
        snapshot.known.push(Known { path: path.clone(), seated: me, declared });
        let parent = match above {
            Above::Actor(parent, _) | Above::Elsewhere(parent) => Some(*parent),
            Above::Chassis => None,
        };
        for seated in parent.into_iter().chain([source]) {
            snapshot.know_seated(table, seated);
        }
        pins(&mut |pin| snapshot.share(table, pin));

        snapshot
    }

    /// The time of the step it was taken in.
    pub(super) const fn now(&self) -> Time {
        self.now
    }

    /// Knows the live actor `seated` names, as `table` finds it.
    fn know_seated(&mut self, table: &dyn Table, seated: Seated) {
        let found = table.path_of(seated.id).zip(table.declared(seated.id));
        if let Some((path, declared)) = found {
            self.know(Known { path, seated, declared });
        }
    }

    /// Knows the live actor at `path`, as `table` finds it.
    fn know_path(&mut self, table: &dyn Table, path: ActorPath) {
        let found = table.resolve(&path).and_then(|seated| Some((seated, table.declared(seated.id)?)));
        if let Some((seated, declared)) = found {
            self.know(Known { path, seated, declared });
        }
    }

    /// Knows the concrete live actor bound to logical slot `path`, as `table` finds it (ADR-0076).
    fn know_binding(&mut self, table: &dyn Table, path: ActorPath) {
        let Some(seated) = table.resolve_binding(&path) else {
            return;
        };
        let slot_id = path_id(&path);
        if !self.bindings.iter().any(|(slot, _)| *slot == slot_id) {
            self.bindings.push((slot_id, seated.id));
        }
        self.know_seated(table, seated);
    }

    /// The concrete target id bound to `slot_id`, when snapshotted.
    fn bound_target(&self, slot_id: ActorId) -> Option<ActorId> {
        self.bindings.iter().find(|(slot, _)| *slot == slot_id).map(|(_, target)| *target)
    }

    /// Knows `known`, once.
    fn know(&mut self, known: Known) {
        let is_known = self.known.iter().any(|already| already.seated.id == known.seated.id);
        if !is_known {
            self.known.push(known);
        }
    }

    /// Holds the blob `pin` refers to, shared with the store as `table` holds it.
    fn share(&mut self, table: &dyn Table, pin: &Bytes) {
        let id = pin.id();
        if self.has_blob(id) {
            return;
        }
        if let Some((stored, hash)) = table.shared(id) {
            self.blobs.push(Shared { id, stored, hash });
        }
    }

    /// Holds `stored` (and optional `hash`) under `id`, once: used for blobs pinned in the blocking actor's own state,
    /// including blobs put by a just-landed turn before the step folds them into the store (ADR-0014, ADR-0072).
    pub(super) fn share_direct(&mut self, id: BlobId, stored: Arc<Stored>, hash: Option<Digest>) {
        if !self.has_blob(id) {
            self.blobs.push(Shared { id, stored, hash });
        }
    }

    /// Whether `id` is already held in this snapshot.
    fn has_blob(&self, id: BlobId) -> bool {
        self.blobs.iter().any(|shared| shared.id == id)
    }

    /// The actor known by `id`.
    fn by_id(&self, id: ActorId) -> Option<&Known> {
        self.known.iter().find(|known| known.seated.id == id)
    }
}

impl Table for Snapshot {
    fn resolve(&self, path: &ActorPath) -> Option<Seated> {
        let concrete = self.known.iter().find(|known| known.path == *path).map(|known| known.seated);

        concrete.or_else(|| self.resolve_binding(path))
    }

    fn reach(&self, path: &ActorPath, key: KindKey) -> Seated {
        let id = path_id(path);
        let found = self.by_id(id).filter(|known| known.declared.key() == key);

        found.map_or(Seated { id, seat: SeatNumber::NOWHERE }, |known| known.seated)
    }

    fn reach_child(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        let id = child_id(parent, segment);

        self.by_id(id).filter(|known| known.declared.key() == key).map(|known| known.seated)
    }

    fn resolve_binding(&self, path: &ActorPath) -> Option<Seated> {
        let target = self.bound_target(path_id(path))?;

        self.by_id(target).map(|known| known.seated)
    }

    fn reach_binding(&self, path: &ActorPath, key: KindKey) -> Seated {
        let slot_id = path_id(path);
        let found =
            self.bound_target(slot_id).and_then(|target| self.by_id(target)).filter(|k| k.declared.key() == key);

        found.map_or(Seated { id: slot_id, seat: SeatNumber::NOWHERE }, |known| known.seated)
    }

    fn reach_child_binding(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        let target = self.bound_target(child_id(parent, segment))?;

        self.by_id(target).filter(|known| known.declared.key() == key).map(|known| known.seated)
    }

    fn child_binding(&self, slot: ActorId) -> Option<ActorId> {
        self.bound_target(slot)
    }

    fn child(&self, parent: ActorId, segment: &PathSegment) -> ActorId {
        child_id(parent, segment)
    }

    fn is_live(&self, id: ActorId) -> bool {
        self.by_id(id).is_some()
    }

    fn declared(&self, id: ActorId) -> Option<DeclaredRef> {
        self.by_id(id).map(|known| known.declared.clone())
    }

    fn path_of(&self, id: ActorId) -> Option<ActorPath> {
        self.by_id(id).map(|known| known.path.clone())
    }

    fn held(&self, id: ActorId) -> bool {
        self.is_live(id)
    }

    fn child_seat(&self, _: ActorId) -> Option<SeatNumber> {
        None
    }

    fn blob(&self, id: BlobId) -> Option<&Stored> {
        self.blobs.iter().find(|shared| shared.id == id).map(|shared| &*shared.stored)
    }

    fn blob_hash(&self, id: BlobId) -> Option<Digest> {
        self.blobs.iter().find(|shared| shared.id == id).and_then(|shared| shared.hash)
    }

    fn shared(&self, id: BlobId) -> Option<(Arc<Stored>, Option<Digest>)> {
        let shared = self.blobs.iter().find(|shared| shared.id == id)?;

        Some((Arc::clone(&shared.stored), shared.hash))
    }

    fn head(&self, _: &KindName) -> Option<Bytes> {
        None
    }

    fn published(&self) -> u64 {
        0
    }

    fn now(&self) -> Time {
        self.now
    }

    fn wall_time(&self) -> WallTime {
        self.wall_time
    }

    fn runs_stage(&self, _: KindId) -> bool {
        false
    }
}
