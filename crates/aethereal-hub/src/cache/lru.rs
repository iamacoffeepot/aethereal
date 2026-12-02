//! In-memory LRU index for the hub's build cache: owned by the single [`BuildCache`](super::BuildCache) actor so
//! concurrent HTTP uploads and downloads never race on eviction or metadata.

use super::key::CHECK_PATH;
use aethereal_data::{FilePath, Plain};
use std::collections::BTreeMap;

/// One tracked entry in [`LruIndex`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct Entry {
    bytes: u64,
    seq: u64,
}

/// Least-recently-used size index over the paths of the cache's entries in `Files`' `Cache` namespace.
#[derive(Debug, Default, Plain)]
pub struct LruIndex {
    entries: BTreeMap<FilePath, Entry>,
    order: BTreeMap<u64, FilePath>,
    total_bytes: u64,
    next_seq: u64,
}

impl LruIndex {
    /// Seeds the index from a listing of the cache, oldest first, leaving any path already tracked as it is, and
    /// returns the paths past `limit` to remove from the cache.
    pub fn seed(&mut self, listed: impl IntoIterator<Item = (FilePath, u64)>, limit: u64) -> Vec<FilePath> {
        for (path, bytes) in listed {
            if !self.entries.contains_key(&path) {
                self.record(path, bytes);
            }
        }

        self.evict_over(limit, None)
    }

    /// Inserts or updates `path` with size `bytes`, marks it most-recently-used, and returns any oldest paths evicted
    /// to keep `total_bytes <= limit` (never evicting `path` itself or the health-check sentinel).
    pub fn put(&mut self, path: FilePath, bytes: u64, limit: u64) -> Vec<FilePath> {
        let protected = path.clone();
        self.record(path, bytes);

        self.evict_over(limit, Some(&protected))
    }

    /// Marks `path` as most-recently-used if it is currently tracked.
    pub fn touch(&mut self, path: &FilePath) {
        let Some(existing) = self.entries.get_mut(path) else {
            return;
        };
        let old_seq = existing.seq;
        let seq = self.next_seq;
        self.next_seq += 1;
        existing.seq = seq;
        self.order.remove(&old_seq);
        self.order.insert(seq, path.clone());
    }

    /// Removes `path` from the index (e.g. if it disappeared from the cache).
    pub fn remove(&mut self, path: &FilePath) {
        let Some(old) = self.entries.remove(path) else {
            return;
        };
        self.order.remove(&old.seq);
        self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
    }

    /// Total bytes currently tracked across all entries.
    #[cfg(test)]
    pub const fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    fn record(&mut self, path: FilePath, bytes: u64) {
        if let Some(old) = self.entries.remove(&path) {
            self.order.remove(&old.seq);
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.insert(path.clone(), Entry { bytes, seq });
        self.order.insert(seq, path);
    }

    fn evict_over(&mut self, limit: u64, protect: Option<&FilePath>) -> Vec<FilePath> {
        let mut evicted = Vec::new();
        while self.total_bytes > limit {
            let candidate = self
                .order
                .iter()
                .find(|(_, path)| **path != CHECK_PATH && protect != Some(*path))
                .map(|(seq, path)| (*seq, path.clone()));
            let Some((seq, path)) = candidate else {
                break;
            };
            self.order.remove(&seq);
            if let Some(entry) = self.entries.remove(&path) {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
                evicted.push(path);
            }
        }

        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_entries_and_preserves_touched_and_sentinel() {
        // Catches LRU failing to update recency on `touch`, evicting the health-check sentinel, or exceeding `limit`.
        let (one, two, three) = (FilePath::new("a/b/c/1"), FilePath::new("a/b/c/2"), FilePath::new("a/b/c/3"));
        let mut lru = LruIndex::default();
        assert!(lru.put(CHECK_PATH, 13, 100).is_empty());
        assert!(lru.put(one.clone(), 40, 100).is_empty());
        assert!(lru.put(two.clone(), 40, 100).is_empty());
        assert_eq!(lru.total_bytes(), 93);

        // Touch `1` so `2` becomes the oldest evictable entry.
        lru.touch(&one);
        let evicted = lru.put(three.clone(), 40, 100);
        assert_eq!(evicted, vec![two]);
        assert_eq!(lru.total_bytes(), 93);
        assert!(lru.entries.contains_key(&CHECK_PATH));
        assert!(lru.entries.contains_key(&one));
        assert!(lru.entries.contains_key(&three));
    }
}
