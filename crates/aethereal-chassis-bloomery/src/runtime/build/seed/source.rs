//! Where a seed is read from, and what it comes to: Sabi's programs and a base layer of prebuilt crates, read from the
//! files Sabi's own tools leave, and laid out as the journal keeps them (ADR-0071).
//!
//! Sabi names three layouts this reads:
//!
//! - **Its programs directory**: `analyse.wasm`, `emit.wasm`, and `link.wasm`, each a raw module, or each gzipped
//!   beside it as Sabi releases them (`analyse.wasm.gz`, ...), which is read in its place.
//! - **Its toolchain directory**: a `programs` file of `analyse=`, `emit=`, `link=`, and optionally `libraries=` and
//!   `extra_libraries=` lines, each naming an artifact by its digest, and the store `store/<ab>/<digest>` holding each:
//!   the programs as framed `Module`s, the `LibrarySet` of the sysroot, and the `LibrarySet` of prebuilt third-party
//!   crates and procedural macros, each with every artifact it reaches.
//! - **A bundle**: `WRB1`, the digest of a `LibrarySet`, a count, then each framed artifact of its closure as its
//!   digest, its length, and its bytes, read via the shared [`Bundle`] seam in `aethereal-bloomery-build`.
//!
//! A program or a bundle that begins with gzip's magic is unpacked as it is read, within [`MOST_UNPACKED_BYTES`], so a
//! small file that unpacks without end is refused before it fills memory. Store entries are read raw, as each is
//! checked against its digest. Reading a layout is pure, over bytes it is handed or a lookup of the store; only
//! [`load`] and the bundle/program loaders touch the disk, on the compute runner, as genesis does.

pub use aethereal_bloomery_build::Bundle;

use super::freshness::load_sidecar;
use aethereal_bloomery_build::repack::RepackProcMacro;
use aethereal_bloomery_build::sidecar::SidecarRecipe;
use aethereal_bloomery_build::{
    BaseCrateDigest, BaseHealth, BaseLayer, BaseSources, LaidBase, SabiToolchain, lay_base,
};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Ref};
use aethereal_bloomery_views::{BASE_LAYER, BASE_SOURCES, SABI_TOOLCHAIN};
use aethereal_data::{Digest, Plain, Str, text};
use core::fmt::Display;
use core::str;
use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use sabi_contracts::{LibrarySet, Module, unframe};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read, Write as _};
use std::path::{Path, PathBuf};

/// The most bytes a gzipped program or bundle unpacks to: room for Sabi's largest release artifact, its front end of
/// more than a hundred mebibytes, several times over.
pub const MOST_UNPACKED_BYTES: u64 = 1 << 30;

/// The two bytes a gzip stream begins with.
pub const GZIP_MAGIC: [u8; 2] = [0x1F, 0x8B];

/// Where Sabi's three programs are read from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_seed.toolchain_source")]
pub enum ToolchainSource {
    /// A directory holding `analyse.wasm`, `emit.wasm`, and `link.wasm`.
    Programs(Str),
    /// Sabi's toolchain directory: its `programs` file, and its store.
    Sabi(Str),
}

/// Where one `LibrarySet` of the base layer is read from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_seed.set_source")]
pub enum SetSource {
    /// A `WRB1` bundle of the set.
    Bundle(Str),
    /// Sabi's toolchain directory: the set its `programs` file names, and its store.
    Sabi(Str),
}

