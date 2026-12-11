//! `EditFile`, run over a stock.

use super::{Builder, Sample, Stock};
use crate::SymlinkTarget;
use crate::programs::{
    ChangeStatus, DiffTrees, DiffTreesInput, EditFile, EditFileInput, EditFileOutput, EntryKind, FileEdit, ListTree,
    ListTreeInput, ListedEntry, ReadFile, ReadFileInput, TextEdit,
};
use crate::samples::path;
use aethereal_bloomery_journal::Ref;
use aethereal_data::{Str, text};
use alloc::vec;
use alloc::vec::Vec;

/// Runs `EditFile` on `tree` at `at`.
fn edited(stock: &mut Stock, tree: Ref<crate::Tree>, at: &str, edit: FileEdit) -> Result<EditFileOutput, Str> {
    stock.run::<EditFile>(&EditFileInput { tree, path: path(at), edit })
}

/// Numbered text of the file at `at` in `tree`.
fn text_at(stock: &mut Stock, tree: Ref<crate::Tree>, at: &str) -> Result<Str, Str> {
    stock
        .run::<ReadFile>(&ReadFileInput { tree, path: path(at), start_line: None, end_line: None })
        .map(|read| read.content)
}

/// The entry at `at` in `tree`, if any.
fn entry_at(stock: &mut Stock, tree: Ref<crate::Tree>, at: &str) -> Option<ListedEntry> {
    let input = ListTreeInput { tree, path: None, recursive: true, max_depth: None, glob: None, max_entries: None };
    stock.run::<ListTree>(&input).ok()?.entries.into_iter().find(|entry| entry.path == path(at))
}

/// A `FileEdit::Write` of `content`.
fn write(content: &str) -> FileEdit {
    FileEdit::Write { content: Str::copy_str(content) }
}

/// A `FileEdit::Replace` of `old` with `new`.
fn replace(old: &str, new: &str, replace_all: bool) -> FileEdit {
    FileEdit::Replace { old: Str::copy_str(old), new: Str::copy_str(new), replace_all }
}

#[test]
fn writing_a_file_creates_missing_directories_and_preserves_executable_mode() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(created) = edited(&mut stock, sample.root, "docs/notes/today.md", write("hello\nworld\n")) else {
        panic!("the file is created");
    };
    assert_eq!((created.bytes_written, created.total_lines), (12, 2));
    assert_eq!(text_at(&mut stock, created.new_tree, "docs/notes/today.md"), Ok(text!("1 | hello\n2 | world")));

    let Ok(exec) = edited(&mut stock, created.new_tree, "run.sh", write("#!/bin/sh\necho hi\n")) else {
        panic!("the executable is rewritten");
    };
    assert_eq!(entry_at(&mut stock, exec.new_tree, "run.sh").map(|e| e.kind), Some(EntryKind::Executable));
}

#[test]
fn replace_lines_supports_range_replace_insert_and_delete() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(seeded) = edited(&mut stock, sample.root, "src/lib.rs", write("one\ntwo\nthree\nfour\n")) else {
        panic!("seeded");
    };

    // Replace lines 2..=3.
    let Ok(r1) = edited(
        &mut stock,
        seeded.new_tree,
        "src/lib.rs",
        FileEdit::ReplaceLines { start_line: 2, end_line: 3, content: text!("TWO\nTHREE") },
    ) else {
        panic!("replace lines");
    };
    assert_eq!(r1.total_lines, 4);
    assert_eq!(text_at(&mut stock, r1.new_tree, "src/lib.rs"), Ok(text!("1 | one\n2 | TWO\n3 | THREE\n4 | four")));

    // Insert before line 1 (end_line = 0).
    let Ok(r2) = edited(
        &mut stock,
        r1.new_tree,
        "src/lib.rs",
        FileEdit::ReplaceLines { start_line: 1, end_line: 0, content: text!("zero") },
    ) else {
        panic!("prepend");
    };
    assert_eq!(r2.total_lines, 5);
    assert_eq!(
        text_at(&mut stock, r2.new_tree, "src/lib.rs"),
        Ok(text!("1 | zero\n2 | one\n3 | TWO\n4 | THREE\n5 | four"))
    );

    // Delete lines 2..=4 (empty content).
    let Ok(r3) = edited(
        &mut stock,
        r2.new_tree,
        "src/lib.rs",
        FileEdit::ReplaceLines { start_line: 2, end_line: 4, content: Str::default() },
    ) else {
        panic!("delete lines");
    };
    assert_eq!(r3.total_lines, 2);
    assert_eq!(text_at(&mut stock, r3.new_tree, "src/lib.rs"), Ok(text!("1 | zero\n2 | four")));

    // Out-of-bounds line range faults cleanly.
    assert!(
        edited(
            &mut stock,
            r3.new_tree,
            "src/lib.rs",
            FileEdit::ReplaceLines { start_line: 1, end_line: 5, content: text!("x") }
        )
        .is_err()
    );
}

