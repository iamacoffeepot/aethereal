//! [`GitView`]: pure view of Bloomery's per-head Git Smart HTTP remote bindings, sync history, head tips, and
//! commit-to-Git-OID names folded from `GitRemoteConfigured`, `GitRemoteRemoved`, `GitSynced`, and `HeadMoved`
//! (ADR-0065, ADR-0068).

use aethereal_bloomery_git::{
    GitAnswer, GitFold, GitQuery, GitRemoteConfigured, GitRemoteRemoved, GitSynced, SyncedNames,
};
use aethereal_bloomery_journal::HeadMoved;
use aethereal_bloomery_reactor::view;

/// Pure view folded from durable Git remote events and source/tracking `HeadMoved` entries via [`GitFold`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitView {
    fold: GitFold,
}

#[view(
    name = "bloomery.git",
    doc = "Tracks Bloomery's per-head Git Smart HTTP remote bindings, sync history, head tips, and commit OID names.",
    query = GitQuery,
    answer = GitAnswer,
)]
impl GitView {
    #[query]
    fn query(&self, query: &GitQuery) -> Result<GitAnswer, FaultError> {
        Ok(self.fold.query(query))
    }

    #[on]
    fn remote_configured(&mut self, configured: GitRemoteConfigured, _: &Entry) -> Result<(), FaultError> {
        self.fold.apply_configured(configured);
        Ok(())
    }

    #[on]
    fn remote_removed(&mut self, removed: GitRemoteRemoved, _: &Entry) -> Result<(), FaultError> {
        self.fold.apply_removed(removed);
        Ok(())
    }

    #[on]
    async fn git_synced(&mut self, synced: GitSynced, _: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        let read_names = match synced.names {
            SyncedNames::New(names_ref) => env.read(names_ref).await.ok(),
            SyncedNames::Untold | SyncedNames::Known => None,
        };
        self.fold.apply_synced(&synced, read_names);
        Ok(())
    }

