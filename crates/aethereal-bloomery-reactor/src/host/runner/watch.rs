//! Reactive query subscriptions and same-state query caching for [`ViewRunner`] (ADR-0065).

use super::{ViewRunner, Waiting};
use crate::ViewName;
use crate::host::mail::{ViewQueried, ViewUpdated, WatchId};
use aethereal_actor::{Bytes, Fault, ProtocolRef, Turn};
use aethereal_bloomery_journal::Seq;
use aethereal_data::{ActorId, Bound, Digest, KindId, KindKey, Plain, framed_digest};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// Maximum number of active watches registered on a single view's runner.
pub const MOST_WATCHES: usize = 1024;

/// Maximum number of distinct query answers cached for the serving version's current state.
pub const MOST_CACHED_QUERIES: usize = 64;

/// Registers a reactive watch forwarded by [`Reactors`](crate::Reactors), carrying the original subscriber so
/// [`ViewRunner`] watches and pushes [`ViewUpdated`] directly without hopping back through the root.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.reactor.register_watch")]
pub struct RegisterWatch {
    /// Original subscribing actor proven to handle [`ViewUpdated`].
    pub subscriber: ProtocolRef<(ViewUpdated,)>,
    /// The query, its bare bytes in the kind the view is asked.
    pub query: Bytes,
}

/// Cancels a reactive watch forwarded by [`Reactors`](crate::Reactors), carrying the original sender's [`ActorId`]
/// so [`ViewRunner`] enforces watch ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.remove_watch")]
pub struct RemoveWatch {
    /// Actor requesting cancellation; must match the watch's owner.
    pub subscriber: ActorId,
    /// Subscription identifier returned in [`ViewWatched::Watching`](crate::ViewWatched::Watching).
    pub watch: WatchId,
}

/// Whether a distinct watched query needs evaluation against the serving view version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum WatchTrigger {
    /// Up to date with the serving version's latest folded state.
    Idle,
    /// Needs evaluation (initial push, after a matching fold, or after a shadow swap).
    Pending,
}

/// The last update state delivered to a watcher, used to suppress redundant [`ViewUpdated`] mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum SentState {
    /// No [`ViewUpdated`] has been sent to this watcher yet.
    Unsent,
    /// Delivered [`ViewQueried::Answer`] with this framed `(kind_key, kind_id, payload)` BLAKE3 digest.
    Answer(Digest),
    /// Delivered [`ViewQueried::Fault`] with this UTF-8 detail BLAKE3 digest.
    QueryFault(Digest),
    /// Delivered [`ViewQueried::Faulted`] when the view itself halted.
    Faulted,
    /// Delivered [`ViewQueried::NotDeployed`] when the view was retired or stopped.
    NotDeployed,
}

/// One registered reactive query subscription on a view's runner.
#[derive(Bound)]
struct WatchEntry {
    /// Unique watch identifier assigned by this runner.
    id: WatchId,
    /// Direct push target proven to accept [`ViewUpdated`].
    subscriber: ProtocolRef<(ViewUpdated,)>,
    /// BLAKE3 digest of the query's bare bytes, indexing `WatchRegistry::groups`.
    query_digest: Digest,
    /// Last delivered update state for answer-digest deduplication.
    last_sent: SentState,
}

/// A deduplicated group of watchers sharing one exact `(query_digest, query)` payload.
#[derive(Bound)]
struct WatchGroup {
    /// Shared query bytes handed to [`ViewWorker`](super::ViewWorker) once for all watchers in this group.
    query: Bytes,
    /// Whether this group needs evaluation on the serving version.
    trigger: WatchTrigger,
    /// Active [`WatchId`]s subscribed to this exact query.
    watchers: Vec<WatchId>,
}

/// Registry of active reactive watches on one [`ViewRunner`], grouped by query digest for deduplicated evaluation.
#[derive(Bound)]
pub struct WatchRegistry {
    /// Next numeric [`WatchId`] to allocate (monotonic across retires).
    next_id: u64,
    /// All active watches keyed by [`WatchId`].
    entries: BTreeMap<WatchId, WatchEntry>,
    /// Deduplicated query groups keyed by query bytes BLAKE3 digest.
    groups: BTreeMap<Digest, WatchGroup>,
    /// Active watch counts per subscriber `ActorId::bits()` so `turn.watch(subscriber)` runs once per subscriber.
    subscribers: BTreeMap<u64, u32>,
}

impl WatchRegistry {
    /// An empty watch registry.
    pub const fn new() -> Self {
        Self { next_id: 0, entries: BTreeMap::new(), groups: BTreeMap::new(), subscribers: BTreeMap::new() }
    }

