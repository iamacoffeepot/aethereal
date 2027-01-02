//! Pure Journal fold for Bloomery's per-head Git Smart HTTP remotes (`bloomery.git`, ADR-0068).
//!
//! Used by `GitView` in `aethereal-bloomery-views` to materialize durable remote configs, last sync metadata,
//! syncable & remote-tracking head tips, and commit-to-Git-OID name history without host I/O.

use crate::types::{
    GitAnswer, GitHeadState, GitHeadTip, GitQuery, GitRemoteBinding, GitRemoteConfigured, GitRemoteRecord,
    GitRemoteRemoved, GitSyncDirection, GitSynced, HeadNames, NameReach, SyncedNames,
};
use crate::validate::{is_syncable_head, is_tracking_head, tracking_head_for};
use aethereal_bloomery_journal::{HeadMoved, Ref, Symbol};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_tree::git::{GitNames, NamedCommit};
use aethereal_data::Plain;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;

/// Pure materialized state folded by `GitView` (`bloomery.git`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.fold")]
pub struct GitFold {
    remotes: BTreeMap<Symbol, GitRemoteRecord>,
    heads: BTreeMap<Symbol, Ref<Commit>>,
    names: BTreeMap<Symbol, HeadNames>,
}

impl GitFold {
    /// Folds a [`GitRemoteConfigured`] event, preserving prior sync history when `(url, remote_branch)` is unchanged.
    pub fn apply_configured(&mut self, configured: GitRemoteConfigured) {
        let head = configured.config.head;
        if let Some(record) = self.remotes.get_mut(&head) {
            record.apply_config(configured.config);
        } else {
            self.remotes.insert(head, GitRemoteRecord::from_config(configured.config));
        }
    }

    /// Folds a [`GitRemoteRemoved`] event while keeping commit Git names intact (commit digests outlive remote config).
    pub fn apply_removed(&mut self, removed: GitRemoteRemoved) {
        self.remotes.remove(&removed.head);
    }

    /// Folds a [`HeadMoved`] event for syncable source heads and `git/remote/*` tracking heads.
    pub fn apply_head_moved(&mut self, moved: HeadMoved) {
        if !(is_syncable_head(moved.symbol) || is_tracking_head(moved.symbol)) {
            return;
        }
        if let Some(commit) = moved.to.typed::<Commit>() {
            self.heads.insert(moved.symbol, commit);
        }
    }

    /// Folds a [`GitSynced`] event together with any [`GitNames`] artifact cited by [`SyncedNames::New`].
    ///
    /// Pass `read_names = Some(names)` when `synced.names` is [`SyncedNames::New`] and the artifact decoded cleanly,
    /// or `None` when `synced.names` is `Untold`/`Known` or the artifact could not be read.
    pub fn apply_synced(&mut self, synced: &GitSynced, read_names: Option<GitNames>) {
        let fetched = tracking_head_for(synced.head).ok().and_then(|tracking| self.heads.get(&tracking).copied());
        let known = self.names.entry(synced.head).or_default();

        let GitSynced { direction, remote_oid: oid, bloomery_commit: commit, .. } = *synced;
        let named = match (synced.names, direction) {
            (SyncedNames::Untold, GitSyncDirection::Pull) => fetched,
            (SyncedNames::Untold, GitSyncDirection::Push) => known.named(oid).next().is_none().then_some(commit),
            (SyncedNames::Known | SyncedNames::New(_), _) => Some(commit),
        };
        if let Some(commit) = named.filter(|commit| !known.named(oid).any(|existing| existing == *commit)) {
            known.commits.push(NamedCommit { commit, oid });
        }

        match (synced.names, synced.direction) {
            (SyncedNames::Untold, _) => known.reach = NameReach::Tips,
            (_, GitSyncDirection::Pull) => known.reach = NameReach::Whole,
            (_, GitSyncDirection::Push) => {}
        }

        if matches!(synced.names, SyncedNames::New(_)) {
            match read_names {
                Some(GitNames { commits }) => {
                    for entry in commits {
                        if !known.named(entry.oid).any(|existing| existing == entry.commit) {
                            known.commits.push(entry);
                        }
                    }
                }
                None => known.reach = NameReach::Tips,
            }
        }

        let told = known.named(synced.remote_oid).find(|commit| *commit == synced.bloomery_commit);
        let held = GitHeadTip::from_commit(told.or_else(|| known.named(synced.remote_oid).next()));
        if let Some(record) = self.remotes.get_mut(&synced.head) {
            record.apply_synced(synced, held);
        }
    }

