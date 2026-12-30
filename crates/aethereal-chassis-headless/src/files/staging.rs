//! The staged writes open on the disk, whose siblings are removed as their mount ends (ADR-0010, ADR-0039).

use super::directories::Directories;
use super::disk;
use aethereal_actor::Resource;
use aethereal_data::{FilePath, Plain};
use aethereal_files::Mount;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// A staged write: the number `Files` gave it, and the file it lands as once committed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Staging {
    pub number: u64,
    pub mount: Mount,
    pub path: FilePath,
}

/// Where a staged write is on the disk: the file it lands as, and the sibling its parts are written to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    pub file: PathBuf,
    pub sibling: PathBuf,
}

impl Staging {
    /// Where it is on the disk: none when its mount is no namespace's.
    pub fn located(&self, directories: &Directories) -> Option<StagedFile> {
        let file = directories.file(&self.mount, &self.path)?;
        let sibling = disk::sibling(&file, self.number, "staging");

        Some(StagedFile { file, sibling })
    }
}

/// The staged writes open, which their mount keeps as a resource: dropping it, as the mount ends or the engine is
/// dropped, removes the sibling of each, which no commit or discard will now come for. A closing turn would not do, as
/// an engine dropped runs none.
pub struct Stagings {
    directories: Directories,
    open: BTreeMap<u64, Staging>,
}

impl Resource for Stagings {}

impl Stagings {
    /// None open yet, of files in `directories`.
    pub const fn new(directories: Directories) -> Self {
        Self { directories, open: BTreeMap::new() }
    }

    /// Keeps `staging` as open: before its sibling is made, so one made for a mount that ends before it is answered is
    /// still removed.
    pub fn insert(&mut self, staging: Staging) {
        self.open.insert(staging.number, staging);
    }

    /// The staged write `number`, when it is open.
    pub fn get(&self, number: u64) -> Option<&Staging> {
        self.open.get(&number)
    }

    /// Forgets the staged write `number`, which has ended, or whose sibling could not be made and may be another's.
    pub fn forget(&mut self, number: u64) {
        self.open.remove(&number);
    }
}

impl Drop for Stagings {
    fn drop(&mut self) {
        for located in self.open.values().filter_map(|staging| staging.located(&self.directories)) {
            // One that could not be removed is left as a crash would leave it: nothing is there to be told.
            let _ = disk::remove_staging(&located.sibling);
        }
    }
}
