//! Bloomery's genesis [`Release`] artifact and pure-Bloomery source-ball preparation (zero Git coupling).
//!
//! A [`Release`] captures one self-contained build of Bloomery inside the journal: its typed [`ReleaseVersion`], its
//! complete buildable source tree as a `bloomery.commit`, its shipped standalone `.wasm` program modules, its shipped
//! UI screen `.wasm` modules, and its default [`ReactorSet`].

pub use aethereal_bloomery_views::{
    ACTIVE_REACTORS, AgentView, BACKDROP_SCREEN, BASE_LAYER, BranchView, BuildEntry, BuildQuery, BuildSnapshot,
    BuildView, DEFAULT_SHELL_SCREEN, DEPLOYED_SOURCE, GenesisQuery, GenesisSnapshot, GenesisView, MAIN_SOURCE,
    ProofView, RELEASE_HEAD, Release, ReleaseVersion, SABI_TOOLCHAIN, TREE_PROGRAMS_KEY, UPSTREAM_SOURCE, VersionError,
};

use super::boot::DeploysKept;
use aethereal_actor::{Anywhere, BlockingTurn, Bytes, Fault, actor};
use aethereal_bloomery_agent::{ACTIVE_AGENTS, AgentSet, read_agent_manifest};
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Ref};
use aethereal_bloomery_llm::{ProgramBundleUpgraded, SessionReactor, SessionView};
use aethereal_bloomery_reactor::{Reactor, ReactorRef, ReactorSet, View, ViewRef};
use aethereal_bloomery_reactors::DeskReactor;
use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet, read_stage_manifest};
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

/// Stage bundle key under which Bloomery's bundled `Pong` stage is recorded in [`StageSet`].
pub const PONG_STAGE_KEY: &str = "aethereal-bloomery-pong";

/// Stage bundle key under which Bloomery's bundled `Sandbox` stage is recorded in [`StageSet`].
pub const SANDBOX_STAGE_KEY: &str = "aethereal-bloomery-sandbox";

/// Stage bundle key under which Bloomery's bundled Ichor Character & Sculpt stages are recorded in [`StageSet`].
pub const ICHOR_STAGE_KEY: &str = "aethereal-bloomery-ichor";

/// Stage bundle key under which Bloomery's bundled universal `KindViewer` stage is recorded in [`StageSet`].
pub const KIND_STAGE_KEY: &str = "aethereal-bloomery-kind";

/// Stage bundle key under which Bloomery's bundled typed `Patch` and `Inbox` stages are recorded in [`StageSet`].
pub const PATCH_STAGE_KEY: &str = "aethereal-bloomery-patch";

/// Agent bundle key under which Bloomery's starter `HumanActor` and `BuildMedic` agents are recorded in [`AgentSet`].
pub const STARTER_AGENTS_KEY: &str = "aethereal-bloomery-agents";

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

/// Returns the compiled Ichor Character & Sculpt multi-stage `.wasm` module (`CharacterViewer`, `SculptViewer`), when
/// built with `bundled`.
#[must_use]
pub const fn bundled_ichor_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(aethereal_bloomery_ichor::wasm())
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled universal `KindViewer` stage `.wasm` module, when built with `bundled`.
#[must_use]
pub const fn bundled_kind_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(aethereal_bloomery_kind::wasm())
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled typed `PatchStage` & `InboxStage` multi-stage `.wasm` module when built with `bundled`.
#[must_use]
pub const fn bundled_patch_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(aethereal_bloomery_patch::wasm())
    }
    #[cfg(not(feature = "bundled"))]
    {
        None
    }
}

