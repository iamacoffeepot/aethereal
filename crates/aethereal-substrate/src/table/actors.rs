//! The view of which actors there are (ADR-0008, ADR-0011).

use crate::by_actor::IdBits;
use crate::id::spawned;
use crate::log::{MOST_RECENT, share};
use crate::{ByActor, Context, Part, View};
use aethereal_actor::{Arena, Declared, Effect, LiveGuest, Relied, Relies, Relying, SeatNumber, Table, What};
use aethereal_data::{ActorId, KindName, PathSegment};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::BuildHasherDefault;
use std::num::NonZeroUsize;

/// The view of which actors are live, keyed by an actor's own id (ADR-0011).
///
/// A key has one source for each of its two changes. An actor's entry is made
/// by the spawn its parent asked for, or for a root by the chassis. It is
/// taken out by the actor's own ending and by nothing else: no ending of
/// another actor, its parent's included, reaches it (ADR-0009).
pub struct Actors;

/// One part of the table: the live actors whose ids fall in it, what each relies on, and the entries of those that
/// ended most recently.
pub struct Standing {
    /// The live actors.
    live: ByActor<Entry>,
    /// What each live actor that has proved a reference to a guest relies on it for, each guest with each reliance, as
    /// its seat holds it: a copy, folded from the same effects, for a check that cannot reach the seat to name who
    /// holds a reliance (ADR-0054). Most actors rely on none, so they have no row.
    holding: ByActor<Vec<(ActorId, Relying)>>,
    /// The ids of the live guests of each kind, under its name: what a publish finds the guests behind the heads it
    /// moves by, in proportion to how many there are (ADR-0054). A kind with none has no row.
    guests: HashMap<KindName, HashSet<u64, BuildHasherDefault<IdBits>>>,
    /// The entries of the actors that ended most recently, kept to name them (ADR-0053).
    ended: EndedNames,
}

impl Part for Standing {
    fn empty(parts: NonZeroUsize) -> Self {
        let ended = EndedNames { entries: ByActor::default(), order: VecDeque::new(), most: share(MOST_RECENT, parts) };

        Self { live: ByActor::default(), holding: ByActor::default(), guests: HashMap::new(), ended }
    }
}

impl Standing {
    /// The entry of the live actor `key` is the id of.
    pub(super) fn live(&self, key: u64) -> Option<&Entry> {
        self.live.get(&key)
    }

    /// Each live guest of the kind `kind`, with what it is relied on for and what it relies on (ADR-0054).
    pub(super) fn guests_of<'t>(&'t self, kind: &KindName) -> impl Iterator<Item = LiveGuest<'t>> + use<'t> {
        let ids = self.guests.get(kind).into_iter().flatten();

        ids.filter_map(move |&key| {
            let entry = self.live.get(&key)?;
            let (id, declared, reliances) = (ActorId::new(key), entry.declared, entry.relies.reliances());

            Some(LiveGuest { id, declared, reliances, holding: self.holding(key) })
        })
    }

    /// The entry of the actor `key` is the id of, live or among those that ended most recently.
    pub(super) fn named(&self, key: u64) -> Option<&Entry> {
        self.live.get(&key).or_else(|| self.ended.entries.get(&key))
    }

    /// Whether the live actor `key` is the id of relies on the guest `on` stands for for `relying`.
    pub(super) fn relies(&self, key: u64, on: ActorId, relying: Relying) -> bool {
        self.holding.get(&key).is_some_and(|held| held.contains(&(on, relying)))
    }

    /// What the live actor `key` is the id of relies on each guest for, as its seat holds it, in the order folded:
    /// nothing for one that relies on none.
    pub(super) fn holding(&self, key: u64) -> &[(ActorId, Relying)] {
        self.holding.get(&key).map_or(&[], Vec::as_slice)
    }

    /// The ids of the live actors that rely on a guest for something.
    pub(super) fn holders(&self) -> impl Iterator<Item = u64> + '_ {
        self.holding.keys().copied()
    }

    /// Each live actor that relies on a guest for something, with what it relies on each guest for.
    pub(super) fn holding_all(&self) -> impl Iterator<Item = (ActorId, &[(ActorId, Relying)])> + '_ {
        self.holding.iter().map(|(&key, held)| (ActorId::new(key), held.as_slice()))
    }

    /// Takes the actor `key` is the id of, whose type declares `declared`, from the live guests of its kind, as it has
    /// ended: a kind with none left has no row.
    fn unlist(&mut self, key: u64, declared: &Declared) {
        let Some(ids) = self.guests.get_mut(declared.name()) else {
            return;
        };
        ids.remove(&key);
        if ids.is_empty() {
            self.guests.remove(declared.name());
        }
    }

    /// Keeps the entries of at most `most` actors that ended, the most recent: for the engine's setup, before any fold
    /// (ADR-0053).
    pub(super) const fn keep_ended_at_most(&mut self, most: usize) {
        self.ended.most = most;
    }
}

