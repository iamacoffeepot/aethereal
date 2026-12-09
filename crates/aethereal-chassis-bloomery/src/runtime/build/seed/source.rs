//! Where a seed is read from, and what it comes to: Sabi's programs and a base layer of prebuilt crates, read from the
//! files Sabi's own tools leave, and laid out as the journal keeps them (ADR-0071).
//!
//! Sabi names three layouts this reads:
//!
//! - **Its programs directory**: `analyse.wasm`, `emit.wasm`, and `link.wasm`, each a raw module.
//! - **Its toolchain directory**: a `programs` file of `analyse=`, `emit=`, `link=`, and optionally `libraries=` lines,
//!   each naming an artifact by its digest, and the store `store/<ab>/<digest>` holding each: the programs as framed
//!   `Module`s, and the `LibrarySet` of the sysroot with every artifact it reaches.
//! - **Its sysroot bundle**: `WRB1`, the digest of the sysroot's `LibrarySet`, a count, then each framed artifact of
//!   its closure as its digest, its length, and its bytes, as Sabi packs it for the browser (uncompressed: Sabi gzips
//!   it beside, which is undone before it is read here).
//!
//! Reading a layout is pure, over bytes it is handed or a lookup of the store; only [`load`] touches the disk, on the
//! compute runner, as genesis does.

use aethereal_bloomery_build::sabi::{from_sabi, library_set};
use aethereal_bloomery_build::{BaseLayer, PrebuiltLibrary, SabiBlob, SabiToolchain};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Ref};
use aethereal_bloomery_views::{BASE_LAYER, SABI_TOOLCHAIN};
use aethereal_data::{Digest, Plain, Str, text};
use core::fmt::Display;
use core::str;
use sabi_contracts::{LibrarySet, Module, citations, frame, unframe};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// The four bytes a sysroot bundle begins with.
const BUNDLE_MAGIC: &[u8; 4] = b"WRB1";

/// The bytes of a digest, as a bundle writes one.
const DIGEST_BYTES: usize = 32;

/// The bytes of a count or a length, as a bundle writes one: a little-endian `u32`.
const LENGTH_BYTES: usize = 4;

/// Where Sabi's three programs are read from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_seed.toolchain_source")]
pub enum ToolchainSource {
    /// A directory holding `analyse.wasm`, `emit.wasm`, and `link.wasm`.
    Programs(Str),
    /// Sabi's toolchain directory: its `programs` file, and its store.
    Sabi(Str),
}

/// Where the base layer's prebuilt crates are read from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_seed.base_source")]
pub enum BaseSource {
    /// A `WRB1` sysroot bundle.
    Bundle(Str),
    /// The `LibrarySet` the `libraries=` line of Sabi's toolchain directory names, and its store.
    Sabi(Str),
}

/// What to seed: Sabi's programs, a base layer, or both, and the target triple the base layer was compiled for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_seed.source")]
pub struct SeedSource {
    /// Where the toolchain is read from, when one is seeded.
    pub toolchain: Option<ToolchainSource>,
    /// Where the base layer is read from, when one is seeded.
    pub base: Option<BaseSource>,
    /// The target triple of the base layer.
    pub triple: Str,
}

/// What Sabi's `programs` file names: each program's digest, and the sysroot's `LibrarySet` when it names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramsFile {
    /// `analyse=`.
    pub analyse: Digest,
    /// `emit=`.
    pub emit: Digest,
    /// `link=`.
    pub link: Digest,
    /// `libraries=`, when given.
    pub libraries: Option<Digest>,
}

impl ProgramsFile {
    /// Reads a `programs` file: `<program>=<digest>` lines, blank lines and those `#` begins skipped.
    ///
    /// # Errors
    ///
    /// Why it does not read: a line of no `=`, a key it does not know, a digest that is not 64 hexadecimal digits, or
    /// a program it does not name.
    pub fn parse(text: &str) -> Result<Self, Str> {
        let mut named = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            let is_blank = line.is_empty() || line.starts_with('#');
            if is_blank {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(text!("`{line}` is not <program>=<digest>"));
            };
            let key = key.trim();
            if !matches!(key, "analyse" | "emit" | "link" | "libraries") {
                return Err(text!("`{key}` is not analyse, emit, link, or libraries"));
            }
            let Some(digest) = Digest::from_hex(value.trim()) else {
                return Err(text!("`{}` is not a digest", value.trim()));
            };
            named.insert(key, digest);
        }
        let program = |key: &str| named.get(key).copied().ok_or_else(|| text!("the programs file names no `{key}`"));

