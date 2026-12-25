//! Native OS file dialogs (open file, save file, pick directory, and user-consented single-file export): run as
//! off-turn jobs (ADR-0018) through a host service (ADR-0034), mirroring [`crate::clipboard`] so no actor sits between
//! a screen and the host dialog and a host without native dialogs answers `Unavailable`.
//!
//! ```text
//! pick: turn.run(&PickFile { .. }, &context) ──> the host's FilePicker::pick ──> PickedFile::{Chosen, Cancelled, Unavailable}
//! save: turn.run(&SaveFile { .. }, &context) ──> the host's FilePicker::save ──> SavedFile::{Saved, Cancelled, Unavailable, Failed}
//! ```

#[cfg(test)]
mod tests;

use aethereal_actor::{Bytes, Fault, Job, Runner, Running, ServiceFuture};
use aethereal_data::{Bound, Plain, Str};
#[cfg(feature = "host")]
use std::collections::VecDeque;
#[cfg(feature = "host")]
use std::sync::Mutex;

/// Which native OS file dialog to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.file_picker_mode")]
pub enum FilePickerMode {
    /// Open an existing file on disk.
    OpenFile,
    /// Choose a destination file path for saving.
    SaveFile,
    /// Select an existing directory on disk.
    PickDirectory,
}

/// One filename extension filter presented in an OS file dialog (e.g. `"Bloomery Bundle"` with `["bloom"]`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.file_filter")]
pub struct FileFilter {
    /// Human-readable label shown in the dialog filter dropdown.
    pub name: Str,
    /// File extensions without leading dots (e.g. `["bloom"]`).
    pub extensions: Vec<Str>,
}

/// Dialog metadata for a [`SaveFile`] request passed to [`FilePicker::save`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFileMetadata {
    /// Dialog window title. Empty leaves the OS default title.
    pub title: Str,
    /// Extension filters offered in the save dialog.
    pub filters: Vec<FileFilter>,
    /// Suggested initial filename in the save dialog. Empty leaves the field blank.
    pub default_name: Str,
    /// Suggested starting directory. Empty or non-existent falls back to the OS default directory.
    pub default_directory: Str,
}

/// What a host file dialog came to, as its host answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePicked {
    /// The person chose this path.
    Chosen(String),
    /// The person closed or cancelled the dialog without choosing a path.
    Cancelled,
    /// The host has no native file dialog, or could not reach its display session.
    Unavailable,
}

/// What a host user-consented save-file dialog and write came to, as its host answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileSaved {
    /// The person chose `path` and `bytes_written` bytes were written.
    Saved {
        /// Destination path chosen by the person.
        path: String,
        /// Number of bytes written to the destination file.
        bytes_written: u64,
    },
    /// The person closed or cancelled the dialog without saving.
    Cancelled,
    /// The host has no native file dialog, or could not reach its display session.
    Unavailable,
    /// Writing the file failed on the host.
    Failed {
        /// Human-readable host I/O failure reason.
        message: String,
    },
}

/// A native file dialog in flight, as its host runs it.
pub type FilePicking<'a> = ServiceFuture<'a, FilePicked>;

/// A native save-file dialog and write in flight, as its host runs it.
pub type FileSaving<'a> = ServiceFuture<'a, FileSaved>;

/// The host's native file picker: opens an OS file or folder dialog without blocking the thread that polls it.
///
/// A desktop host serves it into the services its runners hand every job (ADR-0034) when bootstrapping windows; a
/// headless host or test harness with no picker serves none, and [`PickFile`] / [`SaveFile`] answer `Unavailable`.
pub trait FilePicker: Send + Sync {
    /// Opens the dialog described by `request` and resolves once the person chooses a path or cancels.
    fn pick(&self, request: &PickFile) -> FilePicking<'_>;

    /// Opens a native save dialog described by `request` and writes `contents` to the destination chosen by the person.
    fn save(&self, request: &SaveFileMetadata, contents: Vec<u8>) -> FileSaving<'_>;
}

/// Opens a native OS file or directory dialog and returns the chosen path.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.pick_file")]
pub struct PickFile {
    /// Whether to open a file, choose a save destination, or pick a directory.
    pub mode: FilePickerMode,
    /// Dialog window title. Empty leaves the OS default title.
    pub title: Str,
    /// Extension filters offered in open/save file dialogs. Ignored for directory picking.
    pub filters: Vec<FileFilter>,
    /// Suggested initial filename in save dialogs. Empty leaves the field blank.
    pub default_name: Str,
    /// Suggested starting directory. Empty or non-existent falls back to the OS default directory.
    pub default_directory: Str,
}

impl PickFile {
    /// Creates an Open File dialog request with window `title`.
    #[must_use]
    pub const fn open(title: Str) -> Self {
        Self::new(FilePickerMode::OpenFile, title)
    }

