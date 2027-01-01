//! Typed Journal events, `StageBus` status/actions, validation, and engine tool specs for per-project Git Smart HTTP
//! remotes (ADR-0068).
//!
//! Raw Git tokens or passwords are never stored in any type here: authentication references a secret stored in
//! `aethereal-secrets` by name alone (`secret_name`), and remote URLs carrying embedded credentials (`user:token@`)
//! are refused before persistence or dialing.

use aethereal_bloomery_journal::{Ref, Symbol};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
use aethereal_bloomery_tree::git::{GitNames, GitOid};
use aethereal_data::{Migrate, Plain, Str, text};
use aethereal_tools::ToolSpec;

/// Maximum byte length accepted for a secret name matching `aethereal-secrets`.
const MAX_SECRET_NAME_BYTES: usize = 128;

/// Normalized remote ref prefix for branch heads.
pub const HEADS_REF_PREFIX: &str = "refs/heads/";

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

/// Live activity phase for one configured Git remote shown in Desk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.git_phase")]
pub enum StageGitPhase {
    #[default]
    Idle,
    Pulling,
    Pushing,
}

/// Authoritative Git remote metadata and latest sync status projected to Desk over `StageBus`.
///
/// Carries only secret presence (`has_secret`) and optional vault key name (`secret_name`), never raw secret bytes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.git_remote_status")]
pub struct StageGitRemoteStatus {
    pub head: Symbol,
    pub url: Str,
    pub remote_branch: Str,
    pub has_secret: bool,
    pub secret_name: Option<Str>,
    pub author_name: Str,
    pub author_email: Str,
    pub link_policy: GitLinkPolicy,
    pub phase: StageGitPhase,
    pub last_direction: Option<GitSyncDirection>,
    pub last_remote_oid: Option<GitOid>,
    pub last_bloomery_commit: Option<Ref<Commit>>,
    pub last_updated: bool,
    pub last_error: Str,
}

impl StageGitRemoteStatus {
    /// Builds an idle status snapshot from a validated [`GitRemoteConfig`].
    #[must_use]
    pub fn from_config(config: &GitRemoteConfig) -> Self {
        Self {
            head: config.head,
            url: config.url.clone(),
            remote_branch: config.remote_branch.clone(),
            has_secret: config.secret_name.is_some(),
            secret_name: config.secret_name.clone(),
            author_name: config.author_name.clone(),
            author_email: config.author_email.clone(),
            link_policy: config.link_policy,
            phase: StageGitPhase::Idle,
            last_direction: None,
            last_remote_oid: None,
            last_bloomery_commit: None,
            last_updated: false,
            last_error: Str::empty(),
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
        !matches!(self.phase, StageGitPhase::Idle)
    }
}

/// User-initiated Git remote commands forwarded from Desk through `StageBus` to host `GitBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.git_action")]
pub enum StageGitAction {
    Configure(GitRemoteConfig),
    Remove { head: Symbol },
    Pull { head: Symbol, fast_forward_only: bool },
    Push { head: Symbol, force: bool },
}

/// Authoritative list of configured Git remotes pushed from host `GitBridge` into `StageBus`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.git_sync")]
pub struct StageGitSync {
    pub remotes: Vec<StageGitRemoteStatus>,
}

/// Sent by host `GitBridge` on startup so it receives [`StageGitAction`] commands from Desk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_git_bridge")]
pub struct SubscribeGitBridge;

/// Parsed Smart HTTP remote URL components produced by [`parse_remote_url`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGitUrl {
    pub scheme_https: bool,
    pub host: Str,
    pub port: u16,
    pub repo_path: Str,
    pub normalized_url: Str,
}

