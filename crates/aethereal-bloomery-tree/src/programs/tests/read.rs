//! `ReadFile`, run over a stock.

use super::{Builder, Sample, Stock, blob_of};
use crate::programs::{ReadFile, ReadFileInput, ReadFileOutput};
use crate::samples::path;
use aethereal_data::{Str, text};
use alloc::string::String;
use alloc::vec;
use core::fmt::Write as _;

/// Full input for `ReadFile` with optional line bounds.
fn input(
    tree: aethereal_bloomery_journal::Ref<crate::Tree>,
    at: &str,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> ReadFileInput {
    ReadFileInput { tree, path: path(at), start_line, end_line }
}

/// What `ReadFile` makes of the file at `at` in the sample.
fn read(sample: &Sample, at: &str) -> Result<ReadFileOutput, Str> {
    sample.stock().run::<ReadFile>(&input(sample.root, at, None, None))
}

#[test]
fn a_file_is_read_by_walking_only_its_spine_and_numbered_from_one() {
    // Catches a read that walks the whole tree, loses line numbering, or refuses an executable.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let name = stock.run::<ReadFile>(&input(sample.root, "src/text/name.rs", None, None));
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
    for line in 1..=450 {
        let _ = writeln!(big_lines, "line-{line}");
    }
    let big = built.file(big_lines.as_bytes());
    let root = built.directory([("empty.txt", empty), ("multi.txt", multi), ("big.txt", big)]);
    let mut stock = Stock::of(&built.into_batch());

    assert_eq!(
        stock.run::<ReadFile>(&input(root, "empty.txt", None, None)),
        Ok(ReadFileOutput {
            bytes: 0,
            total_lines: 0,
            start_line: 0,
            end_line: 0,
            truncated: false,
            content: Str::default()
        })
    );

    let slice = stock.run::<ReadFile>(&input(root, "multi.txt", Some(2), Some(3)));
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

    let past_eof = stock.run::<ReadFile>(&input(root, "multi.txt", Some(10), None));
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

    let first_page = stock.run::<ReadFile>(&input(root, "big.txt", None, None));
    let Ok(first_page) = first_page else {
        panic!("big.txt reads");
    };
    assert_eq!(
        (first_page.total_lines, first_page.start_line, first_page.end_line, first_page.truncated),
        (450, 1, 400, true)
    );

    let second_page = stock.run::<ReadFile>(&input(root, "big.txt", Some(401), None));
    let Ok(second_page) = second_page else {
        panic!("second page reads");
    };
    assert_eq!((second_page.start_line, second_page.end_line, second_page.truncated), (401, 450, false));

    assert_eq!(
        stock.run::<ReadFile>(&input(root, "multi.txt", Some(0), None)),
        Err(text!("start_line must be at least 1"))
    );
    assert_eq!(
        stock.run::<ReadFile>(&input(root, "multi.txt", Some(3), Some(2))),
        Err(text!("end_line (2) is before start_line (3)"))
    );
}

#[test]
fn what_is_not_a_text_file_is_refused_saying_why() {
    let sample = Sample::new();
    assert_eq!(read(&sample, "src/main.rs"), Err(text!("nothing is at src/main.rs")));
    assert_eq!(read(&sample, "absent/main.rs"), Err(text!("nothing is at absent/main.rs")));
    assert_eq!(read(&sample, "src/text"), Err(text!("src/text is a directory")));
    assert_eq!(read(&sample, "link"), Err(text!("link is a symbolic link to README.md")));
    assert_eq!(read(&sample, "README.md/x"), Err(text!("README.md is not a directory")));

    let mut built = Builder::new();
    let bytes = built.file(&[0xff, 0xfe]);
    let root = built.directory([("bytes.bin", bytes)]);
    assert_eq!(
        Stock::of(&built.into_batch()).run::<ReadFile>(&input(root, "bytes.bin", None, None)),
        Err(text!("bytes.bin is not UTF-8 text"))
    );
}
