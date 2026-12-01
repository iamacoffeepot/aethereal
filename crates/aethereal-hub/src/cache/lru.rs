//! In-memory LRU index for the hub's build cache: owned by the single [`BuildCache`](super::BuildCache) actor so
//! concurrent HTTP uploads and downloads never race on eviction or metadata.

use super::key::CHECK_KEY;
use aethereal_data::Plain;
use std::collections::BTreeMap;

/// One tracked entry in [`LruIndex`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct Entry {
    bytes: u64,
    seq: u64,
}

/// Least-recently-used size index over relative cache keys.
#[derive(Debug, Default, Plain)]
pub struct LruIndex {
    entries: BTreeMap<String, Entry>,
    order: BTreeMap<u64, String>,
    total_bytes: u64,
    next_seq: u64,
}

impl LruIndex {
    /// Seeds the index from a startup disk scan (oldest-first) and returns any keys exceeding `limit` that should be
    /// evicted on disk.
    pub fn seed(&mut self, scanned: Vec<(String, u64)>, limit: u64) -> Vec<String> {
        for (key, bytes) in scanned {
            if !self.entries.contains_key(&key) {
                self.record(key, bytes);
            }
        }

        self.evict_over(limit, None)
    }

    /// Inserts or updates `key` with size `bytes`, marks it most-recently-used, and returns any oldest keys evicted to
    /// keep `total_bytes <= limit` (never evicting `key` itself or the `.sccache_check` sentinel).
    pub fn put(&mut self, key: String, bytes: u64, limit: u64) -> Vec<String> {
        let protected = key.clone();
        self.record(key, bytes);

        self.evict_over(limit, Some(protected.as_str()))
    }

    /// Marks `key` as most-recently-used if it is currently tracked.
    pub fn touch(&mut self, key: &str) {
        let Some(existing) = self.entries.get_mut(key) else {
            return;
        };
        let old_seq = existing.seq;
        let seq = self.next_seq;
        self.next_seq += 1;
        existing.seq = seq;
        self.order.remove(&old_seq);
        self.order.insert(seq, key.to_owned());
    }

    /// Removes `key` from the index (e.g. if it disappeared on disk).
    pub fn remove(&mut self, key: &str) {
        let Some(old) = self.entries.remove(key) else {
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

    fn record(&mut self, key: String, bytes: u64) {
        if let Some(old) = self.entries.remove(&key) {
            self.order.remove(&old.seq);
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.insert(key.clone(), Entry { bytes, seq });
        self.order.insert(seq, key);
    }

    fn evict_over(&mut self, limit: u64, protect: Option<&str>) -> Vec<String> {
        let mut evicted = Vec::new();
        while self.total_bytes > limit {
            let candidate = self
                .order
                .iter()
                .find(|(_, key)| key.as_str() != CHECK_KEY && protect != Some(key.as_str()))
                .map(|(seq, key)| (*seq, key.clone()));
            let Some((seq, key)) = candidate else {
                break;
            };
            self.order.remove(&seq);
            if let Some(entry) = self.entries.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
                evicted.push(key);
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
        // Catches LRU failing to update recency on `touch`, evicting `.sccache_check`, or exceeding `limit`.
        let mut lru = LruIndex::default();
        assert!(lru.put(String::from(CHECK_KEY), 13, 100).is_empty());
        assert!(lru.put(String::from("a/b/c/1"), 40, 100).is_empty());
        assert!(lru.put(String::from("a/b/c/2"), 40, 100).is_empty());
        assert_eq!(lru.total_bytes(), 93);

        // Touch `1` so `2` becomes the oldest evictable entry.
        lru.touch("a/b/c/1");
        let evicted = lru.put(String::from("a/b/c/3"), 40, 100);
        assert_eq!(evicted, vec![String::from("a/b/c/2")]);
        assert_eq!(lru.total_bytes(), 93);
        assert!(lru.entries.contains_key(CHECK_KEY));
        assert!(lru.entries.contains_key("a/b/c/1"));
        assert!(lru.entries.contains_key("a/b/c/3"));
    }
}
