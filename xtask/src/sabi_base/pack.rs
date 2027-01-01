//! The libraries a built graph packed, gathered from Sabi's store into one `LibrarySet`, and that set's closure packed as
//! a `WRB1` bundle, raw or gzipped, via `aethereal_bloomery_build::Bundle` (ADR-0071).

use super::graph::{Described, GraphCrate, digest};
use crate::failure::Failure;
use aethereal_bloomery_build::sabi::{from_sabi, to_sabi};
use aethereal_bloomery_build::{Bundle, TEST_HARNESS_CRATE_NAME};
use aethereal_data::{Digest as DataDigest, text};
use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use sabi_contracts::{CrateMetadata, Digest, Library, LibraryCode, LibrarySet, Ref, frame, unframe};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Sabi's store: each framed artifact at `<ab>/<digest>` beneath its root.
pub struct Store(pub PathBuf);

impl Store {
    /// The framed artifact `digest`, checked to be the bytes its digest names.
    ///
    /// # Errors
    ///
    /// The store does not hold it, or holds other bytes under its name.
    pub fn get(&self, digest: Digest) -> Result<Vec<u8>, Failure> {
        let name = digest.to_string();
        let path = self.0.join(&name[..2]).join(&name);
        let bytes = fs::read(&path)
            .map_err(|error| Failure::new(format_args!("failed to read {}: {error}", path.display())))?;
        if Digest::of(&bytes) != digest {
            return Err(Failure::new(format_args!("refused artifact={name}: its bytes are not its digest's")));
        }

        Ok(bytes)
    }

    /// Writes `bytes` into the store under its BLAKE3 digest if not already present, returning its digest.
    ///
    /// # Errors
    ///
    /// The directory or artifact file cannot be created or written.
    pub fn put(&self, bytes: &[u8]) -> Result<Digest, Failure> {
        let digest = Digest::of(bytes);
        let name = digest.to_string();
        let path = self.0.join(&name[..2]).join(&name);
        if !path.is_file() {
            write_file(&path, bytes)?;
        }

        Ok(digest)
    }
}

/// The `LibrarySet` each crate was packed as, by its id, from what `sabi-pipe graph` printed: a `crate` line of
/// `status=packed` naming its `library-set=`.
///
/// # Errors
///
/// A crate packed as its metadata alone, which no build can link, or a `library-set=` that is no digest.
pub fn packed_sets(log: &str) -> Result<BTreeMap<String, Digest>, Failure> {
    let mut packed = BTreeMap::new();
    for line in log.lines().filter(|line| line.starts_with("crate ")) {
        let field = |key: &str| line.split_whitespace().find_map(|word| word.strip_prefix(key));
        let (Some(id), Some(status)) = (field("id="), field("status=")) else {
            continue;
        };
        match (status, field("library-set=")) {
            ("packed", Some(set)) => {
                packed.insert(id.to_owned(), digest(set)?);
            }
            ("packed-metadata", _) => {
                return Err(Failure::new(format_args!(
                    "refused crate={id}: packed as metadata alone, which no build links"
                )));
            }
            _ => {}
        }
    }

    Ok(packed)
}

/// Packed libraries, any extra framed artifacts not stored in Sabi's store, and the packed metadata digest of each
/// graph crate and procedural macro (keyed by graph id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedLibraries {
    /// Combined sorted `LibrarySet`.
    pub set: LibrarySet,
    /// Framed artifacts not present in Sabi's store (for example procedural-macro metadata read from disk).
    pub extra: BTreeMap<DataDigest, Vec<u8>>,
    /// Graph crate id -> framed `CrateMetadata` digest.
    pub crate_metadata: BTreeMap<String, DataDigest>,
    /// Graph proc-macro id -> framed `CrateMetadata` digest.
    pub macro_metadata: BTreeMap<String, DataDigest>,
}