/// Where the base layer's prebuilt crates are read from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_seed.base_source")]
pub struct BaseSource {
    /// The sysroot's set: a bundle, or the set the `libraries=` line of Sabi's toolchain directory names.
    pub sysroot: SetSource,
    /// The set of prebuilt third-party crates and procedural macros laid over the sysroot, when one is: a bundle, or the
    /// set the `extra_libraries=` line of Sabi's toolchain directory names, none when its `programs` file names none.
    pub libraries: Option<SetSource>,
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

/// What Sabi's `programs` file names: each program's digest, the sysroot's `LibrarySet` when it names one, and the
/// `LibrarySet` of prebuilt libraries when it names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramsFile {
    /// `analyse=`.
    pub analyse: Digest,
    /// `emit=`.
    pub emit: Digest,
    /// `link=`.
    pub link: Digest,
    /// `libraries=`, when given: the sysroot.
    pub libraries: Option<Digest>,
    /// `extra_libraries=`, when given: the prebuilt libraries.
    pub extra_libraries: Option<Digest>,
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
            if !matches!(key, "analyse" | "emit" | "link" | "libraries" | "extra_libraries") {
                return Err(text!("`{key}` is not analyse, emit, link, libraries, or extra_libraries"));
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
            extra_libraries: named.get("extra_libraries").copied(),
        })
    }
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

/// Whether a seed also stages a [`BaseSources`] metadata artifact and moves [`BASE_SOURCES`] to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_seed.base_sources_ref")]
pub enum BaseSourcesRef {
    /// No sidecar metadata or degraded base health was recorded for this seed.
    #[default]
    Absent,
    /// The staged [`BaseSources`] reference written beside the seeded [`BaseLayer`].
    Present(Ref<BaseSources>),
}

/// Sidecar per-crate digests, proc-macro manifest, and startup health recorded alongside a seeded [`BaseLayer`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeedBaseMetadata {
    /// Workspace-relative crate directories and their Merkle subtree digests from `<bundle>.sources.toml`.
    pub crates: Vec<BaseCrateDigest>,
    /// Workspace procedural macro crates listed in `<bundle>.sources.toml`'s `[repack]` recipe.
    pub proc_macros: Vec<RepackProcMacro>,
    /// Startup health of the seeded base layer.
    pub health: BaseHealth,
}

impl SeedBaseMetadata {
    /// Whether this metadata carries sidecar crate digests, proc-macro listings, or non-healthy base health.
    #[must_use]
    pub const fn should_record(&self) -> bool {
        !self.crates.is_empty() || !self.proc_macros.is_empty() || !self.health.is_healthy()
    }
}

/// What a seed lays down: each blob to keep first, then one batch of the toolchain and base layer and the heads moved
/// to them.
#[derive(Debug)]
pub struct Seeded {
    /// Each raw blob to keep in the journal before the batch: the programs and the base layer's artifacts.
    pub blobs: Vec<Vec<u8>>,
    /// The batch: the [`SabiToolchain`], [`BaseLayer`], and optional [`BaseSources`] artifacts, and the moves of
    /// [`SABI_TOOLCHAIN`], [`BASE_LAYER`], and [`BASE_SOURCES`] to them.
    pub batch: Batch,
    /// The toolchain seeded, when one is.
    pub toolchain: Option<Ref<SabiToolchain>>,
    /// The base layer seeded, when one is.
    pub base: Option<Ref<BaseLayer>>,
    /// The base layer source metadata seeded, when sidecar digests or degraded health are present.
    pub base_sources: BaseSourcesRef,
}

/// Lays `programs` and `base` out as the journal keeps them: each blob, and a batch staging the toolchain and the base
/// layer and moving their heads to them. Seeding the same files twice comes to the same references, so a seed already
/// in place is told apart from a new one by its heads alone.
///
/// # Errors
///
/// Why an artifact or event does not stage, or that neither was given, so there is nothing to seed.
pub fn seeded(programs: Option<Programs>, base: Option<LaidBase>) -> Result<Seeded, Str> {
    seeded_with_metadata(programs, base, SeedBaseMetadata::default())
}

