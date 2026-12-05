//! Importing a Git revision into a store: [`import_tree`] and [`import_commit`] (ADR-0068).

use super::StoreError;
use super::cat_file::read_blobs;
use super::command::{Git, argument};
use super::error::GitError;
use crate::git::{GitMode, GitOid, LsTreeEntry, parse_ls_tree};
use crate::{BlobWrite, Commit, CommitWrite, Name, Node, SymlinkTarget, Tree, TreePath, TreeWrite};
use aethereal_data::Str;
use aethereal_mobius_journal::{Blob, Ref};
use core::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::format;
use std::path::Path;
use std::str;
use std::string::String;
use std::vec::Vec;

/// The tree of a Git commit, imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedTree {
    /// The Git commit the revision named.
    pub oid: GitOid,
    /// Its tree, in the store.
    pub tree: Ref<Tree>,
}

/// A Git commit, imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedCommit {
    /// The Git commit the revision named.
    pub oid: GitOid,
    /// The commit made of it, in the store.
    pub commit: Ref<Commit>,
    /// Its tree, in the store.
    pub tree: Ref<Tree>,
}

/// Imports the tree of the commit `rev` names in the repository at `repo` into `store`, and answers with the commit
/// and the tree.
///
/// The revision is resolved to a commit with `git rev-parse --verify`, its tracked entries are listed with
/// `git ls-tree -r -t -z`, and the bytes of every file and link come through one `git cat-file --batch`. Only what the
/// commit tracks is read: untracked and ignored files of a checkout never are. Each file is written to the store as a
/// blob, each link's target is checked as a [`SymlinkTarget`], and the trees are written from the deepest up, an empty
/// tree included.
///
/// # Errors
///
/// [`GitError::Argument`] when `rev` is empty or begins with `-`; [`GitError::Entry`] when an entry is one a tree
/// does not carry, a submodule's gitlink among them, naming its path; [`GitError::Symlink`] and
/// [`GitError::SymlinkNotUtf8`] when a link's target is refused; [`GitError::Store`] when the store cannot write; and
/// the errors of running `git`.
pub fn import_tree<S>(repo: &Path, rev: &str, store: &mut S) -> Result<ImportedTree, GitError<StoreError<S>>>
where
    S: TreeWrite + BlobWrite<Error = StoreError<S>>,
{
    let git = Git::new(repo);
    let oid = resolve(git, rev)?;
    let listing = git.run("ls-tree", &["ls-tree", "-r", "-t", "-z", oid.as_str()], &[], &[])?;
    let entries = parse_ls_tree(&listing).map_err(GitError::Entry)?;
    let leaves = read_leaves(git, &entries, store)?;
    let tree = build(entries, &leaves, store)?;
    Ok(ImportedTree { oid, tree })
}

/// Imports the commit `rev` names in the repository at `repo` into `store`, as a commit with `parents`, and answers
/// with the Git commit, the commit, and its tree.
///
/// Its tree is imported as [`import_tree`] does; its message is the Git commit's, byte for byte, and its author is
/// the Git author's `Name <email>`. Git's parents are not followed: the caller names the commits that stand for them.
///
/// # Errors
///
/// What [`import_tree`] refuses, and [`GitError::Output`] when the Git commit's author or message is not UTF-8.
pub fn import_commit<S>(
    repo: &Path,
    rev: &str,
    store: &mut S,
    parents: Vec<Ref<Commit>>,
) -> Result<ImportedCommit, GitError<StoreError<S>>>
where
    S: TreeWrite + BlobWrite<Error = StoreError<S>> + CommitWrite<Error = StoreError<S>>,
{
    let ImportedTree { oid, tree } = import_tree(repo, rev, store)?;
    let format = "--format=%an <%ae>%x00%B";
    let shown =
        Git::new(repo).run("show", &["show", "-s", "-z", "--no-show-signature", format, oid.as_str()], &[], &[])?;
    let (author, message) = author_and_message(shown)?;
    let commit = Commit { tree, parents, message, author: Some(author) };
    let commit = store.write_commit(&commit).map_err(GitError::Store)?;
    Ok(ImportedCommit { oid, commit, tree })
}

/// The commit `rev` names.
fn resolve<E>(git: Git<'_>, rev: &str) -> Result<GitOid, GitError<E>> {
    let commit = format!("{}^{{commit}}", argument("revision", rev)?);
    git.run_for_oid("rev-parse", &["rev-parse", "--verify", "--quiet", &commit], &[], &[])
}

/// The author and message `git show -s -z --format=%an <%ae>%x00%B` printed: the two parted by a NUL, and the
/// message ended by one.
fn author_and_message<E>(shown: Vec<u8>) -> Result<(Str, Str), GitError<E>> {
    let malformed = |reason| GitError::Output { command: "show", reason };
    let mut shown =
        String::from_utf8(shown).map_err(|_| malformed("printed an author or message that is not UTF-8"))?;
    if shown.pop() != Some('\0') {
        return Err(malformed("printed a commit without its terminator"));
    }

    let Some((author, message)) = shown.split_once('\0') else {
        return Err(malformed("printed an author without a message"));
    };
    Ok((Str::copy_str(author), Str::copy_str(message)))
}

