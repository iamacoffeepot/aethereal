//! Guest-addressable marker, protocol, and actor interface for [`GitBridge`] (ADR-0006, ADR-0059, ADR-0068).
//!
//! Under `mail` without `host`, UI guests such as `Desk` address `path::<GitBridge>(())` directly with [`GitAction`],
//! [`SubscribeGitActivity`], and [`UnsubscribeGitActivity`] without linking host HTTP, TLS, Secrets, or substrate
//! dependencies. Under `host`, [`GitBridge`] runs as a top-level root, queries `GitView` (`bloomery.git`) on demand
//! via `Reactors`, drives `GitRemote`, offers its five tools to `Tools`, and pushes live [`GitActivitySnapshot`]
//! updates directly to subscribers.

#[cfg(feature = "host")]
mod host;
#[cfg(feature = "host")]
mod sync;

use crate::types::{
    GitAction, GitActivitySnapshot, GitHeadActivity, GitHeadTip, GitRemoteConfig, HeadNames, SubscribeGitActivity,
    SyncedNames, UnsubscribeGitActivity,
};
use aethereal_actor::{Held, Speaks, Subscribers, Top, actor};
use aethereal_bloomery_journal::{Ref, Seq, Symbol};
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::{Commit, MergeStep, Tree, TreeCache};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_tools::{Called, Withdraw};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

#[cfg(feature = "host")]
use aethereal_actor::{Answered, Beginning, Ended, Ending, Fault, Reply, Turn};
#[cfg(feature = "host")]
use aethereal_bloomery_journal::{Appended, ArtifactRead, HeadIs, Journal};
#[cfg(feature = "host")]
use aethereal_bloomery_reactor::{Reactors, ReactorsSnapshot, ViewQueried};
#[cfg(feature = "host")]
use aethereal_bloomery_tree::git::remote::{FetchedGit, GitRemote, PushedGit};
#[cfg(feature = "host")]
use aethereal_tools::{Call, Offered, Tools};

/// Maximum times one Journal append is retried when overtaken by another writer (`HeadMoved`).
pub const MOST_APPENDS: u8 = 16;

/// Configuration for [`GitBridge`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.config")]
pub struct GitBridgeConfig;

/// Counts how often an append was overtaken by another writer moving the Journal head.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.overtaken")]
pub struct Overtaken(u8);

impl Overtaken {
    /// Counts one more append refused because the Journal head moved first.
    ///
    /// # Errors
    ///
    /// Returns a descriptive reason once [`MOST_APPENDS`] consecutive appends have been overtaken.
    pub fn again(&mut self) -> Result<(), Str> {
        self.0 = self.0.saturating_add(1);
        if self.0 >= MOST_APPENDS {
            return Err(text!(
                "other writers moved the log on under each of its {MOST_APPENDS} appends, so it was given up: ask again"
            ));
        }
        Ok(())
    }
}

/// Ask context for `Tools::Offer` during [`GitBridge`] startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.offering_tools")]
pub struct OfferingTools;

/// Ask context for `Journal::GetHead` before reading `GitView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.getting_head")]
pub struct GettingHead {
    pub call: u64,
}

/// Ask context for `Reactors::InspectReactors` while waiting for `bloomery.git` to reach `target_seq`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.inspecting_reactors")]
pub struct InspectingReactors {
    pub call: u64,
    pub target_seq: Seq,
    pub attempts: u32,
}

/// Mode of an in-flight `Reactors::QueryView` request to `bloomery.git`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.query_mode")]
pub enum QueryMode {
    /// Parked while `Reactors` is in initial startup replay (`Folding`) so the bridge does not spin.
    AwaitReplay { target_seq: Seq },
    /// Normal linearizable query issued after `bloomery.git` reached `seq`.
    AtSeq { seq: Seq },
}

/// Ask context for `Reactors::QueryView` calls against `bloomery.git`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.querying_view")]
pub struct QueryingView {
    pub call: u64,
    pub mode: QueryMode,
}

/// Which artifact a pull or push ancestry/merge step asked `Journal` for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.wanted_artifact")]
pub enum WantedArtifact {
    Commit(Ref<Commit>),
    Tree(Ref<Tree>),
}

/// Ask context for `Journal::ReadArtifact` calls during pull/push walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.reading_artifact")]
pub struct ReadingArtifact {
    pub call: u64,
    pub wanted: WantedArtifact,
}

/// Ask context for `GitRemote::FetchGit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.fetching")]
pub struct FetchingRemote {
    pub call: u64,
}

