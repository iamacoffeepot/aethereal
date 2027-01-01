use super::*;
use crate::samples::{Sample, directory, file, path};
use crate::{BlobRead, MemoryError, MemoryStore, lookup, remove, write};
use alloc::vec;

/// A store that holds everything `inner` does but `hidden`, which it fails to read.
struct Hiding {
    inner: MemoryStore,
    hidden: Ref<Tree>,
}

impl TreeRead for Hiding {
    type Error = MemoryError;

    fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, MemoryError> {
        if tree == self.hidden {
            return Err(MemoryError::Missing { digest: tree.digest() });
        }

        self.inner.read_tree(tree)
    }
}

impl TreeWrite for Hiding {
    fn write_tree(&mut self, tree: &Tree) -> Result<Ref<Tree>, MemoryError> {
        self.inner.write_tree(tree)
    }
}

fn written(store: &mut MemoryStore, root: Ref<Tree>, at: &str, node: Node) -> Ref<Tree> {
    let Ok(root) = write(store, root, &path(at), node) else {
        panic!("{at} is written");
    };
    root
}

fn removed(store: &mut MemoryStore, root: Ref<Tree>, at: &str) -> Ref<Tree> {
    let Ok(removed) = remove(store, root, &path(at)) else {
        panic!("{at} is removed");
    };
    removed.root
}

fn merged(store: &mut MemoryStore, base: Option<Ref<Tree>>, ours: Ref<Tree>, theirs: Ref<Tree>) -> Ref<Tree> {
    match merge_trees(store, base, ours, theirs) {
        Ok(TreeMerge::Merged(root)) => root,
        other => panic!("the merge is clean, not {other:?}"),
    }
}

fn conflicts(
    store: &mut MemoryStore,
    base: Option<Ref<Tree>>,
    ours: Ref<Tree>,
    theirs: Ref<Tree>,
) -> Vec<MergeConflict> {
    match merge_trees(store, base, ours, theirs) {
        Ok(TreeMerge::Conflicted(conflicts)) => conflicts,
        other => panic!("the merge conflicts, not {other:?}"),
    }
}

#[test]
fn edits_of_different_files_merge_into_a_tree_holding_both() {
    // Catches a merge that takes one side's directory whole where both changed it, losing the other side's edit, and
    // one that rewrites a subtree neither side touched.
    let mut sample = Sample::new();
    let ours = written(&mut sample.store, sample.root, "README.md", file(b"readme, ours"));
    let theirs = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, theirs"));

    let root = merged(&mut sample.store, Some(sample.root), ours, theirs);
    let both = written(&mut sample.store, ours, "src/lib.rs", file(b"lib, theirs"));
    assert_eq!(root, both);
    assert_eq!(lookup(&sample.store, root, &path("src/text")), Ok(Some(Node::Directory(sample.text))));
}

#[test]
fn edits_beside_each_other_deep_in_one_directory_merge_entry_by_entry() {
    // Catches a merge that compares only the top level, so two edits beneath one directory conflict on it, and one
    // whose rebuilt directories are put back at the wrong names.
    let mut sample = Sample::new();
    let ours = written(&mut sample.store, sample.root, "src/text/name.rs", file(b"name, ours"));
    let theirs = written(&mut sample.store, sample.root, "src/text/path.rs", file(b"path, theirs"));
    let theirs = written(&mut sample.store, theirs, "src/lib.rs", file(b"lib, theirs"));

    let root = merged(&mut sample.store, Some(sample.root), ours, theirs);
    assert_eq!(lookup(&sample.store, root, &path("src/text/name.rs")), Ok(Some(file(b"name, ours"))));
    assert_eq!(lookup(&sample.store, root, &path("src/text/path.rs")), Ok(Some(file(b"path, theirs"))));
    assert_eq!(lookup(&sample.store, root, &path("src/lib.rs")), Ok(Some(file(b"lib, theirs"))));
    assert_eq!(lookup(&sample.store, root, &path("README.md")), Ok(Some(file(b"readme"))));
}

