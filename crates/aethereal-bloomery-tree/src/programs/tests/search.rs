//! `SearchTree`, run over a stock.

use super::{Builder, Stock};
use crate::programs::{SearchTree, SearchTreeInput};
use crate::samples::{name, path};
use crate::{Node, Tree};
use aethereal_data::text;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

#[test]
fn literal_case_insensitive_regex_glob_context_and_binary_skip_work() {
    let mut built = Builder::new();
    let alpha = built.file(b"fn alpha() {\n    let value = 42;\n    println!(\"Alpha\");\n}\n");
    let beta = built.file(b"fn beta() {\n    let other = 99;\n}\n");
    let doc = built.file(b"# Guide\nSee alpha() for details.\n");
    let binary = built.file(&[0x00, b'a', b'l', b'p', b'h', b'a']);
    let src = built.directory([("alpha.rs", alpha), ("beta.rs", beta)]);
    let docs = built.directory([("guide.md", doc)]);
    let root = built.directory([("bin.dat", binary), ("docs", Node::Directory(docs)), ("src", Node::Directory(src))]);
    let mut stock = Stock::of(&built.into_batch());

    // Case-sensitive literal search with glob `*.rs` skips docs and binary blobs!
    let rs_hits = stock.run::<SearchTree>(&SearchTreeInput {
        tree: root,
        query: text!("alpha"),
        path: None,
        glob: Some(text!("*.rs")),
        regex: Some(false),
        case_insensitive: Some(false),
        context_lines: Some(1),
        max_matches: None,
    });
    let Ok(rs_hits) = rs_hits else {
        panic!("rs search succeeds");
    };
    assert!(!rs_hits.truncated);
    assert_eq!(rs_hits.files_searched, 2);
    assert_eq!(rs_hits.matches.len(), 1);
    assert_eq!((rs_hits.matches[0].path.as_str(), rs_hits.matches[0].line), ("src/alpha.rs", 1));
    assert_eq!(rs_hits.matches[0].after, vec![text!("2 |     let value = 42;")]);

    // Case-insensitive literal search finds both `alpha` and `Alpha` in alpha.rs plus guide.md, skipping bin.dat.
    let ci_hits = stock.run::<SearchTree>(&SearchTreeInput {
        tree: root,
        query: text!("ALPHA"),
        path: None,
        glob: None,
        regex: Some(false),
        case_insensitive: Some(true),
        context_lines: None,
        max_matches: None,
    });
    let Ok(ci_hits) = ci_hits else {
        panic!("ci search succeeds");
    };
    let coords: Vec<(&str, u32)> = ci_hits.matches.iter().map(|m| (m.path.as_str(), m.line)).collect();
    assert_eq!(coords, vec![("docs/guide.md", 2), ("src/alpha.rs", 1), ("src/alpha.rs", 3)]);
    assert_eq!(ci_hits.files_searched, 3, "binary file is skipped");

    // Regex search using PikeVM matches numeric assignments across `src/**`.
    let pattern_hits = stock.run::<SearchTree>(&SearchTreeInput {
        tree: root,
        query: text!(r"let\s+\w+\s*=\s*\d+;"),
        path: Some(path("src")),
        glob: Some(text!("src/**/*.rs")),
        regex: Some(true),
        case_insensitive: None,
        context_lines: None,
        max_matches: None,
    });
    let Ok(pattern_hits) = pattern_hits else {
        panic!("regex search succeeds");
    };
    let re_coords: Vec<(&str, u32)> = pattern_hits.matches.iter().map(|m| (m.path.as_str(), m.line)).collect();
    assert_eq!(re_coords, vec![("src/alpha.rs", 2), ("src/beta.rs", 2)]);

    // Invalid regex and empty query fault cleanly.
    assert!(
        stock
            .run::<SearchTree>(&SearchTreeInput {
                tree: root,
                query: text!("[unclosed"),
                path: None,
                glob: None,
                regex: Some(true),
                case_insensitive: None,
                context_lines: None,
                max_matches: None,
            })
            .is_err()
    );
    assert_eq!(
        stock.run::<SearchTree>(&SearchTreeInput {
            tree: root,
            query: text!(""),
            path: None,
            glob: None,
            regex: None,
            case_insensitive: None,
            context_lines: None,
            max_matches: None,
        }),
        Err(text!("the search query is empty"))
    );
}

#[test]
fn search_short_circuits_blob_batches_when_max_matches_is_hit() {
    let mut built = Builder::new();
    let mut entries = BTreeMap::new();
    for index in 0..40u32 {
        let name = name(&format!("file_{index:02}.rs"));
        entries.insert(name, built.file(b"needle\n"));
    }
    let root = built.batch.stage(&Tree::new(entries)).expect("root stages");
    let mut stock = Stock::of(&built.into_batch());

    let Ok(res) = stock.run::<SearchTree>(&SearchTreeInput {
        tree: root,
        query: text!("needle"),
        path: None,
        glob: None,
        regex: None,
        case_insensitive: None,
        context_lines: None,
        max_matches: Some(5),
    }) else {
        panic!("capped search succeeds");
    };
    assert!(res.truncated);
    assert_eq!(res.matches.len(), 5);
    assert_eq!(res.files_searched, 5);
    // Round 0 = root tree, Round 1 = first blob batch (32 blobs); second batch of 8 blobs was NEVER fetched!
    assert_eq!(stock.rounds().len(), 2);
}