    /// Creates a Save File dialog request with window `title`.
    #[must_use]
    pub const fn save(title: Str) -> Self {
        Self::new(FilePickerMode::SaveFile, title)
    }

    /// Creates a Pick Directory dialog request with window `title`.
    #[must_use]
    pub const fn directory(title: Str) -> Self {
        Self::new(FilePickerMode::PickDirectory, title)
    }

    const fn new(mode: FilePickerMode, title: Str) -> Self {
        Self { mode, title, filters: Vec::new(), default_name: Str::empty(), default_directory: Str::empty() }
    }

    /// Appends one filename extension filter (`name` shown in the dialog, `extensions` without leading dots).
    #[must_use]
    pub fn filter(mut self, name: Str, extensions: impl IntoIterator<Item = Str>) -> Self {
        self.filters.push(FileFilter { name, extensions: extensions.into_iter().collect() });

        self
    }

    /// Sets the suggested initial filename (`name`) for save dialogs.
    #[must_use]
    pub fn default_name(mut self, name: Str) -> Self {
        self.default_name = name;

        self
    }

    /// Sets the suggested starting directory (`dir`).
    #[must_use]
    pub fn in_dir(mut self, dir: Str) -> Self {
        self.default_directory = dir;

        self
    }
}

/// What a [`PickFile`] job came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.picked_file")]
pub enum PickedFile {
    /// The person chose `path`.
    Chosen {
        /// Destination path chosen by the person.
        path: Str,
    },
    /// The person cancelled or dismissed the dialog.
    Cancelled,
    /// The host has no native file picker or could not reach a display session.
    Unavailable,
}

/// Opens a native OS save-file dialog and writes `contents` directly to the destination chosen by the person.
///
/// Because the person explicitly confirms the destination path in the OS dialog, sandboxed `Standard`-tier guests can
/// export single files (audio bounces, MIDI, `MusicXML`, images) without requesting elevated `aether.files` capability.
#[derive(Debug, Bound)]
#[kind(name = "aether.window.save_file")]
pub struct SaveFile {
    /// Dialog window title. Empty leaves the OS default title.
    pub title: Str,
    /// Extension filters offered in the save dialog.
    pub filters: Vec<FileFilter>,
    /// Suggested initial filename in the save dialog. Empty leaves the field blank.
    pub default_name: Str,
    /// Suggested starting directory. Empty or non-existent falls back to the OS default directory.
    pub default_directory: Str,
    /// File bytes stored in the engine's blob arena to write when the person confirms the dialog.
    pub contents: Bytes,
}

impl SaveFile {
    /// Creates a Save File dialog request with suggested filename `default_name` and payload blob `contents`.
    #[must_use]
    pub const fn new(default_name: Str, contents: Bytes) -> Self {
        Self { title: Str::empty(), filters: Vec::new(), default_name, default_directory: Str::empty(), contents }
    }

    /// Sets the dialog window `title`.
    #[must_use]
    pub fn title(mut self, title: Str) -> Self {
        self.title = title;

        self
    }

    /// Appends one filename extension filter (`name` shown in the dialog, `extensions` without leading dots).
    #[must_use]
    pub fn filter(mut self, name: Str, extensions: impl IntoIterator<Item = Str>) -> Self {
        self.filters.push(FileFilter { name, extensions: extensions.into_iter().collect() });

        self
    }

    /// Sets the suggested starting directory (`dir`).
    #[must_use]
    pub fn in_dir(mut self, dir: Str) -> Self {
        self.default_directory = dir;

        self
    }
}

/// What a [`SaveFile`] job came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.saved_file")]
pub enum SavedFile {
    /// The person confirmed the dialog and `bytes_written` bytes were written to `path`.
    Saved {
        /// Destination path chosen by the person.
        path: Str,
        /// Number of bytes written to the destination file.
        bytes_written: u64,
    },
    /// The person cancelled or dismissed the dialog.
    Cancelled,
    /// The host has no native file picker or could not reach a display session.
    Unavailable,
    /// Writing the file failed on the host.
    Failed {
        /// Human-readable host I/O failure reason.
        message: Str,
    },
}

/// It waits on a person interacting with an OS dialog, so it runs on the I/O runner.
impl Job for PickFile {
    type Done = PickedFile;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<PickedFile, Fault> {
        let Some(service) = job.service::<dyn FilePicker>() else {
            return Ok(PickedFile::Unavailable);
        };
        let outcome = match service.pick(&self).await {
            FilePicked::Chosen(path) if path.is_empty() => PickedFile::Cancelled,
            FilePicked::Chosen(path) => PickedFile::Chosen { path: Str::from_owned(path) },
            FilePicked::Cancelled => PickedFile::Cancelled,
            FilePicked::Unavailable => PickedFile::Unavailable,
        };

        Ok(outcome)
    }
}

