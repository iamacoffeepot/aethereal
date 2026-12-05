//! `GitMode`: the modes a Git tree entry is read and written with (ADR-0068).

use core::fmt;

/// The mode of a Git tree entry, as the four kinds of [`Node`](crate::Node) map to it (ADR-0068).
///
/// Git writes the mode in octal without padding, so a directory is `40000`, not `040000`. A gitlink (`160000`, a
/// submodule's commit) is not a mode here: it names an object in another repository, which no tree can cite, and is
/// refused where a tree is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GitMode {
    /// A regular file, `100644`.
    File,
    /// A regular file that may be run, `100755`.
    Executable,
    /// A symbolic link, its target the blob's bytes, `120000`.
    Symlink,
    /// A directory, `40000`.
    Directory,
}

impl GitMode {
    /// The octal digits of a gitlink, a submodule's commit, which a tree refuses.
    pub const GITLINK: &'static [u8] = b"160000";

    /// The octal digits Git writes the mode as.
    #[must_use]
    pub const fn as_octal(self) -> &'static str {
        match self {
            Self::File => "100644",
            Self::Executable => "100755",
            Self::Symlink => "120000",
            Self::Directory => "40000",
        }
    }

    /// The mode `octal` spells exactly as Git writes it: none for a gitlink, a padded spelling, or any other mode.
    #[must_use]
    pub fn parse(octal: &[u8]) -> Option<Self> {
        match octal {
            b"100644" => Some(Self::File),
            b"100755" => Some(Self::Executable),
            b"120000" => Some(Self::Symlink),
            b"40000" => Some(Self::Directory),
            _ => None,
        }
    }

    /// Whether the entry is a directory, which sorts in a tree as if its name ended in `/`.
    #[must_use]
    pub const fn is_directory(self) -> bool {
        matches!(self, Self::Directory)
    }
}

impl fmt::Display for GitMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_octal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_parses_back_from_its_octal_and_no_other_spelling_does() {
        // Catches a directory written padded as `040000`, which Git's own trees never hold and which changes a tree's
        // name, and a parser that accepts a padded or gitlink spelling as one of the four.
        for mode in [GitMode::File, GitMode::Executable, GitMode::Symlink, GitMode::Directory] {
            assert_eq!(GitMode::parse(mode.as_octal().as_bytes()), Some(mode));
        }
        assert_eq!(GitMode::Directory.as_octal(), "40000");
        for octal in [&b"040000"[..], GitMode::GITLINK, b"100664", b"644", b""] {
            assert_eq!(GitMode::parse(octal), None);
        }
    }
}
