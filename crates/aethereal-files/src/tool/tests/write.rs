//! The tool `write_file`, of content in its input.

use super::*;
use aethereal_data::base64;

/// A write of `content` as the file `f` in `mount`.
fn file(mount: MountInput, content: WriteContent) -> WriteFileInput {
    WriteFileInput { mount, path: checked("f"), content }
}

/// What the tool, set as it is by default, answers `input`.
fn write(
    harness: &mut Harness<Bench>,
    tool: ActorRef<WriteTool>,
    input: &WriteFileInput,
) -> Result<Result<FileWrittenOutput, Str>, Unheard> {
    let asked = call(harness, tool, input, Caller::Owner)?;

    outcome(harness, asked)
}

#[test]
fn text_and_base64_are_written_as_the_bytes_they_state() -> Result<(), Unheard> {
    // Catches Base64 written as its digits, a count of digits or characters answered for one of bytes, and a target
    // dropped on the way, so the file lands in another mount.
    let (mut harness, tool) = holding::<WriteTool>(WriteToolConfig::default(), Vec::new())?;

    let text = file(named::<Save>(None), WriteContent::Text(text!("é\n")));
    assert_eq!(write(&mut harness, tool, &text)?, Ok(FileWrittenOutput { bytes_written: 3 }));
    let in_bucket = named::<BucketMount>(Some(r#"{"bucket":"a"}"#));
    let digits = file(in_bucket, WriteContent::Base64(text!("//4AAQ==")));
    assert_eq!(write(&mut harness, tool, &digits)?, Ok(FileWrittenOutput { bytes_written: 4 }));

    assert_eq!(held(&mut harness, Mount::save(), "f")?.as_deref(), Some("é\n".as_bytes()));
    assert_eq!(held(&mut harness, bucket("a"), "f")?.as_deref(), Some(&[0xFF, 0xFE, 0x00, 0x01][..]));

    Ok(())
}

#[test]
fn content_at_the_limit_is_written_and_past_it_refused_in_either_form() -> Result<(), Unheard> {
    // Catches an input's budget too small for the Base64 of a file at the limit, and a limit counted in digits, which
    // refuses that file, or let past by either form.
    let (mut harness, tool) = holding::<WriteTool>(WriteToolConfig::default(), Vec::new())?;
    let digits = |count| {
        let mut digits = String::new();
        base64::encode(&vec![7; count], &mut digits);
        WriteContent::Base64(Str::from_owned(digits))
    };
    let letters = |count| WriteContent::Text(Str::from_owned("a".repeat(count)));

    for content in [digits(MOST_BYTES), letters(MOST_BYTES)] {
        let written = write(&mut harness, tool, &file(named::<Save>(None), content))?;
        assert_eq!(written, Ok(FileWrittenOutput { bytes_written: MOST_BYTES as u64 }));
    }
    for content in [digits(MOST_BYTES + 1), letters(MOST_BYTES + 1), letters(2 * MOST_BYTES)] {
        let refused = write(&mut harness, tool, &file(named::<Save>(None), content))?;
        assert!(is_refused(&refused, "too large"), "{refused:?}");
    }

    Ok(())
}

#[test]
fn a_write_that_cannot_be_done_is_refused_and_leaves_the_file_as_it_was() -> Result<(), Unheard> {
    // Catches digits that are not Base64 written as something, a mount that is not written taken, and a host's file
    // read by a tool no one set to.
    let files: Vec<(Mount, &str, &[u8])> = vec![(Mount::assets(), "f", b"asset"), (Mount::save(), "f", b"save")];
    let (mut harness, tool) = holding::<WriteTool>(WriteToolConfig::default(), files)?;

    let cases = [
        (file(named::<Save>(None), WriteContent::Base64(text!("Zm9*"))), "not padded Base64"),
        (file(named::<Assets>(None), WriteContent::Text(text!("over"))), "read-only"),
        (file(named::<BucketMount>(None), WriteContent::Text(text!("lost"))), "bucket"),
        (file(named::<Save>(None), WriteContent::HostPath(text!("/dev/null"))), "not set to read files of its host"),
    ];
    for (input, why) in cases {
        let refused = write(&mut harness, tool, &input)?;
        assert!(is_refused(&refused, why), "{why}: {refused:?}");
    }

    assert_eq!(held(&mut harness, Mount::assets(), "f")?.as_deref(), Some(&b"asset"[..]));
    assert_eq!(held(&mut harness, Mount::save(), "f")?.as_deref(), Some(&b"save"[..]));

    Ok(())
}