/// Ask context for `GitRemote::PushGit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.pushing")]
pub struct PushingRemote {
    pub call: u64,
}

/// Ask context for `Journal::Append`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.appending")]
pub struct AppendingBatch {
    pub call: u64,
}

/// What a fetch brought: the remote's commit, the name its ref had for it, and the names of the commits it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.fetched_commit")]
pub struct Fetched {
    pub commit: Ref<Commit>,
    pub oid: GitOid,
    pub names: SyncedNames,
}

/// A pull whose remote commit is fetched: what its walk starts from, and restarts from if the head moves under it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.fetched")]
pub struct FetchedPull {
    pub head: Symbol,
    pub config: GitRemoteConfig,
    pub fast_forward_only: bool,
    pub fetched: Fetched,
    pub overtaken: Overtaken,
}

/// What a batch to append holds, and therefore when it may land on retry.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.landing")]
pub enum Landing {
    /// Records alone (`GitRemoteConfigured`, `GitRemoteRemoved`, push `GitSynced`), which hold wherever any head points.
    Records { overtaken: Overtaken },
    /// A pull head move computed when `head` pointed at `from`: lands only while the head is still there.
    Move { from: GitHeadTip, pull: Box<FetchedPull> },
}

/// Progress of a pull operation after `GitRemote::FetchGit` returns the fetched commit.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.pull_stage")]
pub enum PullStage {
    /// Walking commit ancestry between local and remote commits to classify fast-forward vs. merge.
    WalkingHistory {
        local: Ref<Commit>,
        fetched: Fetched,
        /// Each commit its name is known to name: the one just fetched, and one pushed as it, if any.
        named: Vec<Ref<Commit>>,
        frontier: Vec<Ref<Commit>>,
        cache: TreeCache,
        at_seq: Seq,
    },
    /// Loading trees level-by-level for a three-way merge between `base`, `local`, and `remote`.
    MergingTrees {
        local: Ref<Commit>,
        fetched: Fetched,
        base_tree: Ref<Tree>,
        local_tree: Ref<Tree>,
        remote_tree: Ref<Tree>,
        steps: Vec<MergeStep>,
        cache: TreeCache,
        at_seq: Seq,
    },
}

/// Commit ancestry walk state held while checking whether a push tip descends from the remote's last synced OID.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.push_ancestry")]
pub struct PushAncestry {
    pub tip: Ref<Commit>,
    pub named: Vec<Ref<Commit>>,
    pub last_synced_oid: GitOid,
    pub frontier: Vec<Ref<Commit>>,
    pub cache: TreeCache,
    pub names: HeadNames,
    pub at_seq: Seq,
}

/// Progress of a push operation before and during `GitRemote::PushGit`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.push_stage")]
pub enum PushStage {
    /// Walking commit ancestry from `tip` to find the commit the remote's ref named at the last sync.
    CheckingAncestry(Box<PushAncestry>),
    /// Waiting for `GitRemote::PushGit` to complete.
    Pushing { tip: Ref<Commit>, at_seq: Seq },
}

/// Operation requested by a tool caller or direct [`GitAction`] message.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.order")]
pub enum OpOrder {
    Configure(GitRemoteConfig),
    Remove { head: Symbol },
    Status { head: Symbol },
    Pull { head: Symbol, fast_forward_only: bool },
    Push { head: Symbol, force: bool },
}

/// Why an operation is waiting for a linearizable `GitView` snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.view_purpose")]
pub enum ViewPurpose {
    /// Starting an operation from fresh durable state.
    Start(Box<OpOrder>),
    /// Starting a pull history walk right after `FetchGit` updated `git/remote/<head>`.
    StartPullWalk(Box<FetchedPull>),
    /// Re-checking whether `head` moved after `Appended::HeadMoved` during a pull move.
    RelandPull { batch: Vec<u8>, output: Vec<u8>, from: GitHeadTip, pull: Box<FetchedPull> },
}

/// In-flight state of one Git remote operation.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.op_work")]
pub enum OpWork {
    AwaitingView { head: Symbol, purpose: ViewPurpose },
    Fetching { head: Symbol, config: Box<GitRemoteConfig>, fast_forward_only: bool },
    Pull { pull: Box<FetchedPull>, stage: PullStage },
    Push { head: Symbol, config: Box<GitRemoteConfig>, force: bool, recorded_at_millis: u64, stage: PushStage },
    Appending { head: Symbol, batch: Vec<u8>, output: Vec<u8>, landing: Landing },
}

