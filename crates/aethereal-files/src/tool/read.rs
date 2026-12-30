//! The tool that reads a file of any mount, whole or a range of it, as text or Base64 (ADR-0037).

use super::target::{MountInput, resolved};
use super::{INPUT_BYTES, MOST_BYTES, refused};
use crate::{
    ByteRange, FileRead, Files, MOUNT_PARAMS_BYTES, MountResolved, RangeRead, ReadFile, ReadRange, ResolveMount,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Bytes, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_data::{
    Bare, Bound, Budget, Encode, EncodeError, FilePath, Plain, Str, Writer, base64, from_bytes, text,
};
use aethereal_tools::{Call, Called, Tool, ToolOutput, ToolSheet, Tooling};
use std::str;

/// The bytes of [`FileContents`] beside its content: the content's count, three figures, and a flag (ADR-0002).
const FIGURES_BYTES: usize = 4 + 3 * 8 + 1;

/// How a file's bytes are written in a tool's answer, which is JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum FileEncoding {
    /// As the UTF-8 text they are: bytes that are not text are refused.
    Text,
    /// In padded Base64 (RFC 4648, section 4), whatever they are.
    Base64,
}

/// The file at `path` in `mount`, as an agent asks to read it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_file_input")]
pub struct ReadFileInput {
    /// The mount the file is in.
    pub mount: MountInput,
    /// Where it is in the mount.
    pub path: FilePath,
    /// Where in the file the read begins: its start, when left out.
    pub offset_bytes: Option<u64>,
    /// The most bytes read, never more than the tool's own limit, which it is when left out.
    pub max_bytes: Option<u32>,
    /// How the bytes are written: `Text`, when left out.
    pub encoding: Option<FileEncoding>,
}

/// What an agent reads of a file. A `FileRead` holds a blob, which has no JSON form.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.file_contents")]
pub struct FileContents {
    /// The bytes read, as text or in Base64, as asked.
    pub content: Str,
    /// Where in the file they begin.
    pub offset_bytes: u64,
    /// How many of the file's bytes were read: the next read begins this many after `offset_bytes`.
    pub bytes_read: u64,
    /// How many bytes the whole file holds.
    pub total_bytes: u64,
    /// Whether the file goes on after them.
    pub has_more: bool,
}

/// How much of a file is asked for.
#[derive(Debug, Clone, Copy, Plain)]
enum Extent {
    /// All of it, refused when it is larger than one call reads.
    Whole,
    /// The range, which one call reads.
    Range(ByteRange),
}

impl Extent {
    /// What an input's `offset_bytes` and `max_bytes` ask for: the whole file, when it has neither.
    fn of(offset_bytes: Option<u64>, max_bytes: Option<u32>) -> Self {
        let has_offset = offset_bytes.is_some();
        let has_most = max_bytes.is_some();
        if !has_offset && !has_most {
            return Self::Whole;
        }

        let most = u64::try_from(MOST_BYTES).unwrap_or(u64::MAX);
        let bytes = max_bytes.map_or(most, |max_bytes| u64::from(max_bytes).min(most));

        Self::Range(ByteRange { offset: offset_bytes.unwrap_or(0), bytes })
    }
}

/// What the tool keeps while `Files` resolves the mount: the call, and what it reads there.
#[derive(Bound)]
#[kind(name = "aether.files.read_resolving")]
pub struct Resolving {
    held: Held<Called>,
    path: FilePath,
    extent: Extent,
    encoding: FileEncoding,
}