/// Validates and parses an `http://` or `https://` Git Smart HTTP remote URL, rejecting embedded credentials.
pub fn parse_remote_url(raw: &str) -> Result<ParsedGitUrl, Str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Str::from_static("Remote URL must not be empty"));
    }
    if trimmed.bytes().any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control()) {
        return Err(Str::from_static("Remote URL must not contain whitespace or control characters"));
    }

    let (scheme_https, default_port, rest) = if let Some(rest) = strip_ascii_prefix(trimmed, "https://") {
        (true, 443_u16, rest)
    } else if let Some(rest) = strip_ascii_prefix(trimmed, "http://") {
        (false, 80_u16, rest)
    } else {
        return Err(Str::from_static("Remote URL must start with https:// or http://"));
    };

    let Some(slash_index) = rest.find('/') else {
        return Err(Str::from_static("Remote URL must include a repository path (for example /owner/repo.git)"));
    };
    let authority = &rest[..slash_index];
    let raw_path = &rest[slash_index..];

    if authority.contains('@') {
        return Err(Str::from_static(
            "Remote URL must not embed credentials (user:token@); configure a secret name instead",
        ));
    }
    if raw_path.contains('?') || raw_path.contains('#') {
        return Err(Str::from_static("Remote URL path must not include a query string or fragment"));
    }

    let (host, port) = parse_authority(authority, default_port)?;
    let trimmed_path = raw_path.trim_end_matches('/');
    if trimmed_path.is_empty() || !trimmed_path.starts_with('/') {
        return Err(Str::from_static("Remote URL must include a non-empty repository path"));
    }

    let scheme = if scheme_https {
        "https"
    } else {
        "http"
    };
    let normalized_url = if port == default_port {
        text!("{scheme}://{host}{trimmed_path}")
    } else {
        text!("{scheme}://{host}:{port}{trimmed_path}")
    };

    Ok(ParsedGitUrl {
        scheme_https,
        host: Str::copy_str(host),
        port,
        repo_path: Str::copy_str(trimmed_path),
        normalized_url,
    })
}

/// Validates and normalizes a branch name or full `refs/heads/<name>` reference.
pub fn normalize_remote_branch(raw: &str) -> Result<Str, Str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Str::from_static("Remote branch must not be empty"));
    }

    let short = if let Some(stripped) = trimmed.strip_prefix(HEADS_REF_PREFIX) {
        stripped
    } else if trimmed.starts_with("refs/") {
        return Err(Str::from_static("Remote branch must be a branch name or start with refs/heads/"));
    } else {
        trimmed
    };

    let has_disallowed_shape = short.is_empty()
        || short.starts_with('/')
        || short.ends_with('/')
        || short.starts_with('.')
        || short.ends_with('.')
        || has_lock_suffix(short)
        || short.contains("..")
        || short.contains("//")
        || short.contains("@{");
    if has_disallowed_shape {
        return Err(Str::from_static("Remote branch contains an invalid Git reference sequence"));
    }
    let bad_byte = |byte: u8| {
        byte.is_ascii_whitespace()
            || byte.is_ascii_control()
            || matches!(byte, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
    };
    if short.bytes().any(bad_byte) {
        return Err(Str::from_static("Remote branch contains disallowed Git reference characters"));
    }
    for segment in short.split('/') {
        if segment.is_empty() || segment.starts_with('.') || has_lock_suffix(segment) {
            return Err(Str::from_static("Remote branch segment is invalid"));
        }
    }

    Ok(text!("{HEADS_REF_PREFIX}{short}"))
}

/// Validates explicit Git author/committer attribution, rejecting empty or unattributed session identities.
pub fn validate_author_identity(name: &str, email: &str) -> Result<(Str, Str), Str> {
    let clean_name = name.trim();
    let clean_email = email.trim();
    if clean_name.is_empty() {
        return Err(Str::from_static("Author name must not be empty"));
    }
    if clean_email.is_empty() {
        return Err(Str::from_static("Author email must not be empty"));
    }

    let bad_char = |ch: char| ch.is_control() || matches!(ch, '<' | '>');
    if clean_name.chars().any(bad_char) || clean_email.chars().any(bad_char) {
        return Err(Str::from_static("Author name and email must not contain angle brackets or control characters"));
    }
    if clean_email.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(Str::from_static("Author email must not contain whitespace"));
    }
    let Some((local, domain)) = clean_email.split_once('@') else {
        return Err(Str::from_static("Author email must contain '@'"));
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return Err(Str::from_static("Author email must be a valid local@domain address"));
    }

    if is_unattributed_session_name(clean_name) || is_disallowed_email_domain(domain) {
        return Err(Str::from_static(
            "Unattributed session identities (session N / @aethereal.invalid) are refused; configure an explicit author",
        ));
    }

    Ok((Str::copy_str(clean_name), Str::copy_str(clean_email)))
}

