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
//! A deploy is one transaction of three steps, so the live code is always one commit's, and `engine/deployed` names
//! it:
//!
//! 1. **Coherence.** Every build named completed, and all were compiled from one tree, the commit's: a target head's
//!    commit, or a commit named outright. With `promote`, the commit's history must hold `engine/main`'s, so a
//!    promotion drops none of it. A deploy naming no build is a rollback to the release: the commit must hold the tree
//!    of the source the [`Release`] shipped, as `engine/upstream` does, and the modules are the release's own screens,
//!    read from the journal as they were laid down at genesis, so nothing is built.
//! 2. **Swap.** Every build's module is read from the journal and the library asked to publish them all as one group
//!    ([`PublishBytes`]), which it takes whole or refuses whole: a refusal ends the deploy with no head moved.
//! 3. **Record.** Only once the library answered `Published` is one batch appended: [`BuildDeployed`], the move of
//!    `engine/deployed` to the commit, and with `promote` the move of `engine/main` to it.
//!
//! The order is the safe one: the library is the step that refuses for what the code is (a module it does not run,
//! a migration live actors refuse), so it goes first, and the journal's append, which refuses only when the journal
//! fails, goes last. Were the heads moved first, a refused publish would leave them naming code that never went live.
//!
//! ```text
//! list_branches ─ QueryView ─> BranchView ─ BranchSnapshot ─> SourceTools
//! merge_branch  ─ QueryView ─> BranchView ─ ReadArtifact (commits, trees) ─> Journal ─ Append { trees, commit, head }
//! commit_workspace ─ QueryView ─> BranchView ─ Append { commit, branch } ─> Journal
//! publish_build ─ QueryView ─> BranchView, BuildView ─ ReadArtifact (commits, modules) ─> Journal
//!               ─ PublishBytes ─> Library ─ Published ─> Append { BuildDeployed, engine/deployed[, engine/main] }
//! publish_build (no builds) ─ QueryView ─> BranchView, GenesisView ─ ReadArtifact (release, commits, screens)
//!               ─> Journal ─ PublishBytes ─> Library ─ Published ─> Append { BuildDeployed, engine/deployed }
//! ```

mod cache;
mod deploy;
mod diff;
mod links;
mod search;

use search::{ApplyTreeEditsDone, ApplyTreeEditsJob, ApplyingEdits, SearchTreeDone, SearchTreeJob, Searching};

pub use deploy::{linked as linked_build, made_kinds};

pub use cache::Cache;

use super::asked::Asked;
use aethereal_actor::{ActorRef, Answered, Anywhere, Bytes, Fault, Held, Level, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, Head, HeadMoved, Journal, ReadArtifact,
    ReadEntries, Ref, Seq, Symbol,
};
use aethereal_bloomery_programs::{
    ApplyTreeEdits, BranchMerged, BuildPublished, CommitWorkspace, CreateBranch, DeployTarget, ListBranches,
    MergeBranch, MergeHow, NativeSearchTree, PublishBuild, WorkspaceCommitted,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewName, ViewQueried, to_bare};
