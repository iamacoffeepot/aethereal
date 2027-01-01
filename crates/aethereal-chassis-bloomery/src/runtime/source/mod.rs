//! [`SourceTools`]: the engine's branch tools, `list_branches`, `create_branch`, `commit_workspace`, and
//! `merge_branch`, and its deploy, `publish_build`, served over the journal, `BranchView`, `BuildView`, and
//! `GenesisView`, and the library (ADR-0054, ADR-0068, ADR-0071).
//!
//! `commit_workspace` commits a tree onto a `branch/<name>` as a commit parented on the branch's, and moves the
//! branch to it, in one batch, so a desk session deploys what it edited in the turn it edited it; when the branch's
//! commit holds the tree already it commits nothing.
//!
//! Bloomery's source is held as heads of commits: `engine/main`, the canonical source; `engine/upstream`, the source
//! the release shipped; `engine/deployed`, the source whose code is live in the library; and each `branch/<name>`, a
//! desk session's feature branch among them. `merge_branch` reads both heads' histories from the journal, a generation
//! of commits at a time, and fast-forwards when one holds the other; otherwise it reads the trees a three-way merge
//! walks, a level at a time ([`MergeStep::beneath`]), merges them with the tree crate's own [`merge_trees`], and
//! appends the trees it wrote, a merge commit, and the head's move in one batch, or refuses naming every conflict.
//!
//! Every call first places the heads at an exact entry of the log ([`Placing`]). A batch that moves a branch is appended
//! at that entry; one refused, as another writer's landed first, is sent again when the branch still points where the
//! batch was made from, and the call is worked again from the new tip when it does not, so no move drops a commit that
//! landed beside it.
//!
//! A deploy is one transaction of three steps, so the live code is always one commit's, and `engine/deployed` names
//! it:
//!
//! 1. **Coherence.** Every build named completed, and all were compiled from one tree, the commit's: a target head's
//!    commit, or a commit named outright. With `promote`, the commit's history must hold `engine/main`'s, so a
//!    promotion drops none of it. A deploy naming no build is a rollback to the release: the commit must hold the tree
//!    of the source the [`Release`] shipped, as `engine/upstream` does, and the modules are the release's own screens,
//!    read from the journal as they were laid down at genesis, so nothing is built.
//! 2. **Swap.** Every build's module is read from the journal and inspected for `aethereal.declared` and Bloomery
//!    custom sections (`bloomery.stages`, `bloomery.agents`, `bloomery.views`, `bloomery.reactors`, and
//!    `bloomery.programs`). Any malformed section refuses the deploy before mutating the library or journal. Actor
//!    modules (and modules with no recognized Bloomery section) are submitted to the library as one [`PublishBytes`]
//!    group, which it takes whole or refuses whole; pure view, reactor, and program bundles skip `Library` cleanly.
//! 3. **Record.** Only once the library answered `Published` (or skipped for pure non-actor bundles) is one atomic
//!    batch appended: [`BuildDeployed`], `engine/deployed`, optional `engine/main` when `promote` holds, and any
//!    affected section heads (`ACTIVE_STAGES`, `ACTIVE_AGENTS`, `ACTIVE_REACTORS`, `RELEASE_HEAD`, and
//!    `ProgramBundleUpgraded`). The heads it moves on from are read at the entry it is appended at, and again when
//!    another writer's batch lands first.
//!
//! The order is the safe one: the library is the step that refuses for what the code is (a module it does not run,
//! a migration live actors refuse), so it goes first, and the journal's append, which refuses only when the journal
//! fails, goes last. Were the heads moved first, a refused publish would leave them naming code that never went live.
//!
//! ```text
//! every call    ─ InspectReactors, QueryView ─> Reactors, BranchView ─ ReadEntries ─> Journal: where the heads point
//! list_branches ─ BranchSnapshot ─> its caller
//! merge_branch  ─ ReadArtifact (commits, trees) ─> Journal ─ Append { trees, commit, head }
//! commit_workspace ─ Append { commit, branch } ─> Journal
//! publish_build ─ QueryView ─> BuildView ─ ReadArtifact (commits, modules) ─> Journal
//!               ─ PublishBytes ─> Library ─ Published ─> Append { BuildDeployed, engine/deployed[, engine/main] }
//! publish_build (no builds) ─ QueryView ─> GenesisView ─ ReadArtifact (release, commits, screens)
//!               ─> Journal ─ PublishBytes ─> Library ─ Published ─> Append { BuildDeployed, engine/deployed }
//! ```

mod cache;
mod deploy;
mod diff;
mod links;
mod moving;
mod search;

use search::{ApplyTreeEditsDone, ApplyTreeEditsJob, ApplyingEdits, SearchTreeDone, SearchTreeJob, Searching};

pub use deploy::{linked as linked_build, made_kinds};

pub use cache::Cache;

use super::asked::Asked;
use super::placing::{Place, Placing, Reached};
use super::reactors::{CurrentRelease, ReactorDeployUpdates, append_reactor_deploy_updates};
use crate::runtime::release::{ACTIVE_REACTORS, RELEASE_HEAD};
use aethereal_actor::{Answered, Anywhere, Bytes, Fault, Held, Level, Reply, Turn, actor, path};
use aethereal_bloomery_agent::{ACTIVE_AGENTS, AgentSet};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Head, Heads, Journal, ReadArtifact, Ref, Seq,
    Symbol,
};
use aethereal_bloomery_programs::{
    ApplyTreeEdits, BranchMerged, BuildPublished, CommitWorkspace, CreateBranch, DeployTarget, ListBranches,
    MergeBranch, MergeConflictInfo, MergeConflictKind, MergeConflictPolicy, MergeHow, NativeSearchTree, PublishBuild,
    WorkspaceCommitted,
};
use aethereal_bloomery_reactor::{
    InspectReactors, QueryView, ReactorSet, Reactors, ReactorsSnapshot, View, ViewName, ViewQueried, to_bare,
};
use aethereal_bloomery_stage::{ACTIVE_STAGES, DiffBranch, StageSet};
use aethereal_bloomery_tree::{
    Commit, ConflictResolution, MergeResolutionError, MergeStep, Tree, TreeMerge, is_ancestor, merge_base,
    merge_trees_with_resolutions,
};
use aethereal_bloomery_views::{
    BRANCH_PREFIX, BranchHead, BranchQuery, BranchSnapshot, BranchView, BuildDeployed, BuildQuery, BuildView,
    DEPLOYED_SOURCE, GenesisQuery, GenesisView, LinkBranch, ListLinks, MAIN_SOURCE, OwnedBranch, PROJECT_PREFIX,
    Release, SyncLink, UPSTREAM_SOURCE, UnlinkBranch,
};
use aethereal_data::Digest;
use aethereal_data::{Bare, Bound, Encode, FixedStr, KindName, Plain, Str, text, to_bytes};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_tools::{Called, tools};
use core::fmt::{Display, Write as _};
use core::mem;
use diff::{DiffScope, DiffStage};
use links::{LinkStage, ListLinksStage, SyncLinksStage, UnlinkStage};
use moving::{Change, Moving};
use std::collections::BTreeMap;

/// The value `result` holds, or a refusal of the call stepped, telling its error.
macro_rules! or_refuse {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(error) => return Ok(Next::Refuse(text!("{error}"))),
        }
    };
}

/// The most bytes reading a tool's input may take.
const INPUT_BYTES: usize = 1 << 16;

/// What the tools keep for an ask of how far the views have folded: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.reaching")]
pub struct Reaching {
    call: u64,
}

/// What the tools keep for an ask of a view: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.viewing")]
pub enum Viewing {
    /// Of `BranchView`, where the heads point.
    Heads { call: u64 },
    /// Of what a deploy's stage reads.
    Deploy { call: u64 },
}

/// What the tools keep for a read of the log: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.following")]
pub enum Following {
    /// Of the moves since `BranchView` told where the heads point.
    Heads { call: u64 },
    /// Of the moves before a deploy's record.
    Record { call: u64 },
}

/// What the tools keep for a read of a commit or a tree: which call it answers, and what was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.reading")]
pub struct Reading {
    call: u64,
    wanted: Wanted,
}

/// An artifact a call reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Wanted {
    /// The commit a head moved to after `BranchView` told where it pointed, for its tree.
    Tip(Ref<Commit>),
    /// A commit of a history.
    Commit(Ref<Commit>),
    /// A directory a merge walks.
    Tree(Ref<Tree>),
    /// A file blob read during `diff_branch`.
    Blob(Ref<Blob>),
    /// The module of a deploy's build, by its place among the deploy's modules.
    Module(u32),
    /// The release a rollback deploys the screens of.
    Release(Ref<Release>),
    /// An active-head artifact (`StageSet`, `AgentSet`, `ReactorSet`, or `Release`) read before recording a deploy.
    HeadArtifact(DeployArtifactRef),
}

/// One active-head artifact read from `Journal` before recording a deploy batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum DeployArtifactRef {
    StageSet(Ref<StageSet>),
    AgentSet(Ref<AgentSet>),
    ReactorSet(Ref<ReactorSet>),
    Release(Ref<Release>),
}

impl DeployArtifactRef {
    const fn digest(self) -> Digest {
        match self {
            Self::StageSet(reference) => reference.digest(),
            Self::AgentSet(reference) => reference.digest(),
            Self::ReactorSet(reference) => reference.digest(),
            Self::Release(reference) => reference.digest(),
        }
    }
}

/// Whether the live [`ReactorSet`] artifact has been loaded from `Journal`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
enum LoadedReactorSet {
    #[default]
    Unloaded,
    Loaded(ReactorSet),
}