/// What the tool keeps while `Files` reads: the call, and how its answer is written.
#[derive(Bound)]
#[kind(name = "aether.files.tool_reading")]
pub struct Reading {
    held: Held<Called>,
    offset_bytes: u64,
    encoding: FileEncoding,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_tool_config")]
pub struct ReadToolConfig;

/// The tool `read_file`: asks [`Files`] for the mount its input names, then for the file or the range of it, and
/// answers [`FileContents`].
#[derive(Debug, Plain)]
#[kind(name = "aether.files.read_tool")]
pub struct ReadTool;

#[actor(parent = Anywhere, depends(Files))]
impl ReadTool {
    fn begin(_: ReadToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let mut budget = Budget::new(INPUT_BYTES + MOUNT_PARAMS_BYTES);
        let input = match from_bytes::<ReadFileInput>(turn.read(&call.input), &mut budget) {
            Ok(input) => input,
            // The schema says a string of any spelling, and a path is narrower: the fault says which rule it broke.
            Err(fault) => return Ok(Reply::Now(Called::Refused(text!("the input of `read_file`: {fault}")))),
        };
        let ReadFileInput { mount, path: file, offset_bytes, max_bytes, encoding } = input;
        let extent = Extent::of(offset_bytes, max_bytes);
        let encoding = encoding.unwrap_or(FileEncoding::Text);

        let (held, later) = turn.hold();
        let resolving = Resolving { held, path: file, extent, encoding };
        turn.to(path::<Files>(())).ask(&ResolveMount::from(mount), &resolving)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn mount_resolved(
        &mut self,
        (answered, resolving): (Answered<MountResolved>, Resolving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Resolving { held, path: file, extent, encoding } = resolving;
        let mount = match resolved(answered) {
            Ok((mount, _)) => mount,
            Err(refusal) => return Ok(turn.answer(held, &refusal)?),
        };
        match extent {
            Extent::Whole => {
                let reading = Reading { held, offset_bytes: 0, encoding };
                turn.to(path::<Files>(())).ask(&ReadFile { mount, path: file }, &reading)?;
            }
            Extent::Range(ByteRange { offset, bytes }) => {
                let reading = Reading { held, offset_bytes: offset, encoding };
                turn.to(path::<Files>(())).ask(&ReadRange { mount, path: file, offset, bytes }, &reading)?;
            }
        }

        Ok(())
    }

    #[answer]
    fn file_read(
        &mut self,
        (answered, reading): (Answered<FileRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Reading { held, offset_bytes, encoding } = reading;
        let called = match answered {
            Answered::Yes(FileRead::Read { bytes }) => {
                let total_bytes = count(turn.read(&bytes));
                contents(turn, &bytes, Place { offset_bytes, total_bytes }, encoding)?
            }
            Answered::Yes(FileRead::Missing) => refused(MISSING),
            Answered::Yes(FileRead::Unavailable) => refused(UNAVAILABLE),
            Answered::Yes(FileRead::Failed) => refused(FAILED),
            Answered::No(_) => refused(UNANSWERED),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn range_read(
        &mut self,
        (answered, reading): (Answered<RangeRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Reading { held, offset_bytes, encoding } = reading;
        let called = match answered {
            Answered::Yes(RangeRead::Read { bytes, total_bytes }) => {
                contents(turn, &bytes, Place { offset_bytes, total_bytes }, encoding)?
            }
            Answered::Yes(RangeRead::Missing) => refused(MISSING),
            Answered::Yes(RangeRead::Unavailable) => refused(UNAVAILABLE),
            Answered::Yes(RangeRead::Failed) => refused(FAILED),
            Answered::No(_) => refused(UNANSWERED),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

const MISSING: &str = "no file is at that path";
const UNAVAILABLE: &str = "nothing serves that mount's files";
const FAILED: &str = "the file could not be read";
const UNANSWERED: &str = "`Files` did not answer";

impl Tool for ReadTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::json::<ReadFileInput>(
            text!("read_file"),
            text!(
                "Reads a file of a mount `list_mounts` lists. `mount.params` is `{{}}` (or `null`) for a mount with no \
                 fields, and a JSON object such as `{{\"bucket\":\"a\"}}` otherwise. With no `offset_bytes` or \
                 `max_bytes` the whole file is read, up to {MOST_BYTES} bytes; a larger one is read in ranges, each up \
                 to {MOST_BYTES} bytes, the next beginning at `offset_bytes` + `bytes_read` while `has_more`. \
                 `encoding` is `Text` unless it is `Base64`, for a file that is not text."
            ),
            FileContents::output(),
        )]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// How many bytes `bytes` are, as a file's length is counted.
fn count(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

/// Where in a file the bytes read begin, and how many the whole file holds.
#[derive(Debug, Clone, Copy)]
struct Place {
    offset_bytes: u64,
    total_bytes: u64,
}

impl Place {
    /// Whether the file goes on after `bytes_read` bytes from here.
    const fn has_more(self, bytes_read: u64) -> bool {
        self.offset_bytes.saturating_add(bytes_read) < self.total_bytes
    }

    /// Of `bytes`, read from here, those that are whole characters of UTF-8 text: all of them, but for a character cut
    /// short by the end of a range the file goes on after, which the next read begins with. None when they are not
    /// text, or are too few to hold the first character.
    fn text_of(self, bytes: &[u8]) -> Option<&str> {
        let error = match str::from_utf8(bytes) {
            Ok(text) => return Some(text),
            Err(error) => error,
        };
        let is_cut_short = error.error_len().is_none() && self.has_more(count(bytes));
        let whole = &bytes[..error.valid_up_to()];
        if !is_cut_short || whole.is_empty() {
            return None;
        }

        str::from_utf8(whole).ok()
    }
}

/// What the tool answers of the bytes read, in the blob `bytes`, from `place`: a [`FileContents`], built in a buffer the
/// turn hands out and put (ADR-0042).
fn contents(
    turn: &mut Turn<'_, ReadTool>,
    bytes: &Bytes,
    place: Place,
    encoding: FileEncoding,
) -> Result<Called, Fault> {
    let length = turn.read(bytes).len();
    if length > MOST_BYTES {
        return Ok(refused("the file is too large to read whole: read it in ranges, by `offset_bytes`"));
    }
    let content_bytes = match encoding {
        FileEncoding::Text => length,
        FileEncoding::Base64 => base64::encoded_len(length),
    };
    let buffer = Vec::from(turn.buffer(FIGURES_BYTES + content_bytes));
    let read = turn.read(bytes);
    let written = match encoding {
        FileEncoding::Text => {
            let Some(text) = place.text_of(read) else {
                return Ok(refused("those bytes are not text in UTF-8: read them with the `encoding` `Base64`"));
            };
            written(text, count(text.as_bytes()), place, buffer)?
        }
        FileEncoding::Base64 => {
            let mut digits = String::new();
            base64::encode(read, &mut digits);
            written(&digits, count(read), place, buffer)?
        }
    };

    Ok(Called::output(turn, written))
}

/// `content`, which `bytes_read` bytes from `place` are written as, written into `buffer` as the [`FileContents`] that
/// holds it, with no `Str` made of it: a struct is its fields' bytes in order, and a `str` is written as a `Str` is
/// (ADR-0002).
fn written(content: &str, bytes_read: u64, place: Place, buffer: Vec<u8>) -> Result<Vec<u8>, EncodeError> {
    let mut out = Writer::<Bare>::appending(buffer, ());
    content.encode(&mut out)?;
    place.offset_bytes.encode(&mut out)?;
    bytes_read.encode(&mut out)?;
    place.total_bytes.encode(&mut out)?;
    place.has_more(bytes_read).encode(&mut out)?;

    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::{FIGURES_BYTES, FileContents, Place, written};
    use aethereal_data::{Str, to_bytes};

    #[test]
    fn a_file_is_written_as_the_contents_that_hold_it() {
        // Catches the read tool's output drifting from `FileContents`, the schema its sheet names, as when the kind
        // gains a field the tool's own writing of it leaves out, and a buffer asked for too small to hold it.
        let text = "a file, with é in it";
        let bytes_read = text.len() as u64;
        let whole = FileContents {
            content: Str::copy_str(text),
            offset_bytes: 7,
            bytes_read,
            total_bytes: 100,
            has_more: true,
        };

        let written = written(text, bytes_read, Place { offset_bytes: 7, total_bytes: 100 }, Vec::new());

        assert_eq!(written.as_ref().map(Vec::len), Ok(FIGURES_BYTES + text.len()));
        assert_eq!(written, to_bytes(&whole));
    }
}
