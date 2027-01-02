//! Durable Journal events, `GitView` query/answer types, live `GitBridge` activity mail, and tool I/O specs for
//! Bloomery's per-head Git Smart HTTP remotes (ADR-0068).

use crate::validate::HEADS_REF_PREFIX;
use aethereal_bloomery_journal::{Ref, Symbol};
use aethereal_bloomery_reactor::ViewName;
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
use aethereal_bloomery_tree::git::{GitNames, GitOid, NamedCommit};
use aethereal_data::{Migrate, Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::boxed::Box;
use alloc::vec::Vec;

/// View name registered in Bloomery's genesis view bundle (`bloomery.git`).
pub const GIT_VIEW_NAME: ViewName = ViewName::new("bloomery.git");

/// Per-head Git Smart HTTP remote configuration persisted in the Journal (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_config")]
pub struct GitRemoteConfig {
    /// Bloomery Journal head synced with this remote (for example `project/ichor` or `engine/main`).
    pub head: Symbol,
    /// Validated `http://` or `https://` Git Smart HTTP remote URL without embedded credentials.
    pub url: Str,
    /// Normalized remote branch reference (for example `refs/heads/main`).
    pub remote_branch: Str,
    /// Optional `aethereal-secrets` vault key name used with `SecretAuth` over TLS; never raw secret bytes.
    pub secret_name: Option<Str>,
    /// Explicit Git author and committer display name applied on push.
    pub author_name: Str,
    /// Explicit Git author and committer email address applied on push.
    pub author_email: Str,
    /// How cross-branch `Node::Link` entries are exported when pushing to Git.
    pub link_policy: GitLinkPolicy,
}

/// Direction of a completed Git remote synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.sync_direction")]
pub enum GitSyncDirection {
    /// Fetched from the remote and updated or merged into the Bloomery head.
    Pull,
    /// Exported Bloomery commits and updated the remote ref.
    Push,
}

/// Durable Journal event recording a configured or updated per-head Git remote.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.git.remote_configured")]
pub struct GitRemoteConfigured {
    pub config: GitRemoteConfig,
}

/// Durable Journal event recording removal of a per-head Git remote binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.git.remote_removed")]
pub struct GitRemoteRemoved {
    pub head: Symbol,
}

/// The Git names a completed sync gave, or took, beside the one it ended at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.synced_names")]
pub enum SyncedNames {
    /// The event was written before they were kept. A pull that found nothing new, or merged, then told the head's own
    /// commit as the one the remote's ref names, which it is not.
    #[default]
    Untold,
    /// None that earlier syncs of the head had not told.
    Known,
    /// Each commit read or sent, and its Git name.
    New(Ref<GitNames>),
}

/// Durable Journal event recording a completed Git pull or push synchronization outcome: `remote_oid`, which the
/// remote's ref names, is the Git commit `bloomery_commit` was read from or written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.git.synced")]
pub struct GitSynced {
    pub direction: GitSyncDirection,
    pub head: Symbol,
    pub remote_oid: GitOid,
    pub bloomery_commit: Ref<Commit>,
    pub updated: bool,
    /// The Git names of the commits it read or sent, which a later sync of the head goes by.
    #[migrate(default)]
    pub names: SyncedNames,
}

/// Where a tracked Merkle head points in the journal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.head_tip")]
pub enum GitHeadTip {
    /// No commit has been recorded on this head yet.
    #[default]
    Unset,
    /// The head points at this commit.
    At(Ref<Commit>),
}

impl GitHeadTip {
    /// Converts a lookup result into a typed [`GitHeadTip`].
    #[must_use]
    pub const fn from_commit(commit: Option<Ref<Commit>>) -> Self {
        match commit {
            Some(commit) => Self::At(commit),
            None => Self::Unset,
        }
    }

    /// Pure lookup returning the commit reference when set.
    #[must_use]
    pub const fn commit(self) -> Option<Ref<Commit>> {
        match self {
            Self::Unset => None,
            Self::At(commit) => Some(commit),
        }
    }
}

/// Durable last-sync state for one configured Git remote folded by `GitView`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.sync_state")]
pub enum GitSyncState {
    /// Configured, not yet synced against the current `(url, remote_branch)` target.
    #[default]
    NeverSynced,
    /// At least one pull or push completed against the current target.
    Synced { direction: GitSyncDirection, remote_oid: GitOid, bloomery_commit: GitHeadTip, updated: bool },
}

/// Durable per-head Git remote configuration and last sync summary folded by `GitView`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_record")]
pub struct GitRemoteRecord {
    pub config: GitRemoteConfig,
    pub sync: GitSyncState,
}

impl GitRemoteRecord {
    /// Creates a durable record from a validated [`GitRemoteConfig`].
    #[must_use]
    pub const fn from_config(config: GitRemoteConfig) -> Self {
        Self { config, sync: GitSyncState::NeverSynced }
    }

    /// Updates config fields while keeping prior sync history if the remote URL and branch remain unchanged.
    pub fn apply_config(&mut self, config: GitRemoteConfig) {
        let same_target = self.config.url == config.url && self.config.remote_branch == config.remote_branch;
        self.config = config;
        if !same_target {
            self.sync = GitSyncState::NeverSynced;
        }
    }

    /// Records a completed sync event, which left `held` named by its remote's commit.
    pub const fn apply_synced(&mut self, synced: &GitSynced, held: GitHeadTip) {
        self.sync = GitSyncState::Synced {
            direction: synced.direction,
            remote_oid: synced.remote_oid,
            bloomery_commit: held,
            updated: synced.updated,
        };
    }
}

/// Which of the commits the remote held at the last sync are named.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.name_reach")]
pub enum NameReach {
    /// Every commit the remote held is named, so an unnamed commit is not there.
    #[default]
    Whole,
    /// Only sync tips were recorded (legacy `Untold` event or unreadable `GitNames` artifact).
    Tips,
}

/// Known Bloomery-commit <-> Git-OID mappings for one head, in sync order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.head_names")]
pub struct HeadNames {
    pub commits: Vec<NamedCommit>,
    pub reach: NameReach,
}

impl HeadNames {
    /// Each commit and its Git name, in the order they were told.
    pub fn iter(&self) -> impl Iterator<Item = NamedCommit> + '_ {
        self.commits.iter().copied()
    }

    /// Each commit `oid` names.
    pub fn named(&self, oid: GitOid) -> impl Iterator<Item = Ref<Commit>> + '_ {
        self.iter().filter(move |named| named.oid == oid).map(|named| named.commit)
    }

    /// Whether a commit the remote held at the last sync may not be named.
    #[must_use]
    pub const fn may_miss(&self) -> bool {
        matches!(self.reach, NameReach::Tips)
    }
}

