//! Importing a decoded pack's trees and commits into a Bloomery store (ADR-0068).

use crate::git::pack::{DecodedPack, PackError, PackObject};
use crate::git::{GitCommit, GitMode, GitOid, GitTreeEntry, ObjectKind, decode_commit, decode_tree};
use crate::{BlobWrite, Commit, CommitWrite, Node, SymlinkTarget, Tree, TreeWrite};
use aethereal_bloomery_journal::{Blob, Ref};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::str::from_utf8;

/// A Git commit imported into a store (ADR-0068).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportedPackCommit {
    /// The name Git gives the commit.
    pub oid: GitOid,
    /// The Bloomery commit it was written as.
    pub commit: Ref<Commit>,
    /// The Bloomery tree of its tree.
    pub tree: Ref<Tree>,
}

/// A Git history imported into a store (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedPackHistory {
    /// The Bloomery commit of the tip.
    pub tip: Ref<Commit>,
    /// Every commit imported, by the name Git gives it.
    pub commits: BTreeMap<GitOid, Ref<Commit>>,
}

/// Imports the Git tree `tree_oid` and everything beneath it from `pack` into `store`, and returns its Bloomery tree.
///
/// Files and executables become blobs, symlinks their targets, and directories trees, each written once however often
/// the tree holds it. A gitlink, a name that is not a [`Name`](crate::Name), or a target that is not a [`SymlinkTarget`] is refused.
pub fn import_pack_tree<S, E>(pack: &DecodedPack, tree_oid: GitOid, store: &mut S) -> Result<Ref<Tree>, PackError<E>>
where
    S: BlobWrite<Error = E> + TreeWrite<Error = E>,
{
    Importer::new(pack, store).tree(tree_oid)
}

/// Imports the Git commit `commit_oid` and its tree from `pack` into `store`, as a Bloomery commit whose parents are
/// `parents`, the Bloomery commits of its Git parents that the caller has.
///
/// It keeps the commit's message and author, as [`GitCommit::to_bloomery`] does.
pub fn import_pack_commit<S, E>(
    pack: &DecodedPack,
    commit_oid: GitOid,
    parents: Vec<Ref<Commit>>,
    store: &mut S,
) -> Result<ImportedPackCommit, PackError<E>>
where
    S: BlobWrite<Error = E> + TreeWrite<Error = E> + CommitWrite<Error = E>,
{
    let git = read_commit(pack, commit_oid)?;
    let (commit, tree) = Importer::new(pack, store).commit(&git, parents)?;
    Ok(ImportedPackCommit { oid: commit_oid, commit, tree })
}

/// Imports the Git commit `tip_oid` and every commit of its history that `pack` holds into `store`, each after its
/// parents, and returns the tip's Bloomery commit with every commit imported.
///
/// The walk stops at a commit `known_parents` holds, which it takes as that commit's Bloomery commit rather than
/// importing it, and at a parent the pack does not hold, which it leaves out of its child's parents: the edge of a
/// shallow pack. Trees and blobs the commits share are written once.
pub fn import_pack_history<S, E>(
    pack: &DecodedPack,
    tip_oid: GitOid,
    known_parents: &BTreeMap<GitOid, Ref<Commit>>,
    store: &mut S,
) -> Result<ImportedPackHistory, PackError<E>>
where
    S: BlobWrite<Error = E> + TreeWrite<Error = E> + CommitWrite<Error = E>,
{
    /// A step of the walk.
    enum Visit {
        /// Reads a commit and walks the parents the pack holds, unless it has been met.
        Enter(GitOid),
        /// Writes a commit, every parent of it written.
        Leave(GitOid, Box<GitCommit>),
    }

    if let Some(&tip) = known_parents.get(&tip_oid) {
        return Ok(ImportedPackHistory { tip, commits: BTreeMap::new() });
    }

    let mut importer = Importer::new(pack, store);
    let mut commits = BTreeMap::new();
    let mut met = BTreeSet::new();
    let mut stack = Vec::from([Visit::Enter(tip_oid)]);
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Enter(oid) => {
                if met.insert(oid) {
                    let git = read_commit(pack, oid)?;
                    #[allow(
                        clippy::needless_collect,
                        reason = "read before the commit moves into the step beneath them"
                    )]
                    let walked: Vec<GitOid> = git
                        .parents
                        .iter()
                        .copied()
                        .filter(|parent| !known_parents.contains_key(parent) && pack.get(*parent).is_some())
                        .collect();
                    stack.push(Visit::Leave(oid, Box::new(git)));
                    stack.extend(walked.into_iter().rev().map(Visit::Enter));
                }
            }
            Visit::Leave(oid, git) => {
                let parents = git
                    .parents
                    .iter()
                    .filter_map(|parent| known_parents.get(parent).or_else(|| commits.get(parent)).copied())
                    .collect();
                let (commit, _) = importer.commit(&git, parents)?;
                commits.insert(oid, commit);
            }
        }
    }

    let tip = commits.get(&tip_oid).copied().ok_or(PackError::Cyclic)?;
    Ok(ImportedPackHistory { tip, commits })
}

