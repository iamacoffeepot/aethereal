//! The tool that writes a file of any mount, from its input or from a path on the host (ADR-0037, ADR-0039).

use super::host::{HostPath, HostReader, HostReaderConfig, StreamHostFile};
use super::target::{MountInput, resolved};
use super::{INPUT_BYTES, MOST_BYTES, refused};
use crate::{FileWritten, Files, MOUNT_PARAMS_BYTES, MountResolved, ResolveMount, WriteFile, Writes};
use aethereal_actor::{
    ActorRef, Answered, Anyone, Anywhere, Bytes, Fault, Forwarded, Held, ProtocolRef, Reply, Spawn, Turn, actor, path,
};
use aethereal_data::{Bound, Budget, FilePath, Plain, Str, base64, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Caller, Tool, ToolOutput, ToolSheet, Tooling};

/// The most bytes of a file the tool writes from its input, which bounds the input as an answer bounds the read tool's.
const MOST_WRITE_BYTES: usize = MOST_BYTES;
/// The most bytes reading the tool's input may take: its content, in Base64 at its largest, its mount, and its path.
const WRITE_INPUT_BYTES: usize = base64::encoded_len(MOST_WRITE_BYTES) + MOUNT_PARAMS_BYTES + INPUT_BYTES;

/// What a file is written from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum WriteContent {
    /// The text itself, up to 256 KiB.
    Text(Str),
    /// The bytes in padded Base64 (RFC 4648, section 4), up to 256 KiB once decoded.
    Base64(Str),
    /// The file at this path, of at most 4096 bytes, on the host that runs the engine. The file may be of any size: it
    /// is streamed into the mount as a staged write, so none of its bytes pass through the call. It needs
    /// [`WriteToolConfig::allow_host_path`], and is refused to a [`Caller::Scoped`].
    HostPath(Str),
}

/// A file at `path` in `mount`, as an agent writes it: a `WriteFile`'s bytes are a blob, which has no JSON form.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.write_file_input")]
pub struct WriteFileInput {
    /// The mount the file is in, one that is written.
    pub mount: MountInput,
    /// Where it is in the mount.
    pub path: FilePath,
    /// The whole file.
    pub content: WriteContent,
}

/// What an agent is told of a file written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.file_written_output")]
pub struct FileWrittenOutput {
    /// How many bytes the file now holds.
    pub bytes_written: u64,
}

/// What a write is made of, once its input is checked.
#[derive(Bound)]
enum Source {
    /// The file's bytes, in a blob.
    Inline { bytes: Bytes, bytes_written: u64 },
    /// The file at this path on the host.
    HostPath(HostPath),
}

/// What the tool keeps while `Files` resolves the mount: the call, and what it writes there.
#[derive(Bound)]
#[kind(name = "aether.files.write_resolving")]
pub struct Resolving {
    held: Held<Called>,
    path: FilePath,
    source: Source,
}

/// What is kept while a file lands: the call, and how many bytes the file holds.
#[derive(Bound)]
#[kind(name = "aether.files.tool_landing")]
pub struct Landing {
    pub held: Held<Called>,
    pub bytes_written: u64,
}

