//! Bloomery's genesis [`Release`] artifact and pure-Bloomery source-ball preparation (zero Git coupling).
//!
//! A [`Release`] captures one self-contained build of Bloomery inside the journal: its typed [`ReleaseVersion`], its
//! complete buildable source tree as a `bloomery.commit`, its shipped standalone `.wasm` program modules, its shipped
//! UI screen `.wasm` modules, and its default [`ReactorSet`].

pub use aethereal_bloomery_views::{
    ACTIVE_REACTORS, AgentView, BACKDROP_SCREEN, BASE_LAYER, BranchView, BuildEntry, BuildQuery, BuildSnapshot,
    BuildView, DEFAULT_SHELL_SCREEN, DEPLOYED_SOURCE, GenesisQuery, GenesisSnapshot, GenesisView, MAIN_SOURCE,
    RELEASE_HEAD, Release, ReleaseVersion, SABI_TOOLCHAIN, TREE_PROGRAMS_KEY, UPSTREAM_SOURCE, VersionError,
};

use aethereal_actor::{Anywhere, BlockingTurn, Bytes, Fault, actor};
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Ref};
use aethereal_bloomery_llm::{SessionReactor, SessionView};
use aethereal_bloomery_reactor::{Reactor, ReactorRef, ReactorSet, View, ViewRef};
use aethereal_bloomery_reactors::DeskReactor;
use aethereal_bloomery_tree::archive::{
    DEFAULT_MAX_ARCHIVE_BYTES, TreeArchive, default_workspace_filter, import_archive, snapshot_directory,
    unpack_archive,
};
use aethereal_bloomery_tree::{
    BlobWrite, Commit, CommitWrite, LandedBlob, LandedHistory, MemoryStore, land_tree_and_commits,
};
use aethereal_data::{Bound, Digest, FixedStr, Plain, Str, text, to_bytes};
use core::error::Error;
use core::fmt;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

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
    /// Seed an empty initial workspace tree alongside Bloomery's bundled genesis `.wasm` modules.
    Empty,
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

/// Returns the compiled default UI screen `.wasm` module (`Desk`) when built with `bundled`.
#[must_use]
pub const fn bundled_shell_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        use aethereal_ui::DefaultPin;
        Some(aethereal_bloomery_desk::Desk::WASM)
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled back layer's `.wasm` module (`VoidBackdrop`), a module of its own, when built with `bundled`.
#[must_use]
pub const fn bundled_backdrop_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        use aethereal_ui::DefaultPin;
        Some(aethereal_bloomery_backdrop::VoidBackdrop::WASM)
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled Pong game screen `.wasm` module (`Pong`), when built with `bundled`.
#[must_use]
pub const fn bundled_pong_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        use aethereal_ui::DefaultPin;
        Some(aethereal_bloomery_pong::Pong::WASM)
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled Sandbox stage `.wasm` module (`Sandbox`), when built with `bundled`.
#[must_use]
pub const fn bundled_sandbox_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        use aethereal_ui::DefaultPin;
        Some(aethereal_bloomery_sandbox::Sandbox::WASM)
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled Scratchpad corkboard `.wasm` module (`Scratchpad`), when built with `bundled`.
#[must_use]
pub const fn bundled_scratchpad_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        use aethereal_ui::DefaultPin;
        Some(aethereal_bloomery_scratchpad::Scratchpad::WASM)
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled genesis tree programs `.wasm` bundle when built with `bundled`.
#[must_use]
pub const fn bundled_programs_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(include_bytes!(env!("AETHEREAL_BLOOMERY_PROGRAMS_WASM")))
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled genesis views `.wasm` bundle (`SessionView`, `GenesisView`, `BuildView`, `BranchView`) when built with
/// `bundled`.
#[must_use]
pub const fn bundled_views_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(include_bytes!(env!("AETHEREAL_BLOOMERY_VIEWS_WASM")))
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled genesis reactors `.wasm` bundle (`SessionReactor`, `DeskReactor`) when built with
/// `bundled`.
#[must_use]
pub const fn bundled_reactors_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(include_bytes!(env!("AETHEREAL_BLOOMERY_REACTORS_WASM")))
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
    /// Whether to include the compiled bundled shell screen and genesis `.wasm` blobs (when built with
    /// `bundled`).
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

