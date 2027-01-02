//! [`Merging`]: one commit merged into another, worked out from what was read so far, with no read and no write of its
//! own. Host callers read what it wants from the journal or vault (`check_merge` under `vault`) and keep or append the
//! outcome, so whether a patch merges is told by the merge that applying it makes.

use crate::{
    Commit, CommitRead as _, ConflictResolution, MemoryError, MergeConflict, MergeStep, Tree, TreeCache, TreeMerge,
    is_ancestor, merge_base, merge_trees_with_resolutions,
};
use aethereal_bloomery_journal::Ref;
use aethereal_data::{Plain, Str, text};
use alloc::collections::BTreeSet;
use alloc::vec;
use alloc::vec::Vec;
use core::mem;

/// Whether a commit merges cleanly into a target commit without conflicting paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum MergeCheck {
    /// Already contained, fast-forwardable, or three-way merged cleanly with zero conflicts.
    Clean,
    /// Both sides changed at least one path differently.
    Overlaps,
}

/// A merge of the commit `from` into the commit `into`, and how far it is worked out.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Merging {
    from: Ref<Commit>,
    into: Ref<Commit>,
    stage: Stage,
}

/// What a merge reads before its next step.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Stage {
    /// Both histories, `walk` the generation of commits read last, whose parents are read next.
    History { walk: Vec<Ref<Commit>> },
    /// The directories a three-way merge from `base` walks, `level` the steps whose trees are read next.
    Trees { base: Option<Ref<Tree>>, ours: Ref<Tree>, theirs: Ref<Tree>, level: Vec<MergeStep> },
}

/// What a step of a merge comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merged {
    /// Nothing yet: it goes on once the cache holds these commits.
    UnreadCommits(BTreeSet<Ref<Commit>>),
    /// Nothing yet: it goes on once the cache holds these trees.
    UnreadTrees(BTreeSet<Ref<Tree>>),
    /// The history merged into holds the commit already.
    UpToDate,
    /// The commit's history holds the one merged into, which moves to the commit.
    FastForward,
    /// Every change of both sides was taken: the merged tree, each directory of it that is new written to the cache.
    Clean(Ref<Tree>),
    /// Both sides changed these paths differently.
    Conflicted(Vec<MergeConflict>),
    /// The histories merged each other across, so they have this many merge bases and no one to merge from.
    Crossed(usize),
}

impl Merging {
    /// The merge of `from` into `into`, of which nothing is read.
    #[must_use]
    pub fn new(from: Ref<Commit>, into: Ref<Commit>) -> Self {
        Self { from, into, stage: Stage::History { walk: vec![from, into] } }
    }

    /// Goes on from what `cache` holds: to the merge's end, or to what it reads next. Each path of `resolutions` is
    /// taken as it says where both sides changed it.
    ///
    /// # Errors
    ///
    /// Why the merge cannot be made: a tree of it nests past what a path can name, or does not encode, or a resolution
    /// names a path twice or one that does not conflict.
    pub fn step(&mut self, cache: &mut TreeCache, resolutions: &[ConflictResolution]) -> Result<Merged, Str> {
        loop {
            match &mut self.stage {
                Stage::History { walk } => {
                    let unread: BTreeSet<_> =
                        walk.iter().copied().filter(|commit| !cache.has_commit(*commit)).collect();
                    if !unread.is_empty() {
                        return Ok(Merged::UnreadCommits(unread));
                    }

                    *walk = cache.unread_parents(walk);
                    if !walk.is_empty() {
                        continue;
                    }
                    if let Some(merged) = self.fork(cache).map_err(|error| text!("{error}"))? {
                        return Ok(merged);
                    }
                }
                Stage::Trees { base, ours, theirs, level } => {
                    let trees = level.iter().flat_map(MergeStep::trees);
                    let unread: BTreeSet<_> = trees.filter(|tree| !cache.has_tree(*tree)).collect();
                    if !unread.is_empty() {
                        return Ok(Merged::UnreadTrees(unread));
                    }

                    for step in mem::take(level) {
                        level.extend(step.beneath(cache).map_err(|error| text!("{error}"))?);
                    }
                    if !level.is_empty() {
                        continue;
                    }
                    let merge = merge_trees_with_resolutions(cache, *base, *ours, *theirs, resolutions)
                        .map_err(|error| text!("{error}"))?;
                    let merged = match merge {
                        TreeMerge::Merged(tree) => Merged::Clean(tree),
                        TreeMerge::Conflicted(conflicts) => Merged::Conflicted(conflicts),
                    };

                    return Ok(merged);
                }
            }
        }
    }