/// The entries of the actors of a part that ended most recently, as many as the log's ring keeps entries, the oldest
/// forgotten as a newer one ends: so the entries a log keeps across actors are named by path once their actor has
/// ended, as the one that says why it ended is (ADR-0053).
struct EndedNames {
    entries: ByActor<Entry>,
    /// The ids kept, in the order their actors ended, oldest first.
    order: VecDeque<u64>,
    /// The most entries kept: fixed as the engine is set up, before any fold.
    most: usize,
}

impl EndedNames {
    /// Keeps `entry`, of the actor `key` is the id of, which has ended, forgetting the oldest past the most kept. An
    /// id names one path, so an actor that ends again under an id kept keeps its place.
    fn keep(&mut self, key: u64, entry: Entry) {
        if self.most == 0 {
            return;
        }
        let was_kept = self.entries.insert(key, entry).is_some();
        if was_kept {
            return;
        }
        let is_full = self.order.len() >= self.most;
        if is_full && let Some(oldest) = self.order.pop_front() {
            self.entries.remove(&oldest);
        }
        self.order.push_back(key);
    }
}

/// One live actor's entry: where it stands.
pub struct Entry {
    /// The actor directly above. None for a root, which stands beneath nothing: fixed when the entry is made.
    above: Option<ActorId>,
    /// The actor's own segment of its path.
    segment: PathSegment,
    /// The seat the actor sits in, or sat in once it has gone.
    seat: SeatNumber,
    /// What the actor's type declares (ADR-0013).
    declared: &'static Declared,
    /// What the actor is relied on for: written as it is made, by its code, and changed as each holder of a proof of it
    /// relies on it or ends (ADR-0054).
    relies: Relies,
}

/// What the view keeps of an effect.
pub enum Record {
    /// An actor of the type `declared` describes was made at `segment`, beneath `above` where it is not a root, in
    /// `seat`.
    Made { above: Option<ActorId>, segment: PathSegment, seat: SeatNumber, declared: &'static Declared },
    /// The actor ended.
    Ended,
    /// The actor runs code whose type `declared` declares from now on, as it moved onto its kind's head (ADR-0054).
    Moved { declared: &'static Declared },
    /// The actor, a guest, is relied on for this by one more holder (ADR-0054).
    Relied(Relying),
    /// The actor, a guest, is relied on for this by one fewer holder, which has ended (ADR-0054).
    Unrelied(Relying),
    /// The actor relies on the guest `on` stands for for `relying` from now on, as its seat holds it (ADR-0054).
    Relies { on: ActorId, relying: Relying },
    /// The actor relies on the guest `on` stands for for nothing from now on, as that guest has ended and its seat
    /// dropped what it held of it (ADR-0054).
    Unholds { on: ActorId },
}

impl Entry {
    /// The actor directly above, or none for a root.
    pub(super) const fn above(&self) -> Option<ActorId> {
        self.above
    }

    /// The actor's own segment of its path.
    pub(super) const fn segment(&self) -> &PathSegment {
        &self.segment
    }

    /// The seat the actor sits in, or sat in.
    pub(super) const fn seat(&self) -> SeatNumber {
        self.seat
    }

    /// What the actor's type declares.
    pub(super) const fn declared(&self) -> &'static Declared {
        self.declared
    }

    /// What the actor, the one `id` stands for, is relied on for (ADR-0054), whose holders `table` names.
    pub(super) fn relied<'t>(&'t self, id: ActorId, table: &'t dyn Table) -> Relied<'t> {
        if self.declared.moves() {
            Relied::Guest { on: id, reliances: self.relies.reliances(), table }
        } else {
            Relied::Native
        }
    }

    /// The entry as it is kept once its actor has ended, only to name it: what it was relied on for is let go of.
    fn ended(self) -> Self {
        Self { relies: Relies::Nothing, ..self }
    }
}

impl View for Actors {
    type Shard = Standing;
    type Record = Record;

