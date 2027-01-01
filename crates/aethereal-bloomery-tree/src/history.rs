//! Walks of commit history: [`is_ancestor`], [`merge_base`], [`commit_range`], and [`commits_past`] (ADR-0068).
//!
//! History is a directed acyclic graph by construction, since a commit names its parents by the digests of their
//! bytes. Each walk keeps its own stack and the commits it has seen, so a long or wide history costs memory, never call
//! stack, and each commit is read once.

use crate::{Commit, CommitRead};
use aethereal_bloomery_journal::Ref;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// Every commit of a history, with its parents.
type Parents = BTreeMap<Ref<Commit>, Vec<Ref<Commit>>>;

/// Whether `ancestor` is `descendant` or is reached from it through parents: whether the history of `descendant`
/// holds it.
///
/// # Errors
///
/// The store's error when a commit cannot be read.
pub fn is_ancestor<S: CommitRead>(store: &S, ancestor: Ref<Commit>, descendant: Ref<Commit>) -> Result<bool, S::Error> {
    let mut seen = BTreeSet::new();
    let mut stack = Vec::from([descendant]);
    while let Some(commit) = stack.pop() {
        if commit == ancestor {
            return Ok(true);
        }

        if seen.insert(commit) {
            stack.extend(store.read_commit(commit)?.parents);
        }
    }

    Ok(false)
}

/// The lowest common ancestors of `a` and `b`, in the order of their digests: the commits both histories hold that are
/// not a parent of another such commit.
///
/// It is the one commit a three-way merge starts from for histories that forked once, none for histories with no
/// commit in common, and more than one when the histories merged each other across (a criss-cross), which a caller
/// resolves as it sees fit. A commit is its own ancestor, so the base of a commit and its descendant is the commit.
///
/// # Errors
///
/// The store's error when a commit cannot be read.
pub fn merge_base<S: CommitRead>(store: &S, a: Ref<Commit>, b: Ref<Commit>) -> Result<Vec<Ref<Commit>>, S::Error> {
    let ours = history(store, a)?;
    let theirs = history(store, b)?;
    let common: BTreeMap<Ref<Commit>, &[Ref<Commit>]> = ours
        .iter()
        .filter(|(commit, _)| theirs.contains_key(commit))
        .map(|(commit, parents)| (*commit, parents.as_slice()))
        .collect();

    // A common commit's ancestors are common too, so a common commit is the ancestor of another exactly when it is
    // the parent of one.
    let beneath: BTreeSet<Ref<Commit>> = common.values().flat_map(|parents| parents.iter().copied()).collect();
    Ok(common.into_keys().filter(|commit| !beneath.contains(commit)).collect())
}

/// The commits `tip`'s history holds that `base`'s does not, each after all of its parents: the commits to replay or
/// export for `base..tip`. With no `base`, the whole of `tip`'s history.
///
/// The order is fixed by the history alone: a commit's parents are walked in their order, the mainline first.
///
/// # Errors
///
/// The store's error when a commit cannot be read.
pub fn commit_range<S: CommitRead>(
    store: &S,
    base: Option<Ref<Commit>>,
    tip: Ref<Commit>,
) -> Result<Vec<Ref<Commit>>, S::Error> {
    let held = match base {
        Some(base) => history(store, base)?.into_keys().collect(),
        None => BTreeSet::new(),
    };

    commits_past(store, held, &[tip])
}

/// The commits reached from `tips` through parents without passing one of `held`, each once and after all of its parents
/// but those: what is left to send of their histories to one who holds `held` and all behind it.
///
/// It reads nothing of `held`, nor behind it. Unlike [`commit_range`], it holds a commit behind one of `held` that
/// another path reaches around it.
///
/// # Errors
///
/// The store's error when a commit cannot be read.
pub fn commits_past<S: CommitRead>(
    store: &S,
    held: BTreeSet<Ref<Commit>>,
    tips: &[Ref<Commit>],
) -> Result<Vec<Ref<Commit>>, S::Error> {
    /// A step of the walk.
    enum Visit {
        /// Reads a commit and walks its parents, unless it has been met or is held.
        Enter(Ref<Commit>),
        /// Places a commit, every parent of it placed.
        Leave(Ref<Commit>),
    }

    let mut met = held;
    let mut range = Vec::new();
    let mut stack: Vec<Visit> = tips.iter().rev().copied().map(Visit::Enter).collect();
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Enter(commit) => {
                if met.insert(commit) {
                    let parents = store.read_commit(commit)?.parents;
                    stack.push(Visit::Leave(commit));
                    stack.extend(parents.into_iter().rev().map(Visit::Enter));
                }
            }
            Visit::Leave(commit) => range.push(commit),
        }
    }

    Ok(range)
}

