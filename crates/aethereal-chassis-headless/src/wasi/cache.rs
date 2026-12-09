//! The WASI executor's host-local disk cache: each module it compiled serialized as `<key>.cwasm` in a directory of the
//! host's, so another executor, or the next process, loads it instead of compiling it again (ADR-0071). The key is the
//! `.wasm`'s BLAKE3 digest hashed with the engine's precompile compatibility hash, so a module compiled by another
//! Wasmtime, for another CPU, or with another engine configuration misses rather than loads. The cache is best effort:
//! nothing it fails to read, write, or prune fails a run.
#![allow(clippy::disallowed_methods, reason = "the native host's WASI executor owns its cache directory on disk")]

use std::env;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use wasmtime::{Engine, Module};

/// The most `.cwasm` files a cache directory keeps: the ones used longest ago are pruned past it, so the modules each
/// toolchain or engine upgrade leaves behind do not grow the directory forever. Room for a whole toolchain's modules
/// and the build steps compiled beside them.
pub const MOST_CACHED_MODULES: usize = 64;

/// The extension of a cached module's file.
const EXTENSION: &str = "cwasm";

/// The directory a native host keeps its compiled WASI modules in, when its platform names one: under
/// `$XDG_CACHE_HOME`, else under `$HOME/.cache`.
#[must_use]
pub fn default_wasi_cache_dir() -> Option<PathBuf> {
    let cache = env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").filter(|home| !home.is_empty()).map(|home| Path::new(&home).join(".cache")))?;

    Some(cache.join("aethereal").join("wasi"))
}

/// Where a module came from: loaded from the cache, or compiled, and written to it when it could be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Loaded,
    Compiled,
}

/// A directory of compiled modules, for modules compiled by one engine.
pub struct DiskCache {
    dir: PathBuf,
    /// The engine's precompile compatibility hash, which each key is hashed with.
    compatibility: blake3::Hash,
    /// The suffix of the next temporary file a module is written to before it is renamed into place. An atomic, as
    /// jobs on every compute thread compile apart from any mail; it only keeps this process's temporary files apart.
    next_temporary: AtomicU64,
}

impl DiskCache {
    /// The cache in `dir` for modules `engine` compiles. The directory is made as the first module is written.
    pub fn new(engine: &Engine, dir: PathBuf) -> Self {
        let mut hasher = Blake3Hasher(blake3::Hasher::new());
        engine.precompile_compatibility_hash().hash(&mut hasher);

        Self { dir, compatibility: hasher.0.finalize(), next_temporary: AtomicU64::new(0) }
    }

    /// The file `wasm`, compiled by this cache's engine, is kept in.
    pub fn path(&self, wasm: &[u8]) -> PathBuf {
        let key = blake3::Hasher::new()
            .update(blake3::hash(wasm).as_bytes())
            .update(self.compatibility.as_bytes())
            .finalize();

        self.dir.join(format!("{}.{EXTENSION}", key.to_hex()))
    }

    /// `wasm` compiled by `engine`, which made this cache: loaded from its file when that loads, its use marked on the
    /// file, else compiled, and written to its file, and the cache pruned, when it can be. A file that does not load is
    /// removed.
    ///
    /// A module this compiled and wrote is loaded back from its file, so its code is mapped from the file, pages the
    /// system shares with every process that maps it and can drop and read back, rather than kept in memory of this
    /// process's own. When it does not load back, the module compiled is answered.
    pub fn module(&self, engine: &Engine, wasm: &[u8]) -> wasmtime::Result<(Module, Origin)> {
        let path = self.path(wasm);

        // SAFETY: `deserialize_file` runs the machine code in the file as it is, so the file must be one Wasmtime
        // serialized. The cache directory is host-local and written only by this executor, which writes each file
        // whole before renaming it into place; Wasmtime itself refuses a file of another version, configuration, or
        // target, or one that is not a module it serialized, and that refusal is caught below. A directory that
        // another user or process can write to breaks this boundary; hardening it is tracked in issue #987.
        let loaded = unsafe { Module::deserialize_file(engine, &path) };
        if let Ok(module) = loaded {
            // Pruning drops the files touched longest ago, so a hit marks its file as used now: a module in use outlives
            // newer ones that are not. A directory the host cannot write to still loads.
            let _ = File::options().write(true).open(&path).and_then(|file| file.set_modified(SystemTime::now()));
            return Ok((module, Origin::Loaded));
        }
        // A file that is there but does not load is corrupt, truncated, or stale, and is replaced below; one that is not
        // there is no worse for the remove that fails.
        let _ = fs::remove_file(&path);

        let module = Module::new(engine, wasm)?;
        // A module that cannot be written is still compiled: the next miss compiles it again.
        if self.write(&module, &path).is_err() {
            return Ok((module, Origin::Compiled));
        }
        self.prune();

        // SAFETY: as for the load above: the file is the one this executor has just written whole and renamed into
        // place, and Wasmtime refuses one that is not a module it serialized for this engine.
        let reloaded = unsafe { Module::deserialize_file(engine, &path) };

        Ok((reloaded.unwrap_or(module), Origin::Compiled))
    }