#[test]
fn the_same_change_on_both_sides_is_taken_once() {
    // Catches identical edits, additions, and removals reported as conflicts, though the sides agree.
    let mut sample = Sample::new();
    let side = |store: &mut MemoryStore| {
        let edited = written(store, sample.root, "src/lib.rs", file(b"lib, agreed"));
        let added = written(store, edited, "docs/guide.md", file(b"guide"));
        removed(store, added, "README.md")
    };
    let ours = side(&mut sample.store);
    let ours = written(&mut sample.store, ours, "ours.txt", file(b"ours"));
    let theirs = side(&mut sample.store);

    let root = merged(&mut sample.store, Some(sample.root), ours, theirs);
    assert_eq!(root, ours);
}

#[test]
fn a_side_left_as_the_base_takes_the_other_whole_without_reading() {
    // Catches a merge that walks trees one side never changed, reading what it need not, and one that answers the
    // unchanged side, losing the other's changes.
    let mut sample = Sample::new();
    let theirs = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, theirs"));
    let mut hiding = Hiding { inner: sample.store.clone(), hidden: sample.root };

    assert_eq!(merge_trees(&mut hiding, Some(sample.root), sample.root, theirs), Ok(TreeMerge::Merged(theirs)));
    assert_eq!(merge_trees(&mut hiding, Some(sample.root), theirs, sample.root), Ok(TreeMerge::Merged(theirs)));
    assert_eq!(merge_trees(&mut hiding, None, theirs, theirs), Ok(TreeMerge::Merged(theirs)));
}

#[test]
fn a_subtree_neither_side_changed_is_never_read() {
    // Catches a merge that compares equal subtrees entry by entry, so a one-file merge reads the whole tree.
    let mut sample = Sample::new();
    let ours = written(&mut sample.store, sample.root, "README.md", file(b"readme, ours"));
    let theirs = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, theirs"));
    let mut hiding = Hiding { inner: sample.store.clone(), hidden: sample.text };

    assert!(matches!(merge_trees(&mut hiding, Some(sample.root), ours, theirs), Ok(TreeMerge::Merged(_))));
}

#[test]
fn additions_and_removals_on_either_side_are_both_kept() {
    // Catches a removal undone by the other side's unchanged copy of the entry, and an addition dropped because the
    // base lacks it.
    let mut sample = Sample::new();
    let ours = written(&mut sample.store, sample.root, "docs/added.md", file(b"added"));
    let theirs = removed(&mut sample.store, sample.root, "README.md");

    let root = merged(&mut sample.store, Some(sample.root), ours, theirs);
    assert_eq!(lookup(&sample.store, root, &path("docs/added.md")), Ok(Some(file(b"added"))));
    assert_eq!(lookup(&sample.store, root, &path("README.md")), Ok(None));
    assert_eq!(lookup(&sample.store, root, &path("src/lib.rs")), Ok(Some(file(b"lib"))));
}

#[test]
fn a_directory_both_sides_emptied_between_them_is_removed() {
    // Catches a merge that leaves a directory behind empty when each side removed a different one of its files, which
    // no tree holds, and a root emptied whole that is not the empty tree.
    let mut store = MemoryStore::new();
    let notes = directory(&mut store, [("a.txt", file(b"a")), ("b.txt", file(b"b"))]);
    let base = directory(&mut store, [("notes", Node::Directory(notes))]);
    let ours = removed(&mut store, base, "notes/a.txt");
    let theirs = removed(&mut store, base, "notes/b.txt");

    let root = merged(&mut store, Some(base), ours, theirs);
    let Ok(empty) = store.write_tree(&Tree::empty()) else {
        panic!("the empty tree is written");
    };
    assert_eq!(root, empty);
}

