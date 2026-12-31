//! The store's index: its entries, names, and holds, and how a check-in is fitted into its budget (ADR-0039).

use crate::record::{Record, Recorded};
use crate::{Binary, DEFAULT_LIST_LIMIT, Entry, Held, LaunchCopy, ListStored, StoreName, Stored, StoredShown};
use aethereal_actor::ErasedActorRef;
use aethereal_data::Bound;
use aethereal_data::Digest;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// One entry an actor holds.
#[derive(Bound)]
struct Holding {
    holder: ErasedActorRef,
    hash: Digest,
}

/// What a check-in came to, once fitted into the budget.
pub enum Admitted {
    /// It is in, and these entries were pruned to make room.
    Stored {
        /// Whether its bytes were not already in the store.
        fresh: bool,
        /// The entries pruned, least recently used first.
        pruned: Vec<Digest>,
    },
    /// It does not fit, even with every entry it may prune gone: nothing changed.
    Full,
}

/// What a launch copy is named for: a name pointing at its entry, or, when none does, its hash.
pub enum CopyName {
    /// The name.
    Named(StoreName),
    /// The hash, which no name points at.
    Hash(Digest),
}

impl CopyName {
    /// The name of the launch copy numbered `launch`.
    pub fn copy(&self, launch: u64) -> LaunchCopy {
        match self {
            Self::Named(name) => LaunchCopy::named(name, launch),
            Self::Hash(hash) => LaunchCopy::hashed(hash, launch),
        }
    }
}

/// What a launch found in the index.
pub enum Launchable {
    /// The entry is held for the asker.
    Held {
        /// The entry.
        hash: Digest,
        /// The name its launch copy is given.
        name: CopyName,
    },
    /// No entry of that name or hash: nothing is held.
    NotStored,
}

/// The store's index, rebuilt from the records as it begins: each entry's record by its hash, each name's hash, and
/// the holds, which are never written.
#[derive(Bound)]
pub struct Shelves {
    entries: BTreeMap<Digest, Record>,
    names: BTreeMap<StoreName, Digest>,
    /// Each entry each live actor holds, once each.
    holds: Vec<Holding>,
    /// The count the next check-in or hold takes.
    next_count: u64,
}

impl Shelves {
    /// The index of `entries` and `names`, as a recount found them: a name pointing at no entry is dropped, and counts
    /// carry on from the highest a record holds.
    pub fn rebuilt(entries: Vec<Recorded>, mut names: BTreeMap<StoreName, Digest>) -> Self {
        let entries: BTreeMap<Digest, Record> =
            entries.into_iter().map(|Recorded { hash, record }| (hash, record)).collect();
        names.retain(|_, hash| entries.contains_key(hash));
        let next_count = entries.values().map(Record::last_count).max().map_or(0, |last| last + 1);

        Self { entries, names, holds: Vec::new(), next_count }
    }

    /// Takes the next count.
    fn count(&mut self) -> u64 {
        let count = self.next_count;
        self.next_count += 1;

        count
    }

    /// Every entry, the last checked in first.
    pub fn stored(&self, list: ListStored) -> Stored {
        let show = list.show.unwrap_or_default();
        let limit = usize::try_from(list.limit.unwrap_or(DEFAULT_LIST_LIMIT)).unwrap_or(usize::MAX);
        let mut listed: Vec<(&Digest, &Record)> = self
            .entries
            .iter()
            .filter(|(hash, record)| match show {
                StoredShown::All => true,
                StoredShown::Kept => record.pinned || self.is_named(**hash) || self.is_held(**hash),
            })
            .collect();
        listed.sort_by_key(|(_, record)| Reverse(record.checked_in));
        let skip = usize::try_from(list.skip.unwrap_or(0)).unwrap_or(usize::MAX);
        let omitted = listed.len().saturating_sub(skip).saturating_sub(limit);
        let omitted = u32::try_from(omitted).unwrap_or(u32::MAX);
        let entries = listed
            .into_iter()
            .skip(skip)
            .take(limit)
            .map(|(hash, record)| Entry {
                hash: *hash,
                names: self.names_of(*hash),
                bytes: record.bytes,
                pinned: record.pinned,
                held: self.is_held(*hash),
            })
            .collect();

        Stored { entries, omitted }
    }

    /// The names pointing at `hash`, in order.
    fn names_of(&self, hash: Digest) -> Vec<StoreName> {
        self.names.iter().filter(|(_, named)| **named == hash).map(|(name, _)| name.clone()).collect()
    }

    /// Whether a name points at `hash`.
    fn is_named(&self, hash: Digest) -> bool {
        self.names.values().any(|named| *named == hash)
    }

    /// Whether an actor holds `hash`.
    fn is_held(&self, hash: Digest) -> bool {
        self.holds.iter().any(|holding| holding.hash == hash)
    }

    /// Whether `hash` may be pruned: no name points at it, and it is neither pinned, held, nor in `protected`.
    fn is_prunable(&self, hash: Digest, record: &Record, protected: &BTreeSet<Digest>) -> bool {
        let is_kept = record.pinned || self.is_named(hash) || self.is_held(hash) || protected.contains(&hash);

        !is_kept
    }

    /// Pins the entry `binary` names, or clears its pin, as `pinned` says, and answers its hash: none when nothing is
    /// stored by it.
    pub fn set_pin(&mut self, binary: &Binary, pinned: bool) -> Option<Digest> {
        let hash = self.find(binary)?;
        self.entries.get_mut(&hash)?.pinned = pinned;

        Some(hash)
    }