#[cfg(feature = "vault")]
#[test]
fn native_vault_search_matches_program_semantics() {
    // Catches divergence between `search_tree_in_vault` and WASI `SearchTree` across literal, case-insensitive,
    // regex, glob, scoped path, context lines, max_matches, binary skipping, and multi-directory trees.
    use crate::programs::search_tree_in_vault;
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Seq, Vault as _};
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    fn block_ready<F: Future>(future: F) -> F::Output {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut pinned = pin!(future);
        match pinned.as_mut().poll(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("in-memory vault future must complete immediately"),
        }
    }

    let mut built = Builder::new();
    let alpha = built.file(b"fn alpha() {\n    let value = 42;\n    println!(\"Alpha\");\n}\n");
    let beta = built.file(b"fn beta() {\n    let other = 99;\n}\n");
    let doc = built.file(b"# Guide\nSee alpha() for details.\n");
    let binary = built.file(&[0x00, b'a', b'l', b'p', b'h', b'a']);
    let src = built.directory([("alpha.rs", alpha), ("beta.rs", beta)]);
    let docs = built.directory([("guide.md", doc)]);
    let root = built.directory([("bin.dat", binary), ("docs", Node::Directory(docs)), ("src", Node::Directory(src))]);
    let batch = built.into_batch();

    let vault = Memory::default();
    let _ = block_ready(vault.open()).expect("memory vault opens");
    let (artifacts, events, schemas) = batch.clone().into_parts();
    let _ = block_ready(vault.append(Seq::ZERO, 1, events, artifacts, schemas)).expect("batch appends");
    let mut stock = Stock::of(&batch);

    let cases = [
        SearchTreeInput {
            tree: root,
            query: text!("alpha"),
            path: None,
            glob: Some(text!("*.rs")),
            regex: Some(false),
            case_insensitive: Some(false),
            context_lines: Some(1),
            max_matches: None,
        },
        SearchTreeInput {
            tree: root,
            query: text!("ALPHA"),
            path: None,
            glob: None,
            regex: Some(false),
            case_insensitive: Some(true),
            context_lines: None,
            max_matches: None,
        },
        SearchTreeInput {
            tree: root,
            query: text!(r"let\s+\w+\s*=\s*\d+;"),
            path: Some(path("src")),
            glob: Some(text!("src/**/*.rs")),
            regex: Some(true),
            case_insensitive: None,
            context_lines: Some(2),
            max_matches: Some(1),
        },
        SearchTreeInput {
            tree: root,
            query: text!("alpha"),
            path: Some(path("src/alpha.rs")),
            glob: None,
            regex: None,
            case_insensitive: None,
            context_lines: None,
            max_matches: None,
        },
    ];
    for input in &cases {
        let program_out = stock.run::<SearchTree>(input).expect("program search succeeds");
        let vault_out = block_ready(search_tree_in_vault(&vault, input)).expect("vault search succeeds");
        assert_eq!(vault_out, program_out);
    }

    let empty_err = block_ready(search_tree_in_vault(
        &vault,
        &SearchTreeInput {
            tree: root,
            query: text!(""),
            path: None,
            glob: None,
            regex: None,
            case_insensitive: None,
            context_lines: None,
            max_matches: None,
        },
    ));
    assert!(empty_err.is_err());
}

#[cfg(feature = "vault")]
#[test]
fn native_vault_search_handles_realistic_multi_crate_tree() {
    use crate::programs::search_tree_in_vault;
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Seq, Vault};
    use alloc::format;
    use alloc::string::String;
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    fn block_ready<F: Future>(future: F) -> F::Output {
        let mut fut = pin!(future);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("Memory vault future did not resolve immediately"),
        }
    }

    // Realistic 600-file multi-crate workspace tree scanned natively over Vault.
    let mut large = Builder::new();
    let mut crate_dirs = BTreeMap::new();
    for crate_idx in 0..12u32 {
        let mut src_files = BTreeMap::new();
        for file_idx in 0..50u32 {
            let body = if crate_idx == 7 && file_idx == 33 {
                String::from("pub fn projects_new_btn() -> Style { Style { radius: 6.0, ..Default::default() } }\n")
            } else {
                format!(
                    "pub fn module_{crate_idx}_{file_idx}() -> u32 {{\n    let x = {file_idx};\n    x + {crate_idx}\n}}\n"
                )
            };
            src_files.insert(name(&format!("mod_{file_idx:02}.rs")), large.file(body.as_bytes()));
        }
        let src_dir = large.batch.stage(&Tree::new(src_files)).expect("src dir stages");
        let mut crate_entries = BTreeMap::new();
        crate_entries.insert(name("src"), Node::Directory(src_dir));
        let crate_dir = large.batch.stage(&Tree::new(crate_entries)).expect("crate dir stages");
        crate_dirs.insert(name(&format!("crate_{crate_idx:02}")), Node::Directory(crate_dir));
    }
    let large_root = large.batch.stage(&Tree::new(crate_dirs)).expect("large root stages");
    let large_vault = Memory::default();
    let _ = block_ready(large_vault.open()).expect("large vault opens");
    let (large_artifacts, large_events, large_schemas) = large.into_batch().into_parts();
    let _ = block_ready(large_vault.append(Seq::ZERO, 1, large_events, large_artifacts, large_schemas))
        .expect("large batch appends");

    let large_out = block_ready(search_tree_in_vault(
        &large_vault,
        &SearchTreeInput {
            tree: large_root,
            query: text!("projects_new_btn"),
            path: None,
            glob: Some(text!("*.rs")),
            regex: Some(false),
            case_insensitive: Some(false),
            context_lines: Some(0),
            max_matches: Some(10),
        },
    ))
    .expect("large vault search succeeds");
    assert_eq!(large_out.files_searched, 600);
    assert_eq!(large_out.matches.len(), 1);
    assert_eq!(large_out.matches[0].path.as_str(), "crate_07/src/mod_33.rs");
    assert_eq!(large_out.matches[0].line, 1);
}