    /// Writes `module` serialized to `path`, whole or not at all: to a temporary file beside it, renamed onto it.
    fn write(&self, module: &Module, path: &Path) -> io::Result<()> {
        let serialized = module.serialize().map_err(io::Error::other)?;
        fs::create_dir_all(&self.dir)?;
        let suffix = self.next_temporary.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_extension(format!("{}.{suffix}.tmp", process::id()));
        let written = File::create_new(&temporary)
            .and_then(|mut file| file.write_all(&serialized).and_then(|()| file.sync_all()))
            .and_then(|()| fs::rename(&temporary, path));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }

        written
    }

    /// Removes the `.cwasm` files used longest ago past [`MOST_CACHED_MODULES`]; any it cannot read or remove it
    /// leaves.
    fn prune(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut cached: Vec<(SystemTime, PathBuf)> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == EXTENSION))
            .filter_map(|path| Some((fs::metadata(&path).and_then(|metadata| metadata.modified()).ok()?, path)))
            .collect();
        let excess = cached.len().saturating_sub(MOST_CACHED_MODULES);
        if excess == 0 {
            return;
        }

        cached.sort_unstable();
        for (_, path) in cached.into_iter().take(excess) {
            let _ = fs::remove_file(path);
        }
    }
}

/// A [`Hasher`] over BLAKE3, which, unlike std's, hashes the same in every build, so a key read by the next process
/// matches the one this one wrote.
struct Blake3Hasher(blake3::Hasher);

impl Hasher for Blake3Hasher {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn finish(&self) -> u64 {
        let mut first = [0; 8];
        first.copy_from_slice(&self.0.finalize().as_bytes()[..8]);
        u64::from_le_bytes(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasi::engine::wasi_engine;
    use std::time::{Duration, UNIX_EPOCH};

    /// A directory of its own for `test`, empty, removed as it drops.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let dir = env::temp_dir().join(format!("aethereal-wasi-cache-{}-{test}", process::id()));
            let _ = fs::remove_dir_all(&dir);

            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The WASI executor's engine, burning fuel when `metered`.
    fn engine(metered: bool) -> Engine {
        match wasi_engine(metered, 1 << 20, 512 << 10, 1) {
            Ok(engine) => engine,
            Err(unstarted) => panic!("{unstarted}"),
        }
    }

    /// A module that answers `answer` from its export `answer`.
    fn answering(answer: i32) -> Vec<u8> {
        match wat::parse_str(format!("(module (func (export \"answer\") (result i32) (i32.const {answer})))")) {
            Ok(wasm) => wasm,
            Err(error) => panic!("the module's text parses: {error}"),
        }
    }

    /// Where `wasm` came from in `cache`, and what its module answers.
    fn fetched(cache: &DiskCache, engine: &Engine, wasm: &[u8]) -> (Origin, i32) {
        let (module, origin) = match cache.module(engine, wasm) {
            Ok(fetched) => fetched,
            Err(error) => panic!("the module compiles: {error}"),
        };
        let mut store = wasmtime::Store::new(engine, ());
        let answer = store
            .set_fuel(1_000)
            .and_then(|()| wasmtime::Instance::new(&mut store, &module, &[]))
            .and_then(|instance| instance.get_typed_func::<(), i32>(&mut store, "answer"))
            .and_then(|answer| answer.call(&mut store, ()));

        match answer {
            Ok(answer) => (origin, answer),
            Err(error) => panic!("the module answers: {error}"),
        }
    }

    #[test]
    fn a_module_compiled_once_loads_from_its_file_in_a_fresh_cache_and_runs_the_same() {
        // Catches a module never written, written somewhere it is not looked for, or a key that differs between two
        // caches of one engine, as std's randomly keyed hasher would make it.
        let scratch = Scratch::new("round-trip");
        let engine = engine(true);
        let wasm = answering(7);

        assert_eq!(fetched(&DiskCache::new(&engine, scratch.0.clone()), &engine, &wasm), (Origin::Compiled, 7));
        assert!(DiskCache::new(&engine, scratch.0.clone()).path(&wasm).is_file());
        assert_eq!(fetched(&DiskCache::new(&engine, scratch.0.clone()), &engine, &wasm), (Origin::Loaded, 7));
    }

    #[test]
    fn a_corrupt_file_is_compiled_past_and_replaced() {
        // Catches a file that does not load failing the module, or being left for every later miss to trip on.
        let scratch = Scratch::new("corrupt");
        let engine = engine(true);
        let cache = DiskCache::new(&engine, scratch.0.clone());
        let wasm = answering(9);
        let path = cache.path(&wasm);
        let laid = fs::create_dir_all(&scratch.0).and_then(|()| fs::write(&path, b"not a module Wasmtime wrote"));
        assert!(laid.is_ok(), "the corrupt file is laid: {laid:?}");

        assert_eq!(fetched(&cache, &engine, &wasm), (Origin::Compiled, 9));
        assert_eq!(fetched(&cache, &engine, &wasm), (Origin::Loaded, 9));
    }

    #[test]
    fn an_engine_configured_otherwise_keeps_its_modules_under_another_key() {
        // Catches a key of the module alone, which would load code compiled for another engine's configuration: here
        // one without fuel checks, which a metered executor would load and run unbounded, or one with them, which an
        // unmetered executor, whose stores take no fuel, would trap on at its first block.
        let scratch = Scratch::new("compatibility");
        let wasm = answering(3);
        let metered = DiskCache::new(&engine(true), scratch.0.clone());
        let unmetered = DiskCache::new(&engine(false), scratch.0.clone());

        assert_ne!(metered.path(&wasm), unmetered.path(&wasm));
    }

    #[test]
    fn a_write_past_the_cap_prunes_the_files_written_longest_ago() {
        // Catches a cache that grows without bound, prunes the newest, or prunes what is not a `.cwasm` file.
        let scratch = Scratch::new("prune");
        let engine = engine(true);
        let cache = DiskCache::new(&engine, scratch.0.clone());
        let laid = fs::create_dir_all(&scratch.0);
        assert!(laid.is_ok(), "the directory is made: {laid:?}");
        let olds: Vec<PathBuf> =
            (0..MOST_CACHED_MODULES).map(|index| scratch.0.join(format!("old-{index}.{EXTENSION}"))).collect();
        for (seconds, path) in (1..).zip(&olds) {
            let written =
                File::create_new(path).and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)));
            assert!(written.is_ok(), "{} is laid: {written:?}", path.display());
        }
        let other = scratch.0.join("other.tmp");
        let written = File::create_new(&other).and_then(|file| file.set_modified(UNIX_EPOCH));
        assert!(written.is_ok(), "the other file is laid: {written:?}");
        let wasm = answering(5);