/// Whether a queried head has a configured Git remote binding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_binding")]
pub enum GitRemoteBinding {
    #[default]
    Unconfigured,
    Configured(Box<GitRemoteRecord>),
}

impl GitRemoteBinding {
    /// Pure lookup borrowing the configured remote record, if present.
    #[must_use]
    pub fn record(&self) -> Option<&GitRemoteRecord> {
        match self {
            Self::Unconfigured => None,
            Self::Configured(record) => Some(record.as_ref()),
        }
    }
}

/// Full durable state for one head answered by `GitView` (`GitQuery::Head`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.head_state")]
pub struct GitHeadState {
    pub head: Symbol,
    pub remote: GitRemoteBinding,
    pub tip: GitHeadTip,
    pub names: HeadNames,
}

/// Query asked of `GitView` (`bloomery.git`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.query")]
pub enum GitQuery {
    /// All configured Git remotes across all heads, sorted by head symbol.
    All,
    /// Full durable remote config, sync state, head tip, and commit names for one head.
    Head(Symbol),
}

/// Answer returned by `GitView` (`bloomery.git`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.answer")]
pub enum GitAnswer {
    /// Response to [`GitQuery::All`].
    All { remotes: Vec<GitRemoteRecord> },
    /// Response to [`GitQuery::Head`].
    Head(Box<GitHeadState>),
}