    fn takes<'a>(effect: &'a Effect, _: &'a Context) -> impl Iterator<Item = (u64, Record)> + 'a {
        record(effect).into_iter()
    }

    /// # Panics
    ///
    /// Panics when an actor is made under an id the table already holds (ADR-0008). A parent refuses a key it has
    /// used before it asks, so that is two paths with one id or a fault in the engine, and neither has a way on.
    fn fold(shard: &mut Standing, key: u64, record: Record, _: &[Arena]) {
        match record {
            Record::Made { above, segment, seat, declared } => {
                if declared.moves() {
                    shard.guests.entry(declared.name().clone()).or_default().insert(key);
                }
                let relies = Relies::of(declared);
                let held = shard.live.insert(key, Entry { above, segment, seat, declared, relies });
                assert!(
                    held.is_none(),
                    "actor table: an actor was made under the id {key:#018x}, which is already held"
                );
            }
            Record::Ended => {
                shard.holding.remove(&key);
                if let Some(entry) = shard.live.remove(&key) {
                    shard.unlist(key, entry.declared);
                    shard.ended.keep(key, entry.ended());
                }
            }
            // A reliance on an actor the table does not hold, ended or never made, is let go of, and a native actor
            // is relied on for nothing.
            Record::Relied(relying) => {
                if let Some(entry) = shard.live.get_mut(&key) {
                    entry.relies.relied(relying);
                }
            }
            Record::Unrelied(relying) => {
                if let Some(entry) = shard.live.get_mut(&key) {
                    entry.relies.unrelied(relying);
                }
            }
            // What an actor that has ended relied on was let go of with it.
            Record::Relies { on, relying } => {
                if shard.live.contains_key(&key) {
                    shard.holding.entry(key).or_default().push((on, relying));
                }
            }
            // An actor that holds nothing more has no row, as one that never relied on a guest has none.
            Record::Unholds { on } => {
                if let Some(held) = shard.holding.get_mut(&key) {
                    held.retain(|&(guest, _)| guest != on);
                    if held.is_empty() {
                        shard.holding.remove(&key);
                    }
                }
            }
            // An actor that ended in the step it moved in is kept as it was.
            Record::Moved { declared } => {
                if let Some(entry) = shard.live.get_mut(&key) {
                    entry.declared = declared;
                }
            }
        }
    }
}

/// The key and record the view keeps of `effect`, or none for an effect it does not fold.
fn record(effect: &Effect) -> Option<(u64, Record)> {
    let by = effect.by();
    let seat = effect.seated().seat;
    let (id, record) = match effect.what() {
        What::Root { from } => {
            (by, Record::Made { above: None, segment: from.singleton(), seat, declared: from.declared() })
        }
        What::RootInstanced { from, key } => {
            (by, Record::Made { above: None, segment: from.instanced(key), seat, declared: from.declared() })
        }
        What::Failed(_) | What::Close => (by, Record::Ended),
        What::Moved { declared } => (by, Record::Moved { declared }),
        What::Relied { on, relying } => (*on, Record::Relied(*relying)),
        What::Unrelied { on, relying } => (*on, Record::Unrelied(*relying)),
        What::Holding { on, relying } => (by, Record::Relies { on: *on, relying: *relying }),
        What::Unholding { on } => (by, Record::Unholds { on: *on }),
        _ => {
            let (child, segment) = spawned(effect)?;
            let declared = made_from(effect)?;

            (child.id, Record::Made { above: Some(by), segment, seat: child.seat, declared })
        }
    };

    Some((id.bits(), record))
}

/// What the type of the child `effect` stands up declares, or none for an effect that stands up no child.
const fn made_from(effect: &Effect) -> Option<&'static Declared> {
    match effect.what() {
        What::Spawn { from, .. } | What::SpawnInstanced { from, .. } => Some(from.declared()),
        _ => None,
    }
}