use aethereal_bloomery_stage::{ACTIVE_STAGES, DiffBranch, StageManifestError, StageSet, read_stage_manifest};
use aethereal_bloomery_tree::programs::SearchTreeInput;
use aethereal_bloomery_tree::{Commit, MergeStep, Tree, TreeMerge, is_ancestor, merge_base, merge_trees};
use aethereal_bloomery_views::{
    BRANCH_PREFIX, BranchHead, BranchQuery, BranchSnapshot, BranchView, BuildDeployed, BuildQuery, BuildView,
    DEPLOYED_SOURCE, GenesisQuery, GenesisView, LinkBranch, ListLinks, MAIN_SOURCE, PROJECT_PREFIX, Release, SyncLink,
    UPSTREAM_SOURCE, UnlinkBranch,
};
use aethereal_data::{Bare, Bound, Budget, Encode, FixedStr, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use core::fmt::{Display, Write as _};
use core::mem;
use diff::{DiffScope, DiffStage};
use links::{LinkStage, ListLinksStage, SyncLinksStage, UnlinkStage};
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

/// What the tools keep for an ask of a view: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.viewing")]
pub struct Viewing {
    call: u64,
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
    /// The active [`StageSet`] artifact read before merging deployed stage bundles.
    StageSet(Ref<StageSet>),
}

/// What the tools keep for scanning `HeadMoved` entries to locate [`ACTIVE_STAGES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.scanning_stages")]
pub struct ScanningStages {
    call: u64,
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
    work: Work,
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
    Merging { from: Symbol, into: Symbol, stage: Box<MergeStage> },
    /// `publish_build`.
    Deploying { request: PublishBuild, stage: DeployStage },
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
    /// Native `Vault` search running on `Runner::Io`.
    Searching,
    /// Appending `batch`, to answer `output` once committed.
    Appending { batch: Bytes, output: Vec<u8> },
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
            Self::Deploying {
                stage: DeployStage::Tracing { cache, .. } | DeployStage::Sourcing { cache, .. }, ..
            } => Some(cache),
            _ => None,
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
    Fetching { plan: Plan, fetched: BTreeMap<u32, Bytes> },
    /// Asking the library to publish the modules as one group.
    Publishing { plan: Plan },
    /// Scanning the journal head log to locate the latest [`ACTIVE_STAGES`] head before updating it.
    ScanningStages { plan: Plan, publish: u64, kinds: Vec<KindName> },
    /// Reading the current [`StageSet`] artifact before merging newly deployed stage bundles.
    ReadingStageSet { plan: Plan, publish: u64, kinds: Vec<KindName>, reference: Ref<StageSet> },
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
    promote: bool,
    /// The commit `engine/main` pointed at as the deploy began.
    main: Option<Ref<Commit>>,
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
    /// It appends a batch, and is answered once the batch is committed.
    Append { batch: Vec<u8>, output: Vec<u8> },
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
    /// The log's head as the journal last told it: an append is made against it, and made again against the head the
    /// journal answers when another writer moved it.
    head: Seq,
    /// Journal entry cursor for incremental [`ACTIVE_STAGES`] head scanning.
    stages_cursor: Seq,
    /// Latest [`ACTIVE_STAGES`] target observed up to `stages_cursor`.
    active_stages: Option<Ref<StageSet>>,
}

/// What a call of the branch tool named `tool` asks for, read from its `input`, or why it is refused.
fn work_of(tool: &str, input: &[u8]) -> Result<Work, Str> {
    match tool {
        ListBranches::NAME => read::<ListBranches>(input).map(|ListBranches| Work::Listing),
        CreateBranch::NAME => read::<CreateBranch>(input).and_then(|CreateBranch { name, from, owned_branch }| {
            if let Some(owned) = owned_branch {
                owned.refuse_create_branch(name.as_str())?;
            }
            Ok(Work::Creating { name: symbol(&text!("{BRANCH_PREFIX}{name}"))?, from: symbol(&from)? })
        }),
        CommitWorkspace::NAME => {
            read::<CommitWorkspace>(input).and_then(|CommitWorkspace { branch, tree, message, owned_branch }| {
                let branch = symbol(&branch)?;
                if let Some(owned) = owned_branch {
                    owned.check_write(branch)?;
                }
                committable(branch)?;
                Ok(Work::Committing { branch, tree, message })
            })
        }
        MergeBranch::NAME => read::<MergeBranch>(input).and_then(|MergeBranch { from, into, owned_branch }| {
            let into = symbol(&into)?;
            if let Some(owned) = owned_branch {
                owned.check_write(into)?;
            }
            mergeable_into(into)?;
            Ok(Work::Merging { from: symbol(&from)?, into, stage: Box::new(MergeStage::Heads) })
        }),
        PublishBuild::NAME => {
            read::<PublishBuild>(input).map(|request| Work::Deploying { request, stage: DeployStage::Heads })
        }
        ListLinks::NAME => read::<ListLinks>(input).and_then(|ListLinks { branch }| {
            Ok(Work::ListingLinks { branch: symbol(&branch)?, stage: Box::new(ListLinksStage::Heads) })
        }),
        LinkBranch::NAME => read::<LinkBranch>(input).and_then(
            |LinkBranch { branch, local_path, head, source_path, follow, owned_branch }| {
                let branch = symbol(&branch)?;
                if let Some(owned) = owned_branch {
                    owned.check_write(branch)?;
                }
                committable(branch)?;
                let upstream = symbol(&head)?;
                Ok(Work::Linking {
                    branch,
                    local_path,
                    upstream,
                    source_path,
                    follow,
                    stage: Box::new(LinkStage::Heads),
                })
            },
        ),
        SyncLink::NAME => {
            read::<SyncLink>(input).and_then(|SyncLink { branch, local_path, follow_only, owned_branch }| {
                let branch = symbol(&branch)?;
                if let Some(owned) = owned_branch {
                    owned.check_write(branch)?;
                }
                committable(branch)?;
                Ok(Work::SyncingLinks { branch, local_path, follow_only, stage: Box::new(SyncLinksStage::Heads) })
            })
        }
        UnlinkBranch::NAME => {
            read::<UnlinkBranch>(input).and_then(|UnlinkBranch { branch, local_path, owned_branch }| {
                let branch = symbol(&branch)?;
                if let Some(owned) = owned_branch {
                    owned.check_write(branch)?;
                }
                committable(branch)?;
                Ok(Work::Unlinking { branch, local_path, stage: Box::new(UnlinkStage::Heads) })
            })
        }
        DiffBranch::NAME => read::<DiffBranch>(input).and_then(|request| {
            let branch = symbol(&request.branch)?;
            let base = match &request.base {
                Some(name) if !name.as_str().trim().is_empty() => symbol(name)?,
                _ => MAIN_SOURCE.symbol(),
            };
            let scope = DiffScope::of(&request)?;
            Ok(Work::Diffing { branch, base, scope, stage: Box::new(DiffStage::Heads) })
        }),
        other => Err(text!("Bloomery's source has no tool named `{other}`")),
    }
}

#[actor(parent = Anywhere, depends(Journal, Reactors, Library))]
impl SourceTools {
    fn begin(_: SourceToolsConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0, head: Seq::ZERO, stages_cursor: Seq::ZERO, active_stages: None })
    }

    /// Reads the call's input and asks `BranchView` where the heads point, holding the call until it is answered.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input = turn.read(&call.input);
        if call.tool.as_str() == NativeSearchTree::NAME {
            let search_input = match read::<NativeSearchTree>(input) {
                Ok(parsed) => parsed.input,
                Err(native_why) => match from_bytes::<SearchTreeInput>(input, &mut Budget::new(INPUT_BYTES)) {
                    Ok(direct) => direct,
                    Err(_) => return Ok(Reply::Now(Called::Refused(native_why))),
                },
            };
            let call_id = self.next;
            self.next += 1;
            turn.run(&SearchTreeJob { input: search_input }, &Searching { call: call_id })?;
            let (held, later) = turn.hold();
            self.calls.insert(call_id, Pending { held, work: Work::Searching });

            return Ok(Reply::Later(later));
        }
        if call.tool.as_str() == ApplyTreeEdits::NAME {
            let parsed = match read::<ApplyTreeEdits>(input) {
                Ok(parsed) => parsed,
                Err(why) => return Ok(Reply::Now(Called::Refused(why))),
            };
            let call_id = self.next;
            self.next += 1;
            let recorded_at_millis = turn.wall_time().millis();
            turn.run(&ApplyTreeEditsJob { input: parsed, recorded_at_millis }, &ApplyingEdits { call: call_id })?;
            let (held, later) = turn.hold();
            self.calls.insert(call_id, Pending { held, work: Work::Searching });

            return Ok(Reply::Later(later));
        }

        let work = match work_of(call.tool.as_str(), input) {
            Ok(work) => work,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };

        let call = self.next;
        self.next += 1;
        if let Err(why) = ask_view(call, BranchView::NAME, &BranchQuery::All, turn) {
            return Ok(Reply::Now(Called::Refused(why)));
        }
        let (held, later) = turn.hold();
        self.calls.insert(call, Pending { held, work });

        Ok(Reply::Later(later))
    }

    /// What a view answered: the heads every call starts from, or how a deploy's builds stand.
    #[answer]
    fn viewed(
        &mut self,
        (answered, Viewing { call }): (Answered<ViewQueried>, Viewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Pending { held, work }) = self.calls.remove(&call) else {
            return Ok(());
        };
        let work = match work {
            Work::Deploying { request, stage: DeployStage::Builds { commit, main } } => {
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
                        promote: request.promote,
                        main,
                    });
                match plan {
                    Ok(plan) => {
                        let stage = DeployStage::Tracing { plan, cache: Cache::default(), walk: vec![commit] };
                        Work::Deploying { request, stage }
                    }
                    Err(why) => return refuse(held, &deploy_refused(why), turn),
                }
            }
            Work::Deploying { request, stage: DeployStage::Release { commit, main } } => {
                let release = turn.view_answer::<GenesisView>(answered).and_then(|genesis| {
                    genesis.release.ok_or_else(|| text!("no release is set, so there are no modules it shipped"))
                });
                let release = match release {
                    Ok(release) => release,
                    Err(why) => return refuse(held, &deploy_refused(why), turn),
                };
                let reading = Reading { call, wanted: Wanted::Release(release) };
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: release.digest() }, &reading)?;
                let stage = DeployStage::Shipped { commit, main };
                self.calls.insert(call, Pending { held, work: Work::Deploying { request, stage } });
                return Ok(());
            }
            Work::Listing
            | Work::Creating { .. }
            | Work::Committing { .. }
            | Work::Merging { .. }
            | Work::Deploying { .. }
            | Work::Linking { .. }
            | Work::Unlinking { .. }
            | Work::ListingLinks { .. }
            | Work::SyncingLinks { .. }
            | Work::Diffing { .. } => {
                let heads = match turn.view_answer::<BranchView>(answered) {
                    Ok(heads) => heads,
                    Err(why) => return refuse(held, &why, turn),
                };
                match headed(work, &heads, call, turn) {
                    Ok(Headed::Work(work)) => *work,
                    Ok(Headed::Answer(output)) => return answer(held, output, turn),
                    Ok(Headed::Append { batch, output }) => return self.append(call, held, batch, output, turn),
                    Err(why) => return refuse(held, &why, turn),
                }
            }
            other @ (Work::Appending { .. } | Work::Searching) => {
                self.calls.insert(call, Pending { held, work: other });
                return Ok(());
            }
        };

        self.advance(call, Pending { held, work }, turn)
    }

    /// The journal read a commit, a tree, or a module a call asked for.
    #[answer]
    fn read(
        &mut self,
        (answered, Reading { call, wanted }): (Answered<ArtifactRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match wanted {
            Wanted::Commit(_) | Wanted::Tree(_) | Wanted::Blob(_) => self.kept(call, wanted, answered, turn),
            Wanted::Module(index) => self.fetched(call, index, answered, turn),
            Wanted::Release(release) => self.shipped(call, release, answered, turn),
            Wanted::StageSet(reference) => self.stage_set_read(call, reference, answered, turn),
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
        let (held, plan) = match self.calls.remove(&call) {
            Some(Pending { held, work: Work::Deploying { stage: DeployStage::Publishing { plan }, .. } }) => {
                (held, plan)
            }
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        let (publish, kinds) = match deploy::published(answered, turn) {
            Ok(published) => published,
            Err(why) => {
                let why = text!("the library refused the deploy's modules, so nothing went live: {why}");
                return refuse(held, &deploy_refused(why), turn);
            }
        };
        turn.log(
            Level::Info,
            format_args!(
                "deploy published commit={} publish={publish} promoted={}",
                plan.commit.digest(),
                plan.promote
            ),
        );
        if !plan.stage_bundles.is_empty() {
            turn.to(path::<Journal>(()))
                .ask(&ReadEntries { since: self.stages_cursor, limit: 256 }, &ScanningStages { call })?;
            let request = PublishBuild {
                target: DeployTarget::Commit(plan.commit),
                builds: plan.builds.clone(),
                promote: plan.promote,
            };
            let stage = DeployStage::ScanningStages { plan, publish, kinds };
            self.calls.insert(call, Pending { held, work: Work::Deploying { request, stage } });
            return Ok(());
        }

        let recorded = deployed(&plan, publish, kinds, None);
        let (batch, output) = match recorded {
            Ok(recorded) => recorded,
            Err(why) => {
                let why = text!("the modules are live, but the deploy could not be recorded: {why}");
                return refuse(held, &why, turn);
            }
        };

        self.append(call, held, batch, output, turn)
    }

    /// Scans `HeadMoved` entries for [`ACTIVE_STAGES`] after publishing stage modules so the updated [`StageSet`]
    /// preserves every other deployed bundle.
    #[answer]
    fn stages_scanned(
        &mut self,
        (answered, ScanningStages { call }): (Answered<EntriesRead>, ScanningStages),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, request, plan, publish, kinds) = match self.calls.remove(&call) {
            Some(Pending {
                held,
                work: Work::Deploying { request, stage: DeployStage::ScanningStages { plan, publish, kinds } },
            }) => (held, request, plan, publish, kinds),
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return refuse(held, &text!("the modules are live, but `stages/active` could not be scanned"), turn);
        };
        self.head = self.head.max(head);
        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(1 << 20));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            return refuse(held, &text!("the modules are live, but the journal head scan could not be decoded"), turn);
        };
        let empty_schemas = BTreeMap::new();
        for entry in &page {
            if entry.seq > self.stages_cursor {
                self.stages_cursor = entry.seq;
            }
            let _ = entry.dispatch(&empty_schemas).on(|moved: HeadMoved| {
                if moved.symbol == ACTIVE_STAGES.symbol() {
                    if let Some(stage_set_ref) = moved.to.typed::<StageSet>() {
                        self.active_stages = Some(stage_set_ref);
                    }
                }
            });
        }
        if !page.is_empty() && self.stages_cursor < head {
            turn.to(path::<Journal>(()))
                .ask(&ReadEntries { since: self.stages_cursor, limit: 256 }, &ScanningStages { call })?;
            let stage = DeployStage::ScanningStages { plan, publish, kinds };
            self.calls.insert(call, Pending { held, work: Work::Deploying { request, stage } });
            return Ok(());
        }
        if let Some(reference) = self.active_stages {
            let reading = Reading { call, wanted: Wanted::StageSet(reference) };
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: reference.digest() }, &reading)?;
            let stage = DeployStage::ReadingStageSet { plan, publish, kinds, reference };
            self.calls.insert(call, Pending { held, work: Work::Deploying { request, stage } });
            return Ok(());
        }
        self.record_deploy_with_stage_set(call, held, &plan, publish, kinds, StageSet::default(), turn)
    }

    /// What became of an append: answered once committed, made again when another writer moved the log, and refused
    /// otherwise.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending { call }): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, batch, output) = match self.calls.remove(&call) {
            Some(Pending { held, work: Work::Appending { batch, output } }) => (held, batch, output),
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        match answered {
            Answered::Yes(Appended::Committed { head, .. }) => {
                self.head = self.head.max(head);
                answer(held, output, turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => {
                self.head = actual;
                self.send(call, held, batch, output, turn)
            }
            refused => refuse(held, &text!("the journal did not append: {refused:?}"), turn),
        }
    }

    /// Native `Vault` search job completed.
    #[answer]
    fn searched(
        &mut self,
        (answered, Searching { call }): (Answered<SearchTreeDone>, Searching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Pending { held, .. }) = self.calls.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(SearchTreeDone::Found(output)) => match encoded(&output) {
                Ok(bytes) => answer(held, bytes, turn),
                Err(why) => refuse(held, &why, turn),
            },
            Answered::Yes(SearchTreeDone::Failed(why)) => refuse(held, &why, turn),
            Answered::No(why) => refuse(held, &text!("native search_tree job did not finish: {why:?}"), turn),
        }
    }

    /// Native `Vault` tree-edit job completed: answers once all newly staged blobs and Merkle tree nodes are durable.
    #[answer]
    fn edits_applied(
        &mut self,
        (answered, ApplyingEdits { call }): (Answered<ApplyTreeEditsDone>, ApplyingEdits),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Pending { held, .. }) = self.calls.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(ApplyTreeEditsDone::Applied(output)) => match encoded(&output) {
                Ok(bytes) => answer(held, bytes, turn),
                Err(why) => refuse(held, &why, turn),
            },
            Answered::Yes(ApplyTreeEditsDone::Failed(why)) => refuse(held, &why, turn),
            Answered::No(why) => refuse(held, &text!("apply_tree_edits job did not finish: {why:?}"), turn),
        }
    }
}

