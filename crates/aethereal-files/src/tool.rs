//! The file capability's tools (ADR-0037, ADR-0039).

use crate::{FileRead, FileWritten, Files, Mount, ReadFile, WriteFile, Writes};
use aethereal_actor::{ActorRef, Answered, Anywhere, Bytes, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_data::{
    Bare, Bound, Budget, Encode, EncodeError, FilePath, Plain, Schema, SchemaNodes, Str, Writer, from_bytes, text,
    to_bytes,
};
use aethereal_tools::{Call, Called, Done, Output, Tool, ToolSheet, Tooling};
use std::collections::BTreeMap;

/// The most bytes of a file the tool answers with: past it, the tool refuses. Its answer holds the text in a blob,
/// which no mail's `read_limit` weighs (ADR-0042).
const MOST_BYTES: usize = 256 * 1024;
/// The most bytes reading an input may take. A path is short.
const INPUT_BYTES: usize = 8 * 1024;
/// The most bytes of text the write tool writes, which bounds its input as a file's answer bounds the read tool's.
const MOST_WRITE_BYTES: usize = MOST_BYTES;
/// The most bytes reading the write tool's input may take: its text and its path.
const WRITE_INPUT_BYTES: usize = MOST_WRITE_BYTES + INPUT_BYTES;
/// The bytes of a text's count, written before it (ADR-0002).
const COUNT_BYTES: usize = 4;

/// What an agent reads of a file: its text. A `FileRead` holds a blob, which has no JSON form.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.file_contents")]
pub struct FileContents {
    pub text: Str,
}

/// One of the four mounts every host has, as an agent names it: a mount's target is bytes, which an agent does not
/// write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum BuiltIn {
    /// The files the program ships with: read, never written.
    Assets,
    /// What the program saves: read and written.
    Save,
    /// The guest modules the program runs: read, never written.
    Code,
    /// What the program caches: read and written.
    Cache,
}

impl From<BuiltIn> for Mount {
    fn from(named: BuiltIn) -> Self {
        match named {
            BuiltIn::Assets => Self::assets(),
            BuiltIn::Save => Self::save(),
            BuiltIn::Code => Self::code(),
            BuiltIn::Cache => Self::cache(),
        }
    }
}

/// The file of text at `path` in `namespace`, as an agent asks to read it.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_text")]
pub struct ReadText {
    /// The mount the file is in.
    #[flag(position)]
    pub namespace: BuiltIn,
    /// Where it is in the mount.
    #[flag(position)]
    pub path: FilePath,
}

/// A file of text at `path` in `namespace`, as the agent writes it: a `WriteFile`'s bytes have a hexadecimal JSON form,
/// and an agent writes text.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.text_file")]
pub struct TextFile {
    /// The mount the file is in, one that is written.
    #[flag(position)]
    pub namespace: BuiltIn,
    /// Where it is in the mount.
    #[flag(position)]
    pub path: FilePath,
    /// The whole file.
    #[flag(position)]
    pub text: Str,
}

