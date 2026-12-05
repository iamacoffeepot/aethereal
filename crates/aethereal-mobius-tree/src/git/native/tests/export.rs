//! [`export_tree`] and [`export_commit`] into a bare repository, read back through a clone.

use super::fixture::{
    Scratch, exists, git, is_executable, read_file, read_link, stored_file, write_executable, write_file, write_link,
};
use crate::git::{ExportCommitOptions, GitError, GitOid, export_commit, export_tree, import_commit};
use crate::{
    Commit, CommitWrite, MemoryStore, Node, SymlinkTarget, Tree, TreePath, TreeWrite, move_entry, remove, write,
};
use aethereal_data::Str;
use std::vec;
use std::vec::Vec;

fn path(text: &str) -> TreePath {
    let Ok(path) = TreePath::parse(text) else {
        panic!("{text:?} is a path");
    };
    path
}

fn oid(text: &str) -> GitOid {
    let Ok(oid) = GitOid::parse(text) else {
        panic!("{text:?} is an object name");
    };
    oid
}

#[test]
fn a_commit_edited_in_a_store_round_trips_through_a_bare_repository() {
    // Catches an export that loses a mode (an executable written as a file, a link as a file of its target), writes
    // the tree in an order or with a mode `git mktree` reads differently, so an unchanged import exports as another
    // tree; drops the message's bytes or the author; or takes the parent, date, or identity from anywhere but what it
    // was handed.
    let scratch = Scratch::new("export-round-trip");
    let source = scratch.repository("source");
    write_file(&source, "README.md", b"readme\n");
    write_executable(&source, "bin/run", b"#!/bin/sh\necho run\n");
    write_file(&source, "src/lib.rs", b"lib\n");
    write_link(&source, "docs/link", "../README.md");
    git(&source, &["add", "."]);
    git(&source, &["commit", "-q", "-m", "first"]);
    let first = git(&source, &["rev-parse", "HEAD"]);
    let bare = scratch.bare("bare.git");
    git(&source, &["push", "-q", bare.to_str().unwrap_or_default(), "main"]);

    let mut store = MemoryStore::new();
    let Ok(imported) = import_commit(&source, "main", &mut store, vec![]) else {
        panic!("the commit is imported");
    };
    let exported_tree = export_tree(&bare, imported.tree, &store);
    let Ok(exported_tree) = exported_tree else {
        panic!("the imported tree is exported: {exported_tree:?}");
    };
    assert_eq!(exported_tree.as_str(), git(&bare, &["rev-parse", "main^{tree}"]));

    let new = stored_file(&mut store, b"new\n");
    let Ok(target) = SymlinkTarget::parse("../tools/run") else {
        panic!("a relative target is a target");
    };
    let edited = write(&mut store, imported.tree, &path("src/new.rs"), new)
        .and_then(|root| remove(&mut store, root, &path("README.md")))
        .and_then(|removed| move_entry(&mut store, removed.root, &path("bin/run"), &path("tools/run")))
        .and_then(|root| write(&mut store, root, &path("docs/link"), Node::Symlink(target)));
    let Ok(edited) = edited else {
        panic!("the tree is edited: {edited:?}");
    };
    let commit = Commit {
        tree: edited,
        parents: vec![imported.commit],
        message: Str::from_static("edit the tree\n\nwith a body\n"),
        author: Some(Str::from_static("Ada Lovelace <ada@example.org>")),
    };
    let Ok(commit) = store.write_commit(&commit) else {
        panic!("the commit is written");
    };

    let options = ExportCommitOptions {
        parents: vec![oid(&first)],
        recorded_at_millis: 1_700_000_123_456,
        update_ref: Some(Str::from_static("refs/heads/main")),
    };
    let exported = export_commit(&bare, commit, &store, &options);
    let Ok(exported) = exported else {
        panic!("the commit is exported: {exported:?}");
    };
    assert_eq!(exported.as_str(), git(&bare, &["rev-parse", "main"]));

    git(&scratch.path(""), &["clone", "-q", "bare.git", "clone"]);
    let clone = scratch.path("clone");
    assert_eq!(read_file(&clone, "src/new.rs"), b"new\n");
    assert_eq!(read_file(&clone, "src/lib.rs"), b"lib\n");
    assert!(!exists(&clone, "README.md"));
    assert!(!exists(&clone, "bin"));
    assert!(is_executable(&clone, "tools/run"));
    assert_eq!(read_file(&clone, "tools/run"), b"#!/bin/sh\necho run\n");
    assert_eq!(read_link(&clone, "docs/link"), "../tools/run");

    let shown =
        git(&clone, &["show", "-s", "-z", "--format=%an%x00%ae%x00%at%x00%cn%x00%ce%x00%ct%x00%P%x00%B", "HEAD"]);
    let fields: Vec<&str> = shown.trim_end_matches('\0').split('\0').collect();
    let expected = [
        "Ada Lovelace",
        "ada@example.org",
        "1700000123",
        "Ada Lovelace",
        "ada@example.org",
        "1700000123",
        first.as_str(),
        "edit the tree\n\nwith a body\n",
    ];
    assert_eq!(fields, expected);
}

#[test]
fn a_commit_with_no_author_exports_as_the_default_and_a_ref_read_as_an_option_is_refused() {
    // Catches an export that falls back on the ambient user's identity, which differs from host to host, and a ref
    // passed through unchecked, which `git update-ref` would read as an option.
    let scratch = Scratch::new("export-defaults");
    let bare = scratch.bare("bare.git");
    let mut store = MemoryStore::new();
    let file = stored_file(&mut store, b"a");
    let Ok(empty) = store.write_tree(&Tree::empty()) else {
        panic!("the empty tree is written");
    };
    let Ok(tree) = write(&mut store, empty, &path("a"), file) else {
        panic!("a file is written");
    };
    let commit = Commit { tree, parents: vec![], message: Str::from_static("root"), author: None };
    let Ok(commit) = store.write_commit(&commit) else {
        panic!("the commit is written");
    };

    let options = ExportCommitOptions { parents: vec![], recorded_at_millis: 0, update_ref: None };
    let Ok(exported) = export_commit(&bare, commit, &store, &options) else {
        panic!("the commit is exported");
    };
    let shown = git(&bare, &["show", "-s", "--format=%an <%ae> %at %P|%B", exported.as_str()]);
    assert_eq!(shown, "Mobius <mobius@local> 0 |root");

    let options = ExportCommitOptions { update_ref: Some(Str::from_static("--stdin")), ..options };
    let refused = export_commit(&bare, commit, &store, &options);
    assert!(matches!(refused, Err(GitError::Argument { name: "ref", .. })), "{refused:?}");
}