/// Like [`seeded`], additionally staging [`BaseSources`] and moving [`BASE_SOURCES`] when `metadata` carries sidecar
/// crate digests, proc-macro records, or degraded base health.
///
/// # Errors
///
/// Why an artifact or event does not stage, or that neither a toolchain nor a base layer was given.
pub fn seeded_with_metadata(
    programs: Option<Programs>,
    base: Option<LaidBase>,
    metadata: SeedBaseMetadata,
) -> Result<Seeded, Str> {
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
    let mut base_sources = BaseSourcesRef::Absent;
    let base = match base {
        Some(LaidBase { base, artifacts }) => {
            blobs.extend(artifacts);
            let staged = batch.stage(&base).map_err(unstaged)?;
            batch.event(&BASE_LAYER.move_to(staged).into_event(), Cause::Seed).map_err(unstaged)?;
            if metadata.should_record() {
                let sources = BaseSources {
                    base: staged,
                    crates: metadata.crates,
                    proc_macros: metadata.proc_macros,
                    health: metadata.health,
                };
                let staged_sources = batch.stage(&sources).map_err(unstaged)?;
                batch.event(&BASE_SOURCES.move_to(staged_sources).into_event(), Cause::Seed).map_err(unstaged)?;
                base_sources = BaseSourcesRef::Present(staged_sources);
            }
            Some(staged)
        }
        None => None,
    };
    if toolchain.is_none() && base.is_none() {
        return Err(text!("the seed names neither a toolchain nor a base layer"));
    }

    Ok(Seeded { blobs, batch, toolchain, base, base_sources })
}

/// Why the seed did not stage, as text.
fn unstaged(error: impl Display) -> Str {
    text!("the seed does not stage: {error}")
}

/// Reads Sabi's `analyse.wasm`, `emit.wasm`, and `link.wasm` from `source`.
///
/// # Errors
///
/// A file does not read, unpack, or decode as a Sabi `Module`.
#[allow(
    clippy::disallowed_methods,
    reason = "a seed or repacker reads toolchain programs on a blocking worker outside actor turns"
)]
pub fn load_programs(source: &ToolchainSource) -> Result<Programs, Str> {
    match source {
        ToolchainSource::Programs(dir) => {
            let read = |name: &str| read_program(Path::new(dir.as_str()), name);
            Ok(Programs { analyse: read("analyse.wasm")?, emit: read("emit.wasm")?, link: read("link.wasm")? })
        }
        ToolchainSource::Sabi(dir) => {
            let (file, store) = sabi_directory(dir)?;
            let module = |digest| {
                unframe::<Module>(&stored(&store, digest)?)
                    .map(|module| module.0)
                    .map_err(|error| text!("the program {digest} is not a module: {error}"))
            };
            Ok(Programs { analyse: module(file.analyse)?, emit: module(file.emit)?, link: module(file.link)? })
        }
    }
}

/// Reads a `WRB1` bundle file from `path`, raw or gzipped, and returns both the parsed [`Bundle`] and whether the
/// on-disk bytes were gzipped.
///
/// # Errors
///
/// The file does not read, unpack, or validate as `WRB1`.
#[allow(
    clippy::disallowed_methods,
    reason = "a seed or repacker reads bundle files on a blocking worker outside actor turns"
)]
pub fn load_bundle_file(path: &Path) -> Result<(Bundle, bool), Str> {
    let raw = read_file(path)?;
    let was_gzipped = raw.starts_with(&GZIP_MAGIC);
    let unpacked = unpacked(path, raw)?;
    let bundle = Bundle::read(&unpacked).map_err(|why| text!("{}: {why}", path.display()))?;

    Ok((bundle, was_gzipped))
}

