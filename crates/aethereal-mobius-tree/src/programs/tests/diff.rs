//! `DiffTrees`, run over a stock.

use super::{Builder, Sample, Stock, symlink};
use crate::programs::{DiffTrees, DiffTreesInput};
use crate::samples::path;
use crate::{Node, TreeChange};
use alloc::vec;
use alloc::vec::Vec;

#[test]
fn additions_modifications_removals_and_mode_changes_are_reported_in_walk_order() {
    // Catches a change the program loses between the diff and its result, and an executable bit or a kind changed
    // that is not reported.
    let mut built = Builder::new();
    let (readme, modified, run) = (built.file(b"readme"), built.file(b"changed"), built.executable(b"run"));
    let (plain_run, added) = (built.file(b"run"), built.file(b"added"));
    let base =
        built.directory([("README.md", readme.clone()), ("link", symlink("README.md")), ("run.sh", run.clone())]);
    let target =
        built.directory([("README.md", modified.clone()), ("new.txt", added.clone()), ("run.sh", plain_run.clone())]);

    let changes = vec![
        TreeChange::Modified { path: path("README.md"), from: readme, to: modified },
        TreeChange::Removed { path: path("link"), node: symlink("README.md") },
        TreeChange::Added { path: path("new.txt"), node: added },
        TreeChange::Modified { path: path("run.sh"), from: run, to: plain_run },
    ];
    let diffed = Stock::of(&built.into_batch()).run::<DiffTrees>(&DiffTreesInput { base, target });
    assert_eq!(diffed.map(|diffed| diffed.changes), Ok(changes));
}

#[test]
fn a_subtree_both_trees_hold_is_never_read() {
    // Catches a program that fetches both trees whole before diffing, so a one-file change reads everything, and one
    // that reads anything at all for two equal trees.
    let sample = Sample::new();
    let mut built = Builder::new();
    let changed = built.file(b"readme, changed");
    let root = built.directory([
        ("README.md", changed),
        ("docs", Node::Directory(sample.docs)),
        ("link", symlink("README.md")),
        ("run.sh", Node::Executable(super::blob_of(b"run"))),
        ("src", Node::Directory(sample.src)),
    ]);
    let mut stock = sample.stock();
    stock.keep(&built.into_batch());

    let diffed = stock.run::<DiffTrees>(&DiffTreesInput { base: sample.root, target: root });
    assert_eq!(diffed.map(|diffed| diffed.changes.len()), Ok(1));
    let mut read = vec![sample.root.digest(), root.digest()];
    read.sort_unstable();
    assert_eq!(stock.rounds(), [read]);

    let same = stock.run::<DiffTrees>(&DiffTreesInput { base: sample.root, target: sample.root });
    assert_eq!(same.map(|same| same.changes), Ok(Vec::new()));
    assert_eq!(stock.rounds(), Vec::<Vec<_>>::new());
}

#[test]
fn a_directory_only_one_side_holds_is_read_and_reported_whole() {
    // Catches a program that fetches only the directories both trees hold, so the diff of a directory added, removed,
    // or replaced by a file cannot read what it holds and fails.
    let sample = Sample::new();
    let mut built = Builder::new();
    let notes = built.file(b"notes");
    let target = built.directory([("docs", notes), ("tools", Node::Directory(sample.src))]);
    let mut stock = sample.stock();
    stock.keep(&built.into_batch());

    let diffed = stock.run::<DiffTrees>(&DiffTreesInput { base: sample.root, target });
    let paths: Vec<_> =
        diffed.map(|diffed| diffed.changes.iter().map(|change| change.path().clone()).collect()).unwrap_or_default();
    let walk = [
        "README.md",
        "docs",
        "docs/guide.md",
        "link",
        "run.sh",
        "src",
        "src/lib.rs",
        "src/text",
        "src/text/name.rs",
        "tools",
        "tools/lib.rs",
        "tools/text",
        "tools/text/name.rs",
    ];
    assert_eq!(paths, walk.map(path));
    assert_eq!(stock.rounds().len(), 3, "a level of both trees is read in each round");
}
