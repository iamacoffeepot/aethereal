//! The modules an executor keeps compiled, by their bundle's digest: at most so many, the one used longest ago let go
//! to make room (ADR-0064).

use aethereal_data::Digest;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use wasmtime::Module;

/// The compiled modules, by digest, each stamped with when it was last used.
pub struct ModuleCache {
    most: NonZeroUsize,
    entries: HashMap<Digest, Cached>,
    /// The stamp the next use takes. An atomic, as a hit is read under a shared lock by every job that starts a run,
    /// apart from any mail, and stamps the module it found without taking the lock to write.
    clock: AtomicU64,
}

/// A module kept, and the stamp of its last use: an atomic for the same reason as the clock.
struct Cached {
    module: Module,
    used: AtomicU64,
}

impl ModuleCache {
    /// No module, and room for `most`.
    pub fn new(most: NonZeroUsize) -> Self {
        Self { most, entries: HashMap::new(), clock: AtomicU64::new(0) }
    }

    /// The module of the bundle `digest` names, stamped as used now: a clone that shares its compiled code.
    pub fn get(&self, digest: &Digest) -> Option<Module> {
        let cached = self.entries.get(digest)?;
        cached.used.store(self.tick(), Ordering::Relaxed);

        Some(cached.module.clone())
    }

    /// Keeps `module` as the bundle `digest`'s, letting go of the one used longest ago when full, and answers with the
    /// module kept, and the one let go, for its caller to drop once it lets the lock on the cache go: one another job
    /// compiled and kept first wins, so every run of the bundle shares it.
    pub fn insert(&mut self, digest: Digest, module: Module) -> (Module, Option<Module>) {
        if let Some(kept) = self.get(&digest) {
            return (kept, None);
        }

        let oldest = self
            .entries
            .iter()
            .min_by_key(|(_, cached)| cached.used.load(Ordering::Relaxed))
            .map(|(digest, _)| *digest);
        let evicted = match oldest {
            Some(oldest) if self.entries.len() >= self.most.get() => self.entries.remove(&oldest),
            _ => None,
        };
        self.entries.insert(digest, Cached { module: module.clone(), used: AtomicU64::new(self.tick()) });

        (module, evicted.map(|cached| cached.module))
    }

    /// The next stamp.
    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmtime::Engine;

    /// A module of no code, compiled with `engine`.
    fn empty(engine: &Engine) -> Module {
        let Ok(module) = Module::new(engine, b"\0asm\x01\0\0\0") else {
            panic!("an empty module compiles");
        };
        module
    }

    #[test]
    fn a_full_cache_lets_go_of_the_module_used_longest_ago() {
        // Catches eviction of the module inserted first, whatever was used since, which recompiles the bundle a burst
        // of runs keeps using, and a cache that grows past its bound.
        let engine = Engine::default();
        let [first, second, third] = [b"first", b"secnd", b"third"].map(|bytes| Digest::of(bytes));
        let Some(most) = NonZeroUsize::new(2) else {
            panic!("two is not zero");
        };
        let mut cache = ModuleCache::new(most);
        let (_, none) = cache.insert(first, empty(&engine));
        assert!(none.is_none());
        cache.insert(second, empty(&engine));
        assert!(cache.get(&first).is_some());
        let (_, evicted) = cache.insert(third, empty(&engine));
        assert!(evicted.is_some());
        assert!(cache.get(&first).is_some());
        assert!(cache.get(&second).is_none());
        assert!(cache.get(&third).is_some());
    }
}
