//! Exporting trees and commits into a Git repository: [`export_tree`], [`export_commit`], and [`export_range`]
//! (ADR-0068).
//!
//! Nothing here needs a work tree: objects are written with `git hash-object -w` and `git mktree`, commits with
//! `git commit-tree`, and branches moved with `git update-ref`, so a bare repository takes an export as a checkout does.

use super::StoreError;
use super::command::{Git, argument};
use super::error::GitError;
use crate::git::{GitOid, Signature, format_mktree, git_date};
use crate::{BlobRead, Commit, CommitRead, Node, SymlinkTarget, Tree, TreeRead, commit_range};
use aethereal_data::Str;
use aethereal_mobius_journal::{Blob, Ref};
use std::collections::BTreeMap;
use std::path::Path;
use std::vec::Vec;

/// How [`export_commit`] writes a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportCommitOptions {
    /// The Git commits the exported commit follows, the mainline first: the commit's own parents are not followed.
    pub parents: Vec<GitOid>,
    /// When the commit was recorded, in millis after the Unix epoch: the journal entry's `recorded_at_millis`, written
    /// as the Git author and committer date.
    pub recorded_at_millis: u64,
    /// The ref moved to the exported commit, such as `refs/heads/main`, when one is.
    pub update_ref: Option<Str>,
}

/// How [`export_range`] writes a range of commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRangeOptions {
    /// The Git commit the range's base stands for: given exactly when the range has a base.
    pub git_base_oid: Option<GitOid>,
    /// When the commits were recorded, in millis after the Unix epoch, written as each one's Git author and committer
    /// date.
    pub recorded_at_millis: u64,
    /// The ref moved to the exported tip, such as `refs/heads/main`, when one is.
    pub update_ref: Option<Str>,
}

/// One commit of a range and the Git commit it was exported as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedCommit {
    /// The commit.
    pub commit: Ref<Commit>,
    /// The Git commit.
    pub oid: GitOid,
}

/// What [`export_range`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedRange {
    /// The Git commit the range's tip stands for.
    pub tip: GitOid,
    /// Each commit of the range and its Git commit, each after its parents.
    pub commits: Vec<ExportedCommit>,
}

/// Writes the tree `tree` of `store` into the repository at `repo`, and answers with its Git tree.
///
/// Files, executables, and links' targets are written with `git hash-object -w --stdin`, and each directory with
/// `git mktree -z` after everything it holds. The walk keeps its own stack, and writes each blob, link, and directory
/// once however many places hold it.
///
/// # Errors
///
/// [`GitError::Store`] when the store cannot read a tree or blob, and the errors of running `git`.
pub fn export_tree<S>(repo: &Path, tree: Ref<Tree>, store: &S) -> Result<GitOid, GitError<StoreError<S>>>
where
    S: TreeRead + BlobRead<Error = StoreError<S>>,
{
    Exporter::new(Git::new(repo), store).tree(tree)
}

/// Writes the commit `commit` of `store` into the repository at `repo`, on `options.parents`, and answers with the
/// Git commit; then moves `options.update_ref` to it, when one is given.
///
/// Its tree is written as [`export_tree`] does, and the commit with `git commit-tree`: its message byte for byte on
/// standard input, and its author, as [`Signature::of_author`] reads it, as the Git author and committer, dated
/// `options.recorded_at_millis`. The ambient user's identity and signing settings are never used.
///
/// # Errors
///
/// [`GitError::Argument`] when the ref is empty or begins with `-`, [`GitError::Store`] when the store cannot read,
/// and the errors of running `git`.
pub fn export_commit<S>(
    repo: &Path,
    commit: Ref<Commit>,
    store: &S,
    options: &ExportCommitOptions,
) -> Result<GitOid, GitError<StoreError<S>>>
where
    S: TreeRead + BlobRead<Error = StoreError<S>> + CommitRead<Error = StoreError<S>>,
{
    let git = Git::new(repo);
    let commit = store.read_commit(commit).map_err(GitError::Store)?;
    let oid = Exporter::new(git, store).commit(&commit, &options.parents, options.recorded_at_millis)?;
    if let Some(refname) = &options.update_ref {
        update_ref(git, refname, &oid)?;
    }

    Ok(oid)
}