impl LoadedReactorSet {
    fn into_set(self) -> ReactorSet {
        match self {
            Self::Unloaded => ReactorSet::default(),
            Self::Loaded(set) => set,
        }
    }
}

/// Active-head artifacts loaded from `Journal` before constructing the atomic deploy batch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
struct DeployArtifacts {
    stage_set: StageSet,
    agent_set: AgentSet,
    reactor_set: LoadedReactorSet,
    release: CurrentRelease,
}

/// One fetched module awaiting completion of the whole deploy group.
#[derive(Bound)]
enum FetchedModule {
    /// Module submitted to `Library::PublishBytes`.
    Library(Bytes),
    /// Non-actor Bloomery bundle (`views`, `reactors`, or `programs`) routed solely through journal heads.
    BundleOnly,
}

/// What the tools keep for a deploy's publish: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.publishing")]
pub struct Publishing {
    call: u64,
}

/// What the tools keep for an append: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.appending")]
pub struct Appending {
    call: u64,
}

/// What the tools are made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.config")]
pub struct SourceToolsConfig;

/// A held call, and where it stands.
#[derive(Bound)]
#[kind(name = "bloomery.source_tools.pending")]
struct Pending {
    held: Held<Called>,
    moving: Moving,
    work: Work,
}

impl Pending {
    /// Its append committed: whoever asked is told what it came to.
    fn committed(self, turn: &mut Turn<'_, SourceTools>) -> Result<(), Fault> {
        match self.moving.change {
            Change::Branch { output, .. } | Change::Deploy { told: Told::Done(output), .. } => {
                answer(self.held, output, turn)
            }
            Change::Deploy { told: Told::Unpromoted(why), .. } => refuse(self.held, &why, turn),
            Change::Unmade => refuse(self.held, &text!("it appended nothing"), turn),
        }
    }

    /// Its append came to nothing, as `why` says.
    fn unappended(self, why: Str, turn: &mut Turn<'_, SourceTools>) -> Result<(), Fault> {
        let why = match self.moving.change {
            Change::Deploy { ref live, .. } => record_failed(live.publish, why),
            Change::Branch { .. } | Change::Unmade => why,
        };

        refuse(self.held, &why, turn)
    }
}

/// Where a held call stands.
#[derive(Bound)]
enum Work {
    /// `list_branches`, asking `BranchView`.
    Listing,
    /// `create_branch`, asking `BranchView` whether `name` is free and where `from` points.
    Creating { name: Symbol, from: Symbol },
    /// `commit_workspace`, asking `BranchView` where `branch` points.
    Committing { branch: Symbol, tree: Ref<Tree>, message: Str },
    /// `merge_branch`.
    Merging {
        from: Symbol,
        into: Symbol,
        resolutions: Vec<ConflictResolution>,
        conflict_policy: MergeConflictPolicy,
        stage: Box<MergeStage>,
    },
    /// `publish_build`.
    Deploying { request: PublishBuild, stage: Box<DeployStage> },
    /// `link_branch`.
    Linking {
        branch: Symbol,
        local_path: aethereal_bloomery_tree::TreePath,
        upstream: Symbol,
        source_path: Option<aethereal_bloomery_tree::TreePath>,
        follow: bool,
        stage: Box<LinkStage>,
    },
    /// `unlink_branch`.
    Unlinking { branch: Symbol, local_path: aethereal_bloomery_tree::TreePath, stage: Box<UnlinkStage> },
    /// `list_links`.
    ListingLinks { branch: Symbol, stage: Box<ListLinksStage> },
    /// `sync_link`.
    SyncingLinks {
        branch: Symbol,
        local_path: Option<aethereal_bloomery_tree::TreePath>,
        follow_only: bool,
        stage: Box<SyncLinksStage>,
    },
    /// `diff_branch` (strictly read-only).
    Diffing { branch: Symbol, base: Symbol, scope: DiffScope, stage: Box<DiffStage> },
}

impl Work {
    /// The commits and trees the call reads, while it reads them.
    fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Merging { stage, .. } => stage.cache_mut(),
            Self::Linking { stage, .. } => stage.cache_mut(),
            Self::Unlinking { stage, .. } => stage.cache_mut(),
            Self::ListingLinks { stage, .. } => stage.cache_mut(),
            Self::SyncingLinks { stage, .. } => stage.cache_mut(),
            Self::Diffing { stage, .. } => stage.cache_mut(),
            Self::Deploying { stage, .. } => match &mut **stage {
                DeployStage::Tracing { cache, .. } | DeployStage::Sourcing { cache, .. } => Some(cache),
                _ => None,
            },
            _ => None,
        }
    }

    /// The same call at its beginning, where it asks where the heads point: what it worked out from where they pointed
    /// is let go.
    fn restart(&mut self) {
        match self {
            Self::Listing | Self::Creating { .. } | Self::Committing { .. } => {}
            Self::Merging { stage, .. } => **stage = MergeStage::Heads,
            Self::Deploying { stage, .. } => **stage = DeployStage::Heads,
            Self::Linking { stage, .. } => **stage = LinkStage::Heads,
            Self::Unlinking { stage, .. } => **stage = UnlinkStage::Heads,
            Self::ListingLinks { stage, .. } => **stage = ListLinksStage::Heads,
            Self::SyncingLinks { stage, .. } => **stage = SyncLinksStage::Heads,
            Self::Diffing { stage, .. } => **stage = DiffStage::Heads,
        }
    }
}

/// Where a merge stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum MergeStage {
    /// Asking `BranchView` where both heads point.
    Heads,
    /// Reading both histories, `walk` the generation of commits read last, whose parents are read next.
    History { from: BranchHead, into: BranchHead, cache: Cache, walk: Vec<Ref<Commit>> },
    /// Reading the directories a three-way merge from `base` walks, `level` the steps whose trees are read next.
    Trees { from: BranchHead, into: BranchHead, base: Option<Ref<Tree>>, cache: Cache, level: Vec<MergeStep> },
}

impl MergeStage {
    /// The commits and trees the merge reads, while it reads them.
    const fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::History { cache, .. } | Self::Trees { cache, .. } => Some(cache),
            Self::Heads => None,
        }
    }
}

/// Where a deploy stands.
#[derive(Bound)]
enum DeployStage {
    /// Asking `BranchView` which commit the target is, and where `engine/main` points.
    Heads,
    /// Asking `BuildView` how the builds stand.
    Builds { commit: Ref<Commit>, main: Option<Ref<Commit>> },
    /// A rollback to the release, naming no build: asking `GenesisView` which release is active.
    Release { commit: Ref<Commit>, main: Option<Ref<Commit>> },
    /// A rollback, reading the release.
    Shipped { commit: Ref<Commit>, main: Option<Ref<Commit>> },
    /// A rollback, reading the commit of the source the release shipped, whose tree the target's must be.
    Sourcing { release: Release, commit: Ref<Commit>, main: Option<Ref<Commit>>, cache: Cache },
    /// Reading the commit, and with `promote` its history back to `engine/main`'s commit, `walk` the generation read
    /// last.
    Tracing { plan: Plan, cache: Cache, walk: Vec<Ref<Commit>> },
    /// Reading each build's module.
    Fetching { plan: Plan, fetched: BTreeMap<u32, FetchedModule> },
    /// Asking the library to publish the modules as one group.
    Publishing { plan: Plan },
    /// Its modules are live: reading the log on, for where the heads it moves point as it is recorded.
    Recording { live: Live, place: Place },
    /// Reading the active-head artifacts (`StageSet`, `AgentSet`, `ReactorSet`, `Release`) this deploy updates.
    ReadingHeads { live: Live, place: Place, remaining: Vec<DeployArtifactRef>, artifacts: Box<DeployArtifacts> },
}

/// A deploy whose modules the library published, to be recorded.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Live {
    plan: Plan,
    publish: u64,
    kinds: Vec<KindName>,
}

/// What a recorded deploy's caller is told.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Told {
    /// All it asked was done, as this output says.
    Done(Vec<u8>),
    /// It is live and recorded, and `engine/main` was not moved to it, for this reason.
    Unpromoted(Str),
}

/// What a deploy found coherent: the commit, the tree all its builds were compiled from, and each build's module; or,
/// for a rollback naming no build, the tree the release shipped and its screens' modules.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Plan {
    commit: Ref<Commit>,
    tree: Ref<Tree>,
    builds: Vec<Seq>,
    modules: Vec<Ref<Blob>>,
    /// Parallel crate target key for each module in `modules`, used as the [`StageSet`] bundle key when a module
    /// exports a `bloomery.stages` custom section.
    targets: Vec<FixedStr<64>>,
    /// Validated `(bundle_key, wasm_blob)` entries discovered while fetching `modules` whose `.wasm` carries a
    /// non-empty `bloomery.stages` custom section.
    stage_bundles: Vec<(FixedStr<64>, Ref<Blob>)>,
    /// Validated `(bundle_key, wasm_blob)` entries discovered while fetching `modules` whose `.wasm` carries a
    /// non-empty `bloomery.agents` custom section.
    agent_bundles: Vec<(FixedStr<64>, Ref<Blob>)>,
    /// Validated `bloomery.views`, `bloomery.reactors`, and `bloomery.programs` bundles discovered while fetching
    /// `modules`.
    reactor_updates: ReactorDeployUpdates,
    promote: bool,
    /// The commit `engine/main` pointed at as the deploy began.
    main: Option<Ref<Commit>>,
}

impl Plan {
    /// Whether recording this deploy needs non-branch journal heads (`ACTIVE_STAGES`, `ACTIVE_AGENTS`,
    /// `ACTIVE_REACTORS`, `RELEASE_HEAD`) read from the log.
    const fn needs_full_log_heads(&self) -> bool {
        !self.stage_bundles.is_empty() || !self.agent_bundles.is_empty() || !self.reactor_updates.is_empty()
    }
}