/// What a tool keeps for a request it asked: which it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.tool_calling")]
pub struct Calling {
    number: u64,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_tool_config")]
pub struct ReadToolConfig;

/// The tool `read_file`: asks [`Files`] to read the file its input names, and answers the file's text. A file that is
/// not UTF-8 is refused, as an agent reads text.
#[derive(Bound)]
#[kind(name = "aether.files.read_tool")]
pub struct ReadTool {
    /// The calls it holds, each by the number of the read it asked for it.
    calls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

#[actor(parent = Anywhere, depends(Files))]
impl ReadTool {
    fn begin(_: ReadToolConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let Ok(named) = from_bytes::<ReadText>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) else {
            // The schema says a string of any spelling, and a path is narrower.
            return Ok(Reply::Now(Called::Refused(text!("that is no path"))));
        };
        let (held, later) = turn.hold();
        let number = self.next;
        self.next += 1;
        let read = ReadFile { mount: named.namespace.into(), path: named.path };
        turn.to(path::<Files>(())).ask(&read, &Calling { number })?;
        self.calls.insert(number, held);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn file_read(
        &mut self,
        (answered, Calling { number }): (Answered<FileRead>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(FileRead::Read { bytes }) => contents(turn, &bytes)?,
            Answered::Yes(FileRead::Missing) => refused("no file is at that path"),
            Answered::Yes(FileRead::Unavailable) => refused("this host has no files"),
            Answered::Yes(FileRead::Failed) => refused("the file could not be read"),
            Answered::No(_) => refused("`Files` did not answer"),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for ReadTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of::<ReadText>(
            text!("read_file"),
            text!("Reads a text file of the program's own, up to {MOST_BYTES} bytes."),
            Output::Value(SchemaNodes::of(&FileContents::SHAPE)),
        )]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// A refusal saying `why`.
fn refused(why: &'static str) -> Called {
    Called::Refused(Str::from_static(why))
}

/// What the tool answers of a file whose bytes are in the blob `bytes`: its text, as [`FileContents`], built in a buffer
/// the turn hands out and put (ADR-0042).
fn contents(turn: &mut Turn<'_, ReadTool>, bytes: &Bytes) -> Result<Called, Fault> {
    let length = turn.read(bytes).len();
    if length > MOST_BYTES {
        return Ok(refused("the file is too large"));
    }
    let buffer = Vec::from(turn.buffer(COUNT_BYTES + length));
    let Ok(text) = str::from_utf8(turn.read(bytes)) else {
        return Ok(refused("the file is not text"));
    };
    let written = written(text, buffer)?;

    Ok(Called::output(turn, written))
}

/// `text` written into `buffer` as the [`FileContents`] that holds it, with no `String` made of it: a struct is its
/// fields' bytes in order, and a `str` is written as the `String` it would be (ADR-0002).
fn written(text: &str, buffer: Vec<u8>) -> Result<Vec<u8>, EncodeError> {
    let mut out = Writer::<Bare>::appending(buffer, ());
    text.encode(&mut out)?;

    Ok(out.into_bytes())
}

/// What the write tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.write_tool_config")]
pub struct WriteToolConfig;

/// The tool `write_file`: asks [`Files`] to write its input's text as the whole file at its path, and answers that it
/// did. A write to a mount that is not written, as `Assets` is not, is refused, as is each write the host could
/// not do, with the reason.
#[derive(Bound)]
#[kind(name = "aether.files.write_tool")]
pub struct WriteTool {
    /// The calls it holds, each by the number of the write it asked for it.
    calls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

#[actor(parent = Anywhere, depends(Files))]
impl WriteTool {
    fn begin(_: WriteToolConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input = turn.read(&call.input);
        if input.len() > WRITE_INPUT_BYTES {
            return Ok(Reply::Now(refused("the text is too large")));
        }
        let text = match from_bytes::<TextFile>(input, &mut Budget::new(WRITE_INPUT_BYTES)) {
            Ok(text) => text,
            // The schema says a string of any spelling, and a path is narrower: the fault says which rule it broke.
            Err(fault) => return Ok(Reply::Now(Called::Refused(text!("the input of `write_file`: {fault}")))),
        };
        // The text is copied into a buffer the turn hands out, which comes back to the tool once the blob is freed
        // (ADR-0042).
        let (doing, pool) = turn.split();
        let mut buffer = pool.buffer(text.text.len());
        buffer.extend_from_slice(text.text.as_bytes());
        let Ok(bytes) = doing.put(buffer) else {
            return Ok(Reply::Now(refused("the engine had no room to hold the text")));
        };
        let (held, later) = turn.hold();
        let number = self.next;
        self.next += 1;
        let write = WriteFile { mount: text.namespace.into(), path: text.path, bytes, how: Writes::Whole };
        turn.to(path::<Files>(())).ask(&write, &Calling { number })?;
        self.calls.insert(number, held);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn file_written(
        &mut self,
        (answered, Calling { number }): (Answered<FileWritten>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(FileWritten::Written) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(FileWritten::ReadOnly) => refused("that namespace is read-only"),
            Answered::Yes(FileWritten::Unavailable) => refused("this host has nowhere to write files"),
            Answered::Yes(FileWritten::Failed) => refused("the file could not be written"),
            Answered::No(_) => refused("`Files` did not answer"),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for WriteTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of::<TextFile>(
            text!("write_file"),
            text!(
                "Writes a text file of the program's own, whole. It holds up to {MOST_WRITE_BYTES} bytes, in a \
                 namespace that is written: `Save`."
            ),
            Output::Value(SchemaNodes::of(&Done::SHAPE)),
        )]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

#[cfg(test)]
mod tests {
    use super::{FileContents, ReadTool, WriteTool, written};
    use aethereal_data::{Str, to_bytes};
    use aethereal_tools::{Tool, unfit_sheets};

    #[test]
    fn a_file_is_written_as_the_contents_that_hold_it() {
        // Catches the read tool's output drifting from `FileContents`, the schema its sheet names, as when the kind
        // gains a field the tool's own writing of it leaves out.
        let text = "a file, with é in it";

        assert_eq!(written(text, Vec::new()), to_bytes(&FileContents { text: Str::copy_str(text) }));
    }

    #[test]
    fn every_sheet_is_fit_to_offer() {
        // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
        assert_eq!(unfit_sheets(&[ReadTool::sheets(), WriteTool::sheets()].concat(), &[]), []);
    }
}