impl SourceTools {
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
            Wanted::Module(_) | Wanted::Release(_) | Wanted::StageSet(_) => Ok(()),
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
        let (held, request, commit, main) = match self.calls.remove(&call) {
            Some(Pending { held, work: Work::Deploying { request, stage: DeployStage::Shipped { commit, main } } }) => {
                (held, request, commit, main)
            }
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        let release = match turn.artifact::<Release>(reference.digest(), answered) {
            Ok(release) => release,
            Err(why) => return refuse(held, &deploy_refused(text!("the release: {why}")), turn),
        };
        let stage = DeployStage::Sourcing { release, commit, main, cache: Cache::default() };

        self.advance(call, Pending { held, work: Work::Deploying { request, stage } }, turn)
    }

    /// The journal read one of a deploy's modules: once all are read, they are asked of the library as one group.
    fn fetched(
        &mut self,
        call: u64,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, request, mut plan, mut fetched) = match self.calls.remove(&call) {
            Some(Pending {
                held,
                work: Work::Deploying { request, stage: DeployStage::Fetching { plan, fetched } },
            }) => (held, request, plan, fetched),
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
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
        match read_stage_manifest(&module) {
            Ok(manifest) if !manifest.stages.is_empty() => {
                if let Some(&target) = plan.targets.get(slot) {
                    if !target.as_str().is_empty() {
                        plan.stage_bundles.push((target, wasm));
                    }
                }
            }
            Ok(_) | Err(StageManifestError::MissingSection) => {}
            Err(why) => {
                return refuse(
                    held,
                    &deploy_refused(text!("a module's `bloomery.stages` section is invalid: {why}")),
                    turn,
                );
            }
        }
        let Ok(module) = turn.put(module) else {
            return refuse(held, &deploy_refused(text!("the engine had no room to hold a module")), turn);
        };
        fetched.insert(index, module);

        // The modules go to the library together, as one group, so it takes them all or none.
        if fetched.len() == plan.modules.len() {
            let modules = fetched.into_values().collect();
            turn.to(path::<Library>(())).ask(&PublishBytes { modules }, &Publishing { call })?;
            let stage = DeployStage::Publishing { plan };
            self.calls.insert(call, Pending { held, work: Work::Deploying { request, stage } });
        } else {
            let stage = DeployStage::Fetching { plan, fetched };
            self.calls.insert(call, Pending { held, work: Work::Deploying { request, stage } });
        }

        Ok(())
    }

