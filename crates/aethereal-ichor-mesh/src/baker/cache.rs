//! Content-addressed GDSF (Greedy-Dual-Size-Frequency) cache of baked meshes.

use crate::{BakedForm, Detail};
use aethereal_data::{Digest, Plain};
use std::collections::BTreeMap;

/// Default byte budget for [`BakerConfig::cache_bytes`](super::BakerConfig::cache_bytes): 128 MiB.
pub const DEFAULT_CACHE_BYTES: u64 = 128 * 1024 * 1024;

/// Canonical, hashable representation of [`Detail`] for cache lookup and in-flight coalescing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Plain)]
pub struct DetailKey {
    cell_meters_bits: u32,
    halvings: u8,
}

impl DetailKey {
    /// Builds a canonical key from `detail`, normalizing `-0.0` to `+0.0`.
    #[must_use]
    pub const fn from_detail(detail: Detail) -> Self {
        const SIGN_BIT: u32 = 1 << 31;
        let bits = detail.cell_meters.to_bits();
        let cell_meters_bits = if (bits & !SIGN_BIT) == 0 {
            0
        } else {
            bits
        };
        Self { cell_meters_bits, halvings: detail.halvings }
    }
}

/// Content-addressed key identifying a bake request without reading blob contents.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Plain)]
pub enum BakeKey {
    /// A form with its worn sculpts and detail level.
    Form { form: Digest, sculpts: Vec<Digest>, detail: DetailKey },
    /// A terrain ground mesh.
    Ground { terrain: Digest },
}

/// One cached baked form together with its GDSF accounting.
#[derive(Debug, Clone)]
struct CacheEntry {
    form: BakedForm,
    size_bytes: u64,
    cost: u64,
    hits: u64,
    priority: f64,
    sequence: u64,
}

/// Content-addressed GDSF cache bounding retained baked meshes by their total blob bytes.
///
/// Eviction minimizes `clock + (hits * cost) / max(size_bytes, 1)`, advancing the aging `clock` to each evicted
/// entry's priority so high-hit stale entries eventually yield to newer work.
#[derive(Debug, Clone)]
pub struct BakeCache {
    entries: BTreeMap<BakeKey, CacheEntry>,
    used_bytes: u64,
    max_bytes: u64,
    clock: f64,
    sequence: u64,
}

impl Default for BakeCache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_BYTES)
    }
}

impl BakeCache {
    /// Creates an empty cache capped at `max_bytes` (`0` disables caching).
    #[must_use]
    pub fn new(max_bytes: u64) -> Self {
        Self { entries: BTreeMap::new(), used_bytes: 0, max_bytes, clock: 0.0, sequence: 0 }
    }

    /// Looks up `key`, updating its GDSF priority and hit count on a hit.
    pub fn get(&mut self, key: &BakeKey) -> Option<BakedForm> {
        let entry = self.entries.get_mut(key)?;
        entry.hits = entry.hits.saturating_add(1);
        entry.priority = gdsf_priority(self.clock, entry.hits, entry.cost, entry.size_bytes);
        self.sequence = self.sequence.saturating_add(1);
        entry.sequence = self.sequence;

        Some(entry.form.clone())
    }

    /// Inserts a completed bake of `size_bytes` and `cost` slabs, evicting lowest-priority entries as needed.
    ///
    /// Returns `false` without evicting anything when caching is disabled (`max_bytes == 0`) or `size_bytes` alone
    /// exceeds `max_bytes`.
    pub fn insert(&mut self, key: BakeKey, form: BakedForm, size_bytes: u64, cost: u64) -> bool {
        if self.max_bytes == 0 || size_bytes > self.max_bytes {
            return false;
        }

        if let Some(previous) = self.entries.remove(&key) {
            self.used_bytes = self.used_bytes.saturating_sub(previous.size_bytes);
        }

        while self.used_bytes.saturating_add(size_bytes) > self.max_bytes {
            let Some(victim_key) = self.lowest_priority_key() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&victim_key) {
                self.used_bytes = self.used_bytes.saturating_sub(evicted.size_bytes);
                self.clock = self.clock.max(evicted.priority);
            }
        }

        let effective_cost = cost.max(1);
        let priority = gdsf_priority(self.clock, 1, effective_cost, size_bytes);
        self.sequence = self.sequence.saturating_add(1);
        let entry = CacheEntry { form, size_bytes, cost: effective_cost, hits: 1, priority, sequence: self.sequence };
        self.entries.insert(key, entry);
        self.used_bytes = self.used_bytes.saturating_add(size_bytes);

        true
    }

    /// Drops every cached entry and resets byte accounting.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.used_bytes = 0;
        self.clock = 0.0;
        self.sequence = 0;
    }

    /// Number of entries currently cached.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total blob bytes currently pinned by cached entries.
    #[must_use]
    pub const fn used_bytes(&self) -> u64 {
        self.used_bytes
    }

    /// Configured byte budget.
    #[must_use]
    pub const fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Current GDSF aging clock `L`.
    #[must_use]
    pub const fn clock(&self) -> f64 {
        self.clock
    }

    /// Key of the entry with the lowest `(priority, sequence)`.
    fn lowest_priority_key(&self) -> Option<BakeKey> {
        self.entries
            .iter()
            .min_by(|(_, left), (_, right)| {
                left.priority.total_cmp(&right.priority).then_with(|| left.sequence.cmp(&right.sequence))
            })
            .map(|(key, _)| key.clone())
    }
}