/// Who initiated an in-flight operation: a `Tools` caller or a direct UI `GitAction` sender.
#[derive(Bound)]
enum OpCaller {
    Tool(Held<Called>),
    Direct,
}

/// One in-flight Git remote operation tracked by [`GitBridge`].
#[derive(Bound)]
struct PendingOp {
    caller: OpCaller,
    work: OpWork,
}

/// Root actor serving Bloomery's Git Smart HTTP remote configuration, direct UI actions/activity stream, and engine
/// tools (`configure_git_remote`, `remove_git_remote`, `git_remote_status`, `pull_git_remote`, `push_git_remote`) at
/// `path::<GitBridge>(())` (ADR-0068).
///
/// Holds no durable shadow copy of remotes, heads, or commit names: every operation reads durable state on demand from
/// `GitView` (`bloomery.git`) through `Reactors`, keeping only ephemeral in-flight sync phase and transient error state.
#[derive(Bound)]
#[kind(name = "bloomery.git_bridge")]
pub struct GitBridge {
    activity: BTreeMap<Symbol, GitHeadActivity>,
    subscribers: Subscribers<(GitActivitySnapshot,)>,
    offered: Vec<Withdraw>,
    active: BTreeMap<u64, PendingOp>,
    next_call: u64,
}

#[actor(parent = Top, depends(Journal, Reactors, GitRemote, Tools), run(with = "host"))]
impl GitBridge {
    fn begin(config: GitBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        host::handle_begin(config, turn)
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        host::handle_end(self, turn)
    }

    #[tell]
    fn git_action(&mut self, action: GitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        host::handle_git_action(self, action, turn)
    }

    #[tell]
    fn subscribe_activity(
        &mut self,
        _: SubscribeGitActivity,
        turn: &mut Turn<'_, Self, Speaks<(GitActivitySnapshot,)>>,
    ) -> Result<(), Fault> {
        host::handle_subscribe_activity(self, turn)
    }

    #[tell]
    fn unsubscribe_activity(&mut self, _: UnsubscribeGitActivity, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        host::handle_unsubscribe_activity(self, turn);
        Ok(())
    }

    #[ended]
    fn subscriber_ended(&mut self, ended: Ended) {
        host::handle_subscriber_ended(self, &ended);
    }

    #[cfg(feature = "host")]
    #[request]
    fn tool_call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.dispatch_tool_reply(&call, turn)
    }

    #[answer]
    fn tools_offered(
        &mut self,
        answered: (Answered<Offered>, OfferingTools),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_tools_offered(self, answered, turn)
    }

    #[answer]
    fn head_is(&mut self, answered: (Answered<HeadIs>, GettingHead), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        host::handle_head_is(self, answered, turn)
    }

    #[answer]
    fn reactors_inspected(
        &mut self,
        answered: (Answered<ReactorsSnapshot>, InspectingReactors),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_reactors_inspected(self, answered, turn)
    }

    #[answer]
    fn view_queried(
        &mut self,
        answered: (Answered<ViewQueried>, QueryingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_view_queried(self, answered, turn)
    }

    #[answer]
    fn fetched(
        &mut self,
        answered: (Answered<FetchedGit>, FetchingRemote),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_fetched(self, answered, turn)
    }

    #[answer]
    fn pushed(
        &mut self,
        answered: (Answered<PushedGit>, PushingRemote),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_pushed(self, answered, turn)
    }

    #[answer]
    fn artifact_read(
        &mut self,
        answered: (Answered<ArtifactRead>, ReadingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_artifact_read(self, answered, turn)
    }

    #[answer]
    fn appended(
        &mut self,
        answered: (Answered<Appended>, AppendingBatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_appended(self, answered, turn)
    }
}

#[cfg(test)]
mod kind_tests {
    use super::{GitBridge, GitBridgeConfig};
    use aethereal_data::KindId;

    #[test]
    fn the_git_bridge_kind_is_the_same_with_and_without_host() {
        // Catches a field of `GitBridge` or `GitBridgeConfig` gated on a feature: a guest built with `mail` alone
        // that lists `GitBridge` in its `depends` would name a kind its host has none of.
        assert_eq!(u64::from_le_bytes(KindId::of::<GitBridge>().plain_bytes()), 0x9f03_a219_4e00_2b1e);
        assert_eq!(u64::from_le_bytes(KindId::of::<GitBridgeConfig>().plain_bytes()), 0x717c_bc33_48b9_4d24);
    }
}