/// Writes every commit of `base..tip` in `store` into the repository at `repo`, each after its parents, and answers
/// with the Git commit of each; then moves `options.update_ref` to the tip's, when one is given.
///
/// The range is [`commit_range`]'s: with no base, the whole of `tip`'s history. A parent that is `base` is written as
/// `options.git_base_oid`, and one in the range as the Git commit it was just exported as, so forks and merges keep
/// their shape and a merge its parents' order. Trees, blobs, and links shared across the range are written once.
///
/// # Errors
///
/// [`GitError::BaseMismatch`] when only one of `base` and `options.git_base_oid` is given; [`GitError::Unexported`]
/// when a commit names a parent that is neither `base` nor in the range, an older commit of the base's history, or
/// when `tip` is such a commit; [`GitError::Argument`] when the ref is empty or begins with `-`; [`GitError::Store`]
/// when the store cannot read; and the errors of running `git`.
pub fn export_range<S>(
    repo: &Path,
    base: Option<Ref<Commit>>,
    tip: Ref<Commit>,
    store: &S,
    options: &ExportRangeOptions,
) -> Result<ExportedRange, GitError<StoreError<S>>>
where
    S: TreeRead + BlobRead<Error = StoreError<S>> + CommitRead<Error = StoreError<S>>,
{
    if base.is_some() != options.git_base_oid.is_some() {
        return Err(GitError::BaseMismatch);
    }

    let git = Git::new(repo);
    let mut exporter = Exporter::new(git, store);
    let mut oids: BTreeMap<Ref<Commit>, GitOid> = base.zip(options.git_base_oid.clone()).into_iter().collect();
    let mut commits = Vec::new();
    for each in commit_range(store, base, tip).map_err(GitError::Store)? {
        let commit = store.read_commit(each).map_err(GitError::Store)?;
        let parents = commit
            .parents
            .iter()
            .map(|parent| oids.get(parent).cloned().ok_or(GitError::Unexported { commit: *parent }))
            .collect::<Result<Vec<GitOid>, _>>()?;
        let oid = exporter.commit(&commit, &parents, options.recorded_at_millis)?;
        oids.insert(each, oid.clone());
        commits.push(ExportedCommit { commit: each, oid });
    }

    let tip_oid = oids.remove(&tip).ok_or(GitError::Unexported { commit: tip })?;
    if let Some(refname) = &options.update_ref {
        update_ref(git, refname, &tip_oid)?;
    }

    Ok(ExportedRange { tip: tip_oid, commits })
}

/// Moves `refname` to `oid`.
fn update_ref<E>(git: Git<'_>, refname: &str, oid: &GitOid) -> Result<(), GitError<E>> {
    let refname = argument("ref", refname)?;
    git.run("update-ref", &["update-ref", refname, oid.as_str()], &[], &[]).map(|_| ())
}

/// A step of a tree's export.
enum Visit {
    /// Reads a directory and visits what it holds, unless it has been written.
    Enter(Ref<Tree>),
    /// Writes a directory, everything it holds written.
    Leave(Ref<Tree>, Tree),
}

/// One export's writes into a repository, with what it has written, so nothing is written twice.
struct Exporter<'a, S> {
    git: Git<'a>,
    store: &'a S,
    blobs: BTreeMap<Ref<Blob>, GitOid>,
    links: BTreeMap<SymlinkTarget, GitOid>,
    trees: BTreeMap<Ref<Tree>, GitOid>,
}