#[test]
fn batch_edits_apply_line_ranges_bottom_up_and_reject_overlaps() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(seeded) = edited(&mut stock, sample.root, "src/lib.rs", write("a\nb\nc\nd\ne\n")) else {
        panic!("seeded");
    };

    let Ok(batched) = edited(
        &mut stock,
        seeded.new_tree,
        "src/lib.rs",
        FileEdit::Batch {
            edits: vec![
                TextEdit::ReplaceLines { start_line: 1, end_line: 2, content: text!("A1\nA2\nA3") },
                TextEdit::ReplaceLines { start_line: 5, end_line: 5, content: text!("E_END") },
                TextEdit::Replace { old: text!("c"), new: text!("C_MID"), replace_all: false },
            ],
        },
    ) else {
        panic!("batch edit succeeds");
    };
    assert_eq!(batched.total_lines, 6);
    assert_eq!(
        text_at(&mut stock, batched.new_tree, "src/lib.rs"),
        Ok(text!("1 | A1\n2 | A2\n3 | A3\n4 | C_MID\n5 | d\n6 | E_END"))
    );

    // Overlapping line ranges are rejected cleanly.
    let overlap = edited(
        &mut stock,
        seeded.new_tree,
        "src/lib.rs",
        FileEdit::Batch {
            edits: vec![
                TextEdit::ReplaceLines { start_line: 1, end_line: 3, content: text!("x") },
                TextEdit::ReplaceLines { start_line: 3, end_line: 4, content: text!("y") },
            ],
        },
    );
    assert!(overlap.is_err());
    assert_eq!(
        edited(&mut stock, seeded.new_tree, "src/lib.rs", FileEdit::Batch { edits: Vec::new() }),
        Err(text!("batch edit list is empty"))
    );
}

#[test]
fn moving_a_file_preserves_mode_prunes_empty_dirs_and_reads_no_blob() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(moved) = edited(&mut stock, sample.root, "src/text/name.rs", FileEdit::Move { to: path("src/renamed.rs") })
    else {
        panic!("move succeeds");
    };
    assert_eq!((moved.bytes_written, moved.total_lines), (0, 0));
    // Verify Move never fetched the file's blob!
    let blob_digest = super::blob_of(b"name").digest();
    assert!(
        stock.rounds().iter().all(|round| !round.contains(&blob_digest)),
        "Move must not read the moved file's blob"
    );
    assert_eq!(entry_at(&mut stock, moved.new_tree, "src/text/name.rs"), None);
    assert_eq!(entry_at(&mut stock, moved.new_tree, "src/text"), None, "empty parent dir pruned");
    assert_eq!(text_at(&mut stock, moved.new_tree, "src/renamed.rs"), Ok(text!("1 | name")));

    // Moving an executable preserves Executable mode.
    let Ok(moved_exec) = edited(&mut stock, sample.root, "run.sh", FileEdit::Move { to: path("bin/run.sh") }) else {
        panic!("move exec succeeds");
    };
    assert_eq!(entry_at(&mut stock, moved_exec.new_tree, "bin/run.sh").map(|e| e.kind), Some(EntryKind::Executable));
    assert_eq!(
        edited(&mut stock, sample.root, "src", FileEdit::Move { to: path("src2") }),
        Err(text!("src is a directory"))
    );
}

#[test]
fn replace_checks_uniqueness_and_replace_all() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(once) = edited(&mut stock, sample.root, "src/text/name.rs", write("one two one")) else {
        panic!("the file is written");
    };

    let Ok(two) = edited(&mut stock, once.new_tree, "src/text/name.rs", replace("two", "2", false)) else {
        panic!("the one occurrence is replaced");
    };
    assert_eq!((two.bytes_written, two.total_lines), (9, 1));
    assert_eq!(text_at(&mut stock, two.new_tree, "src/text/name.rs"), Ok(text!("1 | one 2 one")));
    let Ok(all) = edited(&mut stock, two.new_tree, "src/text/name.rs", replace("one", "1", true)) else {
        panic!("every occurrence is replaced");
    };
    assert_eq!(text_at(&mut stock, all.new_tree, "src/text/name.rs"), Ok(text!("1 | 1 2 1")));

    let ambiguous = edited(&mut stock, once.new_tree, "src/text/name.rs", replace("one", "1", false));
    let told = text!(
        "src/text/name.rs holds the text to replace 2 times: give more of the text around it, or replace them all"
    );
    assert_eq!(ambiguous, Err(told));
    let missing = edited(&mut stock, once.new_tree, "src/text/name.rs", replace("three", "3", true));
    assert_eq!(missing, Err(text!("src/text/name.rs does not hold the text to replace")));
    let empty = edited(&mut stock, once.new_tree, "src/text/name.rs", replace("", "3", true));
    assert_eq!(empty, Err(text!("the text to replace is empty")));
    let absent = edited(&mut stock, once.new_tree, "src/main.rs", replace("a", "b", false));
    assert_eq!(absent, Err(text!("nothing is at src/main.rs")));
}