    /// Where the two histories, which `cache` holds whole, fork: what the merge comes to when the one holds the other
    /// or there is no one commit to merge from, and otherwise nothing, the trees to merge read next.
    fn fork(&mut self, cache: &TreeCache) -> Result<Option<Merged>, MemoryError> {
        let Self { from, into, .. } = *self;
        if is_ancestor(cache, from, into)? {
            return Ok(Some(Merged::UpToDate));
        }
        if is_ancestor(cache, into, from)? {
            return Ok(Some(Merged::FastForward));
        }
        let bases = merge_base(cache, from, into)?;
        if bases.len() > 1 {
            return Ok(Some(Merged::Crossed(bases.len())));
        }

        let tree = |commit: Ref<Commit>| cache.read_commit(commit).map(|commit| commit.tree);
        let base = bases.first().copied().map(tree).transpose()?;
        let (ours, theirs) = (tree(into)?, tree(from)?);
        let is_trivial = ours == theirs || base == Some(theirs) || base == Some(ours);
        let level = if is_trivial {
            Vec::new()
        } else {
            vec![MergeStep { base, ours, theirs }]
        };
        self.stage = Stage::Trees { base, ours, theirs, level };

        Ok(None)
    }
}

/// Why two histories with `bases` merge bases are not merged.
#[must_use]
pub fn crossed(bases: usize) -> Str {
    text!("they merged each other across, so they have {bases} merge bases: merge one base into the other first")
}

#[cfg(feature = "vault")]
mod vault_check {
    use super::{MergeCheck, Merged, Merging, crossed};
    use crate::{Commit, TreeCache};
    use aethereal_bloomery_journal::{Found, Ref, Stored, Vault};
    use aethereal_bloomery_program::unpack;
    use aethereal_data::{Digest, Kind, KindId, Plain, Str, text, verify_framed};
    use alloc::vec::Vec;

    /// Whether the commit `from` merges into `into`, as `merge_branch` would merge it: what it reads is read from
    /// `vault` and kept in `cache`, which every merge into one commit shares.
    ///
    /// # Errors
    ///
    /// Why it could not be told: a commit or a tree did not read, or the merge cannot be made.
    pub async fn check_merge(
        vault: &dyn Vault,
        cache: &mut TreeCache,
        from: Ref<Commit>,
        into: Ref<Commit>,
    ) -> Result<MergeCheck, Str> {
        let mut merging = Merging::new(from, into);
        loop {
            match merging.step(cache, &[])? {
                Merged::UnreadCommits(commits) => {
                    let digests = commits.iter().map(|commit| commit.digest()).collect();
                    for (commit, read) in commits.into_iter().zip(read_all(vault, digests).await?) {
                        cache.keep_commit(commit, read);
                    }
                }
                Merged::UnreadTrees(trees) => {
                    let digests = trees.iter().map(|tree| tree.digest()).collect();
                    for (tree, read) in trees.into_iter().zip(read_all(vault, digests).await?) {
                        cache.keep_tree(tree, read);
                    }
                }
                Merged::UpToDate | Merged::FastForward | Merged::Clean(_) => return Ok(MergeCheck::Clean),
                Merged::Conflicted(_) => return Ok(MergeCheck::Overlaps),
                Merged::Crossed(bases) => return Err(crossed(bases)),
            }
        }
    }

    /// Every artifact of `digests` in `vault`, each of the kind `K`, in order.
    async fn read_all<K: Kind + Plain>(vault: &dyn Vault, digests: Vec<Digest>) -> Result<Vec<K>, Str> {
        let found = vault.read_artifacts(digests.clone()).await;
        let Ok(found) = found else {
            return Err(text!("the vault could not be read"));
        };

        digests.into_iter().zip(found).map(|(digest, found)| decode(digest, found)).collect()
    }