    #[on]
    fn head_moved(&mut self, moved: HeadMoved, _: &Entry) -> Result<(), FaultError> {
        self.fold.apply_head_moved(moved);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_git::{
        GIT_VIEW_NAME, GitHeadTip, GitLinkPolicy, GitRemoteBinding, GitRemoteConfig, GitSyncDirection, GitSyncState,
        tracking_head_for,
    };
    use aethereal_bloomery_journal::{Batch, Cause, Entry, Head, Seq, Symbol};
    use aethereal_bloomery_reactor::{View, ViewFoldResume, ViewFoldStep, ViewQueryReply, ViewRun, from_bare, to_bare};
    use aethereal_bloomery_tree::git::{GitNames, GitOid, NamedCommit};
    use aethereal_bloomery_tree::{Commit, Tree};
    use aethereal_data::{Kind, KindId, Plain, Str, to_bytes};
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;

    fn entry_of<T: Kind + Plain>(seq: u64, event: &T) -> Entry {
        Entry {
            seq: Seq::new(seq),
            kind_key: T::KEY,
            kind_id: KindId::of::<T>(),
            payload: to_bytes(event).expect("encode event"),
            citations: Vec::new(),
            cause: Cause::Seed,
            recorded_at_millis: 0,
        }
    }

    fn query_git(run: &ViewRun, query: &GitQuery) -> GitAnswer {
        let raw = to_bare(query).expect("encode GitQuery");
        let ViewQueryReply::Answer { payload, .. } = run.query(&raw) else {
            panic!("GitView must answer query");
        };
        from_bare(&payload).expect("decode GitAnswer")
    }

    #[test]
    fn git_view_folds_config_head_moves_and_synced_names_artifacts() {
        // Catches GitView name drift, missing SyncedNames::New artifact reads, or dropped tracking/source head tips.
        assert_eq!(GitView::NAME, GIT_VIEW_NAME);

        let head = Symbol::new("project/ichor");
        let tracking = tracking_head_for(head).expect("tracking head");

        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::new(BTreeMap::new())).expect("stage tree");
        let base_commit = batch
            .stage(&Commit { tree, parents: Vec::new(), message: Str::from_static("base\n"), author: None })
            .expect("stage base");
        let tip_commit = batch
            .stage(&Commit { tree, parents: vec![base_commit], message: Str::from_static("tip\n"), author: None })
            .expect("stage tip");

        let base_oid = GitOid::from_bytes([0x11; 20]);
        let tip_oid = GitOid::from_bytes([0x22; 20]);
        let names = GitNames {
            commits: vec![
                NamedCommit { commit: base_commit, oid: base_oid },
                NamedCommit { commit: tip_commit, oid: tip_oid },
            ],
        };
        let names_ref = batch.stage(&names).expect("stage GitNames");
        let names_bytes = to_bytes(&names).expect("encode GitNames");

        let config = GitRemoteConfig {
            head,
            url: Str::from_static("https://example.com/org/ichor.git"),
            remote_branch: Str::from_static("refs/heads/main"),
            secret_name: Some(Str::from_static("git/ichor")),
            author_name: Str::from_static("Ada Lovelace"),
            author_email: Str::from_static("ada@example.com"),
            link_policy: GitLinkPolicy::Refuse,
        };

        let mut run = ViewRun::new::<GitView>();
        let entries = vec![
            entry_of(1, &GitRemoteConfigured { config: config.clone() }),
            entry_of(2, &Head::<Commit>::new(tracking).move_to(tip_commit).into_event()),
            entry_of(3, &Head::<Commit>::new(head).move_to(tip_commit).into_event()),
            entry_of(
                4,
                &GitSynced {
                    direction: GitSyncDirection::Pull,
                    head,
                    remote_oid: tip_oid,
                    bloomery_commit: tip_commit,
                    updated: true,
                    names: SyncedNames::New(names_ref),
                },
            ),
        ];

        let step = run.fold_batch(entries);
        let ViewFoldStep::Read(digests) = step else {
            panic!("expected ViewFoldStep::Read for SyncedNames::New, got {step:?}");
        };
        assert_eq!(digests, vec![names_ref.erase()]);

        let resumed = run.resume(ViewFoldResume::Artifacts(vec![Some(names_bytes)]));
        assert_eq!(resumed, ViewFoldStep::Done);

        let GitAnswer::All { remotes } = query_git(&run, &GitQuery::All) else {
            panic!("expected All answer");
        };
        assert_eq!(remotes.len(), 1);
        assert_eq!(remotes[0].config, config);
        assert_eq!(
            remotes[0].sync,
            GitSyncState::Synced {
                direction: GitSyncDirection::Pull,
                remote_oid: tip_oid,
                bloomery_commit: GitHeadTip::At(tip_commit),
                updated: true,
            }
        );

        let GitAnswer::Head(state) = query_git(&run, &GitQuery::Head(head)) else {
            panic!("expected Head answer");
        };
        assert_eq!(state.tip, GitHeadTip::At(tip_commit));
        assert!(!state.names.may_miss());
        assert_eq!(state.names.named(base_oid).collect::<Vec<_>>(), vec![base_commit]);
        assert_eq!(state.names.named(tip_oid).collect::<Vec<_>>(), vec![tip_commit]);

        assert_eq!(run.fold_batch(vec![entry_of(5, &GitRemoteRemoved { head })]), ViewFoldStep::Done);
        let GitAnswer::All { remotes: after_remove } = query_git(&run, &GitQuery::All) else {
            panic!("expected All answer");
        };
        assert!(after_remove.is_empty());

        let GitAnswer::Head(removed_state) = query_git(&run, &GitQuery::Head(head)) else {
            panic!("expected Head answer");
        };
        assert_eq!(removed_state.remote, GitRemoteBinding::Unconfigured);
        assert_eq!(removed_state.names.named(base_oid).collect::<Vec<_>>(), vec![base_commit]);
    }
}
