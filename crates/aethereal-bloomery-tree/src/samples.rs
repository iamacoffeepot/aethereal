//! Values the tests share.

use crate::{MemoryStore, Name, Node, Tree, TreePath, TreeWrite};
use aethereal_bloomery_journal::{Batch, Blob, Ref};
use alloc::collections::BTreeMap;

/// The name `text`.
pub fn name(text: &str) -> Name {
    let Ok(name) = Name::parse(text) else {
        panic!("{text:?} is a name");
    };
    name
}

/// The path `text`.
pub fn path(text: &str) -> TreePath {
    let Ok(path) = TreePath::parse(text) else {
        panic!("{text:?} is a path");
    };
    path
}

/// The reference to a blob of `bytes`.
pub fn blob(bytes: &[u8]) -> Ref<Blob> {
    let Ok(blob) = Batch::new().stage(&Blob(bytes.into())) else {
        panic!("a blob is staged");
    };
    blob
}

/// A file of `bytes`.
pub fn file(bytes: &[u8]) -> Node {
    Node::File(blob(bytes))
}

/// The directory of `entries`, written to `store`.
pub fn directory<const N: usize>(store: &mut MemoryStore, entries: [(&str, Node); N]) -> Ref<Tree> {
    let entries: BTreeMap<Name, Node> = entries.into_iter().map(|(text, node)| (name(text), node)).collect();
    let Ok(tree) = store.write_tree(&Tree::new(entries)) else {
        panic!("a tree is written");
    };
    tree
}

/// A small source tree, built entry by entry:
///
/// ```text
/// README.md        file "readme"
/// src/lib.rs       file "lib"
/// src/text/name.rs file "name"
/// ```
pub struct Sample {
    pub store: MemoryStore,
    pub root: Ref<Tree>,
    pub src: Ref<Tree>,
    pub text: Ref<Tree>,
}

impl Sample {
    pub fn new() -> Self {
        let mut store = MemoryStore::new();
        let text = directory(&mut store, [("name.rs", file(b"name"))]);
        let src = directory(&mut store, [("lib.rs", file(b"lib")), ("text", Node::Directory(text))]);
        let root = directory(&mut store, [("README.md", file(b"readme")), ("src", Node::Directory(src))]);
        Self { store, root, src, text }
    }
}