/// Request to check whether the running binary's bundled views and reactors differ from `current_active` in the
/// journal and, if so, build the atomic [`ACTIVE_REACTORS`] refresh + [`Booted`] batch off the step thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.prepare_reactor_refresh")]
pub struct PrepareReactorRefresh {
    /// Current `ACTIVE_REACTORS` target digest in the journal, when set.
    pub current_active: Option<Digest>,
    /// Wall-clock timestamp carried on the [`Booted`] event committed alongside the refresh.
    pub started_millis: u64,
}

/// Outcome of [`PrepareReactorRefresh`].
#[derive(Debug, Bound)]
#[kind(name = "bloomery.boot.reactor_refresh_prepared")]
pub enum ReactorRefreshPrepared {
    /// The journal's `ACTIVE_REACTORS` already matches this binary's bundled views and reactors (or none are bundled).
    UpToDate,
    /// Ready to stage `blobs` and atomically move `ACTIVE_REACTORS` + append [`Booted`].
    Refresh { blobs: Vec<Bytes>, batch: Bytes },
    /// Preparing the refresh batch failed.
    Failed { detail: Str },
}

/// Builds the bundled [`ReactorSet`] and staged `.wasm` blobs from `views_wasm` and `reactors_wasm`.
fn build_bundled_reactors(
    store: &mut MemoryStore,
    blobs: &mut Vec<LandedBlob>,
    views_wasm: Option<&[u8]>,
    reactors_wasm: Option<&[u8]>,
) -> Result<ReactorSet, GenesisError> {
    let mut reactors = ReactorSet::default();
    if let Some(bytes) = views_wasm {
        let bundle = store.write_blob(&Blob(bytes.to_vec())).map_err(|error| GenesisError::new(text!("{error}")))?;
        blobs.push(LandedBlob { reference: bundle, bytes: bytes.to_vec() });
        for name in [SessionView::NAME, GenesisView::NAME, BuildView::NAME, BranchView::NAME, AgentView::NAME] {
            reactors.views.insert(name, ViewRef { bundle, name });
        }
    }
    if let Some(bytes) = reactors_wasm {
        let bundle = store.write_blob(&Blob(bytes.to_vec())).map_err(|error| GenesisError::new(text!("{error}")))?;
        blobs.push(LandedBlob { reference: bundle, bytes: bytes.to_vec() });
        for name in [SessionReactor::NAME, DeskReactor::NAME] {
            reactors.reactors.insert(name, ReactorRef { bundle, name, config: None });
        }
    }
    Ok(reactors)
}

/// Prepares an atomic [`ACTIVE_REACTORS`] refresh batch when `views_wasm` / `reactors_wasm` yield a [`ReactorSet`]
/// digest different from `current_active`.
///
/// # Errors
///
/// [`GenesisError`] if hashing or encoding the reactor artifacts fails.
/// Prepared atomic [`ACTIVE_REACTORS`] refresh batch and its staged `.wasm` blobs.
#[derive(Debug)]
pub struct PreparedReactorRefresh {
    pub blobs: Vec<LandedBlob>,
    pub batch: Batch,
    pub reactors: Ref<ReactorSet>,
}

pub fn prepare_reactor_refresh(
    current_active: Option<Digest>,
    views_wasm: Option<&[u8]>,
    reactors_wasm: Option<&[u8]>,
    started_millis: u64,
) -> Result<Option<PreparedReactorRefresh>, GenesisError> {
    let mut store = MemoryStore::new();
    let mut blobs = Vec::new();
    let reactors = build_bundled_reactors(&mut store, &mut blobs, views_wasm, reactors_wasm)?;
    if reactors.views.is_empty() && reactors.reactors.is_empty() {
        return Ok(None);
    }
    let mut batch = Batch::new();
    let reactors_ref = batch.stage(&reactors).map_err(|error| GenesisError::new(text!("{error}")))?;
    if current_active == Some(reactors_ref.digest()) {
        return Ok(None);
    }
    batch
        .event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed)
        .map_err(|error| GenesisError::new(text!("{error}")))?;
    batch.event(&Booted { started_millis }, Cause::Seed).map_err(|error| GenesisError::new(text!("{error}")))?;
    Ok(Some(PreparedReactorRefresh { blobs, batch, reactors: reactors_ref }))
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

