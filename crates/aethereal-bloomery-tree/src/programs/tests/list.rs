//! `ListTree`, run over a stock.

use super::{Sample, blob_of, symlink};
use crate::Node;
use crate::programs::{ListTree, ListTreeInput, ListedEntry};
use crate::samples::path;
use aethereal_data::{Str, text};
use alloc::vec;
use alloc::vec::Vec;

/// The entry at `at`, holding `node`.
fn entry(at: &str, node: Node) -> ListedEntry {
    ListedEntry { path: path(at), node }
}

/// The paths `ListTree` lists in the sample, from `at`, recursive or not.
fn paths(sample: &Sample, at: Option<&str>, recursive: bool) -> Result<Vec<Str>, Str> {
    let input = ListTreeInput { tree: sample.root, path: at.map(path), recursive };
    let listed = sample.stock().run::<ListTree>(&input)?;

    Ok(listed.entries.into_iter().map(|entry| Str::copy_str(&entry.path)).collect())
}

#[test]
fn a_shallow_listing_of_the_root_reads_only_the_root() {
    // Catches a shallow listing that reads, or lists, what is beneath the directories it lists, or that loses a
    // node's kind.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let listed = stock.run::<ListTree>(&ListTreeInput { tree: sample.root, path: None, recursive: false });

    let entries = vec![
        entry("README.md", Node::File(blob_of(b"readme"))),
        entry("docs", Node::Directory(sample.docs)),
        entry("link", symlink("README.md")),
        entry("run.sh", Node::Executable(blob_of(b"run"))),
        entry("src", Node::Directory(sample.src)),
    ];
    assert_eq!(listed.map(|listed| listed.entries), Ok(entries));
    assert_eq!(stock.rounds(), [vec![sample.root.digest()]]);
}

#[test]
fn a_recursive_listing_reads_a_level_at_a_time_and_lists_in_walk_order() {
    // Catches a recursive listing that reads each directory in a round of its own, that stops a level down, or that
    // lists level by level rather than each directory just before what it holds.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let listed = stock.run::<ListTree>(&ListTreeInput { tree: sample.root, path: None, recursive: true });

    let paths: Vec<&str> =
        listed.as_ref().map(|listed| listed.entries.iter().map(|entry| &*entry.path).collect()).unwrap_or_default();
    let walk =
        ["README.md", "docs", "docs/guide.md", "link", "run.sh", "src", "src/lib.rs", "src/text", "src/text/name.rs"];
    assert_eq!(paths, walk);
    let mut second = vec![sample.docs.digest(), sample.src.digest()];
    second.sort_unstable();
    assert_eq!(stock.rounds(), [vec![sample.root.digest()], second, vec![sample.text.digest()]]);
}

#[test]
fn a_subdirectory_lists_its_entries_by_their_paths_from_the_root() {
    // Catches entries named from the directory listed rather than the root, so a path listed cannot be read, and a
    // listing of a file or of nothing that answers as an empty directory.
    let sample = Sample::new();
    assert_eq!(paths(&sample, Some("src"), false), Ok(vec![text!("src/lib.rs"), text!("src/text")]));
    let beneath = vec![text!("src/lib.rs"), text!("src/text"), text!("src/text/name.rs")];
    assert_eq!(paths(&sample, Some("src"), true), Ok(beneath));
    assert_eq!(paths(&sample, Some("src/text"), true), Ok(vec![text!("src/text/name.rs")]));

    assert_eq!(paths(&sample, Some("README.md"), false), Err(text!("README.md is not a directory")));
    assert_eq!(paths(&sample, Some("absent"), true), Err(text!("nothing is at absent")));
}
