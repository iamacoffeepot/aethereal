//! `Commit`: an annotated move of a head (ADR-0068).

use crate::Tree;
use aethereal_bloomery_journal::Ref;
use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// One revision: a tree, the revisions it follows, and why it was made (ADR-0068).
///
/// It is published by moving a [`Head<Commit>`](aethereal_bloomery_journal::Head) to it. When and from what it was made
/// are the journal entry's own `recorded_at_millis` and `cause`, so neither is held here. A parent is a `Ref<Commit>`
/// rather than a tree, which reverts and empty commits share, or a sequence number, which the journal does not check
/// and which does not survive a copy to another journal: the journal checks each parent is a commit as it is
/// appended, and content addressing keeps history acyclic.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.commit")]
pub struct Commit {
    /// The tree of the revision.
    pub tree: Ref<Tree>,
    /// The revisions it follows: none for a root, one for a step, more for a merge, the mainline first.
    pub parents: Vec<Ref<Self>>,
    /// Why it was made.
    pub message: Str,
    /// Who made it, when that is known.
    pub author: Option<Str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Name, Node, SymlinkTarget};
    use aethereal_bloomery_journal::{
        Batch, Blob, Cause, ErasedRef, Head, HeadBinding, Heads, Seq, StagedArtifact, StagedEvent, Symbol,
    };
    use aethereal_data::EncodeError;
    use alloc::collections::BTreeMap;
    use alloc::vec;

    /// The head the batch moves.
    const MAIN: Head<Commit> = Head::new(Symbol::new("main"));

    /// A built batch, with the references its staging returned.
    struct Built {
        batch: Batch,
        file: Ref<Blob>,
        tool: Ref<Blob>,
        inner: Ref<Tree>,
        root: Ref<Tree>,
        first: Ref<Commit>,
        second: Ref<Commit>,
    }

    fn name(text: &str) -> Name {
        let Ok(name) = Name::parse(text) else {
            panic!("{text:?} is a name");
        };
        name
    }

    /// A batch that stages two blobs, a tree of every node, two commits, and moves `MAIN` to the second.
    fn built(target: SymlinkTarget) -> Result<Built, EncodeError> {
        let mut batch = Batch::new();
        let file = batch.stage(&Blob(vec![1]))?;
        let tool = batch.stage(&Blob(vec![2]))?;
        let inner = batch.stage(&Tree::empty())?;
        let entries = BTreeMap::from([
            (name("a"), Node::File(file)),
            (name("b"), Node::Executable(tool)),
            (name("c"), Node::Symlink(target)),
            (name("d"), Node::Directory(inner)),
        ]);
        let root = batch.stage(&Tree::new(entries))?;
        let first = batch.stage(&Commit { tree: inner, parents: vec![], message: Str::empty(), author: None })?;
        let message = Str::from_static("second");
        let author = Some(Str::from_static("an agent"));
        let second = batch.stage(&Commit { tree: root, parents: vec![first], message, author })?;
        batch.event(&MAIN.move_to(second).into_event(), Cause::Seed)?;
        Ok(Built { batch, file, tool, inner, root, first, second })
    }

    #[test]
    fn a_batch_collects_every_reference_a_tree_and_a_commit_hold() {
        // Catches a node or commit field written without citing its reference (a hand-written encoding that skips the
        // writer's offers), so the journal accepts a tree whose blobs or subtrees, or a commit whose tree or parents,
        // are not there.
        let Ok(target) = SymlinkTarget::parse("../readme") else {
            panic!("a relative target is a target");
        };
        let Ok(Built { batch, file, tool, inner, root, first, second }) = built(target) else {
            panic!("the batch is built");
        };

        let cited: Vec<&[ErasedRef]> = batch.artifacts().iter().map(StagedArtifact::citations).collect();
        let expected: [&[ErasedRef]; 6] = [
            &[],
            &[],
            &[],
            &[file.erase(), tool.erase(), inner.erase()],
            &[inner.erase()],
            &[root.erase(), first.erase()],
        ];
        assert_eq!(cited, expected);
        let moved: Vec<&[ErasedRef]> = batch.events().iter().map(StagedEvent::citations).collect();
        assert_eq!(moved, [&[second.erase()][..]]);
    }

    #[test]
    fn a_commit_head_folds_to_the_commit_it_moved_to() {
        // Catches a commit kind whose head move does not bind as a `Head<Commit>`, so a branch read back is unset or
        // read in another layout.
        let Ok(target) = SymlinkTarget::parse("../readme") else {
            panic!("a relative target is a target");
        };
        let Ok(Built { batch, second, .. }) = built(target) else {
            panic!("the batch is built");
        };

        let mut heads = Heads::new();
        let (_, events, _) = batch.into_parts();
        for (seq, event) in (1..).map(Seq::new).zip(events) {
            assert_eq!(heads.apply(&event.into_entry(seq, 0)), Ok(()));
        }
        assert_eq!(heads.get(&MAIN), HeadBinding::Current(second));
    }
}