    /// The journal read the current [`StageSet`] artifact at [`ACTIVE_STAGES`]: merges newly deployed stage bundles
    /// and commits the deploy + `stages/active` head move atomically.
    fn stage_set_read(
        &mut self,
        call: u64,
        reference: Ref<StageSet>,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, plan, publish, kinds) = match self.calls.remove(&call) {
            Some(Pending {
                held,
                work:
                    Work::Deploying {
                        stage: DeployStage::ReadingStageSet { plan, publish, kinds, reference: expected },
                        ..
                    },
            }) if expected == reference => (held, plan, publish, kinds),
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };
        let stage_set = match turn.artifact::<StageSet>(reference.digest(), answered) {
            Ok(stage_set) => stage_set,
            Err(why) => {
                return refuse(
                    held,
                    &text!("the modules are live, but `stages/active` could not be read: {why}"),
                    turn,
                );
            }
        };
        self.record_deploy_with_stage_set(call, held, &plan, publish, kinds, stage_set, turn)
    }

    /// Merges `plan.stage_bundles` into `stage_set` and commits the deploy + [`ACTIVE_STAGES`] move in one batch.
    #[allow(clippy::too_many_arguments, reason = "deploy completion merges stage set into atomic batch")]
    fn record_deploy_with_stage_set(
        &mut self,
        call: u64,
        held: Held<Called>,
        plan: &Plan,
        publish: u64,
        kinds: Vec<KindName>,
        mut stage_set: StageSet,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        for &(key, blob_ref) in &plan.stage_bundles {
            stage_set.bundles.insert(key, blob_ref);
        }
        let recorded = deployed(plan, publish, kinds, Some(&stage_set));
        let (batch, output) = match recorded {
            Ok(recorded) => recorded,
            Err(why) => {
                let why = text!("the modules are live, but the deploy could not be recorded: {why}");
                return refuse(held, &why, turn);
            }
        };
        self.append(call, held, batch, output, turn)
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
                Next::Append { batch, output } => return self.append(call, pending.held, batch, output, turn),
            }
        }
    }

    /// Puts `batch` and appends it for the call `call`, answering `output` once committed.
    fn append(
        &mut self,
        call: u64,
        held: Held<Called>,
        batch: Vec<u8>,
        output: Vec<u8>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(batch) = turn.put(batch) else {
            return refuse(held, &text!("the engine had no room to hold the batch"), turn);
        };

        self.send(call, held, batch, output, turn)
    }

    /// Appends `batch` against the head last told, holding `held` until it is.
    fn send(
        &mut self,
        call: u64,
        held: Held<Called>,
        batch: Bytes,
        output: Vec<u8>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(()))
            .ask(&Append { expect_head: self.head, batch: batch.clone() }, &Appending { call })?;
        self.calls.insert(call, Pending { held, work: Work::Appending { batch, output } });

        Ok(())
    }
}

