//! The modules an executor keeps compiled, by their bundle's digest: at most so many, the one used longest ago let go
//! to make room (ADR-0064, ADR-0065).

use aethereal_data::{Digest, Str};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// What an executor compiled, `C`, a module and what it read of the bundle beside it, by the bundle's digest, each
/// used by a job on any compute thread.
///
/// No lock is held while a module compiles: a hit clones what was kept and lets the lock go, and a miss compiles
/// outside it and writes what it compiled in after, dropping whatever that evicts once the lock is let go, so no job
/// waits on a module's code being unmapped. A bundle is compiled once however many jobs miss it together: the first
/// leads its compile, and the rest wait on its end and share what it compiled, or its refusal; when the leader
/// panics, one of them leads again.
pub struct Modules<C> {
    /// The cache. Locked, as the jobs that use it run on every compute thread at once, apart from any mail: read by
    /// each, written by one that compiled.
    cache: RwLock<ModuleCache<C>>,
    /// The bundles being compiled, each by the job leading its compile, with the slot the jobs that missed it since
    /// wait on. Locked, as those jobs run on every compute thread at once, apart from any mail, and a job finds a
    /// bundle's compile or claims it in one step, so that two never both lead it.
    compiling: Mutex<HashMap<Digest, Arc<Slot<C>>>>,
}

impl<C: Clone> Modules<C> {
    /// None kept, and room for `most`.
    #[must_use]
    pub fn new(most: NonZeroUsize) -> Self {
        Self { cache: RwLock::new(ModuleCache::new(most)), compiling: Mutex::new(HashMap::new()) }
    }

    /// What was compiled of the bundle `digest` names, when it is kept.
    pub fn kept(&self, digest: &Digest) -> Option<C> {
        self.read().get(digest)
    }

    /// What was compiled of the bundle `digest` names, whose bytes are `wasm`: kept, or compiled by `compile` and kept;
    /// refused, saying why, when `compile` refuses it. A job that misses while another compiles the bundle waits for
    /// that compile and answers with its answer, and `compile` is not called.
    pub fn compiled(
        &self,
        digest: Digest,
        wasm: &[u8],
        compile: impl FnOnce(&[u8]) -> Result<C, Str>,
    ) -> Result<C, Str> {
        loop {
            let kept = self.kept(&digest);
            if let Some(compiled) = kept {
                return Ok(compiled);
            }

            match self.claim(digest) {
                Claim::Kept(compiled) => return Ok(compiled),
                Claim::Lead(leading) => return self.lead(leading, wasm, compile),
                Claim::Follow(slot) => match slot.wait() {
                    Ended::Answered(answer) => return answer,
                    // The leader panicked compiling: this job tries again, and leads when no other did first.
                    Ended::Panicked => {}
                },
            }
        }
    }

    /// Finds the bundle `digest` names kept, or being compiled, to follow, or claims its compile, to lead.
    fn claim(&self, digest: Digest) -> Claim<'_, C> {
        let mut compiling = self.compiling();

        // Asked again under the lock: a leader that kept the module and let its claim go since this job missed would
        // otherwise be followed by a second compile.
        let kept = self.kept(&digest);
        if let Some(compiled) = kept {
            return Claim::Kept(compiled);
        }

        match compiling.entry(digest) {
            Entry::Occupied(occupied) => Claim::Follow(Arc::clone(occupied.get())),
            Entry::Vacant(vacant) => {
                let slot = Arc::new(Slot::running());
                vacant.insert(Arc::clone(&slot));
                Claim::Lead(Leading { modules: self, digest, slot })
            }
        }
    }

    /// Compiles the bundle `leading` claimed outside every lock, keeps what it compiled, and answers its followers.
    fn lead(
        &self,
        leading: Leading<'_, C>,
        wasm: &[u8],
        compile: impl FnOnce(&[u8]) -> Result<C, Str>,
    ) -> Result<C, Str> {
        let answer = compile(wasm).map(|compiled| {
            // The write lock is let go at the end of the statement that takes it, so what is evicted drops outside it.
            let (kept, evicted) = self.write().insert(leading.digest, compiled);
            drop(evicted);
            kept
        });
        leading.answer(answer.clone());

        answer
    }

    /// How many jobs wait on the compile of the bundle `digest` names, when it is being compiled: what a test waits
    /// for before letting a compile end, so that its followers are certain to have found it.
    #[cfg(test)]
    fn followers(&self, digest: &Digest) -> Option<usize> {
        // The claim holds one handle on the slot and its leader another; each follower holds one more.
        self.compiling().get(digest).map(|slot| Arc::strong_count(slot) - 2)
    }

    /// The cache, to read, whatever a thread that panicked holding it left: what is kept is whole.
    fn read(&self) -> RwLockReadGuard<'_, ModuleCache<C>> {
        self.cache.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cache, to write.
    fn write(&self) -> RwLockWriteGuard<'_, ModuleCache<C>> {
        self.cache.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bundles being compiled, whatever a thread that panicked holding them left: each claim is whole.
    fn compiling(&self) -> MutexGuard<'_, HashMap<Digest, Arc<Slot<C>>>> {
        self.compiling.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a job that missed the cache found under the lock on the bundles being compiled.
