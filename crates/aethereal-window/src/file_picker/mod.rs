//! Native OS file dialogs (open file, save file, pick directory): run as off-turn jobs (ADR-0018) through a host
//! service (ADR-0034), mirroring [`crate::clipboard`] so no actor sits between a screen and the host dialog and a host
//! without native dialogs answers [`PickedFile::Unavailable`].
//!
//! ```text
//! pick: turn.run(&PickFile { .. }, &context) ──> the host's FilePicker::pick ──> PickedFile::{Chosen, Cancelled, Unavailable}
//! ```

#[cfg(test)]
mod tests;

use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{Plain, Str};
#[cfg(feature = "host")]
use core::future;
use core::future::Future;
use core::pin::Pin;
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

/// A native file dialog in flight, as its host runs it.
pub type FilePicking<'a> = Pin<Box<dyn Future<Output = FilePicked> + 'a>>;

/// The host's native file picker: opens an OS file or folder dialog without blocking the thread that polls it.
///
/// A desktop host serves it into the services its runners hand every job (ADR-0034) when bootstrapping windows; a
/// headless host or test harness with no picker serves none, and [`PickFile`] answers [`PickedFile::Unavailable`].
pub trait FilePicker: Send + Sync {
    /// Opens the dialog described by `request` and resolves once the person chooses a path or cancels.
    fn pick(&self, request: &PickFile) -> FilePicking<'_>;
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

/// What a [`PickFile`] job came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.picked_file")]
pub enum PickedFile {
    /// The person chose `path`.
    Chosen { path: Str },
    /// The person cancelled or dismissed the dialog.
    Cancelled,
    /// The host has no native file picker or could not reach a display session.
    Unavailable,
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

/// Scripted [`FilePicker`] double for host and integration tests: serves queued answers in order and records each
/// [`PickFile`] request it receives.
#[cfg(feature = "host")]
#[derive(Default)]
pub struct ScriptedFilePicker {
    /// Locked because `FilePicker` is a `Send + Sync` host service reached from job runner threads outside any actor turn.
    answers: Mutex<VecDeque<FilePicked>>,
    /// Locked for the same reason as [`Self::answers`].
    requests: Mutex<Vec<PickFile>>,
}

#[cfg(feature = "host")]
impl ScriptedFilePicker {
    /// Creates a scripted picker that returns `answers` in FIFO order, then [`FilePicked::Cancelled`].
    #[must_use]
    pub fn with_answers(answers: impl IntoIterator<Item = FilePicked>) -> Self {
        Self { answers: Mutex::new(answers.into_iter().collect()), requests: Mutex::new(Vec::new()) }
    }

    /// Returns a snapshot of every [`PickFile`] request handled so far, in order.
    #[must_use]
    pub fn recorded(&self) -> Vec<PickFile> {
        self.requests.lock().map_or_else(|_| Vec::new(), |guard| guard.clone())
    }
}

#[cfg(feature = "host")]
impl FilePicker for ScriptedFilePicker {
    fn pick(&self, request: &PickFile) -> FilePicking<'_> {
        if let Ok(mut recorded) = self.requests.lock() {
            recorded.push(request.clone());
        }
        let reply = self.answers.lock().ok().and_then(|mut queue| queue.pop_front()).unwrap_or(FilePicked::Cancelled);
        Box::pin(future::ready(reply))
    }
}