impl Tool for SourceTools {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json_spec::<ListBranches>(),
            ToolSheet::json_spec::<CreateBranch>(),
            ToolSheet::json_spec::<CommitWorkspace>(),
            ToolSheet::json_spec::<MergeBranch>(),
            ToolSheet::json_spec::<PublishBuild>(),
            ToolSheet::json_spec::<ListLinks>(),
            ToolSheet::json_spec::<LinkBranch>(),
            ToolSheet::json_spec::<SyncLink>(),
            ToolSheet::json_spec::<UnlinkBranch>(),
            ToolSheet::json_spec::<DiffBranch>(),
            ToolSheet::json_spec::<NativeSearchTree>(),
            ToolSheet::json_spec::<ApplyTreeEdits>(),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// What a call does once `BranchView` told where the heads point.
enum Headed {
    /// Its work goes on.
    Work(Box<Work>),
    /// It is answered.
    Answer(Vec<u8>),
    /// It appends a batch, and is answered once the batch is committed.
    Append { batch: Vec<u8>, output: Vec<u8> },
}

/// What `work`, a call `BranchView`'s answer starts, does with `heads`.
fn headed(work: Work, heads: &BranchSnapshot, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Headed, Str> {
    match work {
        Work::Listing => Ok(Headed::Answer(encoded(heads)?)),
        Work::Creating { name, from } => {
            if heads.get(name).is_some() {
                return Err(text!("`{name}` exists already: merge into it, or name another branch"));
            }
            let from = head(heads, from)?;
            let branch = BranchHead { head: name, commit: from.commit, tree: from.tree };
            let mut batch = Batch::new();
            batch.event(&Head::<Commit>::new(name).move_to(from.commit).into_event(), Cause::Seed).map_err(unstaged)?;
            Ok(Headed::Append { batch: encoded(&batch)?, output: encoded(&branch)? })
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
            let commit = Commit { tree, parents: vec![parent.commit], message, author: Some(text!("bloomery")) };
            let mut batch = Batch::new();
            let commit = batch.stage(&commit).map_err(unstaged)?;
            batch.event(&Head::<Commit>::new(branch).move_to(commit).into_event(), Cause::Seed).map_err(unstaged)?;
            let output = WorkspaceCommitted { head: branch, commit, tree, changed: true };
            Ok(Headed::Append { batch: encoded(&batch)?, output: encoded(&output)? })
        }
        Work::Merging { from, into, stage } if matches!(*stage, MergeStage::Heads) => {
            let from = head(heads, from)?;
            let into = head(heads, into)?;
            if from.commit == into.commit {
                return Ok(Headed::Answer(encoded(&BranchMerged {
                    into,
                    how: MergeHow::UpToDate,
                    from: from.commit,
                })?));
            }
            let walk = vec![from.commit, into.commit];
            let stage = MergeStage::History { from, into, cache: Cache::default(), walk };
            Ok(Headed::Work(Box::new(Work::Merging { from: from.head, into: into.head, stage: Box::new(stage) })))
        }
        Work::Deploying { request, stage: DeployStage::Heads } => {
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
                    stage: DeployStage::Release { commit, main },
                })));
            }
            let builds = deploy::distinct(&request.builds);
            ask_view(call, BuildView::NAME, &BuildQuery::Builds(builds), turn).map_err(deploy_refused)?;
            Ok(Headed::Work(Box::new(Work::Deploying { request, stage: DeployStage::Builds { commit, main } })))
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
        Work::Merging { stage, .. } => step_merge(stage, call, turn),
        Work::Deploying { request, stage } => step_deploy(stage, request.promote, call, turn),
        Work::Linking { stage, .. } => links::step_link(stage, call, turn),
        Work::Unlinking { stage, .. } => links::step_unlink(stage, call, turn),
        Work::ListingLinks { stage, .. } => links::step_list_links(stage, call, turn),
        Work::SyncingLinks { stage, .. } => links::step_sync_links(stage, call, turn),
        Work::Diffing { scope, stage, .. } => diff::step_diff(stage, scope, call, turn),
        Work::Listing | Work::Creating { .. } | Work::Committing { .. } | Work::Appending { .. } | Work::Searching => {
            Ok(Next::Wait)
        }
    }
}