    /// The artifact `digest` as a `K`, from what the vault `found`.
    fn decode<K: Kind + Plain>(digest: Digest, found: Found<Stored>) -> Result<K, Str> {
        let Found::Found(stored) = found else {
            return Err(text!("the vault keeps no artifact {digest}"));
        };
        let payload = verify_framed(&stored.framed, digest, K::KEY, KindId::of::<K>())
            .map_err(|error| text!("the vault's artifact {digest} is no {}: {error}", K::NAME))?;

        unpack::<K>(payload).map_err(|error| text!("the vault's artifact {digest} does not read: {error}"))
    }

    #[cfg(test)]
    mod tests {
        use super::{MergeCheck, TreeCache, check_merge};
        use crate::{Commit, Name, Node, Tree};
        use aethereal_bloomery_journal::memory::Memory;
        use aethereal_bloomery_journal::{Batch, Blob, Ref, Seq, Vault as _};
        use aethereal_data::{EncodeError, Str, text};
        use core::future::Future;
        use core::pin::pin;
        use core::task::{Context, Poll, Waker};

        fn block_ready<F: Future>(future: F) -> F::Output {
            let mut future = pin!(future);
            let mut cx = Context::from_waker(Waker::noop());
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(out) => out,
                Poll::Pending => panic!("in-memory vault future must complete immediately"),
            }
        }

        fn commit(batch: &mut Batch, parents: &[Ref<Commit>], a: &str, b: &str) -> Result<Ref<Commit>, EncodeError> {
            let mut tree = Tree::empty();
            for (name, contents) in [("a.rs", a), ("b.rs", b)] {
                let file = batch.stage(&Blob(contents.as_bytes().to_vec()))?;
                let name = Name::parse(name).unwrap_or_else(|error| panic!("{name} is a name: {error:?}"));
                tree.entries.insert(name, Node::File(file));
            }
            let tree = batch.stage(&tree)?;

            batch.stage(&Commit { tree, parents: parents.to_vec(), message: text!("{a} {b}"), author: None })
        }

        #[test]
        fn a_patch_main_moved_past_overlaps_only_where_both_changed_one_path() -> Result<(), EncodeError> {
            // Catches a patch told as overlapping because `engine/main` moved on without it, one that changed a file
            // `main` changed otherwise told as clean, and a merge that could not be made told as either.
            let mut batch = Batch::new();
            let base = commit(&mut batch, &[], "one", "one")?;
            let main = commit(&mut batch, &[base], "two", "one")?;
            let beside = commit(&mut batch, &[base], "one", "two")?;
            let across = commit(&mut batch, &[base], "three", "one")?;
            let ahead = commit(&mut batch, &[main], "three", "one")?;
            let crossed =
                [commit(&mut batch, &[main, beside], "two", "two")?, commit(&mut batch, &[beside, main], "4", "4")?];
            let unkept = commit(&mut Batch::new(), &[base], "five", "five")?;

            let vault = Memory::default();
            let (artifacts, events, schemas) = batch.into_parts();
            let kept = block_ready(vault.append(Seq::ZERO, 0, events, artifacts, schemas));
            assert!(kept.is_ok(), "{kept:?}");

            let check = |from, into| -> Result<MergeCheck, Str> {
                block_ready(check_merge(&vault, &mut TreeCache::default(), from, into))
            };
            assert_eq!(check(beside, main), Ok(MergeCheck::Clean));
            assert_eq!(check(across, main), Ok(MergeCheck::Overlaps));
            assert_eq!(check(ahead, main), Ok(MergeCheck::Clean), "it moves `main` on");
            assert_eq!(check(base, main), Ok(MergeCheck::Clean), "`main` holds it");
            assert!(check(crossed[0], crossed[1]).is_err());
            assert!(check(unkept, main).is_err());

            Ok(())
        }
    }
}

#[cfg(feature = "vault")]
pub use vault_check::check_merge;