/// Reads the sysroot `LibrarySet` and every `CrateMetadata` artifact it cites from `source`, omitting `.o` objects.
///
/// # Errors
///
/// The bundle or Sabi store does not read or validate.
#[allow(
    clippy::disallowed_methods,
    reason = "a repacker reads the sysroot set on a blocking worker outside actor turns"
)]
pub fn load_sysroot_for_compile(source: &SetSource) -> Result<(LibrarySet, BTreeMap<Digest, Vec<u8>>), Str> {
    match source {
        SetSource::Bundle(path) => {
            let (bundle, _) = load_bundle_file(Path::new(path.as_str()))?;
            let set = bundle.library_set()?;
            let mut needed = BTreeMap::new();
            for library in &set.libraries {
                let meta_digest = aethereal_bloomery_build::sabi::from_sabi(library.metadata.digest());
                if let Some(bytes) = bundle.artifacts.get(&meta_digest) {
                    needed.insert(meta_digest, bytes.clone());
                }
            }
            Ok((set, needed))
        }
        SetSource::Sabi(dir) => {
            let (file, store) = sabi_directory(dir)?;
            let set_digest = file.libraries.ok_or_else(|| text!("the programs file of {dir} names no `libraries`"))?;
            let set_bytes = stored(&store, set_digest)?;
            let set = unframe::<LibrarySet>(&set_bytes)
                .map_err(|error| text!("the sysroot set {set_digest} does not read: {error}"))?;
            let mut needed = BTreeMap::new();
            for library in &set.libraries {
                let meta_digest = aethereal_bloomery_build::sabi::from_sabi(library.metadata.digest());
                needed.insert(meta_digest, stored(&store, meta_digest)?);
            }
            Ok((set, needed))
        }
    }
}

/// Reads what `source` names from the disk, and lays it out.
///
/// # Errors
///
/// Why a file does not read, or does not read as the layout it is named as.
pub fn load(source: &SeedSource) -> Result<Seeded, Str> {
    load_with_health(source, BaseHealth::Healthy)
}

/// Reads what `source` names from disk, attaches any `.sources.toml` per-crate digests and `health`, and lays it out.
///
/// # Errors
///
/// Why a file does not read, or does not read as the layout it is named as.
pub fn load_with_health(source: &SeedSource, health: BaseHealth) -> Result<Seeded, Str> {
    let programs = match &source.toolchain {
        Some(toolchain) => Some(load_programs(toolchain)?),
        None => None,
    };
    let base = match &source.base {
        Some(base) => Some(lay(base, source.triple.clone())?),
        None => None,
    };
    let metadata = load_base_metadata(source.base.as_ref(), health);

    seeded_with_metadata(programs, base, metadata)
}

/// Reads `<bundle>.sources.toml` per-crate digests and proc-macro entries beside a configured libraries bundle.
fn load_base_metadata(base: Option<&BaseSource>, health: BaseHealth) -> SeedBaseMetadata {
    let Some(SetSource::Bundle(bundle_path)) = base.and_then(|source| source.libraries.as_ref()) else {
        return SeedBaseMetadata { health, ..SeedBaseMetadata::default() };
    };
    let Some(sidecar) = load_sidecar(Path::new(bundle_path.as_str())) else {
        return SeedBaseMetadata { health, ..SeedBaseMetadata::default() };
    };
    let crates = sidecar
        .crates
        .into_iter()
        .filter_map(|(path, hex)| Digest::from_hex(hex.as_str()).map(|tree| BaseCrateDigest { path, tree }))
        .collect();
    let proc_macros = match sidecar.recipe {
        SidecarRecipe::Present(recipe) => recipe.proc_macros,
        SidecarRecipe::Absent => Vec::new(),
    };

    SeedBaseMetadata { crates, proc_macros, health }
}

/// The base layer `source` names, for `triple`: the sysroot's set and the prebuilt libraries' set when one is named,
/// each artifact read from whichever bundle or store holds it.
fn lay(source: &BaseSource, triple: Str) -> Result<LaidBase, Str> {
    let mut held = Held::default();
    let sysroot = match &source.sysroot {
        SetSource::Bundle(path) => held.bundle(path)?,
        SetSource::Sabi(dir) => {
            let (file, store) = sabi_directory(dir)?;
            held.stores.push(store);
            file.libraries.ok_or_else(|| text!("the programs file of {dir} names no `libraries`"))?
        }
    };
    let libraries = match &source.libraries {
        Some(SetSource::Bundle(path)) => Some(held.bundle(path)?),
        Some(SetSource::Sabi(dir)) => {
            let (file, store) = sabi_directory(dir)?;
            held.stores.push(store);
            file.extra_libraries
        }
        None => None,
    };

    lay_base(sysroot, libraries, triple, |digest| held.artifact(digest))
}

