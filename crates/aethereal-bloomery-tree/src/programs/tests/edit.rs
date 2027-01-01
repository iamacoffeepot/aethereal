//! `EditFile`, run over a stock.

use super::{Builder, Sample, Stock, listing, one_file, reading, text_content};
use crate::SymlinkTarget;
use crate::programs::{
    ChangeStatus, DiffTrees, DiffTreesInput, DirectoryPath, EditFile, EditFileInput, EditFileOutput, EntryKind,
    FileEdit, ListTree, ListTreeInput, ListedEntry, ReadFile, ReadFileInput, ReadFileOutput, ReadMode, TextEdit,
};
use crate::samples::{name, path};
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
    stock.run::<ReadFile>(&reading(tree, at)).map(|read| match one_file(read) {
        ReadFileOutput::Text { content, .. } => content,
        other => panic!("expected Text at {at}, got {other:?}"),
    })
}

/// The entry at `at` in `tree`, if any.
fn entry_at(stock: &mut Stock, tree: Ref<crate::Tree>, at: &str) -> Option<ListedEntry> {
    let input = ListTreeInput { recursive: Some(true), ..listing(tree) };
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
    let listed = stock.run::<ListTree>(&ListTreeInput { recursive: Some(true), ..listing(deleted.new_tree) });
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

mod link_tests {
    use super::*;
    use crate::programs::{SearchTree, SearchTreeInput};
    use crate::{BranchLink, LinkTarget, Node, Tree};
    use aethereal_bloomery_journal::{Ref, Symbol};

    /// Builds a stock holding `assets/zephyr` (tree link), `assets/hero.sculpt` (blob link), and local `world.rs`.
    fn linked_stock() -> (Stock, Ref<Tree>, Symbol) {
        let head = Symbol::new("project/character-atelier");
        let mut built = Builder::new();
        let shader = built.file(b"fn fs_main() -> vec4<f32> {\n    return vec4<f32>(1.0);\n}\n");
        let sculpt = built.file(b"zephyr-sculpt-v1\n");
        let zephyr_dir = built.directory([("shader.wgsl", shader), ("zephyr.sculpt", sculpt.clone())]);
        let Node::File(sculpt_blob) = sculpt else {
            panic!("sculpt is a file");
        };

        let dir_link = BranchLink {
            target: LinkTarget::Tree(zephyr_dir),
            head,
            source_path: Some(path("exports/zephyr")),
            follow: true,
        };
        let file_link = BranchLink {
            target: LinkTarget::Blob(sculpt_blob),
            head,
            source_path: Some(path("exports/zephyr/zephyr.sculpt")),
            follow: false,
        };
        let assets = built.directory([("hero.sculpt", Node::Link(file_link)), ("zephyr", Node::Link(dir_link))]);
        let world_rs = built.file(b"pub fn tick() {}\n");
        let root = built.directory([("assets", Node::Directory(assets)), ("world.rs", world_rs)]);

        (Stock::of(&built.into_batch()), root, head)
    }

    #[test]
    fn programs_read_list_and_search_through_branch_links() {
        // Catches ReadFile, ListTree, and SearchTree failing to traverse LinkTarget::Tree or LinkTarget::Blob links.
        let (mut stock, root, head) = linked_stock();

        let read_shader =
            stock.run::<ReadFile>(&reading(root, "assets/zephyr/shader.wgsl")).map(|read| text_content(one_file(read)));
        assert!(read_shader.as_ref().is_ok_and(|out| out.contains("fn fs_main()")));

        let read_zephyr =
            stock.run::<ReadFile>(&reading(root, "assets/hero.sculpt")).map(|read| text_content(one_file(read)));
        assert!(read_zephyr.as_ref().is_ok_and(|out| out.contains("zephyr-sculpt-v1")));

        let listed_zephyr = stock
            .run::<ListTree>(&ListTreeInput { path: Some(DirectoryPath::At(path("assets/zephyr"))), ..listing(root) })
            .expect("list inside linked directory");
        assert_eq!(
            listed_zephyr.entries.iter().map(|entry| entry.path.clone()).collect::<Vec<_>>(),
            vec![path("assets/zephyr/shader.wgsl"), path("assets/zephyr/zephyr.sculpt")]
        );

        let listed_assets = stock
            .run::<ListTree>(&ListTreeInput { path: Some(DirectoryPath::At(path("assets"))), ..listing(root) })
            .expect("list mount parent");
        assert!(matches!(listed_assets.entries[1].kind, EntryKind::Link { head: h, follow: true, .. } if h == head));

        let searched = stock
            .run::<SearchTree>(&SearchTreeInput {
                tree: root,
                query: Str::from_static("zephyr-sculpt-v1"),
                path: None,
                glob: None,
                regex: None,
                case_insensitive: None,
                context_lines: None,
                max_matches: None,
            })
            .expect("search through links");
        assert_eq!(
            searched.matches.iter().map(|hit| hit.path.clone()).collect::<Vec<_>>(),
            vec![path("assets/hero.sculpt"), path("assets/zephyr/zephyr.sculpt")]
        );
    }

    #[test]
    fn a_cycle_of_links_ends_every_walk_with_an_error() {
        // Catches a walk of a store whose links lead back to where they are mounted that follows them until its paths
        // no longer fit, or one that will not follow a link again where it is asked for by name.
        let mut built = Builder::new();
        let note = built.file(b"note");
        let looped = built.directory([("note.txt", note.clone())]);
        let link = BranchLink {
            target: LinkTarget::Tree(looped),
            head: Symbol::new("branch/looped"),
            source_path: None,
            follow: false,
        };
        let mut stock = Stock::of(&built.into_batch());
        stock.forge(looped, &Tree::new([(name("loop"), Node::Link(link)), (name("note.txt"), note)].into()));

        let beneath = |links: usize| ["loop/".repeat(links).as_str(), "note.txt"].concat();
        let deep = stock.run::<ReadFile>(&reading(looped, &beneath(16))).map(|read| text_content(one_file(read)));
        assert_eq!(deep, Ok(text!("1 | note")));
        let refused = Err(text!("{}loop is a cross-branch link nested past the 16 a walk follows", "loop/".repeat(16)));
        let deeper = stock.run::<ReadFile>(&reading(looped, &beneath(17))).map(|read| text_content(one_file(read)));
        assert_eq!(deeper, refused);

        let shallow = stock.run::<ListTree>(&ListTreeInput { max_depth: Some(3), ..listing(looped) });
        assert_eq!(shallow.map(|listed| listed.total_seen), Ok(6));
        let whole = stock.run::<ListTree>(&ListTreeInput { recursive: Some(true), ..listing(looped) });
        assert_eq!(whole.map(|listed| listed.entries.len()), refused.clone().map(|_: Str| 0));
        let searched = stock.run::<SearchTree>(&SearchTreeInput {
            tree: looped,
            query: text!("note"),
            path: None,
            glob: None,
            regex: None,
            case_insensitive: None,
            context_lines: None,
            max_matches: None,
        });
        assert_eq!(searched.map(|found| found.matches.len()), refused.map(|_: Str| 0));
    }

    #[test]
    fn edit_file_refuses_mutations_at_or_inside_branch_links() {
        // Catches EditFile allowing Write, Replace, Delete, or Move into or over a read-only cross-branch link.
        let (mut stock, root, _) = linked_stock();

        let expected = "path 'assets/zephyr/shader.wgsl' is inside read-only link 'assets/zephyr' from 'project/character-atelier'";
        for edit in [
            FileEdit::Write { content: Str::from_static("hacked") },
            FileEdit::Replace { old: Str::from_static("1.0"), new: Str::from_static("0.0"), replace_all: false },
            FileEdit::Delete,
        ] {
            let refused =
                stock.run::<EditFile>(&EditFileInput { tree: root, path: path("assets/zephyr/shader.wgsl"), edit });
            assert_eq!(refused, Err(Str::from_static(expected)));
        }

        let refused_leaf = stock.run::<EditFile>(&EditFileInput {
            tree: root,
            path: path("assets/hero.sculpt"),
            edit: FileEdit::Write { content: Str::from_static("overwrite") },
        });
        assert_eq!(
            refused_leaf,
            Err(Str::from_static(
                "path 'assets/hero.sculpt' is inside read-only link 'assets/hero.sculpt' from 'project/character-atelier'"
            ))
        );

        let refused_move_into = stock.run::<EditFile>(&EditFileInput {
            tree: root,
            path: path("world.rs"),
            edit: FileEdit::Move { to: path("assets/zephyr/world.rs") },
        });
        assert_eq!(
            refused_move_into,
            Err(Str::from_static(
                "path 'assets/zephyr/world.rs' is inside read-only link 'assets/zephyr' from 'project/character-atelier'"
            ))
        );
    }
}

#[cfg(feature = "vault")]
#[test]
fn edit_files_in_vault_applies_batched_edits_stages_batch_and_infers_crate_dir() {
    use crate::programs::{SearchTreeInput, edit_files_in_vault, search_tree_in_vault};
    use crate::samples::name;
    use crate::{Node, Tree};
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Seq, Vault};
    use aethereal_data::{Str, text};
    use alloc::collections::BTreeMap;
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    fn block_ready<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("Memory vault future unexpectedly yielded Pending"),
        }
    }

    let mut builder = Builder::new();
    let mut src_files = BTreeMap::new();
    src_files.insert(name("lib.rs"), builder.file(b"pub fn colour() -> &'static str {\n    \"#262b36\"\n}\n"));
    src_files.insert(name("old.rs"), builder.file(b"pub const DEAD: u32 = 1;\n"));
    let src_dir = builder.batch.stage(&Tree::new(src_files)).expect("src dir stages");

    let mut demo_entries = BTreeMap::new();
    demo_entries.insert(name("Cargo.toml"), builder.file(b"[package]\nname = \"demo\"\nversion = \"0.1.0\"\n"));
    demo_entries.insert(name("src"), Node::Directory(src_dir));
    let demo_dir = builder.batch.stage(&Tree::new(demo_entries)).expect("demo dir stages");

    let mut crates_entries = BTreeMap::new();
    crates_entries.insert(name("demo"), Node::Directory(demo_dir));
    let crates_dir = builder.batch.stage(&Tree::new(crates_entries)).expect("crates dir stages");

    let mut root_entries = BTreeMap::new();
    root_entries.insert(name("crates"), Node::Directory(crates_dir));
    let base = builder.batch.stage(&Tree::new(root_entries)).expect("root stages");

    let vault = Memory::default();
    let _ = block_ready(vault.open()).expect("vault opens");
    let (artifacts, events, schemas) = builder.into_batch().into_parts();
    let _ = block_ready(vault.append(Seq::ZERO, 1, events, artifacts, schemas)).expect("seed batch appends");

    let edits = vec![
        (
            path("crates/demo/src/lib.rs"),
            FileEdit::Replace {
                old: Str::from_static("\"#262b36\""),
                new: Str::from_static("\"#3b82f6\""),
                replace_all: false,
            },
        ),
        (
            path("crates/demo/src/extra.rs"),
            FileEdit::Write { content: Str::from_static("pub const EXTRA: bool = true;\n") },
        ),
        (path("crates/demo/src/old.rs"), FileEdit::Delete),
    ];

    let (new_tree, edit_batch, inferred_crate_dir) =
        block_ready(edit_files_in_vault(&vault, base, &edits)).expect("edit_files_in_vault succeeds");

    assert_ne!(new_tree, base);
    assert_eq!(inferred_crate_dir, Some(text!("crates/demo")));
    assert!(!edit_batch.artifacts().is_empty());

    let (edit_artifacts, edit_events, edit_schemas) = edit_batch.into_parts();
    let _ =
        block_ready(vault.append(Seq::ZERO, 2, edit_events, edit_artifacts, edit_schemas)).expect("edit batch appends");

    let found = block_ready(search_tree_in_vault(
        &vault,
        &SearchTreeInput {
            tree: new_tree,
            query: Str::from_static("#3b82f6"),
            path: None,
            glob: None,
            case_insensitive: Some(false),
            regex: Some(false),
            context_lines: Some(0),
            max_matches: None,
        },
    ))
    .expect("search updated tree");
    assert_eq!(found.matches.len(), 1);
    assert_eq!(found.matches[0].path.as_str(), "crates/demo/src/lib.rs");

    let deleted = block_ready(search_tree_in_vault(
        &vault,
        &SearchTreeInput {
            tree: new_tree,
            query: Str::from_static("DEAD"),
            path: None,
            glob: None,
            case_insensitive: Some(false),
            regex: Some(false),
            context_lines: Some(0),
            max_matches: None,
        },
    ))
    .expect("search deleted file");
    assert!(deleted.matches.is_empty());
}

