//! Exporting a Bloomery tree, or a range of commits, from a store as a pack (ADR-0068).

use crate::git::pack::{PackError, PackObject, encode_pack};
use crate::git::{
    GitCommit, GitIdentity, GitMode, GitOid, GitTreeEntry, NamedCommit, ObjectKind, encode_commit, encode_tree,
};
use crate::{BlobRead, Commit, CommitRead, LinkTarget, Node, Tree, TreeRead, commits_past};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::Plain;
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// How Git pack export handles [`Node::Link`] entries (ADR-0068).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.link_policy")]
pub enum GitLinkPolicy {
    /// Refuse any tree containing a cross-branch link (default, matching Git submodule refusal in ADR-0068).
    #[default]
    Refuse,
    /// Materialize each link's pinned target as a normal Git directory or regular file blob.
    Materialize,
    /// Omit cross-branch link entries from the exported Git tree.
    Skip,
}

/// Options controlling how Bloomery commits and trees are exported into a Git pack (ADR-0068).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.export_options")]
pub struct GitExportOptions {
    /// How [`Node::Link`] entries are handled during export.
    pub link_policy: GitLinkPolicy,
    /// Optional explicit Git author and committer identity applied to every exported commit.
    pub identity_override: Option<GitIdentity>,
    /// The names Git gives commits behind the base that the remote holds: the range stops at them as it does at the base.
    pub names: Vec<NamedCommit>,
}

/// A range of Bloomery commits exported as a pack (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedPack {
    /// The name Git gives the tip: the base's own when the range is empty.
    pub tip_oid: GitOid,
    /// Each commit exported with the name Git gives it, each after its parents.
    pub commits: Vec<(Ref<Commit>, GitOid)>,
    /// The pack of every commit, tree, and blob the range holds, each once.
    pub pack: Vec<u8>,
}

/// The name Git gives the Bloomery tree `root` of `store`, and a pack of it and everything beneath it, each blob and
/// tree once, using [`GitLinkPolicy::Refuse`].
///
/// A symlink is a blob of its target's bytes.
pub fn export_pack_tree<S, E>(root: Ref<Tree>, store: &S) -> Result<(GitOid, Vec<u8>), PackError<E>>
where
    S: BlobRead<Error = E> + TreeRead<Error = E>,
{
    export_pack_tree_with_policy(root, store, GitLinkPolicy::Refuse)
}

/// Exports the Bloomery tree `root` as a Git pack using `policy` for any [`Node::Link`] entries.
pub fn export_pack_tree_with_policy<S, E>(
    root: Ref<Tree>,
    store: &S,
    policy: GitLinkPolicy,
) -> Result<(GitOid, Vec<u8>), PackError<E>>
where
    S: BlobRead<Error = E> + TreeRead<Error = E>,
{
    let mut exporter = Exporter::new(store, policy);
    let oid = exporter.tree(root)?;
    Ok((oid, encode_pack(&exporter.objects)?))
}

/// A pack of the Bloomery commits reached from `tip` without passing `base`, from `store`, each Git commit recorded at
/// `recorded_at_millis` since the Unix epoch, as [`GitCommit::from_bloomery`] writes it.
///
/// Git names the base `git_base_oid`, given exactly when `base` is, so a commit whose parent is the base names that in
/// Git. Commits, trees, and blobs the range shares are written once, and a merge keeps its mainline first. A commit
/// behind the base that is reached around it, as through a merge of what forked before it, is written too, as no name
/// Git has for it is given: [`export_pack_range_with_options`] takes those known.
pub fn export_pack_range<S, E>(
    base: Option<Ref<Commit>>,
    tip: Ref<Commit>,
    git_base_oid: Option<GitOid>,
    recorded_at_millis: u64,
    store: &S,
) -> Result<ExportedPack, PackError<E>>
where
    S: BlobRead<Error = E> + TreeRead<Error = E> + CommitRead<Error = E>,
{
    export_pack_range_with_policy(base, tip, git_base_oid, recorded_at_millis, store, GitLinkPolicy::Refuse)
}