/// Validates an optional `aethereal-secrets` key name and enforces HTTPS when authentication is configured.
pub fn validate_secret_name(raw: Option<&str>, scheme_https: bool) -> Result<Option<Str>, Str> {
    let Some(value) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if !scheme_https {
        return Err(Str::from_static("Secret authentication requires an https:// remote URL"));
    }
    if value.len() > MAX_SECRET_NAME_BYTES {
        return Err(Str::from_static("Secret name is too long (maximum 128 bytes)"));
    }
    let invalid_path = value.starts_with('/') || value.ends_with('/') || value.contains("//") || value.contains("..");
    if invalid_path {
        return Err(Str::from_static("Secret name must be a clean slash-separated vault key"));
    }
    let valid_chars =
        value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.'));
    if !valid_chars {
        return Err(Str::from_static("Secret name may contain only ASCII letters, digits, '/', '-', '_', and '.'"));
    }

    Ok(Some(Str::copy_str(value)))
}

/// Validates and normalizes every field of a [`GitRemoteConfig`].
pub fn validate_remote_config(config: &GitRemoteConfig) -> Result<GitRemoteConfig, Str> {
    let parsed_url = parse_remote_url(config.url.as_str())?;
    let remote_branch = normalize_remote_branch(config.remote_branch.as_str())?;
    let secret_name = validate_secret_name(config.secret_name.as_deref(), parsed_url.scheme_https)?;
    let (author_name, author_email) =
        validate_author_identity(config.author_name.as_str(), config.author_email.as_str())?;

    Ok(GitRemoteConfig {
        head: config.head,
        url: parsed_url.normalized_url,
        remote_branch,
        secret_name,
        author_name,
        author_email,
        link_policy: config.link_policy,
    })
}

