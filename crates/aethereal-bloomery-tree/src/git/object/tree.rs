//! The binary body of a Git tree: `<octal-mode> <name>\0<20-byte object name>` per entry, in Git's tree order
//! (ADR-0068).

use super::{GitMode, GitObjectError};
use crate::Name;
use crate::git::GitOid;
use crate::git::sha1::DIGEST_BYTES;
use aethereal_data::Str;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::str::from_utf8;

/// One entry of a Git tree: its mode, name, and the object it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitTreeEntry {
    /// What the entry is.
    pub mode: GitMode,
    /// The entry's name.
    pub name: Name,
    /// The blob or tree it names.
    pub oid: GitOid,
}

impl GitTreeEntry {
    /// The entry's place in Git's tree order, against `other`'s.
    fn tree_cmp(&self, other: &Self) -> Ordering {
        git_tree_name_cmp((&self.name, self.mode), (&other.name, other.mode))
    }
}

/// How Git orders two entries of a tree: by the bytes of their names, a directory's name compared as if it ended in
/// `/`.
///
/// So a directory `foo` sorts after `foo-bar` and `foo.txt`, as `-` and `.` are below `/`, but before `foo0`, as `0`
/// is above it; as a file, `foo` sorts before all three, its name ending where theirs go on.
///
/// ```
/// use aethereal_bloomery_tree::git::{GitMode, git_tree_name_cmp};
/// use core::cmp::Ordering;
///
/// let directory = ("foo", GitMode::Directory);
/// assert_eq!(git_tree_name_cmp(("foo-bar", GitMode::File), directory), Ordering::Less);
/// assert_eq!(git_tree_name_cmp(("foo.txt", GitMode::File), directory), Ordering::Less);
/// assert_eq!(git_tree_name_cmp(directory, ("foo0", GitMode::File)), Ordering::Less);
/// assert_eq!(git_tree_name_cmp(("foo", GitMode::File), ("foo-bar", GitMode::File)), Ordering::Less);
/// ```
#[must_use]
pub fn git_tree_name_cmp(a: (&str, GitMode), b: (&str, GitMode)) -> Ordering {
    sort_key(a).cmp(sort_key(b))
}

/// The bytes an entry sorts by in a tree: its name's, and a `/` after a directory's.
fn sort_key((name, mode): (&str, GitMode)) -> impl Iterator<Item = u8> + '_ {
    name.bytes().chain(mode.is_directory().then_some(b'/'))
}

/// The body of the Git tree that holds `entries`, sorted into Git's tree order. Two entries of one name are refused,
/// whatever their modes.
pub fn encode_tree(entries: &[GitTreeEntry]) -> Result<Vec<u8>, GitObjectError> {
    let mut names = BTreeSet::new();
    for entry in entries {
        if !names.insert(entry.name.as_str()) {
            return Err(GitObjectError::DuplicateName { name: entry.name.clone() });
        }
    }

    let mut sorted: Vec<&GitTreeEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.tree_cmp(b));
    let mut body = Vec::new();
    for entry in sorted {
        body.extend_from_slice(entry.mode.as_octal().as_bytes());
        body.push(b' ');
        body.extend_from_slice(entry.name.as_bytes());
        body.push(0);
        body.extend_from_slice(entry.oid.as_bytes());
    }
    Ok(body)
}

/// The entries of the Git tree whose body is `body`, in the order it holds them.
///
/// Each entry's mode is one of the four [`GitMode`]s, written as Git writes it; a gitlink is refused as
/// [`GitObjectError::Submodule`]. Each name is a [`Name`], and the entries are strictly in Git's tree order with no
/// name twice, so one set of entries has one body.
pub fn decode_tree(body: &[u8]) -> Result<Vec<GitTreeEntry>, GitObjectError> {
    let mut entries: Vec<GitTreeEntry> = Vec::new();
    let mut names = BTreeSet::new();
    let mut rest = body;
    while !rest.is_empty() {
        let (entry, after) = decode_entry(rest)?;

        if !names.insert(entry.name.clone()) {
            return Err(GitObjectError::DuplicateName { name: entry.name });
        }

        let is_sorted = entries.last().is_none_or(|previous| previous.tree_cmp(&entry) == Ordering::Less);
        if !is_sorted {
            return Err(GitObjectError::UnsortedEntry { name: entry.name });
        }

        entries.push(entry);
        rest = after;
    }
    Ok(entries)
}

