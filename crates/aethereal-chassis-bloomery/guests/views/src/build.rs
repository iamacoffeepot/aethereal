//! [`BuildView`]: pure view of Bloomery's Sabi builds (ADR-0071): the toolchain and base layer seeded for them, the
//! crates the base layer holds, every build the journal records, folded by the build crate's own [`BuildProgress`], and
//! what is deployed: the commit `engine/deployed` points at, and the builds whose modules its last deploy published.

use crate::{DEPLOYED_SOURCE, MAIN_SOURCE};
use aethereal_bloomery_build::repack::RepackProcMacro;
use aethereal_bloomery_build::{
    BaseCrateDigest, BaseHealth, BaseLayer, BaseSources, BuildCompleted, BuildFailed, BuildProgress, BuildRecord,
    BuildRequested, BuildStage, BuildStatus, SabiBlob, SabiToolchain, StepCompleted, StepFailed,
};
use aethereal_bloomery_journal::{Blob, Entry, Head, HeadMoved, ProjectId, Ref, Seq, Symbol};
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::view;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{KindName, Migrate, Plain, Str, text};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The head pointing at the [`SabiToolchain`] a build requested without naming one is built with.
pub const SABI_TOOLCHAIN: Head<SabiToolchain> = Head::new(Symbol::new("build/toolchain"));

/// The head pointing at the [`BaseLayer`] a build requested without naming one compiles against.
pub const BASE_LAYER: Head<BaseLayer> = Head::new(Symbol::new("build/base"));

/// The head pointing at [`BaseSources`]: per-crate source digests and health metadata for [`BASE_LAYER`].
pub const BASE_SOURCES: Head<BaseSources> = Head::new(Symbol::new("build/base_sources"));

/// Query asked of [`BuildView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_query")]
pub enum BuildQuery {
    /// The seeded toolchain and base layer, the active build, every queued one, and the `recent` latest that ended.
    Overview {
        /// The most ended builds answered, latest first.
        recent: u32,
    },
    /// The seeded toolchain and base layer, and the build requested at this position alone, wherever it stands.
    Build(Seq),
    /// The seeded toolchain and base layer, and the builds requested at these positions, wherever each stands.
    Builds(Vec<Seq>),
    /// The latest completed build matching `(tree, target)`, if one already exists in the journal.
    CompletedForTree {
        /// Immutable Merkle tree hash that was compiled.
        tree: Ref<Tree>,
        /// Target crate name (or directory leaf; `-` and `_` are normalized identically).
        target: Str,
    },
    /// Every build (active, queued, and all ended) along with recorded `BuildStage::Analyse` step outputs.
    All,
}

/// Recorded `BuildStage::Analyse` output blobs for one build, answered by [`BuildQuery::All`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_analyse_output")]
pub struct BuildAnalyseOutput {
    /// Journal sequence number of the `BuildRequested` entry.
    pub build: Seq,
    /// Journal blob holding the framed `sabi_contracts::AnalyseResult`.
    pub result: Ref<Blob>,
    /// Framed artifacts staged alongside `result` (including every `OutputFile.bytes`).
    pub staged: Vec<SabiBlob>,
}

/// One build as [`BuildView`] answers it: the position of its request, which names it, and what its events told.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_entry")]
pub struct BuildEntry {
    /// The position of its [`BuildRequested`].
    pub build: Seq,
    /// Its request, its step counts, the steps that failed, and how it stands: running, or ended with its linked
    /// module's `.wasm` or its failure, each with its diagnostics.
    pub record: BuildRecord,
}

impl BuildEntry {
    /// The tree the build's crates were compiled from.
    #[must_use]
    pub const fn tree(&self) -> Ref<Tree> {
        self.record.request.tree
    }
}

/// A deploy's record: the commit whose code went live, and the builds whose modules the library published for it as
/// one group, appended with `engine/deployed`'s move to the commit only once the library published them all (ADR-0071).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build_deployed")]
pub struct BuildDeployed {
    /// The commit deployed, which `engine/deployed` moved to.
    pub commit: Ref<Commit>,
    /// Its tree, which every build of the deploy was compiled from.
    pub tree: Ref<Tree>,
    /// The builds, by the positions of their requests.
    pub builds: Vec<Seq>,
    /// Each build's linked module, in the order of `builds`.
    pub modules: Vec<Ref<Blob>>,
    /// The number the engine gave the publish.
    pub publish: u64,
    /// Each kind the modules make, whose head they now are.
    pub kinds: Vec<KindName>,
    /// Whether `engine/main` moved to the commit with `engine/deployed`.
    pub promoted: bool,
}

/// Draw layer on `Screens` persisted for a deployed user stage pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_pin_layer")]
pub enum StagePinLayer {
    Back,
    Board,
    Top,
}