    /// Evaluates a narrow [`GitQuery`] against the folded state.
    #[must_use]
    pub fn query(&self, query: &GitQuery) -> GitAnswer {
        match query {
            GitQuery::All => GitAnswer::All { remotes: self.remotes.values().cloned().collect() },
            GitQuery::Head(head) => {
                let remote =
                    self.remotes.get(head).cloned().map_or(GitRemoteBinding::Unconfigured, |record| {
                        GitRemoteBinding::Configured(Box::new(record))
                    });
                let tip = GitHeadTip::from_commit(self.heads.get(head).copied());
                let names = self.names.get(head).cloned().unwrap_or_default();
                GitAnswer::Head(Box::new(GitHeadState { head: *head, remote, tip, names }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{GitRemoteConfig, GitSyncState};
    use aethereal_bloomery_journal::{Batch, Head};
    use aethereal_bloomery_tree::Tree;
    use aethereal_bloomery_tree::git::GitOid;
    use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
    use aethereal_data::{Str, text};
    use alloc::vec;

    fn sample_commit(tag: u8) -> Ref<Commit> {
        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::new(BTreeMap::new())).expect("stage tree");
        let commit = Commit { tree, parents: alloc::vec::Vec::new(), message: text!("commit {tag}\n"), author: None };
        batch.stage(&commit).expect("stage commit")
    }

    fn sample_names_ref(commits: alloc::vec::Vec<NamedCommit>) -> Ref<GitNames> {
        Batch::new().stage(&GitNames { commits }).expect("stage names")
    }

    fn sample_oid(tag: u8) -> GitOid {
        GitOid::from_bytes([tag; 20])
    }

    fn sample_config(head: Symbol, url: &'static str, branch: &'static str) -> GitRemoteConfig {
        GitRemoteConfig {
            head,
            url: Str::from_static(url),
            remote_branch: Str::from_static(branch),
            secret_name: None,
            author_name: Str::from_static("Ada Lovelace"),
            author_email: Str::from_static("ada@example.com"),
            link_policy: GitLinkPolicy::Refuse,
        }
    }

    #[test]
    fn target_change_resets_sync_state_while_author_update_preserves_it() {
        // Catches re-configuring author/policy wiping sync history or retargeting URL/branch keeping stale OIDs.
        let head = Symbol::new("project/ichor");
        let commit = sample_commit(1);
        let oid = sample_oid(0xaa);
        let mut fold = GitFold::default();

        fold.apply_configured(GitRemoteConfigured {
            config: sample_config(head, "https://example.com/a.git", "refs/heads/main"),
        });
        fold.apply_synced(
            &GitSynced {
                direction: GitSyncDirection::Push,
                head,
                remote_oid: oid,
                bloomery_commit: commit,
                updated: true,
                names: SyncedNames::Known,
            },
            None,
        );

        let mut updated_author = sample_config(head, "https://example.com/a.git", "refs/heads/main");
        updated_author.author_name = Str::from_static("Grace Hopper");
        fold.apply_configured(GitRemoteConfigured { config: updated_author });

        let GitAnswer::Head(state) = fold.query(&GitQuery::Head(head)) else {
            panic!("expected Head answer");
        };
        let record = state.remote.record().expect("configured");
        assert_eq!(
            record.sync,
            GitSyncState::Synced {
                direction: GitSyncDirection::Push,
                remote_oid: oid,
                bloomery_commit: GitHeadTip::At(commit),
                updated: true,
            }
        );

        fold.apply_configured(GitRemoteConfigured {
            config: sample_config(head, "https://example.com/b.git", "refs/heads/main"),
        });
        let GitAnswer::Head(retargeted) = fold.query(&GitQuery::Head(head)) else {
            panic!("expected Head answer");
        };
        assert_eq!(retargeted.remote.record().expect("configured").sync, GitSyncState::NeverSynced);
    }

    #[test]
    fn untold_pull_uses_tracking_head_and_missing_names_falls_back_to_tips() {
        // Catches legacy SyncedNames::Untold pulls attributing the wrong commit or unreadable GitNames claiming Whole.
        let head = Symbol::new("project/ichor");
        let tracking = tracking_head_for(head).expect("tracking head");
        let fetched = sample_commit(10);
        let merged = sample_commit(11);
        let oid = sample_oid(0x42);

        let mut fold = GitFold::default();
        fold.apply_configured(GitRemoteConfigured {
            config: sample_config(head, "https://example.com/a.git", "refs/heads/main"),
        });
        fold.apply_head_moved(Head::<Commit>::new(tracking).move_to(fetched).into_event());
        fold.apply_head_moved(Head::<Commit>::new(head).move_to(merged).into_event());
        fold.apply_synced(
            &GitSynced {
                direction: GitSyncDirection::Pull,
                head,
                remote_oid: oid,
                bloomery_commit: merged,
                updated: true,
                names: SyncedNames::Untold,
            },
            None,
        );

        let GitAnswer::Head(state) = fold.query(&GitQuery::Head(head)) else {
            panic!("expected Head answer");
        };
        assert_eq!(state.tip, GitHeadTip::At(merged));
        assert!(state.names.may_miss());
        assert_eq!(state.names.named(oid).collect::<alloc::vec::Vec<_>>(), vec![fetched]);
        assert_eq!(
            state.remote.record().expect("configured").sync,
            GitSyncState::Synced {
                direction: GitSyncDirection::Pull,
                remote_oid: oid,
                bloomery_commit: GitHeadTip::At(fetched),
                updated: true,
            }
        );

        let unreadable_ref = sample_names_ref(alloc::vec::Vec::new());
        fold.apply_synced(
            &GitSynced {
                direction: GitSyncDirection::Pull,
                head,
                remote_oid: sample_oid(0x99),
                bloomery_commit: sample_commit(12),
                updated: true,
                names: SyncedNames::New(unreadable_ref),
            },
            None,
        );
        let GitAnswer::Head(after_missing) = fold.query(&GitQuery::Head(head)) else {
            panic!("expected Head answer");
        };
        assert!(after_missing.names.may_miss());
    }

    #[test]
    fn removal_keeps_commit_names_and_query_all_returns_sorted_remotes() {
        // Catches remote removal erasing commit Git OID names or Query::All returning unsorted remotes.
        let alpha = Symbol::new("project/alpha");
        let beta = Symbol::new("project/beta");
        let commit = sample_commit(7);
        let oid = sample_oid(0x77);

        let mut fold = GitFold::default();
        fold.apply_configured(GitRemoteConfigured {
            config: sample_config(beta, "https://example.com/b.git", "refs/heads/main"),
        });
        fold.apply_configured(GitRemoteConfigured {
            config: sample_config(alpha, "https://example.com/a.git", "refs/heads/main"),
        });
        let names_ref = sample_names_ref(vec![NamedCommit { commit: sample_commit(6), oid: sample_oid(0x66) }]);
        fold.apply_synced(
            &GitSynced {
                direction: GitSyncDirection::Pull,
                head: alpha,
                remote_oid: oid,
                bloomery_commit: commit,
                updated: true,
                names: SyncedNames::New(names_ref),
            },
            Some(GitNames { commits: vec![NamedCommit { commit: sample_commit(6), oid: sample_oid(0x66) }] }),
        );

        let GitAnswer::All { remotes } = fold.query(&GitQuery::All) else {
            panic!("expected All answer");
        };
        assert_eq!(remotes.iter().map(|r| r.config.head).collect::<alloc::vec::Vec<_>>(), vec![alpha, beta]);

        fold.apply_removed(GitRemoteRemoved { head: alpha });
        let GitAnswer::Head(after_remove) = fold.query(&GitQuery::Head(alpha)) else {
            panic!("expected Head answer");
        };
        assert_eq!(after_remove.remote, GitRemoteBinding::Unconfigured);
        assert!(!after_remove.names.may_miss());
        assert_eq!(after_remove.names.named(oid).collect::<alloc::vec::Vec<_>>(), vec![commit]);
        assert_eq!(after_remove.names.named(sample_oid(0x66)).collect::<alloc::vec::Vec<_>>(), vec![sample_commit(6)]);
    }
}
