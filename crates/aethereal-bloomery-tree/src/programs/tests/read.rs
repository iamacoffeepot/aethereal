//! `ReadFile`, run over a stock.

use super::{Builder, Sample, Stock, blob_of, one_file, reading};
use crate::Node;
use crate::programs::{FileRead, ReadFile, ReadFileInput, ReadFileOutput, ReadFileResult};
use crate::samples::path;
use aethereal_data::{Str, text};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Full input for `ReadFile` with optional line bounds.
fn input(
    tree: aethereal_bloomery_journal::Ref<crate::Tree>,
    at: &str,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> ReadFileInput {
    ReadFileInput { start_line, end_line, ..reading(tree, at) }
}

/// The one file `ReadFile` reads for `input`.
fn read_in(stock: &mut Stock, input: &ReadFileInput) -> Result<ReadFileOutput, Str> {
    stock.run::<ReadFile>(input).map(one_file)
}

/// What `ReadFile` makes of the file at `at` in the sample.
fn read(sample: &Sample, at: &str) -> Result<ReadFileOutput, Str> {
    read_in(&mut sample.stock(), &input(sample.root, at, None, None))
}

#[test]
fn a_file_is_read_by_walking_only_its_spine_and_numbered_from_one() {
    // Catches a read that walks the whole tree, loses line numbering, or refuses an executable.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let name = read_in(&mut stock, &input(sample.root, "src/text/name.rs", None, None));
    assert_eq!(
        name,
        Ok(ReadFileOutput {
            bytes: 4,
            total_lines: 1,
            start_line: 1,
            end_line: 1,
            truncated: false,
            content: text!("1 | name"),
        })
    );
    let rounds = vec![
        vec![sample.root.digest()],
        vec![sample.src.digest()],
        vec![sample.text.digest()],
        vec![blob_of(b"name").digest()],
    ];
    assert_eq!(stock.rounds(), rounds);

    assert_eq!(read(&sample, "run.sh").map(|read| read.content), Ok(text!("1 | run")));
}

#[test]
fn line_ranges_empty_files_and_default_line_or_byte_caps_work_cleanly() {
    let mut built = Builder::new();
    let empty = built.file(b"");
    let multi = built.file(b"alpha\nbeta\ngamma\ndelta\n");
    let mut big_lines = String::new();
    for line in 1..=700 {
        let _ = writeln!(big_lines, "line-{line}");
    }
    let big = built.file(big_lines.as_bytes());
    let root = built.directory([("empty.txt", empty), ("multi.txt", multi), ("big.txt", big)]);
    let mut stock = Stock::of(&built.into_batch());

    assert_eq!(
        read_in(&mut stock, &input(root, "empty.txt", None, None)),
        Ok(ReadFileOutput {
            bytes: 0,
            total_lines: 0,
            start_line: 0,
            end_line: 0,
            truncated: false,
            content: Str::default()
        })
    );

    let slice = read_in(&mut stock, &input(root, "multi.txt", Some(2), Some(3)));
    assert_eq!(
        slice,
        Ok(ReadFileOutput {
            bytes: 23,
            total_lines: 4,
            start_line: 2,
            end_line: 3,
            truncated: false,
            content: text!("2 | beta\n3 | gamma"),
        })
    );

    let past_eof = read_in(&mut stock, &input(root, "multi.txt", Some(10), None));
    assert_eq!(
        past_eof,
        Ok(ReadFileOutput {
            bytes: 23,
            total_lines: 4,
            start_line: 0,
            end_line: 0,
            truncated: false,
            content: Str::default()
        })
    );

    let first_page = read_in(&mut stock, &input(root, "big.txt", None, None));
    let Ok(first_page) = first_page else {
        panic!("big.txt reads");
    };
    assert_eq!(
        (first_page.total_lines, first_page.start_line, first_page.end_line, first_page.truncated),
        (700, 1, 500, true)
    );

    let second_page = read_in(&mut stock, &input(root, "big.txt", Some(501), None));
    let Ok(second_page) = second_page else {
        panic!("second page reads");
    };
    assert_eq!((second_page.start_line, second_page.end_line, second_page.truncated), (501, 700, false));

    assert_eq!(
        read_in(&mut stock, &input(root, "multi.txt", Some(0), None)),
        Err(text!("start_line must be at least 1"))
    );
    assert_eq!(
        read_in(&mut stock, &input(root, "multi.txt", Some(3), Some(2))),
        Err(text!("end_line (2) is before start_line (3)"))
    );
}

#[test]
fn what_is_not_a_text_file_is_refused_saying_why() {
    let sample = Sample::new();
    assert_eq!(read(&sample, "src/main.rs"), Err(text!("nothing is at src/main.rs; entries in src: lib.rs, text/")));
    let entries = "README.md, docs/, link, run.sh, src/";
    assert_eq!(
        read(&sample, "absent/main.rs"),
        Err(text!("nothing is at absent/main.rs; entries in the root: {entries}"))
    );
    assert_eq!(read(&sample, "src/text"), Err(text!("src/text is a directory")));
    assert_eq!(read(&sample, "link"), Err(text!("link is a symbolic link to README.md")));
    assert_eq!(read(&sample, "README.md/x"), Err(text!("README.md is not a directory")));

    let mut built = Builder::new();
    let bytes = built.file(&[0xff, 0xfe]);
    let root = built.directory([("bytes.bin", bytes)]);
    assert_eq!(
        read_in(&mut Stock::of(&built.into_batch()), &input(root, "bytes.bin", None, None)),
        Err(text!("bytes.bin is not UTF-8 text"))
    );
}

#[test]
fn a_missed_module_is_found_in_its_directory_and_other_misses_name_the_likest_entries() {
    // Catches a guess of `foo.rs` for `foo/mod.rs` answered without the file that is there, `mod.rs` named where there
    // is none, and a hint of a large directory that lists it whole or leaves out the names nearest the one asked for.
    let mut built = Builder::new();
    let file = built.file(b"x");
    let module = built.directory([("mod.rs", file.clone())]);
    let plain = built.directory([("a.rs", file.clone())]);
    let names = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs", "f.rs", "g.rs"];
    let [a, b, c, d, e, f, g] = names.map(|name| (name, file.clone()));
    let views = ("view.rs", file.clone());
    let src = built.directory([a, b, c, d, e, f, g, views, ("foo", Node::Directory(module))]);
    let root = built.directory([("plain", Node::Directory(plain)), ("src", Node::Directory(src))]);
    let mut stock = Stock::of(&built.into_batch());
    let mut miss = |at: &str| read_in(&mut stock, &reading(root, at)).map(|read| read.content);

    assert_eq!(miss("src/foo.rs"), Err(text!("nothing is at src/foo.rs; found src/foo/mod.rs")));
    assert_eq!(miss("plain.rs"), Err(text!("nothing is at plain.rs; entries in the root: plain/, src/")));
    let nearest = "view.rs, a.rs, b.rs, c.rs, d.rs, e.rs, f.rs, foo/, and 1 more";
    assert_eq!(miss("src/views.rs"), Err(text!("nothing is at src/views.rs; entries in src: {nearest}")));
}

#[test]
fn several_files_are_read_in_order_in_one_round_and_refused_one_by_one() {
    // Catches one missing file failing the whole call, contents answered under another file's path past a refusal, and
    // a blob read a round.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let several = |paths: &[&str]| ReadFileInput {
        path: None,
        paths: Some(paths.iter().map(|at| path(at)).collect()),
        ..reading(sample.root, "README.md")
    };
    let asked = ["src/lib.rs", "src/text", "docs/guide.md", "README.md"];
    let Ok(ReadFileResult::Files(files)) = stock.run::<ReadFile>(&several(&asked)) else {
        panic!("several paths read several files");
    };
    let told: Vec<(&str, &str)> = files
        .iter()
        .map(|file| match file {
            FileRead::Read { path, file } => (path.as_str(), file.content.as_str()),
            FileRead::Refused { path, reason } => (path.as_str(), reason.as_str()),
        })
        .collect();
    let contents = ["1 | lib", "src/text is a directory", "1 | guide", "1 | readme"];
    assert_eq!(told, asked.into_iter().zip(contents).collect::<Vec<_>>());
    let blobs = [&b"lib"[..], b"guide", b"readme"].map(|bytes| blob_of(bytes).digest());
    assert_eq!(stock.rounds().last().map(Vec::as_slice), Some(&blobs[..]));

    let too_many = stock.run::<ReadFile>(&several(&["README.md"; 17]));
    assert_eq!(too_many, Err(text!("17 files asked for: one call reads at most 16")));
    let nothing = stock.run::<ReadFile>(&several(&[]));
    assert_eq!(nothing, Err(text!("pass `path`, or `paths` to read several files")));
    let bounded = ReadFileInput { start_line: Some(2), ..several(&["README.md"]) };
    let refused = "`start_line` and `end_line` bound one file: pass `path` without `paths`";
    assert_eq!(stock.run::<ReadFile>(&bounded), Err(Str::copy_str(refused)));
}