enum Claim<'a, C: Clone> {
    /// Kept since it missed.
    Kept(C),
    /// Being compiled by another job, whose end it waits on.
    Follow(Arc<Slot<C>>),
    /// Not being compiled: this job compiles it.
    Lead(Leading<'a, C>),
}

/// One bundle's compile: how it stands, and where its followers wait for it to end.
struct Slot<C> {
    /// Locked and waited on, as its leader and its followers are jobs on different compute threads, apart from any
    /// mail: the followers sleep until the leader ends it.
    state: Mutex<Compile<C>>,
    ended: Condvar,
}

/// How a bundle's compile stands.
enum Compile<C> {
    /// Its leader is compiling it.
    Running,
    Ended(Ended<C>),
}

/// How a bundle's compile ended.
#[derive(Clone)]
enum Ended<C> {
    /// Compiled and kept, or refused, saying why.
    Answered(Result<C, Str>),
    /// Its leader panicked: nothing was compiled, and a follower tries again.
    Panicked,
}

impl<C: Clone> Slot<C> {
    /// A compile its leader has begun.
    fn running() -> Self {
        Self { state: Mutex::new(Compile::Running), ended: Condvar::new() }
    }

    /// How the compile ended, once it has.
    fn wait(&self) -> Ended<C> {
        let mut state = self.state();
        loop {
            match &*state {
                Compile::Ended(ended) => return ended.clone(),
                Compile::Running => state = self.ended.wait(state).unwrap_or_else(PoisonError::into_inner),
            }
        }
    }

    /// The compile's state, whatever a thread that panicked holding it left: it is whole after each store.
    fn state(&self) -> MutexGuard<'_, Compile<C>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A job's lead of a bundle's compile. However it ends, answered or unwound by a panic, its drop ends the compile,
/// lets the claim go, and wakes the followers, so none waits on a leader that is gone.
struct Leading<'a, C: Clone> {
    modules: &'a Modules<C>,
    digest: Digest,
    slot: Arc<Slot<C>>,
}

impl<C: Clone> Leading<'_, C> {
    /// Ends the compile with `answer`, for every follower to share.
    fn answer(self, answer: Result<C, Str>) {
        *self.slot.state() = Compile::Ended(Ended::Answered(answer));
    }
}