/// Live in-flight synchronization phase for one Git remote head on `GitBridge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.phase")]
pub enum GitPhase {
    #[default]
    Idle,
    Pulling,
    Pushing,
}

/// Ephemeral last-error state for one Git remote head on `GitBridge`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.error_state")]
pub enum GitErrorState {
    #[default]
    None,
    Failed(Str),
}

impl GitErrorState {
    /// Pure lookup returning the failure text when failed.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Failed(detail) if detail.is_empty() => None,
            Self::Failed(detail) => Some(detail.as_str()),
        }
    }

    /// Failure message text, or empty string when healthy.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.message().unwrap_or("")
    }
}

/// Ephemeral in-flight sync activity and transient error for one head.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.head_activity")]
pub struct GitHeadActivity {
    pub head: Symbol,
    pub phase: GitPhase,
    pub error: GitErrorState,
}

impl GitHeadActivity {
    /// Whether this head has neither an in-flight sync nor an active transient error.
    #[must_use]
    pub fn is_quiet(&self) -> bool {
        matches!(self.phase, GitPhase::Idle) && self.error.message().is_none()
    }
}

/// Snapshot of non-idle or errored heads pushed directly from `GitBridge` to subscribed UIs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.activity_snapshot")]
pub struct GitActivitySnapshot {
    pub heads: Vec<GitHeadActivity>,
}

impl GitActivitySnapshot {
    /// Pure lookup finding ephemeral activity for `head`.
    #[must_use]
    pub fn get(&self, head: Symbol) -> Option<&GitHeadActivity> {
        self.heads.iter().find(|entry| entry.head == head)
    }
}

/// Subscribe directly to `GitBridge` for live [`GitActivitySnapshot`] updates (cleaned up automatically on `Ended`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.subscribe_activity")]
pub struct SubscribeGitActivity;

/// Unsubscribe from `GitBridge` live [`GitActivitySnapshot`] updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.unsubscribe_activity")]
pub struct UnsubscribeGitActivity;

/// User-initiated Git remote command sent directly from Desk (or any UI) to `GitBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.action")]
pub enum GitAction {
    Configure(GitRemoteConfig),
    Remove { head: Symbol },
    Pull { head: Symbol, fast_forward_only: bool },
    Push { head: Symbol, force: bool },
}

/// Whether a Git remote uses a named `aethereal-secrets` vault key (never raw secret bytes).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.secret_binding")]
pub enum GitSecretBinding {
    #[default]
    Unauthenticated,
    Secret(Str),
}

impl GitSecretBinding {
    /// Constructs a binding from a validated optional secret key name.
    #[must_use]
    pub fn from_name(secret_name: Option<Str>) -> Self {
        match secret_name {
            Some(name) if !name.is_empty() => Self::Secret(name),
            _ => Self::Unauthenticated,
        }
    }

    /// Whether authentication is configured.
    #[must_use]
    pub const fn is_present(&self) -> bool {
        matches!(self, Self::Secret(_))
    }

    /// Pure lookup returning the vault key name when configured.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Unauthenticated => None,
            Self::Secret(name) => Some(name.as_str()),
        }
    }
}

/// Combined durable remote metadata + ephemeral live activity projected to Desk and tool callers.
///
/// Carries only secret binding name (never raw secret bytes).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_summary")]
pub struct GitRemoteSummary {
    pub head: Symbol,
    pub url: Str,
    pub remote_branch: Str,
    pub secret: GitSecretBinding,
    pub author_name: Str,
    pub author_email: Str,
    pub link_policy: GitLinkPolicy,
    pub phase: GitPhase,
    pub sync: GitSyncState,
    pub error: GitErrorState,
}