/// What the files and links of a listing are, read from Git.
struct Leaves {
    /// The blob each file's object is, in the store.
    files: BTreeMap<GitOid, Ref<Blob>>,
    /// The bytes of each link's object, its target.
    links: BTreeMap<GitOid, Vec<u8>>,
}

/// Reads every file and link `entries` list through one `git cat-file --batch`, each object once: a file's bytes are
/// written to `store` as they arrive, and a link's kept to be checked as its target.
fn read_leaves<S>(git: Git<'_>, entries: &[LsTreeEntry], store: &mut S) -> Result<Leaves, GitError<StoreError<S>>>
where
    S: BlobWrite<Error = StoreError<S>> + TreeWrite,
{
    let mut file_oids = BTreeSet::new();
    let mut link_oids = BTreeSet::new();
    for entry in entries {
        match entry.mode {
            GitMode::File | GitMode::Executable => {
                file_oids.insert(entry.oid.clone());
            }
            GitMode::Symlink => {
                link_oids.insert(entry.oid.clone());
            }
            GitMode::Directory => {}
        }
    }

    let wanted: Vec<GitOid> = file_oids.union(&link_oids).cloned().collect();
    let mut leaves = Leaves { files: BTreeMap::new(), links: BTreeMap::new() };
    read_blobs(git, &wanted, |oid, bytes| {
        if link_oids.contains(oid) {
            leaves.links.insert(oid.clone(), bytes.clone());
        }

        if file_oids.contains(oid) {
            let blob = store.write_blob(&Blob(bytes)).map_err(GitError::Store)?;
            leaves.files.insert(oid.clone(), blob);
        }

        Ok(())
    })?;

    Ok(leaves)
}

/// Writes the trees of `entries` to `store`, from the deepest up, and answers with the root.
///
/// Every entry of a directory is one deeper than it, so taking the entries deepest first writes each directory after
/// all it holds, whatever order Git listed them in.
fn build<S>(mut entries: Vec<LsTreeEntry>, leaves: &Leaves, store: &mut S) -> Result<Ref<Tree>, GitError<StoreError<S>>>
where
    S: TreeWrite,
{
    let malformed = |reason| GitError::Output { command: "ls-tree", reason };
    entries.sort_by_key(|entry| Reverse(entry.path.segments().count()));
    let mut directories: BTreeMap<TreePath, BTreeMap<Name, Node>> = BTreeMap::new();
    let mut root = BTreeMap::new();
    for LsTreeEntry { mode, oid, path } in entries {
        let node = match mode {
            GitMode::File => Node::File(file(leaves, &oid)?),
            GitMode::Executable => Node::Executable(file(leaves, &oid)?),
            GitMode::Symlink => Node::Symlink(link(leaves, &oid, &path)?),
            GitMode::Directory => {
                let held = directories.remove(&path).unwrap_or_default();
                Node::Directory(store.write_tree(&Tree::new(held)).map_err(GitError::Store)?)
            }
        };

        let holder = path.parent().map_or(&mut root, |parent| directories.entry(parent).or_default());
        if holder.insert(path.file_name(), node).is_some() {
            return Err(malformed("listed a path twice"));
        }
    }

    if !directories.is_empty() {
        return Err(malformed("listed an entry without the directory that holds it"));
    }

    store.write_tree(&Tree::new(root)).map_err(GitError::Store)
}

/// The blob of the file whose object is `oid`.
fn file<E>(leaves: &Leaves, oid: &GitOid) -> Result<Ref<Blob>, GitError<E>> {
    let file = leaves.files.get(oid).copied();
    file.ok_or(GitError::Output { command: "cat-file", reason: "did not print a file it was asked for" })
}

/// The target of the link at `path` whose object is `oid`, checked.
fn link<E>(leaves: &Leaves, oid: &GitOid, path: &TreePath) -> Result<SymlinkTarget, GitError<E>> {
    let Some(bytes) = leaves.links.get(oid) else {
        return Err(GitError::Output { command: "cat-file", reason: "did not print a link it was asked for" });
    };
    let Ok(text) = str::from_utf8(bytes) else {
        return Err(GitError::SymlinkNotUtf8 { path: path.clone() });
    };

    SymlinkTarget::parse(text).map_err(|error| GitError::Symlink {
        path: path.clone(),
        target: Str::copy_str(text),
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_is_taken_byte_for_byte_and_the_author_whole() {
        // Catches a message trimmed of its trailing newline or a blank line kept from the terminator, so a round trip
        // changes every exported commit's object name, and a split at the last NUL rather than the first.
        let parsed = author_and_message::<()>(b"Ada <ada@example.org>\0subject\n\nbody\n\0".to_vec());
        let Ok((author, message)) = parsed else {
            panic!("a shown commit is read");
        };
        assert_eq!((author.as_str(), message.as_str()), ("Ada <ada@example.org>", "subject\n\nbody\n"));
        let Ok((_, message)) = author_and_message::<()>(b"Ada <a@b>\0no newline\0".to_vec()) else {
            panic!("a shown commit is read");
        };
        assert_eq!(message.as_str(), "no newline");
        assert!(author_and_message::<()>(b"Ada <a@b>\0unterminated".to_vec()).is_err());
    }
}
