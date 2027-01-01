//! `ReadFile`, run over a stock.

use super::{Builder, Sample, Stock, blob_of, one_file, reading, text_content};
use crate::Node;
use crate::programs::{FileRead, ReadFile, ReadFileInput, ReadFileOutput, ReadFileResult, ReadMode};
use crate::samples::path;
use aethereal_data::{
    Budget, Digest, Plain, Schema, SchemaNodes, Str, base64, from_bytes, from_json, text, to_envelope_bytes,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Sample self-describing record used to exercise `Envelope` detection and paging in `ReadFile`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.bloomery.tree.read.asset_record")]
struct AssetRecord {
    title: Str,
    lod: u32,
    tags: Vec<Str>,
}

/// Full input for `ReadFile` with an optional [`ReadMode`].
fn input(tree: aethereal_bloomery_journal::Ref<crate::Tree>, at: &str, mode: Option<ReadMode>) -> ReadFileInput {
    ReadFileInput { mode, ..reading(tree, at) }
}

/// The one file `ReadFile` reads for `input`.
fn read_in(stock: &mut Stock, input: &ReadFileInput) -> Result<ReadFileOutput, Str> {
    stock.run::<ReadFile>(input).map(one_file)
}

/// What `ReadFile` makes of the file at `at` in the sample.
fn read(sample: &Sample, at: &str) -> Result<ReadFileOutput, Str> {
    read_in(&mut sample.stock(), &input(sample.root, at, None))
}

#[test]
fn a_file_is_read_by_walking_only_its_spine_and_numbered_from_one() {
    // Catches a read that walks the whole tree, loses line numbering, or refuses an executable.
    let sample = Sample::new();
    let mut stock = sample.stock();
    let name = read_in(&mut stock, &input(sample.root, "src/text/name.rs", None));
    assert_eq!(
        name,
        Ok(ReadFileOutput::Text {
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

    assert_eq!(read(&sample, "run.sh").map(text_content), Ok(text!("1 | run")));
}

#[test]
fn line_ranges_empty_files_and_default_line_or_byte_caps_work_cleanly() {
    // Catches off-by-one line bounds, broken pagination past 500 lines, or bad empty-file metadata.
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
        read_in(&mut stock, &input(root, "empty.txt", None)),
        Ok(ReadFileOutput::Text {
            bytes: 0,
            total_lines: 0,
            start_line: 0,
            end_line: 0,
            truncated: false,
            content: Str::default(),
        })
    );

    let slice = read_in(&mut stock, &input(root, "multi.txt", Some(ReadMode::Text { start_line: 2, end_line: 3 })));
    assert_eq!(
        slice,
        Ok(ReadFileOutput::Text {
            bytes: 23,
            total_lines: 4,
            start_line: 2,
            end_line: 3,
            truncated: false,
            content: text!("2 | beta\n3 | gamma"),
        })
    );

    let past_eof =
        read_in(&mut stock, &input(root, "multi.txt", Some(ReadMode::Text { start_line: 10, end_line: 20 })));
    assert_eq!(
        past_eof,
        Ok(ReadFileOutput::Text {
            bytes: 23,
            total_lines: 4,
            start_line: 0,
            end_line: 0,
            truncated: false,
            content: Str::default(),
        })
    );

    let first_page = read_in(&mut stock, &input(root, "big.txt", None));
    let Ok(ReadFileOutput::Text { total_lines, start_line, end_line, truncated, .. }) = first_page else {
        panic!("big.txt reads as Text");
    };
    assert_eq!((total_lines, start_line, end_line, truncated), (700, 1, 500, true));

    let second_page =
        read_in(&mut stock, &input(root, "big.txt", Some(ReadMode::Text { start_line: 501, end_line: 1000 })));
    let Ok(ReadFileOutput::Text { start_line, end_line, truncated, .. }) = second_page else {
        panic!("second page reads as Text");
    };
    assert_eq!((start_line, end_line, truncated), (501, 700, false));

    assert_eq!(
        read_in(&mut stock, &input(root, "multi.txt", Some(ReadMode::Text { start_line: 0, end_line: 2 }))),
        Err(text!("start_line must be at least 1"))
    );
    assert_eq!(
        read_in(&mut stock, &input(root, "multi.txt", Some(ReadMode::Text { start_line: 3, end_line: 2 }))),
        Err(text!("end_line (2) is before start_line (3)"))
    );
}

#[test]
fn auto_mode_decodes_envelopes_summarizes_opaque_binaries_and_explicit_modes_validate_format() {
    // Catches UTF-8 crashes on binary files, missing Envelope schema decoding/windowing, or silent format confusion
    // under explicit Text/Envelope modes.
    let record =
        AssetRecord { title: text!("hero"), lod: 3, tags: vec![text!("alpha"), text!("beta"), text!("gamma")] };
    let envelope_bytes = to_envelope_bytes(&record).expect("encode envelope");
    let opaque_bytes: [u8; 6] = [0x89, b'P', b'N', b'G', 0xff, 0x00];

    let mut built = Builder::new();
    let env_node = built.file(&envelope_bytes);
    let bin_node = built.file(&opaque_bytes);
    let txt_node = built.file(b"plain text\n");
    let root = built.directory([("form.bin", env_node), ("icon.png", bin_node), ("readme.txt", txt_node)]);
    let mut stock = Stock::of(&built.into_batch());

    let auto_env = read_in(&mut stock, &input(root, "form.bin", None));
    let (bytes, kind_name, total_lines, start_line, end_line, truncated, content) = match auto_env {
        Ok(ReadFileOutput::Envelope { bytes, kind_name, total_lines, start_line, end_line, truncated, content }) => {
            (bytes, kind_name, total_lines, start_line, end_line, truncated, content)
        }
        other => panic!("Auto mode must decode Envelope, got {other:?}"),
    };
    assert_eq!(bytes, u64::try_from(envelope_bytes.len()).unwrap_or(0));
    assert_eq!(kind_name, text!("AssetRecord"));
    assert_eq!(start_line, 1);
    assert_eq!(end_line, total_lines);
    assert!(!truncated);
    assert!(content.contains("\"title\": \"hero\""), "{content}");
    assert!(content.contains("1 | {"), "{content}");

    let paged_env =
        read_in(&mut stock, &input(root, "form.bin", Some(ReadMode::Envelope { start_line: 2, end_line: 4 })));
    let Ok(ReadFileOutput::Envelope { start_line, end_line, truncated, content, .. }) = paged_env else {
        panic!("Envelope window must succeed, got {paged_env:?}");
    };
    assert_eq!((start_line, end_line, truncated), (2, 4, false));
    assert!(content.starts_with("2 | "), "{content}");

    let auto_bin = read_in(&mut stock, &input(root, "icon.png", None));
    assert_eq!(auto_bin, Ok(ReadFileOutput::BinarySummary { bytes: 6, digest: Digest::of(&opaque_bytes) }));

    let text_on_env =
        read_in(&mut stock, &input(root, "form.bin", Some(ReadMode::Text { start_line: 1, end_line: 10 })));
    let Err(env_reason) = text_on_env else {
        panic!("Text mode must refuse Envelope");
    };
    assert!(env_reason.contains("Envelope"), "{env_reason}");

    let text_on_bin =
        read_in(&mut stock, &input(root, "icon.png", Some(ReadMode::Text { start_line: 1, end_line: 10 })));
    let Err(bin_reason) = text_on_bin else {
        panic!("Text mode must refuse opaque binary");
    };
    assert!(bin_reason.contains("not UTF-8 text"), "{bin_reason}");

    let env_on_txt =
        read_in(&mut stock, &input(root, "readme.txt", Some(ReadMode::Envelope { start_line: 1, end_line: 10 })));
    let Err(txt_reason) = env_on_txt else {
        panic!("Envelope mode must refuse plain text");
    };
    assert!(txt_reason.contains("not a valid Envelope"), "{txt_reason}");
}

#[test]
fn bytes_mode_slices_base64_cleanly_and_caps_within_budget() {
    // Catches base64 offset/length slicing bugs, missing truncation flags, or responses exceeding the 48 KiB budget.
    let raw: Vec<u8> = (0u8..=255).cycle().take(50_000).collect();
    let mut built = Builder::new();
    let big = built.file(&raw);
    let root = built.directory([("blob.bin", big)]);
    let mut stock = Stock::of(&built.into_batch());

    let head = read_in(&mut stock, &input(root, "blob.bin", Some(ReadMode::Bytes { offset_bytes: 5, max_bytes: 7 })));
    let Ok(ReadFileOutput::Bytes { bytes, offset_bytes, truncated, base64: encoded }) = head else {
        panic!("Bytes mode must return Bytes output, got {head:?}");
    };
    assert_eq!((bytes, offset_bytes, truncated), (50_000, 5, true));
    assert_eq!(base64::decode(&encoded), Some(raw[5..12].to_vec()));

    let capped =
        read_in(&mut stock, &input(root, "blob.bin", Some(ReadMode::Bytes { offset_bytes: 0, max_bytes: 50_000 })));
    let Ok(ReadFileOutput::Bytes { truncated, base64: first_chunk, .. }) = capped else {
        panic!("capped Bytes read must succeed");
    };
    assert!(truncated);
    assert!(first_chunk.len() <= 48 * 1024, "encoded len {}", first_chunk.len());
    let decoded_first = base64::decode(&first_chunk).expect("valid base64");
    assert_eq!(decoded_first, raw[..decoded_first.len()]);

    let next_offset = u64::try_from(decoded_first.len()).unwrap_or(0);
    let tail = read_in(
        &mut stock,
        &input(root, "blob.bin", Some(ReadMode::Bytes { offset_bytes: next_offset, max_bytes: 50_000 })),
    );
    let Ok(ReadFileOutput::Bytes { truncated, base64: second_chunk, .. }) = tail else {
        panic!("tail Bytes read must succeed");
    };
    assert!(!truncated);
    let decoded_second = base64::decode(&second_chunk).expect("valid base64");
    assert_eq!(decoded_second, raw[decoded_first.len()..]);

    let past =
        read_in(&mut stock, &input(root, "blob.bin", Some(ReadMode::Bytes { offset_bytes: 99_999, max_bytes: 16 })));
    assert_eq!(
        past,
        Ok(ReadFileOutput::Bytes { bytes: 50_000, offset_bytes: 99_999, truncated: false, base64: Str::default() })
    );
}

#[test]
fn read_file_input_from_json_defaults_omitted_mode_to_auto() {
    // Catches schema changes that accidentally make `mode` required in JSON tool calls when LLM callers omit it.
    let sample = Sample::new();
    let schema = SchemaNodes::of(&ReadFileInput::SHAPE);
    let tree_hex = sample.root.digest();
    let omitted_json = text!("{{\"tree\":\"{tree_hex}\",\"path\":\"src/lib.rs\"}}");
    let mut budget = Budget::new(16_384);
    let bytes = from_json(&schema, &omitted_json, &mut budget).expect("omitting mode must parse");
    let decoded: ReadFileInput = from_bytes(&bytes, &mut budget).expect("decode ReadFileInput");
    assert_eq!(decoded.mode, None);
    assert_eq!(decoded.mode.unwrap_or_default(), ReadMode::Auto);

    let explicit_bytes_json = text!(
        "{{\"tree\":\"{tree_hex}\",\"path\":\"a.bin\",\"mode\":{{\"Bytes\":{{\"offset_bytes\":\"16\",\"max_bytes\":64}}}}}}"
    );
    let explicit_raw = from_json(&schema, &explicit_bytes_json, &mut budget).expect("explicit Bytes mode must parse");
    let explicit: ReadFileInput = from_bytes(&explicit_raw, &mut budget).expect("decode explicit ReadFileInput");
    assert_eq!(explicit.mode, Some(ReadMode::Bytes { offset_bytes: 16, max_bytes: 64 }));
}

#[test]
fn what_is_not_a_file_is_refused_saying_why() {
    // Catches missing hints on absent paths or silently reading directories and symlinks.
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
}

#[test]
fn a_missed_module_is_found_in_its_directory_and_other_misses_name_the_likest_entries() {
    // Catches a guess of `foo.rs` for `foo/mod.rs` answered without the file that is there, `mod.rs` named where there
    // is none, and a hint of a large directory that lists it whole or leaves out the names nearest the one asked for.
    let mut built = Builder::new();
    let file = built.file(b"x");
    let module = built.directory([("mod.rs", file.clone())]);
    let plain = built.directory([("a.rs", file.clone())]);
    let names = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs", "f.rs", "g.rs", "view.rs", "foo"];
    let entries = names.map(|name| match name {
        "foo" => (name, Node::Directory(module)),
        _ => (name, file.clone()),
    });
    let src = built.directory(entries);
    let root = built.directory([("plain", Node::Directory(plain)), ("src", Node::Directory(src))]);
    let mut stock = Stock::of(&built.into_batch());
    let mut miss = |at: &str| read_in(&mut stock, &reading(root, at)).map(text_content);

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
            FileRead::Read { path, file: ReadFileOutput::Text { content, .. } } => (path.as_str(), content.as_str()),
            FileRead::Read { path, file } => panic!("unexpected non-Text output for {path}: {file:?}"),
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
    let bounded =
        ReadFileInput { mode: Some(ReadMode::Text { start_line: 2, end_line: 5 }), ..several(&["README.md"]) };
    let refused = "`mode` bounds one file: pass `path` without `paths`";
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
            FileRead::Read { file: ReadFileOutput::Text { content, .. }, .. } => content.len(),
            FileRead::Read { path, file } => panic!("expected Text for {path}: {file:?}"),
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

#[test]
fn several_files_auto_detects_text_envelopes_and_binary_summaries_together() {
    // Catches multi-file reads crashing on binary blobs or losing Envelope decoding under shared byte budgets.
    let record = AssetRecord { title: text!("cup"), lod: 1, tags: vec![text!("clay")] };
    let env_bytes = to_envelope_bytes(&record).expect("encode envelope");
    let raw_bin: [u8; 4] = [0xde, 0xad, 0xbe, 0xef];

    let mut built = Builder::new();
    let txt = built.file(b"hello\n");
    let env = built.file(&env_bytes);
    let bin = built.file(&raw_bin);
    let root = built.directory([("note.txt", txt), ("form.bin", env), ("mesh.sculpt", bin)]);
    let mut stock = Stock::of(&built.into_batch());

    let input = ReadFileInput {
        path: None,
        paths: Some(vec![path("note.txt"), path("form.bin"), path("mesh.sculpt")]),
        ..reading(root, "note.txt")
    };
    let Ok(ReadFileResult::Files(files)) = stock.run::<ReadFile>(&input) else {
        panic!("expected Files result");
    };
    assert_eq!(files.len(), 3);
    assert!(
        matches!(&files[0], FileRead::Read { file: ReadFileOutput::Text { content, .. }, .. } if content == "1 | hello")
    );
    assert!(
        matches!(&files[1], FileRead::Read { file: ReadFileOutput::Envelope { kind_name, .. }, .. } if kind_name == "AssetRecord")
    );
    assert!(matches!(
        &files[2],
        FileRead::Read { file: ReadFileOutput::BinarySummary { bytes: 4, digest }, .. } if *digest == Digest::of(&raw_bin)
    ));
}