impl GitRemoteSummary {
    /// Builds an idle summary from a validated [`GitRemoteConfig`].
    #[must_use]
    pub fn from_config(config: &GitRemoteConfig) -> Self {
        Self::from_parts(config, GitSyncState::NeverSynced, None)
    }

    /// Projects a durable [`GitRemoteRecord`] merged with optional live [`GitHeadActivity`].
    #[must_use]
    pub fn from_record(record: &GitRemoteRecord, activity: Option<&GitHeadActivity>) -> Self {
        Self::from_parts(&record.config, record.sync, activity)
    }

    fn from_parts(config: &GitRemoteConfig, sync: GitSyncState, activity: Option<&GitHeadActivity>) -> Self {
        let (phase, error) = match activity {
            Some(live) => (live.phase, live.error.clone()),
            None => (GitPhase::Idle, GitErrorState::None),
        };
        Self {
            head: config.head,
            url: config.url.clone(),
            remote_branch: config.remote_branch.clone(),
            secret: GitSecretBinding::from_name(config.secret_name.clone()),
            author_name: config.author_name.clone(),
            author_email: config.author_email.clone(),
            link_policy: config.link_policy,
            phase,
            sync,
            error,
        }
    }

    /// Short branch display name without the leading `refs/heads/` prefix.
    #[must_use]
    pub fn short_branch(&self) -> &str {
        self.remote_branch.as_str().strip_prefix(HEADS_REF_PREFIX).unwrap_or(self.remote_branch.as_str())
    }

    /// Compact host and repository path without the URL scheme prefix.
    #[must_use]
    pub fn display_remote(&self) -> &str {
        self.url
            .as_str()
            .strip_prefix("https://")
            .or_else(|| self.url.as_str().strip_prefix("http://"))
            .unwrap_or(self.url.as_str())
    }

    /// Whether a pull or push is currently running for this remote.
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        !matches!(self.phase, GitPhase::Idle)
    }

    /// Whether a secret key name is configured.
    #[must_use]
    pub const fn has_secret(&self) -> bool {
        self.secret.is_present()
    }

    /// Pure lookup returning the configured secret key name.
    #[must_use]
    pub fn secret_name(&self) -> Option<&str> {
        self.secret.name()
    }

    /// Pure lookup returning the last completed sync direction.
    #[must_use]
    pub const fn last_direction(&self) -> Option<GitSyncDirection> {
        match self.sync {
            GitSyncState::NeverSynced => None,
            GitSyncState::Synced { direction, .. } => Some(direction),
        }
    }

    /// Pure lookup returning the last synced remote Git OID.
    #[must_use]
    pub const fn last_remote_oid(&self) -> Option<GitOid> {
        match self.sync {
            GitSyncState::NeverSynced => None,
            GitSyncState::Synced { remote_oid, .. } => Some(remote_oid),
        }
    }

    /// Pure lookup returning the last synced Bloomery commit ref.
    #[must_use]
    pub const fn last_bloomery_commit(&self) -> Option<Ref<Commit>> {
        match self.sync {
            GitSyncState::NeverSynced => None,
            GitSyncState::Synced { bloomery_commit, .. } => bloomery_commit.commit(),
        }
    }

    /// Whether the last completed sync updated the target ref or head.
    #[must_use]
    pub const fn last_updated(&self) -> bool {
        match self.sync {
            GitSyncState::NeverSynced => false,
            GitSyncState::Synced { updated, .. } => updated,
        }
    }

    /// Transient sync error text, or empty string when healthy.
    #[must_use]
    pub fn last_error(&self) -> &str {
        self.error.as_str()
    }
}

/// Configured vs. unconfigured remote status returned by `git_remote_status` and `configure_git_remote`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_status_entry")]
pub enum GitRemoteStatusEntry {
    #[default]
    Unconfigured,
    Configured(Box<GitRemoteSummary>),
}

