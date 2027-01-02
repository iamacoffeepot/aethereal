//! Bloomery Git Smart HTTP domain vocabulary, pure `GitView` fold, and direct [`GitBridge`] actor (ADR-0068).
//!
//! Raw Git tokens or passwords are never stored in any type here: authentication references a secret stored in
//! `aethereal-secrets` by name alone (`secret_name`), and remote URLs carrying embedded credentials (`user:token@`)
//! are refused before persistence or dialing.
//!
//! - With no features, this crate is pure `#![no_std]` data, validation, and [`GitFold`] for `GitView` bundles.
//! - With `mail`, it adds the guest-addressable [`GitBridge`] marker (`run(with = "host")`) so WASM UI guests address
//!   `path::<GitBridge>(())` directly without linking host HTTP, TLS, Secrets, or substrate crates.
//! - With `host` (default), it runs [`GitBridge`], querying `bloomery.git` on demand via `Reactors`, driving
//!   `GitRemote`, offering its five tools to `Tools`, and pushing live [`GitActivitySnapshot`] updates directly to
//!   subscribed UIs.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

#[cfg(feature = "mail")]
mod bridge;
mod fold;
mod types;
mod validate;

pub use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
#[cfg(feature = "mail")]
pub use bridge::{
    AppendingBatch, Fetched, FetchedPull, FetchingRemote, GettingHead, GitBridge, GitBridgeConfig, InspectingReactors,
    Landing, MOST_APPENDS, OfferingTools, OpOrder, OpWork, Overtaken, PullStage, PushAncestry, PushStage,
    PushingRemote, QueryMode, QueryingView, ReadingArtifact, ViewPurpose, WantedArtifact,
};
pub use fold::GitFold;
pub use types::{
    ConfigureGitRemote, GIT_VIEW_NAME, GitAction, GitActivitySnapshot, GitAnswer, GitErrorState, GitHeadActivity,
    GitHeadState, GitHeadTip, GitPhase, GitPullOutcome, GitPushOutcome, GitQuery, GitRemoteBinding, GitRemoteConfig,
    GitRemoteConfigured, GitRemoteRecord, GitRemoteRemoved, GitRemoteRemovedOutcome, GitRemoteStatus,
    GitRemoteStatusEntry, GitRemoteStatusOutcome, GitRemoteSummary, GitSecretBinding, GitSyncDirection, GitSyncState,
    GitSynced, HeadNames, NameReach, PullGitRemote, PushGitRemote, RemoveGitRemote, SubscribeGitActivity, SyncedNames,
    UnsubscribeGitActivity,
};
pub use validate::{
    BRANCH_PREFIX, DEPLOYED_SOURCE_SYMBOL, HEADS_REF_PREFIX, MAIN_SOURCE_SYMBOL, PROJECT_PREFIX, ParsedGitUrl,
    TRACKING_HEAD_PREFIX, UPSTREAM_SOURCE_SYMBOL, check_syncable_head, is_syncable_head, is_tracking_head,
    normalize_remote_branch, parse_remote_url, tracking_head_for, validate_author_identity, validate_remote_config,
    validate_secret_name,
};
