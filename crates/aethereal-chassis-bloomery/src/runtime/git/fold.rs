//! Pure Journal folding, head policy checks, and Smart HTTP `RemoteTarget` construction for [`GitBridge`](super::GitBridge).

use aethereal_bloomery_journal::{DispatchOutcome, Entry, HeadMoved, Ref, Symbol};
use aethereal_bloomery_stage::{
    GitRemoteConfig, GitRemoteConfigured, GitRemoteRemoved, GitSyncDirection, GitSynced, StageGitPhase,
    StageGitRemoteStatus, parse_remote_url, validate_remote_config,
};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_tree::git::remote::RemoteTarget;
use aethereal_bloomery_tree::git::{GitOid, NamedCommit};
use aethereal_bloomery_views::{BRANCH_PREFIX, DEPLOYED_SOURCE, MAIN_SOURCE, PROJECT_PREFIX, UPSTREAM_SOURCE};
use aethereal_data::{KindId, Plain, SchemaNodes, Str, text};
use aethereal_http::{HostName, Peer, SecretAuth};
use aethereal_secrets::SecretName;
use std::collections::BTreeMap;

/// Durable per-head Git remote state folded from the Journal alongside live activity status.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.record")]
pub struct GitRemoteRecord {
    pub config: GitRemoteConfig,
    pub phase: StageGitPhase,
    pub last_direction: Option<GitSyncDirection>,
    pub last_remote_oid: Option<GitOid>,
    pub last_bloomery_commit: Option<Ref<Commit>>,
    pub last_updated: bool,
    pub last_error: Str,
    /// The Git name of each commit synced, in the order they were: a commit pulled is named by the one it was read from,
    /// and one pushed by the one it was written as. One Git commit may name two, as one pushed is read back as another.
    pub names: Vec<NamedCommit>,
}

impl GitRemoteRecord {
    /// Creates an idle record from a validated [`GitRemoteConfig`].
    #[must_use]
    pub fn from_config(config: GitRemoteConfig) -> Self {
        Self {
            config,
            phase: StageGitPhase::Idle,
            last_direction: None,
            last_remote_oid: None,
            last_bloomery_commit: None,
            last_updated: false,
            last_error: Str::empty(),
            names: Vec::new(),
        }
    }

    /// Projects this record to Desk's [`StageGitRemoteStatus`] without exposing any raw secret material.
    #[must_use]
    pub fn to_status(&self) -> StageGitRemoteStatus {
        StageGitRemoteStatus {
            head: self.config.head,
            url: self.config.url.clone(),
            remote_branch: self.config.remote_branch.clone(),
            has_secret: self.config.secret_name.is_some(),
            secret_name: self.config.secret_name.clone(),
            author_name: self.config.author_name.clone(),
            author_email: self.config.author_email.clone(),
            link_policy: self.config.link_policy,
            phase: self.phase,
            last_direction: self.last_direction,
            last_remote_oid: self.last_remote_oid,
            last_bloomery_commit: self.last_bloomery_commit,
            last_updated: self.last_updated,
            last_error: self.last_error.clone(),
        }
    }

    /// Updates config fields while keeping prior sync history if the remote URL and branch remain unchanged.
    pub fn apply_config(&mut self, config: GitRemoteConfig) {
        let same_target = self.config.url == config.url && self.config.remote_branch == config.remote_branch;
        self.config = config;
        self.last_error = Str::empty();
        if !same_target {
            self.last_direction = None;
            self.last_remote_oid = None;
            self.last_bloomery_commit = None;
            self.last_updated = false;
            self.names.clear();
        }
    }

    /// Each commit `oid` is known to name.
    pub fn named(&self, oid: GitOid) -> impl Iterator<Item = Ref<Commit>> + '_ {
        self.names.iter().filter(move |named| named.oid == oid).map(|named| named.commit)
    }

    /// Records a completed sync event, `fetched` the commit the head that tracks the remote then pointed at.
    ///
    /// A pull names what it fetched, and not the commit its event holds: a journal may hold events of pulls that found
    /// nothing new, or merged, whose commit is the head's own, which the remote never had. A push from such an event
    /// sent nothing, and its own event says so of a name already known, so that is passed over too.
    pub fn apply_synced(&mut self, synced: &GitSynced, fetched: Option<Ref<Commit>>) {
        let oid = synced.remote_oid;
        let named = match synced.direction {
            GitSyncDirection::Pull => fetched,
            GitSyncDirection::Push => self.named(oid).next().is_none().then_some(synced.bloomery_commit),
        };
        if let Some(commit) = named.filter(|commit| !self.named(oid).any(|known| known == *commit)) {
            self.names.push(NamedCommit { commit, oid });
        }

        let told = self.named(oid).find(|commit| *commit == synced.bloomery_commit);
        self.last_direction = Some(synced.direction);
        self.last_remote_oid = Some(oid);
        self.last_bloomery_commit = told.or_else(|| self.named(oid).next());
        self.last_updated = synced.updated;
        self.last_error = Str::empty();
    }
}