impl<C: Clone> Drop for Leading<'_, C> {
    fn drop(&mut self) {
        let mut state = self.slot.state();

        // Still running only when the compile unwound before it was answered.
        if matches!(*state, Compile::Running) {
            *state = Compile::Ended(Ended::Panicked);
        }

        drop(state);
        self.modules.compiling().remove(&self.digest);
        self.slot.ended.notify_all();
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
    use crate::waiting::{self, BUDGET};
    use aethereal_data::{Str, text};
    use std::panic::{self, AssertUnwindSafe};
    use std::thread::{self, ScopedJoinHandle};
    use wasmtime::{Engine, Module};

    /// Room for every bundle a test compiles.
    const ROOM: NonZeroUsize = NonZeroUsize::MIN.saturating_add(7);

    /// How many jobs miss the same bundle together.
    const JOBS: usize = 4;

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

    #[test]
    fn jobs_that_miss_one_bundle_together_compile_it_once() {
        // Catches every job that misses the cache compiling the bundle itself, which compiles it once for each and
        // throws all but one away. The leader's compile ends only once every other job is waiting on it, so the jobs
        // are certain to have missed together.
        let modules = Modules::new(ROOM);
        let digest = Digest::of(b"bundle");
        let ran = thread::scope(|scope| {
            let jobs = (0..JOBS).map(|job| {
                let modules = &modules;
                scope.spawn(move || {
                    let mut compiled = false;
                    let answer = modules.compiled(digest, b"bundle", |_| {
                        compiled = true;
                        waiting::until(BUDGET, || modules.followers(&digest) == Some(JOBS - 1));
                        Ok(job)
                    });
                    (compiled.then_some(job), answer)
                })
            });
            jobs.collect::<Vec<_>>().into_iter().map(ScopedJoinHandle::join).collect::<Vec<_>>()
        });
        let Ok(answers) = ran.into_iter().collect::<Result<Vec<_>, _>>() else {
            panic!("no job panics");
        };
        let leaders: Vec<_> = answers.iter().filter_map(|(leader, _)| *leader).collect();
        let [leader] = leaders[..] else {
            panic!("one job compiled the bundle, not {leaders:?}");
        };
        assert!(answers.iter().all(|(_, answer)| *answer == Ok(leader)));
    }

    #[test]
    fn jobs_that_miss_different_bundles_compile_them_at_once() {
        // Catches a compile that holds a lock every bundle's compile takes, which leaves a burst of different
        // bundles compiling one at a time. The first compile ends only once it sees the second begun, and the
        // second only once the first has ended, so the two overlap or the first spends its budget and says so.
        let modules = Modules::new(ROOM);
        let [first, second] = [b"first", b"secnd"].map(|bytes| Digest::of(bytes));
        let saw = thread::scope(|scope| {
            let modules = &modules;
            let leading = scope.spawn(move || {
                let mut saw_second = false;
                let answer = modules.compiled(first, b"first", |_| {
                    waiting::until(BUDGET, || modules.followers(&second).is_some());
                    saw_second = modules.followers(&second).is_some();
                    Ok(1)
                });
                (saw_second, answer)
            });
            waiting::until(BUDGET, || modules.followers(&first).is_some());
            let trailing = scope.spawn(move || {
                modules.compiled(second, b"secnd", |_| {
                    waiting::until(BUDGET, || modules.followers(&first).is_none());
                    Ok(2)
                })
            });
            (leading.join(), trailing.join())
        });
        let (Ok((saw_second, first_answer)), Ok(second_answer)) = saw else {
            panic!("neither job panics");
        };
        assert!(saw_second, "the second bundle began compiling while the first compiled");
        assert_eq!((first_answer, second_answer), (Ok(1), Ok(2)));
    }

    #[test]
    fn a_refused_compile_answers_every_job_waiting_on_it_and_keeps_nothing() {
        // Catches followers that compile the bundle again, or are answered with something else, when the leader's
        // compile is refused, and a refusal kept, or a claim left behind, so that the bundle is never compiled again.
        let modules = Modules::new(ROOM);
        let digest = Digest::of(b"bundle");
        let refusal = text!("not a module");
        let ran = thread::scope(|scope| {
            let jobs = (0..JOBS).map(|_| {
                let modules = &modules;
                let refusal = refusal.clone();
                scope.spawn(move || {
                    let mut compiled = false;
                    let answer = modules.compiled(digest, b"bundle", |_| {
                        compiled = true;
                        waiting::until(BUDGET, || modules.followers(&digest) == Some(JOBS - 1));
                        Err(refusal)
                    });
                    (compiled, answer)
                })
            });
            jobs.collect::<Vec<_>>().into_iter().map(ScopedJoinHandle::join).collect::<Vec<_>>()
        });
        let Ok(answers) = ran.into_iter().collect::<Result<Vec<_>, _>>() else {
            panic!("no job panics");
        };
        assert_eq!(answers.iter().filter(|(compiled, _)| *compiled).count(), 1);
        assert!(answers.iter().all(|(_, answer)| *answer == Err(refusal.clone())));
        assert_eq!(modules.followers(&digest), None);
        assert_eq!(modules.compiled(digest, b"bundle", |_| Ok(7)), Ok(7));
    }

    #[test]
    fn a_leader_that_panics_wakes_its_follower_which_compiles_the_bundle() {
        // Catches a follower left waiting forever on a leader that unwound, and one that answers with the leader's
        // panic, or nothing, rather than compiling the bundle itself.
        let modules = Modules::new(ROOM);
        let digest = Digest::of(b"bundle");
        let ran = thread::scope(|scope| {
            let modules = &modules;
            let leading = scope.spawn(move || {
                let mut followed = false;
                let unwound = panic::catch_unwind(AssertUnwindSafe(|| {
                    modules.compiled(digest, b"bundle", |_| -> Result<usize, Str> {
                        waiting::until(BUDGET, || modules.followers(&digest) == Some(1));
                        followed = modules.followers(&digest) == Some(1);
                        panic!("the leader's compile panics");
                    })
                }));
                (followed, unwound.is_err())
            });
            waiting::until(BUDGET, || modules.followers(&digest).is_some());
            let following = scope.spawn(move || modules.compiled(digest, b"bundle", |_| Ok(2)));
            (leading.join(), following.join())
        });
        let (Ok((followed, unwound)), Ok(answer)) = ran else {
            panic!("each job's thread finishes");
        };
        assert!(followed, "the follower waited on the leader");
        assert!(unwound, "the leader's compile panicked");
        assert_eq!(answer, Ok(2));
        assert_eq!(modules.kept(&digest), Some(2));
    }
}
