//! Validation and normalization for Git Smart HTTP remote URLs, branch references, author identities, vault secret
//! names, and syncable Bloomery head symbols (ADR-0068).

use crate::types::GitRemoteConfig;
use aethereal_bloomery_journal::Symbol;
use aethereal_data::url::{Url, UrlRefused};
use aethereal_data::{Str, text};

/// Maximum byte length accepted for a secret name matching `aethereal-secrets`.
const MAX_SECRET_NAME_BYTES: usize = 128;

/// Normalized remote ref prefix for branch heads.
pub const HEADS_REF_PREFIX: &str = "refs/heads/";

/// Journal head symbol for the user's mutable engine source (`engine/main`).
pub const MAIN_SOURCE_SYMBOL: Symbol = Symbol::new("engine/main");

/// Journal head symbol for the deployed engine source (`engine/deployed`, non-syncable).
pub const DEPLOYED_SOURCE_SYMBOL: Symbol = Symbol::new("engine/deployed");

/// Journal head symbol for the shipped release baseline (`engine/upstream`, non-syncable).
pub const UPSTREAM_SOURCE_SYMBOL: Symbol = Symbol::new("engine/upstream");

/// Prefix of named source branch heads (`branch/<name>`).
pub const BRANCH_PREFIX: &str = "branch/";

/// Prefix of standalone project source heads (`project/<id>`).
pub const PROJECT_PREFIX: &str = "project/";

/// Prefix of internal Journal remote-tracking heads (`git/remote/<head>`).
pub const TRACKING_HEAD_PREFIX: &str = "git/remote/";

/// Parsed Smart HTTP remote URL components produced by [`parse_remote_url`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGitUrl {
    pub scheme_https: bool,
    pub host: Str,
    pub port: u16,
    pub repo_path: Str,
    pub normalized_url: Str,
}

/// Whether `head` is an eligible source head for Git remote synchronization (`engine/main`, `branch/*`, or
/// `project/*`).
#[must_use]
pub fn is_syncable_head(head: Symbol) -> bool {
    head == MAIN_SOURCE_SYMBOL || head.as_str().starts_with(BRANCH_PREFIX) || head.as_str().starts_with(PROJECT_PREFIX)
}

/// Whether `head` is an internal Journal remote-tracking head (`git/remote/*`).
#[must_use]
pub fn is_tracking_head(head: Symbol) -> bool {
    head.as_str().starts_with(TRACKING_HEAD_PREFIX)
}

/// Validates that `head` is an eligible source head for Git remote synchronization (`engine/main`, `branch/*`, or
/// `project/*`).
///
/// # Errors
///
/// Returns a descriptive reason if `head` is reserved (`engine/deployed`, `engine/upstream`) or outside the syncable
/// namespaces.
pub fn check_syncable_head(head: Symbol) -> Result<(), Str> {
    if head == DEPLOYED_SOURCE_SYMBOL {
        return Err(Str::from_static("`engine/deployed` moves only via deploy and cannot bind to a Git remote"));
    }
    if head == UPSTREAM_SOURCE_SYMBOL {
        return Err(Str::from_static(
            "`engine/upstream` is the shipped release baseline and cannot bind to a Git remote",
        ));
    }
    if !is_syncable_head(head) {
        return Err(text!(
            "`{head}` cannot bind to a Git remote: use `engine/main`, `{BRANCH_PREFIX}<name>`, or \
             `{PROJECT_PREFIX}<id>`"
        ));
    }
    Ok(())
}

/// Constructs the internal Journal remote-tracking head symbol (`git/remote/<head>`) used when fetching commits
/// without overwriting the user's local head prior to fast-forward or three-way merge checks.
///
/// # Errors
///
/// Returns a descriptive reason if the derived tracking symbol exceeds [`Symbol`] bounds.
pub fn tracking_head_for(head: Symbol) -> Result<Symbol, Str> {
    Symbol::parse(&text!("{TRACKING_HEAD_PREFIX}{head}"))
        .map_err(|error| text!("remote-tracking head for `{head}` exceeds symbol bounds: {error}"))
}

/// Validates and parses an `http://` or `https://` Git Smart HTTP remote URL, rejecting embedded credentials.
///
/// # Errors
///
/// Returns a descriptive reason if the URL is empty, malformed, carries credentials or a query string, uses a non-HTTP
/// scheme, or omits a repository path.
pub fn parse_remote_url(raw: &str) -> Result<ParsedGitUrl, Str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Str::from_static("Remote URL must not be empty"));
    }
    let url = Url::parse(trimmed).map_err(|refused| match refused {
        UrlRefused::Credential => text!("Remote URL {refused}; configure a secret name instead"),
        _ => text!("Remote URL {refused}"),
    })?;
    let (scheme_https, default_port) = if url.scheme.eq_ignore_ascii_case("https") {
        (true, 443_u16)
    } else if url.scheme.eq_ignore_ascii_case("http") {
        (false, 80_u16)
    } else {
        return Err(Str::from_static("Remote URL must start with https:// or http://"));
    };
    if url.query.is_some() {
        return Err(Str::from_static("Remote URL must not include a query string"));
    }

    let (host, port) = (url.host, url.port.unwrap_or(default_port));
    let trimmed_path = url.path.trim_end_matches('/');
    if trimmed_path.is_empty() {
        return Err(Str::from_static("Remote URL must include a repository path (for example /owner/repo.git)"));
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
///
/// # Errors
///
/// Returns a descriptive reason if the branch reference is empty, targets a non-branch ref namespace, or violates Git
/// reference naming rules.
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
///
/// # Errors
///
/// Returns a descriptive reason if either field is empty, malformed, contains angle brackets or control characters, or
/// uses an unattributed session identity.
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
///
/// # Errors
///
/// Returns a descriptive reason if a secret name is paired with `http://`, exceeds length bounds, or uses invalid path
/// characters.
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
///
/// # Errors
///
/// Returns the first validation failure across URL, branch reference, secret binding, and author identity.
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

    #[test]
    fn syncable_and_tracking_head_checks_enforce_namespace_boundaries() {
        // Catches deployed/upstream heads becoming syncable or tracking heads leaking into syncable namespaces.
        assert!(check_syncable_head(MAIN_SOURCE_SYMBOL).is_ok());
        assert!(check_syncable_head(Symbol::new("branch/feature")).is_ok());
        assert!(check_syncable_head(Symbol::new("project/ichor")).is_ok());
        assert!(check_syncable_head(DEPLOYED_SOURCE_SYMBOL).is_err());
        assert!(check_syncable_head(UPSTREAM_SOURCE_SYMBOL).is_err());
        assert!(check_syncable_head(Symbol::new("git/remote/engine/main")).is_err());

        let tracking = tracking_head_for(Symbol::new("project/ichor")).expect("tracking head");
        assert_eq!(tracking, Symbol::new("git/remote/project/ichor"));
        assert!(is_tracking_head(tracking));
        assert!(!is_syncable_head(tracking));
    }
}
