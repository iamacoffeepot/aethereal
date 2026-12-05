//! Reading what `git ls-tree -r -t -z` prints (ADR-0068).

use super::{GitMode, GitOid, GitOidError};
use crate::{PathError, TreePath};
use aethereal_data::Str;
use alloc::string::String;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::str;

/// One entry of a tree as `git ls-tree -r -t -z` lists it: a directory, a file, an executable, or a symbolic link
/// (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LsTreeEntry {
    /// What the entry is.
    pub mode: GitMode,
    /// The object it names: a tree for a directory, a blob for anything else.
    pub oid: GitOid,
    /// Where it is, from the root of the listed tree.
    pub path: TreePath,
}

/// The entries `output` lists: the records of `git ls-tree -r -t -z`, each `<mode> <type> <oid>\t<path>` ended by a
/// NUL, in the order listed.
///
/// An entry the edge does not carry is refused, naming its path: a mode with no [`Node`](crate::Node), the `160000`
/// gitlink of a submodule among them, a type that does not match its mode, and a path that is not a [`TreePath`].
///
/// ```
/// use aethereal_mobius_tree::git::{GitMode, LsTreeError, parse_ls_tree};
///
/// let listed = b"100755 blob 0123456789abcdef0123456789abcdef01234567\tbin/run\0";
/// let Ok(entries) = parse_ls_tree(listed) else {
///     panic!("an executable is an entry");
/// };
/// assert_eq!((entries[0].mode, entries[0].path.as_str()), (GitMode::Executable, "bin/run"));
///
/// let gitlink = b"160000 commit 0123456789abcdef0123456789abcdef01234567\tvendor/lib\0";
/// assert!(matches!(parse_ls_tree(gitlink), Err(LsTreeError::Mode { .. })));
/// ```
pub fn parse_ls_tree(output: &[u8]) -> Result<Vec<LsTreeEntry>, LsTreeError> {
    let mut entries = Vec::new();
    let mut at = 0;
    while at < output.len() {
        let Some(length) = output[at..].iter().position(|byte| *byte == 0) else {
            return Err(LsTreeError::Malformed { at });
        };
        entries.push(parse_record(&output[at..at + length], at)?);
        at += length + 1;
    }

    Ok(entries)
}

/// The entry of one record, without its NUL, that begins at byte `at` of the listing.
fn parse_record(record: &[u8], at: usize) -> Result<LsTreeEntry, LsTreeError> {
    let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
        return Err(LsTreeError::Malformed { at });
    };
    let Ok(path) = str::from_utf8(&record[tab + 1..]) else {
        return Err(LsTreeError::NotUtf8 { path: Str::from_owned(String::from_utf8_lossy(&record[tab + 1..]).into()) });
    };
    let Ok(meta) = str::from_utf8(&record[..tab]) else {
        return Err(LsTreeError::Malformed { at });
    };
    let fields: Vec<&str> = meta.split(' ').collect();
    let [mode, object_type, oid] = fields[..] else {
        return Err(LsTreeError::Malformed { at });
    };

    let Some(git_mode) = GitMode::parse(mode) else {
        return Err(LsTreeError::Mode { path: Str::copy_str(path), mode: Str::copy_str(mode) });
    };

    if object_type != git_mode.object_type() {
        let object_type = Str::copy_str(object_type);
        return Err(LsTreeError::Type { path: Str::copy_str(path), mode: git_mode, object_type });
    }

    let oid = GitOid::parse(oid).map_err(|error| LsTreeError::Oid { path: Str::copy_str(path), error })?;
    let tree_path = TreePath::parse(path).map_err(|error| LsTreeError::Path { path: Str::copy_str(path), error })?;
    Ok(LsTreeEntry { mode: git_mode, oid, path: tree_path })
}

/// Why a listing of `git ls-tree -r -t -z` was refused (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LsTreeError {
    /// The record that begins at a byte is not `<mode> <type> <oid>\t<path>` ended by a NUL.
    Malformed {
        /// The byte where the record begins.
        at: usize,
    },
    /// A path is not UTF-8, so it is not a [`TreePath`].
    NotUtf8 {
        /// The path, each byte that is not UTF-8 replaced.
        path: Str,
    },
    /// An entry's mode has no [`Node`](crate::Node): a submodule's `160000` gitlink, or another Git does not write
    /// for a file, an executable, a symbolic link, or a directory.
    Mode {
        /// The entry's path.
        path: Str,
        /// The mode.
        mode: Str,
    },
    /// An entry's type is not the one its mode names.
    Type {
        /// The entry's path.
        path: Str,
        /// The mode.
        mode: GitMode,
        /// The type listed.
        object_type: Str,
    },
    /// An entry's object name is not a full one.
    Oid {
        /// The entry's path.
        path: Str,
        /// Why the name is refused.
        error: GitOidError,
    },
    /// An entry's path is not a [`TreePath`]: a name holds what a tree refuses, such as a control character or text
    /// that is not NFC-normalized.
    Path {
        /// The path.
        path: Str,
        /// Why it is refused.
        error: PathError,
    },
}

impl fmt::Display for LsTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { at } => write!(f, "the tree listing is malformed at byte {at}"),
            Self::NotUtf8 { path } => write!(f, "the path {path:?} is not UTF-8"),
            Self::Mode { path, mode } => write!(f, "{path} has the mode {mode}, which a tree does not carry"),
            Self::Type { path, mode, object_type } => {
                let mode = mode.as_str();
                write!(f, "{path} has the mode {mode} but names a {object_type}")
            }
            Self::Oid { path, error } => write!(f, "{path} names no full object: {error}"),
            Self::Path { path, error } => write!(f, "{path:?} is not a path of a tree: {error}"),
        }
    }
}