/// Where the artifacts of a base layer's sets are read from: the bundles read, and the stores of Sabi's toolchain
/// directories.
#[derive(Default)]
struct Held {
    /// Every artifact of every bundle read, by its digest.
    bundled: BTreeMap<Digest, Vec<u8>>,
    /// Each store, in the order named.
    stores: Vec<PathBuf>,
}

impl Held {
    /// Reads the bundle at `path`, raw or gzipped, keeping its artifacts, and answers its set.
    fn bundle(&mut self, path: &str) -> Result<Digest, Str> {
        let Bundle { set, artifacts } =
            Bundle::read(&read_unpacked(Path::new(path))?).map_err(|why| text!("{path}: {why}"))?;
        self.bundled.extend(artifacts);

        Ok(set)
    }

    /// The artifact `digest`, from a bundle read or the first store holding it.
    fn artifact(&self, digest: Digest) -> Result<Vec<u8>, Str> {
        if let Some(bytes) = self.bundled.get(&digest) {
            return Ok(bytes.clone());
        }
        let mut why = text!("no bundle or store holds {digest}");
        for store in &self.stores {
            match stored(store, digest) {
                Ok(bytes) => return Ok(bytes),
                Err(error) => why = error,
            }
        }

        Err(why)
    }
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

/// The program `name` in the directory `dir`: `<name>.gz` unpacked when it is there, and `<name>` otherwise.
#[allow(
    clippy::disallowed_methods,
    reason = "a seed is read on the compute runner, outside actor turns, as genesis is"
)]
fn read_program(dir: &Path, name: &str) -> Result<Vec<u8>, Str> {
    let packed = dir.join(format!("{name}.gz"));
    match fs::read(&packed) {
        Ok(bytes) => unpacked(&packed, bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => read_unpacked(&dir.join(name)),
        Err(error) => Err(text!("{} does not read: {error}", packed.display())),
    }
}

/// The bytes of the file at `path`, unpacked when they are gzipped.
fn read_unpacked(path: &Path) -> Result<Vec<u8>, Str> {
    unpacked(path, read_file(path)?)
}

/// `bytes`, read from `path`, unpacked when they begin with gzip's magic, and as they are otherwise.
fn unpacked(path: &Path, bytes: Vec<u8>) -> Result<Vec<u8>, Str> {
    if !bytes.starts_with(&GZIP_MAGIC) {
        return Ok(bytes);
    }

    gunzip(&bytes, MOST_UNPACKED_BYTES).map_err(|why| text!("{} {why}", path.display()))
}

/// Compresses `bytes` as deterministic gzip (no filename, no mtime).
///
/// # Errors
///
/// The gzip encoder failed.
pub fn gzip_bytes(bytes: &[u8]) -> Result<Vec<u8>, Str> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).map_err(|error| text!("gzip write failed: {error}"))?;

    encoder.finish().map_err(|error| text!("gzip finish failed: {error}"))
}

/// What the gzip stream `packed`, of one member or several, unpacks to, when that is at most `most_bytes`.
///
/// # Errors
///
/// Why it does not unpack: it is no gzip stream, its checksum or length does not match what it unpacked to, or it
/// unpacks past `most_bytes`, which is refused as soon as it is passed rather than once all of it is unpacked.
pub fn gunzip(packed: &[u8], most_bytes: u64) -> Result<Vec<u8>, Str> {
    let mut bytes = Vec::new();
    MultiGzDecoder::new(packed)
        .take(most_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| text!("does not unpack as gzip: {error}"))?;
    let is_within = u64::try_from(bytes.len()).is_ok_and(|length| length <= most_bytes);
    if !is_within {
        return Err(text!("unpacks past {most_bytes} bytes"));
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