/// Steps a merge: its histories read a generation at a time, then the trees it merges a level at a time.
fn step_merge(stage: &mut MergeStage, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Next, Fault> {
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
                return Ok(answered(&BranchMerged { into, how: MergeHow::UpToDate, from: from.commit }));
            }
            if or_refuse!(is_ancestor(cache, into.commit, from.commit)) {
                let moved = BranchHead { head: into.head, commit: from.commit, tree: from.tree };
                let mut batch = Batch::new();
                if let Err(error) =
                    batch.event(&Head::<Commit>::new(into.head).move_to(from.commit).into_event(), Cause::Seed)
                {
                    return Ok(Next::Refuse(unstaged(error)));
                }
                let output = BranchMerged { into: moved, how: MergeHow::FastForward, from: from.commit };
                return Ok(appended(&batch, &output));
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

            match or_refuse!(merge_trees(cache, *base, into.tree, from.tree)) {
                TreeMerge::Merged(tree) => Ok(merged(cache, *from, *into, tree)),
                TreeMerge::Conflicted(conflicts) => {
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
            }
        }
    }
}

/// The batch of a merge of `from` into `into` whose merged tree is `tree`: the trees the merge wrote, a merge commit
/// of both, `into`'s first, and `into`'s move to it.
fn merged(cache: &Cache, from: BranchHead, into: BranchHead, tree: Ref<Tree>) -> Next {
    let message = text!("merge `{}` into `{}`", from.head, into.head);
    let commit = Commit { tree, parents: vec![into.commit, from.commit], message, author: Some(text!("bloomery")) };
    let mut batch = Batch::new();
    let staged = cache
        .written()
        .iter()
        .try_for_each(|tree| batch.stage(tree).map(drop))
        .and_then(|()| batch.stage(&commit))
        .and_then(|commit| {
            batch.event(&Head::<Commit>::new(into.head).move_to(commit).into_event(), Cause::Seed).map(|()| commit)
        });
    let commit = match staged {
        Ok(commit) => commit,
        Err(error) => return Next::Refuse(unstaged(error)),
    };
    let output =
        BranchMerged { into: BranchHead { head: into.head, commit, tree }, how: MergeHow::Merged, from: from.commit };

    appended(&batch, &output)
}

