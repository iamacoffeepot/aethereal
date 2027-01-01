//! Tests for [`CommitLog`], [`ShowCommit`], and [`ReadFileAt`] (ADR-0068 §6).

use super::Stock;
use crate::programs::{
    ChangeStatus, CommitLog, CommitLogInput, ReadFileAt, ReadFileAtInput, ReadFileOutput, ReadMode, ShowCommit,
    ShowCommitInput,
};
use crate::{Commit, Name, Node, Tree, TreePath};
use aethereal_bloomery_journal::{Batch, Blob, Ref};
use aethereal_data::{Digest, Str, text};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

fn path(raw: &str) -> TreePath {
    TreePath::parse(raw).unwrap_or_else(|error| panic!("valid path {raw}: {error}"))
}

fn name(raw: &str) -> Name {
    Name::parse(raw).unwrap_or_else(|error| panic!("valid name {raw}: {error}"))
}

fn stage_tree(batch: &mut Batch, files: &[(&str, &str)]) -> Ref<Tree> {
    let mut entries = BTreeMap::new();
    for (file_name, body) in files {
        let blob = batch.stage(&Blob(body.as_bytes().to_vec())).unwrap_or_else(|error| panic!("{error}"));
        entries.insert(name(file_name), Node::File(blob));
    }
    batch.stage(&Tree::new(entries)).unwrap_or_else(|error| panic!("{error}"))
}

fn stage_commit(batch: &mut Batch, tree: Ref<Tree>, parents: Vec<Ref<Commit>>, message: &str) -> Ref<Commit> {
    batch
        .stage(&Commit { tree, parents, message: text!("{message}"), author: Some(text!("tester")) })
        .unwrap_or_else(|error| panic!("{error}"))
}

struct HistoryFixture {
    stock: Stock,
    c0_root: Ref<Commit>,
    c1_edit_a: Ref<Commit>,
    c2_edit_b: Ref<Commit>,
    c3_delete_a: Ref<Commit>,
}

fn history_fixture() -> HistoryFixture {
    let mut batch = Batch::new();
    let t0 = stage_tree(&mut batch, &[("a.rs", "fn a() {}\n"), ("b.rs", "fn b() {}\n")]);
    let c0_root = stage_commit(&mut batch, t0, vec![], "initial commit");

    let t1 = stage_tree(&mut batch, &[("a.rs", "fn a() {\n    1\n}\n"), ("b.rs", "fn b() {}\n")]);
    let c1_edit_a = stage_commit(&mut batch, t1, vec![c0_root], "update a.rs");

    let t2 = stage_tree(&mut batch, &[("a.rs", "fn a() {\n    1\n}\n"), ("b.rs", "fn b() {\n    2\n}\n")]);
    let c2_edit_b = stage_commit(&mut batch, t2, vec![c1_edit_a], "update b.rs");

    let t3 = stage_tree(&mut batch, &[("b.rs", "fn b() {\n    2\n}\n")]);
    let c3_delete_a = stage_commit(&mut batch, t3, vec![c2_edit_b], "remove a.rs");

    HistoryFixture { stock: Stock::of(&batch), c0_root, c1_edit_a, c2_edit_b, c3_delete_a }
}

#[test]
fn commit_log_walks_history_with_limit_and_path_filter() {
    // Catches commit ordering mistakes, broken truncation flags, or path filtering that fails to skip untouched
    // commits.
    let mut fixture = history_fixture();

    let full = fixture
        .stock
        .run::<CommitLog>(&CommitLogInput { commit: fixture.c3_delete_a.digest(), limit: None, path: None })
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(!full.truncated);
    assert_eq!(
        full.commits.iter().map(|c| c.commit).collect::<Vec<_>>(),
        vec![
            fixture.c3_delete_a.digest(),
            fixture.c2_edit_b.digest(),
            fixture.c1_edit_a.digest(),
            fixture.c0_root.digest(),
        ]
    );

    let limited = fixture
        .stock
        .run::<CommitLog>(&CommitLogInput { commit: fixture.c3_delete_a.digest(), limit: Some(2), path: None })
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(limited.truncated);
    assert_eq!(limited.commits.len(), 2);

    let filtered = fixture
        .stock
        .run::<CommitLog>(&CommitLogInput {
            commit: fixture.c3_delete_a.digest(),
            limit: None,
            path: Some(path("a.rs")),
        })
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(!filtered.truncated);
    assert_eq!(
        filtered.commits.iter().map(|c| c.commit).collect::<Vec<_>>(),
        vec![fixture.c3_delete_a.digest(), fixture.c1_edit_a.digest(), fixture.c0_root.digest()]
    );
}

#[test]
fn show_commit_diffs_child_and_root_commits_with_optional_path() {
    // Catches root commits faulting on missing parent, child commits diffing the wrong direction, or path scoping
    // leaking unrelated files.
    let mut fixture = history_fixture();

    let child = fixture
        .stock
        .run::<ShowCommit>(&ShowCommitInput {
            commit: fixture.c1_edit_a.digest(),
            path: None,
            include_patch: Some(true),
            context_lines: None,
            max_patch_bytes: None,
        })
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(child.message, text!("update a.rs"));
    assert_eq!(child.parents, vec![fixture.c0_root.digest()]);
    assert_eq!(child.files.len(), 1);
    assert_eq!(child.files[0].path, path("a.rs"));
    assert_eq!(child.files[0].status, ChangeStatus::Modified);
    assert!(child.files[0].patch.as_deref().is_some_and(|patch| patch.contains("+    1")));

    let root = fixture
        .stock
        .run::<ShowCommit>(&ShowCommitInput {
            commit: fixture.c0_root.digest(),
            path: Some(path("b.rs")),
            include_patch: Some(true),
            context_lines: None,
            max_patch_bytes: None,
        })
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(root.parents.is_empty());
    assert_eq!(root.files.len(), 1);
    assert_eq!(root.files[0].path, path("b.rs"));
    assert_eq!(root.files[0].status, ChangeStatus::Added);
}

#[test]
fn read_file_at_reads_historical_file_after_later_edit_and_delete() {
    // Catches historical reads failing after a file was deleted on the latest commit or returning wrong line slices.
    let mut fixture = history_fixture();

    let read = fixture
        .stock
        .run::<ReadFileAt>(&ReadFileAtInput {
            commit: fixture.c1_edit_a.digest(),
            path: path("a.rs"),
            mode: Some(ReadMode::Text { start_line: 2, end_line: 3 }),
        })
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        read,
        ReadFileOutput::Text {
            bytes: 17,
            total_lines: 3,
            start_line: 2,
            end_line: 3,
            truncated: false,
            content: Str::from_static("2 |     1\n3 | }"),
        }
    );

    let missing = fixture.stock.run::<ReadFileAt>(&ReadFileAtInput {
        commit: Digest::of(b"no-such-commit"),
        path: path("a.rs"),
        mode: None,
    });
    assert!(missing.is_err());
}