/// Applies a [`StageGitAction`] locally in standalone/sandbox mode when no host `GitBridge` is attached.
pub fn apply_stage_git_action(remotes: &mut Vec<StageGitRemoteStatus>, action: &StageGitAction) -> bool {
    match action {
        StageGitAction::Configure(config) => match validate_remote_config(config) {
            Ok(valid) => {
                if let Some(existing) = remotes.iter_mut().find(|item| item.head == valid.head) {
                    existing.url = valid.url;
                    existing.remote_branch = valid.remote_branch;
                    existing.has_secret = valid.secret_name.is_some();
                    existing.secret_name = valid.secret_name;
                    existing.author_name = valid.author_name;
                    existing.author_email = valid.author_email;
                    existing.link_policy = valid.link_policy;
                    existing.last_error = Str::empty();
                } else {
                    remotes.push(StageGitRemoteStatus::from_config(&valid));
                    remotes.sort_by(|left, right| left.head.as_str().cmp(right.head.as_str()));
                }
                true
            }
            Err(reason) => {
                if let Some(existing) = remotes.iter_mut().find(|item| item.head == config.head) {
                    existing.last_error = reason;
                    true
                } else {
                    false
                }
            }
        },
        StageGitAction::Remove { head } => {
            let before = remotes.len();
            remotes.retain(|item| item.head != *head);
            remotes.len() != before
        }
        StageGitAction::Pull { head, .. } | StageGitAction::Push { head, .. } => {
            if let Some(existing) = remotes.iter_mut().find(|item| item.head == *head) {
                existing.last_error = Str::from_static("Git remote bridge is unavailable in standalone sandbox mode");
                true
            } else {
                false
            }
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
    pub remote: Option<StageGitRemoteStatus>,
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

fn has_lock_suffix(text: &str) -> bool {
    text.len() >= 5 && text[text.len() - 5..].eq_ignore_ascii_case(".lock")
}

fn strip_ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() < prefix.len() {
        return None;
    }
    let (head, tail) = text.split_at(prefix.len());
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

fn parse_authority(authority: &str, default_port: u16) -> Result<(&str, u16), Str> {
    if authority.is_empty() {
        return Err(Str::from_static("Remote URL must include a host"));
    }
    if authority.starts_with('[') {
        let Some(end) = authority.find(']') else {
            return Err(Str::from_static("Remote URL has an unterminated IPv6 host"));
        };
        let host = &authority[1..end];
        if host.is_empty() {
            return Err(Str::from_static("Remote URL host must not be empty"));
        }
        let rest = &authority[end + 1..];
        let port = if rest.is_empty() {
            default_port
        } else if let Some(raw_port) = rest.strip_prefix(':') {
            parse_port(raw_port)?
        } else {
            return Err(Str::from_static("Remote URL authority has unexpected characters after host"));
        };
        return Ok((host, port));
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((host, raw_port)) => (host, parse_port(raw_port)?),
        None => (authority, default_port),
    };
    if host.is_empty() || host.contains(':') {
        return Err(Str::from_static("Remote URL host is invalid"));
    }
    Ok((host, port))
}

fn parse_port(raw: &str) -> Result<u16, Str> {
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Str::from_static("Remote URL port must be a valid TCP port number"));
    }
    let port = raw.parse::<u16>().map_err(|_| Str::from_static("Remote URL port is out of range"))?;
    if port == 0 {
        return Err(Str::from_static("Remote URL port must be non-zero"));
    }
    Ok(port)
}

fn is_unattributed_session_name(name: &str) -> bool {
    if name.eq_ignore_ascii_case("session") {
        return true;
    }
    let Some(rest) = strip_ascii_prefix(name, "session ") else {
        return false;
    };
    let trimmed = rest.trim();
    !trimmed.is_empty() && trimmed.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_disallowed_email_domain(domain: &str) -> bool {
    let lower = domain.to_ascii_lowercase();
    lower == "aethereal.invalid"
        || lower.ends_with(".aethereal.invalid")
        || lower == "aethereal.local"
        || lower.ends_with(".aethereal.local")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_url_validation_rejects_embedded_credentials_and_normalizes_smart_http() {
        // Catches URL validation silently storing user:token@ credentials in the Journal or accepting non-HTTP schemes.
        assert!(parse_remote_url("https://user:ghp_secret@github.com/org/repo.git").is_err());
        assert!(parse_remote_url("https://token@github.com/org/repo.git").is_err());
        assert!(parse_remote_url("ssh://git@github.com/org/repo.git").is_err());
        assert!(parse_remote_url("https://github.com/org/repo.git?foo=1").is_err());
        assert!(parse_remote_url("https://github.com/").is_err());

        let parsed = parse_remote_url("HTTPS://github.com/org/repo.git/").expect("valid https url");
        assert!(parsed.scheme_https);
        assert_eq!(parsed.host.as_str(), "github.com");
        assert_eq!(parsed.port, 443);
        assert_eq!(parsed.repo_path.as_str(), "/org/repo.git");
        assert_eq!(parsed.normalized_url.as_str(), "https://github.com/org/repo.git");

        let local = parse_remote_url("http://127.0.0.1:8080/owner/ichor.git").expect("valid http url");
        assert!(!local.scheme_https);
        assert_eq!(local.port, 8080);
        assert_eq!(local.normalized_url.as_str(), "http://127.0.0.1:8080/owner/ichor.git");
    }

    #[test]
    fn branch_and_author_validation_reject_unattributed_identities_and_malformed_refs() {
        // Catches unattributed hub session identities or invalid Git ref names slipping past configuration validation.
        assert_eq!(normalize_remote_branch("main").expect("short branch").as_str(), "refs/heads/main");
        assert_eq!(normalize_remote_branch("refs/heads/studio/s3").expect("full ref").as_str(), "refs/heads/studio/s3");
        assert!(normalize_remote_branch("refs/tags/v1").is_err());
        assert!(normalize_remote_branch("main..other").is_err());
        assert!(normalize_remote_branch("bad branch").is_err());

        assert!(validate_author_identity("session 42", "ada@example.com").is_err());
        assert!(validate_author_identity("Ada", "session-7@aethereal.invalid").is_err());
        assert!(validate_author_identity("Ada", "bot@aethereal.local").is_err());
        assert!(validate_author_identity("", "ada@example.com").is_err());
        assert!(validate_author_identity("Ada <x>", "ada@example.com").is_err());
        assert_eq!(
            validate_author_identity("  Ada Lovelace ", " ada@example.com ").expect("valid author"),
            (Str::from_static("Ada Lovelace"), Str::from_static("ada@example.com"))
        );

        assert!(validate_secret_name(Some("git/github"), false).is_err());
        assert_eq!(validate_secret_name(Some("git/github"), true), Ok(Some(Str::from_static("git/github"))));
        assert_eq!(validate_secret_name(Some("   "), false), Ok(None));
    }
}
