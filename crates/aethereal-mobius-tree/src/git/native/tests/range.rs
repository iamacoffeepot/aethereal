//! [`export_range`] of forks and merges into bare repositories.

use super::fixture::{Scratch, git, sorted_lines, stored_file};
use crate::git::{
    ExportCommitOptions, ExportRangeOptions, ExportedRange, GitError, GitOid, export_commit, export_range,
};
use crate::{Commit, CommitRead, CommitWrite, MemoryStore, Tree, TreePath, TreeWrite, commit_range, write};
use aethereal_data::Str;
use aethereal_mobius_journal::Ref;
use core::iter;
use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;
use std::{format, vec};

/// The branch each export moves.
const MAIN: Str = Str::from_static("refs/heads/main");

/// A history that forks and merges back, each commit adding a file named for it:
///
/// ```text
/// root ── main ──────────── merge ── after
///    └─── side ── side more ──┘
/// ```
struct History {
    store: MemoryStore,
    root: Ref<Commit>,
    main: Ref<Commit>,
    side: Ref<Commit>,
    side_more: Ref<Commit>,
    merge: Ref<Commit>,
    after: Ref<Commit>,
}

impl History {
    fn new() -> Self {
        let mut store = MemoryStore::new();
        let Ok(empty) = store.write_tree(&Tree::empty()) else {
            panic!("the empty tree is written");
        };
        let root = commit(&mut store, empty, "root", &[]);
        let base = tree_of(&store, root);
        let main = commit(&mut store, base, "main", &[root]);
        let side = commit(&mut store, base, "side", &[root]);
        let base = tree_of(&store, side);
        let side_more = commit(&mut store, base, "side-more", &[side]);
        let merged = tree_of(&store, main);
        let merged = add_file(&mut store, merged, "side");
        let merged = add_file(&mut store, merged, "side-more");
        let merge = commit(&mut store, merged, "merge", &[main, side_more]);
        let base = tree_of(&store, merge);
        let after = commit(&mut store, base, "after", &[merge]);
        Self { store, root, main, side, side_more, merge, after }
    }
}

fn add_file(store: &mut MemoryStore, tree: Ref<Tree>, name: &str) -> Ref<Tree> {
    let file = stored_file(store, format!("{name}\n").as_bytes());
    let Ok(path) = TreePath::parse(name) else {
        panic!("{name} is a path");
    };
    let Ok(tree) = write(store, tree, &path, file) else {
        panic!("{name} is written");
    };
    tree
}

/// Commits `tree` with a file named `message` added, on `parents`.
fn commit(store: &mut MemoryStore, tree: Ref<Tree>, message: &'static str, parents: &[Ref<Commit>]) -> Ref<Commit> {
    let tree = add_file(store, tree, message);
    let commit = Commit { tree, parents: parents.into(), message: Str::from_static(message), author: None };
    let Ok(commit) = store.write_commit(&commit) else {
        panic!("{message} is committed");
    };
    commit
}

fn tree_of(store: &MemoryStore, commit: Ref<Commit>) -> Ref<Tree> {
    let Ok(commit) = store.read_commit(commit) else {
        panic!("the commit is in the store");
    };
    commit.tree
}

/// Each commit of `exported` and its Git commit.
fn oids(exported: &ExportedRange) -> BTreeMap<Ref<Commit>, GitOid> {
    exported.commits.iter().map(|each| (each.commit, each.oid.clone())).collect()
}

