//! [`import_tree`] and [`import_commit`] against real repositories.

use super::fixture::{AUTHOR, Scratch, bytes_of, git, git_with_input, write_executable, write_file, write_link};
use crate::git::{GitError, LsTreeError, import_commit, import_tree};
use crate::{CommitRead, MemoryStore, Node, PathError, Tree, TreePath, TreeWrite, lookup};
use aethereal_mobius_journal::Ref;
use std::vec;

fn path(text: &str) -> TreePath {
    let Ok(path) = TreePath::parse(text) else {
        panic!("{text:?} is a path");
    };
    path
}

fn at(store: &MemoryStore, root: Ref<Tree>, at: &str) -> Option<Node> {
    let Ok(node) = lookup(store, root, &path(at)) else {
        panic!("{at} is looked up");
    };
    node
}

#[test]
fn an_import_reads_every_tracked_entry_as_its_node_and_nothing_untracked() {
    // Catches an executable imported as a file, a link imported as a file of its target's bytes, a nested directory
    // flattened or lost, and an import that reads the work tree rather than the commit, taking in ignored and untracked
    // files.
    let scratch = Scratch::new("import-entries");
    let repo = scratch.repository("source");
    write_file(&repo, "README.md", b"readme\n");
    write_executable(&repo, "bin/run", b"#!/bin/sh\n");
    write_file(&repo, "src/a/b/deep.rs", b"deep\n");
    write_link(&repo, "docs/readme", "../README.md");
    write_file(&repo, ".gitignore", b"target/\n");
    git(&repo, &["add", "README.md", "bin", "src", "docs", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "first\n\nwith a body"]);
    write_file(&repo, "target/out.o", b"built\n");
    write_file(&repo, "notes.txt", b"untracked\n");
    write_file(&repo, "README.md", b"changed but not committed\n");

    let mut store = MemoryStore::new();
    let Ok(imported) = import_commit(&repo, "HEAD", &mut store, vec![]) else {
        panic!("the commit is imported");
    };

    assert_eq!(imported.oid.as_str(), git(&repo, &["rev-parse", "HEAD"]));
    let readme = at(&store, imported.tree, "README.md");
    assert!(matches!(readme, Some(Node::File(_))), "{readme:?}");
    assert_eq!(readme.map(|node| bytes_of(&store, &node)), Some(b"readme\n".to_vec()));
    let run = at(&store, imported.tree, "bin/run");
    assert!(matches!(run, Some(Node::Executable(_))), "{run:?}");
    assert_eq!(run.map(|node| bytes_of(&store, &node)), Some(b"#!/bin/sh\n".to_vec()));
    let deep = at(&store, imported.tree, "src/a/b/deep.rs").map(|node| bytes_of(&store, &node));
    assert_eq!(deep, Some(b"deep\n".to_vec()));
    let Some(Node::Symlink(target)) = at(&store, imported.tree, "docs/readme") else {
        panic!("the link is imported as a link");
    };
    assert_eq!(target.as_str(), "../README.md");
    assert_eq!(at(&store, imported.tree, "target"), None);
    assert_eq!(at(&store, imported.tree, "notes.txt"), None);

    let Ok(commit) = store.read_commit(imported.commit) else {
        panic!("the commit is in the store");
    };
    assert_eq!(commit.tree, imported.tree);
    assert!(commit.parents.is_empty());
    assert_eq!(commit.message.as_str(), "first\n\nwith a body\n");
    assert_eq!(commit.author.as_deref(), Some(AUTHOR));
}

#[test]
fn an_empty_commit_imports_the_empty_tree() {
    // Catches an import that needs at least one entry, failing on an empty listing or writing no root.
    let scratch = Scratch::new("import-empty");
    let repo = scratch.repository("source");
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "nothing yet"]);

    let mut store = MemoryStore::new();
    let Ok(imported) = import_tree(&repo, "main", &mut store) else {
        panic!("the empty commit is imported");
    };
    assert_eq!(store.write_tree(&Tree::empty()), Ok(imported.tree));
}

#[test]
fn a_submodule_is_refused_naming_its_path() {
    // Catches a gitlink imported as an empty directory or a file, losing the submodule without a word.
    let scratch = Scratch::new("import-gitlink");
    let repo = scratch.repository("source");
    write_file(&repo, "a.txt", b"a\n");
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["update-index", "--add", "--cacheinfo", &["160000,", &head, ",vendor/lib"].concat()]);
    git(&repo, &["commit", "-q", "-m", "a submodule"]);

    let imported = import_tree(&repo, "HEAD", &mut MemoryStore::new());
    let Err(GitError::Entry(LsTreeError::Mode { path, mode })) = imported else {
        panic!("the gitlink is refused: {imported:?}");
    };
    assert_eq!((path.as_str(), mode.as_str()), ("vendor/lib", "160000"));
}

#[test]
fn a_link_that_leaves_the_tree_is_refused_naming_its_path() {
    // Catches a link's target taken unchecked, so a tree holds a link to an absolute host path that a checkout of it
    // would follow.
    let scratch = Scratch::new("import-absolute-link");
    let repo = scratch.repository("source");
    let blob = git_with_input(&repo, &["hash-object", "-w", "--stdin"], b"/etc/passwd");
    git(&repo, &["update-index", "--add", "--cacheinfo", &["120000,", &blob, ",escape"].concat()]);
    git(&repo, &["commit", "-q", "-m", "an absolute link"]);

    let imported = import_tree(&repo, "HEAD", &mut MemoryStore::new());
    let Err(GitError::Symlink { path, target, error }) = imported else {
        panic!("the link is refused: {imported:?}");
    };
    assert_eq!((path.as_str(), target.as_str(), error), ("escape", "/etc/passwd", PathError::Absolute));
}

#[test]
fn a_revision_git_would_read_as_an_option_is_refused() {
    // Catches a revision passed through unchecked, so `--output=<file>` makes `git rev-parse` write a file.
    let scratch = Scratch::new("import-option");
    let repo = scratch.repository("source");
    let imported = import_tree(&repo, "--output=written", &mut MemoryStore::new());
    assert!(matches!(imported, Err(GitError::Argument { name: "revision", .. })), "{imported:?}");
    assert!(!scratch.path("source/written").exists());
}