/// It waits on a person confirming a save dialog and writes the file off-turn, so it runs on the I/O runner.
impl Job for SaveFile {
    type Done = SavedFile;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<SavedFile, Fault> {
        let Some(service) = job.service::<dyn FilePicker>() else {
            return Ok(SavedFile::Unavailable);
        };
        let metadata = SaveFileMetadata {
            title: self.title,
            filters: self.filters,
            default_name: self.default_name,
            default_directory: self.default_directory,
        };
        let contents = job.read(&self.contents).to_vec();
        let outcome = match service.save(&metadata, contents).await {
            FileSaved::Saved { path, bytes_written: _ } if path.is_empty() => SavedFile::Cancelled,
            FileSaved::Saved { path, bytes_written } => SavedFile::Saved { path: Str::from_owned(path), bytes_written },
            FileSaved::Cancelled => SavedFile::Cancelled,
            FileSaved::Unavailable => SavedFile::Unavailable,
            FileSaved::Failed { message } => SavedFile::Failed { message: Str::from_owned(message) },
        };

        Ok(outcome)
    }
}

/// One [`SaveFile`] request and payload recorded by [`ScriptedFilePicker`].
#[cfg(feature = "host")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedSave {
    /// Dialog metadata passed to [`FilePicker::save`].
    pub metadata: SaveFileMetadata,
    /// Exact payload bytes passed to [`FilePicker::save`].
    pub contents: Vec<u8>,
}

/// Scripted [`FilePicker`] double for host and integration tests: serves queued answers in order and records each
/// [`PickFile`] and [`SaveFile`] request it receives.
#[cfg(feature = "host")]
#[derive(Default)]
pub struct ScriptedFilePicker {
    /// Locked because `FilePicker` is a `Send + Sync` host service reached from job runner threads outside any actor turn.
    answers: Mutex<VecDeque<FilePicked>>,
    /// Locked for the same reason as [`Self::answers`].
    requests: Mutex<Vec<PickFile>>,
    /// Locked for the same reason as [`Self::answers`].
    save_answers: Mutex<VecDeque<FileSaved>>,
    /// Locked for the same reason as [`Self::answers`].
    save_requests: Mutex<Vec<RecordedSave>>,
}

#[cfg(feature = "host")]
impl ScriptedFilePicker {
    /// Creates a scripted picker that returns `answers` in FIFO order for [`PickFile`], then [`FilePicked::Cancelled`].
    #[must_use]
    pub fn with_answers(answers: impl IntoIterator<Item = FilePicked>) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
            save_answers: Mutex::new(VecDeque::new()),
            save_requests: Mutex::new(Vec::new()),
        }
    }

    /// Creates a scripted picker that returns `answers` in FIFO order for [`SaveFile`], then [`FileSaved::Cancelled`].
    #[must_use]
    pub fn with_save_answers(answers: impl IntoIterator<Item = FileSaved>) -> Self {
        Self {
            answers: Mutex::new(VecDeque::new()),
            requests: Mutex::new(Vec::new()),
            save_answers: Mutex::new(answers.into_iter().collect()),
            save_requests: Mutex::new(Vec::new()),
        }
    }

    /// Creates a scripted picker with queued answers for both [`PickFile`] and [`SaveFile`].
    #[must_use]
    pub fn with_pick_and_save_answers(
        pick_answers: impl IntoIterator<Item = FilePicked>,
        save_answers: impl IntoIterator<Item = FileSaved>,
    ) -> Self {
        Self {
            answers: Mutex::new(pick_answers.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
            save_answers: Mutex::new(save_answers.into_iter().collect()),
            save_requests: Mutex::new(Vec::new()),
        }
    }

    /// Returns a snapshot of every [`PickFile`] request handled so far, in order.
    #[must_use]
    pub fn recorded(&self) -> Vec<PickFile> {
        self.requests.lock().map_or_else(|_| Vec::new(), |guard| guard.clone())
    }

    /// Returns a snapshot of every [`SaveFile`] request and byte payload handled so far, in order.
    #[must_use]
    pub fn recorded_saves(&self) -> Vec<RecordedSave> {
        self.save_requests.lock().map_or_else(|_| Vec::new(), |guard| guard.clone())
    }
}

#[cfg(feature = "host")]
impl FilePicker for ScriptedFilePicker {
    fn pick(&self, request: &PickFile) -> FilePicking<'_> {
        if let Ok(mut recorded) = self.requests.lock() {
            recorded.push(request.clone());
        }
        let reply = self.answers.lock().ok().and_then(|mut queue| queue.pop_front()).unwrap_or(FilePicked::Cancelled);

        ServiceFuture::ready(reply)
    }

    fn save(&self, request: &SaveFileMetadata, contents: Vec<u8>) -> FileSaving<'_> {
        if let Ok(mut recorded) = self.save_requests.lock() {
            recorded.push(RecordedSave { metadata: request.clone(), contents });
        }
        let reply =
            self.save_answers.lock().ok().and_then(|mut queue| queue.pop_front()).unwrap_or(FileSaved::Cancelled);

        ServiceFuture::ready(reply)
    }
}