/// Returns the compiled starter `HumanActor` & `BuildMedic` multi-agent `.wasm` module when built with `bundled`.
#[must_use]
pub const fn bundled_agents_wasm() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled")]
    {
        Some(aethereal_bloomery_agents::wasm())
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

/// Request to check whether the running binary's bundled views, reactors, programs, or screens differ from the
/// journal's current [`Release`] and [`ACTIVE_REACTORS`] heads, and if so build one atomic refresh + [`Booted`] batch
/// off the step thread.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.prepare_bundled_refresh")]
pub struct PrepareBundledRefresh {
    /// Active [`Release`] artifact currently referenced by [`RELEASE_HEAD`], when readable.
    pub current_release: Option<Release>,
    /// Current `ACTIVE_REACTORS` target digest in the journal, when set.
    pub current_active: Option<Digest>,
    /// Current [`StageSet`] artifact referenced by [`ACTIVE_STAGES`], when readable.
    pub current_stages: Option<StageSet>,
    /// Current [`ACTIVE_STAGES`] target digest in the journal, when set.
    pub current_active_stages: Option<Digest>,
    /// Current [`AgentSet`] artifact referenced by [`ACTIVE_AGENTS`], when readable.
    pub current_agents: Option<AgentSet>,
    /// Current [`ACTIVE_AGENTS`] target digest in the journal, when set.
    pub current_active_agents: Option<Digest>,
    /// Whether a launch has journaled [`DeploysKept`], which this one does otherwise.
    pub keeps_deploys: bool,
    /// Semantic version of the running native Bloomery binary.
    pub version: ReleaseVersion,
    /// Wall-clock timestamp carried on the [`Booted`] event committed alongside the refresh.
    pub started_millis: u64,
}

/// Outcome of [`PrepareBundledRefresh`].
#[derive(Debug, Bound)]
#[kind(name = "bloomery.boot.bundled_refresh_prepared")]
pub enum BundledRefreshPrepared {
    /// The journal's [`RELEASE_HEAD`], [`ACTIVE_REACTORS`], and [`ACTIVE_STAGES`] already match this binary's bundled guests.
    UpToDate,
    /// Ready to stage `blobs` and atomically update stale heads + emit [`ProgramBundleUpgraded`] + [`Booted`].
    Refresh {
        blobs: Vec<Bytes>,
        batch: Bytes,
        refreshed_release: bool,
        refreshed_reactors: bool,
        refreshed_stages: bool,
        refreshed_agents: bool,
        upgraded_programs: u32,
    },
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
        for name in
            [SessionView::NAME, GenesisView::NAME, BuildView::NAME, BranchView::NAME, AgentView::NAME, ProofView::NAME]
        {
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

/// Builds the bundled [`StageSet`] and staged `.wasm` blobs from `stages_wasm`, validating every module's
/// `bloomery.stages` and `aethereal.declared` custom sections (Bloomery ADR-0003) while preserving any non-bundled
/// entries already present in `existing`.
fn build_bundled_stages(
    store: &mut MemoryStore,
    blobs: &mut Vec<LandedBlob>,
    stages_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    existing: Option<&StageSet>,
) -> Result<StageSet, GenesisError> {
    let mut stages = existing.cloned().unwrap_or_default();
    for (name, bytes) in stages_wasm {
        let _ = read_stage_manifest(bytes).map_err(|error| {
            GenesisError::new(text!("bundled stage `{}` failed manifest validation: {error}", name.as_str()))
        })?;
        let reference = store.write_blob(&Blob(bytes.clone())).map_err(|error| GenesisError::new(text!("{error}")))?;
        if stages.bundles.get(name).copied() != Some(reference) {
            blobs.push(LandedBlob { reference, bytes: bytes.clone() });
            stages.bundles.insert(*name, reference);
        }
    }
    Ok(stages)
}

/// Builds the bundled [`AgentSet`] and staged `.wasm` blobs from `agents_wasm`, validating every module's
/// `bloomery.agents` and `aethereal.declared` custom sections (Bloomery ADR-0005) while preserving any non-bundled
/// entries already present in `existing`.
fn build_bundled_agents(
    store: &mut MemoryStore,
    blobs: &mut Vec<LandedBlob>,
    agents_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    existing: Option<&AgentSet>,
) -> Result<AgentSet, GenesisError> {
    let mut agents = existing.cloned().unwrap_or_default();
    for (name, bytes) in agents_wasm {
        let _ = read_agent_manifest(bytes).map_err(|error| {
            GenesisError::new(text!("bundled agent `{}` failed manifest validation: {error}", name.as_str()))
        })?;
        let reference = store.write_blob(&Blob(bytes.clone())).map_err(|error| GenesisError::new(text!("{error}")))?;
        if agents.bundles.get(name).copied() != Some(reference) {
            blobs.push(LandedBlob { reference, bytes: bytes.clone() });
            agents.bundles.insert(*name, reference);
        }
    }
    Ok(agents)
}

/// Inputs describing the current journal heads and the running binary's bundled guest `.wasm` artifacts.
#[derive(Debug)]
pub struct BundledRefreshInput<'a> {
    pub current_release: Option<&'a Release>,
    pub current_active_reactors: Option<Digest>,
    pub current_stages: Option<&'a StageSet>,
    pub current_active_stages: Option<Digest>,
    pub current_agents: Option<&'a AgentSet>,
    pub current_active_agents: Option<Digest>,
    pub keeps_deploys: bool,
    pub version: ReleaseVersion,
    pub programs_wasm: &'a BTreeMap<FixedStr<64>, Vec<u8>>,
    pub screens_wasm: &'a BTreeMap<FixedStr<64>, Vec<u8>>,
    pub stages_wasm: &'a BTreeMap<FixedStr<64>, Vec<u8>>,
    pub agents_wasm: &'a BTreeMap<FixedStr<64>, Vec<u8>>,
    pub views_wasm: Option<&'a [u8]>,
    pub reactors_wasm: Option<&'a [u8]>,
    pub started_millis: u64,
}

/// Prepared atomic bundled-guest refresh batch and its staged `.wasm` blobs.
#[derive(Debug)]
pub struct PreparedBundledRefresh {
    pub blobs: Vec<LandedBlob>,
    pub batch: Batch,
    pub reactors: Option<Ref<ReactorSet>>,
    pub stages: Option<Ref<StageSet>>,
    pub agents: Option<Ref<AgentSet>>,
    pub release: Option<Ref<Release>>,
    pub refreshed_release: bool,
    pub refreshed_reactors: bool,
    pub refreshed_stages: bool,
    pub refreshed_agents: bool,
    pub upgraded_programs: u32,
}

/// Prepares an atomic refresh batch whenever any bundled guest `.wasm` set (views, reactors, programs, or screens) or
/// [`Release::version`] differs from the journal's current [`RELEASE_HEAD`] / [`ACTIVE_REACTORS`], preserving
/// [`Release::source`] and any non-bundled entries intact. Returns `Ok(None)` when already up to date.
///
/// # Errors
///
/// [`GenesisError`] if hashing or encoding the refreshed artifacts fails.
pub fn prepare_bundled_refresh(
    input: &BundledRefreshInput<'_>,
) -> Result<Option<PreparedBundledRefresh>, GenesisError> {
    let mut store = MemoryStore::new();
    let mut reactor_blobs = Vec::new();
    let reactors = build_bundled_reactors(&mut store, &mut reactor_blobs, input.views_wasm, input.reactors_wasm)?;
    let has_reactors = !reactors.views.is_empty() || !reactors.reactors.is_empty();

    let mut probe = Batch::new();
    let reactors_ref = if has_reactors {
        Some(probe.stage(&reactors).map_err(|error| GenesisError::new(text!("{error}")))?)
    } else {
        None
    };
    let refreshed_reactors =
        reactors_ref.is_some_and(|reference| input.current_active_reactors != Some(reference.digest()));

    let mut stage_blobs = Vec::new();
    let stages = build_bundled_stages(&mut store, &mut stage_blobs, input.stages_wasm, input.current_stages)?;
    let has_stages = !stages.bundles.is_empty();
    let stages_ref = if has_stages {
        Some(probe.stage(&stages).map_err(|error| GenesisError::new(text!("{error}")))?)
    } else {
        None
    };
    let refreshed_stages = stages_ref.is_some_and(|reference| input.current_active_stages != Some(reference.digest()));

    let mut agent_blobs = Vec::new();
    let agents = build_bundled_agents(&mut store, &mut agent_blobs, input.agents_wasm, input.current_agents)?;
    let has_agents = !agents.bundles.is_empty();
    let agents_ref = if has_agents {
        Some(probe.stage(&agents).map_err(|error| GenesisError::new(text!("{error}")))?)
    } else {
        None
    };
    let refreshed_agents = agents_ref.is_some_and(|reference| input.current_active_agents != Some(reference.digest()));

    let mut blobs_to_stage = Vec::new();
    let mut upgraded_program_bundles: Vec<(Ref<Blob>, Ref<Blob>)> = Vec::new();
    let mut updated_release: Option<Release> = None;

    if let Some(current) = input.current_release {
        let mut next = current.clone();
        next.version = input.version;
        if let Some(reference) = reactors_ref {
            next.reactors = reference;
        }
        for (name, bytes) in input.programs_wasm {
            let new_ref =
                store.write_blob(&Blob(bytes.clone())).map_err(|error| GenesisError::new(text!("{error}")))?;
            let old_ref = current.programs.get(name).copied();
            if old_ref != Some(new_ref) {
                blobs_to_stage.push(LandedBlob { reference: new_ref, bytes: bytes.clone() });
                next.programs.insert(*name, new_ref);
                if let Some(old) = old_ref {
                    upgraded_program_bundles.push((old, new_ref));
                }
            }
        }
        for (name, bytes) in input.screens_wasm {
            let new_ref =
                store.write_blob(&Blob(bytes.clone())).map_err(|error| GenesisError::new(text!("{error}")))?;
            if current.screens.get(name).copied() != Some(new_ref) {
                blobs_to_stage.push(LandedBlob { reference: new_ref, bytes: bytes.clone() });
                next.screens.insert(*name, new_ref);
            }
        }
        if next != *current {
            updated_release = Some(next);
        }
    }

    let refreshed_release = updated_release.is_some();
    if !refreshed_reactors && !refreshed_release && !refreshed_stages && !refreshed_agents {
        return Ok(None);
    }

    let release_reactors_changed = match (input.current_release, &updated_release) {
        (Some(current), Some(next)) => next.reactors != current.reactors,
        _ => false,
    };
    if refreshed_reactors || release_reactors_changed {
        for blob in reactor_blobs {
            if !blobs_to_stage.iter().any(|existing| existing.reference == blob.reference) {
                blobs_to_stage.push(blob);
            }
        }
    }
    if refreshed_stages {
        for blob in stage_blobs {
            if !blobs_to_stage.iter().any(|existing| existing.reference == blob.reference) {
                blobs_to_stage.push(blob);
            }
        }
    }
    if refreshed_agents {
        for blob in agent_blobs {
            if !blobs_to_stage.iter().any(|existing| existing.reference == blob.reference) {
                blobs_to_stage.push(blob);
            }
        }
    }

    let mut batch = Batch::new();
    let staged_reactors = if has_reactors && (refreshed_reactors || release_reactors_changed) {
        Some(batch.stage(&reactors).map_err(|error| GenesisError::new(text!("{error}")))?)
    } else {
        reactors_ref
    };
    if refreshed_reactors {
        if let Some(reference) = staged_reactors {
            batch
                .event(&ACTIVE_REACTORS.move_to(reference).into_event(), Cause::Seed)
                .map_err(|error| GenesisError::new(text!("{error}")))?;
        }
    }
    let staged_stages = if has_stages && refreshed_stages {
        let reference = batch.stage(&stages).map_err(|error| GenesisError::new(text!("{error}")))?;
        batch
            .event(&ACTIVE_STAGES.move_to(reference).into_event(), Cause::Seed)
            .map_err(|error| GenesisError::new(text!("{error}")))?;
        Some(reference)
    } else {
        stages_ref
    };
    let staged_agents = if has_agents && refreshed_agents {
        let reference = batch.stage(&agents).map_err(|error| GenesisError::new(text!("{error}")))?;
        batch
            .event(&ACTIVE_AGENTS.move_to(reference).into_event(), Cause::Seed)
            .map_err(|error| GenesisError::new(text!("{error}")))?;
        Some(reference)
    } else {
        agents_ref
    };
    let staged_release = if let Some(next_release) = updated_release {
        let reference = batch.stage(&next_release).map_err(|error| GenesisError::new(text!("{error}")))?;
        batch
            .event(&RELEASE_HEAD.move_to(reference).into_event(), Cause::Seed)
            .map_err(|error| GenesisError::new(text!("{error}")))?;
        Some(reference)
    } else {
        None
    };
    for (from, to) in &upgraded_program_bundles {
        batch
            .event(&ProgramBundleUpgraded { from: *from, to: *to }, Cause::Seed)
            .map_err(|error| GenesisError::new(text!("{error}")))?;
    }
    if !input.keeps_deploys {
        batch.event(&DeploysKept, Cause::Seed).map_err(|error| GenesisError::new(text!("{error}")))?;
    }
    batch
        .event(&Booted { started_millis: input.started_millis }, Cause::Seed)
        .map_err(|error| GenesisError::new(text!("{error}")))?;

    let upgraded_programs = u32::try_from(upgraded_program_bundles.len()).unwrap_or(u32::MAX);
    Ok(Some(PreparedBundledRefresh {
        blobs: blobs_to_stage,
        batch,
        reactors: staged_reactors,
        stages: staged_stages,
        agents: staged_agents,
        release: staged_release,
        refreshed_release,
        refreshed_reactors,
        refreshed_stages,
        refreshed_agents,
        upgraded_programs,
    }))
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
#[allow(clippy::too_many_arguments, reason = "genesis accepts distinct bundled guest artifact maps")]
pub fn prepare_genesis_from_archive(
    archive: &TreeArchive,
    version: ReleaseVersion,
    programs_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    screens_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    stages_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
    agents_wasm: &BTreeMap<FixedStr<64>, Vec<u8>>,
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
    let stages = build_bundled_stages(&mut store, &mut blobs, stages_wasm, None)?;
    let agents = build_bundled_agents(&mut store, &mut blobs, agents_wasm, None)?;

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
    if !stages.bundles.is_empty() {
        let stages_ref = batch.stage(&stages).map_err(|error| GenesisError::new(text!("{error}")))?;
        batch
            .event(&ACTIVE_STAGES.move_to(stages_ref).into_event(), Cause::Seed)
            .map_err(|error| GenesisError::new(text!("{error}")))?;
    }
    if !agents.bundles.is_empty() {
        let agents_ref = batch.stage(&agents).map_err(|error| GenesisError::new(text!("{error}")))?;
        batch
            .event(&ACTIVE_AGENTS.move_to(agents_ref).into_event(), Cause::Seed)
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
        let mut stages = BTreeMap::new();
        let mut agents = BTreeMap::new();
        let (views_wasm, reactors_wasm) = if req.include_bundled_shell {
            insert_bundled(&mut programs, TREE_PROGRAMS_KEY, bundled_programs_wasm());
            insert_bundled(&mut screens, DEFAULT_SHELL_SCREEN, bundled_shell_wasm());
            insert_bundled(&mut screens, BACKDROP_SCREEN, bundled_backdrop_wasm());
            stages = bundled_stages();
            insert_bundled(&mut agents, STARTER_AGENTS_KEY, bundled_agents_wasm());
            (bundled_views_wasm(), bundled_reactors_wasm())
        } else {
            (None, None)
        };
        let prepared = match prepare_genesis_from_archive(
            &archive,
            req.version,
            &programs,
            &screens,
            &stages,
            &agents,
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
        req: PrepareBundledRefresh,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<BundledRefreshPrepared, Fault> {
        let mut programs = BTreeMap::new();
        let mut screens = BTreeMap::new();
        let stages = bundled_stages();
        let mut agents = BTreeMap::new();
        insert_bundled(&mut programs, TREE_PROGRAMS_KEY, bundled_programs_wasm());
        insert_bundled(&mut screens, DEFAULT_SHELL_SCREEN, bundled_shell_wasm());
        insert_bundled(&mut screens, BACKDROP_SCREEN, bundled_backdrop_wasm());
        insert_bundled(&mut agents, STARTER_AGENTS_KEY, bundled_agents_wasm());

        let input = BundledRefreshInput {
            current_release: req.current_release.as_ref(),
            current_active_reactors: req.current_active,
            current_stages: req.current_stages.as_ref(),
            current_active_stages: req.current_active_stages,
            current_agents: req.current_agents.as_ref(),
            current_active_agents: req.current_active_agents,
            keeps_deploys: req.keeps_deploys,
            version: req.version,
            programs_wasm: &programs,
            screens_wasm: &screens,
            stages_wasm: &stages,
            agents_wasm: &agents,
            views_wasm: bundled_views_wasm(),
            reactors_wasm: bundled_reactors_wasm(),
            started_millis: req.started_millis,
        };
        let prepared = match prepare_bundled_refresh(&input) {
            Ok(Some(prepared)) => prepared,
            Ok(None) => {
                turn.close();
                return Ok(BundledRefreshPrepared::UpToDate);
            }
            Err(error) => {
                turn.close();
                return Ok(BundledRefreshPrepared::Failed { detail: error.detail });
            }
        };
        let PreparedBundledRefresh {
            blobs: landed_blobs,
            batch: batch_val,
            refreshed_release,
            refreshed_reactors,
            refreshed_stages,
            refreshed_agents,
            upgraded_programs,
            ..
        } = prepared;
        let batch_bytes = match to_bytes(&batch_val) {
            Ok(bytes) => bytes,
            Err(error) => {
                turn.close();
                return Ok(BundledRefreshPrepared::Failed { detail: text!("{error}") });
            }
        };
        let mut blobs = Vec::with_capacity(landed_blobs.len());
        for blob in landed_blobs {
            let Ok(bytes) = turn.put(blob.bytes) else {
                turn.close();
                return Ok(BundledRefreshPrepared::Failed {
                    detail: text!("bundled refresh blob did not fit in the blob budget"),
                });
            };
            blobs.push(bytes);
        }
        let Ok(batch) = turn.put(batch_bytes) else {
            turn.close();
            return Ok(BundledRefreshPrepared::Failed {
                detail: text!("bundled refresh batch did not fit in the blob budget"),
            });
        };
        turn.close();

        Ok(BundledRefreshPrepared::Refresh {
            blobs,
            batch,
            refreshed_release,
            refreshed_reactors,
            refreshed_stages,
            refreshed_agents,
            upgraded_programs,
        })
    }
}

/// Collects every bundled stage `.wasm` included in this build so genesis and refresh never drift apart.
fn bundled_stages() -> BTreeMap<FixedStr<64>, Vec<u8>> {
    let mut stages = BTreeMap::new();
    insert_bundled(&mut stages, PONG_STAGE_KEY, bundled_pong_wasm());
    insert_bundled(&mut stages, SANDBOX_STAGE_KEY, bundled_sandbox_wasm());
    insert_bundled(&mut stages, ICHOR_STAGE_KEY, bundled_ichor_wasm());
    insert_bundled(&mut stages, KIND_STAGE_KEY, bundled_kind_wasm());
    insert_bundled(&mut stages, PATCH_STAGE_KEY, bundled_patch_wasm());
    stages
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
    use super::{
        BundledRefreshInput, PreparedBundledRefresh, Release, ReleaseVersion, TREE_PROGRAMS_KEY, VersionError,
        prepare_bundled_refresh, prepare_genesis_from_archive,
    };
    use aethereal_bloomery_tree::archive::TreeArchive;
    use aethereal_data::FixedStr;
    use std::collections::BTreeMap;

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
    fn prepare_bundled_refresh_detects_stale_programs_and_reactors_and_skips_when_matching() {
        // Catches a host upgrade refreshing ACTIVE_REACTORS while leaving Release::programs stale, or appending
        // redundant refresh batches when bundled hashes already match.
        let key = FixedStr::<64>::try_from(TREE_PROGRAMS_KEY).expect("valid tree key");
        let old_programs = BTreeMap::from([(key, b"old-programs-wasm".to_vec())]);
        let new_programs = BTreeMap::from([(key, b"new-programs-wasm".to_vec())]);
        let screens = BTreeMap::new();
        let old_views = b"old-views-wasm";
        let new_views = b"new-views-wasm";
        let reactors = b"reactors-wasm";
        let version = ReleaseVersion::parse("0.1.0").expect("valid version");

        let stages = BTreeMap::new();
        let genesis = prepare_genesis_from_archive(
            &TreeArchive::new(),
            version,
            &old_programs,
            &screens,
            &stages,
            &BTreeMap::new(),
            Some(old_views),
            Some(reactors),
            100,
        )
        .expect("genesis prepares");
        let current_release: Release = genesis
            .batch
            .artifacts()
            .iter()
            .find(|staged| staged.reference().digest() == genesis.release.digest())
            .map(|staged| aethereal_bloomery_program::unpack::<Release>(staged.payload()).expect("release decodes"))
            .expect("release staged in genesis batch");

        let matching = prepare_bundled_refresh(&BundledRefreshInput {
            current_release: Some(&current_release),
            current_active_reactors: Some(current_release.reactors.digest()),
            current_stages: None,
            current_active_stages: None,
            current_agents: None,
            current_active_agents: None,
            keeps_deploys: true,
            version,
            programs_wasm: &old_programs,
            screens_wasm: &screens,
            stages_wasm: &stages,
            agents_wasm: &BTreeMap::new(),
            views_wasm: Some(old_views),
            reactors_wasm: Some(reactors),
            started_millis: 200,
        })
        .expect("matching check succeeds");
        assert!(matching.is_none(), "matching release and reactors produce no redundant refresh");

        let PreparedBundledRefresh {
            blobs: prog_blobs,
            refreshed_release,
            refreshed_reactors,
            refreshed_stages: _,
            upgraded_programs,
            release: new_release_ref,
            ..
        } = prepare_bundled_refresh(&BundledRefreshInput {
            current_release: Some(&current_release),
            current_active_reactors: Some(current_release.reactors.digest()),
            current_stages: None,
            current_active_stages: None,
            current_agents: None,
            current_active_agents: None,
            keeps_deploys: true,
            version,
            programs_wasm: &new_programs,
            screens_wasm: &screens,
            stages_wasm: &stages,
            agents_wasm: &BTreeMap::new(),
            views_wasm: Some(old_views),
            reactors_wasm: Some(reactors),
            started_millis: 300,
        })
        .expect("program upgrade check succeeds")
        .expect("stale programs wasm triggers release refresh");
        assert!(refreshed_release);
        assert!(!refreshed_reactors);
        assert_eq!(upgraded_programs, 1);
        assert_eq!(prog_blobs.len(), 1);
        assert_ne!(new_release_ref, Some(genesis.release));

        let PreparedBundledRefresh {
            blobs: both_blobs,
            refreshed_release: both_release,
            refreshed_reactors: both_reactors,
            reactors: upgraded_reactors_ref,
            ..
        } = prepare_bundled_refresh(&BundledRefreshInput {
            current_release: Some(&current_release),
            current_active_reactors: Some(current_release.reactors.digest()),
            current_stages: None,
            current_active_stages: None,
            current_agents: None,
            current_active_agents: None,
            keeps_deploys: true,
            version,
            programs_wasm: &new_programs,
            screens_wasm: &screens,
            stages_wasm: &stages,
            agents_wasm: &BTreeMap::new(),
            views_wasm: Some(new_views),
            reactors_wasm: Some(reactors),
            started_millis: 400,
        })
        .expect("combined upgrade check succeeds")
        .expect("different programs and views trigger combined refresh");
        assert!(both_release);
        assert!(both_reactors);
        assert_eq!(both_blobs.len(), 3);
        assert_ne!(upgraded_reactors_ref, Some(current_release.reactors));
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn prepare_genesis_and_refresh_seed_active_stages_and_preserve_user_deployed_bundles() {
        // Catches genesis omitting `ACTIVE_STAGES` or a host upgrade clobbering user-deployed stage bundles in
        // `StageSet` when refreshing bundled Pong/Sandbox stages (Bloomery ADR-0003).
        use super::{PONG_STAGE_KEY, SANDBOX_STAGE_KEY, bundled_pong_wasm, bundled_sandbox_wasm};
        use aethereal_bloomery_journal::Blob;
        use aethereal_bloomery_stage::StageSet;

        let pong_key = FixedStr::<64>::try_from(PONG_STAGE_KEY).expect("pong key");
        let sandbox_key = FixedStr::<64>::try_from(SANDBOX_STAGE_KEY).expect("sandbox key");
        let custom_key = FixedStr::<64>::try_from("custom-viewer").expect("custom key");
        let pong_bytes = bundled_pong_wasm().expect("bundled pong").to_vec();
        let sandbox_bytes = bundled_sandbox_wasm().expect("bundled sandbox").to_vec();
        let initial_stages = BTreeMap::from([(pong_key, pong_bytes.clone())]);
        let full_stages = BTreeMap::from([(pong_key, pong_bytes), (sandbox_key, sandbox_bytes)]);
        let version = ReleaseVersion::parse("0.1.0").expect("valid version");

        let genesis = prepare_genesis_from_archive(
            &TreeArchive::new(),
            version,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &initial_stages,
            &BTreeMap::new(),
            None,
            None,
            100,
        )
        .expect("genesis with bundled pong stage prepares");

        let seeded_set_entry = genesis
            .batch
            .artifacts()
            .iter()
            .find_map(|staged| {
                (staged.reference().kind_key() == <StageSet as aethereal_data::Kind>::KEY)
                    .then(|| {
                        aethereal_bloomery_program::unpack::<StageSet>(staged.payload())
                            .ok()
                            .map(|set| (staged.reference(), set))
                    })
                    .flatten()
            })
            .expect("StageSet artifact staged in genesis batch");
        assert!(seeded_set_entry.1.bundles.contains_key(&pong_key));

        let mut with_custom = seeded_set_entry.1;
        let custom_blob_ref =
            aethereal_bloomery_journal::Batch::new().stage(&Blob(b"custom-wasm".to_vec())).expect("stage custom blob");
        with_custom.bundles.insert(custom_key, custom_blob_ref);

        let refreshed = prepare_bundled_refresh(&BundledRefreshInput {
            current_release: None,
            current_active_reactors: None,
            current_stages: Some(&with_custom),
            current_active_stages: Some(seeded_set_entry.0.digest()),
            current_agents: None,
            current_active_agents: None,
            keeps_deploys: true,
            version,
            programs_wasm: &BTreeMap::new(),
            screens_wasm: &BTreeMap::new(),
            stages_wasm: &full_stages,
            agents_wasm: &BTreeMap::new(),
            views_wasm: None,
            reactors_wasm: None,
            started_millis: 200,
        })
        .expect("stage refresh prepares")
        .expect("adding bundled sandbox stage triggers ACTIVE_STAGES refresh");
        assert!(refreshed.refreshed_stages);

        let upgraded_set: StageSet = refreshed
            .batch
            .artifacts()
            .iter()
            .find_map(|staged| {
                (staged.reference().kind_key() == <StageSet as aethereal_data::Kind>::KEY)
                    .then(|| aethereal_bloomery_program::unpack::<StageSet>(staged.payload()).ok())
                    .flatten()
            })
            .expect("updated StageSet staged in refresh batch");
        assert!(upgraded_set.bundles.contains_key(&pong_key));
        assert!(upgraded_set.bundles.contains_key(&sandbox_key));
        assert_eq!(
            upgraded_set.bundles.get(&custom_key).copied(),
            Some(custom_blob_ref),
            "bundled stage refresh must preserve user-deployed stage bundles"
        );
    }

    #[test]
    fn prepare_genesis_and_refresh_seed_patch_stage_and_starter_agents_preserving_custom_agents() {
        use super::{PATCH_STAGE_KEY, STARTER_AGENTS_KEY, bundled_agents_wasm, bundled_patch_wasm};
        use aethereal_bloomery_agent::AgentSet;
        use aethereal_bloomery_journal::Blob;
        use aethereal_bloomery_stage::StageSet;

        let patch_key = FixedStr::<64>::try_from(PATCH_STAGE_KEY).expect("patch key");
        let starter_key = FixedStr::<64>::try_from(STARTER_AGENTS_KEY).expect("starter key");
        let custom_agent_key = FixedStr::<64>::try_from("custom-specialist-agent").expect("custom agent key");
        let stages = BTreeMap::from([(patch_key, bundled_patch_wasm().expect("bundled patch wasm").to_vec())]);
        let agents = BTreeMap::from([(starter_key, bundled_agents_wasm().expect("bundled agents wasm").to_vec())]);

        let version = ReleaseVersion::parse("0.1.0").expect("valid version");
        let genesis = prepare_genesis_from_archive(
            &TreeArchive::new(),
            version,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &stages,
            &agents,
            None,
            None,
            100,
        )
        .expect("genesis with patch stage and starter agents prepares");

        let stage_set: StageSet = genesis
            .batch
            .artifacts()
            .iter()
            .find_map(|staged| {
                (staged.reference().kind_key() == <StageSet as aethereal_data::Kind>::KEY)
                    .then(|| aethereal_bloomery_program::unpack::<StageSet>(staged.payload()).ok())
                    .flatten()
            })
            .expect("StageSet staged in genesis");
        assert!(stage_set.bundles.contains_key(&patch_key));

        let (agent_set_ref, mut agent_set) = genesis
            .batch
            .artifacts()
            .iter()
            .find_map(|staged| {
                (staged.reference().kind_key() == <AgentSet as aethereal_data::Kind>::KEY)
                    .then(|| {
                        aethereal_bloomery_program::unpack::<AgentSet>(staged.payload())
                            .ok()
                            .map(|set| (staged.reference(), set))
                    })
                    .flatten()
            })
            .expect("AgentSet staged in genesis");
        assert!(agent_set.bundles.contains_key(&starter_key));

        let custom_blob_ref = aethereal_bloomery_journal::Batch::new()
            .stage(&Blob(b"custom-agent-wasm".to_vec()))
            .expect("stage custom agent blob");
        agent_set.bundles.insert(custom_agent_key, custom_blob_ref);
        let stale_starter_ref = aethereal_bloomery_journal::Batch::new()
            .stage(&Blob(b"stale-starter-wasm".to_vec()))
            .expect("stage stale starter blob");
        agent_set.bundles.insert(starter_key, stale_starter_ref);

        let refreshed = prepare_bundled_refresh(&BundledRefreshInput {
            current_release: None,
            current_active_reactors: None,
            current_stages: Some(&stage_set),
            current_active_stages: None,
            current_agents: Some(&agent_set),
            current_active_agents: Some(agent_set_ref.digest()),
            keeps_deploys: true,
            version,
            programs_wasm: &BTreeMap::new(),
            screens_wasm: &BTreeMap::new(),
            stages_wasm: &stages,
            agents_wasm: &agents,
            views_wasm: None,
            reactors_wasm: None,
            started_millis: 200,
        })
        .expect("agent refresh prepares")
        .expect("stale starter agent bundle triggers ACTIVE_AGENTS refresh");
        assert!(refreshed.refreshed_agents);

        let upgraded_agents: AgentSet = refreshed
            .batch
            .artifacts()
            .iter()
            .find_map(|staged| {
                (staged.reference().kind_key() == <AgentSet as aethereal_data::Kind>::KEY)
                    .then(|| aethereal_bloomery_program::unpack::<AgentSet>(staged.payload()).ok())
                    .flatten()
            })
            .expect("updated AgentSet staged in refresh batch");
        assert_eq!(upgraded_agents.bundles.get(&custom_agent_key).copied(), Some(custom_blob_ref));
        assert_ne!(upgraded_agents.bundles.get(&starter_key).copied(), Some(stale_starter_ref));
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn prepare_refresh_installs_missing_kind_stage_key_into_existing_stage_set() {
        // Catches `prepare_refresh` omitting `KIND_STAGE_KEY` from its bundled stages map so existing journals never
        // receive `KindViewer` in `ACTIVE_STAGES`.
        use super::{KIND_STAGE_KEY, PONG_STAGE_KEY, bundled_pong_wasm, bundled_stages};
        use aethereal_bloomery_stage::StageSet;

        let pong_key = FixedStr::<64>::try_from(PONG_STAGE_KEY).expect("pong key");
        let kind_key = FixedStr::<64>::try_from(KIND_STAGE_KEY).expect("kind key");
        let pong_bytes = bundled_pong_wasm().expect("bundled pong").to_vec();
        let legacy_stages = BTreeMap::from([(pong_key, pong_bytes)]);
        let version = ReleaseVersion::parse("0.1.0").expect("valid version");

        let genesis = prepare_genesis_from_archive(
            &TreeArchive::new(),
            version,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &legacy_stages,
            &BTreeMap::new(),
            None,
            None,
            100,
        )
        .expect("legacy genesis without KindViewer prepares");

        let (legacy_set_ref, legacy_set) = genesis
            .batch
            .artifacts()
            .iter()
            .find_map(|staged| {
                (staged.reference().kind_key() == <StageSet as aethereal_data::Kind>::KEY)
                    .then(|| {
                        aethereal_bloomery_program::unpack::<StageSet>(staged.payload())
                            .ok()
                            .map(|set| (staged.reference(), set))
                    })
                    .flatten()
            })
            .expect("legacy StageSet staged in genesis batch");
        assert!(
            !legacy_set.bundles.contains_key(&kind_key),
            "legacy StageSet fixture must start without KIND_STAGE_KEY"
        );

        let all_bundled = bundled_stages();
        assert!(
            all_bundled.contains_key(&kind_key),
            "bundled_stages() used by prepare_refresh must include KIND_STAGE_KEY"
        );

        let refreshed = prepare_bundled_refresh(&BundledRefreshInput {
            current_release: None,
            current_active_reactors: None,
            current_stages: Some(&legacy_set),
            current_active_stages: Some(legacy_set_ref.digest()),
            current_agents: None,
            current_active_agents: None,
            keeps_deploys: true,
            version,
            programs_wasm: &BTreeMap::new(),
            screens_wasm: &BTreeMap::new(),
            stages_wasm: &all_bundled,
            agents_wasm: &BTreeMap::new(),
            views_wasm: None,
            reactors_wasm: None,
            started_millis: 200,
        })
        .expect("bundled refresh prepares")
        .expect("missing KIND_STAGE_KEY must trigger a StageSet refresh");
        assert!(refreshed.refreshed_stages, "refresh must mark refreshed_stages = true");

        let upgraded_set: StageSet = refreshed
            .batch
            .artifacts()
            .iter()
            .find_map(|staged| {
                (staged.reference().kind_key() == <StageSet as aethereal_data::Kind>::KEY)
                    .then(|| aethereal_bloomery_program::unpack::<StageSet>(staged.payload()).ok())
                    .flatten()
            })
            .expect("updated StageSet staged in refresh batch");
        assert!(
            upgraded_set.bundles.contains_key(&kind_key),
            "prepare_refresh must install KIND_STAGE_KEY into ACTIVE_STAGES"
        );
    }
}
