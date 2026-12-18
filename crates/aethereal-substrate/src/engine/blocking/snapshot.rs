//! The table a blocking turn reads: a snapshot of the step its item was handed in, taken as it leaves, so the turn
//! reads nothing of the live engine while the steps go on without it (ADR-0072).

use crate::{child_id, path_id};
use aethereal_actor::{Above, BlobId, Bytes, Declared, SeatNumber, Seated, Stored, Table, Time, WallTime};
use aethereal_data::{ActorId, ActorPath, Digest, KindId, KindName, PathSegment};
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
    blobs: Vec<Shared>,
}

/// An actor a snapshot knows: where it stands, and what its type declares.
struct Known {
    path: ActorPath,
    seated: Seated,
    declared: &'static Declared,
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
    pub(super) fn of(
        table: &dyn Table,
        (me, path, above, declared): (Seated, &ActorPath, Above, &'static Declared),
        source: Seated,
        pins: impl FnOnce(&mut dyn FnMut(&Bytes)),
    ) -> Self {
        let mut snapshot =
            Self { now: table.now(), wall_time: table.wall_time(), known: Vec::new(), blobs: Vec::new() };
        snapshot.known.push(Known { path: path.clone(), seated: me, declared });
        let parent = match above {
            Above::Actor(parent, _) | Above::Elsewhere(parent) => Some(parent),
            Above::Chassis => None,
        };
        for seated in parent.into_iter().chain([source]) {
            snapshot.know_seated(table, seated);
        }
        for chain in declared.depends() {
            let mut segment = Some(*chain);
            while let Some(on) = segment {
                if let Some(path) = on.singletons() {
                    snapshot.know_path(table, path);
                }
                segment = match on.beneath {
                    aethereal_actor::Beneath::Type(above) => Some(above),
                    aethereal_actor::Beneath::Top => None,
                };
            }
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
        self.known.iter().find(|known| known.path == *path).map(|known| known.seated)
    }

    fn reach(&self, path: &ActorPath, kind: KindId) -> Seated {
        let id = path_id(path);
        let found = self.by_id(id).filter(|known| known.declared.id() == kind);

        found.map_or(Seated { id, seat: SeatNumber::NOWHERE }, |known| known.seated)
    }

    fn reach_child(&self, parent: ActorId, segment: &PathSegment, kind: KindId) -> Option<Seated> {
        let id = child_id(parent, segment);

        self.by_id(id).filter(|known| known.declared.id() == kind).map(|known| known.seated)
    }

    fn child(&self, parent: ActorId, segment: &PathSegment) -> ActorId {
        child_id(parent, segment)
    }

    fn is_live(&self, id: ActorId) -> bool {
        self.by_id(id).is_some()
    }

    fn declared(&self, id: ActorId) -> Option<&'static Declared> {
        self.by_id(id).map(|known| known.declared)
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