impl<'a, S> Exporter<'a, S>
where
    S: TreeRead + BlobRead<Error = StoreError<S>>,
{
    fn new(git: Git<'a>, store: &'a S) -> Self {
        Self { git, store, blobs: BTreeMap::new(), links: BTreeMap::new(), trees: BTreeMap::new() }
    }

    /// Writes `commit`, its tree and then itself, on `parents`, dated `recorded_at_millis`.
    fn commit(
        &mut self,
        commit: &Commit,
        parents: &[GitOid],
        recorded_at_millis: u64,
    ) -> Result<GitOid, GitError<StoreError<S>>> {
        let tree = self.tree(commit.tree)?;
        let mut args = Vec::from(["commit-tree", "--no-gpg-sign", tree.as_str()]);
        for parent in parents {
            args.extend(["-p", parent.as_str()]);
        }

        let signature = Signature::of_author(commit.author.as_deref());
        let date = git_date(recorded_at_millis);
        let envs = [
            ("GIT_AUTHOR_NAME", signature.name),
            ("GIT_AUTHOR_EMAIL", signature.email),
            ("GIT_AUTHOR_DATE", date.as_str()),
            ("GIT_COMMITTER_NAME", signature.name),
            ("GIT_COMMITTER_EMAIL", signature.email),
            ("GIT_COMMITTER_DATE", date.as_str()),
        ];
        self.git.run_for_oid("commit-tree", &args, &envs, commit.message.as_bytes())
    }

    /// Writes the directory `root` and everything beneath it, each directory after what it holds.
    fn tree(&mut self, root: Ref<Tree>) -> Result<GitOid, GitError<StoreError<S>>> {
        let mut stack = Vec::from([Visit::Enter(root)]);
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Enter(tree) if self.trees.contains_key(&tree) => {}
                Visit::Enter(tree) => {
                    let read = self.store.read_tree(tree).map_err(GitError::Store)?;
                    let beneath: Vec<Visit> =
                        read.entries.values().filter_map(Node::directory).map(Visit::Enter).collect();
                    stack.push(Visit::Leave(tree, read));
                    stack.extend(beneath);
                }
                // A directory two places hold is entered twice before either leaves: written at the first.
                Visit::Leave(tree, _) if self.trees.contains_key(&tree) => {}
                Visit::Leave(tree, read) => {
                    let input = format_mktree(&read, |_, node| self.object(node))?;
                    let oid = self.git.run_for_oid("mktree", &["mktree", "-z"], &[], input.as_bytes())?;
                    self.trees.insert(tree, oid);
                }
            }
        }

        Ok(self.trees.get(&root).cloned().unwrap_or_else(|| unreachable!("the root is written as the walk ends")))
    }

    /// The object `node` stands for: its blob written when it has not been, its directory already written.
    fn object(&mut self, node: &Node) -> Result<GitOid, GitError<StoreError<S>>> {
        match node {
            Node::File(blob) | Node::Executable(blob) => {
                if let Some(oid) = self.blobs.get(blob) {
                    return Ok(oid.clone());
                }

                let bytes = self.store.read_blob(*blob).map_err(GitError::Store)?;
                let oid = self.hash_object(&bytes.0)?;
                self.blobs.insert(*blob, oid.clone());
                Ok(oid)
            }
            Node::Symlink(target) => {
                if let Some(oid) = self.links.get(target) {
                    return Ok(oid.clone());
                }

                let oid = self.hash_object(target.as_bytes())?;
                self.links.insert(target.clone(), oid.clone());
                Ok(oid)
            }
            Node::Directory(tree) => {
                let written = self.trees.get(tree).cloned();
                Ok(written.unwrap_or_else(|| unreachable!("a directory is written before the one that holds it")))
            }
        }
    }

    /// Writes `bytes` as a blob, as they are: no filter or line-ending conversion.
    fn hash_object(&self, bytes: &[u8]) -> Result<GitOid, GitError<StoreError<S>>> {
        self.git.run_for_oid("hash-object", &["hash-object", "-w", "--no-filters", "--stdin"], &[], bytes)
    }
}
