//! [`export_diff`] into checkouts.

use super::fixture::{
    Scratch, git, is_executable, read_file, read_link, stored_file, write_executable, write_file, write_link,
};
use crate::git::{
    ChangeStatus, ExportCommitOptions, ExportedChange, GitError, GitOid, export_commit, export_diff, import_commit,
};
use crate::{Commit, CommitWrite, MemoryStore, Node, SymlinkTarget, Tree, TreePath, TreeWrite, lookup, remove, write};
use aethereal_data::Str;
use aethereal_mobius_journal::Ref;
use std::vec;
use std::vec::Vec;

fn path(text: &str) -> TreePath {
    let Ok(path) = TreePath::parse(text) else {
        panic!("{text:?} is a path");
    };
    path
}

fn link(target: &str) -> Node {
    let Ok(target) = SymlinkTarget::parse(target) else {
        panic!("{target:?} is a target");
    };
    Node::Symlink(target)
}

/// `root` with `node` written at `at`.
fn written(store: &mut MemoryStore, root: Ref<Tree>, at: &str, node: Node) -> Ref<Tree> {
    let Ok(root) = write(store, root, &path(at), node) else {
        panic!("{at} is written");
    };
    root
}

/// `root` without what is at `at`.
fn removed(store: &mut MemoryStore, root: Ref<Tree>, at: &str) -> Ref<Tree> {
    let Ok(removed) = remove(store, root, &path(at)) else {
        panic!("{at} is removed");
    };
    removed.root
}

/// The node at `at`, which is there.
fn node_at(store: &MemoryStore, root: Ref<Tree>, at: &str) -> Node {
    let Ok(Some(node)) = lookup(store, root, &path(at)) else {
        panic!("{at} is in the tree");
    };
    node
}

#[test]
fn a_diff_applied_to_a_checkout_leaves_it_clean_against_the_exported_commit() {
    // Catches a change applied in an order that fails or loses work (a file written before the directory in its way
    // is emptied, a directory removed before what it held), a mode change written as content alone, a link written
    // through rather than replaced, and a change reported other than as the diff gives it.
    let scratch = Scratch::new("checkout-diff");
    let source = scratch.repository("source");
    write_file(&source, "a.txt", b"a\n");
    write_executable(&source, "tool.sh", b"#!/bin/sh\n");
    write_file(&source, "keep.txt", b"keep\n");
    write_link(&source, "link", "a.txt");
    write_file(&source, "dir/x.txt", b"x\n");
    write_file(&source, "dir/sub/y.txt", b"y\n");
    write_file(&source, "grows", b"grows\n");
    git(&source, &["add", "."]);
    git(&source, &["commit", "-q", "-m", "first"]);
    git(&scratch.path(""), &["clone", "-q", "source", "checkout"]);
    let checkout = scratch.path("checkout");

    let mut store = MemoryStore::new();
    let Ok(imported) = import_commit(&source, "HEAD", &mut store, vec![]) else {
        panic!("the commit is imported");
    };
    let from = imported.tree;
    let changed = stored_file(&mut store, b"a, changed\n");
    let mut to = written(&mut store, from, "a.txt", changed);
    let Node::Executable(tool) = node_at(&store, from, "tool.sh") else {
        panic!("tool.sh is executable");
    };
    to = written(&mut store, to, "tool.sh", Node::File(tool));
    let Node::File(keep) = node_at(&store, from, "keep.txt") else {
        panic!("keep.txt is a file");
    };
    to = written(&mut store, to, "keep.txt", Node::Executable(keep));
    to = written(&mut store, to, "link", link("grows/inner.txt"));
    to = removed(&mut store, to, "dir");
    let dir_file = stored_file(&mut store, b"dir is a file now\n");
    to = written(&mut store, to, "dir", dir_file);
    to = removed(&mut store, to, "grows");
    let inner = stored_file(&mut store, b"inner\n");
    to = written(&mut store, to, "grows/inner.txt", inner);
    let new = stored_file(&mut store, b"new\n");
    to = written(&mut store, to, "new.txt", new);
    to = written(&mut store, to, "newlink", link("a.txt"));

    let applied = export_diff(from, to, &store, &checkout);
    let Ok(applied) = applied else {
        panic!("the diff is applied: {applied:?}");
    };
    let change = |status, at| ExportedChange { status, path: path(at) };
    let expected = [
        change(ChangeStatus::Modified, "a.txt"),
        change(ChangeStatus::Modified, "dir"),
        change(ChangeStatus::Removed, "dir/sub"),
        change(ChangeStatus::Removed, "dir/sub/y.txt"),
        change(ChangeStatus::Removed, "dir/x.txt"),
        change(ChangeStatus::Modified, "grows"),
        change(ChangeStatus::Added, "grows/inner.txt"),
        change(ChangeStatus::Modified, "keep.txt"),
        change(ChangeStatus::Modified, "link"),
        change(ChangeStatus::Added, "new.txt"),
        change(ChangeStatus::Added, "newlink"),
        change(ChangeStatus::Modified, "tool.sh"),
    ];
    assert_eq!(applied, expected);
    assert_eq!(read_file(&checkout, "dir"), b"dir is a file now\n");
    assert_eq!(read_link(&checkout, "link"), "grows/inner.txt");
    assert!(is_executable(&checkout, "keep.txt"));
    assert!(!is_executable(&checkout, "tool.sh"));

    // The tree is committed onto the checkout's branch and the index reset to it: what the checkout holds must then
    // be exactly that commit, every mode and link included.
    let commit = Commit { tree: to, parents: vec![imported.commit], message: Str::from_static("edit"), author: None };
    let Ok(commit) = store.write_commit(&commit) else {
        panic!("the commit is written");
    };
    let Ok(parent) = GitOid::parse(imported.oid.as_str()) else {
        panic!("the imported commit has an object name");
    };
    let options = ExportCommitOptions {
        parents: vec![parent],
        recorded_at_millis: 1_700_000_000_000,
        update_ref: Some(Str::from_static("refs/heads/main")),
    };
    let exported = export_commit(&checkout, commit, &store, &options);
    assert!(exported.is_ok(), "the commit is exported: {exported:?}");
    git(&checkout, &["reset", "-q"]);
    assert_eq!(git(&checkout, &["status", "--porcelain", "--untracked-files=all"]), "");
    assert_eq!(git(&checkout, &["diff", "HEAD"]), "");
    let changed_paths = git(&checkout, &["diff", "--name-status", "HEAD~1", "HEAD"]);
    assert!(changed_paths.lines().count() > 1, "{changed_paths}");
}