/// Steps a deploy: for a rollback naming no build, the release's source commit read first, for the tree it shipped;
/// then the commit read, its tree checked against its builds' or the release's, and with `promote` its history read
/// back to `engine/main`'s commit; then each module asked of the journal.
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

/// The batch a published deploy appends, and what it answers: [`BuildDeployed`], `engine/deployed`'s move to the
/// commit, with `promote` `engine/main`'s, and when any deployed module carries `bloomery.stages`, the updated
/// [`StageSet`] and [`ACTIVE_STAGES`] head move.
fn deployed(
    plan: &Plan,
    publish: u64,
    kinds: Vec<KindName>,
    stage_set: Option<&StageSet>,
) -> Result<(Vec<u8>, Vec<u8>), Str> {
    let record = BuildDeployed {
        commit: plan.commit,
        tree: plan.tree,
        builds: plan.builds.clone(),
        modules: plan.modules.clone(),
        publish,
        kinds: kinds.clone(),
        promoted: plan.promote,
    };
    let mut batch = Batch::new();
    batch.event(&record, Cause::Seed).map_err(unstaged)?;
    batch.event(&DEPLOYED_SOURCE.move_to(plan.commit).into_event(), Cause::Seed).map_err(unstaged)?;
    if plan.promote {
        batch.event(&MAIN_SOURCE.move_to(plan.commit).into_event(), Cause::Seed).map_err(unstaged)?;
    }
    if let Some(stage_set) = stage_set {
        let stages_ref = batch.stage(stage_set).map_err(unstaged)?;
        batch.event(&ACTIVE_STAGES.move_to(stages_ref).into_event(), Cause::Seed).map_err(unstaged)?;
    }
    let output = BuildPublished {
        commit: plan.commit,
        tree: plan.tree,
        builds: plan.builds.clone(),
        modules: plan.modules.clone(),
        publish,
        kinds,
        promoted: plan.promote,
    };

    Ok((encoded(&batch)?, encoded(&output)?))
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
        .ask(&QueryView { view, query }, &Viewing { call })
        .map_err(|fault| text!("the reactors could not be asked: {fault:?}"))?;

    Ok(())
}

/// The head `symbol` names in `heads`, or why it is not set.
fn head(heads: &BranchSnapshot, symbol: Symbol) -> Result<BranchHead, Str> {
    heads.get(symbol).copied().ok_or_else(|| text!("`{symbol}` is not set: `list_branches` lists the heads that are"))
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

/// A call that appends `batch`, answered `output` once committed.
fn appended<T: Plain>(batch: &Batch, output: &T) -> Next {
    match (encoded(batch), encoded(output)) {
        (Ok(batch), Ok(output)) => Next::Append { batch, output },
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

/// Decodes `bytes` as the input of the tool `T`, or a refusal naming it.
fn read<T: ToolSpec<Input = T> + Plain>(bytes: &[u8]) -> Result<T, Str> {
    from_bytes::<T>(bytes, &mut Budget::new(INPUT_BYTES)).map_err(|fault| text!("the input of `{}`: {fault}", T::NAME))
}