    /// Registers a watch for `subscriber` on `(query_digest, query)`, watching `subscriber` once on first registration.
    /// Returns `None` if [`MOST_WATCHES`] active watches are already registered on this runner.
    pub fn insert(
        &mut self,
        subscriber: ProtocolRef<(ViewUpdated,)>,
        query: Bytes,
        query_digest: Digest,
        turn: &mut Turn<'_, ViewRunner>,
    ) -> Option<WatchId> {
        if self.entries.len() >= MOST_WATCHES {
            return None;
        }

        let id = WatchId::new(self.next_id);
        self.next_id = self.next_id.saturating_add(1);

        let key = subscriber.id().bits();
        let count = self.subscribers.entry(key).or_insert(0);
        if *count == 0 {
            turn.watch(subscriber);
        }
        *count = count.saturating_add(1);

        self.entries.insert(id, WatchEntry { id, subscriber, query_digest, last_sent: SentState::Unsent });
        match self.groups.get_mut(&query_digest) {
            Some(group) => {
                group.watchers.push(id);
                group.trigger = WatchTrigger::Pending;
            }
            None => {
                self.groups
                    .insert(query_digest, WatchGroup { query, trigger: WatchTrigger::Pending, watchers: vec![id] });
            }
        }

        Some(id)
    }

    /// Cancels `watch` if and only if it belongs to `subscriber`.
    pub fn remove(&mut self, subscriber: ActorId, watch: WatchId) {
        let owned = self.entries.get(&watch).is_some_and(|entry| entry.subscriber.id() == subscriber);
        if !owned {
            return;
        }
        let Some(entry) = self.entries.remove(&watch) else {
            return;
        };

        self.remove_from_group(entry.query_digest, watch);
        self.decrement_subscriber(subscriber.bits());
    }

    /// Removes every watch owned by `subscriber`, called when a watched subscriber ends.
    pub fn remove_subscriber(&mut self, subscriber: ActorId) {
        if self.subscribers.remove(&subscriber.bits()).is_none() {
            return;
        }

        let removed: Vec<(WatchId, Digest)> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.subscriber.id() == subscriber)
            .map(|(&id, entry)| (id, entry.query_digest))
            .collect();
        for (id, query_digest) in removed {
            self.entries.remove(&id);
            self.remove_from_group(query_digest, id);
        }
    }

    /// Marks every watch group pending re-evaluation (after a matching fold or a shadow swap).
    pub fn mark_all_pending(&mut self) {
        for group in self.groups.values_mut() {
            group.trigger = WatchTrigger::Pending;
        }
    }

    /// Whether at least one watch group awaits evaluation on the serving version.
    pub fn has_pending(&self) -> bool {
        self.groups.values().any(|group| group.trigger == WatchTrigger::Pending)
    }

    /// Digests of all watch groups currently pending evaluation.
    pub fn pending_digests(&self) -> Vec<Digest> {
        self.groups
            .iter()
            .filter(|(_, group)| group.trigger == WatchTrigger::Pending)
            .map(|(&digest, _)| digest)
            .collect()
    }

    /// `(query_digest, query)` pairs for all watch groups currently pending evaluation.
    pub fn pending_queries(&self) -> Vec<(Digest, Bytes)> {
        self.groups
            .iter()
            .filter(|(_, group)| group.trigger == WatchTrigger::Pending)
            .map(|(&digest, group)| (digest, group.query.clone()))
            .collect()
    }

    /// Marks `query_digest` idle and fans out [`ViewUpdated`] to every watcher in that group whose `last_sent` differs
    /// from `state`.
    pub fn notify_group(
        &mut self,
        view: ViewName,
        query_digest: Digest,
        seq: Seq,
        answer: &ViewQueried,
        state: SentState,
        turn: &mut Turn<'_, ViewRunner>,
    ) -> Result<(), Fault> {
        let Some(group) = self.groups.get_mut(&query_digest) else {
            return Ok(());
        };
        group.trigger = WatchTrigger::Idle;

        let ids = group.watchers.clone();
        for id in ids {
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            if entry.last_sent == state {
                continue;
            }
            entry.last_sent = state;
            turn.to(entry.subscriber).send(&ViewUpdated { watch: id, view, seq, answer: answer.clone() })?;
        }

        Ok(())
    }

    /// Delivers a terminal or faulted [`ViewQueried`] status to every active watcher whose `last_sent` differs from
    /// `state` and clears all pending triggers.
    pub fn notify_all_terminal(
        &mut self,
        view: ViewName,
        seq: Seq,
        answer: &ViewQueried,
        state: SentState,
        turn: &mut Turn<'_, ViewRunner>,
    ) -> Result<(), Fault> {
        for group in self.groups.values_mut() {
            group.trigger = WatchTrigger::Idle;
        }
        for entry in self.entries.values_mut() {
            if entry.last_sent == state {
                continue;
            }
            entry.last_sent = state;
            turn.to(entry.subscriber).send(&ViewUpdated { watch: entry.id, view, seq, answer: answer.clone() })?;
        }

        Ok(())
    }

    /// Drops every active watch while keeping `next_id` monotonic.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.groups.clear();
        self.subscribers.clear();
    }

    fn remove_from_group(&mut self, query_digest: Digest, watch: WatchId) {
        let Some(group) = self.groups.get_mut(&query_digest) else {
            return;
        };
        group.watchers.retain(|&id| id != watch);
        if group.watchers.is_empty() {
            self.groups.remove(&query_digest);
        }
    }

    fn decrement_subscriber(&mut self, key: u64) {
        let Some(count) = self.subscribers.get_mut(&key) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.subscribers.remove(&key);
        }
    }
}

