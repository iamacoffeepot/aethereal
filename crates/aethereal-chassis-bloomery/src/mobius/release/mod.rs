//! Bloomery's genesis [`Release`] artifact and pure-Mobius source-ball preparation (zero Git coupling).
//!
//! A [`Release`] captures one self-contained build of Bloomery inside the journal: its typed [`ReleaseVersion`], its
//! complete buildable source tree as a `mobius.commit`, its shipped standalone `.wasm` program modules, its shipped
//! UI screen `.wasm` modules, and its default [`ReactorSet`].

mod version;

pub use version::{ReleaseVersion, VersionError};

use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::{Bound, FixedStr, Plain, Str, text, to_bytes};
use aethereal_mobius_effects::lifecycle::Booted;
use aethereal_mobius_journal::{Batch, Blob, Cause, Head, Ref, Symbol};
use aethereal_mobius_reactor::ReactorSet;
use aethereal_mobius_tree::archive::{
    DEFAULT_MAX_ARCHIVE_BYTES, TreeArchive, default_workspace_filter, import_archive, snapshot_directory,
    unpack_archive,
};
use aethereal_mobius_tree::{
    BlobWrite, Commit, CommitWrite, LandedBlob, LandedHistory, MemoryStore, land_tree_and_commits,
};
use core::error::Error;
use core::fmt;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The journal head pointing to the latest shipped [`Release`].
pub const RELEASE_HEAD: Head<Release> = Head::new(Symbol::new("bloomery/release"));

/// The journal head pointing to the upstream release source [`Commit`] (owned by shipped releases).
pub const UPSTREAM_SOURCE: Head<Commit> = Head::new(Symbol::new("engine/upstream"));

/// The journal head pointing to the mutable self-hosted source [`Commit`] (owned by the user and their agents).
pub const MAIN_SOURCE: Head<Commit> = Head::new(Symbol::new("engine/main"));

/// The journal head pointing to the active [`ReactorSet`] (matches `ReactorSettings::default().reactor_set_symbol`).
pub const ACTIVE_REACTORS: Head<ReactorSet> = Head::new(Symbol::new("reactors/active"));

/// Logical name of Bloomery's bundled default UI screen module (`VoidBackdrop` + `Desk`) in [`Release::screens`].
pub const DEFAULT_SHELL_SCREEN: &str = "bloomery";

/// One self-contained Bloomery release recorded in the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.release")]
pub struct Release {
    /// Typed release version (`major.minor.patch[-pre]`).
    pub version: ReleaseVersion,
    /// Complete buildable workspace source tree as a Mobius [`Commit`].
    pub source: Ref<Commit>,
    /// Pre-built standalone `.wasm` program modules shipped with this release, by logical name.
    pub programs: BTreeMap<FixedStr<64>, Ref<Blob>>,
    /// Pre-built UI guest screen `.wasm` modules shipped with this release, by logical name.
    pub screens: BTreeMap<FixedStr<64>, Ref<Blob>>,
    /// Default views and reactors shipped with this release.
    pub reactors: Ref<ReactorSet>,
}

/// Where [`Boot`](super::Boot) loads the genesis source ball from when seeding a fresh journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.genesis_source")]
pub enum GenesisSource {
    /// Unpack a compressed [`TreeArchive`] file from disk.
    PackFile(Str),
    /// Snapshot a workspace directory live on disk (dev mode).
    Directory(Str),
    /// Use the source pack embedded in this binary at build time.
    Embedded,
}

/// Returns the compile-time embedded genesis source pack bytes when built with `AETHEREAL_BLOOMERY_SOURCE_PACK`.
#[must_use]
pub const fn embedded_source_pack() -> Option<&'static [u8]> {
    #[cfg(bloomery_embedded_source)]
    {
        Some(include_bytes!(env!("AETHEREAL_BLOOMERY_SOURCE_PACK")))
    }
    #[cfg(not(bloomery_embedded_source))]
    {
        None
    }
}

