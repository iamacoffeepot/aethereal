//! Blocking-pool disk jobs for [`BuildCache`](super::BuildCache): every filesystem operation runs off the actor thread
//! on `Runner::Compute` so concurrent `GET` and `PUT` streams execute I/O in parallel.

use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::{Bound, Plain};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Subdirectory holding in-flight temporary upload files before atomic rename.
pub const TMP_DIR: &str = ".tmp";

/// Scans the cache root on startup, removing any leftover temporary uploads and returning existing `(relative_path,
/// bytes)` entries sorted oldest-modified first.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.scan_dir")]
pub struct ScanDir {
    pub root: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.scanning")]
pub struct Scanning;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.scanned")]
pub struct Scanned {
    pub entries: Vec<(String, u64)>,
}

impl Job for ScanDir {
    type Done = Scanned;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, _: &mut Running) -> Result<Scanned, Fault> {
        let root = PathBuf::from(&self.root);
        let _ = fs::create_dir_all(&root);
        let _ = fs::remove_dir_all(root.join(TMP_DIR));

        let mut found: Vec<(SystemTime, String, u64)> = Vec::new();
        let mut stack: Vec<PathBuf> = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(read) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in read.flatten() {
                let path = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    if entry.file_name() != TMP_DIR {
                        stack.push(path);
                    }
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }
                let Ok(relative) = path.strip_prefix(&root) else {
                    continue;
                };
                let key = relative.to_string_lossy().replace('\\', "/");
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                found.push((modified, key, meta.len()));
            }
        }
        found.sort_by_key(|(modified, _, _)| *modified);
        let entries = found.into_iter().map(|(_, key, len)| (key, len)).collect();

        Ok(Scanned { entries })
    }
}

/// Stats a single cached file on disk.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.stat_file")]
pub struct StatFile {
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.stating")]
pub struct Stating {
    pub lookup: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.stated")]
pub struct Stated {
    pub len: Option<u64>,
}

impl Job for StatFile {
    type Done = Stated;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, _: &mut Running) -> Result<Stated, Fault> {
        let len = fs::metadata(&self.path).ok().filter(fs::Metadata::is_file).map(|meta| meta.len());

        Ok(Stated { len })
    }
}

/// Reads one chunk of a cached file at `offset`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.read_chunk")]
pub struct ReadChunk {
    pub path: String,
    pub offset: u64,
    pub len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.reading_chunk")]
pub struct ReadingChunk {
    pub download: u64,
}

#[derive(Debug, Bound)]
#[kind(name = "aether.hub.cache.chunk_read")]
pub enum ChunkRead {
    Bytes(Bytes),
    Failed,
}

impl Job for ReadChunk {
    type Done = ChunkRead;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<ChunkRead, Fault> {
        let Ok(mut file) = File::open(&self.path) else {
            return Ok(ChunkRead::Failed);
        };
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Ok(ChunkRead::Failed);
        }
        let capacity = usize::try_from(self.len).unwrap_or(usize::MAX);
        let mut buf = vec![0_u8; capacity];
        let mut read = 0_usize;
        while read < buf.len() {
            match file.read(&mut buf[read..]) {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(_) => return Ok(ChunkRead::Failed),
            }
        }
        buf.truncate(read);

        Ok(ChunkRead::Bytes(job.put(buf)))
    }
}

/// Writes or appends a chunk to a temporary upload file.
#[derive(Debug, Bound)]
#[kind(name = "aether.hub.cache.write_tmp")]
pub struct WriteTmp {
    pub path: String,
    pub create: bool,
    pub bytes: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.writing_tmp")]
pub struct WritingTmp {
    pub upload: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.tmp_written")]
pub struct TmpWritten {
    pub ok: bool,
}

impl Job for WriteTmp {
    type Done = TmpWritten;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<TmpWritten, Fault> {
        let path = Path::new(&self.path);
        if self.create
            && let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return Ok(TmpWritten { ok: false });
        }
        let mut options = OpenOptions::new();
        options.write(true);
        if self.create {
            options.create(true).truncate(true);
        } else {
            options.append(true);
        }
        let Ok(mut file) = options.open(path) else {
            return Ok(TmpWritten { ok: false });
        };
        let ok = file.write_all(job.read(&self.bytes)).is_ok();

        Ok(TmpWritten { ok })
    }
}

/// Atomically moves a completed temporary upload into its final cache path (creating parent shard directories).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.commit_tmp")]
pub struct CommitTmp {
    pub tmp: String,
    pub dst: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.committing_tmp")]
pub struct CommittingTmp {
    pub upload: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.tmp_committed")]
pub struct TmpCommitted {
    pub ok: bool,
}

impl Job for CommitTmp {
    type Done = TmpCommitted;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, _: &mut Running) -> Result<TmpCommitted, Fault> {
        let dst = Path::new(&self.dst);
        if let Some(parent) = dst.parent()
            && fs::create_dir_all(parent).is_err()
        {
            let _ = fs::remove_file(&self.tmp);
            return Ok(TmpCommitted { ok: false });
        }
        let ok = fs::rename(&self.tmp, dst).is_ok();
        if !ok {
            let _ = fs::remove_file(&self.tmp);
        }

        Ok(TmpCommitted { ok })
    }
}

/// Removes evicted or abandoned files on disk (best effort).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.remove_files")]
pub struct RemoveFiles {
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.removing_files")]
pub struct RemovingFiles;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.files_removed")]
pub struct FilesRemoved;

impl Job for RemoveFiles {
    type Done = FilesRemoved;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, _: &mut Running) -> Result<FilesRemoved, Fault> {
        for path in self.paths {
            let _ = fs::remove_file(path);
        }

        Ok(FilesRemoved)
    }
}
