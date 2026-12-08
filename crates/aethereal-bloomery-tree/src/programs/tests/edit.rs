//! `EditFile`, run over a stock.

use super::{Builder, Sample, Stock, blob_of, symlink};
use crate::programs::{
    DiffTrees, DiffTreesInput, EditFile, EditFileInput, EditFileOutput, FileEdit, ListTree, ListTreeInput, ListedEntry,
    ReadFile, ReadFileInput,
};
use crate::samples::path;
use crate::{Node, Tree, TreeChange};
use aethereal_bloomery_journal::Ref;
use aethereal_data::{Str, text};
use alloc::vec;
use alloc::vec::Vec;

/// What `EditFile` makes of `edit` at `at` in `tree`, run over `stock`.
fn edited(stock: &mut Stock, tree: Ref<Tree>, at: &str, edit: FileEdit) -> Result<EditFileOutput, Str> {
    stock.run::<EditFile>(&EditFileInput { tree, path: path(at), edit })
}

/// The text of the file at `at` in `tree`, read by `ReadFile` over `stock`.
fn text_at(stock: &mut Stock, tree: Ref<Tree>, at: &str) -> Result<Str, Str> {
    stock.run::<ReadFile>(&ReadFileInput { tree, path: path(at) }).map(|read| read.content)
}

/// The entry at `at` in `tree`, listed by `ListTree` over `stock`.
fn entry_at(stock: &mut Stock, tree: Ref<Tree>, at: &str) -> Option<ListedEntry> {
    let input = ListTreeInput { tree, path: None, recursive: true };
    let listed = stock.run::<ListTree>(&input).ok()?;

    listed.entries.into_iter().find(|entry| &*entry.path == at)
}

/// A whole write of `content`.
fn write(content: &str) -> FileEdit {
    FileEdit::Write { content: Str::copy_str(content) }
}

/// A replacement of `old` by `new`, of every occurrence or the only one.
fn replace(old: &str, new: &str, replace_all: bool) -> FileEdit {
    FileEdit::Replace { old: Str::copy_str(old), new: Str::copy_str(new), replace_all }
}

#[test]
fn a_write_makes_a_new_tree_the_stock_holds_whole_and_leaves_the_old_one() {
    // Catches a directory the write made new left unstaged, so the new tree cannot be read back, a write into absent
    // directories refused, an untouched subtree rewritten, and the tree edited in place of a new one.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(written) = edited(&mut stock, sample.root, "docs/notes/today.md", write("today")) else {
        panic!("the file is written");
    };
    assert_eq!(written.bytes_written, 5);

    assert_eq!(text_at(&mut stock, written.new_tree, "docs/notes/today.md"), Ok(text!("today")));
    assert_eq!(text_at(&mut stock, written.new_tree, "docs/guide.md"), Ok(text!("guide")));
    assert_eq!(
        entry_at(&mut stock, written.new_tree, "src").map(|entry| entry.node),
        Some(Node::Directory(sample.src))
    );
    let absent = text!("nothing is at docs/notes/today.md");
    assert_eq!(text_at(&mut stock, sample.root, "docs/notes/today.md"), Err(absent));
}

#[test]
fn a_write_keeps_an_executable_executable_and_a_same_write_keeps_the_tree() {
    // Catches a rewrite that drops the executable bit, and a write that leaves the file as it was staging its blob
    // with nothing new to cite it, which the driver refuses as an orphan.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(written) = edited(&mut stock, sample.root, "run.sh", write("run fast")) else {
        panic!("the executable is written");
    };
    let rewritten = entry_at(&mut stock, written.new_tree, "run.sh").map(|entry| entry.node);
    assert_eq!(rewritten, Some(Node::Executable(blob_of(b"run fast"))));

    let same = edited(&mut stock, sample.root, "src/lib.rs", write("lib"));
    assert_eq!(same, Ok(EditFileOutput { new_tree: sample.root, bytes_written: 3 }));
}

#[test]
fn a_replacement_changes_the_one_occurrence_or_every_one_asked_for() {
    // Catches a replacement of the first of several occurrences when one was asked for, so an edit lands where the
    // model did not mean it, and `replace_all` replacing only the first.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(once) = edited(&mut stock, sample.root, "src/text/name.rs", write("one two one")) else {
        panic!("the file is written");
    };

    let Ok(two) = edited(&mut stock, once.new_tree, "src/text/name.rs", replace("two", "2", false)) else {
        panic!("the one occurrence is replaced");
    };
    assert_eq!(two.bytes_written, 9);
    assert_eq!(text_at(&mut stock, two.new_tree, "src/text/name.rs"), Ok(text!("one 2 one")));
    let Ok(all) = edited(&mut stock, two.new_tree, "src/text/name.rs", replace("one", "1", true)) else {
        panic!("every occurrence is replaced");
    };
    assert_eq!(text_at(&mut stock, all.new_tree, "src/text/name.rs"), Ok(text!("1 2 1")));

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
    // Catches a delete that takes a whole directory with it, one of nothing that succeeds silently, and a write over a
    // directory or a link that replaces it with a file.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let Ok(deleted) = edited(&mut stock, sample.root, "src/lib.rs", FileEdit::Delete) else {
        panic!("the file is deleted");
    };
    assert_eq!(deleted.bytes_written, 0);
    assert_eq!(entry_at(&mut stock, deleted.new_tree, "src/lib.rs"), None);
    assert_eq!(text_at(&mut stock, deleted.new_tree, "src/text/name.rs"), Ok(text!("name")));
    let Ok(unlinked) = edited(&mut stock, sample.root, "link", FileEdit::Delete) else {
        panic!("the link is deleted");
    };
    assert_eq!(entry_at(&mut stock, unlinked.new_tree, "link"), None);
    assert_eq!(entry_at(&mut stock, sample.root, "link").map(|entry| entry.node), Some(symlink("README.md")));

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
    // Catches a delete that leaves `notes` and `notes/sub` behind empty, so listing and diffing the tree still show
    // them, and one that leaves the empty root unstaged, so the tree it answers cannot be read back.
    let mut built = Builder::new();
    let nested = built.file(b"nested");
    let sub = built.directory([("nested.txt", nested)]);
    let notes = built.directory([("sub", Node::Directory(sub))]);
    let root = built.directory([("notes", Node::Directory(notes))]);
    let mut stock = Stock::of(&built.into_batch());
    let Ok(deleted) = edited(&mut stock, root, "notes/sub/nested.txt", FileEdit::Delete) else {
        panic!("the file is deleted");
    };

    let empty = Builder::new().directory([]);
    assert_eq!(deleted.new_tree, empty);
    let listed = stock.run::<ListTree>(&ListTreeInput { tree: deleted.new_tree, path: None, recursive: true });
    assert_eq!(listed.map(|listed| listed.entries), Ok(Vec::new()));
    let diffed = stock.run::<DiffTrees>(&DiffTreesInput { base: root, target: deleted.new_tree });
    let removed = vec![
        TreeChange::Removed { path: path("notes"), node: Node::Directory(notes) },
        TreeChange::Removed { path: path("notes/sub"), node: Node::Directory(sub) },
        TreeChange::Removed { path: path("notes/sub/nested.txt"), node: Node::File(blob_of(b"nested")) },
    ];
    assert_eq!(diffed.map(|diffed| diffed.changes), Ok(removed));
    let diffed = stock.run::<DiffTrees>(&DiffTreesInput { base: empty, target: deleted.new_tree });
    assert_eq!(diffed.map(|diffed| diffed.changes), Ok(Vec::new()));
}
