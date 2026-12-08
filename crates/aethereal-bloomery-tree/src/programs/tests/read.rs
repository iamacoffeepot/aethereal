//! `ReadFile`, run over a stock.

use super::{Builder, Sample, Stock, blob_of};
use crate::programs::{ReadFile, ReadFileInput, ReadFileOutput};
use crate::samples::path;
use aethereal_data::{Str, text};
use alloc::vec;

/// What `ReadFile` makes of the file at `at` in the sample.
fn read(sample: &Sample, at: &str) -> Result<ReadFileOutput, Str> {
    sample.stock().run::<ReadFile>(&ReadFileInput { tree: sample.root, path: path(at) })
}

#[test]
fn a_file_is_read_by_walking_only_its_spine() {
    // Catches a read that walks the whole tree, or reads the directories one round at a time past the one holding the
    // file, and a read of an executable refused as not a file.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let name = stock.run::<ReadFile>(&ReadFileInput { tree: sample.root, path: path("src/text/name.rs") });
    let content = text!("name");
    assert_eq!(name, Ok(ReadFileOutput { blob: blob_of(b"name"), bytes: 4, content }));
    let rounds = vec![
        vec![sample.root.digest()],
        vec![sample.src.digest()],
        vec![sample.text.digest()],
        vec![blob_of(b"name").digest()],
    ];
    assert_eq!(stock.rounds(), rounds);

    assert_eq!(read(&sample, "run.sh").map(|read| read.content), Ok(text!("run")));
}

#[test]
fn what_is_not_a_text_file_is_refused_saying_why() {
    // Catches a miss read as an empty file, a directory or a link read as its contents, a file in the middle of a path
    // walked through as a directory, and bytes that are not UTF-8 read lossily.
    let sample = Sample::new();
    assert_eq!(read(&sample, "src/main.rs"), Err(text!("nothing is at src/main.rs")));
    assert_eq!(read(&sample, "absent/main.rs"), Err(text!("nothing is at absent/main.rs")));
    assert_eq!(read(&sample, "src/text"), Err(text!("src/text is a directory")));
    assert_eq!(read(&sample, "link"), Err(text!("link is a symbolic link to README.md")));
    assert_eq!(read(&sample, "README.md/x"), Err(text!("README.md is not a directory")));

    let mut built = Builder::new();
    let bytes = built.file(&[0xff, 0xfe]);
    let root = built.directory([("bytes.bin", bytes)]);
    let input = ReadFileInput { tree: root, path: path("bytes.bin") };
    assert_eq!(Stock::of(&built.into_batch()).run::<ReadFile>(&input), Err(text!("bytes.bin is not UTF-8 text")));
}