/// Imports `archive` into an in-memory tree store, builds the root source [`Commit`], stages all file blobs and
/// shipped `.wasm` blobs for `Journal::Stage`, and constructs the atomic genesis [`Batch`] (trees, commit,
/// [`ReactorSet`], [`Release`], initial heads, and [`Booted`]).
///
/// # Errors
///
/// [`GenesisError`] when importing `archive` or encoding any artifact fails.
pub fn prepare_genesis_from_archive(
    archive: &TreeArchive,
    version: ReleaseVersion,
    programs_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    screens_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    views_wasm: Option<&[u8]>,
    reactors_wasm: Option<&[u8]>,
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

    let reactors = build_bundled_reactors(&mut store, &mut blobs, views_wasm, reactors_wasm)?;

    let reactors_ref = batch.stage(&reactors).map_err(|error| GenesisError::new(text!("{error}")))?;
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
    // What runs at genesis is the release's own code, built from the source it ships.
    batch
        .event(&DEPLOYED_SOURCE.move_to(commit).into_event(), Cause::Seed)
        .map_err(|error| GenesisError::new(text!("{error}")))?;
    if !reactors.views.is_empty() || !reactors.reactors.is_empty() {
        batch
            .event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed)
            .map_err(|error| GenesisError::new(text!("{error}")))?;
    }
    batch.event(&Booted { started_millis }, Cause::Seed).map_err(|error| GenesisError::new(text!("{error}")))?;

    Ok(PreparedGenesis { blobs, batch, commit, release })
}

#[allow(clippy::disallowed_methods, reason = "GenesisPreparer runs on the blocking crew outside sync step turns")]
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
        GenesisSource::Empty => Ok(TreeArchive::new()),
    }
}

/// What a [`GenesisPreparer`] begins from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.genesis_preparer_config")]
pub struct GenesisPreparerConfig;

/// Blocking child actor that unpacks and hashes the genesis archive off the step thread (ADR-0072).
#[derive(Debug, Plain)]
#[kind(name = "bloomery.genesis_preparer")]
pub struct GenesisPreparer;

#[actor(blocking, parent = Anywhere)]
impl GenesisPreparer {
    fn begin(_: GenesisPreparerConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn prepare(&mut self, req: PrepareGenesis, turn: &mut BlockingTurn<'_, Self>) -> Result<GenesisPrepared, Fault> {
        let archive = match load_archive(&req.source) {
            Ok(archive) => archive,
            Err(error) => {
                turn.close();
                return Ok(GenesisPrepared::Failed { detail: error.detail });
            }
        };
        let mut programs = BTreeMap::new();
        let mut screens = BTreeMap::new();
        let (views_wasm, reactors_wasm) = if req.include_bundled_shell {
            insert_bundled(&mut programs, TREE_PROGRAMS_KEY, bundled_programs_wasm());
            insert_bundled(&mut screens, DEFAULT_SHELL_SCREEN, bundled_shell_wasm());
            insert_bundled(&mut screens, BACKDROP_SCREEN, bundled_backdrop_wasm());
            insert_bundled(&mut screens, "pong", bundled_pong_wasm());
            insert_bundled(&mut screens, "sandbox", bundled_sandbox_wasm());
            insert_bundled(&mut screens, "scratchpad", bundled_scratchpad_wasm());
            (bundled_views_wasm(), bundled_reactors_wasm())
        } else {
            (None, None)
        };
        let prepared = match prepare_genesis_from_archive(
            &archive,
            req.version,
            &programs,
            &screens,
            views_wasm,
            reactors_wasm,
            req.started_millis,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                turn.close();
                return Ok(GenesisPrepared::Failed { detail: error.detail });
            }
        };
        let batch_bytes = match to_bytes(&prepared.batch) {
            Ok(bytes) => bytes,
            Err(error) => {
                turn.close();
                return Ok(GenesisPrepared::Failed { detail: text!("{error}") });
            }
        };
        let mut blobs = Vec::with_capacity(prepared.blobs.len());
        for blob in prepared.blobs {
            let Ok(bytes) = turn.put(blob.bytes) else {
                turn.close();
                return Ok(GenesisPrepared::Failed { detail: text!("genesis blob did not fit in the blob budget") });
            };
            blobs.push(bytes);
        }
        let Ok(batch) = turn.put(batch_bytes) else {
            turn.close();
            return Ok(GenesisPrepared::Failed { detail: text!("genesis batch did not fit in the blob budget") });
        };
        turn.close();

        Ok(GenesisPrepared::Ready { blobs, batch })
    }