/// Durable record of a user stage pinned onto `Screens` after merge/deploy so cold restarts re-publish its
/// deployed module `.wasm` blobs into `Library` and re-pin it on `Screens`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage_pinned")]
pub struct StagePinned {
    /// Stable isolated project stage identifier pinned onto `Screens`.
    pub stage: ProjectId,
    /// Actor kind exported by `modules` and pinned under `name`.
    pub kind: KindName,
    /// Normalized draw layer on `Screens`.
    pub layer: StagePinLayer,
    /// Optional layer index.
    pub at: Option<u32>,
    /// Deployed `.wasm` module blobs staged in the journal that provide `kind`.
    pub modules: Vec<Ref<Blob>>,
}

/// What is live: the commit `engine/deployed` points at, and what its last deploy published.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.deployment")]
pub struct Deployment {
    /// The commit deployed.
    pub commit: Ref<Commit>,
    /// Its tree.
    pub tree: Ref<Tree>,
    /// The builds whose modules were published for it: none when it went live with the release, at genesis.
    pub builds: Vec<Seq>,
    /// Each kind those modules make.
    pub kinds: Vec<KindName>,
    /// Whether `engine/main` points at the commit too: the code live is the canonical source.
    pub is_main: bool,
}

/// Snapshot answered by [`BuildView`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_snapshot")]
pub struct BuildSnapshot {
    /// The toolchain [`SABI_TOOLCHAIN`] points at, once seeded.
    pub toolchain: Option<Ref<SabiToolchain>>,
    /// The base layer [`BASE_LAYER`] points at, once seeded.
    pub base: Option<Ref<BaseLayer>>,
    /// The standard library's crates the base layer holds, by name.
    pub sysroot_crates: Vec<Str>,
    /// The prebuilt third-party crates the base layer holds, by name: what a crate may name as
    /// `DepTarget::Prebuilt`.
    pub prebuilt_crates: Vec<Str>,
    /// The source tree baseline corresponding to the seeded [`BaseLayer`], captured from `engine/deployed` when
    /// `build/base` was seeded (or at genesis) as a fallback when no per-crate sidecar digests are recorded.
    pub base_tree: Option<Ref<Tree>>,
    /// Per-crate Merkle subtree digests from the seeded base bundle's `.sources.toml` sidecar, when recorded.
    pub base_crate_digests: Vec<BaseCrateDigest>,
    /// Workspace procedural macro crates recorded in the seeded base bundle's `[repack]` recipe, when present.
    pub base_proc_macros: Vec<RepackProcMacro>,
    /// Health of the seeded base layer (healthy, or degraded when startup incremental self-repack refused).
    pub base_health: BaseHealth,
    /// What is deployed, once `engine/deployed` is set.
    pub deployed: Option<Deployment>,
    /// The build the driver works on: the earliest requested of those that have not ended.
    pub active: Option<BuildEntry>,
    /// The builds waiting for it, in the order requested.
    pub queued: Vec<BuildEntry>,
    /// The builds that ended, latest first.
    pub ended: Vec<BuildEntry>,
    /// Recorded `BuildStage::Analyse` outputs for builds answered by [`BuildQuery::All`], [`BuildQuery::Build`], or
    /// [`BuildQuery::Builds`].
    pub analyse_outputs: Vec<BuildAnalyseOutput>,
}

/// Pure view folded from [`SABI_TOOLCHAIN`] and [`BASE_LAYER`]'s [`HeadMoved`], and every build's events: its
/// [`BuildRequested`], each [`StepCompleted`] and [`StepFailed`], and its [`BuildCompleted`] or [`BuildFailed`].
///
/// The build driver builds one request at a time, in the order requested, so of the builds that have not ended the
/// earliest is the one it works on and the rest wait behind it.
/// Per-crate source digests and health metadata folded from [`BASE_SOURCES`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum BaseSourcesState {
    /// No sidecar metadata has been recorded for the seeded base layer.
    #[default]
    Absent,
    /// Sidecar metadata recorded for a specific [`BaseLayer`].
    Recorded(BaseSources),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BuildView {
    toolchain: Option<Ref<SabiToolchain>>,
    base: Option<Ref<BaseLayer>>,
    sysroot_crates: Vec<Str>,
    prebuilt_crates: Vec<Str>,
    progress: BuildProgress,
    /// The commit `engine/main` points at.
    main: Option<Ref<Commit>>,
    /// The source tree baseline matching the seeded [`BaseLayer`] when no sidecar digests are recorded.
    base_tree: Option<Ref<Tree>>,
    /// Per-crate source digests and health recorded via [`BASE_SOURCES`].
    base_sources: BaseSourcesState,
    /// The commit `engine/deployed` points at, and its tree.
    deployed: Option<(Ref<Commit>, Ref<Tree>)>,
    /// The latest deploy recorded.
    last_deploy: Option<BuildDeployed>,
    /// Latest `BuildStage::Analyse` step outputs keyed by build request `Seq`.
    analyse_outputs: BTreeMap<Seq, BuildAnalyseOutput>,
}