/// What a call does next, once a step of its work is done.
enum Next {
    /// It waits on what it asked.
    Wait,
    /// Its work moved on: it is stepped again.
    Again,
    /// It is refused, with why.
    Refuse(Str),
    /// It is answered.
    Answer(Vec<u8>),
    /// It appends a batch that moves `branch`, and is answered once the batch is committed.
    Append { branch: Symbol, batch: Vec<u8>, output: Vec<u8> },
}

/// The tools `list_branches`, `create_branch`, `merge_branch`, and `publish_build`, each held until the views, the
/// journal, and the library answer.
#[derive(Bound)]
#[kind(name = "bloomery.source_tools")]
pub struct SourceTools {
    /// Each call held, by number.
    calls: BTreeMap<u64, Pending>,
    /// The number of the next call.
    next: u64,
    /// Every head the log moved, as far as a section-aware deploy has read it: where the next reads non-branch heads
    /// (`ACTIVE_STAGES`, `ACTIVE_AGENTS`, `ACTIVE_REACTORS`, `RELEASE_HEAD`) on from.
    log: Heads,
}

/// What `create_branch` asks for, or why it is refused.
fn creating(CreateBranch { name, from, owned_branch }: CreateBranch) -> Result<Work, Str> {
    if let Some(owned) = owned_branch {
        owned.refuse_create_branch(name.as_str())?;
    }

    Ok(Work::Creating { name: symbol(&text!("{BRANCH_PREFIX}{name}"))?, from: symbol(&from)? })
}

/// What `commit_workspace` asks for, or why it is refused.
fn committing(CommitWorkspace { branch, tree, message, owned_branch }: CommitWorkspace) -> Result<Work, Str> {
    Ok(Work::Committing { branch: writable(&branch, owned_branch.as_ref())?, tree, message })
}

/// What `merge_branch` asks for, or why it is refused.
fn merging(MergeBranch { from, into, owned_branch, resolutions, conflict_policy }: MergeBranch) -> Result<Work, Str> {
    let into = owned(&into, owned_branch.as_ref())?;
    mergeable_into(into)?;

    let mut seen = std::collections::BTreeSet::new();
    for resolution in &resolutions {
        if !seen.insert(&resolution.path) {
            return Err(text!("duplicate conflict resolution for `{}`", resolution.path));
        }
    }

    Ok(Work::Merging { from: symbol(&from)?, into, resolutions, conflict_policy, stage: Box::new(MergeStage::Heads) })
}

/// What `link_branch` asks for, or why it is refused.
fn linking(link: LinkBranch) -> Result<Work, Str> {
    let LinkBranch { branch, local_path, head, source_path, follow, owned_branch } = link;
    let branch = writable(&branch, owned_branch.as_ref())?;
    let upstream = symbol(&head)?;

    Ok(Work::Linking { branch, local_path, upstream, source_path, follow, stage: Box::new(LinkStage::Heads) })
}

/// What `sync_link` asks for, or why it is refused.
fn syncing(SyncLink { branch, local_path, follow_only, owned_branch }: SyncLink) -> Result<Work, Str> {
    let branch = writable(&branch, owned_branch.as_ref())?;

    Ok(Work::SyncingLinks { branch, local_path, follow_only, stage: Box::new(SyncLinksStage::Heads) })
}

/// What `unlink_branch` asks for, or why it is refused.
fn unlinking(UnlinkBranch { branch, local_path, owned_branch }: UnlinkBranch) -> Result<Work, Str> {
    let branch = writable(&branch, owned_branch.as_ref())?;

    Ok(Work::Unlinking { branch, local_path, stage: Box::new(UnlinkStage::Heads) })
}