        Ok(Self {
            analyse: program("analyse")?,
            emit: program("emit")?,
            link: program("link")?,
            libraries: named.get("libraries").copied(),
        })
    }
}

/// A sysroot bundle, read: the digest of the sysroot's `LibrarySet`, and each framed artifact of its closure by its
/// digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysrootBundle {
    /// The sysroot's `LibrarySet`.
    pub set: Digest,
    /// Every artifact the bundle holds, each checked to be the bytes its digest names.
    pub artifacts: BTreeMap<Digest, Vec<u8>>,
}

impl SysrootBundle {
    /// Reads the bundle `bytes`, as Sabi packs one.
    ///
    /// # Errors
    ///
    /// Why it is not one: another magic, a count or an artifact cut short, bytes left past the last, or an artifact
    /// whose bytes are not those its digest names.
    pub fn read(bytes: &[u8]) -> Result<Self, Str> {
        let Some(rest) = bytes.strip_prefix(BUNDLE_MAGIC) else {
            return Err(text!("the sysroot bundle does not begin `WRB1`; a gzipped bundle is unpacked first"));
        };
        let (set, rest) = digest_at(rest)?;
        let (count, mut rest) = length_at(rest)?;
        let mut artifacts = BTreeMap::new();
        for _ in 0..count {
            let (digest, after) = digest_at(rest)?;
            let (length, after) = length_at(after)?;
            let Some((framed, after)) = after.split_at_checked(length) else {
                return Err(text!("the sysroot bundle's artifact {digest} is cut short"));
            };
            if Digest::of(framed) != digest {
                return Err(text!("the sysroot bundle's artifact {digest} is not the bytes its digest names"));
            }
            artifacts.insert(digest, framed.to_vec());
            rest = after;
        }
        if !rest.is_empty() {
            return Err(text!("the sysroot bundle holds {} bytes past its last artifact", rest.len()));
        }

        Ok(Self { set, artifacts })
    }
}

/// The digest at the front of `bytes`, and what follows it.
fn digest_at(bytes: &[u8]) -> Result<(Digest, &[u8]), Str> {
    let Some((digest, rest)) = bytes.split_first_chunk::<DIGEST_BYTES>() else {
        return Err(text!("the sysroot bundle is cut short in a digest"));
    };

    Ok((Digest::from_bytes(*digest), rest))
}

/// The little-endian `u32` at the front of `bytes`, as a length, and what follows it.
fn length_at(bytes: &[u8]) -> Result<(usize, &[u8]), Str> {
    let Some((length, rest)) = bytes.split_first_chunk::<LENGTH_BYTES>() else {
        return Err(text!("the sysroot bundle is cut short in a length"));
    };
    let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| text!("a length does not fit"))?;

    Ok((length, rest))
}

/// A base layer, and the framed bytes of each artifact it names, to be kept in the journal as blobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaidBase {
    /// The base layer.
    pub base: BaseLayer,
    /// The framed bytes of every artifact of [`BaseLayer::artifacts`], in its order.
    pub artifacts: Vec<Vec<u8>>,
}