#[test]
fn every_way_both_sides_change_one_path_differently_is_a_conflict_and_all_are_named() {
    // Catches a merge that stops at its first conflict, so a caller settles them one at a time; a conflict taken
    // silently from one side; and a kind told wrongly, so the caller is told to settle the wrong thing.
    let mut sample = Sample::new();
    let store = &mut sample.store;
    let ours = written(store, sample.root, "src/lib.rs", file(b"lib, ours"));
    let ours = written(store, ours, "added.txt", file(b"added, ours"));
    let ours = removed(store, ours, "README.md");
    let ours = written(store, ours, "src/text/name.rs", file(b"name, ours"));
    let ours = written(store, ours, "tool", file(b"a file"));
    let theirs = written(store, sample.root, "src/lib.rs", file(b"lib, theirs"));
    let theirs = written(store, theirs, "added.txt", file(b"added, theirs"));
    let theirs = written(store, theirs, "README.md", file(b"readme, theirs"));
    let theirs = removed(store, theirs, "src/text/name.rs");
    let theirs = written(store, theirs, "tool/main.rs", file(b"a directory"));

    let found = conflicts(store, Some(sample.root), ours, theirs);
    let paths: Vec<&str> = found.iter().map(|conflict| conflict.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "added.txt", "src/lib.rs", "src/text", "tool"]);
    assert!(matches!(found[0].kind, ConflictKind::RemovedByOurs { .. }));
    assert!(matches!(found[1].kind, ConflictKind::BothAdded { .. }));
    assert_eq!(
        found[2].kind,
        ConflictKind::BothModified { base: file(b"lib"), ours: file(b"lib, ours"), theirs: file(b"lib, theirs") }
    );
    assert!(matches!(found[3].kind, ConflictKind::RemovedByTheirs { .. }));
    assert!(matches!(found[4].kind, ConflictKind::FileAndDirectory { base: None, .. }));
}

#[test]
fn a_file_replaced_by_a_directory_on_one_side_and_edited_on_the_other_conflicts() {
    // Catches a kind change merged as a descent, reading a file as a directory, or taken from one side silently.
    let mut sample = Sample::new();
    let ours = removed(&mut sample.store, sample.root, "README.md");
    let ours = written(&mut sample.store, ours, "README.md/part.md", file(b"part"));
    let theirs = written(&mut sample.store, sample.root, "README.md", file(b"readme, theirs"));

    let found = conflicts(&mut sample.store, Some(sample.root), ours, theirs);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path.as_str(), "README.md");
    assert!(matches!(found[0].kind, ConflictKind::FileAndDirectory { base: Some(_), .. }));
}

#[test]
fn histories_with_no_base_merge_what_they_agree_on_and_conflict_on_the_rest() {
    // Catches a merge with no base that takes everything both hold as unchanged on one side, so the other side's
    // differing file is lost rather than conflicting.
    let mut store = MemoryStore::new();
    let ours = directory(&mut store, [("same.txt", file(b"same")), ("one.txt", file(b"ours"))]);
    let theirs = directory(&mut store, [("same.txt", file(b"same")), ("one.txt", file(b"theirs"))]);
    let found = conflicts(&mut store, None, ours, theirs);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, ConflictKind::BothAdded { ours: file(b"ours"), theirs: file(b"theirs") });

    let other = directory(&mut store, [("same.txt", file(b"same")), ("two.txt", file(b"two"))]);
    let root = merged(&mut store, None, ours, other);
    let expected =
        directory(&mut store, [("one.txt", file(b"ours")), ("same.txt", file(b"same")), ("two.txt", file(b"two"))]);
    assert_eq!(root, expected);
}

#[test]
fn a_conflicted_merge_writes_no_tree() {
    // Catches a merge that writes the trees about its conflicts, which a caller staging what was written would land
    // as though merged.
    let mut sample = Sample::new();
    let ours = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, ours"));
    let ours = written(&mut sample.store, ours, "src/text/name.rs", file(b"name, ours"));
    let theirs = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, theirs"));
    let theirs = written(&mut sample.store, theirs, "src/text/other.rs", file(b"other"));
    let mut recording = Recording { inner: sample.store.clone(), written: 0 };

    let merge = merge_trees(&mut recording, Some(sample.root), ours, theirs);
    assert!(matches!(merge, Ok(TreeMerge::Conflicted(_))), "{merge:?}");
    assert_eq!(recording.written, 0);
}

/// A store that counts the trees written to it.
struct Recording {
    inner: MemoryStore,
    written: usize,
}

impl TreeRead for Recording {
    type Error = MemoryError;

    fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, MemoryError> {
        self.inner.read_tree(tree)
    }
}

impl TreeWrite for Recording {
    fn write_tree(&mut self, tree: &Tree) -> Result<Ref<Tree>, MemoryError> {
        self.written += 1;
        self.inner.write_tree(tree)
    }
}

