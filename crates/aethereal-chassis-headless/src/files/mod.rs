//! The native host's files: a directory for each of its four mounts, read whole or in ranges, stated, written, removed
//! from, and listed, the modules of `Code` and the files written in `Save` and `Cache`, by blocking workers beneath one
//! actor (ADR-0032, ADR-0039, ADR-0054, ADR-0072).
#![allow(clippy::disallowed_methods, reason = "the native host's disk, which `Files` is served from (ADR-0032)")]

mod directories;
mod disk;
mod mount;
mod staging;
#[cfg(test)]
mod tests;
mod worker;

pub use directories::DirectoriesConfig;
pub use mount::DirectoriesMount;

use crate::Headless;
use aethereal_data::Plain;
use aethereal_files::{Files, FilesConfig, RegisterMount};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

/// Where the native host reads and writes each of its mounts, and how many workers do it: the file capability's
/// section, `files` (ADR-0028, ADR-0032, ADR-0039, ADR-0054).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.files.directories")]
#[settings]
pub struct FileRoots {
    /// The directory the program's assets are read from: relative to where the program runs, or absolute.
    #[flag]
    pub assets: String,
    /// The directory the program's saves are read from and written to: relative to where the program runs, or
    /// absolute.
    #[flag]
    pub save: String,
    /// The directory the program's guest modules are read and listed from: relative to where the program runs, or
    /// absolute. A module is built where it points, so a rebuild is a new file to read (ADR-0054).
    #[flag]
    pub code: String,
    /// The directory the program's cache is read from, written to, and evicted from: relative to where the program
    /// runs, or absolute. Kept apart from the saves', so a cache may be cleared without touching a save.
    #[flag]
    pub cache: String,
    /// How many workers read and write files, each one file at a time.
    #[flag]
    pub readers: u32,
}

impl Default for FileRoots {
    fn default() -> Self {
        Self {
            assets: String::from("assets"),
            save: String::from("save"),
            code: String::from("code"),
            cache: String::from("cache"),
            readers: 4,
        }
    }
}

/// Stands the file capability up from `roots` on a native host: a [`DirectoriesMount`] over the directories they name,
/// refusing reads past the engine's budget for blobs, and beside it [`Files`], serving its four mounts through it from
/// its first turn on (ADR-0029, ADR-0032). The headless host's bootstrap is this, and the desktop's.
///
/// # Errors
///
/// [`Unbuilt::Refused`] when either was refused as it began.
pub fn bootstrap_files<H: Host>(roots: &FileRoots, cx: &mut Bootstrapping<'_, H, Files>) -> Result<(), Unbuilt> {
    let config = DirectoriesConfig::new(roots, cx.blob_bytes());
    let mount = cx.begin_beside::<DirectoriesMount>(&(), config)?;
    cx.begin(&(), FilesConfig::new(RegisterMount::built_in(mount.protocol())))?;

    Ok(())
}

/// The file capability on the native host: its files in the directories its settings name (ADR-0032).
impl Bootstrap<Headless> for Files {
    const SECTION: &'static str = "files";
    type Settings = FileRoots;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(roots: FileRoots, (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        bootstrap_files(&roots, cx)
    }
}
