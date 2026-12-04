//! The modules an executor keeps compiled, by their bundle's digest: at most so many, the one used longest ago let go
//! to make room (ADR-0064, ADR-0065).

use aethereal_data::Digest;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// What an executor compiled, `C`, a module and what it read of the bundle beside it, by the bundle's digest, each
/// used by a job on any compute thread.
///
/// No lock is held while a module compiles: a hit clones what was kept and lets the lock go, and a miss compiles
/// outside it and writes what it compiled in after, dropping whatever that evicts once the lock is let go, so no job
/// waits on a module's code being unmapped.
pub struct Modules<C> {
    /// The cache. Locked, as the jobs that use it run on every compute thread at once, apart from any mail: read by
    /// each, written by one that compiled.
    cache: RwLock<ModuleCache<C>>,
}

impl<C: Clone> Modules<C> {
    /// None kept, and room for `most`.
    pub fn new(most: NonZeroUsize) -> Self {
        Self { cache: RwLock::new(ModuleCache::new(most)) }
    }

    /// What was compiled of the bundle `digest` names, when it is kept.
    pub fn kept(&self, digest: &Digest) -> Option<C> {
        self.read().get(digest)
    }

    /// What was compiled of the bundle `digest` names, whose bytes are `wasm`: kept, or compiled by `compile` and kept;
    /// refused, saying why, when `compile` refuses it.
    pub fn compiled(
        &self,
        digest: Digest,
        wasm: &[u8],
        compile: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<C, String> {
        let kept = self.kept(&digest);
        if let Some(compiled) = kept {
            return Ok(compiled);
        }
        let compiled = compile(wasm)?;
        // The write lock is let go at the end of the statement that takes it, so what is evicted drops outside it.
        let (kept, evicted) = self.write().insert(digest, compiled);
        drop(evicted);

        Ok(kept)
    }

    /// The cache, to read, whatever a thread that panicked holding it left: what is kept is whole.
    fn read(&self) -> RwLockReadGuard<'_, ModuleCache<C>> {
        self.cache.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cache, to write.
    fn write(&self) -> RwLockWriteGuard<'_, ModuleCache<C>> {
        self.cache.write().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What was compiled, by digest, each stamped with when it was last used.
struct ModuleCache<C> {
    most: NonZeroUsize,
    entries: HashMap<Digest, Cached<C>>,
    /// The stamp the next use takes. An atomic, as a hit is read under a shared lock by every job that uses the cache,
    /// apart from any mail, and stamps what it found without taking the lock to write.
    clock: AtomicU64,
}

/// What was kept, and the stamp of its last use: an atomic for the same reason as the clock.
struct Cached<C> {
    compiled: C,
    used: AtomicU64,
}

impl<C: Clone> ModuleCache<C> {
    /// Nothing, and room for `most`.
    fn new(most: NonZeroUsize) -> Self {
        Self { most, entries: HashMap::new(), clock: AtomicU64::new(0) }
    }

    /// What was compiled of the bundle `digest` names, stamped as used now: a clone that shares its compiled code.
    fn get(&self, digest: &Digest) -> Option<C> {
        let cached = self.entries.get(digest)?;
        cached.used.store(self.tick(), Ordering::Relaxed);

        Some(cached.compiled.clone())
    }

    /// Keeps `compiled` as the bundle `digest`'s, letting go of the one used longest ago when full, and answers with
    /// what is kept, and what was let go, for its caller to drop once it lets the lock on the cache go: what another job
    /// compiled and kept first wins, so every use of the bundle shares it.
    fn insert(&mut self, digest: Digest, compiled: C) -> (C, Option<C>) {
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
        self.entries.insert(digest, Cached { compiled: compiled.clone(), used: AtomicU64::new(self.tick()) });

        (compiled, evicted.map(|cached| cached.compiled))
    }

    /// The next stamp.
    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmtime::{Engine, Module};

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