/// The entry at the start of `bytes`, and the bytes after it.
fn decode_entry(bytes: &[u8]) -> Result<(GitTreeEntry, &[u8]), GitObjectError> {
    let space = bytes.iter().position(|&byte| byte == b' ').ok_or(GitObjectError::TruncatedTree)?;
    let (octal, rest) = (&bytes[..space], &bytes[space + 1..]);
    let nul = rest.iter().position(|&byte| byte == 0).ok_or(GitObjectError::TruncatedTree)?;
    let (name_bytes, rest) = (&rest[..nul], &rest[nul + 1..]);
    let (oid, rest) = rest.split_first_chunk::<DIGEST_BYTES>().ok_or(GitObjectError::TruncatedTree)?;
    let text = from_utf8(name_bytes).map_err(|_| GitObjectError::NonUtf8Name)?;

    if octal == GitMode::GITLINK {
        return Err(GitObjectError::Submodule { name: Str::copy_str(text) });
    }

    let mode = GitMode::parse(octal).ok_or_else(|| GitObjectError::UnknownMode { name: Str::copy_str(text) })?;
    let name = Name::parse(text).map_err(|error| GitObjectError::InvalidName { name: Str::copy_str(text), error })?;
    Ok((GitTreeEntry { mode, name, oid: GitOid::from_bytes(*oid) }, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NameError;
    use crate::git::{ObjectKind, frame_object};
    use crate::samples::name;
    use alloc::string::ToString;
    use alloc::vec;

    fn entry(mode: GitMode, text: &str, oid: GitOid) -> GitTreeEntry {
        GitTreeEntry { mode, name: name(text), oid }
    }

    fn encoded(entries: &[GitTreeEntry]) -> Vec<u8> {
        let Ok(body) = encode_tree(entries) else {
            panic!("the entries are a tree");
        };
        body
    }

    /// The bytes of one raw entry, as a hostile or foreign tree might hold it.
    fn raw(octal: &[u8], name: &[u8], oid: GitOid) -> Vec<u8> {
        [octal, b" ", name, b"\0", oid.as_bytes()].concat()
    }

    #[test]
    fn the_empty_tree_has_the_name_git_gives_it() {
        // Tripwire: Git's empty tree. Catches an encoder that writes anything for no entries.
        let body = encoded(&[]);
        assert_eq!(
            GitOid::hash_object(ObjectKind::Tree, &body).to_string(),
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
        );
        assert_eq!(decode_tree(&body), Ok(vec![]));
    }

    #[test]
    fn entries_sort_with_a_directory_read_as_ending_in_a_slash() {
        // Tripwire: `git mktree` of these four entries. Catches entries sorted by plain name, which puts the
        // directory `foo` first and gives the tree a name Git does not, and a decoder that accepts that plain order.
        let blob = GitOid::hash_object(ObjectKind::Blob, b"");
        let empty_tree = GitOid::hash_object(ObjectKind::Tree, b"");
        let entries = [
            entry(GitMode::File, "foo0", blob),
            entry(GitMode::File, "foo.txt", blob),
            entry(GitMode::Directory, "foo", empty_tree),
            entry(GitMode::File, "foo-bar", blob),
        ];
        let body = encoded(&entries);
        assert_eq!(
            GitOid::hash_object(ObjectKind::Tree, &body).to_string(),
            "06b62b6be1420f02966add55700e0405ffabeb1a"
        );
        let Ok(decoded) = decode_tree(&body) else {
            panic!("the body is a tree");
        };
        let names: Vec<&str> = decoded.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["foo-bar", "foo.txt", "foo", "foo0"]);
        assert_eq!(decoded[2].mode, GitMode::Directory);

        let plain_order = [
            raw(b"40000", b"foo", empty_tree),
            raw(b"100644", b"foo-bar", blob),
            raw(b"100644", b"foo.txt", blob),
            raw(b"100644", b"foo0", blob),
        ]
        .concat();
        assert_eq!(decode_tree(&plain_order), Err(GitObjectError::UnsortedEntry { name: name("foo-bar") }));
    }

    #[test]
    fn a_name_held_twice_is_refused_whatever_its_modes() {
        // Catches duplicates looked for only between neighbours in Git's order, where a file `foo` and a directory
        // `foo` are not neighbours when `foo.txt` sorts between them.
        let blob = GitOid::hash_object(ObjectKind::Blob, b"");
        let entries = [
            entry(GitMode::File, "foo", blob),
            entry(GitMode::File, "foo.txt", blob),
            entry(GitMode::Directory, "foo", blob),
        ];
        assert_eq!(encode_tree(&entries), Err(GitObjectError::DuplicateName { name: name("foo") }));
        let body =
            [raw(b"100644", b"foo", blob), raw(b"100644", b"foo.txt", blob), raw(b"40000", b"foo", blob)].concat();
        assert_eq!(decode_tree(&body), Err(GitObjectError::DuplicateName { name: name("foo") }));
    }

    #[test]
    fn gitlinks_unknown_modes_bad_names_and_truncation_are_refused() {
        // Catches a submodule read as a directory or file, a padded or group-writable mode accepted as another
        // spelling of one tree, a name no `Name` constructor would make (`.git`, a slash-free `..`), and an entry cut
        // short inside its object name.
        let blob = GitOid::hash_object(ObjectKind::Blob, b"");
        assert_eq!(
            decode_tree(&raw(b"160000", b"vendor", blob)),
            Err(GitObjectError::Submodule { name: Str::from_static("vendor") })
        );
        for octal in [&b"040000"[..], b"100664", b"644"] {
            assert_eq!(
                decode_tree(&raw(octal, b"a", blob)),
                Err(GitObjectError::UnknownMode { name: Str::from_static("a") })
            );
        }
        assert_eq!(
            decode_tree(&raw(b"40000", b".git", blob)),
            Err(GitObjectError::InvalidName { name: Str::from_static(".git"), error: NameError::Reserved })
        );
        assert_eq!(decode_tree(&raw(b"100644", b"\xff", blob)), Err(GitObjectError::NonUtf8Name));
        let whole = raw(b"100644", b"a", blob);
        assert_eq!(decode_tree(&whole[..whole.len() - 1]), Err(GitObjectError::TruncatedTree));
        assert_eq!(decode_tree(b"100644 a"), Err(GitObjectError::TruncatedTree));
    }

    #[test]
    fn a_nested_tree_has_the_name_git_gives_it() {
        // Tripwire: `git mktree` of a directory `src` holding `main.rs` (`fn main() {}\n`), beside `README.md`
        // (`hello world\n`) and an executable `run.sh` (`#!/bin/sh\n`). Catches a mode written padded, a name
        // without its NUL, an object name written as hex rather than raw bytes, and entries out of Git's order.
        let main = GitOid::hash_object(ObjectKind::Blob, b"fn main() {}\n");
        let src = GitOid::hash_object(ObjectKind::Tree, &encoded(&[entry(GitMode::File, "main.rs", main)]));
        let readme = GitOid::hash_object(ObjectKind::Blob, b"hello world\n");
        let run = GitOid::hash_object(ObjectKind::Blob, b"#!/bin/sh\n");
        let body = encoded(&[
            entry(GitMode::Directory, "src", src),
            entry(GitMode::Executable, "run.sh", run),
            entry(GitMode::File, "README.md", readme),
        ]);
        assert_eq!(src.to_string(), "5d90422423db5ef6b431e8b9e60e0baf04b8742a");
        assert_eq!(
            GitOid::hash_object(ObjectKind::Tree, &body).to_string(),
            "0c9e1a661858894fb891f4e4c2c0b155d6b804da"
        );
        assert_eq!(frame_object(ObjectKind::Tree, &body)[..9], *b"tree 101\0");
    }
}