/// The object `oid` of `pack`, which must be of `kind`.
fn object<E>(pack: &DecodedPack, oid: GitOid, kind: ObjectKind) -> Result<&PackObject, PackError<E>> {
    let object = pack.get(oid).ok_or(PackError::Missing { oid })?;

    if object.kind != kind {
        return Err(PackError::KindMismatch { oid, expected: kind, actual: object.kind });
    }

    Ok(object)
}

/// The commit `oid` of `pack`, decoded.
fn read_commit<E>(pack: &DecodedPack, oid: GitOid) -> Result<GitCommit, PackError<E>> {
    decode_commit(&object(pack, oid, ObjectKind::Commit)?.body).map_err(|error| PackError::Object { oid, error })
}

/// Writes a pack's objects into a store, each Git tree and blob once.
struct Importer<'a, S> {
    pack: &'a DecodedPack,
    store: &'a mut S,
    trees: BTreeMap<GitOid, Ref<Tree>>,
    blobs: BTreeMap<GitOid, Ref<Blob>>,
}

impl<'a, S, E> Importer<'a, S>
where
    S: BlobWrite<Error = E> + TreeWrite<Error = E>,
{
    /// An importer from `pack` into `store` that has written nothing.
    const fn new(pack: &'a DecodedPack, store: &'a mut S) -> Self {
        Self { pack, store, trees: BTreeMap::new(), blobs: BTreeMap::new() }
    }

    /// Writes the commit `git`, its tree, and the parents `parents`, and returns the commit and its tree.
    fn commit(&mut self, git: &GitCommit, parents: Vec<Ref<Commit>>) -> Result<(Ref<Commit>, Ref<Tree>), PackError<E>>
    where
        S: CommitWrite<Error = E>,
    {
        let tree = self.tree(git.tree)?;
        let commit = self.store.write_commit(&git.to_bloomery(tree, parents)).map_err(PackError::Store)?;
        Ok((commit, tree))
    }

    /// Writes the tree `root` and everything beneath it, each subtree after its own subtrees, and returns its tree.
    fn tree(&mut self, root: GitOid) -> Result<Ref<Tree>, PackError<E>> {
        /// A step of the walk.
        enum Visit {
            /// Reads a tree and walks the subtrees not yet written, unless it has been written.
            Enter(GitOid),
            /// Writes a tree, every subtree of it written.
            Leave(GitOid, Vec<GitTreeEntry>),
        }

        let mut stack = Vec::from([Visit::Enter(root)]);
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Enter(oid) => {
                    if !self.trees.contains_key(&oid) {
                        let entries = decode_tree(&object(self.pack, oid, ObjectKind::Tree)?.body)
                            .map_err(|error| PackError::Object { oid, error })?;
                        #[allow(
                            clippy::needless_collect,
                            reason = "read before the entries moves into the step beneath them"
                        )]
                        let subtrees: Vec<GitOid> = entries
                            .iter()
                            .filter(|entry| entry.mode.is_directory() && !self.trees.contains_key(&entry.oid))
                            .map(|entry| entry.oid)
                            .collect();
                        stack.push(Visit::Leave(oid, entries));
                        stack.extend(subtrees.into_iter().map(Visit::Enter));
                    }
                }
                Visit::Leave(oid, entries) => {
                    let mut nodes = BTreeMap::new();
                    for GitTreeEntry { mode, name, oid } in entries {
                        let node = self.node(mode, oid)?;
                        nodes.insert(name, node);
                    }
                    let tree = self.store.write_tree(&Tree::new(nodes)).map_err(PackError::Store)?;
                    self.trees.insert(oid, tree);
                }
            }
        }

        self.trees.get(&root).copied().ok_or(PackError::Cyclic)
    }

    /// The node of an entry of `mode` naming `oid`, its blob written; a directory's tree already is.
    fn node(&mut self, mode: GitMode, oid: GitOid) -> Result<Node, PackError<E>> {
        let node = match mode {
            GitMode::File => Node::File(self.blob(oid)?),
            GitMode::Executable => Node::Executable(self.blob(oid)?),
            GitMode::Symlink => Node::Symlink(self.symlink(oid)?),
            GitMode::Directory => Node::Directory(self.trees.get(&oid).copied().ok_or(PackError::Cyclic)?),
        };
        Ok(node)
    }

    /// Writes the blob `oid`, once, and returns it.
    fn blob(&mut self, oid: GitOid) -> Result<Ref<Blob>, PackError<E>> {
        if let Some(&blob) = self.blobs.get(&oid) {
            return Ok(blob);
        }

        let bytes = object(self.pack, oid, ObjectKind::Blob)?.body.clone();
        let blob = self.store.write_blob(&Blob(bytes)).map_err(PackError::Store)?;
        self.blobs.insert(oid, blob);
        Ok(blob)
    }

    /// The target the symlink blob `oid` holds.
    fn symlink(&self, oid: GitOid) -> Result<SymlinkTarget, PackError<E>> {
        let text = from_utf8(&object(self.pack, oid, ObjectKind::Blob)?.body)
            .map_err(|_| PackError::NonUtf8Symlink { oid })?;
        SymlinkTarget::parse(text).map_err(|error| PackError::InvalidSymlink { oid, error })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::pack::fixture::OFS_PACK;
    use crate::git::pack::{PackLimits, decode_pack, encode_pack};
    use crate::git::{GitObjectError, encode_tree};
    use crate::samples::name;
    use crate::{BlobRead, CommitRead, MemoryError, MemoryStore, Name, PathError, TreePath, TreeRead, lookup};
    use aethereal_data::Str;
    use alloc::string::String;
    use alloc::vec;
    use core::fmt::Write;
    use core::slice::from_ref;

    /// The object name `text` spells.
    fn oid(text: &str) -> GitOid {
        let Ok(oid) = GitOid::parse_hex(text) else {
            panic!("{text} is an object name");
        };
        oid
    }

    fn decoded(objects: &[PackObject]) -> DecodedPack {
        let Ok(pack) = encode_pack(objects) else {
            panic!("the objects are a pack");
        };
        let Ok(decoded) = decode_pack(&pack, &PackLimits::default()) else {
            panic!("the pack is read");
        };
        decoded
    }

    fn blob_object(body: &[u8]) -> PackObject {
        PackObject { kind: ObjectKind::Blob, body: body.to_vec() }
    }

    fn tree_object(entries: &[GitTreeEntry]) -> PackObject {
        let Ok(body) = encode_tree(entries) else {
            panic!("the entries are a tree");
        };
        PackObject { kind: ObjectKind::Tree, body }
    }

    /// The names of the entries of `tree`.
    fn names(tree: &Tree) -> Vec<&str> {
        tree.entries.keys().map(Name::as_str).collect()
    }

    /// The node at `text` beneath `root`.
    fn node_at(store: &MemoryStore, root: Ref<Tree>, text: &str) -> Node {
        let Ok(path) = TreePath::parse(text) else {
            panic!("{text} is a path");
        };
        let Ok(Some(node)) = lookup(store, root, &path) else {
            panic!("{text} is in the tree");
        };
        node
    }

    /// The bytes of the file at `text` beneath `root`.
    fn file_at(store: &MemoryStore, root: Ref<Tree>, text: &str) -> Vec<u8> {
        let blob = match node_at(store, root, text) {
            Node::File(blob) | Node::Executable(blob) => blob,
            node => panic!("{text} is a file, not {node:?}"),
        };
        let Ok(Blob(bytes)) = store.read_blob(blob) else {
            panic!("the blob of {text} is held");
        };
        bytes
    }

    #[test]
    fn a_commit_git_packed_with_a_delta_imports_with_every_file_as_git_holds_it() {
        // Catches a delta-built blob written with its base's bytes, an executable imported as a plain file, a symlink
        // imported as a file of its target, and a commit whose message or author is lost on the way.
        let Ok(pack) = decode_pack(&OFS_PACK, &PackLimits::default()) else {
            panic!("the fixture is a pack");
        };
        let mut store = MemoryStore::new();
        let first = oid("db6746b4f60d5aae026e6725dc9e5fae06dd9431");
        let Ok(imported) = import_pack_commit(&pack, first, vec![], &mut store) else {
            panic!("the first commit is imported");
        };
        assert_eq!(imported.oid, first);

        let mut readme = String::new();
        for line in 1..=12 {
            // Writing to a `String` does not fail.
            let _ = writeln!(readme, "Line {line} of the engine notes: trees, commits, and packs.");
        }
        assert_eq!(file_at(&store, imported.tree, "README.md"), readme.as_bytes());
        assert_eq!(file_at(&store, imported.tree, "src/main.rs"), b"fn main() {}\n");
        assert!(matches!(node_at(&store, imported.tree, "bin/run.sh"), Node::Executable(_)));
        assert_eq!(file_at(&store, imported.tree, "bin/run.sh"), b"#!/bin/sh\necho run\n");
        let Ok(target) = SymlinkTarget::parse("README.md") else {
            panic!("the target is a target");
        };
        assert_eq!(node_at(&store, imported.tree, "link"), Node::Symlink(target));
        let Ok(root) = store.read_tree(imported.tree) else {
            panic!("the root is held");
        };
        assert_eq!(names(&root), ["README.md", "bin", "link", "src"]);

        let Ok(commit) = store.read_commit(imported.commit) else {
            panic!("the commit is held");
        };
        assert_eq!(commit.tree, imported.tree);
        assert_eq!(commit.message, "First\n");
        assert_eq!(commit.author.as_deref(), Some("Ada Lovelace <ada@example.com>"));
        assert!(commit.parents.is_empty());
    }

    #[test]
    fn a_shallow_history_imports_down_to_the_edge_of_the_pack() {
        // Catches a walk that refuses a parent the pack leaves out, which every `deepen 1` fetch does, and one that
        // imports a known parent again rather than citing the commit the caller holds.
        let Ok(pack) = decode_pack(&OFS_PACK, &PackLimits::default()) else {
            panic!("the fixture is a pack");
        };
        let (first, second) =
            (oid("db6746b4f60d5aae026e6725dc9e5fae06dd9431"), oid("19be2e873665155650daef409035f429b945cdfa"));
        let mut store = MemoryStore::new();
        let Ok(history) = import_pack_history(&pack, second, &BTreeMap::new(), &mut store) else {
            panic!("the history is imported");
        };
        assert_eq!(history.commits.len(), 2);
        let Ok(tip) = store.read_commit(history.tip) else {
            panic!("the tip is held");
        };
        assert_eq!(tip.parents, [history.commits[&first]]);

        let mut fresh = MemoryStore::new();
        let Ok(root) = import_pack_commit(&pack, first, vec![], &mut fresh) else {
            panic!("the first commit is imported");
        };
        let known = BTreeMap::from([(first, root.commit)]);
        let Ok(incremental) = import_pack_history(&pack, second, &known, &mut fresh) else {
            panic!("the second commit is imported");
        };
        assert_eq!(incremental.commits.keys().copied().collect::<Vec<_>>(), [second]);
        assert_eq!(incremental.tip, history.tip);

        // A pack of the second commit alone, as a shallow fetch sends it: its parent is left out.
        let Some(commit) = pack.get(second) else {
            panic!("the pack holds the second commit");
        };
        let mut objects: Vec<PackObject> = pack
            .iter()
            .filter(|(oid, object)| object.kind != ObjectKind::Commit && *oid != first)
            .map(|(_, object)| object.clone())
            .collect();
        objects.push(commit.clone());
        let shallow = decoded(&objects);
        let mut store = MemoryStore::new();
        let Ok(history) = import_pack_history(&shallow, second, &BTreeMap::new(), &mut store) else {
            panic!("the shallow history is imported");
        };
        let Ok(tip) = store.read_commit(history.tip) else {
            panic!("the tip is held");
        };
        assert!(tip.parents.is_empty());
    }

    #[test]
    fn shared_subtrees_and_blobs_import_to_one_reference() {
        // Catches an import that writes a subtree under each name it appears at without reusing it, and a walk that
        // reaches a shared subtree twice before it is written and writes nothing for one of the names.
        let readme = blob_object(b"hello\n");
        let inner = tree_object(&[GitTreeEntry { mode: GitMode::File, name: name("a"), oid: readme.oid() }]);
        let root = tree_object(&[
            GitTreeEntry { mode: GitMode::Directory, name: name("left"), oid: inner.oid() },
            GitTreeEntry { mode: GitMode::Directory, name: name("right"), oid: inner.oid() },
            GitTreeEntry { mode: GitMode::File, name: name("same"), oid: readme.oid() },
        ]);
        let pack = decoded(&[readme, inner, root.clone()]);
        let mut store = MemoryStore::new();
        let Ok(tree) = import_pack_tree(&pack, root.oid(), &mut store) else {
            panic!("the tree is imported");
        };
        assert_eq!(node_at(&store, tree, "left"), node_at(&store, tree, "right"));
        assert_eq!(file_at(&store, tree, "left/a"), file_at(&store, tree, "same"));
    }

    #[test]
    fn missing_mistyped_gitlinked_and_bad_symlink_objects_are_refused() {
        // Catches an import that writes an empty file for a blob the pack lacks, reads a tree as a blob, imports a
        // submodule, or keeps a symlink that escapes upward from the root or is not text.
        let readme = blob_object(b"hello\n");
        let missing = tree_object(&[GitTreeEntry { mode: GitMode::File, name: name("a"), oid: GitOid::ZERO }]);
        let pack = decoded(&[readme.clone(), missing.clone()]);
        let mut store = MemoryStore::new();
        let result: Result<_, PackError<MemoryError>> = import_pack_tree(&pack, missing.oid(), &mut store);
        assert_eq!(result, Err(PackError::Missing { oid: GitOid::ZERO }));
        assert_eq!(
            import_pack_tree(&pack, readme.oid(), &mut store),
            Err(PackError::KindMismatch { oid: readme.oid(), expected: ObjectKind::Tree, actual: ObjectKind::Blob })
        );

        let gitlinked = PackObject { kind: ObjectKind::Tree, body: [&b"160000 vendor\0"[..], &[1; 20]].concat() };
        let pack = decoded(from_ref(&gitlinked));
        assert_eq!(
            import_pack_tree(&pack, gitlinked.oid(), &mut store),
            Err(PackError::Object {
                oid: gitlinked.oid(),
                error: GitObjectError::Submodule { name: Str::from_static("vendor") }
            })
        );

        let symlinked = |target: &PackObject| {
            let tree = tree_object(&[GitTreeEntry { mode: GitMode::Symlink, name: name("link"), oid: target.oid() }]);
            (decoded(&[target.clone(), tree.clone()]), tree.oid())
        };
        let absolute = blob_object(b"/etc/passwd");
        let (pack, tree) = symlinked(&absolute);
        assert_eq!(
            import_pack_tree(&pack, tree, &mut store),
            Err(PackError::InvalidSymlink { oid: absolute.oid(), error: PathError::Absolute })
        );
        let binary = blob_object(b"\xff");
        let (pack, tree) = symlinked(&binary);
        assert_eq!(import_pack_tree(&pack, tree, &mut store), Err(PackError::NonUtf8Symlink { oid: binary.oid() }));
    }
}
