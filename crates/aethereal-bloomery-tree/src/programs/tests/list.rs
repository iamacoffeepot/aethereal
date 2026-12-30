//! `ListTree`, run over a stock.

use super::{Sample, listing};
use crate::SymlinkTarget;
use crate::programs::{DirectoryPath, EntryKind, ListTree, ListTreeInput, ListedEntry};
use crate::samples::path;
use aethereal_bloomery_program::decode;
use aethereal_data::{Budget, Schema as _, SchemaNodes, Str, from_json, text};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

/// The entry at `at`, holding `kind`.
fn entry(at: &str, kind: EntryKind) -> ListedEntry {
    ListedEntry { path: path(at), kind }
}

/// Basic `ListTreeInput` with no extra filters.
fn list_input(sample: &Sample, at: Option<&str>, recursive: bool) -> ListTreeInput {
    let path = at.map(|at| DirectoryPath::At(path(at)));

    ListTreeInput { path, recursive: Some(recursive), ..listing(sample.root) }
}

/// The paths `ListTree` lists in the sample, from `at`, recursive or not.
fn paths(sample: &Sample, at: Option<&str>, recursive: bool) -> Result<Vec<Str>, Str> {
    let listed = sample.stock().run::<ListTree>(&list_input(sample, at, recursive))?;

    Ok(listed.entries.into_iter().map(|entry| Str::copy_str(&entry.path)).collect())
}

#[test]
fn a_shallow_listing_of_the_root_reads_only_the_root() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let listed = stock.run::<ListTree>(&list_input(&sample, None, false));

    let Ok(target) = SymlinkTarget::parse("README.md") else {
        panic!("a valid symlink target");
    };
    let entries = vec![
        entry("README.md", EntryKind::File),
        entry("docs", EntryKind::Directory),
        entry("link", EntryKind::Symlink { target }),
        entry("run.sh", EntryKind::Executable),
        entry("src", EntryKind::Directory),
    ];
    let Ok(listed) = listed else {
        panic!("shallow listing succeeds");
    };
    assert_eq!(listed.entries, entries);
    assert_eq!((listed.total_seen, listed.truncated), (5, false));
    assert_eq!(stock.rounds(), [vec![sample.root.digest()]]);
}

#[test]
fn a_recursive_listing_reads_a_level_at_a_time_and_supports_depth_glob_and_entry_caps() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let listed = stock.run::<ListTree>(&list_input(&sample, None, true));

    let got: Vec<&str> =
        listed.as_ref().map_or_else(|_| Vec::new(), |out| out.entries.iter().map(|e| e.path.as_str()).collect());
    assert_eq!(
        got,
        ["README.md", "docs", "docs/guide.md", "link", "run.sh", "src", "src/lib.rs", "src/text", "src/text/name.rs"]
    );
    let mut level_one = vec![sample.docs.digest(), sample.src.digest()];
    level_one.sort_unstable();
    assert_eq!(stock.rounds(), vec![vec![sample.root.digest()], level_one, vec![sample.text.digest()]]);

    // Depth 2 stops before `src/text`, never reading `sample.text`.
    let mut depth_stock = sample.stock();
    let depth_two = depth_stock.run::<ListTree>(&ListTreeInput {
        recursive: Some(true),
        max_depth: Some(2),
        ..listing(sample.root)
    });
    let Ok(depth_two) = depth_two else {
        panic!("depth 2 succeeds");
    };
    let d2_paths: Vec<&str> = depth_two.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(d2_paths, ["README.md", "docs", "docs/guide.md", "link", "run.sh", "src", "src/lib.rs", "src/text"]);
    assert_eq!(depth_stock.rounds().len(), 2, "depth 2 never fetches depth 3");

    // Glob filters entries while still descending directories.
    let rs_only = sample.stock().run::<ListTree>(&ListTreeInput {
        recursive: Some(true),
        glob: Some(text!("*.rs")),
        ..listing(sample.root)
    });
    let Ok(rs_only) = rs_only else {
        panic!("glob succeeds");
    };
    let rs_paths: Vec<&str> = rs_only.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(rs_paths, ["src/lib.rs", "src/text/name.rs"]);

    // Entry cap truncates cleanly and reports total_seen.
    let capped = sample.stock().run::<ListTree>(&ListTreeInput {
        recursive: Some(true),
        max_entries: Some(3),
        ..listing(sample.root)
    });
    let Ok(capped) = capped else {
        panic!("capped listing succeeds");
    };
    assert_eq!((capped.entries.len(), capped.total_seen, capped.truncated), (3, 9, true));

    // Invalid max_depth = 0 fails cleanly.
    let bad_depth = sample.stock().run::<ListTree>(&ListTreeInput { max_depth: Some(0), ..listing(sample.root) });
    assert_eq!(bad_depth, Err(text!("max_depth must be at least 1")));
}

#[test]
fn listing_a_subpath_and_refusing_non_directories() {
    let sample = Sample::new();
    assert_eq!(paths(&sample, Some("src"), false), Ok(vec![text!("src/lib.rs"), text!("src/text")]));
    assert_eq!(
        paths(&sample, Some("src"), true),
        Ok(vec![text!("src/lib.rs"), text!("src/text"), text!("src/text/name.rs")])
    );
    assert_eq!(paths(&sample, Some("absent"), false), Err(text!("nothing is at absent")));
    assert_eq!(paths(&sample, Some("README.md"), false), Err(text!("README.md is not a directory")));
    assert_eq!(paths(&sample, Some("link"), false), Err(text!("link is not a directory")));
}

#[test]
fn a_listing_asked_with_the_tree_alone_or_an_empty_path_is_the_root_s_direct_children() {
    // Catches `recursive` or `path` required of the model again, an empty path refused, or a default that descends.
    let sample = Sample::new();
    let shallow = paths(&sample, None, false);
    for arguments in [r"{}", r#"{"path":""}"#, r#"{"path":"","recursive":null}"#] {
        let bound = arguments.replacen('{', &format!(r#"{{"tree":"{}","#, sample.root.digest()), 1).replace(",}", "}");
        let schema = SchemaNodes::of(&ListTreeInput::SHAPE);
        let Ok(bytes) = from_json(&schema, &bound, &mut Budget::new(1 << 16)) else {
            panic!("{bound} fits a listing");
        };
        let Ok(input) = decode::<ListTreeInput>(&bytes) else {
            panic!("{bound} names a listing");
        };
        let listed = sample.stock().run::<ListTree>(&input);
        let listed = listed.map(|listed| listed.entries.iter().map(|entry| Str::copy_str(&entry.path)).collect());
        assert_eq!(listed, shallow, "{arguments}");
    }
}