    /// Holds `hash` for `holder` until it ends, counting it as a use.
    pub fn hold(&mut self, hash: Digest, holder: ErasedActorRef) -> Held {
        let count = self.next_count;
        let Some(record) = self.entries.get_mut(&hash) else {
            return Held::NotStored;
        };
        record.used = count;
        self.next_count += 1;
        let is_holding = self.holds.iter().any(|holding| holding.holder == holder && holding.hash == hash);
        if !is_holding {
            self.holds.push(Holding { holder, hash });
        }

        Held::Done
    }

    /// Counts `hash` as used without holding it, when the store holds it.
    pub fn touch(&mut self, hash: Digest) {
        let count = self.next_count;
        let Some(record) = self.entries.get_mut(&hash) else {
            return;
        };
        record.used = count;
        self.next_count += 1;
    }

    /// The entry `binary` names: none when the store holds no entry of that name or hash.
    pub fn find(&self, binary: &Binary) -> Option<Digest> {
        match binary {
            Binary::Named(name) => self.names.get(name).copied(),
            Binary::Hash(hash) => self.entries.contains_key(hash).then_some(*hash),
        }
    }

    /// Holds the entry `binary` names for `holder` until it ends, counting it as a use, as [`Shelves::hold`] does, and
    /// names its launch copy: by the name asked, or for a hash, the first name pointing at it in the order of their
    /// bytes, or its first 12 hexadecimal digits when none does.
    pub fn launch(&mut self, binary: &Binary, holder: ErasedActorRef) -> Launchable {
        let found = match binary {
            Binary::Named(name) => self.names.get(name).map(|hash| (*hash, CopyName::Named(name.clone()))),
            Binary::Hash(hash) => Some((*hash, self.launch_name(*hash))),
        };
        let Some((hash, name)) = found else {
            return Launchable::NotStored;
        };
        match self.hold(hash, holder) {
            Held::Done => Launchable::Held { hash, name },
            Held::NotStored => Launchable::NotStored,
        }
    }

    /// The name of a launch copy of `hash` asked by its hash: the first name pointing at it, or its first 12
    /// hexadecimal digits when none does.
    fn launch_name(&self, hash: Digest) -> CopyName {
        let named = self.names.iter().find(|(_, named)| **named == hash);
        match named {
            Some((name, _)) => CopyName::Named(name.clone()),
            None => CopyName::Hash(hash),
        }
    }

    /// Lets go of every hold of `holder`, which has ended.
    pub fn ended(&mut self, holder: ErasedActorRef) {
        self.holds.retain(|holding| holding.holder != holder);
    }

    /// Fits the check-in of `bytes` bytes of `hash` under `name` within `most_bytes`: it takes the next count, its
    /// name moves to it, and the entries it may prune (none in `protected`) go, the least recently used first, until
    /// the store is within its budget. Bytes already in the store always fit, as they add none; new bytes that do not
    /// fit change nothing.
    pub fn admit(
        &mut self,
        hash: Digest,
        bytes: u64,
        name: StoreName,
        most_bytes: u64,
        protected: &BTreeSet<Digest>,
    ) -> Admitted {
        let fresh = !self.entries.contains_key(&hash);
        let count = self.count();
        let pinned = self.entries.get(&hash).is_some_and(|record| record.pinned);
        let record = Record { bytes, checked_in: count, used: count, pinned };
        self.entries.insert(hash, record);
        let moved_from = self.names.insert(name.clone(), hash);
        let pruned = self.least_used_beyond(most_bytes, protected);
        let total = self.total_bytes() - pruned.iter().map(|(_, bytes)| bytes).sum::<u64>();
        let overflows = total > most_bytes;
        let refused = fresh && overflows;
        if refused {
            self.entries.remove(&hash);
            match moved_from {
                Some(previous) => self.names.insert(name, previous),
                None => self.names.remove(&name),
            };
            return Admitted::Full;
        }
        for (gone, _) in &pruned {
            self.entries.remove(gone);
        }

        Admitted::Stored { fresh, pruned: pruned.into_iter().map(|(hash, _)| hash).collect() }
    }

    /// The prunable entries, least recently used first, with their sizes, that bring the store within `most_bytes`
    /// once gone: every prunable entry when even that does not.
    fn least_used_beyond(&self, most_bytes: u64, protected: &BTreeSet<Digest>) -> Vec<(Digest, u64)> {
        let mut prunable: Vec<(&Digest, &Record)> =
            self.entries.iter().filter(|(hash, record)| self.is_prunable(**hash, record, protected)).collect();
        prunable.sort_by_key(|(_, record)| record.used);
        let mut total = self.total_bytes();
        let mut chosen = Vec::new();
        for (hash, record) in prunable {
            if total <= most_bytes {
                break;
            }
            total -= record.bytes;
            chosen.push((*hash, record.bytes));
        }

        chosen
    }

    /// How many bytes every entry holds together.
    fn total_bytes(&self) -> u64 {
        self.entries.values().map(|record| record.bytes).sum()
    }

    /// The records of `hashes` still in the store, to write.
    pub fn records(&self, hashes: &BTreeSet<Digest>) -> Vec<Recorded> {
        hashes
            .iter()
            .filter_map(|hash| self.entries.get(hash).map(|record| Recorded { hash: *hash, record: *record }))
            .collect()
    }

    /// Every name, and its hash, to write.
    pub const fn names(&self) -> &BTreeMap<StoreName, Digest> {
        &self.names
    }
}