    #[request]
    fn prepare_refresh(
        &mut self,
        req: PrepareReactorRefresh,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<ReactorRefreshPrepared, Fault> {
        let prepared = match prepare_reactor_refresh(
            req.current_active,
            bundled_views_wasm(),
            bundled_reactors_wasm(),
            req.started_millis,
        ) {
            Ok(Some(prepared)) => prepared,
            Ok(None) => {
                turn.close();
                return Ok(ReactorRefreshPrepared::UpToDate);
            }
            Err(error) => {
                turn.close();
                return Ok(ReactorRefreshPrepared::Failed { detail: error.detail });
            }
        };
        let PreparedReactorRefresh { blobs: landed_blobs, batch: batch_val, .. } = prepared;
        let batch_bytes = match to_bytes(&batch_val) {
            Ok(bytes) => bytes,
            Err(error) => {
                turn.close();
                return Ok(ReactorRefreshPrepared::Failed { detail: text!("{error}") });
            }
        };
        let mut blobs = Vec::with_capacity(landed_blobs.len());
        for blob in landed_blobs {
            let Ok(bytes) = turn.put(blob.bytes) else {
                turn.close();
                return Ok(ReactorRefreshPrepared::Failed {
                    detail: text!("reactor refresh blob did not fit in the blob budget"),
                });
            };
            blobs.push(bytes);
        }
        let Ok(batch) = turn.put(batch_bytes) else {
            turn.close();
            return Ok(ReactorRefreshPrepared::Failed {
                detail: text!("reactor refresh batch did not fit in the blob budget"),
            });
        };
        turn.close();

        Ok(ReactorRefreshPrepared::Refresh { blobs, batch })
    }
}

fn insert_bundled(target: &mut BTreeMap<FixedStr<64>, Vec<u8>>, key: &str, wasm: Option<&[u8]>) {
    let Some(bytes) = wasm else {
        return;
    };

    if let Ok(name) = FixedStr::<64>::try_from(key) {
        target.insert(name, bytes.to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::{PreparedReactorRefresh, ReleaseVersion, VersionError, prepare_reactor_refresh};

    #[test]
    fn parses_formats_and_orders_versions_per_semver() {
        let alpha = ReleaseVersion::parse("0.1.0-alpha.1").expect("alpha parses");
        let beta = ReleaseVersion::parse("0.1.0-beta.1").expect("beta parses");
        let final_rel = ReleaseVersion::parse("0.1.0").expect("final parses");
        let next = ReleaseVersion::parse("0.2.0").expect("next parses");

        assert!(alpha < beta);
        assert!(beta < final_rel);
        assert!(final_rel < next);
        assert_eq!(alpha.to_string(), "0.1.0-alpha.1");
        assert_eq!(final_rel.to_string(), "0.1.0");
    }

    #[test]
    fn rejects_invalid_versions_and_prerelease_tags() {
        assert_eq!(ReleaseVersion::parse("0.1"), Err(VersionError::Format));
        assert_eq!(ReleaseVersion::parse("0.1.0.0"), Err(VersionError::Format));
        assert_eq!(ReleaseVersion::parse("a.1.0"), Err(VersionError::Number));
        assert_eq!(ReleaseVersion::parse("0.1.0-"), Err(VersionError::PreRelease));
        assert_eq!(ReleaseVersion::parse("0.1.0-bad space"), Err(VersionError::PreRelease));
        let too_long = format!("0.1.0-{}", "a".repeat(33));
        assert_eq!(ReleaseVersion::parse(&too_long), Err(VersionError::PreRelease));
    }

    #[test]
    fn prepare_reactor_refresh_detects_stale_active_reactors_and_skips_when_matching() {
        let old_views = b"old-views-wasm";
        let new_views = b"new-views-wasm";
        let reactors = b"reactors-wasm";

        let PreparedReactorRefresh { blobs, reactors: reactors_ref, .. } =
            prepare_reactor_refresh(None, Some(old_views), Some(reactors), 100)
                .expect("initial refresh succeeds")
                .expect("unset head produces refresh batch");
        assert_eq!(blobs.len(), 2);

        let up_to_date = prepare_reactor_refresh(Some(reactors_ref.digest()), Some(old_views), Some(reactors), 200)
            .expect("matching check succeeds");
        assert!(up_to_date.is_none(), "matching ACTIVE_REACTORS produces no redundant refresh");

        let PreparedReactorRefresh { blobs: upgraded_blobs, reactors: upgraded_ref, .. } =
            prepare_reactor_refresh(Some(reactors_ref.digest()), Some(new_views), Some(reactors), 300)
                .expect("upgrade check succeeds")
                .expect("different bundled views wasm triggers ACTIVE_REACTORS refresh");
        assert_eq!(upgraded_blobs.len(), 2);
        assert_ne!(upgraded_ref.digest(), reactors_ref.digest());
    }
}