/// Every commit of `tip`'s history, itself included, with its parents.
fn history<S: CommitRead>(store: &S, tip: Ref<Commit>) -> Result<Parents, S::Error> {
    let mut held = BTreeMap::new();
    let mut stack = Vec::from([tip]);
    while let Some(commit) = stack.pop() {
        if held.contains_key(&commit) {
            continue;
        }

        let parents = store.read_commit(commit)?.parents;
        stack.extend(parents.iter().copied());
        held.insert(commit, parents);
    }

    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommitWrite, MemoryStore, Tree, TreeWrite};
    use aethereal_data::Str;
    use alloc::vec;

    /// A store of commits, each over the empty tree, told apart by their messages.
    struct History {
        store: MemoryStore,
        tree: Ref<Tree>,
    }

    impl History {
        fn new() -> Self {
            let mut store = MemoryStore::new();
            let Ok(tree) = store.write_tree(&Tree::empty()) else {
                panic!("the empty tree is written");
            };
            Self { store, tree }
        }

        fn commit(&mut self, message: &'static str, parents: &[Ref<Commit>]) -> Ref<Commit> {
            let commit =
                Commit { tree: self.tree, parents: parents.into(), message: Str::from_static(message), author: None };
            let Ok(commit) = self.store.write_commit(&commit) else {
                panic!("the commit is written");
            };
            commit
        }

        /// `commits`, in the order of their digests, as `merge_base` gives them.
        fn sorted<const N: usize>(mut commits: [Ref<Commit>; N]) -> Vec<Ref<Commit>> {
            commits.sort();
            commits.into()
        }
    }

    #[test]
    fn a_line_has_its_older_commit_as_base() {
        // Catches a base that is a strict ancestor only, so a branch that is fast-forwardable is merged three ways.
        let mut history = History::new();
        let first = history.commit("first", &[]);
        let second = history.commit("second", &[first]);
        let third = history.commit("third", &[second]);

        assert_eq!(merge_base(&history.store, third, first), Ok(vec![first]));
        assert_eq!(merge_base(&history.store, second, third), Ok(vec![second]));
        assert_eq!(merge_base(&history.store, third, third), Ok(vec![third]));
        assert_eq!(is_ancestor(&history.store, first, third), Ok(true));
        assert_eq!(is_ancestor(&history.store, third, third), Ok(true));
        assert_eq!(is_ancestor(&history.store, third, first), Ok(false));
    }

    #[test]
    fn a_fork_has_its_fork_point_as_base_not_every_common_ancestor() {
        // Catches a base that is every common commit, the root included, rather than the lowest.
        let mut history = History::new();
        let root = history.commit("root", &[]);
        let fork = history.commit("fork", &[root]);
        let ours = history.commit("ours", &[fork]);
        let ours_again = history.commit("ours again", &[ours]);
        let theirs = history.commit("theirs", &[fork]);

        assert_eq!(merge_base(&history.store, ours_again, theirs), Ok(vec![fork]));
        assert_eq!(is_ancestor(&history.store, theirs, ours_again), Ok(false));
    }

    #[test]
    fn a_criss_cross_has_both_crossing_commits_as_bases() {
        // Catches a base chosen by walk order, which picks one of two equally low commits depending on which side is
        // asked first, and one that keeps the root as well.
        let mut history = History::new();
        let root = history.commit("root", &[]);
        let left = history.commit("left", &[root]);
        let right = history.commit("right", &[root]);
        let left_merge = history.commit("left merge", &[left, right]);
        let right_merge = history.commit("right merge", &[right, left]);

        let bases = History::sorted([left, right]);
        assert_eq!(merge_base(&history.store, left_merge, right_merge), Ok(bases.clone()));
        assert_eq!(merge_base(&history.store, right_merge, left_merge), Ok(bases));
    }

    #[test]
    fn disjoint_histories_have_no_base() {
        // Catches a walk that takes either root as a base, so two unrelated histories merge as if one forked.
        let mut history = History::new();
        let one = history.commit("one", &[]);
        let one_more = history.commit("one more", &[one]);
        let other = history.commit("other", &[]);

        assert_eq!(merge_base(&history.store, one_more, other), Ok(vec![]));
    }

    #[test]
    fn a_range_places_each_commit_after_its_parents_and_leaves_out_the_base() {
        // Catches a range in walk order, child before parent, so an export writes a commit before the parent it names;
        // and one that stops at the base on one path but takes its ancestors through a merge's other parent.
        let mut history = History::new();
        let root = history.commit("root", &[]);
        let main = history.commit("main", &[root]);
        let side = history.commit("side", &[root]);
        let side_more = history.commit("side more", &[side]);
        let merge = history.commit("merge", &[main, side_more]);
        let after = history.commit("after", &[merge]);

        assert_eq!(commit_range(&history.store, None, after), Ok(vec![root, main, side, side_more, merge, after]));
        assert_eq!(commit_range(&history.store, Some(main), after), Ok(vec![side, side_more, merge, after]));
        assert_eq!(commit_range(&history.store, Some(after), merge), Ok(vec![]));
    }

    #[test]
    fn a_walk_past_held_commits_reads_nothing_behind_them_and_goes_around_them() {
        // Catches a walk that reads behind what is held, which a store of a part of a history does not have, and one
        // that leaves out a commit behind it that another path reaches, so a child is sent without its parent.
        let mut history = History::new();
        let root = history.commit("root", &[]);
        let held = history.commit("held", &[root]);
        let side = history.commit("side", &[root]);
        let merge = history.commit("merge", &[held, side]);

        let past = |held: &[Ref<Commit>]| commits_past(&history.store, held.iter().copied().collect(), &[merge]);
        assert_eq!(past(&[held]), Ok(vec![root, side, merge]));
        assert_eq!(past(&[held, root]), Ok(vec![side, merge]));
        assert_eq!(past(&[merge]), Ok(vec![]));

        let mut store = MemoryStore::new();
        let Ok(only) = history.store.read_commit(merge).and_then(|commit| store.write_commit(&commit)) else {
            panic!("the merge is copied");
        };
        assert_eq!(commits_past(&store, [held, side].into(), &[only]), Ok(vec![merge]));
    }
}