/// Exports a commit range as a Git pack using `policy` for any [`Node::Link`] entries.
pub fn export_pack_range_with_policy<S, E>(
    base: Option<Ref<Commit>>,
    tip: Ref<Commit>,
    git_base_oid: Option<GitOid>,
    recorded_at_millis: u64,
    store: &S,
    policy: GitLinkPolicy,
) -> Result<ExportedPack, PackError<E>>
where
    S: BlobRead<Error = E> + TreeRead<Error = E> + CommitRead<Error = E>,
{
    export_pack_range_with_options(
        base,
        tip,
        git_base_oid,
        recorded_at_millis,
        store,
        &GitExportOptions { link_policy: policy, ..GitExportOptions::default() },
    )
}

/// Exports a commit range as a Git pack using [`GitExportOptions`] (`link_policy`, optional `identity_override`, and the
/// `names` of commits behind the base).
pub fn export_pack_range_with_options<S, E>(
    base: Option<Ref<Commit>>,
    tip: Ref<Commit>,
    git_base_oid: Option<GitOid>,
    recorded_at_millis: u64,
    store: &S,
    options: &GitExportOptions,
) -> Result<ExportedPack, PackError<E>>
where
    S: BlobRead<Error = E> + TreeRead<Error = E> + CommitRead<Error = E>,
{
    if base.is_some() != git_base_oid.is_some() {
        return Err(PackError::BaseMismatch);
    }

    let behind = options.names.iter().map(|named| (named.commit, named.oid));
    let mut names: BTreeMap<Ref<Commit>, GitOid> = behind.chain(base.zip(git_base_oid)).collect();
    let range = commits_past(store, names.keys().copied().collect(), &[tip]).map_err(PackError::Store)?;
    let mut exporter = Exporter::new(store, options.link_policy);
    let mut commits = Vec::with_capacity(range.len());
    for reference in range {
        let commit = store.read_commit(reference).map_err(PackError::Store)?;
        let tree_oid = exporter.tree(commit.tree)?;
        let parent_oids = commit
            .parents
            .iter()
            .map(|parent| names.get(parent).copied().ok_or(PackError::Unexported { commit: *parent }))
            .collect::<Result<Vec<GitOid>, _>>()?;
        let git = GitCommit::from_bloomery_with_identity(
            &commit,
            tree_oid,
            parent_oids,
            recorded_at_millis,
            options.identity_override.as_ref(),
        );
        let oid = exporter.add(ObjectKind::Commit, encode_commit(&git));
        names.insert(reference, oid);
        commits.push((reference, oid));
    }

    let tip_oid = names.get(&tip).copied().ok_or(PackError::Unexported { commit: tip })?;
    Ok(ExportedPack { tip_oid, commits, pack: encode_pack(&exporter.objects)? })
}

/// Collects a store's trees and blobs as Git objects, each once.
struct Exporter<'a, S> {
    store: &'a S,
    policy: GitLinkPolicy,
    trees: BTreeMap<Ref<Tree>, GitOid>,
    blobs: BTreeMap<Ref<Blob>, GitOid>,
    /// The objects collected, in the order they were first met.
    objects: Vec<PackObject>,
    /// The names of `objects`.
    collected: BTreeSet<GitOid>,
}