impl Landing {
    /// Answers the call with what the write `answered`.
    pub fn answer<A, M>(self, answered: Answered<FileWritten>, turn: &mut Turn<'_, A, Anyone, M>) -> Result<(), Fault> {
        let Self { held, bytes_written } = self;
        let called = match answered {
            Answered::Yes(FileWritten::Written) => {
                let output = to_bytes(&FileWrittenOutput { bytes_written })?;
                Called::output(turn, output)
            }
            Answered::Yes(FileWritten::ReadOnly) => refused(READ_ONLY),
            Answered::Yes(FileWritten::Unavailable) => refused("nothing serves that mount's files"),
            Answered::Yes(FileWritten::Failed) => refused("the file could not be written"),
            Answered::No(_) => refused("`Files` did not answer, so the file may or may not be written"),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

/// What is said of a mount that is not written.
pub const READ_ONLY: &str = "that mount is read-only";

/// What the write tool is made from: whether it may read the host's own files, which by default it may not.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.write_tool_config")]
pub struct WriteToolConfig {
    /// Whether a caller may write from a [`WriteContent::HostPath`]: any file the program's own user may read.
    pub allow_host_path: bool,
}

/// The tool `write_file`: asks [`Files`] for the mount its input names, writes the whole file at its path, and answers
/// how many bytes it holds. A write to a mount that is not written, as `Assets` is not, is refused, as is each write the
/// host could not do, with the reason.
///
/// A file on the host is streamed by a [`HostReader`] beneath it, one for each call.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.write_tool")]
pub struct WriteTool {
    allow_host_path: bool,
    /// The number of the next [`HostReader`].
    next: u64,
}

#[actor(parent = Anywhere, depends(Files), spawns(HostReader))]
impl WriteTool {
    fn begin(config: WriteToolConfig) -> Result<Self, Fault> {
        Ok(Self { allow_host_path: config.allow_host_path, next: 0 })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let written = turn.read(&call.input);
        if written.len() > WRITE_INPUT_BYTES {
            return Ok(Reply::Now(refused(TOO_LARGE)));
        }
        let input = match from_bytes::<WriteFileInput>(written, &mut Budget::new(WRITE_INPUT_BYTES)) {
            Ok(input) => input,
            // The schema says a string of any spelling, and a path is narrower: the fault says which rule it broke.
            Err(fault) => return Ok(Reply::Now(Called::Refused(text!("the input of `write_file`: {fault}")))),
        };
        let WriteFileInput { mount, path: file, content } = input;
        let source = match self.source(content, call.caller, turn) {
            Ok(source) => source,
            Err(refusal) => return Ok(Reply::Now(refusal)),
        };

        let (held, later) = turn.hold();
        let resolving = Resolving { held, path: file, source };
        turn.to(path::<Files>(())).ask(&ResolveMount::from(mount), &resolving)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn mount_resolved(
        &mut self,
        (answered, resolving): (Answered<MountResolved>, Resolving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Resolving { held, path: file, source } = resolving;
        let (mount, capabilities) = match resolved(answered) {
            Ok(resolved) => resolved,
            Err(refusal) => return Ok(turn.answer(held, &refusal)?),
        };
        if !capabilities.writable {
            return Ok(turn.answer(held, &refused(READ_ONLY))?);
        }

        match source {
            Source::Inline { bytes, bytes_written } => {
                let write = WriteFile { mount, path: file, bytes, how: Writes::Whole };
                turn.to(path::<Files>(())).ask(&write, &Landing { held, bytes_written })?;
            }
            Source::HostPath(host_path) => {
                let stream = StreamHostFile { host_path, mount, path: file };
                self.stream(&stream, held, turn)?;
            }
        }

        Ok(())
    }

    #[answer]
    fn file_written(
        &mut self,
        (answered, landing): (Answered<FileWritten>, Landing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        landing.answer(answered, turn)
    }

    /// A [`HostReader`] answers the call itself.
    #[answer]
    fn streamed(
        &mut self,
        (answered, forwarded): (Answered<Called>, Forwarded<Called>),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        forwarded.answer(turn, answered)?;

        Ok(())
    }
}

/// What is said of a file its input holds that is larger than the tool writes from one.
const TOO_LARGE: &str = "the content is too large to write from the input";

impl WriteTool {
    /// What `content`, which `caller` asks to write, is written from, its bytes put as a blob; or why it is refused.
    fn source(&self, content: WriteContent, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Source, Called> {
        let host_path = match content {
            WriteContent::Text(text) => {
                if text.len() > MOST_WRITE_BYTES {
                    return Err(refused(TOO_LARGE));
                }
                // Copied into a buffer the turn hands out, which comes back to the tool once the blob is freed
                // (ADR-0042).
                let mut buffer = Vec::from(turn.buffer(text.len()));
                buffer.extend_from_slice(text.as_bytes());
                return inline(buffer, turn);
            }
            WriteContent::Base64(digits) => {
                let bytes = base64::decode(&digits).ok_or_else(|| refused("the content is not padded Base64"))?;
                return inline(bytes, turn);
            }
            WriteContent::HostPath(host_path) => host_path,
        };
        if !self.allow_host_path {
            return Err(refused("this tool is not set to read files of its host, so `HostPath` is refused"));
        }
        if matches!(caller, Caller::Scoped { .. }) {
            return Err(refused("a scoped caller may not read files of the host, so `HostPath` is refused"));
        }
        if cfg!(target_arch = "wasm32") {
            return Err(refused("`HostPath` is unavailable on this host, which has no files of its own"));
        }

        HostPath::new(host_path)
            .map(Source::HostPath)
            .map_err(|_| Called::Refused(text!("a host path is at most {} bytes", HostPath::CAPACITY)))
    }

    /// Hands `stream`, and with it the call `held`, to a [`HostReader`] of its own, off the steps.
    fn stream(&mut self, stream: &StreamHostFile, held: Held<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.next;
        self.next += 1;
        let Ok(reader) = turn.spawn::<HostReader>(&number, HostReaderConfig) else {
            return Ok(turn.answer(held, &refused("nothing could be stood up to read the host's file"))?);
        };
        let unanswered = refused("the write of the host's file was cut off, so the file may or may not be written");
        turn.to(reader).ask(stream, &Forwarded::new(held, unanswered, ()))?;

        Ok(())
    }
}

/// A write of `bytes`, put as a blob: refused when they are more than the tool writes from its input, or the engine has
/// no room for them.
fn inline(bytes: Vec<u8>, turn: &mut Turn<'_, WriteTool>) -> Result<Source, Called> {
    if bytes.len() > MOST_WRITE_BYTES {
        return Err(refused(TOO_LARGE));
    }
    let bytes_written = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let bytes = turn.put(bytes).map_err(|_| refused("the engine had no room to hold the content"))?;

    Ok(Source::Inline { bytes, bytes_written })
}

impl Tool for WriteTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::json::<WriteFileInput>(
            text!("write_file"),
            text!(
                "Writes a file, whole, to a mount `list_mounts` lists as `writable`. `mount.params` is `{{}}` (or `null`) \
                 for a mount with no fields, and a JSON object such as `{{\"bucket\":\"a\"}}` otherwise. `content` is \
                 `{{\"Text\":\"..\"}}` or `{{\"Base64\":\"..\"}}`, up to {MOST_WRITE_BYTES} bytes of file, or \
                 `{{\"HostPath\":\"..\"}}`, a file of any size at that path on the machine that runs the program, where \
                 the program allows it."
            ),
            FileWrittenOutput::output(),
        )]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}