/// The base layer of every library of the sysroot's `LibrarySet` `set`, for `triple`: each library packed as a set of
/// its own, as a base layer names a prebuilt crate, and every artifact those sets reach, each read through `lookup`.
///
/// The layer is the same for the same set, whatever order `lookup` is asked in: its artifacts are ordered by their
/// digests, so seeding it twice names one artifact.
///
/// # Errors
///
/// Why it cannot be laid: an artifact `lookup` does not find, the set that does not read as one, or a library or
/// artifact whose framing does not read.
pub fn lay_base(
    set: Digest,
    triple: Str,
    mut lookup: impl FnMut(Digest) -> Result<Vec<u8>, Str>,
) -> Result<LaidBase, Str> {
    let set_bytes = lookup(set)?;
    let LibrarySet { libraries } =
        unframe::<LibrarySet>(&set_bytes).map_err(|error| text!("the sysroot's set {set} does not read: {error}"))?;
    let mut sysroot_libraries = Vec::with_capacity(libraries.len());
    let mut framed: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    for library in libraries {
        let crate_name = Str::copy_str(&library.crate_name);
        let own = frame(&library_set(vec![library]))
            .map_err(|error| text!("the set of the prebuilt `{crate_name}` does not frame: {error:?}"))?;
        let digest = Digest::of(&own);
        sysroot_libraries.push(PrebuiltLibrary { crate_name, set: digest });
        framed.insert(digest, own);
    }

    // An explicit work stack, as the closure is as deep as the libraries' citations make it.
    let mut stack: Vec<Digest> = framed.keys().copied().collect();
    let mut seen: BTreeSet<Digest> = stack.iter().copied().collect();
    while let Some(digest) = stack.pop() {
        let Some(bytes) = framed.get(&digest) else {
            continue;
        };
        let cited = citations(bytes).map_err(|error| text!("the artifact {digest} does not read: {error}"))?;
        for cited in cited.into_iter().map(|cited| from_sabi(cited.digest)) {
            if seen.insert(cited) {
                framed.insert(cited, lookup(cited)?);
                stack.push(cited);
            }
        }
    }

    let mut artifacts = Vec::with_capacity(framed.len());
    let mut kept = Vec::with_capacity(framed.len());
    for (sabi_digest, bytes) in framed {
        kept.push(SabiBlob { sabi_digest, blob: blob_ref(&bytes)? });
        artifacts.push(bytes);
    }
    let base = BaseLayer { triple, sysroot_libraries, libraries: Vec::new(), artifacts: kept };

    Ok(LaidBase { base, artifacts })
}

/// The reference the journal names the blob of `bytes` by.
fn blob_ref(bytes: &[u8]) -> Result<Ref<Blob>, Str> {
    Batch::new().stage(&Blob(bytes.to_vec())).map_err(|error| text!("a blob does not stage: {error}"))
}

/// Sabi's three programs, each a raw module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Programs {
    /// `analyse.wasm`.
    pub analyse: Vec<u8>,
    /// `emit.wasm`.
    pub emit: Vec<u8>,
    /// `link.wasm`.
    pub link: Vec<u8>,
}

/// What a seed lays down: each blob to keep first, then one batch of the toolchain and base layer and the heads moved
/// to them.
#[derive(Debug)]
pub struct Seeded {
    /// Each raw blob to keep in the journal before the batch: the programs and the base layer's artifacts.
    pub blobs: Vec<Vec<u8>>,
    /// The batch: the [`SabiToolchain`] and [`BaseLayer`] artifacts, and the moves of [`SABI_TOOLCHAIN`] and
    /// [`BASE_LAYER`] to them.
    pub batch: Batch,
    /// The toolchain seeded, when one is.
    pub toolchain: Option<Ref<SabiToolchain>>,
    /// The base layer seeded, when one is.
    pub base: Option<Ref<BaseLayer>>,
}

/// Lays `programs` and `base` out as the journal keeps them: each blob, and a batch staging the toolchain and the base
/// layer and moving their heads to them. Seeding the same files twice comes to the same references, so a seed already
/// in place is told apart from a new one by its heads alone.
///
/// # Errors
///
/// Why an artifact or event does not stage, or that neither was given, so there is nothing to seed.
pub fn seeded(programs: Option<Programs>, base: Option<LaidBase>) -> Result<Seeded, Str> {
    let mut batch = Batch::new();
    let mut blobs = Vec::new();
    let toolchain = match programs {
        Some(Programs { analyse, emit, link }) => {
            let toolchain =
                SabiToolchain { analyse: blob_ref(&analyse)?, emit: blob_ref(&emit)?, link: blob_ref(&link)? };
            blobs.extend([analyse, emit, link]);
            let staged = batch.stage(&toolchain).map_err(unstaged)?;
            batch.event(&SABI_TOOLCHAIN.move_to(staged).into_event(), Cause::Seed).map_err(unstaged)?;
            Some(staged)
        }
        None => None,
    };
    let base = match base {
        Some(LaidBase { base, artifacts }) => {
            blobs.extend(artifacts);
            let staged = batch.stage(&base).map_err(unstaged)?;
            batch.event(&BASE_LAYER.move_to(staged).into_event(), Cause::Seed).map_err(unstaged)?;
            Some(staged)
        }
        None => None,
    };
    if toolchain.is_none() && base.is_none() {
        return Err(text!("the seed names neither a toolchain nor a base layer"));
    }

    Ok(Seeded { blobs, batch, toolchain, base })
}