        assert_eq!(fetched(&cache, &engine, &wasm), (Origin::Compiled, 5));
        let kept: Vec<bool> = olds.iter().map(|path| path.exists()).collect();
        let mut expected = vec![true; MOST_CACHED_MODULES];
        expected[0] = false;
        assert_eq!(kept, expected);
        assert!(cache.path(&wasm).is_file());
        assert!(other.is_file());
    }

    #[test]
    fn a_module_loaded_again_outlives_newer_ones_unused_when_the_cache_is_pruned() {
        // Catches pruning by when a file was written rather than when it was last used, which would drop a module
        // every build loads as soon as enough others were compiled after it.
        let scratch = Scratch::new("recency");
        let engine = engine(true);
        let cache = DiskCache::new(&engine, scratch.0.clone());
        let used = answering(1);
        assert_eq!(fetched(&cache, &engine, &used), (Origin::Compiled, 1));
        let aged = File::options().write(true).open(cache.path(&used)).and_then(|file| file.set_modified(UNIX_EPOCH));
        assert!(aged.is_ok(), "the used module's file is aged: {aged:?}");
        let newer: Vec<PathBuf> =
            (1..MOST_CACHED_MODULES).map(|index| scratch.0.join(format!("newer-{index}.{EXTENSION}"))).collect();
        for (seconds, path) in (1..).zip(&newer) {
            let written =
                File::create_new(path).and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)));
            assert!(written.is_ok(), "{} is laid: {written:?}", path.display());
        }

        assert_eq!(fetched(&cache, &engine, &used), (Origin::Loaded, 1));
        assert_eq!(fetched(&cache, &engine, &answering(2)), (Origin::Compiled, 2));
        let kept: Vec<bool> = newer.iter().map(|path| path.exists()).collect();
        let mut expected = vec![true; MOST_CACHED_MODULES - 1];
        expected[0] = false;
        assert_eq!(kept, expected);
        assert!(cache.path(&used).is_file());
        assert!(cache.path(&answering(2)).is_file());
    }
}