impl<'a, S, E> Exporter<'a, S>
where
    S: BlobRead<Error = E> + TreeRead<Error = E>,
{
    /// An exporter from `store` that has collected nothing.
    const fn new(store: &'a S, policy: GitLinkPolicy) -> Self {
        Self {
            store,
            policy,
            trees: BTreeMap::new(),
            blobs: BTreeMap::new(),
            objects: Vec::new(),
            collected: BTreeSet::new(),
        }
    }

    /// Collects the object of `kind` whose body is `body`, unless it is collected, and returns its name.
    fn add(&mut self, kind: ObjectKind, body: Vec<u8>) -> GitOid {
        let object = PackObject { kind, body };
        let oid = object.oid();

        if self.collected.insert(oid) {
            self.objects.push(object);
        }

        oid
    }

    /// Collects the tree `root` and everything beneath it, each subtree after its own subtrees, and returns its name.
    fn tree(&mut self, root: Ref<Tree>) -> Result<GitOid, PackError<E>> {
        /// A step of the walk.
        enum Visit {
            /// Reads a tree and walks the subtrees not yet collected, unless it has been collected.
            Enter(Ref<Tree>),
            /// Collects a tree, every subtree of it collected.
            Leave(Ref<Tree>, Tree),
        }

        let mut stack = Vec::from([Visit::Enter(root)]);
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Enter(reference) => {
                    if !self.trees.contains_key(&reference) {
                        let tree = self.store.read_tree(reference).map_err(PackError::Store)?;
                        #[allow(
                            clippy::needless_collect,
                            reason = "read before the tree moves into the step beneath them"
                        )]
                        let mut subtrees = Vec::new();
                        for (name, node) in &tree.entries {
                            match node {
                                Node::Directory(subtree) => {
                                    if !self.trees.contains_key(subtree) {
                                        subtrees.push(*subtree);
                                    }
                                }
                                Node::Link(link) => match self.policy {
                                    GitLinkPolicy::Refuse => {
                                        return Err(PackError::BranchLink {
                                            tree: reference,
                                            name: name.clone(),
                                            head: Box::new(link.head),
                                        });
                                    }
                                    GitLinkPolicy::Materialize => {
                                        if let LinkTarget::Tree(subtree) = link.target {
                                            if !self.trees.contains_key(&subtree) {
                                                subtrees.push(subtree);
                                            }
                                        }
                                    }
                                    GitLinkPolicy::Skip => {}
                                },
                                Node::File(_) | Node::Executable(_) | Node::Symlink(_) => {}
                            }
                        }
                        stack.push(Visit::Leave(reference, tree));
                        stack.extend(subtrees.into_iter().map(Visit::Enter));
                    }
                }
                Visit::Leave(reference, tree) => {
                    let mut entries = Vec::with_capacity(tree.entries.len());
                    for (name, node) in tree.entries {
                        if let Some((mode, oid)) = self.entry(reference, &name, node)? {
                            entries.push(GitTreeEntry { mode, name, oid });
                        }
                    }
                    let body = encode_tree(&entries).map_err(|error| PackError::Tree { tree: reference, error })?;
                    let oid = self.add(ObjectKind::Tree, body);
                    self.trees.insert(reference, oid);
                }
            }
        }

        self.trees.get(&root).copied().ok_or(PackError::Cyclic)
    }

    /// The mode and name of the entry `node`, its blob collected; a directory's tree already is. Returns `None` when
    /// a [`Node::Link`] is omitted under [`GitLinkPolicy::Skip`].
    fn entry(
        &mut self,
        enclosing: Ref<Tree>,
        name: &crate::Name,
        node: Node,
    ) -> Result<Option<(GitMode, GitOid)>, PackError<E>> {
        let entry = match node {
            Node::File(blob) => Some((GitMode::File, self.blob(blob)?)),
            Node::Executable(blob) => Some((GitMode::Executable, self.blob(blob)?)),
            Node::Symlink(target) => Some((GitMode::Symlink, self.add(ObjectKind::Blob, target.as_bytes().to_vec()))),
            Node::Directory(tree) => {
                Some((GitMode::Directory, self.trees.get(&tree).copied().ok_or(PackError::Cyclic)?))
            }
            Node::Link(link) => match self.policy {
                GitLinkPolicy::Refuse => {
                    return Err(PackError::BranchLink {
                        tree: enclosing,
                        name: name.clone(),
                        head: Box::new(link.head),
                    });
                }
                GitLinkPolicy::Skip => None,
                GitLinkPolicy::Materialize => match link.target {
                    LinkTarget::Tree(tree) => {
                        Some((GitMode::Directory, self.trees.get(&tree).copied().ok_or(PackError::Cyclic)?))
                    }
                    LinkTarget::Blob(blob) => Some((GitMode::File, self.blob(blob)?)),
                },
            },
        };
        Ok(entry)
    }

    /// Collects the blob `blob`, once, and returns its name.
    fn blob(&mut self, blob: Ref<Blob>) -> Result<GitOid, PackError<E>> {
        if let Some(&oid) = self.blobs.get(&blob) {
            return Ok(oid);
        }

        let Blob(bytes) = self.store.read_blob(blob).map_err(PackError::Store)?;
        let oid = self.add(ObjectKind::Blob, bytes);
        self.blobs.insert(blob, oid);
        Ok(oid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::decode_commit;
    use crate::git::pack::{PackLimits, decode_pack};
    use crate::samples::directory;
    use crate::{BlobWrite, CommitWrite, MemoryError, MemoryStore, SymlinkTarget, TreeWrite};
    use aethereal_data::Str;
    use alloc::string::ToString;
    use alloc::vec;

    fn commit(store: &mut MemoryStore, tree: Ref<Tree>, parents: &[Ref<Commit>], message: &'static str) -> Ref<Commit> {
        let commit = Commit { tree, parents: parents.to_vec(), message: Str::from_static(message), author: None };
        let Ok(commit) = store.write_commit(&commit) else {
            panic!("the commit is written");
        };
        commit
    }

    #[test]
    fn a_tree_exports_under_the_name_git_gives_it() {
        // Tripwire: `git mktree` of `src/main.rs`, `README.md`, and an executable `run.sh`, as the object codec's
        // vector. Catches an executable exported as a file, a directory exported before its subtree's name is known,
        // and a pack that leaves out a blob or subtree its tree names.
        let mut store = MemoryStore::new();
        let [main, readme, run] = [&b"fn main() {}\n"[..], b"hello world\n", b"#!/bin/sh\n"].map(|bytes| {
            let Ok(blob) = store.write_blob(&Blob(bytes.to_vec())) else {
                panic!("the blob is written");
            };
            blob
        });
        let src = directory(&mut store, [("main.rs", Node::File(main))]);
        let root = directory(
            &mut store,
            [("README.md", Node::File(readme)), ("run.sh", Node::Executable(run)), ("src", Node::Directory(src))],
        );
        let Ok((oid, pack)) = export_pack_tree(root, &store) else {
            panic!("the tree is exported");
        };
        assert_eq!(oid.to_string(), "0c9e1a661858894fb891f4e4c2c0b155d6b804da");
        let Ok(decoded) = decode_pack(&pack, &PackLimits::default()) else {
            panic!("the pack is read");
        };
        assert_eq!(decoded.len(), 5);
    }

    #[test]
    fn a_symlink_exports_as_a_blob_of_its_target() {
        // Catches a symlink exported as a file, or its target as anything but its bytes.
        let mut store = MemoryStore::new();
        let Ok(target) = SymlinkTarget::parse("../README.md") else {
            panic!("the target is a target");
        };
        let root = directory(&mut store, [("link", Node::Symlink(target))]);
        let Ok((oid, pack)) = export_pack_tree(root, &store) else {
            panic!("the tree is exported");
        };
        let Ok(decoded) = decode_pack(&pack, &PackLimits::default()) else {
            panic!("the pack is read");
        };
        let target = GitOid::hash_object(ObjectKind::Blob, b"../README.md");
        assert_eq!(decoded.get(target).map(|object| object.kind), Some(ObjectKind::Blob));
        let Some(tree) = decoded.get(oid) else {
            panic!("the pack holds the tree");
        };
        assert_eq!(tree.body, [&b"120000 link\0"[..], target.as_bytes()].concat());
    }

    #[test]
    fn a_base_without_its_git_name_is_refused_and_a_parent_reached_around_it_is_written() {
        // Catches an export that writes a commit naming a parent Git has never seen, whether the base given without
        // its name or a commit behind the base that a merge reaches, which the remote would refuse or, worse, take as
        // a root.
        let mut store = MemoryStore::new();
        let Ok(tree) = store.write_tree(&Tree::empty()) else {
            panic!("the empty tree is written");
        };
        let root = commit(&mut store, tree, &[], "root");
        let base = commit(&mut store, tree, &[root], "base");
        let tip = commit(&mut store, tree, &[base], "tip");
        let merge = commit(&mut store, tree, &[base, root], "merge");

        let refused: Result<_, PackError<MemoryError>> = export_pack_range(Some(base), tip, None, 0, &store);
        assert_eq!(refused, Err(PackError::BaseMismatch));
        assert_eq!(export_pack_range(None, tip, Some(GitOid::ZERO), 0, &store), Err(PackError::BaseMismatch));
        let Ok(around) = export_pack_range(Some(base), merge, Some(GitOid::ZERO), 0, &store) else {
            panic!("the merge is exported");
        };
        assert_eq!(around.commits.iter().map(|(commit, _)| *commit).collect::<Vec<_>>(), [root, merge]);

        let Ok(nothing) = export_pack_range(Some(base), base, Some(GitOid::ZERO), 0, &store) else {
            panic!("an empty range is exported");
        };
        assert_eq!((nothing.tip_oid, nothing.commits), (GitOid::ZERO, vec![]));
        let Ok(one) = export_pack_range(Some(base), tip, Some(GitOid::ZERO), 0, &store) else {
            panic!("the tip is exported");
        };
        assert_eq!(one.commits, [(tip, one.tip_oid)]);
    }

    #[test]
    fn a_parent_behind_the_base_goes_by_the_name_known_for_it() {
        // Catches a merge of a branch that forked before the base refused though the fork's Git name is known, its fork
        // sent again under another name, or its parents out of order.
        let mut store = MemoryStore::new();
        let Ok(tree) = store.write_tree(&Tree::empty()) else {
            panic!("the empty tree is written");
        };
        let root = commit(&mut store, tree, &[], "root");
        let base = commit(&mut store, tree, &[root], "base");
        let side = commit(&mut store, tree, &[root], "side");
        let merge = commit(&mut store, tree, &[base, side], "merge");
        let [root_oid, base_oid] = [&b"root"[..], b"base"].map(|body| GitOid::hash_object(ObjectKind::Commit, body));

        let options = GitExportOptions {
            names: vec![NamedCommit { commit: root, oid: root_oid }],
            ..GitExportOptions::default()
        };
        let exported = export_pack_range_with_options(Some(base), merge, Some(base_oid), 0, &store, &options);
        let Ok(exported) = exported else {
            panic!("the merge is exported");
        };
        let Ok(decoded) = decode_pack(&exported.pack, &PackLimits::default()) else {
            panic!("the pack is read");
        };
        let parents = |oid: GitOid| {
            let object = decoded.get(oid).unwrap_or_else(|| panic!("the pack holds {oid}"));
            decode_commit(&object.body).unwrap_or_else(|error| panic!("a commit: {error}")).parents
        };
        let &[(first, side_oid), (last, merge_oid)] = exported.commits.as_slice() else {
            panic!("the side and the merge are exported, and no more: {:?}", exported.commits);
        };
        assert_eq!((first, last), (side, merge));
        assert_eq!(parents(side_oid), [root_oid]);
        assert_eq!(parents(merge_oid), [base_oid, side_oid]);
    }

    #[test]
    fn git_link_policy_controls_refusal_materialization_and_skipping() {
        // Catches a Git export that silently drops links under Refuse, fails to materialize linked subtrees/blobs under
        // Materialize, or keeps link entries under Skip.
        use crate::BranchLink;
        use crate::git::decode_tree;
        use crate::samples::name;
        use aethereal_bloomery_journal::Symbol;

        let mut store = MemoryStore::new();
        let head = Symbol::new("project/character-atelier");
        let main = store
            .write_blob(&Blob(
                b"fn main() {}
"
                .to_vec(),
            ))
            .expect("blob");
        let mesh = store.write_blob(&Blob(b"mesh-bytes".to_vec())).expect("blob");
        let wren_dir = directory(&mut store, [("wren.sculpt", Node::File(mesh))]);

        let dir_link = BranchLink { target: LinkTarget::Tree(wren_dir), head, source_path: None, follow: true };
        let file_link = BranchLink { target: LinkTarget::Blob(mesh), head, source_path: None, follow: false };
        let root = directory(
            &mut store,
            [("main.rs", Node::File(main)), ("wren", Node::Link(dir_link)), ("hero.sculpt", Node::Link(file_link))],
        );

        let refused = export_pack_tree(root, &store);
        assert!(matches!(refused, Err(PackError::BranchLink { tree, head: h, .. }) if tree == root && *h == head));

        let (skip_oid, skip_pack) =
            export_pack_tree_with_policy(root, &store, GitLinkPolicy::Skip).expect("skip export");
        let skip_decoded = decode_pack(&skip_pack, &PackLimits::default()).expect("decode skip pack");
        let skip_tree = decode_tree(&skip_decoded.get(skip_oid).expect("root tree").body).expect("parse root");
        assert_eq!(skip_tree.iter().map(|entry| entry.name.clone()).collect::<Vec<_>>(), vec![name("main.rs")]);

        let (mat_oid, mat_pack) =
            export_pack_tree_with_policy(root, &store, GitLinkPolicy::Materialize).expect("materialize export");
        let mat_decoded = decode_pack(&mat_pack, &PackLimits::default()).expect("decode mat pack");
        let mat_tree = decode_tree(&mat_decoded.get(mat_oid).expect("root tree").body).expect("parse root");
        assert_eq!(
            mat_tree.iter().map(|entry| (entry.name.clone(), entry.mode)).collect::<Vec<_>>(),
            vec![
                (name("hero.sculpt"), GitMode::File),
                (name("main.rs"), GitMode::File),
                (name("wren"), GitMode::Directory),
            ]
        );
    }
}