#[expect(clippy::cast_precision_loss, reason = "GDSF eviction heuristic uses f64 priority over hit/cost/size ratios")]
fn gdsf_priority(clock: f64, hits: u64, cost: u64, size_bytes: u64) -> f64 {
    clock + (hits as f64 * cost as f64) / (size_bytes.max(1) as f64)
}

#[cfg(test)]
mod tests {
    use super::{BakeCache, BakeKey, DetailKey};
    use crate::{BakedForm, Detail};
    use aethereal_data::Digest;
    use aethereal_math::Aabb;

    fn key(tag: &[u8]) -> BakeKey {
        BakeKey::Form {
            form: Digest::of(tag),
            sculpts: Vec::new(),
            detail: DetailKey::from_detail(Detail { cell_meters: 0.02, halvings: 1 }),
        }
    }

    fn baked(tag: &[u8]) -> BakedForm {
        BakedForm { key: Digest::of(tag), bounds: Aabb::EMPTY, parts: Vec::new() }
    }

    #[test]
    fn detail_key_normalizes_negative_zero() {
        // Catches `-0.0` and `+0.0` cell sizes missing each other in cache lookup.
        let pos = DetailKey::from_detail(Detail { cell_meters: 0.0, halvings: 2 });
        let neg = DetailKey::from_detail(Detail { cell_meters: -0.0, halvings: 2 });
        assert_eq!(pos, neg);
    }

    #[test]
    fn zero_budget_disables_caching() {
        // Catches a zero byte budget still retaining blobs or panicking on eviction.
        let mut cache = BakeCache::new(0);
        let k = key(b"disabled");
        assert!(!cache.insert(k.clone(), baked(b"disabled"), 64, 1));
        assert!(cache.is_empty());
        assert_eq!(cache.used_bytes(), 0);
        assert!(cache.get(&k).is_none());
    }

    #[test]
    fn hit_returns_cached_form_and_miss_returns_none() {
        // Catches lookup failing to return an inserted entry or colliding across keys.
        let mut cache = BakeCache::new(1024);
        let first = key(b"a");
        let second = key(b"b");
        assert!(cache.insert(first.clone(), baked(b"a"), 100, 2));
        assert_eq!(cache.get(&first), Some(baked(b"a")));
        assert_eq!(cache.get(&second), None);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.used_bytes(), 100);
    }

    #[test]
    fn oversized_entry_is_skipped_without_evicting_existing_entries() {
        // Catches a single entry larger than `max_bytes` wiping the warm cache before failing to fit.
        let mut cache = BakeCache::new(100);
        let kept = key(b"kept");
        assert!(cache.insert(kept.clone(), baked(b"kept"), 80, 4));
        assert!(!cache.insert(key(b"huge"), baked(b"huge"), 101, 100));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.used_bytes(), 80);
        assert_eq!(cache.get(&kept), Some(baked(b"kept")));
    }

    #[test]
    fn gdsf_keeps_expensive_compact_entry_over_cheap_large_entry() {
        // Catches LRU/FIFO eviction dropping a slow-to-bake compact mesh while keeping a huge cheap mesh.
        let mut cache = BakeCache::new(1000);
        let expensive_compact = key(b"compact");
        let cheap_large = key(b"large");
        let newcomer = key(b"new");

        // Priority: compact = 20 / 100 = 0.20; large = 1 / 800 = 0.00125.
        assert!(cache.insert(expensive_compact.clone(), baked(b"compact"), 100, 20));
        assert!(cache.insert(cheap_large.clone(), baked(b"large"), 800, 1));
        assert!(cache.insert(newcomer.clone(), baked(b"new"), 300, 5));

        assert!(cache.get(&expensive_compact).is_some(), "compact high-cost mesh stays");
        assert!(cache.get(&newcomer).is_some(), "newcomer fits after evicting cheap large mesh");
        assert!(cache.get(&cheap_large).is_none(), "cheap large mesh is evicted first");
        assert_eq!(cache.used_bytes(), 400);
        assert!(cache.clock() > 0.0);
    }

    #[test]
    fn aging_clock_evicts_stale_high_hit_entry_over_time() {
        // Catches a pure LFU cache where an old burst of hits pins a stale mesh forever.
        let mut cache = BakeCache::new(200);
        let stale = key(b"stale");
        assert!(cache.insert(stale.clone(), baked(b"stale"), 100, 1));
        // Build up 5 hits: priority = 0 + (6 * 1) / 100 = 0.06.
        for _ in 0..5 {
            assert!(cache.get(&stale).is_some());
        }

        // Stream fresh items that cause repeated evictions and push `clock` above 0.06.
        for index in 0_u32..20 {
            let tag = index.to_le_bytes();
            assert!(cache.insert(key(&tag), baked(&tag), 100, 2));
        }

        assert!(cache.clock() > 0.06, "clock advanced past stale priority: {}", cache.clock());
        assert!(cache.get(&stale).is_none(), "stale high-hit entry was aged out");
        assert!(cache.used_bytes() <= 200);
    }
}