/// Every library the graph `described` packed, each as it packed it, and every procedural macro it built, each read from
/// `store` and the sets `packed` names: the `LibrarySet` of them all, in Sabi's order, none named by an extern name,
/// each framed artifact it cites that is not in the store, and the metadata digest of every graph crate and macro.
///
/// # Errors
///
/// A crate of the graph that was not packed, a set or metadata that does not read, a packed set that holds no new
/// library or one of another name, or no sysroot named to tell a crate apart from.
pub fn libraries(
    described: &Described,
    sysroot: Digest,
    packed: &BTreeMap<String, Digest>,
    store: &Store,
) -> Result<PackedLibraries, Failure> {
    let sysroot: BTreeSet<Digest> =
        read_set(store, sysroot)?.libraries.iter().map(|library| library.metadata.digest()).collect();
    let mut sets: BTreeMap<&str, LibrarySet> = BTreeMap::new();
    for krate in &described.crates {
        let Some(&set) = packed.get(&krate.id) else {
            return Err(Failure::new(format_args!("refused crate={}: the pipe packed no library of it", krate.id)));
        };
        sets.insert(&krate.id, read_set(store, set)?);
    }

    let mut libraries = Vec::with_capacity(described.crates.len() + described.proc_macros.len());
    let mut crate_metadata = BTreeMap::new();
    for krate in &described.crates {
        let mut known = sysroot.clone();
        for reached in reaches(described, krate) {
            known.extend(sets[reached].libraries.iter().map(|library| library.metadata.digest()));
        }
        let mut new =
            sets[krate.id.as_str()].libraries.iter().filter(|library| !known.contains(&library.metadata.digest()));
        let (Some(own), None) = (new.next(), new.next()) else {
            return Err(Failure::new(format_args!(
                "refused crate={}: its packed set holds no one library of its own",
                krate.id
            )));
        };
        if own.crate_name != krate.crate_name {
            return Err(Failure::new(format_args!(
                "refused crate={}: its packed set's own library is `{}`",
                krate.id, own.crate_name
            )));
        }
        crate_metadata.insert(krate.id.clone(), from_sabi(own.metadata.digest()));
        libraries.push(Library { extern_name: None, ..own.clone() });
    }

    let mut extra = BTreeMap::new();
    let mut macro_metadata = BTreeMap::new();
    for found in &described.proc_macros {
        let bytes = fs::read(&found.metadata_path)
            .map_err(|error| Failure::new(format_args!("failed to read {}: {error}", found.metadata_path.display())))?;
        let metadata =
            frame(&CrateMetadata(bytes)).map_err(|error| Failure::new(format_args!("metadata frames: {error:?}")))?;
        let sabi_meta_digest = Digest::of(&metadata);
        let data_meta_digest = from_sabi(sabi_meta_digest);
        macro_metadata.insert(found.id.clone(), data_meta_digest);
        libraries.push(Library {
            crate_name: found.crate_name.clone(),
            extern_name: None,
            metadata: Ref::new(sabi_meta_digest),
            code: LibraryCode::ProcMacro { program: Ref::new(found.program) },
            source: None,
        });
        extra.insert(data_meta_digest, metadata);
    }
    libraries.sort_by(|first, second| {
        (first.crate_name.as_bytes(), first.metadata.digest())
            .cmp(&(second.crate_name.as_bytes(), second.metadata.digest()))
    });
    libraries.dedup();

    Ok(PackedLibraries { set: LibrarySet { libraries }, extra, crate_metadata, macro_metadata })
}

/// Builds and stores a filtered copy of the sysroot `LibrarySet` with Rust's standard `test` crate removed, so
/// Bloomery's drop-in `aethereal-bloomery-test-harness` can be compiled as `--crate-name test` against it.
pub fn sysroot_without_test(store: &Store, sysroot: Digest) -> Result<Digest, Failure> {
    let mut set = read_set(store, sysroot)?;
    set.libraries.retain(|library| library.crate_name != TEST_HARNESS_CRATE_NAME);
    let framed =
        frame(&set).map_err(|error| Failure::new(format_args!("failed to frame sysroot without test: {error:?}")))?;

    store.put(&framed)
}

/// Parses the `packed library-set=<digest>` line printed by `sabi-pipe compile`.
pub fn parse_packed_compile_set(log: &str) -> Result<Digest, Failure> {
    for line in log.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("packed ") {
            if let Some(hex) = rest.split_whitespace().find_map(|word| word.strip_prefix("library-set=")) {
                return digest(hex);
            }
        }
    }

    Err(Failure::new("refused test harness compile: sabi-pipe compile printed no `packed library-set=` line"))
}

/// Extracts the single `--crate-name test` library from the `LibrarySet` produced by `sabi-pipe compile`.
pub fn extract_test_harness(store: &Store, packed_set: Digest) -> Result<Library, Failure> {
    let set = read_set(store, packed_set)?;
    let mut matches = set.libraries.into_iter().filter(|library| library.crate_name == TEST_HARNESS_CRATE_NAME);
    match (matches.next(), matches.next()) {
        (Some(mut harness), None) => {
            harness.extern_name = None;
            Ok(harness)
        }
        (None, _) => Err(Failure::new(format_args!(
            "refused test harness set={packed_set}: no `{TEST_HARNESS_CRATE_NAME}` library found"
        ))),
        (Some(_), Some(_)) => Err(Failure::new(format_args!(
            "refused test harness set={packed_set}: multiple `{TEST_HARNESS_CRATE_NAME}` libraries found"
        ))),
    }
}