#[test]
fn several_files_share_one_byte_budget_that_short_files_leave_to_long_ones() {
    // Catches each file given the whole budget, so a call's result is cut mid-JSON, a budget the first long file spends
    // whole, and a share that short files do not hand on.
    let mut built = Builder::new();
    let long = built.file("a line of forty bytes, its ending counted\n".repeat(3000).as_bytes());
    let wide = built.file(["w".repeat(2000), String::from("\n")].concat().repeat(400).as_bytes());
    let short = built.file(b"short");
    let root = built.directory([("long.txt", long), ("short.txt", short), ("wide.txt", wide)]);
    let mut stock = Stock::of(&built.into_batch());
    let paths = Some(vec![path("short.txt"), path("wide.txt"), path("wide.txt"), path("long.txt")]);
    let input = ReadFileInput { path: None, paths, ..reading(root, "short.txt") };
    let Ok(ReadFileResult::Files(files)) = stock.run::<ReadFile>(&input) else {
        panic!("several paths read several files");
    };
    let lengths: Vec<usize> = files
        .iter()
        .map(|file| match file {
            FileRead::Read { file, .. } => file.content.len(),
            FileRead::Refused { path, reason } => panic!("{path} reads: {reason}"),
        })
        .collect();
    let [short, first, second, long] = lengths[..] else {
        panic!("four files read, not {lengths:?}");
    };
    assert_eq!(short, "1 | short".len());
    assert!(first > 12 * 1024 && second > 12 * 1024 && long > 12 * 1024, "{lengths:?}");
    assert!(lengths.iter().sum::<usize>() <= 48 * 1024, "{lengths:?}");
}