#[test]
fn the_steps_beneath_a_merge_fetch_exactly_what_it_reads() {
    // Catches a planner that disagrees with the merge on where it descends, so a caller fetching trees a level at a
    // time hands the merge a store that misses one.
    let mut sample = Sample::new();
    let ours = written(&mut sample.store, sample.root, "src/text/name.rs", file(b"name, ours"));
    let theirs = written(&mut sample.store, sample.root, "src/text/path.rs", file(b"path"));
    let theirs = written(&mut sample.store, theirs, "README.md", file(b"readme, theirs"));

    let mut fetched = MemoryStore::new();
    let mut level = vec![MergeStep { base: Some(sample.root), ours, theirs }];
    while !level.is_empty() {
        for tree in level.iter().flat_map(MergeStep::trees) {
            let Ok(read) = sample.store.read_tree(tree) else {
                panic!("the store holds every tree");
            };
            assert_eq!(fetched.write_tree(&read), Ok(tree));
        }
        let mut next = Vec::new();
        for step in &level {
            let Ok(beneath) = step.beneath(&fetched) else {
                panic!("a step's own trees were fetched");
            };
            next.extend(beneath);
        }
        level = next;
    }

    let root = merged(&mut fetched, Some(sample.root), ours, theirs);
    assert_eq!(merge_trees(&mut sample.store, Some(sample.root), ours, theirs), Ok(TreeMerge::Merged(root)));
}

#[test]
fn non_conflicting_branch_link_updates_merge_cleanly_and_diverging_ones_conflict() {
    // Catches a three-way merge that fails to merge parallel updates to different links, fails to fast-forward a
    // single-side link update, or silently picks a winner when both sides re-pin the same link differently.
    use crate::{BranchLink, LinkTarget, put_link};
    use aethereal_bloomery_journal::Symbol;

    let mut store = MemoryStore::new();
    let head = Symbol::new("project/character-atelier");
    let wren_v1 = directory(&mut store, [("wren.sculpt", file(b"w1"))]);
    let wren_v2 = directory(&mut store, [("wren.sculpt", file(b"w2"))]);
    let wren_v3 = directory(&mut store, [("wren.sculpt", file(b"w3"))]);
    let fox_v1 = directory(&mut store, [("fox.sculpt", file(b"f1"))]);
    let fox_v2 = directory(&mut store, [("fox.sculpt", file(b"f2"))]);

    let wren_link_1 =
        BranchLink { target: LinkTarget::Tree(wren_v1), head, source_path: Some(path("exports/wren")), follow: true };
    let wren_link_2 = wren_link_1.with_target(LinkTarget::Tree(wren_v2));
    let wren_link_3 = wren_link_1.with_target(LinkTarget::Tree(wren_v3));
    let fox_link_1 =
        BranchLink { target: LinkTarget::Tree(fox_v1), head, source_path: Some(path("exports/fox")), follow: false };
    let fox_link_2 = fox_link_1.with_target(LinkTarget::Tree(fox_v2));

    let empty = directory(&mut store, []);
    let base = put_link(&mut store, empty, &path("assets/wren"), wren_link_1.clone()).expect("base wren");
    let base = put_link(&mut store, base, &path("assets/fox"), fox_link_1).expect("base fox");

    let ours = put_link(&mut store, base, &path("assets/wren"), wren_link_2.clone()).expect("ours wren");
    let theirs = put_link(&mut store, base, &path("assets/fox"), fox_link_2.clone()).expect("theirs fox");

    let merged_root = merged(&mut store, Some(base), ours, theirs);
    assert_eq!(lookup(&store, merged_root, &path("assets/wren")), Ok(Some(Node::Link(wren_link_2.clone()))));
    assert_eq!(lookup(&store, merged_root, &path("assets/fox")), Ok(Some(Node::Link(fox_link_2))));

    // Diverging updates to the same link conflict cleanly as BothModified.
    let theirs_conflict = put_link(&mut store, base, &path("assets/wren"), wren_link_3.clone()).expect("theirs wren");
    let conflicted = merge_trees(&mut store, Some(base), ours, theirs_conflict);
    assert_eq!(
        conflicted,
        Ok(TreeMerge::Conflicted(vec![MergeConflict {
            path: path("assets/wren"),
            kind: ConflictKind::BothModified {
                base: Node::Link(wren_link_1),
                ours: Node::Link(wren_link_2),
                theirs: Node::Link(wren_link_3),
            },
        }]))
    );
}