impl BuildView {
    /// The snapshot `query` asks for, from what is folded so far.
    #[must_use]
    pub fn snapshot(&self, query: &BuildQuery) -> BuildSnapshot {
        let (base_crate_digests, base_proc_macros, base_health) = match (&self.base, &self.base_sources) {
            (Some(base), BaseSourcesState::Recorded(sources)) if sources.base == *base => {
                (sources.crates.clone(), sources.proc_macros.clone(), sources.health.clone())
            }
            _ => (Vec::new(), Vec::new(), BaseHealth::Healthy),
        };
        let mut snapshot = BuildSnapshot {
            toolchain: self.toolchain,
            base: self.base,
            sysroot_crates: self.sysroot_crates.clone(),
            prebuilt_crates: self.prebuilt_crates.clone(),
            base_tree: self.base_tree,
            base_crate_digests,
            base_proc_macros,
            base_health,
            deployed: self.deployment(),
            ..BuildSnapshot::default()
        };
        match query {
            BuildQuery::Overview { recent } => {
                for (build, record) in self.progress.unfinished() {
                    snapshot.place(BuildEntry { build, record: record.clone() });
                }
                let recent = usize::try_from(*recent).unwrap_or(usize::MAX);
                let ended: Vec<(Seq, &BuildRecord)> =
                    self.progress.builds().filter(|(_, record)| record.status != BuildStatus::Running).collect();
                snapshot.ended = ended
                    .into_iter()
                    .rev()
                    .take(recent)
                    .map(|(build, record)| BuildEntry { build, record: record.clone() })
                    .collect();
            }
            BuildQuery::Build(build) => {
                self.place_one(&mut snapshot, *build);
                if let Some(analyse) = self.analyse_outputs.get(build) {
                    snapshot.analyse_outputs.push(analyse.clone());
                }
            }
            BuildQuery::Builds(builds) => {
                for build in builds {
                    self.place_one(&mut snapshot, *build);
                    if let Some(analyse) = self.analyse_outputs.get(build) {
                        snapshot.analyse_outputs.push(analyse.clone());
                    }
                }
            }
            BuildQuery::CompletedForTree { tree, target } => {
                let found = self
                    .progress
                    .builds()
                    .filter(|(_, record)| {
                        record.request.tree == *tree
                            && build_target_matches(record.request.target.as_str(), target.as_str())
                            && matches!(record.status, BuildStatus::Completed { .. })
                    })
                    .last();
                if let Some((build, record)) = found {
                    snapshot.ended.push(BuildEntry { build, record: record.clone() });
                }
            }
            BuildQuery::All => {
                for (build, record) in self.progress.unfinished() {
                    snapshot.place(BuildEntry { build, record: record.clone() });
                }
                snapshot.ended = self
                    .progress
                    .builds()
                    .filter(|(_, record)| record.status != BuildStatus::Running)
                    .map(|(build, record)| BuildEntry { build, record: record.clone() })
                    .collect();
                snapshot.ended.reverse();
                snapshot.analyse_outputs = self.analyse_outputs.values().cloned().collect();
            }
        }

        snapshot
    }

    /// Places the build requested at `build` in `snapshot` where it stands, when one was.
    fn place_one(&self, snapshot: &mut BuildSnapshot, build: Seq) {
        let Some(record) = self.progress.build(build) else {
            return;
        };
        let is_running = record.status == BuildStatus::Running;
        let has_earlier_running = self.progress.unfinished().any(|(earlier, _)| earlier < build);
        let entry = BuildEntry { build, record: record.clone() };

        // An unfinished build is queued only behind an earlier unfinished one, which the driver works on.
        if is_running && has_earlier_running {
            snapshot.queued.push(entry);
        } else if is_running {
            snapshot.active = Some(entry);
        } else {
            snapshot.ended.push(entry);
        }
    }

    /// What is deployed: the commit `engine/deployed` points at, with what its last deploy published when that deploy
    /// was of it.
    fn deployment(&self) -> Option<Deployment> {
        let (commit, tree) = self.deployed?;
        let last = self.last_deploy.as_ref().filter(|deployed| deployed.commit == commit);
        let (builds, kinds) =
            last.map(|deployed| (deployed.builds.clone(), deployed.kinds.clone())).unwrap_or_default();

        Some(Deployment { commit, tree, builds, kinds, is_main: self.main == Some(commit) })
    }

    /// Folds one of a build's events into its progress.
    fn progressed(&mut self, entry: &Entry) -> Result<(), FaultError> {
        self.progress.fold(entry).map_err(|error| FaultError::new(text!("a build's event does not read: {error}")))
    }
}

