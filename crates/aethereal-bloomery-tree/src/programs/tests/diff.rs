//! `DiffTrees`, run over a stock.

use super::{Builder, Sample, Stock};
use crate::Node;
use crate::programs::{ChangeStatus, DiffTrees, DiffTreesInput, EditFile, EditFileInput, EntryKind, FileEdit};
use crate::samples::path;
use aethereal_data::text;
use alloc::vec;
use alloc::vec::Vec;

#[test]
fn summary_diff_skips_unchanged_subtrees_and_reads_no_blobs() {
    let mut built = Builder::new();
    let keep = built.file(b"same");
    let unchanged = built.directory([("keep.rs", keep)]);
    let before = built.file(b"before\n");
    let after = built.file(b"after\n");
    let left_changed = built.directory([("file.rs", before)]);
    let right_changed = built.directory([("file.rs", after)]);
    let base = built.directory([("changed", Node::Directory(left_changed)), ("unchanged", Node::Directory(unchanged))]);
    let target =
        built.directory([("changed", Node::Directory(right_changed)), ("unchanged", Node::Directory(unchanged))]);

    let mut stock = Stock::of(&built.into_batch());
    let diffed = stock.run::<DiffTrees>(&DiffTreesInput {
        base,
        target,
        path: None,
        include_patch: Some(false),
        context_lines: None,
        max_patch_bytes: None,
    });
    let Ok(diffed) = diffed else {
        panic!("summary diff succeeds");
    };
    assert_eq!(diffed.files.len(), 1);
    assert_eq!(diffed.files[0].path, path("changed/file.rs"));
    assert_eq!(diffed.files[0].status, ChangeStatus::Modified);
    assert_eq!(diffed.files[0].patch, None);
    // Unchanged subtree and file blobs were never read!
    assert!(stock.rounds().iter().all(|round| !round.contains(&unchanged.digest())));
    assert_eq!(stock.rounds().len(), 2);
}

#[test]
fn patched_diff_produces_unified_hunks_line_counts_path_scoping_and_truncation() {
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(e1) = stock.run::<EditFile>(&EditFileInput {
        tree: sample.root,
        path: path("src/lib.rs"),
        edit: FileEdit::Write { content: text!("line 1\nline 2\nline 3\n") },
    }) else {
        panic!("edit 1");
    };
    let Ok(e2) = stock.run::<EditFile>(&EditFileInput {
        tree: e1.new_tree,
        path: path("src/lib.rs"),
        edit: FileEdit::ReplaceLines { start_line: 2, end_line: 2, content: text!("LINE TWO") },
    }) else {
        panic!("edit 2");
    };
    let Ok(e3) = stock.run::<EditFile>(&EditFileInput {
        tree: e2.new_tree,
        path: path("docs/new.md"),
        edit: FileEdit::Write { content: text!("hello\nworld\n") },
    }) else {
        panic!("edit 3");
    };

    let diffed = stock.run::<DiffTrees>(&DiffTreesInput {
        base: e1.new_tree,
        target: e3.new_tree,
        path: None,
        include_patch: Some(true),
        context_lines: Some(1),
        max_patch_bytes: None,
    });
    let Ok(diffed) = diffed else {
        panic!("patched diff succeeds");
    };
    assert!(!diffed.truncated);
    assert_eq!(diffed.files.len(), 2);

    let added = &diffed.files[0];
    assert_eq!(
        (&added.path, added.status, added.added_lines, added.removed_lines),
        (&path("docs/new.md"), ChangeStatus::Added, 2, 0)
    );
    assert!(added.patch.as_deref().unwrap_or("").contains("+hello\n+world\n"));

    let modified = &diffed.files[1];
    assert_eq!(
        (&modified.path, modified.status, modified.added_lines, modified.removed_lines),
        (&path("src/lib.rs"), ChangeStatus::Modified, 1, 1)
    );
    let patch = modified.patch.as_deref().unwrap_or("");
    assert!(patch.contains("@@ -1,3 +1,3 @@\n line 1\n-line 2\n+LINE TWO\n line 3\n"), "got patch:\n{patch}");

    // Path-scoped diff inspects only `src/lib.rs`.
    let scoped = stock.run::<DiffTrees>(&DiffTreesInput {
        base: e1.new_tree,
        target: e3.new_tree,
        path: Some(path("src/lib.rs")),
        include_patch: Some(true),
        context_lines: Some(1),
        max_patch_bytes: None,
    });
    let Ok(scoped) = scoped else {
        panic!("scoped diff succeeds");
    };
    let scoped_paths: Vec<_> = scoped.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(scoped_paths, vec!["src/lib.rs"]);

    // Tight byte cap truncates cleanly without losing file listing.
    let capped = stock.run::<DiffTrees>(&DiffTreesInput {
        base: e1.new_tree,
        target: e3.new_tree,
        path: None,
        include_patch: Some(true),
        context_lines: Some(1),
        max_patch_bytes: Some(30),
    });
    let Ok(capped) = capped else {
        panic!("capped diff succeeds");
    };
    assert!(capped.truncated);
    assert_eq!(capped.files.len(), 2);
    assert_eq!(capped.files[1].patch, None);
}