impl BlobRead for Recording {
    type Error = MemoryError;

    fn read_blob(&self, blob: Ref<Blob>) -> Result<Blob, MemoryError> {
        self.inner.read_blob(blob)
    }
}

impl BlobWrite for Recording {
    fn write_blob(&mut self, blob: &Blob) -> Result<Ref<Blob>, MemoryError> {
        self.written += 1;
        self.inner.write_blob(blob)
    }
}

#[test]
fn conflict_resolutions_apply_keep_ours_take_theirs_delete_and_write_text() {
    // Catches resolution actions that drop non-conflicting changes, fail to stage WriteText blobs, lose executable
    // mode on WriteText, or mis-handle delete/remove-side conflicts.
    use aethereal_data::Str;

    let mut store = MemoryStore::new();
    let base_script = store.write_blob(&Blob(b"#!/bin/sh\necho base\n".to_vec())).expect("blob");
    let ours_script = store.write_blob(&Blob(b"#!/bin/sh\necho ours\n".to_vec())).expect("blob");
    let theirs_script = store.write_blob(&Blob(b"#!/bin/sh\necho theirs\n".to_vec())).expect("blob");

    let empty = directory(&mut store, []);
    let base = written(&mut store, empty, "keep.rs", file(b"base keep"));
    let base = written(&mut store, base, "theirs.rs", file(b"base theirs"));
    let base = written(&mut store, base, "drop/gone.rs", file(b"base drop"));
    let base = written(&mut store, base, "run.sh", Node::Executable(base_script));
    let base = written(&mut store, base, "clean_ours.rs", file(b"base co"));
    let base = written(&mut store, base, "clean_theirs.rs", file(b"base ct"));
    let base = written(&mut store, base, "removed_ours.rs", file(b"base ro"));
    let base = written(&mut store, base, "removed_theirs.rs", file(b"base rt"));

    let ours = written(&mut store, base, "keep.rs", file(b"ours keep"));
    let ours = written(&mut store, ours, "theirs.rs", file(b"ours theirs"));
    let ours = written(&mut store, ours, "drop/gone.rs", file(b"ours drop"));
    let ours = written(&mut store, ours, "run.sh", Node::Executable(ours_script));
    let ours = written(&mut store, ours, "clean_ours.rs", file(b"edited ours"));
    let ours = removed(&mut store, ours, "removed_ours.rs");
    let ours = written(&mut store, ours, "removed_theirs.rs", file(b"ours kept rt"));

    let theirs = written(&mut store, base, "keep.rs", file(b"theirs keep"));
    let theirs = written(&mut store, theirs, "theirs.rs", file(b"theirs theirs"));
    let theirs = written(&mut store, theirs, "drop/gone.rs", file(b"theirs drop"));
    let theirs = written(&mut store, theirs, "run.sh", Node::Executable(theirs_script));
    let theirs = written(&mut store, theirs, "clean_theirs.rs", file(b"edited theirs"));
    let theirs = written(&mut store, theirs, "removed_ours.rs", file(b"theirs modified ro"));
    let theirs = removed(&mut store, theirs, "removed_theirs.rs");

    let resolutions = vec![
        ConflictResolution { path: path("keep.rs"), action: ConflictAction::KeepOurs },
        ConflictResolution { path: path("theirs.rs"), action: ConflictAction::TakeTheirs },
        ConflictResolution { path: path("drop/gone.rs"), action: ConflictAction::Delete },
        ConflictResolution {
            path: path("run.sh"),
            action: ConflictAction::WriteText { content: Str::from_static("#!/bin/sh\necho merged\n") },
        },
        ConflictResolution { path: path("removed_ours.rs"), action: ConflictAction::KeepOurs },
        ConflictResolution { path: path("removed_theirs.rs"), action: ConflictAction::TakeTheirs },
    ];

    let merged_root = match merge_trees_with_resolutions(&mut store, Some(base), ours, theirs, &resolutions) {
        Ok(TreeMerge::Merged(root)) => root,
        other => panic!("all conflicts resolved: {other:?}"),
    };

    assert_eq!(lookup(&store, merged_root, &path("keep.rs")), Ok(Some(file(b"ours keep"))));
    assert_eq!(lookup(&store, merged_root, &path("theirs.rs")), Ok(Some(file(b"theirs theirs"))));
    assert_eq!(lookup(&store, merged_root, &path("drop/gone.rs")), Ok(None));
    assert_eq!(lookup(&store, merged_root, &path("drop")), Ok(None), "empty directory pruned after Delete");
    assert_eq!(lookup(&store, merged_root, &path("clean_ours.rs")), Ok(Some(file(b"edited ours"))));
    assert_eq!(lookup(&store, merged_root, &path("clean_theirs.rs")), Ok(Some(file(b"edited theirs"))));
    assert_eq!(lookup(&store, merged_root, &path("removed_ours.rs")), Ok(None), "KeepOurs honours removal");
    assert_eq!(lookup(&store, merged_root, &path("removed_theirs.rs")), Ok(None), "TakeTheirs honours removal");

    let Some(Node::Executable(merged_script)) = lookup(&store, merged_root, &path("run.sh")).expect("lookup") else {
        panic!("WriteText must preserve Executable mode");
    };
    assert_eq!(store.read_blob(merged_script).expect("blob").0, b"#!/bin/sh\necho merged\n");
}

