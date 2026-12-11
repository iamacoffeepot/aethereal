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