impl GitRemoteStatusEntry {
    /// Pure lookup returning the summary when configured.
    #[must_use]
    pub fn summary(&self) -> Option<&GitRemoteSummary> {
        match self {
            Self::Unconfigured => None,
            Self::Configured(summary) => Some(summary.as_ref()),
        }
    }
}

/// Input of `configure_git_remote`: binds a Bloomery Journal head to a Smart HTTP Git remote.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.git.configure_remote")]
#[tool(
    output = GitRemoteStatusOutcome,
    doc = "Configures a Smart HTTP Git remote for a Bloomery head (`project/*`, `branch/*`, or `engine/main`), \
           validating the URL (refusing embedded credentials), branch ref, explicit author attribution, optional \
           `aethereal-secrets` key name, and link policy.",
)]
pub struct ConfigureGitRemote {
    pub head: Str,
    pub url: Str,
    pub remote_branch: Str,
    pub secret_name: Option<Str>,
    pub author_name: Str,
    pub author_email: Str,
    pub link_policy: GitLinkPolicy,
}

/// Input of `remove_git_remote`: removes the Git remote binding for a Bloomery head.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.git.remove_remote")]
#[tool(
    output = GitRemoteRemovedOutcome,
    doc = "Removes the configured Smart HTTP Git remote binding for a Bloomery head.",
)]
pub struct RemoveGitRemote {
    pub head: Str,
}

/// Output of `remove_git_remote`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_removed_outcome")]
pub struct GitRemoteRemovedOutcome {
    pub head: Symbol,
    pub removed: bool,
}

/// Input of `git_remote_status`: queries configured remote metadata and last sync status for a head.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.git.remote_status")]
#[tool(
    output = GitRemoteStatusOutcome,
    doc = "Returns the configured Git remote metadata, secret presence (never secret bytes), link policy, and last \
           synced Bloomery commit and Git OID for a Bloomery head.",
)]
pub struct GitRemoteStatus {
    pub head: Str,
}

/// Output of `configure_git_remote` and `git_remote_status`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_status_outcome")]
pub struct GitRemoteStatusOutcome {
    pub head: Symbol,
    pub status: GitRemoteStatusEntry,
}

impl GitRemoteStatusOutcome {
    /// Pure lookup returning the remote summary when configured.
    #[must_use]
    pub fn remote(&self) -> Option<&GitRemoteSummary> {
        self.status.summary()
    }
}

/// Input of `pull_git_remote`: fetches from the configured Git remote and updates or merges into `head`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.git.pull_remote")]
#[tool(
    output = GitPullOutcome,
    doc = "Fetches commits from the configured Smart HTTP Git remote into the Journal and updates the Bloomery head by \
           fast-forward or clean three-way merge (refusing on conflict).",
)]
pub struct PullGitRemote {
    pub head: Str,
    pub fast_forward_only: bool,
}

/// Output of `pull_git_remote`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.pull_outcome")]
pub struct GitPullOutcome {
    pub head: Symbol,
    pub remote_oid: GitOid,
    pub bloomery_commit: Ref<Commit>,
    pub updated: bool,
    pub merged: bool,
}

/// Input of `push_git_remote`: exports Bloomery commits from `head` and pushes them to the configured remote.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.git.push_remote")]
#[tool(
    output = GitPushOutcome,
    doc = "Exports commits from a Bloomery head using its configured GitLinkPolicy and explicit author identity, \
           pushing them over Smart HTTP without shelling out to git.",
)]
pub struct PushGitRemote {
    pub head: Str,
    pub force: bool,
}

/// Output of `push_git_remote`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.push_outcome")]
pub struct GitPushOutcome {
    pub head: Symbol,
    pub old_oid: GitOid,
    pub new_oid: GitOid,
    pub bloomery_commit: Ref<Commit>,
    pub updated: bool,
}
