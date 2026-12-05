//! Writing what `git mktree -z` reads (ADR-0068).

use super::{GitMode, GitOid};
use crate::{Name, Node, Tree};
use alloc::string::String;

/// The input of `git mktree -z` for `tree`: one record per entry, `<mode> <type> <oid>\t<name>` ended by a NUL, in the
/// tree's canonical order, the object of each entry named by `oid_of`.
///
/// A name never holds a NUL or a `/`, so each record is one entry as written.
///
/// ```
/// use aethereal_mobius_tree::git::{GitOid, format_mktree};
/// use aethereal_mobius_tree::{Name, Node, SymlinkTarget, Tree};
///
/// let Ok(name) = Name::parse("latest") else {
///     panic!("a plain name is a name");
/// };
/// let Ok(target) = SymlinkTarget::parse("v2/run") else {
///     panic!("a relative target is a target");
/// };
/// let Ok(blob) = GitOid::parse("0123456789abcdef0123456789abcdef01234567") else {
///     panic!("an object name");
/// };
/// let tree = Tree::new([(name, Node::Symlink(target))].into());
/// let input = format_mktree(&tree, |_, _| Ok::<_, ()>(blob.clone()));
/// assert_eq!(input.as_deref(), Ok("120000 blob 0123456789abcdef0123456789abcdef01234567\tlatest\0"));
/// ```
pub fn format_mktree<E>(tree: &Tree, mut oid_of: impl FnMut(&Name, &Node) -> Result<GitOid, E>) -> Result<String, E> {
    let mut input = String::new();
    for (name, node) in &tree.entries {
        let mode = GitMode::of(node);
        let oid = oid_of(name, node)?;
        for field in [mode.as_str(), " ", mode.object_type(), " ", oid.as_str(), "\t", name.as_str(), "\0"] {
            input.push_str(field);
        }
    }

    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{blob, file, name};
    use crate::{MemoryStore, SymlinkTarget, TreeWrite};
    use alloc::collections::BTreeMap;
    use alloc::vec::Vec;

    #[test]
    fn every_node_is_written_with_its_mode_and_type_in_name_order() {
        // Catches a node written with another's mode (an executable as a file, a directory as a blob), entries in
        // insertion rather than name order, and a record missing its NUL.
        let mut store = MemoryStore::new();
        let Ok(inner) = store.write_tree(&Tree::empty()) else {
            panic!("the empty tree is written");
        };
        let Ok(target) = SymlinkTarget::parse("../a") else {
            panic!("a relative target is a target");
        };
        let entries = BTreeMap::from([
            (name("z"), Node::Directory(inner)),
            (name("b"), Node::Executable(blob(b"b"))),
            (name("a"), file(b"a")),
            (name("c d"), Node::Symlink(target)),
        ]);
        let oids: Vec<GitOid> = ["1", "2", "3", "4"]
            .into_iter()
            .map(|digit| GitOid::parse(&digit.repeat(40)).unwrap_or_else(|_| panic!("{digit} is hex")))
            .collect();
        let mut handed = oids.iter();
        let mut named = Vec::new();
        let input = format_mktree(&Tree::new(entries), |name, _| {
            named.push(name.clone());
            handed.next().cloned().ok_or(())
        });

        let expected = [
            ["100644 blob ", &"1".repeat(40), "\ta\0"].concat(),
            ["100755 blob ", &"2".repeat(40), "\tb\0"].concat(),
            ["120000 blob ", &"3".repeat(40), "\tc d\0"].concat(),
            ["040000 tree ", &"4".repeat(40), "\tz\0"].concat(),
        ]
        .concat();
        assert_eq!(input, Ok(expected));
        assert_eq!(named, [name("a"), name("b"), name("c d"), name("z")]);
    }

    #[test]
    fn the_empty_tree_is_no_input_and_a_failed_lookup_stops_the_write() {
        // Catches an empty tree written as a blank record, which `git mktree` refuses, and an object lookup's error
        // swallowed into a record without an object.
        assert_eq!(format_mktree(&Tree::empty(), |_, _| Err::<GitOid, ()>(())), Ok(String::new()));
        let tree = Tree::new(BTreeMap::from([(name("a"), file(b"a"))]));
        assert_eq!(format_mktree(&tree, |_, _| Err::<GitOid, &str>("absent")), Err("absent"));
    }
}