/// Inserts or replaces the drop-in `--crate-name test` harness inside `packed` while preserving Sabi's canonical
/// `LibrarySet` sort order.
pub fn attach_test_harness(packed: &mut PackedLibraries, mut harness: Library) {
    harness.extern_name = None;
    packed.set.libraries.retain(|library| library.crate_name != TEST_HARNESS_CRATE_NAME);
    packed.set.libraries.push(harness);
    packed.set.libraries.sort_by(|first, second| {
        (first.crate_name.as_bytes(), first.metadata.digest())
            .cmp(&(second.crate_name.as_bytes(), second.metadata.digest()))
    });
    packed.set.libraries.dedup();
}

/// Assembles a [`Bundle`] for `packed` using `aethereal_bloomery_build::Bundle::of`, pulling artifacts from
/// `packed.extra` or `store`.
pub fn bundle_of(packed: &PackedLibraries, store: &Store) -> Result<Bundle, Failure> {
    Bundle::of(&packed.set, |digest| {
        if let Some(bytes) = packed.extra.get(&digest) {
            return Ok(bytes.clone());
        }
        store.get(to_sabi(digest)).map_err(|failure| text!("{}", failure.message()))
    })
    .map_err(|error| Failure::new(error.as_str()))
}

/// Reads a `WRB1` bundle, raw or gzipped, via `aethereal_bloomery_build::Bundle::read`.
pub fn read_bundle(bytes: &[u8]) -> Result<Bundle, Failure> {
    let unpacked = gunzip(bytes)?;
    Bundle::read(&unpacked).map_err(|error| Failure::new(error.as_str()))
}

/// Encodes `bundle` as raw `WRB1` bytes via `aethereal_bloomery_build::Bundle::write`.
pub fn write_bundle(bundle: &Bundle) -> Result<Vec<u8>, Failure> {
    bundle.write().map_err(|error| Failure::new(error.as_str()))
}

/// The id of every crate `krate` reaches through the graph's dependencies.
fn reaches<'a>(described: &'a Described, krate: &'a GraphCrate) -> BTreeSet<&'a str> {
    let by_id: BTreeMap<&str, &GraphCrate> = described.crates.iter().map(|other| (other.id.as_str(), other)).collect();
    let mut reached = BTreeSet::new();
    let mut stack: Vec<&str> = krate.deps.iter().map(|dep| dep.id.as_str()).collect();
    while let Some(id) = stack.pop() {
        if reached.insert(id)
            && let Some(dep) = by_id.get(id)
        {
            stack.extend(dep.deps.iter().map(|nested| nested.id.as_str()));
        }
    }

    reached
}

/// The `LibrarySet` `digest` in `store`.
fn read_set(store: &Store, digest: Digest) -> Result<LibrarySet, Failure> {
    unframe::<LibrarySet>(&store.get(digest)?)
        .map_err(|error| Failure::new(format_args!("refused set={digest}: {error}")))
}

/// `bytes` gzipped, the same for the same bytes: no name and no time in its header.
///
/// # Errors
///
/// The encoder failed.
pub fn gzip(bytes: &[u8]) -> Result<Vec<u8>, Failure> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

/// `bytes` unpacked when they begin with gzip's magic, and as they are otherwise.
fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, Failure> {
    if !bytes.starts_with(&[0x1F, 0x8B]) {
        return Ok(bytes.to_vec());
    }
    let mut unpacked = Vec::new();
    MultiGzDecoder::new(bytes).read_to_end(&mut unpacked)?;

    Ok(unpacked)
}

/// What a crate of `set` is, as printed: `objects`, `proc-macro`, or `metadata`.
pub fn code_of(library: &Library) -> &'static str {
    match library.code {
        LibraryCode::Objects { .. } => "objects",
        LibraryCode::ProcMacro { .. } => "proc-macro",
        LibraryCode::Metadata {} => "metadata",
    }
}

/// Writes `bytes` to `path`, making its directory.
///
/// # Errors
///
/// The directory or file is not written.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|error| Failure::new(format_args!("failed to create {}: {error}", parent.display())))?;
    }
    fs::write(path, bytes).map_err(|error| Failure::new(format_args!("failed to write {}: {error}", path.display())))
}
