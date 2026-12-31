//! The blocking actor that streams a file of the host's into a mount (ADR-0039, ADR-0072).

use super::refused;
use super::write::{Landing, READ_ONLY, WriteTool};
use crate::{CommitStaged, DiscardStaged, FileWritten, Files, Mount, OpenStaged, Staged, StagedOpened, WritePart};
use aethereal_actor::{ActorRef, Answered, BlockingTurn, Fault, Handle, Held, Later, Resource, actor, path};
use aethereal_data::{Bound, BoundedStr, FilePath, Plain};
use aethereal_tools::Called;
use std::fs::{self, File};
use std::io::{self, Read};

/// The most bytes of the file one part holds, and so the most of it in memory at once.
const PART_BYTES: usize = 512 * 1024;

/// Where a file is on the host, as the host spells it, bounded at the longest path Linux opens. The tool keeps it in
/// the context of an ask, which fails its turn when it is not read back within the engine's `read_limit`.
pub type HostPath = BoundedStr<4096>;

/// A file of the host's, open to read.
pub struct HostFile(File);

impl Resource for HostFile {}

impl HostFile {
    /// Opens the regular file at `host_path`.
    #[allow(
        clippy::disallowed_methods,
        reason = "the host's own file, in no mount `Files` reads; read apart from the steps, where the program allows"
    )]
    fn open(host_path: &str) -> io::Result<Self> {
        // Asked before the file is opened, so a pipe, which an open would wait on, is never opened.
        let found = fs::metadata(host_path)?;
        if !found.is_file() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }

        File::open(host_path).map(Self)
    }

    /// Reads its next [`PART_BYTES`] into `buffer`, or as many as it has left, and answers how many.
    fn read_part(&mut self, buffer: &mut Vec<u8>) -> io::Result<usize> {
        let most = u64::try_from(PART_BYTES).unwrap_or(u64::MAX);

        self.0.by_ref().take(most).read_to_end(buffer)
    }
}

/// Stream the file at `host_path` on the host into the file at `path` in `mount`: asked of a [`HostReader`], and
/// answered as the call it is for.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.stream_host_file")]
pub struct StreamHostFile {
    pub host_path: HostPath,
    pub mount: Mount,
    pub path: FilePath,
}

/// What a host reader is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.host_reader_config")]
pub struct HostReaderConfig;

/// Streams one file of the host's into a mount for the [`WriteTool`] it stands beneath, then closes. Each of its turns
/// reads one part on the host's blocking crew, and asks for the next only once that one is written, so a file of any
/// size holds up no step and is never in memory whole.
///
/// The file lands whole or not at all: a read or a write that fails discards the staged write, as this ending does,
/// since the staged write watches whoever opened it (ADR-0039).
#[derive(Debug, Plain)]
#[kind(name = "aether.files.host_reader")]
pub struct HostReader;

/// A stream under way: the call it is for, the host's file, read as far as the parts written, and how many bytes they
/// hold.
#[derive(Bound)]
pub struct Streaming {
    held: Held<Called>,
    file: Handle<HostFile>,
    bytes_written: u64,
}

/// What the reader keeps while `Files` opens the staged write.
#[derive(Bound)]
#[kind(name = "aether.files.host_opening")]
pub struct Opening {
    streaming: Streaming,
}

/// What the reader keeps while the staged write runs a step of it.
#[derive(Bound)]
#[kind(name = "aether.files.host_staging")]
pub enum Staging {
    /// A part is written to `staged`.
    Part { streaming: Streaming, staged: ActorRef<Staged> },
    /// The parts land as the whole file.
    Commit(Landing),
}

#[actor(blocking, parent = WriteTool, key = u64, depends(Files))]
impl HostReader {
    fn begin(_: HostReaderConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    /// Opens the host's file before the staged write, so one that is not there leaves the mount untouched.
    #[request]
    fn stream(&mut self, stream: StreamHostFile, turn: &mut BlockingTurn<'_, Self>) -> Result<Later<Called>, Fault> {
        let StreamHostFile { host_path, mount, path: file } = stream;
        let (held, later) = turn.hold();
        let Ok(opened) = HostFile::open(&host_path) else {
            refuse(held, "no file that can be read is at that path on the host", turn)?;
            return Ok(later);
        };
        let streaming = Streaming { held, file: turn.keep(opened)?, bytes_written: 0 };
        turn.to(path::<Files>(())).ask(&OpenStaged { mount, path: file }, &Opening { streaming })?;

        Ok(later)
    }

    #[answer]
    fn staged_opened(
        &mut self,
        (answered, Opening { streaming }): (Answered<StagedOpened>, Opening),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let why = match answered {
            Answered::Yes(StagedOpened::Opened { staged }) => return streaming.write_next(staged, turn),
            Answered::Yes(StagedOpened::ReadOnly) => READ_ONLY,
            Answered::Yes(StagedOpened::Unavailable) => "nothing serves that mount's files",
            Answered::Yes(StagedOpened::Failed) => "the file could not be written",
            Answered::No(_) => "`Files` did not answer",
        };

        refuse(streaming.held, why, turn)
    }

    #[answer]
    fn step_done(
        &mut self,
        (answered, staging): (Answered<FileWritten>, Staging),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let (streaming, staged) = match staging {
            Staging::Part { streaming, staged } => (streaming, staged),
            Staging::Commit(landing) => {
                turn.close();
                return landing.answer(answered, turn);
            }
        };
        if answered == Answered::Yes(FileWritten::Written) {
            return streaming.write_next(staged, turn);
        }

        streaming.discard(staged, "the file could not be written", turn)
    }
}

impl Streaming {
    /// Writes the file's next part to `staged`, or commits it once the file has no more.
    fn write_next(mut self, staged: ActorRef<Staged>, turn: &mut BlockingTurn<'_, HostReader>) -> Result<(), Fault> {
        let (doing, pool) = turn.split();
        let mut buffer = pool.buffer(PART_BYTES);
        let read = doing.open(&mut self.file)?.read_part(&mut buffer);
        let Ok(count) = read else {
            drop(buffer);
            return self.discard(staged, "the host's file could not be read to its end", turn);
        };
        if count == 0 {
            let landing = Landing { held: self.held, bytes_written: self.bytes_written };
            doing.to(staged).ask(&CommitStaged, &Staging::Commit(landing))?;

            return Ok(());
        }

        let Ok(bytes) = doing.put(buffer) else {
            return self.discard(staged, "the engine had no room to hold a part of the file", turn);
        };
        self.bytes_written += u64::try_from(count).unwrap_or(u64::MAX);
        doing.to(staged).ask(&WritePart { bytes }, &Staging::Part { streaming: self, staged })?;

        Ok(())
    }

    /// Lets go of every part written to `staged`, and refuses the call, saying `why`.
    fn discard(
        self,
        staged: ActorRef<Staged>,
        why: &'static str,
        turn: &mut BlockingTurn<'_, HostReader>,
    ) -> Result<(), Fault> {
        turn.to(staged).send(&DiscardStaged)?;

        refuse(self.held, why, turn)
    }
}

/// Refuses the call `held`, saying `why`, and closes.
fn refuse(held: Held<Called>, why: &'static str, turn: &mut BlockingTurn<'_, HostReader>) -> Result<(), Fault> {
    turn.answer(held, &refused(why))?;
    turn.close();

    Ok(())
}