/// Returns the compiled default UI screen `.wasm` module (`VoidBackdrop` + `Desk`) when built with `bundled`.
#[must_use]
pub const fn bundled_shell_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(include_bytes!(env!("AETHEREAL_BLOOMERY_WASM")))
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Host CPU job that loads a [`GenesisSource`], imports its [`TreeArchive`] into a [`MemoryStore`], and builds the
/// blob handles and atomic journal [`Batch`] for genesis seeding + [`Booted`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.prepare_genesis")]
pub struct PrepareGenesis {
    /// Where to read the genesis source ball from.
    pub source: GenesisSource,
    /// Release version recorded in [`Release`].
    pub version: ReleaseVersion,
    /// Wall-clock timestamp carried on the [`Booted`] event committed alongside genesis.
    pub started_millis: u64,
    /// Whether to include the compiled bundled shell screen `.wasm` blob (when built with `bundled`).
    pub include_bundled_shell: bool,
}

/// Outcome of [`PrepareGenesis`]: zero-copy engine blob handles ready to stage, plus the atomic [`Batch`] bytes.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.boot.genesis_prepared")]
pub enum GenesisPrepared {
    /// Ready to stage `blobs` in the journal and then append `batch`.
    Ready {
        /// File and `.wasm` blobs to stage via `Journal::Stage` before appending `batch`.
        blobs: Vec<Bytes>,
        /// Encoded [`Batch`] containing trees, root commit, release, head moves, and [`Booted`].
        batch: Bytes,
    },
    /// Loading, unpacking, or encoding the genesis source failed.
    Failed { detail: Str },
}

/// Prepared genesis payload before placing bytes into the engine's blob store.
#[derive(Debug)]
pub struct PreparedGenesis {
    /// Blobs to stage ahead of `batch`.
    pub blobs: Vec<LandedBlob>,
    /// Atomic batch containing trees, commit, reactor set, release, head moves, and `Booted`.
    pub batch: Batch,
    /// Reference of the root source commit.
    pub commit: Ref<Commit>,
    /// Reference of the genesis release artifact.
    pub release: Ref<Release>,
}

/// Why preparing a genesis release batch failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenesisError {
    detail: Str,
}

impl GenesisError {
    const fn new(detail: Str) -> Self {
        Self { detail }
    }
}

impl fmt::Display for GenesisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.detail.as_str())
    }
}

impl Error for GenesisError {}

/// Builds a [`PreparedGenesis`] from an in-memory [`TreeArchive`], version, optional screen/program `.wasm` blobs,
/// default [`ReactorSet`], and `started_millis`.
///
/// # Errors
///
/// [`GenesisError`] if importing the archive, landing its trees/commits, or encoding the batch fails.
pub fn prepare_genesis_from_archive(
    archive: &TreeArchive,
    version: ReleaseVersion,
    programs_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    screens_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    reactors: &ReactorSet,
    started_millis: u64,
) -> Result<PreparedGenesis, GenesisError> {
    let mut store = MemoryStore::new();
    let root_tree = import_archive(archive, &mut store).map_err(|error| GenesisError::new(text!("{error}")))?;
    let commit_value = Commit {
        tree: root_tree,
        parents: Vec::new(),
        message: text!("genesis release {version}"),
        author: Some(Str::from_static("bloomery")),
    };
    let commit = store.write_commit(&commit_value).map_err(|error| GenesisError::new(text!("{error}")))?;

    let mut batch = Batch::new();
    let LandedHistory { mut blobs, .. } =
        land_tree_and_commits(&store, commit, &mut batch).map_err(|error| GenesisError::new(text!("{error}")))?;

    let mut programs = BTreeMap::new();
    for (name, bytes) in programs_wasm {
        let reference = store.write_blob(&Blob(bytes.clone())).map_err(|error| GenesisError::new(text!("{error}")))?;
        blobs.push(LandedBlob { reference, bytes: bytes.clone() });
        programs.insert(*name, reference);
    }

    let mut screens = BTreeMap::new();
    for (name, bytes) in screens_wasm {
        let reference = store.write_blob(&Blob(bytes.clone())).map_err(|error| GenesisError::new(text!("{error}")))?;
        blobs.push(LandedBlob { reference, bytes: bytes.clone() });
        screens.insert(*name, reference);
    }

    let reactors_ref = batch.stage(reactors).map_err(|error| GenesisError::new(text!("{error}")))?;
    let release_value = Release { version, source: commit, programs, screens, reactors: reactors_ref };
    let release = batch.stage(&release_value).map_err(|error| GenesisError::new(text!("{error}")))?;

    batch
        .event(&RELEASE_HEAD.move_to(release).into_event(), Cause::Seed)
        .map_err(|error| GenesisError::new(text!("{error}")))?;
    batch
        .event(&UPSTREAM_SOURCE.move_to(commit).into_event(), Cause::Seed)
        .map_err(|error| GenesisError::new(text!("{error}")))?;
    batch
        .event(&MAIN_SOURCE.move_to(commit).into_event(), Cause::Seed)
        .map_err(|error| GenesisError::new(text!("{error}")))?;
    if !reactors.views.is_empty() || !reactors.reactors.is_empty() {
        batch
            .event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed)
            .map_err(|error| GenesisError::new(text!("{error}")))?;
    }
    batch.event(&Booted { started_millis }, Cause::Seed).map_err(|error| GenesisError::new(text!("{error}")))?;

    Ok(PreparedGenesis { blobs, batch, commit, release })
}

