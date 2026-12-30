//! The tool `read_file`.

use super::*;

/// A read of the whole of the file at `path` in `mount`, as text.
fn whole(mount: MountInput, path: &str) -> ReadFileInput {
    ReadFileInput { mount, path: checked(path), offset_bytes: None, max_bytes: None, encoding: None }
}

/// A harness running the tool over the asset `path`, which holds `bytes`.
fn over(path: &str, bytes: &[u8]) -> Result<(Harness<Bench>, ActorRef<ReadTool>), Unheard> {
    holding::<ReadTool>(ReadToolConfig, vec![(Mount::assets(), path, bytes)])
}

/// What the tool answers `input`.
fn read(
    harness: &mut Harness<Bench>,
    tool: ActorRef<ReadTool>,
    input: &ReadFileInput,
) -> Result<Result<FileContents, Str>, Unheard> {
    let asked = call(harness, tool, input, Caller::Owner)?;

    outcome(harness, asked)
}

#[test]
fn a_file_is_read_whole_and_in_ranges_that_put_together_are_it() -> Result<(), Unheard> {
    // Catches a range read from the wrong place, `has_more` wrong at the file's end, a total that is the part's, and a
    // character a range cuts in two refused, or read twice or never, by an agent that follows `bytes_read`.
    let file = "one é two é three";
    let (mut harness, tool) = over("a.txt", file.as_bytes())?;
    let total_bytes = file.len() as u64;
    let input = whole(named::<Assets>(None), "a.txt");

    let all = FileContents {
        content: Str::copy_str(file),
        offset_bytes: 0,
        bytes_read: total_bytes,
        total_bytes,
        has_more: false,
    };
    assert_eq!(read(&mut harness, tool, &input)?, Ok(all));

    let mut together = String::new();
    let mut offset_bytes = 0;
    // The first range ends inside the first `é`.
    for bytes_read in [4, 5, 5, 5] {
        let ranged = ReadFileInput { offset_bytes: Some(offset_bytes), max_bytes: Some(5), ..input.clone() };
        let Ok(part) = read(&mut harness, tool, &ranged)? else {
            panic!("the range at {offset_bytes} is read");
        };
        assert_eq!((part.offset_bytes, part.bytes_read, part.total_bytes), (offset_bytes, bytes_read, total_bytes));
        offset_bytes += part.bytes_read;
        assert_eq!(part.has_more, offset_bytes < total_bytes, "at {offset_bytes}");
        together.push_str(&part.content);
    }
    assert_eq!(together, file);

    Ok(())
}

#[test]
fn a_range_asked_for_more_than_a_call_reads_is_cut_back_and_a_whole_file_that_large_is_refused() -> Result<(), Unheard>
{
    // Catches a `max_bytes` handed on past the tool's limit, so an answer is as large as an agent cares to ask, an
    // offset alone read as the whole file, and a file past the limit answered whole.
    let (mut harness, tool) = over("large.txt", &vec![b'a'; MOST_BYTES + 1])?;
    let input = whole(named::<Assets>(None), "large.txt");

    let refused = read(&mut harness, tool, &input)?;
    assert!(is_refused(&refused, "too large"), "{refused:?}");

    let most = MOST_BYTES as u64;
    let first = ReadFileInput { max_bytes: Some(u32::MAX), ..input.clone() };
    let first = read(&mut harness, tool, &first)?.map(|part| (part.bytes_read, part.total_bytes, part.has_more));
    assert_eq!(first, Ok((most, most + 1, true)));
    let rest = ReadFileInput { offset_bytes: Some(most), ..input };
    let rest = read(&mut harness, tool, &rest)?.map(|part| (part.bytes_read, part.total_bytes, part.has_more));
    assert_eq!(rest, Ok((1, most + 1, false)));

    Ok(())
}

#[test]
fn a_file_that_is_not_text_is_read_in_base64_alone() -> Result<(), Unheard> {
    // Catches bytes that are not text answered as text with characters replaced, Base64 of something other than the
    // range, and the figures counted in digits rather than the file's bytes.
    let (mut harness, tool) = over("b.bin", &[0xFF, 0xFE, 0x00, 0x01])?;
    let text = whole(named::<Assets>(None), "b.bin");

    let refused = read(&mut harness, tool, &text)?;
    assert!(is_refused(&refused, "not text"), "{refused:?}");

    let digits = ReadFileInput { encoding: Some(FileEncoding::Base64), ..text };
    let all =
        FileContents { content: text!("//4AAQ=="), offset_bytes: 0, bytes_read: 4, total_bytes: 4, has_more: false };
    assert_eq!(read(&mut harness, tool, &digits)?, Ok(all));
    let ranged = ReadFileInput { offset_bytes: Some(1), max_bytes: Some(2), ..digits };
    let part = FileContents { content: text!("/gA="), offset_bytes: 1, bytes_read: 2, total_bytes: 4, has_more: true };
    assert_eq!(read(&mut harness, tool, &ranged)?, Ok(part));

    Ok(())
}

#[test]
fn a_file_cut_short_inside_a_character_is_not_text() -> Result<(), Unheard> {
    // Catches the rule for a character a range cuts short applied at the file's end, where no later read holds the
    // rest of it, or to a range too short for one character, which answers nothing read and more to come for good.
    let (mut harness, tool) = over("cut.txt", &[b'a', 0xC3])?;
    let refused = read(&mut harness, tool, &whole(named::<Assets>(None), "cut.txt"))?;
    assert!(is_refused(&refused, "not text"), "{refused:?}");

    let (mut harness, tool) = over("whole.txt", "é".as_bytes())?;
    let one = ReadFileInput { max_bytes: Some(1), ..whole(named::<Assets>(None), "whole.txt") };
    let refused = read(&mut harness, tool, &one)?;
    assert!(is_refused(&refused, "not text"), "{refused:?}");

    Ok(())
}

#[test]
fn a_mount_is_read_by_its_kind_s_name_and_params() -> Result<(), Unheard> {
    // Catches a target dropped on the way to `Files`, so one bucket is read for another, and a mount that cannot be
    // resolved, or a file that is not there, refused with nothing an agent could put it right by.
    let files: Vec<(Mount, &str, &[u8])> = vec![(bucket("a"), "f", b"in a"), (bucket("b"), "f", b"in b")];
    let (mut harness, tool) = holding::<ReadTool>(ReadToolConfig, files)?;

    for (params, content) in [(r#"{"bucket":"a"}"#, "in a"), (r#"{"bucket":"b"}"#, "in b")] {
        let read = read(&mut harness, tool, &whole(named::<BucketMount>(Some(params)), "f"))?;
        assert_eq!(read.map(|contents| contents.content), Ok(Str::copy_str(content)));
    }

    let unknown = MountInput { kind: KindName::new("aether.files.nowhere"), params: Json::empty_object() };
    let cases = [
        (whole(unknown, "f"), "aether.files.test.tool_bucket"),
        (whole(named::<BucketMount>(None), "f"), "bucket"),
        (whole(named::<BucketMount>(Some(r#"{"bucket":"c"}"#)), "f"), "no file is at that path"),
    ];
    for (input, why) in cases {
        let refused = read(&mut harness, tool, &input)?;
        assert!(is_refused(&refused, why), "{why}: {refused:?}");
    }

    Ok(())
}