impl Error for LsTreeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Oid { error, .. } => Some(error),
            Self::Path { error, .. } => Some(error),
            Self::Malformed { .. } | Self::NotUtf8 { .. } | Self::Mode { .. } | Self::Type { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NameError;
    use alloc::vec;

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    fn record(mode: &str, object_type: &str, path: &str) -> Vec<u8> {
        [mode, " ", object_type, " ", OID, "\t", path, "\0"].concat().into_bytes()
    }

    fn entry(mode: GitMode, path: &str) -> LsTreeEntry {
        let Ok(oid) = GitOid::parse(OID) else {
            panic!("{OID} is an object name");
        };
        let Ok(path) = TreePath::parse(path) else {
            panic!("{path:?} is a path");
        };
        LsTreeEntry { mode, oid, path }
    }

    #[test]
    fn each_carried_mode_is_read_as_its_node_in_listed_order() {
        // Catches a mode mapped to the wrong node (an executable read as a file loses its bit), and a listing read
        // out of order or with its last record dropped.
        let listing = [
            record("040000", "tree", "bin"),
            record("100755", "blob", "bin/run"),
            record("120000", "blob", "link"),
            record("100644", "blob", "readme"),
        ]
        .concat();
        let expected = vec![
            entry(GitMode::Directory, "bin"),
            entry(GitMode::Executable, "bin/run"),
            entry(GitMode::Symlink, "link"),
            entry(GitMode::File, "readme"),
        ];
        assert_eq!(parse_ls_tree(&listing), Ok(expected));
        assert_eq!(parse_ls_tree(b""), Ok(vec![]));
    }

    #[test]
    fn a_path_is_taken_whole_with_its_spaces() {
        // Catches a record split on every space, so a path with one is refused or cut short.
        let listing = record("100644", "blob", "my notes/a b.txt");
        assert_eq!(parse_ls_tree(&listing), Ok(vec![entry(GitMode::File, "my notes/a b.txt")]));
    }

    #[test]
    fn a_gitlink_or_other_mode_is_refused_naming_its_path() {
        // Catches a submodule imported as an empty directory or a file, and a refusal that does not say which entry.
        let refused =
            |path: &str, mode: &str| Err(LsTreeError::Mode { path: Str::copy_str(path), mode: Str::copy_str(mode) });
        assert_eq!(parse_ls_tree(&record("160000", "commit", "vendor/lib")), refused("vendor/lib", "160000"));
        assert_eq!(parse_ls_tree(&record("100664", "blob", "old")), refused("old", "100664"));
        assert_eq!(parse_ls_tree(&record("40000", "tree", "short")), refused("short", "40000"));
    }

    #[test]
    fn a_type_that_does_not_match_its_mode_is_refused() {
        // Catches a tree entry trusted by its mode alone, so a blob listed as a directory is read as a tree.
        let listing = record("040000", "blob", "dir");
        let refused = LsTreeError::Type {
            path: Str::from_static("dir"),
            mode: GitMode::Directory,
            object_type: Str::from_static("blob"),
        };
        assert_eq!(parse_ls_tree(&listing), Err(refused));
    }

    #[test]
    fn a_path_a_tree_refuses_is_named() {
        // Catches a path taken without the name rules, so a tree holds a name with a control character, one that is
        // not NFC, or one that is not UTF-8.
        let path_error = |path: &str, index, error| {
            Err(LsTreeError::Path { path: Str::copy_str(path), error: PathError::Segment { index, error } })
        };
        assert_eq!(
            parse_ls_tree(&record("100644", "blob", "a/b\u{1}c")),
            path_error("a/b\u{1}c", 1, NameError::Hidden { at: 1, character: '\u{1}' })
        );
        assert_eq!(
            parse_ls_tree(&record("100644", "blob", "cafe\u{301}")),
            path_error("cafe\u{301}", 0, NameError::NotNfc)
        );
        let mut listing = record("100644", "blob", "x");
        listing.splice(listing.len() - 2..listing.len() - 1, [0xFF]);
        assert_eq!(parse_ls_tree(&listing), Err(LsTreeError::NotUtf8 { path: Str::from_static("\u{FFFD}") }));
    }

    #[test]
    fn a_record_without_its_fields_or_its_nul_is_malformed() {
        // Catches a last record taken without its terminator, a truncated listing read as complete, and a record
        // with fields missing or extra, each named by where it begins.
        let mut truncated = record("100644", "blob", "a");
        truncated.pop();
        let listing = [record("100644", "blob", "a"), truncated].concat();
        assert_eq!(parse_ls_tree(&listing), Err(LsTreeError::Malformed { at: 55 }));
        assert_eq!(parse_ls_tree(b"100644 blob\ta\0"), Err(LsTreeError::Malformed { at: 0 }));
        let extra = ["100644 blob ", OID, " 12\ta\0"].concat();
        assert_eq!(parse_ls_tree(extra.as_bytes()), Err(LsTreeError::Malformed { at: 0 }));
        assert_eq!(parse_ls_tree(b"no tab\0"), Err(LsTreeError::Malformed { at: 0 }));
    }
}