#[test]
fn a_forked_and_merged_history_keeps_its_shape_and_its_parents_order() {
    // Catches commits exported child before parent, a merge whose parents are written in another order (so Git's
    // first-parent history follows the side branch), a parent dropped, and a ref left behind the tip.
    let history = History::new();
    let scratch = Scratch::new("range-whole");
    let bare = scratch.bare("bare.git");
    let options =
        ExportRangeOptions { git_base_oid: None, recorded_at_millis: 1_700_000_000_000, update_ref: Some(MAIN) };
    let exported = export_range(&bare, None, history.after, &history.store, &options);
    let Ok(exported) = exported else {
        panic!("the history is exported: {exported:?}");
    };

    let range = commit_range(&history.store, None, history.after).unwrap_or_default();
    assert_eq!(exported.commits.iter().map(|each| each.commit).collect::<Vec<_>>(), range);
    let oids = oids(&exported);
    let oid = |commit: Ref<Commit>| oids.get(&commit).map_or_else(String::new, |oid| String::from(oid.as_str()));
    assert_eq!(exported.tip.as_str(), oid(history.after));
    assert_eq!(git(&bare, &["rev-parse", "main"]), oid(history.after));

    let parents = [
        (history.root, vec![]),
        (history.main, vec![history.root]),
        (history.side, vec![history.root]),
        (history.side_more, vec![history.side]),
        (history.merge, vec![history.main, history.side_more]),
        (history.after, vec![history.merge]),
    ];
    let expected: Vec<String> = parents
        .iter()
        .map(|(commit, parents)| {
            iter::once(oid(*commit)).chain(parents.iter().map(|parent| oid(*parent))).collect::<Vec<_>>().join(" ")
        })
        .collect();
    assert_eq!(sorted_lines(&git(&bare, &["rev-list", "--parents", "main"])), sorted_lines(&expected.join("\n")));
    assert_eq!(git(&bare, &["rev-parse", "main~1^1"]), oid(history.main));
    assert_eq!(git(&bare, &["rev-parse", "main~1^2"]), oid(history.side_more));

    let listed = git(&bare, &["ls-tree", "--name-only", "main"]);
    assert_eq!(sorted_lines(&listed), ["after", "main", "merge", "root", "side", "side-more"]);
    assert_eq!(git(&bare, &["show", "main:side-more"]), "side-more");
}

#[test]
fn a_range_on_a_base_is_written_onto_the_git_commit_the_base_stands_for() {
    // Catches a range that writes its base again, or roots the commits after it on nothing, and a base and its Git
    // commit taken apart.
    let history = History::new();
    let scratch = Scratch::new("range-base");
    let bare = scratch.bare("bare.git");
    let options = ExportCommitOptions { parents: vec![], recorded_at_millis: 0, update_ref: None };
    let Ok(root) = export_commit(&bare, history.root, &history.store, &options) else {
        panic!("the root is exported");
    };

    let mismatched = ExportRangeOptions { git_base_oid: None, recorded_at_millis: 0, update_ref: None };
    let refused = export_range(&bare, Some(history.root), history.after, &history.store, &mismatched);
    assert!(matches!(refused, Err(GitError::BaseMismatch)), "{refused:?}");

    let options =
        ExportRangeOptions { git_base_oid: Some(root.clone()), recorded_at_millis: 0, update_ref: Some(MAIN) };
    let Ok(exported) = export_range(&bare, Some(history.root), history.after, &history.store, &options) else {
        panic!("the range is exported");
    };
    assert_eq!(exported.commits.len(), 5);
    let oids = oids(&exported);
    assert!(!oids.contains_key(&history.root));
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]), "6");
    let main = oids.get(&history.main).map(GitOid::as_str).unwrap_or_default();
    assert_eq!(git(&bare, &["rev-parse", &format!("{main}^")]), root.as_str());
    let side = oids.get(&history.side).map(GitOid::as_str).unwrap_or_default();
    assert_eq!(git(&bare, &["rev-parse", &format!("{side}^")]), root.as_str());
}

#[test]
fn a_parent_older_than_the_base_is_refused_not_dropped() {
    // Catches a parent with no Git commit left out of the commit written, so the side branch's first commit is
    // written as a root and the merge history it came from is lost.
    let history = History::new();
    let scratch = Scratch::new("range-unexported");
    let bare = scratch.bare("bare.git");
    let options = ExportCommitOptions { parents: vec![], recorded_at_millis: 0, update_ref: None };
    let Ok(main) = export_commit(&bare, history.main, &history.store, &options) else {
        panic!("main is exported");
    };

    let options = ExportRangeOptions { git_base_oid: Some(main), recorded_at_millis: 0, update_ref: None };
    let refused = export_range(&bare, Some(history.main), history.after, &history.store, &options);
    let Err(GitError::Unexported { commit }) = refused else {
        panic!("the side branch's root is refused: {refused:?}");
    };
    assert_eq!(commit, history.root);
}