#[test]
fn a_link_in_the_checkout_is_never_written_through() {
    // Catches a path joined and written without checking what it passes through, so a directory the checkout holds
    // as a link to elsewhere has a file outside the checkout removed and rewritten.
    let scratch = Scratch::new("checkout-escape");
    let outside = scratch.path("outside");
    write_file(&outside, "x.txt", b"outside\n");
    let checkout = scratch.path("checkout");
    write_link(&checkout, "dir", "../outside");

    let mut store = MemoryStore::new();
    let Ok(empty) = store.write_tree(&Tree::empty()) else {
        panic!("the empty tree is written");
    };
    let before = stored_file(&mut store, b"x\n");
    let from = written(&mut store, empty, "dir/x.txt", before);
    let after = stored_file(&mut store, b"changed\n");
    let to = written(&mut store, from, "dir/x.txt", after);

    let applied = export_diff(from, to, &store, &checkout);
    let Err(GitError::OutsideCheckout { path: refused }) = applied else {
        panic!("the write through the link is refused: {applied:?}");
    };
    assert_eq!(refused, checkout.join("dir"));
    assert_eq!(read_file(&outside, "x.txt"), b"outside\n");
}

#[test]
fn a_removed_directory_keeps_what_git_does_not_track_and_an_added_file_never_overwrites() {
    // Catches a removal that deletes a directory whole, taking untracked work with it, and an addition that writes
    // over a file it was not told was there.
    let scratch = Scratch::new("checkout-untracked");
    let checkout = scratch.path("checkout");
    write_file(&checkout, "dir/tracked.txt", b"tracked\n");
    write_file(&checkout, "dir/notes.txt", b"untracked\n");
    write_file(&checkout, "new.txt", b"untracked\n");

    let mut store = MemoryStore::new();
    let Ok(empty) = store.write_tree(&Tree::empty()) else {
        panic!("the empty tree is written");
    };
    let tracked = stored_file(&mut store, b"tracked\n");
    let from = written(&mut store, empty, "dir/tracked.txt", tracked);
    let to = removed(&mut store, from, "dir");
    let Ok(applied) = export_diff(from, to, &store, &checkout) else {
        panic!("the removal is applied");
    };
    let statuses: Vec<ChangeStatus> = applied.iter().map(|change| change.status).collect();
    assert_eq!(statuses, [ChangeStatus::Removed, ChangeStatus::Removed]);
    assert_eq!(read_file(&checkout, "dir/notes.txt"), b"untracked\n");
    assert!(!checkout.join("dir/tracked.txt").exists());

    let new = stored_file(&mut store, b"new\n");
    let added = written(&mut store, to, "new.txt", new);
    let refused = export_diff(to, added, &store, &checkout);
    assert!(matches!(refused, Err(GitError::Occupied { .. })), "{refused:?}");
    assert_eq!(read_file(&checkout, "new.txt"), b"untracked\n");
}
