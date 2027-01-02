//! Between packs and Bloomery stores (ADR-0068): a decoded pack's trees and commits imported into a store, and a store's
//! trees and commit ranges exported as a pack.

mod export;
mod import;

pub use export::{ExportedPack, GitExportOptions, GitLinkPolicy, export_pack_range_with_options};
pub use import::{ImportedPackHistory, import_pack_history};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::pack::decode::HEADER_BYTES;
    use crate::git::pack::{PackLimits, decode_pack};
    use crate::git::{GitOid, ObjectKind, decode_commit};
    use crate::samples::{directory, name};
    use crate::{BlobWrite, Commit, CommitRead, CommitWrite, MemoryStore, Node, SymlinkTarget, Tree, TreeWrite};
    use aethereal_bloomery_journal::{Blob, Ref};
    use aethereal_data::Str;
    use alloc::collections::BTreeMap;
    use alloc::vec::Vec;

    /// When the exports are recorded: 2023-11-14T22:13:20Z.
    const RECORDED_AT_MILLIS: u64 = 1_700_000_000_000;

    /// A history over trees of every kind of node, forked and merged:
    ///
    /// ```text
    /// root ── main ── merge ── after
    ///    └─── side ──┘
    /// ```
    struct Forked {
        store: MemoryStore,
        main: Ref<Commit>,
        side: Ref<Commit>,
        merge: Ref<Commit>,
        after: Ref<Commit>,
    }

    impl Forked {
        fn new() -> Self {
            let mut store = MemoryStore::new();
            let mut blob = |bytes: &[u8]| {
                let Ok(blob) = store.write_blob(&Blob(bytes.to_vec())) else {
                    panic!("the blob is written");
                };
                blob
            };
            let (readme, edited, run, lib, guide) =
                (blob(b"readme\n"), blob(b"readme, edited\n"), blob(b"#!/bin/sh\n"), blob(b"lib\n"), blob(b"guide\n"));
            let Ok(target) = SymlinkTarget::parse("README.md") else {
                panic!("the target is a target");
            };
            let bin = directory(&mut store, [("run.sh", Node::Executable(run))]);
            let src = directory(&mut store, [("lib.rs", Node::File(lib))]);
            let docs = directory(&mut store, [("guide.md", Node::File(guide))]);
            let base = |store: &mut MemoryStore, readme: Ref<Blob>, docs: Option<Ref<Tree>>| {
                let mut entries = BTreeMap::from([
                    (name("README.md"), Node::File(readme)),
                    (name("bin"), Node::Directory(bin)),
                    (name("link"), Node::Symlink(target.clone())),
                    (name("src"), Node::Directory(src)),
                ]);
                entries.extend(docs.map(|docs| (name("docs"), Node::Directory(docs))));
                let Ok(tree) = store.write_tree(&Tree::new(entries)) else {
                    panic!("the tree is written");
                };
                tree
            };
            let first = base(&mut store, readme, None);
            let edited_tree = base(&mut store, edited, None);
            let side_tree = base(&mut store, readme, Some(docs));
            let merged_tree = base(&mut store, edited, Some(docs));

            let mut commit = |tree: Ref<Tree>, parents: &[Ref<Commit>], message: &'static str| {
                let author = Some(Str::from_static("Ada Lovelace <ada@example.com>"));
                let commit = Commit { tree, parents: parents.to_vec(), message: Str::from_static(message), author };
                let Ok(commit) = store.write_commit(&commit) else {
                    panic!("the commit is written");
                };
                commit
            };
            let root = commit(first, &[], "Root\n");
            let main = commit(edited_tree, &[root], "Edit the readme\n");
            let side = commit(side_tree, &[root], "Add a guide\n");
            let merge = commit(merged_tree, &[main, side], "Merge the guide\n");
            let after = commit(merged_tree, &[merge], "An empty step\n");
            Self { store, main, side, merge, after }
        }
    }

    #[test]
    fn a_forked_and_merged_history_round_trips_through_a_pack() {
        // Catches an export that orders a merge's parents by digest rather than mainline first, writes a commit before
        // its parents, writes a shared blob or tree twice, or loses a message or author, and an import that does not
        // rebuild each Bloomery commit exactly, which content addressing makes visible as another reference.
        let forked = Forked::new();
        let Ok(exported) = export_pack_range_with_options(
            None,
            forked.after,
            None,
            RECORDED_AT_MILLIS,
            &forked.store,
            &GitExportOptions::default(),
        ) else {
            panic!("the history is exported");
        };
        assert_eq!(exported.commits.len(), 5);
        let Ok(pack) = decode_pack(&exported.pack, &PackLimits::default()) else {
            panic!("the pack is read");
        };
        let count = u32::from_be_bytes([
            exported.pack[HEADER_BYTES - 4],
            exported.pack[HEADER_BYTES - 3],
            exported.pack[HEADER_BYTES - 2],
            exported.pack[HEADER_BYTES - 1],
        ]);
        // Five commits, four root trees (the merge and the step after it share one), `bin`, `src`, and `docs`, five
        // files, and the symlink's target: each once.
        assert_eq!((usize::try_from(count).unwrap_or_default(), pack.len()), (18, 18));

        let oids: BTreeMap<Ref<Commit>, GitOid> = exported.commits.iter().copied().collect();
        let Some(merge) = pack.get(oids[&forked.merge]) else {
            panic!("the pack holds the merge");
        };
        assert_eq!(merge.kind, ObjectKind::Commit);
        let Ok(merge) = decode_commit(&merge.body) else {
            panic!("the merge is a commit");
        };
        assert_eq!(merge.parents, [oids[&forked.main], oids[&forked.side]]);
        assert_eq!(merge.author.timestamp_seconds, 1_700_000_000);

        let mut fresh = MemoryStore::new();
        let Ok(history) = import_pack_history(&pack, exported.tip_oid, &BTreeMap::new(), &mut fresh) else {
            panic!("the history is imported");
        };
        assert_eq!(history.tip, forked.after);
        for (commit, oid) in &exported.commits {
            assert_eq!(history.commits.get(oid), Some(commit));
            assert_eq!(fresh.read_commit(*commit), forked.store.read_commit(*commit));
        }
    }

    #[test]
    fn a_range_after_a_base_exports_only_what_the_base_lacks() {
        // Catches an export from a base that writes the base's commits again, or names the base by anything but the
        // Git name given for it, so the remote's history and the pack's do not join.
        let forked = Forked::new();
        let Ok(whole) = export_pack_range_with_options(
            None,
            forked.merge,
            None,
            RECORDED_AT_MILLIS,
            &forked.store,
            &GitExportOptions::default(),
        ) else {
            panic!("the history to the merge is exported");
        };
        let Ok(rest) = export_pack_range_with_options(
            Some(forked.merge),
            forked.after,
            Some(whole.tip_oid),
            RECORDED_AT_MILLIS,
            &forked.store,
            &GitExportOptions::default(),
        ) else {
            panic!("the step after the merge is exported");
        };
        assert_eq!(rest.commits.iter().map(|(commit, _)| *commit).collect::<Vec<_>>(), [forked.after]);

        let mut fresh = MemoryStore::new();
        let (Ok(first), Ok(second)) =
            (decode_pack(&whole.pack, &PackLimits::default()), decode_pack(&rest.pack, &PackLimits::default()))
        else {
            panic!("the packs are read");
        };
        let Ok(imported) = import_pack_history(&first, whole.tip_oid, &BTreeMap::new(), &mut fresh) else {
            panic!("the history to the merge is imported");
        };
        let Ok(after) = import_pack_history(&second, rest.tip_oid, &imported.commits, &mut fresh) else {
            panic!("the step after the merge is imported");
        };
        assert_eq!(after.tip, forked.after);
        assert_eq!(after.commits.len(), 1);
    }
}