#[test]
fn partial_or_invalid_conflict_resolutions_write_nothing_and_report_precisely() {
    // Catches a resolver that writes partial trees/blobs when conflicts remain, accepts a resolution targeting a
    // non-conflicting or duplicate path, or ignores resolutions on a trivial merge.
    use aethereal_data::Str;

    let mut sample = Sample::new();
    let ours = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, ours"));
    let ours = written(&mut sample.store, ours, "README.md", file(b"readme, ours"));
    let theirs = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, theirs"));
    let theirs = written(&mut sample.store, theirs, "README.md", file(b"readme, theirs"));

    // Partial resolution: README.md resolved via WriteText, src/lib.rs still unresolved -> returns only src/lib.rs
    // and writes zero trees or blobs.
    let mut recording = Recording { inner: sample.store.clone(), written: 0 };
    let partial = merge_trees_with_resolutions(
        &mut recording,
        Some(sample.root),
        ours,
        theirs,
        &[ConflictResolution {
            path: path("README.md"),
            action: ConflictAction::WriteText { content: Str::from_static("merged readme") },
        }],
    );
    match partial {
        Ok(TreeMerge::Conflicted(remaining)) => {
            assert_eq!(remaining.len(), 1);
            assert_eq!(remaining[0].path, path("src/lib.rs"));
        }
        other => panic!("expected one remaining conflict: {other:?}"),
    }
    assert_eq!(recording.written, 0, "partial resolution must write no trees or blobs");

    // Non-conflicting path is refused without writing anything.
    let mut recording = Recording { inner: sample.store.clone(), written: 0 };
    let invalid = merge_trees_with_resolutions(
        &mut recording,
        Some(sample.root),
        ours,
        theirs,
        &[ConflictResolution { path: path("src/text/name.rs"), action: ConflictAction::KeepOurs }],
    );
    assert_eq!(invalid, Err(MergeResolutionError::NotConflicted { path: path("src/text/name.rs") }));
    assert_eq!(recording.written, 0);

    // Duplicate resolution path is refused.
    let mut recording = Recording { inner: sample.store.clone(), written: 0 };
    let duplicate = merge_trees_with_resolutions(
        &mut recording,
        Some(sample.root),
        ours,
        theirs,
        &[
            ConflictResolution { path: path("README.md"), action: ConflictAction::KeepOurs },
            ConflictResolution { path: path("README.md"), action: ConflictAction::TakeTheirs },
        ],
    );
    assert_eq!(duplicate, Err(MergeResolutionError::DuplicateResolution { path: path("README.md") }));
    assert_eq!(recording.written, 0);

    // Non-empty resolution on a trivial merge (ours == base) is also refused as NotConflicted.
    let mut recording = Recording { inner: sample.store.clone(), written: 0 };
    let trivial = merge_trees_with_resolutions(
        &mut recording,
        Some(sample.root),
        sample.root,
        theirs,
        &[ConflictResolution { path: path("README.md"), action: ConflictAction::KeepOurs }],
    );
    assert_eq!(trivial, Err(MergeResolutionError::NotConflicted { path: path("README.md") }));
    assert_eq!(recording.written, 0);
}