/// Why the seed did not stage, as text.
fn unstaged(error: impl Display) -> Str {
    text!("the seed does not stage: {error}")
}

/// Reads what `source` names from the disk, and lays it out.
///
/// # Errors
///
/// Why a file does not read, or does not read as the layout it is named as.
#[allow(
    clippy::disallowed_methods,
    reason = "a seed is read on the compute runner, outside actor turns, as genesis is"
)]
pub fn load(source: &SeedSource) -> Result<Seeded, Str> {
    let programs = match &source.toolchain {
        Some(ToolchainSource::Programs(dir)) => {
            let read = |name: &str| read_file(&Path::new(dir.as_str()).join(name));
            Some(Programs { analyse: read("analyse.wasm")?, emit: read("emit.wasm")?, link: read("link.wasm")? })
        }
        Some(ToolchainSource::Sabi(dir)) => {
            let (file, store) = sabi_directory(dir)?;
            let module = |digest| {
                unframe::<Module>(&stored(&store, digest)?)
                    .map(|module| module.0)
                    .map_err(|error| text!("the program {digest} is not a module: {error}"))
            };
            Some(Programs { analyse: module(file.analyse)?, emit: module(file.emit)?, link: module(file.link)? })
        }
        None => None,
    };
    let triple = source.triple.clone();
    let base = match &source.base {
        Some(BaseSource::Bundle(path)) => {
            let SysrootBundle { set, mut artifacts } = SysrootBundle::read(&read_file(Path::new(path.as_str()))?)?;
            let lookup = |digest| artifacts.remove(&digest).ok_or_else(|| text!("the bundle holds no {digest}"));
            Some(lay_base(set, triple, lookup)?)
        }
        Some(BaseSource::Sabi(dir)) => {
            let (file, store) = sabi_directory(dir)?;
            let Some(set) = file.libraries else {
                return Err(text!("the programs file of {dir} names no `libraries`"));
            };
            Some(lay_base(set, triple, |digest| stored(&store, digest))?)
        }
        None => None,
    };

    seeded(programs, base)
}

/// The `programs` file of Sabi's toolchain directory `dir`, and the directory of its store.
fn sabi_directory(dir: &str) -> Result<(ProgramsFile, PathBuf), Str> {
    let dir = Path::new(dir);
    let bytes = read_file(&dir.join("programs"))?;
    let text = str::from_utf8(&bytes).map_err(|_| text!("the programs file is not UTF-8"))?;

    Ok((ProgramsFile::parse(text)?, dir.join("store")))
}

/// The artifact `digest` in the store at `store`, checked to be the bytes its digest names.
fn stored(store: &Path, digest: Digest) -> Result<Vec<u8>, Str> {
    let name = digest.to_string();
    let bytes = read_file(&store.join(&name[..2]).join(&name))?;
    if Digest::of(&bytes) != digest {
        return Err(text!("the store's {name} is not the bytes its digest names"));
    }

    Ok(bytes)
}

/// The bytes of the file at `path`.
#[allow(
    clippy::disallowed_methods,
    reason = "a seed is read on the compute runner, outside actor turns, as genesis is"
)]
fn read_file(path: &Path) -> Result<Vec<u8>, Str> {
    fs::read(path).map_err(|error| text!("{} does not read: {error}", path.display()))
}