impl BuildSnapshot {
    /// Places the unfinished `entry`, given in the order requested: active when none is yet, queued behind it after.
    fn place(&mut self, entry: BuildEntry) {
        if self.active.is_none() {
            self.active = Some(entry);
        } else {
            self.queued.push(entry);
        }
    }
}

/// Tracks Bloomery's seeded Sabi toolchain and base layer, and each build: active, queued, completed with its module,
/// or failed with its diagnostics.
#[view(name = "bloomery.build", query = BuildQuery, answer = BuildSnapshot)]
impl BuildView {
    #[query]
    fn query(&self, query: &BuildQuery) -> Result<BuildSnapshot, FaultError> {
        Ok(self.snapshot(query))
    }

    #[on]
    async fn head_moved(&mut self, moved: HeadMoved, _: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        match moved.symbol {
            sym if sym == SABI_TOOLCHAIN.symbol() => {
                if let Some(toolchain) = moved.to.typed::<SabiToolchain>() {
                    self.toolchain = Some(toolchain);
                }
            }
            sym if sym == BASE_LAYER.symbol() => {
                if let Some(base) = moved.to.typed::<BaseLayer>() {
                    let layer = env
                        .read(base)
                        .await
                        .map_err(|error| FaultError::new(text!("the base layer does not read: {error:?}")))?;
                    let changed = self.base != Some(base);
                    self.base = Some(base);
                    if changed {
                        self.base_tree = self.deployed.map(|(_, tree)| tree);
                    }
                    self.sysroot_crates = layer.sysroot_crate_names();
                    self.prebuilt_crates = layer.prebuilt_crate_names();
                }
            }
            sym if sym == BASE_SOURCES.symbol() => {
                if let Some(sources_ref) = moved.to.typed::<BaseSources>() {
                    let sources = env
                        .read(sources_ref)
                        .await
                        .map_err(|error| FaultError::new(text!("the base layer sources do not read: {error:?}")))?;
                    self.base_sources = BaseSourcesState::Recorded(sources);
                }
            }
            sym if sym == MAIN_SOURCE.symbol() => {
                if let Some(commit) = moved.to.typed::<Commit>() {
                    self.main = Some(commit);
                }
            }
            sym if sym == DEPLOYED_SOURCE.symbol() => {
                if let Some(commit) = moved.to.typed::<Commit>() {
                    let tree = env
                        .read(commit)
                        .await
                        .map_err(|error| FaultError::new(text!("the deployed commit does not read: {error:?}")))?
                        .tree;
                    self.deployed = Some((commit, tree));
                    if self.base_tree.is_none() {
                        self.base_tree = Some(tree);
                    }
                }
            }
            _ => {}
        }

        Ok(())
    }

    #[on]
    fn build_deployed(&mut self, deployed: BuildDeployed) -> Result<(), FaultError> {
        self.last_deploy = Some(deployed);
        Ok(())
    }

    #[on]
    fn build_requested(&mut self, _: BuildRequested, entry: &Entry) -> Result<(), FaultError> {
        self.progressed(entry)
    }

    #[on]
    fn step_completed(&mut self, step: StepCompleted, entry: &Entry) -> Result<(), FaultError> {
        if step.stage == BuildStage::Analyse {
            self.analyse_outputs
                .insert(step.build, BuildAnalyseOutput { build: step.build, result: step.result, staged: step.staged });
        }
        self.progressed(entry)
    }

    #[on]
    fn step_failed(&mut self, _: StepFailed, entry: &Entry) -> Result<(), FaultError> {
        self.progressed(entry)
    }

    #[on]
    fn build_completed(&mut self, _: BuildCompleted, entry: &Entry) -> Result<(), FaultError> {
        self.progressed(entry)
    }

    #[on]
    fn build_failed(&mut self, _: BuildFailed, entry: &Entry) -> Result<(), FaultError> {
        self.progressed(entry)
    }
}

/// Checks whether two crate target names refer to the same Rust crate (normalizing `-` and `_` and directory paths).
fn build_target_matches(recorded: &str, requested: &str) -> bool {
    let left = recorded.trim().trim_end_matches('/');
    let right = requested.trim().trim_end_matches('/');
    if left == right {
        return true;
    }
    let left_leaf = left.rsplit('/').next().unwrap_or(left);
    let right_leaf = right.rsplit('/').next().unwrap_or(right);
    left_leaf.len() == right_leaf.len()
        && left_leaf.bytes().zip(right_leaf.bytes()).all(|(a, b)| {
            let a = if a == b'-' {
                b'_'
            } else {
                a.to_ascii_lowercase()
            };
            let b = if b == b'-' {
                b'_'
            } else {
                b.to_ascii_lowercase()
            };
            a == b
        })
}