/// One cached query answer from the serving version for a single query digest.
#[derive(Bound)]
pub struct CachedQueryAnswer {
    /// The key of the answer's kind.
    pub kind_key: KindKey,
    /// The id of the answer's kind.
    pub kind_id: KindId,
    /// Shared immutable blob handle to the answer's bare bytes.
    pub payload: Bytes,
    /// Framed BLAKE3 digest of `(kind_key, kind_id, payload)`.
    pub answer_digest: Digest,
}

/// Bounded same-state query cache for the serving view version.
#[derive(Bound)]
pub enum QueryCache {
    /// No answers cached.
    Empty,
    /// Cached answers produced by the serving version `generation` since its last matching fold or swap.
    Populated { generation: u64, entries: BTreeMap<Digest, CachedQueryAnswer> },
}

impl QueryCache {
    /// Looks up a cached answer for `(generation, query_digest)`.
    pub fn get(&self, generation: u64, query_digest: Digest) -> Option<&CachedQueryAnswer> {
        let Self::Populated { generation: cached_generation, entries } = self else {
            return None;
        };
        if *cached_generation != generation {
            return None;
        }

        entries.get(&query_digest)
    }

    /// Stores `answer` for `(generation, query_digest)`, respecting [`MOST_CACHED_QUERIES`].
    pub fn insert(&mut self, generation: u64, query_digest: Digest, answer: CachedQueryAnswer) {
        match self {
            Self::Populated { generation: cached_generation, entries } if *cached_generation == generation => {
                if entries.len() < MOST_CACHED_QUERIES || entries.contains_key(&query_digest) {
                    entries.insert(query_digest, answer);
                }
            }
            Self::Empty | Self::Populated { .. } => {
                let mut entries = BTreeMap::new();
                entries.insert(query_digest, answer);
                *self = Self::Populated { generation, entries };
            }
        }
    }

    /// Invalidates all cached answers.
    pub fn clear(&mut self) {
        *self = Self::Empty;
    }
}

/// Whether an in-flight query slot was dispatched for a pending watch group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum WatchDispatch {
    /// Only one-shot callers; do not update any watch group on completion.
    None,
    /// Also satisfies the pending watch group for `query_digest`.
    Group,
}

/// One deduplicated query dispatched in a [`QueryBatch`](super::QueryBatch) to the serving [`ViewWorker`](super::ViewWorker).
#[derive(Bound)]
pub struct InflightQuery {
    /// BLAKE3 digest of the query bytes.
    pub query_digest: Digest,
    /// One-shot [`QueryView`](crate::QueryView) callers waiting on this exact query, in arrival order.
    pub waiters: Vec<Waiting>,
    /// Whether this query also satisfies a pending watch group for `query_digest`.
    pub watch_group: WatchDispatch,
}

/// Whether a completed log page modified the view's folded state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldImpact {
    /// Zero entries on the page matched `SUBSCRIBES`; view state is unchanged.
    Unchanged,
    /// One or more matching entries folded into the view instance.
    Changed,
}

/// Whether [`ViewRunner`] dispatched a [`QueryBatch`](super::QueryBatch) to its live [`ViewWorker`](super::ViewWorker).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatched {
    /// Worker is now running a query batch.
    Sent,
    /// Everything was served from cache or nothing needed worker execution; worker remains idle.
    Idle,
}

/// Computes the deduplication [`SentState`] for `reply`.
pub fn sent_state_of(reply: &ViewQueried, turn: &Turn<'_, ViewRunner>) -> SentState {
    match reply {
        ViewQueried::Answer { kind_key, kind_id, payload } => {
            SentState::Answer(framed_digest(*kind_key, *kind_id, turn.read(payload)))
        }
        ViewQueried::Fault { detail } => SentState::QueryFault(Digest::of(turn.read_utf8(detail).as_bytes())),
        ViewQueried::Faulted => SentState::Faulted,
        ViewQueried::NotDeployed => SentState::NotDeployed,
    }
}