/// Sample `Plain + Migrate` record stored in an `Envelope` file to verify `WriteEnvelope` round-trips.
#[derive(Debug, Clone, PartialEq, Eq, aethereal_data::Plain, aethereal_data::Migrate)]
#[kind(name = "test.bloomery.tree.edit.form_doc")]
struct FormDoc {
    name: Str,
    steps: u32,
    enabled: bool,
}

#[test]
fn write_envelope_roundtrips_through_read_file_and_rejects_invalid_json_or_non_envelopes() {
    // Catches schema corruption on Envelope re-encoding, lost KindHead identity, or missing validation errors.
    use aethereal_data::{Budget, base64, from_envelope_bytes, to_envelope_bytes};
    use alloc::string::String;

    let initial = FormDoc { name: text!("vase"), steps: 12, enabled: true };
    let initial_bytes = to_envelope_bytes(&initial).expect("encode initial envelope");

    let mut built = Builder::new();
    let form = built.file(&initial_bytes);
    let assets = built.directory([("form.bin", form)]);
    let plain = built.file(b"not an envelope\n");
    let root = built.directory([("assets", crate::Node::Directory(assets)), ("notes.txt", plain)]);
    let mut stock = Stock::of(&built.into_batch());

    // Step 1: read_file Auto decodes the Envelope into line-numbered pretty JSON.
    let read_before = stock.run::<ReadFile>(&reading(root, "assets/form.bin")).map(one_file);
    let Ok(ReadFileOutput::Envelope { kind_name, content, .. }) = read_before else {
        panic!("expected Envelope output, got {read_before:?}");
    };
    assert_eq!(kind_name, text!("FormDoc"));

    // Strip the "{line} | " prefixes and mutate the JSON like an agent editing the file.
    let raw_json: String = content
        .lines()
        .map(|line| line.split_once(" | ").map_or(line, |(_, body)| body))
        .collect::<Vec<_>>()
        .join("\n");
    let edited_json = raw_json.replace("\"vase\"", "\"chalice\"").replace("12", "24");

    // Step 2: write the mutated JSON back via FileEdit::WriteEnvelope.
    let edit_result = edited(
        &mut stock,
        root,
        "assets/form.bin",
        FileEdit::WriteEnvelope { value_json: Str::from_owned(edited_json) },
    );
    let updated = edit_result.expect("WriteEnvelope must succeed on valid JSON");
    assert!(updated.bytes_written > 0);
    assert_eq!(updated.total_lines, 0);

    // Step 3: read back via ReadMode::Bytes and decode with from_envelope_bytes to prove exact canonical Envelope.
    let raw_read = stock
        .run::<ReadFile>(&ReadFileInput {
            mode: Some(ReadMode::Bytes { offset_bytes: 0, max_bytes: 4096 }),
            ..reading(updated.new_tree, "assets/form.bin")
        })
        .map(one_file);
    let Ok(ReadFileOutput::Bytes { base64: encoded, truncated: false, .. }) = raw_read else {
        panic!("expected full Bytes read, got {raw_read:?}");
    };
    let roundtrip_bytes = base64::decode(&encoded).expect("valid base64");
    let decoded: FormDoc = from_envelope_bytes(&roundtrip_bytes, &mut Budget::new(16_384)).expect("decode FormDoc");
    assert_eq!(decoded, FormDoc { name: text!("chalice"), steps: 24, enabled: true });

    // Step 4: read_file Auto reflects the updated JSON immediately.
    let read_after = stock.run::<ReadFile>(&reading(updated.new_tree, "assets/form.bin")).map(one_file);
    let Ok(ReadFileOutput::Envelope { content: after_content, .. }) = read_after else {
        panic!("expected Envelope output after edit");
    };
    assert!(after_content.contains("\"chalice\""), "{after_content}");
    assert!(after_content.contains("24"), "{after_content}");

    // Refusals: schema type mismatch, missing file, non-Envelope file.
    let bad_schema = edited(
        &mut stock,
        root,
        "assets/form.bin",
        FileEdit::WriteEnvelope { value_json: Str::from_static(r#"{"name":"x","steps":"bad","enabled":true}"#) },
    );
    let Err(schema_err) = bad_schema else {
        panic!("bad schema JSON must be refused");
    };
    assert!(schema_err.contains("steps"), "{schema_err}");

    let missing =
        edited(&mut stock, root, "assets/absent.bin", FileEdit::WriteEnvelope { value_json: Str::from_static("{}") });
    assert!(missing.is_err());

    let non_env = edited(&mut stock, root, "notes.txt", FileEdit::WriteEnvelope { value_json: Str::from_static("{}") });
    let Err(non_env_err) = non_env else {
        panic!("non-Envelope file must be refused");
    };
    assert!(non_env_err.contains("Envelope"), "{non_env_err}");
}

#[test]
fn write_bytes_creates_binary_files_and_rejects_invalid_base64() {
    // Catches base64 decoding bugs, missing parent directory creation, or silent acceptance of malformed base64.
    use aethereal_data::base64;
    use alloc::string::String;

    let sample = Sample::new();
    let mut stock = sample.stock();
    let payload: [u8; 8] = [0x00, 0x01, 0x7f, 0x80, 0xfe, 0xff, b'A', b'Z'];
    let mut encoded = String::new();
    base64::encode(&payload, &mut encoded);

    let write_result = edited(
        &mut stock,
        sample.root,
        "assets/textures/tile.bin",
        FileEdit::WriteBytes { base64: Str::copy_str(&encoded) },
    );
    let written = write_result.expect("WriteBytes must create missing parent dirs and write blob");
    assert_eq!((written.bytes_written, written.total_lines), (8, 0));

    let read_back = stock
        .run::<ReadFile>(&ReadFileInput {
            mode: Some(ReadMode::Bytes { offset_bytes: 0, max_bytes: 64 }),
            ..reading(written.new_tree, "assets/textures/tile.bin")
        })
        .map(one_file);
    assert_eq!(
        read_back,
        Ok(ReadFileOutput::Bytes { bytes: 8, offset_bytes: 0, truncated: false, base64: Str::from_owned(encoded) })
    );

    let bad =
        edited(&mut stock, sample.root, "assets/bad.bin", FileEdit::WriteBytes { base64: text!("not base64!!!") });
    let Err(reason) = bad else {
        panic!("invalid base64 must be refused");
    };
    assert!(reason.contains("invalid base64"), "{reason}");

    let dir = edited(&mut stock, sample.root, "src", FileEdit::WriteBytes { base64: text!("AAAA") });
    assert_eq!(dir, Err(text!("src is a directory")));
}

#[cfg(feature = "vault")]
#[test]
fn edit_files_in_vault_supports_write_envelope_and_write_bytes() {
    // Catches vault-direct edits diverging from pure EditFile on WriteEnvelope or WriteBytes.
    use crate::programs::edit_files_in_vault;
    use crate::{Node, Tree};
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Batch, Blob, Found, Seq, Vault};
    use aethereal_data::{
        Budget, Kind, KindId, base64, from_bytes, from_envelope_bytes, to_envelope_bytes, verify_framed,
    };
    use alloc::collections::BTreeMap;
    use alloc::string::String;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    fn block_ready<F: core::future::Future>(future: F) -> F::Output {
        let mut context = Context::from_waker(Waker::noop());
        match pin!(future).poll(&mut context) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("Memory vault future unexpectedly yielded Pending"),
        }
    }

    let initial = FormDoc { name: text!("bowl"), steps: 4, enabled: false };
    let initial_env = to_envelope_bytes(&initial).expect("encode initial envelope");
    let mut batch = Batch::new();
    let form_blob = batch.stage(&Blob(initial_env)).expect("stage form blob");
    let base =
        batch.stage(&Tree::new(BTreeMap::from([(name("form.bin"), Node::File(form_blob))]))).expect("stage root");

    let vault = Memory::default();
    let _ = block_ready(vault.open()).expect("vault opens");
    let (artifacts, events, schemas) = batch.into_parts();
    let _ = block_ready(vault.append(Seq::ZERO, 1, events, artifacts, schemas)).expect("seed appends");

    let raw_payload: [u8; 5] = [0x10, 0x20, 0x30, 0xfe, 0xff];
    let mut encoded = String::new();
    base64::encode(&raw_payload, &mut encoded);

    let edits = vec![
        (
            path("form.bin"),
            FileEdit::WriteEnvelope { value_json: Str::from_static(r#"{"name":"plate","steps":9,"enabled":true}"#) },
        ),
        (path("raw.bin"), FileEdit::WriteBytes { base64: Str::from_owned(encoded) }),
    ];

    let (new_tree, edit_batch, _) =
        block_ready(edit_files_in_vault(&vault, base, &edits)).expect("vault envelope and bytes edits succeed");
    let (edit_artifacts, edit_events, edit_schemas) = edit_batch.into_parts();
    let _ = block_ready(vault.append(Seq::ZERO, 2, edit_events, edit_artifacts, edit_schemas)).expect("edit appends");

    let read_tree = |digest| {
        let Found::Found(stored) = block_ready(vault.read_artifact(digest)).expect("read tree") else {
            panic!("tree missing");
        };
        let payload = verify_framed(&stored.framed, digest, Tree::KEY, KindId::of::<Tree>()).expect("verify tree");
        from_bytes::<Tree>(payload, &mut Budget::new(1 << 20)).expect("decode tree")
    };
    let read_blob = |digest| {
        let Found::Found(stored) = block_ready(vault.read_artifact(digest)).expect("read blob") else {
            panic!("blob missing");
        };
        let payload = verify_framed(&stored.framed, digest, Blob::KEY, KindId::of::<Blob>()).expect("verify blob");
        from_bytes::<Blob>(payload, &mut Budget::new(1 << 20)).expect("decode blob")
    };

    let tree = read_tree(new_tree.digest());
    let Some(Node::File(form_ref)) = tree.get("form.bin") else {
        panic!("form.bin missing");
    };
    let updated_form_blob = read_blob(form_ref.digest());
    let decoded: FormDoc =
        from_envelope_bytes(&updated_form_blob.0, &mut Budget::new(16_384)).expect("decode updated FormDoc");
    assert_eq!(decoded, FormDoc { name: text!("plate"), steps: 9, enabled: true });

    let Some(Node::File(raw_ref)) = tree.get("raw.bin") else {
        panic!("raw.bin missing");
    };
    assert_eq!(read_blob(raw_ref.digest()).0, raw_payload);
}
