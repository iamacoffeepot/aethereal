//! What an actor asks the file capability to list, and what it is answered (ADR-0032, ADR-0054).

use crate::Mount;
use aethereal_actor::WallTime;
use aethereal_data::{FilePath, Plain};

/// List the paths of the files of `mount`: asked of [`Files`](crate::Files), and answered a [`FilesListed`].
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.list_files")]
pub struct ListFiles {
    /// The mount to list.
    pub mount: Mount,
}

/// What became of a [`ListFiles`]: the files the mount's listing holds, or why it was not listed. Each host answers in
/// it the same way.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.files_listed")]
pub enum FilesListed {
    /// The paths of the files its listing holds, sorted: in `Code`, its modules
    /// ([`Code::modules`](crate::Code::modules)).
    Listed {
        /// The files' paths.
        paths: Vec<FilePath>,
    },
    /// The mount is not listed, as `Assets` is not. Answered in the turn that asks, with nothing asked of the mount.
    NotListed,
    /// The mount has nothing to list from: no directory natively, and no manifest in a browser.
    Missing,
    /// The host has nowhere to list it from.
    Unavailable,
    /// The host could not list it, or the listing was larger than one piece of mail may be, the engine's `read_limit`.
    Failed,
}

/// List every file written in `mount` beneath `prefix`, or in the whole mount when it names none, however deep:
/// asked of [`Files`](crate::Files), and answered an [`EntriesListed`] (ADR-0032). It is a request of its own beside
/// [`ListFiles`], as a ranged read is beside a whole one, so a listing of `Code`'s modules is spelled as it was.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.list_entries")]
pub struct ListEntries {
    /// The mount to list: one whose entries are listed, as `Save`'s are.
    pub mount: Mount,
    /// The directory of the mount to list beneath: none for the whole mount.
    pub prefix: Option<FilePath>,
}

/// One file an [`EntriesListed`] lists: where it is, how many bytes it holds, and when it was last written.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.file_entry")]
pub struct FileEntry {
    /// Where it is in the mount, from the mount's root whatever prefix was listed, so it is read, read a range
    /// of, or removed by this path as it stands.
    pub path: FilePath,
    /// How many bytes it holds.
    pub bytes: u64,
    /// When it was last written, as the host's file system says: the Unix epoch when it says nothing.
    pub modified: WallTime,
}

impl FileEntry {
    /// `found`, entries a host found, sorted by path and each path once, so every host lists one mount in one order.
    #[must_use]
    pub fn in_order(found: impl IntoIterator<Item = Self>) -> Vec<Self> {
        let mut entries: Vec<Self> = found.into_iter().collect();
        entries.sort_by(|first, second| first.path.cmp(&second.path));
        entries.dedup_by(|second, first| first.path == second.path);

        entries
    }

    /// The path of the entry named `name` in the directory at `directory` of a mount, or in its root with none:
    /// none when the name is hidden, beginning with `.`, as the siblings a write or a staged write is written to are,
    /// or when the path it makes is no [`FilePath`], which nothing could read. Every host walks a mount by it, so
    /// each lists the same files of the same tree, and a directory it refuses is not walked.
    #[must_use]
    pub fn path_of(directory: Option<&FilePath>, name: &str) -> Option<FilePath> {
        if name.starts_with('.') {
            return None;
        }
        let joined = directory.map_or_else(|| String::from(name), |directory| format!("{directory}/{name}"));

        FilePath::parse(joined).ok()
    }
}

/// What became of a [`ListEntries`]: the files written beneath its prefix, or why they were not listed. Each host
/// answers in it the same way.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.entries_listed")]
pub enum EntriesListed {
    /// Every file beneath the prefix, however deep, sorted by path: none in a directory that holds none.
    Listed {
        /// The files.
        entries: Vec<FileEntry>,
    },
    /// The mount's entries are not listed, as those of `Assets` and `Code` are not. Answered in the turn that asks,
    /// with nothing asked of the mount.
    NotListed,
    /// The mount has no directory yet, or the prefix names none: nothing is there, or a file is.
    Missing,
    /// The host has nowhere to list it from.
    Unavailable,
    /// The host could not list it, or the listing was larger than one piece of mail may be, the engine's `read_limit`.
    Failed,
}

/// Why a mount was not listed, or the files written in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlisted {
    /// The mount is not listed, as `Assets` is not, or its entries are not.
    NotListed,
    /// The mount has nothing to list from: no directory natively, and no manifest in a browser; or, for its entries, no
    /// directory, or none at the prefix asked.
    Missing,
    /// The mount has nowhere to list from.
    Unavailable,
    /// The mount could not list it.
    Failed,
}

impl From<Unlisted> for FilesListed {
    fn from(unlisted: Unlisted) -> Self {
        match unlisted {
            Unlisted::NotListed => Self::NotListed,
            Unlisted::Missing => Self::Missing,
            Unlisted::Unavailable => Self::Unavailable,
            Unlisted::Failed => Self::Failed,
        }
    }
}

impl From<Unlisted> for EntriesListed {
    fn from(unlisted: Unlisted) -> Self {
        match unlisted {
            Unlisted::NotListed => Self::NotListed,
            Unlisted::Missing => Self::Missing,
            Unlisted::Unavailable => Self::Unavailable,
            Unlisted::Failed => Self::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FileEntry;
    use aethereal_data::FilePath;

    #[test]
    fn a_name_in_either_case_is_listed_and_a_hidden_or_unspelled_one_is_not() {
        // Catches a walk that leaves out a repository's `Cargo.toml` or `README.md`, or lowers its name so no read finds
        // it, and one that lists a hidden name, a write's sibling among them, or fails on a name no path spells.
        let docs = FilePath::new("docs");

        assert_eq!(FileEntry::path_of(None, "Cargo.toml"), Some(FilePath::new("Cargo.toml")));
        assert_eq!(FileEntry::path_of(Some(&docs), "README.md"), Some(FilePath::new("docs/README.md")));
        assert_eq!(FileEntry::path_of(None, ".Hidden"), None);
        assert_eq!(FileEntry::path_of(Some(&docs), ".README.md.1-0.saving"), None);
        assert_eq!(FileEntry::path_of(Some(&docs), "READ ME.md"), None);
    }
}