#[test]
fn binary_files_are_marked_binary_without_failing_diff() {
    let mut built = Builder::new();
    let old_bin = built.file(&[0x00, 0x01, 0x02]);
    let new_bin = built.file(&[0x00, 0x01, 0x03]);
    let base = built.directory([("data.bin", old_bin)]);
    let target = built.directory([("data.bin", new_bin)]);

    let mut stock = Stock::of(&built.into_batch());
    let Ok(diffed) = stock.run::<DiffTrees>(&DiffTreesInput {
        base,
        target,
        path: None,
        include_patch: Some(true),
        context_lines: None,
        max_patch_bytes: None,
    }) else {
        panic!("binary diff succeeds");
    };
    assert_eq!(diffed.files.len(), 1);
    assert!(diffed.files[0].binary);
    assert_eq!(diffed.files[0].patch, None);
    assert_eq!(diffed.files[0].kind, EntryKind::File);
}

#[test]
fn truncated_multi_file_diff_retains_exact_line_counts_for_every_file() {
    // Catches `build_patched_output` zeroing `added_lines`/`removed_lines` on files past `max_patch_bytes`, which
    // caused large multi-file patches to undercount touched files and total added/removed lines.
    use alloc::string::String;
    use core::array;
    use core::fmt::Write as _;

    let mut built = Builder::new();
    let base = built.directory([]);

    let expected_lines: [u32; 7] = [19, 120, 85, 64, 42, 95, 50];
    let file_names = ["file_0.rs", "file_1.rs", "file_2.rs", "file_3.rs", "file_4.rs", "file_5.rs", "file_6.rs"];
    let nodes: [Node; 7] = array::from_fn(|idx| {
        let mut body = String::new();
        for line in 0..expected_lines[idx] {
            let _ = writeln!(body, "pub fn f_{idx}_{line}() -> u32 {{ {line} }}");
        }
        built.file(body.as_bytes())
    });
    let target = built.directory::<7>(array::from_fn(|idx| (file_names[idx], nodes[idx].clone())));

    let mut stock = Stock::of(&built.into_batch());
    let diffed = match stock.run::<DiffTrees>(&DiffTreesInput {
        base,
        target,
        path: None,
        include_patch: Some(true),
        context_lines: Some(3),
        max_patch_bytes: Some(1024),
    }) {
        Ok(diffed) => diffed,
        Err(error) => panic!("multi-file diff succeeds: {error}"),
    };

    assert!(diffed.truncated, "tight byte budget must truncate unified patch text");
    assert_eq!(diffed.files.len(), 7);
    let total_added: u32 = diffed.files.iter().map(|file| file.added_lines).sum();
    let total_removed: u32 = diffed.files.iter().map(|file| file.removed_lines).sum();
    assert_eq!(total_added, expected_lines.iter().sum::<u32>());
    assert_eq!(total_removed, 0);
    for (file, expected) in diffed.files.iter().zip(expected_lines) {
        assert_eq!(file.added_lines, expected, "exact added line count for {}", file.path);
    }
}
