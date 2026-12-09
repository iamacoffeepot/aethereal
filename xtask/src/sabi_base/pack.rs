//! The libraries a built graph packed, gathered from Sabi's store into one `LibrarySet`, and that set's closure packed as
//! a `WRB1` bundle, raw or gzipped, as Bloomery's seed reads one (ADR-0071).

use super::graph::{Described, GraphCrate, digest};
use crate::failure::Failure;
use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use sabi_contracts::{CrateMetadata, Digest, Library, LibraryCode, LibrarySet, Ref, citations, frame, unframe};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The four bytes a bundle begins with.
const BUNDLE_MAGIC: &[u8; 4] = b"WRB1";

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

/// Every library the graph `described` packed, each as it packed it, and every procedural macro it built, each read from
/// `store` and the sets `packed` names: the `LibrarySet` of them all, in Sabi's order, none named by an extern name, and
/// each framed artifact it cites that is not in the store, by its digest.
///
/// A crate's packed set holds the sysroot, each crate it reaches as it was compiled against, and the crate itself as it
/// was packed with its objects: the crate is the one library of it whose metadata neither the sysroot nor the packed set
/// of any crate it reaches holds, as Sabi's pipe finds it.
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
) -> Result<(LibrarySet, BTreeMap<Digest, Vec<u8>>), Failure> {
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
        libraries.push(Library { extern_name: None, ..own.clone() });
    }

    let mut extra = BTreeMap::new();
    for found in &described.proc_macros {
        let bytes = fs::read(&found.metadata_path)
            .map_err(|error| Failure::new(format_args!("failed to read {}: {error}", found.metadata_path.display())))?;
        let metadata =
            frame(&CrateMetadata(bytes)).map_err(|error| Failure::new(format_args!("metadata frames: {error:?}")))?;
        libraries.push(Library {
            crate_name: found.crate_name.clone(),
            extern_name: None,
            metadata: Ref::new(Digest::of(&metadata)),
            code: LibraryCode::ProcMacro { program: Ref::new(found.program) },
            source: None,
        });
        extra.insert(Digest::of(&metadata), metadata);
    }
    libraries.sort_by(|first, second| {
        (first.crate_name.as_bytes(), first.metadata.digest())
            .cmp(&(second.crate_name.as_bytes(), second.metadata.digest()))
    });
    libraries.dedup();

    Ok((LibrarySet { libraries }, extra))
}

/// The id of every crate `krate` reaches through the graph's dependencies.
fn reaches<'a>(described: &'a Described, krate: &'a GraphCrate) -> BTreeSet<&'a str> {
    let by_id: BTreeMap<&str, &GraphCrate> = described.crates.iter().map(|other| (other.id.as_str(), other)).collect();
    let mut reached = BTreeSet::new();
    // An explicit work stack, as a graph is as deep as its crates make it.
    let mut stack: Vec<&str> = krate.deps.iter().map(String::as_str).collect();
    while let Some(id) = stack.pop() {
        if reached.insert(id)
            && let Some(dep) = by_id.get(id)
        {
            stack.extend(dep.deps.iter().map(String::as_str));
        }
    }

    reached
}

/// The `LibrarySet` `digest` in `store`.
fn read_set(store: &Store, digest: Digest) -> Result<LibrarySet, Failure> {
    unframe::<LibrarySet>(&store.get(digest)?)
        .map_err(|error| Failure::new(format_args!("refused set={digest}: {error}")))
}

/// A bundle: its `LibrarySet`, and every framed artifact of the set's closure, the set among them, by digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// The set.
    pub set: Digest,
    /// Each artifact.
    pub artifacts: BTreeMap<Digest, Vec<u8>>,
}

impl Bundle {
    /// The bundle of `set`: the set framed, and every artifact it reaches, each from `extra` or `store`.
    ///
    /// # Errors
    ///
    /// The set does not frame, or an artifact it reaches is in neither or does not read.
    pub fn of(set: &LibrarySet, extra: &BTreeMap<Digest, Vec<u8>>, store: &Store) -> Result<Self, Failure> {
        let framed = frame(set).map_err(|error| Failure::new(format_args!("the set does not frame: {error:?}")))?;
        let set = Digest::of(&framed);
        let mut artifacts = BTreeMap::from([(set, framed)]);
        // An explicit work stack, as the closure is as deep as the libraries' citations make it.
        let mut stack = vec![set];
        while let Some(digest) = stack.pop() {
            let cited = citations(&artifacts[&digest])
                .map_err(|error| Failure::new(format_args!("refused artifact={digest}: {error}")))?;
            for cited in cited.into_iter().map(|cited| cited.digest) {
                if artifacts.contains_key(&cited) {
                    continue;
                }
                let bytes = match extra.get(&cited) {
                    Some(bytes) => bytes.clone(),
                    None => store.get(cited)?,
                };
                artifacts.insert(cited, bytes);
                stack.push(cited);
            }
        }

        Ok(Self { set, artifacts })
    }

    /// The bundle's bytes: `WRB1`, the set's digest, the count of artifacts, then each artifact's digest, length, and
    /// bytes, ordered by digest, each count and length a little-endian `u32`.
    ///
    /// # Errors
    ///
    /// The count or an artifact's length does not fit a `u32`.
    pub fn write(&self) -> Result<Vec<u8>, Failure> {
        let length = |value: usize| {
            u32::try_from(value).map(u32::to_le_bytes).map_err(|_| Failure::new("refused bundle: past 4 GiB"))
        };
        let mut bytes = BUNDLE_MAGIC.to_vec();
        bytes.extend_from_slice(self.set.bytes());
        bytes.extend_from_slice(&length(self.artifacts.len())?);
        for (digest, framed) in &self.artifacts {
            bytes.extend_from_slice(digest.bytes());
            bytes.extend_from_slice(&length(framed.len())?);
            bytes.extend_from_slice(framed);
        }

        Ok(bytes)
    }

    /// Reads the bundle `bytes`, raw or gzipped, checking every artifact against its digest.
    ///
    /// # Errors
    ///
    /// Why it is not one: it does not unpack, another magic, an artifact cut short or not its digest's bytes, or bytes
    /// past the last.
    pub fn read(bytes: &[u8]) -> Result<Self, Failure> {
        let unpacked = gunzip(bytes)?;
        let cut = || Failure::new("refused bundle: cut short");
        let rest = unpacked
            .strip_prefix(BUNDLE_MAGIC)
            .ok_or_else(|| Failure::new("refused bundle: it does not begin WRB1"))?;
        let (set, rest) = rest.split_first_chunk::<32>().ok_or_else(cut)?;
        let (count, mut rest) = rest.split_first_chunk::<4>().ok_or_else(cut)?;
        let mut artifacts = BTreeMap::new();
        for _ in 0..u32::from_le_bytes(*count) {
            let (digest, after) = rest.split_first_chunk::<32>().ok_or_else(cut)?;
            let (length, after) = after.split_first_chunk::<4>().ok_or_else(cut)?;
            let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| cut())?;
            let (framed, after) = after.split_at_checked(length).ok_or_else(cut)?;
            let digest = Digest::from_bytes(*digest);
            if Digest::of(framed) != digest {
                return Err(Failure::new(format_args!("refused artifact={digest}: its bytes are not its digest's")));
            }
            artifacts.insert(digest, framed.to_vec());
            rest = after;
        }
        if !rest.is_empty() {
            return Err(Failure::new("refused bundle: bytes past its last artifact"));
        }

        Ok(Self { set: Digest::from_bytes(*set), artifacts })
    }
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