/// Folds one Journal [`Entry`] into `remotes` and `heads`: handled with whether a remote's status changed.
pub fn apply_entry(
    remotes: &mut BTreeMap<Symbol, GitRemoteRecord>,
    heads: &mut BTreeMap<Symbol, Ref<Commit>>,
    entry: &Entry,
    schemas: &BTreeMap<KindId, SchemaNodes>,
) -> DispatchOutcome<bool> {
    entry
        .dispatch(schemas)
        .on(|configured: GitRemoteConfigured| {
            let head = configured.config.head;
            if let Some(record) = remotes.get_mut(&head) {
                record.apply_config(configured.config);
            } else {
                remotes.insert(head, GitRemoteRecord::from_config(configured.config));
            }
            true
        })
        .on(|removed: GitRemoteRemoved| remotes.remove(&removed.head).is_some())
        .on(|synced: GitSynced| {
            remotes.get_mut(&synced.head).is_some_and(|record| {
                let fetched = tracking_head_for(synced.head).ok().and_then(|head| heads.get(&head).copied());
                record.apply_synced(&synced, fetched);
                true
            })
        })
        .on(|moved: HeadMoved| {
            if let Some(commit) = moved.to.typed::<Commit>() {
                heads.insert(moved.symbol, commit);
            }
            false
        })
        .finish()
}

/// Validates that `head` is an eligible source head for Git remote synchronization (`engine/main`, `branch/*`, or
/// `project/*`).
pub fn check_syncable_head(head: Symbol) -> Result<(), Str> {
    if head == DEPLOYED_SOURCE.symbol() {
        return Err(Str::from_static("`engine/deployed` moves only via deploy and cannot bind to a Git remote"));
    }
    if head == UPSTREAM_SOURCE.symbol() {
        return Err(Str::from_static(
            "`engine/upstream` is the shipped release baseline and cannot bind to a Git remote",
        ));
    }
    let allowed = head == MAIN_SOURCE.symbol()
        || head.as_str().starts_with(BRANCH_PREFIX)
        || head.as_str().starts_with(PROJECT_PREFIX);
    if !allowed {
        return Err(text!(
            "`{head}` cannot bind to a Git remote: use `engine/main`, `{BRANCH_PREFIX}<name>`, or \
             `{PROJECT_PREFIX}<id>`"
        ));
    }
    Ok(())
}

/// Validates a [`GitRemoteConfig`] including host-side `SecretName` rules and syncable head eligibility.
pub fn validate_host_config(config: &GitRemoteConfig) -> Result<GitRemoteConfig, Str> {
    check_syncable_head(config.head)?;
    let validated = validate_remote_config(config)?;
    if let Some(secret) = validated.secret_name.as_deref() {
        let _ = SecretName::new(secret).map_err(|error| text!("invalid secret name `{secret}`: {error:?}"))?;
    }
    let _ = build_remote_target(&validated)?;
    Ok(validated)
}

/// Builds a Smart HTTP [`RemoteTarget`] for `aethereal-bloomery-tree::git::remote::GitRemote` using `SecretAuth` by
/// vault key name alone.
pub fn build_remote_target(config: &GitRemoteConfig) -> Result<RemoteTarget, Str> {
    let parsed = parse_remote_url(config.url.as_str())?;
    let host_label = parsed.host.clone();
    let host =
        HostName::new(parsed.host).map_err(|_| text!("remote host `{host_label}` exceeds hostname length bounds"))?;
    let peer = if parsed.scheme_https {
        Peer::Tls { host, port: parsed.port }
    } else {
        Peer::Tcp { host, port: parsed.port }
    };
    let auth = match config.secret_name.as_deref() {
        Some(name) => {
            if !parsed.scheme_https {
                return Err(Str::from_static("Secret authentication requires an https:// remote URL"));
            }
            let secret = SecretName::new(name).map_err(|error| text!("invalid secret name `{name}`: {error:?}"))?;
            Some(SecretAuth::bearer(secret))
        }
        None => None,
    };
    Ok(RemoteTarget { peer, repo_path: parsed.repo_path, auth })
}

/// Constructs the internal Journal remote-tracking head symbol (`git/remote/<head>`) used when fetching commits
/// without overwriting the user's local head prior to fast-forward or three-way merge checks.
pub fn tracking_head_for(head: Symbol) -> Result<Symbol, Str> {
    Symbol::parse(&text!("git/remote/{head}"))
        .map_err(|error| text!("remote-tracking head for `{head}` exceeds symbol bounds: {error}"))
}