#[test]
fn a_delete_removes_a_file_or_a_link_and_nothing_else() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(deleted) = edited(&mut stock, sample.root, "src/lib.rs", FileEdit::Delete) else {
        panic!("the file is deleted");
    };
    assert_eq!((deleted.bytes_written, deleted.total_lines), (0, 0));
    assert_eq!(entry_at(&mut stock, deleted.new_tree, "src/lib.rs"), None);
    assert_eq!(text_at(&mut stock, deleted.new_tree, "src/text/name.rs"), Ok(text!("1 | name")));
    let Ok(unlinked) = edited(&mut stock, sample.root, "link", FileEdit::Delete) else {
        panic!("the link is deleted");
    };
    assert_eq!(entry_at(&mut stock, unlinked.new_tree, "link"), None);
    let Ok(readme_target) = SymlinkTarget::parse("README.md") else {
        panic!("valid symlink target");
    };
    assert_eq!(
        entry_at(&mut stock, sample.root, "link").map(|entry| entry.kind),
        Some(EntryKind::Symlink { target: readme_target })
    );

    assert_eq!(edited(&mut stock, sample.root, "src", FileEdit::Delete), Err(text!("src is a directory")));
    assert_eq!(
        edited(&mut stock, sample.root, "src/main.rs", FileEdit::Delete),
        Err(text!("nothing is at src/main.rs"))
    );
    assert_eq!(edited(&mut stock, sample.root, "src/text", write("x")), Err(text!("src/text is a directory")));
    let link = text!("link is a symbolic link to README.md");
    assert_eq!(edited(&mut stock, sample.root, "link", write("x")), Err(link));
    let through = edited(&mut stock, sample.root, "README.md/notes", write("x"));
    assert_eq!(through, Err(text!("README.md is not a directory")));
}

#[test]
fn deleting_the_last_file_prunes_its_directories_and_stages_the_empty_root() {
    let mut built = Builder::new();
    let nested = built.file(b"nested");
    let sub = built.directory([("nested.txt", nested)]);
    let notes = built.directory([("sub", crate::Node::Directory(sub))]);
    let root = built.directory([("notes", crate::Node::Directory(notes))]);
    let mut stock = Stock::of(&built.into_batch());
    let Ok(deleted) = edited(&mut stock, root, "notes/sub/nested.txt", FileEdit::Delete) else {
        panic!("the file is deleted");
    };

    let empty = Builder::new().directory([]);
    assert_eq!(deleted.new_tree, empty);
    let listed = stock.run::<ListTree>(&ListTreeInput {
        tree: deleted.new_tree,
        path: None,
        recursive: true,
        max_depth: None,
        glob: None,
        max_entries: None,
    });
    assert_eq!(listed.map(|listed| listed.entries), Ok(Vec::new()));
    let diffed = stock.run::<DiffTrees>(&DiffTreesInput {
        base: root,
        target: deleted.new_tree,
        path: None,
        include_patch: Some(false),
        context_lines: None,
        max_patch_bytes: None,
    });
    let removed: Vec<_> =
        diffed.map(|d| d.files.into_iter().map(|f| (f.path, f.status, f.kind)).collect()).unwrap_or_default();
    assert_eq!(
        removed,
        vec![
            (path("notes"), ChangeStatus::Removed, EntryKind::Directory),
            (path("notes/sub"), ChangeStatus::Removed, EntryKind::Directory),
            (path("notes/sub/nested.txt"), ChangeStatus::Removed, EntryKind::File),
        ]
    );
    let diffed = stock.run::<DiffTrees>(&DiffTreesInput {
        base: empty,
        target: deleted.new_tree,
        path: None,
        include_patch: None,
        context_lines: None,
        max_patch_bytes: None,
    });
    assert_eq!(diffed.map(|diffed| diffed.files), Ok(Vec::new()));
}