/// What `diff_branch` asks for, or why it is refused.
fn diffing(request: &DiffBranch) -> Result<Work, Str> {
    let branch = symbol(&request.branch)?;
    let base = match &request.base {
        Some(name) if !name.as_str().trim().is_empty() => symbol(name)?,
        _ => MAIN_SOURCE.symbol(),
    };
    let scope = DiffScope::of(request)?;

    Ok(Work::Diffing { branch, base, scope, stage: Box::new(DiffStage::Heads) })
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Journal, Reactors, Library))]
impl SourceTools {
    fn begin(_: SourceToolsConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0, log: Heads::new() })
    }

    /// How far `BranchView` has folded: it is asked next, and answers as of there or later.
    #[answer]
    fn reached(
        &mut self,
        (answered, Reaching { call }): (Answered<ReactorsSnapshot>, Reaching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        if let Err(why) = pending.moving.placing.reached(answered) {
            return refuse(pending.held, &why, turn);
        }

        self.place(call, pending, turn)
    }

    /// What a view answered: where the heads point, or what a deploy's stage reads.
    #[answer]
    fn viewed(
        &mut self,
        (answered, viewing): (Answered<ViewQueried>, Viewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match viewing {
            Viewing::Heads { call } => self.heads_viewed(call, answered, turn),
            Viewing::Deploy { call } => self.deploy_viewed(call, answered, turn),
        }
    }

    /// The journal read a page of its log: of the moves that place the heads, or those before a deploy's record.
    #[answer]
    fn followed(
        &mut self,
        (answered, following): (Answered<EntriesRead>, Following),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match following {
            Following::Heads { call } => self.heads_followed(call, &answered, turn),
            Following::Record { call } => self.record_followed(call, &answered, turn),
        }
    }

    /// The journal read a commit, a tree, or a module a call asked for.
    #[answer]
    fn read(
        &mut self,
        (answered, Reading { call, wanted }): (Answered<ArtifactRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match wanted {
            Wanted::Tip(commit) => self.tip_read(call, commit, answered, turn),
            Wanted::Commit(_) | Wanted::Tree(_) | Wanted::Blob(_) => self.kept(call, wanted, answered, turn),
            Wanted::Module(index) => self.fetched(call, index, answered, turn),
            Wanted::Release(release) => self.shipped(call, release, answered, turn),
            Wanted::HeadArtifact(target) => self.head_artifact_read(call, target, answered, turn),
        }
    }

    /// The library published a deploy's modules, or refused them: only once it published is the deploy recorded and
    /// `engine/deployed` moved, with `engine/main` when it is a promotion.
    #[answer]
    fn published(
        &mut self,
        (answered, Publishing { call }): (Answered<BytesPublished>, Publishing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let (held, moving, request, plan) = match pending {
            Pending { held, moving, work: Work::Deploying { request, stage } } => match *stage {
                DeployStage::Publishing { plan } => (held, moving, request, plan),
                stage => {
                    let work = Work::Deploying { request, stage: Box::new(stage) };
                    self.calls.insert(call, Pending { held, moving, work });
                    return Ok(());
                }
            },
            other => {
                self.calls.insert(call, other);
                return Ok(());
            }
        };
        let (publish, kinds) = match deploy::published(answered, turn) {
            Ok(published) => published,
            Err(why) => {
                let why = text!("the library refused the deploy's modules, so nothing went live: {why}");
                return refuse(held, &deploy_refused(why), turn);
            }
        };
        self.begin_recording(call, held, moving, request, Live { plan, publish, kinds }, turn)
    }

    /// What became of an append: answered once committed, judged again when another writer's landed first, and refused
    /// otherwise.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending { call }): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Appended::Committed { .. }) => pending.committed(turn),
            Answered::Yes(Appended::HeadMoved { .. }) => self.overtaken(call, pending, turn),
            refused => pending.unappended(text!("the journal did not append: {refused:?}"), turn),
        }
    }

    /// Native `Vault` search job completed.
    #[answer]
    fn searched(
        &mut self,
        (answered, Searching { held }): (Answered<SearchTreeDone>, Searching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let found = match answered {
            Answered::Yes(SearchTreeDone::Found(output)) => encoded(&output),
            Answered::Yes(SearchTreeDone::Failed(why)) => Err(why),
            Answered::No(why) => Err(text!("native search_tree job did not finish: {why:?}")),
        };

        settle(held, found, turn)
    }

    /// Native `Vault` tree-edit job completed: answers once all newly staged blobs and Merkle tree nodes are durable.
    #[answer]
    fn edits_applied(
        &mut self,
        (answered, ApplyingEdits { held }): (Answered<ApplyTreeEditsDone>, ApplyingEdits),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let applied = match answered {
            Answered::Yes(ApplyTreeEditsDone::Applied(output)) => encoded(&output),
            Answered::Yes(ApplyTreeEditsDone::Failed(why)) => Err(why),
            Answered::No(why) => Err(text!("apply_tree_edits job did not finish: {why:?}")),
        };

        settle(held, applied, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn list_branches(&mut self, _: ListBranches, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(Ok(Work::Listing), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn create_branch(&mut self, input: CreateBranch, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(creating(input), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn commit_workspace(&mut self, input: CommitWorkspace, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(committing(input), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn merge_branch(&mut self, input: MergeBranch, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(merging(input), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn publish_build(&mut self, request: PublishBuild, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(Ok(Work::Deploying { request, stage: Box::new(DeployStage::Heads) }), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn list_links(&mut self, input: ListLinks, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let stage = Box::new(ListLinksStage::Heads);
        self.start(symbol(&input.branch).map(|branch| Work::ListingLinks { branch, stage }), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn link_branch(&mut self, input: LinkBranch, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(linking(input), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn sync_link(&mut self, input: SyncLink, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(syncing(input), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn unlink_branch(&mut self, input: UnlinkBranch, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(unlinking(input), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn diff_branch(&mut self, input: DiffBranch, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start(diffing(&input), turn)
    }

    // The desk sends a bare `SearchTreeInput`, which reads here as a `NativeSearchTree` does: a struct is its fields'
    // bytes and nothing more (ADR-0002), and this one has that single field.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn search_tree(input: NativeSearchTree, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        turn.run(&SearchTreeJob { input: input.input }, &Searching { held })?;

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn apply_tree_edits(input: ApplyTreeEdits, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let recorded_at_millis = turn.wall_time().millis();
        let (held, later) = turn.hold();
        turn.run(&ApplyTreeEditsJob { input, recorded_at_millis }, &ApplyingEdits { held })?;

        Ok(Reply::Later(later))
    }
}

impl SourceTools {
    /// Places the heads, which every work starts from, holding the call until it is answered; or refuses the call.
    fn start(&mut self, work: Result<Work, Str>, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let work = match work {
            Ok(work) => work,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };
        let call = self.next;
        self.next += 1;
        let (held, later) = turn.hold();
        self.place(call, Pending { held, moving: Moving::new(), work }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Goes on placing the heads: asks what the placing waits on, or goes on with the call once they are placed.
    fn place(&mut self, call: u64, pending: Pending, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &pending.moving.placing {
            Placing::Reaching => {
                turn.to(path::<Reactors>(())).ask(&InspectReactors, &Reaching { call })?;
            }
            Placing::Viewing { .. } => {
                let Ok(query) = turn.put(to_bare(&BranchQuery::All)?) else {
                    return refuse(pending.held, &text!("the engine had no room to hold the query"), turn);
                };
                let ask = QueryView { view: BranchView::NAME, query };
                turn.to(path::<Reactors>(())).ask(&ask, &Viewing::Heads { call })?;
            }
            Placing::Following { place, .. } => {
                turn.to(path::<Journal>(())).ask(&place.next_read(), &Following::Heads { call })?;
            }
            Placing::Placed { .. } => return self.placed(call, pending, turn),
        }
        self.calls.insert(call, pending);

        Ok(())
    }

    /// Where the heads pointed as of the view: their moves since are read next.
    fn heads_viewed(
        &mut self,
        call: u64,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        if let Err(why) = pending.moving.placing.viewed(answered, turn) {
            return refuse(pending.held, &why, turn);
        }

        self.place(call, pending, turn)
    }

    /// The heads' moves past the view: once none is left, where they point is known at the log's head.
    fn heads_followed(
        &mut self,
        call: u64,
        answered: &Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        if let Err(why) = pending.moving.placing.followed(answered, turn) {
            return refuse(pending.held, &why, turn);
        }

        self.place(call, pending, turn)
    }

    /// The heads are placed: a batch made from where its branch still points is sent again, and any other call is worked
    /// from where they point now, once the tree of each is known.
    fn placed(&mut self, call: u64, mut pending: Pending, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if pending.moving.stands() {
            return self.send(call, pending, turn);
        }

        let unread = pending.moving.unread_tips();
        if !unread.is_empty() {
            for commit in unread {
                let reading = Reading { call, wanted: Wanted::Tip(commit) };
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: commit.digest() }, &reading)?;
                pending.moving.tips.asked();
            }
            self.calls.insert(call, pending);
            return Ok(());
        }

        let Pending { held, mut moving, mut work } = pending;
        moving.change = Change::Unmade;
        work.restart();
        match moving.heads().and_then(|heads| headed(work, &heads, call, turn)) {
            Ok(Headed::Work(work)) => self.advance(call, Pending { held, moving, work: *work }, turn),
            Ok(Headed::Answer(output)) => answer(held, output, turn),
            Ok(Headed::Append { work, branch, batch, output }) => {
                self.append(call, Pending { held, moving, work: *work }, branch, batch, output, turn)
            }
            Err(why) => refuse(held, &why, turn),
        }
    }

    /// The journal read the commit a head moved to since `BranchView` told where it pointed.
    fn tip_read(
        &mut self,
        call: u64,
        commit: Ref<Commit>,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        match turn.artifact::<Commit>(commit.digest(), answered) {
            Ok(read) => pending.moving.tips.keep_commit(commit, read),
            Err(why) => return refuse(pending.held, &why, turn),
        }
        if pending.moving.tips.answered() {
            return self.placed(call, pending, turn);
        }
        self.calls.insert(call, pending);

        Ok(())
    }

    /// What a deploy's view answered: how its builds stand, or which release a rollback deploys.
    fn deploy_viewed(
        &mut self,
        call: u64,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Work::Deploying { request, stage } = &mut pending.work else {
            self.calls.insert(call, pending);
            return Ok(());
        };
        match **stage {
            DeployStage::Builds { commit, main } => {
                let builds = deploy::distinct(&request.builds);
                let plan = turn
                    .view_answer::<BuildView>(answered)
                    .and_then(|snapshot| deploy::coherent(&snapshot, &builds))
                    .map(|deploy::CoherentBuilds { tree, modules, targets }| Plan {
                        commit,
                        tree,
                        builds,
                        modules,
                        targets,
                        stage_bundles: Vec::new(),
                        agent_bundles: Vec::new(),
                        reactor_updates: ReactorDeployUpdates::default(),
                        promote: request.promote,
                        main,
                    });
                match plan {
                    Ok(plan) => {
                        **stage = DeployStage::Tracing { plan, cache: Cache::default(), walk: vec![commit] };
                    }
                    Err(why) => return refuse(pending.held, &deploy_refused(why), turn),
                }
            }
            DeployStage::Release { commit, main } => {
                let release = turn.view_answer::<GenesisView>(answered).and_then(|genesis| {
                    genesis.release.ok_or_else(|| text!("no release is set, so there are no modules it shipped"))
                });
                let release = match release {
                    Ok(release) => release,
                    Err(why) => return refuse(pending.held, &deploy_refused(why), turn),
                };
                let reading = Reading { call, wanted: Wanted::Release(release) };
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: release.digest() }, &reading)?;
                **stage = DeployStage::Shipped { commit, main };
                self.calls.insert(call, pending);
                return Ok(());
            }
            _ => {
                self.calls.insert(call, pending);
                return Ok(());
            }
        }

        self.advance(call, pending, turn)
    }

    /// The journal read a commit or a tree a call asked for: kept, and the call stepped once every read it asked is
    /// answered.
    fn kept(
        &mut self,
        call: u64,
        wanted: Wanted,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Some(cache) = pending.work.cache_mut() else {
            self.calls.insert(call, pending);
            return Ok(());
        };
        let kept = match wanted {
            Wanted::Commit(commit) => {
                turn.artifact::<Commit>(commit.digest(), answered).map(|read| cache.keep_commit(commit, read))
            }
            Wanted::Tree(tree) => {
                turn.artifact::<Tree>(tree.digest(), answered).map(|read| cache.keep_tree(tree, read))
            }
            Wanted::Blob(blob) => {
                turn.artifact::<Blob>(blob.digest(), answered).map(|read| cache.keep_blob(blob, read))
            }
            Wanted::Tip(_) | Wanted::Module(_) | Wanted::Release(_) | Wanted::HeadArtifact(_) => Ok(()),
        };
        if let Err(why) = kept {
            return refuse(pending.held, &why, turn);
        }

        if cache.answered() {
            return self.advance(call, pending, turn);
        }
        self.calls.insert(call, pending);

        Ok(())
    }

    /// The journal read the release a rollback deploys: the commit of the source it shipped is read next, whose tree
    /// the target's must be.
    fn shipped(
        &mut self,
        call: u64,
        reference: Ref<Release>,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let (held, moving, request, commit, main) = match pending {
            Pending { held, moving, work: Work::Deploying { request, stage } } => match *stage {
                DeployStage::Shipped { commit, main } => (held, moving, request, commit, main),
                stage => {
                    let work = Work::Deploying { request, stage: Box::new(stage) };
                    self.calls.insert(call, Pending { held, moving, work });
                    return Ok(());
                }
            },
            other => {
                self.calls.insert(call, other);
                return Ok(());
            }
        };
        let release = match turn.artifact::<Release>(reference.digest(), answered) {
            Ok(release) => release,
            Err(why) => return refuse(held, &deploy_refused(text!("the release: {why}")), turn),
        };
        let stage = DeployStage::Sourcing { release, commit, main, cache: Cache::default() };

        self.advance(call, Pending { held, moving, work: Work::Deploying { request, stage: Box::new(stage) } }, turn)
    }

    /// The journal read one of a deploy's modules: once all are read, they are asked of the library as one group.
    fn fetched(
        &mut self,
        call: u64,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let (held, moving, request, mut plan, mut fetched) = match pending {
            Pending { held, moving, work: Work::Deploying { request, stage } } => match *stage {
                DeployStage::Fetching { plan, fetched } => (held, moving, request, plan, fetched),
                stage => {
                    let work = Work::Deploying { request, stage: Box::new(stage) };
                    self.calls.insert(call, Pending { held, moving, work });
                    return Ok(());
                }
            },
            other => {
                self.calls.insert(call, other);
                return Ok(());
            }
        };
        let Ok(slot) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(wasm) = plan.modules.get(slot).copied() else {
            return Ok(());
        };
        let module = match turn.artifact::<Blob>(wasm.digest(), answered) {
            Ok(Blob(module)) => module,
            Err(why) => return refuse(held, &deploy_refused(text!("a build's module: {why}")), turn),
        };
        let target = plan.targets.get(slot).copied().unwrap_or_default();
        let submission = match deploy::inspect_module_sections(&module, wasm, target, &mut plan) {
            Ok(submission) => submission,
            Err(why) => return refuse(held, &deploy_refused(why), turn),
        };
        let entry = match submission {
            deploy::LibrarySubmission::Submit => {
                let Ok(module) = turn.put(module) else {
                    return refuse(held, &deploy_refused(text!("the engine had no room to hold a module")), turn);
                };
                FetchedModule::Library(module)
            }
            deploy::LibrarySubmission::Skip => FetchedModule::BundleOnly,
        };
        fetched.insert(index, entry);

        // Actor modules go to the library together as one group; pure view/reactor/program bundles skip `Library`.
        if fetched.len() == plan.modules.len() {
            let modules: Vec<Bytes> = fetched
                .into_values()
                .filter_map(|item| match item {
                    FetchedModule::Library(bytes) => Some(bytes),
                    FetchedModule::BundleOnly => None,
                })
                .collect();
            if modules.is_empty() {
                return self.begin_recording(
                    call,
                    held,
                    moving,
                    request,
                    Live { plan, publish: 0, kinds: Vec::new() },
                    turn,
                );
            }
            turn.to(path::<Library>(())).ask(&PublishBytes { modules }, &Publishing { call })?;
            let stage = Box::new(DeployStage::Publishing { plan });
            self.calls.insert(call, Pending { held, moving, work: Work::Deploying { request, stage } });
        } else {
            let stage = Box::new(DeployStage::Fetching { plan, fetched });
            self.calls.insert(call, Pending { held, moving, work: Work::Deploying { request, stage } });
        }

        Ok(())
    }

    /// Transitions a deploy whose modules are ready into `Recording`, reading the log on for every head it updates.
    fn begin_recording(
        &mut self,
        call: u64,
        held: Held<Called>,
        moving: Moving,
        request: PublishBuild,
        live: Live,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.log(
            Level::Info,
            format_args!(
                "deploy published commit={} publish={} promoted={}",
                live.plan.commit.digest(),
                live.publish,
                live.plan.promote
            ),
        );

        let place = match &moving.placing {
            Placing::Placed { place, .. } if !live.plan.needs_full_log_heads() => place.clone(),
            _ => Place::from(self.log.clone()),
        };
        let stage = DeployStage::Recording { live, place };

        self.advance(call, Pending { held, moving, work: Work::Deploying { request, stage: Box::new(stage) } }, turn)
    }

    /// The moves a published deploy is recorded after: once none is left, where the heads it moves point is known at
    /// the log's head.
    fn record_followed(
        &mut self,
        call: u64,
        answered: &Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let (held, moving, request, live, mut place) = match pending {
            Pending { held, moving, work: Work::Deploying { request, stage } } => match *stage {
                DeployStage::Recording { live, place } => (held, moving, request, live, place),
                stage => {
                    let work = Work::Deploying { request, stage: Box::new(stage) };
                    self.calls.insert(call, Pending { held, moving, work });
                    return Ok(());
                }
            },
            other => {
                self.calls.insert(call, other);
                return Ok(());
            }
        };
        let reached = match place.read(answered, turn) {
            Ok(reached) => reached,
            Err(why) => return refuse(held, &record_failed(live.publish, why), turn),
        };
        if reached == Reached::Short {
            let stage = DeployStage::Recording { live, place };
            return self.advance(
                call,
                Pending { held, moving, work: Work::Deploying { request, stage: Box::new(stage) } },
                turn,
            );
        }

        if live.plan.needs_full_log_heads() && place.position() > self.log.cursor() {
            self.log = place.heads().clone();
        }
        let mut remaining = Vec::new();
        if !live.plan.stage_bundles.is_empty() {
            if let Some(reference) = place.get(&ACTIVE_STAGES) {
                remaining.push(DeployArtifactRef::StageSet(reference));
            }
        }
        if !live.plan.agent_bundles.is_empty() {
            if let Some(reference) = place.get(&ACTIVE_AGENTS) {
                remaining.push(DeployArtifactRef::AgentSet(reference));
            }
        }
        if live.plan.reactor_updates.updates_reactor_set() {
            if let Some(reference) = place.get(&ACTIVE_REACTORS) {
                remaining.push(DeployArtifactRef::ReactorSet(reference));
            }
        }
        if !live.plan.reactor_updates.is_empty() {
            if let Some(reference) = place.get(&RELEASE_HEAD) {
                remaining.push(DeployArtifactRef::Release(reference));
            }
        }
        if remaining.is_empty() {
            let work = Work::Deploying { request, stage: Box::new(DeployStage::Heads) };
            return self.record(call, Pending { held, moving, work }, live, place, DeployArtifacts::default(), turn);
        }
        let stage = DeployStage::ReadingHeads { live, place, remaining, artifacts: Box::default() };

        self.advance(call, Pending { held, moving, work: Work::Deploying { request, stage: Box::new(stage) } }, turn)
    }

    /// The journal read one of the active-head artifacts (`StageSet`, `AgentSet`, `ReactorSet`, or `Release`) this
    /// deploy updates.
    fn head_artifact_read(
        &mut self,
        call: u64,
        target: DeployArtifactRef,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let (held, moving, request, live, place, mut remaining, mut artifacts) = match pending {
            Pending { held, moving, work: Work::Deploying { request, stage } } => match *stage {
                DeployStage::ReadingHeads { live, place, remaining, artifacts }
                    if remaining.first().copied() == Some(target) =>
                {
                    (held, moving, request, live, place, remaining, artifacts)
                }
                stage => {
                    let work = Work::Deploying { request, stage: Box::new(stage) };
                    self.calls.insert(call, Pending { held, moving, work });
                    return Ok(());
                }
            },
            other => {
                self.calls.insert(call, other);
                return Ok(());
            }
        };
        remaining.remove(0);

        let decoded = match target {
            DeployArtifactRef::StageSet(reference) => turn
                .artifact::<StageSet>(reference.digest(), answered)
                .map(|stage_set| artifacts.stage_set = stage_set)
                .map_err(|why| text!("`stages/active` could not be read: {why}")),
            DeployArtifactRef::AgentSet(reference) => turn
                .artifact::<AgentSet>(reference.digest(), answered)
                .map(|agent_set| artifacts.agent_set = agent_set)
                .map_err(|why| text!("`agents/active` could not be read: {why}")),
            DeployArtifactRef::ReactorSet(reference) => turn
                .artifact::<ReactorSet>(reference.digest(), answered)
                .map(|reactor_set| artifacts.reactor_set = LoadedReactorSet::Loaded(reactor_set))
                .map_err(|why| text!("`reactors/active` could not be read: {why}")),
            DeployArtifactRef::Release(reference) => turn
                .artifact::<Release>(reference.digest(), answered)
                .map(|release| {
                    if live.plan.reactor_updates.updates_reactor_set()
                        && matches!(artifacts.reactor_set, LoadedReactorSet::Unloaded)
                    {
                        remaining.push(DeployArtifactRef::ReactorSet(release.reactors));
                    }
                    artifacts.release = CurrentRelease::Present(release);
                })
                .map_err(|why| text!("`bloomery/release` could not be read: {why}")),
        };
        if let Err(why) = decoded {
            return refuse(held, &record_failed(live.publish, why), turn);
        }

        if remaining.is_empty() {
            let work = Work::Deploying { request, stage: Box::new(DeployStage::Heads) };
            return self.record(call, Pending { held, moving, work }, live, place, *artifacts, turn);
        }
        let stage = DeployStage::ReadingHeads { live, place, remaining, artifacts };

        self.advance(call, Pending { held, moving, work: Work::Deploying { request, stage: Box::new(stage) } }, turn)
    }

    /// Appends the record of `live`, merging its section updates into `artifacts`, with the heads it moves on from as
    /// `place` has them.
    fn record(
        &mut self,
        call: u64,
        mut pending: Pending,
        live: Live,
        place: Place,
        artifacts: DeployArtifacts,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (batch, told) = match deployed(&live, &place, artifacts) {
            Ok(recorded) => recorded,
            Err(why) => return refuse(pending.held, &record_failed(live.publish, why), turn),
        };
        let Ok(batch) = turn.put(batch) else {
            return refuse(
                pending.held,
                &record_failed(live.publish, "the engine had no room to hold the batch"),
                turn,
            );
        };
        let append = Append { expect_head: place.position(), batch };
        turn.to(path::<Journal>(())).ask(&append, &Appending { call })?;
        pending.moving.change = Change::Deploy { live, place, told };
        self.calls.insert(call, pending);

        Ok(())
    }

    /// Steps `pending` until it waits on what it asked, or is answered.
    fn advance(&mut self, call: u64, mut pending: Pending, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        loop {
            match step(&mut pending.work, call, turn)? {
                Next::Again => {}
                Next::Wait => {
                    self.calls.insert(call, pending);
                    return Ok(());
                }
                Next::Refuse(why) => return refuse(pending.held, &why, turn),
                Next::Answer(output) => return answer(pending.held, output, turn),
                Next::Append { branch, batch, output } => {
                    return self.append(call, pending, branch, batch, output, turn);
                }
            }
        }
    }

    /// Puts `batch`, which moves `branch` from where it is placed, and appends it for the call `call`, answering `output`
    /// once committed.
    fn append(
        &mut self,
        call: u64,
        mut pending: Pending,
        branch: Symbol,
        batch: Vec<u8>,
        output: Vec<u8>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(batch) = turn.put(batch) else {
            return refuse(pending.held, &text!("the engine had no room to hold the batch"), turn);
        };
        let Placing::Placed { place, .. } = &pending.moving.placing else {
            return refuse(pending.held, &text!("`{branch}` is not placed"), turn);
        };
        pending.moving.change = Change::Branch { branch, tip: place.tip(branch), batch, output };

        self.send(call, pending, turn)
    }

    /// Appends the batch `pending` made at the entry its branch is placed at, holding the call until it is answered.
    fn send(&mut self, call: u64, pending: Pending, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let append = match (&pending.moving.placing, &pending.moving.change) {
            (Placing::Placed { place, .. }, Change::Branch { batch, .. }) => {
                Append { expect_head: place.position(), batch: batch.clone() }
            }
            _ => return refuse(pending.held, &text!("there is no batch to append"), turn),
        };
        turn.to(path::<Journal>(())).ask(&append, &Appending { call })?;
        self.calls.insert(call, pending);

        Ok(())
    }

    /// Another writer's append landed before the one `pending` made: the log is read on from where its heads were
    /// placed, and its change judged again from where they point then.
    fn overtaken(&mut self, call: u64, mut pending: Pending, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match mem::replace(&mut pending.moving.change, Change::Unmade) {
            Change::Deploy { live, mut place, .. } => {
                if let Err(why) = place.overtaken() {
                    return refuse(pending.held, &record_failed(live.publish, why), turn);
                }
                if let Work::Deploying { stage, .. } = &mut pending.work {
                    **stage = DeployStage::Recording { live, place };
                }
                self.advance(call, pending, turn)
            }
            change => {
                pending.moving.change = change;
                if let Err(why) = pending.moving.placing.overtaken() {
                    return refuse(pending.held, &why, turn);
                }
                self.place(call, pending, turn)
            }
        }
    }
}

/// What a call does once the heads are placed.
enum Headed {
    /// Its work goes on.
    Work(Box<Work>),
    /// It is answered.
    Answer(Vec<u8>),
    /// It appends a batch that moves `branch`, and is answered once the batch is committed; `work` is what it is worked
    /// again from, should the branch move first.
    Append { work: Box<Work>, branch: Symbol, batch: Vec<u8>, output: Vec<u8> },
}

/// What `work`, a call at its beginning, does with `heads`, where the source heads point.
fn headed(work: Work, heads: &BranchSnapshot, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Headed, Str> {
    match work {
        Work::Listing => Ok(Headed::Answer(encoded(heads)?)),
        Work::Creating { name, from: source } => {
            if heads.get(name).is_some() {
                return Err(text!("`{name}` exists already: merge into it, or name another branch"));
            }
            let from = head(heads, source)?;
            let branch = BranchHead { head: name, commit: from.commit, tree: from.tree };
            let mut batch = Batch::new();
            batch.event(&Head::<Commit>::new(name).move_to(from.commit).into_event(), Cause::Seed).map_err(unstaged)?;
            Ok(Headed::Append {
                work: Box::new(Work::Creating { name, from: source }),
                branch: name,
                batch: encoded(&batch)?,
                output: encoded(&branch)?,
            })
        }
        Work::Committing { branch, tree, message } => {
            let parent = head(heads, branch)?;
            if parent.tree == tree {
                let output = WorkspaceCommitted { head: branch, commit: parent.commit, tree, changed: false };
                return Ok(Headed::Answer(encoded(&output)?));
            }
            let message = if message.trim().is_empty() {
                text!("commit of the workspace")
            } else {
                message
            };
            let work = Box::new(Work::Committing { branch, tree, message: message.clone() });
            let commit = Commit { tree, parents: vec![parent.commit], message, author: Some(text!("bloomery")) };
            let mut batch = Batch::new();
            let commit = batch.stage(&commit).map_err(unstaged)?;
            batch.event(&Head::<Commit>::new(branch).move_to(commit).into_event(), Cause::Seed).map_err(unstaged)?;
            let output = WorkspaceCommitted { head: branch, commit, tree, changed: true };
            Ok(Headed::Append { work, branch, batch: encoded(&batch)?, output: encoded(&output)? })
        }
        Work::Merging { from, into, resolutions, conflict_policy, stage } if matches!(*stage, MergeStage::Heads) => {
            let from = head(heads, from)?;
            let into = head(heads, into)?;
            if from.commit == into.commit {
                if let Some(first) = resolutions.first() {
                    return Err(text!(
                        "cannot apply conflict resolution for `{}`: `{}` into `{}` is already up to date with no \
                         conflicts",
                        first.path,
                        from.head,
                        into.head
                    ));
                }
                return Ok(Headed::Answer(encoded(&BranchMerged {
                    into,
                    how: MergeHow::UpToDate,
                    from: from.commit,
                    conflicts: Vec::new(),
                })?));
            }
            let walk = vec![from.commit, into.commit];
            let stage = MergeStage::History { from, into, cache: Cache::default(), walk };
            Ok(Headed::Work(Box::new(Work::Merging {
                from: from.head,
                into: into.head,
                resolutions,
                conflict_policy,
                stage: Box::new(stage),
            })))
        }
        Work::Deploying { request, stage } if matches!(*stage, DeployStage::Heads) => {
            let commit = match &request.target {
                DeployTarget::Head(name) => head(heads, symbol(name)?)?.commit,
                DeployTarget::Commit(commit) => *commit,
            };
            let main = heads.get(MAIN_SOURCE.symbol()).map(|main| main.commit);

            // A deploy naming no build rolls back to the modules the release shipped, which only its own tree holds.
            if request.builds.is_empty() {
                ask_view(call, GenesisView::NAME, &GenesisQuery::Current, turn).map_err(deploy_refused)?;
                return Ok(Headed::Work(Box::new(Work::Deploying {
                    request,
                    stage: Box::new(DeployStage::Release { commit, main }),
                })));
            }
            let builds = deploy::distinct(&request.builds);
            ask_view(call, BuildView::NAME, &BuildQuery::Builds(builds), turn).map_err(deploy_refused)?;
            Ok(Headed::Work(Box::new(Work::Deploying {
                request,
                stage: Box::new(DeployStage::Builds { commit, main }),
            })))
        }
        Work::Linking { branch, local_path, upstream, source_path, follow, stage }
            if matches!(*stage, LinkStage::Heads) =>
        {
            let next = links::start_link(branch, local_path.clone(), upstream, source_path.clone(), follow, heads)?;
            Ok(Headed::Work(Box::new(Work::Linking {
                branch,
                local_path,
                upstream,
                source_path,
                follow,
                stage: Box::new(next),
            })))
        }
        Work::Unlinking { branch, local_path, stage } if matches!(*stage, UnlinkStage::Heads) => {
            let next = links::start_unlink(branch, local_path.clone(), heads)?;
            Ok(Headed::Work(Box::new(Work::Unlinking { branch, local_path, stage: Box::new(next) })))
        }
        Work::ListingLinks { branch, stage } if matches!(*stage, ListLinksStage::Heads) => {
            let next = links::start_list_links(branch, heads)?;
            Ok(Headed::Work(Box::new(Work::ListingLinks { branch, stage: Box::new(next) })))
        }
        Work::SyncingLinks { branch, local_path, follow_only, stage } if matches!(*stage, SyncLinksStage::Heads) => {
            let next = links::start_sync_links(branch, local_path.clone(), follow_only, heads)?;
            Ok(Headed::Work(Box::new(Work::SyncingLinks { branch, local_path, follow_only, stage: Box::new(next) })))
        }
        Work::Diffing { branch, base, scope, stage } if matches!(*stage, DiffStage::Heads) => {
            let next = diff::start_diff(branch, base, heads)?;
            Ok(Headed::Work(Box::new(Work::Diffing { branch, base, scope, stage: Box::new(next) })))
        }
        other => Ok(Headed::Work(Box::new(other))),
    }
}

/// Steps `work`, whose every read is answered: it asks for what it reads next, or comes to its end.
fn step(work: &mut Work, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Next, Fault> {
    match work {
        Work::Merging { resolutions, conflict_policy, stage, .. } => {
            step_merge(stage, resolutions, *conflict_policy, call, turn)
        }
        Work::Deploying { request, stage } => step_deploy(stage, request.promote, call, turn),
        Work::Linking { stage, .. } => links::step_link(stage, call, turn),
        Work::Unlinking { stage, .. } => links::step_unlink(stage, call, turn),
        Work::ListingLinks { stage, .. } => links::step_list_links(stage, call, turn),
        Work::SyncingLinks { stage, .. } => links::step_sync_links(stage, call, turn),
        Work::Diffing { scope, stage, .. } => diff::step_diff(stage, scope, call, turn),
        Work::Listing | Work::Creating { .. } | Work::Committing { .. } => Ok(Next::Wait),
    }
}

/// Steps a merge: its histories read a generation at a time, then the trees it merges a level at a time.
fn step_merge(
    stage: &mut MergeStage,
    resolutions: &[ConflictResolution],
    conflict_policy: MergeConflictPolicy,
    call: u64,
    turn: &mut Turn<'_, SourceTools>,
) -> Result<Next, Fault> {
    match stage {
        MergeStage::Heads => Ok(Next::Wait),
        MergeStage::History { from, into, cache, walk } => {
            if ask_commits(cache, walk, call, turn)? {
                return Ok(Next::Wait);
            }
            let parents = unread_parents(cache, walk);
            if !parents.is_empty() {
                *walk = parents;
                return Ok(Next::Again);
            }

            let (from, into) = (*from, *into);
            if or_refuse!(is_ancestor(cache, from.commit, into.commit)) {
                if let Some(first) = resolutions.first() {
                    return Ok(Next::Refuse(text!(
                        "cannot apply conflict resolution for `{}`: `{}` into `{}` is already up to date with no \
                         conflicts",
                        first.path,
                        from.head,
                        into.head
                    )));
                }
                return Ok(answered(&BranchMerged {
                    into,
                    how: MergeHow::UpToDate,
                    from: from.commit,
                    conflicts: Vec::new(),
                }));
            }
            if or_refuse!(is_ancestor(cache, into.commit, from.commit)) {
                if let Some(first) = resolutions.first() {
                    return Ok(Next::Refuse(text!(
                        "cannot apply conflict resolution for `{}`: `{}` into `{}` fast-forwards cleanly with no \
                         conflicts",
                        first.path,
                        from.head,
                        into.head
                    )));
                }
                let moved = BranchHead { head: into.head, commit: from.commit, tree: from.tree };
                let mut batch = Batch::new();
                if let Err(error) =
                    batch.event(&Head::<Commit>::new(into.head).move_to(from.commit).into_event(), Cause::Seed)
                {
                    return Ok(Next::Refuse(unstaged(error)));
                }
                let output =
                    BranchMerged { into: moved, how: MergeHow::FastForward, from: from.commit, conflicts: Vec::new() };
                return Ok(appended(into.head, &batch, &output));
            }

            let bases = or_refuse!(merge_base(cache, from.commit, into.commit));
            if bases.len() > 1 {
                return Ok(Next::Refuse(text!(
                    "`{}` and `{}` merged each other across, so they have {} merge bases: merge one base into the \
                     other first",
                    from.head,
                    into.head,
                    bases.len()
                )));
            }
            let base = bases.first().and_then(|base| cache.commit(*base)).map(|base| base.tree);
            let trivial = from.tree == into.tree || base == Some(from.tree) || base == Some(into.tree);
            let level = if trivial {
                Vec::new()
            } else {
                vec![MergeStep { base, ours: into.tree, theirs: from.tree }]
            };
            *stage = MergeStage::Trees { from, into, base, cache: mem::take(cache), level };
            Ok(Next::Again)
        }
        MergeStage::Trees { from, into, base, cache, level } => {
            if ask_trees(cache, level, call, turn)? {
                return Ok(Next::Wait);
            }
            let mut beneath = Vec::new();
            for step in level.iter() {
                beneath.extend(or_refuse!(step.beneath(cache)));
            }
            if !beneath.is_empty() {
                *level = beneath;
                return Ok(Next::Again);
            }

            match merge_trees_with_resolutions(cache, *base, into.tree, from.tree, resolutions) {
                Ok(TreeMerge::Merged(tree)) => Ok(merged(cache, *from, *into, tree)),
                Ok(TreeMerge::Conflicted(conflicts)) => match conflict_policy {
                    MergeConflictPolicy::Report => {
                        let structured = conflicts
                            .iter()
                            .map(|conflict| MergeConflictInfo {
                                path: conflict.path.clone(),
                                kind: MergeConflictKind::from_tree_conflict(&conflict.kind),
                            })
                            .collect();
                        Ok(answered(&BranchMerged {
                            into: *into,
                            how: MergeHow::Conflicted,
                            from: from.commit,
                            conflicts: structured,
                        }))
                    }
                    MergeConflictPolicy::Refuse => {
                        let mut why = format!(
                            "`{}` and `{}` both changed {} path(s) differently, so nothing moved; settle each on one \
                             side and merge again:",
                            from.head,
                            into.head,
                            conflicts.len()
                        );
                        for conflict in &conflicts {
                            let _ = write!(why, "\n- {} ({})", conflict.path, conflict.kind);
                        }
                        Ok(Next::Refuse(Str::from_owned(why)))
                    }
                },
                Err(
                    error @ (MergeResolutionError::DuplicateResolution { .. }
                    | MergeResolutionError::NotConflicted { .. }
                    | MergeResolutionError::Tree(_)),
                ) => Ok(Next::Refuse(text!("{error}"))),
            }
        }
    }
}

/// The batch of a merge of `from` into `into` whose merged tree is `tree`: any blobs staged by conflict resolutions,
/// the trees the merge wrote, a merge commit of both, `into`'s first, and `into`'s move to it.
fn merged(cache: &Cache, from: BranchHead, into: BranchHead, tree: Ref<Tree>) -> Next {
    let message = text!("merge `{}` into `{}`", from.head, into.head);
    let commit = Commit { tree, parents: vec![into.commit, from.commit], message, author: Some(text!("bloomery")) };
    let mut batch = Batch::new();
    let staged = cache
        .written_blobs()
        .iter()
        .try_for_each(|blob| batch.stage(blob).map(drop))
        .and_then(|()| cache.written().iter().try_for_each(|tree| batch.stage(tree).map(drop)))
        .and_then(|()| batch.stage(&commit))
        .and_then(|commit| {
            batch.event(&Head::<Commit>::new(into.head).move_to(commit).into_event(), Cause::Seed).map(|()| commit)
        });
    let commit = match staged {
        Ok(commit) => commit,
        Err(error) => return Next::Refuse(unstaged(error)),
    };
    let output = BranchMerged {
        into: BranchHead { head: into.head, commit, tree },
        how: MergeHow::Merged,
        from: from.commit,
        conflicts: Vec::new(),
    };

    appended(into.head, &batch, &output)
}

/// Steps a deploy: for a rollback naming no build, the release's source commit read first, for the tree it shipped;
/// then the commit read, its tree checked against its builds' or the release's, and with `promote` its history read
/// back to `engine/main`'s commit; then each module asked of the journal. Once its modules are live, the log read on,
/// and the set its stages are added to.
fn step_deploy(
    stage: &mut DeployStage,
    promote: bool,
    call: u64,
    turn: &mut Turn<'_, SourceTools>,
) -> Result<Next, Fault> {
    if let DeployStage::Sourcing { release, commit, main, cache } = stage {
        if ask_commits(cache, &[release.source], call, turn)? {
            return Ok(Next::Wait);
        }
        let plan = match deploy::shipped(release, cache.commit(release.source), *commit, *main, promote) {
            Ok(plan) => plan,
            Err(why) => return Ok(Next::Refuse(deploy_refused(why))),
        };
        *stage = DeployStage::Tracing { plan, cache: mem::take(cache), walk: vec![*commit] };
        return Ok(Next::Again);
    }
    if let DeployStage::Recording { place, .. } = stage {
        turn.to(path::<Journal>(())).ask(&place.next_read(), &Following::Record { call })?;
        return Ok(Next::Wait);
    }
    if let DeployStage::ReadingHeads { remaining, .. } = stage {
        if let Some(&target) = remaining.first() {
            let reading = Reading { call, wanted: Wanted::HeadArtifact(target) };
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: target.digest() }, &reading)?;
            return Ok(Next::Wait);
        }
    }
    let DeployStage::Tracing { plan, cache, walk } = stage else {
        return Ok(Next::Wait);
    };
    if ask_commits(cache, walk, call, turn)? {
        return Ok(Next::Wait);
    }
    let Some(target) = cache.commit(plan.commit) else {
        return Ok(Next::Refuse(deploy_refused(text!("the commit {} does not read", plan.commit.digest()))));
    };
    if target.tree != plan.tree && plan.builds.is_empty() {
        return Ok(Next::Refuse(deploy_refused(text!(
            "the commit {} holds the tree {}, not {}, the tree of the source the release shipped: a deploy naming no \
             build puts the release's own modules live, which only its own source holds (`engine/upstream`); build \
             the commit's tree and name the builds",
            plan.commit.digest(),
            target.tree.digest(),
            plan.tree.digest()
        ))));
    }
    if target.tree != plan.tree {
        return Ok(Next::Refuse(deploy_refused(text!(
            "the commit {} holds the tree {}, but its builds were compiled from {}: build the commit's tree, or deploy \
             the commit the builds were made from",
            plan.commit.digest(),
            target.tree.digest(),
            plan.tree.digest()
        ))));
    }

    // A promotion moves `engine/main` to the commit, which must not drop a commit of `engine/main`'s history.
    let traced = match plan.main {
        Some(main) if plan.promote => cache.has_commit(main),
        _ => true,
    };
    if !traced {
        let parents = unread_parents(cache, walk);
        if parents.is_empty() {
            return Ok(Next::Refuse(deploy_refused(text!(
                "the commit's history does not hold `engine/main`'s commit, so promoting it would drop commits of \
                 `engine/main`: merge `engine/main` into the branch, build and deploy that, or deploy without `promote`"
            ))));
        }
        *walk = parents;
        return Ok(Next::Again);
    }

    for (index, wasm) in (0_u32..).zip(&plan.modules) {
        let reading = Reading { call, wanted: Wanted::Module(index) };
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: wasm.digest() }, &reading)?;
    }
    *stage = DeployStage::Fetching { plan: plan.clone(), fetched: BTreeMap::new() };

    Ok(Next::Wait)
}

/// The batch a published deploy appends, and what its caller is told: [`BuildDeployed`], `engine/deployed`'s move to the
/// commit, with `promote` `engine/main`'s, plus any affected section heads (`ACTIVE_STAGES`, `ACTIVE_AGENTS`,
/// `ACTIVE_REACTORS`, `RELEASE_HEAD`, and `ProgramBundleUpgraded`). `place` has the heads as of the entry it is
/// appended at.
///
/// `engine/main` is moved only from where it pointed as the commit's history was read against it. The modules are live by
/// now, so a promotion it has left behind is recorded as a deploy alone, and its caller told.
fn deployed(live: &Live, place: &Place, mut artifacts: DeployArtifacts) -> Result<(Vec<u8>, Told), Str> {
    let Live { plan, publish, kinds } = live;
    let main = place.get(&MAIN_SOURCE);
    let is_main_moved = main != plan.main && main != Some(plan.commit);
    let promoted = plan.promote && !is_main_moved;

    let record = BuildDeployed {
        commit: plan.commit,
        tree: plan.tree,
        builds: plan.builds.clone(),
        modules: plan.modules.clone(),
        publish: *publish,
        kinds: kinds.clone(),
        promoted,
    };
    let mut batch = Batch::new();
    batch.event(&record, Cause::Seed).map_err(unstaged)?;
    batch.event(&DEPLOYED_SOURCE.move_to(plan.commit).into_event(), Cause::Seed).map_err(unstaged)?;
    if promoted {
        batch.event(&MAIN_SOURCE.move_to(plan.commit).into_event(), Cause::Seed).map_err(unstaged)?;
    }
    if !plan.stage_bundles.is_empty() {
        artifacts.stage_set.bundles.extend(plan.stage_bundles.iter().copied());
        let stages_ref = batch.stage(&artifacts.stage_set).map_err(unstaged)?;
        batch.event(&ACTIVE_STAGES.move_to(stages_ref).into_event(), Cause::Seed).map_err(unstaged)?;
    }
    if !plan.agent_bundles.is_empty() {
        artifacts.agent_set.bundles.extend(plan.agent_bundles.iter().copied());
        let agents_ref = batch.stage(&artifacts.agent_set).map_err(unstaged)?;
        batch.event(&ACTIVE_AGENTS.move_to(agents_ref).into_event(), Cause::Seed).map_err(unstaged)?;
    }
    if !plan.reactor_updates.is_empty() {
        append_reactor_deploy_updates(
            &mut batch,
            &plan.reactor_updates,
            artifacts.reactor_set.into_set(),
            &artifacts.release,
        )?;
    }

    let batch = encoded(&batch)?;
    if plan.promote && !promoted {
        let why = text!(
            "the modules are live and `engine/deployed` is the commit, but `engine/main` moved as they were deployed, so \
             it was not promoted: merge `engine/main` into the branch, then build and deploy that with `promote`"
        );
        return Ok((batch, Told::Unpromoted(why)));
    }
    let output = BuildPublished {
        commit: plan.commit,
        tree: plan.tree,
        builds: plan.builds.clone(),
        modules: plan.modules.clone(),
        publish: *publish,
        kinds: kinds.clone(),
        promoted,
    };

    Ok((batch, Told::Done(encoded(&output)?)))
}

/// Asks the journal for each commit of `walk` not yet read, answering whether it asked for any.
fn ask_commits(
    cache: &mut Cache,
    walk: &[Ref<Commit>],
    call: u64,
    turn: &mut Turn<'_, SourceTools>,
) -> Result<bool, Fault> {
    let mut unread: Vec<Ref<Commit>> = walk.iter().copied().filter(|commit| !cache.has_commit(*commit)).collect();
    unread.sort_unstable();
    unread.dedup();
    for commit in &unread {
        let reading = Reading { call, wanted: Wanted::Commit(*commit) };
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: commit.digest() }, &reading)?;
        cache.asked();
    }

    Ok(!cache.is_settled())
}

/// Asks the journal for each directory `level`'s steps read not yet read, answering whether it asked for any.
fn ask_trees(
    cache: &mut Cache,
    level: &[MergeStep],
    call: u64,
    turn: &mut Turn<'_, SourceTools>,
) -> Result<bool, Fault> {
    let mut unread: Vec<Ref<Tree>> =
        level.iter().flat_map(MergeStep::trees).filter(|tree| !cache.has_tree(*tree)).collect();
    unread.sort_unstable();
    unread.dedup();
    for tree in &unread {
        let reading = Reading { call, wanted: Wanted::Tree(*tree) };
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: tree.digest() }, &reading)?;
        cache.asked();
    }

    Ok(!cache.is_settled())
}

/// The parents of the commits of `walk` that `cache` does not hold, each once.
fn unread_parents(cache: &Cache, walk: &[Ref<Commit>]) -> Vec<Ref<Commit>> {
    let mut parents: Vec<Ref<Commit>> = walk
        .iter()
        .filter_map(|commit| cache.commit(*commit))
        .flat_map(|commit| commit.parents.iter().copied())
        .filter(|parent| !cache.has_commit(*parent))
        .collect();
    parents.sort_unstable();
    parents.dedup();

    parents
}

/// Asks the view `view` `query` for the call `call`.
fn ask_view<Q: Encode<Bare>>(
    call: u64,
    view: ViewName,
    query: &Q,
    turn: &mut Turn<'_, SourceTools>,
) -> Result<(), Str> {
    let query = to_bare(query).map_err(|error| text!("the query does not encode: {error}"))?;
    let Ok(query) = turn.put(query) else {
        return Err(text!("the engine had no room to hold the query"));
    };
    turn.to(path::<Reactors>(()))
        .ask(&QueryView { view, query }, &Viewing::Deploy { call })
        .map_err(|fault| text!("the reactors could not be asked: {fault:?}"))?;

    Ok(())
}

/// The head `symbol` names in `heads`, or why it is not set.
fn head(heads: &BranchSnapshot, symbol: Symbol) -> Result<BranchHead, Str> {
    heads.get(symbol).copied().ok_or_else(|| text!("`{symbol}` is not set: `list_branches` lists the heads that are"))
}

/// The symbol `name`, once `owned_branch`, when the caller has one, lets it be written.
fn owned(name: &str, owned_branch: Option<&OwnedBranch>) -> Result<Symbol, Str> {
    let branch = symbol(name)?;
    if let Some(owned) = owned_branch {
        owned.check_write(branch)?;
    }

    Ok(branch)
}

/// The branch `name`, which the caller may write and a commit moves.
fn writable(name: &str, owned_branch: Option<&OwnedBranch>) -> Result<Symbol, Str> {
    let branch = owned(name, owned_branch)?;
    committable(branch)?;

    Ok(branch)
}

/// Why `branch` cannot be committed onto, if it cannot: only a named branch moves by a commit, never one of the
/// engine's own heads.
fn committable(branch: Symbol) -> Result<(), Str> {
    let is_branch = branch.as_str().starts_with(BRANCH_PREFIX);
    let is_project = branch.as_str().starts_with(PROJECT_PREFIX);
    if !(is_branch || is_project) {
        return Err(text!(
            "`{branch}` is not committed onto: commit onto a `{BRANCH_PREFIX}<name>` or `{PROJECT_PREFIX}<id>`, then \
             merge it or deploy it with `promote` to move `engine/main`; `engine/deployed` moves only by a deploy, and \
             `engine/upstream` never"
        ));
    }

    Ok(())
}

/// Why `into` cannot be merged into, if it cannot: only `engine/main`, a named `branch/*`, or a `project/*` head move
/// by a merge.
fn mergeable_into(into: Symbol) -> Result<(), Str> {
    if into == DEPLOYED_SOURCE.symbol() {
        return Err(text!("`engine/deployed` moves only as `publish_build` deploys a commit, never by a merge"));
    }
    if into == UPSTREAM_SOURCE.symbol() {
        return Err(text!("`engine/upstream` is the source the release shipped, never merged into"));
    }
    let is_main = into == MAIN_SOURCE.symbol();
    let is_branch = into.as_str().starts_with(BRANCH_PREFIX);
    let is_project = into.as_str().starts_with(PROJECT_PREFIX);
    if !(is_main || is_branch || is_project) {
        return Err(text!(
            "`{into}` is no head a merge moves: merge into `engine/main`, a `{BRANCH_PREFIX}<name>`, or a \
             `{PROJECT_PREFIX}<id>`"
        ));
    }

    Ok(())
}

/// The symbol `text`, or why it is none.
fn symbol(text: &str) -> Result<Symbol, Str> {
    Symbol::parse(text).map_err(|error| text!("`{text}` is no head's name: {error}"))
}

/// A refusal of a deploy, told as having moved nothing.
fn deploy_refused(why: impl Display) -> Str {
    text!("nothing was deployed, and neither `engine/deployed` nor `engine/main` moved: {why}")
}

/// Why a deploy whose modules are live is not recorded.
fn unrecorded(why: impl Display) -> Str {
    text!("the modules are live, but the deploy could not be recorded: {why}")
}

/// Refusal message when recording fails: notes live modules only when `Library` actually published them.
fn record_failed(publish: u64, why: impl Display) -> Str {
    if publish == 0 {
        deploy_refused(why)
    } else {
        unrecorded(why)
    }
}

/// Why a batch or an answer did not stage, as text.
fn unstaged(error: impl Display) -> Str {
    text!("it does not stage: {error}")
}

/// `value`'s plain bytes, or why they are none.
fn encoded<T: Plain>(value: &T) -> Result<Vec<u8>, Str> {
    to_bytes(value).map_err(unstaged)
}

/// A call answered `output`.
fn answered<T: Plain>(output: &T) -> Next {
    encoded(output).map_or_else(Next::Refuse, Next::Answer)
}

/// A call that appends `batch`, which moves `branch`, answered `output` once committed.
fn appended<T: Plain>(branch: Symbol, batch: &Batch, output: &T) -> Next {
    match (encoded(batch), encoded(output)) {
        (Ok(batch), Ok(output)) => Next::Append { branch, batch, output },
        (Err(why), _) | (_, Err(why)) => Next::Refuse(why),
    }
}

/// Answers `held` with `output`.
fn answer<T>(held: Held<Called>, output: Vec<u8>, turn: &mut Turn<'_, T>) -> Result<(), Fault> {
    let called = Called::output(turn, output);
    turn.answer(held, &called)?;

    Ok(())
}

/// Refuses `held`, telling why.
fn refuse<T>(held: Held<Called>, why: &Str, turn: &mut Turn<'_, T>) -> Result<(), Fault> {
    turn.answer(held, &Called::Refused(why.clone()))?;

    Ok(())
}

/// Answers `held` with the output `settled` holds, or refuses it with why there is none.
fn settle<T>(held: Held<Called>, settled: Result<Vec<u8>, Str>, turn: &mut Turn<'_, T>) -> Result<(), Fault> {
    match settled {
        Ok(output) => answer(held, output, turn),
        Err(why) => refuse(held, &why, turn),
    }
}
