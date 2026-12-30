//! Where each mount's files are on the disk (ADR-0032).

use super::FileRoots;
use aethereal_data::{FilePath, Plain, Str};
use aethereal_files::Mount;
use std::path::{Path, PathBuf};

/// What the native host's mount is made from: the directory of each mount, how many workers read and write them,
/// and the most bytes one read answers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.directories_config")]
pub struct DirectoriesConfig {
    pub directories: Directories,
    pub workers: u32,
    pub most_bytes: u64,
}

impl DirectoriesConfig {
    /// The directories `roots` names, read and written by as many workers as it says, one at the least, refusing reads
    /// past `most_bytes`.
    #[must_use]
    pub fn new(roots: &FileRoots, most_bytes: usize) -> Self {
        Self {
            directories: Directories {
                assets: Str::copy_str(&roots.assets),
                save: Str::copy_str(&roots.save),
                code: Str::copy_str(&roots.code),
                cache: Str::copy_str(&roots.cache),
            },
            workers: roots.readers.max(1),
            most_bytes: u64::try_from(most_bytes).unwrap_or(u64::MAX),
        }
    }
}

/// The directory of each mount: relative to where the program runs, or absolute.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Directories {
    assets: Str,
    save: Str,
    code: Str,
    cache: Str,
}

impl Directories {
    /// The directory of `mount`: none for a mount that is not one of the four.
    pub fn root(&self, mount: &Mount) -> Option<&Path> {
        let roots = [
            (Mount::assets(), &self.assets),
            (Mount::save(), &self.save),
            (Mount::code(), &self.code),
            (Mount::cache(), &self.cache),
        ];

        roots.into_iter().find(|(named, _)| named == mount).map(|(_, root)| Path::new(root.as_str()))
    }

    /// Where the file at `path` in `mount` is: none when `mount` has no directory.
    pub fn file(&self, mount: &Mount, path: &FilePath) -> Option<PathBuf> {
        self.root(mount).map(|root| root.join(path.as_str()))
    }
}