#[allow(clippy::disallowed_methods, reason = "PrepareGenesis runs on the host CPU runner outside actor turns")]
fn load_archive(source: &GenesisSource) -> Result<TreeArchive, GenesisError> {
    match source {
        GenesisSource::PackFile(path) => {
            let bytes = fs::read(Path::new(path.as_str()))
                .map_err(|error| GenesisError::new(text!("failed to read {}: {error}", path.as_str())))?;
            unpack_archive(&bytes, DEFAULT_MAX_ARCHIVE_BYTES).map_err(|error| GenesisError::new(text!("{error}")))
        }
        GenesisSource::Directory(path) => snapshot_directory(Path::new(path.as_str()), default_workspace_filter)
            .map_err(|error| GenesisError::new(text!("{error}"))),
        GenesisSource::Embedded => {
            let Some(bytes) = embedded_source_pack() else {
                return Err(GenesisError::new(Str::from_static("binary has no embedded genesis source pack")));
            };
            unpack_archive(bytes, DEFAULT_MAX_ARCHIVE_BYTES).map_err(|error| GenesisError::new(text!("{error}")))
        }
    }
}

impl Job for PrepareGenesis {
    type Done = GenesisPrepared;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<GenesisPrepared, Fault> {
        let archive = match load_archive(&self.source) {
            Ok(archive) => archive,
            Err(error) => return Ok(GenesisPrepared::Failed { detail: error.detail }),
        };
        let mut screens = BTreeMap::new();
        if self.include_bundled_shell
            && let Some(wasm) = bundled_shell_wasm()
            && let Ok(name) = FixedStr::<64>::try_from(DEFAULT_SHELL_SCREEN)
        {
            screens.insert(name, wasm.to_vec());
        }
        let prepared = match prepare_genesis_from_archive(
            &archive,
            self.version,
            &BTreeMap::new(),
            &screens,
            &ReactorSet::default(),
            self.started_millis,
        ) {
            Ok(prepared) => prepared,
            Err(error) => return Ok(GenesisPrepared::Failed { detail: error.detail }),
        };
        let batch_bytes = match to_bytes(&prepared.batch) {
            Ok(bytes) => bytes,
            Err(error) => return Ok(GenesisPrepared::Failed { detail: text!("{error}") }),
        };
        let blobs = prepared.blobs.into_iter().map(|blob| job.put(blob.bytes)).collect();
        let batch = job.put(batch_bytes);

        Ok(GenesisPrepared::Ready { blobs, batch })
    }
}
